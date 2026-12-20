//! Task integration uses existing assigned checkouts, including ones created by a prior writer.
use super::{BRANCH, CONFIG, Project, git, init, result};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[path = "task/lfs.rs"]
mod lfs;
#[path = "task/stops.rs"]
mod stops;

const WRITER: &str = "  cli: {command: kontor, verbs: [git-task-integrate]}\n";

// Keep test Git discovery independent of any relative launcher path.
// The explicit negative cases exercise relative and empty entries separately.
fn fixture_path() -> std::ffi::OsString {
    let path = std::env::var_os("PATH").unwrap();
    std::env::join_paths(std::env::split_paths(&path).filter(|dir| dir.is_absolute())).unwrap()
}

struct Case {
    p: Project,
    head: String,
    base: String,
    module: bool,
}

impl Case {
    fn new(module: bool, conflict: bool) -> Self {
        Self::with_attributes(module, conflict, None)
    }

    fn with_attributes(module: bool, conflict: bool, controls: Option<&str>) -> Self {
        let mut p = Project::new();
        fs::write(
            p.root.join("orchestration/orchestration.yml"),
            format!("{CONFIG}{WRITER}"),
        )
        .unwrap();
        let (source, base_ref) = if module {
            p.target = p.root.join("trees/tasks/ice-9-second/api");
            let path = p.root.join("backend/api");
            init(&path, "server", "trunk");
            (path, "refs/remotes/origin/trunk")
        } else {
            (p.root.clone(), "refs/remotes/origin/stable/v2")
        };
        git(&source, &["config", "user.name", "Example"]);
        git(
            &source,
            &["config", "user.email", "example@example.invalid"],
        );
        if let Some(data) = controls {
            fs::write(source.join(".gitattributes"), data).unwrap();
            git(&source, &["add", "--", ".gitattributes"]);
            git(&source, &["commit", "-m", "shared attributes"]);
        }
        git(
            &source,
            &[
                "worktree",
                "add",
                "-b",
                BRANCH,
                p.target.to_str().unwrap(),
                "HEAD",
            ],
        );
        fs::write(p.target.join("tracked"), "task\n").unwrap();
        git(&p.target, &["commit", "-am", "task"]);
        let head = git(&p.target, &["rev-parse", "HEAD"]);
        git(
            &p.target,
            &[
                "update-ref",
                &format!("refs/remotes/origin/{BRANCH}"),
                &head,
            ],
        );
        git(
            &p.target,
            &["branch", &format!("--set-upstream-to=origin/{BRANCH}")],
        );
        let file = if conflict { "tracked" } else { "new" };
        fs::write(source.join(file), "base\n").unwrap();
        git(&source, &["add", "--", file]);
        git(&source, &["commit", "-m", "base"]);
        let base = git(&source, &["rev-parse", "HEAD"]);
        git(&source, &["update-ref", base_ref, &base]);
        Self {
            p,
            head,
            base,
            module,
        }
    }

    fn command(&self, tier: &str, mode: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kontor"));
        for (name, _) in std::env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                cmd.env_remove(name);
            }
        }
        cmd.current_dir(&self.p.root)
            .env("HOME", &self.p.root)
            .env("PATH", fixture_path())
            .env_remove("KONTOR_STATE_ROOT")
            .args([
                "--tier",
                tier,
                "git-task-integrate",
                "--config-dir",
                ".",
                "--project-root",
                ".",
                "--ticket",
                "ICE-9",
                "--target-branch",
                BRANCH,
                "--expected-head",
                &self.head,
                "--base-branch",
                if self.module { "trunk" } else { "stable/v2" },
                "--base-commit",
                &self.base,
                "--mode",
                mode,
            ]);
        if self.module {
            cmd.args([
                "--key-slug",
                "ice-9-second",
                "--module",
                "server",
                "--catalog",
                "catalog.yml",
            ]);
        }
        cmd
    }

    fn run(&self, code: i32) -> serde_json::Value {
        result(self.command("operator", "prepare").output().unwrap(), code)
    }

    fn git_dir(&self) -> PathBuf {
        git(&self.p.target, &["rev-parse", "--absolute-git-dir"]).into()
    }
    fn intent(&self) -> PathBuf {
        self.git_dir()
            .join(format!("kontor-integrate-{}", self.head))
    }
}

