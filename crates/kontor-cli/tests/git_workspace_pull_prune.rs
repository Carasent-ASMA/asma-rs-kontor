//! Real-Git tests for `kontor git pull` and `kontor git prune-branches`.

#[path = "git_workspace_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;

use support::*;

fn make_gone_branch(repo: &std::path::Path, branch: &str, unmerged: bool) -> String {
    git(repo, &["branch", branch]);
    if unmerged {
        git(repo, &["switch", "-q", branch]);
        write_file(&repo.join("unmerged.txt"), "unmerged\n");
        git(repo, &["add", "unmerged.txt"]);
        git(repo, &["commit", "-qm", "unmerged"]);
    }
    git(repo, &["push", "-q", "-u", "origin", branch]);
    git(repo, &["switch", "-q", "master"]);
    let sha = git(repo, &["rev-parse", branch]);
    git(repo, &["push", "-q", "origin", "--delete", branch]);
    git(repo, &["fetch", "-q", "--prune", "origin"]);
    sha
}

#[test]
fn pull_refuses_with_dependents_and_never_expands_dependents() {
    let registry = r#"{"domains":{"shared":{"apps":["shared/one"],"services":["shared/two"],"sharedDeps":["shared/one","shared/two"]}}}"#;
    let fixture = Fixture::with_registry(&["shared/one", "shared/two"], Some(registry));
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    let one_before = git(&one, &["rev-parse", "HEAD"]);
    let two_before = git(&two, &["rev-parse", "HEAD"]);
    let one_next = fixture.advance_origin("shared/one", "one-next\n");
    let two_next = fixture.advance_origin("shared/two", "two-next\n");

    let refused = fixture.git(&["--repo", "shared/one", "pull", "--with-dependents"]);
    let text = combined(&refused);
    assert_eq!(refused.status.code(), Some(2), "{text}");
    assert!(text.contains("--repo"), "{text}");
    assert!(text.contains("--with-dependents"), "{text}");
    assert!(text.contains('.'), "{text}");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), one_before);
    assert_eq!(git(&two, &["rev-parse", "HEAD"]), two_before);

    let pulled = fixture.git(&["--repo", "one", "pull", "--target-only"]);
    let text = combined(&pulled);
    assert_eq!(pulled.status.code(), Some(0), "{text}");
    assert!(text.contains("Pull complete for one"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), one_next);
    assert_eq!(git(&two, &["rev-parse", "HEAD"]), two_before);
    assert_ne!(two_next, two_before);
}

#[test]
fn pull_fast_forwards_only_and_keeps_local_commits() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    let one_before = git(&one, &["rev-parse", "HEAD"]);
    let two_before = git(&two, &["rev-parse", "HEAD"]);
    let one_next = fixture.advance_origin("shared/one", "one-next\n");
    let two_next = fixture.advance_origin("shared/two", "two-next\n");

    let dry = fixture.git(&["--repo", "shared/one", "pull", "--dry-run"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(text.contains("git -C"), "{text}");
    assert!(text.contains("pull --ff-only"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), one_before);
    assert_eq!(git(&two, &["rev-parse", "HEAD"]), two_before);

    let all = fixture.git(&["--repo", "all", "pull", "--jobs", "2"]);
    let text = combined(&all);
    assert_eq!(all.status.code(), Some(0), "{text}");
    assert!(text.contains("Pulling 2 repositories"), "{text}");
    assert!(text.contains("Pull complete for 2 repositories"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), one_next);
    assert_eq!(git(&two, &["rev-parse", "HEAD"]), two_next);

    commit_file(&one, "local.txt", "local\n", "local");
    let local_head = git(&one, &["rev-parse", "HEAD"]);
    let one_more = fixture.advance_origin("shared/one", "one-more\n");
    let diverged = fixture.git(&["--repo", "shared/one", "pull"]);
    let text = combined(&diverged);
    assert_ne!(diverged.status.code(), Some(0), "{text}");
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), local_head);
    assert_eq!(
        fs::read_to_string(one.join("local.txt")).unwrap(),
        "local\n"
    );
    assert_ne!(local_head, one_more);
}

