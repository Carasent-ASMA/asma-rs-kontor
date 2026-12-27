#![allow(unreachable_pub)]

//! Work-start prompt command: config, rendering, single-pass placeholders,
//! copy ordering, write-field guard/read-back and template containment.

mod work_start_support;

#[allow(unreachable_pub)]
#[path = "git_commit_support/service.rs"]
mod message_service;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use message_service::MessageService;
use serde_json::{Value, json};
use tempfile::TempDir;
use work_start_support::*;

struct PromptFixture {
    _temp: TempDir,
    root: PathBuf,
    config: PathBuf,
    jira: JiraStandIn,
    service: MessageService,
}

impl PromptFixture {
    fn new(work_extra: &str, project_extra: &str) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("project");
        let config = temp.path().join("config");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&config).unwrap();
        let jira = JiraStandIn::start();
        let service = MessageService::start();
        let project = format!(
            "  key: EXM\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n  work_prompt:\n    service: '{}'\n    user_env: SERVICE_USER\n    token_env: SERVICE_TOKEN\n    field: customfield_10001\n    design_note: 'Use the design system.'\n    leave_out: [customfield_20002]\n{work_extra}{project_extra}",
            jira.url, service.url
        );
        write_config(&config, &project);
        Self {
            _temp: temp,
            root,
            config,
            jira,
            service,
        }
    }

    fn set_project(&self, project: &str) {
        write_config(&self.config, project);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = clean_command();
        command
            .arg("prompt")
            .arg("--config-dir")
            .arg(&self.config)
            .args(args)
            .env("JIRA_EMAIL", JIRA_EMAIL)
            .env("JIRA_API_TOKEN", JIRA_TOKEN)
            .env("SERVICE_USER", SERVICE_USER)
            .env("SERVICE_TOKEN", SERVICE_TOKEN)
            .current_dir(&self.root);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
}

fn issue(key: &str, summary: &str, extra: Value) -> Value {
    let id: String = key
        .rsplit('-')
        .next()
        .unwrap_or("1")
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let mut fields = json!({
        "summary": summary,
        "issuetype": {"name": "Task", "hierarchyLevel": 0},
        "status": {"name": "Open", "statusCategory": {"key": "new", "name": "To Do"}},
        "labels": [],
        "updated": "2026-01-01T00:00:00.000Z",
        "created": "2026-01-01T00:00:00.000Z"
    });
    if let Some(extra) = extra.as_object() {
        for (name, value) in extra {
            fields
                .as_object_mut()
                .unwrap()
                .insert(name.clone(), value.clone());
        }
    }
    json!({"id": if id.is_empty() { "1" } else { id.as_str() }, "key": key, "fields": fields})
}

fn adf_paragraph(text: &str) -> Value {
    json!({"type": "doc", "version": 1, "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": text}]}
    ]})
}

fn basic_issue(_fixture: &PromptFixture) -> Value {
    issue(
        "EXM-1",
        "Summary with {{ISSUE_KEY}}",
        json!({
            "description": adf_paragraph("Body text"),
            "comment": {"comments": [
                {"body": adf_paragraph("First comment {{ISSUE_KEY}}")}
            ]},
            "customfield_20002": "leave this out",
            "customfield_30003": "keep this",
            "customfield_design": [{
                "ari": "ari:cloud:graph::design/abc",
                "displayName": "Checkout",
                "url": "https://www.figma.com/file/xyz?node-id=12-34"
            }]
        }),
    )
}

fn capture_prompt(fixture: &PromptFixture, args: &[&str]) -> (Output, String) {
    let result = fixture.run(args);
    let requests = fixture.service.requests();
    assert_eq!(requests.len(), 1, "service requests: {requests:?}");
    let body = requests[0].json_body();
    let prompt = body["prompt"].as_str().unwrap().to_owned();
    (result, prompt)
}

