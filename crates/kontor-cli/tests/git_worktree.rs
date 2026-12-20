//! Real local Git, disposable projects and no network. No publication operations.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

#[path = "git_worktree/task.rs"]
mod task;

const CONFIG: &str = "schema_version: 1
project:
  key: ICE
  tracker: {project_key: ICE}
  forge: {kind: github, base_branch: stable/v2, repositories: [example/ice, example/server]}
  resource_roots: {modules: example/ice}
  worktree_layout: 'trees/tasks/<key-slug>/<module>'
  check_runs: [ice/build]
  branch:
    types: [fix, docs]
    pattern: '^(fix|docs)/ICE-<number>-<slug>$'
    commit_pattern: '^ICE-<number> <summary>$'
";
const BRANCH: &str = "fix/ICE-9-retry";
const CATALOG: &str = "version: 1
modules:
 - path: backend/api
   branch: trunk
   url: git@github.com:example/server.git
";

fn git(root: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            cmd.env_remove(key);
        }
    }
    let output = cmd
        .env("HOME", root)
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn init(repo: &Path, name: &str, base: &str) -> String {
    fs::create_dir_all(repo).unwrap();
    git(repo, &["init", "--initial-branch", "source"]);
    git(
        repo,
        &[
            "remote",
            "add",
            "origin",
            &format!("https://github.com/example/{name}.git"),
        ],
    );
    fs::write(repo.join("tracked"), "initial").unwrap();
    git(repo, &["add", "tracked"]);
    git(
        repo,
        &[
            "-c",
            "user.name=Example",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "initial",
        ],
    );
    let pin = git(repo, &["rev-parse", "HEAD"]);
    git(
        repo,
        &["update-ref", &format!("refs/remotes/origin/{base}"), &pin],
    );
    fs::write(repo.join("tracked"), "local changes").unwrap();
    pin
}

struct Project {
    _temp: TempDir,
    root: PathBuf,
    target: PathBuf,
    pin: String,
}

impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project root");
        let pin = init(&root, "ice", "stable/v2");
        fs::create_dir(root.join("orchestration")).unwrap();
        fs::write(root.join("orchestration/orchestration.yml"), CONFIG).unwrap();
        fs::write(root.join("catalog.yml"), CATALOG).unwrap();
        let target = root.join("trees/tasks/ice-9/ice");
        Self {
            _temp: temp,
            root,
            target,
            pin,
        }
    }

    fn command(&self, tier: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kontor"));
        cmd.env("HOME", &self.root)
            .env_remove("KONTOR_STATE_ROOT")
            .env("GIT_DIR", self.root.join("foreign"))
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "remote.origin.url")
            .env("GIT_CONFIG_VALUE_0", "private-marker")
            .current_dir(&self.root)
            .args([
                "--tier",
                tier,
                "git-worktree-add",
                "--config-dir",
                ".",
                "--project-root",
                ".",
                "--ticket",
                "ICE-9",
                "--branch-type",
                "fix",
                "--summary",
                "Retry",
                "--base-commit",
                &self.pin,
            ]);
        cmd
    }

    fn add(&self, code: i32) -> Value {
        result(self.command("operator").output().unwrap(), code)
    }
}

fn result(out: Output, code: i32) -> Value {
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("private-marker"));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private-marker"));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    if code == 0 {
        assert_eq!(value["body"]["publication_authority"], false);
        assert_eq!(value["body"]["tracker_verified"], false);
    }
    value
}

#[test]
fn isolated_checkout_replays_only_verified_receipts_without_overwriting_changes() {
    let p = Project::new();
    result(p.command("observer").output().unwrap(), 3);
    assert!(!p.root.join("trees").exists());
    let created = p.add(0);
    assert_eq!(created["body"]["result"], "created");
    assert_eq!(created["body"]["head_commit"], p.pin);
    assert_eq!(git(&p.target, &["branch", "--show-current"]), BRANCH);
    assert_eq!(
        fs::read_to_string(p.target.join("tracked")).unwrap(),
        "initial"
    );
    fs::write(p.target.join("tracked"), "work in progress").unwrap();
    let retry = p.add(0);
    assert_eq!(retry["body"]["result"], "existing");
    assert_eq!(retry["body"]["intent"], created["body"]["intent"]);
    assert_eq!(
        fs::read_to_string(p.target.join("tracked")).unwrap(),
        "work in progress"
    );
    assert_eq!(git(&p.root, &["branch", "--show-current"]), "source");
    assert_eq!(
        fs::read_to_string(p.root.join("tracked")).unwrap(),
        "local changes"
    );
    git(&p.target, &["switch", "--detach"]);
    assert_eq!(p.add(4)["body"]["code"], "delivery_unconfirmed");
    assert_eq!(
        fs::read_to_string(p.target.join("tracked")).unwrap(),
        "work in progress"
    );
}

