"""Publication boundaries for an enrolled lead. The caller supplies the actual GitHub head or installed tree."""
import hashlib
import json
import os
import re
import subprocess
from pathlib import Path

from . import delivery as d, direct, guidance, lead_goal as g, reconciliation


def _plugin(directory, *, source=None, revision=None, manifest=None):
    source = source or os.environ.get("KONTOR_RELEASE_SOURCE") or directory
    root = Path(directory).resolve(strict=True)
    def git(*args):
        return reconciliation._git(source, *args)
    try:
        revision = revision or os.environ.get("KONTOR_RELEASE_REVISION") or git("rev-parse", "HEAD").decode().strip()
        d._require(re.fullmatch("[a-f0-9]{40}", revision), "goal_invalid")
        title = git("show", "-s", "--format=%s", revision).decode().strip()
        prefix = "apps/paseo-plugin/"
        listing = git("ls-tree", "-r", "--full-tree", "-z", revision, "--", ":(top)apps/paseo-plugin")
        files = {}
        for entry in listing.decode().split("\0"):
            if entry:
                meta, name = entry.split("\t", 1)
                mode, kind, blob = meta.split()
                d._require(name.startswith(prefix) and kind == "blob" and mode in ("100644", "100755"), "checkout_changed")
                files[name[len(prefix):]] = blob, mode
        d._require("scripts/install.mjs" in files, "checkout_changed")
        if manifest is not None:
            d._require(manifest["paths"] == len(files)
                       and manifest["installed_content_paths"] == [[k, files[k][0]] for k in sorted(files)]
                       and manifest["plugin_tree"] == git("rev-parse", revision + ":apps/paseo-plugin").decode().strip(),
                       "target_changed")
        observed = set()
        for base, dirs, names in os.walk(root):
            if Path(base) == root and "node_modules" in dirs:
                d._require(not (root / "node_modules").is_symlink(), "checkout_changed")
                dirs.remove("node_modules")
            d._require(not any((Path(base) / name).is_symlink() for name in dirs), "checkout_changed")
            for name in names:
                path = Path(base) / name
                key = path.relative_to(root).as_posix()
                d._require(key in files and not path.is_symlink() and path.is_file(), "checkout_changed")
                data = path.read_bytes()
                d._require(hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest() == files[key][0]
                           and bool(path.stat().st_mode & 0o111) == (files[key][1] == "100755"), "checkout_changed")
                observed.add(key)
        d._require(observed == files.keys(), "checkout_changed")
        return title, revision, Path(git("rev-parse", "--show-toplevel").decode().strip())
    except (subprocess.SubprocessError, OSError) as error:
        raise g._hold("checkout_changed", "Set KONTOR_RELEASE_SOURCE and KONTOR_RELEASE_REVISION to the reviewed checkout and commit.") from error


def _physical_plugin(path):
    """Honor the home .local mount, while checking every component below it."""
    local = Path.home() / ".local"
    d._require(path.is_absolute() and ".." not in path.parts, "target_changed")
    if path.is_relative_to(local):
        path = local.resolve(strict=True) / path.relative_to(local)
    d._require(path.resolve(strict=True) == path, "target_changed")
    return path


def _running_plugin():
    rows = direct._query(["paseo", "plugin", "ls", "--json"])
    current, = [row for row in rows if row["id"] == "kontor"]
    d._require(current["status"] == "running" and not current.get("error"), "target_changed")
    return _physical_plugin(Path(current["path"]))


def installed(source, revision, running):
    """Check the active installation, never a lead-supplied stage or version string."""
    root = _running_plugin()
    d._require(root.parts[-2:] == ("apps", "paseo-plugin")
               and running == dict(path=running["path"], revision=revision, status="running")
               and _physical_plugin(Path(running["path"])) == root, "target_changed")
    path = root.parents[1] / "RELEASE.json"
    receipt, digest = guidance._json(path)
    d._require(receipt["released"] is True and receipt["installed_content_commit"] == receipt["commit"] == revision,
               "target_changed")
    _plugin(root, source=source, revision=revision, manifest=receipt)
    d._require(_running_plugin() == root and guidance._json(path)[1] == digest, "target_changed")
    return digest


def check(supervisor, title, revision, plugin=None, *, repository=None, source=None):
    if plugin:
        title, revision, actual = _plugin(plugin)
        d._require(not source or Path(source).resolve(strict=True) == actual, "repository_mismatch")
        source = actual
    lead = g._lead()
    ticket = re.match(r"^([A-Za-z0-9][A-Za-z0-9._-]*-[1-9]\d*)(?:\s|:|$)", (title or "").strip())
    task = ticket and ticket[1]
    if not task:
        raise g._hold("outside_goal", "Identify the reviewed ticket at the start of the change title.")
    try:
        goal = g.read(lead)
    except FileNotFoundError:
        goal = None
    if not goal:
        # A worker or another chat may not publish an enrolled ticket as free-form work.
        with d._reader(g._project(supervisor), False) as db:
            identity, _ = d._enrolled(db, g._project(supervisor), "", task)
            d._require(not identity, "outside_goal")
            for path in d._folder().glob("?" * 64 + ".json"):
                record = d._raw(path.stem)
                d._require(task not in record["terms"].get("tasks", {})
                           and task not in record.get("lifecycle", {}).get("planned", {})
                           and task not in record.get("lifecycle", {}).get("before", []), "outside_goal")
        return dict(status="unmanaged", revision=revision,
                    **({"repository": repository} if repository else {}))
    if goal["status"] == "done":
        raise g._hold("goal_done", "This Goal is closed. Free discussion remains available. "
                      "Start a new approved Goal and plan before publishing new work.")
    try:
        receipts = json.loads(os.environ.get("KONTOR_RELEASE_CHECKS", "[]"))
        if not isinstance(receipts, list) or not receipts or not all(isinstance(x, str) and x for x in receipts):
            raise ValueError
    except ValueError:
        raise g._hold("check_unproven", "Set KONTOR_RELEASE_CHECKS to a JSON list of independent review receipt paths.") from None
    result = g.release_check(supervisor, task, revision, receipts, g.THIS_MAC if plugin else None,
                             repository=repository, source=source)
    if plugin:
        result["dependencies"] = "Not verified here. Check installed packages against the release lockfile separately."
    return result
