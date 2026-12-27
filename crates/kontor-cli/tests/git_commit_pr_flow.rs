//! Pull-request flow for `kontor git commit`: early refusals, title and body
//! derivation, explicit values, `--force`, dry-run and merged-work stops.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::Path;

use support::*;

fn module_with_github(fixture: &Fixture) -> std::path::PathBuf {
    let module = fixture.module("shared/one");
    use_github_origin(&module, fixture, "example/one");
    module
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn arg_value<'a>(argv: &'a [String], flag: &str) -> Option<&'a str> {
    argv.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
}

fn create_calls(gh: &FakeGh) -> Vec<GhInvocation> {
    gh.invocations()
        .into_iter()
        .filter(|call| {
            call.argv
                .starts_with(&["pr".to_owned(), "create".to_owned()])
        })
        .collect()
}

#[test]
fn repo_option_after_commit_subcommand_selects_the_target() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-handover"]);
    staged(&module, "handover\n");
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "--repo",
            "shared/one",
            "-m",
            "feat: Handover",
            "--push",
            "--create-pr",
            "--dry-run",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("PR target: example/one"), "{text}");
}

#[test]
fn flag_dependencies_refuse_before_any_repository_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-flags"]);
    staged(&module, "changed\n");
    let original = head(&module);
    for (args, expected) in [
        (
            vec!["--create-pr"],
            "--create-pr is only available together with --push",
        ),
        (
            vec!["--push", "--transition", "In Review"],
            "--transition requires --create-pr",
        ),
        (vec!["--push", "--force"], "--force requires --create-pr"),
        (vec!["--push", "--draft"], "--draft requires --create-pr"),
        (
            vec!["--push", "--pr-title", "EXM-20 T"],
            "--pr-title requires --create-pr",
        ),
        (
            vec!["--push", "--pr-body", "b"],
            "--pr-body requires --create-pr",
        ),
    ] {
        let output = gh.commit(&fixture, &module, &args);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {text}");
        assert!(text.contains(expected), "{args:?}: {text}");
        assert_eq!(head(&module), original, "{args:?}");
        assert!(
            gh.invocations().is_empty(),
            "{args:?}: {}",
            gh.invocations().len()
        );
    }
}

#[test]
fn branch_refusal_happens_before_commit_push_or_github() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    staged(&module, "global\n");
    let base = head(&module);
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Direct", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("current branch 'master' is protected"),
        "{text}"
    );
    assert!(text.contains("feat/EXM-1234-short-title"), "{text}");
    assert_eq!(head(&module), base);
    assert!(gh.invocations().is_empty());

    git(&module, &["switch", "-q", "-c", "cat-11"]);
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Direct", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("PR flow blocked"), "{text}");
    assert!(text.contains("branch_shape_invalid"), "{text}");
    assert_eq!(head(&module), base);
    assert!(gh.invocations().is_empty());
}

#[test]
fn explicit_invalid_title_refuses_before_commit_and_push() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-title"]);
    staged(&module, "change\n");
    let base = head(&module);
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Change",
            "--push",
            "--create-pr",
            "--pr-title",
            "cat 11",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("PR title blocked by policy"), "{text}");
    assert!(text.contains("pr_title_key_missing"), "{text}");
    assert!(text.contains("EXM-1234 Add CSV export"), "{text}");
    assert_eq!(head(&module), base);
    assert_eq!(status(&module), "M  tracked.txt");
    assert!(
        remote_ref(
            &fixture.origin("shared/one"),
            "refs/heads/feat/EXM-20-title"
        )
        .is_none()
    );
    assert!(gh.invocations().is_empty());
}

#[test]
fn release_branch_needs_exact_title_and_refuses_another_before_commit() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "releases/v1.2.3"]);
    staged(&module, "release\n");
    let base = head(&module);
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "fix: Prepare release",
            "--push",
            "--create-pr",
            "--pr-title",
            "EXM-20 Wrong",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("release_title_mismatch"), "{text}");
    assert!(text.contains("Release v1.2.3"), "{text}");
    assert_eq!(head(&module), base);
    assert!(gh.invocations().is_empty());

    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "fix: Prepare release", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let calls = create_calls(&gh);
    assert_eq!(calls.len(), 1, "{text}");
    let argv = &calls[0].argv;
    assert_eq!(
        arg_value(argv, "--title"),
        Some("Release v1.2.3"),
        "{argv:?}"
    );
    let body = arg_value(argv, "--body").unwrap_or("");
    assert!(
        body.starts_with("PR created by `kontor git commit --push --create-pr`."),
        "{body}"
    );
    assert!(body.contains("Commits:\n- fix: Prepare release"), "{body}");
}

#[test]
fn derived_title_and_body_come_from_branch_commits_oldest_first() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    feature_with_commit(
        &module,
        "fix/EXM-20-panel-outline",
        "fix: EXM-20 Check panel outline",
    );
    staged(&module, "second\n");
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "fix: EXM-20 Keep title readable",
            "--push",
            "--create-pr",
            "--draft",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let calls = create_calls(&gh);
    assert_eq!(calls.len(), 1, "{text}");
    let argv = &calls[0].argv;
    assert_eq!(
        arg_value(argv, "--title"),
        Some("EXM-20 Check panel outline"),
        "{argv:?}"
    );
    assert_eq!(
        arg_value(argv, "--body"),
        Some(
            "PR created by `kontor git commit --push --create-pr`.\n\nCommits:\n- fix: EXM-20 Check panel outline\n- fix: EXM-20 Keep title readable"
        )
    );
    assert!(argv.contains(&"--draft".to_owned()), "{argv:?}");
    assert!(argv.contains(&"--head".to_owned()));
    assert_eq!(arg_value(argv, "--head"), Some("fix/EXM-20-panel-outline"));
    assert_eq!(arg_value(argv, "--base"), Some("master"));
    assert_eq!(arg_value(argv, "--repo"), Some("example/one"));
}

