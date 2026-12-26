//! `kontor session key` and its branch-creation hook.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use support::{
    Fixture, JIRA_EMAIL, JIRA_TOKEN, JiraServer, binary, clean_environment, combined, write_config,
};

const CHAT_ID: &str = "538b2b51-e681-4f12-a1ae-1ed3644518ca";
const ADHOC_NAME: &str = "LSA • ADHOC • Fix café login";
const AUTO_LABEL: &str = "LSA • ADHOC • Fix café login";

fn issue(
    id: u64,
    key: &str,
    issue_type: &str,
    level: i64,
    parent: Option<&str>,
    status_category: &str,
) -> Value {
    let status_name = if status_category == "done" {
        "Done"
    } else {
        "Open"
    };
    let category = json!({"key": status_category, "name": status_name});
    let status = json!({"name": status_name, "statusCategory": category});
    let issue_type_value = json!({"name": issue_type, "hierarchyLevel": level});
    let mut fields = json!({
        "summary": format!("Work {key}"),
        "issuetype": issue_type_value,
        "status": status,
        "labels": [],
        "updated": "2026-01-01T00:00:00.000Z",
        "created": "2026-01-01T00:00:00.000Z"
    });
    if let Some(parent) = parent {
        fields["parent"] = json!({"key": parent});
    }
    json!({"id": id.to_string(), "key": key, "fields": fields})
}

fn row(chat_id: &str, name: &str, labels: Value) -> Value {
    json!({
        "id": chat_id,
        "shortId": "abc123",
        "name": name,
        "provider": "codex",
        "thinking": "high",
        "status": "idle",
        "cwd": "/fixture/work",
        "created": "2026-12-25T10:00:00Z",
        "createdAt": "2026-12-25T10:00:00Z",
        "updatedAt": "2026-12-25T10:00:00Z",
        "lastUserMessageAt": "2026-12-25T10:00:00Z",
        "archivedAt": null,
        "backgroundWork": {},
        "waitingOn": 0,
        "background": false,
        "labels": labels,
        "workspaceId": "wks-1"
    })
}

fn lead_labels(auto: &str) -> Value {
    json!({
        "role": "LSA",
        "title.auto": auto,
        "create.request": "a01234bf-720b-49b0-a278-8afc74148824",
        "persona": "kontor-lsa-adhoc@000000000000"
    })
}

const FAKE_PASEO: &str = r#"#!/usr/bin/env python3
import json, os, sys, time
args = sys.argv[1:]
state_path = os.environ["FAKE_PASEO_STATE"]
log_path = os.environ["FAKE_PASEO_LOG"]
with open(log_path, "a") as log:
    log.write(json.dumps({
        "args": args,
        "agent_id": os.environ.get("PASEO_AGENT_ID"),
        "env": {
            "JIRA_EMAIL": os.environ.get("JIRA_EMAIL"),
            "JIRA_API_TOKEN": os.environ.get("JIRA_API_TOKEN"),
            "JIRA_TOKEN": os.environ.get("JIRA_TOKEN"),
        },
    }) + "\n")
state = json.load(open(state_path))
if state.get("ls_timeout"):
    time.sleep(30)
if args[:2] == ["ls", "-g"]:
    if state.get("ls_fail"):
        sys.stderr.write(state.get("ls_stderr", "ls failed\n"))
        sys.exit(1)
    rows = state["rows"]
    json.dump(rows, sys.stdout)
    sys.stdout.flush()
    mutation = state.get("mutate_after_ls")
    if mutation is not None and not state.get("ls_mutated"):
        target = next((row for row in state["rows"] if row["id"] == mutation.get("id")), None)
        if target is not None:
            if "name" in mutation:
                target["name"] = mutation["name"]
            if "archivedAt" in mutation:
                target["archivedAt"] = mutation["archivedAt"]
            for key, value in mutation.get("labels", {}).items():
                target["labels"][key] = value
        state["ls_mutated"] = True
        with open(state_path, "w") as out:
            json.dump(state, out)
    sys.exit(0)
if args[:2] == ["agent", "update"]:
    if state.get("update_fail"):
        sys.stderr.write(state.get("update_stderr", "update failed\n"))
        sys.exit(1)
    if state.get("update_noop"):
        sys.stdout.write("{}")
        sys.exit(0)
    agent_id = args[2]
    name = None
    labels = []
    index = 3
    while index < len(args):
        if args[index] == "--name":
            name = args[index + 1]
            index += 2
        elif args[index] == "--label":
            labels.append(args[index + 1])
            index += 2
        else:
            index += 1
    for row in state["rows"]:
        if row["id"] == agent_id:
            if name is not None:
                row["name"] = name
            for pair in labels:
                key, value = pair.split("=", 1)
                row["labels"][key] = value
            drop = state.get("drop_label")
            if drop:
                row["labels"].pop(drop, None)
            mutation = state.get("mutate_after_update")
            if mutation is not None:
                if "name" in mutation:
                    row["name"] = mutation["name"]
                if "archivedAt" in mutation:
                    row["archivedAt"] = mutation["archivedAt"]
                for key, value in mutation.get("labels", {}).items():
                    row["labels"][key] = value
    with open(state_path, "w") as out:
        json.dump(state, out)
    sys.stdout.write("{}")
    sys.exit(0)
