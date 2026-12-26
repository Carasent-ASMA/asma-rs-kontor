//! Durable accounting and launch identities for native Paseo sessions.
//!
//! Charges live in their own append-only journal under the desk folder, so a
//! crash between a checkpoint and the existing `reviews.jsonl` end event cannot
//! lose spent sessions. Every launch is reserved atomically across jobs and
//! fallbacks before the native create can spend, and its request identity is
//! persisted before the effect so a restart can reconcile it instead of asking
//! the same role twice.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use jiff::{Timestamp, ToSpan};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::settings::Model;

/// Existing human-readable review log, kept in its original format.
pub const LOG: &str = "reviews.jsonl";
const LEDGER: &str = "launches.jsonl";
const LOCK: &str = "launches.lock";
/// Label carrying one launch's durable identity on its Paseo session.
pub const LABEL: &str = "review.launch";

/// Where a review's launches are charged and identified.
#[derive(Debug, Clone)]
pub struct Meter {
    /// The desk folder holding the journals.
    pub folder: PathBuf,
    /// The rolling 24 hour session allowance.
    pub limit: usize,
    /// The most specialist sessions one pull request may have unresolved.
    pub max_specialists: usize,
    /// Stable identity of the review inputs and policy.
    pub scope: String,
    /// Durable identity of the single active review attempt.
    pub attempt: String,
    /// `owner/name`.
    pub repository: String,
    /// Pull request number.
    pub number: u64,
    /// Reviewed base commit.
    pub base: String,
    /// Reviewed head commit.
    pub head: String,
}

/// One required consultation slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// Human seat name, e.g. `REV A`, `REV SEC`.
    pub name: String,
    /// Specialist consultation index, if a specialist role.
    pub index: Option<usize>,
    /// Whether this is the checker.
    pub checker: bool,
}

impl Role {
    /// The checker's role.
    #[must_use]
    pub fn checker() -> Self {
        Self {
            name: crate::report::CHECKER.to_owned(),
            index: None,
            checker: true,
        }
    }

    /// A specialist consultation role.
    #[must_use]
    pub fn specialist(seat: &str, index: usize) -> Self {
        Self {
            name: seat.to_owned(),
            index: Some(index),
            checker: false,
        }
    }
}

/// One native launch reservation persisted before its create is sent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Launch {
    /// Unique launch id, also put on the Paseo session as a label.
    pub id: String,
    /// Stable request identity reused when reconciling or retrying this launch.
    pub request: String,
    /// When the charge was recorded.
    pub at: Timestamp,
    /// Review input identity.
    pub scope: String,
    /// Durable identity of the review attempt that owns this launch.
    #[serde(default)]
    pub attempt: String,
    /// Role seat name.
    pub role: String,
    /// Specialist consultation index.
    #[serde(default)]
    pub index: Option<usize>,
    /// Whether this launch is the checker.
    pub checker: bool,
    /// Configured model route.
    pub model: Model,
    /// Session title.
    pub title: String,
    /// The normalized prompt sent as the launch's first turn.
    #[serde(default)]
    pub prompt: String,
    /// The canonical room where this launch's session runs.
    #[serde(default)]
    pub room: String,
    /// Repository.
    pub repository: String,
    /// Pull request number.
    pub number: u64,
    /// Reviewed head.
    pub head: String,
    /// Whether the create was sent through the keyed creation lifecycle.
    #[serde(default)]
    pub keyed: bool,
    /// Labels the launch asked to carry.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Paseo workspace the launch was created in.
    #[serde(default)]
    pub workspace: String,
}

/// How one launch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndStatus {
    /// The report was produced and awaits durable checkpointing by the caller.
    Ok,
    /// The report was durably checkpointed and must not be replayed by a later
    /// explicit review of the same inputs.
    Consumed,
    /// The session failed, refused, or answered unusably.
    Failed,
    /// The daemon confirmed no session existed for this launch.
    NotCreated,
    /// The desk stopped the session.
    Stopped,
    /// The request was provably not written to Paseo.
    Unsent,
}

