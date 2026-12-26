//! Real-Git tests for `kontor sync` and `kontor git init`.

#[path = "git_workspace_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use support::*;

fn wait_for_file(path: &Path, timeout: Duration) -> bool {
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

fn lock_files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            found.extend(lock_files(&path));
        } else if path
            .extension()
            .is_some_and(|extension| extension.to_string_lossy() == "lock")
        {
            found.push(path.display().to_string());
        }
    }
    found
}

fn write_executable(path: &Path, text: &str) {
    write_file(path, text);
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn temp_sync_dirs(root: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    for base in [root.to_path_buf(), root.join("shared")] {
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_string_lossy().starts_with(".kontor-sync-") {
                    found.push(entry.path().display().to_string());
                }
            }
        }
    }
    found
}

#[test]
fn sync_dry_run_and_real_clone_missing_and_empty_folders() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    fs::remove_dir_all(&one).unwrap();
    fs::remove_dir_all(&two).unwrap();
    fs::create_dir_all(&two).unwrap();

    let dry = fixture.run_top(&["--dry-run"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sync plan: modules=2 clone=2 fast-forward=0 skip=0 jobs=2"),
        "{text}"
    );
    assert!(text.contains("clone        shared/one"), "{text}");
    assert!(text.contains("clone        shared/two"), "{text}");
    assert!(text.contains("Dry run complete"), "{text}");
    assert!(!one.exists(), "dry run created a module");
    assert!(two.is_dir() && fs::read_dir(&two).unwrap().next().is_none());
    assert!(temp_sync_dirs(&fixture.root).is_empty());

    let real = fixture.run_top(&[]);
    let text = combined(&real);
    assert_eq!(real.status.code(), Some(0), "{text}");
    assert!(text.contains("Sync complete (2/2)"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
    assert_eq!(git(&two, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
    assert!(git(&one, &["status", "--porcelain"]).is_empty());
    assert!(temp_sync_dirs(&fixture.root).is_empty());
}

#[test]
fn sync_fast_forwards_clean_and_skips_local_work_with_reasons() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");

    let expected = fixture.advance_origin("shared/one", "next\n");
    let first = fixture.run_top(&[]);
    let text = combined(&first);
    assert_eq!(first.status.code(), Some(0), "{text}");
    assert!(
        text.contains("fast-forward shared/one: +1 commit(s)"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);
    assert!(
        text.contains("fast-forward shared/two: already up to date"),
        "{text}"
    );

    let second = fixture.run_top(&[]);
    let text = combined(&second);
    assert_eq!(second.status.code(), Some(0), "{text}");
    assert!(
        text.contains("fast-forward shared/one: already up to date"),
        "{text}"
    );

    commit_file(&one, "local.txt", "local\n", "local");
    let local_head = git(&one, &["rev-parse", "HEAD"]);
    let third = fixture.run_top(&[]);
    let text = combined(&third);
    assert_eq!(third.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: 1 local commit(s) ahead"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), local_head);
    assert_eq!(
        fs::read_to_string(one.join("local.txt")).unwrap(),
        "local\n"
    );

    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "keep\n");
    let dry_dirty = fixture.run_top(&["--dry-run"]);
    let dry_text = combined(&dry_dirty);
    assert_eq!(dry_dirty.status.code(), Some(0), "{dry_text}");
    assert!(
        dry_text.contains("skip         shared/one: uncommitted changes"),
        "{dry_text}"
    );
    assert!(
        !dry_text.contains("[force-drop: discard local changes]"),
        "{dry_text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert_eq!(git(&two, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
    assert!(git(&two, &["status", "--porcelain"]).is_empty());

    git(&one, &["checkout", "-q", "--", "tracked.txt"]);
    fs::remove_file(one.join("untracked.txt")).unwrap();
    git(&one, &["switch", "-q", "-c", "feature/keep"]);
    let feature = fixture.run_top(&[]);
    let text = combined(&feature);
    assert_eq!(feature.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: on branch feature/keep"),
        "{text}"
    );
    assert_eq!(
        git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature/keep"
    );

    git(&two, &["checkout", "-q", "--detach", "HEAD"]);
    let detached = fixture.run_top(&[]);
    let text = combined(&detached);
    assert_eq!(detached.status.code(), Some(0), "{text}");
    assert!(text.contains("skip shared/two: detached HEAD"), "{text}");
    assert_eq!(git(&two, &["rev-parse", "--abbrev-ref", "HEAD"]), "HEAD");
}

#[test]
fn sync_force_drop_only_discards_standalone_module_changes() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    fs::remove_dir_all(&two).unwrap();
    fs::create_dir_all(&two).unwrap();
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "drop\n");
    write_file(&fixture.root.join("root-dirty.txt"), "root\n");
    git(&fixture.root, &["add", "root-dirty.txt"]);
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);
    let expected = fixture.advance_origin("shared/one", "next\n");

    let dry = fixture.run_top(&["--dry-run", "--force-drop"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sync plan: modules=2 clone=1 fast-forward=1 skip=0 jobs=2"),
        "{text}"
    );
    assert!(
        text.contains(
            "fast-forward shared/one (origin/master) [force-drop: discard local changes]"
        ),
        "{text}"
    );
    assert_eq!(
        text.matches("[force-drop: discard local changes]").count(),
        1,
        "{text}"
    );
    assert!(text.contains("clone        shared/two"), "{text}");
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(one.join("untracked.txt").exists());

    let real = fixture.run_top(&["--force-drop"]);
    let text = combined(&real);
    assert_eq!(real.status.code(), Some(0), "{text}");
    assert!(text.contains("clone shared/two: cloned master"), "{text}");
    assert!(
        !text.contains("force-drop: discard local changes"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "next\n"
    );
    assert!(!one.join("untracked.txt").exists());
    assert_eq!(
        fs::read_to_string(fixture.root.join("root-dirty.txt")).unwrap(),
        "root\n"
    );
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&two, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
}

#[test]
fn git_init_accepts_legacy_options_and_warns_only_for_noops() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    fs::remove_dir_all(&one).unwrap();

    let dry = fixture.git(&[
        "init",
        "--remote",
        "--no-recursive",
        "--interactive",
        "--verbose",
        "--force-drop",
        "--dry-run",
        "--jobs",
        "1",
    ]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(
        text.contains("--remote is a no-op: sync always targets the catalog branch"),
        "{text}"
    );
    assert!(
        text.contains("--no-recursive is a no-op: the catalog has no nested modules"),
        "{text}"
    );
    assert!(
        text.contains("Sync plan: modules=2 clone=1 fast-forward=1 skip=0 jobs=1"),
        "{text}"
    );
    assert!(!text.contains("--interactive is a no-op"), "{text}");
    assert!(!text.contains("--verbose is a no-op"), "{text}");
    assert!(!one.exists());

    let real = fixture.git(&["init", "--no-interactive", "--recursive", "shared/one"]);
    let text = combined(&real);
    assert_eq!(real.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sync plan: modules=1 clone=1 fast-forward=0 skip=0 jobs=1"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
}

#[test]
fn sync_scope_alias_domain_unknown_and_git_init_cwd_inference() {
    let registry =
        r#"{"aliases":{"one":"shared/one"},"domains":{"all-one":{"apps":["shared/one"]}}}"#;
    let fixture = Fixture::with_registry(&["shared/one", "shared/two"], Some(registry));
    fixture.advance_origin("shared/one", "one-next\n");
    fixture.advance_origin("shared/two", "two-next\n");

    let alias = fixture.run_top(&["one", "--dry-run"]);
    let text = combined(&alias);
    assert_eq!(alias.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sync plan: modules=1 clone=0 fast-forward=1 skip=0 jobs=1"),
        "{text}"
    );

    let domain = fixture.run_top(&["all-one", "--dry-run"]);
    let text = combined(&domain);
    assert_eq!(domain.status.code(), Some(0), "{text}");
    assert!(text.contains("Sync plan: modules=1"), "{text}");

    let path_scope = fixture.run_top(&["shared/two", "--dry-run"]);
    let text = combined(&path_scope);
    assert_eq!(path_scope.status.code(), Some(0), "{text}");
    assert!(text.contains("Sync plan: modules=1"), "{text}");

    let unknown = fixture.run_top(&["nope", "--dry-run"]);
    let text = combined(&unknown);
    assert_eq!(unknown.status.code(), Some(1), "{text}");
    assert!(text.contains("Scope not found: nope"), "{text}");

    let inferred = fixture.git_in(&fixture.module("shared/one"), &["init", "--dry-run"]);
    let text = combined(&inferred);
    assert_eq!(inferred.status.code(), Some(0), "{text}");
    assert!(text.contains("Sync plan: modules=1"), "{text}");
    assert!(
        text.contains("fast-forward shared/one (origin/master)"),
        "{text}"
    );
}

#[test]
fn sync_retries_transient_fetch_three_times_then_succeeds() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let expected = fixture.advance_origin("shared/one", "next\n");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
is_fetch=0
prev=""
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "fetch" ]; then is_fetch=1; fi
  prev="$a"
done
if [ "$is_fetch" = "1" ] && [ "$repo" = "$FAKE_TARGET" ]; then
  n=0
  if [ -f "$FAKE_COUNT" ]; then n=$(cat "$FAKE_COUNT"); fi
  n=$((n + 1))
  echo "$n" > "$FAKE_COUNT"
  if [ "$n" -le 3 ]; then
    echo "fatal: connection closed by remote host" >&2
    exit 128
  fi
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let count_file = fixture.temp.path().join("fetch-count");
    let canonical_one = one.canonicalize().unwrap();
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_TARGET", &canonical_one)
        .env("FAKE_COUNT", &count_file)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(fs::read_to_string(&count_file).unwrap().trim(), "4");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);
    assert!(text.contains("retry 1/3"), "{text}");
    assert!(text.contains("retry 3/3"), "{text}");
}

#[test]
fn sync_failure_does_not_stop_other_modules_and_lists_failures() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    let expected_two = fixture.advance_origin("shared/two", "two-next\n");
    let broken_origin = fixture.origin("shared/one");
    fs::remove_dir_all(&broken_origin).unwrap();
    let one_before = git(&one, &["rev-parse", "HEAD"]);

    let output = fixture.run_top(&[]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Sync failed (1/2)"), "{text}");
    assert!(text.contains("shared/one:"), "{text}");
    assert_eq!(git(&two, &["rev-parse", "HEAD"]), expected_two);
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), one_before);
}