sys.exit(2)
"#;

fn write_script(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn install_fake_paseo(directory: &Path) -> PathBuf {
    fs::create_dir_all(directory).unwrap();
    write_script(&directory.join("paseo"), FAKE_PASEO);
    directory.to_path_buf()
}

struct SessionFixture {
    temp: tempfile::TempDir,
    config: PathBuf,
    state: PathBuf,
    log: PathBuf,
    bin: PathBuf,
}

impl SessionFixture {
    fn new(jira_url: &str, rows: Vec<Value>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        write_config(
            &config,
            "master",
            None,
            Some(".worktrees/<key-slug>/<module>"),
            Some(jira_url),
            "EXM",
            &[
                "feat", "fix", "docs", "chore", "refactor", "test", "perf", "build", "ci",
            ],
        );
        let bin = install_fake_paseo(&temp.path().join("fake-bin"));
        let state = temp.path().join("paseo-state.json");
        let log = temp.path().join("paseo-log.jsonl");
        fs::write(&state, json!({ "rows": rows }).to_string()).unwrap();
        fs::write(&log, "").unwrap();
        Self {
            temp,
            config,
            state,
            log,
            bin,
        }
    }

    fn set_state(&self, patch: Value) {
        let mut state: Value =
            serde_json::from_str(&fs::read_to_string(&self.state).unwrap()).unwrap();
        for (key, value) in patch.as_object().unwrap() {
            state[key] = value.clone();
        }
        fs::write(&self.state, state.to_string()).unwrap();
    }

    fn state(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(&self.state).unwrap()).unwrap()
    }

    fn row(&self, chat_id: &str) -> Value {
        self.state()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == chat_id)
            .cloned()
            .unwrap()
    }

    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect()
    }

    fn update_calls(&self) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|entry| {
                entry["args"].as_array().is_some_and(|args| {
                    args.first().and_then(Value::as_str) == Some("agent")
                        && args.get(1).and_then(Value::as_str) == Some("update")
                })
            })
            .collect()
    }

    fn command(&self, chat_id: Option<&str>, path: Option<&str>) -> Command {
        let mut command = Command::new(binary());
        clean_environment(&mut command);
        command.current_dir(self.temp.path());
        command
            .env("HOME", self.temp.path().join("home"))
            .env("XDG_CONFIG_HOME", self.temp.path().join("xdg"))
            .env("JIRA_EMAIL", JIRA_EMAIL)
            .env("JIRA_API_TOKEN", JIRA_TOKEN)
            .env("JIRA_TOKEN", JIRA_TOKEN)
            .env("FAKE_PASEO_STATE", &self.state)
            .env("FAKE_PASEO_LOG", &self.log)
            .env(
                "PATH",
                path.unwrap_or(
                    &std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned()),
                ),
            );
        if let Some(chat_id) = chat_id {
            command.env("PASEO_AGENT_ID", chat_id);
        }
        command
    }

    fn fake_path(&self) -> String {
        format!(
            "{}:{}",
            self.bin.display(),
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned())
        )
    }

    fn key(&self, key: &str, flags: &[&str], chat_id: Option<&str>) -> Output {
        let path = self.fake_path();
        let mut command = self.command(chat_id, Some(&path));
        command.arg("session").arg("key").arg(key);
        command.args(flags);
        command.arg("--config-dir").arg(&self.config);
        command.output().unwrap()
    }
}

#[test]
fn sets_the_own_key_and_preserves_topic_and_every_other_label() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Chat key set to EXM-12."), "{text}");
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], "LSA • EXM-12 • Fix café login");
    assert_eq!(after["labels"]["jira.issue"], "EXM-12");
    assert_eq!(after["labels"]["title.auto"], AUTO_LABEL);
    assert_eq!(after["labels"]["role"], "LSA");
    assert_eq!(
        after["labels"]["create.request"],
        "a01234bf-720b-49b0-a278-8afc74148824"
    );
    assert_eq!(after["labels"]["persona"], "kontor-lsa-adhoc@000000000000");
    let read_args = json!(["ls", "-g", "--label", "role=LSA", "--json"]);
    let calls = fixture.calls();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0]["agent_id"], CHAT_ID);
    assert_eq!(calls[0]["args"], read_args);
    assert_eq!(calls[1]["args"], read_args);
    assert_eq!(calls[3]["args"], read_args);
    assert!(calls.iter().all(|entry| {
        let args = entry["args"].as_array().unwrap();
        !args.iter().any(|arg| arg == "inspect" || arg == "-a")
    }));
    let updates = fixture.update_calls();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["agent_id"], CHAT_ID);
    assert_eq!(
        updates[0]["args"],
        json!([
            "agent",
            "update",
            CHAT_ID,
            "--name",
            "LSA • EXM-12 • Fix café login",
            "--label",
            "jira.issue=EXM-12",
            "--json"
        ])
    );
}

