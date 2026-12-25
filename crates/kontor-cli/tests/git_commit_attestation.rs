//! Publication attestation behavior for `kontor git commit --push` against a
//! loopback stub of the Kontor realm API.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

const PROJECT_ID: &str = "0195f7a0-0000-7000-8000-000000000001";
const OTHER_PROJECT_ID: &str = "0195f7a0-0000-7000-8000-000000000002";

fn commit(fixture: &Fixture, cwd: &Path, args: &[&str]) -> std::process::Output {
    let wrapper = local_push_wrapper(fixture);
    commit_command_with_path(fixture, cwd, &wrapper, args)
        .output()
        .unwrap()
}

fn commit_with_env(
    fixture: &Fixture,
    cwd: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> std::process::Output {
    let wrapper = local_push_wrapper(fixture);
    let mut command = commit_command_with_path(fixture, cwd, &wrapper, args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().unwrap()
}

fn commit_with_state_root(
    fixture: &Fixture,
    cwd: &Path,
    state_root: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> std::process::Output {
    let wrapper = local_push_wrapper(fixture);
    let mut command = commit_command_with_state_root(fixture, cwd, state_root, args);
    command.env("PATH", path_with_wrapper(&wrapper));
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().unwrap()
}

/// Run a commit with a Git wrapper that records push attempts and stops them
/// before any network access, so tests can prove whether a push was attempted.
fn commit_without_network_push(
    fixture: &Fixture,
    cwd: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> (std::process::Output, PathBuf) {
    let marker = fixture.temp.path().join("git-push-attempted");
    let wrapper = install_wrapper(
        fixture,
        r#"
if cmd == "push":
    with open(os.environ["KONTOR_TEST_PUSH_MARKER"], "a") as handle:
        handle.write("push\n")
    sys.exit(0)
"#,
    );
    let mut command = commit_command_with_path(fixture, cwd, &wrapper, args);
    command.env("KONTOR_TEST_PUSH_MARKER", &marker);
    for (key, value) in envs {
        command.env(key, value);
    }
    (command.output().unwrap(), marker)
}

fn feature(module: &Path) {
    git(module, &["switch", "-q", "-c", "feat/EXM-30-attest"]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn default_state_root(fixture: &Fixture) -> PathBuf {
    fixture.home.join(".local/state/kontor/exm")
}

fn github_origin(fixture: &Fixture, module: &Path, slug: &str) {
    use_github_push_with_local_fetch(module, &fixture.origin("shared/one"), slug);
}

fn write_default_realm(fixture: &Fixture, server: &RealmServer) {
    write_realm_state(&default_state_root(fixture), &server.url);
}

fn projects_for(fixture: &Fixture) -> Value {
    json!([
        project_entry(OTHER_PROJECT_ID, &fixture.temp.path().join("other-root")),
        project_entry(PROJECT_ID, &fixture.root),
    ])
}

fn refusal_body() -> Value {
    json!({
        "accepted": false,
        "reasons": ["binding_mismatch"],
        "attestation_id": "att-ref",
    })
}

#[test]
fn attests_github_push_with_matched_project_and_exact_publication_facts() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "attested\n");
    let output = commit(&fixture, &module, &["-m", "feat: Attested push", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Kontor attested 'feat/EXM-30-attest' (recorded att-1)"),
        "{text}"
    );
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-30-attest"),
        "{text}"
    );
    assert_eq!(server.project_requests(), 1);
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.path,
        format!("/v1/projects/{PROJECT_ID}/publication:attest")
    );
    assert_eq!(
        request.authorization.as_deref(),
        Some("Bearer realm-operator-secret")
    );
    let key = request.idempotency_key.as_deref().expect("idempotency key");
    assert!(key.starts_with("kontor-cli-publication-"), "{key}");
    assert_eq!(key.len(), "kontor-cli-publication-".len() + 32, "{key}");
    let body = request.body.as_ref().expect("body");
    assert_eq!(body["repository"], "example/one");
    assert_eq!(body["base_branch"], "master");
    assert_eq!(body["head_branch"], "feat/EXM-30-attest");
    assert_eq!(body["head_sha"], head(&module));
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-30-attest"]
        ),
        head(&module)
    );
}

#[test]
fn governed_refusal_and_outage_stop_each_push_and_keep_the_commit() {
    for (name, env) in [
        ("surface", vec![("EXM_ORCHESTRATION_SURFACE", "kontor")]),
        ("seat-auth", vec![("KONTOR_AUTH", "1")]),
    ] {
        let fixture = Fixture::new(&["shared/one"]);
        let server = RealmServer::start(projects_for(&fixture));
        write_default_realm(&fixture, &server);
        server.set_attest_response(200, refusal_body());
        let module = fixture.module("shared/one");
        feature(&module);
        github_origin(&fixture, &module, "example/one");
        staged(&module, "governed\n");
        let output = commit_with_env(
            &fixture,
            &module,
            &env,
            &["-m", "feat: Governed refusal", "--push"],
        );
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{name}: {text}");
        assert!(
            text.contains("Push blocked by policy: Kontor refused"),
            "{name}: {text}"
        );
        assert!(text.contains("binding_mismatch"), "{name}: {text}");
        assert!(text.contains("att-ref"), "{name}: {text}");
        assert!(
            text.contains("Push stopped before writing to origin"),
            "{name}: {text}"
        );
        assert!(text.contains("is kept locally"), "{name}: {text}");
        assert!(text.contains("Next:"), "{name}: {text}");
        assert!(!text.contains("Pushed:"), "{name}: {text}");
        assert_eq!(server.attest_requests().len(), 1, "{name}");
        assert_eq!(commit_message(&module), "feat: Governed refusal", "{name}");
        assert!(
            git_try(
                &fixture.origin("shared/one"),
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/heads/feat/EXM-30-attest"
                ]
            )
            .status
            .code()
                != Some(0),
            "{name}: push must not reach the remote"
        );
    }

    // Outage responses fail closed where Kontor governs.
    for (status, body) in [
        (
            503,
            json!({"code": "unavailable", "message": "daemon busy"}),
        ),
        (500, json!({"code": "internal", "message": "boom"})),
    ] {
        let fixture = Fixture::new(&["shared/one"]);
        let server = RealmServer::start(projects_for(&fixture));
        write_default_realm(&fixture, &server);
        server.set_attest_response(status, body);
        let module = fixture.module("shared/one");
        feature(&module);
        github_origin(&fixture, &module, "example/one");
        staged(&module, "outage\n");
        let output = commit_with_env(
            &fixture,
            &module,
            &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
            &["-m", "feat: Governed outage", "--push"],
        );
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{status}: {text}");
        assert!(text.contains("Kontor could not attest"), "{status}: {text}");
        assert!(text.contains("is kept locally"), "{status}: {text}");
        assert!(!text.contains("Pushed:"), "{status}: {text}");
        assert_eq!(commit_message(&module), "feat: Governed outage");
        assert!(
            git_try(
                &fixture.origin("shared/one"),
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/heads/feat/EXM-30-attest"
                ]
            )
            .status
            .code()
                != Some(0),
            "outage must not push"
        );
    }
}

