#![allow(dead_code, unreachable_pub)]

#[path = "../git_branch_support/mod.rs"]
mod fixture;

mod realm;

pub use fixture::*;
#[allow(unused_imports)]
pub use realm::*;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

pub fn commit_command(fixture: &Fixture, cwd: &Path, args: &[&str]) -> Command {
    let mut command = fixture.command(cwd);
    for name in [
        "KONTOR_AUTH",
        "KONTOR_STATE_ROOT",
        "KONTOR_ORCHESTRATION_SURFACE",
        "KONTOR_PROJECT_ID",
        "KONTOR_CONFIG_DIR",
        "GIT_SSH_COMMAND",
        "GIT_SSH",
        "ASMA_ORCHESTRATION_SURFACE",
        "ASMA_KONTOR_PROJECT_ID",
        "ASMA_STATE_ROOT",
        "ASMA_COMMIT_SUBJECT_MAX_LEN",
        "EXM_ORCHESTRATION_SURFACE",
        "EXM_KONTOR_PROJECT_ID",
        "EXM_PROJECT_ID",
        "EXM_STATE_ROOT",
    ] {
        command.env_remove(name);
    }
    command
        .arg("git")
        .arg("commit")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    command.args(args);
    command
}

pub fn commit(fixture: &Fixture, cwd: &Path, args: &[&str]) -> Output {
    commit_command(fixture, cwd, args).output().unwrap()
}

pub fn commit_command_with_path(
    fixture: &Fixture,
    cwd: &Path,
    wrapper_dir: &Path,
    args: &[&str],
) -> Command {
    let mut command = commit_command(fixture, cwd, args);
    command.env("PATH", path_with_wrapper(wrapper_dir));
    command
}

pub fn wait_for_child(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

pub fn index_bytes(repo: &Path) -> Option<Vec<u8>> {
    fs::read(git_path(repo, "index")).ok()
}

pub fn commit_with_env(
    fixture: &Fixture,
    cwd: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> Output {
    let mut command = commit_command(fixture, cwd, args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().unwrap()
}

pub fn plain_git_command(fixture: &Fixture, cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    clean_environment(&mut command);
    command
        .current_dir(cwd)
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .args(args);
    command
}

pub fn assert_clean(repo: &Path, label: &str) {
    let status = status(repo);
    assert!(
        status.is_empty(),
        "{label}: expected clean worktree: {status}"
    );
}

pub fn git_path(repo: &Path, name: &str) -> PathBuf {
    let value = git(repo, &["rev-parse", "--git-path", name]);
    let path = Path::new(&value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        repo.join(path)
    }
}

pub fn install_hook(repo: &Path, name: &str, body: &str) {
    let hooks = git_path(repo, "hooks");
    fs::create_dir_all(&hooks).unwrap();
    let path = hooks.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).unwrap();
}

pub fn commit_names(repo: &Path) -> Vec<Vec<u8>> {
    let output = git_output(
        repo,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            "-z",
            "HEAD",
        ],
    );
    assert!(output.status.success(), "diff-tree failed");
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

pub fn commit_name_strings(repo: &Path) -> Vec<String> {
    let mut names: Vec<String> = commit_names(repo)
        .into_iter()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .collect();
    names.sort();
    names
}

pub fn commit_message(repo: &Path) -> String {
    let output = git_output(repo, &["log", "-1", "--format=%B", "HEAD"]);
    assert!(output.status.success(), "git log failed");
    String::from_utf8_lossy(&output.stdout)
        .trim_end_matches('\n')
        .to_owned()
}

pub fn remote_ref(repo: &Path, reference: &str) -> Option<String> {
    let output = git_output(repo, &["rev-parse", "--verify", "--quiet", reference]);
    (output.status.success())
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn write_file(repo: &Path, relative: &str, content: &str) {
    let path = repo.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}
