"""Read Fleet obligations. Only the native host can establish parentage, readiness and idle state."""

import json
import sqlite3
import time

from . import delivery, dispatch, guidance, lead_goal, reply, supervision


def _turn(order, state, attempt, *, plan=False):
    """Only a sealed native terminal reply can identify a completed turn."""
    proof = dict(state.get("reply_proof") or {})
    seal = proof.pop("return_readback_sha256", None)
    if not proof or seal != guidance._hash(proof):
        return None
    recovery = state["recovery"]
    active = (recovery["attempts"] or [attempt])[-1]
    worker = dispatch._effective(state)
    terminal = {"terminal_event_sha256", "terminal_commit_sha256"}.intersection(proof)
    if "plan_end_turn_sha256" in proof:
        from . import architect

        if not plan or not architect.original(state, attempt):
            return None
        terminal.add("plan_end_turn_sha256")
    if (len(terminal) != 1 or proof.get("goal_id") != order or proof.get("scope") != state["scope"]
            or proof.get("assignment_id") != attempt["assignment_id"]
            or proof.get("input_id") != active["accepted_id"] or proof.get("input_sha256") != active["prompt_hash"]
            or proof.get("reviewer", {}).get("native_id") != attempt["agent_id"]
            or worker["agent_id"] != attempt["agent_id"] or proof.get("route_sha256") != reply._route(worker)
            or proof.get("session_sha256") != recovery["session"]):
        return None
    try:
        guidance._sha(proof[terminal.pop()])
        return reply._id(proof.get("turn_id"))
    except ValueError:
        return None


def _settled(db, tables, project, lead, order, state, attempt):
    parent = attempt.get("parent_input") or {}
    if not state.get("parent_delivery") or parent.get("owner") != lead:
        return "Fleet could not confirm this lead as the assignment owner."
    if (state["phase"] != "accepted" or attempt is not state["attempts"][-1]
            or not attempt.get("accepted_id") or attempt["accepted_id"] != parent.get("id")):
        return "Fleet has an unfinished assignment."
    if db.execute("SELECT 1 FROM supervised WHERE goal=?", (order,)).fetchone():
        return "A Fleet watch is still active."
    if supervision.pending_review(db, order):
        return "An independent review is still pending."
    # Fleet leaves the last slot in place until the next claim. Only the exact
    # verified, closed order below can explain such a residual reservation.
    if db.execute("SELECT 1 FROM slots WHERE goal=? AND slot IS NOT ?", (order, state["slot"])).fetchone():
        return "Fleet could not confirm the checkout reservation."
    assignment = attempt["assignment_id"]
    result = db.execute("""
        SELECT r.evidence_hash FROM pins p JOIN results r USING(assignment_id)
        LEFT JOIN reassessments a USING(assignment_id)
        WHERE p.goal_id=? AND p.assignment_id=? AND p.prompt_hash=?
          AND r.outcome='verified' AND a.assignment_id IS NULL
    """, (order, assignment, attempt["prompt_hash"])).fetchone()
    if not result or not result[0] or state.get("review_end"):
        return "An assignment has no current verified result."
    if "verification_delegations" in tables and db.execute("""
        SELECT 1 FROM verification_delegations v LEFT JOIN results r USING(assignment_id)
        WHERE (v.assignment_id=? OR v.audit_goal=?)
          AND (v.accepted_receipt IS NULL OR v.accepted_receipt IS NOT r.evidence_hash)
    """, (assignment, order)).fetchone():
        return "Delegated verification is incomplete."
    token = state.get("delivery")
    if not token or token["goal"] != order:
        return "Fleet cannot prove this delivery is closed."
    if not _turn(order, state, attempt):
        return "Fleet could not confirm the worker’s final turn."
    try:
        record = delivery._read(token["id"], expected=token.get("terms_hash"),
                                envelope=True, publisher_status="completed")
        goal = lead_goal.read(lead)
        if (record["terms"]["project"] == project and record["terms"]["owner"] == lead
                and goal and goal["status"] == "done" and goal.get("proven") is True
                and goal["id"] == attempt.get("goal_run")
                and (lead_goal._belongs(record, goal) or token["id"] in goal["audits"])):
            return ""
    except (ValueError, OSError):
        pass
    return "Fleet could not confirm verified completion under this lead’s goal."