#[test]
fn unknown_surface_value_stops_the_push() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "unknown surface\n");
    let output = commit_with_env(
        &fixture,
        &module,
        &[("EXM_ORCHESTRATION_SURFACE", "bogus")],
        &["-m", "feat: Unknown surface", "--push"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("unsupported orchestration surface"), "{text}");
    assert!(!text.contains("Pushed:"), "{text}");
    assert_eq!(server.attest_requests().len(), 0);
    assert_eq!(commit_message(&module), "feat: Unknown surface");
}

#[test]
fn non_governed_refusal_or_outage_warns_only_and_pushes() {
    let refusal_cases: [(&str, &[(&str, &str)]); 2] = [
        ("default-paseo", &[]),
        ("explicit-paseo", &[("EXM_ORCHESTRATION_SURFACE", "paseo")]),
    ];
    for (name, env) in refusal_cases {
        let fixture = Fixture::new(&["shared/one"]);
        let server = RealmServer::start(projects_for(&fixture));
        write_default_realm(&fixture, &server);
        server.set_attest_response(200, refusal_body());
        let module = fixture.module("shared/one");
        feature(&module);
        github_origin(&fixture, &module, "example/one");
        staged(&module, "warned\n");
        let output = commit_with_env(
            &fixture,
            &module,
            env,
            &["-m", "feat: Warned refusal", "--push"],
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{name}: {text}");
        assert!(text.contains("would refuse"), "{name}: {text}");
        assert!(text.contains("publishing anyway"), "{name}: {text}");
        assert!(
            text.contains("Refusal recorded as attestation att-ref"),
            "{name}: {text}"
        );
        assert!(
            text.contains("Pushed: origin -> refs/heads/feat/EXM-30-attest"),
            "{name}: {text}"
        );
        assert_eq!(server.attest_requests().len(), 1, "{name}");
        assert_eq!(
            git(
                &fixture.origin("shared/one"),
                &["rev-parse", "refs/heads/feat/EXM-30-attest"]
            ),
            head(&module),
            "{name}"
        );
    }

    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    server.set_attest_response(
        503,
        json!({"code": "unavailable", "message": "daemon busy"}),
    );
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "warned outage\n");
    let output = commit(&fixture, &module, &["-m", "feat: Warned outage", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Kontor could not attest"), "{text}");
    assert!(
        text.contains("publishing on the local branch grammar"),
        "{text}"
    );
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-30-attest"),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 1);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-30-attest"]
        ),
        head(&module)
    );
}

