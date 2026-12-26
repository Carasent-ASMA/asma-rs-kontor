//! One authoritative, versioned and atomically updated review record per
//! `(repository, pull request)`.
//!
//! Ownership, explicit orders, the unfinished checkpoint, publication receipts
//! and terminal proof live in one JSON document. Every update is a locked
//! compare-and-revision replace, so a crash sees either the old complete state
//! or the new complete state. The checker report and required consultation set
//! are separately retained in a content-addressed immutable proof file.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::launch;
use crate::pending::{self, Pending};
use crate::room::PullRequest;

/// Current durable record schema.
pub const SCHEMA_VERSION: u32 = 1;
const RECORDS: &str = "records";
const EVIDENCE: &str = "evidence";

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

/// One explicit review order acknowledged at a given time (legacy migration).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Superseded {
    /// Reviewed base commit.
    pub base: String,
    /// Reviewed head commit.
    pub head: String,
    /// Pull request title at supersession.
    pub title: String,
    /// Pull request body at supersession.
    pub body: String,
    /// Effective policy that superseded the older attempt.
    pub policy: String,
}

/// The single active review attempt for one pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    /// `owner/name`.
    pub repository: String,
    /// Pull request number.
    pub number: u64,
    /// Durable attempt identity.
    pub attempt: String,
    /// Review input and policy identity.
    pub scope: String,
    /// Reviewed base commit.
    pub base: String,
    /// Reviewed head commit.
    pub head: String,
    /// Pull request title at review time.
    pub title: String,
    /// Pull request body at review time.
    pub body: String,
    /// Canonical review policy identity.
    pub policy: String,
    /// Immutable proof digest once this attempt has retained coverage.
    #[serde(default)]
    pub evidence: Option<String>,
    /// Explicit orders this attempt must cover or transfer.
    #[serde(default)]
    pub admitted_orders: Vec<String>,
    /// Why the pull request is currently held, when it is.
    #[serde(default)]
    pub held: Option<String>,
    /// When the attempt was opened or last updated.
    pub at: Timestamp,
}

impl Attempt {
    /// Open one attempt over these exact review inputs.
    #[must_use]
    pub fn new(
        pr: &PullRequest,
        policy: &str,
        attempt: String,
        admitted_orders: Vec<String>,
        at: Timestamp,
    ) -> Self {
        Self {
            repository: pr.repository.clone(),
            number: pr.number,
            attempt,
            scope: pending::scope(pr, policy),
            base: pr.base.clone(),
            head: pr.head.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            policy: policy.to_owned(),
            evidence: None,
            admitted_orders,
            held: None,
            at,
        }
    }

    /// The exact pull request inputs this attempt owns.
    #[must_use]
    pub fn pr(&self) -> PullRequest {
        PullRequest {
            repository: self.repository.clone(),
            number: self.number,
            title: self.title.clone(),
            body: self.body.clone(),
            base: self.base.clone(),
            head: self.head.clone(),
        }
    }
}

/// The last result prepared for publication.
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

/// One separately identified GitHub status write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusDispatch {
    /// Unique identity of this single GitHub write.
    pub id: String,
    /// Marker or purpose of the result this dispatch publishes.
    pub result: String,
    /// Commit SHA the status targeted.
    pub head: String,
    /// Status state sent to GitHub.
    pub state: String,
    /// Exact status description sent to GitHub.
    pub text: String,
    /// Review attempt that owned the write.
    pub attempt: String,
    /// Unique attempt-and-dispatch target URL carried by the status.
    pub target_url: String,
    /// When the intent was recorded, before dispatch.
    pub at: Timestamp,
    /// Current settlement of this exact dispatch.
    #[serde(default)]
    pub receipt: ReceiptState,
    /// Bounded detail from the last refusal or ambiguous reply.
    #[serde(default)]
    pub detail: String,
}

impl StatusDispatch {
    /// Whether one status row is the exact effect of this dispatch.
    #[must_use]
    pub(crate) fn matches(&self, status: &crate::forge::StatusRead) -> bool {
        status.context == crate::forge::NAME
            && status.state.eq_ignore_ascii_case(&self.state)
            && status.text == self.text
            && !self.target_url.is_empty()
            && status.target_url.as_deref() == Some(self.target_url.as_str())
    }
}

/// Receipt for the review comment post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PostReceipt {
    /// Settlement of the review comment post.
    pub state: ReceiptState,
    /// Bounded detail from the last ambiguous or refused reply.
    #[serde(default)]
    pub detail: String,
}

/// Pending publication state for the current attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Publication {
    /// Attempt that owns this publication state.
    pub attempt: String,
    /// Review input and policy identity.
    pub scope: String,
    /// Reviewed base commit.
    pub base: String,
    /// Reviewed head commit.
    pub head: String,
    /// Pull request title at review time.
    pub title: String,
    /// Pull request body at review time.
    pub body: String,
    /// Canonical review policy identity.
    pub policy: String,
    /// Proof digest of the retained coverage that produced `last`.
    #[serde(default)]
    pub proof: String,
    /// Last result prepared or accepted for this attempt.
    #[serde(default)]
    pub last: Option<Last>,
    /// Whether the last result mark was accepted.
    #[serde(default)]
    pub mark_set: bool,
    /// Whether `last` is a terminal complete review result.
    #[serde(default)]
    pub final_result: bool,
    /// Receipt for the review comment post.
    #[serde(default)]
    pub post: PostReceipt,
    /// Every separately identified status write intent for this attempt.
    #[serde(default)]
    pub statuses: Vec<StatusDispatch>,
}

impl Publication {
    /// Empty publication state bound to one attempt.
    #[must_use]
    pub fn new(attempt: &Attempt) -> Self {
        Self {
            attempt: attempt.attempt.clone(),
            scope: attempt.scope.clone(),
            base: attempt.base.clone(),
            head: attempt.head.clone(),
            title: attempt.title.clone(),
            body: attempt.body.clone(),
            policy: attempt.policy.clone(),
            proof: String::new(),
            last: None,
            mark_set: false,
            final_result: false,
            post: PostReceipt::default(),
            statuses: Vec::new(),
        }
    }

    /// Whether this publication still describes the exact attempt inputs.
    #[must_use]
    pub fn matches_attempt(&self, attempt: &Attempt) -> bool {
        self.attempt == attempt.attempt
            && self.scope == attempt.scope
            && self.base == attempt.base
            && self.head == attempt.head
            && self.title == attempt.title
            && self.body == attempt.body
            && self.policy == attempt.policy
    }

    /// Dispatches still not settled as accepted or refused.
    #[must_use]
    pub fn pending_statuses(&self) -> Vec<&StatusDispatch> {
        self.statuses
            .iter()
            .filter(|dispatch| {
                matches!(
                    dispatch.receipt,
                    ReceiptState::None | ReceiptState::Attempted
                )
            })
            .collect()
    }
}

/// The mutable checkpoint together with its immutable proof digest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Coverage {
    /// Content-addressed digest of the retained proof file.
    pub proof: String,
    /// Current consultation checkpoint for the active attempt.
    pub pending: Pending,
}

/// Proof that one complete review result was accepted before cleanup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalProof {
    /// Attempt that produced this terminal result.
    pub attempt: String,
    /// Review input and policy identity.
    pub scope: String,
    /// Reviewed base commit.
    pub base: String,
    /// Reviewed head commit.
    pub head: String,
    /// Pull request title at review time.
    pub title: String,
    /// Pull request body at review time.
    pub body: String,
    /// Canonical review policy identity.
    pub policy: String,
    /// Exact terminal result marker and text.
    pub last: Last,
    /// Immutable proof digest of the retained coverage.
    pub proof: String,
    /// Explicit orders consumed by this terminal result.
    pub orders: Vec<String>,
    /// Final review comment post receipt.
    pub post: PostReceipt,
    /// Accepted status dispatches for this terminal result.
    pub statuses: Vec<StatusDispatch>,
    /// When the terminal proof was staged.
    pub at: Timestamp,
}

