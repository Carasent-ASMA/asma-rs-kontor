#![allow(unreachable_pub)]

//! Prompt safety: attachment origin/redirect bounds, login redaction and child
//! environment, terminal controls and no temporary files.

mod work_start_support;

#[allow(unreachable_pub)]
#[path = "git_commit_support/service.rs"]
mod message_service;

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use message_service::MessageService;
use serde_json::{Value, json};
use tempfile::TempDir;
use work_start_support::*;

struct SafetyFixture {
    _temp: TempDir,
    root: PathBuf,
    config: PathBuf,
    jira: JiraStandIn,
    service: MessageService,
    foreign: ForeignServer,
}

impl SafetyFixture {
    fn new(service_url: Option<&str>) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("project");
        let config = temp.path().join("config");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&config).unwrap();
        let jira = JiraStandIn::start();
        let service = MessageService::start();
        let foreign = ForeignServer::start();
        let url = service_url.unwrap_or(&service.url);
        let project = format!(
            "  key: EXM\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n  work_prompt:\n    service: '{url}'\n    user_env: SERVICE_USER\n    token_env: SERVICE_TOKEN\n    field: customfield_10001\n",
            jira.url
        );
        write_config(&config, &project);
        Self {
            _temp: temp,
            root,
            config,
            jira,
            service,
            foreign,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = clean_command();
        command
            .arg("prompt")
            .arg("--config-dir")
            .arg(&self.config)
            .args(args)
            .env("JIRA_EMAIL", JIRA_EMAIL)
            .env("JIRA_API_TOKEN", JIRA_TOKEN)
            .env("JIRA_TOKEN", "bearer-secret")
            .env("SERVICE_USER", SERVICE_USER)
            .env("SERVICE_TOKEN", SERVICE_TOKEN)
            .current_dir(&self.root);
        command.output().unwrap()
    }
}

fn issue_with_attachments(_fixture: &SafetyFixture, attachments: Value, summary: &str) -> Value {
    json!({
        "id": "1",
        "key": "EXM-1",
        "fields": {
            "summary": summary,
            "issuetype": {"name": "Task", "hierarchyLevel": 0},
            "status": {"name": "Open", "statusCategory": {"key": "new", "name": "To Do"}},
            "labels": [],
            "updated": "2026-01-01T00:00:00.000Z",
            "created": "2026-01-01T00:00:00.000Z",
            "attachment": attachments,
            "comment": {"comments": [{"body": {"type": "doc", "version": 1, "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "Comment \u{1b}[31mred\u{7}"}]}
            ]}}]}
        }
    })
}

#[test]
fn attachments_cap_three_files_skip_large_fetch_same_origin_and_ocr_in_memory() {
    let fixture = SafetyFixture::new(None);
    let png = text_png("START HERE");
    fixture.jira.add_attachment("pic1.png", &png, "image/png");
    fixture
        .jira
        .add_attachment("clip.mp4", b"not a real video", "video/mp4");
    fixture.jira.add_attachment("pic4.png", &png, "image/png");
    let base = fixture.jira.url.clone();
    let attachments = json!([
        {"filename": "pic1.png", "mimeType": "image/png", "content": format!("{base}/attachment/pic1.png"), "size": png.len()},
        {"filename": "clip.mp4", "mimeType": "video/mp4", "content": format!("{base}/attachment/clip.mp4"), "size": 18},
        {"filename": "huge.png", "mimeType": "image/png", "content": format!("{base}/attachment/huge.png"), "size": 6_000_000},
        {"filename": "pic4.png", "mimeType": "image/png", "content": format!("{base}/attachment/pic4.png"), "size": png.len()}
    ]);
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, attachments, "Attachments"));
    fixture.service.set_content("Prompt");
    let result = fixture.run(&["--from", "EXM-1"]);
    assert!(
        result.status.success(),
        "{result:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let requests = fixture.service.requests();
    assert_eq!(requests.len(), 1);
    let prompt = requests[0].json_body()["prompt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        prompt.contains("clip.mp4: video was not analyzed"),
        "{prompt}"
    );
    assert!(!prompt.contains("ffmpeg"), "{prompt}");
    assert!(
        prompt.contains("huge.png: skipped analysis because the file is 6.0 MB"),
        "{prompt}"
    );
    assert!(
        prompt.contains("1 additional media attachment were not analyzed."),
        "{prompt}"
    );
    if prompt.contains("pic1.png: OCR extracted:") {
        assert!(prompt.contains("START HERE"), "{prompt}");
    } else {
        // A locked or inactive macOS user session makes the Vision framework
        // refuse the request; the attachment path must still report that OCR
        // ran and failed instead of claiming OCR is unavailable or empty.
        assert!(prompt.contains("pic1.png: OCR failed ("), "{prompt}");
        assert!(
            !prompt.contains("OCR is unavailable on this machine"),
            "{prompt}"
        );
    }
    let attachment_requests = fixture.jira.attachment_requests();
    let paths: Vec<String> = attachment_requests
        .iter()
        .map(|request| request.path.clone())
        .collect();
    assert_eq!(paths, ["/attachment/pic1.png"]);
    assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&fixture.config).unwrap().count(), 1);
}

