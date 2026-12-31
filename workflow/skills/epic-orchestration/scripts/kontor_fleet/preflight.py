"""Observe the saved route and optional placement without opening a writer."""

from __future__ import annotations

import re
import sqlite3
from collections.abc import Callable, Mapping
from pathlib import Path

from . import direct, guidance

_READ_ERRORS = (OSError, KeyError, ValueError, sqlite3.Error, direct.yaml.YAMLError)


def _held(condition: str, reason: str) -> direct.Document:
    return dict(status="held", owner="delivery_lead", condition=condition, reason=reason)


def _workflow(pair: Path) -> Mapping[str, object]:
    from .reconciliation import workflow

    fields = guidance._fields(pair, {"task_catalog", "installed_catalog", "installed_revision"})
    task, installed = Path(fields["task_catalog"]), Path(fields["installed_catalog"])
    revision = fields["installed_revision"]
    if not task.is_absolute() or not installed.is_absolute() or not re.fullmatch("[a-f0-9]{40}", revision):
        raise ValueError("Expected absolute worktree paths and a full revision.")
    return workflow(task, installed, revision)


def _role(pin: Path, binding: str, assignment: Path | None) -> str | None:
    """Validate the same role and order boundaries without preparing a prompt."""
    if assignment is None:
        if not guidance._delivery_configured(pin):
            return None
        return direct._name(guidance._configured_role(pin, {"binding_key": binding}))
    fields = guidance._fields(assignment, guidance._ASSIGNMENT)
    role, brief = fields["role"], fields["brief"]
    scope = {"binding_key": binding, "role": role}
    if not guidance._reader(pin, scope, brief):
        guidance._bound_role(pin, scope)
        if not guidance._order_header(role, brief, project_key=guidance._project_key(pin)):
            raise ValueError("Expected a writer order for this project.")
    return role


def inspect(
    selected: Callable[[], Path],
    host: Path,
    binding: str,
    unavailable: tuple[str, ...],
    excluded: tuple[str, ...],
    assignment: Path | None,
    placement: Path | None,
    workflow_pair: Path | None,
) -> direct.Document:
    """Use the existing selector. No refresh, guidance, activation or dispatch."""
    answer: direct.Document = dict(operation="preflight", status="ready", proposal_only=True,
                                   native_actuation_authorized=False)
    if workflow_pair is not None:
        try:
            workflow = _workflow(workflow_pair)
        except _READ_ERRORS:
            workflow = _held("valid_workflow_pair", "Check the catalog paths and installed revision.")
        answer["workflow"] = workflow
        if workflow.get("status") != "ready":
            answer["status"] = "held"
    try:
        pin = selected()
    except _READ_ERRORS:
        return {**answer, **_held("saved_selection", "Verify the existing project selection.")}
    if placement is not None:
        from .delivery import preflight

        if assignment is None:
            raise ValueError("--placement requires --assignment")
        try:
            facts = preflight(pin, binding, assignment, placement)
        except _READ_ERRORS:
            facts = _held("valid_placement", "Reconcile placement and delivery evidence.")
        answer["placement"] = facts
        if facts.get("status") != "ready":
            answer["status"] = "held"
    try:
        answer["role"] = _role(pin, binding, assignment)
    except _READ_ERRORS:
        return {**answer, **_held("matching_role", "Verify the assignment and configured role binding.")}
    try:
        route = direct.resolve_direct(
            pin, host, binding, unavailable_accounts=unavailable, excluded_vendors=excluded
        )
    except direct.DirectRouteError as error:
        return {**answer, **_held("eligible_route", str(error))}
    try:
        if pin != selected() or answer["role"] != _role(pin, binding, assignment):
            return {**answer, **_held("stable_selection", "The saved selection or role changed.")}
    except _READ_ERRORS:
        return {**answer, **_held("stable_selection", "Verify the saved selection and role.")}
    # Retain independent placement diagnostics even when the host has no route.
    if placement is not None and (facts.get("remaining", {}).get("enforcement") == "provider_route"
                                  or answer["role"] in ("QA", "AUD")):
        try:
            facts = preflight(pin, binding, assignment, placement, route=route)
        except _READ_ERRORS:
            facts = _held("valid_placement", "Reconcile placement and delivery evidence.")
        answer["placement"] = facts
        if facts.get("status") != "ready":
            answer["status"] = "held"
    answer["route"] = route
    return answer