/// The one durable record for a pull request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    /// Durable schema version.
    pub schema: u32,
    /// Monotonic revision for compare-and-revision updates.
    pub revision: u64,
    /// `owner/name`.
    pub repository: String,
    /// Pull request number.
    pub number: u64,
    /// GitHub ids of explicit orders already covered by an attempt.
    #[serde(default)]
    pub consumed_orders: Vec<String>,
    /// Whether legacy orders were seeded from the existing mark.
    #[serde(default)]
    pub orders_seeded: bool,
    /// The single active review attempt.
    #[serde(default)]
    pub attempt: Option<Attempt>,
    /// Retained unfinished review evidence for the active attempt.
    #[serde(default)]
    pub coverage: Option<Coverage>,
    /// Publication state for the active attempt.
    #[serde(default)]
    pub publication: Option<Publication>,
    /// Terminal proof committed together with coverage and consumed orders,
    /// awaiting only cleanup.
    #[serde(default)]
    pub pending_final: Option<TerminalProof>,
    /// Last cleanly finalized terminal result.
    #[serde(default)]
    pub last_terminal: Option<TerminalProof>,
    /// Verified policy supersession markers for this pull request.
    #[serde(default)]
    pub superseded: Vec<Superseded>,
}

impl Record {
    /// Empty record for a pull request not yet stored.
    #[must_use]
    pub fn new(repository: &str, number: u64) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            revision: 0,
            repository: repository.to_owned(),
            number,
            consumed_orders: Vec::new(),
            orders_seeded: false,
            attempt: None,
            coverage: None,
            publication: None,
            pending_final: None,
            last_terminal: None,
            superseded: Vec::new(),
        }
    }

    /// The current attempt paired with its pull request inputs.
    #[must_use]
    pub fn attempt_pr(&self, attempt: &Attempt) -> PullRequest {
        attempt.pr()
    }

    /// Whether a verified supersession marker exists for these exact inputs.
    #[must_use]
    pub fn is_superseded(&self, pr: &PullRequest, policy: &str) -> bool {
        self.superseded.iter().any(|marker| {
            marker.base == pr.base
                && marker.head == pr.head
                && marker.title == pr.title
                && marker.body == pr.body
                && marker.policy == policy
        })
    }

    /// Add a verified supersession marker for these exact inputs.
    pub fn mark_superseded(&mut self, pr: &PullRequest, policy: &str) {
        if !self.is_superseded(pr, policy) {
            self.superseded.push(Superseded {
                base: pr.base.clone(),
                head: pr.head.clone(),
                title: pr.title.clone(),
                body: pr.body.clone(),
                policy: policy.to_owned(),
            });
        }
    }

    /// Clear supersession markers for these exact inputs.
    pub fn clear_superseded(&mut self, pr: &PullRequest, policy: &str) {
        self.superseded.retain(|marker| {
            !(marker.base == pr.base
                && marker.head == pr.head
                && marker.title == pr.title
                && marker.body == pr.body
                && marker.policy == policy)
        });
    }

    /// Whether the last clean terminal proof belongs to these exact inputs and
    /// policy, not merely to the same head commit.
    #[must_use]
    pub fn terminal_matches(&self, pr: &PullRequest, policy: &str) -> bool {
        self.last_terminal.as_ref().is_some_and(|terminal| {
            terminal.base == pr.base
                && terminal.head == pr.head
                && terminal.title == pr.title
                && terminal.body == pr.body
                && terminal.policy == policy
                && terminal.scope == pending::scope(pr, policy)
        })
    }

    /// Whether an old terminal proof covers another input or policy and must
    /// not suppress a review for the current scope.
    #[must_use]
    pub fn terminal_stale(&self, pr: &PullRequest, policy: &str) -> bool {
        self.last_terminal.is_some() && !self.terminal_matches(pr, policy)
    }
}

fn records_dir(folder: &Path) -> PathBuf {
    folder.join(RECORDS)
}

fn path(folder: &Path, repository: &str, number: u64) -> PathBuf {
    records_dir(folder).join(format!(
        "record-{}-{number}.json",
        repository.replace('/', "__")
    ))
}

fn proof_path(folder: &Path, digest: &str) -> PathBuf {
    folder.join(EVIDENCE).join(format!("proof-{digest}.json"))
}

fn lock(folder: &Path) -> Result<File, String> {
    let dir = records_dir(folder);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("records.lock"))
        .map_err(|error| error.to_string())?;
    file.lock().map_err(|error| error.to_string())?;
    Ok(file)
}

fn with_lock<T>(folder: &Path, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let file = lock(folder)?;
    let result = work();
    let _ = file.unlock();
    result
}

fn write_atomic(file: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temp = file.with_extension(format!("new-{}", uuid::Uuid::now_v7()));
    fs::write(&temp, bytes).map_err(|error| error.to_string())?;
    match fs::rename(&temp, file) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error.to_string())
        }
    }
}

fn digest(text: &str) -> String {
    let first = pending::stable_hash(&format!("review-proof-a\u{1f}{text}"));
    let second = pending::stable_hash(&format!("review-proof-b\u{1f}{text}"));
    format!("{first:016x}{second:016x}")
}

fn ensure_proof(folder: &Path, pending: &Pending) -> Result<String, String> {
    let frozen = pending.frozen();
    let text = serde_json::to_string(&frozen).map_err(|error| error.to_string())?;
    let hash = digest(&text);
    let file = proof_path(folder, &hash);
    if let Ok(existing) = fs::read(&file) {
        if existing == text.as_bytes() {
            return Ok(hash);
        }
        return Err(format!(
            "the retained review proof {} does not match its digest",
            file.display()
        ));
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temp = file.with_extension(format!("new-{}", uuid::Uuid::now_v7()));
    fs::write(&temp, &text).map_err(|error| error.to_string())?;
    match fs::hard_link(&temp, &file) {
        Ok(()) => {
            let _ = fs::remove_file(&temp);
            Ok(hash)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&temp);
            let existing = fs::read(&file).map_err(|error| error.to_string())?;
            if existing == text.as_bytes() {
                Ok(hash)
            } else {
                Err(format!(
                    "the retained review proof {} does not match its digest",
                    file.display()
                ))
            }
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error.to_string())
        }
    }
}

fn load_proof(folder: &Path, hash: &str) -> Result<Pending, String> {
    if hash.is_empty() {
        return Err("the review record has no retained proof digest".to_owned());
    }
    let file = proof_path(folder, hash);
    let text = fs::read_to_string(&file).map_err(|error| {
        format!(
            "the retained review proof {} could not be read: {error}",
            file.display()
        )
    })?;
    if digest(&text) != hash {
        return Err(format!(
            "the retained review proof {} does not match its digest",
            file.display()
        ));
    }
    serde_json::from_str(&text).map_err(|error| {
        format!(
            "the retained review proof {} is not valid: {error}",
            file.display()
        )
    })
}

fn legacy_dispatch_id(target_url: &str, at: Timestamp) -> String {
    format!(
        "legacy-{}",
        pending::stable_hash(&format!("{target_url}\u{1f}{at}"))
    )
}

fn valid_dispatch_identity(pr: &PullRequest, attempt: &str, dispatch: &StatusDispatch) -> bool {
    if dispatch.id.starts_with("legacy-") {
        if dispatch.id != legacy_dispatch_id(&dispatch.target_url, dispatch.at) {
            return false;
        }
        let attempt_url = crate::forge::status_target_url(pr, attempt);
        let unique = crate::forge::is_unique_status_target_url(pr, attempt, &dispatch.target_url);
        if dispatch.target_url == attempt_url {
            !matches!(
                dispatch.receipt,
                ReceiptState::None | ReceiptState::Attempted
            )
        } else {
            unique
        }
    } else {
        dispatch.target_url == crate::forge::status_target_url_for(pr, attempt, &dispatch.id)
    }
}

fn valid_marker(marker: &Superseded) -> bool {
    !marker.base.is_empty()
        && !marker.head.is_empty()
        && !marker.policy.is_empty()
        && pending::scope(
            &PullRequest {
                repository: "r".to_owned(),
                number: 1,
                title: marker.title.clone(),
                body: marker.body.clone(),
                base: marker.base.clone(),
                head: marker.head.clone(),
            },
            &marker.policy,
        )
        .len()
            == 16
}

