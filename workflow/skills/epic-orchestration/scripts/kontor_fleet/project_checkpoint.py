"""Bind a procedural Direct journal to its selected project and retained profile."""

import re
from pathlib import Path

from . import direct, tracking, tpm_supervision as owner
from .project import ENTRY, Project, _private, _regular, _yaml


class Scope:
    def __init__(self, config: Path, epic: str):
        self.epic = owner.tracker_key(epic)
        self.project = Project(config, create_state=False)
        self.folder = self.project.state / "checkpoints" / self.epic

    def profile(self, pin: Path):
        values = direct._mapping(_yaml(_regular(pin / ENTRY)).get("project"))
        tracker = direct._mapping(values.get("tracker"))
        key = values.get("key")
        if not key or tracker.get("project_key") != key:
            raise ValueError("Inconsistent tracker project.")
        try:
            pattern = re.compile(tracker.get("key_pattern"))
        except (re.error, TypeError) as exc:
            raise ValueError("Invalid tracker key pattern.") from exc

        def check(value):
            name = owner.tracker_key(value)
            if name.partition("-")[0] != key or not pattern.fullmatch(name):
                raise ValueError("Tracker key outside the selected project.")

        check(self.epic)
        profile = direct._reference(pin, values.get("supervision"))
        version = _yaml(_regular(profile)).get("schema_version")
        if type(version) is not int or version != 1:
            raise ValueError("Unsupported supervision profile.")
        return profile, check

    def bind(self, request):
        request.state = str(self.folder)
        request.epic = self.epic
        self.project._profile()
        if request.command == "init":
            if not self.folder.exists():
                # Check only the enrolled key here. A malformed old profile
                # must not prevent selection of its corrected successor.
                pin = self.project.selected()
                values = direct._mapping(_yaml(_regular(pin / ENTRY)).get("project"))
                if self.epic.partition("-")[0] != values.get("key"):
                    raise ValueError("Tracker key outside the selected project.")
            self.folder.parent.mkdir(mode=0o700, exist_ok=True)
        _private(self.folder.parent)

    def select(self, request, apply):
        """A refused checkpoint must never change the fleet for other work."""
        result = None

        def admit(pin):
            nonlocal result
            profile, _ = self.profile(pin)
            request.profile = str(profile)
            request.profile_sha256 = owner.digest(_regular(profile))
            if self.project.retained(pin.name) != pin:
                raise ValueError("Checkpoint profile changed during selection.")
            result = apply()

        try:
            self.project.current(force=True, before_select=admit)
        except (OSError, UnicodeError, tracking.SelectionPublished):
            if result is None:
                raise
            # The owner journal already committed. A selector write can fail
            # on either side of replacement. Never log or replay a refusal.
            return dict(result, project_selection="unconfirmed", delivery_effects_allowed=False)
        if result is None:
            raise ValueError("Missing checkpoint publication.")
        return result

    def verify(self, root, request):
        """Return true only when a new profile must be selected under the writer lock."""
        if request.command == "init":
            state = owner.pending_initial(root)
            if state is None:
                return True
        else:
            state, _ = owner._read_checkpoint_history(root)
        if state["epic"] != self.epic:
            raise ValueError("Checkpoint belongs to another epic.")
        saved = Path(state["bindings"]["profile"])
        history = (
            self.project.tracker()._root()
            if self.project._profile()["source"] == "tracked"
            else self.project.history
        )
        relative = saved.relative_to(history)
        if len(relative.parts) < 2:
            raise ValueError("Missing profile in snapshot.")
        pin = self.project.retained(relative.parts[0])
        profile, check = self.profile(pin)
        if (
            profile != saved
            or owner.digest(_regular(profile)) != state["bindings"]["profile_sha256"]
        ):
            raise ValueError("Checkpoint policy changed.")
        request.check_task = check
        if request.command in {"init", "rebind"}:
            if owner.identity(request.owner, request.session) != state["owner"]:
                raise ValueError("foreign owner cannot modify this checkpoint")
            if request.command == "rebind" and request.event_id not in state["events"]:
                if request.expected_revision != state["revision"]:
                    raise ValueError("stale expected revision")
                return True
            request.profile = str(profile)
            request.profile_sha256 = state["bindings"]["profile_sha256"]
        return False
