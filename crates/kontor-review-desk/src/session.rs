//! One reviewer, from the assignment to a checked report.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use kontor_runtime_paseo::client::{
    PASEO_DEFAULT_ENDPOINT, PaseoCommand, PaseoLiveTransport, PaseoRpc, PaseoTransport,
    ReviewCreate, ReviewCreateKeyed,
};
use kontor_runtime_paseo::wire::{
    PaseoAgent, PaseoAgentCreateAnswer, PaseoAgentCreated, PaseoAgentPage, PaseoAgentStatus,
    PaseoCreationSubscription, PaseoDirection, PaseoMessageAccepted, PaseoProjection,
    PaseoTimelineCursor, PaseoTimelineEntry, PaseoTimelineItem, PaseoTimelinePage, PaseoWorkspace,
    PaseoWorkspaceCreated, PaseoWorkspacePage, covers_window, expand_to_sequences,
};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use crate::launch::{self, EndStatus, Launch, Meter, Role};
use crate::settings::Model;

/// Why a tracked model attempt produced no report.
#[derive(Debug, Clone)]
pub enum AskError {
    /// This model could not answer; another configured model may be tried.
    Failed {
        /// The model that failed.
        model: Model,
        /// Why it failed.
        reason: String,
    },
    /// The rolling daily session allowance is exhausted.
    DailyLimit,
    /// `STOP` was present before dispatch.
    Stop,
    /// A prior launch for this role is still unconfirmed; its slot stays held
    /// until it is reconciled and no new session may start for it.
    Held(String),
}

enum Created {
    Agent(String),
    /// No session remains and cleanup is confirmed, or the daemon refused
    /// before any effect existed.
    Refused(String),
    /// The daemon proved this launch never created a native session.
    NoSession(String),
    /// The effect is unconfirmed; keep its charge and slot.
    Uncertain(String),
    /// The request was provably not written to Paseo.
    Unsent,
}

enum Reconcile {
    Agent(String),
    /// The daemon proved this launch never created a native session.
    NotCreated(String),
    /// A verified native session for this launch is already retired.
    Retired(String),
    Pending(String),
}

#[cfg(not(test))]
const POLL: Duration = Duration::from_secs(5);
#[cfg(test)]
const POLL: Duration = Duration::from_millis(5);
/// How often the room list is asked again while a created room is awaited.
const ROOM_POLL: Duration = Duration::from_secs(5);
/// How long an idle session may stay silent before it counts as failed.
const SILENCE: Duration = Duration::from_secs(90);
/// How many times in a row a question to Paseo may fail.
const PATIENCE: u32 = 4;
/// How long a room that got no answer may still appear in Paseo.
const ROOM_WAIT: Duration = Duration::from_secs(180);
/// The largest page of rooms Paseo returns.
const ROOM_PAGE: u32 = 200;
/// A bounded number of pages while looking for one room.
const MOST_ROOM_PAGES: usize = 64;
/// Why there is no report when the company refuses more work for now.
pub const LIMIT: &str = "usage limit reached";
/// The row Paseo adds when a session's connection is cut.
const CUT_MARKER: &str = "[System Error]";

enum Lookup {
    Room(String),
    Waiting,
    Refused(String),
}

/// One review room in Paseo: a workspace whose folder is the prepared room.
#[derive(Debug)]
pub struct Desk<'a> {
    paseo: &'a dyn PaseoTransport,
    workspace: String,
    room: PathBuf,
    timeout: Duration,
    /// Whether this connection advertises the keyed creation lifecycle.
    creation_lifecycle: bool,
}

/// The session a report came from, as Paseo reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    /// The native session id.
    pub agent: String,
    /// The route that really ran.
    pub model: Model,
    /// Whether the first answer had to be sent back.
    pub corrected: bool,
    /// Seconds from start to report.
    pub seconds: u64,
}

/// Talk to the Paseo server of this computer.
///
/// # Errors
/// Refuses an empty command or name.
pub fn paseo(command: &str, name: &str) -> Result<PaseoLiveTransport, String> {
    let host = SecretString::from("127.0.0.1:6767".to_owned());
    PaseoLiveTransport::new(command, host, PASEO_DEFAULT_ENDPOINT, name, 60)
        .map_err(|e| e.to_string())
}

fn id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn normalize_prompt(prompt: &str) -> &str {
    prompt.trim()
}

/// The user turns that belong to this desk launch: its original first prompt
/// and each correction message actually recorded before being sent.
#[derive(Debug, Clone, Default)]
struct DeskTurns {
    initial_id: Option<String>,
    initial_text: String,
    messages: Vec<launch::Message>,
    journal: Option<(PathBuf, String)>,
}

impl DeskTurns {
    fn tracked(folder: &Path, launch: &Launch, messages: &[launch::Message], prompt: &str) -> Self {
        Self {
            initial_id: Some(launch.request.clone()),
            initial_text: normalize_prompt(prompt).to_owned(),
            messages: messages.to_vec(),
            journal: Some((folder.to_path_buf(), launch.id.clone())),
        }
    }

    fn untracked(prompt: &str) -> Self {
        Self {
            initial_id: None,
            initial_text: normalize_prompt(prompt).to_owned(),
            messages: Vec::new(),
            journal: None,
        }
    }

    fn record(&mut self, message_id: &str, body: &str) -> Result<(), String> {
        if let Some((folder, launch_id)) = &self.journal {
            launch::record_message(folder, launch_id, message_id, body, Timestamp::now())?;
        }
        if !self
            .messages
            .iter()
            .any(|message| message.message_id == message_id)
        {
            self.messages.push(launch::Message {
                message_id: message_id.to_owned(),
                text: body.trim().to_owned(),
            });
        }
        Ok(())
    }

    fn allows(&self, item: &PaseoTimelineItem) -> bool {
        let Some(text) = item.text.as_deref().map(str::trim) else {
            return false;
        };
        let Some(initial_id) = self.initial_id.as_deref() else {
            // An untracked one-off desk session has no launch/journal/client
            // ids; correlate its turns by the exact prompt or recorded desk
            // correction text instead.
            return text == self.initial_text
                || self.messages.iter().any(|message| text == message.text);
        };
        let initial =
            item.client_message_id.as_deref() == Some(initial_id) && text == self.initial_text;
        initial
            || self.messages.iter().any(|message| {
                item.client_message_id.as_deref() == Some(message.message_id.as_str())
                    && text == message.text
            })
    }
}

/// The trailing assistant text in one user-turn segment, newer than `seen`.
fn segment_words(entries: &[PaseoTimelineEntry], seen: u64) -> Option<(String, u64)> {
    let mut parts: Vec<&str> = Vec::new();
    let mut last = seen;
    for entry in entries.iter().rev().filter(|e| e.seq_end > seen) {
        match entry.item.item_type.as_str() {
            "assistant_message" => {
                parts.push(entry.item.text.as_deref().unwrap_or(""));
                last = last.max(entry.seq_end);
            }
            "user_message" | "tool_call" => break,
            _ => {}
        }
    }
    parts.reverse();
    let text = parts.concat();
    (!text.trim().is_empty()).then_some((text, last))
}

/// Report text after the latest user turn this desk actually owns. Assistant
/// text after a later unrelated user turn is never selected.
fn report_words(page: &PaseoTimelinePage, turns: &DeskTurns, seen: u64) -> Option<(String, u64)> {
    let starts: Vec<usize> = page
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.item.item_type == "user_message")
        .map(|(index, _)| index)
        .collect();
    let mut found = None;
    for (position, &start) in starts.iter().enumerate() {
        let end = starts
            .get(position + 1)
            .copied()
            .unwrap_or(page.entries.len());
        if !turns.allows(&page.entries[start].item) {
            continue;
        }
        if let Some(words) = segment_words(&page.entries[start + 1..end], seen) {
            found = Some(words);
        }
    }
    found
}

/// A complete timeline read proved the first turn can never be usable for this
/// launch, rather than merely failing to read it right now.
fn permanently_unusable_turn(reason: &str) -> bool {
    matches!(
        reason,
        "the session has no first turn yet"
            | "the first turn does not carry this launch's prompt"
            | "another user turn precedes this launch's first turn"
            | "this launch's first turn is ambiguous"
    )
}

/// Bind a recovered launch to the exact normalized prompt of this
/// consultation. Historical or other-attempt launches are never silently
/// reused for different questions.
fn launch_prompt(launch: &Launch, fallback: &str) -> Result<String, String> {
    let stored = normalize_prompt(&launch.prompt);
    let current = normalize_prompt(fallback);
    let wanted = if current.is_empty() { stored } else { current };
    if wanted.is_empty() {
        return Err("the launch has no persisted prompt".to_owned());
    }
    if stored != wanted {
        return Err("the launch prompt does not match this consultation".to_owned());
    }
    Ok(wanted.to_owned())
}

impl<'a> Desk<'a> {
    /// Show the prepared room in Paseo. `timeout` limits one answer.
    ///
    /// # Errors
    /// Says why Paseo did not open the room.
    pub async fn open(
        paseo: &'a dyn PaseoTransport,
        project: &str,
        room: &Path,
        title: &str,
        timeout: Duration,
    ) -> Result<Self, String> {
        // The real path, so it can be compared with where a session starts.
        let room = room.canonicalize().map_err(|e| e.to_string())?;
        let mut desk = Desk {
            paseo,
            workspace: String::new(),
            room,
            timeout,
            creation_lifecycle: false,
        };
        let folder = desk.folder()?.to_owned();
        let request = PaseoRpc::review_room_create(id(), project, &folder, title);
        if let Ok(frame) = desk.paseo.request(&request).await {
            let created: PaseoWorkspaceCreated = frame
                .resolve(&request, "PaseoWorkspaceCreated")
                .map_err(|e| e.to_string())?;
            let workspace = created.workspace.ok_or_else(|| {
                created
                    .error
                    .unwrap_or_else(|| "no room was opened".to_owned())
            })?;
            if workspace.id.is_empty() {
                return Err("the room has no id".to_owned());
            }
            if !workspace.project_id.is_empty() && workspace.project_id != project {
                return Err(format!(
                    "the room belongs to another project: {}",
                    workspace.project_id
                ));
            }
            desk.workspace = workspace.id;
            return Ok(desk);
        }
        // No answer: Paseo may still have made the room. Look for it and never
        // create a second one for this folder.
        let deadline = Instant::now() + ROOM_WAIT;
        loop {
            match desk.lookup_room(project, &folder).await {
                Lookup::Room(id) => {
                    desk.workspace = id;
                    return Ok(desk);
                }
                Lookup::Refused(reason) => return Err(reason),
                Lookup::Waiting => {}
            }
            let now = Instant::now();
            if now >= deadline {
                return Err("the room did not appear for this folder in time".to_owned());
            }
            tokio::time::sleep(ROOM_POLL.min(deadline.saturating_duration_since(now))).await;
        }
    }

    async fn lookup_room(&self, project: &str, folder: &str) -> Lookup {
        let mut found: Vec<PaseoWorkspace> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MOST_ROOM_PAGES {
            let request = PaseoRpc::workspace_list(id(), project, ROOM_PAGE, cursor.as_deref());
            let frame = match self.paseo.request(&request).await {
                Ok(frame) => frame,
                Err(_) => return Lookup::Waiting,
            };
            let page: PaseoWorkspacePage = match frame.resolve(&request, "PaseoWorkspacePage") {
                Ok(page) => page,
                Err(error) => return Lookup::Refused(error.to_string()),
            };
            if page.error.is_some() {
                return Lookup::Refused("Paseo refused to list the rooms".to_owned());
            }
            for workspace in page.entries {
                if workspace.workspace_directory == folder
                    && found.iter().all(|seen| seen.id != workspace.id)
                {
                    found.push(workspace);
                }
            }
            let offered = page
                .page_info
                .next_cursor
                .as_deref()
                .is_some_and(|cursor| !cursor.is_empty());
            if page.page_info.has_more != offered {
                return Lookup::Refused("the room list is not complete".to_owned());
            }
            match page.page_info.next() {
                Some(next) => cursor = Some(next.to_owned()),
                None => {
                    if found.len() > 1 {
                        let ids: Vec<&str> = found
                            .iter()
                            .map(|workspace| workspace.id.as_str())
                            .collect();
                        return Lookup::Refused(format!(
                            "several rooms have this folder: {}",
                            ids.join(", ")
                        ));
                    }
                    if let Some(workspace) = found.into_iter().next() {
                        if workspace.project_id != project {
                            return Lookup::Refused(format!(
                                "the room for this folder belongs to another project: {}",
                                workspace.project_id
                            ));
                        }
                        if workspace.id.is_empty() {
                            return Lookup::Refused("the room has no id".to_owned());
                        }
                        return Lookup::Room(workspace.id);
                    }
                    return Lookup::Waiting;
                }
            }
        }
        Lookup::Refused("the room list is too long".to_owned())
    }

    /// The Paseo workspace of this room.
    #[must_use]
    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// Declare whether the connection advertises the keyed creation lifecycle.
    #[must_use]
    pub fn with_creation_lifecycle(mut self, enabled: bool) -> Self {
        self.creation_lifecycle = enabled;
        self
    }

    /// A desk view bound to one already-persisted launch, without opening a
    /// new room. Reconciliation and retirement only use the stored workspace,
    /// room and launch metadata.
    pub(crate) fn stored(
        paseo: &'a dyn PaseoTransport,
        launch: &Launch,
        timeout: Duration,
    ) -> Self {
        Self {
            paseo,
            workspace: launch.workspace.clone(),
            room: PathBuf::from(&launch.room),
            timeout,
            creation_lifecycle: true,
        }
    }

    /// Check whether a launch owned by the active attempt can make progress
    /// without sending a create or another prompt. A pending reconciliation or
    /// an unprovable session holds the whole pull request instead of taking a
    /// worker slot from unrelated pull requests.
    pub(crate) async fn check_owned_launch(
        &self,
        folder: &Path,
        state: &launch::State,
    ) -> Result<(), String> {
        if state
            .end
            .as_ref()
            .is_some_and(|end| end.status != EndStatus::Ok)
        {
            return Ok(());
        }
        let prompt = launch_prompt(&state.launch, "")?;
        let mut agent = state.agent.clone();
        if state.unresolved() && agent.is_none() {
            match self.reconcile_launch(&state.launch, &prompt).await {
                Ok(Reconcile::Agent(found)) => {
                    launch::ack(
                        folder,
                        &state.launch.id,
                        &found,
                        &state.launch.room,
                        Timestamp::now(),
                    )?;
                    agent = Some(found);
                }
                Ok(Reconcile::NotCreated(detail)) => {
                    launch::end(
                        folder,
                        &state.launch.id,
                        EndStatus::NotCreated,
                        &detail,
                        Timestamp::now(),
                    )?;
                    return Ok(());
                }
                Ok(Reconcile::Retired(detail)) => {
                    launch::end(
                        folder,
                        &state.launch.id,
                        EndStatus::Failed,
                        &detail,
                        Timestamp::now(),
                    )?;
                    return Ok(());
                }
                Ok(Reconcile::Pending(reason)) => {
                    return Err(format!(
                        "launch {} is still unconfirmed: {reason}",
                        state.launch.id
                    ));
                }
                Err(reason) => {
                    return Err(format!(
                        "launch {} could not be reconciled: {reason}",
                        state.launch.id
                    ));
                }
            }
        }
        let Some(agent) = agent else {
            return Err(format!("launch {} is still unconfirmed", state.launch.id));
        };
        let snapshot = self
            .fetch_agent_snapshot(&agent)
            .await
            .map_err(|reason| format!("launch {} is held: {reason}", state.launch.id))?;
        let parsed = self
            .verify_launch_metadata(&snapshot, &state.launch, &agent)
            .map_err(|reason| format!("launch {} is held: {reason}", state.launch.id))?;
        if parsed.is_archived() {
            // Leave an archived launch recoverable here so a same-attempt
            // resume can read any report it already earned before settling it.
            return Ok(());
        }
        self.first_turn_proved(&agent, Some(&state.launch.request), &prompt)
            .await
            .map(drop)
            .map_err(|reason| format!("launch {} is held: {reason}", state.launch.id))
    }

