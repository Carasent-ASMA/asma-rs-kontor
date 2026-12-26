//! Confluence settings, address rules, credentials, spaces and failures.

#[path = "confluence_support/mod.rs"]
mod support;

use std::fs;
use std::time::Instant;
use support::*;

fn write(path: &std::path::Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

#[test]
fn confluence_base_url_environment_wins_over_tooling_configuration() {
    let server = Server::start();
    let (_temp, config) = fixture_with_url("https://wrong.invalid/wiki", "SPACE");
    let output = run_env(
        &config,
        &["spaces"],
        &[("CONFLUENCE_BASE_URL", &server.url)],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(stdout(&output).contains("SPACE"), "{}", stdout(&output));
    assert!(
        server
            .requests()
            .iter()
            .any(|request| request.path == "/api/v2/spaces")
    );
}

#[test]
fn confluence_address_is_https_only_except_loopback() {
    let server = Server::start();
    let (_temp, config) = fixture_with_url(&server.url, "SPACE");
    let output = run_env(
        &config,
        &["spaces"],
        &[("CONFLUENCE_BASE_URL", "http://example.invalid/wiki")],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("CONFLUENCE_BASE_URL"), "{err}");
    assert!(err.contains("HTTPS"), "{err}");
    assert!(server.requests().is_empty());
    let output = run_env(
        &config,
        &["spaces"],
        &[("CONFLUENCE_BASE_URL", "http://localhost:1/wiki")],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(!err.contains("must use HTTPS"), "{err}");
}

#[test]
fn confluence_address_refuses_a_login_in_the_address() {
    let server = Server::start();
    let (_temp, config) = fixture_with_url(&server.url, "SPACE");
    let output = run_env(
        &config,
        &["spaces"],
        &[(
            "CONFLUENCE_BASE_URL",
            "https://user:secret@example.invalid/wiki",
        )],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("CONFLUENCE_BASE_URL"), "{err}");
    assert!(
        err.contains("login") || err.contains("credentials"),
        "{err}"
    );
    assert!(!err.contains("secret"), "{err}");
    assert!(server.requests().is_empty());
}

#[test]
fn a_bad_environment_address_is_one_line_naming_it_before_any_request() {
    let server = Server::start();
    let (_temp, config) = fixture_with_url(&server.url, "SPACE");
    let output = run_env(
        &config,
        &["spaces"],
        &[("CONFLUENCE_BASE_URL", "not-an-address")],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    let lines: Vec<&str> = err.lines().filter(|line| !line.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1, "one clear line expected: {err}");
    assert!(lines[0].contains("CONFLUENCE_BASE_URL"), "{err}");
    assert!(stdout(&output).is_empty());
    assert!(server.requests().is_empty());
}

#[test]
fn login_falls_back_to_jira_credentials_and_missing_credentials_refuse() {
    let server = Server::start();
    let (_temp, config) = fixture(&server);
    let output = run_env(
        &config,
        &["spaces"],
        &[
            ("CONFLUENCE_API_EMAIL", ""),
            ("CONFLUENCE_API_TOKEN", ""),
            ("JIRA_EMAIL", "jira-person@example.invalid"),
            ("JIRA_API_TOKEN", "jira-fallback-token"),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let output = run_env(
        &config,
        &["spaces"],
        &[
            ("CONFLUENCE_API_EMAIL", ""),
            ("CONFLUENCE_API_TOKEN", ""),
            ("JIRA_EMAIL", ""),
            ("JIRA_API_TOKEN", ""),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("credentials not configured"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn spaces_lists_and_error_text_hides_login_and_oversized_answers_refuse() {
    let server = Server::start();
    let (_temp, config) = fixture(&server);
    let output = run(&config, &["spaces"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("SPACE"), "{text}");
    assert!(text.contains("Example Space"), "{text}");
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.has_auth && request.path == "/api/v2/spaces")
    );

    server.push_failure(
        "GET",
        "/api/v2/spaces",
        Failure::Status(401, format!("bad login {} with token {}", EMAIL, TOKEN)),
    );
    let output = run(&config, &["spaces"]);
    assert_eq!(output.status.code(), Some(1));
    let combined = format!("{}{}", stdout(&output), stderr(&output));
    assert!(!combined.contains(EMAIL), "{combined}");
    assert!(!combined.contains(TOKEN), "{combined}");
    assert!(combined.contains("[redacted]"), "{combined}");

    server.push_failure("GET", "/api/v2/spaces", Failure::Huge(3 * 1024 * 1024));
    let start = Instant::now();
    let output = run(&config, &["spaces"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    assert!(stderr(&output).contains("oversized"), "{}", stderr(&output));
}

#[test]
fn bad_server_answers_and_unreachable_host_fail_without_retrying_writes() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.push_failure(
        "POST",
        "/api/v2/pages",
        Failure::Status(400, "bad request from server".to_owned()),
    );
    let file = temp.path().join("bad.md");
    write(&file, "# Bad Answer\n\nbody\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("bad request from server"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );

    let mut dead = Server::start();
    let (_temp2, dead_config) = fixture(&dead);
    dead.stop();
    let output = run(&dead_config, &["spaces"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("Confluence"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn commands_accept_the_asma_handover_argument_shape() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page_versioned("SPACE", "Handover Page", None, "<p>handover</p>", 1);
    let source = temp.path().join("handover.md");
    write(&source, "# Handover Page\n\nhandover updated\n");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kontor"));
    clean_env(&mut command);
    command
        .env("HOME", temp.path())
        .env("CONFLUENCE_API_EMAIL", EMAIL)
        .env("CONFLUENCE_API_TOKEN", TOKEN)
        .arg("confluence")
        .arg("publish")
        .arg("--config-dir")
        .arg(&config)
        .arg("--to=SPACE/")
        .arg("--")
        .arg(&source);
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert_eq!(
        server
            .page_by_title("SPACE", "Handover Page")
            .unwrap()
            .version,
        2
    );

    let out = temp.path().join("handover-out");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kontor"));
    clean_env(&mut command);
    command
        .env("HOME", temp.path())
        .env("CONFLUENCE_API_EMAIL", EMAIL)
        .env("CONFLUENCE_API_TOKEN", TOKEN)
        .arg("confluence")
        .arg("pull")
        .arg("--config-dir")
        .arg(&config)
        .arg("--to")
        .arg(&out)
        .arg("--")
        .arg("SPACE/Handover Page");
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let text = fs::read_to_string(out.join("handover-page.md")).unwrap();
    assert!(text.contains("handover"));
    assert_eq!(server.page(&id).unwrap().version, 2);
}
