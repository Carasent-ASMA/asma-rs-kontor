//! Safety tests: catalog data, foreign paths, remote names and hook env.

#[path = "git_workspace_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

use support::*;

fn write_catalog(fixture: &Fixture, lines: &str) {
    write_file(
        &fixture.root.join("modules.yml"),
        &format!("version: 1\ndefaults:\n  branch: master\nmodules:\n{lines}"),
    );
}

#[test]
fn catalog_paths_urls_and_branches_are_data_and_cannot_run_git_options() {
    let fixture = Fixture::new(&[]);
    let marker = fixture.temp.path().join("injected-marker");
    let outside = fixture.temp.path().join("outside");
    write_catalog(
        &fixture,
        &format!(
            "  - path: ../outside\n    url: /nonexistent/one.git\n  - path: shared/--upload-pack=touch\n    url: /nonexistent/two.git\n  - path: shared/ext\n    url: \"ext::sh -c 'echo pwn > {}'\"\n",
            marker.display()
        ),
    );
    let log = fixture.temp.path().join("git-log");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_LOG", &log)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root)
        .arg("--dry-run");
    let dry = command.output().unwrap();
    let dry_text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{dry_text}");
    assert!(
        dry_text.contains("skip         ../outside: unsafe module path"),
        "{dry_text}"
    );
    assert!(
        dry_text.contains("skip         shared/--upload-pack=touch: unsafe module path"),
        "{dry_text}"
    );
    assert!(dry_text.contains("clone        shared/ext"), "{dry_text}");
    assert!(!outside.exists());
    assert!(!marker.exists());

    let mut real = Command::new(binary());
    fixture.isolated(&mut real);
    fixture.with_path(&mut real, &fake);
    real.current_dir(&fixture.root)
        .env("FAKE_LOG", &log)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = real.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Sync failed (1/3)"), "{text}");
    assert!(text.contains("shared/ext: unsafe module address"), "{text}");
    assert!(!marker.exists(), "ext:: address executed a shell command");
    assert!(!outside.exists());
    let calls = fs::read_to_string(&log).unwrap_or_default();
    for call in calls.lines() {
        assert!(!call.contains("--upload-pack"), "{call}");
        assert!(!call.contains("clone"), "{call}");
        assert!(!call.contains("outside"), "{call}");
    }
    assert!(temp_dirs(&fixture.root).is_empty());

    write_catalog(
        &fixture,
        "  - path: shared/bad\n    url: /nonexistent/bad.git\n    branch: --upload-pack=evil\n",
    );
    let bad_branch = fixture.run_top(&["--dry-run"]);
    let text = combined(&bad_branch);
    assert_eq!(bad_branch.status.code(), Some(1), "{text}");
    assert!(
        text.contains("module 1.branch must be a valid Git branch name"),
        "{text}"
    );
}

fn temp_dirs(root: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    for base in [root.to_path_buf(), root.join("shared")] {
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".kontor-sync-")
                {
                    found.push(entry.path().display().to_string());
                }
            }
        }
    }
    found
}

#[test]
fn symlink_modules_are_never_followed_or_reset_and_root_stays_unchanged() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    fs::remove_dir_all(&one).unwrap();

    let outside = fixture.temp.path().join("outside-repo");
    install_repo(&outside, false, "master");
    add_seed_commit(&outside);
    write_file(&outside.join("keep.txt"), "outside\n");
    git(&outside, &["add", "keep.txt"]);
    git(&outside, &["commit", "-qm", "outside"]);
    let outside_head = git(&outside, &["rev-parse", "HEAD"]);
    let outside_status = git(&outside, &["status", "--porcelain"]);
    symlink(&outside, &one).unwrap();

    write_file(&fixture.root.join("root-keep.txt"), "root\n");
    git(&fixture.root, &["add", "root-keep.txt"]);
    let root_status = git(&fixture.root, &["status", "--porcelain"]);
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);

    let log = fixture.temp.path().join("symlink-git-log");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
