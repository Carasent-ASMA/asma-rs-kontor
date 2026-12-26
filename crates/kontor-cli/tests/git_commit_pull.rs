//! `--pull` before the commit flow: fast-forward, dry-run preview, missing
//! upstream and conflict stops.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::Path;

use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn clone_origin(fixture: &Fixture, path: &str, name: &str) -> std::path::PathBuf {
    let origin = fixture.origin(path);
    let clone = fixture.temp.path().join(name);
    git(
        fixture.temp.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    git(&clone, &["config", "user.name", "Test"]);
    git(&clone, &["config", "user.email", "test@example.com"]);
    clone
}

fn push_remote_commit(fixture: &Fixture, path: &str, file: &str, content: &str) -> String {
    let clone = clone_origin(fixture, path, "remote-clone");
    write_file(&clone, file, content);
    git(&clone, &["add", file]);
    git(&clone, &["commit", "-qm", "remote change"]);
    git(&clone, &["push", "-q", "origin", "master"]);
    git(&clone, &["rev-parse", "HEAD"])
}

#[test]
fn pull_fast_forwards_before_prompt_and_commit() {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    let remote_head = push_remote_commit(&fixture, "shared/one", "remote.txt", "remote change\n");
    staged(&module, "local staged change\n");
    service.set_content("feat: After pull");
    let output = run_auto_commit(&fixture, &module, &["--pull"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Pulled: shared/one"), "{text}");
    let pull_position = text.find(" pull").expect("pull preview");
    let message_position = text.find("Commit message:").expect("message shown");
    assert!(pull_position < message_position, "{text}");
    assert_eq!(git(&module, &["rev-parse", "HEAD^"]), remote_head);
    assert_eq!(commit_message(&module), "feat: After pull");
    assert_eq!(commit_name_strings(&module), ["tracked.txt"]);
    assert!(module.join("remote.txt").is_file());
    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    let body = requests[0].json_body();
    let prompt = body["prompt"].as_str().unwrap();
    assert!(prompt.contains("+local staged change"), "{prompt}");
    assert!(
        !prompt.contains("+remote change"),
        "pulled commit was already HEAD"
    );
    assert_clean(&module, "after pull and commit");
}

#[test]
fn pull_dry_run_previews_without_running_or_changing_anything() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-71-dry-pull");
    let remote_head = push_remote_commit(&fixture, "shared/one", "remote.txt", "remote change\n");
    staged(&module, "local change\n");
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let refs_before = refs_snapshot(&module);
    let output = run_auto_commit(
        &fixture,
        &module,
        &["--pull", "--dry-run", "--auto-provider", "heuristic"],
        &[],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.lines()
            .any(|line| line.starts_with("git ") && line.ends_with(" pull")),
        "pull command preview missing: {text}"
    );
    assert!(text.contains("Dry run complete"), "{text}");
    assert!(
        !text.contains("Pulled: shared/one"),
        "pull ran in dry-run: {text}"
    );
    assert!(text.contains("chore: EXM-71 Update one module"), "{text}");
    assert_eq!(head(&module), head_before);
    assert_ne!(head_before, remote_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(refs_snapshot(&module), refs_before);
    assert!(!module.join("remote.txt").exists(), "remote file arrived");
    assert_eq!(status(&module), "M  tracked.txt");
}

#[test]
fn pull_without_upstream_warns_and_skips() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-72-no-upstream");
    staged(&module, "no upstream change\n");
    let old_head = head(&module);
    let output = run_auto_commit(
        &fixture,
        &module,
        &["--pull", "--auto-provider", "heuristic"],
        &[],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("skipping pull (current branch has no upstream tracking)"),
        "{text}"
    );
    assert!(text.contains("Commit:"), "{text}");
    assert_ne!(head(&module), old_head);
    assert_eq!(commit_message(&module), "chore: EXM-72 Update one module");
    assert_clean(&module, "after skipped pull and commit");
}

#[test]
fn pull_conflicts_stop_before_service_and_commit() {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    git(&module, &["config", "pull.rebase", "false"]);
    write_file(&module, "tracked.txt", "local conflict\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "local conflict"]);
    let local_head = head(&module);
    push_remote_commit(&fixture, "shared/one", "tracked.txt", "remote conflict\n");
    let output = run_auto_commit(&fixture, &module, &["--pull"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("shared/one: merge conflicts"), "{text}");
    assert!(text.contains("Conflict: tracked.txt"), "{text}");
    assert!(text.contains("Fix conflicts first"), "{text}");
    assert!(!text.contains("Commit message:"), "{text}");
    assert_eq!(head(&module), local_head);
    assert!(
        service.requests().is_empty(),
        "service was called after pull conflict"
    );
    let count = git(&module, &["rev-list", "--count", "HEAD"])
        .parse::<usize>()
        .unwrap();
    assert_eq!(count, 2, "no new commit was created");
}

#[test]
fn preexisting_conflicts_stop_before_pull() {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    git(&module, &["config", "pull.rebase", "false"]);
    write_file(&module, "tracked.txt", "local conflict\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "local conflict"]);
    push_remote_commit(&fixture, "shared/one", "tracked.txt", "remote conflict\n");
    let pull = git_try(&module, &["pull"]);
    assert!(!pull.status.success(), "setup merge should conflict");
    let old_head = head(&module);
    let output = run_auto_commit(&fixture, &module, &["--pull"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("repository already has merge conflicts"),
        "{text}"
    );
    assert!(
        text.contains("Fix conflicts first, then retry with --pull"),
        "{text}"
    );
    assert_eq!(head(&module), old_head);
    assert!(service.requests().is_empty());
}