#[test]
fn check_is_read_only_and_prepare_never_commits_or_publishes() {
    let c = Case::new(false, false);
    let index = c.git_dir().join("index");
    let before = fs::read(&index).unwrap();
    assert_eq!(
        result(c.command("operator", "check").output().unwrap(), 0)["body"]["result"],
        "eligible"
    );
    assert_eq!(fs::read(&index).unwrap(), before);
    assert!(!c.intent().exists());
    let body = &c.run(0)["body"];
    assert_eq!(body["result"], "prepared");
    assert_eq!(body["base_commit"], c.base);
    assert_eq!(git(&c.p.target, &["rev-parse", "HEAD"]), c.head);
    assert_eq!(git(&c.p.target, &["rev-parse", "@{u}"]), c.head);
    assert_eq!(git(&c.p.target, &["rev-parse", "MERGE_HEAD"]), c.base);
    assert_eq!(
        git(&c.p.target, &["diff", "--cached", "--name-only"]),
        "new"
    );
    assert_eq!(
        fs::read_to_string(c.p.root.join("tracked")).unwrap(),
        "local changes"
    );
    assert_eq!(c.run(2)["rule"], "existing_git_operation");
    // A separate operator abort is not permission for an unattended retry.
    git(&c.p.target, &["merge", "--abort"]);
    assert_eq!(c.run(2)["rule"], "inspect_existing_integration_intent");
    assert!(!c.p.target.join("new").exists());
    assert_eq!(git(&c.p.target, &["rev-parse", "HEAD"]), c.head);
}

#[test]
fn real_module_conflict_preserves_manual_resolution_and_two_parents() {
    let c = Case::new(true, true);
    let body = &c.run(4)["body"];
    assert_eq!(body["result"], "conflicts", "{body}");
    assert_eq!(body["paths"], serde_json::json!(["tracked"]));
    assert_eq!(body["base_ref"], "refs/remotes/origin/trunk");
    assert!(
        fs::read_to_string(c.p.target.join("tracked"))
            .unwrap()
            .contains("<<<<<<<")
    );
    fs::write(c.p.target.join("tracked"), "resolved\n").unwrap();
    git(&c.p.target, &["add", "--", "tracked"]);
    assert_eq!(c.run(2)["rule"], "existing_git_operation");
    assert_eq!(git(&c.p.target, &["show", ":tracked"]), "resolved");
    // Simulate the independent writer's later checkpoint in the disposable repo.
    git(&c.p.target, &["commit", "-m", "manual checkpoint"]);
    assert_eq!(
        git(&c.p.target, &["show", "--no-patch", "--format=%P", "HEAD"]),
        format!("{} {}", c.head, c.base)
    );
}

#[test]
fn no_tier_or_unadopted_writer_fallback() {
    let c = Case::new(false, false);
    result(c.command("observer", "prepare").output().unwrap(), 3);
    for writer in [
        String::new(),
        WRITER.replace("kontor", "other"),
        WRITER.replace("git-task-integrate", "git"),
    ] {
        fs::write(
            c.p.root.join("orchestration/orchestration.yml"),
            format!("{CONFIG}{writer}"),
        )
        .unwrap();
        assert_eq!(c.run(2)["rule"], "project_writer_not_selected");
    }
    assert!(!c.intent().exists());
}