exec @REAL_GIT@ "$@"
"#,
    );
    for args in [
        vec!["sync", "--force-drop"],
        vec!["git", "--repo", "shared/one", "pull"],
        vec!["git", "--repo", "shared/one", "prune-branches"],
        vec!["git", "--repo", "shared/one", "verify-pointers"],
        vec!["git", "--repo", "shared/one", "sync-check", "--no-fetch"],
    ] {
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        fixture.with_path(&mut command, &fake);
        command.current_dir(&fixture.root).env("FAKE_LOG", &log);
        if args[0] == "sync" {
            command
                .arg("sync")
                .arg("--config-dir")
                .arg(&fixture.config)
                .arg("--project-root")
                .arg(&fixture.root)
                .args(&args[1..]);
        } else {
            command
                .args(&args)
                .arg("--config-dir")
                .arg(&fixture.config)
                .arg("--project-root")
                .arg(&fixture.root);
        }
        let _ = command.output().unwrap();
        assert_eq!(git(&outside, &["rev-parse", "HEAD"]), outside_head);
        assert_eq!(git(&outside, &["status", "--porcelain"]), outside_status);
        assert_eq!(
            fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "outside\n"
        );
        assert!(fs::symlink_metadata(&one).unwrap().file_type().is_symlink());
        assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
        assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);
    }
    assert_eq!(
        git(&fixture.root, &["diff", "--cached", "--name-only"]),
        "root-keep.txt"
    );
    let calls = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        calls.is_empty(),
        "commands ran Git for a symlink module: {calls}"
    );
}

#[test]
fn remote_and_branch_arguments_cannot_inject_git_options() {
    let fixture = Fixture::new(&["shared/one"]);
    for args in [
        vec!["--repo", "shared/one", "prune-branches", "--remote=-x"],
        vec![
            "--repo",
            "shared/one",
            "verify-pointers",
            "--remote=--upload-pack=evil",
        ],
        vec!["--repo", "shared/one", "verify-pointers", "--branch=-x"],
        vec!["--repo", "shared/one", "sync-check", "--remote=-x"],
    ] {
        let output = fixture.git(&args);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {text}");
        assert!(text.contains("invalid Git"), "{args:?}: {text}");
    }
}

#[test]
fn hooks_do_not_receive_jira_environment() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let hook_env = fixture.temp.path().join("hook-env");
    let hook = one.join(".git/hooks/post-merge");
    write_file(
        &hook,
        &format!("#!/bin/sh\nenv > '{}'\n", hook_env.display()),
    );
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt as _;
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();
    fixture.advance_origin("shared/one", "next\n");

    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    command
        .current_dir(&fixture.root)
        .env("JIRA_EMAIL", "person@example.invalid")
        .env("JIRA_API_TOKEN", "jira-secret")
        .env("JIRA_CUSTOM_LOGIN", "jira-other")
        .env("KONTOR_TEST_KEEP", "kept")
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let env = fs::read_to_string(&hook_env).expect("post-merge hook ran");
    assert!(
        env.lines().any(|line| line == "KONTOR_TEST_KEEP=kept"),
        "{env}"
    );
    assert!(
        env.lines().any(|line| line == "GIT_TERMINAL_PROMPT=0"),
        "{env}"
    );
    for leaked in ["JIRA_", "jira-secret", "jira-other"] {
        assert!(
            !env.contains(leaked),
            "{leaked} leaked into hook env:\n{env}"
        );
    }
}

