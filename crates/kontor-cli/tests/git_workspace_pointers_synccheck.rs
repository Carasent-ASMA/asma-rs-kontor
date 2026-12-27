//! Real-Git tests for `verify-pointers`, `verify-pointer` and `sync-check`.

#[path = "git_workspace_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

use support::*;

#[test]
fn pointers_clean_dirty_strict_detached_ahead_and_behind() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");

    let clean = fixture.git(&["verify-pointers", "--no-fetch"]);
    let text = combined(&clean);
    assert_eq!(clean.status.code(), Some(0), "{text}");
    assert!(
        text.contains(
            "Module verification plan: repos=2 branch=origin/master fetch=no strict=no jobs=2"
        ),
        "{text}"
    );
    assert!(
        text.contains("checked=2/2 ok=2 failed=0 missing=0 skipped=0"),
        "{text}"
    );
    assert!(
        text.contains("Module verification passed for 2 module(s)"),
        "{text}"
    );
    assert!(!text.contains("Verify progress"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");

    let singular = fixture.git(&["verify-pointer", "--no-fetch"]);
    assert_eq!(singular.status.code(), Some(0), "{}", combined(&singular));

    write_file(&one.join("tracked.txt"), "dirty\n");
    let dirty = fixture.git(&["verify-pointers", "--no-fetch"]);
    let text = combined(&dirty);
    assert_eq!(dirty.status.code(), Some(0), "{text}");
    assert!(
        text.contains("checked=2/2 ok=1 failed=0 missing=0 skipped=1"),
        "{text}"
    );
    assert!(
        text.contains("uncommitted changes on master (skipped)"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );

    let strict = fixture.git(&[
        "--repo",
        "shared/one",
        "verify-pointers",
        "--strict",
        "--no-fetch",
    ]);
    let text = combined(&strict);
    assert_eq!(strict.status.code(), Some(1), "{text}");
    assert!(
        text.contains("checked=1/1 ok=0 failed=1 missing=0 skipped=0"),
        "{text}"
    );
    assert!(text.contains("uncommitted changes on master"), "{text}");
    assert!(
        text.contains("Module verification failed: 1 issue(s)"),
        "{text}"
    );

    write_file(&one.join("tracked.txt"), "base\n");
    git(&one, &["checkout", "-q", "--detach", "HEAD"]);
    let detached = fixture.git(&["--repo", "shared/one", "verify-pointers", "--no-fetch"]);
    let text = combined(&detached);
    assert_eq!(detached.status.code(), Some(1), "{text}");
    assert!(text.contains("detached HEAD"), "{text}");
    assert!(text.contains("failed=1"), "{text}");

    git(&one, &["checkout", "-q", "master"]);
    commit_file(&one, "local.txt", "local\n", "local");
    let ahead = fixture.git(&["--repo", "shared/one", "verify-pointers", "--no-fetch"]);
    let text = combined(&ahead);
    assert_eq!(ahead.status.code(), Some(1), "{text}");
    assert!(
        text.contains("1 local commit(s) not on origin/master"),
        "{text}"
    );
    assert!(git_ok(
        &one,
        &["show-ref", "--verify", "--quiet", "refs/heads/master"]
    ));

    git(&one, &["reset", "-q", "--hard", "origin/master"]);
    git(&one, &["clean", "-fdq"]);
    fixture.advance_origin("shared/one", "next\n");
    let behind = fixture.git(&["--repo", "shared/one", "verify-pointers"]);
    let text = combined(&behind);
    assert_eq!(behind.status.code(), Some(1), "{text}");
    assert!(text.contains("1 commit(s) behind origin/master"), "{text}");
    assert!(text.contains("verify-pointers --fix"), "{text}");
}

#[test]
fn pointers_fix_uses_shared_fast_forward_and_never_touches_ineligible_checkouts() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let expected = fixture.advance_origin("shared/one", "next\n");
    let root_status = git(&fixture.root, &["status", "--porcelain"]);

    let fixed = fixture.git(&["--repo", "shared/one", "verify-pointers", "--fix"]);
    let text = combined(&fixed);
    assert_eq!(fixed.status.code(), Some(0), "{text}");
    assert!(text.contains("Auto-fix fast-forwarded 1 module(s) to origin/master; nothing was staged in example-work"), "{text}");
    assert!(
        text.contains("checked=1/1 ok=0 failed=0 missing=0 skipped=0"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);
    assert!(git(&one, &["diff", "--cached", "--name-only"]).is_empty());
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);
    assert!(git(&fixture.root, &["diff", "--cached", "--name-only"]).is_empty());

    let next = fixture.advance_origin("shared/one", "next-again\n");
    write_file(&one.join("tracked.txt"), "dirty\n");
    let dirty = fixture.git(&["--repo", "shared/one", "verify-pointers", "--fix"]);
    let text = combined(&dirty);
    assert_eq!(dirty.status.code(), Some(0), "{text}");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), expected);
    assert!(text.contains("skipped=1"), "{text}");
    assert_eq!(
        fs::read_to_string(one.join("tracked.txt")).unwrap(),
        "dirty\n"
    );
    assert_ne!(expected, next);

    git(&one, &["checkout", "-q", "--", "tracked.txt"]);
    git(&one, &["switch", "-q", "-c", "feature/keep"]);
    let feature_head = git(&one, &["rev-parse", "HEAD"]);
    let feature = fixture.git(&["--repo", "shared/one", "verify-pointers", "--fix"]);
    let text = combined(&feature);
    assert_eq!(feature.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Auto-fix left 1 module(s) untouched"),
        "{text}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), feature_head);
    assert_eq!(
        git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature/keep"
    );
}