#[test]
fn refuse_dirty_untracked_ignored_pending_or_hidden_state_before_effect() {
    let c = Case::new(false, false);
    fs::write(c.p.root.join(".git/info/exclude"), "scratch\n").unwrap();
    for path in [
        c.p.target.join("tracked"),
        c.p.target.join("new"),
        c.p.target.join("scratch"),
    ] {
        fs::write(&path, "owned").unwrap();
        assert_eq!(c.run(2)["rule"], "task_checkout_dirty");
        assert_eq!(fs::read_to_string(&path).unwrap(), "owned");
        if path.ends_with("tracked") {
            fs::write(&path, "task\n").unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }
    }
    for marker in ["CHERRY_PICK_HEAD", "MERGE_MODE", "AUTO_MERGE"] {
        fs::write(c.git_dir().join(marker), &c.head).unwrap();
        assert_eq!(c.run(2)["rule"], "existing_git_operation");
        assert_eq!(
            fs::read_to_string(c.git_dir().join(marker)).unwrap(),
            c.head
        );
        fs::remove_file(c.git_dir().join(marker)).unwrap();
    }
    git(
        &c.p.target,
        &["update-index", "--assume-unchanged", "tracked"],
    );
    assert_eq!(c.run(2)["rule"], "unsupported_index_or_gitlink");
    assert!(!c.intent().exists());
}

#[test]
fn configured_driver_is_never_overridden_or_run() {
    let c = Case::new(false, true);
    for name in [
        "merge.ours.driver",
        "filter.example.process",
        "rerere.enabled",
        "core.fsmonitor",
    ] {
        git(&c.p.target, &["config", name, "touch ran"]);
        assert_eq!(c.run(2)["rule"], "unsupported_git_execution_settings");
        assert!(!c.p.target.join("ran").exists());
        git(&c.p.target, &["config", "--unset", name]);
    }
    assert!(!c.intent().exists());
}

#[test]
fn stale_or_symbolic_pins_and_detached_or_duplicate_owners_are_refused() {
    let mut c = Case::new(false, false);
    let actual = std::mem::replace(&mut c.base, c.p.pin.clone());
    assert_eq!(c.run(2)["rule"], "pinned_refs_mismatch");
    c.base = actual;
    let base = "refs/remotes/origin/stable/v2";
    git(&c.p.target, &["symbolic-ref", base, "refs/heads/source"]);
    assert_eq!(c.run(2)["rule"], "pinned_refs_mismatch");
    git(&c.p.target, &["symbolic-ref", "--delete", base]);
    git(&c.p.target, &["update-ref", base, &c.base]);
    git(&c.p.target, &["branch", "--unset-upstream"]);
    assert_eq!(c.run(2)["rule"], "ambiguous_task_upstream");
    git(
        &c.p.target,
        &["branch", &format!("--set-upstream-to=origin/{BRANCH}")],
    );
    git(
        &c.p.root,
        &["worktree", "lock", c.p.target.to_str().unwrap()],
    );
    assert_eq!(c.run(2)["rule"], "ambiguous_checkout_owner");
    git(
        &c.p.root,
        &["worktree", "unlock", c.p.target.to_str().unwrap()],
    );
    git(
        &c.p.root,
        &["worktree", "add", "--force", "duplicate", BRANCH],
    );
    assert_eq!(c.run(2)["rule"], "ambiguous_checkout_owner");
    git(&c.p.target, &["switch", "--detach"]);
    assert_eq!(c.run(2)["rule"], "git_read_refused");
    assert!(!c.intent().exists());
}

#[test]
fn no_replay_after_lost_receipt_and_no_op_for_ancestor() {
    let c = Case::new(false, false);
    fs::write(c.intent(), "pending").unwrap();
    assert_eq!(c.run(2)["rule"], "inspect_existing_integration_intent");
    assert!(!c.git_dir().join("MERGE_HEAD").exists());
    assert_eq!(fs::read(c.intent()).unwrap(), b"pending");
    let mut c = Case::new(false, false);
    c.base = c.p.pin.clone();
    git(
        &c.p.target,
        &["update-ref", "refs/remotes/origin/stable/v2", &c.base],
    );
    assert_eq!(c.run(0)["body"]["result"], "current");
    assert!(!c.intent().exists());
}