#[test]
fn sync_no_modules_and_missing_catalog_have_clear_exit_codes() {
    let fixture = Fixture::new(&[]);
    write_file(
        &fixture.root.join("modules.yml"),
        "version: 1\ndefaults:\n  branch: master\nmodules: []\n",
    );
    let empty = fixture.run_top(&[]);
    let text = combined(&empty);
    assert_eq!(empty.status.code(), Some(0), "{text}");
    assert!(text.contains("No modules found to sync"), "{text}");

    fs::remove_file(fixture.root.join("modules.yml")).unwrap();
    let missing = fixture.run_top(&[]);
    let text = combined(&missing);
    assert_eq!(missing.status.code(), Some(1), "{text}");
    assert!(text.contains("Catalog file not found"), "{text}");
}

#[test]
fn sync_progress_is_absent_when_output_is_piped() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let output = fixture.run_top(&["--dry-run"]);
    let text = combined(&output);
    assert!(!text.contains("Verify progress"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
}

#[test]
fn sync_local_blockers_are_decided_without_network_and_retry_stops_at_four_attempts() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    write_file(&one.join("tracked.txt"), "dirty\n");
    let origin = fixture.origin("shared/one");
    fs::remove_dir_all(&origin).unwrap();
    let skipped = fixture.run_top(&[]);
    let text = combined(&skipped);
    assert_eq!(skipped.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: uncommitted changes"),
        "{text}"
    );
    assert!(text.contains("Sync complete (1/1)"), "{text}");

    let fixture = Fixture::new(&["shared/one"]);
    let count_file = fixture.temp.path().join("retry-count");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
is_fetch=0
for a in "$@"; do
  if [ "$a" = "fetch" ]; then is_fetch=1; fi
done
if [ "$is_fetch" = "1" ]; then
  n=0
  if [ -f "$FAKE_COUNT" ]; then n=$(cat "$FAKE_COUNT"); fi
  n=$((n + 1))
  echo "$n" > "$FAKE_COUNT"
  echo "fatal: connection closed by remote host" >&2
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
        .env("FAKE_COUNT", &count_file)
        .args(["sync", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert_eq!(fs::read_to_string(&count_file).unwrap().trim(), "4");
    assert!(text.contains("Sync failed (1/1)"), "{text}");
}

#[test]
fn force_drop_skips_other_branches_and_detached_heads_without_touching_them() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    git(&one, &["switch", "-q", "-c", "feature/keep"]);
    write_file(&one.join("tracked.txt"), "one-dirty\n");
    write_file(&one.join("untracked-one.txt"), "one-keep\n");
    git(&two, &["checkout", "-q", "--detach", "HEAD"]);
    write_file(&two.join("tracked.txt"), "two-dirty\n");
    write_file(&two.join("untracked-two.txt"), "two-keep\n");
    let one_head = git(&one, &["rev-parse", "HEAD"]);
    let two_head = git(&two, &["rev-parse", "HEAD"]);
    fixture.advance_origin("shared/one", "one-next\n");
    fixture.advance_origin("shared/two", "two-next\n");

    let dry = fixture.run_top(&["--dry-run", "--force-drop"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sync plan: modules=2 clone=0 fast-forward=0 skip=2 jobs=2"),
        "{text}"
    );
    assert!(
        text.contains("skip         shared/one: on branch feature/keep"),
        "{text}"
    );
    assert!(
        text.contains("skip         shared/two: detached HEAD"),
        "{text}"
    );
    assert!(
        !text.contains("[force-drop: discard local changes]"),
        "{text}"
    );

    let real = fixture.run_top(&["--force-drop"]);
    let text = combined(&real);
    assert_eq!(real.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: on branch feature/keep"),
        "{text}"
    );
    assert!(text.contains("skip shared/two: detached HEAD"), "{text}");
    assert!(
        !text.contains("force-drop: discard local changes"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "one-dirty\n"
    );
    assert_eq!(
        fs::read_to_string(two.join("tracked.txt")).unwrap(),
        "two-dirty\n"
    );
    assert!(one.join("untracked-one.txt").exists());
    assert!(two.join("untracked-two.txt").exists());
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), one_head);
    assert_eq!(git(&two, &["rev-parse", "HEAD"]), two_head);
    assert_eq!(
        git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature/keep"
    );
    assert_eq!(git(&two, &["rev-parse", "--abbrev-ref", "HEAD"]), "HEAD");
}

#[test]
fn force_drop_stops_before_next_module_after_ctrl_c() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    write_file(&one.join("tracked.txt"), "dirty-one\n");
    write_file(&one.join("untracked-one.txt"), "drop-one\n");
    write_file(&two.join("tracked.txt"), "dirty-two\n");
    write_file(&two.join("untracked-two.txt"), "drop-two\n");
    let two_head = git(&two, &["rev-parse", "HEAD"]);
    let marker = fixture.temp.path().join("sigint-sent");
    let canonical_one = one.canonicalize().unwrap();
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
prev=""
is_reset=0
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "read-tree" ]; then is_reset=1; fi
  prev="$a"