#[test]
fn pointers_missing_ref_missing_path_and_empty_folder() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");

    git(&one, &["update-ref", "-d", "refs/remotes/origin/master"]);
    let missing_ref = fixture.git(&["--repo", "shared/one", "verify-pointers", "--no-fetch"]);
    let text = combined(&missing_ref);
    assert_eq!(missing_ref.status.code(), Some(1), "{text}");
    assert!(text.contains("missing ref origin/master"), "{text}");
    assert!(
        text.contains("checked=0/1 ok=0 failed=1 missing=0 skipped=0"),
        "{text}"
    );

    fs::remove_dir_all(&one).unwrap();
    let missing_path = fixture.git(&["--repo", "shared/one", "verify-pointers"]);
    let text = combined(&missing_path);
    assert_eq!(missing_path.status.code(), Some(1), "{text}");
    assert!(text.contains("shared/one: path missing"), "{text}");
    assert!(
        text.contains("checked=0/1 ok=0 failed=0 missing=1 skipped=0"),
        "{text}"
    );
    assert!(
        text.contains("Module verification failed: 1 issue(s)"),
        "{text}"
    );

    fs::create_dir_all(&one).unwrap();
    let empty = fixture.git(&["--repo", "shared/one", "verify-pointers"]);
    let text = combined(&empty);
    assert_eq!(empty.status.code(), Some(1), "{text}");
    assert!(
        text.contains("not a module checkout; run `kontor sync`"),
        "{text}"
    );
    assert!(text.contains("missing=1"), "{text}");
}

