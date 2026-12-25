//! Safety refusals for `kontor worktree remove`, plus publication probe
//! failures and untrusted catalog/argument values.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use support::*;

fn wt(fixture: &Fixture, cwd: &Path, args: &[&str]) -> Output {
    let mut command = fixture.command(cwd);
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

fn wt_with_path(fixture: &Fixture, cwd: &Path, args: &[&str], path: &std::ffi::OsStr) -> Output {
    let mut command = fixture.command(cwd);
    command
        .env("PATH", path)
        .arg("worktree")
        .args(args)
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .output()
        .unwrap()
}

fn worktree_path(fixture: &Fixture, slug: &str) -> PathBuf {
    fixture
        .root
        .canonicalize()
        .unwrap()
        .join(".worktrees")
        .join(slug)
        .join("one")
}

fn direct_worktree(module: &Path, fixture: &Fixture, slug: &str) -> PathBuf {
    let target = worktree_path(fixture, slug);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        module,
        &[
            "worktree",
            "add",
            "-q",
            target.to_str().unwrap(),
            "-b",
            &format!("case/{slug}"),
            "HEAD",
        ],
    );
    target
}

fn assert_refused_nonzero(output: &Output, context: &str) {
    let text = combined(output);
    assert_ne!(output.status.code(), Some(0), "{context}: {text}");
    assert!(
        text.contains("Refusing") || text.contains("No worktree"),
        "{context}: {text}"
    );
}

#[test]
fn remove_refuses_locked_missing_unrecorded_symlink_and_replaced_targets() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");

    // Missing worktree.
    let output = wt(
        &fixture,
        &module,
        &["remove", "EXM-401", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("No worktree at"), "{text}");

    // Folder exists but Git has no worktree recorded there.
    let unrecorded = worktree_path(&fixture, "exm-402");
    fs::create_dir_all(&unrecorded).unwrap();
    fs::write(unrecorded.join("keep.txt"), "keep\n").unwrap();
    let output = wt(
        &fixture,
        &module,
        &["remove", "EXM-402", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Git has no worktree recorded"), "{text}");
    assert_eq!(
        fs::read_to_string(unrecorded.join("keep.txt")).unwrap(),
        "keep\n"
    );

    // Locked worktree: refused even with --force and --dry-run.
    let locked = direct_worktree(&module, &fixture, "exm-403");
    git(
        &module,
        &[
            "worktree",
            "lock",
            locked.to_str().unwrap(),
            "--reason",
            "held by test",
        ],
    );
    for args in [
        vec!["remove", "EXM-403", "--mod", "shared/01"],
        vec!["remove", "EXM-403", "--mod", "shared/one", "--force"],
        vec!["remove", "EXM-403", "--mod", "shared/one", "--dry-run"],
    ] {
        let output = wt(&fixture, &module, &args);
        let text = combined(&output);
        if args.contains(&"shared/01") {
            assert_eq!(output.status.code(), Some(1), "{text}");
            assert!(text.contains("Scope not found"), "{text}");
            continue;
        }
        assert_ne!(output.status.code(), Some(0), "{text}");
        assert!(text.contains("locked"), "{text}");
        assert!(text.contains("held by test"), "{text}");
        assert!(locked.is_dir(), "{text}");
    }
    git(&module, &["worktree", "unlock", locked.to_str().unwrap()]);

    // A real folder that replaced a Git worktree with a foreign repository.
    let replaced = direct_worktree(&module, &fixture, "exm-404");
    fs::remove_dir_all(&replaced).unwrap();
    init_repo(&replaced, None);
    fs::write(replaced.join("foreign.txt"), "foreign\n").unwrap();
    let output = wt(
        &fixture,
        &module,
        &["remove", "EXM-404", "--mod", "shared/one"],
    );
    assert_refused_nonzero(&output, "replaced folder");
    assert_eq!(
        fs::read_to_string(replaced.join("foreign.txt")).unwrap(),
        "foreign\n"
    );

    // A symlink placed at the worktree path must not be followed.
    let linked = direct_worktree(&module, &fixture, "exm-405");
    let outside = fixture.temp.path().join("outside-folder");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "outside\n").unwrap();
    fs::remove_dir_all(&linked).unwrap();
    std::os::unix::fs::symlink(&outside, &linked).unwrap();
    let output = wt(
        &fixture,
        &module,
        &["remove", "EXM-405", "--mod", "shared/01"],
    );
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let output = wt(
        &fixture,
        &module,
        &["remove", "EXM-405", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("outside") || text.contains("symlink") || text.contains("does not match"),
        "{text}"
    );
    assert!(
        fs::symlink_metadata(&linked)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "outside\n"
    );

    // A symlinked slug folder must never point removal at the canonical clone.
    let module_before = (
        branch(&module),
        head(&module),
        status(&module),
        files_snapshot(&module),
        refs_snapshot(&module),
    );
    let slug_link = fixture
        .root
        .canonicalize()
        .unwrap()
        .join(".worktrees/exm-406");
    fs::create_dir_all(slug_link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(module.parent().unwrap(), &slug_link).unwrap();
    let output = wt(
        &fixture,
        &module,
        &["remove", "EXM-406", "--mod", "shared/one"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Refusing") || text.contains("No worktree"),
        "{text}"
    );
    assert!(module.join(".git").exists());
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            files_snapshot(&module),
            refs_snapshot(&module)
        ),
        module_before
    );
}

#[test]
fn remove_refuses_dirty_untracked_and_submodule_even_with_force_or_dry_run() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");

    let dirty = direct_worktree(&module, &fixture, "exm-420");
    fs::write(dirty.join("tracked.txt"), "changed\n").unwrap();
    for extra in [
        None,
        Some("--force"),
        Some("--dry-run"),
        Some("--force-dry"),
    ] {
        let mut args = vec!["remove", "EXM-420", "--mod", "shared/one"];
        if let Some(extra) = extra {
            if extra == "--force-dry" {
                args.push("--force");
                args.push("--dry-run");
            } else {
                args.push(extra);
            }
        }
        let output = wt(&fixture, &module, &args);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{extra:?}: {text}");
        assert!(text.contains("modified or untracked"), "{extra:?}: {text}");
        assert_eq!(
            fs::read_to_string(dirty.join("tracked.txt")).unwrap(),
            "changed\n"
        );
        assert!(dirty.is_dir());
    }

    let untracked = direct_worktree(&module, &fixture, "exm-421");
    fs::write(untracked.join("new.txt"), "new\n").unwrap();
    for extra in [None, Some("--force"), Some("--dry-run")] {
        let mut args = vec!["remove", "EXM-421", "--mod", "shared/one"];
        if let Some(extra) = extra {
            args.push(extra);
        }
        let output = wt(&fixture, &module, &args);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{extra:?}: {text}");
        assert!(text.contains("modified or untracked"), "{extra:?}: {text}");
        assert_eq!(
            fs::read_to_string(untracked.join("new.txt")).unwrap(),
            "new\n"
        );
        assert!(untracked.is_dir());
    }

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
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["fetch", "-q", "origin"]);
    let submodule = direct_worktree(&module, &fixture, "exm-422");
    for extra in [None, Some("--force"), Some("--dry-run")] {
        let mut args = vec!["remove", "EXM-422", "--mod", "shared/one"];
        if let Some(extra) = extra {
            args.push(extra);
        }
        let output = wt(&fixture, &module, &args);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{extra:?}: {text}");
        assert!(text.contains("submodule"), "{extra:?}: {text}");
        assert!(submodule.is_dir());
    }
}