#[test]
fn shows_the_epic_key_from_the_parent_not_the_ticket_key() {
    let server = JiraServer::start(vec![
        issue(12, "EXM-12", "Task", 0, Some("EXM-10"), "indeterminate"),
        issue(10, "EXM-10", "Epic", 1, None, "indeterminate"),
    ]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Chat key set to EXM-10, the epic of EXM-12."),
        "{text}"
    );
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], "LSA • EXM-10 • Fix café login");
    assert_eq!(after["labels"]["jira.issue"], "EXM-10");
    assert_eq!(after["labels"]["title.auto"], AUTO_LABEL);
    assert_eq!(fixture.update_calls().len(), 1);
}

#[test]
fn climbs_a_subtask_through_its_task_parent_to_the_epic() {
    let server = JiraServer::start(vec![
        issue(13, "EXM-13", "Sub-task", -1, Some("EXM-12"), "new"),
        issue(12, "EXM-12", "Task", 0, Some("EXM-10"), "new"),
        issue(10, "EXM-10", "Epic", 1, None, "indeterminate"),
    ]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-13", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        fixture.row(CHAT_ID)["name"],
        "LSA • EXM-10 • Fix café login"
    );
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-10");
}

#[test]
fn keeps_the_own_key_when_the_parent_is_not_an_epic() {
    let server = JiraServer::start(vec![
        issue(12, "EXM-12", "Task", 0, Some("EXM-11"), "new"),
        issue(11, "EXM-11", "Task", 0, None, "new"),
    ]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(
        fixture.row(CHAT_ID)["name"],
        "LSA • EXM-12 • Fix café login"
    );
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-12");
}

#[test]
fn keeps_the_own_key_when_the_issue_is_an_epic() {
    let server = JiraServer::start(vec![issue(10, "EXM-10", "Epic", 1, None, "indeterminate")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-10", &[], Some(CHAT_ID));
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(
        fixture.row(CHAT_ID)["name"],
        "LSA • EXM-10 • Fix café login"
    );
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-10");
    assert_eq!(fixture.update_calls().len(), 1);
}

#[test]
fn refuses_a_closed_issue_without_changing_the_chat() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "done")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("closed"), "{text}");
    assert!(text.contains("EXM-12"), "{text}");
    assert_eq!(fixture.row(CHAT_ID)["name"], ADHOC_NAME);
    assert_eq!(fixture.row(CHAT_ID)["labels"].get("jira.issue"), None);
    assert!(fixture.update_calls().is_empty());
}

#[test]
fn keeps_an_existing_key_without_correct_and_reports_it() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let mut labels = lead_labels(AUTO_LABEL);
    labels["jira.issue"] = json!("EXM-10");
    let keyed = "LSA • EXM-10 • Fix café login";
    let fixture = SessionFixture::new(&server.url, vec![row(CHAT_ID, keyed, labels)]);
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("EXM-10"), "{text}");
    assert!(text.contains("already"), "{text}");
    assert_eq!(fixture.row(CHAT_ID)["name"], keyed);
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-10");
    assert!(fixture.update_calls().is_empty());
    let calls = fixture.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["args"],
        json!(["ls", "-g", "--label", "role=LSA", "--json"])
    );
    assert!(server.requests().is_empty(), "{:?}", server.requests());
}

#[test]
fn replaces_an_existing_key_only_with_correct() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let mut labels = lead_labels(AUTO_LABEL);
    labels["jira.issue"] = json!("EXM-10");
    let keyed = "LSA • EXM-10 • Fix café login";
    let fixture = SessionFixture::new(&server.url, vec![row(CHAT_ID, keyed, labels)]);
    let output = fixture.key("EXM-12", &["--correct"], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], "LSA • EXM-12 • Fix café login");
    assert_eq!(after["labels"]["jira.issue"], "EXM-12");
    assert_eq!(after["labels"]["title.auto"], AUTO_LABEL);
    let calls = fixture.update_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["args"],
        json!([
            "agent",
            "update",
            CHAT_ID,
            "--name",
            "LSA • EXM-12 • Fix café login",
            "--label",
            "jira.issue=EXM-12",
            "--json"
        ])
    );
}