#[test]
fn renders_sections_compact_json_and_single_pass_placeholders() {
    let fixture = PromptFixture::new("", "");
    fixture.jira.add_issue(basic_issue(&fixture));
    fixture.service.set_content(
        "```\nHere is the kickoff prompt:  \nKeep {{ISSUE_KEY}} literal.\n\nSecond paragraph.\n```",
    );
    let before = fs::read_dir(&fixture.config).unwrap().count();
    let (result, prompt) = capture_prompt(
        &fixture,
        &[
            "--from",
            "EXM-1",
            "--append",
            "be brief",
            "--append",
            "-x",
            "--print-prompt",
        ],
    );
    assert!(
        result.status.success(),
        "{result:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(stdout, "Keep {{ISSUE_KEY}} literal.\n\nSecond paragraph.\n");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("Resolved --from 'EXM-1' -> EXM-1"));
    assert!(stderr.contains("AI backend prompt preview"));
    assert!(stderr.contains("Ignored keys:"));
    assert!(!stdout.contains("AI backend prompt preview"));
    assert!(!stdout.contains("Ignored keys:"));
    assert!(prompt.contains("Issue key: EXM-1"));
    assert!(prompt.contains(&format!("Issue URL: {}/browse/EXM-1", fixture.jira.url)));
    assert!(prompt.contains("Issue type: Task"));
    assert!(prompt.contains("Issue summary: Summary with {{ISSUE_KEY}}"));
    assert!(!prompt.contains("Issue summary: Summary with EXM-1"));
    assert!(prompt.contains("Comments:\n- First comment {{ISSUE_KEY}}"));
    assert!(prompt.contains("Use the design system.\nLinked Jira designs:"));
    assert!(prompt.contains(
        "- Checkout | https://www.figma.com/file/xyz?node-id=12-34 | node-id: 12-34 | field: fields.customfield_design"
    ));
    assert!(!prompt.contains("asma-mcp-figma"));
    assert!(prompt.contains("Additional user context:\n- be brief\n- -x"));
    assert!(prompt.contains("\"customfield_30003\":\"keep this\""));
    assert!(!prompt.contains("customfield_20002"));
    assert!(!prompt.contains("TOON"));
    assert_eq!(fs::read_dir(&fixture.config).unwrap().count(), before);
    let jira_requests = fixture.jira.requests();
    assert!(
        jira_requests
            .iter()
            .all(|r| r.path != "/rest/api/3/search/jql"),
        "{jira_requests:?}"
    );
    let issue_reads: Vec<_> = jira_requests
        .iter()
        .filter(|r| r.path == "/rest/api/3/issue/EXM-1" && r.method == "GET")
        .collect();
    assert_eq!(issue_reads.len(), 1, "{issue_reads:?}");
    assert!(issue_reads[0].query.is_empty());
}

#[test]
fn configured_template_aliases_and_containment_are_enforced() {
    let fixture = PromptFixture::new("", "");
    fixture.jira.add_issue(basic_issue(&fixture));
    fixture.service.set_content("Generated");
    fs::create_dir_all(fixture.config.join("prompts")).unwrap();
    fs::write(
        fixture.config.join("prompts/work.md"),
        "KEY={{ISSUE_KEY}}|TOON={{ISSUE_TOON}}|JSON={{ISSUE_JSON}}|{{UNKNOWN}}",
    )
    .unwrap();
    let project = format!(
        "  key: EXM\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n  work_prompt:\n    service: '{}'\n    user_env: SERVICE_USER\n    token_env: SERVICE_TOKEN\n    prompt_file: prompts/work.md\n",
        fixture.jira.url, fixture.service.url
    );
    fixture.set_project(&project);
    let (result, prompt) = capture_prompt(&fixture, &["--from", "EXM-1"]);
    assert!(result.status.success(), "{result:?}");
    assert!(prompt.starts_with("KEY=EXM-1|TOON="));
    assert!(prompt.contains("|JSON="));
    assert!(prompt.contains("|{{UNKNOWN}}"));
    let prefix_len = "KEY=EXM-1|TOON=".len();
    let rest = &prompt[prefix_len..];
    let (first, tail) = rest.split_once("|JSON=").unwrap();
    let second = tail.split_once("|{{UNKNOWN}}").unwrap().0;
    assert_eq!(first, second, "payload aliases resolve to the same JSON");

    let outside = fixture.root.join("outside.md");
    fs::write(&outside, "OUT={{ISSUE_KEY}}").unwrap();
    let bad = project.replace("prompt_file: prompts/work.md", "prompt_file: ../outside.md");
    fixture.set_project(&bad);
    fixture.jira.clear_requests();
    fixture.service.clear_requests();
    let result = fixture.run(&["--from", "EXM-1"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(fixture.service.requests().is_empty());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&outside, fixture.config.join("prompts/escape.md")).unwrap();
        let bad = project.replace(
            "prompt_file: prompts/work.md",
            "prompt_file: prompts/escape.md",
        );
        fixture.set_project(&bad);
        let result = fixture.run(&["--from", "EXM-1"]);
        assert_eq!(result.status.code(), Some(1));
        assert!(fixture.service.requests().is_empty());
    }
}

#[test]
fn copy_failure_keeps_printed_text_and_copy_success_without_stdout() {
    let fixture = PromptFixture::new("", "");
    fixture.jira.add_issue(basic_issue(&fixture));
    fixture.service.set_content("Generated prompt");
    let bin = fixture.root.join("bin");
    let copied = fixture.root.join("copied.txt");
    let env_log = fixture.root.join("copy-env.txt");
    make_executable(
        &bin.join("pbcopy"),
        &format!(
            "#!/bin/sh\ncat > '{}'\nenv > '{}'\nprintf 'copy failed' >&2\nexit 1\n",
            copied.display(),
            env_log.display()
        ),
    );
    let joined = format!("service-person:{SERVICE_TOKEN}");
    let full_joined = format!("{SERVICE_USER}:{SERVICE_TOKEN}");
    let encoded = "c2VydmljZS1wZXJzb246c2VydmljZS10b2tlbg==";
    let full_encoded = "c2VydmljZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlcnZpY2UtdG9rZW4=";
    let mut command = fixture.command(&["--from", "EXM-1", "--copy", "--stdout"]);
    command
        .env("PATH", path_with(&bin))
        .env("MYCOPY", format!("prefix-{SERVICE_TOKEN}-suffix"))
        .env("JOINED_COPY", format!("prefix-{joined}-suffix"))
        .env("FULL_JOINED_COPY", format!("prefix-{full_joined}-suffix"))
        .env("ENCODED_COPY", format!("prefix-{encoded}-suffix"))
        .env("FULL_ENCODED_COPY", format!("prefix-{full_encoded}-suffix"))
        .env("JIRACOPY", format!("prefix-{JIRA_TOKEN}-suffix"));
    let result = command.output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        "Generated prompt\n"
    );
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("clipboard command failed"),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(&copied).unwrap(), "Generated prompt");
    let env_text = fs::read_to_string(&env_log).unwrap();
    for forbidden in [
        SERVICE_TOKEN,
        JIRA_TOKEN,
        joined.as_str(),
        full_joined.as_str(),
        encoded,
        full_encoded,
    ] {
        assert!(
            !env_text.contains(forbidden),
            "child env leaked {forbidden}: {env_text}"
        );
    }
    for name in [
        "MYCOPY",
        "JOINED_COPY",
        "FULL_JOINED_COPY",
        "ENCODED_COPY",
        "FULL_ENCODED_COPY",
        "JIRACOPY",
    ] {
        assert!(
            !env_text
                .lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name} reached child: {env_text}"
        );
    }

    make_executable(&bin.join("pbcopy"), "#!/bin/sh\ncat > /dev/null\n");
    let mut command = fixture.command(&["--from", "EXM-1", "--copy"]);
    command.env("PATH", path_with(&bin));
    let result = command.output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty());
}

