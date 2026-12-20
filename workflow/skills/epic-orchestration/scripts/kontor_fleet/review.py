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

from . import direct, dispatch, guidance, notice, reply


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

    def _commit(self, verify, snapshot, assignment, kind, link, body, *args):
        """Stage a canonical capture under lock, then use the owner's normal CAS."""
        state, digest, _ = snapshot
        t = self.helper
        rollover = len(state["events"]) >= t.MAX_EVENTS
        if rollover and "journal" not in state:
            raise ValueError("Checkpoint requires its qualified journal migration.")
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
            if review.phase in {"none", "disposed"}:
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
                or state["epic"] != binding["epic"]
                or assignment["owner"] != self.owner
                or assignment["operation"] != binding["operation"]
                or assignment["generation"] != binding["generation"]
                or reply._canonical(assignment) != binding["assignment_sha256"]
            ):
                raise ValueError("No matching unresolved owner decision.")
        return self.owner.copy(), verify()

    def receive_notice(self, project, event, *, watch_grant):
        """Resolve an opaque notice only within the selected project's active watches."""
        event = guidance._sha(event)
        try:
            path = guidance._state_file(guidance._sha(project), create=False)
            with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
                matches = db.execute(
                    "SELECT goal FROM supervised JOIN dispatch USING(goal) "
                    "WHERE json_extract(body, '$.review_notice.event')=?",
                    (event,),
                ).fetchmany(2)
        except (OSError, sqlite3.Error):
            raise ValueError("Cannot resolve review notice.") from None
        if len(matches) != 1:
            raise ValueError("No unique current review notice.")
        goal = matches[0][0]
        state = dispatch._read_state(project, goal, observe=True)
        if (
            not state.get("notice_required")
            or not state.get("review_notify")
            or state.get("review_notice", {}).get("event") != event
            or event != notice.event_id(project, goal, state)
        ):
            raise ValueError("Review notice changed.")
        return self.receive(project, goal, watch_grant=watch_grant)

    def receive(self, project, goal, *, watch_grant):
        """Receive once as the original owner, or reconcile a decision already recorded."""
        state = dispatch._read_state(project, goal, observe=True)
        if not state.get("review_required") or not state.get("reply_proof"):
            raise ValueError("Missing supervised review reply.")
        binding = state["review_binding"]
        proof = state["reply_proof"]
        scope = state["scope"]
        assignment_id = proof["assignment_id"]
        if reply._canonical(self.owner) != binding["owner_sha256"]:
            raise ValueError("Not the original owner.")
        check = self._guard(
            "receive",
            dict(
                project=project,
                goal_id=goal,
                scope=scope,
                assignment_id=assignment_id,
                review=binding,
            ),
        )

        def verify():
            check()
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
            start = reply.review_start(project, goal, scope, assignment_id)
            link = reply._canonical(start)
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
            returned = reply.review_return(
                project, goal, scope, assignment_id, start, link, check_authority=verify
            )
            evidence = reply._canonical(returned)
            receipt = t.review_receipt(assignment, link, evidence, returned)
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