#[test]
fn pull_handles_missing_tracking_root_and_preexisting_conflicts() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["switch", "-q", "-c", "feature/no-upstream"]);
    let skill = fixture.git(&["--repo", "shared/one", "pull"]);
    let text = combined(&skill);
    assert_eq!(skill.status.code(), Some(0), "{text}");
    assert!(text.contains("no upstream tracking"), "{text}");
    assert_eq!(
        git(&one, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature/no-upstream"
    );

    let root = fixture.git(&["pull"]);
    let text = combined(&root);
    assert_eq!(root.status.code(), Some(0), "{text}");
    assert!(
        text.contains("no additional pull targets selected"),
        "{text}"
    );

    git(&one, &["switch", "-q", "master"]);
    git(&one, &["switch", "-q", "-c", "conflict"]);
    commit_file(&one, "tracked.txt", "local side\n", "local side");
    fixture.advance_origin("shared/one", "remote side\n");
    git(
        &one,
        &[
            "branch",
            "-q",
            "--set-upstream-to=origin/master",
            "conflict",
        ],
    );
    git(&one, &["fetch", "-q", "origin", "master"]);
    let merge = git_output(&one, &["merge", "--no-edit", "origin/master"]);
    assert!(!merge.status.success());
    let head_before = git(&one, &["rev-parse", "HEAD"]);
    let status_before = git(&one, &["status", "--porcelain"]);
    let log = fixture.temp.path().join("conflict-git-log");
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
        .args(["git", "--repo", "shared/one", "pull", "--config-dir"])
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let conflict = command.output().unwrap();
    let text = combined(&conflict);
    assert_eq!(conflict.status.code(), Some(1), "{text}");
    assert!(text.contains("already has merge conflicts"), "{text}");
    let calls = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        !calls
            .lines()
            .any(|line| line.split_whitespace().any(|part| part == "pull")),
        "pull ran despite a pre-existing conflict: {calls}"
    );
    assert_eq!(git(&one, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(git(&one, &["status", "--porcelain"]), status_before);
}

#[test]
fn pull_never_runs_git_in_parent_for_empty_or_symlink_module() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    write_file(&fixture.root.join("root-dirty.txt"), "root\n");
    git(&fixture.root, &["add", "root-dirty.txt"]);
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);
    let root_status = git(&fixture.root, &["status", "--porcelain"]);

    fs::remove_dir_all(&one).unwrap();
    fs::create_dir_all(&one).unwrap();
    let empty = fixture.git(&["--repo", "shared/one", "pull"]);
    let text = combined(&empty);
    assert_ne!(empty.status.code(), Some(0), "{text}");
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);

    fs::remove_dir_all(&one).unwrap();
    symlink(&fixture.root, &one).unwrap();
    let linked = fixture.git(&["--repo", "shared/one", "pull"]);
    let text = combined(&linked);
    assert_ne!(linked.status.code(), Some(0), "{text}");
    assert!(fs::symlink_metadata(&one).unwrap().file_type().is_symlink());
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);

    fs::remove_file(&one).unwrap();
    fs::create_dir_all(&one).unwrap();
    write_file(&one.join("child.txt"), "child\n");
    let nested = fixture.git(&["--repo", "shared/one", "pull"]);
    let text = combined(&nested);
    assert_ne!(nested.status.code(), Some(0), "{text}");
    assert!(text.contains("not a standalone git checkout"), "{text}");
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);
    assert_eq!(
        fs::read_to_string(one.join("child.txt")).unwrap(),
        "child\n"
    );
}

#[test]
fn prune_dry_run_queries_server_without_changing_refs_then_deletes_with_recovery() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["branch", "feat/server-gone"]);
    git(&one, &["push", "-q", "-u", "origin", "feat/server-gone"]);
    git(&one, &["switch", "-q", "master"]);
    let sha = git(&one, &["rev-parse", "feat/server-gone"]);
    let origin = fixture.origin("shared/one");
    git(
        &origin,
        &["update-ref", "-d", "refs/heads/feat/server-gone"],
    );
    let tracking = "refs/remotes/origin/feat/server-gone";
    assert!(git_ok(&one, &["show-ref", "--verify", "--quiet", tracking]));

    let dry = fixture.git(&["--repo", "shared/one", "prune-branches", "--dry-run"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(text.contains("branch -d feat/server-gone"), "{text}");
    assert!(text.contains("Dry run complete"), "{text}");
    assert!(git_ok(
        &one,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            "refs/heads/feat/server-gone"
        ]
    ));
    assert!(git_ok(&one, &["show-ref", "--verify", "--quiet", tracking]));

    let real = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&real);
    assert_eq!(real.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Deleted 1 local branch(es) with gone upstream"),
        "{text}"
    );
    assert!(
        text.contains(&format!("git branch feat/server-gone {sha}")),
        "{text}"
    );
    assert!(!git_ok(
        &one,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            "refs/heads/feat/server-gone"
        ]
    ));
    assert!(git_ok(
        &one,
        &["show-ref", "--verify", "--quiet", "refs/heads/master"]
    ));
}

