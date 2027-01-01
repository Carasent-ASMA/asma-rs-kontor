//! `kontor git merge-pr`: squash merge policy, refusals, attestation, lost
//! answers, timeouts and interruption.

#[path = "git_commit_support/mod.rs"]
mod support;

use kontor_core::id::ContentHash;
use serde_json::{Value, json};
use support::*;

#[test]
fn squash_merge_success_uses_exact_bound_command_and_dry_run_changes_nothing() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let good = facts(
        60,
        "EXM-60 Merge me",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "do not merge commits by hand",
    );
    view_ok(&fixture, &gh, good.clone());
    gh.set_command("pr merge", json!([{"exit": 0}]));
    let output = gh.merge_pr(&fixture, &module, &["--pr", "60", "--delete-branch"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let calls = merge_calls(&gh);
    assert_eq!(calls.len(), 1, "{text}");
    let argv = &calls[0].argv;
    let expected = vec![
        "pr",
        "merge",
        "60",
        "--repo",
        "example/one",
        "--squash",
        "--match-head-commit",
        sha.as_str(),
        "--delete-branch",
    ];
    assert_eq!(argv, &expected);
    assert!(
        text.contains(&format!(
            "Squash-merged PR #60 at {}: https://github.com/example/one/pull/60",
            &sha[..12]
        )),
        "{text}"
    );
    assert!(
        text.contains("gh pr merge 60 --repo example/one --squash --match-head-commit"),
        "{text}"
    );

    gh.reset_log();
    view_ok(&fixture, &gh, good);
    let output = gh.merge_pr(&fixture, &module, &["--pr", "60", "--dry-run"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(merge_calls(&gh).is_empty(), "{:?}", gh.invocations());
    assert!(
        text.contains(&format!(
            "Dry run: PR #60 (EXM-60 Merge me) would be squash-merged at {}",
            &sha[..12]
        )),
        "{text}"
    );
    assert!(
        text.contains("gh pr merge 60 --repo example/one --squash --match-head-commit"),
        "{text}"
    );
    assert!(
        text.contains("Dry run: Kontor publication attestation was not requested or checked"),
        "{text}"
    );
}

#[test]
fn merge_attests_exact_pr_title_and_head_but_dry_run_and_without_attestation_skip_it() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let server = RealmServer::start(json!([project_entry(PROJECT_ID, &fixture.root)]));
    let state_root = fixture.temp.path().join("custom-merge-realm");
    write_realm_state(&state_root, &server.url);
    let state_root_arg = state_root.to_str().unwrap();
    let good = facts(
        61,
        "EXM-60 Attested merge",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "",
    );
    view_ok(&fixture, &gh, good.clone());
    let output = gh.merge_pr(&fixture, &module, &["--pr", "61", "--dry-run"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert!(
        server.attest_requests().is_empty(),
        "dry run must not attest"
    );

    view_ok(&fixture, &gh, good.clone());
    let output = gh.merge_pr(
        &fixture,
        &module,
        &["--pr", "61", "--state-root", state_root_arg],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    let body = requests[0].body.as_ref().unwrap();
    assert_eq!(body["repository"], "example/one");
    assert_eq!(body["base_branch"], "master");
    assert_eq!(body["head_branch"], BRANCH);
    assert_eq!(body["head_sha"], sha);
    assert_eq!(body["pull_request"], 61);
    assert_eq!(body["title"], "EXM-60 Attested merge");
    let material = format!("example/one\n{BRANCH}\n{sha}\n61\nEXM-60 Attested merge");
    let digest = ContentHash::of(material.as_bytes());
    let short: String = digest.as_str().chars().take(32).collect();
    assert_eq!(
        requests[0].idempotency_key.as_deref(),
        Some(format!("kontor-cli-publication-{short}").as_str())
    );
    assert_eq!(merge_calls(&gh).len(), 1);

    gh.reset_log();
    view_ok(&fixture, &gh, good.clone());
    let output = gh.merge_pr(
        &fixture,
        &module,
        &[
            "--pr",
            "61",
            "--state-root",
            state_root_arg,
            "--without-attestation",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Publishing 'feat/EXM-60-merge' without a Kontor attestation"),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 1, "no new attestation");
    assert_eq!(merge_calls(&gh).len(), 1);
}

#[test]
fn governed_merge_refusal_blocks_github_merge_and_paseo_warns_through() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let server = RealmServer::start(json!([project_entry(PROJECT_ID, &fixture.root)]));
    write_realm_state(&fixture.home.join(".local/state/kontor/exm"), &server.url);
    let good = facts(
        62,
        "EXM-60 Refused merge",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "",
    );
    server.set_attest_response(
        200,
        json!({"accepted": false, "reasons": ["binding_mismatch"], "attestation_id": "att-ref"}),
    );
    view_ok(&fixture, &gh, good.clone());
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
        .args(["--pr", "62"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Merge blocked by policy: Kontor refused"),
        "{text}"
    );
    assert!(text.contains("binding_mismatch"), "{text}");
    assert!(merge_calls(&gh).is_empty());

    gh.reset_log();
    server.set_attest_response(
        200,
        json!({"accepted": false, "reasons": ["binding_mismatch"], "attestation_id": "att-ref"}),
    );
    view_ok(&fixture, &gh, good);
    let output = gh.merge_pr(&fixture, &module, &["--pr", "62"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Kontor would refuse 'feat/EXM-60-merge' (binding_mismatch)"),
        "{text}"
    );
    assert_eq!(merge_calls(&gh).len(), 1);
}

#[test]
fn merge_refusals_cover_state_draft_holds_wip_base_branch_grammar_title_and_head() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let title = "EXM-60 Merge me";
    let cases: Vec<(Value, &str)> = vec![
        (
            facts(70, title, BRANCH, &sha, "master", "CLOSED", false, ""),
            "PR #70 is closed",
        ),
        (
            facts(70, title, BRANCH, &sha, "master", "OPEN", true, ""),
            "PR #70 is open and a draft",
        ),
        (
            facts(
                70,
                "WIP Merge me",
                BRANCH,
                &sha,
                "master",
                "OPEN",
                false,
                "",
            ),
            "carries a hold (title starts with WIP)",
        ),
        (
            facts(
                70,
                "EXM-60 do-not-merge merge",
                BRANCH,
                &sha,
                "master",
                "OPEN",
                false,
                "",
            ),
            "carries a hold ('do-not-merge' in the title)",
        ),
        (
            facts(
                70,
                title,
                BRANCH,
                &sha,
                "master",
                "OPEN",
                false,
                "please DO NOT MERGE this",
            ),
            "carries a hold ('DO NOT MERGE' in the body)",
        ),
        (
            facts(
                70,
                "EXM-60 REVIEW-ONLY merge",
                BRANCH,
                &sha,
                "master",
                "OPEN",
                false,
                "",
            ),
            "carries a hold ('REVIEW-ONLY' in the title)",
        ),
        (
            facts(70, title, BRANCH, &sha, "develop", "OPEN", false, ""),
            "targets 'develop', not 'master' (base_branch_not_default)",
        ),
        (
            facts(
                70,
                "EXM-60 title",
                "cat-11",
                &sha,
                "master",
                "OPEN",
                false,
                "",
            ),
            "branch 'cat-11' refused",
        ),
        (
            facts(70, "Wrong title", BRANCH, &sha, "master", "OPEN", false, ""),
            "title 'Wrong title' refused (pr_title_key_missing",
        ),
        (
            facts(
                70,
                "EXM-60 Nope",
                "releases/v1.2.3",
                &sha,
                "master",
                "OPEN",
                false,
                "",
            ),
            "title 'EXM-60 Nope' refused (release_title_mismatch",
        ),
        (
            facts(70, title, BRANCH, "abc", "master", "OPEN", false, ""),
            "PR #70 reports no head commit",
        ),
        (
            facts(70, title, BRANCH, "", "master", "OPEN", false, ""),
            "PR #70 reports no head commit",
        ),
        (
            facts(70, title, BRANCH, &sha, "master", "", false, ""),
            "PR #70 is unknown",
        ),
    ];
    let mut responses = Vec::new();
    for (value, _) in &cases {
        responses.push(view_response(value.clone()));
    }
    gh.set_command("pr view", json!(responses));
    for (_value, expected) in cases {
        let output = gh.merge_pr(&fixture, &module, &["--pr", "70"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{expected}: {text}");
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(merge_calls(&gh).is_empty(), "{:?}", merge_calls(&gh));

    let sanitized = facts(
        70,
        "EXM-60 DO NOT MERGE\u{1b}[31m",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "",
    );
    view_ok(&fixture, &gh, sanitized);
    let output = gh.merge_pr(&fixture, &module, &["--pr", "70"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text:?}");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(
        text.contains("carries a hold ('DO NOT MERGE' in the title)"),
        "{text}"
    );
}

#[test]
fn match_head_mismatch_refuses_before_policy_and_attestation() {
    let (fixture, gh, module, sha) = fixture_with_gh();
    let other = "f".repeat(40);
    view_ok(
        &fixture,
        &gh,
        facts(
            71,
            "EXM-60 Match",
            BRANCH,
            &sha,
            "master",
            "CLOSED",
            true,
            "",
        ),
    );
    let output = gh.merge_pr(&fixture, &module, &["--pr", "71", "--match-head", &other]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains(&format!(
            "PR #71 is at head {}, not the checked head ffffffffffff",
            &sha[..12]
        )),
        "{text}"
    );
    assert!(merge_calls(&gh).is_empty());

    gh.reset_log();
    view_ok(
        &fixture,
        &gh,
        facts(
            71,
            "EXM-60 Match",
            BRANCH,
            &sha,
            "master",
            "OPEN",
            false,
            "",
        ),
    );
    let output = gh.merge_pr(
        &fixture,
        &module,
        &["--pr", "71", "--match-head", &sha, "--dry-run"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
}

#[test]
fn missing_slug_selector_and_unreadable_pr_refuse_before_merge() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    git(&module, &["switch", "-q", "-c", BRANCH]);
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "https://gitlab.com/example/one.git",
        ],
    );
    let output = gh.merge_pr(&fixture, &module, &["--pr", "80"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Warning: Remote host is not GitHub for repo"),
        "{text}"
    );
    assert!(text.contains("Merge blocked: the remote of"), "{text}");
    assert!(gh.invocations().is_empty());

    use_github_origin(&module, &fixture, "example/one");
    git(&module, &["checkout", "-q", "--detach"]);
    let output = gh.merge_pr(&fixture, &module, &[]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Merge blocked: pass --pr <number> or check out the branch to merge"),
        "{text}"
    );
    assert!(gh.invocations().is_empty());

    git(&module, &["switch", "-q", BRANCH]);
    gh.set_command(
        "pr view",
        json!([{"exit": 1, "stderr": "not found \u{1b}[31mgh-secret\u{7}\n"}]),
    );
    let mut command = gh.command(&fixture, &module);
    command.env("GH_TOKEN", "gh-secret");
    command
        .arg("git")
        .arg("--repo")
        .arg("shared/one")
        .arg("merge-pr")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args(["--pr", "80"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text:?}");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains('\u{7}'), "{text:?}");
    assert!(!text.contains("gh-secret"), "{text}");
    assert!(
        text.contains("Cannot read pull request '80' in example/one"),
        "{text}"
    );
    assert!(text.contains("not found  [31m[redacted]"), "{text:?}");
    assert!(merge_calls(&gh).is_empty());

    gh.reset_log();
    gh.set_command("pr view", json!([{"exit": 0, "stdout": "not json"}]));
    let output = gh.merge_pr(&fixture, &module, &["--pr", "80"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("GitHub returned an unreadable pull request"),
        "{text}"
    );
    assert!(merge_calls(&gh).is_empty());

    let base = facts(
        80,
        "EXM-60 Unclear draft flag",
        BRANCH,
        &head(&module),
        "master",
        "OPEN",
        false,
        "",
    );
    let missing_draft = {
        let mut value = base.clone();
        value.as_object_mut().unwrap().remove("isDraft");
        value
    };
    let invalid_draft = {
        let mut value = base;
        value["isDraft"] = json!("false");
        value
    };
    for unclear in [missing_draft, invalid_draft] {
        gh.reset_log();
        gh.set_command("pr view", json!([view_response(unclear)]));
        let output = gh.merge_pr(&fixture, &module, &["--pr", "80"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(
            text.contains("GitHub returned an unreadable pull request"),
            "{text}"
        );
        assert!(merge_calls(&gh).is_empty(), "{:?}", merge_calls(&gh));
    }
}

#[test]
fn a_lead_cannot_merge_on_an_unconfirmed_or_different_head() {
    use std::os::unix::fs::PermissionsExt;
    let (fixture, gh, module, sha) = fixture_with_gh();
    let script = gh.bin.join("kontor-fleet");
    let good = facts(
        60,
        "EXM-60 Merge me",
        BRANCH,
        &sha,
        "master",
        "OPEN",
        false,
        "reviewed",
    );
    for (status, revision, repository, code) in [
        ("held", &sha, Some("example/one"), 1),
        ("verified", &"b".repeat(40), Some("example/one"), 1),
        ("verified", &sha, Some("example/other"), 1),
        ("verified", &sha, None, 1),
        ("unmanaged", &sha, Some("example/other"), 1),
        ("verified", &sha, Some("example/one"), 0),
    ] {
        view_ok(&fixture, &gh, good.clone());
        gh.set_command("pr merge", json!([{"exit":0}]));
        let response =
            json!({"revision":revision,"status":status,"destination":null,"repository":repository});
        let record = gh.bin.join("publication.args");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ -d \"$KONTOR_CONFIG_DIR\" ] || exit 2\nprintf '%s\\n' \"$@\" > \"$ARGS_FILE\"\necho '{response}'\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = gh
            .command(&fixture, &module)
            .env("PASEO_AGENT_ID", "lead")
            .env("ARGS_FILE", &record)
            .args(["git", "merge-pr", "--repo", "shared/one", "--config-dir"])
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root)
            .args(["--pr", "60"])
            .output()
            .unwrap();
        let request = std::fs::read_to_string(&record).unwrap();
        let args: Vec<_> = request.lines().collect();
        assert_eq!(
            &args[..9],
            &[
                "goal",
                "publication",
                "--title",
                "EXM-60 Merge me",
                "--revision",
                &sha,
                "--repository",
                "example/one",
                "--source",
            ]
        );
        assert_eq!(args.len(), 10);
        assert_eq!(
            std::fs::canonicalize(args[9]).unwrap(),
            module.canonicalize().unwrap()
        );
        std::fs::remove_file(&record).unwrap();
        assert_eq!(output.status.code(), Some(code), "{}", combined(&output));
        assert_eq!(merge_calls(&gh).len(), usize::from(code == 0));
    }
}