#[test]
fn attachments_refuse_cross_origin_urls_and_redirects_without_leaking_login() {
    let fixture = SafetyFixture::new(None);
    let foreign = format!("{}/steal", fixture.foreign.url);
    let attachments = json!([
        {"filename": "foreign.png", "mimeType": "image/png", "content": foreign, "size": 10}
    ]);
    fixture.jira.add_issue(issue_with_attachments(
        &fixture,
        attachments,
        "Cross origin",
    ));
    fixture.service.set_content("Prompt");
    let result = fixture.run(&["--from", "EXM-1"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fixture.foreign.hits(), 0);
    assert!(fixture.jira.attachment_requests().is_empty());
    let prompt = fixture.service.requests()[0].json_body()["prompt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(prompt.contains("foreign.png: unable to download media for analysis"));
    assert!(!prompt.contains(JIRA_TOKEN));
    assert!(!prompt.contains(JIRA_EMAIL));

    fixture.service.clear_requests();
    fixture.jira.clear_requests();
    fixture
        .jira
        .add_redirect_attachment("redir", &format!("{}/redirected", fixture.foreign.url));
    let attachments = json!([
        {"filename": "redir.png", "mimeType": "image/png", "content": format!("{}/attachment/redir", fixture.jira.url), "size": 10}
    ]);
    fixture
        .jira
        .set_issue_field("EXM-1", "attachment", attachments);
    let result = fixture.run(&["--from", "EXM-1"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fixture.foreign.hits(), 0);
    assert_eq!(fixture.jira.attachment_requests().len(), 1);
    let prompt = fixture.service.requests()[0].json_body()["prompt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(prompt.contains("redir.png: unable to download media for analysis"));

    fixture
        .jira
        .set_issue_redirect(&format!("{}/issue", fixture.foreign.url));
    fixture.service.clear_requests();
    let result = fixture.run(&["--from", "EXM-1"]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(fixture.foreign.hits(), 0);
    assert!(fixture.service.requests().is_empty());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    for secret in [JIRA_EMAIL, JIRA_TOKEN, "bearer-secret"] {
        assert!(!combined.contains(secret), "login leaked: {combined}");
    }
}

#[test]
fn login_names_stay_readable_while_tokens_and_auth_forms_are_redacted() {
    let fixture = SafetyFixture::new(None);
    let summary = format!(
        "Ask service-person and service-person@example.invalid; keep service-personal. \
         Tokens {SERVICE_TOKEN} {JIRA_TOKEN} bearer-secret. \
         Joined service-person:{SERVICE_TOKEN}. \
         Encoded c2VydmljZS1wZXJzb246c2VydmljZS10b2tlbg== \
         and c2VydmljZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlcnZpY2UtdG9rZW4= \
         and amlyYS1wZXJzb246c2VjcmV0LXRva2Vu \
         and amlyYS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlY3JldC10b2tlbg==."
    );
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, json!([]), &summary));
    fixture.service.set_content("Done");
    let result = fixture.run(&["--from", "EXM-1"]);
    assert!(
        result.status.success(),
        "{result:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let requests = fixture.service.requests();
    assert_eq!(requests.len(), 1);
    let prompt = requests[0].json_body()["prompt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(prompt.contains("Ask service-person and"), "{prompt}");
    assert!(
        prompt.contains("service-person@example.invalid"),
        "{prompt}"
    );
    assert!(prompt.contains("keep service-personal"), "{prompt}");
    for secret in [
        SERVICE_TOKEN,
        "secret-token",
        "bearer-secret",
        "service-person:service-token",
        "c2VydmljZS1wZXJzb246c2VydmljZS10b2tlbg==",
        "c2VydmljZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlcnZpY2UtdG9rZW4=",
        "amlyYS1wZXJzb246c2VjcmV0LXRva2Vu",
        "amlyYS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlY3JldC10b2tlbg==",
    ] {
        assert!(!prompt.contains(secret), "leaked {secret}: {prompt}");
    }
    assert!(prompt.contains("[redacted]"), "{prompt}");
}

#[test]
fn prompt_completion_redacts_service_login_forms_in_help() {
    let fixture = SafetyFixture::new(None);
    let joined = format!("service-person:{SERVICE_TOKEN}");
    let encoded = "c2VydmljZS1wZXJzb246c2VydmljZS10b2tlbg==";
    let summary = format!("Topic {SERVICE_USER} {SERVICE_TOKEN} {joined} {encoded}");
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, json!([]), &summary));
    let config = fixture.config.to_string_lossy().into_owned();
    for shell in ["zsh", "fish"] {
        let words = ["kontor", "prompt", "--config-dir", &config, "--from", "T"];
        let mut command = clean_command();
        command
            .current_dir(&fixture.root)
            .env("KONTOR_COMPLETE", shell)
            .env("JIRA_EMAIL", JIRA_EMAIL)
            .env("JIRA_API_TOKEN", JIRA_TOKEN)
            .env("JIRA_TOKEN", "bearer-secret")
            .env("SERVICE_USER", SERVICE_USER)
            .env("SERVICE_TOKEN", SERVICE_TOKEN);
        if shell == "zsh" {
            command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
            command.env("_CLAP_IFS", "\n");
        }
        command.arg("--").args(words);
        let result = command.output().unwrap();
        assert!(result.status.success(), "{shell}: {result:?}");
        assert!(result.stderr.is_empty(), "{shell}: {result:?}");
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(stdout.contains("EXM-1"), "{shell}: {stdout}");
        assert!(stdout.contains("[redacted]"), "{shell}: {stdout}");
        assert!(
            stdout.contains(SERVICE_USER),
            "{shell}: user e-mail must stay readable: {stdout}"
        );
        for secret in [
            SERVICE_TOKEN,
            joined.as_str(),
            encoded,
            "service-person:service-token",
            "c2VydmljZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlcnZpY2UtdG9rZW4=",
        ] {
            assert!(
                !stdout.contains(secret),
                "{shell}: leaked {secret}: {stdout}"
            );
        }
    }
}

#[test]
fn service_failure_redacts_login_and_screen_output_strips_terminal_controls() {
    let fixture = SafetyFixture::new(None);
    fixture.jira.add_issue(issue_with_attachments(
        &fixture,
        json!([]),
        &format!("Bad \u{1b}[31mred\u{7} summary {JIRA_TOKEN} {SERVICE_TOKEN}"),
    ));
    let joined = format!("service-person:{SERVICE_TOKEN}");
    let encoded = "c2VydmljZS1wZXJzb246c2VydmljZS10b2tlbg==";
    fixture.service.set_raw(
        500,
        &json!({
            "message": format!(
                "leak {SERVICE_USER} {JIRA_EMAIL} {SERVICE_TOKEN} {joined} {encoded}"
            )
        })
        .to_string(),
    );
    let result = fixture.run(&["--from", "EXM-1", "--print-prompt"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!stderr.contains('\u{1b}'), "{stderr:?}");
    assert!(!stderr.contains('\u{7}'), "{stderr:?}");
    assert!(stderr.contains("[redacted]"), "{stderr}");
    assert!(stderr.contains(SERVICE_USER), "{stderr}");
    assert!(stderr.contains(JIRA_EMAIL), "{stderr}");
    for secret in [
        SERVICE_TOKEN,
        joined.as_str(),
        encoded,
        JIRA_TOKEN,
        "bearer-secret",
    ] {
        assert!(!stderr.contains(secret), "leak {secret}: {stderr}");
    }
    assert!(stderr.contains("Prompt generation failed"));
    assert!(stderr.contains("AI backend prompt preview"));
    assert!(stderr.contains("Bad red summary"));
}

#[test]
fn service_redirect_is_refused_without_contacting_target_or_leaking_login() {
    let fixture = SafetyFixture::new(None);
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, json!([]), "Redirect"));
    fixture.service.set_redirect();
    let result = fixture.run(&["--from", "EXM-1", "--print-prompt"]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(fixture.service.redirect_hits(), 0);
    assert!(result.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("redirect"), "{stderr}");
    for secret in [
        SERVICE_TOKEN,
        SERVICE_USER,
        JIRA_TOKEN,
        "bearer-secret",
        JIRA_EMAIL,
    ] {
        assert!(!stderr.contains(secret), "leak {secret}: {stderr}");
    }
}

#[test]
fn generated_text_controls_are_stripped_before_stdout_and_field() {
    let fixture = SafetyFixture::new(None);
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, json!([]), "Controls"));
    fixture
        .service
        .set_content("Clean \u{1b}[32mgreen\u{7} text\n\u{1b}]0;title\u{7}done");
    let result = fixture.run(&["--from", "EXM-1"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        "Clean green text\ndone\n"
    );
}

#[test]
fn service_url_rules_are_config_driven_and_missing_token_fails() {
    let fixture = SafetyFixture::new(Some("http://service.example.invalid/generate"));
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, json!([]), "Url"));
    let result = fixture.run(&["--from", "EXM-1"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("project.work_prompt.service"));
    assert!(
        stderr.contains("https except on localhost or 127.0.0.1"),
        "{stderr}"
    );

    let fixture = SafetyFixture::new(Some("https://user:pass@service.example.invalid/generate"));
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, json!([]), "Url"));
    let result = fixture.run(&["--from", "EXM-1"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("must not contain credentials"));

    let fixture = SafetyFixture::new(None);
    let project = format!(
        "  key: EXM\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n  work_prompt:\n    service: '{}'\n",
        fixture.jira.url, fixture.service.url
    );
    write_config(&fixture.config, &project);
    fixture
        .jira
        .add_issue(issue_with_attachments(&fixture, json!([]), "Token"));
    let result = fixture.run(&["--from", "EXM-1"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("project.work_prompt.token_env is not configured")
    );
}
