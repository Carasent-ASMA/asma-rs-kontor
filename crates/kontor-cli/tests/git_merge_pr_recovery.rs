//! `kontor git merge-pr` lost answers, timeouts, interruption and missing `gh`.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use serde_json::json;
use support::*;

#[test]
fn lost_merge_answer_rereads_true_state_and_never_retries_the_merge() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let good = facts(
        72,
        "EXM-60 Lost merge",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "",
    );
    let url = "https://github.com/example/one/pull/72";

    gh.set_command("pr view", json!([view_response(good.clone())]));
    gh.set_command(
        "pr merge",
        json!([{"exit": 1, "stderr": "HTTP 502 bad gateway"}]),
    );
    gh.set_command(
        "pr view state",
        json!([{"exit": 0, "stdout": format!("{{\"state\":\"MERGED\",\"url\":\"{url}\"}}\n")}]),
    );
    let output = gh.merge_pr(&fixture, &module, &["--pr", "72"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("Pull request is merged: {url}")),
        "{text}"
    );
    assert_eq!(merge_calls(&gh).len(), 1);
    assert_eq!(view_calls(&gh).len(), 2, "{:?}", view_calls(&gh));
    assert_eq!(
        &view_calls(&gh)[1].argv[..3],
        ["pr".to_owned(), "view".to_owned(), "72".to_owned()]
    );

    gh.reset_log();
    gh.set_command("pr view", json!([view_response(good.clone())]));
    gh.set_command("pr merge", json!([{"exit": 4, "stderr": "head moved"}]));
    gh.set_command(
        "pr view state",
        json!([{"exit": 0, "stdout": format!("{{\"state\":\"OPEN\",\"url\":\"{url}\"}}\n")}]),
    );
    let output = gh.merge_pr(&fixture, &module, &["--pr", "72"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(4), "{text}");
    assert!(text.contains("GitHub refused to merge PR #72"), "{text}");
    assert!(text.contains("head moved"), "{text}");
    assert!(
        text.contains(&format!("Pull request is open: {url}")),
        "{text}"
    );
    assert!(
        text.contains(
            "If the head moved, re-run: the merge is bound to the judged commit on purpose"
        ),
        "{text}"
    );
    assert_eq!(merge_calls(&gh).len(), 1);

    gh.reset_log();
    gh.set_command("pr view", json!([view_response(good)]));
    gh.set_command("pr merge", json!([{"exit": 6, "stderr": "answer lost"}]));
    gh.set_command(
        "pr view state",
        json!([{"exit": 1, "stderr": "still unknown"}]),
    );
    let output = gh.merge_pr(&fixture, &module, &["--pr", "72"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(6), "{text}");
    assert!(
        text.contains(&format!(
            "Pull request state is unknown for PR #72 ({url}); check: gh pr view 72 --repo example/one --json state,url"
        )),
        "{text}"
    );
    assert_eq!(merge_calls(&gh).len(), 1);
}

#[test]
fn merge_timeout_is_bounded_recovers_merged_and_exits_124() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let good = facts(
        73,
        "EXM-60 Timeout merge",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "",
    );
    let url = "https://github.com/example/one/pull/73";
    gh.set_command("pr view", json!([view_response(good)]));
    gh.set_command("pr merge", json!([{"exit": 0, "sleep": 10}]));
    gh.set_command(
        "pr view state",
        json!([{"exit": 0, "stdout": format!("{{\"state\":\"MERGED\",\"url\":\"{url}\"}}\n")}]),
    );
    let started = Instant::now();
    let output = gh.merge_pr(&fixture, &module, &["--pr", "73"]);
    let elapsed = started.elapsed();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(124), "{text}");
    assert!(elapsed < Duration::from_secs(20), "took {elapsed:?}");
    assert!(text.contains("GitHub merge timed out for PR #73"), "{text}");
    assert!(
        text.contains(&format!("Pull request is merged: {url}")),
        "{text}"
    );
    assert_eq!(merge_calls(&gh).len(), 1);
}

#[test]
fn ctrl_c_during_merge_ends_at_once_and_reports_unknown_without_retry() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let good = facts(
        74,
        "EXM-60 Interrupt merge",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "",
    );
    let url = "https://github.com/example/one/pull/74";
    gh.set_command("pr view", json!([view_response(good)]));
    gh.set_command("pr merge", json!([{"exit": 0, "sleep": 30}]));
    let child = gh.spawn_merge_pr(&fixture, &module, &["--pr", "74"]);
    gh.wait_for_call(&["pr", "merge"]);
    let started = Instant::now();
    send_int(child.id());
    let output = child.wait_with_output().unwrap();
    let elapsed = started.elapsed();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(130), "{text}");
    assert!(elapsed < Duration::from_secs(5), "took {elapsed:?}");
    assert!(
        text.contains("Merge interrupted after the request was sent"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "Pull request state is unknown for PR #74 ({url}); check: gh pr view 74 --repo example/one --json state,url"
        )),
        "{text}"
    );
    assert_eq!(merge_calls(&gh).len(), 1);
    assert_eq!(view_calls(&gh).len(), 1, "no recovery read after Ctrl+C");
}

#[test]
fn missing_gh_refuses_merge_after_reading_configuration() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    git(&module, &["switch", "-q", "-c", BRANCH]);
    let real_git = find_program("git").expect("git installed");
    let bin = fixture.temp.path().join("no-gh-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("git");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nexec '{}' \"$@\"\n", real_git.display()),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).unwrap();
    let mut command = fixture.command(&module);
    command.env("PATH", &bin);
    command
        .arg("git")
        .arg("--repo")
        .arg("shared/one")
        .arg("merge-pr")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args(["--pr", "90"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("GitHub CLI not found in PATH"), "{text}");
    assert!(text.contains("Install: https://cli.github.com/"), "{text}");
}