#[test]
fn copy_scrubs_confluence_and_ai_logins_from_child_environment() {
    let fixture = PromptFixture::new("", "");
    fixture.set_project(&format!(
        "  key: EXM\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n  work_prompt:\n    service: '{}'\n    user_env: ASMA_SYSTEM_USER\n    token_env: ASMA_AI_API_TOKEN\n    field: customfield_10001\n",
        fixture.jira.url, fixture.service.url
    ));
    fixture.jira.add_issue(basic_issue(&fixture));
    fixture.service.set_content("Generated prompt");
    let bin = fixture.root.join("bin");
    let copied = fixture.root.join("copied.txt");
    let env_log = fixture.root.join("copy-env.txt");
    make_executable(
        &bin.join("pbcopy"),
        &format!(
            "#!/bin/sh\ncat > '{}'\nenv > '{}'\n",
            copied.display(),
            env_log.display()
        ),
    );
    let ai_user = "ai-person@example.invalid";
    let ai_token = "ai-secret-token";
    let conf_joined = format!("confluence-person:{CONFLUENCE_TOKEN}");
    let conf_full_joined = format!("{CONFLUENCE_EMAIL}:{CONFLUENCE_TOKEN}");
    let conf_encoded = "Y29uZmx1ZW5jZS1wZXJzb246Y29uZmx1ZW5jZS1zZWNyZXQtdG9rZW4=";
    let conf_full_encoded =
        "Y29uZmx1ZW5jZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOmNvbmZsdWVuY2Utc2VjcmV0LXRva2Vu";
    let ai_joined = format!("ai-person:{ai_token}");
    let ai_full_joined = format!("{ai_user}:{ai_token}");
    let ai_encoded = "YWktcGVyc29uOmFpLXNlY3JldC10b2tlbg==";
    let ai_full_encoded = "YWktcGVyc29uQGV4YW1wbGUuaW52YWxpZDphaS1zZWNyZXQtdG9rZW4=";
    let jira_joined = format!("jira-person:{JIRA_TOKEN}");
    let jira_full_joined = format!("{JIRA_EMAIL}:{JIRA_TOKEN}");
    let jira_encoded = "amlyYS1wZXJzb246c2VjcmV0LXRva2Vu";
    let jira_full_encoded = "amlyYS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlY3JldC10b2tlbg==";
    let mut command = fixture.command(&["--from", "EXM-1", "--copy"]);
    command
        .env("PATH", path_with(&bin))
        .env("ASMA_SYSTEM_USER", ai_user)
        .env("ASMA_AI_API_TOKEN", ai_token)
        .env("JIRA_TOKEN", "bearer-secret")
        .env("CONFLUENCE_API_EMAIL", CONFLUENCE_EMAIL)
        .env("CONFLUENCE_API_TOKEN", CONFLUENCE_TOKEN)
        .env("C_CONF_EXACT", CONFLUENCE_TOKEN)
        .env("C_CONF_MID", format!("pre{CONFLUENCE_TOKEN}post"))
        .env("C_CONF_PREFIX", format!("{CONFLUENCE_TOKEN}suffix"))
        .env("C_CONF_SUFFIX", format!("prefix{CONFLUENCE_TOKEN}"))
        .env("C_CONF_JOINED", format!("prefix-{conf_joined}-suffix"))
        .env(
            "C_CONF_FULL_JOINED",
            format!("prefix-{conf_full_joined}-suffix"),
        )
        .env("C_CONF_ENCODED", format!("prefix-{conf_encoded}-suffix"))
        .env(
            "C_CONF_FULL_ENCODED",
            format!("prefix-{conf_full_encoded}-suffix"),
        )
        .env(
            "C_CONF_BEARER",
            format!("prefix-Bearer {conf_encoded}-suffix"),
        )
        .env(
            "C_CONF_FULL_BEARER",
            format!("prefix-Bearer {conf_full_encoded}-suffix"),
        )
        .env(
            "C_CONF_BASIC",
            format!("prefix-Basic {conf_encoded}-suffix"),
        )
        .env(
            "C_CONF_FULL_BASIC",
            format!("prefix-Basic {conf_full_encoded}-suffix"),
        )
        .env("AI_MID", format!("pre{ai_token}post"))
        .env("AI_PREFIX", format!("{ai_token}suffix"))
        .env("AI_SUFFIX", format!("prefix{ai_token}"))
        .env("AI_JOINED", format!("prefix-{ai_joined}-suffix"))
        .env("AI_FULL_JOINED", format!("prefix-{ai_full_joined}-suffix"))
        .env("AI_ENCODED", format!("prefix-{ai_encoded}-suffix"))
        .env(
            "AI_FULL_ENCODED",
            format!("prefix-{ai_full_encoded}-suffix"),
        )
        .env("AI_BEARER", format!("prefix-Bearer {ai_encoded}-suffix"))
        .env("AI_BASIC", format!("prefix-Basic {ai_full_encoded}-suffix"))
        .env("JIRA_API_COPY", format!("pre{JIRA_TOKEN}post"))
        .env("JIRA_TOKEN_COPY", "prefix-bearer-secret-suffix")
        .env("JIRA_JOINED", format!("prefix-{jira_joined}-suffix"))
        .env(
            "JIRA_FULL_JOINED",
            format!("prefix-{jira_full_joined}-suffix"),
        )
        .env("JIRA_ENCODED", format!("prefix-{jira_encoded}-suffix"))
        .env(
            "JIRA_FULL_ENCODED",
            format!("prefix-{jira_full_encoded}-suffix"),
        )
        .env(
            "JIRA_BEARER",
            format!("prefix-Bearer {jira_encoded}-suffix"),
        )
        .env(
            "JIRA_BASIC",
            format!("prefix-Basic {jira_full_encoded}-suffix"),
        );
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{result:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read_to_string(&copied).unwrap(), "Generated prompt");
    let env_text = fs::read_to_string(&env_log).unwrap();
    for forbidden in [
        CONFLUENCE_TOKEN,
        CONFLUENCE_EMAIL,
        conf_joined.as_str(),
        conf_full_joined.as_str(),
        conf_encoded,
        conf_full_encoded,
        "Bearer Y29uZmx1ZW5jZS1wZXJzb246Y29uZmx1ZW5jZS1zZWNyZXQtdG9rZW4=",
        "Basic Y29uZmx1ZW5jZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOmNvbmZsdWVuY2Utc2VjcmV0LXRva2Vu",
        ai_user,
        ai_token,
        ai_joined.as_str(),
        ai_full_joined.as_str(),
        ai_encoded,
        ai_full_encoded,
        "Bearer YWktcGVyc29uOmFpLXNlY3JldC10b2tlbg==",
        "Basic YWktcGVyc29uQGV4YW1wbGUuaW52YWxpZDphaS1zZWNyZXQtdG9rZW4=",
        JIRA_EMAIL,
        JIRA_TOKEN,
        "bearer-secret",
        jira_joined.as_str(),
        jira_full_joined.as_str(),
        jira_encoded,
        jira_full_encoded,
        "Bearer amlyYS1wZXJzb246c2VjcmV0LXRva2Vu",
        "Basic amlyYS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlY3JldC10b2tlbg==",
    ] {
        assert!(
            !env_text.contains(forbidden),
            "child env leaked {forbidden}: {env_text}"
        );
    }
    for name in [
        "CONFLUENCE_API_EMAIL",
        "CONFLUENCE_API_TOKEN",
        "ASMA_SYSTEM_USER",
        "ASMA_AI_API_TOKEN",
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        "JIRA_TOKEN",
        "C_CONF_EXACT",
        "C_CONF_MID",
        "C_CONF_PREFIX",
        "C_CONF_SUFFIX",
        "C_CONF_JOINED",
        "C_CONF_FULL_JOINED",
        "C_CONF_ENCODED",
        "C_CONF_FULL_ENCODED",
        "C_CONF_BEARER",
        "C_CONF_FULL_BEARER",
        "C_CONF_BASIC",
        "C_CONF_FULL_BASIC",
        "AI_MID",
        "AI_PREFIX",
        "AI_SUFFIX",
        "AI_JOINED",
        "AI_FULL_JOINED",
        "AI_ENCODED",
        "AI_FULL_ENCODED",
        "AI_BEARER",
        "AI_BASIC",
        "JIRA_API_COPY",
        "JIRA_TOKEN_COPY",
        "JIRA_JOINED",
        "JIRA_FULL_JOINED",
        "JIRA_ENCODED",
        "JIRA_FULL_ENCODED",
        "JIRA_BEARER",
        "JIRA_BASIC",
    ] {
        assert!(
            !env_text
                .lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name} reached child: {env_text}"
        );
    }

    let missing = format!("no{CONFLUENCE_EMAIL}such");
    let mut message_command = fixture.command(&["--from", &missing]);
    message_command
        .env("CONFLUENCE_API_EMAIL", CONFLUENCE_EMAIL)
        .env("CONFLUENCE_API_TOKEN", CONFLUENCE_TOKEN);
    let message = message_command.output().unwrap();
    assert_eq!(message.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&message.stderr);
    assert!(
        stderr.contains(&missing),
        "Confluence e-mail must stay readable: {stderr}"
    );
    assert!(!stderr.contains(CONFLUENCE_TOKEN), "{stderr}");
}