done
if [ "$is_reset" = "1" ] && [ "$repo" = "$FAKE_TARGET" ] && [ ! -f "$FAKE_MARKER" ]; then
  : > "$FAKE_MARKER"
  kill -INT "$PPID"
  sleep 1
fi
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_TARGET", &canonical_one)
        .env("FAKE_MARKER", &marker)
        .args(["sync", "--force-drop", "--jobs", "1", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(130), "{text}");
    assert!(marker.exists(), "fake reset did not signal: {text}");
    assert_eq!(
        fs::read_to_string(two.join("tracked.txt")).unwrap(),
        "dirty-two\n"
    );
    assert!(two.join("untracked-two.txt").exists());
    assert_eq!(git(&two, &["rev-parse", "HEAD"]), two_head);
    assert_eq!(git(&two, &["rev-parse", "--abbrev-ref", "HEAD"]), "master");
    assert!(!one.join(".git/HEAD.lock").exists());
}

#[test]
fn force_drop_does_not_clean_after_failed_reset() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "keep-me\n");
    let head = git(&one, &["rev-parse", "HEAD"]);
    let canonical_one = one.canonicalize().unwrap();
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
prev=""
is_reset=0
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "read-tree" ]; then is_reset=1; fi
  prev="$a"
done
if [ "$is_reset" = "1" ] && [ "$repo" = "$FAKE_TARGET" ]; then
  echo "fatal: reset failed for test" >&2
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
        .env("FAKE_TARGET", &canonical_one)
        .args(["sync", "--force-drop", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Sync failed (1/1)"), "{text}");
    assert!(text.contains("fatal: reset failed for test"), "{text}");
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(
        one.join("untracked.txt").exists(),
        "clean ran after a failed reset: {text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), head);
}

#[test]
fn sync_reports_failure_when_behind_cannot_be_compared() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let head = git(&one, &["rev-parse", "HEAD"]);
    fixture.advance_origin("shared/one", "next\n");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    HEAD..*)
      echo "fatal: cannot compare for test" >&2
      exit 128
      ;;
  esac
done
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
    assert!(text.contains("cannot compare with origin/master"), "{text}");
    assert!(!text.contains("already up to date"), "{text}");
    assert!(text.contains("Sync failed (1/1)"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), head);
}