/// Terminal launch record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchEnd {
    /// Outcome word.
    pub status: EndStatus,
    /// Human-readable detail.
    #[serde(default)]
    pub reason: String,
}

/// One desk message recorded for a launch so recovered answers can be
/// correlated with the actual first turn or a recorded correction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// Caller-supplied message id echoed on the timeline user message.
    pub message_id: String,
    /// Exact text sent as the desk turn.
    pub text: String,
}

/// Merged state of one launch from the journal.
#[derive(Debug, Clone)]
pub struct State {
    /// The original reservation.
    pub launch: Launch,
    /// Native session id once acknowledged or reconciled.
    pub agent: Option<String>,
    /// Terminal outcome, when known.
    pub end: Option<LaunchEnd>,
    /// Desk correction turns sent after the initial prompt.
    pub messages: Vec<Message>,
}

impl State {
    /// Whether the launch has no terminal outcome yet.
    #[must_use]
    pub fn unresolved(&self) -> bool {
        self.end.is_none()
    }

    /// Whether a missing report should be recovered from this launch before a
    /// new session is started.
    #[must_use]
    pub fn recoverable(&self) -> bool {
        match &self.end {
            None => true,
            Some(end) => end.status == EndStatus::Ok,
        }
    }

    /// Whether this launch still occupies a concurrency slot.
    #[must_use]
    pub fn occupies_slot(&self) -> bool {
        self.unresolved()
    }
}

fn lock_file(folder: &Path) -> Result<File, String> {
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join(LOCK))
        .map_err(|error| error.to_string())?;
    file.lock().map_err(|error| error.to_string())?;
    Ok(file)
}

fn with_lock<T>(folder: &Path, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let file = lock_file(folder)?;
    let result = work();
    let _ = file.unlock();
    result
}

fn read_file(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(format!("{} could not be read: {error}", path.display())),
    }
}

pub(crate) fn read_ledger(folder: &Path) -> Result<String, String> {
    read_file(&folder.join(LEDGER))
}

fn append_unlocked(folder: &Path, line: &Value) -> Result<(), String> {
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let path = folder.join(LEDGER);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| error.to_string())?;
    writeln!(file, "{line}").map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())?;
    Ok(())
}

fn append(folder: &Path, line: &Value) -> Result<(), String> {
    with_lock(folder, || append_unlocked(folder, line))
}

/// Sessions reserved in the launch journal within the rolling 24 hours.
///
/// Future-dated reservations are counted conservatively: after a clock
/// rollback a charged launch must not become free until it also leaves the
/// rolling window. A launch recorded `unsent` never spent anything.
#[must_use]
pub fn recent_launches(log: &str, now: Timestamp) -> usize {
    let cutoff = now - 24.hours();
    let mut launches: Vec<(String, Timestamp)> = Vec::new();
    let mut unsent: BTreeSet<String> = BTreeSet::new();
    for line in log.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match value["event"].as_str() {
            Some("launch") => {
                let at = value["at"]
                    .as_str()
                    .and_then(|text| text.parse::<Timestamp>().ok());
                if let Some(at) = at {
                    let id = value["id"].as_str().unwrap_or_default().to_owned();
                    launches.push((id, at));
                }
            }
            Some("launch_end") if value["status"] == "unsent" => {
                if let Some(id) = value["id"].as_str() {
                    unsent.insert(id.to_owned());
                }
            }
            _ => {}
        }
    }
    launches
        .into_iter()
        .filter(|(id, at)| *at >= cutoff && !unsent.contains(id))
        .count()
}

/// Legacy session counts from the pre-ledger `reviews.jsonl` format. New lines
/// carry `"metered": true` and are accounted by the launch journal instead.
#[must_use]
pub fn legacy_sessions(log: &str, now: Timestamp) -> usize {
    let cutoff = now - 24.hours();
    let mut sessions = 0;
    for line in log.lines() {
        let value: Value = serde_json::from_str(line).unwrap_or_default();
        if value.get("metered") == Some(&Value::Bool(true)) {
            continue;
        }
        let at = value["at"]
            .as_str()
            .and_then(|at| at.parse::<Timestamp>().ok());
        if at.is_none_or(|at| at < cutoff) {
            continue;
        }
        if value["event"] == "start" {
            sessions += usize::from(value["checker"].as_bool().unwrap_or(true));
        } else if value["event"] == "end" {
            sessions += usize::try_from(value["specialists"].as_u64().unwrap_or(0)).unwrap_or(0);
        }
    }
    sessions
}