#[test]
fn skips_attestation_for_non_github_missing_realm_and_without_attestation() {
    // Non-GitHub remote with a realm configured.
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "non github\n");
    let output = commit(&fixture, &module, &["-m", "feat: Non GitHub", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Remote of shared/one is not GitHub; no Kontor attestation"),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 0);
    assert_eq!(server.project_requests(), 0);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-30-attest"]
        ),
        head(&module)
    );

    // Another non-GitHub host is also skipped.
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    let module = fixture.module("shared/one");
    feature(&module);
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "https://gitlab.example.invalid/example/one.git",
        ],
    );
    git(
        &module,
        &[
            "config",
            "remote.origin.pushurl",
            fixture.origin("shared/one").to_str().unwrap(),
        ],
    );
    staged(&module, "gitlab\n");
    let output = commit(&fixture, &module, &["-m", "feat: GitLab", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("not GitHub; no Kontor attestation"), "{text}");
    assert_eq!(server.attest_requests().len(), 0);

    // No realm is configured at all.
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "no realm\n");
    let output = commit(&fixture, &module, &["-m", "feat: No realm", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("No Kontor realm is configured on this machine"),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 0);
    assert_eq!(server.project_requests(), 0);

    // Explicit override.
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "without attestation\n");
    let output = commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Without attestation",
            "--push",
            "--without-attestation",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("without a Kontor attestation (--without-attestation)"),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 0);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-30-attest"]
        ),
        head(&module)
    );
}

#[test]
fn protected_push_skips_attestation_and_records_policy_notice() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    server.set_attest_response(200, refusal_body());
    let module = fixture.module("shared/one");
    github_origin(&fixture, &module, "example/one");
    staged(&module, "protected attestation skip\n");
    let output = commit_with_env(
        &fixture,
        &module,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
        &[
            "-m",
            "feat: Protected skip",
            "--push",
            "--allow-protected-push",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(server.attest_requests().len(), 0);
    assert_eq!(server.project_requests(), 0);
    assert!(commit_message(&module).contains("[EXM-POLICY] --allow-protected-push"));
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/master"]
        ),
        head(&module)
    );
}