#[test]
fn registry_is_not_read_without_repository_scopes_setting() {
    let registry = r#"{"aliases":{"alias-only":"shared/one"},"domains":{"all-one":{"apps":["shared/one"],"sharedDeps":["shared/two"]}}}"#;
    let fixture = Fixture::with_registry_without_setting(&["shared/one", "shared/two"], registry);
    fixture.advance_origin("shared/one", "one-next\n");
    fixture.advance_origin("shared/two", "two-next\n");

    for scope in ["alias-only", "all-one"] {
        let output = fixture.run_top(&[scope, "--dry-run"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(
            text.contains(&format!("Scope not found: {scope}")),
            "{text}"
        );
    }
    for scope in ["shared/two", "two", "shared"] {
        let output = fixture.run_top(&[scope, "--dry-run"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{scope}: {text}");
        let expected = if scope == "shared/two" || scope == "two" {
            "Sync plan: modules=1"
        } else {
            "Sync plan: modules=2"
        };
        assert!(text.contains(expected), "{scope}: {text}");
    }
    let fallback = fixture.git(&[
        "--repo",
        "shared/one",
        "verify-pointers",
        "--registry-fallback",
        "--no-fetch",
    ]);
    let text = combined(&fallback);
    assert_eq!(fallback.status.code(), Some(0), "{text}");
    assert!(
        text.contains("project.repository_scopes is missing"),
        "{text}"
    );

    let config_path = fixture.config.join("orchestration/orchestration.yml");
    let original = fs::read_to_string(&config_path).unwrap();
    write_file(
        &config_path,
        &original.replace(
            "  repository_catalog: modules.yml\n",
            "  repository_catalog: modules.yml\n  repository_scopes: '../outside.json'\n",
        ),
    );
    let invalid = fixture.run_top(&["--dry-run"]);
    let text = combined(&invalid);
    assert_eq!(invalid.status.code(), Some(2), "{text}");
    assert!(text.contains("invalid project.repository_scopes"), "{text}");
}

#[test]
fn local_branch_named_origin_master_is_not_used_as_remote_ref() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["branch", "origin/master"]);
    let expected = fixture.advance_origin("shared/one", "next\n");

    let sync = fixture.run_top(&[]);
    let text = combined(&sync);
    assert_eq!(sync.status.code(), Some(0), "{text}");
    assert!(
        text.contains("fast-forward shared/one: +1 commit(s)"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);

    let pointers = fixture.git(&["--repo", "shared/one", "verify-pointers", "--no-fetch"]);
    let text = combined(&pointers);
    assert_eq!(pointers.status.code(), Some(0), "{text}");
    assert!(text.contains("ok=1"), "{text}");

    let check = fixture.git(&["--repo", "shared/one", "sync-check", "--no-fetch"]);
    let text = combined(&check);
    assert_eq!(check.status.code(), Some(0), "{text}");
    assert!(text.contains("status=sync  ahead=0 behind=0"), "{text}");
}

#[test]
fn force_drop_leaves_linked_worktree_untouched() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let donor = fixture.temp.path().join("donor");
    let origin = fixture.origin("shared/one");
    let clone = Command::new("git")
        .args([
            "clone",
            "-q",
            origin.to_str().unwrap(),
            donor.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(clone.status.success());
    git(&donor, &["config", "user.name", "Test"]);
    git(&donor, &["config", "user.email", "test@example.com"]);
    git(&donor, &["switch", "-q", "-c", "feat"]);
    fs::remove_dir_all(&one).unwrap();
    git(
        &donor,
        &["worktree", "add", "-q", one.to_str().unwrap(), "master"],
    );
    write_file(&one.join("tracked.txt"), "linked-dirty\n");
    write_file(&one.join("new.txt"), "keep\n");
    fixture.advance_origin("shared/one", "next\n");

    let output = fixture.run_top(&["--force-drop"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("skip shared/one: linked worktree"), "{text}");
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "linked-dirty\n"
    );
    assert_eq!(fs::read_to_string(one.join("new.txt")).unwrap(), "keep\n");
}

#[test]
fn force_drop_skips_branch_switch_after_plan() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["branch", "feat"]);
    write_file(&one.join("tracked.txt"), "dirty-master\n");
    write_file(&one.join("keep.txt"), "keep\n");
    let head = git(&one, &["rev-parse", "HEAD"]);
    let done = fixture.temp.path().join("switch-done");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
is_status=0
prev=""
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "status" ]; then is_status=1; fi
  prev="$a"
done
if [ "$is_status" = "1" ] && [ ! -f "$FAKE_DONE" ]; then
  out=$(@REAL_GIT@ "$@")
  rc=$?
  touch "$FAKE_DONE"
  @REAL_GIT@ -C "$repo" switch -q feat
  printf "other-branch-edit\n" > "$repo/tracked.txt"
  printf "untracked-other\n" > "$repo/other.txt"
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
        .args(["sync", "--force-drop", "--jobs", "1", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("skip shared/one: on branch feat"), "{text}");
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "other-branch-edit\n"
    );
    assert_eq!(
        fs::read_to_string(one.join("other.txt")).unwrap(),
        "untracked-other\n"
    );
    assert_eq!(git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]), "feat");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), head);
}