#[test]
fn correct_never_renames_an_epic_or_ticket_bound_chat() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    for labels in [
        json!({"role": "LSA", "title.auto": "LSA • ADHOC • Fix café login", "epic": "EXM-10", "jira.issue": "EXM-10"}),
        json!({"role": "LSA", "title.auto": "LSA • ADHOC • Fix café login", "ticket": "EXM-10", "jira.issue": "EXM-10"}),
        json!({"role": "LSA", "title.auto": "LSA • ADHOC • Fix café login", "task": "EXM-10", "jira.issue": "EXM-10"}),
        json!({"role": "LSA", "title.auto": "LSA • EXM-10 • Fix café login", "jira.issue": "EXM-10"}),
    ] {
        let fixture = SessionFixture::new(
            &server.url,
            vec![row(CHAT_ID, "LSA • EXM-10 • Fix café login", labels)],
        );
        let output = fixture.key("EXM-12", &["--correct"], Some(CHAT_ID));
        assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
        assert!(fixture.update_calls().is_empty());
        assert_eq!(
            fixture.row(CHAT_ID)["name"],
            "LSA • EXM-10 • Fix café login"
        );
    }
}

#[test]
fn does_nothing_without_the_agent_id() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-12", &[], None);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("PASEO_AGENT_ID"), "{text}");
    assert!(fixture.update_calls().is_empty());
    assert!(server.requests().is_empty());
}

#[test]
fn does_nothing_for_a_missing_archived_or_background_chat() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let mut archived = row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL));
    archived["archivedAt"] = json!("2026-12-25T11:00:00Z");
    let mut background = row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL));
    background["background"] = json!(true);
    for rows in [
        vec![],
        vec![row(
            "538b2b51-e681-4f12-a1ae-1ed3644518cb",
            ADHOC_NAME,
            lead_labels(AUTO_LABEL),
        )],
        vec![archived],
        vec![background],
    ] {
        let fixture = SessionFixture::new(&server.url, rows);
        let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("No active"), "{text}");
        assert!(fixture.update_calls().is_empty());
    }
    assert!(server.requests().is_empty());
}

#[test]
fn refuses_builders_and_other_names_even_if_the_list_returns_the_row() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    for (name, labels) in [
        (ADHOC_NAME, json!({"role": "DEV", "title.auto": AUTO_LABEL})),
        ("LSA • SOMETHING • Fix café login", lead_labels(AUTO_LABEL)),
        ("DEV • EXM-1 • Fix café login", json!({"role": "DEV"})),
    ] {
        let fixture = SessionFixture::new(&server.url, vec![row(CHAT_ID, name, labels)]);
        let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert!(text.contains("not"), "{text}");
        assert!(fixture.update_calls().is_empty());
        assert_eq!(fixture.row(CHAT_ID)["name"], name);
    }
}

#[test]
fn refuses_a_key_from_another_project_before_calling_jira() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("OTHER-1", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("selected project"), "{text}");
    assert!(server.requests().is_empty());
    assert!(fixture.update_calls().is_empty());
}

#[test]
fn reports_a_failed_readback_without_claiming_success() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    fixture.set_state(json!({"update_noop": true}));
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("did not confirm"), "{text}");
}

fn row_for_branch() -> Value {
    row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))
}

fn branch_command(
    fixture: &Fixture,
    module: &Path,
    server: &JiraServer,
    args: &[&str],
    chat_id: Option<&str>,
    fake_path: &str,
    paths: (&Path, &Path),
) -> Output {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", fake_path)
        .env("FAKE_PASEO_STATE", paths.0)
        .env("FAKE_PASEO_LOG", paths.1);
    if let Some(chat_id) = chat_id {
        command.env("PASEO_AGENT_ID", chat_id);
    }
    command
        .arg("git")
        .arg("branch")
        .arg("create")
        .arg("--config-dir")
        .arg(&fixture.config);
    command.args(args);
    command.output().unwrap()
}

fn branch_fake(fixture: &Fixture, rows: Vec<Value>) -> (PathBuf, PathBuf, PathBuf) {
    let bin = install_fake_paseo(&fixture.temp.path().join("fake-bin"));
    let state = fixture.temp.path().join("branch-state.json");
    let log = fixture.temp.path().join("branch-log.jsonl");
    fs::write(&state, json!({ "rows": rows }).to_string()).unwrap();
    fs::write(&log, "").unwrap();
    (bin, state, log)
}

fn fake_path(bin: &Path) -> String {
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned())
    )
}

fn update_args(log: &Path) -> Vec<Value> {
    fs::read_to_string(log)
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|entry| {
            entry["args"]
                .as_array()
                .is_some_and(|args| args.first().and_then(Value::as_str) == Some("agent"))
        })
        .collect()
}