#[test]
fn attests_before_each_push_target_and_second_refusal_stops_second_push() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    server.set_attest_response(
        200,
        json!({"accepted": true, "attestation_id": "att-origin", "reasons": []}),
    );
    server.set_attest_response(200, refusal_body());

    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    let backup = fixture.temp.path().join("backup.git");
    fs::create_dir_all(&backup).unwrap();
    git(&backup, &["init", "-q", "--bare", "-b", "master"]);
    git(
        &module,
        &["remote", "add", "backup", backup.to_str().unwrap()],
    );
    git(
        &module,
        &[
            "config",
            "remote.backup.pushurl",
            "https://github.com/example/backup.git",
        ],
    );
    staged(&module, "two attested targets\n");
    let output = commit_with_env(
        &fixture,
        &module,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
        &["-m", "feat: Two attested remotes", "--push"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Kontor attested 'feat/EXM-30-attest' (recorded att-origin)"),
        "{text}"
    );
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-30-attest"),
        "{text}"
    );
    assert!(
        text.contains("Push target: backup -> refs/heads/feat/EXM-30-attest"),
        "{text}"
    );
    assert!(
        text.contains("Push stopped before writing to backup"),
        "{text}"
    );
    assert!(!text.contains("Pushed: backup"), "{text}");
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].body.as_ref().unwrap()["repository"],
        "example/one"
    );
    assert_eq!(
        requests[1].body.as_ref().unwrap()["repository"],
        "example/backup"
    );
    let origin_branch = git(
        &fixture.origin("shared/one"),
        &["rev-parse", "refs/heads/feat/EXM-30-attest"],
    );
    assert_eq!(origin_branch, head(&module));
    assert!(
        git_try(
            &backup,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/feat/EXM-30-attest"
            ]
        )
        .status
        .code()
            != Some(0),
        "the refused second target must not receive the push"
    );
}

#[test]
fn project_id_and_state_root_environment_overrides() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(json!([
        project_entry(OTHER_PROJECT_ID, &fixture.temp.path().join("other-root")),
        project_entry(PROJECT_ID, &fixture.root),
    ]));
    // State root from KONTOR_STATE_ROOT, with the project-keyed id override
    // that differs from the root-matched project.
    let realm_dir = fixture.temp.path().join("custom-realm");
    write_realm_state(&realm_dir, &server.url);
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "env overrides\n");
    let output = commit_with_env(
        &fixture,
        &module,
        &[
            ("KONTOR_STATE_ROOT", realm_dir.to_str().unwrap()),
            ("EXM_KONTOR_PROJECT_ID", OTHER_PROJECT_ID),
        ],
        &["-m", "feat: Env override", "--push"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(server.project_requests(), 0);
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].path,
        format!("/v1/projects/{OTHER_PROJECT_ID}/publication:attest")
    );
}

#[test]
fn ctrl_c_between_attestation_and_push_keeps_the_commit_unpublished() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    server.set_attest_delay(Duration::from_millis(1500));
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "interrupted attestation\n");
    let stdout_path = fixture.temp.path().join("attest-interrupt-out");
    let stderr_path = fixture.temp.path().join("attest-interrupt-err");
    let mut command = commit_command(
        &fixture,
        &module,
        &["-m", "feat: Interrupted attestation", "--push"],
    );
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(fs::File::create(&stdout_path).unwrap()))
        .stderr(Stdio::from(fs::File::create(&stderr_path).unwrap()))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while server.attest_requests().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(server.attest_requests().len(), 1);
    send_int(child.id());
    let status = wait_for_child(&mut child, Duration::from_secs(15));
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = status.expect("commit did not exit after Ctrl+C");
    let text = format!(
        "{}{}",
        fs::read_to_string(&stdout_path).unwrap_or_default(),
        fs::read_to_string(&stderr_path).unwrap_or_default()
    );
    let local = head(&module);
    assert_eq!(status.code(), Some(130), "{text}");
    assert!(text.contains("Commit: "), "{text}");
    assert!(
        text.contains(&format!("Commit {local} is kept locally")),
        "{text}"
    );
    assert!(text.contains("Next: retry the push when ready"), "{text}");
    assert!(!text.contains("Pushed:"), "{text}");
    assert_eq!(commit_message(&module), "feat: Interrupted attestation");
    assert!(
        git_try(
            &fixture.origin("shared/one"),
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/feat/EXM-30-attest"
            ]
        )
        .status
        .code()
            != Some(0),
        "interrupted push must not reach the remote"
    );
}