#[test]
fn prune_skips_current_protected_and_worktree_used_branches() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");

    let gone_sha = make_gone_branch(&one, "feat/gone", false);
    make_gone_branch(&one, "feat/used", false);
    let worktree = fixture.temp.path().join("linked-worktree");
    git(
        &one,
        &[
            "worktree",
            "add",
            "-q",
            worktree.to_str().unwrap(),
            "feat/used",
        ],
    );
    let mixed = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&mixed);
    assert_eq!(mixed.status.code(), Some(0), "{text}");
    assert!(text.contains("skipping feat/used (worktree)"), "{text}");
    assert!(
        text.contains(&format!("git branch feat/gone {gone_sha}")),
        "{text}"
    );
    assert!(!git_ok(
        &one,
        &["show-ref", "--verify", "--quiet", "refs/heads/feat/gone"]
    ));
    assert!(git_ok(
        &one,
        &["show-ref", "--verify", "--quiet", "refs/heads/feat/used"]
    ));

    git(&two, &["branch", "main"]);
    git(&two, &["push", "-q", "-u", "origin", "main"]);
    git(&two, &["push", "-q", "origin", "--delete", "main"]);
    git(&two, &["fetch", "-q", "--prune", "origin"]);
    let protected = fixture.git(&["--repo", "shared/two", "prune-branches"]);
    let text = combined(&protected);
    assert_eq!(protected.status.code(), Some(0), "{text}");
    assert!(text.contains("skipping main (protected)"), "{text}");
    assert!(
        text.contains("Deleted 0 local branch(es) with gone upstream"),
        "{text}"
    );
    assert!(git_ok(
        &two,
        &["show-ref", "--verify", "--quiet", "refs/heads/main"]
    ));

    git(&two, &["switch", "-q", "-c", "feat/current"]);
    git(&two, &["push", "-q", "-u", "origin", "feat/current"]);
    git(&two, &["push", "-q", "origin", "--delete", "feat/current"]);
    git(&two, &["fetch", "-q", "--prune", "origin"]);
    let current_gone = fixture.git(&["--repo", "shared/two", "prune-branches"]);
    let text = combined(&current_gone);
    assert_eq!(current_gone.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skipping feat/current (current branch)"),
        "{text}"
    );
    assert!(text.contains("skipping main (protected)"), "{text}");
    assert!(git_ok(
        &two,
        &["show-ref", "--verify", "--quiet", "refs/heads/feat/current"]
    ));
}

#[test]
fn prune_unmerged_branch_fails_without_force_and_deletes_with_force() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let sha = make_gone_branch(&one, "feat/unmerged", true);

    let refused = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&refused);
    assert_eq!(refused.status.code(), Some(1), "{text}");
    assert!(text.contains("Deleted 0 branch(es), 1 failed"), "{text}");
    assert!(git_ok(
        &one,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            "refs/heads/feat/unmerged"
        ]
    ));

    let forced = fixture.git(&["--repo", "shared/one", "prune-branches", "--force"]);
    let text = combined(&forced);
    assert_eq!(forced.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("git branch feat/unmerged {sha}")),
        "{text}"
    );
    assert!(!git_ok(
        &one,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            "refs/heads/feat/unmerged"
        ]
    ));
}

#[test]
fn prune_skips_branch_moved_before_compare_and_delete() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let old = make_gone_branch(&one, "feat/gone", false);
    let done = fixture.temp.path().join("prune-race-done");
    let new_head_file = fixture.temp.path().join("prune-race-new");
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
  printf "concurrent\n" > "$repo/concurrent.txt"
  @REAL_GIT@ -C "$repo" add concurrent.txt
  @REAL_GIT@ -C "$repo" commit -qm concurrent
  @REAL_GIT@ -C "$repo" rev-parse HEAD > "$FAKE_NEWHEAD"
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
        .env("FAKE_NEWHEAD", &new_head_file)
        .args([
            "git",
            "--repo",
            "shared/one",
            "prune-branches",
            "--force",
            "--config-dir",
        ])
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("branch changed"), "{text}");
    let new_head = fs::read_to_string(&new_head_file).unwrap();
    let new_head = new_head.trim().to_owned();
    assert_ne!(new_head, old);
    assert_eq!(git(&one, &["rev-parse", "refs/heads/feat/gone"]), new_head);
}

