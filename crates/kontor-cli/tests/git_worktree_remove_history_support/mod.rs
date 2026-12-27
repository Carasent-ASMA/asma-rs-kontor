//! Shared helpers for the `kontor worktree remove` history-layout test.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use super::support::*;

pub(super) fn wt(fixture: &Fixture, cwd: &Path, args: &[&str]) -> Output {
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

pub(super) fn layout_fixture(layout: ModuleLayout, entries: &[&str], site: &str) -> Fixture {
    match layout {
        ModuleLayout::InFolder => Fixture::new_with_site(entries, Some(site)),
        ModuleLayout::ExternalGitDir => Fixture::new_submodule_layout(entries, Some(site)),
        ModuleLayout::SeparateGitDir => Fixture::new_separate_git_dir_layout(entries, Some(site)),
    }
}

pub(super) fn layouts() -> [ModuleLayout; 3] {
    [
        ModuleLayout::InFolder,
        ModuleLayout::ExternalGitDir,
        ModuleLayout::SeparateGitDir,
    ]
}

pub(super) fn issue_server() -> JiraServer {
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

pub(super) fn worktree_path(fixture: &Fixture, slug: &str, repo: &str) -> PathBuf {
    fixture
        .root
        .canonicalize()
        .unwrap()
        .join(".worktrees")
        .join(slug)
        .join(repo)
}

pub(super) fn direct_worktree(
    module: &Path,
    fixture: &Fixture,
    slug: &str,
    branch: &str,
) -> PathBuf {
    let target = worktree_path(fixture, slug, "one");
    create_parent(&target);
    git(
        module,
        &[
            "worktree",
            "add",
            "-q",
            target.to_str().unwrap(),
            "-b",
            branch,
            "HEAD",
        ],
    );
    target
}

pub(super) fn create_parent(target: &Path) {
    fs::create_dir_all(target.parent().unwrap()).unwrap();
}

pub(super) fn commit_file(worktree: &Path, name: &str, content: &str) -> String {
    fs::write(worktree.join(name), content).unwrap();
    git(worktree, &["add", name]);
    git(worktree, &["commit", "-qm", &format!("add {name}")]);
    head(worktree)
}

pub(super) fn push_branch(module: &Path, worktree: &Path) -> String {
    let branch_name = branch(worktree);
    git(
        worktree,
        &[
            "push",
            "-q",
            "origin",
            &format!("HEAD:refs/heads/{branch_name}"),
        ],
    );
    git(module, &["fetch", "-q", "origin"]);
    branch_name
}

pub(super) fn assert_refused(output: &Output, needle: &str, context: &str) {
    let text = combined(output);
    assert_ne!(output.status.code(), Some(0), "{context}: {text}");
    assert!(
        text.contains(needle),
        "{context}: expected '{needle}' in: {text}"
    );
}

pub(super) fn assert_removed(
    fixture: &Fixture,
    module: &Path,
    issue: &str,
    module_path: &str,
    target: &Path,
    branch_name: &str,
) {
    let output = wt(fixture, module, &["remove", issue, "--mod", module_path]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Worktree removed"), "{text}");
    assert!(!target.exists(), "{text}");
    assert!(
        git_try(
            module,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch_name}")
            ]
        )
        .status
        .success(),
        "remove must keep the branch"
    );
}