#[test]
fn branch_creation_sets_the_chat_key_from_the_already_read_issue() {
    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Branch ready in 1 repo(s): fix/EXM-1-fix-the-crash"),
        "{text}"
    );
    assert!(text.contains("Chat key set to EXM-1."), "{text}");
    assert_eq!(
        text.lines()
            .filter(|line| line.contains("Chat key set"))
            .count(),
        1
    );
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], "LSA • EXM-1 • Fix café login");
    assert_eq!(after["rows"][0]["labels"]["jira.issue"], "EXM-1");
    assert_eq!(after["rows"][0]["labels"]["title.auto"], AUTO_LABEL);
    let calls = update_args(&log);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["args"][4], "LSA • EXM-1 • Fix café login");
    assert_eq!(calls[0]["args"][6], "jira.issue=EXM-1");
    let reads = server
        .requests()
        .iter()
        .filter(|request| request.path == "/rest/api/3/issue/EXM-1")
        .count();
    assert_eq!(
        reads, 1,
        "the hook must use the issue the branch already read"
    );
}

#[test]
fn branch_side_work_skips_the_chat_key_while_normal_creation_still_sets_it() {
    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let path = fake_path(&bin);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1", "--side-work"],
        Some(CHAT_ID),
        &path,
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Branch ready in 1 repo(s): fix/EXM-1-fix-the-crash"),
        "{text}"
    );
    assert!(!text.contains("Chat key set"), "{text}");
    assert!(update_args(&log).is_empty());
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], ADHOC_NAME);
    assert!(after["rows"][0]["labels"].get("jira.issue").is_none());

    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Chat key set to EXM-1."), "{text}");
    assert_eq!(update_args(&log).len(), 1);
}

#[test]
fn existing_branch_side_work_leaves_chat_key_name_and_labels_while_normal_switch_sets_key_once() {
    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    support::add_branch_with_file(&module, "fix/EXM-1-fix-the-crash", "proof.txt", "proof\n");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let before: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1", "--side-work"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Branch ready in 1 repo(s): fix/EXM-1-fix-the-crash"),
        "{text}"
    );
    assert!(!text.contains("Chat key set"), "{text}");
    assert!(update_args(&log).is_empty());
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after, before);

    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    support::add_branch_with_file(&module, "fix/EXM-1-fix-the-crash", "proof.txt", "proof\n");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Branch ready in 1 repo(s): fix/EXM-1-fix-the-crash"),
        "{text}"
    );
    assert_eq!(
        text.lines()
            .filter(|line| line.contains("Chat key set"))
            .count(),
        1,
        "{text}"
    );
    assert_eq!(update_args(&log).len(), 1);
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], "LSA • EXM-1 • Fix café login");
    assert_eq!(after["rows"][0]["labels"]["jira.issue"], "EXM-1");
    assert_eq!(after["rows"][0]["labels"]["title.auto"], AUTO_LABEL);
}

#[test]
fn branch_creation_uses_the_epic_key_and_reads_only_the_parent_after_branch_read() {
    let server = JiraServer::start(vec![
        issue(12, "EXM-12", "Task", 0, Some("EXM-10"), "new"),
        issue(10, "EXM-10", "Epic", 1, None, "indeterminate"),
    ]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-12"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], "LSA • EXM-10 • Fix café login");
    assert_eq!(after["rows"][0]["labels"]["jira.issue"], "EXM-10");
    let start_reads = server
        .requests()
        .iter()
        .filter(|request| request.path == "/rest/api/3/issue/EXM-12")
        .count();
    let parent_reads = server
        .requests()
        .iter()
        .filter(|request| request.path == "/rest/api/3/issue/EXM-10")
        .count();
    assert_eq!((start_reads, parent_reads), (1, 1));
}

#[test]
fn branch_dry_run_and_failure_never_set_the_chat_key() {
    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1", "--dry-run"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert!(update_args(&log).is_empty());

    let wrapper = fixture.temp.path().join("git-wrapper");
    fs::create_dir_all(&wrapper).unwrap();
    write_script(
        &wrapper.join("git"),
        "#!/usr/bin/env python3\nimport os, sys\nargs = sys.argv[1:]\nswitch = args.index(\"switch\") if \"switch\" in args else -1\nif switch >= 0 and \"-c\" in args[switch:]:\n    sys.stderr.write(\"fatal: simulated switch failure\\n\")\n    sys.exit(128)\nos.execv(\"/usr/bin/git\", [\"/usr/bin/git\"] + args)\n",
    );
    let path = format!("{}:{}", wrapper.display(), fake_path(&bin));
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        &path,
        (&state, &log),
    );
    assert!(!output.status.success(), "{}", combined(&output));
    assert!(update_args(&log).is_empty());
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], ADHOC_NAME);
}