#[test]
fn prune_deletes_colliding_tag_and_origin_master_names_with_restore() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["branch", "feat/gone"]);
    git(&one, &["push", "-q", "-u", "origin", "feat/gone"]);
    git(&one, &["tag", "feat/gone"]);
    git(&one, &["switch", "-q", "master"]);
    let sha = git(&one, &["rev-parse", "feat/gone"]);
    git(&one, &["push", "-q", "origin", "--delete", "feat/gone"]);
    git(&one, &["fetch", "-q", "--prune", "origin"]);
    git(&one, &["config", "branch.feat/gone.custom", "keep"]);

    let dry = fixture.git(&["--repo", "shared/one", "prune-branches", "--dry-run"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(text.contains("branch -d feat/gone"), "{text}");
    assert!(!text.contains("heads/feat/gone"), "{text}");

    let real = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&real);
    assert_eq!(real.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("git branch feat/gone {sha}")),
        "{text}"
    );
    assert!(!git_ok(
        &one,
        &["show-ref", "--verify", "--quiet", "refs/heads/feat/gone"]
    ));
    assert!(git_ok(
        &one,
        &["show-ref", "--verify", "--quiet", "refs/tags/feat/gone"]
    ));
    assert!(!git_ok(
        &one,
        &["config", "--get", "branch.feat/gone.custom"]
    ));
    git(&one, &["branch", "feat/gone", &sha]);
    assert_eq!(git(&one, &["rev-parse", "refs/heads/feat/gone"]), sha);

    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    git(&one, &["branch", "origin/master"]);
    git(&one, &["push", "-q", "-u", "origin", "origin/master"]);
    let sha = git(&one, &["rev-parse", "origin/master"]);
    git(&one, &["push", "-q", "origin", "--delete", "origin/master"]);
    git(&one, &["fetch", "-q", "--prune", "origin"]);
    let real = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&real);
    assert_eq!(real.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("git branch origin/master {sha}")),
        "{text}"
    );
    assert!(!git_ok(
        &one,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            "refs/heads/origin/master"
        ]
    ));
    git(&one, &["branch", "origin/master", &sha]);
    assert_eq!(git(&one, &["rev-parse", "refs/heads/origin/master"]), sha);
}

#[test]
fn prune_restores_branch_when_worktree_appears_after_delete() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let sha = make_gone_branch(&one, "feat/gone", false);
    git(&one, &["config", "branch.feat/gone.custom", "keep"]);
    let worktree = fixture.temp.path().join("late-worktree");
    let done = fixture.temp.path().join("worktree-race-done");
    let fake = fixture.make_fake_git(
        r#"#!/bin/sh
repo=""
sees_ref=0
is_update=0
prev=""
for a in "$@"; do
  if [ "$prev" = "-C" ]; then repo="$a"; fi
  if [ "$a" = "refs/heads/feat/gone" ]; then sees_ref=1; fi
  if [ "$a" = "update-ref" ]; then is_update=1; fi
  prev="$a"
done
if [ "$is_update" = "1" ] && [ "$sees_ref" = "1" ] && [ ! -f "$FAKE_DONE" ]; then
  touch "$FAKE_DONE"
  @REAL_GIT@ -C "$repo" worktree add -q "$FAKE_WORKTREE" feat/gone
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
        .env("FAKE_WORKTREE", &worktree)
        .args([
            "git",
            "--repo",
            "shared/one",
            "prune-branches",
            "--config-dir",
        ])
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("skipping feat/gone (worktree)"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "refs/heads/feat/gone"]), sha);
    assert!(worktree.exists());
    assert!(git_ok(
        &one,
        &["config", "--get", "branch.feat/gone.custom"]
    ));
}