#[test]
fn pointers_package_link_registry_fallback_and_branch_override() {
    let registry = r#"{"domains":{"shared":{"apps":["shared/one"],"sharedDeps":["shared/two"]}}}"#;
    let fixture = Fixture::with_registry(&["shared/one", "shared/two"], Some(registry));
    let one = fixture.module("shared/one");
    commit_file(
        &one,
        "package.json",
        "{\"dependencies\":{\"two\":\"link:../two\"}}\n",
        "package link",
    );
    git(&one, &["push", "-q", "origin", "master"]);
    let linked = fixture.git(&["--repo", "shared/one", "verify-pointers", "--no-fetch"]);
    let text = combined(&linked);
    assert_eq!(linked.status.code(), Some(0), "{text}");
    assert!(text.contains("repos=2"), "{text}");
    assert!(text.contains("ok=2"), "{text}");

    git(&one, &["rm", "-q", "package.json"]);
    git(&one, &["commit", "-qm", "remove package link"]);
    git(&one, &["push", "-q", "origin", "master"]);
    let fallback = fixture.git(&[
        "--repo",
        "shared/one",
        "verify-pointers",
        "--registry-fallback",
        "--no-fetch",
    ]);
    let text = combined(&fallback);
    assert_eq!(fallback.status.code(), Some(0), "{text}");
    assert!(text.contains("repos=2"), "{text}");
    assert!(text.contains("ok=2"), "{text}");

    for module in ["shared/one", "shared/two"] {
        let path = fixture.module(module);
        git(&path, &["branch", "release"]);
        git(&path, &["push", "-q", "origin", "release"]);
        git(&path, &["branch", "-D", "release"]);
        git(&path, &["fetch", "-q", "origin"]);
    }
    let release = fixture.git(&["verify-pointers", "--branch", "release", "--no-fetch"]);
    let text = combined(&release);
    assert_eq!(release.status.code(), Some(0), "{text}");
    assert!(text.contains("branch=origin/release"), "{text}");
    assert!(
        text.contains("Module verification passed for 2 module(s)"),
        "{text}"
    );
}

#[test]
fn sync_check_reports_all_root_single_out_of_sync_and_failures() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");

    let all = fixture.git(&["--repo", "all", "sync-check", "--no-fetch"]);
    let text = combined(&all);
    assert_eq!(all.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sync check: repos=2 remote=origin branch=master fetch=no jobs=2"),
        "{text}"
    );
    assert!(
        text.contains("shared/one") && text.contains("shared/two"),
        "{text}"
    );
    assert_eq!(
        text.matches("status=sync  ahead=0 behind=0").count(),
        2,
        "{text}"
    );
    assert!(text.contains("Sync check passed for 2 repo(s)"), "{text}");

    let root = fixture.git(&["sync-check", "--no-fetch"]);
    let text = combined(&root);
    assert_eq!(root.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sync check: repos=1 remote=origin branch=master fetch=no jobs=1"),
        "{text}"
    );
    assert!(text.contains("example-work"), "{text}");

    let single = fixture.git(&["--repo", "shared/one", "sync-check", "--no-fetch"]);
    let text = combined(&single);
    assert_eq!(single.status.code(), Some(0), "{text}");
    assert!(text.contains("repos=1"), "{text}");

    fixture.advance_origin("shared/one", "next\n");
    let behind = fixture.git(&["--repo", "all", "sync-check"]);
    let text = combined(&behind);
    assert_eq!(behind.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Sync check: repos=2 remote=origin branch=master fetch=yes jobs=2"),
        "{text}"
    );
    assert!(
        text.contains("status=out") && text.contains("ahead=0 behind=1"),
        "{text}"
    );
    assert!(
        text.contains("Sync check failed: 1 out-of-sync, 0 failed, 2 compared"),
        "{text}"
    );

    git(&one, &["reset", "-q", "--hard", "origin/master"]);
    fixture.advance_origin("shared/two", "two-next\n");
    commit_file(&one, "local.txt", "local\n", "local");
    let ahead = fixture.git(&["--repo", "all", "sync-check", "--no-fetch"]);
    let text = combined(&ahead);
    assert_eq!(ahead.status.code(), Some(1), "{text}");
    assert!(
        text.contains("status=out") && text.contains("ahead=1 behind=0"),
        "{text}"
    );

    git(&two, &["fetch", "-q", "origin", "master"]);
    git(&two, &["reset", "-q", "--hard", "origin/master"]);
    git(&one, &["update-ref", "-d", "refs/remotes/origin/master"]);
    let missing = fixture.git(&["--repo", "all", "sync-check", "--no-fetch"]);
    let text = combined(&missing);
    assert_eq!(missing.status.code(), Some(1), "{text}");
    assert!(
        text.contains("shared/one") && text.contains("status=error message=missing origin/master"),
        "{text}"
    );
    assert!(
        text.contains("Sync check failed: 0 out-of-sync, 1 failed, 1 compared"),
        "{text}"
    );

    git(&two, &["reset", "-q", "--hard", "origin/master"]);
    let origin = fixture.origin("shared/one");
    fs::remove_dir_all(&origin).unwrap();
    let failed = fixture.git(&["--repo", "all", "sync-check", "--verbose"]);
    let text = combined(&failed);
    assert_eq!(failed.status.code(), Some(1), "{text}");
    assert!(text.contains("status=error repo="), "{text}");
    assert!(text.contains("shared/one"), "{text}");
    assert!(
        text.contains("Sync check failed: 0 out-of-sync, 1 failed, 1 compared"),
        "{text}"
    );
}

