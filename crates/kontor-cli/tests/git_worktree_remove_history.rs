//! History and error rules for `kontor worktree remove` in all module layouts.

#[path = "git_branch_support/mod.rs"]
mod support;

#[path = "git_worktree_remove_history_support/mod.rs"]
mod helpers;

use std::fs;
use std::path::Path;

use helpers::*;
use support::*;

#[test]
fn remove_history_rules_hold_in_all_layouts() {
    let server = issue_server();
    for layout in layouts() {
        let fixture = layout_fixture(layout, &["shared/one"], &server.url);
        let module = fixture.module("shared/one");

        // Pushed commit: allowed without force; branch stays.
        let pushed = direct_worktree(&module, &fixture, "exm-301", "case/pushed");
        commit_file(&pushed, "pushed.txt", "pushed\n");
        let pushed_branch = push_branch(&module, &pushed);
        assert_removed(
            &fixture,
            &module,
            "EXM-301",
            "shared/one",
            &pushed,
            &pushed_branch,
        );

        // Not pushed: refused, names the commit, --convert force removes and keeps branch.
        let local = direct_worktree(&module, &fixture, "exm-302", "case/local");
        let local_commit = commit_file(&local, "local.txt", "local\n");
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-302", "--mod", "shared/one"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{layout:?}: {text}");
        assert!(
            text.contains("commit(s) absent from remotes"),
            "{layout:?}: {text}"
        );
        assert!(text.contains(&local_commit[..12]), "{layout:?}: {text}");
        assert!(local.is_dir(), "{layout:?}");
        let output = wt(
            &fixture,
            &module,
            &[
                "remove",
                "EXM-302",
                "--mod",
                "shared/one",
                "--force",
                "--dry-run",
            ],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        assert!(
            text.contains("Force removal discards"),
            "{layout:?}: {text}"
        );
        assert!(local.is_dir(), "{layout:?}: dry run removed the worktree");
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-302", "--mod", "shared/one", "--force"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        assert!(
            text.contains("Force removal discards"),
            "{layout:?}: {text}"
        );
        assert!(text.contains(&local_commit[..12]), "{layout:?}: {text}");
        assert!(!local.exists(), "{layout:?}");
        assert!(
            git_try(
                &module,
                &["show-ref", "--verify", "--quiet", "refs/heads/case/local"]
            )
            .status
            .success(),
            "{layout:?}: force removal deleted the branch"
        );

        // Squashed remote history: tree already reachable from remote master.
        let squashed = direct_worktree(&module, &fixture, "exm-303", "case/squashed");
        commit_file(&squashed, "feature-one.txt", "one\n");
        let tip = commit_file(&squashed, "feature-two.txt", "two\n");
        let branch_name = push_branch(&module, &squashed);
        let tip_tree = git(&squashed, &["rev-parse", &format!("{tip}^{{tree}}")]);
        let base = git(&module, &["rev-parse", "origin/master"]);
        let squash = git(
            &module,
            &[
                "commit-tree",
                &tip_tree,
                "-p",
                &base,
                "-m",
                "squash feature",
            ],
        );
        git(&module, &["update-ref", "refs/heads/squash-temp", &squash]);
        git(
            &module,
            &[
                "push",
                "-q",
                "origin",
                "refs/heads/squash-temp:refs/heads/master",
            ],
        );
        git(&module, &["update-ref", "-d", "refs/heads/squash-temp"]);
        git(
            &module,
            &[
                "push",
                "-q",
                "origin",
                &format!(":refs/heads/{branch_name}"),
            ],
        );
        git(&module, &["fetch", "--prune", "-q", "origin"]);
        assert_removed(
            &fixture,
            &module,
            "EXM-303",
            "shared/one",
            &squashed,
            &branch_name,
        );

        // Message-only amend of pushed work: same tree, allowed.
        let amended = direct_worktree(&module, &fixture, "exm-304", "case/amended");
        let original = commit_file(&amended, "amended.txt", "v1\n");
        let branch_name = push_branch(&module, &amended);
        git(
            &amended,
            &["commit", "-q", "--amend", "-m", "rewritten message"],
        );
        let amended_head = head(&amended);
        assert_ne!(amended_head, original, "{layout:?}");
        assert_removed(
            &fixture,
            &module,
            "EXM-304",
            "shared/one",
            &amended,
            &branch_name,
        );

        // Revert of own unpublished work: refused and names both commits; force works.
        let reverted = direct_worktree(&module, &fixture, "exm-305", "case/reverted");
        let changed = commit_file(&reverted, "tracked.txt", "changed\n");
        let reverted_commit = commit_file(&reverted, "tracked.txt", "base\n");
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-305", "--mod", "shared/one"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{layout:?}: {text}");
        assert!(text.contains(&changed[..12]), "{layout:?}: {text}");
        assert!(text.contains(&reverted_commit[..12]), "{layout:?}: {text}");
        assert!(reverted.is_dir(), "{layout:?}");
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-305", "--mod", "shared/one", "--force"],
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "{layout:?}: {}",
            combined(&output)
        );
        assert!(!reverted.exists(), "{layout:?}");

        // Detached HEAD with its own commit: refused without force, then forced.
        let detached = direct_worktree(&module, &fixture, "exm-306", "case/detached");
        let detached_commit = commit_file(&detached, "detached.txt", "detached\n");
        git(&detached, &["switch", "--detach", "-q", "HEAD"]);
        git(&module, &["branch", "-D", "-q", "case/detached"]);
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-306", "--mod", "shared/one"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{layout:?}: {text}");
        assert!(
            text.contains("commit(s) absent from remotes"),
            "{layout:?}: {text}"
        );
        assert!(text.contains(&detached_commit[..12]), "{layout:?}: {text}");
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-306", "--mod", "shared/one", "--force"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout:?}: {text}");
        assert!(!detached.exists(), "{layout:?}");

        // History that exists only in this worktree's own reflog: refused as dangling.
        let reset = direct_worktree(&module, &fixture, "exm-307", "case/reset");
        let dangling = commit_file(&reset, "temporary.txt", "temporary\n");
        git(&reset, &["reset", "--hard", "-q", "HEAD^"]);
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-307", "--mod", "shared/one"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{layout:?}: {text}");
        assert!(text.contains("dangling commit(s)"), "{layout:?}: {text}");
        assert!(text.contains(&dangling[..12]), "{layout:?}: {text}");
        assert!(reset.is_dir(), "{layout:?}");
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-307", "--mod", "shared/one", "--force"],
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "{layout:?}: {}",
            combined(&output)
        );
        assert!(!reset.exists(), "{layout:?}");

        // Uncommitted modification: refused with and without --force, file preserved.
        let modified = direct_worktree(&module, &fixture, "exm-308", "case/modified");
        fs::write(modified.join("tracked.txt"), "uncommitted\n").unwrap();
        for extra in [None, Some("--force")] {
            let mut args = vec!["remove", "EXM-308", "--mod", "shared/one"];
            if let Some(extra) = extra {
                args.push(extra);
            }
            let output = wt(&fixture, &module, &args);
            let text = combined(&output);
            assert_ne!(
                output.status.code(),
                Some(0),
                "{layout:?} {extra:?}: {text}"
            );
            assert!(
                text.contains("modified or untracked") || text.contains("modified"),
                "{layout:?} {extra:?}: {text}"
            );
            assert_eq!(
                fs::read_to_string(modified.join("tracked.txt")).unwrap(),
                "uncommitted\n"
            );
            assert!(modified.is_dir(), "{layout:?}");
        }
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-308", "--mod", "shared/one", "--dry-run"],
        );
        let text = combined(&output);
        assert_ne!(
            output.status.code(),
            Some(0),
            "{layout:?} dry-run dirty: {text}"
        );
        assert!(text.contains("modified or untracked"), "{layout:?}: {text}");
        assert_eq!(
            fs::read_to_string(modified.join("tracked.txt")).unwrap(),
            "uncommitted\n"
        );
        assert!(modified.is_dir(), "{layout:?}");
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-308", "--mod", "shared/13", "--force"],
        );
        assert_refused(&output, "Scope not found", &format!("{layout:?} bad scope"));

        // Untracked file: refused with and without --force, file preserved.
        let untracked = direct_worktree(&module, &fixture, "exm-309", "case/untracked");
        fs::write(untracked.join("new.txt"), "untracked\n").unwrap();
        for extra in [None, Some("--force")] {
            let mut args = vec!["remove", "EXM-309", "--mod", "shared/one"];
            if let Some(extra) = extra {
                args.push(extra);
            }
            let output = wt(&fixture, &module, &args);
            let text = combined(&output);
            assert_ne!(
                output.status.code(),
                Some(0),
                "{layout:?} {extra:?}: {text}"
            );
            assert!(
                text.contains("modified or untracked") || text.contains("untracked"),
                "{layout:?} {extra:?}: {text}"
            );
            assert_eq!(
                fs::read_to_string(untracked.join("new.txt")).unwrap(),
                "untracked\n"
            );
            assert!(untracked.is_dir(), "{layout:?}");
        }
        let output = wt(
            &fixture,
            &module,
            &["remove", "EXM-309", "--mod", "shared/one", "--dry-run"],
        );
        let text = combined(&output);
        assert_ne!(
            output.status.code(),
            Some(0),
            "{layout:?} dry-run untracked: {text}"
        );
        assert!(text.contains("modified or untracked"), "{layout:?}: {text}");
        assert_eq!(
            fs::read_to_string(untracked.join("new.txt")).unwrap(),
            "untracked\n"
        );
        assert!(untracked.is_dir(), "{layout:?}");

        // Ignored file only: removal is allowed and deletes the folder.
        let exclude_value = git(&module, &["rev-parse", "--git-path", "info/exclude"]);
        let exclude_path = Path::new(&exclude_value);
        let exclude_path = if exclude_path.is_absolute() {
            exclude_path.to_path_buf()
        } else {
            module.join(exclude_path)
        };
        fs::create_dir_all(exclude_path.parent().unwrap()).unwrap();
        fs::write(&exclude_path, "ignored.log\n").unwrap();
        let ignored = direct_worktree(&module, &fixture, "exm-310", "case/ignored");
        fs::write(ignored.join("ignored.log"), "ignored\n").unwrap();
        assert_removed(
            &fixture,
            &module,
            "EXM-310",
            "shared/one",
            &ignored,
            "case/ignored",
        );

        // Submodule inside the worktree: refused with and without --force.
        let subrepo = fixture.temp.path().join("sub-origin");
        init_repo(&subrepo, None);
        git(
            &module,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                subrepo.to_str().unwrap(),
                "sub",
            ],
        );
        git(&module, &["commit", "-qm", "add submodule"]);
        git(
            &module,
            &["push", "-q", "origin", "HEAD:refs/heads/submodule-base"],
        );
        git(&module, &["fetch", "-q", "origin"]);
        let with_submodule = direct_worktree(&module, &fixture, "exm-311", "case/submodule");
        for extra in [None, Some("--force"), Some("--dry-run")] {
            let mut args = vec!["remove", "EXM-311", "--mod", "shared/one"];
            if let Some(extra) = extra {
                args.push(extra);
            }
            let output = wt(&fixture, &module, &args);
            let text = combined(&output);
            assert_ne!(
                output.status.code(),
                Some(0),
                "{layout:?} {extra:?}: {text}"
            );
            assert!(text.contains("submodule"), "{layout:?} {extra:?}: {text}");
            assert!(with_submodule.is_dir(), "{layout:?}");
        }
    }
}