#[test]
fn prune_errors_when_worktree_list_fails_before_or_after_delete() {
    let script = r#"#!/bin/sh
is_list=0
prev=""
for a in "$@"; do
  if [ "$prev" = "worktree" ] && [ "$a" = "list" ]; then is_list=1; fi
  prev="$a"
done
if [ "$is_list" = "1" ]; then
  n=0
  if [ -f "$FAKE_COUNT" ]; then n=$(cat "$FAKE_COUNT"); fi
  n=$((n + 1))
  echo "$n" > "$FAKE_COUNT"
  if [ "$n" = "$FAKE_FAIL" ]; then
    echo "fatal: simulated worktree list failure" >&2
    exit 1
  fi
fi
exec @REAL_GIT@ "$@"
"#;
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let sha = make_gone_branch(&one, "feat/gone", false);
    let fake = fixture.make_fake_git(script);
    let count = fixture.temp.path().join("before-count");
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_COUNT", &count)
        .env("FAKE_FAIL", "1")
        .args([
            "git",
            "--repo",
            "shared/one",
            "prune-branches",
            "--config-dir",
        ])
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("failed to list worktrees"), "{text}");
    assert!(text.contains("simulated worktree list failure"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "refs/heads/feat/gone"]), sha);

    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let sha = make_gone_branch(&one, "feat/gone", false);
    let fake = fixture.make_fake_git(script);
    let count = fixture.temp.path().join("after-count");
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    fixture.with_path(&mut command, &fake);
    command
        .current_dir(&fixture.root)
        .env("FAKE_COUNT", &count)
        .env("FAKE_FAIL", "3")
        .args([
            "git",
            "--repo",
            "shared/one",
            "prune-branches",
            "--config-dir",
        ])
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("failed to delete feat/gone"), "{text}");
    assert!(text.contains("branch restored"), "{text}");
    assert_eq!(git(&one, &["rev-parse", "refs/heads/feat/gone"]), sha);
}

#[test]
fn prune_treats_rebasing_and_bisecting_branches_as_used() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    make_gone_branch(&one, "feat/gone", false);
    git(&one, &["branch", "side"]);
    let worktree = fixture.temp.path().join("linked-worktree");
    git(
        &one,
        &["worktree", "add", "-q", worktree.to_str().unwrap(), "side"],
    );
    git(&worktree, &["checkout", "-q", "--detach", "HEAD"]);
    let common = PathBuf::from(git(
        &one,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ));
    let wt_git = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]));
    let cases = [
        (
            common.join("rebase-merge/head-name"),
            "refs/heads/feat/gone\n",
        ),
        (
            common.join("rebase-apply/head-name"),
            "refs/heads/feat/gone\n",
        ),
        (common.join("BISECT_START"), "feat/gone\n"),
        (
            wt_git.join("rebase-merge/head-name"),
            "refs/heads/feat/gone\n",
        ),
        (
            wt_git.join("rebase-apply/head-name"),
            "refs/heads/feat/gone\n",
        ),
        (wt_git.join("BISECT_START"), "feat/gone\n"),
    ];
    for (state_file, content) in cases {
        write_file(&state_file, content);
        let output = fixture.git(&["--repo", "shared/one", "prune-branches"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert!(text.contains("skipping feat/gone (worktree)"), "{text}");
        assert!(
            git_ok(
                &one,
                &["show-ref", "--verify", "--quiet", "refs/heads/feat/gone"]
            ),
            "{text}"
        );
        if state_file.ends_with("BISECT_START") {
            fs::remove_file(&state_file).unwrap();
        } else {
            fs::remove_dir_all(state_file.parent().unwrap()).unwrap();
        }
    }
}

#[test]
fn prune_reports_missing_module_folders_with_existing_exit_code() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    make_gone_branch(&one, "feat/gone", false);
    fs::remove_dir_all(fixture.module("shared/two")).unwrap();
    let output = fixture.git(&["--repo", "shared", "prune-branches"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Deleted 1 local branch(es) with gone upstream"),
        "{text}"
    );
    let line = stdout(&output);
    let lines: Vec<&str> = line.lines().collect();
    assert_eq!(
        lines.last().copied(),
        Some("Skipped, folder is missing: shared/two"),
        "{text}"
    );
}

#[test]
fn prune_rejects_folder_owned_by_parent_repository_or_empty() {
    let fixture = Fixture::new(&["shared/one"]);
    let one = fixture.module("shared/one");
    let root_head = git(&fixture.root, &["rev-parse", "HEAD"]);
    let root_status = git(&fixture.root, &["status", "--porcelain"]);
    fs::remove_dir_all(&one).unwrap();
    fs::create_dir_all(&one).unwrap();
    let empty = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&empty);
    assert_eq!(empty.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Failed for shared/one: not a standalone git checkout"),
        "{text}"
    );
    write_file(&one.join("child.txt"), "child\n");
    let nested = fixture.git(&["--repo", "shared/one", "prune-branches"]);
    let text = combined(&nested);
    assert_eq!(nested.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Failed for shared/one: not a standalone git checkout"),
        "{text}"
    );
    assert_eq!(git(&fixture.root, &["rev-parse", "HEAD"]), root_head);
    assert_eq!(git(&fixture.root, &["status", "--porcelain"]), root_status);
}