#[test]
fn force_drop_branch_switch_race_is_aborted_under_lock() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["branch", "feat"]);
    write_file(&one.join("tracked.txt"), "dirty-master\n");
    write_file(&one.join("keep.txt"), "keep\n");
    let count = fixture.temp.path().join("branches-read");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
is_branch=0
prev=""
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "--abbrev-ref" ]; then is_branch=1; fi
  prev="$a"
done
if [ "$is_branch" = "1" ]; then
  out=$(@REAL_GIT@ "$@")
  rc=$?
  n=0
  if [ -f "$FAKE_COUNT" ]; then n=$(cat "$FAKE_COUNT"); fi
  n=$((n + 1))
  echo "$n" > "$FAKE_COUNT"
  if [ "$n" = "2" ]; then
    @REAL_GIT@ -C "$repo" switch -q feat
    printf "other-branch-edit\n" > "$repo/tracked.txt"
    printf "untracked-other\n" > "$repo/other.txt"
  fi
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
        .env("FAKE_COUNT", &count)
        .args(["sync", "--force-drop", "--jobs", "1", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: branch changed to feat"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "other-branch-edit\n"
    );
    assert_eq!(
        fs::read_to_string(one.join("other.txt")).unwrap(),
        "untracked-other\n"
    );
    assert!(!one.join(".git/HEAD.lock").exists());
}