#[test]
fn remove_refuses_when_publication_cannot_be_determined() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let target = direct_worktree(&module, &fixture, "exm-410");

    let probes = [
        (
            "fsck failure",
            "if cmd == \"fsck\":\n    sys.exit(1)\n",
            "git fsck failed",
        ),
        (
            "rev-list failure",
            "if cmd == \"rev-list\":\n    sys.exit(1)\n",
            "git rev-list failed",
        ),
        (
            "HEAD failure",
            "if cmd == \"rev-parse\" and \"HEAD\" in args:\n    sys.exit(1)\n",
            "cannot resolve target HEAD",
        ),
    ];
    for (name, body, needle) in probes {
        let wrapper = install_wrapper(&fixture, body);
        let path = path_with_wrapper(&wrapper);
        for extra in [None, Some("--force"), Some("--dry-run")] {
            let mut args = vec!["remove", "EXM-410", "--mod", "shared/one"];
            if let Some(extra) = extra {
                args.push(extra);
            }
            let output = wt_with_path(&fixture, &module, &args, &path);
            let text = combined(&output);
            assert_ne!(output.status.code(), Some(0), "{name} {extra:?}: {text}");
            assert!(
                text.contains("cannot confirm publication safety"),
                "{name}: {text}"
            );
            assert!(text.contains(needle), "{name}: {text}");
            assert!(target.is_dir(), "{name}: probe failure removed target");
        }
    }
}