#[test]
fn copy_returns_without_waiting_for_background_clipboard_holder() {
    let fixture = PromptFixture::new("", "");
    fixture.jira.add_issue(basic_issue(&fixture));
    fixture.service.set_content("Generated prompt");
    let bin = fixture.root.join("bin");
    let copied = fixture.root.join("copied.txt");
    let background_pid = fixture.root.join("background.pid");
    make_executable(
        &bin.join("pbcopy"),
        &format!(
            "#!/bin/sh\ncat > '{}'\nsleep 120 &\nprintf '%s\\n' \"$!\" > '{}'\nexit 0\n",
            copied.display(),
            background_pid.display()
        ),
    );
    let stdout_path = fixture.root.join("copy-out.txt");
    let stderr_path = fixture.root.join("copy-err.txt");
    let mut command = fixture.command(&["--from", "EXM-1", "--copy"]);
    command.env("PATH", path_with(&bin));
    let mut child = spawn_with_files(&mut command, &stdout_path, &stderr_path);
    let status = wait_for_child(&mut child, Duration::from_secs(30));
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        if let Ok(pid) = fs::read_to_string(&background_pid) {
            let _ = Command::new("kill").arg("-TERM").arg(pid.trim()).status();
        }
        panic!("copy waited for a background clipboard child holding stdout/stderr open");
    }
    if let Ok(pid) = fs::read_to_string(&background_pid) {
        let _ = Command::new("kill").arg("-TERM").arg(pid.trim()).status();
    }
    let status = status.expect("copy command exited");
    assert!(status.success(), "{status:?}");
    assert_eq!(fs::read_to_string(&copied).unwrap(), "Generated prompt");
    assert!(fs::read_to_string(&stdout_path).unwrap().is_empty());
}

