//! Durable publication attempts for one exact review scope.
//!
//! A result's GitHub post and mark are bound to the exact review inputs and to
//! the attempt identity that produced them. The record is written before the
//! post so a restart can read back the accepted post by its exact marker
//! instead of restoring a head-only result or posting a duplicate.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::pending::{scope, stable_hash};
use crate::report::Outcome;
use crate::room::PullRequest;

/// One published or intended result within an attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    /// Exact hidden marker embedded in the GitHub review post.
    pub marker: String,
    /// GitHub status state intended for the mark.
    pub state: String,
    /// Visible mark description.
    pub text: String,
    /// Whether a review post is part of this result.
    pub post_expected: bool,
}

/// How far one separate network effect got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptState {
    /// No effect was attempted yet.
    #[default]
    None,
    /// Dispatch was attempted and its outcome is not yet settled.
    Attempted,
    /// The effect is confirmed present.
    Accepted,
    /// The service proved it refused the effect without accepting it.
    Refused,
}

/// Exact commit status payload dispatched for one review attempt.
///
/// Recovery must reconcile against this payload and the commit it targeted,
/// not against a newer commit's mark or an earlier identical status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusDispatch {
    /// Commit SHA the status was written to.
    pub head: String,
    /// Status state sent to GitHub.
    pub state: String,
    /// Exact status description sent to GitHub.
    pub text: String,
    /// Review attempt that owned the status write.
    pub attempt: String,
    /// Attempt-specific target URL carried by the status.
    pub target_url: String,
    /// When the write was prepared, before dispatch.
    pub at: Timestamp,
}

/// Receipt for one separately reconciled effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Receipt {
    /// Current state of this effect.
    pub state: ReceiptState,
    /// Optional bounded detail from the last refusal.
    #[serde(default)]
    pub detail: String,
    /// Exact dispatched commit status, when this receipt belongs to a status.
    #[serde(default)]
    pub dispatch: Option<StatusDispatch>,
}

/// Publication state for one exact review scope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    /// Repository.
    pub repository: String,
    /// Pull request number.
    pub number: u64,
    /// Reviewed base.
    pub base: String,
    /// Reviewed head.
    pub head: String,
    /// Reviewed title.
    pub title: String,
    /// Reviewed body.
    pub body: String,
    /// Review policy.
    pub policy: String,
    /// Attempt identity reused across restarts until this scope completes.
    pub attempt: String,
    /// Whether the last result's mark has already been accepted.
    pub mark_set: bool,
    /// Last result prepared for publication.
    #[serde(default)]
    pub last: Option<Last>,
    /// Explicit `/desk review` orders admitted by this attempt.
    #[serde(default)]
    pub admitted_orders: Vec<String>,
    /// Separate receipt for the comment post.
    #[serde(default)]
    pub post_receipt: Receipt,
    /// Separate receipt for the commit status write.
    #[serde(default)]
    pub status_receipt: Receipt,
}

impl Record {
    /// Start a fresh attempt for these exact inputs.
    #[must_use]
    pub fn new(pr: &PullRequest, policy: &str) -> Self {
        Self::with_attempt(pr, policy, uuid::Uuid::now_v7().to_string())
    }

    /// Bind a publication record to the durable review attempt that owns it.
    #[must_use]
    pub fn with_attempt(pr: &PullRequest, policy: &str, attempt: String) -> Self {
        Self {
            repository: pr.repository.clone(),
            number: pr.number,
            base: pr.base.clone(),
            head: pr.head.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            policy: policy.to_owned(),
            attempt,
            mark_set: false,
            last: None,
            admitted_orders: Vec::new(),
            post_receipt: Receipt::default(),
            status_receipt: Receipt::default(),
        }
    }

    fn matches(&self, pr: &PullRequest, policy: &str) -> bool {
        self.repository == pr.repository
            && self.number == pr.number
            && self.base == pr.base
            && self.head == pr.head
            && self.title == pr.title
            && self.body == pr.body
            && self.policy == policy
    }
}

fn file_name(pr: &PullRequest, policy: &str) -> String {
    format!(
        "publish-{}-{}-{}.json",
        pr.repository.replace('/', "__"),
        pr.number,
        scope(pr, policy)
    )
}

fn path(folder: &Path, pr: &PullRequest, policy: &str) -> PathBuf {
    folder.join("publication").join(file_name(pr, policy))
}

/// Stable digest of one result and what was not checked.
#[must_use]
pub fn result_key(outcome: &Outcome, missed: &[String]) -> String {
    let text =
        serde_json::to_string(&json!({"outcome": outcome, "missed": missed})).unwrap_or_default();
    format!("{:016x}", stable_hash(&text))
}