    /// Prove an earlier attempt's launch retired before a new attempt starts.
    /// A missing acknowledgement is reconciled through exact creation identity;
    /// a session is stopped only after full ownership proof, and the launch is
    /// terminal only after exact settled readback.
    pub(crate) async fn retire_owned_launch(
        &self,
        folder: &Path,
        state: &launch::State,
        reason: &str,
    ) -> Result<(), String> {
        if state
            .end
            .as_ref()
            .is_some_and(|end| end.status != EndStatus::Ok)
        {
            return Ok(());
        }
        let prompt = launch_prompt(&state.launch, "")?;
        let mut agent = state.agent.clone();
        if state.unresolved() && agent.is_none() {
            match self.reconcile_launch(&state.launch, &prompt).await {
                Ok(Reconcile::Agent(found)) => {
                    launch::ack(
                        folder,
                        &state.launch.id,
                        &found,
                        &state.launch.room,
                        Timestamp::now(),
                    )?;
                    agent = Some(found);
                }
                Ok(Reconcile::NotCreated(detail)) => {
                    launch::end(
                        folder,
                        &state.launch.id,
                        EndStatus::NotCreated,
                        &detail,
                        Timestamp::now(),
                    )?;
                    return Ok(());
                }
                Ok(Reconcile::Retired(_)) => {
                    launch::end(
                        folder,
                        &state.launch.id,
                        EndStatus::Stopped,
                        reason,
                        Timestamp::now(),
                    )?;
                    return Ok(());
                }
                Ok(Reconcile::Pending(detail)) => {
                    return Err(format!(
                        "launch {} is still unconfirmed: {detail}",
                        state.launch.id
                    ));
                }
                Err(detail) => {
                    return Err(format!(
                        "launch {} could not be reconciled: {detail}",
                        state.launch.id
                    ));
                }
            }
        }
        let Some(agent) = agent else {
            return Err(format!("launch {} is still unconfirmed", state.launch.id));
        };
        let snapshot = self.fetch_agent_snapshot(&agent).await.map_err(|detail| {
            format!(
                "launch {} cannot be proved retired: {detail}",
                state.launch.id
            )
        })?;
        let parsed = self
            .verify_launch_metadata(&snapshot, &state.launch, &agent)
            .map_err(|detail| {
                format!(
                    "launch {} cannot be proved owned: {detail}",
                    state.launch.id
                )
            })?;
        if parsed.is_archived() || matches!(parsed.status, PaseoAgentStatus::Closed) {
            launch::end(
                folder,
                &state.launch.id,
                EndStatus::Stopped,
                reason,
                Timestamp::now(),
            )?;
            return Ok(());
        }
        if self.stop_agent(&agent).await {
            launch::end(
                folder,
                &state.launch.id,
                EndStatus::Stopped,
                reason,
                Timestamp::now(),
            )?;
            Ok(())
        } else {
            Err(format!(
                "launch {} session {agent} could not be proved stopped",
                state.launch.id
            ))
        }
    }

    /// Reconcile one recoverable launch whose ownership record is gone. Only
    /// unambiguous durable proof settles it: a proven no-create, a verified
    /// retired native, or the native's own settled terminal state. An active
    /// or ambiguous session keeps the pull request held, including old unkeyed
    /// launches whose prompt cannot be proved.
    pub(crate) async fn settle_unowned_launch(
        &self,
        folder: &Path,
        state: &launch::State,
    ) -> Result<(), String> {
        if !state.recoverable() {
            return Ok(());
        }
        let prompt = match launch_prompt(&state.launch, "") {
            Ok(prompt) => prompt,
            Err(reason) => {
                return Err(format!(
                    "the review ownership record is missing while launch {} cannot be proved: {reason}",
                    state.launch.id
                ));
            }
        };
        let mut agent = state.agent.clone();
        if state.unresolved() && agent.is_none() {
            match self.reconcile_launch(&state.launch, &prompt).await {
                Ok(Reconcile::Agent(found)) => {
                    launch::ack(
                        folder,
                        &state.launch.id,
                        &found,
                        &state.launch.room,
                        Timestamp::now(),
                    )?;
                    agent = Some(found);
                }
                Ok(Reconcile::NotCreated(detail)) => {
                    launch::end(
                        folder,
                        &state.launch.id,
                        EndStatus::NotCreated,
                        &detail,
                        Timestamp::now(),
                    )?;
                    return Ok(());
                }
                Ok(Reconcile::Retired(detail)) => {
                    launch::end(
                        folder,
                        &state.launch.id,
                        EndStatus::Failed,
                        &detail,
                        Timestamp::now(),
                    )?;
                    return Ok(());
                }
                Ok(Reconcile::Pending(reason)) => {
                    return Err(format!(
                        "the review ownership record is missing while launch {} is still unconfirmed: {reason}",
                        state.launch.id
                    ));
                }
                Err(reason) => {
                    return Err(format!(
                        "the review ownership record is missing while launch {} could not be reconciled: {reason}",
                        state.launch.id
                    ));
                }
            }
        }
        let Some(agent) = agent else {
            return Err(format!(
                "the review ownership record is missing while launch {} is still active",
                state.launch.id
            ));
        };
        let snapshot = self.fetch_agent_snapshot(&agent).await.map_err(|reason| {
            format!(
                "the review ownership record is missing while launch {} is held: {reason}",
                state.launch.id
            )
        })?;
        let parsed = self
            .verify_launch_metadata(&snapshot, &state.launch, &agent)
            .map_err(|reason| {
                format!(
                    "the review ownership record is missing while launch {} is held: {reason}",
                    state.launch.id
                )
            })?;
        if parsed.is_archived() {
            launch::end(
                folder,
                &state.launch.id,
                EndStatus::Failed,
                "the session was archived",
                Timestamp::now(),
            )?;
            return Ok(());
        }
        if matches!(parsed.status, PaseoAgentStatus::Closed) {
            launch::end(
                folder,
                &state.launch.id,
                EndStatus::Stopped,
                "the session was closed",
                Timestamp::now(),
            )?;
            return Ok(());
        }
        Err(format!(
            "the review ownership record is missing while launch {} is still active",
            state.launch.id
        ))
    }

    fn folder(&self) -> Result<&str, String> {
        self.room
            .to_str()
            .ok_or("the room path is not text".to_owned())
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        request: PaseoRpc,
        subject: &'static str,
    ) -> Result<T, String> {
        let frame = self
            .paseo
            .request(&request)
            .await
            .map_err(|e| e.to_string())?;
        frame.resolve(&request, subject).map_err(|e| e.to_string())
    }

    /// [`Self::call`] for reads, which can be repeated without harm.
    async fn read<T: serde::de::DeserializeOwned>(
        &self,
        request: impl Fn() -> PaseoRpc,
        subject: &'static str,
    ) -> Result<T, String> {
        for _ in 1..PATIENCE {
            if let Ok(answer) = self.call(request(), subject).await {
                return Ok(answer);
            }
            tokio::time::sleep(POLL).await;
        }
        self.call(request(), subject).await
    }

    /// Start one session, wait for its answer and read it with `read`.
    ///
    /// A session that stops early or answers in the wrong form gets one more
    /// chance, with everything it has read. After that it has failed. A session
    /// the desk gives up on is told to stop. It stays readable in the room.
    ///
    /// # Errors
    /// Says why there is no report. The caller may try the next model.
    pub async fn ask<T>(
        &self,
        model: &Model,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
    ) -> Result<(T, Seat), String> {
        let started = Instant::now();
        let request = PaseoRpc::review_agent_create(ReviewCreate {
            request_id: id(),
            workspace_id: &self.workspace,
            room: self.folder()?,
            provider: &model.provider,
            model: &model.model,
            effort: model.effort.as_deref(),
            title,
            labels,
            prompt,
        })
        .map_err(|e| e.to_string())?;
        let limits = request.message["config"]["providerOptions"].clone();
        let created: Value = self
            .call(request, "PaseoAgentCreated")
            .await
            .map_err(|e| format!("{e}. A session may still run in {}", self.workspace))?;
        let answer: PaseoAgentCreated =
            serde_json::from_value(created.clone()).map_err(|e| e.to_string())?;
        let agent = match answer.created() {
            Some(agent) => agent.id.clone(),
            None => {
                // Paseo may name a session it could not clean up itself.
                if let Some(id) = &answer.agent_id {
                    let _ = self.stop_agent(id).await;
                }
                return Err(answer
                    .error
                    .unwrap_or("the session was not created".to_owned()));
            }
        };
        let checked = check_session(&created["agent"], model, &self.room, &limits, false);
        let result = match checked {
            Ok(_) => match self.first_turn_proved(&agent, None, prompt).await {
                Ok(epoch) => {
                    let mut turns = DeskTurns::untracked(prompt);
                    self.converse(
                        &agent, model, &limits, prompt, read, &self.room, &epoch, started,
                        &mut turns,
                    )
                    .await
                }
                Err(reason) => Err(reason),
            },
            Err(reason) => Err(reason),
        };
        match result {
            Ok((report, corrected)) => {
                let seat = Seat {
                    agent,
                    model: model.clone(),
                    corrected,
                    seconds: started.elapsed().as_secs(),
                };
                Ok((report, seat))
            }
            Err(reason) => {
                if self.stop_agent(&agent).await {
                    Err(reason)
                } else {
                    Err(format!(
                        "{reason}. Session {agent} could not be stopped and may still run"
                    ))
                }
            }
        }
    }

    fn create_request(
        &self,
        model: &Model,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        request_id: &str,
        launch: Option<&Launch>,
    ) -> Result<(PaseoRpc, Value), String> {
        let prompt = normalize_prompt(prompt);
        let mut labels = labels.clone();
        if let Some(launch) = launch {
            labels.insert(launch::LABEL.to_owned(), launch.id.clone());
            if launch.keyed {
                let request = PaseoRpc::review_agent_create_keyed(ReviewCreateKeyed {
                    request_id: request_id.to_owned(),
                    launch_id: &launch.id,
                    client_message_id: request_id,
                    workspace_id: &self.workspace,
                    room: self.folder()?,
                    provider: &model.provider,
                    model: &model.model,
                    effort: model.effort.as_deref(),
                    title,
                    labels: &labels,
                    prompt,
                })
                .map_err(|e| e.to_string())?;
                let limits = request.message["config"]["providerOptions"].clone();
                return Ok((request, limits));
            }
        }
        let mut request = PaseoRpc::review_agent_create(ReviewCreate {
            request_id: request_id.to_owned(),
            workspace_id: &self.workspace,
            room: self.folder()?,
            provider: &model.provider,
            model: &model.model,
            effort: model.effort.as_deref(),
            title,
            labels: &labels,
            prompt,
        })
        .map_err(|e| e.to_string())?;
        request.message["clientMessageId"] = serde_json::json!(request_id);
        let limits = request.message["config"]["providerOptions"].clone();
        Ok((request, limits))
    }

    fn expected_labels(&self, launch: &Launch) -> BTreeMap<String, String> {
        let mut labels = launch.labels.clone();
        labels.insert(launch::LABEL.to_owned(), launch.id.clone());
        labels
    }