fn validate_record(folder: &Path, record: &Record) -> Result<(), String> {
    if record.schema != SCHEMA_VERSION {
        return Err(format!(
            "the review record schema {} is not supported",
            record.schema
        ));
    }
    if record.repository.is_empty() || record.number == 0 {
        return Err("the review record belongs to no pull request".to_owned());
    }
    if record.revision == 0 {
        return Err("the review record has no revision".to_owned());
    }
    for id in &record.consumed_orders {
        if id.is_empty() {
            return Err("the review record names an empty consumed order".to_owned());
        }
    }
    if record.superseded.iter().any(|marker| !valid_marker(marker)) {
        return Err("the review record holds an invalid supersession marker".to_owned());
    }
    if let Some(attempt) = &record.attempt {
        if attempt.repository != record.repository || attempt.number != record.number {
            return Err("the active review attempt belongs to another pull request".to_owned());
        }
        if attempt.attempt.is_empty() {
            return Err("the active review attempt has no identity".to_owned());
        }
        let pr = record.attempt_pr(attempt);
        let expected = pending::scope(&pr, &attempt.policy);
        if attempt.scope != expected {
            return Err("the active review attempt scope does not match its inputs".to_owned());
        }
        if attempt.evidence.is_some() && record.coverage.is_none() {
            return Err(
                "the unfinished review evidence is missing while its retained proof exists"
                    .to_owned(),
            );
        }
    } else if record.coverage.is_some() || record.publication.is_some() {
        return Err("the review record retains evidence without an active attempt".to_owned());
    }
    if let Some(coverage) = &record.coverage {
        let Some(attempt) = &record.attempt else {
            return Err("the saved coverage belongs to no review attempt".to_owned());
        };
        let pr = record.attempt_pr(attempt);
        coverage.pending.check_integrity()?;
        if !coverage.pending.matches(&pr, &attempt.policy)
            || coverage.pending.attempt != attempt.attempt
        {
            return Err("the saved coverage belongs to other inputs or attempt".to_owned());
        }
        if attempt.evidence.as_deref() != Some(coverage.proof.as_str()) {
            return Err("the saved coverage does not match its retained proof digest".to_owned());
        }
        let proof = load_proof(folder, &coverage.proof)?;
        coverage.pending.matches_proof(&proof)?;
        proof
            .check_integrity()
            .map_err(|error| format!("the retained review proof is invalid: {error}"))?;
    }
    if let Some(publication) = &record.publication {
        let Some(attempt) = &record.attempt else {
            return Err("the publication state belongs to no review attempt".to_owned());
        };
        if !publication.matches_attempt(attempt) {
            return Err("the publication state belongs to other inputs or attempt".to_owned());
        }
        if publication.last.is_some() {
            if publication.final_result {
                let Some(coverage) = &record.coverage else {
                    return Err("the saved final result has no retained coverage".to_owned());
                };
                if publication.proof.is_empty() || publication.proof != coverage.proof {
                    return Err(
                        "the saved final result is not bound to its retained coverage".to_owned(),
                    );
                }
            } else if record.coverage.is_some()
                && publication.proof
                    != record
                        .coverage
                        .as_ref()
                        .map_or("", |coverage| coverage.proof.as_str())
            {
                return Err("the saved result is not bound to its retained coverage".to_owned());
            } else if record.coverage.is_none() && !publication.proof.is_empty() {
                return Err("the saved result names coverage that is not retained".to_owned());
            }
            let Some(last) = &publication.last else {
                return Err("the publication result disappeared".to_owned());
            };
            let prefix = format!(
                "<!-- kontor-pr-desk-review {} {} ",
                attempt.scope, attempt.attempt
            );
            if !last.marker.starts_with(&prefix) || !last.marker.ends_with(" -->") {
                return Err("the saved marker belongs to another scope or attempt".to_owned());
            }
        }
        let pr = record.attempt_pr(attempt);
        let mut ids = BTreeSet::new();
        let mut urls = BTreeSet::new();
        for dispatch in &publication.statuses {
            if dispatch.id.is_empty()
                || dispatch.result.is_empty()
                || dispatch.head.is_empty()
                || dispatch.state.is_empty()
                || dispatch.text.is_empty()
                || dispatch.attempt.is_empty()
                || dispatch.target_url.is_empty()
            {
                return Err("the publication state has an incomplete status dispatch".to_owned());
            }
            if dispatch.head != attempt.head || dispatch.attempt != attempt.attempt {
                return Err(
                    "a saved status dispatch belongs to another commit or attempt".to_owned(),
                );
            }
            if !valid_dispatch_identity(&pr, &attempt.attempt, dispatch) {
                return Err("a saved status dispatch has another attempt identity".to_owned());
            }
            if !ids.insert(dispatch.id.clone()) || !urls.insert(dispatch.target_url.clone()) {
                return Err("the publication state repeats a status dispatch identity".to_owned());
            }
        }
    }
    if let Some(final_proof) = &record.pending_final {
        let Some(coverage) = &record.coverage else {
            return Err("the pending terminal proof lost its coverage".to_owned());
        };
        let Some(attempt) = &record.attempt else {
            return Err("the pending terminal proof lost its attempt".to_owned());
        };
        let pr = record.attempt_pr(attempt);
        let scope = pending::scope(&pr, &final_proof.policy);
        if final_proof.proof.is_empty()
            || final_proof.proof != coverage.proof
            || final_proof.attempt != attempt.attempt
            || final_proof.head != attempt.head
            || final_proof.scope != scope
            || final_proof.base != attempt.base
            || final_proof.title != attempt.title
            || final_proof.body != attempt.body
            || final_proof.policy != attempt.policy
        {
            return Err(
                "the pending terminal proof does not bind its retained coverage".to_owned(),
            );
        }
        let prefix = format!(
            "<!-- kontor-pr-desk-review {} {} ",
            attempt.scope, attempt.attempt
        );
        if !final_proof.last.marker.starts_with(&prefix)
            || !final_proof.last.marker.ends_with(" -->")
        {
            return Err("the pending terminal proof names another scope or attempt".to_owned());
        }
        for dispatch in &final_proof.statuses {
            if dispatch.head != attempt.head
                || dispatch.attempt != attempt.attempt
                || !valid_dispatch_identity(&pr, &attempt.attempt, dispatch)
            {
                return Err(
                    "the pending terminal proof has inconsistent status dispatch".to_owned(),
                );
            }
        }
        let _ = load_proof(folder, &final_proof.proof)?;
    }
    if let Some(terminal) = &record.last_terminal {
        if terminal.attempt.is_empty()
            || terminal.proof.is_empty()
            || terminal.last.marker.is_empty()
        {
            return Err("the terminal review proof is incomplete".to_owned());
        }
        let pr = PullRequest {
            repository: record.repository.clone(),
            number: record.number,
            title: terminal.title.clone(),
            body: terminal.body.clone(),
            base: terminal.base.clone(),
            head: terminal.head.clone(),
        };
        if terminal.scope != pending::scope(&pr, &terminal.policy) {
            return Err("the terminal review proof belongs to other inputs".to_owned());
        }
        let prefix = format!(
            "<!-- kontor-pr-desk-review {} {} ",
            terminal.scope, terminal.attempt
        );
        if !terminal.last.marker.starts_with(&prefix) || !terminal.last.marker.ends_with(" -->") {
            return Err("the terminal review proof names another scope or attempt".to_owned());
        }
        for dispatch in &terminal.statuses {
            if dispatch.head != terminal.head
                || dispatch.attempt != terminal.attempt
                || !valid_dispatch_identity(&pr, &terminal.attempt, dispatch)
            {
                return Err("the terminal review proof has inconsistent status dispatch".to_owned());
            }
        }
        let _ = load_proof(folder, &terminal.proof)?;
    }
    Ok(())
}