#[test]
fn force_drop_stops_without_fallback_when_update_ref_lacks_transactions() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "keep\n");
    let head = git(&one, &["rev-parse", "HEAD"]);
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
for a in "$@"; do
  if [ "$a" = "update-ref" ]; then
    echo "fatal: unknown command: start" >&2
    exit 128
  fi
done
exec @REAL_GIT@ "$@"
"#,
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .args(["sync", "--force-drop", "--jobs", "1", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("cannot lock HEAD"), "{text}");
    assert!(text.contains("unknown command: start"), "{text}");
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(one.join("untracked.txt").exists());
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), head);
    assert!(!one.join(".git/HEAD.lock").exists());
}

#[test]
fn sync_reports_reflog_hint_when_branch_changes_before_merge() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let older = git(&one, &["rev-parse", "HEAD"]);
    commit_file(&one, "older.txt", "older\n", "older");
    git(&one, &["push", "-q", "origin", "master"]);
    let base = git(&one, &["rev-parse", "HEAD"]);
    git(&one, &["branch", "feat", &older]);
    let tip = fixture.advance_origin("shared/one", "next\n");
    let count = fixture.temp.path().join("status-count");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
is_status=0
prev=""
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "status" ]; then is_status=1; fi
  prev="$a"
done
if [ "$is_status" = "1" ]; then
  out=$(@REAL_GIT@ "$@")
  rc=$?
  n=0
  if [ -f "$FAKE_COUNT" ]; then n=$(cat "$FAKE_COUNT"); fi
  n=$((n + 1))
  echo "$n" > "$FAKE_COUNT"
  if [ "$n" = "4" ]; then @REAL_GIT@ -C "$repo" switch -q feat; fi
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
        .env("FAKE_COUNT", &count)
        .args(["sync", "--jobs", "1", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    let canonical = one.canonicalize().unwrap();
    let expected = format!(
        "checkout changed to branch feat during fast-forward; look at `git -C {} reflog show feat` before you go on",
        canonical.display()
    );
    assert!(text.contains(&expected), "{text}");
    assert!(!text.contains("restore with:"), "{text}");
    assert!(!text.contains("update-ref refs/heads/feat"), "{text}");
    assert_ne!(older, base);
    assert_eq!(git(&one, &["rev-parse", "refs/heads/feat"]), tip);
    assert_eq!(git(&one, &["rev-parse", "refs/heads/master"]), base);
}

#[test]
fn force_drop_rejects_any_wrong_lock_answer_without_discarding() {
    for answer in ["start: no", "start: something else"] {
        let fixture = Fixture::new(&["shared/one"]);
        let one = fixture.module("shared/one");
        write_file(&one.join("tracked.txt"), "dirty\n");
        write_file(&one.join("new.txt"), "keep\n");
        let head = git(&one, &["rev-parse", "HEAD"]);
        let fake = fixture.make_fake_git(&format!(
            r#"#!/bin/sh
is_update_ref=0
has_stdin=0
for a in "$@"; do
  if [ "$a" = "update-ref" ]; then is_update_ref=1; fi
  if [ "$a" = "--stdin" ]; then has_stdin=1; fi
done
if [ "$is_update_ref" = "1" ] && [ "$has_stdin" = "1" ]; then
  while IFS= read -r line; do
    case "$line" in
      start*) printf '%s\n' "{answer}" ;;
      prepare*) printf 'prepare: no\n' ;;
      abort*) exit 0 ;;
    esac
  done
  exit 0
fi
exec @REAL_GIT@ "$@"
"#
        ));
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        fixture.with_path(&mut command, &fake);
        command
            .current_dir(&fixture.root)
            .args(["sync", "--force-drop", "--jobs", "1", "--config-dir"])
            .arg(&fixture.config)
            .args(["--project-root"])
            .arg(&fixture.root);
        let output = command.output().unwrap();
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{answer}: {text}");
        assert!(text.contains("cannot lock HEAD"), "{answer}: {text}");
        assert!(
            text.contains(&format!("Git answered '{answer}' instead of 'start: ok'")),
            "{answer}: {text}"
        );
        assert_eq!(
            fs::read_to_string(one.join("tracked.txt")).unwrap(),
            "dirty\n",
            "{answer}: {text}"
        );
        assert!(one.join("new.txt").exists(), "{answer}: {text}");
        assert_eq!(git(&one, &["rev-parse", "HEAD"]), head);
        assert!(lock_files(&one.join(".git")).is_empty());
    }
}

