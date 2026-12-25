//! `kontor session key`: give the calling lead chat the Jira key of its work.
//!
//! The chat id comes only from `PASEO_AGENT_ID`. The command reads Paseo with
//! bounded `paseo ls -g --label role=LSA --json` calls, re-reads after a slow
//! key resolution, refuses to touch a chat that is not an active ad hoc lead
//! chat, and writes only the visible name and the `jira.issue` label through
//! one fixed argv. It never writes `title.auto`, `epic`, `ticket`, `task` or
//! any other label.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::ArgMatches;
use kontor_core::branch::TrackerKey;
use kontor_jira::{JiraReadIssue, JiraReadOnly};

use crate::async_run::run_future;
use crate::git::BranchSettings;
use crate::jira::client::{ClientSettings, build_client, normalize_issue_key, safe_text, sanitize};
use crate::jira::config::{TrackerSettings, load_tracker};
use crate::output::{self, ExitClass};

const CHAT_ID_ENV: &str = "PASEO_AGENT_ID";
const JIRA_ISSUE_LABEL: &str = "jira.issue";
const LEAD_PREFIX: &str = "LSA • ADHOC • ";
const KEYED_PREFIX: &str = "LSA • ";
const SEPARATOR: &str = " • ";
const PASEO_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PARENT_DEPTH: usize = 16;

enum KeyError {
    Refused(String),
    Failed(String),
}

struct Applied {
    changed: bool,
    message: String,
}

struct ResolvedKey {
    key: String,
    asked: String,
}

impl ResolvedKey {
    fn set_message(&self) -> String {
        if self.key == self.asked {
            format!("Chat key set to {}.", self.key)
        } else {
            format!("Chat key set to {}, the epic of {}.", self.key, self.asked)
        }
    }
}

impl Applied {
    fn unchanged(message: String) -> Self {
        Self {
            changed: false,
            message,
        }
    }

    fn changed(message: String) -> Self {
        Self {
            changed: true,
            message,
        }
    }
}

/// Dispatch `kontor session key <KEY>`.
pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some((name, sub)) = matches.subcommand() else {
        output::note("session needs a command, such as key");
        return ExitClass::Local;
    };
    if name != "key" {
        output::note(format!("unknown session command: {name}"));
        return ExitClass::Local;
    }
    let raw_key = sub
        .get_one::<String>("key")
        .map(String::as_str)
        .unwrap_or_default();
    let correct = sub.get_flag("correct");
    let as_given = sub.get_flag("as_given");
    let config_dir = sub.get_one::<String>("config_dir").map(String::as_str);
    match apply_for_current_chat(raw_key, correct, config_dir, as_given) {
        Ok(applied) => output::emit_plain(&format!("{}\n", applied.message)),
        Err(KeyError::Refused(message)) => {
            output::note(message);
            ExitClass::Refused
        }
        Err(KeyError::Failed(message)) => {
            output::note(message);
            ExitClass::Unexpected
        }
    }
}