#[test]
fn attestation_uses_push_addresses_not_fetch_addresses() {
    // Fetch local, push GitHub: Kontor is asked and a governed refusal stops
    // the push before the commit reaches the remote.
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    server.set_attest_response(200, refusal_body());
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "push address github\n");
    let fetch_url = git(&module, &["remote", "get-url", "origin"]);
    let push_url = git(&module, &["remote", "get-url", "--push", "origin"]);
    assert_ne!(fetch_url, push_url);
    assert!(!fetch_url.contains("github.com"), "{fetch_url}");
    assert!(push_url.contains("github.com"), "{push_url}");
    let output = commit_with_env(
        &fixture,
        &module,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
        &["-m", "feat: Push address asked", "--push"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Push blocked by policy: Kontor refused"),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 1);
    assert_eq!(
        server.attest_requests()[0].body.as_ref().unwrap()["repository"],
        "example/one"
    );
    assert!(
        git_try(
            &fixture.origin("shared/one"),
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/feat/EXM-30-attest"
            ]
        )
        .status
        .code()
            != Some(0),
        "governed refusal must stop the push"
    );

    // Mirror case: fetch GitHub, push local -> Kontor is not asked.
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    let module = fixture.module("shared/one");
    feature(&module);
    use_github_fetch_with_local_push(&module, &fixture.origin("shared/one"), "example/one");
    staged(&module, "mirror address\n");
    let output = commit(&fixture, &module, &["-m", "feat: Mirror address", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Remote of shared/one is not GitHub; no Kontor attestation"),
        "{text}"
    );
    assert_eq!(server.attest_requests().len(), 0);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-30-attest"]
        ),
        head(&module)
    );

    // Several push addresses with one GitHub repository: asked once.
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    server.set_attest_response(200, refusal_body());
    let module = fixture.module("shared/one");
    feature(&module);
    let origin = fixture.origin("shared/one");
    git(
        &module,
        &["config", "remote.origin.pushurl", origin.to_str().unwrap()],
    );
    git(
        &module,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            "https://github.com/example/one.git",
        ],
    );
    staged(&module, "several push addresses\n");
    let addresses = git(&module, &["remote", "get-url", "--push", "--all", "origin"]);
    assert!(addresses.lines().count() >= 2, "{addresses}");
    let output = commit_with_env(
        &fixture,
        &module,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
        &["-m", "feat: Several addresses", "--push"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert_eq!(server.attest_requests().len(), 1, "{text}");
    assert_eq!(
        server.attest_requests()[0].body.as_ref().unwrap()["repository"],
        "example/one"
    );
    assert!(
        git_try(
            &fixture.origin("shared/one"),
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/feat/EXM-30-attest"
            ]
        )
        .status
        .code()
            != Some(0),
        "refusal must stop the push"
    );
}

