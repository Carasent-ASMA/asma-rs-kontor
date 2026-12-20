"""Join Direct review evidence to the original owner's checkpoint operations.

A trusted host supplies the already selected checkpoint helper, verified
procedural owner and scoped authorization callback. No script, destination or
owner is selected by an assignment, a native message or the fleet ledger.
"""

from __future__ import annotations

import json
import os
import sqlite3
import subprocess
import sys
from collections.abc import Callable
from contextlib import closing
from copy import deepcopy
from dataclasses import dataclass
from pathlib import Path
from types import ModuleType

from . import direct, dispatch, guidance, notice, reply, supervision


@dataclass(frozen=True)
class Checkpoint:
    helper: ModuleType
    folder: Path
    owner: dict
    authorize: Callable

    def _guard(self, purpose, ref):
        """A live verifier must scope each operation to this target and request."""
        request = deepcopy(dict(ref, owner=self.owner, checkpoint=str(self.folder)))

        def grant():
            return guidance._sha(self.authorize(purpose, deepcopy(request)))

        token = grant()

        def verify():
            if grant() != token:
                raise ValueError("Owner authorization changed.")
            return token

        return verify

    def _state(self, root):
        t = self.helper
        state, digest = t.current(root)
        basis = state["bindings"]
        if (
            state["owner"] != self.owner
            or state["status"] != "active"
            or t.source_bindings(basis["plan"], basis["profile"]) != basis
        ):
            raise ValueError("Review owner, status or sources changed.")
        return state, digest

    def _run(self, verify, command, *args):
        """Invoke the supplied installed helper through its owner-locked CLI."""
        verify()
        try:
            result = subprocess.run(
                [
                    sys.executable,
                    "-IBS",
                    str(Path(self.helper.__file__).resolve(strict=True)),
                    command,
                    "--state",
                    str(self.folder),
                    "--owner",
                    self.owner["native_id"],
                    "--session",
                    self.owner["session_id"],
                    *args,
                ],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=30,
                check=False,
            )
        except subprocess.SubprocessError:
            raise ValueError("Reconcile the owner checkpoint before retrying.") from None
        if result.returncode != 0:
            raise ValueError("Owner operation held. Read back the original checkpoint.")
        response = direct._mapping(json.loads(result.stdout, object_pairs_hook=direct._unique))
        if response.get("ok") is not True or response["checkpoint"]["owner"] != self.owner:
            raise ValueError("Owner readback changed.")
        return response

    def _read(self, verify):
        # Only the authenticated owner may finish an interrupted publication.
        live = self._run(verify, "inspect")
        with self.helper.locked(str(self.folder)) as root:
            state, digest = self._state(root)
            if digest != live["digest"]:
                raise ValueError("Owner checkpoint advanced during inspection.")
            review = self.helper.read_direct_review(root, state)
        return state, digest, review

    def _rollover(self, state):
        full = len(state["events"]) >= self.helper.MAX_EVENTS
        if full and "journal" not in state:
            raise ValueError("Checkpoint requires its qualified journal migration.")
        return full

    def _commit(self, verify, snapshot, assignment, kind, link, body, *args):
        """Stage a canonical capture under lock, then use the owner's normal CAS."""
        state, digest, _ = snapshot
        t = self.helper
        rollover = self._rollover(state)
        raw = t.encoded(body, t.MAX_SOURCE_BYTES)
        key = t.hash_text(link)
        name = f"direct-review-{kind}-{key}.json"
        verify()
        with t.locked(str(self.folder)) as root:
            if self._state(root) != (state, digest):
                raise ValueError("Owner checkpoint moved before capture.")
            t.immutable_file(root, name, raw, t.MAX_SOURCE_BYTES)
            os.fsync(root)
            t.read_review_capture(root, kind, key, t.digest(raw))
        event = guidance._hash(
            [state["epic"], assignment["operation"], assignment["generation"], kind]
        )
        self._run(
            verify,
            "settle",
            "--expected-revision",
            str(state["revision"]),
            "--expected-digest",
            digest,
            "--event-id",
            "review-" + event,
            *(["--rollover"] if rollover else []),
            *args,
        )
        return self._read(verify)

    def binder(self, spec):
        """Freeze the reviewed changes before placement. Never choose a new generation."""
        fields = {
            "operation",
            "generation",
            "gate",
            "original_base_head",
            "original_base_tree",
            "reviewed_head",
            "reviewed_tree",
            "packet_sha256",
        }
        if spec.keys() != fields or type(spec["generation"]) is not int or spec["generation"] < 1:
            raise ValueError("Expected the exact review request fields.")
        spec = deepcopy(spec)

        def bind(request):
            verify = self._guard("bind", dict(request, spec=spec))
            snapshot = self._read(verify)
            state, digest, review = snapshot
            if state["epic"] != request["epic"]:
                raise ValueError("Different review checkpoint.")
            key = guidance._hash([request, spec])
            submitted = dict(
                spec,
                task=request["task"],
                input_sha256=request["input_sha256"],
                request_key=key,
                reviewer=dict(
                    native_id=request["native_id"],
                    placement_id=guidance._sha(request["assignment_id"]),
                ),
            )
            if review.phase in {"none", "disposed", "superseded"}:
                if (
                    spec["generation"]
                    != review.record.get("assignment", {}).get("generation", 0) + 1
                ):
                    raise ValueError("Review generation changed.")
                path = self.folder / f"direct-review-request-{key}.json"
                _, _, review = self._commit(
                    verify, snapshot, spec, "request", key, submitted, "--review-bind", str(path)
                )
            assignment = review.record["assignment"]
            if review.phase != "awaiting_association" or assignment != dict(
                submitted,
                owner=self.owner,
                epic=request["epic"],
                checkpoint_sha256=guidance._sha(assignment["checkpoint_sha256"]),
            ):
                raise ValueError("Another review is already bound.")
            verify()
            return assignment

        return bind

    def target(self, query):
        """Passive watcher lookup. No owner inspect, recovery or reading of result bodies."""
        verify = self._guard("notify", query)
        t = self.helper
        with t.locked(str(self.folder)) as root:
            state, _ = self._state(root)
            current = t.review_object(root, "record", state[t.REVIEW_LINK])
            binding = query["review"]
            assignment = current["assignment"]
            if (
                current["disposition"] is not None
                or "supersession_sha256" in current
                or state["epic"] != binding["epic"]
                or assignment["owner"] != self.owner
                or assignment["operation"] != binding["operation"]
                or assignment["generation"] != binding["generation"]
                or reply._canonical(assignment) != binding["assignment_sha256"]
            ):
                raise ValueError("No matching unresolved owner decision.")
        return self.owner.copy(), verify()

    def supersede(self, project, goal, *, verify_worker):
        """Retire an unanswered attempt. No decision, new placement or grant.

        Both checks come from the authenticated host. The independent worker
        verifier must reconcile every outstanding effect, prove the original
        worker quiescent and rule out an unconsumed result. It returns the
        stable digest of that private evidence, or refuses.
        """
        with supervision.owner(project, goal) as acquired:
            if not acquired:
                raise ValueError("The original review is still supervised.")
            state = dispatch._read_state(project, goal, observe=True)
            binding = state.get("review_binding")
            if (
                not state.get("review_required")
                or not binding
                or reply._canonical(self.owner) != binding["owner_sha256"]
                or "review_disposition" in state
                or (state.get("reply_proof") and state.get("review_send_sha256"))
            ):
                raise ValueError("No unanswered review for this owner.")
            attempt = state["attempts"][-1]
            ref = dict(
                project=project,
                goal_id=goal,
                scope=state["scope"],
                assignment_id=attempt["assignment_id"],
                review=binding,
                owner=self.owner,
                native_id=attempt["agent_id"],
                input_id=state["review_input"],
                session_sha256=(state.get("recovery") or {}).get("session"),
                response_sha256=state.get("review_send_sha256"),
                reply_sha256=state.get("reply_proof", {}).get("return_readback_sha256"),
            )
            required = ("verify_reconciliation", "no_pending_capture", "read_review_supersession")
            if any(not callable(getattr(self.helper, name, None)) for name in required):
                raise ValueError("The owner helper does not support review supersession.")
            authority = self._guard("supersede", ref)
            token = authority()
            evidence = guidance._sha(verify_worker(deepcopy(ref)))
            if evidence in (
                token,
                ref["assignment_id"],
                ref["session_sha256"],
                ref["response_sha256"],
                ref["reply_sha256"],
            ):
                raise ValueError(
                    "Worker evidence must be independent of authorization and delivery."
                )

            def verify():
                authority()
                if guidance._sha(verify_worker(deepcopy(ref))) != evidence:
                    raise ValueError("Worker evidence changed.")

            snapshot = self._read(verify)
            checkpoint, _, current = snapshot
            if checkpoint["epic"] != binding["epic"]:
                raise ValueError("Review belongs to another epic.")
            assignment = current.record["assignment"]
            key = binding["assignment_sha256"]
            t = self.helper
            if reply._canonical(assignment) == key and current.phase != "superseded":
                if (
                    current.phase not in ("awaiting_association", "waiting")
                    or assignment["owner"] != self.owner
                    or assignment["reviewer"]["native_id"] != ref["native_id"]
                    or assignment["reviewer"]["placement_id"] != ref["assignment_id"]
                ):
                    raise ValueError("Cannot replace a different or answered review.")
                capture = dict(
                    source="paseo-direct",
                    owner=self.owner,
                    epic=binding["epic"],
                    operation=binding["operation"],
                    generation=binding["generation"],
                    gate=assignment["gate"],
                    assignment_sha256=key,
                    association_sha256=current.record["association"],
                    worker_state="reconciled-quiescent",
                    authority_sha256=token,
                    evidence_sha256=evidence,
                )
                t.verify_reconciliation(current.record, capture)
                self._rollover(checkpoint)
                raw = t.encoded(capture, t.MAX_SOURCE_BYTES)
                intent = reply._canonical(capture)
                verify()
                with t.locked(str(self.folder)) as root:
                    if self._state(root) != snapshot[:2]:
                        raise ValueError("Owner checkpoint moved before retirement.")
                    t.no_pending_capture(root, current.record)
                    name = f"direct-review-reconciliation-{key}.json"
                    try:
                        prior = t.read_at(root, name, t.MAX_SOURCE_BYTES)
                    except FileNotFoundError:
                        pass
                    else:
                        if prior != raw:
                            raise ValueError("Another reconciliation is pending.")
                    # Fence the attempt before touching the owner's journal. A crash
                    # can then only resume the same reconciliation, never delivery.
                    with guidance._history(project) as db:
                        row = db.execute(
                            "SELECT revision,body FROM dispatch JOIN slots USING(goal) "
                            "WHERE goal=? AND slot=? AND NOT EXISTS "
                            "(SELECT 1 FROM pins JOIN results USING(assignment_id) WHERE goal_id=?)",
                            (goal, state["slot"], goal),
                        ).fetchone()
                        if not row or row[0] != state["revision"] or json.loads(row[1]) != state:
                            raise ValueError("Review or recorded result changed.")
                        if "supersession_intent" in state:
                            if state["supersession_intent"] != intent:
                                raise ValueError("Another reconciliation already started.")
                        else:
                            state.update(supersession_intent=intent, revision=state["revision"] + 1)
                            db.execute(
                                "UPDATE dispatch SET revision=?,body=? WHERE goal=?",
                                (state["revision"], json.dumps(state, sort_keys=True), goal),
                            )
                self._commit(
                    verify,
                    snapshot,
                    assignment,
                    "reconciliation",
                    key,
                    capture,
                    "--review-supersede",
                    reply._canonical(capture),
                )
            # A crash may have advanced the original checkpoint before the
            # fleet could see it. Resolve that same operation from its claims.
            verify()
            with t.locked(str(self.folder)) as root:
                checkpoint, _ = self._state(root)
                current = t.read_direct_review(root, checkpoint)
                audit = t.read_review_supersession(root, checkpoint, current, binding["operation"])
            capture = dict(audit)
            digest = guidance._sha(capture.pop("supersession_sha256"))
            if (
                capture.pop("phase") != "superseded"
                or state.get("supersession_intent") != digest
                or reply._canonical(capture) != digest
                or capture["owner"] != self.owner
                or capture["assignment_sha256"] != key
                or capture["authority_sha256"] != token
                or capture["evidence_sha256"] != evidence
                or any(capture[k] != binding[k] for k in ("epic", "operation", "generation"))
            ):
                raise ValueError("Supersession does not match the original review.")
            verify()

            def record_supersession():
                with guidance._history(project) as db:
                    row = db.execute(
                        "SELECT revision,body FROM dispatch WHERE goal=?", (goal,)
                    ).fetchone()
                    if not row or row[0] != state["revision"] or json.loads(row[1]) != state:
                        raise ValueError("Original review changed.")
                    if "review_supersession" in state:
                        if state["review_supersession"] != digest:
                            raise ValueError("Another supersession was already recorded.")
                        return False
                    if (
                        "review_disposition" in state
                        or not db.execute(
                            "SELECT 1 FROM slots WHERE slot=? AND goal=?", (state["slot"], goal)
                        ).fetchone()
                    ):
                        raise ValueError("Checkout or review disposition changed.")
                    if (
                        db.execute(
                            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='supervised'"
                        ).fetchone()
                        and db.execute("SELECT 1 FROM supervised WHERE goal=?", (goal,)).fetchone()
                    ):
                        reply._registered(db, goal, state["recovery"]["watch"])
                        supervision.withdraw(db, goal)
                    new = dict(
                        state,
                        phase="superseded",
                        review_supersession=digest,
                        revision=state["revision"] + 1,
                    )
                    db.execute(
                        "UPDATE dispatch SET revision=?,body=? WHERE goal=?",
                        (new["revision"], json.dumps(new, sort_keys=True), goal),
                    )
                return True

            recorded = record_supersession()
            return dict(
                phase="superseded",
                recorded=recorded,
                supersession_sha256=digest,
                delivery_effects_allowed=False,
            )

    def cancel_supersession(self, project, goal):
        """Abandon an unissued reconciliation without permitting further delivery.

        The former token or evidence may no longer be usable. Require fresh
        permission scoped to that exact intent and affirmative proof that the
        original review has no staged or committed replacement.
        """
        with supervision.owner(project, goal) as acquired:
            if not acquired:
                raise ValueError("The original review is still supervised.")
            state = dispatch._read_state(project, goal, observe=True)
            binding = state.get("review_binding")
            if (
                not state.get("review_required")
                or not binding
                or reply._canonical(self.owner) != binding["owner_sha256"]
                or "review_supersession" in state
                or "review_disposition" in state
            ):
                raise ValueError("No unresolved attempt for this owner.")
            prior = state.get("cancelled_supersession", {})
            intent = guidance._sha(state.get("supersession_intent", prior.get("intent")))
            check = self._guard(
                "cancel_supersession",
                dict(
                    project=project,
                    goal_id=goal,
                    scope=state["scope"],
                    assignment_id=state["attempts"][-1]["assignment_id"],
                    review=binding,
                    intent=intent,
                ),
            )
            t = self.helper
            key = binding["assignment_sha256"]
            if not callable(getattr(t, "no_pending_capture", None)):
                raise ValueError("The owner helper does not support review supersession.")
            # No owner inspect here. It can finish a pending publication.
            with t.locked(str(self.folder)) as root:
                current, _ = self._state(root)
                review = t.read_direct_review(root, current)
                assignment = review.record["assignment"]
                if (
                    current["epic"] != binding["epic"]
                    or review.phase not in ("awaiting_association", "waiting")
                    or assignment["owner"] != self.owner
                    or reply._canonical(assignment) != key
                ):
                    raise ValueError("Owner review changed.")
                t.no_pending_capture(root, review.record)
                try:
                    t.read_at(root, f"direct-review-reconciliation-{key}.json", t.MAX_SOURCE_BYTES)
                except FileNotFoundError:
                    pass
                else:
                    raise ValueError("A staged reconciliation still needs its owner.")
                token = check()
                if "supersession_intent" not in state:
                    return dict(recorded=False, delivery_effects_allowed=False)
                with guidance._history(project, wait=False) as db:
                    new = dict(
                        state,
                        revision=state["revision"] + 1,
                        review_paused=True,
                        cancelled_supersession=dict(intent=intent, authority_sha256=token),
                    )
                    del new["supersession_intent"]
                    row = db.execute(
                        "UPDATE dispatch SET revision=?,body=? WHERE goal=? AND revision=? AND body=? "
                        "AND EXISTS (SELECT 1 FROM slots WHERE goal=? AND slot=?)",
                        (
                            new["revision"],
                            json.dumps(new, sort_keys=True),
                            goal,
                            state["revision"],
                            json.dumps(state, sort_keys=True),
                            goal,
                            state["slot"],
                        ),
                    )
                    if row.rowcount != 1:
                        raise ValueError("Review changed during cancellation.")
            return dict(recorded=True, delivery_effects_allowed=False)

    def confirm_retired(self, project, goal):
        """Reconcile a decision already in owner custody using separate authority.

        Never use the withdrawn watch to recover a result or authorize a decision.
        """
        with supervision.owner(project, goal) as acquired:
            if not acquired:
                raise ValueError("The original review is still supervised.")
            state = dispatch._read_state(project, goal, observe=True)
            binding = state.get("review_binding")
            if (
                not binding
                or not state.get("review_required")
                or not state.get("reply_proof")
                or reply._canonical(self.owner) != binding["owner_sha256"]
            ):
                raise ValueError("No original review for this owner.")
            identity = state["reply_proof"]["assignment_id"]
            authorize = self._guard(
                "confirm_retired",
                dict(
                    project=project,
                    goal_id=goal,
                    scope=state["scope"],
                    assignment_id=identity,
                    review=binding,
                ),
            )
            t = self.helper
            with t.locked(str(self.folder)) as root:
                checkpoint, _ = self._state(root)
                review = t.read_direct_review(root, checkpoint)
                audit = t.read_review_disposition(root, checkpoint, review, binding["operation"])
                start = t.review_object(root, "association", audit["association_sha256"])
                returned = t.review_object(root, "evidence", audit["return_evidence_sha256"])
            digest = reply._verified_disposition(
                state, goal, state["scope"], identity, start, lambda: (audit, returned)
            )
            token = authorize()
            with guidance._history(project, wait=False) as db:
                if db.execute("SELECT 1 FROM supervised WHERE goal=?", (goal,)).fetchone():
                    raise ValueError("Use the existing watch.")
                row = db.execute(
                    "SELECT revision,body FROM dispatch WHERE goal=?", (goal,)
                ).fetchone()
                if not row or row[0] != state["revision"] or json.loads(row[1]) != state:
                    raise ValueError("Review changed during reconciliation.")
                if "review_disposition" in state:
                    if state["review_disposition"] != digest:
                        raise ValueError("Review already changed.")
                    return dict(recorded=False, disposition_sha256=digest)
                confirmed = dict(
                    state,
                    review_disposition=digest,
                    retired_confirmation_grant=token,
                    revision=state["revision"] + 1,
                )
                db.execute(
                    "UPDATE dispatch SET revision=?, body=? WHERE goal=?",
                    (confirmed["revision"], json.dumps(confirmed, sort_keys=True), goal),
                )
            return dict(recorded=True, disposition_sha256=digest)

    def receive_notice(self, project, event, *, watch_grant):
        """Resolve an opaque notice only within the selected project's active watches."""
        return self._resolve(project, event, watch_grant, by_event=True)

    def receive_assignment(self, project, assignment_sha256, *, watch_grant):
        """Resume from the original owner checkpoint even when the notification was lost."""
        return self._resolve(project, assignment_sha256, watch_grant, by_event=False)

    def _resolve(self, project, identity, watch_grant, *, by_event):
        digest = guidance._sha(identity)
        field = "$.review_notice.event" if by_event else "$.review_binding.assignment_sha256"
        try:
            path = guidance._state_file(guidance._sha(project), create=False)
            with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
                matches = db.execute(
                    "SELECT goal FROM supervised JOIN dispatch USING(goal) "
                    "WHERE json_extract(body, ?) = ?",
                    (field, digest),
                ).fetchmany(2)
        except (OSError, sqlite3.Error):
            raise ValueError("Cannot resolve review notice.") from None
        if len(matches) != 1:
            raise ValueError("No unique current review notice.")
        goal = matches[0][0]
        state = dispatch._read_state(project, goal, observe=True)
        if (
            not state.get("review_required")
            or (by_event and (not state.get("notice_required") or not state.get("review_notify")))
            or not state.get("reply_proof")
        ):
            raise ValueError("No sealed review for the original owner.")
        if by_event:
            if (
                state.get("review_notice", {}).get("event") != digest
                or notice.event_id(project, goal, state) != digest
            ):
                raise ValueError("Review notice changed.")
        elif state["review_binding"]["assignment_sha256"] != digest:
            raise ValueError("Review assignment changed.")
        return self.receive(project, goal, watch_grant=watch_grant)

    def receive(self, project, goal, *, watch_grant):
        """Receive once as the original owner, or reconcile a decision already recorded."""
        return self._receive(project, goal, watch_grant, None)

    def receive_retired(self, project, goal, *, read_result):
        """Receive an acknowledged return from authenticated owner custody after withdrawal.

        This permission is independent of the former watch. No runtime lookup,
        decision, delivery or renewal is permitted through this operation.
        """
        if not callable(read_result):
            raise ValueError("The original return requires an authenticated reader.")
        with supervision.owner(project, goal) as acquired:
            if not acquired:
                raise ValueError("The original review is still supervised.")
            return self._receive(project, goal, None, read_result)

    def _receive(self, project, goal, watch_grant, archived):
        state = dispatch._read_state(project, goal, observe=True)
        if (
            not state.get("review_required")
            or not state.get("reply_proof")
            or "supersession_intent" in state
        ):
            raise ValueError("Missing supervised review reply.")
        binding = state["review_binding"]
        proof = state["reply_proof"]
        scope = state["scope"]
        assignment_id = proof["assignment_id"]
        if reply._canonical(self.owner) != binding["owner_sha256"]:
            raise ValueError("Not the original owner.")
        ref = dict(
            project=project, goal_id=goal, scope=scope, assignment_id=assignment_id, review=binding
        )
        if archived is not None:
            ref.update(
                response_sha256=guidance._sha(state.get("review_send_sha256")),
                reply_sha256=guidance._sha(proof["return_readback_sha256"]),
                result_sha256=guidance._sha(proof["result_sha256"]),
            )
        check = self._guard("receive_retired" if archived is not None else "receive", ref)

        def verify():
            check()
            if archived is not None:
                with guidance._history(project, wait=False) as db:
                    row = db.execute(
                        "SELECT revision,body FROM dispatch JOIN slots USING(goal) "
                        "WHERE goal=? AND slot=? AND NOT EXISTS "
                        "(SELECT 1 FROM supervised WHERE goal=?)",
                        (goal, state["slot"], goal),
                    ).fetchone()
                    if not row or row[0] != state["revision"] or json.loads(row[1]) != state:
                        raise ValueError("Expected the unchanged withdrawn review.")
                return
            request = reply._registration(project, goal, state["recovery"]["watch"])
            pin = Path(request["config"])
            if (
                guidance._config(pin)[0] != project
                or not request.get("grant")
                or watch_grant(pin, request["binding"]) != request["grant"]
            ):
                raise ValueError("Review supervision changed.")

        t = self.helper
        confirmed = "review_disposition" in state
        if archived is not None and confirmed:
            raise ValueError("Use the existing decision.")
        if confirmed:
            # Retired watches cannot authorize a fresh receipt or checkpoint write.
            # Only read back a disposition that both sides already recorded.
            with t.locked(str(self.folder)) as root:
                checkpoint, _ = self._state(root)
                review = t.read_direct_review(root, checkpoint)
        else:
            snapshot = self._read(verify)
            checkpoint, _, review = snapshot
        if checkpoint["epic"] != binding["epic"]:
            raise ValueError("Different review epic.")
        assignment = review.record["assignment"]
        if (
            confirmed
            or review.phase == "disposed"
            or reply._canonical(assignment) != binding["assignment_sha256"]
        ):
            if archived is not None:
                raise ValueError("Only the original pending assignment can receive a return.")
            # A successor may own the current pointer. Resolve only the historical
            # operation through the original owner's immutable claims.
            validate = check if confirmed else verify
            validate()
            with t.locked(str(self.folder)) as root:
                current, _ = self._state(root)
                if current != checkpoint:
                    raise ValueError("Review checkpoint changed.")
                audit = t.read_review_disposition(root, checkpoint, review, binding["operation"])
                start = t.review_object(root, "association", audit["association_sha256"])
                returned = t.review_object(root, "evidence", audit["return_evidence_sha256"])

            def read():
                validate()
                return audit, returned

            result = reply.confirm_disposition(project, goal, scope, assignment_id, start, read)
            return dict(phase="disposed", **result)
        if review.phase in {"awaiting_association", "waiting"}:
            if archived is None:
                reply.recover_ack(project, goal, state, verify)
                start = reply.review_start(project, goal, scope, assignment_id)
            else:
                start = reply._start(state, proof)
            link = reply._canonical(start)
            if review.phase == "waiting" and review.record["association"] != link:
                raise ValueError("Different review association.")
            if archived is None:
                returned = reply.review_return(
                    project, goal, scope, assignment_id, start, link, check_authority=verify
                )
            else:
                reply._retained(state, goal, scope, assignment_id, start, link)
                verify()
                returned = reply._packet(proof, link, archived())
                verify()
            # A sealed reply cannot be replaced. Check the whole return before
            # publishing either capture, including when reading the live turn.
            t.encoded(returned, t.MAX_SOURCE_BYTES)
            evidence = reply._canonical(returned)
            receipt = t.review_receipt(assignment, link, evidence, returned)
            if review.phase == "awaiting_association":
                snapshot = self._commit(
                    verify,
                    snapshot,
                    assignment,
                    "start",
                    binding["assignment_sha256"],
                    start,
                    "--review-associate",
                    link,
                )
                review = snapshot[2]
            if (
                review.phase != "waiting"
                or review.record["association"] != link
                or review.record["assignment"] != assignment
            ):
                raise ValueError("Owner did not commit the original association.")
            _, _, review = self._commit(
                verify,
                snapshot,
                assignment,
                "return",
                link,
                returned,
                "--review-receive",
                receipt,
                "--review-evidence-sha256",
                evidence,
            )
            if review.receipt != receipt or review.record["evidence"] != evidence:
                raise ValueError("Owner return did not match the reserved receipt.")
        if review.phase != "received" or review.record["assignment"] != assignment:
            raise ValueError("No matching owner receipt.")
        start = reply._start(state, proof)
        link = review.record["association"]
        reply._retained(state, goal, scope, assignment_id, start, link)
        returned = review.handoff
        if returned != reply._packet(proof, link, returned.get("result")) or review.record[
            "evidence"
        ] != reply._canonical(returned):
            raise ValueError("Received review belongs to a different reply.")
        verify()
        return dict(phase="received", receipt_sha256=review.receipt, delivery_effects_allowed=False)
