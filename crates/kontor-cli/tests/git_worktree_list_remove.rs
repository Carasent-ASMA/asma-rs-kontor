//! `kontor worktree list|remove` on real Git workspaces in all module layouts.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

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

fn layouts() -> [ModuleLayout; 3] {
    [
        ModuleLayout::InFolder,
        ModuleLayout::ExternalGitDir,
        ModuleLayout::SeparateGitDir,
    ]
}

fn issue_server() -> JiraServer {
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

fn worktree_path(fixture: &Fixture, slug: &str, repo: &str) -> PathBuf {
    fixture
        .root
        .canonicalize()
        .unwrap()
        .join(".worktrees")
        .join(slug)
        .join(repo)
}

fn add_issue(fixture: &Fixture, module: &Path, issue: &str, module_path: &str) -> PathBuf {
    let output = wt(fixture, module, &["add", issue, "--mod", module_path]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let slug = issue.to_ascii_lowercase();
    worktree_path(fixture, &slug, module_path.rsplit('/').next().unwrap())
}

fn assert_refused(output: &Output, needle: &str, context: &str) {
    let text = combined(output);
    assert_ne!(output.status.code(), Some(0), "{context}: {text}");
    assert!(
        text.contains(needle),
        "{context}: expected '{needle}' in: {text}"
    );
}

fn assert_removed(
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

#[test]
fn list_and_remove_child_worktrees_in_all_layouts() {
    let server = issue_server();
    for layout in layouts() {
        let fixture = layout_fixture(layout, &["shared/one", "shared/two"], &server.url);
        let one = fixture.module("shared/one");
        let two = fixture.module("shared/two");
        let first = add_issue(&fixture, &one, "EXM-101", "shared/one");
        let second = add_issue(&fixture, &two, "EXM-102", "shared/two");
        let first_branch = branch(&first);
        let second_branch = branch(&second);
        let first_head: String = head(&first).chars().take(12).collect();
        let second_head: String = head(&second).chars().take(12).collect();

        // No --mod lists every catalog module and ends with the total.
        let output = wt(&fixture, &fixture.root, &["list"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(lines.len(), 3, "{layout:?}: {text}");
        assert_eq!(
            lines[0],
            format!(
                "shared/one  {first_branch}  {first_head}  {}",
                first.display()
            ),
            "{layout:?}"
        );
        assert_eq!(
            lines[1],
            format!(
                "shared/two  {second_branch}  {second_head}  {}",
                second.display()
            ),
            "{layout:?}"
        );
        assert_eq!(lines[2], "2 child worktree(s)", "{layout:?}");

        // Omitted --mod, each root alias and group scope are allowed for list.
        for scope in [
            None,
            Some("root"),
            Some("."),
            Some("all"),
            Some("example-root"),
        ] {
            let mut args = vec!["list"];
            if let Some(scope) = scope {
                args.push("--mod");
                args.push(scope);
            }
            let output = wt(&fixture, &fixture.root, &args);
            let text = combined(&output);
            assert_eq!(
                output.status.code(),
                Some(0),
                "{layout:?} {scope:?}: {text}"
            );
            assert!(
                text.contains("2 child worktree(s)"),
                "{layout:?} {scope:?}: {text}"
            );
        }
        for (scope, count) in [("shared", 2), ("shared/one", 1), ("two", 1)] {
            let output = wt(&fixture, &fixture.root, &["list", "--mod", scope]);
            let text = combined(&output);
            assert_eq!(output.status.code(), Some(0), "{layout:?} {scope}: {text}");
            assert!(
                text.contains(&format!("{count} child worktree(s)")),
                "{layout:?} {scope}: {text}"
            );
        }
        let output = wt(&fixture, &fixture.root, &["list", "--mod", "missing"]);
        assert_refused(
            &output,
            "Scope not found",
            &format!("{layout:?} list missing"),
        );

        // Dry run changes nothing and shows the git command it would run.
        let refs_before = refs_snapshot(&one);
        let files_before = files_snapshot(&fixture.root);
        let output = wt(
            &fixture,
            &one,
            &["remove", "EXM-101", "--mod", "shared/one", "--dry-run"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        assert!(text.contains("worktree remove"), "{layout:?}: {text}");
        assert!(
            text.contains("Dry run: would remove worktree"),
            "{layout:?}: {text}"
        );
        assert!(first.is_dir(), "{layout:?}");
        assert_eq!(refs_snapshot(&one), refs_before, "{layout:?}");
        assert_eq!(files_snapshot(&fixture.root), files_before, "{layout:?}");

        // Real removal deletes only the worktree folder and an empty slug directory.
        git(&first, &["tag", "keep-tag"]);
        let slug_dir = fixture.root.join(".worktrees/exm-101");
        let refs_before = refs_snapshot(&one);
        assert!(refs_before.contains_key("refs/tags/keep-tag"), "{layout:?}");
        assert_removed(
            &fixture,
            &one,
            "EXM-101",
            "shared/one",
            &first,
            &first_branch,
        );
        assert!(
            !slug_dir.exists(),
            "{layout:?}: empty slug folder should be removed"
        );
        assert_eq!(
            refs_snapshot(&one),
            refs_before,
            "{layout:?}: remove touched refs"
        );
        assert!(
            git_try(
                &one,
                &["cat-file", "-e", &format!("{first_branch}^{{commit}}")]
            )
            .status
            .success(),
            "{layout:?}: branch commit disappeared"
        );
        assert!(
            one.join(".git").exists(),
            "{layout:?}: canonical clone removed"
        );
        assert!(
            two.join(".git").exists(),
            "{layout:?}: sibling module removed"
        );

        // A non-empty slug directory is preserved.
        let keep = slug_dir.clone();
        fs::create_dir_all(&keep).unwrap();
        fs::write(keep.join("keep.txt"), "keep\n").unwrap();
        assert_removed(
            &fixture,
            &two,
            "EXM-102",
            "shared/two",
            &second,
            &second_branch,
        );
        assert!(keep.is_dir(), "{layout:?}: non-empty slug folder removed");
        assert_eq!(fs::read_to_string(keep.join("keep.txt")).unwrap(), "keep\n");
        assert!(fixture.root.join(".worktrees").is_dir(), "{layout:?}");

        // No child worktrees left.
        let output = wt(&fixture, &fixture.root, &["list"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        assert!(
            text.contains("No child worktrees found"),
            "{layout:?}: {text}"
        );
    }
}

#[test]
fn list_marks_gone_folders_and_scope_filters_items() {
    let server = issue_server();
    let fixture = layout_fixture(
        ModuleLayout::InFolder,
        &["shared/one", "shared/two", "other/three"],
        &server.url,
    );
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    let three = fixture.module("other/three");
    let first = add_issue(&fixture, &one, "EXM-101", "shared/one");
    let second = add_issue(&fixture, &two, "EXM-102", "shared/two");
    let third = add_issue(&fixture, &three, "EXM-101", "other/three");
    fs::remove_dir_all(&second).unwrap();

    let output = wt(&fixture, &fixture.root, &["list"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("{} (gone)", second.display())),
        "{text}"
    );
    assert!(text.contains(&first.display().to_string()), "{text}");
    assert!(text.contains(&third.display().to_string()), "{text}");
    assert!(text.contains("3 child worktree(s)"), "{text}");

    let output = wt(&fixture, &fixture.root, &["list", "--mod", "shared"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("2 child worktree(s)"), "{text}");
    assert!(!text.contains("other/three"), "{text}");
    assert!(text.contains("(gone)"), "{text}");

    let output = wt(&fixture, &fixture.root, &["list", "--mod", "other/three"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("1 child worktree(s)"), "{text}");
    assert!(text.contains("other/three"), "{text}");
    assert!(!text.contains("shared/one"), "{text}");
}

#[test]
fn list_reports_detached_head_as_detached() {
    let server = issue_server();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &server.url);
    let module = fixture.module("shared/one");
    let target = add_issue(&fixture, &module, "EXM-101", "shared/one");
    git(&target, &["switch", "--detach", "-q", "HEAD"]);
    let output = wt(&fixture, &fixture.root, &["list", "--mod", "shared/one"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("shared/one  detached  "), "{text}");
    assert!(text.contains(&format!("  {}", target.display())), "{text}");
}

#[test]
fn remove_accepts_existing_free_form_worktree_slug() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let target = worktree_path(&fixture, "cat-99", "one");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        &module,
        &[
            "worktree",
            "add",
            "-q",
            target.to_str().unwrap(),
            "-b",
            "case/cat-99",
            "HEAD",
        ],
    );

    let output = wt(
        &fixture,
        &module,
        &["remove", "cat-99", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Worktree removed"), "{text}");
    assert!(!target.exists(), "{text}");
    assert!(
        git_try(
            &module,
            &["show-ref", "--verify", "--quiet", "refs/heads/case/cat-99"]
        )
        .status
        .success(),
        "remove must keep the free-form worktree branch"
    );
}

#[test]
fn remove_sees_untracked_files_when_status_config_hides_them() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let target = worktree_path(&fixture, "exm-450", "one");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        &module,
        &[
            "worktree",
            "add",
            "-q",
            target.to_str().unwrap(),
            "-b",
            "case/hidden",
            "HEAD",
        ],
    );
    git(&module, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(target.join("new.txt"), "new\n").unwrap();
    assert_eq!(
        git(&target, &["status", "--porcelain"]),
        "",
        "configuration should hide the untracked file from plain git status"
    );

    let output = wt(
        &fixture,
        &module,
        &["remove", "EXM-450", "--mod", "shared/one", "--force"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("modified or untracked"), "{text}");
    assert_eq!(fs::read_to_string(target.join("new.txt")).unwrap(), "new\n");
    assert!(target.is_dir());
}