/// Read publication state for these exact inputs.
///
/// # Errors
/// Refuses unreadable, invalid or mismatched records instead of overwriting
/// them as absent.
pub fn load(folder: &Path, pr: &PullRequest, policy: &str) -> Result<Option<Record>, String> {
    let file = path(folder, pr, policy);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "the publication record {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let record: Record = serde_json::from_str(&text).map_err(|error| {
        format!(
            "the publication record {} is not valid: {error}",
            file.display()
        )
    })?;
    if !record.matches(pr, policy) {
        return Err(format!(
            "the publication record {} belongs to other inputs",
            file.display()
        ));
    }
    Ok(Some(record))
}

/// Write publication state atomically, refusing invalid existing records.
///
/// # Errors
/// Says why the record could not be written or was unsafe to replace.
pub fn save(folder: &Path, record: &Record, pr: &PullRequest, policy: &str) -> Result<(), String> {
    if !record.matches(pr, policy) {
        return Err("refusing to write a publication record for other inputs".to_owned());
    }
    let file = path(folder, pr, policy);
    match load(folder, pr, policy)? {
        Some(existing) if existing.attempt != record.attempt => {
            return Err(format!(
                "the publication record {} belongs to another attempt",
                file.display()
            ));
        }
        _ => {}
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let new = file.with_extension("new");
    let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    fs::write(&new, bytes)
        .and_then(|()| fs::rename(new, file))
        .map_err(|error| error.to_string())
}

/// Remove finished publication state for these exact inputs.
///
/// # Errors
/// Refuses to remove an unreadable, invalid or mismatched record.
pub fn remove(folder: &Path, pr: &PullRequest, policy: &str) -> Result<(), String> {
    let file = path(folder, pr, policy);
    match load(folder, pr, policy)? {
        Some(_) => fs::remove_file(&file).map_err(|error| error.to_string()),
        None => Ok(()),
    }
}

/// Durable consumption of explicit `/desk review` orders by GitHub id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OrderBook {
    /// Repository.
    pub repository: String,
    /// Pull request number.
    pub number: u64,
    /// GitHub ids of orders already admitted by an attempt.
    #[serde(default)]
    pub consumed: Vec<String>,
}

fn orders_path(folder: &Path, pr: &PullRequest) -> PathBuf {
    folder.join("orders").join(format!(
        "orders-{}-{}.json",
        pr.repository.replace('/', "__"),
        pr.number
    ))
}

/// Read consumed order ids for one pull request.
///
/// # Errors
/// Refuses an unreadable, invalid or mismatched order record.
pub fn load_orders(folder: &Path, pr: &PullRequest) -> Result<Option<OrderBook>, String> {
    let file = orders_path(folder, pr);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "the order record {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let book: OrderBook = serde_json::from_str(&text)
        .map_err(|error| format!("the order record {} is not valid: {error}", file.display()))?;
    if book.repository != pr.repository || book.number != pr.number {
        return Err(format!(
            "the order record {} belongs to another pull request",
            file.display()
        ));
    }
    Ok(Some(book))
}

/// Write consumed order ids atomically.
///
/// # Errors
/// Says why the record could not be written.
pub fn save_orders(folder: &Path, book: &OrderBook) -> Result<(), String> {
    let pr = PullRequest {
        repository: book.repository.clone(),
        number: book.number,
        title: String::new(),
        body: String::new(),
        base: String::new(),
        head: String::new(),
    };
    let file = orders_path(folder, &pr);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let new = file.with_extension("new");
    let bytes = serde_json::to_vec(book).map_err(|error| error.to_string())?;
    fs::write(&new, bytes)
        .and_then(|()| fs::rename(new, file))
        .map_err(|error| error.to_string())
}