#[test]
fn write_field_guards_heading_and_writes_one_put_with_readback() {
    let fixture = PromptFixture::new("", "");
    fixture
        .service
        .set_content("First line\nsecond line\n\nSecond paragraph");
    let mut first = basic_issue(&fixture);
    first["fields"]["customfield_10001"] = adf_paragraph("Old start text");
    fixture.jira.add_issue(first);
    let result = fixture.run(&["--from", "EXM-1", "--write-field"]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        "First line\nsecond line\n\nSecond paragraph\n"
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("--force"));
    assert!(
        fixture
            .jira
            .requests()
            .iter()
            .all(|request| request.method != "PUT")
    );

    fixture.jira.clear_requests();
    let result = fixture.run(&["--from", "EXM-1", "--write-field", "--force"]);
    assert!(
        result.status.success(),
        "{result:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let requests = fixture.jira.requests();
    let puts: Vec<_> = requests
        .iter()
        .filter(|request| request.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 1, "write must use one PUT");
    let body: Value = serde_json::from_str(&puts[0].body).unwrap();
    let expected = json!({
        "type": "heading",
        "attrs": {"level": 3},
        "content": [{"type": "text", "text": "Start text"}]
    });
    let document = &body["fields"]["customfield_10001"];
    assert_eq!(document["type"], "doc");
    assert_eq!(document["version"], 1);
    assert_eq!(document["content"][0], expected);
    assert_eq!(
        document["content"][1],
        json!({"type": "paragraph", "content": [
            {"type": "text", "text": "First line"},
            {"type": "hardBreak"},
            {"type": "text", "text": "second line"}
        ]})
    );
    assert_eq!(
        document["content"][2],
        json!({"type": "paragraph", "content": [{"type": "text", "text": "Second paragraph"}]})
    );
    assert_eq!(fixture.jira.field("EXM-1", "customfield_10001"), *document);
    let issue_reads = requests
        .iter()
        .filter(|request| request.method == "GET" && request.path == "/rest/api/3/issue/EXM-1")
        .count();
    assert_eq!(
        issue_reads, 3,
        "initial issue read, read before write, verify after"
    );
}

#[test]
fn write_field_allows_matching_heading_and_missing_field_fails_after_output() {
    let fixture = PromptFixture::new("", "");
    fixture.service.set_content("New prompt");
    let mut first = basic_issue(&fixture);
    first["fields"]["customfield_10001"] = json!({
        "type": "doc", "version": 1, "content": [
            {"type": "heading", "attrs": {"level": 3}, "content": [{"type": "text", "text": "Start text"}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "old"}]}
        ]
    });
    fixture.jira.add_issue(first);
    let result = fixture.run(&["--from", "EXM-1", "--write-field"]);
    assert!(result.status.success(), "{result:?}");

    let project = format!(
        "  key: EXM\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n  work_prompt:\n    service: '{}'\n    user_env: SERVICE_USER\n    token_env: SERVICE_TOKEN\n",
        fixture.jira.url, fixture.service.url
    );
    fixture.set_project(&project);
    fixture.jira.clear_requests();
    let result = fixture.run(&["--from", "EXM-1", "--write-field"]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&result.stdout), "New prompt\n");
    assert!(String::from_utf8_lossy(&result.stderr).contains("field is not configured"));
    assert!(
        fixture
            .jira
            .requests()
            .iter()
            .all(|request| request.method != "PUT")
    );
}