#[test]
fn simultaneous_preparations_dispatch_once() {
    let c = Case::new(false, false);
    let attempts: Vec<_> = (0..3)
        .map(|_| {
            c.command("operator", "prepare")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut started = 0;
    for child in attempts {
        let out = child.wait_with_output().unwrap();
        let code = out.status.code().unwrap();
        assert!(matches!(code, 0 | 2));
        if result(out, code)["body"]["result"] == "prepared" {
            started += 1;
        }
    }
    assert_eq!(started, 1);
    assert_eq!(fs::read_to_string(c.intent()).unwrap().lines().count(), 2);
}

#[test]
fn exact_branch_head_and_named_base_must_match_existing_assignment() {
    let c = Case::new(false, false);
    let invoke = |from: &str, to: &str| {
        let original = c.command("operator", "prepare");
        let mut cmd = Command::new(original.get_program());
        cmd.current_dir(&c.p.root)
            .env("HOME", &c.p.root)
            .env("PATH", fixture_path());
        for (name, value) in original.get_envs() {
            if value.is_none() {
                cmd.env_remove(name);
            }
        }
        for value in original.get_args() {
            if value == from {
                cmd.arg(to);
            } else {
                cmd.arg(value);
            }
        }
        result(cmd.output().unwrap(), 2)
    };
    assert_eq!(invoke("ICE-9", "ICE-1")["rule"], "task_branch_mismatch");
    assert_eq!(
        invoke("stable/v2", "trunk")["rule"],
        "task_base_branch_mismatch"
    );
    assert_eq!(
        invoke(&c.head, &c.base)["rule"],
        "worktree_readback_mismatch"
    );
    assert_eq!(
        invoke(BRANCH, "stable/v2")["rule"]
            .as_str()
            .unwrap()
            .split(':')
            .next(),
        Some("branch_type_unknown")
    );
    assert_eq!(
        invoke(BRANCH, "fix/ICE-9-other")["rule"],
        "worktree_readback_mismatch"
    );
    assert_eq!(
        result(
            c.command("operator", "prepare")
                .args(["--key-slug", "ice-9-../other"])
                .output()
                .unwrap(),
            2
        )["rule"],
        "invalid_task_placement"
    );
    assert!(!c.intent().exists());
}

fn interrupted(c: &Case, script: &str, exit: i32) -> serde_json::Value {
    use std::os::unix::fs::PermissionsExt;
    let dir = c.p.root.join("fixture");
    fs::create_dir(&dir).unwrap();
    let hook = dir.join("git");
    fs::write(
        &hook,
        format!("#!/bin/sh\nPATH=$REAL_PATH\nexport PATH\n{script}\nexec git \"$@\"\n"),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    let path = fixture_path();
    result(
        c.command("operator", "prepare")
            .env("REAL_PATH", path)
            .env("PATH", dir)
            .env("INTENT", c.intent())
            .env("PAST", &c.p.pin)
            .env("SELECTED", c.p.root.join("orchestration/orchestration.yml"))
            .output()
            .unwrap(),
        exit,
    )
}

#[test]
fn moving_base_and_writer_revocation_after_intent_stop_before_merge() {
    for change in [
        r#"git update-ref refs/remotes/origin/stable/v2 "$PAST""#,
        r#"echo 'schema_version: 0' > "$SELECTED""#,
    ] {
        let c = Case::new(false, false);
        let hook = format!(r#"if test "$2" = merge-base && test -f "$INTENT"; then {change}; fi"#);
        let response = interrupted(&c, &hook, 2);
        assert_not_started(&c, &response, "integration_inputs_changed");
    }
}

#[test]
fn lost_merge_result_preserves_git_effect_and_blocks_replay() {
    let c = Case::new(false, false);
    let hook = r#"if test "$2" = merge; then git "$@"; exit 79; fi"#;
    assert_eq!(
        interrupted(&c, hook, 4)["body"]["code"],
        "delivery_unconfirmed"
    );
    assert_eq!(git(&c.p.target, &["rev-parse", "MERGE_HEAD"]), c.base);
    assert_eq!(c.run(2)["rule"], "existing_git_operation");
    assert_eq!(fs::read_to_string(c.intent()).unwrap().lines().count(), 1);
}

#[test]
fn delegated_mode_rejects_a_caller_flag_unlocked_or_wrong_directory() {
    let c = Case::new(false, false);
    let cli = "  cli: {command: example, verbs: [git], operations: {git-task-integrate: kontor}}\n";
    fs::write(
        c.p.root.join("orchestration/orchestration.yml"),
        format!("{CONFIG}{cli}"),
    )
    .unwrap();
    let attempt = |input: Stdio| {
        let request = c.command("operator", "prepare");
        let mut cmd = Command::new(request.get_program());
        cmd.current_dir(&c.p.target)
            .env("HOME", &c.p.root)
            .env("PATH", fixture_path())
            .stdin(input);
        for (name, value) in request.get_envs() {
            if value.is_none() {
                cmd.env_remove(name);
            }
        }
        for value in request.get_args() {
            if value == "." {
                cmd.arg(&c.p.root);
            } else {
                cmd.arg(value);
            }
        }
        assert_eq!(
            result(cmd.output().unwrap(), 2)["rule"],
            "project_cli_admission_required"
        );
        assert!(!c.intent().exists());
    };
    attempt(Stdio::null());
    attempt(fs::File::open(c.git_dir()).unwrap().into());
    let wrong = fs::File::open(&c.p.root).unwrap();
    wrong.try_lock().unwrap();
    attempt(wrong.into());
    let owner = fs::File::open(c.git_dir()).unwrap();
    owner.try_lock().unwrap();
    attempt(fs::File::open(c.git_dir()).unwrap().into());
}

#[test]
fn executable_reference_hooks_are_refused_before_any_write() {
    use std::os::unix::fs::PermissionsExt;
    let c = Case::new(false, false);
    let path = c.p.root.join(".git/hooks/reference-transaction");
    fs::write(&path, "#!/bin/sh\ntouch ran\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(c.run(2)["rule"], "unsupported_git_hook");
    assert!(!c.intent().exists());
    assert!(!c.p.target.join("ran").exists());
}

#[test]
fn nested_or_tracked_assignments_leave_parent_deletions_untouched() {
    let c = Case::new(false, false);
    git(c.p.target.parent().unwrap(), &["init"]);
    assert_eq!(c.run(2)["rule"], "nested_worktree_parent");
    assert!(!c.intent().exists());
    for staged in [false, true] {
        let c = Case::new(false, false);
        let relative = c.p.target.strip_prefix(&c.p.root).unwrap().join("new");
        let entry = format!(
            "100644,{},{}",
            git(&c.p.root, &["rev-parse", "HEAD:new"]),
            relative.display()
        );
        git(&c.p.root, &["update-index", "--add", "--cacheinfo", &entry]);
        git(&c.p.root, &["commit", "-m", "parent path"]);
        if staged {
            git(
                &c.p.root,
                &["update-index", "--force-remove", relative.to_str().unwrap()],
            );
        }
        assert_eq!(c.run(2)["rule"], "tracked_worktree_target");
        assert!(!c.p.target.join("new").exists());
        assert!(!c.intent().exists());
    }
}

#[test]
fn unexpected_staged_edits_preserved_as_unconfirmed() {
    let c = Case::new(false, false);
    let hook = r#"if test "$2" = merge; then git "$@" && echo concurrent > extra && git add extra; exit $?; fi"#;
    assert_eq!(
        interrupted(&c, hook, 4)["body"]["code"],
        "delivery_unconfirmed"
    );
    assert_eq!(git(&c.p.target, &["show", ":extra"]), "concurrent");
    assert_eq!(fs::read_to_string(c.intent()).unwrap().lines().count(), 1);
}

#[test]
fn fast_forward_only_policy_still_applies() {
    let c = Case::new(false, false);
    git(&c.p.target, &["config", "merge.ff", "only"]);
    assert_eq!(c.run(2)["rule"], "unsupported_git_execution_settings");
    assert!(!c.intent().exists());
}

#[test]
fn task_contents_cannot_select_the_writer_through_a_link() {
    let c = Case::new(false, false);
    let entry = c.p.root.join("orchestration/orchestration.yml");
    let moved = c.p.target.join("policy.yml");
    fs::rename(&entry, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &entry).unwrap();
    assert_eq!(c.run(2)["rule"], "settings_inside_task");
    assert!(!c.intent().exists());
}

fn assert_not_started(c: &Case, response: &serde_json::Value, rule: &str) {
    assert_eq!(response["status"], 400, "{response}");
    let body = &response["body"];
    assert_eq!(body["code"], "invalid_request");
    assert_eq!(body["rule"], rule);
    assert_eq!(body["result"], "not_started");
    assert_eq!(body["intent_recorded"], true);
    let log = fs::read_to_string(c.intent()).unwrap();
    let records: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["result"], "pending");
    assert_eq!(records[1], *body);
    for key in [
        "head_commit",
        "base_commit",
        "branch",
        "destination",
        "config_dir",
        "project",
        "repository_alias",
    ] {
        assert_eq!(records[0][key], records[1][key]);
    }
    assert!(!c.git_dir().join("MERGE_HEAD").exists());
    assert_eq!(git(&c.p.target, &["rev-parse", "HEAD"]), c.head);
}

#[test]
fn missing_projection_capability_leaves_no_intent() {
    let c = Case::new(false, false);
    let hook = r#"if test "$2" = merge-tree; then exit 129; fi"#;
    assert_eq!(interrupted(&c, hook, 2)["rule"], "projection_unavailable");
    assert!(!c.intent().exists());
    assert!(!c.git_dir().join("MERGE_HEAD").exists());
    assert_eq!(c.run(0)["body"]["result"], "prepared");
}

#[test]
fn projection_refusal_can_be_reconciled_by_owner_without_replaying_unknown_work() {
    let c = Case::new(false, false);
    let hook = r#"if test "$2" = merge-tree && test "$5" != --stdin; then exit 1; fi"#;
    assert_not_started(&c, &interrupted(&c, hook, 2), "projection_unavailable");
    assert_eq!(c.run(2)["rule"], "inspect_existing_integration_intent");
    let archive = c.git_dir().join("reconciled-attempt");
    let owner = fs::File::open(c.git_dir()).unwrap();
    owner.try_lock().unwrap();
    fs::rename(c.intent(), &archive).unwrap();
    assert_eq!(c.run(2)["rule"], "task_checkout_busy");
    drop(owner);
    assert_eq!(c.run(0)["body"]["result"], "prepared");
    assert_eq!(fs::read_to_string(archive).unwrap().lines().count(), 2);
}

#[test]
fn changed_or_replaced_intent_prevents_dispatch_and_preserves_other_writes() {
    for change in [
        r#"mv "$INTENT" "$INTENT.old"; echo other > "$INTENT""#,
        r#"echo other > "$INTENT""#,
    ] {
        let c = Case::new(false, false);
        let hook =
            format!(r#"if test "$2" = merge-tree && test "$5" != --stdin; then {change}; fi"#);
        let out = interrupted(&c, &hook, 4);
        assert_eq!(out["body"]["code"], "delivery_unconfirmed");
        assert_eq!(out["body"]["rule"], "integration_intent_changed");
        assert_eq!(fs::read(c.intent()).unwrap(), b"other\n");
        assert!(!c.git_dir().join("MERGE_HEAD").exists());
        assert_eq!(c.run(2)["rule"], "inspect_existing_integration_intent");
    }
}

#[test]
fn incomplete_intent_can_never_authorize_a_merge() {
    let c = Case::new(false, false);
    let request = c.command("operator", "prepare");
    let mut cmd = Command::new("sh");
    cmd.current_dir(&c.p.root)
        .args(["-c", r#"umask 0777; exec "$@""#, "fixture"])
        .arg(request.get_program())
        .args(request.get_args());
    for (key, value) in request.get_envs() {
        if let Some(value) = value {
            cmd.env(key, value);
        } else {
            cmd.env_remove(key);
        }
    }
    let out = result(cmd.output().unwrap(), 4);
    assert_eq!(out["body"]["code"], "delivery_unconfirmed");
    assert_eq!(out["body"]["rule"], "integration_intent_not_saved");
    assert_eq!(fs::metadata(c.intent()).unwrap().len(), 0);
    assert!(!c.git_dir().join("MERGE_HEAD").exists());
    assert_eq!(c.run(2)["rule"], "inspect_existing_integration_intent");
}

#[test]
fn receipt_cannot_overwrite_another_owner_after_merge() {
    let c = Case::new(false, false);
    let hook = r#"if test "$2" = merge; then git "$@" || exit 1; mv "$INTENT" "$INTENT.old"; echo owner > "$INTENT"; exit 0; fi"#;
    let out = interrupted(&c, hook, 4);
    assert_eq!(out["body"]["code"], "delivery_unconfirmed");
    assert_eq!(out["body"]["rule"], "integration_receipt_not_saved");
    assert_eq!(fs::read(c.intent()).unwrap(), b"owner\n");
    assert_eq!(git(&c.p.target, &["rev-parse", "MERGE_HEAD"]), c.base);
    assert_eq!(c.run(2)["rule"], "existing_git_operation");
}

#[test]
fn no_relative_git_lookup_in_task_content() {
    let c = Case::new(false, false);
    for path in [".:/usr/bin", "/usr/bin:", "bin:/usr/bin"] {
        let out = result(
            c.command("operator", "prepare")
                .env("PATH", path)
                .output()
                .unwrap(),
            2,
        );
        assert_eq!(out["rule"], "relative_git_search_path");
        assert!(!c.intent().exists());
    }
}

#[test]
fn builtin_union_cannot_hide_a_conflict_even_without_filter_bindings() {
    for attributes in [
        "* merge=union\n",
        "[attr]join merge=union\ntracked join\n",
        "* merge=custom\n",
    ] {
        let c = Case::with_attributes(false, true, Some(attributes));
        for mode in ["check", "prepare"] {
            let refused = result(c.command("operator", mode).output().unwrap(), 2);
            assert_eq!(refused["rule"], "unsupported_merge_attribute");
            assert!(!c.intent().exists());
            assert!(!c.git_dir().join("MERGE_HEAD").exists());
            assert_eq!(fs::read(c.p.target.join("tracked")).unwrap(), b"task\n");
        }
    }
    let c = Case::with_attributes(false, true, Some("* merge=text\n"));
    assert_eq!(c.run(4)["body"]["result"], "conflicts");
}

#[test]
fn incoming_or_external_union_is_ineligible_without_a_driver() {
    for external in [false, true] {
        let mut c = Case::new(false, true);
        let rule = "tracked merge=union\n";
        if external {
            fs::write(c.p.root.join(".git/info/attributes"), rule).unwrap();
        } else {
            fs::write(c.p.root.join(".gitattributes"), rule).unwrap();
            git(&c.p.root, &["add", "--", ".gitattributes"]);
            git(&c.p.root, &["commit", "-m", "incoming policy"]);
            c.base = git(&c.p.root, &["rev-parse", "HEAD"]);
            git(
                &c.p.root,
                &["update-ref", "refs/remotes/origin/stable/v2", &c.base],
            );
        }
        assert_eq!(c.run(2)["rule"], "unsupported_merge_attribute");
        assert!(!c.intent().exists());
        assert!(!c.git_dir().join("MERGE_HEAD").exists());
    }
}