fn run_hanging_hook_case(ignore_signal: bool) {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("new.txt"), "keep\n");
    let marker = fixture.temp.path().join("hook-started");
    let git_pid_file = fixture.temp.path().join("hook-git-pid");
    let hook_pid_file = fixture.temp.path().join("hook-pid");
    let sleep_pid_file = fixture.temp.path().join("hook-sleep-pid");
    let ignore = if ignore_signal {
        "trap '' INT TERM HUP\n"
    } else {
        ""
    };
    let hook = one.join(".git/hooks/reference-transaction");
    write_executable(
        &hook,
        &format!(
            "#!/bin/sh\n{ignore}if [ \"$1\" = prepared ]; then\n  echo $PPID > {}\n  echo $$ > {}\n  sleep 37 &\n  echo $! > {}\n  touch {}\n  wait\nfi\nexit 0\n",
            git_pid_file.display(),
            hook_pid_file.display(),
            sleep_pid_file.display(),
            marker.display()
        ),
    );
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    command
        .current_dir(&fixture.root)
        .args(["sync", "--force-drop", "--jobs", "1", "--config-dir"])
        .arg(&fixture.config)
        .args(["--project-root"])
        .arg(&fixture.root)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    use std::os::unix::process::CommandExt as _;
    command.process_group(0);
    let mut child = command.spawn().expect("spawn kontor");
    assert!(
        wait_for_file(&marker, Duration::from_secs(10)),
        "reference-transaction hook did not start"
    );
    let git_pid = fs::read_to_string(&git_pid_file).unwrap().trim().to_owned();
    let hook_pid = fs::read_to_string(&hook_pid_file)
        .unwrap()
        .trim()
        .to_owned();
    let sleep_pid = fs::read_to_string(&sleep_pid_file)
        .unwrap()
        .trim()
        .to_owned();
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("send SIGINT");
    assert!(sent.success());
    let started = Instant::now();
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break Some(status),
            None if started.elapsed() >= Duration::from_secs(8) => break None,
            None => thread::sleep(Duration::from_millis(25)),
        }
    };
    let Some(status) = status else {
        let _ = Command::new("kill")
            .args(["-KILL", &format!("-{}", child.id())])
            .status();
        for pid in [&git_pid, &hook_pid, &sleep_pid] {
            let _ = Command::new("kill").args(["-KILL", pid]).status();
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("kontor did not exit after SIGINT during hanging reference-transaction hook");
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while [&git_pid, &hook_pid, &sleep_pid]
        .iter()
        .any(|pid| process_alive(pid))
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(status.code(), Some(130), "expected interrupt exit code 130");
    for (label, pid) in [
        ("git update-ref", &git_pid),
        ("hook", &hook_pid),
        ("hook sleep", &sleep_pid),
    ] {
        assert!(!process_alive(pid), "{label} process {pid} still alive");
    }
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(one.join("new.txt").exists());
    let locks = lock_files(&one.join(".git"));
    assert!(locks.is_empty(), "lock files left: {locks:?}");
}

#[test]
fn force_drop_interrupt_stops_hanging_reference_hook() {
    run_hanging_hook_case(false);
}

#[test]
fn force_drop_interrupt_stops_hook_that_ignores_signal() {
    run_hanging_hook_case(true);
}

#[test]
fn sync_skips_module_folder_owned_by_parent_repository() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);
    fs::remove_dir_all(&one).unwrap();
    fs::create_dir_all(&one).unwrap();
    write_file(&one.join("child.txt"), "child\n");

    let output = fixture.run_top(&[]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: path is owned by another repository"),
        "{text}"
    );
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(
        fs::read_to_string(one.join("child.txt")).unwrap(),
        "child\n"
    );
}

