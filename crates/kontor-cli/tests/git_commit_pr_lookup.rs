//! Pull-request lookup for `kontor git commit`: reusing an existing PR,
//! stopping at merged work and refusing unreadable GitHub answers.

#[path = "git_commit_support/mod.rs"]
mod support;

use serde_json::json;
use support::*;

fn module_with_github(fixture: &Fixture) -> std::path::PathBuf {
    let module = fixture.module("shared/one");
    use_github_origin(&module, fixture, "example/one");
    module
}

fn staged(module: &std::path::Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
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
fn existing_open_pr_is_reused_after_push_and_bad_existing_title_refuses() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    feature_with_commit(&module, "feat/EXM-20-reuse", "feat: Reuse");
    staged(&module, "more\n");
    gh.set_command(
        "pr list open",
        json!([{
            "exit": 0,
            "stdout": "[{\"url\":\"https://github.com/example/one/pull/55\",\"title\":\"EXM-20 Reuse\",\"number\":55}]\n"
        }]),
    );
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Reuse", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("GitHub PR already exists: https://github.com/example/one/pull/55"),
        "{text}"
    );
    assert!(create_calls(&gh).is_empty(), "{:?}", gh.invocations());
    assert!(
        remote_ref(
            &fixture.origin("shared/one"),
            "refs/heads/feat/EXM-20-reuse"
        )
        .is_some()
    );

    gh.reset_log();
    gh.set_command(
        "pr list open",
        json!([{
            "exit": 0,
            "stdout": "[{\"url\":\"https://github.com/example/one/pull/56\",\"title\":\"Wrong title\",\"number\":56}]\n"
        }]),
    );
    staged(&module, "again\n");
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Again", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("PR reuse blocked by policy: existing title refused"),
        "{text}"
    );
    assert!(
        text.contains("gh pr edit https://github.com/example/one/pull/56"),
        "{text}"
    );
    assert!(create_calls(&gh).is_empty());
}

#[test]
fn merged_pr_stops_after_push_without_creating_a_pr() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    let head_oid = feature_with_commit(&module, "feat/EXM-22-merged", "feat: Merged");
    let merged = format!(
        "[{{\"url\":\"https://github.com/example/one/pull/77\",\"number\":77,\"headRefOid\":\"{head_oid}\"}}]\n"
    );
    gh.set_command("pr list merged", json!([{"exit": 0, "stdout": merged}]));
    let output = gh.commit(
        &fixture,
        &module,
        &["--push", "--create-pr", "--pr-title", "EXM-22 merged"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Warning: GitHub PR already merged: https://github.com/example/one/pull/77"),
        "{text}"
    );
    assert!(
        text.contains("The push re-created the remote branch 'feat/EXM-22-merged'"),
        "{text}"
    );
    assert!(create_calls(&gh).is_empty());
}

#[test]
fn unreadable_merged_lookup_refuses_before_pr_create() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = module_with_github(&fixture);
    feature_with_commit(&module, "feat/EXM-23-lookup", "feat: Lookup");
    gh.set_command(
        "pr list merged",
        json!([{"exit": 0, "stdout": "{not json"}]),
    );
    let output = gh.commit(
        &fixture,
        &module,
        &["--push", "--create-pr", "--pr-title", "EXM-23 lookup"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Cannot tell whether this branch is already merged; refusing to continue"),
        "{text}"
    );
    assert!(
        text.contains("gh pr list --state merged returned unreadable JSON"),
        "{text}"
    );
    assert!(
        text.contains("No pull request was created and no Jira transition was applied"),
        "{text}"
    );
    assert!(create_calls(&gh).is_empty());
}