#[test]
fn write_field_readback_mismatch_is_a_failure() {
    let fixture = PromptFixture::new("", "");
    fixture.service.set_content("Prompt");
    fixture.jira.add_issue(basic_issue(&fixture));
    fixture.jira.set_tamper_readback(true);
    let result = fixture.run(&["--from", "EXM-1", "--write-field"]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&result.stdout), "Prompt\n");
    assert!(String::from_utf8_lossy(&result.stderr).contains("verification failed"));
}

#[test]
fn write_field_unclear_answer_reads_back_before_claiming_result() {
    let fixture = PromptFixture::new("", "");
    fixture.service.set_content("Prompt");
    let mut first = basic_issue(&fixture);
    first["fields"]["customfield_10001"] = Value::Null;
    fixture.jira.add_issue(first);
    fixture.jira.set_update_status_after_change(Some(502));
    let result = fixture.run(&["--from", "EXM-1", "--write-field"]);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(String::from_utf8_lossy(&result.stdout), "Prompt\n");
    let stderr = String::from_utf8_lossy(&result.stderr);
    for expected in [
        "unverified",
        "http 502",
        "read-back showed the written start text",
        "heading \"Start text\"",
        "check",
        "customfield_10001",
        "EXM-1",
    ] {
        assert!(stderr.contains(expected), "{stderr}");
    }
    assert!(!stderr.contains("Written"), "{stderr}");
    let saved = fixture.jira.field("EXM-1", "customfield_10001");
    assert_eq!(saved["type"], "doc");
    assert_eq!(saved["content"][0]["content"][0]["text"], "Start text");
    assert_eq!(saved["content"][1]["content"][0]["text"], "Prompt");
    assert_eq!(
        fixture
            .jira
            .requests()
            .iter()
            .filter(|request| request.method == "PUT")
            .count(),
        1,
        "one PUT only"
    );

    fixture.jira.clear_requests();
    fixture
        .jira
        .set_issue_field("EXM-1", "customfield_10001", Value::Null);
    fixture.jira.set_apply_updates(false);
    let result = fixture.run(&["--from", "EXM-1", "--write-field"]);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(String::from_utf8_lossy(&result.stdout), "Prompt\n");
    let stderr = String::from_utf8_lossy(&result.stderr);
    for expected in ["unverified", "check", "customfield_10001", "EXM-1"] {
        assert!(stderr.contains(expected), "{stderr}");
    }
    assert!(!stderr.contains("failed while updating"), "{stderr}");
    let requests = fixture.jira.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method == "PUT")
            .count(),
        1,
        "one PUT only"
    );
    assert_eq!(
        fixture.jira.field("EXM-1", "customfield_10001"),
        Value::Null
    );
}