/// All sessions charged in the rolling 24 hours: durable launch reservations
/// plus any legacy log lines not yet migrated.
pub fn used_sessions(folder: &Path, log: &str, now: Timestamp) -> Result<usize, String> {
    let ledger = read_ledger(folder)?;
    Ok(recent_launches(&ledger, now) + legacy_sessions(log, now))
}

/// What one atomic reservation decided.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum ReserveOutcome {
    /// The launch was charged and its durable identity persisted.
    Launched(Launch),
    /// The rolling session allowance is exhausted.
    Limit,
    /// Every specialist slot for this pull request is held by unresolved work.
    Busy,
    /// `STOP` was present under the ledger lock.
    Stop,
}

/// Atomically charge and persist one launch identity before its native create.
///
/// The clock is read, charges counted and the launch recorded under one ledger
/// lock. `stop` is rechecked under that same lock so a wait on the lock cannot
/// reserve after `STOP` appeared.
///
/// # Errors
/// Says why the journal could not be read or written.
#[allow(clippy::too_many_arguments)]
pub fn reserve_checked(
    meter: &Meter,
    model: &Model,
    role: &Role,
    title: &str,
    prompt: &str,
    room: &str,
    workspace: &str,
    labels: &BTreeMap<String, String>,
    keyed: bool,
    stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> Result<ReserveOutcome, String> {
    with_lock(&meter.folder, || {
        if stop.is_some_and(|stop| stop()) {
            return Ok(ReserveOutcome::Stop);
        }
        let ledger = read_file(&meter.folder.join(LEDGER))?;
        let log = read_file(&meter.folder.join(LOG))?;
        let at = Timestamp::now();
        let used = recent_launches(&ledger, at) + legacy_sessions(&log, at);
        if used >= meter.limit {
            return Ok(ReserveOutcome::Limit);
        }
        if !role.checker {
            let states = parse(&ledger);
            if unresolved_specialists_for_pr(&states, &meter.repository, meter.number).len()
                >= meter.max_specialists
            {
                return Ok(ReserveOutcome::Busy);
            }
        }
        let launch = Launch {
            id: uuid::Uuid::now_v7().to_string(),
            request: uuid::Uuid::now_v7().to_string(),
            at,
            scope: meter.scope.clone(),
            attempt: meter.attempt.clone(),
            role: role.name.clone(),
            index: role.index,
            checker: role.checker,
            model: model.clone(),
            title: title.to_owned(),
            prompt: prompt.trim().to_owned(),
            room: room.to_owned(),
            repository: meter.repository.clone(),
            number: meter.number,
            head: meter.head.clone(),
            keyed,
            labels: labels.clone(),
            workspace: workspace.to_owned(),
        };
        let mut line = serde_json::to_value(&launch).map_err(|error| error.to_string())?;
        line["event"] = json!("launch");
        append_unlocked(&meter.folder, &line)?;
        Ok(ReserveOutcome::Launched(launch))
    })
}

/// Atomically charge and persist one launch identity before its native create.
///
/// `Ok(None)` means the rolling session allowance is exhausted and nothing was
/// reserved or charged. The clock is read under the ledger lock; the `at`
/// parameter is kept only for call compatibility with older callers.
///
/// # Errors
/// Says why the journal could not be read or written.
pub fn reserve(
    meter: &Meter,
    model: &Model,
    role: &Role,
    title: &str,
    room: &str,
    _at: Timestamp,
) -> Result<Option<Launch>, String> {
    let labels = BTreeMap::new();
    match reserve_checked(
        meter, model, role, title, "", room, "", &labels, false, None,
    )? {
        ReserveOutcome::Launched(launch) => Ok(Some(launch)),
        ReserveOutcome::Limit | ReserveOutcome::Busy | ReserveOutcome::Stop => Ok(None),
    }
}

/// Record the native session id once a launch is acknowledged or reconciled.
pub fn ack(folder: &Path, id: &str, agent: &str, room: &str, at: Timestamp) -> Result<(), String> {
    append(
        folder,
        &json!({"event": "launch_ack", "id": id, "agent": agent, "room": room, "at": at}),
    )
}

/// Persist a desk correction message before sending it, so a later recovery
/// can recognise an answer to that exact turn.
pub fn record_message(
    folder: &Path,
    id: &str,
    message_id: &str,
    text: &str,
    at: Timestamp,
) -> Result<(), String> {
    append(
        folder,
        &json!({
            "event": "launch_message",
            "id": id,
            "message_id": message_id,
            "text": text.trim(),
            "at": at,
        }),
    )
}

/// Record a launch's terminal outcome.
pub fn end(
    folder: &Path,
    id: &str,
    status: EndStatus,
    reason: &str,
    at: Timestamp,
) -> Result<(), String> {
    append(
        folder,
        &json!({"event": "launch_end", "id": id, "status": status, "reason": reason, "at": at}),
    )
}

/// Mark launched reports whose agent ids are now durably stored in a checkpoint
/// as consumed, so a later explicit review starts fresh sessions instead of
/// replaying those old reports.
pub fn consume_agents(
    folder: &Path,
    scope: &str,
    attempt: &str,
    agents: &[String],
    at: Timestamp,
) -> Result<(), String> {
    if agents.is_empty() {
        return Ok(());
    }
    consume_matching(folder, scope, Some(attempt), at, |state| {
        state
            .agent
            .as_deref()
            .is_some_and(|agent| agents.iter().any(|wanted| wanted == agent))
    })
}

/// Mark every recoverable launch of a completed review attempt as consumed.
pub fn consume_scope(
    folder: &Path,
    scope: &str,
    attempt: &str,
    at: Timestamp,
) -> Result<(), String> {
    consume_matching(folder, scope, Some(attempt), at, |_| true)
}

fn consume_matching(
    folder: &Path,
    scope: &str,
    attempt: Option<&str>,
    at: Timestamp,
    wanted: impl Fn(&State) -> bool,
) -> Result<(), String> {
    with_lock(folder, || {
        let log = read_file(&folder.join(LEDGER))?;
        for state in parse(&log) {
            if state.launch.scope != scope
                || attempt.is_some_and(|attempt| state.launch.attempt != attempt)
                || !wanted(&state)
                || !matches!(
                    &state.end,
                    None | Some(LaunchEnd {
                        status: EndStatus::Ok,
                        ..
                    })
                )
            {
                continue;
            }
            append_unlocked(
                folder,
                &json!({"event": "launch_end", "id": state.launch.id, "status": "consumed", "reason": "", "at": at}),
            )?;
        }
        Ok(())
    })
}

/// Parse the launch journal into merged records in creation order.
#[must_use]
pub fn parse(log: &str) -> Vec<State> {
    let mut states: Vec<State> = Vec::new();
    let mut by_id: BTreeMap<String, usize> = BTreeMap::new();
    for line in log.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match value["event"].as_str() {
            Some("launch") => {
                let Ok(launch) = serde_json::from_value::<Launch>(value) else {
                    continue;
                };
                if by_id.contains_key(&launch.id) {
                    continue;
                }
                by_id.insert(launch.id.clone(), states.len());
                states.push(State {
                    launch,
                    agent: None,
                    end: None,
                    messages: Vec::new(),
                });
            }
            Some("launch_ack") => {
                let Some(id) = value["id"].as_str() else {
                    continue;
                };
                let Some(index) = by_id.get(id).copied() else {
                    continue;
                };
                if let Some(agent) = value["agent"].as_str() {
                    states[index].agent = Some(agent.to_owned());
                }
                if let Some(room) = value["room"].as_str().filter(|room| !room.is_empty()) {
                    states[index].launch.room = room.to_owned();
                }
            }
            Some("launch_message") => {
                let Some(id) = value["id"].as_str() else {
                    continue;
                };
                let Some(index) = by_id.get(id).copied() else {
                    continue;
                };
                let (Some(message_id), Some(text)) = (
                    value["message_id"].as_str().filter(|id| !id.is_empty()),
                    value["text"].as_str(),
                ) else {
                    continue;
                };
                if !states[index]
                    .messages
                    .iter()
                    .any(|message| message.message_id == message_id)
                {
                    states[index].messages.push(Message {
                        message_id: message_id.to_owned(),
                        text: text.to_owned(),
                    });
                }
            }
            Some("launch_end") => {
                let Some(id) = value["id"].as_str() else {
                    continue;
                };
                let Some(index) = by_id.get(id).copied() else {
                    continue;
                };
                let Ok(status) = serde_json::from_value::<EndStatus>(value["status"].clone())
                else {
                    continue;
                };
                states[index].end = Some(LaunchEnd {
                    status,
                    reason: value["reason"].as_str().unwrap_or_default().to_owned(),
                });
            }
            _ => {}
        }
    }
    states
}