#[test]
fn branch_creation_succeeds_when_paseo_is_missing() {
    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let (_bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        "/usr/bin:/bin",
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Branch ready"), "{text}");
    assert!(text.contains("Chat key not changed"), "{text}");
    assert_eq!(
        text.lines()
            .filter(|line| line.contains("Chat key not changed"))
            .count(),
        1
    );
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], ADHOC_NAME);
}

#[test]
fn as_given_uses_the_given_key_without_config_login_or_jira() {
    let server = JiraServer::start(vec![
        issue(12, "EXM-12", "Task", 0, Some("EXM-10"), "done"),
        issue(10, "EXM-10", "Epic", 1, None, "done"),
    ]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let path = fixture.fake_path();
    let mut command = fixture.command(Some(CHAT_ID), Some(&path));
    command.env_remove("JIRA_EMAIL");
    command.env_remove("JIRA_API_TOKEN");
    command.env(
        "KONTOR_CONFIG_DIR",
        fixture.temp.path().join("missing-config"),
    );
    command
        .arg("session")
        .arg("key")
        .arg("EXM-12")
        .arg("--as-given");
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Chat key set to EXM-12."), "{text}");
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], "LSA • EXM-12 • Fix café login");
    assert_eq!(after["labels"]["jira.issue"], "EXM-12");
    assert!(server.requests().is_empty(), "{:?}", server.requests());
    let calls = fixture.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0]["args"],
        json!(["ls", "-g", "--label", "role=LSA", "--json"])
    );
    assert_eq!(
        calls[2]["args"],
        json!(["ls", "-g", "--label", "role=LSA", "--json"])
    );
}

#[test]
fn as_given_still_checks_the_key_format() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let path = fixture.fake_path();
    let mut command = fixture.command(Some(CHAT_ID), Some(&path));
    command.env_remove("JIRA_EMAIL");
    command.env_remove("JIRA_API_TOKEN");
    command.env(
        "KONTOR_CONFIG_DIR",
        fixture.temp.path().join("missing-config"),
    );
    command
        .arg("session")
        .arg("key")
        .arg("not-a-key")
        .arg("--as-given");
    let output = command.output().unwrap();
    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("Invalid Jira issue key"), "{text}");
    assert!(fixture.update_calls().is_empty());
    assert!(server.requests().is_empty());
}

#[test]
fn as_given_still_honours_correct() {
    let fixture = SessionFixture::new(
        "http://127.0.0.1:9",
        vec![row(CHAT_ID, "LSA • EXM-10 • Fix café login", {
            let mut labels = lead_labels(AUTO_LABEL);
            labels["jira.issue"] = json!("EXM-10");
            labels
        })],
    );
    let path = fixture.fake_path();
    let mut command = fixture.command(Some(CHAT_ID), Some(&path));
    command.env_remove("JIRA_EMAIL");
    command.env_remove("JIRA_API_TOKEN");
    command.env(
        "KONTOR_CONFIG_DIR",
        fixture.temp.path().join("missing-config"),
    );
    command
        .arg("session")
        .arg("key")
        .arg("EXM-12")
        .arg("--correct")
        .arg("--as-given");
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        fixture.row(CHAT_ID)["name"],
        "LSA • EXM-12 • Fix café login"
    );
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-12");
}

#[test]
fn closed_epic_above_an_open_ticket_does_not_refuse() {
    let server = JiraServer::start(vec![
        issue(12, "EXM-12", "Task", 0, Some("EXM-10"), "new"),
        issue(10, "EXM-10", "Epic", 1, None, "done"),
    ]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Chat key set to EXM-10, the epic of EXM-12."),
        "{text}"
    );
    assert_eq!(
        fixture.row(CHAT_ID)["name"],
        "LSA • EXM-10 • Fix café login"
    );
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-10");
}

#[test]
// Decision (2026-12-25): a branch that is actually created means the work is
// really happening, so a closed issue still sets the key (unlike `session key`).
fn branch_creation_sets_the_key_even_when_the_issue_is_closed() {
    let mut closed = support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    );
    closed["fields"]["status"] =
        json!({"name": "Done", "statusCategory": {"key": "done", "name": "Done"}});
    let server = JiraServer::start(vec![closed]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Chat key set to EXM-1."), "{text}");
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], "LSA • EXM-1 • Fix café login");
    assert_eq!(after["rows"][0]["labels"]["jira.issue"], "EXM-1");
    assert_eq!(update_args(&log).len(), 1);
}