fn read_unlocked(folder: &Path, repository: &str, number: u64) -> Result<Option<Record>, String> {
    let file = path(folder, repository, number);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "the review record {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let mut record: Record = serde_json::from_str(&text)
        .map_err(|error| format!("the review record {} is not valid: {error}", file.display()))?;
    if record.repository != repository || record.number != number {
        return Err(format!(
            "the review record {} belongs to another pull request",
            file.display()
        ));
    }
    if let (Some(attempt), Some(coverage)) = (&record.attempt, &mut record.coverage)
        && attempt.evidence.as_deref() == Some(coverage.proof.as_str())
    {
        let proof = load_proof(folder, &coverage.proof)?;
        coverage
            .pending
            .hydrate_from_proof(&proof)
            .map_err(|error| {
                format!(
                    "the review record {} cannot be trusted: {error}",
                    file.display()
                )
            })?;
    }
    validate_record(folder, &record).map_err(|error| {
        format!(
            "the review record {} cannot be trusted: {error}",
            file.display()
        )
    })?;
    Ok(Some(record))
}

/// Read the durable record for one pull request, if any.
///
/// # Errors
/// Refuses an unreadable, invalid, unsupported or mismatched record.
pub fn load(folder: &Path, repository: &str, number: u64) -> Result<Option<Record>, String> {
    with_lock(folder, || read_unlocked(folder, repository, number))
}

fn write_unlocked(folder: &Path, record: &Record) -> Result<(), String> {
    validate_record(folder, record)?;
    let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    write_atomic(&path(folder, &record.repository, record.number), &bytes)
}

/// Create a record that does not exist yet.
///
/// # Errors
/// Refuses an existing record or an invalid candidate.
pub fn create(folder: &Path, mut record: Record) -> Result<Record, String> {
    with_lock(folder, || {
        if read_unlocked(folder, &record.repository, record.number)?.is_some() {
            return Err(format!(
                "the review record {} already exists",
                path(folder, &record.repository, record.number).display()
            ));
        }
        record.schema = SCHEMA_VERSION;
        record.revision = 1;
        write_unlocked(folder, &record)?;
        Ok(record)
    })
}

/// Atomically replace a record with its next revision.
///
/// # Errors
/// Refuses a missing or concurrently changed record.
pub fn save(folder: &Path, record: &mut Record) -> Result<(), String> {
    with_lock(folder, || {
        let current = read_unlocked(folder, &record.repository, record.number)?;
        let expected = record.revision;
        match (current.as_ref(), expected) {
            (None, 0) => {}
            (Some(current), revision) if current.revision == revision => {}
            (Some(_), _) => {
                return Err(format!(
                    "the review record {} changed since it was read",
                    path(folder, &record.repository, record.number).display()
                ));
            }
            (None, _) => {
                return Err(format!(
                    "the review record {} disappeared before it could be saved",
                    path(folder, &record.repository, record.number).display()
                ));
            }
        }
        let mut next = record.clone();
        next.schema = SCHEMA_VERSION;
        next.revision = expected + 1;
        write_unlocked(folder, &next)?;
        *record = next;
        Ok(())
    })
}

/// Apply one synchronous change to an existing record under the record lock.
///
/// # Errors
/// Refuses a missing or invalid record, or a failing change.
pub fn update<T>(
    folder: &Path,
    repository: &str,
    number: u64,
    change: impl FnOnce(&mut Record) -> Result<T, String>,
) -> Result<T, String> {
    with_lock(folder, || {
        let Some(mut record) = read_unlocked(folder, repository, number)? else {
            return Err(format!(
                "the review record {} is missing",
                path(folder, repository, number).display()
            ));
        };
        let before = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
        let output = change(&mut record)?;
        let after = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
        if before != after {
            record.revision += 1;
            write_unlocked(folder, &record)?;
        }
        Ok(output)
    })
}

/// Save one checkpoint under the active attempt, retaining the immutable proof
/// of the checker report and required consultation set.
///
/// # Errors
/// Refuses missing or mismatched attempts and any changed requirement.
pub fn save_coverage(
    folder: &Path,
    repository: &str,
    number: u64,
    attempt_id: &str,
    pending: &Pending,
) -> Result<(), String> {
    with_lock(folder, || {
        let Some(mut record) = read_unlocked(folder, repository, number)? else {
            return Err("the review record disappeared before its checkpoint".to_owned());
        };
        let Some(attempt) = &record.attempt else {
            return Err("the review record has no active attempt for this checkpoint".to_owned());
        };
        if attempt.attempt != attempt_id {
            return Err("the review checkpoint belongs to another review attempt".to_owned());
        }
        let pr = record.attempt_pr(attempt);
        if !pending.matches(&pr, &attempt.policy) || pending.attempt != attempt.attempt {
            return Err("the review checkpoint belongs to other inputs or attempt".to_owned());
        }
        pending.check_integrity()?;
        if let Some(coverage) = &record.coverage {
            let proof = load_proof(folder, &coverage.proof)?;
            pending.compatible_with_proof(&proof)?;
        } else if let Some(publication) = &mut record.publication
            && publication.proof.is_empty()
            && publication.last.is_some()
        {
            // A checker-only retry result had no coverage to bind. When this
            // attempt finally retains coverage, that earlier result is no
            // longer the current publication; its status history stays, and
            // work prepares the new result from this proof.
            publication.last = None;
            publication.mark_set = false;
            publication.final_result = false;
            publication.post = PostReceipt::default();
        }
        // Every newly completed answer gets a fresh immutable proof before its
        // launch is consumed. The previous proof files stay untouched.
        let proof = ensure_proof(folder, pending)?;
        if let Some(attempt) = &mut record.attempt {
            attempt.evidence = Some(proof.clone());
        }
        if let Some(publication) = &mut record.publication {
            publication.proof = proof.clone();
        }
        record.coverage = Some(Coverage {
            proof,
            pending: pending.clone(),
        });
        record.revision += 1;
        write_unlocked(folder, &record)
    })
}

/// Preserve the complete previous record outside the active file before a new
/// attempt replaces it or a terminal result is cleaned up.
///
/// # Errors
/// Says why the historical snapshot could not be written.
pub fn archive_record(folder: &Path, record: &Record) -> Result<(), String> {
    let history = folder
        .join("review-history")
        .join(format!("record-{}.json", uuid::Uuid::now_v7()));
    if let Some(parent) = history.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    fs::write(&history, bytes).map_err(|error| error.to_string())
}

/// Preserve old unfinished coverage outside the active record before a new
/// attempt replaces it.
///
/// # Errors
/// Says why the old evidence could not be archived.
pub fn archive_coverage(folder: &Path, pending: &Pending) -> Result<(), String> {
    let history = folder
        .join("review-history")
        .join(format!("{}.json", uuid::Uuid::now_v7()));
    if let Some(parent) = history.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec(pending).map_err(|error| error.to_string())?;
    fs::write(&history, bytes).map_err(|error| error.to_string())
}

/// Merge explicit order ids into the durable consumed set.
pub fn consume_orders(record: &mut Record, ids: &[String]) {
    let mut set: BTreeSet<String> = record.consumed_orders.iter().cloned().collect();
    for id in ids {
        if !id.is_empty() {
            set.insert(id.clone());
        }
    }
    record.consumed_orders = set.into_iter().collect();
}

/// Replace a pending status dispatch with its settled version.
pub fn settle_dispatch(record: &mut Record, id: &str, receipt: ReceiptState, detail: &str) {
    if let Some(publication) = &mut record.publication
        && let Some(dispatch) = publication.statuses.iter_mut().find(|item| item.id == id)
    {
        dispatch.receipt = receipt;
        dispatch.detail = detail.to_owned();
    }
}

/// Whether an accepted final status dispatch and complete valid coverage make
/// this attempt ready to finalize without another status write.
///
/// # Errors
/// Refuses malformed terminal evidence.
pub fn terminal_ready(record: &Record) -> Result<bool, String> {
    let Some(attempt) = &record.attempt else {
        return Ok(false);
    };
    let Some(publication) = &record.publication else {
        return Ok(false);
    };
    if !publication.final_result {
        return Ok(false);
    }
    let Some(last) = &publication.last else {
        return Ok(false);
    };
    let restored = crate::live::restored_from_last(last).1;
    let accepted = publication.statuses.iter().any(|dispatch| {
        dispatch.receipt == ReceiptState::Accepted
            && dispatch.result == last.marker
            && dispatch.head == attempt.head
            && dispatch.state == last.state
            && (dispatch.text == last.text || dispatch.text == restored)
            && dispatch.attempt == attempt.attempt
            && !dispatch.target_url.is_empty()
    });
    if !accepted {
        return Ok(false);
    }
    crate::live::validate_terminal_result(record)?;
    if last.post_expected && publication.post.state != ReceiptState::Accepted {
        return Ok(false);
    }
    Ok(true)
}

