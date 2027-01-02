//! The one durable record of a pull request's review attempt.
//!
//! Every request is written before a session starts and settled when its
//! receipt arrives. A completed answer is kept for the same pull request
//! inputs, so a retry resumes only missing work and never repeats a request
//! whose outcome is unknown.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use jiff::{Timestamp, ToSpan};
use serde::{Deserialize, Serialize};

use crate::report::{Question, Report};
use crate::room::{PullRequest, key};
use crate::session::{Disposition, Seat};

/// The record shape this desk writes and reads.
pub const SCHEMA_VERSION: u32 = 1;

/// Serialises replacement of one current attempt record inside this process.
static REPLACE_LOCK: Mutex<()> = Mutex::new(());

/// Where one request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// The session was requested and no terminal receipt was recorded.
    Started,
    /// A usable answer was accepted.
    Done,
    /// The request ended without an answer.
    Failed,
}

/// The checker's request in one attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checker {
    /// The attempt this request belongs to.
    pub attempt: String,
    /// The request's own id.
    pub request: String,
    /// Where it stands.
    pub status: Status,
    /// Model failures seen while filling the request.
    pub failures: Vec<String>,
    /// The model that answered.
    pub seat: Option<Seat>,
    /// The accepted report.
    pub report: Option<Report>,
}

impl Checker {
    fn check(&self, attempt: &str) -> Result<(), String> {
        if self.attempt != attempt {
            return Err("the checker request belongs to another attempt".to_owned());
        }
        if self.request.is_empty() {
            return Err("the checker request has no id".to_owned());
        }
        match self.status {
            Status::Started => {
                if self.seat.is_some() || self.report.is_some() || !self.failures.is_empty() {
                    return Err("a started checker request carries a receipt".to_owned());
                }
            }
            Status::Done => {
                if self.seat.is_none() || self.report.is_none() {
                    return Err("a done checker request has no answer".to_owned());
                }
            }
            Status::Failed => {
                if self.seat.is_some() || self.report.is_some() {
                    return Err("a failed checker request carries an answer".to_owned());
                }
            }
        }
        Ok(())
    }
}

/// One advisor's request in one attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Advisor {
    /// The attempt this request belongs to.
    pub attempt: String,
    /// The request's own id.
    pub request: String,
    /// The listed advisor name.
    pub specialist: String,
    /// Where it stands.
    pub status: Status,
    /// The questions it was asked, in numbered order.
    pub questions: Vec<Question>,
    /// Model failures seen while filling the request.
    pub failures: Vec<String>,
    /// Why no answer was accepted, when failed.
    pub error: Option<String>,
    /// The model that answered.
    pub seat: Option<Seat>,
    /// The accepted report.
    pub report: Option<Report>,
}

