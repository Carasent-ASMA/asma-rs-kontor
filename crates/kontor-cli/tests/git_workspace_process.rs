//! Process safety tests: Ctrl+C, failed clones and concurrent sessions.

#[path = "git_workspace_support/mod.rs"]
mod support;

use std::fs;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use support::*;

fn temp_staging(root: &std::path::Path) -> Vec<String> {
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

fn wait_for_file(path: &std::path::Path, timeout: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if path.exists() {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

fn process_alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[test]
fn ctrl_c_stops_clone_process_group_and_leaves_no_partial_folder() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    fs::remove_dir_all(&one).unwrap();
    let started_file = fixture.temp.path().join("clone-started");
    let sleep_file = fixture.temp.path().join("clone-sleep-pid");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
is_clone=0
dest=""
for a in "$@"; do
  if [ "$a" = "clone" ]; then is_clone=1; fi
  dest="$a"
done
if [ "$is_clone" = "1" ]; then
  mkdir -p "$dest"
  echo partial > "$dest/partial.txt"
  echo $$ > "$FAKE_STARTED"
  sleep 30 &
  echo $! > "$FAKE_SLEEP"
  wait
  exit 1
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_STARTED", &started_file)
        .env("FAKE_SLEEP", &sleep_file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let mut child = command.spawn().expect("spawn kontor");
    assert!(
        wait_for_file(&started_file, Duration::from_secs(8)),
        "clone did not start"
    );
    assert!(
        wait_for_file(&sleep_file, Duration::from_secs(8)),
        "clone child did not start"
    );
    let clone_pid = fs::read_to_string(&started_file).unwrap().trim().to_owned();
    let sleep_pid = fs::read_to_string(&sleep_file).unwrap().trim().to_owned();
    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("send SIGINT");
    assert!(kill.success());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "kontor did not exit after Ctrl+C"
        );
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(status.code(), Some(130));
    assert!(!one.exists(), "partial clone was left at the module path");
    assert!(
        temp_staging(&fixture.root).is_empty(),
        "staging folder left behind"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while (process_alive(&clone_pid) || process_alive(&sleep_pid)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(!process_alive(&clone_pid), "clone process still alive");
    assert!(
        !process_alive(&sleep_pid),
        "clone child process still alive"
    );
}

#[test]
fn failed_clone_removes_partial_staging_and_reports_failure() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    fs::remove_dir_all(&one).unwrap();
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
is_clone=0
dest=""
for a in "$@"; do
  if [ "$a" = "clone" ]; then is_clone=1; fi
  dest="$a"
done
if [ "$is_clone" = "1" ]; then
  mkdir -p "$dest"
  echo partial > "$dest/partial.txt"
  echo "fatal: repository not found" >&2
  exit 128
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Sync failed (1/1)"), "{text}");
    assert!(
        text.contains("shared/one: fatal: repository not found"),
        "{text}"
    );
    assert!(!one.exists());
    assert!(temp_staging(&fixture.root).is_empty());
}

#[test]
fn clone_retries_transient_failure_with_fresh_staging_folder() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    fs::remove_dir_all(&one).unwrap();
    let count = fixture.temp.path().join("clone-count");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
is_clone=0
dest=""
for a in "$@"; do
  if [ "$a" = "clone" ]; then is_clone=1; fi
  dest="$a"
done
if [ "$is_clone" = "1" ]; then
  n=0
  if [ -f "$FAKE_COUNT" ]; then n=$(cat "$FAKE_COUNT"); fi
  n=$((n + 1))
  echo "$n" > "$FAKE_COUNT"
  if [ "$n" -le 3 ]; then
    mkdir -p "$dest"
    echo partial > "$dest/partial.txt"
    echo "fatal: connection closed by remote host" >&2
    exit 128
  fi
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_COUNT", &count)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(fs::read_to_string(&count).unwrap().trim(), "4");
    assert_eq!(git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
    assert!(temp_staging(&fixture.root).is_empty());
}

#[test]
fn concurrent_local_commit_before_merge_is_preserved() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let base_head = git(&one, &["rev-parse", "HEAD"]);
    let origin_head = fixture.advance_origin("shared/one", "next\n");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
triggers=0
prev=""
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "merge" ] || [ "$a" = "reset" ]; then triggers=1; fi
  prev="$a"
done
if [ "$triggers" = "1" ] && [ -n "$repo" ] && [ ! -f "$repo/concurrent.txt" ]; then
  echo concurrent > "$repo/concurrent.txt"
  @REAL_GIT@ -C "$repo" add concurrent.txt
  @REAL_GIT@ -C "$repo" commit -qm concurrent
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert_eq!(
        fs::read_to_string(one.join("concurrent.txt")).unwrap(),
        "concurrent\n"
    );
    let head = git(&one, &["rev-parse", "HEAD"]);
    assert_ne!(head, origin_head);
    assert_eq!(git(&one, &["rev-parse", "HEAD^"]), base_head);
    assert_ne!(base_head, origin_head);
    assert!(git(&one, &["ls-files"]).contains("concurrent.txt"));
}

#[test]
fn concurrent_creation_of_module_path_during_clone_is_not_overwritten() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    fs::remove_dir_all(&one).unwrap();
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
is_clone=0
for a in "$@"; do
  if [ "$a" = "clone" ]; then is_clone=1; fi
done
if [ "$is_clone" = "1" ]; then
  mkdir -p "$FAKE_DEST"
  echo keep > "$FAKE_DEST/keep.txt"
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_DEST", &one)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("destination path changed before clone"),
        "{text}"
    );
    assert_eq!(fs::read_to_string(one.join("keep.txt")).unwrap(), "keep\n");
    assert!(!one.join(".git").exists());
    assert!(temp_staging(&fixture.root).is_empty());
}

#[test]
fn concurrent_commit_on_branch_before_prune_delete_is_preserved() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["branch", "feat/gone"]);
    git(&one, &["push", "-q", "-u", "origin", "feat/gone"]);
    git(&one, &["switch", "-q", "master"]);
    git(&one, &["push", "-q", "origin", "--delete", "feat/gone"]);
    git(&one, &["fetch", "-q", "--prune", "origin"]);
    let done = fixture.temp.path().join("prune-process-done");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
sees_ref=0
prev=""
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "refs/heads/feat/gone" ]; then sees_ref=1; fi
  prev="$a"
done
if [ "$sees_ref" = "1" ] && [ ! -f "$FAKE_DONE" ]; then
  out=$(@REAL_GIT@ "$@")
  rc=$?
  touch "$FAKE_DONE"
  @REAL_GIT@ -C "$repo" switch -q feat/gone
  echo concurrent > "$repo/concurrent.txt"
  @REAL_GIT@ -C "$repo" add concurrent.txt
  @REAL_GIT@ -C "$repo" commit -qm concurrent
  @REAL_GIT@ -C "$repo" switch -q master
  printf "%s" "$out"
  exit $rc
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_DONE", &done)
        .args(["git", "--repo", "shared/one", "prune-branches"])
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skipping feat/gone (branch changed)"),
        "{text}"
    );
    assert!(git_ok(
        &one,
        &["show-ref", "--verify", "--quiet", "refs/heads/feat/gone"]
    ));
    assert_eq!(git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
    assert!(git(&one, &["log", "-1", "--format=%s", "feat/gone"]).contains("concurrent"));
    assert_eq!(
        git(&one, &["show", "feat/gone:concurrent.txt"]),
        "concurrent"
    );
}
