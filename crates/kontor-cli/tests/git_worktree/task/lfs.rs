//! Exercise the real Git attribute stack. A fake LFS implementation records
//! every call, so absence of calls and the positive control are observable.
use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use super::{CONFIG, Case, git, result};

const FILTERS: &str = r#"[filter "lfs"]
    clean = git-lfs clean -- %f
    smudge = git-lfs smudge -- %f
    process = git-lfs filter-process
    required = true
"#;
const ACTIVE: &str = "* filter=lfs\n";
const INVALID: &str = "unqualified_lfs_attributes";
const SETTINGS: &str = "unsupported_git_execution_settings";

fn script(path: &Path, text: &str) {
    fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn setup(c: &Case) {
    let root = &c.p.root;
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(root.join(".gitconfig"), FILTERS).unwrap();
    script(
        &root.join("tools/git-lfs"),
        r#"echo invoked >> "$HOME/lfs-used"; exit 86"#,
    );
}

fn isolate(c: &Case, cmd: &mut Command) {
    let root = &c.p.root;
    let path = std::env::var_os("PATH").unwrap();
    let paths = std::iter::once(root.join("tools")).chain(std::env::split_paths(&path));
    cmd.env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("xdg"))
        .env("PATH", std::env::join_paths(paths).unwrap());
}

fn run(c: &Case, delegated: bool, mode: &str, code: i32) -> serde_json::Value {
    let request = c.command("operator", mode);
    let mut cmd = Command::new(request.get_program());
    if delegated {
        let policy =
            "  cli: {command: example, verbs: [git], operations: {git-task-integrate: kontor}}\n";
        fs::write(
            c.p.root.join("orchestration/orchestration.yml"),
            format!("{CONFIG}{policy}"),
        )
        .unwrap();
        let owner = File::open(c.git_dir()).unwrap();
        owner.try_lock().unwrap();
        cmd.current_dir(&c.p.target).stdin(owner);
    } else {
        cmd.current_dir(&c.p.root);
    }
    for (name, value) in request.get_envs() {
        if value.is_none() {
            cmd.env_remove(name);
        }
    }
    for arg in request.get_args() {
        if arg == "." {
            cmd.arg(&c.p.root);
        } else {
            cmd.arg(arg);
        }
    }
    isolate(c, &mut cmd);
    let output = cmd.output().unwrap();
    assert!(!c.p.root.join("lfs-used").exists(), "filter ran");
    result(output, code)
}

fn refused(c: &Case, rule: &str) {
    assert_eq!(run(c, false, "prepare", 2)["rule"], rule);
    assert!(!c.intent().exists());
    assert!(!c.git_dir().join("MERGE_HEAD").exists());
}