impl Advisor {
    fn check(&self, attempt: &str) -> Result<(), String> {
        if self.attempt != attempt {
            return Err(format!(
                "the advisor `{}` request belongs to another attempt",
                self.specialist
            ));
        }
        if self.specialist.is_empty() {
            return Err("an advisor request has no specialist".to_owned());
        }
        if self.request.is_empty() {
            return Err(format!(
                "the advisor `{}` request has no id",
                self.specialist
            ));
        }
        match self.status {
            Status::Started => {
                if self.seat.is_some()
                    || self.report.is_some()
                    || self.error.is_some()
                    || !self.failures.is_empty()
                {
                    return Err(format!(
                        "a started advisor request for `{}` carries a receipt",
                        self.specialist
                    ));
                }
            }
            Status::Done => {
                if self.seat.is_none() || self.report.is_none() || self.error.is_some() {
                    return Err(format!(
                        "a done advisor request for `{}` has no answer",
                        self.specialist
                    ));
                }
            }
            Status::Failed => {
                if self.seat.is_some() || self.report.is_some() || self.error.is_none() {
                    return Err(format!(
                        "a failed advisor request for `{}` has no reason",
                        self.specialist
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The identity of a publication written before it reaches GitHub.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    /// The attempt that owns this publication.
    pub attempt: String,
    /// The durable receipt token in the review post and final status.
    pub token: String,
    /// The resolved result word: `passed`, `changes`, `look` or `none`.
    pub result: String,
    /// The exact frozen GitHub status state for this publication.
    pub state: String,
    /// The exact frozen GitHub status text for this publication.
    pub text: String,
    /// Whether a review post belongs to this publication.
    pub post: bool,
    /// Whether one status dispatch was already attempted for this token.
    #[serde(default)]
    pub status_attempted: bool,
    /// When a definitively refused status may be tried once again.
    #[serde(default)]
    pub retry_after: Option<String>,
    /// Whether the attempt becomes finished after the status is acknowledged.
    pub complete: bool,
    /// The model failures seen while filling this attempt's requests.
    #[serde(default)]
    pub failures: Vec<String>,
    /// How many consultation sessions and failures this attempt covered.
    #[serde(default)]
    pub specialists: usize,
    /// How many blocking findings the result named.
    #[serde(default)]
    pub blocking: usize,
    /// How many open questions the result named.
    #[serde(default)]
    pub questions: usize,
    /// How many suggestions the result named.
    #[serde(default)]
    pub suggestions: usize,
    /// Whether the pull request was still open after the review.
    #[serde(default)]
    pub open: bool,
    /// `owner/name`.
    pub repository: String,
    /// The pull request number.
    pub number: u64,
    /// The reviewed base commit.
    pub base: String,
    /// The reviewed head commit.
    pub head: String,
    /// The reviewed title.
    pub title: String,
    /// The reviewed description.
    pub body: String,
    /// The review policy fingerprint.
    pub policy: String,
}

impl Publication {
    fn check(&self, record: &Record) -> Result<(), String> {
        if self.attempt != record.attempt {
            return Err("the pending publication belongs to another attempt".to_owned());
        }
        if self.token.is_empty() {
            return Err("the pending publication has no token".to_owned());
        }
        if !["passed", "changes", "look", "none"].contains(&self.result.as_str()) {
            return Err("the pending publication has an unfamiliar result".to_owned());
        }
        if !["success", "failure", "pending", "error"].contains(&self.state.as_str())
            || self.text.is_empty()
            || self.text.chars().count() > 140
        {
            return Err("the pending publication has an invalid status".to_owned());
        }
        if let Some(retry) = &self.retry_after
            && retry.parse::<Timestamp>().is_err()
        {
            return Err("the pending publication has an invalid retry time".to_owned());
        }
        if self.repository != record.repository
            || self.number != record.number
            || self.base != record.base
            || self.head != record.head
            || self.title != record.title
            || self.body != record.body
            || self.policy != record.policy
        {
            return Err("the pending publication belongs to other inputs".to_owned());
        }
        Ok(())
    }
}

/// The exact conversation whose last turn reached the account limit.
/// No user text, account details or conversation transcript are copied here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limited {
    pub(crate) attempt: String,
    pub(crate) workspace: String,
    pub(crate) room: String,
    pub(crate) agent: String,
    pub(crate) model: crate::settings::Model,
    pub(crate) seen: u64,
    pub(crate) role: String,
}

/// The authoritative record of one pull request's review attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// The record shape.
    pub schema_version: u32,
    /// The attempt's own id.
    pub attempt: String,
    /// `owner/name`.
    pub repository: String,
    /// The pull request number.
    pub number: u64,
    /// The reviewed base commit.
    pub base: String,
    /// The reviewed head commit.
    pub head: String,
    /// The title the reviewer was given.
    pub title: String,
    /// The description the reviewer was given.
    pub body: String,
    /// When the attempt was first recorded.
    pub started: String,
    /// The review policy fingerprint this attempt used.
    #[serde(default)]
    pub policy: String,
    /// The newest explicit review order this attempt started for.
    #[serde(default)]
    pub order: Option<String>,
    /// The checker's request, once it has started.
    pub checker: Option<Checker>,
    /// Every advisor request, in the order each role first started.
    pub advisors: Vec<Advisor>,
    /// A publication whose effect has not been acknowledged locally.
    #[serde(default)]
    pub publication: Option<Publication>,
    /// Whether the result was posted and marked, or became final without retry.
    pub finished: bool,
    /// Required advice for which no independent session could even start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting_for: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) limited: BTreeMap<String, Limited>,
}

impl Record {
    /// Check that the record is one consistent attempt.
    ///
    /// # Errors
    /// Names the inconsistent field without naming a private path.
    pub fn check(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err("the review attempt record has an unfamiliar schema".to_owned());
        }
        if self.attempt.trim().is_empty() {
            return Err("the review attempt record has no attempt id".to_owned());
        }
        if self.repository.trim().is_empty()
            || self.number == 0
            || self.base.is_empty()
            || self.head.is_empty()
        {
            return Err("the review attempt record has incomplete inputs".to_owned());
        }
        if self.started.is_empty() {
            return Err("the review attempt record has no start".to_owned());
        }
        if let Some(order) = &self.order
            && order.parse::<Timestamp>().is_err()
        {
            return Err("the review attempt record has an invalid order time".to_owned());
        }
        if let Some(publication) = &self.publication {
            publication.check(self)?;
        }
        if self.finished && self.publication.is_some() {
            return Err("a settled record still has a pending publication".to_owned());
        }
        let mut requests = BTreeSet::new();
        if let Some(checker) = &self.checker {
            checker.check(&self.attempt)?;
            if !requests.insert(checker.request.as_str()) {
                return Err("two requests share one id".to_owned());
            }
        }
        let mut names = BTreeSet::new();
        for advisor in &self.advisors {
            advisor.check(&self.attempt)?;
            if !names.insert(advisor.specialist.as_str()) {
                return Err(format!(
                    "more than one request names `{}`",
                    advisor.specialist
                ));
            }
            if !requests.insert(advisor.request.as_str()) {
                return Err("two requests share one id".to_owned());
            }
        }
        let mut agents = BTreeSet::new();
        let original = self.limited.values().next();
        for (role, turn) in &self.limited {
            if turn.attempt != self.attempt
                || role.is_empty()
                || role != &turn.role
                || turn.agent.is_empty()
                || turn.seen == 0
                || turn.workspace.is_empty()
                || turn.room.is_empty()
                || !agents.insert(&turn.agent)
                || original.is_some_and(|first| {
                    first.room != turn.room || first.workspace != turn.workspace
                })
            {
                return Err("the saved limited chat belongs to a different review".into());
            }
        }
        if self.finished && self.has_started() {
            return Err("a settled record still has a started request".to_owned());
        }
        Ok(())
    }

    /// Whether this record is for the same pull request inputs.
    #[must_use]
    pub fn same_inputs(&self, pr: &PullRequest) -> bool {
        self.repository == pr.repository
            && self.number == pr.number
            && self.base == pr.base
            && self.head == pr.head
            && self.title == pr.title
            && self.body == pr.body
    }

    /// The explicit order timestamp this attempt started for, if any.
    #[must_use]
    pub fn order_at(&self) -> Option<Timestamp> {
        self.order.as_deref().and_then(|at| at.parse().ok())
    }

    /// Whether any request lacks a terminal receipt.
    #[must_use]
    pub fn has_started(&self) -> bool {
        self.checker
            .as_ref()
            .is_some_and(|checker| checker.status == Status::Started)
            || self
                .advisors
                .iter()
                .any(|advisor| advisor.status == Status::Started)
    }
}

/// The file that holds the one record of a pull request.
#[must_use]
pub fn path(folder: &Path, pr: &PullRequest) -> PathBuf {
    folder
        .join("attempts")
        .join(format!("{}.json", key(&pr.repository, pr.number)))
}

fn write_new(file: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("the review record folder: {error}"))?;
    }
    let mut handle = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .map_err(|error| format!("the review record could not be written: {error}"))?;
    handle
        .write_all(bytes)
        .and_then(|()| handle.sync_all())
        .map_err(|error| format!("the review record could not be written: {error}"))
}

fn save_to(file: &Path, record: &Record) -> Result<(), String> {
    let text = serde_json::to_vec(record)
        .map_err(|error| format!("the review record could not be written: {error}"))?;
    let new = file.with_extension(format!("new-{}", uuid::Uuid::now_v7().simple()));
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("the review record folder: {error}"))?;
    }
    let mut handle = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&new)
        .map_err(|error| format!("the review record could not be written: {error}"))?;
    if let Err(error) = handle.write_all(&text).and_then(|()| handle.sync_all()) {
        let _ = fs::remove_file(&new);
        return Err(format!("the review record could not be written: {error}"));
    }
    drop(handle);
    if let Err(error) = fs::rename(&new, file) {
        let _ = fs::remove_file(&new);
        return Err(format!("the review record could not be written: {error}"));
    }
    Ok(())
}

