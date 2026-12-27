//! `kontor worktree add` on real Git workspaces with a local Jira stand-in.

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

fn no_upstream(repo: &Path, branch: &str) -> bool {
    if git_try(
        repo,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            &format!("{branch}@{{u}}"),
        ],
    )
    .status
    .success()
    {
        return false;
    }
    let config = git(repo, &["config", "--local", "--list"]);
    !config.contains(&format!("branch.{branch}.remote="))
        && !config.contains(&format!("branch.{branch}.merge="))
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
fn add_creates_issue_worktree_in_all_layouts_and_keeps_module_checkout() {
    let server = server_with_101();
    for layout in [
        ModuleLayout::InFolder,
        ModuleLayout::ExternalGitDir,
        ModuleLayout::SeparateGitDir,
    ] {
        let fixture = layout_fixture(layout, &["shared/one"], &server.url);
        let module = fixture.module("shared/one");
        let base_commit = head(&module);
        // Move origin/master ahead of the local tracking ref.
        fs::write(module.join("remote-new.txt"), "from remote\n").unwrap();
        git(&module, &["add", "remote-new.txt"]);
        git(&module, &["commit", "-qm", "remote new"]);
        let new_commit = head(&module);
        git(&module, &["push", "-q", "origin", "master"]);
        git(&module, &["reset", "--hard", "-q", "HEAD~1"]);
        git(&module, &["update-ref", "-d", "refs/remotes/origin/master"]);

        // The module's own checkout is on another branch with staged, unstaged
        // and untracked changes; add must leave all of it alone.
        git(&module, &["switch", "-q", "-c", "local-work"]);
        fs::write(module.join("staged.txt"), "staged\n").unwrap();
        git(&module, &["add", "staged.txt"]);
        fs::write(module.join("tracked.txt"), "unstaged change\n").unwrap();
        fs::write(module.join("local-only.txt"), "untracked\n").unwrap();
        let before = (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            files_snapshot(&module),
            refs_snapshot(&module),
        );
        let root_worktrees_before = git(&fixture.root, &["worktree", "list", "--porcelain"]);

        let output = wt(
            &fixture,
            &module,
            &["add", "EXM-101", "--mod", "shared/one"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        assert!(
            text.contains("fix/EXM-101-fix-the-login-crash"),
            "{layout:?}: {text}"
        );
        let created = fixture.root.join(".worktrees/exm-101/one");
        assert!(created.is_dir(), "{layout:?}");
        assert_eq!(branch(&created), "fix/EXM-101-fix-the-login-crash");
        assert_eq!(head(&created), new_commit, "{layout:?}");
        assert!(
            no_upstream(&created, "fix/EXM-101-fix-the-login-crash"),
            "{layout:?}: new branch must have no upstream"
        );
        assert_eq!(
            git(&created, &["rev-parse", "HEAD^"]),
            base_commit,
            "{layout:?}"
        );
        let module_common = PathBuf::from(git(&module, &["rev-parse", "--git-common-dir"]));
        let module_common = if module_common.is_absolute() {
            module_common
        } else {
            module.join(module_common)
        };
        let created_common = PathBuf::from(git(&created, &["rev-parse", "--git-common-dir"]));
        let created_common = if created_common.is_absolute() {
            created_common
        } else {
            created.join(created_common)
        };
        assert_eq!(
            created_common.canonicalize().unwrap(),
            module_common.canonicalize().unwrap(),
            "{layout:?}"
        );
        assert_eq!(branch(&module), "local-work", "{layout:?}");
        assert_eq!(head(&module), base_commit, "{layout:?}");
        assert_eq!(status(&module), before.2, "{layout:?}");
        assert_eq!(index_state(&module), before.3, "{layout:?}");
        assert_eq!(files_snapshot(&module), before.4, "{layout:?}");
        let refs_after = refs_snapshot(&module);
        assert_eq!(
            refs_after.get("refs/heads/local-work"),
            before.5.get("refs/heads/local-work"),
            "{layout:?}"
        );
        assert_eq!(
            refs_after
                .get("refs/remotes/origin/master")
                .map(String::as_str),
            Some(new_commit.as_str()),
            "{layout:?}"
        );
        assert_eq!(
            git(&created, &["rev-parse", "HEAD"]),
            new_commit,
            "{layout:?}"
        );
        assert_eq!(
            git(&fixture.root, &["worktree", "list", "--porcelain"]),
            root_worktrees_before,
            "{layout:?}: superproject worktree list changed"
        );

        // Lowercase issue keys address the same folder and derive the same branch.
        let output = wt(
            &fixture,
            &module,
            &["add", "exm-102", "--mod", "shared/one"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        let second = fixture.root.join(".worktrees/exm-102/one");
        assert!(second.is_dir(), "{layout:?}");
        assert_eq!(
            branch(&second),
            "feat/EXM-102-add-login-tests",
            "{layout:?}"
        );
        let _ = base_commit;
    }
}

#[test]
fn add_and_remove_refuse_main_repository_before_catalog_resolution() {
    let server = server_with_101();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &server.url);
    let module = fixture.module("shared/one");
    fs::remove_file(fixture.root.join("modules.yml")).unwrap();
    for token in [".", "root", "example-root", "all"] {
        for command in ["add", "remove"] {
            let args = if command == "add" {
                vec!["add", "EXM-101", "--mod", token]
            } else {
                vec!["remove", "EXM-101", "--mod", token]
            };
            let output = wt(&fixture, &module, &args);
            let text = combined(&output);
            assert_eq!(output.status.code(), Some(1), "{command} {token}: {text}");
            assert!(text.contains("superproject"), "{command} {token}: {text}");
            assert!(
                text.contains("submodule object store"),
                "{command} {token}: {text}"
            );
        }
    }
    assert!(!fixture.root.join(".worktrees").exists());
    assert_eq!(branch(&module), "master");
}

#[test]
fn add_refuses_missing_module_free_words_and_unsafe_mod_values() {
    let server = server_with_101();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &server.url);
    // Module absent from disk: refused plainly, never cloned.
    let output = wt(
        &fixture,
        &fixture.root,
        &["add", "EXM-101", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("not on disk"), "{text}");
    assert!(!fixture.root.join("shared/one").exists());
    assert!(!fixture.root.join(".worktrees").exists());

    let module = fixture.module("shared/one");
    let before_refs = refs_snapshot(&module);
    for issue in ["cat-99", "../outside", "EXM-1/x", "EXM-101\n", "EXM-101-2"] {
        let output = wt(&fixture, &module, &["add", issue, "--mod", "shared/one"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{issue:?}: {text}");
        assert!(
            text.contains("not a Jira key") || text.contains("invalid"),
            "{issue:?}: {text}"
        );
    }
    let output = wt(
        &fixture,
        &module,
        &["add", "-EXM-101", "--mod", "shared/one"],
    );
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    for token in ["../outside", "/tmp", "shared/..", "shared/one/"] {
        let output = wt(&fixture, &module, &["add", "EXM-101", "--mod", token]);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{token}: {text}");
    }
    let output = wt(&fixture, &module, &["add", "EXM-101", "--mod=-bad"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    assert!(!fixture.root.join(".worktrees").exists());
    assert!(!fixture.root.join("shared").join("outside").exists());
    assert_eq!(refs_snapshot(&module), before_refs);
    assert_eq!(branch(&module), "master");
}

#[test]
fn add_refuses_existing_empty_file_and_symlink_targets_without_branch_or_fetch() {
    let server = server_with_101();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &server.url);
    let module = fixture.module("shared/one");
    // Move remote ahead so any fetch would show up in the refs snapshot.
    fs::write(module.join("remote-new.txt"), "from remote\n").unwrap();
    git(&module, &["add", "remote-new.txt"]);
    git(&module, &["commit", "-qm", "remote new"]);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["reset", "--hard", "-q", "HEAD~1"]);
    git(&module, &["update-ref", "-d", "refs/remotes/origin/master"]);
    let before_refs = refs_snapshot(&module);
    let before_files = files_snapshot(&fixture.root);

    let empty_target = fixture.root.join(".worktrees/exm-101/one");
    fs::create_dir_all(&empty_target).unwrap();
    let output = wt(
        &fixture,
        &module,
        &["add", "EXM-101", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("already exists"), "{text}");
    assert!(empty_target.is_dir());
    assert_eq!(fs::read_dir(&empty_target).unwrap().count(), 0);
    assert_eq!(refs_snapshot(&module), before_refs, "refused add fetched");
    assert_eq!(files_snapshot(&fixture.root), before_files);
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

    let file_target = fixture.root.join(".worktrees/exm-102/one");
    fs::create_dir_all(file_target.parent().unwrap()).unwrap();
    fs::write(&file_target, "someone else's file\n").unwrap();
    let output = wt(
        &fixture,
        &module,
        &["add", "EXM-102", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("already exists"), "{text}");
    assert_eq!(
        fs::read_to_string(&file_target).unwrap(),
        "someone else's file\n"
    );
    assert_eq!(refs_snapshot(&module), before_refs);

    let outside = fixture.temp.path().join("outside-dir");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "keep\n").unwrap();
    let link_target = fixture.root.join(".worktrees/exm-103/one");
    fs::create_dir_all(link_target.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link_target).unwrap();
    let output = wt(
        &fixture,
        &module,
        &["add", "EXM-103", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("symlink") || text.contains("already exists"),
        "{text}"
    );
    assert!(
        fs::symlink_metadata(&link_target)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep\n"
    );
    assert_eq!(refs_snapshot(&module), before_refs);

    let linked_parent_target = fixture.root.join(".worktrees/exm-104");
    fs::create_dir_all(fixture.root.join(".worktrees")).unwrap();
    std::os::unix::fs::symlink(&outside, &linked_parent_target).unwrap();
    let output = wt(
        &fixture,
        &module,
        &["add", "EXM-104", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("symlink") || text.contains("Refusing"),
        "{text}"
    );
    assert!(!outside.join("one").exists());
    assert_eq!(refs_snapshot(&module), before_refs);
}

#[test]
fn add_dry_run_and_fetch_failure_change_nothing() {
    let server = server_with_101();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/one"], &server.url);
    let module = fixture.module("shared/one");
    let marker = fixture.temp.path().join("dry-run-fetch");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch":
    open(os.environ["KONTOR_TEST_MARK"], "w").write("fetch")
    sys.exit(42)
"#,
    );
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        refs_snapshot(&module),
        files_snapshot(&fixture.root),
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    let output = command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_MARK", &marker)
        .arg("worktree")
        .args([
            "add",
            "EXM-101",
            "--mod",
            "shared/one",
            "--dry-run",
            "--verbose",
        ])
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .output()
        .unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("fetch"), "{text}");
    assert!(text.contains("worktree"), "{text}");
    assert!(text.contains("fix/EXM-101-fix-the-login-crash"), "{text}");
    assert!(!marker.exists(), "dry run fetched");
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            refs_snapshot(&module),
            files_snapshot(&fixture.root)
        ),
        before
    );

    git(&module, &["remote", "remove", "origin"]);
    let before_fail = (
        branch(&module),
        head(&module),
        refs_snapshot(&module),
        files_snapshot(&fixture.root),
    );
    let output = wt(
        &fixture,
        &module,
        &["add", "EXM-101", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Cannot create worktree:"), "{text}");
    assert!(!text.contains("Cannot create task branch:"), "{text}");
    assert!(text.contains("failed to refresh origin/master"), "{text}");
    assert_eq!(
        (
            branch(&module),
            head(&module),
            refs_snapshot(&module),
            files_snapshot(&fixture.root)
        ),
        before_fail
    );
}

#[test]
fn add_refuses_existing_branch_with_and_without_dry_run() {
    let server = server_with_101();
    let fixture = layout_fixture(ModuleLayout::InFolder, &["shared/25"], &server.url);
    let module = fixture.module("shared/25");
    let branch_name = "fix/EXM-101-fix-the-login-crash";
    git(&module, &["branch", branch_name]);
    let marker = fixture.temp.path().join("branch-exists-fetch");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch":
    open(os.environ["KONTOR_TEST_MARK"], "w").write("fetch")
    sys.exit(42)
"#,
    );
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        refs_snapshot(&module),
        files_snapshot(&fixture.root),
        git(&module, &["worktree", "list", "--porcelain"]),
    );
    for extra in [Some("--dry-run"), None] {
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        command
            .env("PATH", path_with_wrapper(&wrapper))
            .env("KONTOR_TEST_MARK", &marker)
            .arg("worktree")
            .args(["add", "EXM-101", "--mod", "shared/25"]);
        if let Some(extra) = extra {
            command.arg(extra);
        }
        let output = command
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root)
            .output()
            .unwrap();
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(128), "{extra:?}: {text}");
        assert!(text.contains("already exists"), "{extra:?}: {text}");
        assert!(text.contains(branch_name), "{extra:?}: {text}");
        assert!(
            !marker.exists(),
            "{extra:?}: existing branch reached fetch: {text}"
        );
        assert!(
            !fixture.root.join(".worktrees").exists(),
            "{extra:?}: existing branch created a folder: {text}"
        );
        assert_eq!(
            (
                branch(&module),
                head(&module),
                status(&module),
                index_state(&module),
                refs_snapshot(&module),
                files_snapshot(&fixture.root),
                git(&module, &["worktree", "list", "--porcelain"]),
            ),
            before,
            "{extra:?}: existing branch attempt changed state"
        );
    }
}