/// Read all merged launch records from the desk folder.
pub fn states(folder: &Path) -> Result<Vec<State>, String> {
    with_lock(folder, || {
        let log = read_file(&folder.join(LEDGER))?;
        Ok(parse(&log))
    })
}

/// Read one merged launch record by id.
pub fn state(folder: &Path, id: &str) -> Result<Option<State>, String> {
    Ok(states(folder)?
        .into_iter()
        .find(|state| state.launch.id == id))
}

/// Latest launch for one review attempt, scope and role.
pub fn latest(states: &[State], scope: &str, attempt: &str, role: &Role) -> Option<State> {
    states
        .iter()
        .rfind(|state| {
            state.launch.scope == scope
                && state.launch.attempt == attempt
                && state.launch.role == role.name
                && state.launch.index == role.index
        })
        .cloned()
}

/// Whether a review attempt already has an unresolved or recoverable launch for
/// this role.
pub fn has_recoverable(
    folder: &Path,
    scope: &str,
    attempt: &str,
    role: &Role,
) -> Result<Option<State>, String> {
    let states = states(folder)?;
    Ok(latest(&states, scope, attempt, role).filter(State::recoverable))
}

/// Whether any unresolved launches exist for a scope.
#[must_use]
pub fn unresolved_for_scope(states: &[State], scope: &str) -> Vec<State> {
    states
        .iter()
        .filter(|state| state.launch.scope == scope && state.unresolved())
        .cloned()
        .collect()
}