/// Record a completed result and its terminal proof together with retained
/// coverage and consumed orders, before cleanup removes the coverage.
///
/// # Errors
/// Refuses a missing or inconsistent attempt, publication or coverage.
pub fn finish_result(folder: &Path, record: &mut Record, now: Timestamp) -> Result<(), String> {
    let Some(attempt) = record.attempt.clone() else {
        return Err("the review record has no active attempt to finalize".to_owned());
    };
    let Some(publication) = record.publication.clone() else {
        return Err("the review record has no publication state to finalize".to_owned());
    };
    let Some(last) = publication.last.clone() else {
        return Err("the review record has no prepared result to finalize".to_owned());
    };
    if publication.attempt != attempt.attempt {
        return Err("the publication state belongs to another review attempt".to_owned());
    }
    let Some(coverage) = record.coverage.as_ref() else {
        return Err("the prepared result lost its retained coverage".to_owned());
    };
    if publication.proof != coverage.proof {
        return Err("the prepared result is not bound to its retained coverage".to_owned());
    }
    // Finalization and order consumption are derived together from a matching
    // accepted final dispatch and complete validated coverage.
    if !terminal_ready(record)? {
        return Err("the terminal result has no matching accepted final dispatch".to_owned());
    }
    crate::live::validate_terminal_result(record)?;
    if !publication.pending_statuses().is_empty() {
        return Err("the terminal result still has an unsettled status write".to_owned());
    }
    if last.post_expected && publication.post.state != ReceiptState::Accepted {
        return Err("the terminal result still has an unsettled review post".to_owned());
    }
    let mut proof_record = record.clone();
    consume_orders(&mut proof_record, &attempt.admitted_orders);
    let accepted: Vec<StatusDispatch> = publication
        .statuses
        .iter()
        .filter(|dispatch| {
            dispatch.result == last.marker && dispatch.receipt == ReceiptState::Accepted
        })
        .cloned()
        .collect();
    let terminal_proof = TerminalProof {
        attempt: attempt.attempt.clone(),
        scope: attempt.scope.clone(),
        base: attempt.base.clone(),
        head: attempt.head.clone(),
        title: attempt.title.clone(),
        body: attempt.body.clone(),
        policy: attempt.policy.clone(),
        last,
        proof: coverage.proof.clone(),
        orders: proof_record.consumed_orders.clone(),
        post: publication.post.clone(),
        statuses: accepted,
        at: now,
    };
    // Step A: terminal proof, coverage and consumed orders are persisted in
    // one atomic revision before any cleanup.
    let mut staged = proof_record;
    let Some(staged_publication) = staged.publication.as_mut() else {
        return Err("the review record lost its publication state".to_owned());
    };
    staged_publication.mark_set = true;
    staged.pending_final = Some(terminal_proof);
    if let Some(active) = &mut staged.attempt {
        active.admitted_orders.clear();
        active.at = now;
    }
    save(folder, &mut staged)?;
    // Step B: cleanup drops the now-superseded coverage and attempt, while
    // retaining the terminal proof and consumed orders.
    finish_cleanup(folder, &mut staged)?;
    *record = staged;
    Ok(())
}

/// Finish cleanup of a terminal proof that was persisted before a crash.
///
/// # Errors
/// Refuses a lost or invalid proof and says why cleanup could not finish.
pub fn finish_cleanup(folder: &Path, record: &mut Record) -> Result<bool, String> {
    let Some(proof) = record.pending_final.clone() else {
        return Ok(false);
    };
    let _ = load_proof(folder, &proof.proof)?;
    let pr = PullRequest {
        repository: record.repository.clone(),
        number: record.number,
        title: proof.title.clone(),
        body: proof.body.clone(),
        base: proof.base.clone(),
        head: proof.head.clone(),
    };
    let policy = proof.policy.clone();
    // Cleanup only starts after the proof is durable. The launch ledger is
    // marked consumed before the active record drops its evidence, so a crash
    // in between is finished from the same proof.
    launch::consume_scope(folder, &proof.scope, &proof.attempt, Timestamp::now())?;
    archive_record(folder, record)?;
    let mut cleaned = record.clone();
    cleaned.attempt = None;
    cleaned.coverage = None;
    cleaned.publication = None;
    cleaned.pending_final = None;
    consume_orders(&mut cleaned, &proof.orders);
    cleaned.last_terminal = Some(proof);
    cleaned.clear_superseded(&pr, &policy);
    save(folder, &mut cleaned)?;
    *record = cleaned;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Conservative import of records written by the previous split storage.
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct LegacyOwner {
    repository: String,
    number: u64,
    attempt: String,
    scope: String,
    base: String,
    head: String,
    title: String,
    body: String,
    policy: String,
    #[serde(default)]
    admitted_orders: Vec<String>,
    #[serde(default)]
    held: Option<String>,
    at: Timestamp,
}

#[derive(Deserialize, Default)]
struct LegacyReceipt {
    #[serde(default)]
    state: ReceiptState,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    dispatch: Option<LegacyDispatch>,
}

#[derive(Deserialize)]
struct LegacyDispatch {
    head: String,
    state: String,
    text: String,
    attempt: String,
    target_url: String,
    at: Timestamp,
}

#[derive(Deserialize)]
struct LegacyPublication {
    repository: String,
    number: u64,
    base: String,
    head: String,
    title: String,
    body: String,
    policy: String,
    attempt: String,
    mark_set: bool,
    #[serde(default)]
    last: Option<Last>,
    #[serde(default)]
    admitted_orders: Vec<String>,
    #[serde(default)]
    post_receipt: LegacyReceipt,
    #[serde(default)]
    status_receipt: LegacyReceipt,
}

#[derive(Deserialize)]
struct LegacyOrderBook {
    repository: String,
    number: u64,
    #[serde(default)]
    consumed: Vec<String>,
}

#[derive(Deserialize)]
struct LegacyGuard {
    repository: String,
    number: u64,
    base: String,
    head: String,
    title: String,
    body: String,
    policy: String,
    #[serde(default)]
    attempt: String,
}

#[derive(Deserialize)]
struct LegacySuperseded {
    repository: String,
    number: u64,
    base: String,
    head: String,
    title: String,
    body: String,
    policy: String,
}

fn escaped(repository: &str) -> String {
    repository.replace('/', "__")
}

fn files_with_prefix(
    folder: &Path,
    dir: &str,
    prefix: &str,
    suffix: &str,
) -> Result<Vec<PathBuf>, String> {
    let folder = folder.join(dir);
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "the legacy {dir} directory {} could not be read: {error}",
                folder.display()
            ));
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "the legacy {dir} directory {} could not be read: {error}",
                folder.display()
            )
        })?;
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(suffix))
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn parse_json<T: serde::de::DeserializeOwned>(path: &Path, what: &str) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|error| {
        format!(
            "the legacy {what} {} could not be read: {error}",
            path.display()
        )
    })?;
    serde_json::from_str(&text)
        .map_err(|error| format!("the legacy {what} {} is not valid: {error}", path.display()))
}

fn parse_pending_file(path: &Path) -> Result<Pending, String> {
    parse_json(path, "review checkpoint")
}