def report(project, lead, agents):
    """Retry only a contended read. No archive request is sent by this process."""
    for delay in (0.05, 0.15, 0.35):
        try:
            return _report(project, lead, agents)
        except delivery.Hold as error:
            if error.fact["reason"] != "ledger_busy":
                raise
        except sqlite3.OperationalError as error:
            if getattr(error, "sqlite_errorcode", None) not in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
                raise
        time.sleep(delay)
    return _report(project, lead, agents)


def _report(project, lead, agents):
    """Evaluate every attempt, including past work on a reused session, in one read transaction."""
    lead_goal._lead(lead)
    selected = {lead_goal._lead(agent): {} for agent in agents}
    delivery._require(selected and len(selected) == len(agents) and lead not in selected, "goal_invalid")
    held, assignments, reviewed = {}, set(), set()
    with delivery._snapshot(project) as db:
        tables = lead_goal._tables(db)
        delivery._require({"dispatch", "pins", "results", "reassessments", "slots", "supervised"} <= tables,
                          "ledger_unavailable")
        try:
            for order, raw in db.execute("SELECT goal,body FROM dispatch"):
                state = json.loads(raw)
                attempts = state["attempts"]
                delivery._require(isinstance(attempts, list), "ledger_unavailable")
                # A builder can owe follow-up even when its own result has settled.
                review = (state.get("delivery") or {}).get("review") or {}
                builder = review.get("builder")
                if builder in selected:
                    reviewed.add((builder, review["writer"]))
                    if not attempts:
                        held[builder] = "A related review is incomplete."
                for attempt in attempts:
                    worker = attempt.get("agent_id")
                    if worker in selected:
                        selected[worker][order] = None
                        if attempt.get("assignment_id"):
                            assignments.add((worker, attempt["assignment_id"]))
                    if worker in selected or builder in selected:
                        reason = _settled(db, tables, project, lead, order, state, attempt)
                        if worker in selected:
                            if reason:
                                held[worker] = reason
                            else:
                                selected[worker][order] = state["reply_proof"]["turn_id"]
                        if reason and builder in selected:
                            held[builder] = "A related review still needs reconciliation."
                for step in (state.get("recovery") or {}).get("attempts", []):
                    moved = step.get("switch", {}).get("target", {}).get("agent_id")
                    if moved in selected and order not in selected[moved]:
                        held[moved] = "Fleet could not confirm a provider handoff."
            for worker, _ in reviewed - assignments:
                held[worker] = "Fleet could not identify the reviewed assignment."
            if "provider_moves" in tables:
                for order, original, worker in db.execute("SELECT goal,original,worker FROM provider_moves"):
                    for agent in selected.keys() & {original, worker}:
                        if order not in selected[agent]:
                            held[agent] = "Fleet could not confirm a provider handoff."
            if "lead_follow" in tables:
                for order, owner, worker in db.execute("SELECT goal,lead,worker FROM lead_follow"):
                    if worker in selected and (owner != lead or order not in selected[worker]):
                        held[worker] = "Fleet could not reconcile the original assignment."
        except (KeyError, TypeError, AttributeError, IndexError, ValueError):
            raise ValueError("Fleet could not read the assignment history.") from None
    rows = []
    for agent, orders in selected.items():
        row = dict(id=agent, eligible=agent not in held, assigned=bool(orders), reason=held.get(agent, ""))
        if orders and row["eligible"]:
            row.update(settledOrders=list(orders), settledTurnIds=list(orders.values()))
        rows.append(row)
    return dict(status="ok", lead=lead, agents=rows)
