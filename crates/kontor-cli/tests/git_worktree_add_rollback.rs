//! Failed and interrupted `kontor worktree add` rolls back folder and branch.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use support::*;

fn wt(fixture: &Fixture, cwd: &Path, args: &[&str]) -> Output {
    let mut command = fixture.command(cwd);
    if let Some(site) = fixture.site.as_deref() {
        fixture.with_jira(&mut command, site);
    }
    command
        .arg("worktree")
        .args(args)
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .output()
        .unwrap()
}

fn layout_fixture(layout: ModuleLayout, entries: &[&str], site: &str) -> Fixture {
    match layout {
        ModuleLayout::InFolder => Fixture::new_with_site(entries, Some(site)),
        ModuleLayout::ExternalGitDir => Fixture::new_submodule_layout(entries, Some(site)),
        ModuleLayout::SeparateGitDir => Fixture::new_separate_git_dir_layout(entries, Some(site)),
    }
}

fn git_path(repo: &Path, name: &str) -> PathBuf {
    let value = git(repo, &["rev-parse", "--git-path", name]);
    let path = Path::new(&value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        repo.join(path)
    }
}

fn server_with_101() -> JiraServer {
    JiraServer::start(vec![
        jira_issue(
            101,
            "EXM-101",
            "Bug",
            "Fix the login crash",
            "2026-01-03T10:00:00.000Z",
            &["backend"],
        ),
        jira_issue(
            102,
            "EXM-102",
            "Story",
            "Add login tests",
            "2026-01-04T10:00:00.000Z",
            &[],
        ),
    ])
}

#[test]
fn add_failure_and_interrupt_roll_back_folder_and_branch() {
    let server = server_with_101();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &server.url);
    let module = fixture.module("shared/one");
    let hook = git_path(&module, "hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\nprintf 'hook\\n' > untracked-hook.txt\nexit 1\n",
    )
    .unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        files_snapshot(&fixture.root),
        git(&module, &["worktree", "list", "--porcelain"]),
    );
    let output = wt(
        &fixture,
        &module,
        &["add", "EXM-101", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(!fixture.root.join(".worktrees").exists(), "{text}");
    assert_eq!(
        git(&module, &["worktree", "list", "--porcelain"]),
        before.5,
        "failed add left a registered worktree: {text}"
    );
    assert!(
        git_try(
            &module,
            &[
                "rev-parse",
                "--verify",
                "refs/heads/fix/EXM-101-fix-the-login-crash"
            ]
        )
        .status
        .code()
            != Some(0)
    );
    assert_eq!(branch(&module), before.0);
    assert_eq!(files_snapshot(&fixture.root), before.4);
    assert_eq!(head(&module), before.1);
    assert_eq!(status(&module), before.2);
    assert_eq!(index_state(&module), before.3);
    assert_eq!(
        git(&module, &["worktree", "list", "--porcelain"]),
        before.5,
        "failed add left a registered worktree"
    );
    fs::remove_file(&hook).unwrap();

    // Ctrl+C while Jira is waiting.
    let slow_server = server_with_101();
    slow_server.set_delay(Duration::from_secs(5));
    let slow_fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &slow_server.url);
    let slow_module = slow_fixture.module("shared/one");
    let stdout = slow_fixture.temp.path().join("jira-int.out");
    let stderr = slow_fixture.temp.path().join("jira-int.err");
    let mut command = slow_fixture.command(&slow_module);
    slow_fixture.with_jira(&mut command, &slow_server.url);
    command
        .arg("worktree")
        .args(["add", "EXM-101", "--mod", "shared/one"])
        .arg("--config-dir")
        .arg(&slow_fixture.config)
        .arg("--project-root")
        .arg(&slow_fixture.root);
    let mut child = spawn_with_files(command, &stdout, &stderr);
    let deadline = std::time::Instant::now() + START_LIMIT;
    while slow_server.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !slow_server.requests().is_empty(),
        "Jira request never arrived"
    );
    send_int(child.id());
    let started = std::time::Instant::now();
    let status_code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "process did not stop"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        status_code,
        Some(130),
        "{}",
        fs::read_to_string(&stderr).unwrap()
    );
    assert!(!slow_fixture.root.join(".worktrees").exists());
    assert_eq!(branch(&slow_module), "master");
}

#[test]
fn add_interrupt_during_worktree_creation_rolls_back_folder_and_branch() {
    let server = server_with_101();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &server.url);
    let module = fixture.module("shared/one");
    let hook = git_path(&module, "hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\nprintf started > \"$KONTOR_TEST_MARK\"\nsleep 2\nexit 0\n",
    )
    .unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        files_snapshot(&fixture.root),
        refs_snapshot(&module),
        git(&module, &["worktree", "list", "--porcelain"]),
    );
    let marker = fixture.temp.path().join("hook-started");
    let stdout = fixture.temp.path().join("add-int.out");
    let stderr = fixture.temp.path().join("add-int.err");
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("KONTOR_TEST_MARK", &marker)
        .arg("worktree")
        .args(["add", "EXM-101", "--mod", "shared/one"])
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let mut child = spawn_with_files(command, &stdout, &stderr);
    let deadline = std::time::Instant::now() + START_LIMIT;
    while !marker.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(marker.exists(), "post-checkout hook never started");
    send_int(child.id());
    let started = std::time::Instant::now();
    let status_code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "process did not stop"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        status_code,
        Some(130),
        "{}",
        fs::read_to_string(&stderr).unwrap()
    );
    assert!(
        fs::read_to_string(&stderr)
            .unwrap()
            .contains("Worktree creation interrupted"),
        "{}",
        fs::read_to_string(&stderr).unwrap()
    );
    assert!(!fixture.root.join(".worktrees").exists());
    assert!(
        git_try(
            &module,
            &[
                "rev-parse",
                "--verify",
                "refs/heads/fix/EXM-101-fix-the-login-crash"
            ]
        )
        .status
        .code()
            != Some(0)
    );
    assert_eq!(branch(&module), before.0);
    assert_eq!(head(&module), before.1);
    assert_eq!(status(&module), before.2);
    assert_eq!(index_state(&module), before.3);
    assert_eq!(files_snapshot(&fixture.root), before.4);
    assert_eq!(refs_snapshot(&module), before.5);
    assert_eq!(git(&module, &["worktree", "list", "--porcelain"]), before.6);
}