#[test]
fn state_root_option_is_used_and_wins_over_the_environment() {
    let fixture = Fixture::new(&["shared/one"]);
    let option_server = RealmServer::start(projects_for(&fixture));
    let env_server = RealmServer::start(projects_for(&fixture));
    let option_root = fixture.temp.path().join("option-realm");
    let env_root = fixture.temp.path().join("env-realm");
    write_realm_state(&option_root, &option_server.url);
    write_realm_state(&env_root, &env_server.url);
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    staged(&module, "state root option\n");
    let output = commit_with_state_root(
        &fixture,
        &module,
        &option_root,
        &[("KONTOR_STATE_ROOT", env_root.to_str().unwrap())],
        &["-m", "feat: State root option", "--push"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(option_server.attest_requests().len(), 1, "{text}");
    assert_eq!(env_server.attest_requests().len(), 0, "{text}");
    assert_eq!(
        option_server.attest_requests()[0].body.as_ref().unwrap()["repository"],
        "example/one"
    );
}

#[test]
fn distinct_github_push_addresses_are_each_attested_and_second_refusal_stops_push() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    server.set_attest_response(
        200,
        json!({"accepted": true, "attestation_id": "att-first", "reasons": []}),
    );
    server.set_attest_response(200, refusal_body());
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    git(
        &module,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            "git@github.com:example/two.git",
        ],
    );
    staged(&module, "distinct push addresses\n");
    let addresses = git(&module, &["remote", "get-url", "--push", "--all", "origin"]);
    assert_eq!(addresses.lines().count(), 2, "{addresses}");
    assert!(
        addresses
            .lines()
            .any(|line| line == "https://github.com/example/one.git"),
        "{addresses}"
    );
    assert!(
        addresses
            .lines()
            .any(|line| line == "git@github.com:example/two.git"),
        "{addresses}"
    );
    let (output, marker) = commit_without_network_push(
        &fixture,
        &module,
        &[("EXM_ORCHESTRATION_SURFACE", "kontor")],
        &["-m", "feat: Distinct push addresses", "--push"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Kontor attested 'feat/EXM-30-attest' (recorded att-first)"),
        "{text}"
    );
    assert!(
        text.contains("Push blocked by policy: Kontor refused"),
        "{text}"
    );
    assert!(text.contains("binding_mismatch"), "{text}");
    assert!(
        text.contains("Push stopped before writing to origin"),
        "{text}"
    );
    assert!(text.contains("is kept locally"), "{text}");
    assert!(!text.contains("Pushed:"), "{text}");
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 2, "{text}");
    let repositories: Vec<&str> = requests
        .iter()
        .map(|request| {
            request.body.as_ref().unwrap()["repository"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(repositories, ["example/one", "example/two"]);
    assert!(!marker.exists(), "a governed refusal must stop every push");
    assert_eq!(commit_message(&module), "feat: Distinct push addresses");
    assert!(
        git_try(
            &fixture.origin("shared/one"),
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/feat/EXM-30-attest"
            ]
        )
        .status
        .code()
            != Some(0),
        "nothing may be pushed to the local fetch remote either"
    );
}

#[test]
fn duplicate_github_push_addresses_for_one_repository_ask_once() {
    let fixture = Fixture::new(&["shared/one"]);
    let server = RealmServer::start(projects_for(&fixture));
    write_default_realm(&fixture, &server);
    let module = fixture.module("shared/one");
    feature(&module);
    github_origin(&fixture, &module, "example/one");
    git(
        &module,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            "git@github.com:example/one.git",
        ],
    );
    staged(&module, "duplicate push addresses\n");
    let addresses = git(&module, &["remote", "get-url", "--push", "--all", "origin"]);
    assert_eq!(addresses.lines().count(), 2, "{addresses}");
    assert!(
        addresses
            .lines()
            .any(|line| line == "https://github.com/example/one.git"),
        "{addresses}"
    );
    assert!(
        addresses
            .lines()
            .any(|line| line == "git@github.com:example/one.git"),
        "{addresses}"
    );
    let (output, marker) = commit_without_network_push(
        &fixture,
        &module,
        &[],
        &["-m", "feat: Duplicate push addresses", "--push"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Kontor attested 'feat/EXM-30-attest' (recorded att-1)"),
        "{text}"
    );
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-30-attest"),
        "{text}"
    );
    let requests = server.attest_requests();
    assert_eq!(requests.len(), 1, "{text}");
    assert_eq!(
        requests[0].body.as_ref().unwrap()["repository"],
        "example/one"
    );
    assert_eq!(fs::read_to_string(&marker).unwrap(), "push\n");
}