/// Persist that these explicit order ids were admitted by a durable attempt.
///
/// # Errors
/// Says why the existing record was unsafe or could not be written.
pub fn consume_orders(folder: &Path, pr: &PullRequest, ids: &[String]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut book = load_orders(folder, pr)?.unwrap_or_else(|| OrderBook {
        repository: pr.repository.clone(),
        number: pr.number,
        consumed: Vec::new(),
    });
    let mut set: BTreeSet<String> = book.consumed.into_iter().collect();
    for id in ids {
        if !id.is_empty() {
            set.insert(id.clone());
        }
    }
    book.consumed = set.into_iter().collect();
    save_orders(folder, &book)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SupersededRecord {
    repository: String,
    number: u64,
    base: String,
    head: String,
    title: String,
    body: String,
    policy: String,
}

fn superseded_path(folder: &Path, pr: &PullRequest, policy: &str) -> PathBuf {
    folder.join("review-superseded").join(format!(
        "superseded-{}-{}-{}.json",
        pr.repository.replace('/', "__"),
        pr.number,
        scope(pr, policy)
    ))
}

/// Remember that the current effective policy superseded an older attempt for
/// these exact pull request inputs.
///
/// # Errors
/// Says why the marker could not be written.
pub fn mark_superseded(folder: &Path, pr: &PullRequest, policy: &str) -> Result<(), String> {
    let file = superseded_path(folder, pr, policy);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let marker = SupersededRecord {
        repository: pr.repository.clone(),
        number: pr.number,
        base: pr.base.clone(),
        head: pr.head.clone(),
        title: pr.title.clone(),
        body: pr.body.clone(),
        policy: policy.to_owned(),
    };
    let new = file.with_extension("new");
    let bytes = serde_json::to_vec(&marker).map_err(|error| error.to_string())?;
    fs::write(&new, bytes)
        .and_then(|()| fs::rename(new, file))
        .map_err(|error| error.to_string())
}

/// Whether a verified supersession marker exists for this exact scope.
///
/// # Errors
/// Refuses an unreadable or invalid marker.
pub fn superseded(folder: &Path, pr: &PullRequest, policy: &str) -> Result<bool, String> {
    let file = superseded_path(folder, pr, policy);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "the supersession marker {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let marker: SupersededRecord = serde_json::from_str(&text).map_err(|error| {
        format!(
            "the supersession marker {} is not valid: {error}",
            file.display()
        )
    })?;
    if marker.repository != pr.repository
        || marker.number != pr.number
        || marker.base != pr.base
        || marker.head != pr.head
        || marker.title != pr.title
        || marker.body != pr.body
        || marker.policy != policy
    {
        return Err(format!(
            "the supersession marker {} belongs to other inputs",
            file.display()
        ));
    }
    Ok(true)
}

/// Clear a supersession marker once the new attempt has a durable result.
///
/// # Errors
/// Says why the marker could not be removed.
pub fn clear_superseded(folder: &Path, pr: &PullRequest, policy: &str) -> Result<(), String> {
    let file = superseded_path(folder, pr, policy);
    match fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::Mark;

    fn pr() -> PullRequest {
        PullRequest {
            repository: "owner/name".to_owned(),
            number: 7,
            title: "A change".to_owned(),
            body: "Body".to_owned(),
            base: "b".repeat(40),
            head: "h".repeat(40),
        }
    }

    fn outcome(mark: Mark) -> Outcome {
        Outcome {
            mark,
            blocking: vec![],
            suggestions: vec![],
            open_questions: vec![],
            left_out: vec![],
        }
    }

    #[test]
    fn records_bind_exact_inputs_attempt_and_refuse_tampering() {
        let folder = tempfile::tempdir().unwrap();
        let pr = pr();
        let policy = "policy";
        let record = Record::new(&pr, policy);
        save(folder.path(), &record, &pr, policy).unwrap();
        assert_eq!(
            load(folder.path(), &pr, policy).unwrap().unwrap().attempt,
            record.attempt
        );

        let mut other_attempt = record.clone();
        other_attempt.attempt = "other".to_owned();
        assert!(
            save(folder.path(), &other_attempt, &pr, policy)
                .unwrap_err()
                .contains("another attempt")
        );
        let mut mismatched = record.clone();
        mismatched.body = "Changed".to_owned();
        assert!(save(folder.path(), &mismatched, &pr, policy).is_err());

        let mut changed = pr.clone();
        changed.head = "x".repeat(40);
        assert!(load(folder.path(), &changed, policy).unwrap().is_none());

        let file = path(folder.path(), &pr, policy);
        std::fs::write(&file, b"not json").unwrap();
        assert!(load(folder.path(), &pr, policy).is_err());
        assert!(remove(folder.path(), &pr, policy).is_err());
    }

    #[test]
    fn result_keys_cover_the_outcome_and_missing_roles() {
        let passed = outcome(Mark::Passed);
        let yellow = outcome(Mark::NeedsPerson("a person must look".to_owned()));
        let missing = ["specialist missing: REV DB".to_owned()];
        assert_ne!(result_key(&passed, &[]), result_key(&yellow, &[]));
        assert_ne!(result_key(&passed, &[]), result_key(&passed, &missing));
    }
}
