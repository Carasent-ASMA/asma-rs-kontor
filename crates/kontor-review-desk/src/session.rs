//! One reviewer, from the assignment to a checked report.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use kontor_runtime_paseo::client::{
    PASEO_DEFAULT_ENDPOINT, PaseoCommand, PaseoLiveTransport, PaseoRpc, PaseoTransport,
    ReviewCreate,
};
use kontor_runtime_paseo::wire::{
    PaseoAgent, PaseoAgentCreated, PaseoAgentPage, PaseoAgentStatus, PaseoDirection,
    PaseoMessageAccepted, PaseoProjection, PaseoTimelinePage, PaseoWorkspace,
    PaseoWorkspaceCreated, PaseoWorkspacePage,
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
    Refused(String),
    Uncertain(String),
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
}

/// The session a report came from, as Paseo reports it.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
                    let _ = self.paseo.run(&PaseoCommand::agent_stop(id)).await;
                }
                return Err(answer
                    .error
                    .unwrap_or("the session was not created".to_owned()));
            }
        };
        let checked = check_session(&created["agent"], model, &self.room, &limits, false);
        let result = match checked {
            Ok(_) => {
                self.converse(&agent, model, &limits, prompt, read, &self.room)
                    .await
            }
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
            Err(reason) => match self.paseo.run(&PaseoCommand::agent_stop(&agent)).await {
                Ok(stopped) if stopped.status == 0 => Err(reason),
                _ => Err(format!(
                    "{reason}. Session {agent} could not be stopped and may still run"
                )),
            },
        }
    }

    fn create_request(
        &self,
        model: &Model,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        request_id: &str,
        launch_id: Option<&str>,
    ) -> Result<(PaseoRpc, Value), String> {
        let mut labels = labels.clone();
        if let Some(id) = launch_id {
            labels.insert(launch::LABEL.to_owned(), id.to_owned());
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

    async fn stop_session(&self, agent: &str, reason: String) -> String {
        match self.paseo.run(&PaseoCommand::agent_stop(agent)).await {
            Ok(stopped) if stopped.status == 0 => reason,
            _ => format!("{reason}. Session {agent} could not be stopped and may still run"),
        }
    }

    async fn send_tracked_create(
        &self,
        request: &PaseoRpc,
        model: &Model,
        limits: &Value,
    ) -> Created {
        let frame = match self.paseo.request(request).await {
            Ok(frame) => frame,
            Err(error) => return Created::Uncertain(error.to_string()),
        };
        let created: Value = match frame.resolve(request, "PaseoAgentCreated") {
            Ok(value) => value,
            Err(error) => return Created::Uncertain(error.to_string()),
        };
        let answer: PaseoAgentCreated = match serde_json::from_value(created.clone()) {
            Ok(answer) => answer,
            Err(error) => return Created::Uncertain(error.to_string()),
        };
        if let Some(agent) = answer.created() {
            let agent_id = agent.id.clone();
            if let Err(reason) = check_session(&created["agent"], model, &self.room, limits, false)
            {
                let _ = self.paseo.run(&PaseoCommand::agent_stop(&agent_id)).await;
                return Created::Refused(format!("{reason}. Session {agent_id} stopped"));
            }
            return Created::Agent(agent_id);
        }
        if let Some(id) = &answer.agent_id {
            let _ = self.paseo.run(&PaseoCommand::agent_stop(id)).await;
        }
        Created::Refused(
            answer
                .error
                .unwrap_or_else(|| "the session was not created".to_owned()),
        )
    }

    async fn reconcile_launch(&self, launch: &Launch) -> Result<Option<String>, String> {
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

    async fn fetch_agent_snapshot(&self, agent: &str) -> Result<Value, String> {
        let now: Value = self
            .read(|| PaseoRpc::agent_fetch(id(), agent), "PaseoAgentAnswer")
            .await?;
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
    ) -> Result<(T, Seat), String> {
        let result = self
            .converse(agent, model, limits, prompt, read, room)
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
            Err(reason) => Err(self.stop_session(agent, reason).await),
        }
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
    ) -> Result<(T, Seat), String> {
        let (_, limits) = self.create_request(
            &launch.model,
            title,
            labels,
            prompt,
            &launch.request,
            Some(&launch.id),
        )?;
        let snapshot = self.fetch_agent_snapshot(agent).await?;
        let room = if launch.room.is_empty() {
            self.room.as_path()
        } else {
            Path::new(&launch.room)
        };
        check_session(&snapshot, &launch.model, room, &limits, true)?;
        self.converse_agent(agent, &launch.model, &limits, prompt, read, started, room)
            .await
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
        let Some(mut state) = launch::latest(&states, &meter.scope, role) else {
            return Ok(None);
        };
        if !state.recoverable() {
            return Ok(None);
        }
        let started = Instant::now();
        let model = &state.launch.model;
        let agent = if let Some(agent) = state.agent.clone() {
            if state.launch.room.is_empty() {
                state.launch.room = current_room;
            }
            agent
        } else {
            match self.reconcile_launch(&state.launch).await {
                Ok(Some(agent)) => {
                    if state.launch.room.is_empty() {
                        state.launch.room = current_room;
                    }
                    launch::ack(
                        &meter.folder,
                        &state.launch.id,
                        &agent,
                        &state.launch.room,
                        Timestamp::now(),
                    )?;
                    agent
                }
                Ok(None) => {
                    if stop.is_some_and(|stop| stop()) {
                        return Ok(Some(Err(AskError::Stop)));
                    }
                    let (request, limits) = match self.create_request(
                        model,
                        title,
                        labels,
                        prompt,
                        &state.launch.request,
                        Some(&state.launch.id),
                    ) {
                        Ok(prepared) => prepared,
                        Err(reason) => {
                            if let Err(end) = launch::end(
                                &meter.folder,
                                &state.launch.id,
                                EndStatus::Failed,
                                &reason,
                                Timestamp::now(),
                            ) {
                                return Ok(Some(Err(AskError::Held(format!(
                                    "launch {} could not be marked failed: {end}",
                                    state.launch.id
                                )))));
                            }
                            return Ok(Some(Err(AskError::Failed {
                                model: model.clone(),
                                reason,
                            })));
                        }
                    };
                    match self.send_tracked_create(&request, model, &limits).await {
                        Created::Agent(agent) => {
                            state.launch.room = current_room.clone();
                            launch::ack(
                                &meter.folder,
                                &state.launch.id,
                                &agent,
                                &current_room,
                                Timestamp::now(),
                            )?;
                            agent
                        }
                        Created::Refused(reason) => {
                            if let Err(end) = launch::end(
                                &meter.folder,
                                &state.launch.id,
                                EndStatus::Failed,
                                &reason,
                                Timestamp::now(),
                            ) {
                                return Ok(Some(Err(AskError::Held(format!(
                                    "launch {} could not be marked failed: {end}",
                                    state.launch.id
                                )))));
                            }
                            return Ok(Some(Err(AskError::Failed {
                                model: model.clone(),
                                reason,
                            })));
                        }
                        Created::Uncertain(reason) => {
                            return Ok(Some(Err(AskError::Held(format!(
                                "launch {} is still unconfirmed: {reason}",
                                state.launch.id
                            )))));
                        }
                    }
                }
                Err(reason) => {
                    return Ok(Some(Err(AskError::Held(format!(
                        "launch {} could not be reconciled: {reason}",
                        state.launch.id
                    )))));
                }
            }
        };
        match self
            .recover_agent(&state.launch, title, labels, prompt, read, &agent, started)
            .await
        {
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
            Err(reason) => {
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
                    model: model.clone(),
                    reason,
                })))
            }
        }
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
        let current_room = self
            .folder()
            .map_err(|reason| AskError::Failed {
                model: model.clone(),
                reason,
            })?
            .to_owned();
        let Some(launch) =
            launch::reserve(meter, model, role, title, &current_room, Timestamp::now()).map_err(
                |reason| {
                    AskError::Held(format!(
                        "the launch journal could not record a session: {reason}"
                    ))
                },
            )?
        else {
            return Err(AskError::DailyLimit);
        };
        let (request, limits) = match self.create_request(
            model,
            title,
            labels,
            prompt,
            &launch.request,
            Some(&launch.id),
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
        match self.send_tracked_create(&request, model, &limits).await {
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
                match self
                    .converse_agent(&agent, model, &limits, prompt, read, started, &self.room)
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
    ) -> Result<(T, bool), String> {
        const MOST_CUTS: usize = 5;
        let started = Instant::now();
        let deadline = started + self.timeout;
        let mut seen = 0;
        let mut corrected = false;
        let mut cuts = 0;
        loop {
            let text = self
                .answer(agent, model, limits, &mut seen, started, room)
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
            let accepted: PaseoMessageAccepted = match tokio::time::timeout(
                left,
                self.call(
                    PaseoRpc::send_message(id(), agent, &id(), &body),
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
            if let Some((text, last)) = last_words(&page, *seen) {
                *seen = last;
                return Ok(Some(text));
            }
            if resting_since.get_or_insert_with(Instant::now).elapsed() > SILENCE {
                return Ok(None);
            }
        }
        Err("the session took too long".to_owned())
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

/// The assistant text at the end of the page, if it is newer than `seen`.
fn last_words(page: &PaseoTimelinePage, seen: u64) -> Option<(String, u64)> {
    let mut parts: Vec<&str> = Vec::new();
    let mut last = seen;
    for entry in page.entries.iter().rev().filter(|e| e.seq_end > seen) {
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
        serde_json::from_value(
            serde_json::json!({"direction": "tail", "projection": "projected", "entries": entries}),
        )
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
