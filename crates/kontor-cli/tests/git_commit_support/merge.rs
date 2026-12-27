//! Shared fixtures for `kontor git merge-pr` integration tests.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::fixture::{Fixture, git, head};
use super::gh::{FakeGh, GhInvocation, use_github_origin};

pub const PROJECT_ID: &str = "0195f7a0-0000-7000-8000-000000000001";
pub const BRANCH: &str = "feat/EXM-60-merge";

pub fn fixture_with_gh() -> (Fixture, FakeGh, PathBuf, String) {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    git(&module, &["switch", "-q", "-c", BRANCH]);
    let sha = head(&module);
    (fixture, gh, module, sha)
}

#[allow(clippy::too_many_arguments)]
pub fn facts(
    number: i64,
    title: &str,
    head_ref: &str,
    head_sha: &str,
    base_ref: &str,
    state: &str,
    draft: bool,
    body: &str,
) -> Value {
    json!({
        "number": number,
        "url": format!("https://github.com/example/one/pull/{number}"),
        "title": title,
        "body": body,
        "headRefName": head_ref,
        "headRefOid": head_sha,
        "baseRefName": base_ref,
        "state": state,
        "isDraft": draft,
        "mergeStateStatus": "CLEAN"
    })
}

pub fn view_response(value: Value) -> Value {
    json!({"exit": 0, "stdout": format!("{}\n", value)})
}

pub fn view_ok(fixture: &Fixture, gh: &FakeGh, value: Value) {
    let _ = fixture;
    gh.set_command("pr view", json!([view_response(value)]));
}

pub fn merge_calls(gh: &FakeGh) -> Vec<GhInvocation> {
    gh.invocations()
        .into_iter()
        .filter(|call| {
            call.argv
                .starts_with(&["pr".to_owned(), "merge".to_owned()])
        })
        .collect()
}

pub fn view_calls(gh: &FakeGh) -> Vec<GhInvocation> {
    gh.invocations()
        .into_iter()
        .filter(|call| call.argv.starts_with(&["pr".to_owned(), "view".to_owned()]))
        .collect()
}