/// After a real branch creation, try the same update in-process with the issue
/// already read. Every error is contained here: the branch result never changes.
pub(crate) fn hook_after_branch(settings: &BranchSettings, issue: &JiraReadIssue) {
    let Some(chat_id) = chat_id_from_env() else {
        return;
    };
    let result = apply_key(&chat_id, false, || {
        let asked = normalize_issue_key(&issue.key);
        let key = branch_shown_key(settings, issue)?;
        Ok(ResolvedKey { key, asked })
    });
    match result {
        Ok(applied) if applied.changed => {
            let _ = output::emit_plain(&format!("{}\n", one_line(&applied.message)));
        }
        Ok(_) => {}
        Err(KeyError::Refused(message) | KeyError::Failed(message)) => {
            let _ = output::emit_plain(&format!("Chat key not changed: {}\n", one_line(&message)));
        }
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ").trim().to_owned()
}

fn chat_id_from_env() -> Option<String> {
    std::env::var(CHAT_ID_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn apply_for_current_chat(
    raw_key: &str,
    correct: bool,
    config_dir: Option<&str>,
    as_given: bool,
) -> Result<Applied, KeyError> {
    let Some(chat_id) = chat_id_from_env() else {
        return Ok(Applied::unchanged(
            "PASEO_AGENT_ID is not set; no chat key changed.".to_owned(),
        ));
    };
    let raw_key = raw_key.trim().to_owned();
    let config_dir = config_dir.map(str::to_owned);
    apply_key(&chat_id, correct, move || {
        let normalized = normalize_issue_key(&raw_key);
        if TrackerKey::parse(&normalized).is_err() {
            return Err(KeyError::Failed(format!(
                "Invalid Jira issue key: {}",
                sanitize(&raw_key)
            )));
        }
        if as_given {
            return Ok(ResolvedKey {
                key: normalized.clone(),
                asked: normalized,
            });
        }
        let settings = load_tracker(config_dir.as_deref()).map_err(KeyError::Failed)?;
        let (client, project_key) = session_client(&settings)?;
        let prefix = format!("{project_key}-");
        if !normalized.starts_with(&prefix) {
            return Err(KeyError::Failed(format!(
                "{} is not in the selected project {project_key}",
                sanitize(&normalized)
            )));
        }
        let issue = read_issue(&client, &project_key, &normalized)?;
        if is_done(&issue) {
            return Err(KeyError::Refused(format!(
                "Jira issue {} is closed; the chat key was not changed.",
                issue.key
            )));
        }
        let key = resolve_issue_key(issue, |parent_key| {
            read_issue(&client, &project_key, parent_key)
        })?;
        Ok(ResolvedKey {
            key,
            asked: normalized,
        })
    })
}

fn session_client(settings: &TrackerSettings) -> Result<(JiraReadOnly, String), KeyError> {
    let client = build_client(settings, ClientSettings::command()).map_err(KeyError::Failed)?;
    let project_key = client.project_key().to_owned();
    Ok((client, project_key))
}

fn read_issue(
    client: &JiraReadOnly,
    project_key: &str,
    raw: &str,
) -> Result<JiraReadIssue, KeyError> {
    let normalized = normalize_issue_key(raw);
    if TrackerKey::parse(&normalized).is_err() {
        return Err(KeyError::Failed(format!(
            "Invalid Jira issue key: {}",
            sanitize(raw)
        )));
    }
    let prefix = format!("{project_key}-");
    if !normalized.starts_with(&prefix) {
        return Err(KeyError::Failed(format!(
            "{} is not in the selected project {project_key}",
            sanitize(&normalized)
        )));
    }
    match run_future(client.issue(&normalized)) {
        Ok(answer) => answer
            .issue
            .ok_or_else(|| KeyError::Failed(format!("Jira issue {normalized} was not found."))),
        Err(failure) => Err(KeyError::Failed(format!(
            "Jira could not read {normalized}: {}: {}",
            failure.failure.as_str(),
            sanitize(failure.detail())
        ))),
    }
}

fn branch_shown_key(settings: &BranchSettings, issue: &JiraReadIssue) -> Result<String, KeyError> {
    let tracker = TrackerSettings {
        site: settings.tracker_site.clone(),
        project_key: settings.tracker_project_key.clone(),
    };
    let (client, project_key) = session_client(&tracker)?;
    resolve_issue_key(issue.clone(), |parent_key| {
        read_issue(&client, &project_key, parent_key)
    })
}

fn is_actual_epic(issue: &JiraReadIssue) -> bool {
    issue.level == 1 || issue.issue_type.eq_ignore_ascii_case("epic")
}

fn is_done(issue: &JiraReadIssue) -> bool {
    issue.status_category.eq_ignore_ascii_case("done")
}

fn resolve_issue_key<F>(start: JiraReadIssue, mut read_parent: F) -> Result<String, KeyError>
where
    F: FnMut(&str) -> Result<JiraReadIssue, KeyError>,
{
    let own_key = start.key.clone();
    let mut current = start;
    let mut seen = HashSet::new();
    for _ in 0..=MAX_PARENT_DEPTH {
        if !seen.insert(current.key.clone()) {
            return Err(KeyError::Failed(format!(
                "Jira parent cycle at {}.",
                current.key
            )));
        }
        if is_actual_epic(&current) {
            return Ok(current.key);
        }
        let Some(parent_key) = current.parent_key.clone() else {
            return Ok(own_key);
        };
        current = read_parent(&parent_key)?;
    }
    Err(KeyError::Failed(format!(
        "Jira parent chain from {own_key} is too deep."
    )))
}

struct ChatState {
    row: ChatRow,
    topic: String,
    existing_key: Option<String>,
    label_key: Option<String>,
}

fn inspect_chat(row: Option<ChatRow>, chat_id: &str) -> Result<ChatState, String> {
    let Some(row) = row else {
        return Err(format!(
            "No active LSA lead chat with id {chat_id}; no chat key changed."
        ));
    };
    if !row.is_active() {
        return Err(format!(
            "No active LSA lead chat with id {chat_id}; no chat key changed."
        ));
    }
    let labels = row.labels.clone().unwrap_or_default();
    if labels.get("role").map(String::as_str) != Some("LSA") {
        return Err(format!(
            "Chat {chat_id} is not an LSA lead chat; no chat key changed."
        ));
    }
    if ["epic", "ticket", "task"].iter().any(|key| {
        labels
            .get(*key)
            .is_some_and(|value| !value.trim().is_empty())
    }) {
        return Err(format!(
            "Chat {chat_id} is not an ad hoc lead chat; no chat key changed."
        ));
    }
    if labels
        .get("title.auto")
        .is_some_and(|value| !value.starts_with(LEAD_PREFIX))
    {
        return Err(format!(
            "Chat {chat_id} is not an ad hoc lead chat; no chat key changed."
        ));
    }
    let name = row.name.clone().unwrap_or_default();
    let adhoc_topic = name
        .strip_prefix(LEAD_PREFIX)
        .filter(|topic| !topic.is_empty())
        .map(str::to_owned);
    let keyed = parse_keyed_lead_name(&name);
    let existing_key = keyed.as_ref().map(|(key, _)| key.clone());
    let Some(topic) = adhoc_topic.or_else(|| keyed.map(|(_, topic)| topic)) else {
        return Err(format!(
            "Chat {chat_id} is not an ad hoc lead chat; no chat key changed."
        ));
    };
    let label_key = labels
        .get(JIRA_ISSUE_LABEL)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    Ok(ChatState {
        row,
        topic,
        existing_key,
        label_key,
    })
}

fn read_chat_state(chat_id: &str) -> Result<Result<ChatState, String>, KeyError> {
    let row = find_chat(chat_id).map_err(KeyError::Failed)?;
    Ok(inspect_chat(row, chat_id))
}

fn apply_key<F>(chat_id: &str, correct: bool, resolve_new: F) -> Result<Applied, KeyError>
where
    F: FnOnce() -> Result<ResolvedKey, KeyError>,
{
    // Stop early when the row can never concern this command. Everything that
    // can change while Jira is read is decided from the second read below.
    let first = match read_chat_state(chat_id)? {
        Ok(state) => state,
        Err(message) => return Ok(Applied::unchanged(message)),
    };
    let mut resolve_new = Some(resolve_new);
    let (state, resolved) = if first.existing_key.is_some() && !correct {
        // An existing visible key needs no Jira read unless the second read
        // shows it disappeared. Repair or refusal is decided from that read.
        let mut state = match read_chat_state(chat_id)? {
            Ok(state) => state,
            Err(message) => return Ok(Applied::unchanged(message)),
        };
        if state.existing_key.is_none() {
            let resolved = (resolve_new
                .take()
                .expect("resolve closure is still available"))()?;
            state = match read_chat_state(chat_id)? {
                Ok(state) => state,
                Err(message) => return Ok(Applied::unchanged(message)),
            };
            (state, Some(resolved))
        } else {
            (state, None)
        }
    } else {
        // Jira is the slow part; resolve before re-reading the chat.
        let resolved = (resolve_new
            .take()
            .expect("resolve closure is still available"))()?;
        let state = match read_chat_state(chat_id)? {
            Ok(state) => state,
            Err(message) => return Ok(Applied::unchanged(message)),
        };
        (state, Some(resolved))
    };

    if let Some(existing_key) = state.existing_key.clone()
        && !correct
    {
        if state.label_key.as_deref() == Some(existing_key.as_str()) {
            return Ok(Applied::unchanged(format!(
                "Chat already has Jira key {existing_key}; no chat key changed."
            )));
        }
        let new_name = format!("LSA • {existing_key} • {}", state.topic);
        update_chat_key(chat_id, &state, &new_name, &existing_key)?;
        return Ok(Applied::changed(format!(
            "Chat already has Jira key {existing_key}; its jira.issue label was repaired."
        )));
    }
    let resolved = resolved.expect("a key to set is resolved before the second read");
    if TrackerKey::parse(&resolved.key).is_err() {
        return Err(KeyError::Failed(
            "Jira returned a key that is not canonical.".to_owned(),
        ));
    }
    let new_name = format!("LSA • {} • {}", resolved.key, state.topic);
    if state.existing_key.as_deref() == Some(resolved.key.as_str())
        && state.row.name.as_deref() == Some(new_name.as_str())
        && state.label_key.as_deref() == Some(resolved.key.as_str())
    {
        return Ok(Applied::unchanged(format!(
            "Chat already has Jira key {}; no chat key changed.",
            resolved.key
        )));
    }
    update_chat_key(chat_id, &state, &new_name, &resolved.key)?;
    Ok(Applied::changed(resolved.set_message()))
}

fn update_chat_key(
    chat_id: &str,
    before: &ChatState,
    new_name: &str,
    key: &str,
) -> Result<(), KeyError> {
    let label_arg = format!("{JIRA_ISSUE_LABEL}={key}");
    // Paseo has no conditional update, so a few milliseconds remain between the
    // second read and this write where another writer can still change the chat.
    run_paseo(&[
        "agent", "update", chat_id, "--name", new_name, "--label", &label_arg, "--json",
    ])
    .map_err(KeyError::Failed)?;
    let after = find_chat(chat_id)
        .map_err(KeyError::Failed)?
        .ok_or_else(|| KeyError::Failed("The chat could not be read back.".to_owned()))?;
    let before_labels = before.row.labels.clone().unwrap_or_default();
    let after_labels = after.labels.clone().unwrap_or_default();
    let others_preserved = before_labels
        .iter()
        .all(|(label, value)| label == JIRA_ISSUE_LABEL || after_labels.get(label) == Some(value));
    let still_ad_hoc = after.is_active()
        && !["epic", "ticket", "task"].iter().any(|label| {
            after_labels
                .get(*label)
                .is_some_and(|value| !value.trim().is_empty())
        });
    if !still_ad_hoc
        || after.name.as_deref() != Some(new_name)
        || after_labels.get(JIRA_ISSUE_LABEL).map(String::as_str) != Some(key)
        || !others_preserved
    {
        return Err(KeyError::Failed(format!(
            "Paseo did not confirm the new chat key {key}."
        )));
    }
    Ok(())
}

fn parse_keyed_lead_name(name: &str) -> Option<(String, String)> {
    let rest = name.strip_prefix(KEYED_PREFIX)?;
    let (key, topic) = rest.split_once(SEPARATOR)?;
    if topic.is_empty() || TrackerKey::parse(key).is_err() {
        return None;
    }
    Some((key.to_owned(), topic.to_owned()))
}

#[derive(Clone, serde::Deserialize)]
struct ChatRow {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    labels: Option<BTreeMap<String, String>>,
    #[serde(rename = "archivedAt", default)]
    archived_at: Option<serde_json::Value>,
    #[serde(default)]
    background: bool,
}

impl ChatRow {
    fn is_active(&self) -> bool {
        self.archived_at.is_none() && !self.background
    }
}

fn find_chat(chat_id: &str) -> Result<Option<ChatRow>, String> {
    let output = run_paseo(&["ls", "-g", "--label", "role=LSA", "--json"])?;
    let rows: Vec<ChatRow> = serde_json::from_slice(&output)
        .map_err(|_| "Paseo returned an unreadable lead chat list.".to_owned())?;
    Ok(rows.into_iter().find(|row| row.id == chat_id))
}

fn run_paseo(args: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = Command::new("paseo");
    command.args(args);
    for name in ["JIRA_EMAIL", "JIRA_API_TOKEN", "JIRA_TOKEN"] {
        command.env_remove(name);
    }
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "Paseo was not found on PATH.".to_owned()
        } else {
            format!("Paseo could not be started: {error}")
        }
    })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || read_pipe(stdout));
    let stderr_reader = std::thread::spawn(move || read_pipe(stderr));
    let deadline = Instant::now() + PASEO_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err("Paseo did not answer in time.".to_owned());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                kill_process_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("Paseo could not be waited for: {error}"));
            }
        }
    };
    match status {
        Ok(status) if status.success() => {
            let stdout = stdout_reader.join().unwrap_or_default();
            let _ = stderr_reader.join();
            Ok(stdout)
        }
        Ok(status) => {
            let stderr = stderr_reader.join().unwrap_or_default();
            let _ = stdout_reader.join();
            let detail = safe_text(
                String::from_utf8_lossy(&stderr)
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or(""),
            )
            .chars()
            .take(200)
            .collect::<String>();
            if detail.is_empty() {
                Err(format!(
                    "Paseo command failed ({}).",
                    status.code().unwrap_or(1)
                ))
            } else {
                Err(format!("Paseo command failed: {detail}"))
            }
        }
        Err(message) => {
            drop(stdout_reader);
            drop(stderr_reader);
            Err(message)
        }
    }
}

fn read_pipe(pipe: Option<impl Read>) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut bytes);
    }
    bytes
}

fn kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}