#[test]
fn the_visible_name_decides_the_existing_key_not_the_label() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let mut labels = lead_labels(AUTO_LABEL);
    labels["jira.issue"] = json!("EXM-10");
    let fixture = SessionFixture::new(&server.url, vec![row(CHAT_ID, ADHOC_NAME, labels)]);
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Chat key set to EXM-12."), "{text}");
    assert_eq!(
        fixture.row(CHAT_ID)["name"],
        "LSA • EXM-12 • Fix café login"
    );
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-12");

    let keyed = "LSA • EXM-10 • Fix café login";
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, keyed, lead_labels(AUTO_LABEL))],
    );
    let requests_before = server.requests().len();
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("EXM-10"), "{text}");
    assert!(text.contains("repaired"), "{text}");
    assert_eq!(fixture.update_calls().len(), 1);
    assert_eq!(
        fixture.update_calls()[0]["args"],
        json!([
            "agent",
            "update",
            CHAT_ID,
            "--name",
            keyed,
            "--label",
            "jira.issue=EXM-10",
            "--json"
        ])
    );
    assert_eq!(server.requests().len(), requests_before);
    let calls = fixture.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0]["args"],
        json!(["ls", "-g", "--label", "role=LSA", "--json"])
    );
    assert_eq!(calls[1]["args"][0], "agent");
    assert_eq!(
        calls[2]["args"],
        json!(["ls", "-g", "--label", "role=LSA", "--json"])
    );
    assert_eq!(fixture.row(CHAT_ID)["name"], keyed);
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-10");

    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, keyed, {
            let mut labels = lead_labels(AUTO_LABEL);
            labels["jira.issue"] = json!("EXM-10");
            labels
        })],
    );
    let requests_before = server.requests().len();
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("already"), "{text}");
    assert!(fixture.update_calls().is_empty());
    let calls = fixture.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["args"],
        json!(["ls", "-g", "--label", "role=LSA", "--json"])
    );
    assert_eq!(server.requests().len(), requests_before);
    assert_eq!(fixture.row(CHAT_ID)["name"], keyed);

    let output = fixture.key("EXM-12", &["--correct"], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        fixture.row(CHAT_ID)["name"],
        "LSA • EXM-12 • Fix café login"
    );
    assert_eq!(fixture.row(CHAT_ID)["labels"]["jira.issue"], "EXM-12");
}

#[test]
fn branch_hook_is_silent_when_the_chat_is_not_concerned() {
    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let cases = [
        (None, row_for_branch()),
        (
            Some(CHAT_ID),
            row(
                CHAT_ID,
                ADHOC_NAME,
                json!({"role": "DEV", "title.auto": AUTO_LABEL}),
            ),
        ),
        (
            Some(CHAT_ID),
            row(
                CHAT_ID,
                ADHOC_NAME,
                json!({"role": "LSA", "title.auto": AUTO_LABEL, "epic": "EXM-9"}),
            ),
        ),
        (
            Some(CHAT_ID),
            row(CHAT_ID, "LSA • EXM-9 • Fix café login", {
                let mut labels = lead_labels(AUTO_LABEL);
                labels["jira.issue"] = json!("EXM-9");
                labels
            }),
        ),
    ];
    for (chat_id, chat_row) in cases {
        let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
        let module = fixture.module("shared/one");
        let (bin, state, log) = branch_fake(&fixture, vec![chat_row]);
        let output = branch_command(
            &fixture,
            &module,
            &server,
            &["--from", "EXM-1"],
            chat_id,
            &fake_path(&bin),
            (&state, &log),
        );
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{text}");
        assert!(text.contains("Branch ready"), "{text}");
        assert!(!text.contains("Chat key"), "{text}");
        assert!(!text.contains("PASEO_AGENT_ID"), "{text}");
        assert!(update_args(&log).is_empty());
    }
}

#[test]
fn topic_change_between_reads_is_preserved() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    fixture.set_state(json!({
        "mutate_after_ls": {
            "id": CHAT_ID,
            "name": "LSA • ADHOC • Newer topic"
        }
    }));
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Chat key set to EXM-12."), "{text}");
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], "LSA • EXM-12 • Newer topic");
    assert_eq!(after["labels"]["jira.issue"], "EXM-12");
    let updates = fixture.update_calls();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["args"][4], "LSA • EXM-12 • Newer topic");
    assert_eq!(
        fixture
            .calls()
            .iter()
            .filter(|call| call["args"][0] == "ls")
            .count(),
        3
    );
}

#[test]
fn other_key_between_reads_is_not_overwritten_without_correct() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    fixture.set_state(json!({
        "mutate_after_ls": {
            "id": CHAT_ID,
            "name": "LSA • EXM-9 • Fix café login",
            "labels": {"jira.issue": "EXM-9"}
        }
    }));
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("already has Jira key EXM-9"), "{text}");
    assert!(fixture.update_calls().is_empty());
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], "LSA • EXM-9 • Fix café login");
    assert_eq!(after["labels"]["jira.issue"], "EXM-9");
}