#[test]
fn sync_check_branch_override_and_empty_or_symlink_safety() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    for module in ["shared/one", "shared/two"] {
        let path = fixture.module(module);
        git(&path, &["branch", "release"]);
        git(&path, &["push", "-q", "origin", "release"]);
        git(&path, &["branch", "-D", "release"]);
    }
    let release = fixture.git(&["--repo", "all", "sync-check", "--branch", "release"]);
    let text = combined(&release);
    assert_eq!(release.status.code(), Some(0), "{text}");
    assert!(text.contains("branch=release"), "{text}");
    assert!(text.contains("Sync check passed for 2 repo(s)"), "{text}");

    write_file(&fixture.root.join("root-dirty.txt"), "root\n");
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);
    let root_status = git(&fixture.root, &["status", "--porcelain"]);
    fs::remove_dir_all(&one).unwrap();
    fs::create_dir_all(&one).unwrap();
    let empty = fixture.git(&["--repo", "shared/one", "sync-check", "--no-fetch"]);
    let text = combined(&empty);
    assert_eq!(empty.status.code(), Some(1), "{text}");
    assert!(text.contains("status=error"), "{text}");
    assert!(!text.contains("status=sync"), "{text}");
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);

    fs::remove_dir_all(&one).unwrap();
    symlink(&fixture.root, &one).unwrap();
    let linked = fixture.git(&["--repo", "shared/one", "sync-check", "--no-fetch"]);
    let text = combined(&linked);
    assert_eq!(linked.status.code(), Some(1), "{text}");
    assert!(text.contains("status=error"), "{text}");
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);
}

#[test]
fn pointers_status_probe_failure_is_counted_as_failed() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let canonical_one = one.canonicalize().unwrap();
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
prev=""
is_status=0
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "status" ]; then is_status=1; fi
  prev="$a"
done
if [ "$is_status" = "1" ] && [ "$repo" = "$FAKE_TARGET" ]; then
  echo "fatal: status failed for test" >&2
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
        .args([
            "git",
            "--repo",
            "shared/one",
            "verify-pointers",
            "--no-fetch",
            "--config-dir",
        ])
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("checked=1/1 ok=0 failed=1 missing=0 skipped=0"),
        "{text}"
    );
    assert!(text.contains("git status failed"), "{text}");
    assert!(
        text.contains("Module verification failed: 1 issue(s)"),
        "{text}"
    );
}

#[test]
fn sync_check_reports_missing_module_folders() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    std::fs::remove_dir_all(fixture.module("shared/two")).unwrap();
    let output = fixture.git(&["--repo", "shared", "sync-check", "--no-fetch"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let rows = stdout(&output);
    let lines: Vec<&str> = rows.lines().collect();
    assert_eq!(
        lines.last().copied(),
        Some("Skipped, folder is missing: shared/two"),
        "{text}"
    );
}
