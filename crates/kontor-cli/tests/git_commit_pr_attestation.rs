//! Publication attestation facts for pull-request creation and reuse.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};

use kontor_core::id::ContentHash;
use serde_json::{Value, json};
use support::*;

const PROJECT_ID: &str = "0195f7a0-0000-7000-8000-000000000001";

fn projects_for(fixture: &Fixture) -> Value {
    json!([project_entry(PROJECT_ID, &fixture.root)])
}

fn default_state_root(fixture: &Fixture) -> PathBuf {
    fixture.home.join(".local/state/kontor/exm")
}

fn fixture_with_realm() -> (Fixture, RealmServer, FakeGh, PathBuf) {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_realm_state(&default_state_root(&fixture), &server.url);
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    (fixture, server, gh, module)
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn expected_key(
    repository: &str,
    branch: &str,
    sha: &str,
    pull_request: Option<u64>,
    title: Option<&str>,
) -> String {
    let material = format!(
        "{repository}\n{branch}\n{sha}\n{}\n{}",
        pull_request.unwrap_or(0),
        title.unwrap_or("")
    );
    let digest = ContentHash::of(material.as_bytes());
    let short: String = digest.as_str().chars().take(32).collect();
    format!("kontor-cli-publication-{short}")
}

fn refusal_body() -> Value {
    json!({
        "accepted": false,
        "reasons": ["binding_mismatch"],
        "attestation_id": "att-ref",
    })
}

fn accepted_body() -> Value {
    json!({"accepted": true, "attestation_id": "att-ok", "reasons": []})
}

fn create_calls(gh: &FakeGh) -> usize {
    gh.invocations()
        .into_iter()
        .filter(|call| {
            call.argv
                .starts_with(&["pr".to_owned(), "create".to_owned()])
        })
        .count()
}

#[test]
fn pr_create_attests_push_unchanged_then_title_with_a_distinct_key() {
    let (fixture, server, gh, module) = fixture_with_realm();
    git(&module, &["switch", "-q", "-c", "feat/EXM-30-pr"]);
    staged(&module, "pr attestation\n");
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: EXM-30 Add PR attestation",
            "--push",
            "--create-pr",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    let sha = head(&module);
    let push = &requests[0];
    let push_body = push.body.as_ref().unwrap();
    assert!(push_body.get("pull_request").is_none(), "{push_body}");
    assert!(push_body.get("title").is_none(), "{push_body}");
    assert_eq!(
        push.idempotency_key.as_deref(),
        Some(expected_key("example/one", "feat/EXM-30-pr", &sha, None, None).as_str())
    );
    let pr = &requests[1];
    let pr_body = pr.body.as_ref().unwrap();
    assert_eq!(pr_body["title"], "EXM-30 Add PR attestation");
    assert!(pr_body.get("pull_request").is_none(), "{pr_body}");
    assert_eq!(
        pr.idempotency_key.as_deref(),
        Some(
            expected_key(
                "example/one",
                "feat/EXM-30-pr",
                &sha,
                None,
                Some("EXM-30 Add PR attestation")
            )
            .as_str()
        )
    );
    assert_ne!(push.idempotency_key, pr.idempotency_key);
    assert_eq!(create_calls(&gh), 1);
}

#[test]
fn pr_reuse_attests_existing_pull_request_number_and_title() {
    let (fixture, server, gh, module) = fixture_with_realm();
    let head_oid = feature_with_commit(&module, "feat/EXM-30-reuse", "feat: Reuse me");
    gh.set_command(
        "pr list open",
        json!([{
            "exit": 0,
            "stdout": "[{\"url\":\"https://github.com/example/one/pull/55\",\"title\":\"EXM-30 Reused title\",\"number\":55}]\n"
        }]),
    );
    let output = gh.commit(
        &fixture,
        &module,
        &["--push", "--create-pr", "--pr-title", "EXM-30 Reused title"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    let reuse = &requests[1];
    let body = reuse.body.as_ref().unwrap();
    assert_eq!(body["pull_request"], 55);
    assert_eq!(body["title"], "EXM-30 Reused title");
    assert_eq!(body["head_sha"], head_oid);
    assert_eq!(
        reuse.idempotency_key.as_deref(),
        Some(
            expected_key(
                "example/one",
                "feat/EXM-30-reuse",
                &head_oid,
                Some(55),
                Some("EXM-30 Reused title")
            )
            .as_str()
        )
    );
    assert_eq!(create_calls(&gh), 0);
    assert!(
        text.contains("GitHub PR already exists: https://github.com/example/one/pull/55"),
        "{text}"
    );
}

#[test]
fn governed_pr_attestation_refusal_blocks_gh_create_after_push() {
    let (fixture, server, gh, module) = fixture_with_realm();
    server.set_attest_response(200, accepted_body());
    server.set_attest_response(200, refusal_body());
    git(&module, &["switch", "-q", "-c", "feat/EXM-30-governed"]);
    staged(&module, "governed pr\n");
    let output = gh.commit_with_env(
        &fixture,
        &module,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
        &["-m", "feat: Governed PR", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("PR creation blocked by policy: Kontor refused"),
        "{text}"
    );
    assert!(text.contains("binding_mismatch"), "{text}");
    assert!(
        text.contains(
            "Commit and push already completed for shared/one; no pull request was confirmed open"
        ),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 2);
    assert_eq!(create_calls(&gh), 0);
    assert!(
        remote_ref(
            &fixture.origin("shared/one"),
            "refs/heads/feat/EXM-30-governed"
        )
        .is_some()
    );
}

#[test]
fn paseo_pr_attestation_refusal_warns_and_still_creates_the_pr() {
    let (fixture, server, gh, module) = fixture_with_realm();
    server.set_attest_response(200, accepted_body());
    server.set_attest_response(200, refusal_body());
    git(&module, &["switch", "-q", "-c", "feat/EXM-30-paseo"]);
    staged(&module, "paseo pr\n");
    let output = gh.commit(
        &fixture,
        &module,
        &["-m", "feat: Paseo PR", "--push", "--create-pr"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains(
            "Warning: Kontor would refuse 'feat/EXM-30-paseo' (binding_mismatch); publishing anyway"
        ),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 2);
    assert_eq!(create_calls(&gh), 1);
    assert!(text.contains("Created GitHub PR:"), "{text}");
}

#[test]
fn without_attestation_warns_and_creates_pr_without_contacting_realm() {
    let (fixture, server, gh, module) = fixture_with_realm();
    git(&module, &["switch", "-q", "-c", "feat/EXM-30-exempt"]);
    staged(&module, "exempt\n");
    let output = gh.commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Exempt",
            "--push",
            "--create-pr",
            "--without-attestation",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains(
            "Publishing 'feat/EXM-30-exempt' without a Kontor attestation (--without-attestation)"
        ),
        "{text}"
    );
    assert!(server.attest_requests().is_empty());
    assert_eq!(create_calls(&gh), 1);
}

#[test]
fn pr_attestation_uses_push_address_and_state_root_option() {
    let fixture = Fixture::new(&["shared/one"]);
    let option_server = RealmServer::start(projects_for(&fixture));
    let env_server = RealmServer::start(projects_for(&fixture));
    let option_root = fixture.temp.path().join("option-realm");
    let env_root = fixture.temp.path().join("env-realm");
    write_realm_state(&option_root, &option_server.url);
    write_realm_state(&env_root, &env_server.url);
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    git(
        &module,
        &[
            "config",
            "remote.origin.pushurl",
            "https://github.com/example/two.git",
        ],
    );
    git(&module, &["switch", "-q", "-c", "feat/EXM-30-push-address"]);
    staged(
        &module,
        "push address
",
    );
    let output = gh.commit_with_env(
        &fixture,
        &module,
        &[("KONTOR_STATE_ROOT", env_root.to_str().unwrap())],
        &[
            "--state-root",
            option_root.to_str().unwrap(),
            "-m",
            "feat: Push address",
            "--push",
            "--create-pr",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(env_server.attest_requests().is_empty(), "{text}");
    let requests = option_server.attest_requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    for request in requests {
        assert_eq!(
            request.body.as_ref().unwrap()["repository"],
            "example/two",
            "{text}"
        );
    }
    assert_eq!(create_calls(&gh), 1);
}