#[test]
fn untrusted_issue_module_and_catalog_values_never_escape() {
    let fixture = Fixture::new_with_site(
        &["shared/one"],
        Some(
            &JiraServer::start(vec![jira_issue(
                401,
                "EXM-401",
                "Bug",
                "Test issue",
                "2026-01-01T00:00:00.000Z",
                &[],
            )])
            .url,
        ),
    );
    let module = fixture.module("shared/one");
    let target = direct_worktree(&module, &fixture, "exm-401");
    let outside = fixture.temp.path().join("outside-worktree");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "keep\n").unwrap();
    let before_refs = refs_snapshot(&module);
    let before_files = files_snapshot(&fixture.root);

    for issue in [
        "../outside",
        "EXM-401/extra",
        "EXM-401\n",
        "-EXM-401",
        "EXM-401\u{1b}",
        "exm-401/..",
        "EXM-401-2",
        "",
    ] {
        let output = wt(&fixture, &module, &["remove", issue, "--mod", "shared/one"]);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{issue:?}: {text}");
        assert!(
            text.contains("not a Jira key")
                || text.contains("No worktree at")
                || text.contains("unexpected argument"),
            "{issue:?}: {text}"
        );
        assert!(target.is_dir(), "{issue:?}");
    }
    for token in ["../outside", "/tmp", "shared/one/", "shared/..", "-bad"] {
        let output = wt(&fixture, &module, &["remove", "EXM-401", "--mod", token]);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{token}: {text}");
    }
    let output = wt(&fixture, &module, &["remove", "EXM-401", "--mod=-bad"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));

    assert_eq!(refs_snapshot(&module), before_refs);
    assert_eq!(files_snapshot(&fixture.root), before_files);

    // Malicious catalog path and a symlinked module outside the root.
    fs::write(
        fixture.root.join("modules.yml"),
        "version: 1\ndefaults:\n  branch: master\nmodules:\n  - path: ../outside\n    url: git@example.invalid:x/y.git\n",
    )
    .unwrap();
    let outside_repo = fixture.temp.path().join("outside-repo");
    init_repo(&outside_repo, None);
    for command in [
        vec!["list", "--mod", "outside"],
        vec!["remove", "EXM-401", "--mod", "outside"],
    ] {
        let output = wt(&fixture, &fixture.root, &command);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{command:?}: {text}");
        assert!(text.contains("Unsafe module path"), "{command:?}: {text}");
    }
    assert_eq!(refs_snapshot(&module), before_refs);
    let outside_refs = refs_snapshot(&outside_repo);
    fs::write(
        fixture.root.join("modules.yml"),
        "version: 1\ndefaults:\n  branch: master\nmodules:\n  - path: shared/one\n    url: git@example.invalid:x/one.git\n",
    )
    .unwrap();
    fs::remove_dir_all(&module).unwrap();
    std::os::unix::fs::symlink(&outside_repo, &module).unwrap();
    for command in [
        vec!["list", "--mod", "shared/one"],
        vec!["remove", "EXM-401", "--mod", "shared/one"],
    ] {
        let output = wt(&fixture, &fixture.root, &command);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{command:?}: {text}");
        assert!(
            text.contains("outside the workspace root"),
            "{command:?}: {text}"
        );
    }
    assert_eq!(refs_snapshot(&outside_repo), outside_refs);
    assert!(target.is_dir());
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep\n"
    );
}

#[test]
fn remove_refuses_detached_worktree_with_empty_or_expired_reflog() {
    let fixture = Fixture::new(&["shared/25"]);
    let module = fixture.module("shared/25");
    let target = fixture
        .root
        .canonicalize()
        .unwrap()
        .join(".worktrees/exm-430/25");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        &module,
        &[
            "worktree",
            "add",
            "-q",
            target.to_str().unwrap(),
            "-b",
            "case/exm-430",
            "HEAD",
        ],
    );
    fs::write(target.join("kept.txt"), "kept\n").unwrap();
    git(&target, &["add", "kept.txt"]);
    git(&target, &["commit", "-qm", "keep"]);
    let kept = head(&target);
    fs::write(target.join("dangling.txt"), "dangling\n").unwrap();
    git(&target, &["add", "dangling.txt"]);
    git(&target, &["commit", "-qm", "dangling"]);
    git(&target, &["reset", "--hard", "-q", &kept]);
    git(&target, &["switch", "--detach", "-q", "HEAD"]);
    git(
        &target,
        &[
            "reflog",
            "expire",
            "--expire=now",
            "--expire-unreachable=now",
            "--all",
        ],
    );
    let reflog = git_try(&target, &["reflog", "show", "--format=%H", "HEAD"]);
    assert!(
        String::from_utf8_lossy(&reflog.stdout).trim().is_empty(),
        "test setup did not expire the worktree HEAD reflog"
    );
    for extra in [None, Some("--force"), Some("--dry-run")] {
        let mut args = vec!["remove", "EXM-430", "--mod", "shared/25"];
        if let Some(extra) = extra {
            args.push(extra);
        }
        let output = wt(&fixture, &module, &args);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{extra:?}: {text}");
        assert!(
            text.contains("the detached HEAD reflog is empty or expired"),
            "{extra:?}: {text}"
        );
        assert!(
            text.contains("nothing is removed; commit to a branch or check by hand."),
            "{extra:?}: {text}"
        );
        assert!(target.is_dir(), "{extra:?}: {text}");
        assert_eq!(
            fs::read_to_string(target.join("kept.txt")).unwrap(),
            "kept\n",
            "{extra:?}: {text}"
        );
    }
}