#[test]
fn real_filter_activation_reaches_the_sentinel_but_neither_writer_does() {
    let c = Case::new(false, false);
    setup(&c);
    fs::write(c.p.target.join(".gitattributes"), ACTIVE).unwrap();
    refused(&c, INVALID);
    assert_eq!(run(&c, true, "prepare", 2)["rule"], INVALID);
    assert!(!c.intent().exists());
    let mut probe = Command::new("git");
    isolate(&c, &mut probe);
    let out = probe
        .current_dir(&c.p.target)
        .args(["hash-object", "--path=tracked", "tracked"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(c.p.root.join("lfs-used").exists());
}

#[test]
fn exact_bindings_allow_check_and_preserve_pending_results() {
    for (delegated, conflict, controls) in [
        (false, false, None),
        (true, true, Some("*.txt text\n")),
        (true, false, None),
        (false, true, Some("*.txt text\n")),
    ] {
        let c = Case::with_attributes(false, conflict, controls);
        setup(&c);
        let index = c.git_dir().join("index");
        let before = fs::read(&index).unwrap();
        assert_eq!(run(&c, delegated, "check", 0)["body"]["result"], "eligible");
        assert_eq!(fs::read(&index).unwrap(), before);
        assert!(!c.intent().exists());
        let (exit, outcome) = if conflict {
            (4, "conflicts")
        } else {
            (0, "prepared")
        };
        assert_eq!(
            run(&c, delegated, "prepare", exit)["body"]["result"],
            outcome
        );
        assert_eq!(git(&c.p.target, &["rev-parse", "HEAD"]), c.head);
        assert_eq!(git(&c.p.target, &["rev-parse", "MERGE_HEAD"]), c.base);
        assert_eq!(
            run(&c, delegated, "prepare", 2)["rule"],
            "existing_git_operation"
        );
    }
}

#[test]
fn exact_bindings_never_admit_other_driver_filter_or_override() {
    let c = Case::new(false, false);
    setup(&c);
    for (name, value) in [
        ("filter.lfs.required", "true"),
        ("filter.lfs.other", "1"),
        ("filter.other.process", "git-lfs filter-process"),
        ("merge.ours.driver", "true extra"),
        ("merge.unknown.driver", "true"),
        ("attr.tree", "HEAD"),
    ] {
        git(&c.p.target, &["config", name, value]);
        refused(&c, SETTINGS);
        git(&c.p.target, &["config", "--unset", name]);
    }
    for settings in [
        FILTERS.replace("git-lfs clean", "other clean"),
        FILTERS.replace("required = true", "required = false"),
        FILTERS.replace("required = true", ""),
        FILTERS.replace("process = git-lfs filter-process", "process ="),
    ] {
        fs::write(c.p.root.join(".gitconfig"), settings).unwrap();
        refused(&c, SETTINGS);
    }
}

#[test]
fn controls_in_ignored_files_external_sources_and_symlinks_refuse() {
    let c = Case::new(false, false);
    setup(&c);
    fs::write(c.p.root.join(".git/info/exclude"), "excluded/\n").unwrap();
    for path in [
        c.p.target.join("excluded/.gitattributes"),
        c.p.target.join("untracked/.gitattributes"),
        c.p.root.join(".git/info/attributes"),
        c.p.root.join("xdg/git/attributes"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[attr]convert filter=lfs\n* convert\n").unwrap();
        refused(&c, INVALID);
        fs::remove_file(path).unwrap();
    }
    let path = c.p.target.join(".gitattributes");
    for data in ["# FILTER\n", "* -filter\n", "* text\0\n"] {
        fs::write(&path, data).unwrap();
        refused(&c, INVALID);
    }
    fs::remove_file(&path).unwrap();
    symlink(c.p.root.join("absent"), path).unwrap();
    refused(&c, INVALID);
}

#[test]
fn index_and_each_revision_must_prove_an_identical_safe_manifest() {
    let c = Case::new(false, false);
    fs::write(c.p.target.join(".gitattributes"), ACTIVE).unwrap();
    git(&c.p.target, &["add", "--", ".gitattributes"]);
    fs::remove_file(c.p.target.join(".gitattributes")).unwrap();
    setup(&c);
    refused(&c, INVALID);
    let c = Case::with_attributes(false, false, Some(ACTIVE));
    setup(&c);
    refused(&c, INVALID);
    let mut c = Case::new(false, false);
    fs::write(c.p.root.join(".gitattributes"), "*.txt text\n").unwrap();
    git(&c.p.root, &["add", "--", ".gitattributes"]);
    git(&c.p.root, &["commit", "-m", "changed controls"]);
    c.base = git(&c.p.root, &["rev-parse", "HEAD"]);
    git(
        &c.p.root,
        &["update-ref", "refs/remotes/origin/stable/v2", &c.base],
    );
    setup(&c);
    refused(&c, INVALID);
}

fn interrupt(c: &Case, body: &str) {
    let git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let binary = std::str::from_utf8(&git.stdout).unwrap().trim();
    assert!(Path::new(binary).is_absolute());
    script(
        &c.p.root.join("tools/git"),
        &format!("real='{binary}'\n{body}\nexec \"$real\" \"$@\""),
    );
}

#[test]
fn system_attributes_missing_capability_and_caller_redirects_refuse() {
    let c = Case::new(false, false);
    setup(&c);
    fs::write(c.p.root.join("system"), ACTIVE).unwrap();
    interrupt(
        &c,
        r#"if test "$3" = GIT_ATTR_SYSTEM; then echo "$HOME/system"; exit 0; fi"#,
    );
    refused(&c, INVALID);
    interrupt(&c, r#"if test "$3" = GIT_ATTR_SYSTEM; then exit 1; fi"#);
    refused(&c, INVALID);
    for key in ["GIT_CONFIG_COUNT", "GIT_ATTR_SOURCE", "GIT_ATTR_NOSYSTEM"] {
        let out = c
            .command("operator", "prepare")
            .env(key, "1")
            .output()
            .unwrap();
        assert_eq!(result(out, 2)["rule"], "transient_git_configuration");
    }
    assert!(!c.intent().exists());
}

#[test]
fn stale_controls_after_projection_do_not_start_merge_or_replay() {
    for change in [
        r#"echo "* filter=lfs" > "$HOME/.git/info/attributes""#,
        r#"echo "* text" > "$HOME/.git/info/attributes""#,
        r#"cp "$HOME/.git/info/attributes" "$HOME/next" && mv "$HOME/next" "$HOME/.git/info/attributes""#,
        r#""$real" config merge.ours.driver true"#,
    ] {
        let c = Case::new(false, false);
        setup(&c);
        fs::write(c.p.root.join(".git/info/attributes"), "*.txt text\n").unwrap();
        interrupt(
            &c,
            &format!(
                r#"if test "$2" = merge-tree; then "$real" "$@" || exit 1; {change}; exit 0; fi"#
            ),
        );
        assert_eq!(
            run(&c, false, "prepare", 2)["rule"],
            "integration_inputs_changed"
        );
        assert!(!c.git_dir().join("MERGE_HEAD").exists());
        assert_eq!(fs::read_to_string(c.intent()).unwrap().lines().count(), 1);
        assert!(!c.p.target.join("new").exists());
    }
}

#[test]
fn late_activation_after_merge_is_unconfirmed_and_preserves_actual_effect() {
    let c = Case::new(false, false);
    setup(&c);
    interrupt(
        &c,
        r#"if test "$2" = merge; then "$real" "$@" || exit 1; echo "* filter=lfs" > "$HOME/.git/info/attributes"; exit 0; fi"#,
    );
    let body = run(&c, true, "prepare", 4);
    assert_eq!(body["body"]["code"], "delivery_unconfirmed");
    assert_eq!(git(&c.p.target, &["rev-parse", "MERGE_HEAD"]), c.base);
    assert_eq!(fs::read_to_string(c.intent()).unwrap().lines().count(), 1);
    assert_eq!(run(&c, true, "prepare", 2)["rule"], INVALID);
    assert_eq!(
        fs::read_to_string(c.p.target.join("new")).unwrap(),
        "base\n"
    );
}

#[test]
fn a_future_checkout_path_cannot_supply_global_attributes() {
    let c = Case::new(false, false);
    setup(&c);
    let incoming = c.p.target.join("new");
    assert!(!incoming.exists());
    git(
        &c.p.target,
        &["config", "core.attributesFile", incoming.to_str().unwrap()],
    );
    refused(&c, INVALID);
    assert!(!incoming.exists());
}

#[test]
fn branch_only_and_base_only_controls_are_not_ignored() {
    for base_only in [false, true] {
        let mut c = Case::with_attributes(false, false, base_only.then_some(ACTIVE));
        if base_only {
            for path in [&c.p.root, &c.p.target] {
                git(path, &["rm", "--", ".gitattributes"]);
                git(path, &["commit", "-m", "drop attributes"]);
            }
            c.base = git(&c.p.root, &["rev-parse", "HEAD"]);
            git(
                &c.p.root,
                &["update-ref", "refs/remotes/origin/stable/v2", &c.base],
            );
        } else {
            fs::write(c.p.target.join(".gitattributes"), ACTIVE).unwrap();
            git(&c.p.target, &["add", "--", ".gitattributes"]);
            git(&c.p.target, &["commit", "-m", "new task attributes"]);
        }
        c.head = git(&c.p.target, &["rev-parse", "HEAD"]);
        git(
            &c.p.target,
            &[
                "update-ref",
                &format!("refs/remotes/origin/{}", super::BRANCH),
                &c.head,
            ],
        );
        setup(&c);
        refused(&c, INVALID);
    }
}

#[test]
fn only_proved_inactive_ours_preserves_real_conflicts() {
    for delegated in [false, true] {
        let c = Case::with_attributes(false, true, Some("*.log whitespace=-blank-at-eof\n"));
        setup(&c);
        git(&c.p.target, &["config", "merge.ours.driver", "true"]);
        let out = run(&c, delegated, "prepare", 4);
        assert_eq!(out["body"]["result"], "conflicts");
        assert_eq!(out["body"]["paths"], serde_json::json!(["tracked"]));
        assert_eq!(git(&c.p.target, &["show", ":2:tracked"]), "task");
        assert_eq!(git(&c.p.target, &["show", ":3:tracked"]), "base");
    }
}

#[test]
fn selected_ours_can_silently_resolve_a_real_conflict_and_must_not_run() {
    let c = Case::with_attributes(false, true, Some("* merge=ours\n"));
    setup(&c);
    git(&c.p.target, &["config", "merge.ours.driver", "true"]);
    refused(&c, INVALID);
    assert_eq!(run(&c, true, "prepare", 2)["rule"], INVALID);
    // Positive control only in the disposable fixture: Git now reports a
    // clean tree and keeps the task side, despite the conflicting edits.
    let projected = git(
        &c.p.target,
        &[
            "merge-tree",
            "--write-tree",
            "--no-messages",
            &c.head,
            &c.base,
        ],
    );
    assert_eq!(
        git(&c.p.target, &["show", &format!("{projected}:tracked")]),
        "task"
    );
    assert!(!c.intent().exists());
}

#[test]
fn secondary_driver_settings_or_any_merge_attribute_refuse() {
    let c = Case::new(false, true);
    git(&c.p.target, &["config", "merge.ours.driver", "true"]);
    setup(&c);
    for (name, value) in [
        ("merge.ours.driver", "true"),
        ("merge.ours.recursive", "text"),
        ("merge.default", "ours"),
        ("merge.other.driver", "true"),
        ("merge.ours.name", "ignored"),
        ("merge.renormalize", "true"),
    ] {
        git(&c.p.target, &["config", "--add", name, value]);
        refused(&c, SETTINGS);
        git(&c.p.target, &["config", "--unset-all", name]);
        git(&c.p.target, &["config", "merge.ours.driver", "true"]);
    }
    for data in [
        "* binary\n",
        "* -merge\n",
        "# MERGE\n",
        "[attr]convert merge=ours\n* convert\n",
    ] {
        fs::write(c.p.root.join(".git/info/attributes"), data).unwrap();
        refused(&c, INVALID);
    }
    fs::remove_file(c.p.root.join(".git/info/attributes")).unwrap();
    fs::remove_file(c.p.root.join(".gitconfig")).unwrap();
    refused(&c, SETTINGS);
}

#[test]
fn late_ours_activation_cannot_reach_a_merge() {
    let c = Case::new(false, true);
    setup(&c);
    git(&c.p.target, &["config", "merge.ours.driver", "true"]);
    interrupt(
        &c,
        r#"if test "$2" = merge-tree; then "$real" "$@"; code=$?; echo "* merge=ours" > "$HOME/.git/info/attributes"; exit $code; fi"#,
    );
    assert_eq!(
        run(&c, true, "prepare", 2)["rule"],
        "integration_inputs_changed"
    );
    assert!(!c.git_dir().join("MERGE_HEAD").exists());
    assert_eq!(fs::read_to_string(c.intent()).unwrap().lines().count(), 1);
}
