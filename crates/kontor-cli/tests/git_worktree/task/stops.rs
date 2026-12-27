//! Preflight holds must preserve both the assigned checkout and its Git metadata.

use super::{BRANCH, CONFIG, Case, Project, WRITER, git, init, result};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const BASE: &str = "refs/remotes/origin/stable/v2";
const LINK: &str = "nested/component";
const UNSUPPORTED: &str = "unsupported_index_or_gitlink";

fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
    let mut entries = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        let bytes = if meta.is_dir() {
            entries.extend(snapshot(&path));
            Vec::new()
        } else {
            assert!(meta.is_file(), "unexpected fixture entry {path:?}");
            fs::read(&path).unwrap()
        };
        entries.insert(path, (meta.permissions().mode(), bytes));
    }
    entries
}

fn refused(c: &Case, rule: &str) {
    let before = snapshot(&c.p.root);
    let reply = c.run(2);
    assert!(!c.intent().exists());
    assert!(snapshot(&c.p.root) == before, "{rule} changed the fixture");
    assert_eq!(reply["dispatched"], false, "{reply}");
    assert_eq!(reply["rule"], rule, "{reply}");
}

fn stage_link(c: &Case, root: &Path) {
    let link = format!("160000,{},{}", c.p.pin, LINK);
    git(root, &["update-index", "--add", "--cacheinfo", &link]);
    assert!(git(root, &["ls-files", "--stage", "--", LINK]).starts_with("160000 "));
}

fn pin_head(c: &mut Case, head: String) {
    git(
        &c.p.target,
        &["update-ref", &format!("refs/heads/{BRANCH}"), &head],
    );
    git(
        &c.p.target,
        &[
            "update-ref",
            &format!("refs/remotes/origin/{BRANCH}"),
            &head,
        ],
    );
    c.head = head;
}

fn pin_base(c: &mut Case, base: String) {
    git(&c.p.root, &["update-ref", BASE, &base]);
    c.base = base;
}

#[test]
fn staged_gitlink_is_detected_before_generic_dirt() {
    let c = Case::new(false, false);
    stage_link(&c, &c.p.target);
    refused(&c, UNSUPPORTED);
}

fn committed_link() -> Case {
    let mut c = Case::new(false, false);
    stage_link(&c, &c.p.target);
    git(&c.p.target, &["commit", "-m", "link on task"]);
    let head = git(&c.p.target, &["rev-parse", "HEAD"]);
    pin_head(&mut c, head);
    assert!(git(&c.p.target, &["ls-tree", "-r", "HEAD", "--", LINK]).starts_with("160000 "));
    c
}

#[test]
fn committed_task_gitlink_is_unsupported() {
    refused(&committed_link(), UNSUPPORTED);
}

#[test]
fn staged_removal_cannot_hide_a_task_gitlink() {
    let c = committed_link();
    git(&c.p.target, &["update-index", "--force-remove", "--", LINK]);
    assert!(git(&c.p.target, &["ls-files", "--", LINK]).is_empty());
    assert_eq!(git(&c.p.target, &["diff", "--cached", "--name-only"]), LINK);
    refused(&c, UNSUPPORTED);
}

#[test]
fn nested_gitlink_only_in_pinned_base_is_unsupported() {
    let mut c = Case::new(false, false);
    stage_link(&c, &c.p.root);
    git(&c.p.root, &["commit", "-m", "link on base"]);
    let base = git(&c.p.root, &["rev-parse", "HEAD"]);
    pin_base(&mut c, base);
    assert!(git(&c.p.target, &["ls-tree", "-r", &c.base, "--", LINK]).starts_with("160000 "));
    assert!(git(&c.p.target, &["ls-files", "--", LINK]).is_empty());
    assert!(git(&c.p.target, &["status", "--porcelain"]).is_empty());
    refused(&c, UNSUPPORTED);
}

#[test]
fn skip_worktree_cannot_conceal_a_local_edit() {
    let c = Case::new(false, false);
    git(&c.p.target, &["update-index", "--skip-worktree", "tracked"]);
    fs::write(c.p.target.join("tracked"), "preserve this edit").unwrap();
    assert_eq!(
        git(&c.p.target, &["ls-files", "-v", "tracked"]),
        "S tracked"
    );
    refused(&c, UNSUPPORTED);
}

#[test]
fn sparse_checkout_setting_alone_stops_the_writer() {
    let c = Case::new(false, false);
    git(&c.p.target, &["config", "core.sparseCheckout", "true"]);
    refused(&c, "unsupported_git_execution_settings");
}

#[test]
fn recorded_resolutions_are_preserved_without_explicit_rerere_settings() {
    let c = Case::new(false, false);
    let cache = c.p.root.join(".git/rr-cache");
    fs::create_dir(&cache).unwrap();
    fs::write(cache.join("saved"), "recorded resolution").unwrap();
    refused(&c, "unsupported_rerere_state");
}

#[test]
fn in_progress_files_and_directories_are_never_consumed() {
    let c = Case::new(false, false);
    let dir = c.git_dir();
    for marker in [
        "MERGE_HEAD",
        "MERGE_MSG",
        "SQUASH_MSG",
        "MERGE_RR",
        "HEAD.lock",
        "MERGE_AUTOSTASH",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "BISECT_LOG",
        "index.lock",
    ] {
        let path = dir.join(marker);
        assert!(!path.exists(), "fixture already has {marker}");
        fs::write(&path, format!("{}\n", c.head)).unwrap();
        refused(&c, "existing_git_operation");
        fs::remove_file(path).unwrap();
    }
    for marker in ["rebase-apply", "rebase-merge", "sequencer"] {
        let path = dir.join(marker);
        fs::create_dir(&path).unwrap();
        let file = path.join("head");
        fs::write(&file, &c.head).unwrap();
        refused(&c, "existing_git_operation");
        fs::remove_file(file).unwrap();
        fs::remove_dir(path).unwrap();
    }
}