fn check_guard(
    folder: &Path,
    pending: &Pending,
    repository: &str,
    number: u64,
) -> Result<(), String> {
    let Some(name) = path_file_name_for_guard(pending) else {
        return Ok(());
    };
    let file = folder.join("review-guards").join(name);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "the legacy checkpoint record {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let guard: LegacyGuard = serde_json::from_str(&text).map_err(|error| {
        format!(
            "the legacy checkpoint record {} is not valid: {error}",
            file.display()
        )
    })?;
    if guard.repository != repository
        || guard.number != number
        || guard.base != pending.base
        || guard.head != pending.head
        || guard.title != pending.title
        || guard.body != pending.body
        || guard.policy != pending.policy
        || (!guard.attempt.is_empty() && guard.attempt != pending.attempt)
    {
        return Err(format!(
            "the legacy checkpoint record {} belongs to other evidence",
            file.display()
        ));
    }
    Ok(())
}

fn path_file_name_for_guard(pending: &Pending) -> Option<String> {
    let base = format!(
        "pending-{}-{}-{}-{}-{:016x}.json",
        escaped(&pending.repository),
        pending.number,
        pending.head,
        pending.base,
        pending::stable_hash(&format!(
            "{}\u{1f}{}\u{1f}{}",
            pending.policy, pending.title, pending.body
        ))
    );
    Some(base)
}

fn parse_legacy_publication(
    folder: &Path,
    repository: &str,
    number: u64,
    attempt: &Attempt,
    coverage: Option<&Coverage>,
) -> Result<Option<(Publication, Vec<String>)>, String> {
    let prefix = format!("publish-{}-{number}-", escaped(repository));
    let files = files_with_prefix(folder, "publication", &prefix, ".json")?;
    if files.len() > 1 {
        return Err(format!(
            "several legacy publication records exist for {repository}#{number}"
        ));
    }
    let Some(file) = files.first() else {
        return Ok(None);
    };
    let old: LegacyPublication = parse_json(file, "publication record")?;
    if old.repository != repository || old.number != number {
        return Err(format!(
            "the legacy publication record {} belongs to another pull request",
            file.display()
        ));
    }
    if old.base != attempt.base
        || old.head != attempt.head
        || old.title != attempt.title
        || old.body != attempt.body
        || old.policy != attempt.policy
        || old.attempt != attempt.attempt
    {
        return Err(format!(
            "the legacy publication record {} belongs to other inputs or attempt",
            file.display()
        ));
    }
    if old.last.is_some() && coverage.is_none() {
        return Err(format!(
            "the legacy publication record {} has no retained coverage",
            file.display()
        ));
    }
    if old.status_receipt.state != ReceiptState::None && old.status_receipt.dispatch.is_none() {
        return Err(format!(
            "the legacy publication record {} has an uncertain status receipt without its dispatch",
            file.display()
        ));
    }
    let mut statuses = Vec::new();
    if let Some(dispatch) = old.status_receipt.dispatch {
        let pr = attempt.pr();
        if dispatch.head != attempt.head || dispatch.attempt != attempt.attempt {
            return Err(format!(
                "the legacy publication record {} has a status dispatch for another commit or attempt",
                file.display()
            ));
        }
        let attempt_url = crate::forge::status_target_url(&pr, &attempt.attempt);
        let unique =
            crate::forge::is_unique_status_target_url(&pr, &attempt.attempt, &dispatch.target_url);
        if dispatch.target_url != attempt_url && !unique {
            return Err(format!(
                "the legacy publication record {} has an invalid status dispatch URL",
                file.display()
            ));
        }
        if matches!(
            old.status_receipt.state,
            ReceiptState::None | ReceiptState::Attempted
        ) && !unique
        {
            return Err(format!(
                "the legacy publication record {} has an ambiguous pending status dispatch",
                file.display()
            ));
        }
        statuses.push(StatusDispatch {
            id: legacy_dispatch_id(&dispatch.target_url, dispatch.at),
            result: old
                .last
                .as_ref()
                .map_or_else(|| "legacy".to_owned(), |last| last.marker.clone()),
            head: dispatch.head,
            state: dispatch.state,
            text: dispatch.text,
            attempt: dispatch.attempt,
            target_url: dispatch.target_url,
            at: dispatch.at,
            receipt: old.status_receipt.state,
            detail: old.status_receipt.detail,
        });
    }
    let final_result = old.mark_set
        && old
            .last
            .as_ref()
            .is_some_and(|last| !last.text.ends_with(crate::forge::AGAIN))
        && old.last.as_ref().is_some_and(|_| coverage.is_some());
    Ok(Some((
        Publication {
            attempt: old.attempt,
            scope: attempt.scope.clone(),
            base: old.base,
            head: old.head,
            title: old.title,
            body: old.body,
            policy: old.policy,
            proof: coverage.map_or_else(String::new, |coverage| coverage.proof.clone()),
            last: old.last,
            mark_set: old.mark_set,
            final_result,
            post: PostReceipt {
                state: old.post_receipt.state,
                detail: old.post_receipt.detail,
            },
            statuses,
        },
        old.admitted_orders,
    )))
}