    /// Read one exact native id without retrying for long enough to hide a
    /// still-active stopped session.
    async fn fetch_exact_agent(&self, agent: &str) -> Result<PaseoAgent, String> {
        let mut last = "Paseo did not return the session".to_owned();
        for _ in 0..PATIENCE {
            match self
                .call::<Value>(PaseoRpc::agent_fetch(id(), agent), "PaseoAgentAnswer")
                .await
            {
                Ok(now) if !now["agent"].is_null() => {
                    let parsed: PaseoAgent = serde_json::from_value(now["agent"].clone())
                        .map_err(|_| "Paseo did not describe the session".to_owned())?;
                    if parsed.id != agent {
                        return Err("Paseo described another session".to_owned());
                    }
                    return Ok(parsed);
                }
                Ok(_) => return Err(format!("Paseo did not return session {agent}")),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    /// Stop one exact native session and prove from an exact-id readback that
    /// its runtime settled. A zero CLI exit is not enough: Paseo 0.22.4 treats
    /// a stop while initializing or idle as a successful no-op.
    async fn stop_agent(&self, agent: &str) -> bool {
        for _ in 0..5 {
            if !matches!(
                self.paseo.run(&PaseoCommand::agent_stop(agent)).await,
                Ok(stopped) if stopped.status == 0
            ) {
                return false;
            }
            let Ok(snapshot) = self.fetch_exact_agent(agent).await else {
                return false;
            };
            if snapshot.is_archived() {
                return true;
            }
            match snapshot.status {
                PaseoAgentStatus::Closed | PaseoAgentStatus::Idle => return true,
                PaseoAgentStatus::Running => tokio::task::yield_now().await,
                PaseoAgentStatus::Initializing => tokio::time::sleep(POLL).await,
                PaseoAgentStatus::Error | PaseoAgentStatus::Unknown => return false,
            }
        }
        false
    }

    async fn stop_session(&self, agent: &str, reason: String) -> (String, bool) {
        if self.stop_agent(agent).await {
            (reason, true)
        } else {
            (
                format!("{reason}. Session {agent} could not be stopped and may still run"),
                false,
            )
        }
    }

    /// Prove that this snapshot is the native session this launch owns.
    ///
    /// Ownership needs the exact native id the caller is holding, the expected
    /// workspace and title, this launch's full label set, and no retirement.
    /// Model, limits and cwd are safety checks, not ownership proof; a session
    /// that fails only those still belongs to this launch and may be stopped.
    fn verify_launch_metadata(
        &self,
        snapshot: &Value,
        launch: &Launch,
        native: &str,
    ) -> Result<PaseoAgent, String> {
        let agent: PaseoAgent = serde_json::from_value(snapshot.clone())
            .map_err(|_| "Paseo did not describe the session".to_owned())?;
        if agent.id != native {
            return Err("the session has another native id".to_owned());
        }
        if launch.keyed && agent.id != launch.id {
            return Err("the session has another native id".to_owned());
        }
        let expected_workspace = if launch.workspace.is_empty() {
            self.workspace.as_str()
        } else {
            launch.workspace.as_str()
        };
        if agent.workspace_id.as_deref() != Some(expected_workspace) {
            return Err("the session is in another workspace".to_owned());
        }
        if agent.title.as_deref() != Some(launch.title.as_str()) {
            return Err("the session has another title".to_owned());
        }
        if !agent.matches_labels(&self.expected_labels(launch)) {
            return Err("the session does not carry this launch's labels".to_owned());
        }
        Ok(agent)
    }

    fn verify_launch_ownership(
        &self,
        snapshot: &Value,
        launch: &Launch,
        native: &str,
    ) -> Result<PaseoAgent, String> {
        let agent = self.verify_launch_metadata(snapshot, launch, native)?;
        if agent.is_archived() {
            return Err("the session is archived".to_owned());
        }
        Ok(agent)
    }

    fn verify_launch_agent(
        &self,
        snapshot: &Value,
        launch: &Launch,
        limits: &Value,
        started: bool,
        native: &str,
    ) -> Result<(), String> {
        self.verify_launch_ownership(snapshot, launch, native)?;
        let room = if launch.room.is_empty() {
            self.room.as_path()
        } else {
            Path::new(&launch.room)
        };
        check_session(snapshot, &launch.model, room, limits, started).map(drop)
    }

    /// Verify an answer already produced by a terminal native, including one
    /// that Paseo has archived. No new message is ever sent on this path.
    fn verify_launch_answer(
        &self,
        snapshot: &Value,
        launch: &Launch,
        limits: &Value,
        started: bool,
        native: &str,
    ) -> Result<(), String> {
        self.verify_launch_metadata(snapshot, launch, native)?;
        let room = if launch.room.is_empty() {
            self.room.as_path()
        } else {
            Path::new(&launch.room)
        };
        check_session(snapshot, &launch.model, room, limits, started).map(drop)
    }

    async fn first_turn_proved(
        &self,
        agent: &str,
        client_message_id: Option<&str>,
        prompt: &str,
    ) -> Result<String, String> {
        let expected_prompt = normalize_prompt(prompt);
        let mut before: Option<PaseoTimelineCursor> = None;
        let mut epoch: Option<String> = None;
        let mut turns: Vec<(bool, bool)> = Vec::new();
        let mut used_cursors: std::collections::BTreeSet<(String, u64)> =
            std::collections::BTreeSet::new();
        let mut complete = false;
        for _ in 0..64 {
            let direction = if before.is_some() {
                PaseoDirection::Before
            } else {
                PaseoDirection::Tail
            };
            let cursor = before.clone();
            let page: PaseoTimelinePage = self
                .read(
                    || {
                        PaseoRpc::timeline_fetch(
                            id(),
                            agent,
                            PaseoProjection::Canonical,
                            direction,
                            cursor.as_ref(),
                            100,
                        )
                    },
                    "PaseoTimelinePage",
                )
                .await?;
            if page.agent_id != agent
                || page.direction != direction
                || page.gap
                || page.reset
                || page.stale_cursor
                || page.error.is_some()
                || page.epoch.is_empty()
            {
                return Err("the timeline could not be read completely".to_owned());
            }
            match &epoch {
                None => epoch = Some(page.epoch.clone()),
                Some(fixed) if *fixed == page.epoch => {}
                Some(_) => return Err("the timeline epoch changed while reading".to_owned()),
            }
            if before.is_none() && page.has_newer {
                return Err("the timeline was not read from its newest end".to_owned());
            }
            if page.entries.is_empty() {
                if before.is_some() || page.has_older {
                    return Err("the timeline could not be read completely".to_owned());
                }
                complete = true;
                break;
            }
            let Some(start) = page.start_cursor.as_ref() else {
                return Err("the timeline has no start cursor".to_owned());
            };
            let Some(end) = page.end_cursor.as_ref() else {
                return Err("the timeline has no end cursor".to_owned());
            };
            if start.epoch != page.epoch || end.epoch != page.epoch {
                return Err("the timeline cursor belongs to another epoch".to_owned());
            }
            let max_end = page
                .entries
                .iter()
                .map(|entry| entry.seq_end)
                .max()
                .unwrap_or(start.seq);
            let window_end = match &cursor {
                None => max_end,
                Some(requested) => {
                    if requested.epoch != page.epoch {
                        return Err(
                            "the timeline requested cursor belongs to another epoch".to_owned()
                        );
                    }
                    requested
                        .seq
                        .checked_sub(1)
                        .ok_or_else(|| "the timeline has a gap between pages".to_owned())?
                }
            };
            let first = page
                .entries
                .first()
                .ok_or_else(|| "the timeline could not be read completely".to_owned())?;
            let last = page
                .entries
                .last()
                .ok_or_else(|| "the timeline could not be read completely".to_owned())?;
            if page.entries.iter().any(|entry| {
                entry.seq_start == 0
                    || entry.seq_start > entry.seq_end
                    || entry.seq_end > window_end
                    || entry.source_seq_ranges.iter().any(|range| {
                        range.start_seq < entry.seq_start
                            || range.start_seq > range.end_seq
                            || range.end_seq > entry.seq_end
                    })
            }) || start.seq != first.seq_start
                || end.seq != window_end
            {
                return Err("the timeline cursors do not match its entries".to_owned());
            }
            if let Some(requested) = &cursor
                && window_end.checked_add(1) != Some(requested.seq)
            {
                return Err("the timeline has a gap between pages".to_owned());
            }
            let entries: Vec<_> = match page.projection {
                PaseoProjection::Canonical => {
                    if page.entries.iter().any(|entry| !entry.is_single_sequence())
                        || page
                            .entries
                            .windows(2)
                            .any(|pair| pair[0].seq_end.checked_add(1) != Some(pair[1].seq_start))
                        || last.seq_end != window_end
                    {
                        return Err("the timeline is not canonical".to_owned());
                    }
                    page.entries.to_vec()
                }
                PaseoProjection::Projected => {
                    if page
                        .entries
                        .windows(2)
                        .any(|pair| pair[0].seq_start >= pair[1].seq_start)
                    {
                        return Err("the timeline could not be read completely".to_owned());
                    }
                    let lo = first.seq_start;
                    let hi = window_end;
                    let expanded = expand_to_sequences(&page.entries, lo, hi)
                        .map_err(|_| "the timeline could not be read completely".to_owned())?;
                    if !covers_window(&expanded, lo, hi) {
                        return Err("the timeline could not be read completely".to_owned());
                    }
                    expanded.into_values().collect()
                }
            };
            let mut page_turns: Vec<(bool, bool)> = entries
                .iter()
                .filter(|entry| entry.item.item_type == "user_message")
                .map(|entry| {
                    (
                        client_message_id.is_none_or(|client_message_id| {
                            entry.item.client_message_id.as_deref() == Some(client_message_id)
                        }),
                        entry.item.text.as_deref() == Some(expected_prompt),
                    )
                })
                .collect();
            page_turns.extend(turns);
            turns = page_turns;
            if page.has_older {
                let Some(start) = page.start_cursor.clone() else {
                    return Err("the timeline has no older-page cursor".to_owned());
                };
                if start.epoch != page.epoch {
                    return Err("the timeline cursor belongs to another epoch".to_owned());
                }
                if let Some(previous) = &cursor
                    && start.epoch == previous.epoch
                    && start.seq >= previous.seq
                {
                    return Err("the timeline cursor did not move older".to_owned());
                }
                if !used_cursors.insert((start.epoch.clone(), start.seq)) {
                    return Err("the timeline repeated an older-page cursor".to_owned());
                }
                before = Some(start);
            } else {
                complete = true;
                break;
            }
        }
        if !complete {
            return Err("the timeline scan was too long".to_owned());
        }
        let originals = turns.iter().filter(|(original, _)| *original).count();
        match (originals, turns.first()) {
            (1, Some((true, true))) => epoch
                .filter(|epoch| !epoch.is_empty())
                .ok_or_else(|| "the timeline has no epoch".to_owned()),
            (0, _) => Err("the session has no first turn yet".to_owned()),
            (1, Some((true, false))) => {
                Err("the first turn does not carry this launch's prompt".to_owned())
            }
            (1, _) => Err("another user turn precedes this launch's first turn".to_owned()),
            _ => Err("this launch's first turn is ambiguous".to_owned()),
        }
    }

    async fn send_tracked_create(
        &self,
        request: &PaseoRpc,
        launch: &Launch,
        model: &Model,
        limits: &Value,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Created {
        let _ = model;
        let may_dispatch = || !stop.is_some_and(|stop| stop());
        let frame = match self
            .paseo
            .request_before_dispatch(request, &may_dispatch)
            .await
        {
            Ok(Some(frame)) => frame,
            Ok(None) => return Created::Unsent,
            Err(error) => return Created::Uncertain(error.to_string()),
        };
        if request.response_type == "agent.create.response" {
            let raw: Value = match frame.resolve(request, "PaseoAgentCreateAnswer") {
                Ok(value) => value,
                Err(error) => return Created::Uncertain(error.to_string()),
            };
            let answer: PaseoAgentCreateAnswer = match serde_json::from_value(raw.clone()) {
                Ok(answer) => answer,
                Err(error) => return Created::Uncertain(error.to_string()),
            };
            if let Some(creation) = &answer.creation {
                if creation.kind != "agent" || creation.idempotency_key != launch.id {
                    return Created::Uncertain(
                        "the keyed create record belongs to another key or kind".to_owned(),
                    );
                }
                if creation.terminal_no_create() {
                    if creation
                        .agent_id
                        .as_deref()
                        .is_some_and(|reserved| reserved != launch.id)
                    {
                        return Created::Uncertain(
                            "the failed create names another reserved native".to_owned(),
                        );
                    }
                    if answer.agent.is_some() {
                        return Created::Uncertain(
                            "the keyed create named an agent beside a failed record".to_owned(),
                        );
                    }
                    return Created::NoSession(
                        creation
                            .error
                            .clone()
                            .or_else(|| answer.error.clone())
                            .unwrap_or_else(|| {
                                "the keyed create failed without a session".to_owned()
                            }),
                    );
                }
                if answer.error.is_some()
                    || creation.error.is_some()
                    || creation.outcome_unknown
                    || creation.phase == "failed"
                {
                    return Created::Uncertain(
                        creation
                            .error
                            .clone()
                            .or_else(|| answer.error.clone())
                            .unwrap_or_else(|| {
                                "the keyed create reported a failed or unconfirmed outcome"
                                    .to_owned()
                            }),
                    );
                }
                let Some(named) = creation.completed_agent_id() else {
                    return Created::Uncertain(
                        "the keyed create has no completed, agreed native yet".to_owned(),
                    );
                };
                if named != launch.id {
                    return Created::Uncertain("the keyed create named another native".to_owned());
                }
                if answer.agent.as_ref().is_some_and(|agent| agent.id != named) {
                    return Created::Uncertain(
                        "the returned agent disagrees with the keyed create record".to_owned(),
                    );
                }
            } else if let Some(error) = answer.error {
                return Created::Uncertain(error);
            }
            let agent_id = if let Some(agent) = &answer.agent {
                agent.id.clone()
            } else if let Some(creation) = &answer.creation {
                match creation.completed_agent_id() {
                    Some(agent) => agent.to_owned(),
                    None => return Created::Uncertain("the keyed create has no native".to_owned()),
                }
            } else {
                return Created::Uncertain("the keyed create did not name a native".to_owned());
            };
            if agent_id != launch.id {
                // The response named a different native identity. Never send
                // a stop to it; hold the launch instead.
                return Created::Uncertain("the keyed create named another native".to_owned());
            }
            let snapshot = if answer.agent.is_some() {
                raw["agent"].clone()
            } else {
                match self.fetch_agent_snapshot(&agent_id).await {
                    Ok(snapshot) => snapshot,
                    Err(reason) => return Created::Uncertain(reason),
                }
            };
            return match self.verify_launch_agent(&snapshot, launch, limits, false, &agent_id) {
                Ok(()) => Created::Agent(agent_id),
                Err(reason) => {
                    if self
                        .verify_launch_ownership(&snapshot, launch, &agent_id)
                        .is_ok()
                        && self.stop_agent(&agent_id).await
                    {
                        Created::Refused(format!("{reason}. Session {agent_id} stopped"))
                    } else {
                        Created::Uncertain(format!(
                            "{reason}. Session {agent_id} could not be confirmed stopped"
                        ))
                    }
                }
            };
        }
        let raw: Value = match frame.resolve(request, "PaseoAgentCreated") {
            Ok(value) => value,
            Err(error) => return Created::Uncertain(error.to_string()),
        };
        let answer: PaseoAgentCreated = match serde_json::from_value(raw.clone()) {
            Ok(answer) => answer,
            Err(error) => return Created::Uncertain(error.to_string()),
        };
        if let Some(agent) = answer.created() {
            if answer.error.is_some() {
                return Created::Uncertain(
                    "the create answered agent_created beside an error".to_owned(),
                );
            }
            let agent_id = agent.id.clone();
            if let Err(reason) =
                self.verify_launch_agent(&raw["agent"], launch, limits, false, &agent_id)
            {
                if self
                    .verify_launch_ownership(&raw["agent"], launch, &agent_id)
                    .is_ok()
                    && self.stop_agent(&agent_id).await
                {
                    return Created::Refused(format!("{reason}. Session {agent_id} stopped"));
                }
                return Created::Uncertain(format!(
                    "{reason}. Session {agent_id} could not be confirmed stopped"
                ));
            }
            return Created::Agent(agent_id);
        }
        if let Some(id) = &answer.agent_id {
            let snapshot = match self.fetch_agent_snapshot(id).await {
                Ok(snapshot) => snapshot,
                Err(reason) => return Created::Uncertain(reason),
            };
            if self.verify_launch_ownership(&snapshot, launch, id).is_err() {
                return Created::Uncertain(
                    "the unconfirmed create named a session this launch does not own".to_owned(),
                );
            }
            if self.stop_agent(id).await {
                return Created::Refused(
                    answer
                        .error
                        .unwrap_or_else(|| "the session was not created".to_owned()),
                );
            }
            return Created::Uncertain(format!(
                "Session {id} could not be stopped and may still run"
            ));
        }
        Created::Refused(
            answer
                .error
                .unwrap_or_else(|| "the session was not created".to_owned()),
        )
    }

    async fn reconcile_labels(&self, launch: &Launch) -> Result<Option<String>, String> {
        let mut labels = BTreeMap::new();
        labels.insert(launch::LABEL.to_owned(), launch.id.clone());
        let mut cursor: Option<String> = None;
        let mut cursors = std::collections::BTreeSet::new();
        let mut found: Vec<String> = Vec::new();
        let mut complete = false;
        for _ in 0..64 {
            let request = PaseoRpc::agent_list(id(), &labels, true, 200, cursor.as_deref());
            let page: PaseoAgentPage = self
                .call(request, "PaseoAgentPage")
                .await
                .map_err(|error| format!("Paseo could not list sessions: {error}"))?;
            if page.error.is_some() {
                return Err("Paseo refused to list sessions".to_owned());
            }
            for entry in page.entries {
                let agent = entry.agent;
                if agent.id.is_empty() {
                    continue;
                }
                if agent
                    .labels
                    .get(launch::LABEL)
                    .is_some_and(|label| label == &launch.id)
                    && !found.contains(&agent.id)
                {
                    found.push(agent.id);
                }
            }
            let offered = page
                .page_info
                .next_cursor
                .as_deref()
                .is_some_and(|next| !next.is_empty());
            if page.page_info.has_more != offered {
                return Err("Paseo's session list is not complete".to_owned());
            }
            match page.page_info.next() {
                Some(next) => {
                    if !cursors.insert(next.to_owned()) {
                        return Err("Paseo repeated a session list cursor".to_owned());
                    }
                    cursor = Some(next.to_owned());
                }
                None => {
                    complete = true;
                    break;
                }
            }
        }
        if !complete {
            return Err("Paseo's session list is too long".to_owned());
        }
        match found.len() {
            0 => Ok(None),
            1 => Ok(found.into_iter().next()),
            _ => Err("several Paseo sessions carry one launch identity".to_owned()),
        }
    }

    async fn judge_registered_native(
        &self,
        snapshot: Value,
        launch: &Launch,
        prompt: &str,
    ) -> Result<Reconcile, String> {
        let parsed = match self.verify_launch_metadata(&snapshot, launch, &launch.id) {
            Ok(agent) => agent,
            Err(reason) => return Ok(Reconcile::Pending(reason)),
        };
        let (_, limits) = self.create_request(
            &launch.model,
            &launch.title,
            &launch.labels,
            prompt,
            &launch.request,
            Some(launch),
        )?;
        if parsed.is_archived() {
            // An archived exact native is terminal, but its earned report may
            // only be temporarily unreadable. Keep the launch recoverable on
            // any incomplete timeline read; retire it only after a complete
            // read proves there is no usable report.
            if let Err(reason) =
                self.verify_launch_answer(&snapshot, launch, &limits, true, &launch.id)
            {
                return Ok(Reconcile::Retired(format!(
                    "the session was archived: {reason}"
                )));
            }
            return match self
                .first_turn_proved(&launch.id, Some(&launch.request), prompt)
                .await
            {
                Ok(_epoch) => Ok(Reconcile::Agent(launch.id.clone())),
                Err(reason) if permanently_unusable_turn(&reason) => Ok(Reconcile::Retired(
                    format!("the archived session has no usable first turn: {reason}"),
                )),
                Err(reason) => Ok(Reconcile::Pending(format!(
                    "the archived report could not be read yet: {reason}"
                ))),
            };
        }
        if let Err(reason) = self.verify_launch_agent(&snapshot, launch, &limits, true, &launch.id)
        {
            return Ok(Reconcile::Pending(reason));
        }
        match self
            .first_turn_proved(&launch.id, Some(&launch.request), prompt)
            .await
        {
            Ok(_epoch) => Ok(Reconcile::Agent(launch.id.clone())),
            Err(reason)
                if matches!(parsed.status, PaseoAgentStatus::Closed)
                    && permanently_unusable_turn(&reason) =>
            {
                Ok(Reconcile::Retired("the session was closed".to_owned()))
            }
            Err(reason) => Ok(Reconcile::Pending(reason)),
        }
    }

    async fn reconcile_registered_native(
        &self,
        launch: &Launch,
        prompt: &str,
    ) -> Result<Option<Reconcile>, String> {
        let now: Value = match self
            .call::<Value>(PaseoRpc::agent_fetch(id(), &launch.id), "PaseoAgentAnswer")
            .await
        {
            Ok(now) if !now["agent"].is_null() => now["agent"].clone(),
            _ => return Ok(None),
        };
        Ok(Some(
            self.judge_registered_native(now, launch, prompt).await?,
        ))
    }

    /// On an unavailable creation journal, only an archived exact reserved
    /// native is independent terminal proof. A live or unproven native still
    /// holds rather than letting a new attempt supersede it.
    async fn reconcile_archived_native(
        &self,
        launch: &Launch,
        prompt: &str,
    ) -> Result<Option<Reconcile>, String> {
        let now: Value = match self
            .call::<Value>(PaseoRpc::agent_fetch(id(), &launch.id), "PaseoAgentAnswer")
            .await
        {
            Ok(now) if !now["agent"].is_null() => now["agent"].clone(),
            _ => return Ok(None),
        };
        let Ok(parsed) = self.verify_launch_metadata(&now, launch, &launch.id) else {
            return Ok(None);
        };
        if !parsed.is_archived() {
            return Ok(None);
        }
        Ok(Some(
            self.judge_registered_native(now, launch, prompt).await?,
        ))
    }

    async fn reconcile_launch(&self, launch: &Launch, prompt: &str) -> Result<Reconcile, String> {
        let prompt = launch_prompt(launch, prompt)?;
        if !launch.keyed {
            return match self.reconcile_labels(launch).await? {
                Some(agent) => Ok(Reconcile::Agent(agent)),
                None => Ok(Reconcile::Pending(
                    "no Paseo session carries this launch identity".to_owned(),
                )),
            };
        }
        let request = || PaseoRpc::creation_subscribe(id(), &launch.id);
        let value: Value = match self.read(request, "PaseoCreationSubscription").await {
            Ok(value) => value,
            Err(error) => {
                // An archived exact reserved native carries independent
                // terminal proof before reporting that the journal itself is
                // unavailable.
                if let Some(outcome) = self.reconcile_archived_native(launch, &prompt).await? {
                    return Ok(outcome);
                }
                return Err(format!(
                    "Paseo could not read the creation journal: {error}"
                ));
            }
        };
        let answer: PaseoCreationSubscription =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        if let Some(error) = answer.error {
            if let Some(outcome) = self.reconcile_archived_native(launch, &prompt).await? {
                return Ok(outcome);
            }
            return Ok(Reconcile::Pending(format!(
                "the creation journal refused the read: {error}"
            )));
        }
        let Some(snapshot) = answer.snapshot else {
            if let Some(outcome) = self.reconcile_registered_native(launch, &prompt).await? {
                return Ok(outcome);
            }
            return Ok(Reconcile::Pending(
                "the creation journal has no record for this launch yet".to_owned(),
            ));
        };
        if snapshot.kind != "agent" || snapshot.idempotency_key != launch.id {
            return Ok(Reconcile::Pending(
                "the creation journal record belongs to another key or kind".to_owned(),
            ));
        }
        if snapshot.terminal_no_create() {
            if snapshot
                .agent_id
                .as_deref()
                .is_some_and(|reserved| reserved != launch.id)
            {
                return Ok(Reconcile::Pending(
                    "the failed creation names another reserved native".to_owned(),
                ));
            }
            return Ok(Reconcile::NotCreated(snapshot.error.unwrap_or_else(|| {
                "the creation failed without a session".to_owned()
            })));
        }
        if let Some(agent_id) = snapshot.completed_agent_id() {
            if agent_id != launch.id {
                return Ok(Reconcile::Pending(
                    "the completed creation names another native".to_owned(),
                ));
            }
            let snapshot = match self.fetch_agent_snapshot(agent_id).await {
                Ok(snapshot) => snapshot,
                Err(reason) => return Ok(Reconcile::Pending(reason)),
            };
            return self
                .judge_registered_native(snapshot, launch, &prompt)
                .await;
        }
        if let Some(outcome) = self.reconcile_registered_native(launch, &prompt).await? {
            return Ok(outcome);
        }
        Ok(Reconcile::Pending(
            snapshot
                .error
                .or_else(|| {
                    (snapshot.phase == "failed" || snapshot.outcome_unknown)
                        .then(|| format!("the creation journal reports phase {}", snapshot.phase))
                })
                .unwrap_or_else(|| "the creation is not completed yet".to_owned()),
        ))
    }

    async fn fetch_agent_snapshot(&self, agent: &str) -> Result<Value, String> {
        let now: Value = self
            .read(|| PaseoRpc::agent_fetch(id(), agent), "PaseoAgentAnswer")
            .await?;
        if now["agent"].is_null() {
            return Err(format!("Paseo did not return session {agent}"));
        }
        Ok(now["agent"].clone())
    }

    #[allow(clippy::too_many_arguments)]
    async fn converse_agent<T>(
        &self,
        agent: &str,
        model: &Model,
        limits: &Value,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
        started: Instant,
        room: &Path,
        epoch: &String,
        turns: &mut DeskTurns,
    ) -> Result<(T, Seat), (String, bool)> {
        let result = self
            .converse(
                agent, model, limits, prompt, read, room, epoch, started, turns,
            )
            .await;
        match result {
            Ok((report, corrected)) => Ok((
                report,
                Seat {
                    agent: agent.to_owned(),
                    model: model.clone(),
                    corrected,
                    seconds: started.elapsed().as_secs(),
                },
            )),
            Err(reason) if reason.starts_with("the report page") => Err((reason, false)),
            Err(reason) => Err(self.stop_session(agent, reason).await),
        }
    }

    /// Read an already earned report without sending any new message.
    #[allow(clippy::too_many_arguments)]
    fn verify_report_page(
        &self,
        page: &PaseoTimelinePage,
        agent: &str,
        expected_epoch: Option<&String>,
    ) -> Result<(), String> {
        if page.agent_id != agent
            || page.projection != PaseoProjection::Projected
            || page.direction != PaseoDirection::Tail
            || page.has_newer
            || page.gap
            || page.reset
            || page.stale_cursor
            || page.error.is_some()
        {
            return Err("the report page does not belong to this session".to_owned());
        }
        if page.epoch.is_empty() || expected_epoch.is_some_and(|epoch| epoch != &page.epoch) {
            return Err("the report page epoch is not trustworthy".to_owned());
        }
        if page
            .entries
            .windows(2)
            .any(|pair| pair[0].seq_end > pair[1].seq_start)
        {
            return Err("the report page entries are not ordered".to_owned());
        }
        if let Some(start) = &page.start_cursor
            && (start.epoch != page.epoch
                || page
                    .entries
                    .first()
                    .is_some_and(|first| first.seq_start != start.seq))
        {
            return Err("the report page start cursor does not match its entries".to_owned());
        }
        if let Some(end) = &page.end_cursor
            && (end.epoch != page.epoch
                || page
                    .entries
                    .last()
                    .is_some_and(|last| last.seq_end != end.seq))
        {
            return Err("the report page end cursor does not match its entries".to_owned());
        }
        if let (Some(first), Some(last)) = (page.entries.first(), page.entries.last()) {
            let expanded = expand_to_sequences(&page.entries, first.seq_start, last.seq_end)
                .map_err(|_| "the report page entries are not complete".to_owned())?;
            if !covers_window(&expanded, first.seq_start, last.seq_end) {
                return Err("the report page entries are not complete".to_owned());
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn earned_report<T>(
        &self,
        launch: &Launch,
        limits: &Value,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
        agent: &str,
        started: Instant,
        turns: &DeskTurns,
    ) -> Result<Option<(T, Seat)>, String> {
        let snapshot = self.fetch_agent_snapshot(agent).await?;
        let Ok(owner) = self.verify_launch_metadata(&snapshot, launch, agent) else {
            return Ok(None);
        };
        if self
            .verify_launch_answer(&snapshot, launch, limits, true, agent)
            .is_err()
        {
            return Ok(None);
        }
        if matches!(
            owner.status,
            PaseoAgentStatus::Running | PaseoAgentStatus::Initializing
        ) {
            return Ok(None);
        }
        let epoch = match self
            .first_turn_proved(agent, Some(&launch.request), prompt)
            .await
        {
            Ok(epoch) => epoch,
            Err(reason) if reason == "the session has no first turn yet" => return Ok(None),
            Err(reason) => return Err(reason),
        };
        let page: PaseoTimelinePage = self
            .read(
                || {
                    PaseoRpc::timeline_fetch(
                        id(),
                        agent,
                        PaseoProjection::Projected,
                        PaseoDirection::Tail,
                        None,
                        40,
                    )
                },
                "PaseoTimelinePage",
            )
            .await?;
        self.verify_report_page(&page, agent, Some(&epoch))?;
        let Some((text, _)) = report_words(&page, turns, 0) else {
            return Ok(None);
        };
        let Ok(report) = read(&text) else {
            return Ok(None);
        };
        Ok(Some((
            report,
            Seat {
                agent: agent.to_owned(),
                model: launch.model.clone(),
                corrected: false,
                seconds: started.elapsed().as_secs(),
            },
        )))
    }

    #[allow(clippy::too_many_arguments)]
    async fn recover_agent<T>(
        &self,
        launch: &Launch,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String> + Copy,
        agent: &str,
        started: Instant,
        turns: &mut DeskTurns,
    ) -> Result<(T, Seat), (String, bool)> {
        let prompt = launch_prompt(launch, prompt).map_err(|reason| (reason, false))?;
        let (_, limits) = self
            .create_request(
                &launch.model,
                title,
                labels,
                &prompt,
                &launch.request,
                Some(launch),
            )
            .map_err(|reason| (reason, false))?;
        let snapshot = self
            .fetch_agent_snapshot(agent)
            .await
            .map_err(|reason| (reason, false))?;
        let room = if launch.room.is_empty() {
            self.room.as_path()
        } else {
            Path::new(&launch.room)
        };
        if let Ok(owner) = self.verify_launch_metadata(&snapshot, launch, agent)
            && owner.is_archived()
        {
            return match self
                .earned_report(launch, &limits, &prompt, read, agent, started, turns)
                .await
            {
                Ok(Some(found)) => Ok(found),
                Ok(None) => Err(("the session was archived".to_owned(), true)),
                Err(reason) => Err((reason, false)),
            };
        }
        if let Err(reason) = self.verify_launch_agent(&snapshot, launch, &limits, true, agent) {
            if self
                .verify_launch_ownership(&snapshot, launch, agent)
                .is_err()
            {
                return Err((reason, false));
            }
            let (reason, released) = self.stop_session(agent, reason).await;
            return Err((reason, released));
        }
        let epoch = self
            .first_turn_proved(agent, Some(&launch.request), &prompt)
            .await
            .map_err(|reason| (reason, false))?;
        self.converse_agent(
            agent,
            &launch.model,
            &limits,
            &prompt,
            read,
            started,
            room,
            &epoch,
            turns,
        )
        .await
    }

    async fn finish_recovered<T>(
        &self,
        meter: &Meter,
        state: &launch::State,
        result: Result<(T, Seat), (String, bool)>,
    ) -> Result<Option<Result<(T, Seat), AskError>>, String> {
        match result {
            Ok((report, seat)) => {
                if state.unresolved() {
                    launch::end(
                        &meter.folder,
                        &state.launch.id,
                        EndStatus::Ok,
                        "",
                        Timestamp::now(),
                    )?;
                }
                Ok(Some(Ok((report, seat))))
            }
            Err((reason, released)) => {
                if released {
                    if (state.unresolved()
                        || state
                            .end
                            .as_ref()
                            .is_some_and(|end| end.status == EndStatus::Ok))
                        && let Err(end) = launch::end(
                            &meter.folder,
                            &state.launch.id,
                            EndStatus::Failed,
                            &reason,
                            Timestamp::now(),
                        )
                    {
                        return Ok(Some(Err(AskError::Held(format!(
                            "launch {} could not be marked failed: {end}",
                            state.launch.id
                        )))));
                    }
                    Ok(Some(Err(AskError::Failed {
                        model: state.launch.model.clone(),
                        reason,
                    })))
                } else {
                    Ok(Some(Err(AskError::Held(format!(
                        "launch {} is held: {reason}",
                        state.launch.id
                    )))))
                }
            }
        }
    }

    /// Reconcile or recover an existing launch for this role before any new
    /// native create can be sent.
    ///
    /// # Errors
    /// Says why the durable launch journal could not be read or updated.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn resume_launch<T, F>(
        &self,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        read: F,
        meter: &Meter,
        role: &Role,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<Option<Result<(T, Seat), AskError>>, String>
    where
        F: Fn(&str) -> Result<T, String> + Copy,
    {
        if stop.is_some_and(|stop| stop()) {
            return Ok(Some(Err(AskError::Stop)));
        }
        let current_room = self.folder()?.to_owned();
        let states = launch::states(&meter.folder)?;
        let Some(mut state) = launch::latest(&states, &meter.scope, &meter.attempt, role) else {
            return Ok(None);
        };
        if !state.recoverable() {
            return Ok(None);
        }
        let started = Instant::now();
        let prompt = match launch_prompt(&state.launch, prompt) {
            Ok(prompt) => prompt,
            Err(reason) => {
                return Ok(Some(Err(AskError::Held(format!(
                    "launch {} is held: {reason}",
                    state.launch.id
                )))));
            }
        };
        let mut turns = DeskTurns::tracked(&meter.folder, &state.launch, &state.messages, &prompt);
        let result = if let Some(agent) = state.agent.clone() {
            if state.launch.room.is_empty() {
                state.launch.room = current_room;
            }
            self.recover_agent(
                &state.launch,
                title,
                labels,
                &prompt,
                read,
                &agent,
                started,
                &mut turns,
            )
            .await
        } else {
            match self.reconcile_launch(&state.launch, &prompt).await {
                Ok(Reconcile::Agent(agent)) => {
                    if state.launch.room.is_empty() {
                        state.launch.room = current_room.clone();
                    }
                    if let Err(reason) = launch::ack(
                        &meter.folder,
                        &state.launch.id,
                        &agent,
                        &state.launch.room,
                        Timestamp::now(),
                    ) {
                        return Ok(Some(Err(AskError::Held(format!(
                            "launch {} could not record session {agent}: {reason}",
                            state.launch.id
                        )))));
                    }
                    if stop.is_some_and(|stop| stop()) {
                        return Ok(Some(Err(AskError::Stop)));
                    }
                    self.recover_agent(
                        &state.launch,
                        title,
                        labels,
                        &prompt,
                        read,
                        &agent,
                        started,
                        &mut turns,
                    )
                    .await
                }
                Ok(Reconcile::NotCreated(reason)) => {
                    if let Err(end) = launch::end(
                        &meter.folder,
                        &state.launch.id,
                        EndStatus::NotCreated,
                        &reason,
                        Timestamp::now(),
                    ) {
                        return Ok(Some(Err(AskError::Held(format!(
                            "launch {} could not be marked not created: {end}",
                            state.launch.id
                        )))));
                    }
                    return Ok(Some(Err(AskError::Failed {
                        model: state.launch.model.clone(),
                        reason,
                    })));
                }
                Ok(Reconcile::Retired(reason)) => {
                    if let Err(end) = launch::end(
                        &meter.folder,
                        &state.launch.id,
                        EndStatus::Failed,
                        &reason,
                        Timestamp::now(),
                    ) {
                        return Ok(Some(Err(AskError::Held(format!(
                            "launch {} could not be marked retired: {end}",
                            state.launch.id
                        )))));
                    }
                    return Ok(Some(Err(AskError::Failed {
                        model: state.launch.model.clone(),
                        reason,
                    })));
                }
                Ok(Reconcile::Pending(reason)) => {
                    return Ok(Some(Err(AskError::Held(format!(
                        "launch {} is still unconfirmed: {reason}",
                        state.launch.id
                    )))));
                }
                Err(reason) => {
                    return Ok(Some(Err(AskError::Held(format!(
                        "launch {} could not be reconciled: {reason}",
                        state.launch.id
                    )))));
                }
            }
        };
        self.finish_recovered(meter, &state, result).await
    }

    /// Run one fresh tracked model attempt, charging and persisting its launch
    /// identity before the native create.
    ///
    /// # Errors
    /// Says whether another model may be tried, the daily limit is exhausted,
    /// `STOP` was seen, or a slot is still held by an unconfirmed launch.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn ask_tracked<T, F>(
        &self,
        model: &Model,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        read: F,
        meter: &Meter,
        role: &Role,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<(T, Seat), AskError>
    where
        F: Fn(&str) -> Result<T, String> + Copy,
    {
        if stop.is_some_and(|stop| stop()) {
            return Err(AskError::Stop);
        }
        let started = Instant::now();
        let prompt = normalize_prompt(prompt).to_owned();
        let current_room = self
            .folder()
            .map_err(|reason| AskError::Failed {
                model: model.clone(),
                reason,
            })?
            .to_owned();
        let launch = match launch::reserve_checked(
            meter,
            model,
            role,
            title,
            &prompt,
            &current_room,
            &self.workspace,
            labels,
            self.creation_lifecycle,
            stop,
        )
        .map_err(|reason| {
            AskError::Held(format!(
                "the launch journal could not record a session: {reason}"
            ))
        })? {
            launch::ReserveOutcome::Launched(launch) => launch,
            launch::ReserveOutcome::Limit => return Err(AskError::DailyLimit),
            launch::ReserveOutcome::Busy => {
                return Err(AskError::Held(
                    "all specialist slots are held by unresolved launches".to_owned(),
                ));
            }
            launch::ReserveOutcome::Stop => return Err(AskError::Stop),
        };
        let mut turns = DeskTurns::tracked(&meter.folder, &launch, &[], &prompt);
        let (request, limits) = match self.create_request(
            model,
            title,
            labels,
            &prompt,
            &launch.request,
            Some(&launch),
        ) {
            Ok(prepared) => prepared,
            Err(reason) => {
                if let Err(end) = launch::end(
                    &meter.folder,
                    &launch.id,
                    EndStatus::Failed,
                    &reason,
                    Timestamp::now(),
                ) {
                    return Err(AskError::Held(format!(
                        "launch {} could not be marked failed: {end}",
                        launch.id
                    )));
                }
                return Err(AskError::Failed {
                    model: model.clone(),
                    reason,
                });
            }
        };
        match self
            .send_tracked_create(&request, &launch, model, &limits, stop)
            .await
        {
            Created::Unsent => {
                if let Err(end) = launch::end(
                    &meter.folder,
                    &launch.id,
                    EndStatus::Unsent,
                    "STOP before dispatch",
                    Timestamp::now(),
                ) {
                    return Err(AskError::Held(format!(
                        "launch {} could not be marked unsent: {end}",
                        launch.id
                    )));
                }
                Err(AskError::Stop)
            }
            Created::Agent(agent) => {
                if let Err(reason) = launch::ack(
                    &meter.folder,
                    &launch.id,
                    &agent,
                    &current_room,
                    Timestamp::now(),
                ) {
                    return Err(AskError::Held(format!(
                        "session {agent} was created but its acknowledgement could not be recorded: {reason}"
                    )));
                }
                if stop.is_some_and(|stop| stop()) {
                    // Retain the acknowledged launch and read any already
                    // earned valid report before releasing the role. No new
                    // message is dispatched while stopping.
                    match self
                        .earned_report(&launch, &limits, &prompt, read, &agent, started, &turns)
                        .await
                    {
                        Ok(Some((report, seat))) => {
                            if let Err(reason) = launch::end(
                                &meter.folder,
                                &launch.id,
                                EndStatus::Ok,
                                "",
                                Timestamp::now(),
                            ) {
                                return Err(AskError::Held(format!(
                                    "the report was read but its launch end could not be recorded: {reason}"
                                )));
                            }
                            return Ok((report, seat));
                        }
                        Err(reason) => {
                            return Err(AskError::Held(format!(
                                "launch {} has a report that could not be read after STOP: {reason}",
                                launch.id
                            )));
                        }
                        Ok(None) => {}
                    }
                    let owned = match self.fetch_agent_snapshot(&agent).await {
                        Ok(snapshot) => self
                            .verify_launch_ownership(&snapshot, &launch, &agent)
                            .is_ok(),
                        Err(_) => false,
                    };
                    if owned && self.stop_agent(&agent).await {
                        // The stop readback can settle after the session
                        // produced its answer. Read the final timeline once
                        // more before making this launch unrecoverable.
                        match self
                            .earned_report(&launch, &limits, &prompt, read, &agent, started, &turns)
                            .await
                        {
                            Ok(Some((report, seat))) => {
                                if let Err(reason) = launch::end(
                                    &meter.folder,
                                    &launch.id,
                                    EndStatus::Ok,
                                    "",
                                    Timestamp::now(),
                                ) {
                                    return Err(AskError::Held(format!(
                                        "the report was read after STOP but its launch end could not be recorded: {reason}"
                                    )));
                                }
                                return Ok((report, seat));
                            }
                            Err(reason) => {
                                return Err(AskError::Held(format!(
                                    "launch {} has a report that could not be read after STOP: {reason}",
                                    launch.id
                                )));
                            }
                            Ok(None) => {}
                        }
                        if let Err(end) = launch::end(
                            &meter.folder,
                            &launch.id,
                            EndStatus::Stopped,
                            "STOP after create",
                            Timestamp::now(),
                        ) {
                            return Err(AskError::Held(format!(
                                "launch {} could not be marked stopped: {end}",
                                launch.id
                            )));
                        }
                        return Err(AskError::Stop);
                    }
                    return Err(AskError::Held(format!(
                        "launch {} created session {agent} but its ownership or stop after STOP was not confirmed",
                        launch.id
                    )));
                }
                let epoch = match self
                    .first_turn_proved(&agent, Some(&launch.request), &prompt)
                    .await
                {
                    Ok(epoch) => epoch,
                    Err(reason) => {
                        return Err(AskError::Held(format!(
                            "launch {} is held: {reason}",
                            launch.id
                        )));
                    }
                };
                match self
                    .converse_agent(
                        &agent, model, &limits, &prompt, read, started, &self.room, &epoch,
                        &mut turns,
                    )
                    .await
                {
                    Ok((report, seat)) => {
                        if let Err(reason) = launch::end(
                            &meter.folder,
                            &launch.id,
                            EndStatus::Ok,
                            "",
                            Timestamp::now(),
                        ) {
                            return Err(AskError::Held(format!(
                                "the report was read but its launch end could not be recorded: {reason}"
                            )));
                        }
                        Ok((report, seat))
                    }
                    Err((reason, released)) => {
                        if !released {
                            return Err(AskError::Held(format!(
                                "launch {} is held: {reason}",
                                launch.id
                            )));
                        }
                        if let Err(end) = launch::end(
                            &meter.folder,
                            &launch.id,
                            EndStatus::Failed,
                            &reason,
                            Timestamp::now(),
                        ) {
                            return Err(AskError::Held(format!(
                                "launch {} could not be marked failed: {end}",
                                launch.id
                            )));
                        }
                        Err(AskError::Failed {
                            model: model.clone(),
                            reason,
                        })
                    }
                }
            }
            Created::Refused(reason) => {
                if let Err(end) = launch::end(
                    &meter.folder,
                    &launch.id,
                    EndStatus::Failed,
                    &reason,
                    Timestamp::now(),
                ) {
                    return Err(AskError::Held(format!(
                        "launch {} could not be marked failed: {end}",
                        launch.id
                    )));
                }
                Err(AskError::Failed {
                    model: model.clone(),
                    reason,
                })
            }
            Created::NoSession(reason) => {
                if let Err(end) = launch::end(
                    &meter.folder,
                    &launch.id,
                    EndStatus::NotCreated,
                    &reason,
                    Timestamp::now(),
                ) {
                    return Err(AskError::Held(format!(
                        "launch {} could not be marked not created: {end}",
                        launch.id
                    )));
                }
                Err(AskError::Failed {
                    model: model.clone(),
                    reason,
                })
            }
            Created::Uncertain(reason) => Err(AskError::Held(format!(
                "launch {} was not confirmed: {reason}",
                launch.id
            ))),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn converse<T>(
        &self,
        agent: &str,
        model: &Model,
        limits: &Value,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
        room: &Path,
        epoch: &String,
        started: Instant,
        turns: &mut DeskTurns,
    ) -> Result<(T, bool), String> {
        const MOST_CUTS: usize = 5;
        let deadline = started + self.timeout;
        let mut seen = 0;
        let mut corrected = false;
        let mut cuts = 0;
        loop {
            let text = self
                .answer(agent, model, limits, &mut seen, started, room, epoch, turns)
                .await?;
            let problem = match text.as_deref().map_or_else(
                || Err("the session stopped before it answered".to_owned()),
                &read,
            ) {
                Ok(report) => return Ok((report, corrected)),
                Err(problem) => problem,
            };
            // A refusal is one short sentence. Asking again changes nothing.
            if text.as_deref().is_some_and(refuses) {
                return Err(LIMIT.to_owned());
            }
            let cut = text.as_deref().is_none_or(|text| text.contains(CUT_MARKER));
            let body = if cut {
                cuts += 1;
                if cuts > MOST_CUTS {
                    return Err("the connection was cut".to_owned());
                }
                let left = deadline.saturating_duration_since(Instant::now());
                let wait = Duration::from_secs(30).min(left);
                if wait.is_zero() {
                    return Err("the session took too long".to_owned());
                }
                tokio::time::sleep(wait).await;
                if Instant::now() >= deadline {
                    return Err("the session took too long".to_owned());
                }
                "The connection was cut. Go on where you stopped, and finish with the complete answer in the form you were asked for.".to_owned()
            } else {
                if corrected {
                    return Err(problem);
                }
                corrected = true;
                // A long session shortens its own memory and loses the requested form.
                format!(
                    "The desk has no usable answer from you: {problem}. Finish the review if you had not, then answer with the complete JSON object and nothing else. These were your instructions:\n\n{prompt}"
                )
            };
            let left = deadline.saturating_duration_since(Instant::now());
            let message_id = id();
            turns.record(&message_id, &body)?;
            let accepted: PaseoMessageAccepted = match tokio::time::timeout(
                left,
                self.call(
                    PaseoRpc::send_message(id(), agent, &message_id, &body),
                    "PaseoMessageAccepted",
                ),
            )
            .await
            {
                Ok(result) => result?,
                Err(_) => return Err("the session took too long".to_owned()),
            };
            if !accepted.accepted {
                return Err("the session did not take the correction".to_owned());
            }
        }
    }

    /// Wait until the session rests, and return what it said after `seen`.
    /// `None` means it stopped without an answer, for example because the
    /// connection to its provider was lost.
    #[allow(clippy::too_many_arguments)]
    async fn answer(
        &self,
        agent: &str,
        model: &Model,
        limits: &Value,
        seen: &mut u64,
        started: Instant,
        room: &Path,
        epoch: &String,
        turns: &DeskTurns,
    ) -> Result<Option<String>, String> {
        let mut resting_since = None;
        while started.elapsed() < self.timeout {
            let left = self.timeout.saturating_sub(started.elapsed());
            tokio::time::sleep(POLL.min(left)).await;
            if started.elapsed() >= self.timeout {
                return Err("the session took too long".to_owned());
            }
            let now: Value = self
                .read(|| PaseoRpc::agent_fetch(id(), agent), "PaseoAgentAnswer")
                .await?;
            let status = check_session(&now["agent"], model, room, limits, true)?;
            if matches!(
                status,
                PaseoAgentStatus::Running | PaseoAgentStatus::Initializing
            ) {
                resting_since = None;
                continue;
            }
            let page: PaseoTimelinePage = self
                .read(
                    || {
                        PaseoRpc::timeline_fetch(
                            id(),
                            agent,
                            PaseoProjection::Projected,
                            PaseoDirection::Tail,
                            None,
                            40,
                        )
                    },
                    "PaseoTimelinePage",
                )
                .await?;
            self.verify_report_page(&page, agent, Some(epoch))?;
            if let Some((text, last)) = report_words(&page, turns, *seen) {
                *seen = last;
                return Ok(Some(text));
            }
            if resting_since.get_or_insert_with(Instant::now).elapsed() > SILENCE {
                return Ok(None);
            }
        }
        Err("the session took too long".to_owned())
    }

    /// Reconcile unresolved specialist launches from superseded scopes for the
    /// same pull request and release a slot only after ownership proof and a
    /// settled terminal readback. Their old answers are never reused for new
    /// inputs.
    pub(crate) async fn retire_superseded(
        &self,
        folder: &Path,
        repository: &str,
        number: u64,
        current_scope: &str,
        stop: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<(), String> {
        let states = launch::states(folder)?;
        for state in states {
            if !state.unresolved()
                || state.launch.checker
                || state.launch.repository != repository
                || state.launch.number != number
                || state.launch.scope == current_scope
            {
                continue;
            }
            if stop.is_some_and(|stop| stop()) {
                break;
            }
            let mut agent = state.agent.clone();
            if agent.is_none() {
                let prompt = match launch_prompt(&state.launch, "") {
                    Ok(prompt) => prompt,
                    Err(reason) => {
                        return Err(format!("launch {} is held: {reason}", state.launch.id));
                    }
                };
                match self.reconcile_launch(&state.launch, &prompt).await {
                    Ok(Reconcile::Agent(found)) => {
                        launch::ack(
                            folder,
                            &state.launch.id,
                            &found,
                            &state.launch.room,
                            Timestamp::now(),
                        )?;
                        agent = Some(found);
                    }
                    Ok(Reconcile::NotCreated(reason)) => {
                        launch::end(
                            folder,
                            &state.launch.id,
                            EndStatus::NotCreated,
                            &reason,
                            Timestamp::now(),
                        )?;
                        continue;
                    }
                    Ok(Reconcile::Retired(reason)) => {
                        launch::end(
                            folder,
                            &state.launch.id,
                            EndStatus::Stopped,
                            &reason,
                            Timestamp::now(),
                        )?;
                        continue;
                    }
                    _ => continue,
                }
            }
            let Some(agent) = agent else {
                continue;
            };
            let Ok(snapshot) = self.fetch_agent_snapshot(&agent).await else {
                continue;
            };
            let Ok(parsed) = self.verify_launch_ownership(&snapshot, &state.launch, &agent) else {
                continue;
            };
            let reason = "the review inputs were superseded before this launch finished";
            match parsed.status {
                PaseoAgentStatus::Closed => {
                    launch::end(
                        folder,
                        &state.launch.id,
                        EndStatus::Failed,
                        reason,
                        Timestamp::now(),
                    )?;
                }
                PaseoAgentStatus::Running
                | PaseoAgentStatus::Initializing
                | PaseoAgentStatus::Idle
                | PaseoAgentStatus::Error => {
                    if self.stop_agent(&agent).await {
                        launch::end(
                            folder,
                            &state.launch.id,
                            EndStatus::Stopped,
                            reason,
                            Timestamp::now(),
                        )?;
                    }
                }
                PaseoAgentStatus::Unknown => {}
            }
        }
        Ok(())
    }
}

/// Refuse a session on another model than the one that was chosen, and one that
/// may do or read more than it should. Returns its status.
///
/// `model` in the snapshot is only the request. Which model runs is reported
/// apart, and once the session has `started` it must be there.
fn check_session(
    snapshot: &Value,
    model: &Model,
    room: &Path,
    limits: &Value,
    started: bool,
) -> Result<PaseoAgentStatus, String> {
    let agent: PaseoAgent = serde_json::from_value(snapshot.clone())
        .map_err(|_| "Paseo did not describe the session".to_owned())?;
    let running = snapshot
        .pointer("/runtimeInfo/model")
        .and_then(Value::as_str);
    let resting = !matches!(
        agent.status,
        PaseoAgentStatus::Running | PaseoAgentStatus::Initializing
    );
    if agent.provider != model.provider
        || agent.model != model.model
        || running.map_or(started && resting, |running| running != model.model)
    {
        return Err(format!(
            "the session ran on {}/{}",
            agent.provider,
            running.unwrap_or("an unknown model")
        ));
    }
    if snapshot.get("options") != Some(limits) {
        return Err("the session's limits were not applied".to_owned());
    }
    if Path::new(&agent.cwd) != room {
        return Err("the session did not start in its room".to_owned());
    }
    Ok(agent.status)
}

/// Whether an answer that holds no report says that the usage limit is reached.
fn refuses(text: &str) -> bool {
    let from = match text.rfind(CUT_MARKER) {
        Some(at) => &text[at..],
        None if text.len() < 300 => text,
        None => return false,
    };
    from.to_lowercase().contains("limit")
}

#[cfg(test)]
fn last_words(page: &PaseoTimelinePage, seen: u64) -> Option<(String, u64)> {
    segment_words(&page.entries, seen)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use kontor_runtime::adapter::{RuntimeError, RuntimeResult};
    use kontor_runtime_paseo::client::{PaseoFrame, PaseoOutput};
    use kontor_runtime_paseo::wire::PaseoServerInfo;

    use super::*;

    fn page(items: &[(&str, &str)]) -> PaseoTimelinePage {
        let entries: Vec<_> = (1..)
            .zip(items)
            .map(|(seq, (kind, text))| serde_json::json!({"item": {"type": kind, "text": text}, "seqStart": seq, "seqEnd": seq}))
            .collect();
        let last = entries.len();
        serde_json::from_value(serde_json::json!({
            "agentId": "a", "direction": "tail", "projection": "projected",
            "epoch": "epoch-1", "entries": entries,
            "startCursor": {"epoch": "epoch-1", "seq": 1},
            "endCursor": {"epoch": "epoch-1", "seq": last}
        }))
        .unwrap()
    }

    #[test]
    fn only_the_new_text_after_the_last_step_is_the_answer() {
        let first = page(&[
            ("assistant_message", "Reading."),
            ("tool_call", ""),
            ("assistant_message", "a"),
            ("reasoning", "hm"),
            ("assistant_message", "b"),
        ]);
        assert_eq!(last_words(&first, 0), Some(("ab".to_owned(), 5)));
        assert_eq!(last_words(&first, 5), None);
        assert_eq!(
            last_words(
                &page(&[("assistant_message", "a"), ("user_message", "again")]),
                0
            ),
            None
        );
    }

    #[test]
    fn report_words_only_follows_desk_initial_or_recorded_correction_turns() {
        let turns = DeskTurns {
            initial_id: Some("req-1".to_owned()),
            initial_text: "go".to_owned(),
            messages: vec![launch::Message {
                message_id: "msg-1".to_owned(),
                text: "fix it".to_owned(),
            }],
            journal: None,
        };
        let page: PaseoTimelinePage = serde_json::from_value(timeline_page(
            "a",
            "tail",
            "projected",
            "e",
            vec![
                timeline_entry(1, "user_message", "go", Some("req-1")),
                timeline_entry(2, "assistant_message", "first", None),
                timeline_entry(3, "user_message", "fix it", Some("msg-1")),
                timeline_entry(4, "assistant_message", "second", None),
                timeline_entry(5, "user_message", "chat", Some("other")),
                timeline_entry(6, "assistant_message", "unrelated", None),
            ],
            Some(1),
            Some(6),
            false,
            false,
        ))
        .unwrap();
        assert_eq!(
            report_words(&page, &turns, 0),
            Some(("second".to_owned(), 4))
        );
        assert_eq!(report_words(&page, &turns, 4), None);

        let wrong: PaseoTimelinePage = serde_json::from_value(timeline_page(
            "a",
            "tail",
            "projected",
            "e",
            vec![
                timeline_entry(1, "user_message", "go", Some("req-1")),
                timeline_entry(2, "assistant_message", "first", None),
                timeline_entry(3, "user_message", "fix it", Some("other")),
                timeline_entry(4, "assistant_message", "unrelated", None),
            ],
            Some(1),
            Some(4),
            false,
            false,
        ))
        .unwrap();
        assert_eq!(
            report_words(&wrong, &turns, 0),
            Some(("first".to_owned(), 2))
        );
        assert_eq!(
            report_words(&wrong, &turns, 2),
            None,
            "an answer after an unrelated user turn is never selected"
        );

        let untracked = DeskTurns::untracked("go");
        assert_eq!(
            report_words(&wrong, &untracked, 0),
            Some(("first".to_owned(), 2))
        );
        assert_eq!(
            report_words(&wrong, &untracked, 2),
            None,
            "an untracked session also ignores unrelated later turns"
        );
    }

    fn timeline_entry(
        seq: u64,
        kind: &str,
        text: &str,
        client_message_id: Option<&str>,
    ) -> serde_json::Value {
        let mut item = serde_json::json!({"type": kind, "text": text});
        if let Some(client_message_id) = client_message_id {
            item["clientMessageId"] = serde_json::json!(client_message_id);
        }
        serde_json::json!({
            "item": item,
            "seqStart": seq,
            "seqEnd": seq,
            "sourceSeqRanges": [{"startSeq": seq, "endSeq": seq}],
            "collapsed": []
        })
    }

    fn timeline_folded(
        start: u64,
        end: u64,
        kind: &str,
        text: &str,
        collapsed: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "item": {"type": kind, "text": text},
            "seqStart": start,
            "seqEnd": end,
            "sourceSeqRanges": [{"startSeq": start, "endSeq": end}],
            "collapsed": [collapsed]
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn timeline_page(
        agent: &str,
        direction: &str,
        projection: &str,
        epoch: &str,
        entries: Vec<serde_json::Value>,
        start: Option<u64>,
        end: Option<u64>,
        has_older: bool,
        has_newer: bool,
    ) -> serde_json::Value {
        let cursor = |seq: Option<u64>| {
            seq.map_or(
                serde_json::Value::Null,
                |seq| serde_json::json!({"epoch": epoch, "seq": seq}),
            )
        };
        serde_json::json!({
            "agentId": agent,
            "direction": direction,
            "projection": projection,
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "startCursor": cursor(start),
            "endCursor": cursor(end),
            "hasOlder": has_older,
            "hasNewer": has_newer,
            "entries": entries,
            "error": null
        })
    }

    #[derive(Debug)]
    struct TimelineProbe {
        pages: Mutex<Vec<serde_json::Value>>,
        asked: Mutex<Vec<serde_json::Value>>,
    }

    impl TimelineProbe {
        fn new(pages: Vec<serde_json::Value>) -> Self {
            Self {
                pages: Mutex::new(pages),
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl PaseoTransport for TimelineProbe {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            unreachable!()
        }
        async fn run(&self, _: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            unreachable!()
        }
        async fn drain_stream(&self, _: &str) -> RuntimeResult<Vec<serde_json::Value>> {
            unreachable!()
        }
        async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
            assert_eq!(request.request_type, "fetch_agent_timeline_request");
            self.asked.lock().unwrap().push(request.message.clone());
            let payload = self.pages.lock().unwrap().remove(0);
            Ok(PaseoFrame::ok(
                request.response_type,
                request.request_id.clone(),
                payload,
            ))
        }
    }

    fn timeline_desk(probe: &TimelineProbe) -> Desk<'_> {
        Desk {
            paseo: probe,
            workspace: "w".to_owned(),
            room: PathBuf::from("/"),
            timeout: Duration::from_secs(10),
            creation_lifecycle: false,
        }
    }

    #[tokio::test]
    async fn a_complete_canonical_first_turn_remains_proved() {
        let prompt = "Inspect the queue and answer.";
        let tail = timeline_page(
            "agent-1",
            "tail",
            "canonical",
            "epoch-a",
            vec![
                timeline_entry(5, "reasoning", "checking", None),
                timeline_entry(6, "assistant_message", "a", None),
                timeline_entry(7, "assistant_message", "b", None),
                timeline_entry(8, "assistant_message", "c", None),
            ],
            Some(5),
            Some(8),
            true,
            false,
        );
        let older = timeline_page(
            "agent-1",
            "before",
            "canonical",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", prompt, Some("msg-1")),
                timeline_entry(2, "reasoning", "r", None),
                timeline_entry(3, "tool_call", "", None),
                timeline_entry(4, "tool_call", "", None),
            ],
            Some(1),
            Some(4),
            false,
            true,
        );
        let probe = TimelineProbe::new(vec![tail, older]);
        timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap();
        let asked = probe.asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0]["projection"], "canonical");
        assert_eq!(asked[0]["direction"], "tail");
        assert_eq!(asked[1]["direction"], "before");
        assert_eq!(
            asked[1]["cursor"],
            serde_json::json!({"epoch": "epoch-a", "seq": 5})
        );
    }

    #[tokio::test]
    async fn a_complete_projected_first_turn_is_proved() {
        let prompt = "Inspect the queue and answer.";
        let tail = timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(5, "reasoning", "checking", None),
                timeline_folded(6, 8, "assistant_message", "All checked.", "assistant_merge"),
            ],
            Some(5),
            Some(8),
            true,
            false,
        );
        let older = timeline_page(
            "agent-1",
            "before",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", prompt, Some("msg-1")),
                timeline_folded(2, 4, "tool_call", "", "tool_lifecycle"),
            ],
            Some(1),
            Some(4),
            false,
            true,
        );
        let probe = TimelineProbe::new(vec![tail, older]);
        timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap();
        let asked = probe.asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(
            asked
                .iter()
                .all(|message| message["projection"] == "canonical"),
            "the desk still asks for canonical pages"
        );
        assert_eq!(asked[0]["direction"], "tail");
        assert_eq!(asked[1]["direction"], "before");
        assert_eq!(
            asked[1]["cursor"],
            serde_json::json!({"epoch": "epoch-a", "seq": 5})
        );
    }

    #[tokio::test]
    async fn an_incomplete_projected_first_turn_is_held_not_proved() {
        let prompt = "Inspect the queue and answer.";
        let hole = serde_json::json!({
            "item": {"type": "assistant_message", "text": "partial"},
            "seqStart": 2,
            "seqEnd": 4,
            "sourceSeqRanges": [{"startSeq": 2, "endSeq": 2}, {"startSeq": 4, "endSeq": 4}],
            "collapsed": ["assistant_merge"]
        });
        let hole_page = timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", prompt, Some("msg-1")),
                hole,
            ],
            Some(1),
            Some(4),
            false,
            false,
        );
        let probe = TimelineProbe::new(vec![hole_page]);
        let error = timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap_err();
        assert_eq!(error, "the timeline could not be read completely");

        let tail = timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![timeline_folded(
                6,
                8,
                "assistant_message",
                "All checked.",
                "assistant_merge",
            )],
            Some(6),
            Some(8),
            true,
            false,
        );
        let seam_gap = timeline_page(
            "agent-1",
            "before",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", prompt, Some("msg-1")),
                timeline_folded(2, 4, "tool_call", "", "tool_lifecycle"),
            ],
            Some(1),
            Some(5),
            false,
            true,
        );
        let probe = TimelineProbe::new(vec![tail, seam_gap]);
        let error = timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap_err();
        assert_eq!(error, "the timeline could not be read completely");
    }

    #[tokio::test]
    async fn a_projected_first_turn_includes_supported_notification_rows_and_rejects_holes() {
        let prompt = "Inspect the queue and answer.";
        let complete = timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", prompt, Some("msg-1")),
                timeline_entry(2, "assistant_message", "All checked.", None),
                timeline_entry(3, "notification", "A Claude notification", None),
            ],
            Some(1),
            Some(3),
            false,
            false,
        );
        let probe = TimelineProbe::new(vec![complete]);
        timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap();