/// Every unresolved specialist reservation for one pull request, across the
/// current and all superseded review attempts.
#[must_use]
pub fn unresolved_specialists_for_pr(
    states: &[State],
    repository: &str,
    number: u64,
) -> Vec<State> {
    states
        .iter()
        .filter(|state| {
            !state.launch.checker
                && state.launch.repository == repository
                && state.launch.number == number
                && state.unresolved()
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::ToSpan;

    fn model() -> Model {
        Model {
            company: "c".to_owned(),
            provider: "claude".to_owned(),
            model: "m".to_owned(),
            effort: None,
        }
    }

    #[test]
    fn rolling_ledger_and_legacy_lines_share_one_budget() {
        let folder = tempfile::tempdir().unwrap();
        let now = Timestamp::now();
        let recent = now - 1.hour();
        let log = format!(
            "{{\"event\":\"start\",\"at\":\"{recent}\",\"checker\":true}}\n\
             {{\"event\":\"end\",\"at\":\"{recent}\",\"specialists\":2}}\n\
             {{\"event\":\"start\",\"at\":\"{recent}\",\"checker\":true,\"metered\":true}}\n"
        );
        assert_eq!(legacy_sessions(&log, now), 3);
        std::fs::write(folder.path().join(LOG), &log).unwrap();
        let meter = Meter {
            folder: folder.path().to_path_buf(),
            limit: 4,
            max_specialists: 2,
            scope: "scope".to_owned(),
            attempt: "attempt-1".to_owned(),
            repository: "owner/name".to_owned(),
            number: 1,
            base: "b".to_owned(),
            head: "h".to_owned(),
        };
        let launch = reserve(&meter, &model(), &Role::checker(), "REV A", "/room", now)
            .unwrap()
            .unwrap();
        assert!(
            reserve(&meter, &model(), &Role::checker(), "REV A", "/room", now)
                .unwrap()
                .is_none()
        );
        let ledger = read_ledger(folder.path()).unwrap();
        assert_eq!(recent_launches(&ledger, now), 1);
        assert_eq!(recent_launches(&ledger, now + 25.hours()), 0);

        ack(folder.path(), &launch.id, "agent", "/room", now).unwrap();
        end(folder.path(), &launch.id, EndStatus::Ok, "", now).unwrap();
        assert!(
            state(folder.path(), &launch.id)
                .unwrap()
                .unwrap()
                .recoverable()
        );
        end(folder.path(), &launch.id, EndStatus::Consumed, "", now).unwrap();
        assert!(
            !state(folder.path(), &launch.id)
                .unwrap()
                .unwrap()
                .recoverable()
        );
    }

    #[test]
    fn stop_set_while_waiting_for_the_ledger_prevents_reservation() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use std::time::Duration;

        let folder = tempfile::tempdir().unwrap();
        let meter = Meter {
            folder: folder.path().to_path_buf(),
            limit: 1,
            max_specialists: 2,
            scope: "scope".to_owned(),
            attempt: "attempt-1".to_owned(),
            repository: "owner/name".to_owned(),
            number: 1,
            base: "b".to_owned(),
            head: "h".to_owned(),
        };
        let held = lock_file(folder.path()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = Arc::clone(&stop);
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let labels = BTreeMap::new();
            started_tx.send(()).unwrap();
            let outcome = reserve_checked(
                &meter,
                &model(),
                &Role::checker(),
                "REV A",
                "",
                "/room",
                "w",
                &labels,
                true,
                Some(&|| stop_for_thread.load(Ordering::SeqCst)),
            );
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        stop.store(true, Ordering::SeqCst);
        drop(held);
        let outcome = done_rx.recv().unwrap().unwrap();
        handle.join().unwrap();
        assert!(matches!(outcome, ReserveOutcome::Stop), "{outcome:?}");
        assert_eq!(read_ledger(folder.path()).unwrap(), "");
    }

    #[test]
    fn future_dated_charges_count_and_unsent_launches_do_not() {
        let now = Timestamp::now();
        let future = now + 2.hours();
        let log = format!(
            "{{\"event\":\"launch\",\"id\":\"future\",\"at\":\"{future}\"}}\n\
             {{\"event\":\"launch\",\"id\":\"unsent\",\"at\":\"{future}\"}}\n\
             {{\"event\":\"launch_end\",\"id\":\"unsent\",\"status\":\"unsent\"}}\n\
             {{\"event\":\"start\",\"at\":\"{future}\"}}\n"
        );
        assert_eq!(recent_launches(&log, now), 1);
        assert_eq!(legacy_sessions(&log, now), 1);

        let folder = tempfile::tempdir().unwrap();
        let meter = Meter {
            folder: folder.path().to_path_buf(),
            limit: 1,
            max_specialists: 2,
            scope: "scope".to_owned(),
            attempt: "attempt-1".to_owned(),
            repository: "owner/name".to_owned(),
            number: 1,
            base: "b".to_owned(),
            head: "h".to_owned(),
        };
        std::fs::write(
            folder.path().join(LEDGER),
            format!("{{\"event\":\"launch\",\"id\":\"future\",\"at\":\"{future}\"}}\n"),
        )
        .unwrap();
        assert!(
            reserve(&meter, &model(), &Role::checker(), "REV A", "/room", now)
                .unwrap()
                .is_none(),
            "a future-dated charge must keep blocking after a clock rollback"
        );
        std::fs::write(
            folder.path().join(LEDGER),
            format!(
                "{{\"event\":\"launch\",\"id\":\"future\",\"at\":\"{future}\"}}\n\
                 {{\"event\":\"launch_end\",\"id\":\"future\",\"status\":\"unsent\"}}\n"
            ),
        )
        .unwrap();
        assert!(
            reserve(&meter, &model(), &Role::checker(), "REV A", "/room", now)
                .unwrap()
                .is_some(),
            "an unsent reservation releases its charge"
        );
    }

    fn launch_state(id: &str, scope: &str, attempt: &str, role: Role, unresolved: bool) -> State {
        let checker = role.checker;
        State {
            messages: Vec::new(),
            launch: Launch {
                id: id.to_owned(),
                request: format!("req-{id}"),
                at: Timestamp::now(),
                scope: scope.to_owned(),
                attempt: attempt.to_owned(),
                role: role.name,
                index: role.index,
                checker,
                model: model(),
                title: "REV".to_owned(),
                prompt: "prompt".to_owned(),
                room: "/room".to_owned(),
                repository: "owner/name".to_owned(),
                number: 1,
                head: "h".to_owned(),
                keyed: false,
                labels: BTreeMap::new(),
                workspace: "w".to_owned(),
            },
            agent: None,
            end: if unresolved {
                None
            } else {
                Some(LaunchEnd {
                    status: EndStatus::Failed,
                    reason: String::new(),
                })
            },
        }
    }

    #[test]
    fn attempt_scoped_lookup_and_consumption_never_reuse_an_earlier_attempt() {
        let folder = tempfile::tempdir().unwrap();
        let now = Timestamp::now();
        let meter = Meter {
            folder: folder.path().to_path_buf(),
            limit: 10,
            max_specialists: 2,
            scope: "scope".to_owned(),
            attempt: "attempt-1".to_owned(),
            repository: "owner/name".to_owned(),
            number: 1,
            base: "b".to_owned(),
            head: "h".to_owned(),
        };
        let launch = reserve(&meter, &model(), &Role::checker(), "REV A", "/room", now)
            .unwrap()
            .unwrap();
        ack(folder.path(), &launch.id, "agent-1", "/room", now).unwrap();
        end(folder.path(), &launch.id, EndStatus::Ok, "", now).unwrap();
        let states = states(folder.path()).unwrap();
        assert!(latest(&states, "scope", "attempt-1", &Role::checker()).is_some());
        assert!(latest(&states, "scope", "attempt-2", &Role::checker()).is_none());
        assert!(
            has_recoverable(folder.path(), "scope", "attempt-2", &Role::checker())
                .unwrap()
                .is_none()
        );
        consume_scope(folder.path(), "scope", "attempt-2", now).unwrap();
        assert!(
            has_recoverable(folder.path(), "scope", "attempt-1", &Role::checker())
                .unwrap()
                .is_some()
        );
        consume_scope(folder.path(), "scope", "attempt-1", now).unwrap();
        assert!(
            has_recoverable(folder.path(), "scope", "attempt-1", &Role::checker())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn unresolved_specialists_count_current_and_superseded_attempts_together() {
        let states = vec![
            launch_state(
                "current",
                "scope-current",
                "attempt-current",
                Role::specialist("REV SEC", 0),
                true,
            ),
            launch_state(
                "superseded",
                "scope-old",
                "attempt-old",
                Role::specialist("REV DB", 1),
                true,
            ),
            launch_state(
                "legacy",
                "scope-older",
                "",
                Role::specialist("REV API", 2),
                true,
            ),
            launch_state("checker", "scope-old", "attempt-old", Role::checker(), true),
            launch_state(
                "finished",
                "scope-old",
                "attempt-old",
                Role::specialist("REV SEC", 0),
                false,
            ),
        ];
        let unresolved = unresolved_specialists_for_pr(&states, "owner/name", 1);
        let ids: Vec<&str> = unresolved
            .iter()
            .map(|state| state.launch.id.as_str())
            .collect();
        assert_eq!(ids, ["current", "superseded", "legacy"]);
    }
}