fn parse_legacy_orders(
    folder: &Path,
    repository: &str,
    number: u64,
) -> Result<(Option<Vec<String>>, bool), String> {
    let file = folder
        .join("orders")
        .join(format!("orders-{}-{number}.json", escaped(repository)));
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((None, false)),
        Err(error) => {
            return Err(format!(
                "the legacy order record {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let book: LegacyOrderBook = serde_json::from_str(&text).map_err(|error| {
        format!(
            "the legacy order record {} is not valid: {error}",
            file.display()
        )
    })?;
    if book.repository != repository || book.number != number {
        return Err(format!(
            "the legacy order record {} belongs to another pull request",
            file.display()
        ));
    }
    Ok((Some(book.consumed), true))
}

fn parse_legacy_superseded(
    folder: &Path,
    repository: &str,
    number: u64,
) -> Result<Vec<Superseded>, String> {
    let prefix = format!("superseded-{}-{number}-", escaped(repository));
    let mut markers = Vec::new();
    for file in files_with_prefix(folder, "review-superseded", &prefix, ".json")? {
        let old: LegacySuperseded = parse_json(&file, "supersession marker")?;
        if old.repository != repository || old.number != number || old.policy.is_empty() {
            return Err(format!(
                "the legacy supersession marker {} belongs to other inputs",
                file.display()
            ));
        }
        markers.push(Superseded {
            base: old.base,
            head: old.head,
            title: old.title,
            body: old.body,
            policy: old.policy,
        });
    }
    Ok(markers)
}

fn reconstruct_attempt(
    repository: &str,
    number: u64,
    pending: &Pending,
) -> Result<Attempt, String> {
    let pr = PullRequest {
        repository: repository.to_owned(),
        number,
        title: pending.title.clone(),
        body: pending.body.clone(),
        base: pending.base.clone(),
        head: pending.head.clone(),
    };
    if pending.repository != repository || pending.number != number || pending.attempt.is_empty() {
        return Err("the legacy checkpoint has no usable attempt identity".to_owned());
    }
    let scope = pending::scope(&pr, &pending.policy);
    Ok(Attempt {
        repository: repository.to_owned(),
        number,
        attempt: pending.attempt.clone(),
        scope,
        base: pending.base.clone(),
        head: pending.head.clone(),
        title: pending.title.clone(),
        body: pending.body.clone(),
        policy: pending.policy.clone(),
        evidence: None,
        admitted_orders: Vec::new(),
        held: None,
        at: Timestamp::now(),
    })
}

fn import_legacy(
    folder: &Path,
    repository: &str,
    number: u64,
    current: Option<(&PullRequest, &str)>,
) -> Result<Option<Record>, String> {
    let owner_file = folder
        .join("owners")
        .join(format!("owner-{}-{number}.json", escaped(repository)));
    let owner_text = match fs::read_to_string(&owner_file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!(
                "the legacy ownership record {} could not be read: {error}",
                owner_file.display()
            ));
        }
    };
    let legacy_owner = match owner_text {
        Some(text) => Some(serde_json::from_str::<LegacyOwner>(&text).map_err(|error| {
            format!(
                "the legacy ownership record {} is not valid: {error}",
                owner_file.display()
            )
        })?),
        None => None,
    };

    let pending_prefix = format!("pending-{}-{number}-", escaped(repository));
    let pending_files = files_with_prefix(folder, "results", &pending_prefix, ".json")?;
    let mut parsed_pending: Vec<(PathBuf, Pending)> = Vec::new();
    for file in pending_files {
        parsed_pending.push((file.clone(), parse_pending_file(&file)?));
    }
    let publication_prefix = format!("publish-{}-{number}-", escaped(repository));
    let publication_files = files_with_prefix(folder, "publication", &publication_prefix, ".json")?;
    let superseded = parse_legacy_superseded(folder, repository, number)?;
    let (legacy_consumed, orders_seeded) = parse_legacy_orders(folder, repository, number)?;

    if let Some(owner) = legacy_owner {
        if owner.repository != repository || owner.number != number || owner.attempt.is_empty() {
            return Err(format!(
                "the legacy ownership record {} belongs to another pull request",
                owner_file.display()
            ));
        }
        let pr = PullRequest {
            repository: repository.to_owned(),
            number,
            title: owner.title.clone(),
            body: owner.body.clone(),
            base: owner.base.clone(),
            head: owner.head.clone(),
        };
        if owner.scope != pending::scope(&pr, &owner.policy) {
            return Err(format!(
                "the legacy ownership record {} does not match its inputs",
                owner_file.display()
            ));
        }
        let attempt = Attempt {
            repository: repository.to_owned(),
            number,
            attempt: owner.attempt.clone(),
            scope: owner.scope.clone(),
            base: owner.base,
            head: owner.head,
            title: owner.title,
            body: owner.body,
            policy: owner.policy,
            evidence: None,
            admitted_orders: owner.admitted_orders,
            held: owner.held,
            at: owner.at,
        };
        let matching: Vec<&(PathBuf, Pending)> = parsed_pending
            .iter()
            .filter(|(_, pending)| pending.matches(&pr, &attempt.policy))
            .collect();
        if matching.len() > 1 {
            return Err(format!(
                "several legacy checkpoints exist for {repository}#{number}"
            ));
        }
        let coverage = if let Some((file, pending)) = matching.first() {
            if pending.attempt != attempt.attempt {
                return Err(format!(
                    "the legacy checkpoint {} belongs to another review attempt",
                    file.display()
                ));
            }
            check_guard(folder, pending, repository, number)?;
            pending.check_integrity()?;
            let proof = ensure_proof(folder, pending)?;
            Some(Coverage {
                proof,
                pending: (*pending).clone(),
            })
        } else {
            let guard_prefix = format!("pending-{}-{number}-", escaped(repository));
            for file in files_with_prefix(folder, "review-guards", &guard_prefix, ".json")? {
                let guard: LegacyGuard = parse_json(&file, "checkpoint record")?;
                if guard.repository == repository
                    && guard.number == number
                    && guard.base == attempt.base
                    && guard.head == attempt.head
                    && guard.title == attempt.title
                    && guard.body == attempt.body
                    && guard.policy == attempt.policy
                    && (guard.attempt.is_empty() || guard.attempt == attempt.attempt)
                {
                    return Err(format!(
                        "the legacy checkpoint is missing while its record {} exists",
                        file.display()
                    ));
                }
            }
            None
        };
        let parsed_publication =
            parse_legacy_publication(folder, repository, number, &attempt, coverage.as_ref())?;
        if !publication_files.is_empty() && parsed_publication.is_none() {
            return Err(format!(
                "the legacy publication record for {repository}#{number} cannot be reconciled"
            ));
        }
        let mut consumed = legacy_consumed.unwrap_or_default();
        let mut admitted = attempt.admitted_orders.clone();
        let publication = if let Some((publication, orders)) = parsed_publication {
            for id in orders {
                if !admitted.contains(&id) {
                    admitted.push(id);
                }
            }
            Some(publication)
        } else {
            None
        };
        consumed.sort();
        consumed.dedup();
        let mut attempt = attempt;
        attempt.admitted_orders = admitted;
        if let Some(coverage) = &coverage {
            attempt.evidence = Some(coverage.proof.clone());
        }
        let record = Record {
            schema: SCHEMA_VERSION,
            revision: 0,
            repository: repository.to_owned(),
            number,
            consumed_orders: consumed,
            orders_seeded,
            attempt: Some(attempt),
            coverage,
            publication,
            pending_final: None,
            last_terminal: None,
            superseded,
        };
        return create(folder, record).map(Some);
    }

    let candidates: Vec<&(PathBuf, Pending)> = parsed_pending
        .iter()
        .filter(|(_, pending)| {
            pending.repository == repository
                && pending.number == number
                && current.is_none_or(|(pr, policy)| pending.matches(pr, policy))
        })
        .collect();
    if candidates.len() > 1 {
        return Err(format!(
            "several legacy checkpoints exist for {repository}#{number}"
        ));
    }
    if let Some((file, pending)) = candidates.first() {
        if pending.attempt.is_empty() {
            return Ok(None);
        }
        check_guard(folder, pending, repository, number)?;
        pending.check_integrity()?;
        let states = launch::states(folder)?;
        let recoverable: Vec<&launch::State> = states
            .iter()
            .filter(|state| {
                state.recoverable()
                    && state.launch.repository == repository
                    && state.launch.number == number
            })
            .collect();
        if recoverable.iter().any(|state| {
            state.launch.prompt.trim().is_empty()
                || (!state.launch.attempt.is_empty() && state.launch.attempt != pending.attempt)
                || (state.launch.attempt.is_empty()
                    && state.launch.scope
                        != pending::scope(
                            &PullRequest {
                                repository: repository.to_owned(),
                                number,
                                title: pending.title.clone(),
                                body: pending.body.clone(),
                                base: pending.base.clone(),
                                head: pending.head.clone(),
                            },
                            &pending.policy,
                        ))
        }) {
            return Ok(None);
        }
        let _ = file;
        let attempt = reconstruct_attempt(repository, number, pending)?;
        let proof = ensure_proof(folder, pending)?;
        let coverage = Coverage {
            proof,
            pending: pending.clone(),
        };
        let parsed_publication =
            parse_legacy_publication(folder, repository, number, &attempt, Some(&coverage))?;
        if !publication_files.is_empty() && parsed_publication.is_none() {
            return Err(format!(
                "the legacy publication record for {repository}#{number} cannot be reconciled"
            ));
        }
        let mut consumed = legacy_consumed.unwrap_or_default();
        let mut admitted = attempt.admitted_orders.clone();
        let publication = if let Some((publication, orders)) = parsed_publication {
            for id in orders {
                if !admitted.contains(&id) {
                    admitted.push(id);
                }
            }
            Some(publication)
        } else {
            None
        };
        consumed.sort();
        consumed.dedup();
        let mut attempt = attempt;
        attempt.admitted_orders = admitted;
        attempt.evidence = Some(coverage.proof.clone());
        let record = Record {
            schema: SCHEMA_VERSION,
            revision: 0,
            repository: repository.to_owned(),
            number,
            consumed_orders: consumed,
            orders_seeded,
            attempt: Some(attempt),
            coverage: Some(coverage),
            publication,
            pending_final: None,
            last_terminal: None,
            superseded,
        };
        return create(folder, record).map(Some);
    }
    if !publication_files.is_empty() {
        return Err(format!(
            "the legacy publication record for {repository}#{number} has no ownership or coverage"
        ));
    }
    if legacy_consumed.is_some() || !superseded.is_empty() {
        let record = Record {
            schema: SCHEMA_VERSION,
            revision: 0,
            repository: repository.to_owned(),
            number,
            consumed_orders: legacy_consumed.unwrap_or_default(),
            orders_seeded,
            attempt: None,
            coverage: None,
            publication: None,
            pending_final: None,
            last_terminal: None,
            superseded,
        };
        return create(folder, record).map(Some);
    }
    Ok(None)
}