#[test]
fn force_drop_allows_separate_git_folder() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let origin = fixture.origin("shared/one");
    let store = fixture.temp.path().join("separate-git-dir");
    fs::remove_dir_all(&one).unwrap();
    let clone = Command::new("git")
        .args([
            "clone",
            "-q",
            "--separate-git-dir",
            store.to_str().unwrap(),
            origin.to_str().unwrap(),
            one.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        clone.status.success(),
        "{}",
        String::from_utf8_lossy(&clone.stderr)
    );
    assert!(fs::symlink_metadata(one.join(".git")).unwrap().is_file());
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "drop\n");
    let expected = fixture.advance_origin("shared/one", "next\n");
    let output = fixture.run_top(&["--force-drop"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("fast-forward shared/one: +1 commit(s)"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "next\n"
    );
    assert!(!one.join("untracked.txt").exists());
}

#[test]
fn force_drop_allows_submodule_checkout() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let origin = fixture.origin("shared/one");
    fs::remove_dir_all(&one).unwrap();
    let added = Command::new("git")
        .args([
            "-C",
            fixture.root.to_str().unwrap(),
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-f",
            "-q",
            origin.to_str().unwrap(),
            "shared/one",
        ])
        .output()
        .unwrap();
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    assert!(fs::symlink_metadata(one.join(".git")).unwrap().is_file());
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "drop\n");
    let expected = fixture.advance_origin("shared/one", "next\n");
    let output = fixture.run_top(&["--force-drop"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("fast-forward shared/one: +1 commit(s)"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "next\n"
    );
    assert!(!one.join("untracked.txt").exists());
}

#[test]
fn force_drop_skips_running_merge_or_rebase() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "keep\n");
    write_file(&one.join(".git/MERGE_HEAD"), "merge\n");
    let merged = fixture.run_top(&["--force-drop"]);
    let text = combined(&merged);
    assert_eq!(merged.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: merge in progress"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(one.join("untracked.txt").exists());
    fs::remove_file(one.join(".git/MERGE_HEAD")).unwrap();
    fs::create_dir_all(one.join(".git/rebase-merge")).unwrap();
    let rebased = fixture.run_top(&["--force-drop"]);
    let text = combined(&rebased);
    assert_eq!(rebased.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: rebase in progress"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(one.join("untracked.txt").exists());
}

#[test]
fn force_drop_skips_running_cherry_pick_or_revert() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let head = git(&one, &["rev-parse", "HEAD"]);
    write_file(&one.join("tracked.txt"), "dirty\n");
    write_file(&one.join("untracked.txt"), "keep\n");
    write_file(&one.join(".git/CHERRY_PICK_HEAD"), &format!("{head}\n"));
    let picked = fixture.run_top(&["--force-drop"]);
    let text = combined(&picked);
    assert_eq!(picked.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: cherry-pick in progress"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(one.join("untracked.txt").exists());
    fs::remove_file(one.join(".git/CHERRY_PICK_HEAD")).unwrap();
    write_file(&one.join(".git/REVERT_HEAD"), &format!("{head}\n"));
    let reverted = fixture.run_top(&["--force-drop"]);
    let text = combined(&reverted);
    assert_eq!(reverted.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skip shared/one: revert in progress"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert!(one.join("untracked.txt").exists());
}