#[test]
fn force_never_commits_warns_about_local_changes_and_ignores_message() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "fix/EXM-21-panel-outline"]);
    staged(&module, "not committed\n");
    let before = head(&module);
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "--message",
            "not a conventional subject",
            "--push",
            "--create-pr",
            "--force",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Warning: Local uncommitted changes are ignored in --force mode; no commit will be created"),
        "{text}"
    );
    assert!(!text.contains("Invalid commit message"), "{text}");
    assert_eq!(head(&module), before);
    assert_eq!(status(&module), "M  tracked.txt");
    let calls = create_calls(&gh);
    assert_eq!(calls.len(), 1, "{text}");
    let argv = &calls[0].argv;
    assert_eq!(
        arg_value(argv, "--title"),
        Some("EXM-21 panel outline"),
        "{argv:?}"
    );
    assert_eq!(
        arg_value(argv, "--body"),
        Some("PR created by `kontor git commit --push --create-pr`.")
    );
    assert_eq!(
        remote_ref(
            &fixture.origin("shared/one"),
            "refs/heads/fix/EXM-21-panel-outline"
        ),
        Some(before)
    );
    assert!(
        text.contains("Force PR flow complete for shared/one"),
        "{text}"
    );
}

#[test]
fn explicit_title_and_body_are_argv_data_with_hyphens_newlines_and_quotes() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-argv"]);
    staged(&module, "argv\n");
    let base = head(&module);
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Data",
            "--push",
            "--create-pr",
            "--pr-title",
            "-EXM-20 not a flag",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("PR title blocked by policy"), "{text}");
    assert!(text.contains("pr_title_key_missing"), "{text}");
    assert_eq!(head(&module), base);
    assert!(gh.invocations().is_empty());

    let title = "EXM-20 -leading 'single' \"double\"\nsecond line";
    let body = "-body starts with dash\n---\n'single' \"double\" $(touch INJECTED); `echo hi`";
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Data",
            "--push",
            "--create-pr",
            "--pr-title",
            title,
            "--pr-body",
            body,
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!module.join("INJECTED").exists(), "no shell ran the body");
    let calls = create_calls(&gh);
    assert_eq!(calls.len(), 1, "{text}");
    let argv = &calls[0].argv;
    assert_eq!(arg_value(argv, "--title"), Some(title), "{argv:?}");
    assert_eq!(arg_value(argv, "--body"), Some(body), "{argv:?}");
}

#[test]
fn empty_explicit_body_is_kept_exactly() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-empty-body"]);
    staged(&module, "empty body\n");
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Empty body",
            "--push",
            "--create-pr",
            "--pr-title",
            "EXM-20 Custom title",
            "--pr-body",
            "",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let calls = create_calls(&gh);
    let argv = &calls[0].argv;
    assert_eq!(arg_value(argv, "--title"), Some("EXM-20 Custom title"));
    assert_eq!(arg_value(argv, "--body"), Some(""));
}

#[test]
fn dry_run_previews_pr_without_commit_push_or_create() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-dry"]);
    staged(&module, "dry\n");
    let before = head(&module);
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Dry", "--push", "--create-pr", "--dry-run"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Dry run complete"), "{text}");
    assert!(text.contains("PR target: example/one"), "{text}");
    assert!(text.contains("Title: EXM-20 dry"), "{text}");
    assert_eq!(head(&module), before);
    assert_eq!(status(&module), "M  tracked.txt");
    assert!(remote_ref(&fixture.origin("shared/one"), "refs/heads/feat/EXM-20-dry").is_none());
    assert!(create_calls(&gh).is_empty(), "{:?}", gh.invocations());
    assert!(
        gh.invocations()
            .iter()
            .all(|call| call.argv[0] != "pr" || call.argv[1] == "list")
    );
}

#[test]
fn create_pr_refuses_unreadable_upstream_before_commit_push_or_github() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    git(&module, &["switch", "-q", "-c", "feat/EXM-20-upstream"]);
    staged(&module, "upstream\n");
    git(
        &module,
        &["config", "branch.feat/EXM-20-upstream.remote", "origin"],
    );
    git(
        &module,
        &[
            "config",
            "branch.feat/EXM-20-upstream.merge",
            "refs/heads/feat/EXM-20-upstream",
        ],
    );
    let ref_path = git_path(&module, "refs/remotes/origin/feat/EXM-20-upstream");
    std::fs::create_dir_all(ref_path.parent().unwrap()).unwrap();
    std::fs::write(&ref_path, "not-a-sha\n").unwrap();
    let before = head(&module);
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Upstream", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains(
            "Cannot establish the push state of shared/one branch 'feat/EXM-20-upstream'"
        ),
        "{text}"
    );
    assert!(text.contains("Refusing to continue"), "{text}");
    assert_eq!(head(&module), before);
    assert_eq!(status(&module), "M  tracked.txt");
    assert!(gh.invocations().is_empty(), "{:?}", gh.invocations());
}