#[test]
fn hooks_receive_git_service_tokens() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let hook_env = fixture.temp.path().join("hook-env");
    let hook = one.join(".git/hooks/post-merge");
    write_file(
        &hook,
        &format!("#!/bin/sh\nenv > '{}'\n", hook_env.display()),
    );
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt as _;
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();
    fixture.advance_origin("shared/one", "next\n");

    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    command
        .current_dir(&fixture.root)
        .env("GH_TOKEN", "gh-secret")
        .env("GITHUB_TOKEN", "github-secret")
        .env("NPM_TOKEN", "npm-secret")
        .env("KONTOR_AUTH", "seat-token")
        .env("KONTOR_TEST_KEEP", "kept")
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let env = fs::read_to_string(&hook_env).expect("post-merge hook ran");
    for expected in [
        "GH_TOKEN=gh-secret",
        "GITHUB_TOKEN=github-secret",
        "NPM_TOKEN=npm-secret",
        "KONTOR_AUTH=seat-token",
        "KONTOR_TEST_KEEP=kept",
    ] {
        assert!(
            env.lines().any(|line| line == expected),
            "{expected} did not reach hook env:\n{env}"
        );
    }
}

#[test]
fn git_init_warnings_and_force_drop_do_not_run_protected_git_state() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    fs::remove_dir_all(&one).unwrap();
    fs::create_dir_all(&one).unwrap();
    write_file(&fixture.root.join("root-untracked.txt"), "keep\n");
    let root_status = git(&fixture.root, &["status", "--porcelain"]);
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);
    let output = fixture.git(&["init", "--force-drop", "--no-recursive"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("--no-recursive is a no-op: the catalog has no nested modules"),
        "{text}"
    );
    assert!(
        !text.contains("[force-drop: discard local changes]"),
        "{text}"
    );
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);
    assert!(fixture.root.join("root-untracked.txt").exists());
    assert_eq!(git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
}

#[test]
fn new_workspace_source_files_do_not_name_one_project() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/git");
    let needle: String = ['a', 's', 'm', 'a'].iter().collect();
    for name in [
        "completion.rs",
        "pointer_fix.rs",
        "pointer_targets.rs",
        "pointer_tracker.rs",
        "pointers.rs",
        "prune.rs",
        "prune_refs.rs",
        "pull.rs",
        "sync.rs",
        "sync_clone.rs",
        "sync_exec.rs",
        "sync_lock.rs",
        "synccheck.rs",
        "workspace.rs",
    ] {
        let text = fs::read_to_string(root.join(name)).unwrap();
        assert!(
            !text.to_lowercase().contains(&needle),
            "{name} names one product or project"
        );
    }
}

#[test]
fn nested_folder_is_not_its_own_checkout_for_workspace_commands() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);
    let root_status = git(&fixture.root, &["status", "--porcelain"]);
    std::fs::remove_dir_all(&one).unwrap();
    std::fs::create_dir_all(&one).unwrap();
    write_file(&one.join("child.txt"), "child\n");

    let dry = fixture.run_top(&["--dry-run"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip         shared/one: path is owned by another repository"),
        "{text}"
    );

    let pulled = fixture.git(&["--repo", "shared/one", "pull"]);
    let text = combined(&pulled);
    assert_ne!(pulled.status.code(), Some(0), "{text}");
    assert!(text.contains("not a standalone git checkout"), "{text}");

    let pruned = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&pruned);
    assert_eq!(pruned.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Failed for shared/one: not a standalone git checkout"),
        "{text}"
    );

    let verified = fixture.git(&["--repo", "shared/one", "verify-pointers", "--no-fetch"]);
    let text = combined(&verified);
    assert_eq!(verified.status.code(), Some(1), "{text}");
    assert!(
        text.contains("not a module checkout; run `kontor sync`"),
        "{text}"
    );

    let checked = fixture.git(&["--repo", "shared/one", "sync-check", "--no-fetch"]);
    let text = combined(&checked);
    assert_eq!(checked.status.code(), Some(1), "{text}");
    assert!(text.contains("not a standalone git checkout"), "{text}");

    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);
    assert_eq!(
        fs::read_to_string(one.join("child.txt")).unwrap(),
        "child\n"
    );
}