#[test]
fn write_field_interruption_after_request_reports_unverified_and_exits_130() {
    let fixture = PromptFixture::new("", "");
    fixture.service.set_content("Prompt");
    let mut first = basic_issue(&fixture);
    first["fields"]["customfield_10001"] = Value::Null;
    fixture.jira.add_issue(first);
    fixture.jira.set_update_delay(Some(Duration::from_secs(30)));
    let stdout_path = fixture.root.join("write-out.txt");
    let stderr_path = fixture.root.join("write-err.txt");
    let mut command = fixture.command(&["--from", "EXM-1", "--write-field"]);
    let mut child = spawn_with_files(&mut command, &stdout_path, &stderr_path);
    assert!(
        wait_until(
            || !fixture.jira.field("EXM-1", "customfield_10001").is_null(),
            Duration::from_secs(10)
        ),
        "PUT was not applied"
    );
    send_int(child.id());
    let status = wait_for_child(&mut child, Duration::from_secs(5))
        .expect("write-field did not stop after Ctrl+C");
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert_eq!(fs::read_to_string(&stdout_path).unwrap(), "Prompt\n");
    let stderr = fs::read_to_string(&stderr_path).unwrap();
    for expected in [
        "interrupted",
        "unverified",
        "check",
        "customfield_10001",
        "EXM-1",
    ] {
        assert!(stderr.contains(expected), "{stderr}");
    }
    assert_eq!(
        fixture
            .jira
            .requests()
            .iter()
            .filter(|request| request.method == "PUT")
            .count(),
        1,
        "one PUT only"
    );
}