/// Read the one durable record, conservatively importing legacy split records
/// when no unified record exists yet. Legacy files are never deleted or
/// overwritten by the import.
///
/// # Errors
/// Refuses ambiguous or invalid legacy evidence.
pub fn load_or_import(
    folder: &Path,
    repository: &str,
    number: u64,
    current: Option<(&PullRequest, &str)>,
) -> Result<Option<Record>, String> {
    if let Some(record) = load(folder, repository, number)? {
        return Ok(Some(record));
    }
    import_legacy(folder, repository, number, current)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn records_are_versioned_and_cas_protected() {
        let folder = tempfile::tempdir().unwrap();
        let record = Record::new("owner/name", 7);
        let mut created = create(folder.path(), record).unwrap();
        assert_eq!(created.revision, 1);
        let mut stale = created.clone();
        created.orders_seeded = true;
        save(folder.path(), &mut created).unwrap();
        assert_eq!(created.revision, 2);
        stale.attempt = None;
        assert!(save(folder.path(), &mut stale).is_err());
    }

    fn legacy_pr() -> (PullRequest, Attempt) {
        let pr = PullRequest {
            repository: "owner/name".to_owned(),
            number: 7,
            title: "A change".to_owned(),
            body: "Body".to_owned(),
            base: "b".repeat(40),
            head: "h".repeat(40),
        };
        let policy = "legacy-policy".to_owned();
        let attempt = Attempt {
            repository: pr.repository.clone(),
            number: pr.number,
            attempt: "legacy-attempt".to_owned(),
            scope: pending::scope(&pr, &policy),
            base: pr.base.clone(),
            head: pr.head.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            policy,
            evidence: None,
            admitted_orders: Vec::new(),
            held: None,
            at: Timestamp::now(),
        };
        (pr, attempt)
    }

    fn write_legacy_publication(
        folder: &Path,
        pr: &PullRequest,
        attempt: &Attempt,
        receipt: &str,
        target_url: &str,
    ) {
        let dir = folder.join("publication");
        fs::create_dir_all(&dir).unwrap();
        let value = json!({
            "repository": pr.repository,
            "number": pr.number,
            "base": attempt.base,
            "head": attempt.head,
            "title": attempt.title,
            "body": attempt.body,
            "policy": attempt.policy,
            "attempt": attempt.attempt,
            "mark_set": false,
            "last": null,
            "admitted_orders": [],
            "post_receipt": {"state": "none", "detail": ""},
            "status_receipt": {
                "state": receipt,
                "detail": "",
                "dispatch": {
                    "head": attempt.head,
                    "state": "success",
                    "text": "Passed",
                    "attempt": attempt.attempt,
                    "target_url": target_url,
                    "at": Timestamp::now().to_string(),
                }
            }
        });
        let file = dir.join(format!(
            "publish-{}-{}-legacy.json",
            escaped(&pr.repository),
            pr.number
        ));
        fs::write(file, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    #[test]
    fn unreadable_legacy_directory_holds_before_a_unified_record_is_created() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        fs::write(folder.join("publication"), b"not a directory").unwrap();
        let error = load_or_import(folder, "owner/name", 7, None).unwrap_err();
        assert!(
            error.contains("legacy publication directory") && error.contains("could not be read"),
            "{error}"
        );
        assert!(load(folder, "owner/name", 7).unwrap().is_none());
        assert!(!path(folder, "owner/name", 7).exists());
    }

    #[test]
    fn saved_status_dispatch_requires_exact_current_or_imported_identity() {
        let folder = tempfile::tempdir().unwrap();
        let (pr, attempt) = legacy_pr();
        let at: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        let status = |id: &str, target_url: String, receipt: ReceiptState| StatusDispatch {
            id: id.to_owned(),
            result: "result".to_owned(),
            head: pr.head.clone(),
            state: "success".to_owned(),
            text: "Passed".to_owned(),
            attempt: attempt.attempt.clone(),
            target_url,
            at,
            receipt,
            detail: String::new(),
        };
        let with_status = |dispatch: StatusDispatch| {
            let mut record = Record::new(&pr.repository, pr.number);
            record.revision = 1;
            record.attempt = Some(attempt.clone());
            let mut publication = Publication::new(&attempt);
            publication.statuses.push(dispatch);
            record.publication = Some(publication);
            record
        };
        let canonical = crate::forge::status_target_url_for(&pr, &attempt.attempt, "dispatch-1");
        let current = with_status(status("dispatch-1", canonical, ReceiptState::Attempted));
        validate_record(folder.path(), &current).unwrap();

        let mut wrong_url = current.clone();
        wrong_url.publication.as_mut().unwrap().statuses[0].target_url =
            crate::forge::status_target_url_for(&pr, &attempt.attempt, "dispatch-2");
        assert!(
            validate_record(folder.path(), &wrong_url)
                .unwrap_err()
                .contains("another attempt identity")
        );
        let mut wrong_id = current;
        wrong_id.publication.as_mut().unwrap().statuses[0].id = "dispatch-2".to_owned();
        assert!(
            validate_record(folder.path(), &wrong_id)
                .unwrap_err()
                .contains("another attempt identity")
        );

        let attempt_url = crate::forge::status_target_url(&pr, &attempt.attempt);
        let legacy_id = legacy_dispatch_id(&attempt_url, at);
        let imported = with_status(status(
            &legacy_id,
            attempt_url.clone(),
            ReceiptState::Accepted,
        ));
        validate_record(folder.path(), &imported).unwrap();

        let mut wrong_legacy_id = imported.clone();
        wrong_legacy_id.publication.as_mut().unwrap().statuses[0].id = "legacy-wrong".to_owned();
        assert!(
            validate_record(folder.path(), &wrong_legacy_id)
                .unwrap_err()
                .contains("another attempt identity")
        );
        let pending_attempt_wide = with_status(status(
            &legacy_id,
            attempt_url.clone(),
            ReceiptState::Attempted,
        ));
        assert!(
            validate_record(folder.path(), &pending_attempt_wide)
                .unwrap_err()
                .contains("another attempt identity")
        );

        let unique = crate::forge::status_target_url_for(&pr, &attempt.attempt, "dispatch-1");
        let unique_id = legacy_dispatch_id(&unique, at);
        let imported_pending =
            with_status(status(&unique_id, unique.clone(), ReceiptState::Attempted));
        validate_record(folder.path(), &imported_pending).unwrap();

        let bogus = format!("{attempt_url}-other");
        let bogus_id = legacy_dispatch_id(&bogus, at);
        let bogus_legacy = with_status(status(&bogus_id, bogus, ReceiptState::Accepted));
        assert!(
            validate_record(folder.path(), &bogus_legacy)
                .unwrap_err()
                .contains("another attempt identity")
        );
    }

    #[test]
    fn ambiguous_legacy_attempt_wide_pending_status_is_held_until_proved() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let (pr, attempt) = legacy_pr();
        let owners = folder.join("owners");
        fs::create_dir_all(&owners).unwrap();
        fs::write(
            owners.join(format!(
                "owner-{}-{}.json",
                escaped(&pr.repository),
                pr.number
            )),
            serde_json::to_vec(&json!({
                "repository": pr.repository,
                "number": pr.number,
                "attempt": attempt.attempt,
                "scope": attempt.scope,
                "base": attempt.base,
                "head": attempt.head,
                "title": attempt.title,
                "body": attempt.body,
                "policy": attempt.policy,
                "at": attempt.at.to_string(),
            }))
            .unwrap(),
        )
        .unwrap();
        let attempt_wide = crate::forge::status_target_url(&pr, &attempt.attempt);
        for receipt in ["attempted", "none"] {
            write_legacy_publication(folder, &pr, &attempt, receipt, &attempt_wide);
            let error = load_or_import(
                folder,
                &pr.repository,
                pr.number,
                Some((&pr, &attempt.policy)),
            )
            .unwrap_err();
            assert!(
                error.contains("ambiguous pending status dispatch"),
                "{receipt}: {error}"
            );
            assert!(load(folder, &pr.repository, pr.number).unwrap().is_none());
            assert!(!path(folder, &pr.repository, pr.number).exists());
        }

        let unique = crate::forge::status_target_url_for(&pr, &attempt.attempt, "dispatch-1");
        write_legacy_publication(folder, &pr, &attempt, "attempted", &unique);
        let parsed = parse_legacy_publication(folder, &pr.repository, pr.number, &attempt, None)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.0.statuses.len(), 1);
        assert_eq!(parsed.0.statuses[0].receipt, ReceiptState::Attempted);
        assert_eq!(parsed.0.statuses[0].target_url, unique);
    }
}
