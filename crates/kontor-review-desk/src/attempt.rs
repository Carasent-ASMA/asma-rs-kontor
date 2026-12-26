//! The one durable record of a pull request's review attempt.
//!
//! Every request is written before a session starts and settled when its
//! receipt arrives. A completed answer is kept for the same pull request
//! inputs, so a retry resumes only missing work and never repeats a request
//! whose outcome is unknown.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::report::{Question, Report};
use crate::room::{PullRequest, key};
use crate::session::Seat;

/// The record shape this desk writes and reads.
pub const SCHEMA_VERSION: u32 = 1;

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
    /// The checker's request, once it has started.
    pub checker: Option<Checker>,
    /// Every advisor request, in the order each role first started.
    pub advisors: Vec<Advisor>,
    /// Whether the result was posted and marked, or became final without retry.
    pub finished: bool,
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

fn save_to(file: &Path, record: &Record) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("the review record folder: {error}"))?;
    }
    let text = serde_json::to_vec(record)
        .map_err(|error| format!("the review record could not be written: {error}"))?;
    let new = file.with_extension("new");
    fs::write(&new, text)
        .map_err(|error| format!("the review record could not be written: {error}"))?;
    fs::rename(&new, file)
        .map_err(|error| format!("the review record could not be written: {error}"))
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

/// Mark one matching, already settled-by-receipts record finished.
pub fn settle(folder: &Path, pr: &PullRequest) {
    let Ok(Some(mut record)) = read(folder, pr) else {
        return;
    };
    if record.same_inputs(pr) && !record.finished && !record.has_started() {
        record.finished = true;
        let _ = save_to(&path(folder, pr), &record);
    }
}

/// The live attempt record, kept consistent on disk before every launch.
#[derive(Debug)]
pub struct Journal {
    file: PathBuf,
    record: Mutex<Record>,
}

impl Journal {
    /// Start a new attempt record and write it before any session starts.
    ///
    /// # Errors
    /// Says that the record could not be written.
    pub fn create(folder: &Path, pr: &PullRequest, started: Timestamp) -> Result<Self, String> {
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
            checker: None,
            advisors: Vec::new(),
            finished: false,
        };
        record.check()?;
        save_to(&path(folder, pr), &record)?;
        Ok(Self {
            file: path(folder, pr),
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
        } else if failures
            .iter()
            .any(|failure| failure.contains("may still run"))
        {
            return Ok(());
        } else {
            checker.status = Status::Failed;
            checker.failures = failures.to_vec();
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
        } else if failures
            .iter()
            .any(|failure| failure.contains("may still run"))
        {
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
        let before = record.finished;
        record.finished = true;
        if let Err(error) = self.save(&record) {
            record.finished = before;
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
        let journal = Journal::create(folder, &record, Timestamp::now()).unwrap();
        let request = journal.start_advisor("security", &[]).unwrap();
        let other = "00000000-0000-0000-0000-000000000000";
        assert!(
            journal
                .finish_advisor("security", other, &Some((seat("m"), report(false))), &[])
                .is_err()
        );
        assert_eq!(
            journal.snapshot().advisors[0].status,
            Status::Started,
            "a late receipt changed the open request"
        );
        journal
            .finish_advisor("security", &request, &Some((seat("m"), report(false))), &[])
            .unwrap();
        let settled = journal.snapshot();
        assert_eq!(settled.advisors[0].status, Status::Done);

        // The next attempt has its own id; an old receipt cannot join it.
        let next = Journal::create(folder, &record, Timestamp::now()).unwrap();
        let next_request = next.start_advisor("security", &[]).unwrap();
        assert_ne!(request, next_request);
        assert!(
            next.finish_advisor("security", &request, &Some((seat("m"), report(false))), &[])
                .is_err()
        );
        assert_eq!(next.snapshot().advisors[0].status, Status::Started);
    }

    #[test]
    fn a_foreign_request_and_unfamiliar_record_are_refused_untouched() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let record = pr(2, "head");
        let journal = Journal::create(folder, &record, Timestamp::now()).unwrap();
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
        let journal = Journal::create(folder, &record, Timestamp::now()).unwrap();
        let request = journal.start_advisor("security", &[]).unwrap();
        let failures = [format!(
            "REV SEC on m: no answer. Session {request} could not be stopped and may still run"
        )];
        journal
            .finish_advisor("security", &request, &None, &failures)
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