#[test]
fn exact_key_reads_unindexed_issue_once_and_404_stays_no_match() {
    let fixture = PromptFixture::new("", "");
    fixture.jira.add_unindexed_issue(issue(
        "EXM-77",
        "Fresh issue",
        json!({"description": adf_paragraph("Body")}),
    ));
    fixture.service.set_content("Done");
    let (result, prompt) = capture_prompt(&fixture, &["--from", "exm-77"]);
    assert!(
        result.status.success(),
        "{result:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(prompt.contains("Issue key: EXM-77"));
    assert!(prompt.contains("Issue type: Task"));
    assert!(prompt.contains("Issue summary: Fresh issue"));
    let requests = fixture.jira.requests();
    assert!(
        requests
            .iter()
            .all(|request| request.path != "/rest/api/3/search/jql"),
        "{requests:?}"
    );
    let issue_reads: Vec<_> = requests
        .iter()
        .filter(|request| request.method == "GET" && request.path == "/rest/api/3/issue/EXM-77")
        .collect();
    assert_eq!(issue_reads.len(), 1, "{issue_reads:?}");
    assert!(issue_reads[0].query.is_empty());

    fixture.jira.clear_requests();
    fixture.service.clear_requests();
    let result = fixture.run(&["--from", "EXM-404"]);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("No Jira issues matched --from 'EXM-404'"),
        "{stderr}"
    );
    assert!(fixture.service.requests().is_empty());
    let requests = fixture.jira.requests();
    assert!(
        requests
            .iter()
            .all(|request| request.path != "/rest/api/3/search/jql"),
        "{requests:?}"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| {
                request.method == "GET" && request.path == "/rest/api/3/issue/EXM-404"
            })
            .count(),
        1
    );

    fixture
        .jira
        .add_issue(issue("EXM-2", "Alpha 123", json!({})));
    fixture.jira.clear_requests();
    fixture.service.clear_requests();
    let (result, prompt) = capture_prompt(&fixture, &["--from", "123"]);
    assert!(result.status.success(), "{result:?}");
    assert!(prompt.contains("Issue key: EXM-2"));
    let requests = fixture.jira.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.path == "/rest/api/3/search/jql"),
        "{requests:?}"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| {
                request.method == "GET" && request.path == "/rest/api/3/issue/EXM-2"
            })
            .count(),
        1,
        "search resolves, then the full issue payload is read once"
    );
}

#[test]
fn search_resolution_handles_unique_missing_and_multiple_matches() {
    let fixture = PromptFixture::new("", "");
    fixture
        .jira
        .add_issue(issue("EXM-1", "Alpha feature", json!({})));
    fixture
        .jira
        .add_issue(issue("EXM-2", "Beta feature", json!({})));
    fixture
        .jira
        .add_issue(issue("EXM-10", "Prefix collision", json!({})));
    fixture.service.set_content("Done");
    let (result, prompt) = capture_prompt(&fixture, &["--from", "EXM-1"]);
    assert!(result.status.success(), "{result:?}");
    assert!(prompt.contains("Issue key: EXM-1"));
    fixture.service.clear_requests();
    let (result, prompt) = capture_prompt(&fixture, &["--from", "alpha"]);
    assert!(result.status.success(), "{result:?}");
    assert!(prompt.contains("Issue key: EXM-1"));
    let result = fixture.run(&["--from", "missing-term"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("No Jira issues matched"));
    let result = fixture.run(&["--from", "feature"]);
    assert_eq!(result.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("Multiple Jira issues matched"));
    assert!(stderr.contains("EXM-1"));
    assert!(stderr.contains("EXM-2"));
}

#[test]
fn token_env_falls_back_to_commit_message() {
    let fixture = PromptFixture::new("", "");
    let project = format!(
        "  key: EXM\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n  commit_message:\n    user_env: COMMIT_USER\n    token_env: COMMIT_TOKEN\n  work_prompt:\n    service: '{}'\n",
        fixture.jira.url, fixture.service.url
    );
    fixture.set_project(&project);
    fixture.jira.add_issue(basic_issue(&fixture));
    fixture.service.set_content("Done");
    let mut command = fixture.command(&["--from", "EXM-1"]);
    command
        .env("COMMIT_USER", "service-user@example.invalid")
        .env("COMMIT_TOKEN", "commit-token");
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{result:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let requests = fixture.service.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .authorization
            .as_deref()
            .is_some_and(|auth| auth.starts_with("Bearer "))
    );
    assert_eq!(String::from_utf8_lossy(&result.stdout), "Done\n");
}

fn _unused(_path: &Path) {}
