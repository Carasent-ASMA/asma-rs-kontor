//! `kontor git merge-pr` refusal when the governing Kontor realm does not answer.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::net::TcpListener;

use support::*;

#[test]
fn governed_merge_refuses_without_gh_merge_when_realm_does_not_answer() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let state_root = fixture.temp.path().join("unanswered-realm");
    write_realm_state(&state_root, &format!("http://{address}"));
    let good = facts(
        63,
        "EXM-60 Unanswered realm",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "",
    );
    view_ok(&fixture, &gh, good);
    let mut command = gh.command(&fixture, &module);
    command.env("EXM_ORCHESTRATION_SURFACE", "kontor");
    command
        .arg("git")
        .arg("--repo")
        .arg("shared/one")
        .arg("merge-pr")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args(["--pr", "63", "--state-root", state_root.to_str().unwrap()]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Merge blocked by policy: Kontor could not attest the publication"),
        "{text}"
    );
    let calls = gh.invocations();
    assert!(
        calls.iter().all(|call| !matches!(
            call.argv.get(1).map(String::as_str),
            Some("create" | "merge")
        )),
        "{calls:?}"
    );
    assert_eq!(view_calls(&gh).len(), 1, "{text}");
}