#[test]
fn shallow_boundary_stops_the_writer() {
    let c = Case::new(false, false);
    fs::write(c.p.root.join(".git/shallow"), format!("{}\n", c.p.pin)).unwrap();
    assert_eq!(
        git(&c.p.target, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    refused(&c, "unsupported_git_history");
}

#[test]
fn replacement_ref_stops_the_writer_even_with_replacements_disabled() {
    let c = Case::new(false, false);
    git(
        &c.p.root,
        &["update-ref", &format!("refs/replace/{}", c.head), &c.base],
    );
    refused(&c, "unsupported_git_history");
}

#[test]
fn graft_file_stops_the_writer() {
    let c = Case::new(false, false);
    fs::write(c.p.root.join(".git/info/grafts"), format!("{}\n", c.p.pin)).unwrap();
    refused(&c, "unsupported_git_history");
}

#[test]
fn criss_cross_history_stops_normal_and_dormant_filter_paths() {
    let mut c = Case::new(false, false);
    let merge = |first: &str, second: &str| {
        git(
            &c.p.target,
            &[
                "commit-tree",
                &format!("{first}^{{tree}}"),
                "-p",
                first,
                "-p",
                second,
                "-m",
                "join",
            ],
        )
    };
    let head = merge(&c.head, &c.base);
    let base = merge(&c.base, &c.head);
    let mut expected = [c.head.clone(), c.base.clone()];
    expected.sort();
    pin_head(&mut c, head);
    pin_base(&mut c, base);
    let bases = git(&c.p.target, &["merge-base", "--all", "HEAD", &c.base]);
    let mut actual: Vec<_> = bases.lines().collect();
    actual.sort();
    assert_eq!(actual, expected);
    refused(&c, "ambiguous_merge_base");
    for (key, value) in [
        ("filter.lfs.clean", "git-lfs clean -- %f"),
        ("filter.lfs.smudge", "git-lfs smudge -- %f"),
        ("filter.lfs.process", "git-lfs filter-process"),
        ("filter.lfs.required", "true"),
    ] {
        git(&c.p.target, &["config", key, value]);
    }
    refused(&c, "ambiguous_merge_base");
}

fn hook(path: &Path, mode: u32) {
    assert!(!path.exists());
    fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn executable_post_index_hook_stops_the_writer() {
    let c = Case::new(false, false);
    hook(&c.p.root.join(".git/hooks/post-index-change"), 0o700);
    refused(&c, "unsupported_git_hook");
}

#[test]
fn configured_hooks_directory_is_honored() {
    let c = Case::new(false, false);
    let custom = c.p.root.join("custom hooks");
    fs::create_dir(&custom).unwrap();
    git(
        &c.p.target,
        &["config", "core.hooksPath", custom.to_str().unwrap()],
    );
    hook(&custom.join("post-index-change"), 0o700);
    refused(&c, "unsupported_git_hook");
}

#[test]
fn non_executable_hook_is_inert() {
    let c = Case::new(false, false);
    hook(&c.p.root.join(".git/hooks/post-index-change"), 0o600);
    let before = snapshot(&c.p.root);
    let reply = result(c.command("operator", "check").output().unwrap(), 0);
    assert_eq!(reply["body"]["result"], "eligible");
    assert!(before == snapshot(&c.p.root));
}

#[test]
fn main_checkout_is_not_an_assigned_linked_worktree() {
    let mut p = Project::new();
    fs::write(
        p.root.join("orchestration/orchestration.yml"),
        format!("{CONFIG}{WRITER}"),
    )
    .unwrap();
    p.target = p.root.join("trees/tasks/ice-9-second/api");
    let base = init(&p.target, "server", "trunk");
    git(&p.target, &["branch", "-m", BRANCH]);
    git(
        &p.target,
        &[
            "-c",
            "user.name=Example",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-am",
            "task",
        ],
    );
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
    let source = p.root.join("backend/api");
    git(
        &p.target,
        &[
            "worktree",
            "add",
            "--detach",
            source.to_str().unwrap(),
            &base,
        ],
    );
    let c = Case {
        p,
        head,
        base,
        module: true,
    };
    assert_eq!(c.git_dir(), c.p.target.join(".git"));
    refused(&c, "invalid_task_git_directory");
}

#[test]
fn matching_branch_in_foreign_common_directory_is_not_the_registered_checkout() {
    let mut c = Case::new(false, false);
    let foreign = Case::new(false, false);
    // Keep the old registration intact while another repository occupies the path.
    fs::rename(&c.p.target, c.p.root.join("preserved")).unwrap();
    git(
        &foreign.p.root,
        &[
            "worktree",
            "move",
            foreign.p.target.to_str().unwrap(),
            c.p.target.to_str().unwrap(),
        ],
    );
    c.head = foreign.head;
    c.base = foreign.base;
    assert!(
        git(&c.p.root, &["worktree", "list", "--porcelain"]).contains(c.p.target.to_str().unwrap())
    );
    assert!(
        c.git_dir()
            .starts_with(foreign.p.root.join(".git/worktrees"))
    );
    let before = snapshot(&foreign.p.root);
    refused(&c, "worktree_readback_mismatch");
    assert!(before == snapshot(&foreign.p.root));
}