#[test]
fn existing_branch_or_unowned_directory_is_never_adopted() {
    for name in ["refs/heads/", "refs/remotes/other/"] {
        let p = Project::new();
        git(&p.root, &["update-ref", &format!("{name}{BRANCH}"), &p.pin]);
        assert_eq!(p.add(2)["rule"], "branch_already_exists");
        assert!(!p.target.exists());
    }
    let p = Project::new();
    fs::create_dir_all(&p.target).unwrap();
    assert_eq!(p.add(2)["rule"], "worktree_already_exists");
    assert_eq!(fs::read_dir(&p.target).unwrap().count(), 0);
    assert_eq!(git(&p.root, &["branch", "--list", BRANCH]), "");
}

#[test]
fn wrong_origin_or_pinned_ref_never_starts_git_worktree_add() {
    let mut p = Project::new();
    p.pin = "a".repeat(40);
    assert_eq!(p.add(2)["rule"], "base_commit_mismatch");
    git(
        &p.root,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/other/ice.git",
        ],
    );
    assert_eq!(p.add(2)["rule"], "repository_origin_mismatch");
    assert!(!p.root.join("trees").exists());
    assert_eq!(git(&p.root, &["branch", "--list", BRANCH]), "");
}

#[test]
fn module_uses_declared_checkout_name_own_source_and_base_ref() {
    let mut p = Project::new();
    let module = p.root.join("backend/api");
    p.pin = init(&module, "server", "trunk");
    let call = || {
        p.command("operator")
            .args(["--module", "server", "--catalog", "catalog.yml"])
            .output()
            .unwrap()
    };
    fs::write(
        p.root.join("catalog.yml"),
        CATALOG.replace("example/server", "other/server"),
    )
    .unwrap();
    assert_eq!(result(call(), 2)["rule"], "repository_origin_mismatch");
    fs::write(p.root.join("catalog.yml"), CATALOG).unwrap();
    let created = result(call(), 0);
    assert_eq!(created["body"]["base_ref"], "refs/remotes/origin/trunk");
    let target = p.target.with_file_name("api");
    assert_eq!(git(&target, &["branch", "--show-current"]), BRANCH);
    assert_eq!(git(&p.root, &["branch", "--list", BRANCH]), "");
    assert_eq!(result(call(), 0)["body"]["result"], "existing");
}

#[test]
fn symlink_and_nested_repository_boundaries_are_protected() {
    let p = Project::new();
    let elsewhere = tempfile::tempdir().unwrap();
    symlink(elsewhere.path(), p.root.join("trees")).unwrap();
    assert_eq!(p.add(2)["rule"], "unsafe_worktree_parent");
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    let p = Project::new();
    fs::create_dir_all(p.root.join("trees/.git")).unwrap();
    assert_eq!(p.add(2)["rule"], "nested_worktree_parent");
    assert!(!p.root.join("trees/tasks").exists());
}

#[test]
fn failed_checkout_hook_is_visible_and_does_not_run_twice() {
    let p = Project::new();
    let hook = p.root.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        "#!/bin/sh\necho hook >> ran\necho private-marker >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(p.add(4)["body"]["code"], "delivery_unconfirmed");
    assert_eq!(p.add(4)["body"]["code"], "delivery_unconfirmed");
    assert_eq!(fs::read_to_string(p.target.join("ran")).unwrap(), "hook\n");
}

#[test]
fn tracked_deletions_and_undeclared_module_repositories_are_protected() {
    let p = Project::new();
    fs::create_dir_all(p.target.parent().unwrap()).unwrap();
    fs::write(&p.target, "owned").unwrap();
    git(&p.root, &["add", "--", "trees"]);
    fs::remove_file(&p.target).unwrap();
    assert_eq!(p.add(2)["rule"], "tracked_worktree_target");
    assert!(!p.target.exists());
    let mut p = Project::new();
    p.pin = init(&p.root.join("backend/api"), "server", "trunk");
    fs::write(
        p.root.join("orchestration/orchestration.yml"),
        CONFIG.replace(", example/server", ""),
    )
    .unwrap();
    let out = p
        .command("operator")
        .args(["--module", "server", "--catalog", "catalog.yml"])
        .output()
        .unwrap();
    assert_eq!(result(out, 2)["rule"], "unlisted_repository");
    assert!(!p.root.join("trees").exists());
}

#[test]
fn simultaneous_creators_dispatch_once() {
    let p = Project::new();
    let attempts: Vec<_> = (0..4)
        .map(|_| {
            p.command("operator")
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut created = 0;
    for child in attempts {
        let output = child.wait_with_output().unwrap();
        let code = output.status.code().unwrap();
        assert!(matches!(code, 0 | 2 | 4));
        let response = result(output, code);
        if response["body"]["result"] == "created" {
            created += 1;
        }
    }
    assert_eq!(created, 1);
    assert_eq!(p.add(0)["body"]["result"], "existing");
    assert_eq!(
        git(&p.root, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        2
    );
}
