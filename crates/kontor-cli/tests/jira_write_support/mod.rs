#![allow(dead_code, unreachable_pub)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Output};
use std::time::{Duration, Instant};

use crate::support::*;

pub fn fixture_for(server: &JiraServer) -> (Fixture, PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    write_site(&fixture.config);
    (fixture, module)
}

pub fn write_site(folder: &Path) {
    let tracker = folder.join("tracker");
    fs::create_dir_all(&tracker).unwrap();
    fs::write(
        tracker.join("jira.yml"),
        r#"schema_version: 1
kind: jira
project_key: EXM
defaults:
  product: Both
issue_types:
  feature: {name: User Story}
  bug: {name: Bug}
  refactor: {name: Tech tasks}
  perf: {name: Tech tasks}
  test: {name: Tech tasks}
  chore: {name: Task}
  docs: {name: Task}
  style: {name: Task}
  security: {name: Bug, labels: [security]}
sync_status_targets:
  todo: reopen
  done: terminal_done
terminal_status_categories: [done]
specs:
- kind: ticket_fields
  path: tracker/ticket-fields.yml
- kind: external_workflow
  path: tracker/workflow.yml
"#,
    )
    .unwrap();
    fs::write(
        tracker.join("ticket-fields.yml"),
        r#"schema_version: 1
mappings:
- key: summary
  external: {field_id: summary, field_type: text, options: []}
- key: description
  external: {field_id: description, field_type: rich_text, options: []}
- key: acceptance_criteria
  external: {field_id: customfield_10220, field_type: rich_text, options: []}
- key: product
  external:
    field_id: customfield_10251
    field_type: single_select
    options:
    - {id: '10330', name: Shared}
    - {id: '10331', name: Alpha Web}
    - {id: '10459', name: Both}
- key: service_name
  external:
    field_id: customfield_10310
    field_type: single_select
    options:
    - {id: '10486', name: Shell}
    - {id: '10396', name: Calendar}
- key: repro_steps
  external: {field_id: customfield_10225, field_type: rich_text, options: []}
- key: severity
  external:
    field_id: customfield_10227
    field_type: single_select
    options:
    - {id: '10488', name: Critical}
    - {id: '10300', name: High}
    - {id: '10301', name: Medium}
    - {id: '10302', name: Low}
"#,
    )
    .unwrap();
    fs::write(
        tracker.join("workflow.yml"),
        r#"schema_version: 1
milestones:
- milestone: implementation_active
  target: {status_id: '2', status_name: In Development}
- milestone: terminal_done
  target: {status_id: '3', status_name: Closed}
reopen: {status_id: '1', status_name: Reopened}
ownership:
  terminal_state: preserve
  terminal_action: preserve
"#,
    )
    .unwrap();
}

pub fn run_with(
    fixture: &Fixture,
    module: &Path,
    server: &JiraServer,
    subcommand: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> Output {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, &server.url);
    for (name, value) in env {
        command.env(name, value);
    }
    command.arg("jira").arg(subcommand);
    command.arg("--config-dir").arg(&fixture.config);
    command.args(args);
    command.output().unwrap()
}

pub fn run(
    fixture: &Fixture,
    module: &Path,
    server: &JiraServer,
    subcommand: &str,
    args: &[&str],
) -> Output {
    run_with(fixture, module, server, subcommand, args, &[])
}

pub fn body_file(fixture: &Fixture, name: &str, text: &str) -> String {
    let path = fixture.temp.path().join(name);
    fs::write(&path, text).unwrap();
    path.to_string_lossy().into_owned()
}

pub fn wait_for_child(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("child did not exit within 5 seconds");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn wait_for<F: Fn() -> bool>(condition: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

pub fn issue_with(fields: serde_json::Value) -> serde_json::Value {
    let mut issue = jira_issue(
        31,
        "EXM-31",
        "Bug",
        "Existing issue",
        "2026-01-01T00:00:00.000Z",
        &[],
    );
    if let Some(extra) = fields.as_object() {
        for (key, value) in extra {
            issue["fields"][key.as_str()] = value.clone();
        }
    }
    issue
}