        // If the daemon filtered the trailing notification while keeping its
        // cursor bounds, the proof must still refuse the hole.
        let filtered = timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", prompt, Some("msg-1")),
                timeline_entry(2, "assistant_message", "All checked.", None),
            ],
            Some(1),
            Some(3),
            false,
            false,
        );
        let probe = TimelineProbe::new(vec![filtered]);
        assert!(
            timeline_desk(&probe)
                .first_turn_proved("agent-1", Some("msg-1"), prompt)
                .await
                .is_err(),
            "a filtered row must not pass proof"
        );
    }

    #[tokio::test]
    async fn a_projected_first_turn_keeps_identity_correlation_and_epoch_checks() {
        let prompt = "Inspect the queue and answer.";
        let one = |agent: &str, epoch: &str, text: &str| {
            timeline_page(
                agent,
                "tail",
                "projected",
                epoch,
                vec![timeline_entry(1, "user_message", text, Some("msg-1"))],
                Some(1),
                Some(1),
                false,
                false,
            )
        };
        let probe = TimelineProbe::new(vec![one("agent-2", "epoch-a", prompt)]);
        let error = timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap_err();
        assert_eq!(error, "the timeline could not be read completely");

        let probe = TimelineProbe::new(vec![one("agent-1", "epoch-a", "another prompt")]);
        let error = timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap_err();
        assert_eq!(error, "the first turn does not carry this launch's prompt");

        let tail = timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![timeline_entry(5, "reasoning", "checking", None)],
            Some(5),
            Some(5),
            true,
            false,
        );
        let older = timeline_page(
            "agent-1",
            "before",
            "projected",
            "epoch-b",
            vec![timeline_entry(1, "user_message", prompt, Some("msg-1"))],
            Some(1),
            Some(4),
            false,
            true,
        );
        let probe = TimelineProbe::new(vec![tail, older]);
        let error = timeline_desk(&probe)
            .first_turn_proved("agent-1", Some("msg-1"), prompt)
            .await
            .unwrap_err();
        assert_eq!(error, "the timeline epoch changed while reading");
    }

    #[test]
    fn a_report_page_with_a_notification_row_is_complete_but_a_gap_is_refused() {
        let with_notification: PaseoTimelinePage = serde_json::from_value(timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", "prompt", Some("msg-1")),
                timeline_entry(2, "assistant_message", "{\"ok\":true}", None),
                timeline_entry(3, "notification", "A Claude notification", None),
            ],
            Some(1),
            Some(3),
            false,
            false,
        ))
        .unwrap();
        let probe = TimelineProbe::new(Vec::new());
        let expected_epoch = "epoch-a".to_owned();
        timeline_desk(&probe)
            .verify_report_page(&with_notification, "agent-1", Some(&expected_epoch))
            .unwrap();

        let gap: PaseoTimelinePage = serde_json::from_value(timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![
                timeline_entry(1, "user_message", "prompt", Some("msg-1")),
                timeline_entry(3, "assistant_message", "{\"ok\":true}", None),
            ],
            Some(1),
            Some(3),
            false,
            false,
        ))
        .unwrap();
        assert_eq!(
            timeline_desk(&probe)
                .verify_report_page(&gap, "agent-1", Some(&expected_epoch))
                .unwrap_err(),
            "the report page entries are not complete"
        );
    }

    #[test]
    fn a_report_page_must_belong_to_the_proven_session() {
        let page: PaseoTimelinePage = serde_json::from_value(timeline_page(
            "agent-2",
            "tail",
            "projected",
            "epoch-a",
            vec![timeline_entry(
                1,
                "assistant_message",
                "{\"ok\":true}",
                None,
            )],
            Some(1),
            Some(1),
            false,
            false,
        ))
        .unwrap();
        let probe = TimelineProbe::new(Vec::new());
        let expected_epoch = "epoch-a".to_owned();
        let error = timeline_desk(&probe)
            .verify_report_page(&page, "agent-1", None)
            .unwrap_err();
        assert_eq!(error, "the report page does not belong to this session");
        let page: PaseoTimelinePage = serde_json::from_value(timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-b",
            vec![timeline_entry(
                1,
                "assistant_message",
                "{\"ok\":true}",
                None,
            )],
            Some(1),
            Some(1),
            false,
            false,
        ))
        .unwrap();
        let error = timeline_desk(&probe)
            .verify_report_page(&page, "agent-1", Some(&expected_epoch))
            .unwrap_err();
        assert_eq!(error, "the report page epoch is not trustworthy");
        let page: PaseoTimelinePage = serde_json::from_value(timeline_page(
            "agent-1",
            "tail",
            "projected",
            "epoch-a",
            vec![timeline_entry(
                1,
                "assistant_message",
                "{\"ok\":true}",
                None,
            )],
            Some(1),
            Some(1),
            false,
            false,
        ))
        .unwrap();
        timeline_desk(&probe)
            .verify_report_page(&page, "agent-1", Some(&expected_epoch))
            .unwrap();
    }

    #[test]
    fn a_recovered_launch_requires_the_same_normalized_prompt() {
        let launch = Launch {
            id: "launch-1".to_owned(),
            request: "request-1".to_owned(),
            at: Timestamp::now(),
            scope: "scope".to_owned(),
            attempt: "attempt-1".to_owned(),
            role: "REV A".to_owned(),
            index: None,
            checker: true,
            model: model(),
            title: "REV A".to_owned(),
            prompt: "Inspect the exact questions.".to_owned(),
            room: "/room".to_owned(),
            repository: "owner/name".to_owned(),
            number: 1,
            head: "head".to_owned(),
            keyed: true,
            labels: BTreeMap::new(),
            workspace: "w".to_owned(),
        };
        assert_eq!(
            launch_prompt(&launch, "  Inspect the exact questions.  ").unwrap(),
            "Inspect the exact questions."
        );
        let error = launch_prompt(&launch, "Inspect other questions.").unwrap_err();
        assert_eq!(error, "the launch prompt does not match this consultation");
    }

    /// A Paseo with one session that rests at once and says, turn by turn, what
    /// is listed. Each turn holds its assistant rows. An empty turn is a session
    /// that broke off without an answer.
    #[derive(Debug)]
    struct Script {
        turns: Vec<Vec<&'static str>>,
        /// The model that runs, whatever was asked for.
        running: &'static str,
        sent: AtomicUsize,
        asked: AtomicUsize,
        stopped: AtomicUsize,
        running_polls: Mutex<Vec<usize>>,
    }

    const CUT: &str = "[System Error] The operation timed out.";
    const CUT_MESSAGE: &str = "The connection was cut. Go on where you stopped, and finish with the complete answer in the form you were asked for.";

    #[async_trait::async_trait]
    impl PaseoTransport for Script {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            unreachable!()
        }
        async fn run(&self, _: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            self.stopped.fetch_add(1, Ordering::Relaxed);
            Ok(PaseoOutput::new(0, String::new()))
        }
        async fn drain_stream(&self, _: &str) -> RuntimeResult<Vec<serde_json::Value>> {
            unreachable!()
        }
        async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
            let turn = self.sent.load(Ordering::Relaxed);
            let broken = self.turns[turn].is_empty();
            let sent = PaseoRpc::review_agent_create(ReviewCreate {
                request_id: String::new(),
                workspace_id: "w",
                room: "/",
                provider: "claude",
                model: "m",
                effort: None,
                title: "",
                labels: &BTreeMap::new(),
                prompt: "",
            });
            let agent = serde_json::json!({
                "id": "a", "provider": "claude", "model": "m", "cwd": "/",
                "status": if broken { "error" } else { "idle" },
                "runtimeInfo": {"model": self.running},
                "options": sent?.message["config"]["providerOptions"],
            });
            // Every second read is lost.
            if request.request_type.starts_with("fetch_")
                && self.asked.fetch_add(1, Ordering::Relaxed).is_multiple_of(2)
            {
                return Ok(PaseoFrame::failed(
                    request.request_id.clone(),
                    "busy".to_owned(),
                ));
            }
            let payload = match request.request_type {
                "create_agent_request" => {
                    serde_json::json!({"status": "agent_created", "agent": agent})
                }
                "send_agent_message_request" => {
                    let body = request.message["text"].as_str().unwrap();
                    assert!(
                        body == CUT_MESSAGE
                            || body.contains("complete JSON object and nothing else"),
                        "{body}"
                    );
                    self.sent.fetch_add(1, Ordering::Relaxed);
                    serde_json::json!({"agentId": "a", "accepted": true})
                }
                "fetch_agent_request" => {
                    let busy = {
                        let mut polls = self.running_polls.lock().unwrap();
                        polls.get_mut(turn).is_some_and(|left| {
                            if *left > 0 {
                                *left -= 1;
                                true
                            } else {
                                false
                            }
                        })
                    };
                    let mut snapshot = agent.clone();
                    snapshot["status"] = serde_json::json!(if busy {
                        "running"
                    } else if broken {
                        "error"
                    } else {
                        "idle"
                    });
                    serde_json::json!({ "agent": snapshot })
                }
                "fetch_agent_timeline_request" => {
                    let mut items = vec![("tool_call", "")];
                    for rows in &self.turns[..=turn] {
                        items.push(("user_message", "go"));
                        if rows.is_empty() {
                            items.push(("tool_call", ""));
                        }
                        for said in rows {
                            items.push(("assistant_message", said));
                        }
                    }
                    serde_json::to_value(page(&items)).unwrap()
                }
                _ => serde_json::json!({ "agent": agent }),
            };
            Ok(PaseoFrame::ok(
                request.response_type,
                request.request_id.clone(),
                payload,
            ))
        }
    }

    fn script(turns: Vec<Vec<&'static str>>, running: &'static str) -> Script {
        let polls = vec![0; turns.len()];
        Script {
            turns,
            running,
            sent: AtomicUsize::new(0),
            asked: AtomicUsize::new(0),
            stopped: AtomicUsize::new(0),
            running_polls: Mutex::new(polls),
        }
    }

    fn model() -> Model {
        Model {
            company: "c".to_owned(),
            provider: "claude".to_owned(),
            model: "m".to_owned(),
            effort: None,
        }
    }

    async fn run_script(
        script: &Script,
        timeout: Duration,
    ) -> (Result<(u32, bool), String>, Duration) {
        let desk = Desk {
            paseo: script,
            workspace: "w".to_owned(),
            room: PathBuf::from("/"),
            timeout,
            creation_lifecycle: false,
        };
        let started = Instant::now();
        let answer = desk
            .ask(&model(), "REV A", &BTreeMap::new(), "go", |text| {
                if text.contains("good") {
                    Ok(42)
                } else {
                    Err("wrong form".to_owned())
                }
            })
            .await
            .map(|(value, seat)| (value, seat.corrected));
        (answer, started.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn a_cut_waits_thirty_seconds_before_asking_to_go_on() {
        let script = script(vec![vec![CUT], vec!["good"]], "m");
        let (answer, elapsed) = run_script(&script, Duration::from_secs(600)).await;
        assert_eq!(answer.unwrap(), (42, false));
        assert!(elapsed >= Duration::from_secs(30), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(31), "{elapsed:?}");
        assert_eq!(script.sent.load(Ordering::Relaxed), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_wrong_form_gets_one_correction_and_a_cut_does_not_use_it() {
        let rate_cut = "I check the rate limit ... [System Error] The operation timed out.";
        let long_limit: &'static str = Box::leak(
            format!("[System Error] {} usage limit reached", "x".repeat(320)).into_boxed_str(),
        );
        let cuts: Vec<Vec<&'static str>> = std::iter::repeat_n(vec![CUT], 6).collect();
        // (turns, running, sent, corrected, ok, reason)
        let cases = [
            (vec![vec!["good"]], "m", 0, Some(false), true, None),
            (
                vec![vec!["bad"], vec!["good"]],
                "m",
                1,
                Some(true),
                true,
                None,
            ),
            (
                vec![vec!["bad"], vec!["bad"], vec!["good"]],
                "m",
                1,
                None,
                false,
                Some("wrong form"),
            ),
            // A cut waits and asks to go on without using the one correction.
            (
                vec![vec![CUT], vec!["good"]],
                "m",
                1,
                Some(false),
                true,
                None,
            ),
            (
                vec![vec![CUT], vec!["bad"], vec!["good"]],
                "m",
                2,
                Some(true),
                true,
                None,
            ),
            // Text written before the error row in one turn is a cut too.
            (
                vec![vec!["I started writing.", CUT], vec!["good"]],
                "m",
                1,
                Some(false),
                true,
                None,
            ),
            (
                vec![vec!["{\"blocking\":[", CUT], vec!["good"]],
                "m",
                1,
                Some(false),
                true,
                None,
            ),
            // A readable answer that contains the marker stays accepted.
            (
                vec![vec!["good [System Error] tail"]],
                "m",
                0,
                Some(false),
                true,
                None,
            ),
            // A limit before the last marker is not a refusal; the marker is a cut.
            (
                vec![vec![rate_cut], vec!["good"]],
                "m",
                1,
                Some(false),
                true,
                None,
            ),
            // A long error row from the last marker on that names a limit is a refusal.
            (
                vec![vec![long_limit], vec!["good"]],
                "m",
                0,
                None,
                false,
                Some(LIMIT),
            ),
            // Six cuts end the session with the reason.
            (cuts, "m", 5, None, false, Some("the connection was cut")),
            // After a cut, a wrong form is corrected once, not without end.
            (
                vec![vec![CUT], vec!["bad"], vec!["bad"], vec!["good"]],
                "m",
                2,
                None,
                false,
                Some("wrong form"),
            ),
            (
                vec![vec!["bad"], vec![CUT], vec!["bad"], vec!["good"]],
                "m",
                2,
                None,
                false,
                Some("wrong form"),
            ),
            // A refusal is still checked before a cut.
            (
                vec![vec!["[System Error] You've hit your limit"], vec!["good"]],
                "m",
                0,
                None,
                false,
                Some(LIMIT),
            ),
            // Nobody asks again when the company refuses.
            (
                vec![vec!["You've hit your limit"], vec!["good"]],
                "m",
                0,
                None,
                false,
                Some(LIMIT),
            ),
            (vec![vec!["good"]], "free", 0, None, false, None),
        ];
        for (turns, running, sent, corrected, ok, reason) in cases {
            let script = script(turns.clone(), running);
            let (answer, _) = run_script(&script, Duration::from_secs(600)).await;
            assert_eq!(answer.is_ok(), ok, "{turns:?} {answer:?}");
            assert_eq!(script.sent.load(Ordering::Relaxed), sent, "{turns:?}");
            assert_eq!(script.stopped.load(Ordering::Relaxed), usize::from(!ok));
            if let Some(reason) = reason {
                let error = answer.unwrap_err();
                assert!(error.contains(reason), "{turns:?}: {error}");
            } else if ok {
                assert_eq!(answer.unwrap().1, corrected.unwrap(), "{turns:?}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_time_limit_covers_all_answers_together() {
        let script = script(vec![vec!["bad"], vec!["good"]], "m");
        *script.running_polls.lock().unwrap() = vec![150, 150];
        let (answer, elapsed) = run_script(&script, Duration::from_secs(2)).await;
        let error = answer.unwrap_err();
        assert!(error.contains("took too long"), "{error}");
        assert!(elapsed <= Duration::from_secs(2), "{elapsed:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_cuts_end_within_the_one_time_limit() {
        let cuts: Vec<Vec<&'static str>> = std::iter::repeat_n(vec![CUT], 10).collect();
        let script = script(cuts, "m");
        let (answer, elapsed) = run_script(&script, Duration::from_secs(6)).await;
        let error = answer.unwrap_err();
        assert!(error.contains("took too long"), "{error}");
        assert!(elapsed <= Duration::from_secs(6), "{elapsed:?}");
        assert_eq!(script.stopped.load(Ordering::Relaxed), 1);
    }

    #[derive(Debug)]
    struct Rooms {
        refused: bool,
        normal: Option<serde_json::Value>,
        listings: Mutex<Vec<(Vec<serde_json::Value>, bool)>>,
        creates: AtomicUsize,
        lists: AtomicUsize,
    }

    fn workspace(id: &str, project: &str, folder: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "projectId": project,
            "workspaceDirectory": folder,
            "workspaceKind": "directory",
            "name": "room",
        })
    }

    #[async_trait::async_trait]
    impl PaseoTransport for Rooms {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            unreachable!()
        }
        async fn run(&self, _: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            unreachable!()
        }
        async fn drain_stream(&self, _: &str) -> RuntimeResult<Vec<serde_json::Value>> {
            unreachable!()
        }
        async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
            match request.request_type {
                "workspace.create.request" => {
                    self.creates.fetch_add(1, Ordering::Relaxed);
                    if self.refused {
                        return Ok(PaseoFrame::failed(
                            request.request_id.clone(),
                            "workspace refused".to_owned(),
                        ));
                    }
                    if let Some(workspace) = &self.normal {
                        return Ok(PaseoFrame::ok(
                            request.response_type,
                            request.request_id.clone(),
                            serde_json::json!({"workspace": workspace, "error": null}),
                        ));
                    }
                    Err(RuntimeError::Transport {
                        rule: "runtime did not answer within the request deadline",
                    })
                }
                "fetch_workspaces_request" => {
                    let n = self.lists.fetch_add(1, Ordering::Relaxed);
                    let listings = self.listings.lock().unwrap();
                    let (entries, more) = listings[n.min(listings.len() - 1)].clone();
                    Ok(PaseoFrame::ok(
                        request.response_type,
                        request.request_id.clone(),
                        serde_json::json!({
                            "entries": entries,
                            "pageInfo": {"hasMore": more, "nextCursor": if more { Some("next") } else { None }},
                        }),
                    ))
                }
                other => panic!("unexpected request {other}"),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_room_that_answers_late_is_used_without_creating_a_second_one() {
        let home = tempfile::tempdir().unwrap();
        let room = home.path().join("room");
        std::fs::create_dir_all(&room).unwrap();
        let folder = room.canonicalize().unwrap().to_str().unwrap().to_owned();
        let rooms = Rooms {
            refused: false,
            normal: None,
            listings: Mutex::new(vec![
                (vec![], false),
                (vec![], false),
                (vec![workspace("w-late", "project", &folder)], false),
            ]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let desk = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap();
        assert_eq!(desk.workspace(), "w-late");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
        assert_eq!(rooms.lists.load(Ordering::Relaxed), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_room_that_never_appears_is_a_failure_and_is_created_once() {
        let home = tempfile::tempdir().unwrap();
        let room = home.path().join("room");
        std::fs::create_dir_all(&room).unwrap();
        let rooms = Rooms {
            refused: false,
            normal: None,
            listings: Mutex::new(vec![(vec![], false)]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let error = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap_err();
        assert!(error.contains("did not appear"), "{error}");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
        assert!(rooms.lists.load(Ordering::Relaxed) > 1);
    }

    #[tokio::test(start_paused = true)]
    async fn two_rooms_or_a_room_of_another_project_are_refused_with_the_reason() {
        let home = tempfile::tempdir().unwrap();
        let room = home.path().join("room");
        std::fs::create_dir_all(&room).unwrap();
        let folder = room.canonicalize().unwrap().to_str().unwrap().to_owned();
        let rooms = Rooms {
            refused: false,
            normal: None,
            listings: Mutex::new(vec![(
                vec![
                    workspace("one", "project", &folder),
                    workspace("two", "project", &folder),
                ],
                false,
            )]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let error = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap_err();
        assert!(error.contains("several rooms"), "{error}");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);

        let rooms = Rooms {
            refused: false,
            normal: None,
            listings: Mutex::new(vec![(
                vec![workspace("other", "elsewhere", &folder)],
                false,
            )]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let error = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap_err();
        assert!(error.contains("another project"), "{error}");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_room_on_two_pages_counts_once_and_another_folder_is_not_taken() {
        let home = tempfile::tempdir().unwrap();
        let room = home.path().join("room");
        std::fs::create_dir_all(&room).unwrap();
        let folder = room.canonicalize().unwrap().to_str().unwrap().to_owned();

        let rooms = Rooms {
            refused: false,
            normal: None,
            listings: Mutex::new(vec![
                (vec![workspace("w", "project", &folder)], true),
                (vec![workspace("w", "project", &folder)], false),
            ]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let desk = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap();
        assert_eq!(desk.workspace(), "w");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
        assert_eq!(rooms.lists.load(Ordering::Relaxed), 2);

        // A room of another folder is never taken for this one.
        let rooms = Rooms {
            refused: false,
            normal: None,
            listings: Mutex::new(vec![(
                vec![workspace("elsewhere", "project", "/another/folder")],
                false,
            )]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let error = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap_err();
        assert!(error.contains("did not appear"), "{error}");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_normal_room_answer_checks_the_project_but_not_the_folder_text() {
        let home = tempfile::tempdir().unwrap();
        let room = home.path().join("room");
        std::fs::create_dir_all(&room).unwrap();
        let folder = room.canonicalize().unwrap().to_str().unwrap().to_owned();

        let rooms = Rooms {
            refused: false,
            normal: Some(workspace("w", "elsewhere", &folder)),
            listings: Mutex::new(vec![(vec![], false)]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let error = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap_err();
        assert!(error.contains("another project"), "{error}");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
        assert_eq!(rooms.lists.load(Ordering::Relaxed), 0);

        // Paseo may spell our own folder in another way.
        let rooms = Rooms {
            refused: false,
            normal: Some(workspace("w", "project", &format!("{folder}/."))),
            listings: Mutex::new(vec![(vec![], false)]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let desk = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap();
        assert_eq!(desk.workspace(), "w");
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
        assert_eq!(rooms.lists.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_clear_refusal_to_create_the_room_fails_at_once() {
        let home = tempfile::tempdir().unwrap();
        let room = home.path().join("room");
        std::fs::create_dir_all(&room).unwrap();
        let rooms = Rooms {
            refused: true,
            normal: None,
            listings: Mutex::new(vec![(vec![], false)]),
            creates: AtomicUsize::new(0),
            lists: AtomicUsize::new(0),
        };
        let error = Desk::open(&rooms, "project", &room, "title", Duration::from_secs(600))
            .await
            .unwrap_err();
        assert!(
            error.contains("response type") || error.contains("refused"),
            "{error}"
        );
        assert_eq!(rooms.creates.load(Ordering::Relaxed), 1);
        assert_eq!(rooms.lists.load(Ordering::Relaxed), 0);
    }

    #[derive(Debug)]
    struct StopProbe {
        snapshot_id: &'static str,
        statuses: Mutex<Vec<&'static str>>,
        commands: Mutex<Vec<String>>,
        runs: AtomicUsize,
    }

    impl StopProbe {
        fn new(snapshot_id: &'static str, statuses: Vec<&'static str>) -> Self {
            Self {
                snapshot_id,
                statuses: Mutex::new(statuses),
                commands: Mutex::new(Vec::new()),
                runs: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait::async_trait]
    impl PaseoTransport for StopProbe {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            unreachable!()
        }
        async fn run(&self, command: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            self.runs.fetch_add(1, Ordering::Relaxed);
            self.commands
                .lock()
                .unwrap()
                .push(command.route().to_owned());
            Ok(PaseoOutput::new(0, String::new()))
        }
        async fn drain_stream(&self, _: &str) -> RuntimeResult<Vec<serde_json::Value>> {
            unreachable!()
        }
        async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
            assert_eq!(request.request_type, "fetch_agent_request");
            let status = {
                let mut statuses = self.statuses.lock().unwrap();
                if statuses.len() > 1 {
                    statuses.remove(0)
                } else {
                    statuses[0]
                }
            };
            let payload = serde_json::json!({
                "agent": {"id": self.snapshot_id, "status": status},
            });
            Ok(PaseoFrame::ok(
                request.response_type,
                request.request_id.clone(),
                payload,
            ))
        }
    }

    fn stop_desk<'a>(probe: &'a StopProbe, room: &Path) -> Desk<'a> {
        Desk {
            paseo: probe,
            workspace: "w".to_owned(),
            room: room.to_path_buf(),
            timeout: Duration::from_secs(10),
            creation_lifecycle: false,
        }
    }

    #[tokio::test]
    async fn a_stop_needs_exact_id_settled_readback_and_never_targets_another_id() {
        let home = tempfile::tempdir().unwrap();

        let running = StopProbe::new("agt_expected", vec!["running"]);
        assert!(
            !stop_desk(&running, home.path())
                .stop_agent("agt_expected")
                .await
        );
        assert_eq!(running.runs.load(Ordering::Relaxed), 5);
        assert_eq!(
            *running.commands.lock().unwrap(),
            vec!["agent stop agt_expected".to_owned(); 5]
        );

        let other = StopProbe::new("agt_other", vec!["closed"]);
        assert!(
            !stop_desk(&other, home.path())
                .stop_agent("agt_expected")
                .await
        );
        assert_eq!(other.runs.load(Ordering::Relaxed), 1);
        assert_eq!(
            *other.commands.lock().unwrap(),
            vec!["agent stop agt_expected".to_owned()]
        );

        let settling = StopProbe::new("agt_expected", vec!["initializing", "closed"]);
        assert!(
            stop_desk(&settling, home.path())
                .stop_agent("agt_expected")
                .await
        );
        assert_eq!(settling.runs.load(Ordering::Relaxed), 2);
    }

    #[derive(Debug)]
    struct KeyedReply {
        payload: Value,
        runs: AtomicUsize,
        requests: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl PaseoTransport for KeyedReply {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            unreachable!()
        }
        async fn run(&self, _: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            self.runs.fetch_add(1, Ordering::Relaxed);
            Ok(PaseoOutput::new(0, String::new()))
        }
        async fn drain_stream(&self, _: &str) -> RuntimeResult<Vec<serde_json::Value>> {
            unreachable!()
        }
        async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
            self.requests
                .lock()
                .unwrap()
                .push(request.request_type.to_owned());
            Ok(PaseoFrame::ok(
                request.response_type,
                request.request_id.clone(),
                self.payload.clone(),
            ))
        }
    }

    #[tokio::test]
    async fn an_unverified_keyed_create_hold_never_stops_another_native() {
        let home = tempfile::tempdir().unwrap();
        let keyed = |creation: Value| {
            serde_json::json!({
                "agent": {"id": "agt_other", "status": "idle"},
                "error": null,
                "creation": creation,
            })
        };
        let cases = [
            (
                "another native",
                keyed(serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "completed", "agentId": "agt_other",
                    "outcomeUnknown": false, "error": null
                })),
            ),
            (
                "outcome unknown",
                keyed(serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "completed", "agentId": "launch-1",
                    "outcomeUnknown": true, "error": null
                })),
            ),
            (
                "failed phase",
                keyed(serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "failed", "agentId": "launch-1",
                    "outcomeUnknown": false, "error": "the create failed"
                })),
            ),
        ];
        for (label, payload) in cases {
            let probe = KeyedReply {
                payload,
                runs: AtomicUsize::new(0),
                requests: Mutex::new(Vec::new()),
            };
            let desk = Desk {
                paseo: &probe,
                workspace: "w".to_owned(),
                room: home.path().to_path_buf(),
                timeout: Duration::from_secs(10),
                creation_lifecycle: true,
            };
            let launch = Launch {
                id: "launch-1".to_owned(),
                request: "request-1".to_owned(),
                at: Timestamp::now(),
                scope: "scope".to_owned(),
                attempt: "attempt-1".to_owned(),
                role: "REV A".to_owned(),
                index: None,
                checker: true,
                model: model(),
                title: "REV A".to_owned(),
                prompt: "prompt".to_owned(),
                room: home.path().to_string_lossy().into_owned(),
                repository: "owner/name".to_owned(),
                number: 1,
                head: "head".to_owned(),
                keyed: true,
                labels: BTreeMap::new(),
                workspace: "w".to_owned(),
            };
            let labels = BTreeMap::new();
            let (request, limits) = desk
                .create_request(
                    &launch.model,
                    &launch.title,
                    &labels,
                    "prompt",
                    &launch.request,
                    Some(&launch),
                )
                .unwrap();
            let result = desk
                .send_tracked_create(&request, &launch, &launch.model, &limits, None)
                .await;
            let Created::Uncertain(reason) = result else {
                panic!("{label}: expected an unconfirmed create");
            };
            assert!(!reason.is_empty(), "{label}");
            assert_eq!(probe.runs.load(Ordering::Relaxed), 0, "{label}");
            assert_eq!(
                *probe.requests.lock().unwrap(),
                vec!["agent.create.request".to_owned()],
                "{label}"
            );
        }
    }

    #[tokio::test]
    async fn a_keyed_create_failed_without_a_native_settles_as_not_created() {
        let home = tempfile::tempdir().unwrap();
        let cases = [
            (
                serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "failed", "outcomeUnknown": false, "error": "refused",
                    "agentId": null, "agent": null
                }),
                false,
            ),
            (
                serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "failed", "outcomeUnknown": false, "error": "refused",
                    "agentId": "launch-1", "agent": null
                }),
                false,
            ),
            (
                serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "failed", "outcomeUnknown": false, "error": "refused",
                    "agentId": "another", "agent": null
                }),
                true,
            ),
            (
                serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "failed", "outcomeUnknown": true, "error": "refused",
                    "agentId": "launch-1", "agent": null
                }),
                true,
            ),
            (
                serde_json::json!({
                    "kind": "agent", "idempotencyKey": "launch-1", "revision": 1,
                    "phase": "failed", "outcomeUnknown": false, "error": "refused",
                    "agentId": null,
                    "agent": {"id": "launch-1", "status": "idle"}
                }),
                true,
            ),
        ];
        for (creation, uncertain) in cases {
            let probe = KeyedReply {
                payload: serde_json::json!({
                    "agent": null,
                    "error": null,
                    "creation": creation,
                }),
                runs: AtomicUsize::new(0),
                requests: Mutex::new(Vec::new()),
            };
            let desk = Desk {
                paseo: &probe,
                workspace: "w".to_owned(),
                room: home.path().to_path_buf(),
                timeout: Duration::from_secs(10),
                creation_lifecycle: true,
            };
            let launch = Launch {
                id: "launch-1".to_owned(),
                request: "request-1".to_owned(),
                at: Timestamp::now(),
                scope: "scope".to_owned(),
                attempt: "attempt-1".to_owned(),
                role: "REV A".to_owned(),
                index: None,
                checker: true,
                model: model(),
                title: "REV A".to_owned(),
                prompt: "prompt".to_owned(),
                room: home.path().to_string_lossy().into_owned(),
                repository: "owner/name".to_owned(),
                number: 1,
                head: "head".to_owned(),
                keyed: true,
                labels: BTreeMap::new(),
                workspace: "w".to_owned(),
            };
            let labels = BTreeMap::new();
            let (request, limits) = desk
                .create_request(
                    &launch.model,
                    &launch.title,
                    &labels,
                    "prompt",
                    &launch.request,
                    Some(&launch),
                )
                .unwrap();
            let result = desk
                .send_tracked_create(&request, &launch, &launch.model, &limits, None)
                .await;
            if uncertain {
                assert!(matches!(result, Created::Uncertain(_)));
            } else {
                let Created::NoSession(reason) = result else {
                    panic!("expected a proven no-create");
                };
                assert!(reason.contains("refused"), "{reason}");
            }
            assert_eq!(probe.runs.load(Ordering::Relaxed), 0);
            assert_eq!(
                *probe.requests.lock().unwrap(),
                vec!["agent.create.request".to_owned()]
            );
        }
    }

    #[test]
    fn another_model_other_limits_or_another_folder_are_refused() {
        let model = Model {
            company: "c".to_owned(),
            provider: "p".to_owned(),
            model: "m".to_owned(),
            effort: None,
        };
        let good = serde_json::json!({
            "id": "x", "provider": "p", "model": "m", "cwd": "/desk/room", "status": "idle",
            "runtimeInfo": {"model": "m"}, "options": {"tools": "Read"},
        });
        let limits = serde_json::json!({"tools": "Read"});
        let check = |change: &[(&str, Value)], started: bool| {
            let mut snapshot = good.clone();
            for (key, value) in change {
                snapshot[*key] = value.clone();
            }
            check_session(&snapshot, &model, Path::new("/desk/room"), &limits, started).is_ok()
        };
        assert!(check(&[], true));
        assert!(!check(
            &[("runtimeInfo", serde_json::json!({"model": "free"}))],
            true
        ));
        assert!(!check(&[("runtimeInfo", Value::Null)], true));
        assert!(check(&[("runtimeInfo", Value::Null)], false));
        assert!(!check(&[("model", serde_json::json!("free"))], true));
        assert!(!check(&[("options", serde_json::json!({}))], true));
        assert!(!check(&[("cwd", serde_json::json!("/desk"))], true));
    }
}