/// Read one record, refusing any unfamiliar or inconsistent file untouched.
///
/// # Errors
/// Says that the record could not be read, without naming a private path.
pub fn read(folder: &Path, pr: &PullRequest) -> Result<Option<Record>, String> {
    let file = path(folder, pr);
    let bytes = match fs::read(&file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("the review attempt record could not be read".to_owned()),
    };
    let text =
        String::from_utf8(bytes).map_err(|_| "the review attempt record is not text".to_owned())?;
    let record: Record = serde_json::from_str(&text)
        .map_err(|_| "the review attempt record is unfamiliar".to_owned())?;
    record.check()?;
    if record.repository != pr.repository || record.number != pr.number {
        return Err("the review attempt record belongs to another pull request".to_owned());
    }
    Ok(Some(record))
}

/// Old draft desk evidence for one pull request. Its bytes are never changed,
/// converted or replayed; the affected pull request is held alone.
///
/// # Errors
/// Says that the desk folder itself could not be read.
pub fn draft_evidence(folder: &Path, pr: &PullRequest) -> Result<bool, String> {
    let key = key(&pr.repository, pr.number);
    for (dir, name) in [
        ("records", format!("record-{key}.json")),
        ("owners", format!("owner-{key}.json")),
        ("orders", format!("orders-{key}.json")),
    ] {
        let path = folder.join(dir).join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("the review folder could not be read".to_owned()),
        }
    }
    for (dir, prefix) in [
        ("results", format!("pending-{key}-")),
        ("review-guards", format!("pending-{key}-")),
        ("publication", format!("publish-{key}-")),
    ] {
        let path = folder.join(dir);
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("the review folder could not be read".to_owned()),
        };
        for entry in entries {
            let entry = entry.map_err(|_| "the review folder could not be read".to_owned())?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with(&prefix) && name.ends_with(".json") {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Keep an earlier finished or safely replaceable unstarted record under the
/// history folder before a newer request gets its own authoritative record.
///
/// # Errors
/// Refuses to touch a path whose bytes cannot be preserved.
pub fn archive(folder: &Path, pr: &PullRequest, record: &Record) -> Result<(), String> {
    let source = path(folder, pr);
    let bytes =
        fs::read(&source).map_err(|_| "the earlier review record could not be read".to_owned())?;
    let historical = folder.join("attempts/history").join(format!(
        "{}-{}.json",
        key(&pr.repository, pr.number),
        record.attempt
    ));
    if historical.exists() {
        let old = fs::read(&historical)
            .map_err(|_| "the earlier review record could not be preserved".to_owned())?;
        if old != bytes {
            return Err("the earlier review record could not be preserved".to_owned());
        }
    } else {
        write_new(&historical, &bytes)?;
    }
    Ok(())
}

/// The live attempt record, kept consistent on disk before every launch.
#[derive(Debug)]
pub struct Journal {
    file: PathBuf,
    record: Mutex<Record>,
}

impl Journal {
    /// Start a new attempt record and write it before any session starts. An
    /// existing record is never replaced here.
    ///
    /// # Errors
    /// Says that an existing record was kept or the new one could not be written.
    pub fn create(
        folder: &Path,
        pr: &PullRequest,
        started: Timestamp,
        policy: &str,
        order: Option<&str>,
    ) -> Result<Self, String> {
        let record = Record {
            schema_version: SCHEMA_VERSION,
            attempt: uuid::Uuid::now_v7().to_string(),
            repository: pr.repository.clone(),
            number: pr.number,
            base: pr.base.clone(),
            head: pr.head.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            started: started.to_string(),
            policy: policy.to_owned(),
            order: order.map(str::to_owned),
            checker: None,
            advisors: Vec::new(),
            publication: None,
            finished: false,
            waiting_for: vec![],
            limited: BTreeMap::new(),
        };
        record.check()?;
        let bytes = serde_json::to_vec(&record)
            .map_err(|error| format!("the review record could not be written: {error}"))?;
        let file = path(folder, pr);
        write_new(&file, &bytes)?;
        Ok(Self {
            file,
            record: Mutex::new(record),
        })
    }

    /// Replace the matching current attempt record with a new attempt under
    /// one atomic write. A changed or unfamiliar file is left untouched.
    ///
    /// # Errors
    /// Refuses a changed, unfamiliar or missing record, or a save that fails.
    pub fn replace(
        folder: &Path,
        pr: &PullRequest,
        old: &Record,
        started: Timestamp,
        policy: &str,
        order: Option<&str>,
    ) -> Result<Self, String> {
        let record = Record {
            schema_version: SCHEMA_VERSION,
            attempt: uuid::Uuid::now_v7().to_string(),
            repository: pr.repository.clone(),
            number: pr.number,
            base: pr.base.clone(),
            head: pr.head.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            started: started.to_string(),
            policy: policy.to_owned(),
            order: order.map(str::to_owned),
            checker: None,
            advisors: Vec::new(),
            publication: None,
            finished: false,
            waiting_for: vec![],
            limited: BTreeMap::new(),
        };
        record.check()?;
        let bytes = serde_json::to_vec(&record)
            .map_err(|error| format!("the review record could not be written: {error}"))?;
        let file = path(folder, pr);
        let _guard = REPLACE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = fs::read(&file).map_err(|_| {
            "the earlier review record changed before it could be replaced".to_owned()
        })?;
        let current: serde_json::Value = serde_json::from_slice(&current).map_err(|_| {
            "the earlier review record changed before it could be replaced".to_owned()
        })?;
        let expected = serde_json::to_value(old)
            .map_err(|_| "the earlier review record could not be read".to_owned())?;
        if current != expected {
            return Err("the earlier review record changed before it could be replaced".to_owned());
        }
        let new = file.with_extension(format!("new-{}", uuid::Uuid::now_v7().simple()));
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("the review record folder: {error}"))?;
        }
        let mut handle = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&new)
            .map_err(|error| format!("the review record could not be written: {error}"))?;
        if let Err(error) = handle.write_all(&bytes).and_then(|()| handle.sync_all()) {
            let _ = fs::remove_file(&new);
            return Err(format!("the review record could not be written: {error}"));
        }
        drop(handle);
        if let Err(error) = fs::rename(&new, &file) {
            let _ = fs::remove_file(&new);
            return Err(format!("the review record could not be written: {error}"));
        }
        Ok(Self {
            file,
            record: Mutex::new(record),
        })
    }

    /// Resume a record that was read and checked.
    #[must_use]
    pub fn load(folder: &Path, pr: &PullRequest, record: Record) -> Self {
        Self {
            file: path(folder, pr),
            record: Mutex::new(record),
        }
    }

    /// A copy of the current record.
    #[must_use]
    pub fn snapshot(&self) -> Record {
        self.record
            .lock()
            .map_or_else(|e| e.into_inner().clone(), |record| record.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Record> {
        self.record
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn save(&self, record: &Record) -> Result<(), String> {
        save_to(&self.file, record)
    }

    pub(crate) fn remember_limit(&self, mut turn: Limited) -> Result<(), String> {
        let mut record = self.lock();
        turn.attempt = record.attempt.clone();
        if record
            .limited
            .get(&turn.role)
            .is_some_and(|prev| prev.agent != turn.agent || prev.seen >= turn.seen)
        {
            return Err("the limited turn is not newer in its original chat".into());
        }
        let mut next = record.clone();
        next.limited.insert(turn.role.clone(), turn);
        next.check()?;
        self.save(&next)?;
        *record = next;
        Ok(())
    }

    /// Record the checker request before its session starts.
    ///
    /// # Errors
    /// Refuses a second open checker request or a record that cannot be saved.
    pub fn start_checker(&self) -> Result<String, String> {
        let mut record = self.lock();
        if record
            .checker
            .as_ref()
            .is_some_and(|checker| checker.status != Status::Failed)
        {
            return Err("the checker was already recorded for this attempt".to_owned());
        }
        let before = record.checker.clone();
        let request = uuid::Uuid::now_v7().to_string();
        record.checker = Some(Checker {
            attempt: record.attempt.clone(),
            request: request.clone(),
            status: Status::Started,
            failures: Vec::new(),
            seat: None,
            report: None,
        });
        if let Err(error) = self.save(&record) {
            record.checker = before;
            return Err(error);
        }
        Ok(request)
    }

    /// Accept and record the checker receipt for one request.
    ///
    /// # Errors
    /// Refuses a receipt that does not belong to the open request, or a save
    /// that fails. A session that may still run leaves the request Started.
    pub fn finish_checker(
        &self,
        request: &str,
        found: &Option<(Seat, Report)>,
        failures: &[String],
        disposition: Disposition,
    ) -> Result<(), String> {
        let mut record = self.lock();
        let attempt = record.attempt.clone();
        let before = record.clone();
        let Some(checker) = record.checker.as_mut() else {
            return Err("no checker request is open".to_owned());
        };
        if checker.attempt != attempt
            || checker.request != request
            || checker.status != Status::Started
        {
            return Err("the checker receipt does not belong to this attempt".to_owned());
        }
        if let Some((seat, report)) = found {
            checker.status = Status::Done;
            checker.seat = Some(seat.clone());
            checker.report = Some(report.clone());
            checker.failures = failures.to_vec();
        } else if disposition == Disposition::Uncertain {
            return Ok(());
        } else {
            checker.status = Status::Failed;
            checker.failures = failures.to_vec();
        }
        if let Some((seat, _)) = found {
            record.limited.retain(|_, t| t.agent != seat.agent);
        }
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(())
    }

    /// Record an advisor request before its session starts.
    ///
    /// # Errors
    /// Refuses a done or started request for the same advisor, or a save that
    /// fails. A failed request may be retried once its failure is recorded.
    pub fn start_advisor(&self, who: &str, questions: &[Question]) -> Result<String, String> {
        let mut record = self.lock();
        let before = record.clone();
        let attempt = record.attempt.clone();
        let request = uuid::Uuid::now_v7().to_string();
        let next = Advisor {
            attempt,
            request: request.clone(),
            specialist: who.to_owned(),
            status: Status::Started,
            questions: questions.to_vec(),
            failures: Vec::new(),
            error: None,
            seat: None,
            report: None,
        };
        if let Some(existing) = record
            .advisors
            .iter_mut()
            .find(|advisor| advisor.specialist == who)
        {
            if existing.status != Status::Failed {
                return Err(format!(
                    "the advisor `{who}` already has a request in this attempt"
                ));
            }
            *existing = next;
        } else {
            record.advisors.push(next);
        }
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(request)
    }

    /// Accept and record one advisor receipt for one request.
    ///
    /// # Errors
    /// Refuses a receipt that does not belong to the open request, or a save
    /// that fails. A session that may still run leaves the request Started.
    pub fn finish_advisor(
        &self,
        who: &str,
        request: &str,
        found: &Option<(Seat, Report)>,
        failures: &[String],
        disposition: Disposition,
    ) -> Result<(), String> {
        let mut record = self.lock();
        let attempt = record.attempt.clone();
        let before = record.clone();
        let Some(advisor) = record
            .advisors
            .iter_mut()
            .find(|advisor| advisor.specialist == who)
        else {
            return Err(format!("no advisor request is open for `{who}`"));
        };
        if advisor.attempt != attempt
            || advisor.request != request
            || advisor.status != Status::Started
        {
            return Err("the advisor receipt does not belong to this attempt".to_owned());
        }
        if let Some((seat, report)) = found {
            advisor.status = Status::Done;
            advisor.seat = Some(seat.clone());
            advisor.report = Some(report.clone());
            advisor.error = None;
            advisor.failures = failures.to_vec();
        } else if disposition == Disposition::Uncertain {
            return Ok(());
        } else {
            advisor.status = Status::Failed;
            advisor.error = Some(if failures.is_empty() {
                "no other company is available".to_owned()
            } else {
                failures.join("; ")
            });
            advisor.failures = failures.to_vec();
        }
        if let Some((seat, _)) = found {
            record.limited.retain(|_, t| t.agent != seat.agent);
        }
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(())
    }

    /// Persist the identity of a result before its post or status has an effect.
    ///
    /// # Errors
    /// Refuses a second pending publication, a finished record, an inconsistent
    /// identity, or a save that cannot complete.
    pub fn begin_publication(&self, publication: Publication) -> Result<(), String> {
        self.publish_waiting_for(publication, vec![])
    }

    pub(crate) fn publish_waiting_for(
        &self,
        publication: Publication,
        waiting: Vec<String>,
    ) -> Result<(), String> {
        let mut record = self.lock();
        if record.publication.is_some() {
            return Err("a publication is already pending for this attempt".to_owned());
        }
        if record.finished {
            return Err("a settled attempt cannot publish again".to_owned());
        }
        let before = record.clone();
        record.waiting_for = waiting;
        record.publication = Some(publication);
        if let Err(error) = record.check() {
            *record = before;
            return Err(error);
        }
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(())
    }

    /// Persist that the one status dispatch for this token is about to run.
    ///
    /// # Errors
    /// Refuses a missing publication or a save that cannot complete.
    pub fn publication_attempted(&self) -> Result<(), String> {
        let mut record = self.lock();
        let before = record.clone();
        let Some(publication) = record.publication.as_mut() else {
            return Err("no publication is pending for this attempt".to_owned());
        };
        publication.retry_after = None;
        publication.status_attempted = true;
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(())
    }

    /// A clear refusal proved the status was not accepted, so recovery may
    /// dispatch the same frozen token once again later.
    ///
    /// # Errors
    /// Refuses a missing publication or a save that cannot complete.
    pub fn publication_refused(&self) -> Result<(), String> {
        let mut record = self.lock();
        let before = record.clone();
        let Some(publication) = record.publication.as_mut() else {
            return Err("no publication is pending for this attempt".to_owned());
        };
        publication.status_attempted = false;
        publication.retry_after = Some((Timestamp::now() + 1.hour()).to_string());
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(())
    }

    /// Clear a publication only after its effects were acknowledged. Mark the
    /// attempt finished when the review had no missing work left.
    ///
    /// # Errors
    /// Refuses to finish an attempt that still has a started request, or a save
    /// that cannot complete.
    pub fn published(&self, complete: bool) -> Result<(), String> {
        let mut record = self.lock();
        let before = record.clone();
        if complete && record.has_started() {
            return Err("a review with a started request cannot be settled".to_owned());
        }
        record.publication = None;
        if complete {
            record.finished = true;
        }
        if let Err(error) = record.check() {
            *record = before;
            return Err(error);
        }
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(())
    }

    /// Mark the attempt settled after its final result was posted and marked.
    ///
    /// # Errors
    /// Refuses to settle an attempt that still has a started request.
    pub fn mark_finished(&self) -> Result<(), String> {
        let mut record = self.lock();
        record.check()?;
        if record.finished {
            return Ok(());
        }
        if record.has_started() {
            return Err("a review with a started request cannot be settled".to_owned());
        }
        let before = record.clone();
        record.finished = true;
        record.publication = None;
        if let Err(error) = self.save(&record) {
            *record = before;
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{Answer, Verdict};
    use crate::session::Seat as SessionSeat;
    use crate::settings::Model;

    fn pr(number: u64, head: &str) -> PullRequest {
        PullRequest {
            repository: "owner/name".to_owned(),
            number,
            title: "Title".to_owned(),
            body: String::new(),
            base: "base".to_owned(),
            head: head.to_owned(),
        }
    }

    fn seat(name: &str) -> SessionSeat {
        SessionSeat {
            agent: "agent".to_owned(),
            model: Model {
                company: "b".to_owned(),
                provider: "p".to_owned(),
                model: name.to_owned(),
                effort: None,
            },
            corrected: false,
            seconds: 1,
        }
    }

    fn report(question: bool) -> Report {
        Report {
            blocking: vec![],
            suggestions: vec![],
            questions: vec![],
            answers: if question {
                vec![Answer {
                    question: 1,
                    verdict: Verdict::NoProblem,
                    proof: "a:1".to_owned(),
                }]
            } else {
                vec![]
            },
            unread: vec![],
        }
    }

    #[test]
    fn a_receipt_from_another_request_or_attempt_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let record = pr(1, "head");
        let journal = Journal::create(folder, &record, Timestamp::now(), "p", None).unwrap();
        let request = journal.start_advisor("security", &[]).unwrap();
        let other = "00000000-0000-0000-0000-000000000000";
        assert!(
            journal
                .finish_advisor(
                    "security",
                    other,
                    &Some((seat("m"), report(false))),
                    &[],
                    Disposition::Clean
                )
                .is_err()
        );
        assert_eq!(
            journal.snapshot().advisors[0].status,
            Status::Started,
            "a late receipt changed the open request"
        );
        journal
            .finish_advisor(
                "security",
                &request,
                &Some((seat("m"), report(false))),
                &[],
                Disposition::Clean,
            )
            .unwrap();
        let settled = journal.snapshot();
        assert_eq!(settled.advisors[0].status, Status::Done);

        // A finished record is archived before a new attempt gets its own id;
        // an old receipt cannot join the new attempt.
        journal.published(true).unwrap();
        let old = journal.snapshot();
        archive(folder, &record, &old).unwrap();
        let next = Journal::replace(folder, &record, &old, Timestamp::now(), "p", None).unwrap();
        let next_request = next.start_advisor("security", &[]).unwrap();
        assert_ne!(request, next_request);
        assert!(
            next.finish_advisor(
                "security",
                &request,
                &Some((seat("m"), report(false))),
                &[],
                Disposition::Clean
            )
            .is_err()
        );
        assert_eq!(next.snapshot().advisors[0].status, Status::Started);
    }

    #[test]
    fn a_foreign_request_and_unfamiliar_record_are_refused_untouched() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let record = pr(2, "head");
        let journal = Journal::create(folder, &record, Timestamp::now(), "p", None).unwrap();
        let mut changed = journal.snapshot();
        changed.advisors.push(Advisor {
            attempt: "another-attempt".to_owned(),
            request: "request".to_owned(),
            specialist: "security".to_owned(),
            status: Status::Failed,
            questions: vec![],
            failures: vec![],
            error: Some("no model".to_owned()),
            seat: None,
            report: None,
        });
        assert!(
            changed
                .check()
                .unwrap_err()
                .contains("belongs to another attempt")
        );
        let file = path(folder, &record);
        let bytes = b"{\"schema_version\": 99, \"draft\": true}".to_vec();
        fs::write(&file, &bytes).unwrap();
        let error = read(folder, &record).unwrap_err();
        assert!(error.contains("unfamiliar"), "{error}");
        assert_eq!(
            fs::read(&file).unwrap(),
            bytes,
            "the unknown record changed"
        );
    }

    #[test]
    fn an_uncertain_session_leaves_the_request_started_and_cannot_settle() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let record = pr(3, "head");
        let journal = Journal::create(folder, &record, Timestamp::now(), "p", None).unwrap();
        let request = journal.start_advisor("security", &[]).unwrap();
        let failures = [format!(
            "REV SEC on m: no answer. Session {request} could not be stopped and may still run"
        )];
        journal
            .finish_advisor(
                "security",
                &request,
                &None,
                &failures,
                Disposition::Uncertain,
            )
            .unwrap();
        assert_eq!(journal.snapshot().advisors[0].status, Status::Started);
        assert!(
            journal
                .mark_finished()
                .unwrap_err()
                .contains("started request")
        );
        let saved = read(folder, &record).unwrap().unwrap();
        assert!(saved.has_started());
        assert_eq!(saved.advisors[0].questions, Vec::<Question>::new());
    }

    #[test]
    fn another_pull_request_record_and_a_pending_publication_are_preserved_checked() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let other = pr(6, "head");
        let here = pr(5, "head");
        let _foreign = Journal::create(folder, &other, Timestamp::now(), "p", None).unwrap();
        let foreign_bytes = fs::read(path(folder, &other)).unwrap();
        fs::create_dir_all(folder.join("attempts")).unwrap();
        fs::write(path(folder, &here), &foreign_bytes).unwrap();
        let error = read(folder, &here).unwrap_err();
        assert!(error.contains("another pull request"), "{error}");
        assert_eq!(fs::read(path(folder, &here)).unwrap(), foreign_bytes);

        let own = pr(7, "head");
        let journal = Journal::create(folder, &own, Timestamp::now(), "policy-1", None).unwrap();
        let request = journal.start_advisor("security", &[]).unwrap();
        journal
            .finish_advisor(
                "security",
                &request,
                &Some((seat("m"), report(false))),
                &[],
                Disposition::Clean,
            )
            .unwrap();
        let snapshot = journal.snapshot();
        journal
            .begin_publication(Publication {
                attempt: snapshot.attempt.clone(),
                token: "token-1".to_owned(),
                result: "passed".to_owned(),
                state: "success".to_owned(),
                text: "Passed".to_owned(),
                post: false,
                status_attempted: false,
                retry_after: None,
                complete: true,
                failures: vec![],
                specialists: 1,
                blocking: 0,
                questions: 0,
                suggestions: 0,
                open: true,
                repository: snapshot.repository.clone(),
                number: snapshot.number,
                base: snapshot.base.clone(),
                head: snapshot.head.clone(),
                title: snapshot.title.clone(),
                body: snapshot.body.clone(),
                policy: snapshot.policy.clone(),
            })
            .unwrap();
        let pending = read(folder, &own).unwrap().unwrap();
        assert_eq!(pending.publication.unwrap().token, "token-1");
        assert!(!pending.finished);
        journal.published(false).unwrap();
        assert!(!journal.snapshot().finished);
        assert!(journal.snapshot().publication.is_none());
    }

    #[test]
    fn archive_keeps_the_current_record_and_replacement_refuses_unfamiliar_bytes() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let record = pr(8, "head");
        let journal = Journal::create(folder, &record, Timestamp::now(), "p1", None).unwrap();
        let old = journal.snapshot();
        archive(folder, &record, &old).unwrap();
        let file = path(folder, &record);
        assert!(file.exists(), "archive removed the current record");
        assert_eq!(read(folder, &record).unwrap().unwrap().attempt, old.attempt);

        let foreign = b"{\"foreign\":true}".to_vec();
        fs::write(&file, &foreign).unwrap();
        let error =
            Journal::replace(folder, &record, &old, Timestamp::now(), "p2", None).unwrap_err();
        assert!(error.contains("replaced"), "{error}");
        assert_eq!(fs::read(&file).unwrap(), foreign);

        fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
        let next = Journal::replace(folder, &record, &old, Timestamp::now(), "p2", None).unwrap();
        assert_ne!(next.snapshot().attempt, old.attempt);
        assert_eq!(
            read(folder, &record).unwrap().unwrap().attempt,
            next.snapshot().attempt
        );
    }

    #[test]
    fn old_draft_evidence_is_found_for_only_the_affected_key() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let record = pr(4, "head");
        assert!(!draft_evidence(folder, &record).unwrap());
        let key = key("owner/name", 4);
        let cases = [
            format!("records/record-{key}.json"),
            format!("owners/owner-{key}.json"),
            format!("orders/orders-{key}.json"),
            format!("results/pending-{key}-1.json"),
            format!("review-guards/pending-{key}-1.json"),
            format!("publication/publish-{key}-1.json"),
        ];
        for relative in cases {
            let dir = folder.join(&relative);
            fs::create_dir_all(dir.parent().unwrap()).unwrap();
            fs::write(&dir, b"draft bytes").unwrap();
            assert!(draft_evidence(folder, &record).unwrap(), "{relative}");
            assert_eq!(fs::read(&dir).unwrap(), b"draft bytes");
            fs::remove_file(&dir).unwrap();
        }
        // Normal legacy results and another pull request's draft files do not block.
        fs::create_dir_all(folder.join("results")).unwrap();
        fs::write(
            folder.join(format!("results/{key}-0001.json")),
            b"{\"legacy\": true}",
        )
        .unwrap();
        fs::create_dir_all(folder.join("records")).unwrap();
        fs::write(folder.join("records/record-owner__name-40.json"), b"other").unwrap();
        assert!(!draft_evidence(folder, &record).unwrap());
    }
}