#[test]
fn epic_label_between_reads_stops_the_write() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    fixture.set_state(json!({
        "mutate_after_ls": {
            "id": CHAT_ID,
            "labels": {"epic": "EXM-99"}
        }
    }));
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("not an ad hoc lead chat"), "{text}");
    assert!(fixture.update_calls().is_empty());
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], ADHOC_NAME);
    assert_eq!(after["labels"]["epic"], "EXM-99");
    assert_eq!(after["labels"].get("jira.issue"), None);
}

#[test]
fn archived_between_reads_stops_the_write() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    fixture.set_state(json!({
        "mutate_after_ls": {
            "id": CHAT_ID,
            "archivedAt": "2026-12-25T11:00:00Z"
        }
    }));
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("No active"), "{text}");
    assert!(fixture.update_calls().is_empty());
    let after = fixture.row(CHAT_ID);
    assert_eq!(after["name"], ADHOC_NAME);
    assert_eq!(after["labels"].get("jira.issue"), None);
}

#[test]
fn readback_detects_a_dropped_other_label() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    fixture.set_state(json!({"drop_label": "persona"}));
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("did not confirm"), "{text}");
    assert_eq!(fixture.update_calls().len(), 1);
    assert_eq!(fixture.row(CHAT_ID)["labels"].get("persona"), None);
}

#[test]
fn readback_refuses_a_chat_that_closed_or_became_ad_hoc_bound() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    for mutation in [
        json!({"archivedAt": "2026-12-25T11:00:00Z"}),
        json!({"labels": {"epic": "EXM-99"}}),
    ] {
        let fixture = SessionFixture::new(
            &server.url,
            vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
        );
        fixture.set_state(json!({"mutate_after_update": mutation}));
        let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
        let text = combined(&output);
        assert!(!output.status.success(), "{text}");
        assert!(text.contains("did not confirm"), "{text}");
        assert_eq!(fixture.update_calls().len(), 1);
    }
}

#[test]
fn paseo_does_not_receive_the_jira_login_and_its_error_is_sanitized() {
    let server = JiraServer::start(vec![issue(12, "EXM-12", "Task", 0, None, "new")]);
    let fixture = SessionFixture::new(
        &server.url,
        vec![row(CHAT_ID, ADHOC_NAME, lead_labels(AUTO_LABEL))],
    );
    let error = format!("failed for {JIRA_EMAIL} {JIRA_TOKEN}\u{1b}[31m red\nsecond line\n");
    fixture.set_state(json!({"ls_fail": true, "ls_stderr": error}));
    let output = fixture.key("EXM-12", &[], Some(CHAT_ID));
    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("Paseo command failed"), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
    assert!(!text.contains(JIRA_EMAIL), "{text}");
    assert!(!text.contains(JIRA_TOKEN), "{text}");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    let calls = fixture.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["env"],
        json!({"JIRA_EMAIL": null, "JIRA_API_TOKEN": null, "JIRA_TOKEN": null})
    );
}

#[test]
fn branch_hook_runs_for_an_existing_branch_but_not_on_dry_run_or_failure() {
    let server = JiraServer::start(vec![support::jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix the crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    support::add_branch_with_file(&module, "fix/EXM-1-fix-the-crash", "proof.txt", "proof\n");
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Branch ready in 1 repo(s): fix/EXM-1-fix-the-crash"),
        "{text}"
    );
    assert!(text.contains("Chat key set to EXM-1."), "{text}");
    assert_eq!(update_args(&log).len(), 1);
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], "LSA • EXM-1 • Fix café login");
    assert_eq!(after["rows"][0]["labels"]["jira.issue"], "EXM-1");

    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1", "--dry-run"],
        Some(CHAT_ID),
        &fake_path(&bin),
        (&state, &log),
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert!(update_args(&log).is_empty());
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], ADHOC_NAME);

    let wrapper = fixture.temp.path().join("switch-fail-git");
    fs::create_dir_all(&wrapper).unwrap();
    write_script(
        &wrapper.join("git"),
        "#!/usr/bin/env python3\nimport os, sys\nargs = sys.argv[1:]\nif \"switch\" in args:\n    sys.stderr.write(\"fatal: simulated switch failure\\n\")\n    sys.exit(128)\nos.execv(\"/usr/bin/git\", [\"/usr/bin/git\"] + args)\n",
    );
    let (bin, state, log) = branch_fake(&fixture, vec![row_for_branch()]);
    let path = format!("{}:{}", wrapper.display(), fake_path(&bin));
    let output = branch_command(
        &fixture,
        &module,
        &server,
        &["--from", "EXM-1"],
        Some(CHAT_ID),
        &path,
        (&state, &log),
    );
    assert!(!output.status.success(), "{}", combined(&output));
    assert!(update_args(&log).is_empty());
    let after: Value = serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    assert_eq!(after["rows"][0]["name"], ADHOC_NAME);
}
