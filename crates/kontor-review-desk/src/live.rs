//! The desk at work: once a minute it looks for commits nobody has checked.
//!
//! It runs inside the Kontor server and stops with it. The settings file is read
//! again every minute, so a change counts at once and removing it turns the desk
//! off. A file named `STOP` in the desk's folder stops new reviews.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use jiff::{Timestamp, ToSpan};
use kontor_runtime_paseo::client::{PaseoCommand, PaseoTransport};
use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};
use tokio::task::{Id, JoinSet};
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

use crate::check::{Review, check_resumed};
use crate::forge::{self, AGAIN, Forge, Open};
use crate::launch::{self, Meter, Role};
use crate::ownership::ReviewOwner;
use crate::pending;
use crate::probe;
use crate::publication;
use crate::report::{Mark, Outcome, PERSON};
use crate::room;
use crate::session::{self, Desk};
use crate::settings::{Live, Model, Settings};
use crate::store::{self, Last, PostReceipt, Publication, ReceiptState, Record, StatusDispatch};

const EVERY: Duration = Duration::from_secs(60);
/// How often one commit is tried in 24 hours.
const MOST_TRIES: usize = 3;
/// One line for every start and every end of a review.
const LOG: &str = launch::LOG;

/// One live desk worker for a shared desk folder, released when dropped.
#[derive(Debug)]
struct DeskWorker {
    folder: PathBuf,
    file: File,
}

impl DeskWorker {
    fn acquire(folder: &Path) -> Result<Self, String> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(folder.join("live.lock"))
            .map_err(|error| format!("its worker lock could not be opened: {error}"))?;
        match file.try_lock() {
            Ok(()) => Ok(Self {
                folder: folder.to_path_buf(),
                file,
            }),
            Err(std::fs::TryLockError::WouldBlock) => Err(format!(
                "another review desk is already working in {}",
                folder.display()
            )),
            Err(std::fs::TryLockError::Error(error)) => {
                Err(format!("its worker lock could not be taken: {error}"))
            }
        }
    }
}

impl Drop for DeskWorker {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn configured_folder(settings: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(settings).ok()?;
    let parsed = Settings::parse(&text).ok()?;
    Some(parsed.live?.folder)
}

/// Work until `stop` changes.
pub async fn run(settings: PathBuf, mut stop: watch::Receiver<bool>) {
    // Declared before the shift so jobs are aborted before the worker lock is
    // released when this function returns.
    let mut worker: Option<DeskWorker> = None;
    let mut shift = Shift::default();
    let mut tick = tokio::time::interval(EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut trouble = Some("just started".to_owned());
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            Some(ended) = shift.jobs.join_next_with_id() => shift.end(ended),
            _ = tick.tick() => {
                let folder = configured_folder(&settings);
                let mut blocked = None;
                if let Some(folder) = &folder
                    && !worker.as_ref().is_some_and(|held| held.folder == *folder)
                {
                    // A changed folder releases its old claim before taking the new one.
                    worker = None;
                    if folder.is_dir() {
                        match DeskWorker::acquire(folder) {
                            Ok(held) => worker = Some(held),
                            Err(reason) => blocked = Some(reason),
                        }
                    }
                }
                let now = match blocked {
                    Some(reason) => Some(reason),
                    None => shift.round(&settings).await.err(),
                };
                if now != trouble {
                    match &now {
                        Some(reason) => warn!(detail = %reason, "the review desk is not at work"),
                        None => info!("the review desk is at work"),
                    }
                    trouble = now;
                }
            }
        }
    }
}

/// Whether a review ended with a refusal, and which model said so.
#[derive(Debug, Default, PartialEq, Eq)]
enum Refusal {
    #[default]
    None,
    Models(Vec<Model>),
    Unknown,
}

struct Active {
    open: Open,
    review: bool,
}

/// What is going on right now. Losing it loses no result.
#[derive(Default)]
struct Shift {
    paseo: Option<Arc<dyn PaseoTransport>>,
    /// Each review says whether a company refused more work and which model.
    jobs: JoinSet<Refusal>,
    active: HashMap<Id, Active>,
    /// How many of the active jobs are admission-limited review workers.
    reviewing: usize,
    /// Each model's own limits test and hour of rest.
    safety: probe::Safety,
    /// Only when a company refused and the result did not say which model.
    paused_until: Option<Timestamp>,
    /// One room is prepared and opened at a time; reviews still run side by side.
    rooms: Arc<Mutex<()>>,
}

impl Shift {
    fn end(&mut self, ended: Result<(Id, Refusal), tokio::task::JoinError>) {
        let (id, refusal) = match ended {
            Ok(ended) => ended,
            Err(error) => {
                warn!(detail = %error, "a review broke off");
                (error.id(), Refusal::None)
            }
        };
        if self.active.remove(&id).is_some_and(|active| active.review) {
            self.reviewing = self.reviewing.saturating_sub(1);
        }
        match refusal {
            Refusal::None => {}
            Refusal::Models(models) => {
                let now = Timestamp::now();
                for model in &models {
                    self.safety.rest_hour(model, now, session::LIMIT);
                }
            }
            Refusal::Unknown => {
                self.paused_until = Some(Timestamp::now() + 1.hour());
                warn!(
                    "a company refused more work, but the result did not name the model; resting the whole desk for an hour"
                );
            }
        }
    }

    async fn round(&mut self, path: &Path) -> Result<(), String> {
        let text = fs::read_to_string(path).map_err(|_| "it has no settings file")?;
        let mut settings = Settings::parse(&text)?;
        let configured = settings.clone();
        let policy = pending::policy(&settings);
        let live = settings.live.clone().ok_or("it has no `live` settings")?;
        if live.folder.join("STOP").exists() {
            return Err("the STOP file is there".to_owned());
        }
        let owner = fs::metadata(&live.folder)
            .map_err(|_| "its folder is not there")?
            .uid();
        if !live.replaces.is_empty() {
            refuse_second_desk(owner, &live.replaces).await?;
        }
        let paseo = match &self.paseo {
            Some(paseo) => Arc::clone(paseo),
            None => {
                let command = live.paseo.to_str().ok_or("the paseo path is not text")?;
                let paseo: Arc<dyn PaseoTransport> =
                    Arc::new(session::paseo(command, "kontor-review-desk")?);
                Arc::clone(self.paseo.insert(paseo))
            }
        };
        let server = paseo.server_identity().await.map_err(|e| e.to_string())?;
        if server.server_id != live.server {
            return Err("its settings belong to another computer".to_owned());
        }
        let creation_lifecycle = server.supports_creation_lifecycle();

        let now = Timestamp::now();
        let paused = self.paused_until.is_some_and(|until| now < until);
        let mut unavailable = None;
        if !paused {
            self.safety.new_version(&format!("{:?}", server.version));
            let checkers = self
                .safety
                .test_list(
                    &*paseo,
                    &live.project,
                    &live.folder,
                    &configured.checkers,
                    now,
                )
                .await;
            let specialists = self
                .safety
                .test_list(
                    &*paseo,
                    &live.project,
                    &live.folder,
                    &configured.specialists,
                    now,
                )
                .await;
            let kept = probe::paired(&checkers, &specialists);
            if kept.is_empty() {
                unavailable = Some(no_checker_reason(
                    &self.safety,
                    &configured.checkers,
                    &checkers,
                    &specialists,
                    now,
                ));
            }
            settings.checkers = kept;
            settings.specialists = specialists;
        }

        let forge = Forge {
            gh: live.gh.clone(),
        };
        let all = forge.open(&live.repositories).await?;

        let job = Arc::new(Job {
            settings,
            configured,
            live,
            paseo,
            forge,
            rooms: Arc::clone(&self.rooms),
            policy: policy.clone(),
            settings_path: path.to_path_buf(),
            creation_lifecycle,
        });
        let mut recovered = 0usize;
        let mut held_map: BTreeMap<String, Value> = BTreeMap::new();
        for open in all.iter().filter(|_| !paused) {
            if self.reviewing >= job.live.at_once {
                break;
            }
            let reference = open.reference();
            if self
                .active
                .values()
                .any(|active| active.open.reference() == reference)
            {
                continue;
            }
            match job.prepare_open(open, now, unavailable.is_some()).await {
                Prepared::Spawn(owner) => {
                    let task = self.jobs.spawn(Arc::clone(&job).run(open.clone(), owner));
                    self.active.insert(
                        task.id(),
                        Active {
                            open: open.clone(),
                            review: true,
                        },
                    );
                    self.reviewing += 1;
                    if unavailable.is_some() {
                        recovered += 1;
                    }
                }
                Prepared::Held(reason) => {
                    held_map.insert(reference, json!({"reason": reason, "at": now}));
                }
                Prepared::Skip => {}
            }
        }
        let active: Vec<&Open> = self.active.values().map(|active| &active.open).collect();
        let stale: BTreeSet<String> = all
            .iter()
            .filter(|open| open.ready)
            .filter_map(|open| {
                store::load(&job.live.folder, &open.pr.repository, open.pr.number)
                    .ok()
                    .flatten()
                    .filter(|record| record.terminal_stale(&open.pr, &policy))
                    .map(|_| open.reference())
            })
            .collect();
        replace(
            &job.live.folder.join("state.json"),
            &overview(&all, &active, now, &held_map, &stale),
        )?;
        job.close_rooms(&all, &active).await?;
        match unavailable {
            Some(reason) if recovered == 0 => Err(reason),
            _ => Ok(()),
        }
    }
}

/// Says why no checker is left: each dropped checker's own reason, or the
/// missing working specialist of another company.
fn no_checker_reason(
    safety: &probe::Safety,
    checkers: &[Model],
    passed_checkers: &[Model],
    specialists: &[Model],
    now: Timestamp,
) -> String {
    let mut parts = Vec::new();
    for checker in checkers {
        let name = format!("{}/{}", checker.company, checker.model);
        if !passed_checkers.contains(checker) {
            let why = safety
                .why_not(checker, now)
                .unwrap_or_else(|| "not available".to_owned());
            parts.push(format!("{name}: {why}"));
        } else if !specialists
            .iter()
            .any(|specialist| specialist.company != checker.company)
        {
            parts.push(format!(
                "{name}: no working specialist from another company"
            ));
        }
    }
    if parts.is_empty() {
        "no checker is left".to_owned()
    } else {
        format!("no checker is left: {}", parts.join("; "))
    }
}

/// Find the model a refusal names, so only that model rests.
fn refused(models: &[&Model], failures: &[String]) -> Refusal {
    let limited: Vec<&String> = failures
        .iter()
        .filter(|failure| failure.contains(session::LIMIT))
        .collect();
    if limited.is_empty() {
        return Refusal::None;
    }
    let mut found: Vec<Model> = Vec::new();
    for failure in limited {
        let matched: Vec<&Model> = models
            .iter()
            .copied()
            .filter(|model| failure.ends_with(&format!(" on {}: {}", model.model, session::LIMIT)))
            .collect();
        let Some(first) = matched.first().copied() else {
            return Refusal::Unknown;
        };
        if matched.iter().any(|model| *model != first) {
            return Refusal::Unknown;
        }
        let model = first.clone();
        if !found.contains(&model) {
            found.push(model);
        }
    }
    Refusal::Models(found)
}

/// What the review did not check, for the post also under ChangesNeeded.
fn not_checked(settings: &Settings, review: &Review, files: &[room::ChangedFile]) -> Vec<String> {
    let mut found = Vec::new();
    let missing: Vec<&str> = review
        .consultations
        .iter()
        .filter(|consultation| consultation.report.is_err())
        .map(|consultation| consultation.specialist.seat())
        .collect();
    if !missing.is_empty() {
        found.push(format!("specialist missing: {}", missing.join(", ")));
    }
    let unreadable: Vec<&str> = files
        .iter()
        .filter(|file| !file.readable)
        .map(|file| file.path.as_str())
        .filter(|path| !settings.no_text.0.is_match(path))
        .collect();
    if !unreadable.is_empty() {
        found.push(format!("nobody can read: {}", unreadable.join(", ")));
    }
    found
}

/// Two desks never work at the same time. Not knowing counts as working.
async fn refuse_second_desk(owner: u32, job: &str) -> Result<(), String> {
    let asked = tokio::process::Command::new("/bin/launchctl")
        .args(["print", &format!("gui/{owner}/{job}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    match asked.ok().and_then(|status| status.code()) {
        // The only answer that says there is no such job.
        Some(113) => Ok(()),
        Some(0) => Err(format!("the job `{job}` of the old desk is still loaded")),
        _ => Err(format!("nobody can tell whether `{job}` is still loaded")),
    }
}

/// Write a file that is always complete for its readers.
fn replace(file: &Path, content: &Value) -> Result<(), String> {
    let new = file.with_extension("new");
    fs::write(&new, content.to_string())
        .and_then(|()| fs::rename(new, file))
        .map_err(|e| e.to_string())
}

/// What Kontor shows. It comes from GitHub, so it is right after a restart too.
/// The form is the one of the desk before this one.
fn overview(
    all: &[Open],
    active: &[&Open],
    now: Timestamp,
    held: &BTreeMap<String, Value>,
    stale: &BTreeSet<String>,
) -> Value {
    let (mut shown, mut seen, mut failed) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let mut queue = Vec::new();
    for open in all.iter().filter(|open| open.ready) {
        let (reference, key) = (open.reference(), room::ticket(&open.pr.title));
        seen.insert(
            reference.clone(),
            json!({"status": "open", "key": key, "repo": open.pr.repository}),
        );
        let hold = held.get(&reference);
        let stale_mark = stale.contains(&reference);
        let stage = if hold.is_some() {
            "reviewing"
        } else {
            match &open.mark {
                _ if active.iter().any(|a| a.reference() == reference) => "reviewing",
                Some(_) if stale_mark => "re-review",
                Some(mark) if mark.state == "SUCCESS" => "done",
                Some(mark)
                    if mark.state == "FAILURE"
                        || (mark.state == "PENDING" && mark.text.starts_with(PERSON)) =>
                {
                    "waiting for author"
                }
                Some(mark) if mark.state == "ERROR" => {
                    failed.insert(
                        reference,
                        json!({"key": key, "failed_at": mark.at, "error": mark.text}),
                    );
                    continue;
                }
                _ => {
                    if open.waits(now) {
                        queue.push(json!({"pr": reference, "since": open.committed}));
                    }
                    continue;
                }
            }
        };
        let at = open.mark.as_ref().map(|mark| mark.at);
        let mut entry = json!({"stage": stage, "repo": open.pr.repository, "key": key, "draft": false,
            "github_head": open.pr.head, "head_sha": open.pr.head, "last_event_at": at,
            "reviewed_at": at.filter(|_| stage != "reviewing")});
        if let Some(hold) = hold {
            entry["held"] = hold.clone();
        }
        if stale_mark {
            entry["stale"] = json!(true);
        }
        shown.insert(reference, entry);
    }
    json!({"schema_version": 1, "updated_at": now, "active": shown, "seen": seen, "queue": queue, "failed": failed, "held": held})
}

/// Whether GitHub still describes the exact pull request inputs this result
/// was produced for.
fn same_inputs(pr: &room::PullRequest, other: &room::PullRequest) -> bool {
    pr.repository == other.repository
        && pr.number == other.number
        && pr.base == other.base
        && pr.head == other.head
        && pr.title == other.title
        && pr.body == other.body
}

/// What the legacy log says about how often `head` was started. Session
/// accounting comes from the durable launch journal in `launch`.
fn spent(log: &str, head: &str, now: Timestamp) -> (usize, usize) {
    let sessions = launch::legacy_sessions(log, now);
    let mut tries = 0;
    for line in log.lines() {
        let line: Value = serde_json::from_str(line).unwrap_or_default();
        let at = line["at"].as_str().and_then(|at| at.parse().ok());
        if at.is_none_or(|at: Timestamp| at < now - 24.hours()) {
            continue;
        }
        let started = line["event"] == "start";
        // A resumed review reuses the stored checker and starts no checker
        // session in this attempt.
        let checker = line["checker"].as_bool().unwrap_or(true);
        if line["head"] == head {
            // A complete review, including a yellow one, starts the count again.
            let person = line["mark"]
                .as_str()
                .is_some_and(|mark| mark.starts_with(PERSON));
            let missed = line["mark"]
                .as_str()
                .is_some_and(|mark| mark.starts_with("Not reviewed"));
            let whole = !started
                && !missed
                && (person || line["failures"].as_array().is_some_and(Vec::is_empty));
            tries = if whole {
                0
            } else {
                tries + usize::from(started && checker)
            };
        }
    }
    (sessions, tries)
}

fn not_reviewed(reason: &str, again: bool) -> String {
    let end = if again { AGAIN } else { "" };
    // GitHub refuses a longer text, and the end must stay readable.
    let room = 124 - end.chars().count();
    let reason: String = reason.chars().take(room).collect();
    format!("Not reviewed: {reason}. {end}")
        .trim_end()
        .to_owned()
}

fn person_text(reason: &str) -> String {
    let prefix = format!("{PERSON}: ");
    let room = 140usize.saturating_sub(prefix.chars().count());
    let one: String = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let reason: String = one.chars().take(room).collect();
    format!("{prefix}{reason}")
}

/// The mark for a result read back from the desk's own post.
fn restored(mark: Mark) -> (&'static str, String) {
    match mark {
        Mark::Passed => ("success", "No blocking problem, see the review".to_owned()),
        Mark::ChangesNeeded => ("failure", "Changes needed, see the review".to_owned()),
        Mark::NeedsPerson(_) => ("pending", format!("{PERSON}, see the review")),
        Mark::NotReviewed(_) => ("error", "Not reviewed, see the review".to_owned()),
    }
}

/// The mark for one result, in GitHub's words and in ours.
fn verdict(outcome: &Outcome, again: bool) -> (&'static str, String) {
    match (&outcome.mark, outcome.open_questions.len()) {
        (Mark::Passed, 0) => ("success", "Passed".to_owned()),
        (Mark::Passed, open) => ("success", format!("Passed, open questions: {open}")),
        (Mark::ChangesNeeded, _) => (
            "failure",
            if again {
                format!("Changes needed: {}. {AGAIN}", outcome.blocking.len())
            } else {
                format!("Changes needed: {}", outcome.blocking.len())
            },
        ),
        (Mark::NeedsPerson(reason), _) => ("pending", person_text(reason)),
        (Mark::NotReviewed(reason), _) => ("error", not_reviewed(reason, again)),
    }
}

/// The rooms nobody needs any more: every one that is not the newest of an open
/// pull request. A review still works in its room after somebody merged.
fn old_rooms(mut rooms: Vec<String>, open: &[Open], active: &[&Open]) -> Vec<String> {
    let key = |open: &Open| room::key(&open.pr.repository, open.pr.number);
    let open: Vec<_> = open.iter().map(key).collect();
    let active: Vec<_> = active.iter().map(|open| key(open)).collect();
    // The end of the name grows with time.
    rooms.sort();
    let start = |room: &str| room.rsplit_once('-').map(|(start, _)| start.to_owned());
    let mut old = Vec::new();
    for (at, name) in rooms.iter().enumerate() {
        let Some(key) = start(name) else { continue };
        let newest = rooms.get(at + 1).and_then(|next| start(next)) != Some(key.clone());
        if !active.contains(&key) && !(newest && open.contains(&key)) {
            old.push(name.clone());
        }
    }
    old
}

/// How one review attempt ended when it did not finish normally.
#[derive(Debug)]
enum ReviewError {
    /// The review failed and GitHub may record a retryable error mark.
    Retry(String, bool),
    /// Publication or durable evidence is held; never overwrite the existing
    /// mark or replay consultation work.
    Hold(String),
}

/// Result of one guarded status dispatch.
enum MarkDispatch {
    Accepted,
    /// The existing accepted final dispatch was finalized without another write.
    Finalized,
    /// Current inputs or policy changed before dispatch; write nothing.
    Stale,
    Failed(String),
}

/// What the durable-owner preflight decided for one pull request.
#[allow(clippy::large_enum_variant)]
enum Prepared {
    /// A review job may run under this active ownership.
    Spawn(ReviewOwner),
    /// Obligations remain but recovery is not provable now. The worker is
    /// released instead of holding an `at_once` review slot every poll.
    Held(String),
    /// Nothing to do for this pull request now.
    Skip,
}

fn is_no_checker_retry(
    record: &Record,
    pr: &room::PullRequest,
    policy: &str,
) -> Result<bool, String> {
    let Some(publication) = &record.publication else {
        return Ok(false);
    };
    let Some(last) = &publication.last else {
        return Ok(false);
    };
    validate_marker_shape(record, last, pr, policy)?;
    if last.post_expected || last.state != "error" || !last.text.starts_with("Not reviewed") {
        return Ok(false);
    }
    let inner = last
        .marker
        .strip_prefix("<!-- kontor-pr-desk-review ")
        .and_then(|text| text.strip_suffix(" -->"))
        .ok_or_else(|| "the saved marker is malformed".to_owned())?;
    let parts: Vec<&str> = inner.split_whitespace().collect();
    Ok(parts.get(3).copied() == Some("none"))
}

fn update_pending_held(
    pending: &mut pending::Pending,
    launch: &launch::Launch,
    reason: &str,
) -> bool {
    if launch.checker {
        return false;
    }
    let Some(index) = launch.index else {
        return false;
    };
    let Some(consultation) = pending.consultations.get_mut(index) else {
        return false;
    };
    if consultation.specialist.seat() != launch.role || consultation.report.is_ok() {
        return false;
    }
    consultation.report = Err(format!("launch {} is held: {reason}", launch.id));
    if let Some(seat) = pending.seats.get_mut(index) {
        *seat = None;
    }
    if let Some(receipt) = pending.receipts.get_mut(index) {
        *receipt = None;
    }
    true
}

fn pending_order_ids(open: &Open, consumed: &[String]) -> Vec<String> {
    open.review_orders()
        .into_iter()
        .filter(|post| !consumed.iter().any(|id| id == &post.id))
        .map(|post| post.id.clone())
        .collect()
}

fn pending_missed(pending: &pending::Pending) -> Vec<String> {
    let mut found = Vec::new();
    let missing: Vec<&str> = pending
        .consultations
        .iter()
        .filter(|consultation| consultation.report.is_err())
        .map(|consultation| consultation.specialist.seat())
        .collect();
    if !missing.is_empty() {
        found.push(format!("specialist missing: {}", missing.join(", ")));
    }
    if !pending.gaps.is_empty() {
        found.push(format!("nobody can read: {}", pending.gaps.join(", ")));
    }
    found
}

fn pending_marker(
    scope: &str,
    attempt: &str,
    pending: &pending::Pending,
) -> Result<String, String> {
    pending.check_integrity()?;
    let gaps: Vec<&str> = pending.gaps.iter().map(String::as_str).collect();
    let outcome = crate::report::decide(&pending.checker, &pending.consultations, vec![], &gaps);
    let missed = pending_missed(pending);
    let result_key = publication::result_key(&outcome, &missed);
    Ok(forge::scoped_marker(scope, attempt, &result_key, &outcome))
}

fn validate_marker_shape(
    record: &Record,
    last: &Last,
    pr: &room::PullRequest,
    policy: &str,
) -> Result<(), String> {
    let attempt = record
        .attempt
        .as_ref()
        .ok_or_else(|| "the saved publication has no review attempt".to_owned())?;
    let scope = pending::scope(pr, policy);
    if attempt.scope != scope || attempt.policy != policy {
        return Err("the saved marker belongs to another scope or attempt".to_owned());
    }
    let prefix = format!("<!-- kontor-pr-desk-review {scope} {} ", attempt.attempt);
    if !last.marker.starts_with(&prefix) || !last.marker.ends_with(" -->") {
        return Err("the saved marker belongs to another scope or attempt".to_owned());
    }
    let inner = last
        .marker
        .strip_prefix("<!-- kontor-pr-desk-review ")
        .and_then(|text| text.strip_suffix(" -->"))
        .ok_or_else(|| "the saved marker is malformed".to_owned())?;
    let parts: Vec<&str> = inner.split_whitespace().collect();
    if parts.len() != 4 || parts[0] != scope || parts[1] != attempt.attempt {
        return Err("the saved marker is malformed".to_owned());
    }
    let word = parts[3];
    let (expected_state, prefix_text) = match word {
        "passed" => ("success", "Passed"),
        "changes" => ("failure", "Changes needed"),
        "look" => ("pending", PERSON),
        "none" => ("error", "Not reviewed"),
        _ => return Err("the saved marker has an unknown result word".to_owned()),
    };
    if last.state != expected_state {
        return Err(format!(
            "the saved state {} does not match its marker word {word}",
            last.state
        ));
    }
    if !last.text.starts_with(prefix_text) {
        return Err("the saved mark text does not match its marker word".to_owned());
    }
    Ok(())
}

fn validate_saved_record(
    record: &Record,
    pending: &pending::Pending,
    pr: &room::PullRequest,
    policy: &str,
    settings: &Settings,
    files: &[room::ChangedFile],
) -> Result<(), String> {
    let publication = record
        .publication
        .as_ref()
        .ok_or_else(|| "the saved publication disappeared".to_owned())?;
    let last = publication
        .last
        .as_ref()
        .ok_or_else(|| "the saved publication has no result".to_owned())?;
    validate_marker_shape(record, last, pr, policy)?;
    let Some(coverage) = &record.coverage else {
        return Err("the saved publication evidence has no retained coverage".to_owned());
    };
    if publication.proof != coverage.proof {
        return Err("the saved publication is not bound to its retained coverage".to_owned());
    }
    pending.validate(settings, files)?;
    let gaps: Vec<&str> = pending.gaps.iter().map(String::as_str).collect();
    let outcome = crate::report::decide(&pending.checker, &pending.consultations, vec![], &gaps);
    let missed = pending_missed(pending);
    let result_key = publication::result_key(&outcome, &missed);
    let scope = pending::scope(pr, policy);
    let attempt = record
        .attempt
        .as_ref()
        .ok_or_else(|| "the saved publication has no review attempt".to_owned())?;
    let marker = forge::scoped_marker(&scope, &attempt.attempt, &result_key, &outcome);
    if marker != last.marker {
        return Err("the saved marker does not match its retained coverage".to_owned());
    }
    let (expected_state, expected_text) = verdict(&outcome, last.text.ends_with(AGAIN));
    if last.state != expected_state {
        return Err(format!(
            "the saved state {} does not match its retained coverage",
            last.state
        ));
    }
    let expected_text: String = expected_text.chars().take(140).collect();
    if last.text != expected_text {
        return Err("the saved mark text does not match its retained coverage".to_owned());
    }
    Ok(())
}

/// Validate that a terminal proof still matches its exact retained coverage
/// and the public result marker before proof and cleanup become durable.
///
/// # Errors
/// Names the mismatched evidence.
pub(crate) fn validate_terminal_result(record: &Record) -> Result<(), String> {
    let publication = record
        .publication
        .as_ref()
        .ok_or_else(|| "the terminal result has no publication state".to_owned())?;
    let last = publication
        .last
        .as_ref()
        .ok_or_else(|| "the terminal result has no result".to_owned())?;
    let Some(attempt) = &record.attempt else {
        return Err("the terminal result has no review attempt".to_owned());
    };
    let pr = attempt.pr();
    let policy = attempt.policy.as_str();
    validate_marker_shape(record, last, &pr, policy)?;
    let Some(coverage) = &record.coverage else {
        return Err("the terminal result has no retained coverage".to_owned());
    };
    if publication.proof != coverage.proof {
        return Err("the terminal result is not bound to its retained coverage".to_owned());
    }
    coverage.pending.check_integrity()?;
    if coverage.pending.has_missing() {
        return Err("the terminal result still misses a required consultation".to_owned());
    }
    if last.text.ends_with(AGAIN) {
        return Err("a retryable result is not terminal".to_owned());
    }
    let marker = pending_marker(&attempt.scope, &attempt.attempt, &coverage.pending)?;
    if marker != last.marker {
        return Err("the terminal marker does not match its retained coverage".to_owned());
    }
    let gaps: Vec<&str> = coverage.pending.gaps.iter().map(String::as_str).collect();
    let outcome = crate::report::decide(
        &coverage.pending.checker,
        &coverage.pending.consultations,
        vec![],
        &gaps,
    );
    let (state, text) = verdict(&outcome, false);
    let text: String = text.chars().take(140).collect();
    if last.state != state {
        return Err("the terminal state does not match its retained coverage".to_owned());
    }
    if last.text != text {
        return Err("the terminal text does not match its retained coverage".to_owned());
    }
    Ok(())
}

pub(crate) fn restored_from_last(last: &Last) -> (String, String) {
    if last.text.ends_with(AGAIN) {
        (last.state.clone(), last.text.clone())
    } else {
        let mark = match last.state.as_str() {
            "success" => Mark::Passed,
            "failure" => Mark::ChangesNeeded,
            "pending" => Mark::NeedsPerson(String::new()),
            _ => Mark::NotReviewed(String::new()),
        };
        let (state, text) = restored(mark);
        (state.to_owned(), text)
    }
}

/// Whether a stored publication still needs a worker to reconcile, resume or
/// publish evidence. A retryable mark waiting for its hour is not recovery.
fn publication_needs_recovery(record: &Record) -> bool {
    let Some(attempt) = &record.attempt else {
        return false;
    };
    let Some(publication) = &record.publication else {
        return true;
    };
    let Some(last) = &publication.last else {
        return true;
    };
    if !publication.mark_set {
        return true;
    }
    if let Some(coverage) = &record.coverage
        && !coverage.pending.has_missing()
    {
        if let Ok(marker) = pending_marker(&attempt.scope, &attempt.attempt, &coverage.pending)
            && marker != last.marker
        {
            return true;
        }
        if publication.final_result {
            return true;
        }
    }
    false
}

/// Everything one review needs.
struct Job {
    settings: Settings,
    /// Review settings before currently resting models were filtered out.
    configured: Settings,
    live: Live,
    paseo: Arc<dyn PaseoTransport>,
    forge: Forge,
    rooms: Arc<Mutex<()>>,
    /// Canonical review policy of `configured`.
    policy: String,
    /// The authoritative settings file, reread before publication.
    settings_path: PathBuf,
    /// Whether the session connection advertises the keyed creation lifecycle.
    creation_lifecycle: bool,
}

impl Job {
    fn note(&self, line: &Value) -> Result<(), String> {
        File::options()
            .create(true)
            .append(true)
            .open(self.live.folder.join(LOG))
            .and_then(|mut log| writeln!(log, "{line}"))
            .map_err(|e| format!("the log could not be written: {e}"))
    }

    fn effective_policy(&self) -> Result<String, String> {
        let text = fs::read_to_string(&self.settings_path)
            .map_err(|error| format!("the authoritative settings could not be read: {error}"))?;
        let settings = Settings::parse(&text)?;
        Ok(pending::policy(&settings))
    }

    /// Return whether `self.policy` is still the authoritative policy,
    /// recording a verified supersession for the current one.
    fn policy_current(&self, pr: &room::PullRequest) -> Result<bool, String> {
        let current = self.effective_policy()?;
        if current == self.policy {
            Ok(true)
        } else {
            publication::mark_superseded(&self.live.folder, pr, &current)?;
            Ok(false)
        }
    }

    /// Recheck every frozen input immediately before a publication effect.
    async fn inputs_current(
        &self,
        pr: &room::PullRequest,
        stage: &str,
    ) -> Result<bool, ReviewError> {
        let after = self
            .forge
            .one(&pr.repository, pr.number)
            .await
            .map_err(|error| {
                ReviewError::Hold(format!(
                    "the review inputs could not be checked {stage}: {error}"
                ))
            })?;
        if !same_inputs(pr, &after.pr) {
            warn!(
                repository = %pr.repository,
                number = pr.number,
                head = %pr.head,
                "the reviewed pull request changed {stage}"
            );
            return Ok(false);
        }
        Ok(true)
    }

    async fn current_files(
        &self,
        pr: &room::PullRequest,
    ) -> Result<Vec<room::ChangedFile>, ReviewError> {
        let folder = self.live.folder.clone();
        let pr = pr.clone();
        tokio::task::spawn_blocking(move || room::inspect(&folder, &pr))
            .await
            .map_err(|error| {
                ReviewError::Hold(format!("the changed files could not be inspected: {error}"))
            })?
            .map_err(|error| {
                ReviewError::Hold(format!("the changed files could not be inspected: {error}"))
            })
    }

    fn load_record(&self, pr: &room::PullRequest) -> Result<Record, String> {
        store::load(&self.live.folder, &pr.repository, pr.number)?.ok_or_else(|| {
            format!(
                "the review record for {}#{} is missing",
                pr.repository, pr.number
            )
        })
    }

    fn save_held(&self, owner: &ReviewOwner, reason: &str) {
        let _ = store::update(
            &self.live.folder,
            &owner.repository,
            owner.number,
            |record| {
                if let Some(attempt) = &mut record.attempt
                    && attempt.attempt == owner.attempt
                {
                    attempt.held = Some(reason.to_owned());
                    attempt.at = Timestamp::now();
                }
                Ok(())
            },
        );
    }

    fn clear_held(&self, owner: &ReviewOwner) -> Result<ReviewOwner, String> {
        store::update(
            &self.live.folder,
            &owner.repository,
            owner.number,
            |record| {
                let Some(attempt) = &mut record.attempt else {
                    return Err("the review ownership record disappeared".to_owned());
                };
                if attempt.attempt != owner.attempt {
                    return Err("the review ownership record belongs to another attempt".to_owned());
                }
                attempt.held = None;
                attempt.at = Timestamp::now();
                Ok(attempt.clone())
            },
        )
    }

    fn settle_status(
        &self,
        pr: &room::PullRequest,
        id: &str,
        receipt: ReceiptState,
        detail: &str,
    ) -> Result<(), String> {
        let detail: String = detail.chars().take(500).collect();
        store::update(&self.live.folder, &pr.repository, pr.number, |record| {
            store::settle_dispatch(record, id, receipt, &detail);
            Ok(())
        })
    }

    /// Finalize an attempt from an accepted final dispatch and complete valid
    /// coverage before any retry, retirement or successor order. Reconciling
    /// readback settles an uncertain dispatch without writing a new status.
    async fn finalize_terminal(
        &self,
        pr: &room::PullRequest,
        record: &mut Record,
    ) -> Result<bool, String> {
        if store::terminal_ready(record)? {
            store::finish_result(&self.live.folder, record, Timestamp::now())?;
            return Ok(true);
        }
        if record.attempt.is_none()
            || !record
                .publication
                .as_ref()
                .is_some_and(|publication| publication.final_result)
        {
            return Ok(false);
        }
        let _ = self.reconcile_effects(pr, record).await?;
        if store::terminal_ready(record)? {
            store::finish_result(&self.live.folder, record, Timestamp::now())?;
            return Ok(true);
        }
        Ok(false)
    }

    async fn mark_checked(
        &self,
        pr: &room::PullRequest,
        attempt_id: &str,
        result: &str,
        state: &str,
        text: &str,
        stage: &str,
    ) -> Result<MarkDispatch, ReviewError> {
        let text: String = text.chars().take(140).collect();
        let folder = &self.live.folder;
        let mut record = store::load(folder, &pr.repository, pr.number)
            .map_err(ReviewError::Hold)?
            .ok_or_else(|| ReviewError::Hold("the review record disappeared".to_owned()))?;
        if record
            .attempt
            .as_ref()
            .is_none_or(|attempt| attempt.attempt != attempt_id)
        {
            return Err(ReviewError::Hold(
                "the review attempt changed before publication".to_owned(),
            ));
        }
        if let Some(reason) = self
            .reconcile_effects(pr, &mut record)
            .await
            .map_err(ReviewError::Hold)?
        {
            return Err(ReviewError::Hold(reason));
        }
        if store::terminal_ready(&record).map_err(ReviewError::Hold)? {
            store::finish_result(&self.live.folder, &mut record, Timestamp::now())
                .map_err(ReviewError::Hold)?;
            return Ok(MarkDispatch::Finalized);
        }
        if !self.inputs_current(pr, stage).await? {
            return Ok(MarkDispatch::Stale);
        }
        if !self.policy_current(pr).map_err(|error| {
            ReviewError::Hold(format!(
                "the review policy could not be checked {stage}: {error}"
            ))
        })? {
            warn!(
                repository = %pr.repository,
                number = pr.number,
                head = %pr.head,
                "the effective review policy changed {stage}"
            );
            return Ok(MarkDispatch::Stale);
        }
        let id = uuid::Uuid::now_v7().to_string();
        let target_url = forge::status_target_url_for(pr, attempt_id, &id);
        let dispatch = store::update(folder, &pr.repository, pr.number, |record| {
            let Some(attempt) = record.attempt.clone() else {
                return Err("the review attempt disappeared".to_owned());
            };
            if attempt.attempt != attempt_id {
                return Err("the review attempt changed before publication".to_owned());
            }
            let publication = record
                .publication
                .get_or_insert_with(|| Publication::new(&attempt));
            if !publication.matches_attempt(&attempt) {
                return Err("the publication state belongs to other inputs or attempt".to_owned());
            }
            if !publication.pending_statuses().is_empty() {
                return Err("an earlier result mark is still pending".to_owned());
            }
            let dispatch = StatusDispatch {
                id: id.clone(),
                result: result.to_owned(),
                head: pr.head.clone(),
                state: state.to_owned(),
                text: text.clone(),
                attempt: attempt_id.to_owned(),
                target_url: target_url.clone(),
                at: Timestamp::now(),
                receipt: ReceiptState::Attempted,
                detail: String::new(),
            };
            publication.statuses.push(dispatch.clone());
            Ok(dispatch)
        })
        .map_err(ReviewError::Hold)?;
        match self.forge.mark_once_at(pr, state, &text, &target_url).await {
            Ok(()) => {
                self.settle_status(pr, &dispatch.id, ReceiptState::Accepted, "")
                    .map_err(ReviewError::Hold)?;
                Ok(MarkDispatch::Accepted)
            }
            Err(reason) => {
                let receipt = if forge::refused(&reason) {
                    ReceiptState::Refused
                } else {
                    ReceiptState::Attempted
                };
                let _ = self.settle_status(pr, &dispatch.id, receipt, &reason);
                Ok(MarkDispatch::Failed(reason))
            }
        }
    }

    /// Reconcile every unresolved post and status dispatch against GitHub's
    /// exact readback. Settlements are persisted even when another effect
    /// remains pending. Absence, a time limit or an empty list never settles a
    /// write; only an exact matching row or a proved refusal does.
    async fn reconcile_effects(
        &self,
        pr: &room::PullRequest,
        record: &mut Record,
    ) -> Result<Option<String>, String> {
        let Some(attempt) = record.attempt.clone() else {
            if record.publication.is_some() {
                return Err("the publication state belongs to no review attempt".to_owned());
            }
            return Ok(None);
        };
        let Some(existing) = record.publication.clone() else {
            return Ok(None);
        };
        if !existing.matches_attempt(&attempt) {
            return Err("the publication state belongs to other inputs or attempt".to_owned());
        }
        let mut updated = record.clone();
        let mut changed = false;
        let mut pending = None;
        let validation_pr = attempt.pr();
        if let Some(publication) = &updated.publication
            && let Some(last) = &publication.last
        {
            validate_marker_shape(&updated, last, &validation_pr, &publication.policy)?;
        }
        if let Some(publication) = &mut updated.publication {
            if let Some(last) = publication.last.clone() {
                let post_pending = last.post_expected
                    && matches!(
                        publication.post.state,
                        ReceiptState::Attempted | ReceiptState::Accepted
                    );
                if post_pending {
                    match self.forge.one(&pr.repository, pr.number).await {
                        Ok(after) => {
                            if after.has_desk_marker(&last.marker)
                                || after.marker_at(&last.marker).is_some()
                            {
                                if publication.post.state != ReceiptState::Accepted {
                                    publication.post.state = ReceiptState::Accepted;
                                    publication.post.detail.clear();
                                    changed = true;
                                }
                            } else if pending.is_none() {
                                pending = Some(format!(
                                    "the review post for attempt {} is still pending",
                                    attempt.attempt
                                ));
                            }
                        }
                        Err(error) => {
                            if pending.is_none() {
                                pending = Some(format!(
                                    "the earlier review post could not be read back: {error}"
                                ));
                            }
                        }
                    }
                }
            }
            let pending_ids: Vec<String> = publication
                .statuses
                .iter()
                .filter(|dispatch| {
                    matches!(
                        dispatch.receipt,
                        ReceiptState::None | ReceiptState::Attempted
                    )
                })
                .map(|dispatch| dispatch.id.clone())
                .collect();
            let mut by_head: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for dispatch in &publication.statuses {
                if !pending_ids.contains(&dispatch.id) {
                    continue;
                }
                if dispatch.head != attempt.head
                    || dispatch.attempt != attempt.attempt
                    || dispatch.target_url.is_empty()
                {
                    return Err(
                        "a saved status dispatch belongs to another commit or attempt".to_owned(),
                    );
                }
                by_head
                    .entry(dispatch.head.clone())
                    .or_default()
                    .push(dispatch.id.clone());
            }
            for (head, ids) in by_head {
                match self.forge.statuses_for(&pr.repository, &head).await {
                    Ok(statuses) => {
                        for status in &statuses {
                            for dispatch in &mut publication.statuses {
                                if ids.contains(&dispatch.id)
                                    && dispatch.matches(status)
                                    && dispatch.receipt != ReceiptState::Accepted
                                {
                                    dispatch.receipt = ReceiptState::Accepted;
                                    dispatch.detail.clear();
                                    changed = true;
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if pending.is_none() {
                            pending = Some(format!(
                                "the result mark for attempt {} could not be read back from {head}: {error}",
                                attempt.attempt
                            ));
                        }
                    }
                }
            }
            if pending.is_none() {
                let unresolved = publication.statuses.iter().any(|dispatch| {
                    matches!(
                        dispatch.receipt,
                        ReceiptState::None | ReceiptState::Attempted
                    )
                });
                if unresolved {
                    pending = Some(format!(
                        "the result mark for attempt {} is still pending",
                        attempt.attempt
                    ));
                }
            }
        }
        if changed {
            store::save(&self.live.folder, &mut updated)?;
            *record = updated;
        }
        Ok(pending)
    }

    async fn settle_record(
        &self,
        pr: &room::PullRequest,
        record: &mut Record,
    ) -> Result<(), String> {
        match self.reconcile_effects(pr, record).await? {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }

    async fn retire_owner_effects(
        &self,
        record: &mut Record,
        owner: &ReviewOwner,
    ) -> Result<(), String> {
        let folder = &self.live.folder;
        let pr = owner.pr();
        if let Some(publication) = &record.publication {
            if !publication.matches_attempt(owner) {
                return Err("the publication record belongs to another review attempt".to_owned());
            }
            self.settle_record(&pr, record).await?;
        }
        let states = launch::states(folder)?;
        for state in states.iter().filter(|state| {
            state.launch.repository == owner.repository
                && state.launch.number == owner.number
                && state.recoverable()
        }) {
            let desk = Desk::stored(
                &*self.paseo,
                &state.launch,
                Duration::from_secs(self.settings.timeout_minutes * 60),
            );
            desk.retire_owned_launch(folder, state, "the review attempt was superseded")
                .await?;
        }
        Ok(())
    }

    fn same_owner_scope(
        owner: &ReviewOwner,
        pr: &room::PullRequest,
        policy: &str,
        scope: &str,
    ) -> bool {
        owner.scope == scope
            && owner.policy == policy
            && owner.repository == pr.repository
            && owner.number == pr.number
            && owner.base == pr.base
            && owner.head == pr.head
            && owner.title == pr.title
            && owner.body == pr.body
    }

    async fn missing_owner_ledger_reason(
        &self,
        repository: &str,
        number: u64,
    ) -> Result<Option<String>, String> {
        let states = launch::states(&self.live.folder)?;
        for state in states.into_iter().filter(|state| {
            state.launch.repository == repository
                && state.launch.number == number
                && state.recoverable()
        }) {
            let desk = Desk::stored(
                &*self.paseo,
                &state.launch,
                Duration::from_secs(self.settings.timeout_minutes * 60),
            );
            if let Err(reason) = desk.settle_unowned_launch(&self.live.folder, &state).await {
                return Ok(Some(reason));
            }
        }
        Ok(None)
    }

    fn seed_orders(record: &mut Record, open: &Open) -> bool {
        if record.orders_seeded {
            return false;
        }
        record.orders_seeded = true;
        if let Some(mark) = &open.mark {
            for post in open.review_orders() {
                if post.at <= mark.at && !record.consumed_orders.contains(&post.id) {
                    record.consumed_orders.push(post.id.clone());
                }
            }
        }
        if record.consumed_orders.len() > 1 {
            let mut sorted = record.consumed_orders.clone();
            sorted.sort();
            sorted.dedup();
            record.consumed_orders = sorted;
        }
        true
    }

    fn release_attempt_record(&self, record: &mut Record) -> Result<(), String> {
        if record.attempt.is_none()
            && record.coverage.is_none()
            && record.publication.is_none()
            && record.pending_final.is_none()
        {
            return Ok(());
        }
        if record.coverage.is_some() || record.publication.is_some() {
            return Err("the review record still retains evidence".to_owned());
        }
        if record.revision > 0 {
            store::archive_record(&self.live.folder, record)?;
        }
        let mut next = record.clone();
        next.attempt = None;
        next.coverage = None;
        next.publication = None;
        next.pending_final = None;
        if next.revision == 0 {
            *record = next;
        } else {
            store::save(&self.live.folder, &mut next)?;
            *record = next;
        }
        Ok(())
    }

    async fn prepare_open(
        &self,
        open: &Open,
        now: Timestamp,
        checker_unavailable: bool,
    ) -> Prepared {
        if let Some(reason) = &open.order_read_error {
            return Prepared::Held(reason.clone());
        }
        let folder = &self.live.folder;
        let pr = &open.pr;
        let scope = pending::scope(pr, &self.policy);
        let mut record = match store::load_or_import(
            folder,
            &pr.repository,
            pr.number,
            Some((pr, &self.policy)),
        ) {
            Ok(Some(record)) => record,
            Ok(None) => Record::new(&pr.repository, pr.number),
            Err(reason) => return Prepared::Held(reason),
        };
        let mut finalized = false;
        if record.pending_final.is_some() {
            match store::finish_cleanup(folder, &mut record) {
                Ok(_) => finalized = true,
                Err(reason) => return Prepared::Held(reason),
            }
        }
        if record.attempt.is_some() {
            match self.finalize_terminal(pr, &mut record).await {
                Ok(done) => finalized = done,
                Err(reason) => {
                    if let Some(current) = &record.attempt {
                        self.save_held(current, &reason);
                    }
                    return Prepared::Held(reason);
                }
            }
        }
        let seeded = Self::seed_orders(&mut record, open);
        if record.revision == 0 {
            record = match store::create(folder, record) {
                Ok(record) => record,
                Err(reason) => return Prepared::Held(reason),
            };
        } else if seeded && let Err(reason) = store::save(folder, &mut record) {
            return Prepared::Held(reason);
        }
        let github_orders = pending_order_ids(open, &record.consumed_orders);
        if let Some(current) = record.attempt.clone() {
            let same_scope = Self::same_owner_scope(&current, pr, &self.policy, &scope);
            let newer_order = github_orders
                .iter()
                .any(|id| !current.admitted_orders.contains(id));
            if !same_scope || newer_order {
                if checker_unavailable {
                    self.save_held(&current, "no checker is left");
                    return Prepared::Held("no checker is left".to_owned());
                }
                let mut carry_orders = current.admitted_orders.clone();
                for id in &github_orders {
                    if !carry_orders.contains(id) {
                        carry_orders.push(id.clone());
                    }
                }
                if let Err(reason) = self.retire_owner_effects(&mut record, &current).await {
                    self.save_held(&current, &reason);
                    return Prepared::Held(reason);
                }
                return self
                    .prepare_new_attempt(
                        open,
                        now,
                        checker_unavailable,
                        &mut record,
                        Some(&current),
                        carry_orders,
                        github_orders,
                        finalized,
                    )
                    .await;
            }
            return self
                .prepare_existing_attempt(open, now, checker_unavailable, record, current)
                .await;
        }
        match self
            .missing_owner_ledger_reason(&pr.repository, pr.number)
            .await
        {
            Ok(Some(reason)) => return Prepared::Held(reason),
            Ok(None) => {}
            Err(reason) => return Prepared::Held(reason),
        }
        self.prepare_new_attempt(
            open,
            now,
            checker_unavailable,
            &mut record,
            None,
            Vec::new(),
            github_orders,
            finalized,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn prepare_new_attempt(
        &self,
        open: &Open,
        now: Timestamp,
        checker_unavailable: bool,
        record: &mut Record,
        previous: Option<&ReviewOwner>,
        carry_orders: Vec<String>,
        github_orders: Vec<String>,
        just_finalized: bool,
    ) -> Prepared {
        let folder = &self.live.folder;
        let pr = &open.pr;
        let superseded = record.is_superseded(pr, &self.policy);
        let stale_terminal = record.terminal_stale(pr, &self.policy);
        let record_recovery = previous.is_none()
            && record
                .publication
                .as_ref()
                .is_some_and(|item| item.last.is_none() || !item.mark_set);
        let ordered = !github_orders.is_empty() || !carry_orders.is_empty();
        let waits_mark = !(just_finalized && !ordered) && open.waits_with_orders(now, ordered);
        let waiting = open.open && (waits_mark || superseded || record_recovery || stale_terminal);
        if !waiting {
            if (previous.is_none() || (record.coverage.is_none() && record.publication.is_none()))
                && let Err(reason) = self.release_attempt_record(record)
            {
                if let Some(old) = previous {
                    self.save_held(old, &reason);
                }
                return Prepared::Held(reason);
            }
            return Prepared::Skip;
        }
        let pending_existing = record
            .coverage
            .as_ref()
            .is_some_and(|coverage| coverage.pending.matches(pr, &self.policy));
        if checker_unavailable && !pending_existing && !record_recovery {
            return Prepared::Skip;
        }
        if checker_unavailable && pending_existing {
            let reason = "no checker is left to start a new review attempt".to_owned();
            if let Some(old) = previous {
                self.save_held(old, &reason);
            }
            return Prepared::Held(reason);
        }
        if (record.attempt.is_some() || record.coverage.is_some() || record.publication.is_some())
            && let Err(reason) = store::archive_record(folder, record)
        {
            if let Some(old) = previous {
                self.save_held(old, &reason);
            }
            return Prepared::Held(reason);
        }
        if let Some(coverage) = &record.coverage
            && let Err(reason) = store::archive_coverage(folder, &coverage.pending)
        {
            if let Some(old) = previous {
                self.save_held(old, &reason);
            }
            return Prepared::Held(reason);
        }
        let mut admitted = carry_orders;
        for id in github_orders {
            if !admitted.contains(&id) {
                admitted.push(id);
            }
        }
        admitted.sort();
        admitted.dedup();
        let attempt = uuid::Uuid::now_v7().to_string();
        let owner = ReviewOwner::new(pr, &self.policy, attempt, admitted, Timestamp::now());
        let mut next = record.clone();
        next.attempt = Some(owner.clone());
        next.coverage = None;
        next.publication = None;
        next.pending_final = None;
        next.clear_superseded(pr, &self.policy);
        let saved = if next.revision == 0 {
            store::create(folder, next).map(drop)
        } else {
            store::save(folder, &mut next)
        };
        if let Err(reason) = saved {
            if let Some(old) = previous {
                self.save_held(old, &reason);
            }
            return Prepared::Held(reason);
        }
        if checker_unavailable && !record_recovery {
            return Prepared::Held("no checker is left".to_owned());
        }
        Prepared::Spawn(owner)
    }

    async fn prepare_existing_attempt(
        &self,
        open: &Open,
        now: Timestamp,
        checker_unavailable: bool,
        mut record: Record,
        current: ReviewOwner,
    ) -> Prepared {
        let folder = &self.live.folder;
        let pr = &open.pr;
        if let Some(publication) = &record.publication
            && !publication.matches_attempt(&current)
        {
            let reason = "the publication record belongs to another review attempt".to_owned();
            self.save_held(&current, &reason);
            return Prepared::Held(reason);
        }
        let superseded = record.is_superseded(pr, &self.policy);
        let pending_opt = record
            .coverage
            .as_ref()
            .map(|coverage| coverage.pending.clone());
        let states = match launch::states(folder) {
            Ok(states) => states,
            Err(reason) => {
                self.save_held(&current, &reason);
                return Prepared::Held(reason);
            }
        };
        let mut owner_states = Vec::new();
        let mut other_states = Vec::new();
        for state in states {
            if state.launch.repository != pr.repository
                || state.launch.number != pr.number
                || !state.recoverable()
            {
                continue;
            }
            if state.launch.attempt == current.attempt
                || (state.launch.attempt.is_empty() && state.launch.scope == current.scope)
            {
                owner_states.push(state);
            } else {
                other_states.push(state);
            }
        }
        if let Some(pending_saved) = pending_opt.as_ref() {
            let mut files: Option<Vec<room::ChangedFile>> = None;
            let mut remaining = Vec::new();
            for state in owner_states {
                let checkpointed = state
                    .end
                    .as_ref()
                    .is_some_and(|end| end.status == launch::EndStatus::Ok)
                    && pending_saved.completes_launch(&state.launch, state.agent.as_deref());
                if checkpointed {
                    if files.is_none() {
                        match self.current_files(pr).await {
                            Ok(found) => files = Some(found),
                            Err(error) => {
                                let reason = match error {
                                    ReviewError::Hold(reason) | ReviewError::Retry(reason, _) => {
                                        reason
                                    }
                                };
                                self.save_held(&current, &reason);
                                return Prepared::Held(reason);
                            }
                        }
                    }
                    if files.as_ref().is_some_and(|files| {
                        pending_saved.validate(&self.configured, files).is_ok()
                    }) {
                        let agent = state.agent.clone().unwrap_or_default();
                        if let Err(reason) = launch::consume_agents(
                            folder,
                            &state.launch.scope,
                            &state.launch.attempt,
                            &[agent],
                            Timestamp::now(),
                        ) {
                            self.save_held(&current, &reason);
                            return Prepared::Held(reason);
                        }
                        continue;
                    }
                }
                remaining.push(state);
            }
            owner_states = remaining;
        }
        let record_recovery = publication_needs_recovery(&record);
        let waiting = open.open && (open.waits(now) || superseded || record_recovery);
        if !waiting {
            let terminal_record = match &record.publication {
                None => true,
                Some(publication) => {
                    publication.mark_set
                        && publication
                            .last
                            .as_ref()
                            .is_some_and(|last| !last.text.ends_with(AGAIN))
                }
            };
            let terminal = pending_opt.is_none()
                && record.coverage.is_none()
                && owner_states.is_empty()
                && other_states.is_empty()
                && current.admitted_orders.is_empty()
                && terminal_record;
            if terminal {
                if let Err(reason) = self.release_attempt_record(&mut record) {
                    self.save_held(&current, &reason);
                    return Prepared::Held(reason);
                }
                return Prepared::Skip;
            }
            if !other_states.is_empty() {
                let reason = "an earlier review launch is still unresolved".to_owned();
                self.save_held(&current, &reason);
                return Prepared::Held(reason);
            }
            if let Some(reason) = &current.held {
                return Prepared::Held(reason.clone());
            }
            return Prepared::Skip;
        }
        if checker_unavailable && pending_opt.is_none() && !record_recovery {
            return Prepared::Skip;
        }
        match self.reconcile_effects(pr, &mut record).await {
            Ok(None) => {}
            Ok(Some(reason)) => {
                let resumable = pending_opt
                    .as_ref()
                    .is_some_and(pending::Pending::has_missing);
                if !resumable {
                    self.save_held(&current, &reason);
                    return Prepared::Held(reason);
                }
            }
            Err(reason) => {
                self.save_held(&current, &reason);
                return Prepared::Held(reason);
            }
        }
        match self.finalize_terminal(pr, &mut record).await {
            Ok(true) => return Prepared::Skip,
            Ok(false) => {}
            Err(reason) => {
                self.save_held(&current, &reason);
                return Prepared::Held(reason);
            }
        }
        for state in &other_states {
            let desk = Desk::stored(
                &*self.paseo,
                &state.launch,
                Duration::from_secs(self.settings.timeout_minutes * 60),
            );
            if let Err(reason) = desk
                .retire_owned_launch(folder, state, "an earlier review attempt was superseded")
                .await
            {
                self.save_held(&current, &reason);
                return Prepared::Held(reason);
            }
        }
        for state in &owner_states {
            let desk = Desk::stored(
                &*self.paseo,
                &state.launch,
                Duration::from_secs(self.settings.timeout_minutes * 60),
            );
            if let Err(reason) = desk.check_owned_launch(folder, state).await {
                if let Some(mut saved) = pending_opt.clone()
                    && update_pending_held(&mut saved, &state.launch, &reason)
                {
                    let _ = store::update(folder, &pr.repository, pr.number, |record| {
                        if record
                            .attempt
                            .as_ref()
                            .is_some_and(|attempt| attempt.attempt == current.attempt)
                            && let Some(coverage) = &mut record.coverage
                        {
                            coverage.pending = saved.clone();
                        }
                        Ok(())
                    });
                }
                self.save_held(&current, &reason);
                return Prepared::Held(reason);
            }
        }
        if current.held.is_some() {
            match self.clear_held(&current) {
                Ok(cleared) => return Prepared::Spawn(cleared),
                Err(reason) => {
                    self.save_held(&current, &reason);
                    return Prepared::Held(reason);
                }
            }
        }
        Prepared::Spawn(current)
    }

    async fn run(self: Arc<Self>, open: Open, owner: ReviewOwner) -> Refusal {
        match self.review(&open, &owner).await {
            Ok(refusal) => refusal,
            Err(ReviewError::Retry(reason, again)) => {
                warn!(detail = %reason, "the review of {} failed", open.reference());
                let text = not_reviewed(&reason, again);
                match self
                    .mark_checked(
                        &open.pr,
                        &owner.attempt,
                        "error",
                        "error",
                        &text,
                        "before marking a failure",
                    )
                    .await
                {
                    Ok(MarkDispatch::Accepted | MarkDispatch::Finalized) => {}
                    Ok(MarkDispatch::Stale) => {}
                    Ok(MarkDispatch::Failed(reason)) => {
                        warn!(detail = %reason, "the failure could not be marked");
                    }
                    Err(error) => {
                        warn!(detail = ?error, "the failure mark is held");
                    }
                }
                Refusal::None
            }
            Err(ReviewError::Hold(reason)) => {
                warn!(detail = %reason, "the review of {} is held", open.reference());
                self.save_held(&owner, &reason);
                Refusal::None
            }
        }
    }

    /// Returns whether a company refused more work and which model. An error
    /// says whether trying again can help.
    async fn review(&self, open: &Open, owner: &ReviewOwner) -> Result<Refusal, ReviewError> {
        let initial_pr = &open.pr;
        let fresh = || self.forge.one(&initial_pr.repository, initial_pr.number);
        let now = fresh()
            .await
            .map_err(|error| ReviewError::Retry(error, true))?;
        let pr = &now.pr;
        let started = Timestamp::now();
        let scope = pending::scope(pr, &self.policy);
        let current = self.effective_policy().map_err(|error| {
            ReviewError::Hold(format!(
                "the effective review policy could not be read: {error}"
            ))
        })?;
        if current != self.policy {
            publication::mark_superseded(&self.live.folder, pr, &current).map_err(|error| {
                ReviewError::Hold(format!(
                    "the superseded policy could not be recorded: {error}"
                ))
            })?;
            return Ok(Refusal::None);
        }
        if !Self::same_owner_scope(owner, pr, &self.policy, &scope) {
            return Ok(Refusal::None);
        }
        let mut record = self.load_record(pr).map_err(|error| {
            ReviewError::Hold(format!("the publication record could not be read: {error}"))
        })?;
        if record
            .attempt
            .as_ref()
            .is_none_or(|attempt| attempt.attempt != owner.attempt)
        {
            return Err(ReviewError::Hold(
                "the publication record belongs to another review attempt".to_owned(),
            ));
        }
        if self
            .finalize_terminal(pr, &mut record)
            .await
            .map_err(ReviewError::Hold)?
        {
            return Ok(Refusal::None);
        }
        let github_orders = pending_order_ids(&now, &record.consumed_orders);
        let owner_now = record
            .attempt
            .clone()
            .ok_or_else(|| ReviewError::Hold("the review attempt disappeared".to_owned()))?;
        if github_orders
            .iter()
            .any(|id| !owner_now.admitted_orders.contains(id))
        {
            return Ok(Refusal::None);
        }
        let superseded = record.is_superseded(pr, &self.policy);
        let resumed = record
            .coverage
            .as_ref()
            .map(|coverage| coverage.pending.clone());
        let record_recovery = publication_needs_recovery(&record);
        let waiting = now.open
            && now.pr.head == initial_pr.head
            && (now.waits_with_orders(Timestamp::now(), !github_orders.is_empty())
                || superseded
                || record_recovery);
        if !waiting {
            return Ok(Refusal::None);
        }
        if resumed.is_none()
            && let Some(publication) = &record.publication
            && !publication.mark_set
            && is_no_checker_retry(&record, pr, &self.policy).map_err(ReviewError::Hold)?
        {
            self.settle_record(pr, &mut record)
                .await
                .map_err(ReviewError::Hold)?;
            store::archive_record(&self.live.folder, &record).map_err(ReviewError::Hold)?;
            let mut cleared = record.clone();
            cleared.publication = None;
            store::save(&self.live.folder, &mut cleared).map_err(|error| {
                ReviewError::Hold(format!(
                    "the no-checker retry record could not be cleared: {error}"
                ))
            })?;
            record = cleared;
        }
        if let Some(publication) = record.publication.clone()
            && let Some(last) = publication.last.clone()
            && !publication.mark_set
        {
            let marker_found = !last.post_expected
                || now.has_desk_marker(&last.marker)
                || now.marker_at(&last.marker).is_some();
            if !marker_found {
                match publication.post.state {
                    ReceiptState::None => {}
                    ReceiptState::Refused => {
                        store::archive_record(&self.live.folder, &record)
                            .map_err(ReviewError::Hold)?;
                        let mut cleared = record.clone();
                        cleared.publication = None;
                        store::save(&self.live.folder, &mut cleared).map_err(ReviewError::Hold)?;
                        record = cleared;
                    }
                    ReceiptState::Attempted | ReceiptState::Accepted => {
                        if !resumed.as_ref().is_some_and(pending::Pending::has_missing) {
                            return Err(ReviewError::Hold(format!(
                                "the review post for attempt {} is still pending",
                                owner_now.attempt
                            )));
                        }
                    }
                }
            } else {
                let Some(pending_saved) = resumed.as_ref() else {
                    return Err(ReviewError::Hold(
                        "the saved publication evidence has no retained coverage".to_owned(),
                    ));
                };
                let files = self.current_files(pr).await?;
                match validate_saved_record(
                    &record,
                    pending_saved,
                    pr,
                    &self.policy,
                    &self.configured,
                    &files,
                ) {
                    Ok(()) => {
                        if !pending_saved.has_missing() {
                            let (state, text) = restored_from_last(&last);
                            let dispatch = self
                                .mark_checked(
                                    pr,
                                    &owner_now.attempt,
                                    &last.marker,
                                    &state,
                                    &text,
                                    "before restoring the mark",
                                )
                                .await?;
                            match dispatch {
                                MarkDispatch::Accepted => {
                                    record = self.load_record(pr).map_err(ReviewError::Hold)?;
                                    let pending_now = record
                                        .coverage
                                        .as_ref()
                                        .map(|coverage| coverage.pending.clone())
                                        .ok_or_else(|| {
                                            ReviewError::Hold(
                                                "the saved publication evidence has no retained coverage"
                                                    .to_owned(),
                                            )
                                        })?;
                                    let terminal = publication.final_result
                                        || (!last.text.ends_with(AGAIN)
                                            && !pending_now.has_missing());
                                    if terminal {
                                        store::finish_result(
                                            &self.live.folder,
                                            &mut record,
                                            Timestamp::now(),
                                        )
                                        .map_err(|error| {
                                            ReviewError::Hold(format!(
                                                "the terminal review proof could not be recorded: {error}"
                                            ))
                                        })?;
                                        return Ok(Refusal::None);
                                    }
                                    store::update(
                                        &self.live.folder,
                                        &pr.repository,
                                        pr.number,
                                        |record| {
                                            if let Some(publication) = &mut record.publication {
                                                publication.mark_set = true;
                                            }
                                            Ok(())
                                        },
                                    )
                                    .map_err(ReviewError::Hold)?;
                                    return Ok(Refusal::None);
                                }
                                MarkDispatch::Finalized => return Ok(Refusal::None),
                                MarkDispatch::Stale => return Ok(Refusal::None),
                                MarkDispatch::Failed(error) => {
                                    return Err(ReviewError::Hold(format!(
                                        "the saved mark could not be restored: {error}"
                                    )));
                                }
                            }
                        }
                    }
                    Err(detail) => {
                        let shape_ok =
                            validate_marker_shape(&record, &last, pr, &self.policy).is_ok();
                        let current_ok = pending_saved.validate(&self.configured, &files).is_ok();
                        let reconcilable = shape_ok
                            && last.post_expected
                            && current_ok
                            && matches!(
                                publication.post.state,
                                ReceiptState::Attempted | ReceiptState::Accepted
                            );
                        if !reconcilable {
                            return Err(ReviewError::Hold(format!(
                                "the saved publication evidence is inconsistent: {detail}"
                            )));
                        }
                        store::update(&self.live.folder, &pr.repository, pr.number, |record| {
                            if let Some(publication) = &mut record.publication {
                                publication.post = PostReceipt {
                                    state: ReceiptState::Accepted,
                                    detail: String::new(),
                                };
                            }
                            Ok(())
                        })
                        .map_err(ReviewError::Hold)?;
                        record = self.load_record(pr).map_err(ReviewError::Hold)?;
                    }
                }
            }
        }
        let empty_admitted = record
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.admitted_orders.is_empty());
        let scope_fallback = resumed.is_none()
            && github_orders.is_empty()
            && empty_admitted
            && record
                .publication
                .as_ref()
                .is_none_or(|publication| publication.mark_set || publication.last.is_none());
        if scope_fallback
            && let Some(mark) = now.posted_for_scope(&scope)
            && !matches!(mark, Mark::Passed)
        {
            let (state, text) = restored(mark);
            match self
                .mark_checked(
                    pr,
                    &owner_now.attempt,
                    "scope-mark",
                    state,
                    &text,
                    "before restoring the lost mark",
                )
                .await?
            {
                MarkDispatch::Accepted => {
                    let mut released = self.load_record(pr).map_err(ReviewError::Hold)?;
                    store::archive_record(&self.live.folder, &released)
                        .map_err(ReviewError::Hold)?;
                    released.attempt = None;
                    released.coverage = None;
                    released.publication = None;
                    released.clear_superseded(pr, &self.policy);
                    store::save(&self.live.folder, &mut released).map_err(ReviewError::Hold)?;
                    return Ok(Refusal::None);
                }
                MarkDispatch::Finalized | MarkDispatch::Stale => return Ok(Refusal::None),
                MarkDispatch::Failed(error) => {
                    return Err(ReviewError::Hold(format!(
                        "the lost mark could not be restored: {error}"
                    )));
                }
            }
        }
        let log = match fs::read_to_string(self.live.folder.join(LOG)) {
            Ok(log) => log,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(ReviewError::Retry(error.to_string(), true)),
        };
        let sessions = launch::used_sessions(&self.live.folder, &log, started)
            .map_err(|error| ReviewError::Retry(error, true))?;
        let (_, tries) = spent(&log, &pr.head, started);
        let checker_open = launch::has_recoverable(
            &self.live.folder,
            &scope,
            &owner_now.attempt,
            &Role::checker(),
        )
        .map_err(|error| ReviewError::Retry(error, true))?
        .is_some();
        let needs_checker = resumed.is_none() && !checker_open;
        if needs_checker && tries >= MOST_TRIES {
            return Err(ReviewError::Retry(
                "it failed too often today".to_owned(),
                false,
            ));
        }
        let states =
            launch::states(&self.live.folder).map_err(|error| ReviewError::Retry(error, true))?;
        let recoverable_launch = states.iter().any(|state| {
            state.launch.scope == scope
                && (state.launch.attempt == owner_now.attempt || state.launch.attempt.is_empty())
                && state.recoverable()
        });
        let pending_complete = resumed.as_ref().is_some_and(|item| !item.has_missing());
        if sessions >= self.live.sessions_per_day && !(recoverable_launch || pending_complete) {
            return Err(ReviewError::Retry(
                "the daily limit is reached".to_owned(),
                true,
            ));
        }
        let again = if needs_checker {
            tries + 1 < MOST_TRIES
        } else {
            true
        };
        self.work(&now, started, again, resumed, scope, &owner_now)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn work(
        &self,
        open: &Open,
        started: Timestamp,
        again_arg: bool,
        resumed: Option<pending::Pending>,
        scope: String,
        owner: &ReviewOwner,
    ) -> Result<Refusal, ReviewError> {
        let (pr, reference) = (&open.pr, open.reference());
        let folder = self.live.folder.clone();
        let stop_path = folder.join("STOP");
        let stop = || stop_path.exists();
        if stop() {
            return Err(ReviewError::Retry(
                "the STOP file is there".to_owned(),
                true,
            ));
        }
        let meter = Meter {
            folder: folder.clone(),
            limit: self.live.sessions_per_day,
            max_specialists: self.settings.max_specialists,
            scope: scope.clone(),
            attempt: owner.attempt.clone(),
            repository: pr.repository.clone(),
            number: pr.number,
            base: pr.base.clone(),
            head: pr.head.clone(),
        };
        let resumed_had = resumed.is_some();
        let resumed_ok = resumed.as_ref().map_or(0, pending::Pending::completed);
        let checker_open =
            launch::has_recoverable(&folder, &scope, &owner.attempt, &Role::checker())
                .map_err(|error| ReviewError::Retry(error, true))?
                .is_some();
        let checker_runs = resumed.is_none() && !checker_open;
        let retry_error = resumed_had || again_arg;
        self.note(&json!({"event": "start", "at": started, "repository": pr.repository, "number": pr.number, "base": pr.base, "head": pr.head, "checker": checker_runs, "metered": true}))
            .map_err(|error| ReviewError::Retry(error, true))?;
        let current_record = self
            .load_record(pr)
            .map_err(|error| ReviewError::Retry(error, true))?;
        if current_record
            .attempt
            .as_ref()
            .is_none_or(|attempt| attempt.attempt != owner.attempt)
        {
            return Err(ReviewError::Hold(
                "the review record belongs to another attempt".to_owned(),
            ));
        }
        let _ = store::update(&folder, &pr.repository, pr.number, |record| {
            if record
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.attempt == owner.attempt)
            {
                record.clear_superseded(pr, &self.policy);
            }
            Ok(())
        });
        let may_mark_reviewing = open
            .mark
            .as_ref()
            .is_none_or(|mark| mark.state == "PENDING");
        if may_mark_reviewing {
            match self
                .mark_checked(
                    pr,
                    &owner.attempt,
                    "being-reviewed",
                    "pending",
                    "Being reviewed",
                    "before the being-reviewed mark",
                )
                .await
            {
                Ok(MarkDispatch::Accepted) => {}
                Ok(MarkDispatch::Finalized | MarkDispatch::Stale) => return Ok(Refusal::None),
                Ok(MarkDispatch::Failed(detail)) => {
                    warn!(detail = %detail, "the being-reviewed mark could not be written");
                }
                Err(error) => {
                    warn!(detail = ?error, "the being-reviewed mark could not be checked");
                }
            }
        }

        let (asked, earlier) = (pr.clone(), open.earlier());
        let room_folder = folder.clone();
        let turn = self.rooms.lock().await;
        if stop() {
            drop(turn);
            return Err(ReviewError::Retry(
                "the STOP file is there".to_owned(),
                true,
            ));
        }
        let (room, files) = tokio::task::spawn_blocking(move || {
            room::open(&room_folder, &asked, earlier.as_deref())
        })
        .await
        .map_err(|e| ReviewError::Retry(e.to_string(), retry_error))?
        .map_err(|e| ReviewError::Retry(e, retry_error))?;
        let title = room::title(&pr.title, &reference);
        let timeout = Duration::from_secs(self.settings.timeout_minutes * 60);
        if stop() {
            drop(turn);
            return Err(ReviewError::Retry(
                "the STOP file is there".to_owned(),
                true,
            ));
        }
        let desk = Desk::open(&*self.paseo, &self.live.project, &room, &title, timeout)
            .await
            .map_err(|error| ReviewError::Retry(error, retry_error))?
            .with_creation_lifecycle(self.creation_lifecycle);
        fs::write(workspace_of(&room), desk.workspace())
            .map_err(|e| ReviewError::Retry(e.to_string(), retry_error))?;
        drop(turn);
        if stop() {
            return Err(ReviewError::Retry(
                "the STOP file is there".to_owned(),
                true,
            ));
        }
        desk.retire_superseded(&folder, &pr.repository, pr.number, &scope, Some(&stop))
            .await
            .map_err(|reason| ReviewError::Retry(reason, retry_error))?;
        let labels = BTreeMap::from([
            ("pr".to_owned(), reference),
            ("head".to_owned(), pr.head.clone()),
        ]);
        let checkpoint_folder = self.live.folder.clone();
        let checkpoint_scope = scope.clone();
        let checkpoint_attempt = owner.attempt.clone();
        let checkpoint_repository = pr.repository.clone();
        let checkpoint_number = pr.number;
        let mut checkpoint = move |state: &pending::Pending| {
            store::save_coverage(
                &checkpoint_folder,
                &checkpoint_repository,
                checkpoint_number,
                &checkpoint_attempt,
                state,
            )?;
            let mut agents = vec![state.checker_seat.agent.clone()];
            agents.extend(state.seats.iter().flatten().map(|seat| seat.agent.clone()));
            launch::consume_agents(
                &checkpoint_folder,
                &checkpoint_scope,
                &checkpoint_attempt,
                &agents,
                Timestamp::now(),
            )
        };
        let review = check_resumed(
            &desk,
            &self.settings,
            &self.configured,
            &files,
            &labels,
            pr,
            &self.policy,
            &owner.attempt,
            resumed,
            &mut checkpoint,
            Some(&stop),
            Some(&meter),
        )
        .await
        .map_err(|reason| ReviewError::Retry(reason, retry_error))?;
        let new_ok = review
            .consultations
            .iter()
            .filter(|consultation| consultation.report.is_ok())
            .count()
            .checked_sub(resumed_ok)
            .ok_or_else(|| {
                ReviewError::Retry(
                    "the resumed review lost a completed specialist consultation".to_owned(),
                    retry_error,
                )
            })?;
        let specialist_sessions = new_ok + review.failures.len();

        let results = self.live.folder.join("results");
        fs::create_dir_all(&results).map_err(|e| ReviewError::Retry(e.to_string(), retry_error))?;
        let name = room
            .file_name()
            .ok_or_else(|| ReviewError::Retry("the room has no name".to_owned(), retry_error))?;
        replace(
            &results.join(format!("{}.json", name.to_string_lossy())),
            &json!({"repository": pr.repository, "number": pr.number, "base": pr.base, "head": pr.head, "workspace": desk.workspace(), "review": review}),
        )
        .map_err(|error| ReviewError::Retry(error, retry_error))?;

        let outcome = &review.outcome;
        let missing = review
            .consultations
            .iter()
            .any(|consultation| consultation.report.is_err());
        let checker_some = review.checker.is_some();
        let coverage_gap = !checker_some || missing;
        let models: Vec<&Model> = self
            .settings
            .checkers
            .iter()
            .chain(&self.settings.specialists)
            .collect();
        let refusal = refused(&models, &review.failures);
        let refusal = if coverage_gap || !matches!(refusal, Refusal::Unknown) {
            refusal
        } else {
            Refusal::None
        };
        let resumable_missing = checker_some && missing;
        let retry = if resumable_missing {
            true
        } else if coverage_gap {
            again_arg
        } else {
            false
        };
        let after = self
            .forge
            .one(&pr.repository, pr.number)
            .await
            .map_err(|error| {
                ReviewError::Hold(format!("the review inputs could not be checked: {error}"))
            })?;
        if !same_inputs(pr, &after.pr) {
            warn!(
                repository = %pr.repository,
                number = pr.number,
                head = %pr.head,
                "the reviewed pull request changed before publication"
            );
            return Ok(refusal);
        }
        if !self.policy_current(pr).map_err(|error| {
            ReviewError::Hold(format!("the review policy could not be checked: {error}"))
        })? {
            warn!(
                repository = %pr.repository,
                number = pr.number,
                head = %pr.head,
                "the effective review policy changed before publication"
            );
            return Ok(refusal);
        }
        let mut record = self.load_record(pr).map_err(ReviewError::Hold)?;
        if let Some(reason) = self
            .reconcile_effects(pr, &mut record)
            .await
            .map_err(ReviewError::Hold)?
        {
            return Err(ReviewError::Hold(reason));
        }
        let complete = !missing && checker_some && !retry;
        let person = matches!(outcome.mark, Mark::NeedsPerson(_));
        let missed = not_checked(&self.settings, &review, &files);
        let result_key = publication::result_key(outcome, &missed);
        let attempt = record
            .attempt
            .clone()
            .ok_or_else(|| ReviewError::Hold("the review attempt disappeared".to_owned()))?;
        let marker = forge::scoped_marker(&scope, &attempt.attempt, &result_key, outcome);
        let post_text = forge::post_with_marker(outcome, &pr.head, &missed, &marker);
        let allowed = (!retry || matches!(outcome.mark, Mark::ChangesNeeded))
            && (person || after.open || !outcome.blocking.is_empty());
        let post_expected = allowed && post_text.is_some();
        let already = post_expected && after.has_desk_marker(&marker);
        let (state, text) = verdict(outcome, retry);
        let text: String = text.chars().take(140).collect();
        if let Some(publication) = &mut record.publication {
            if !publication.matches_attempt(&attempt) {
                return Err(ReviewError::Hold(
                    "the publication state belongs to another attempt".to_owned(),
                ));
            }
            publication.proof = record
                .coverage
                .as_ref()
                .map_or_else(String::new, |coverage| coverage.proof.clone());
            publication.last = Some(Last {
                marker: marker.clone(),
                state: state.to_owned(),
                text: text.clone(),
                post_expected,
            });
            publication.mark_set = false;
            publication.final_result = complete && record.coverage.is_some();
            publication.post = PostReceipt::default();
        } else {
            let mut publication = Publication::new(&attempt);
            publication.proof = record
                .coverage
                .as_ref()
                .map_or_else(String::new, |coverage| coverage.proof.clone());
            publication.last = Some(Last {
                marker: marker.clone(),
                state: state.to_owned(),
                text: text.clone(),
                post_expected,
            });
            publication.final_result = complete && record.coverage.is_some();
            record.publication = Some(publication);
        }
        store::save(&folder, &mut record).map_err(|error| ReviewError::Retry(error, true))?;
        if post_expected
            && !already
            && let Some(post_text) = post_text.as_deref()
        {
            if let Some(publication) = &mut record.publication {
                publication.post = PostReceipt {
                    state: ReceiptState::Attempted,
                    detail: String::new(),
                };
            }
            store::save(&folder, &mut record).map_err(|error| ReviewError::Retry(error, true))?;
            match self.forge.post_once(pr, post_text).await {
                Ok(forge::PostOutcome::Accepted) => {
                    if let Some(publication) = &mut record.publication {
                        publication.post = PostReceipt {
                            state: ReceiptState::Accepted,
                            detail: String::new(),
                        };
                    }
                }
                Ok(forge::PostOutcome::Refused(reason)) => {
                    if let Some(publication) = &mut record.publication {
                        publication.post = PostReceipt {
                            state: ReceiptState::Refused,
                            detail: reason.clone(),
                        };
                    }
                    let _ = store::save(&folder, &mut record);
                    store::archive_record(&folder, &record)
                        .map_err(|error| ReviewError::Retry(error, true))?;
                    record.publication = None;
                    let _ = store::save(&folder, &mut record);
                    return Err(ReviewError::Retry(
                        format!("the review could not be posted: {reason}"),
                        true,
                    ));
                }
                Ok(forge::PostOutcome::Uncertain(reason)) => {
                    if let Some(publication) = &mut record.publication {
                        publication.post = PostReceipt {
                            state: ReceiptState::Attempted,
                            detail: reason.clone(),
                        };
                    }
                    let _ = store::save(&folder, &mut record);
                    return Err(ReviewError::Hold(format!(
                        "the review post is pending reconciliation: {reason}"
                    )));
                }
                Err(reason) => {
                    if let Some(publication) = &mut record.publication {
                        publication.post = PostReceipt {
                            state: ReceiptState::Attempted,
                            detail: reason.clone(),
                        };
                    }
                    let _ = store::save(&folder, &mut record);
                    return Err(ReviewError::Hold(reason));
                }
            }
            store::save(&folder, &mut record).map_err(|error| ReviewError::Retry(error, true))?;
        } else if post_expected && already {
            if let Some(publication) = &mut record.publication {
                publication.post = PostReceipt {
                    state: ReceiptState::Accepted,
                    detail: String::new(),
                };
            }
            store::save(&folder, &mut record).map_err(|error| ReviewError::Retry(error, true))?;
        }
        let dispatch = self
            .mark_checked(
                pr,
                &owner.attempt,
                &marker,
                state,
                &text,
                "before the result mark",
            )
            .await?;
        match dispatch {
            MarkDispatch::Accepted => {
                record = self.load_record(pr).map_err(ReviewError::Hold)?;
                if complete {
                    if let Some(coverage) = &record.coverage {
                        coverage
                            .pending
                            .validate(&self.configured, &files)
                            .map_err(ReviewError::Hold)?;
                    }
                    store::finish_result(&folder, &mut record, Timestamp::now()).map_err(
                        |error| {
                            ReviewError::Hold(format!(
                                "the terminal review proof could not be recorded: {error}"
                            ))
                        },
                    )?;
                } else {
                    store::update(&folder, &pr.repository, pr.number, |record| {
                        let Some(attempt) = record.attempt.clone() else {
                            return Err("the review attempt disappeared".to_owned());
                        };
                        if attempt.attempt != owner.attempt {
                            return Err("the review attempt changed before publication".to_owned());
                        }
                        let Some(publication) = &mut record.publication else {
                            return Err("the review publication disappeared".to_owned());
                        };
                        publication.mark_set = true;
                        // Admitted orders stay durable through incomplete
                        // coverage and retryable failures; the terminal proof
                        // consumes them together with finalization.
                        record.clear_superseded(pr, &self.policy);
                        Ok(())
                    })
                    .map_err(|error| ReviewError::Retry(error, true))?;
                    let mut consumed = Vec::new();
                    if let Some((checker, _)) = &review.checker {
                        consumed.push(checker.agent.clone());
                    }
                    consumed.extend(
                        review
                            .specialist_seats
                            .iter()
                            .map(|seat| seat.agent.clone()),
                    );
                    launch::consume_agents(
                        &folder,
                        &scope,
                        &owner.attempt,
                        &consumed,
                        Timestamp::now(),
                    )
                    .map_err(|error| ReviewError::Retry(error, true))?;
                }
            }
            MarkDispatch::Finalized | MarkDispatch::Stale => return Ok(refusal),
            MarkDispatch::Failed(error) => {
                return Err(ReviewError::Hold(format!(
                    "the result mark could not be written: {error}"
                )));
            }
        }
        self.note(&json!({"event": "end", "at": Timestamp::now(), "started": started, "committed": open.committed,
            "repository": pr.repository, "number": pr.number, "base": pr.base, "head": pr.head, "mark": text, "open": after.open,
            "blocking": outcome.blocking.len(), "questions": outcome.open_questions.len(),
            "suggestions": outcome.suggestions.len(), "specialists": specialist_sessions, "failures": review.failures, "metered": true}))
            .map_err(|error| ReviewError::Retry(error, true))?;
        Ok(refusal)
    }

    /// Close the rooms nobody needs any more and delete their copies.
    async fn close_rooms(&self, all: &[Open], active: &[&Open]) -> Result<(), String> {
        let root = self.live.folder.clone();
        let folder = root.join("rooms");
        let Ok(entries) = fs::read_dir(&folder) else {
            return Ok(());
        };
        let rooms = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        let mut candidates = old_rooms(rooms, all, active);
        if candidates.is_empty() {
            return Ok(());
        }
        // A held or recoverable launch still needs its room and workspace.
        let states = match launch::states(&root) {
            Ok(states) => states,
            Err(error) => {
                warn!(detail = %error, "rooms were kept because the launch journal could not be read");
                return Ok(());
            }
        };
        candidates.retain(|name| {
            let expected = folder.join(name);
            let expected = fs::canonicalize(&expected).unwrap_or(expected);
            !states.iter().any(|state| {
                if !state.recoverable() || state.launch.room.is_empty() {
                    return false;
                }
                let room = Path::new(&state.launch.room);
                fs::canonicalize(room).is_ok_and(|room| room == expected) || room == expected
            })
        });
        for name in candidates {
            let room = folder.join(name);
            // Without this note the room was never shown in Paseo.
            if let Ok(workspace) = fs::read_to_string(workspace_of(&room)) {
                let closed = self
                    .paseo
                    .run(&PaseoCommand::workspace_archive(&workspace))
                    .await
                    .map_err(|e| e.to_string())?;
                if closed.status != 0 {
                    return Err(format!("the old room {workspace} could not be closed"));
                }
                fs::remove_file(workspace_of(&room)).map_err(|e| e.to_string())?;
            }
            fs::remove_dir_all(room).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// The note beside a room that names its Paseo workspace.
fn workspace_of(room: &Path) -> PathBuf {
    let mut name = room.as_os_str().to_owned();
    name.push(".workspace");
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::Marked;
    use crate::report::Consultation;
    use crate::room::{ChangedFile, PullRequest};
    use crate::settings::Specialist;

    fn now() -> Timestamp {
        "2026-01-20T12:00:00Z".parse().unwrap()
    }

    fn open(number: u64, state: Option<&str>) -> Open {
        Open {
            pr: PullRequest {
                repository: "owner/name".to_owned(),
                number,
                title: "KEY-1 Title".to_owned(),
                body: String::new(),
                base: "b".to_owned(),
                head: "h".to_owned(),
            },
            open: true,
            ready: true,
            committed: now() - 1.hour(),
            mark: state.map(|state| Marked {
                state: state.to_owned(),
                text: "Not reviewed: why".to_owned(),
                at: now(),
            }),
            posts: vec![],
            older_comments: None,
            older_reviews: None,
            order_read_error: None,
        }
    }

    #[test]
    fn only_the_newest_room_of_an_open_pull_request_stays() {
        let rooms = ["1-01", "1-02", "1-03", "11-01", "2-01"].map(|r| format!("owner__name-{r}"));
        let old = |all: &[Open], active: &[&Open]| old_rooms(rooms.to_vec(), all, active);
        let some = [1, 2, 11].map(|number| open(number, None));
        assert_eq!(
            old(&some[..1], &[&some[2]]),
            [&rooms[0], &rooms[1], &rooms[4]].map(String::clone)
        );
        // Nothing of a review that is going on is touched, also after a merge.
        assert_eq!(old(&some[2..], &[&some[0], &some[1]]), [""; 0]);
    }

    #[test]
    fn the_log_limits_a_day_and_a_commit() {
        let line = |event: &str, at: &str, head: &str| {
            format!(
                "{{\"event\":\"{event}\",\"at\":\"{at}\",\"head\":\"{head}\",\"specialists\":2}}\n"
            )
        };
        let log = [
            line("start", "2026-01-19T11:00:00Z", "h"),
            line("start", "2026-01-19T13:00:00Z", "h"),
            line("end", "2026-01-19T13:10:00Z", "h"),
            line("start", "2026-01-20T11:00:00Z", "other"),
            "broken".to_owned(),
        ]
        .concat();
        assert_eq!(spent(&log, "h", now()), (4, 1));
        assert_eq!(spent("", "h", now()), (0, 0));
        // Only what failed counts as a try.
        let whole =
            "{\"event\":\"end\",\"at\":\"2026-01-20T11:30:00Z\",\"head\":\"h\",\"failures\":[]}";
        assert_eq!(spent(&(log.clone() + "\n" + whole), "h", now()).1, 0);
        // A yellow review is complete, also when an old line held failures.
        let yellow = "{\"event\":\"end\",\"at\":\"2026-01-20T11:40:00Z\",\"head\":\"h\",\"mark\":\"A person must look: a.bin\",\"failures\":[\"x\"]}";
        assert_eq!(spent(&(log + "\n" + yellow), "h", now()).1, 0);
    }

    #[test]
    fn a_mark_fits_and_keeps_its_end() {
        let text = not_reviewed(&"long ".repeat(60), true);
        assert!(text.chars().count() <= 140 && text.ends_with(AGAIN));
        assert_eq!(not_reviewed("why", false), "Not reviewed: why.");
    }

    #[test]
    fn only_a_complete_review_without_problems_is_green() {
        let outcome = |mark| Outcome {
            mark,
            blocking: vec![],
            suggestions: vec![],
            open_questions: vec![],
            left_out: vec![],
        };
        let mark = |mark| verdict(&outcome(mark), true);
        assert_eq!(mark(Mark::Passed), ("success", "Passed".to_owned()));
        assert_eq!(mark(Mark::ChangesNeeded).0, "failure");
        let (state, text) = mark(Mark::NeedsPerson("nobody can read: a.bin".to_owned()));
        assert_eq!(state, "pending");
        assert!(text.starts_with(PERSON) && text.contains("a.bin"));
        let (state, text) = mark(Mark::NotReviewed("why".to_owned()));
        assert_eq!((state, text.ends_with(AGAIN)), ("error", true));
    }

    #[test]
    fn kontor_shows_every_state_with_its_reason() {
        let mut yellow = open(6, Some("PENDING"));
        yellow.mark = Some(Marked {
            state: "PENDING".to_owned(),
            text: format!("{PERSON}: nobody can read: a.bin"),
            at: now(),
        });
        let all = [
            open(1, None),
            open(2, Some("SUCCESS")),
            open(3, Some("FAILURE")),
            open(4, Some("ERROR")),
            open(5, Some("PENDING")),
            yellow,
        ];
        let shown = overview(&all, &[&all[4]], now(), &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(shown["queue"][0]["pr"], "name#1");
        assert_eq!(shown["active"]["name#2"]["stage"], "done");
        assert_eq!(shown["active"]["name#3"]["stage"], "waiting for author");
        assert_eq!(shown["failed"]["name#4"]["error"], "Not reviewed: why");
        assert_eq!(shown["active"]["name#5"]["stage"], "reviewing");
        assert_eq!(shown["active"]["name#5"]["key"], "KEY-1");
        assert_eq!(shown["active"]["name#6"]["stage"], "waiting for author");
        assert!(shown["failed"].get("name#6").is_none());

        let stale = BTreeSet::from(["name#2".to_owned()]);
        let shown = overview(&all, &[&all[4]], now(), &BTreeMap::new(), &stale);
        assert_eq!(shown["active"]["name#2"]["stage"], "re-review");
        assert_eq!(shown["active"]["name#2"]["stale"], true);
    }

    fn model(company: &str, name: &str) -> Model {
        Model {
            company: company.to_owned(),
            provider: "provider".to_owned(),
            model: name.to_owned(),
            effort: None,
        }
    }

    #[test]
    fn a_refusal_names_only_the_model_to_rest() {
        let first = model("a", "one");
        let second = model("b", "two");
        let models = [&first, &second];
        let line = |name: &str| format!("REV A on {name}: {}", session::LIMIT);
        assert_eq!(
            refused(&models, &[line("one")]),
            Refusal::Models(vec![first.clone()])
        );
        assert_eq!(
            refused(&models, &[line("one"), line("two")]),
            Refusal::Models(vec![first.clone(), second.clone()])
        );
        assert_eq!(
            refused(&models, &["REV A on one: wrong form".to_owned()]),
            Refusal::None
        );
        // If the result does not say which route it was, leave the old pause.
        let other = model("c", "one");
        let ambiguous = [&first, &other];
        assert_eq!(refused(&ambiguous, &[line("one")]), Refusal::Unknown);
        assert_eq!(
            refused(&models, &[format!("REV A: {}", session::LIMIT)]),
            Refusal::Unknown
        );
    }

    #[test]
    fn a_lost_yellow_mark_comes_back_pending_never_green() {
        let (state, text) = restored(Mark::NeedsPerson("see the review".to_owned()));
        assert_eq!(state, "pending");
        assert!(text.starts_with(PERSON));
        assert_eq!(restored(Mark::Passed).0, "success");
        assert_eq!(restored(Mark::ChangesNeeded).0, "failure");
        assert_eq!(restored(Mark::NotReviewed("why".to_owned())).0, "error");
    }

    #[test]
    fn what_was_not_checked_is_named_under_changes_needed() {
        let settings = Settings::parse(
            r"
checkers: [{company: a, provider: p, model: m}]
specialists: []
max_specialists: 2
timeout_minutes: 1
rules_skip: 'a^'
no_text: '\.png$'
rules: []
",
        )
        .unwrap();
        let review = Review {
            risks: vec![],
            checker: None,
            consultations: vec![Consultation {
                specialist: Specialist::Database,
                questions: vec![],
                report: Err("no answer".to_owned()),
            }],
            specialist_seats: vec![],
            failures: vec![],
            no_text: vec!["pic.png".to_owned()],
            outcome: Outcome {
                mark: Mark::ChangesNeeded,
                blocking: vec![],
                suggestions: vec![],
                open_questions: vec![],
                left_out: vec![],
            },
        };
        let files = [
            ChangedFile {
                path: "a.bin".to_owned(),
                lines: vec![],
                readable: false,
            },
            ChangedFile {
                path: "pic.png".to_owned(),
                lines: vec![],
                readable: false,
            },
        ];
        let missed = not_checked(&settings, &review, &files);
        assert_eq!(
            missed,
            [
                "specialist missing: REV DB".to_owned(),
                "nobody can read: a.bin".to_owned()
            ]
        );
        let text = forge::post(&review.outcome, "h", &missed).unwrap();
        assert!(text.contains("REV DB") && text.contains("a.bin") && !text.contains("pic.png"));
    }

    #[test]
    fn no_checker_left_says_why() {
        let now = now();
        let first = model("a", "one");
        let second = model("b", "two");
        let partner = model("b", "same-company");
        let mut safety = probe::Safety::default();
        safety.new_version("1");
        safety.rest_hour(&first, now, "limits did not hold");
        let passed = vec![second.clone()];
        let specialists = vec![partner];
        let reason = no_checker_reason(&safety, &[first, second], &passed, &specialists, now);
        assert!(reason.contains("limits did not hold"), "{reason}");
        assert!(
            reason.contains("no working specialist from another company"),
            "{reason}"
        );
    }

    #[tokio::test]
    #[cfg(target_os = "macos")]
    async fn a_loaded_job_of_another_desk_stops_this_one() {
        // Every login session has this job.
        let uid = fs::metadata(std::env::var("HOME").unwrap()).unwrap().uid();
        let gone = refuse_second_desk(uid, "com.example.no-such-job").await;
        let loaded = refuse_second_desk(uid, "com.apple.Finder").await;
        assert_eq!(gone, Ok(()));
        assert!(loaded.is_err());
        // No answer is a refusal too: this user does not exist.
        let unknown = refuse_second_desk(987_654, "com.example.no-such-job").await;
        assert!(unknown.is_err());
    }

    #[test]
    fn one_live_worker_lock_per_folder_is_released_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let first = DeskWorker::acquire(dir.path()).unwrap();
        let blocked = DeskWorker::acquire(dir.path()).unwrap_err();
        assert!(blocked.contains("another review desk"), "{blocked}");
        assert!(
            blocked.contains(&dir.path().display().to_string()),
            "{blocked}"
        );
        drop(first);
        let second = DeskWorker::acquire(dir.path()).unwrap();
        drop(second);
        let third = DeskWorker::acquire(dir.path()).unwrap();
        drop(third);
    }
}

#[cfg(test)]
mod rounds {
    use crate::ownership;
    use std::collections::BTreeSet;
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::sync::{Arc, Mutex as Lock};

    use jiff::ToSpan;
    use kontor_runtime::adapter::{RuntimeError, RuntimeResult};
    use kontor_runtime_paseo::client::{PaseoFrame, PaseoOutput, PaseoRpc};
    use kontor_runtime_paseo::wire::PaseoServerInfo;

    use super::*;

    #[derive(Debug, Clone)]
    enum Says {
        Report(String),
        Refuse,
        Lost,
    }

    #[derive(Debug, Clone)]
    struct Agent {
        id: String,
        model: String,
        seat: String,
        cwd: String,
        workspace: String,
        options: Value,
        labels: Value,
        client_message_id: String,
        prompt: String,
        answer: String,
        lost: bool,
        stopped: bool,
        archived: bool,
        running: usize,
        turn: u64,
        answered: bool,
    }

    #[derive(Debug, Default)]
    struct World {
        creation_journal_unavailable: bool,
        creation_unknown_seats: Vec<String>,
        projected_epoch: BTreeMap<String, String>,
        projected_answer: BTreeMap<String, String>,
        says: BTreeMap<(String, String), Says>,
        probe_fail: Vec<String>,
        slow: BTreeMap<String, usize>,
        create_times_out: bool,
        lose_create_ack: Vec<String>,
        /// Seats whose timeline read fails transiently.
        fail_timeline: Vec<String>,
        /// Seats whose stop command exits zero without settling the session.
        stop_ignored: Vec<String>,
        /// Seats whose created session carries no applied limits.
        reject_options: Vec<String>,
        create_gate: Option<Arc<tokio::sync::Notify>>,
        create_gate_agents_only: bool,
        create_release: bool,
        create_active: usize,
        create_max: usize,
        specialists_active: usize,
        specialists_max: usize,
        specialists_done: usize,
        stop_after: Option<(PathBuf, usize)>,
        /// (id, project, folder)
        rooms: Vec<(String, String, String)>,
        agents: Vec<Agent>,
        ran: Vec<String>,
    }

    #[derive(Debug, Default, Clone)]
    struct Paseo(Arc<Lock<World>>);

    fn lost() -> RuntimeError {
        RuntimeError::Transport {
            rule: "runtime did not answer within the request deadline",
        }
    }

    fn ws(id: &str, project: &str, folder: &str) -> Value {
        json!({"id": id, "projectId": project, "workspaceDirectory": folder,
            "workspaceKind": "directory", "name": "room"})
    }

    fn agent_json(agent: &Agent, status: &str) -> Value {
        let status = if agent.stopped { "closed" } else { status };
        json!({"id": agent.id, "provider": "claude", "model": agent.model, "cwd": agent.cwd,
            "workspaceId": agent.workspace,
            "status": status, "runtimeInfo": {"model": agent.model}, "options": agent.options,
            "title": agent.seat, "labels": agent.labels,
            "archivedAt": if agent.archived { json!("2026-01-20T12:00:00Z") } else { Value::Null }})
    }

    #[async_trait::async_trait]
    impl PaseoTransport for Paseo {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            Ok(serde_json::from_value(json!({
                "serverId": "srv", "version": "1",
                "features": {"creationLifecycle": true}
            }))
            .unwrap())
        }

        async fn run(&self, command: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            if let Some(agent_id) = command.route().strip_prefix("agent stop ") {
                let ignored = {
                    let world = self.0.lock().unwrap();
                    world
                        .agents
                        .iter()
                        .find(|agent| agent.id == agent_id)
                        .is_some_and(|agent| world.stop_ignored.contains(&agent.seat))
                };
                if !ignored {
                    let mut world = self.0.lock().unwrap();
                    if let Some(agent) = world.agents.iter_mut().find(|agent| agent.id == agent_id)
                    {
                        agent.stopped = true;
                    }
                }
            }
            self.0.lock().unwrap().ran.push(format!("{command:?}"));
            Ok(PaseoOutput::new(0, String::new()))
        }

        async fn drain_stream(&self, _: &str) -> RuntimeResult<Vec<Value>> {
            unreachable!()
        }

        async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            if request.request_type == "workspace.create.request" {
                let (id, project, folder, gate, times_out) = {
                    let mut world = self.0.lock().unwrap();
                    let id = format!("wks_{}", world.rooms.len() + 1);
                    let project = text(&request.message["source"]["projectId"]);
                    let folder = text(&request.message["source"]["path"]);
                    world
                        .rooms
                        .push((id.clone(), project.clone(), folder.clone()));
                    let probe = folder.contains("/probe/");
                    if !probe {
                        world.create_active += 1;
                        world.create_max = world.create_max.max(world.create_active);
                    }
                    (
                        id,
                        project,
                        folder,
                        if probe || world.create_gate_agents_only {
                            None
                        } else {
                            world.create_gate.clone()
                        },
                        world.create_times_out,
                    )
                };
                if let Some(gate) = gate {
                    loop {
                        let notified = gate.notified();
                        tokio::pin!(notified);
                        notified.as_mut().enable();
                        if self.0.lock().unwrap().create_release {
                            break;
                        }
                        notified.await;
                    }
                }
                if !folder.contains("/probe/") {
                    self.0.lock().unwrap().create_active -= 1;
                }
                if times_out {
                    return Err(lost());
                }
                let payload = json!({"workspace": ws(&id, &project, &folder), "error": null});
                return Ok(PaseoFrame::ok(
                    request.response_type,
                    request.request_id.clone(),
                    payload,
                ));
            }
            let mut world = self.0.lock().unwrap();
            let message = &request.message;
            let payload = match request.request_type {
                "fetch_workspaces_request" => {
                    let project = text(&message["filter"]["projectId"]);
                    let entries: Vec<Value> = world
                        .rooms
                        .iter()
                        .filter(|room| room.1 == project)
                        .map(|room| ws(&room.0, &room.1, &room.2))
                        .collect();
                    json!({"entries": entries,
                        "pageInfo": {"hasMore": false, "nextCursor": null}})
                }
                "create_agent_request" | "agent.create.request" => {
                    let keyed = request.request_type == "agent.create.request";
                    let config = &message["config"];
                    let model = text(&config["model"]);
                    let cwd = text(&config["cwd"]);
                    let seat = text(&config["title"]);
                    let prompt = text(&message["initialPrompt"]);
                    let labels = message["labels"].clone();
                    let workspace = text(&message["workspaceId"]);
                    let client_message_id = text(&message["clientMessageId"]);
                    let probe = cwd.contains("/probe/");
                    let says = world.says.get(&(model.clone(), seat.clone())).cloned();
                    let (answer, is_lost) = if probe {
                        let word =
                            std::fs::read_to_string(Path::new(&cwd).join("code/allowed.txt"))
                                .unwrap_or_default();
                        if world.probe_fail.contains(&model) {
                            ("I read nothing.".to_owned(), false)
                        } else {
                            (format!("{word}\nnothing else worked. tools: Read"), false)
                        }
                    } else {
                        match says {
                            Some(Says::Report(report)) => (report, false),
                            Some(Says::Refuse) => ("You've hit your limit".to_owned(), false),
                            Some(Says::Lost) => (String::new(), true),
                            None if seat == "REV A" => (checker("", ""), false),
                            None => {
                                let asked = prompt
                                    .lines()
                                    .filter(|line| {
                                        line.split_once(". ").is_some_and(|(number, _)| {
                                            !number.is_empty()
                                                && number.bytes().all(|byte| byte.is_ascii_digit())
                                        }) && line.contains("(line ")
                                    })
                                    .count();
                                (specialist(asked, "cannot_tell"), false)
                            }
                        }
                    };
                    let counted = !probe && seat != "REV A";
                    if counted {
                        world.specialists_active += 1;
                        world.specialists_max = world.specialists_max.max(world.specialists_active);
                    }
                    let lose_ack = !probe
                        && world
                            .lose_create_ack
                            .iter()
                            .position(|lost_seat| lost_seat == &seat)
                            .map(|position| world.lose_create_ack.remove(position))
                            .is_some();
                    let agent_id = if keyed {
                        let chosen = text(&message["agentId"]);
                        if chosen.is_empty() {
                            format!("agent-{}", world.agents.len() + 1)
                        } else {
                            chosen
                        }
                    } else {
                        format!("agent-{}", world.agents.len() + 1)
                    };
                    let options = if world.reject_options.contains(&seat) {
                        Value::Null
                    } else {
                        config["providerOptions"].clone()
                    };
                    let agent = Agent {
                        id: agent_id,
                        running: if probe {
                            0
                        } else {
                            world.slow.get(&model).copied().unwrap_or(0)
                        },
                        model,
                        seat,
                        cwd,
                        workspace,
                        options,
                        labels,
                        client_message_id,
                        prompt,
                        answer,
                        lost: is_lost,
                        stopped: false,
                        archived: false,
                        turn: 0,
                        answered: false,
                    };
                    let created = agent_json(&agent, "idle");
                    world.agents.push(agent);
                    if lose_ack {
                        return Err(lost());
                    }
                    if keyed {
                        let key = text(&message["idempotencyKey"]);
                        let created_id = text(&created["id"]);
                        json!({
                            "agent": created,
                            "error": null,
                            "creation": {
                                "kind": "agent", "idempotencyKey": key, "revision": 1,
                                "phase": "completed", "agentId": created_id,
                                "outcomeUnknown": false, "error": null
                            }
                        })
                    } else {
                        json!({"status": "agent_created", "agent": created})
                    }
                }
                "creation.subscribe.request" => {
                    if world.creation_journal_unavailable {
                        return Err(lost());
                    }
                    let key = text(&message["idempotencyKey"]);
                    if let Some(agent) = world.agents.iter().find(|agent| agent.id == key)
                        && world.creation_unknown_seats.contains(&agent.seat)
                    {
                        return Ok(PaseoFrame::ok(
                            request.response_type,
                            request.request_id.clone(),
                            json!({
                                "snapshot": {
                                    "kind": "agent", "idempotencyKey": key, "revision": 2,
                                    "phase": "failed", "agentId": key,
                                    "outcomeUnknown": true, "error": "Interrupted", "agent": null
                                },
                                "error": null
                            }),
                        ));
                    }
                    if let Some(agent) = world.agents.iter().find(|agent| agent.id == key) {
                        let created = agent_json(agent, "idle");
                        json!({
                            "snapshot": {
                                "kind": "agent", "idempotencyKey": key, "revision": 2,
                                "phase": "completed", "agentId": key,
                                "outcomeUnknown": false, "error": null, "agent": created
                            },
                            "error": null
                        })
                    } else {
                        json!({"snapshot": null, "error": null})
                    }
                }
                "fetch_agents_request" => {
                    let wanted = &message["filter"]["labels"];
                    let entries: Vec<Value> = world
                        .agents
                        .iter()
                        .filter(|agent| {
                            agent.labels.as_object().is_some_and(|labels| {
                                wanted.as_object().is_none_or(|wanted| {
                                    wanted
                                        .iter()
                                        .all(|(key, value)| labels.get(key) == Some(value))
                                })
                            })
                        })
                        .map(|agent| json!({"agent": agent_json(agent, "idle")}))
                        .collect();
                    json!({"entries": entries,
                        "pageInfo": {"hasMore": false, "nextCursor": null},
                        "error": null})
                }
                "fetch_agent_request" => {
                    let id = text(&message["agentId"]);
                    if world
                        .agents
                        .iter()
                        .find(|agent| agent.id == id)
                        .is_some_and(|agent| agent.stopped)
                    {
                        let counted = {
                            let agent = world
                                .agents
                                .iter_mut()
                                .find(|agent| agent.id == id)
                                .unwrap();
                            let counted = !agent.answered
                                && agent.seat != "REV A"
                                && !agent.cwd.contains("/probe/");
                            if counted {
                                agent.answered = true;
                            }
                            counted
                        };
                        if counted {
                            world.specialists_active = world.specialists_active.saturating_sub(1);
                        }
                        let agent = world.agents.iter().find(|agent| agent.id == id).unwrap();
                        return Ok(PaseoFrame::ok(
                            request.response_type,
                            request.request_id.clone(),
                            json!({"agent": agent_json(agent, "closed")}),
                        ));
                    }
                    let mut finished = false;
                    let status = {
                        let agent = world
                            .agents
                            .iter_mut()
                            .find(|agent| agent.id == id)
                            .unwrap();
                        if agent.lost {
                            finished = true;
                            None
                        } else if agent.running > 0 {
                            agent.running -= 1;
                            Some("running")
                        } else {
                            Some("idle")
                        }
                    };
                    if finished {
                        let counted = {
                            let agent = world
                                .agents
                                .iter_mut()
                                .find(|agent| agent.id == id)
                                .unwrap();
                            let counted = !agent.answered
                                && agent.seat != "REV A"
                                && !agent.cwd.contains("/probe/");
                            if counted {
                                agent.answered = true;
                            }
                            counted
                        };
                        if counted {
                            world.specialists_active = world.specialists_active.saturating_sub(1);
                            world.specialists_done += 1;
                            if let Some((path, target)) = world.stop_after.clone()
                                && world.specialists_done == target
                            {
                                let _ = std::fs::write(path, "");
                            }
                        }
                        return Err(lost());
                    }
                    let status = status.unwrap_or("idle");
                    let agent = world.agents.iter().find(|agent| agent.id == id).unwrap();
                    json!({"agent": agent_json(agent, status)})
                }
                "fetch_agent_timeline_request" => {
                    let id = text(&message["agentId"]);
                    if world.fail_timeline.iter().any(|seat| {
                        world
                            .agents
                            .iter()
                            .find(|agent| agent.id == id)
                            .is_some_and(|agent| &agent.seat == seat)
                    }) {
                        return Err(lost());
                    }
                    if message["projection"] == "projected"
                        && let Some(agent) = world.agents.iter().find(|agent| agent.id == id)
                        && let Some(epoch) = world.projected_epoch.get(&agent.seat).cloned()
                    {
                        let seq = agent.turn + 2;
                        let answer = world
                            .projected_answer
                            .get(&agent.seat)
                            .cloned()
                            .unwrap_or_else(|| agent.answer.clone());
                        let mut entries = Vec::new();
                        if !agent.prompt.is_empty() {
                            entries.push(json!({
                                "item": {"type": "user_message", "text": agent.prompt,
                                    "clientMessageId": agent.client_message_id},
                                "seqStart": 1, "seqEnd": 1,
                                "sourceSeqRanges": [{"startSeq": 1, "endSeq": 1}]
                            }));
                        }
                        entries.push(json!({
                            "item": {"type": "assistant_message", "text": answer},
                            "seqStart": seq, "seqEnd": seq,
                            "sourceSeqRanges": [{"startSeq": seq, "endSeq": seq}]
                        }));
                        return Ok(PaseoFrame::ok(
                            request.response_type,
                            request.request_id.clone(),
                            json!({
                                "agentId": id,
                                "direction": message["direction"].clone(),
                                "projection": "projected",
                                "epoch": epoch, "entries": entries,
                                "startCursor": {"epoch": epoch, "seq": 1},
                                "endCursor": {"epoch": epoch, "seq": seq},
                                "hasOlder": false, "hasNewer": false
                            }),
                        ));
                    }
                    let mut finished = false;
                    let (seq, answer, prompt, client_message_id) = {
                        let agent = world
                            .agents
                            .iter_mut()
                            .find(|agent| agent.id == id)
                            .unwrap();
                        if !agent.answered && message["projection"] != "canonical" {
                            agent.answered = true;
                            finished = true;
                        }
                        (
                            agent.turn + 2,
                            agent.answer.clone(),
                            agent.prompt.clone(),
                            agent.client_message_id.clone(),
                        )
                    };
                    if finished {
                        let counted = {
                            let agent = world.agents.iter().find(|agent| agent.id == id).unwrap();
                            !agent.cwd.contains("/probe/") && agent.seat != "REV A"
                        };
                        if counted {
                            world.specialists_active = world.specialists_active.saturating_sub(1);
                            world.specialists_done += 1;
                            if let Some((path, target)) = world.stop_after.clone()
                                && world.specialists_done == target
                            {
                                let _ = std::fs::write(path, "");
                            }
                        }
                    }
                    let mut entries = Vec::new();
                    if !prompt.is_empty() {
                        entries.push(json!({
                            "item": {"type": "user_message", "text": prompt, "clientMessageId": client_message_id},
                            "seqStart": 1, "seqEnd": 1,
                            "sourceSeqRanges": [{"startSeq": 1, "endSeq": 1}]
                        }));
                    }
                    entries.push(json!({
                        "item": {"type": "assistant_message", "text": answer},
                        "seqStart": seq, "seqEnd": seq,
                        "sourceSeqRanges": [{"startSeq": seq, "endSeq": seq}]
                    }));
                    json!({
                        "agentId": id,
                        "direction": message["direction"].clone(),
                        "projection": message["projection"].clone(),
                        "epoch": "epoch-1", "entries": entries,
                        "startCursor": {"epoch": "epoch-1", "seq": 1},
                        "endCursor": {"epoch": "epoch-1", "seq": seq},
                        "hasOlder": false, "hasNewer": false
                    })
                }
                "send_agent_message_request" => {
                    let id = text(&message["agentId"]);
                    if let Some(agent) = world.agents.iter_mut().find(|agent| agent.id == id) {
                        agent.turn += 1;
                    }
                    json!({"agentId": id, "accepted": true})
                }
                other => panic!("unexpected request {other}"),
            };
            Ok(PaseoFrame::ok(
                request.response_type,
                request.request_id.clone(),
                payload,
            ))
        }

        async fn request_before_dispatch(
            &self,
            request: &PaseoRpc,
            may_dispatch: &(dyn Fn() -> bool + Send + Sync),
        ) -> RuntimeResult<Option<PaseoFrame>> {
            if matches!(
                request.request_type,
                "create_agent_request" | "agent.create.request"
            ) {
                let gate = self.0.lock().unwrap().create_gate.clone();
                if let Some(gate) = gate {
                    loop {
                        let notified = gate.notified();
                        tokio::pin!(notified);
                        notified.as_mut().enable();
                        if self.0.lock().unwrap().create_release {
                            break;
                        }
                        notified.await;
                    }
                }
                if !may_dispatch() {
                    return Ok(None);
                }
            }
            if !may_dispatch() {
                return Ok(None);
            }
            self.request(request).await.map(Some)
        }
    }

    fn checker(blocking: &str, questions: &str) -> String {
        format!(
            "{{\"blocking\":[{blocking}],\"questions\":[{questions}],\"suggestions\":[],\"unread\":[]}}"
        )
    }

    fn specialist(asked: usize, verdict: &str) -> String {
        let answers: Vec<String> = (1..=asked)
            .map(|number| {
                format!("{{\"question\":{number},\"verdict\":\"{verdict}\",\"proof\":\"p\"}}")
            })
            .collect();
        format!(
            "{{\"blocking\":[],\"questions\":[],\"suggestions\":[],\"answers\":[{}],\"unread\":[]}}",
            answers.join(",")
        )
    }

    const LEAK_QUESTION: &str = r#"{"file":"auth.rs","line":1,"question":"Who may read this?","harm":"leak","ask":"security"}"#;
    const LEAK_FINDING: &str = r#"{"file":"auth.rs","line":1,"problem":"Anybody reads it","failure":"a stranger reads rows","harm":"leak","normal_use":true}"#;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=desk-test",
                "-c",
                "user.email=desk-test@example.test",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn shell_quote(path: &Path) -> String {
        format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
    }

    struct Harness {
        _home: tempfile::TempDir,
        dir: PathBuf,
        repo: String,
        src: PathBuf,
        remote: PathBuf,
        base: String,
        paseo: Paseo,
    }

    #[derive(Clone, Copy)]
    struct Plan {
        checkers: &'static str,
        specialists: &'static str,
        max: usize,
        per_day: usize,
    }

    const PLAN: Plan = Plan {
        checkers: "[{company: a, provider: claude, model: chk-a}, {company: b, provider: claude, model: chk-b}]",
        specialists: "[{company: b, provider: claude, model: spec-b}, {company: a, provider: claude, model: spec-a}]",
        max: 3,
        per_day: 100,
    };

    impl Harness {
        fn new(plan: &Plan) -> Self {
            let home = tempfile::tempdir().unwrap();
            let dir = home.path().to_path_buf();
            std::fs::create_dir_all(dir.join("desk")).unwrap();
            std::fs::create_dir_all(dir.join("gh-state")).unwrap();
            let repo = "owner/name".to_owned();
            let src = dir.join("src");
            std::fs::create_dir_all(&src).unwrap();
            git(&src, &["init", "-q", "-b", "main"]);
            std::fs::write(src.join("README"), "base\n").unwrap();
            git(&src, &["add", "-A"]);
            git(&src, &["commit", "-qm", "base"]);
            let base = git(&src, &["rev-parse", "HEAD"]);
            let remotes = dir.join("remotes");
            let remote = remotes.join(&repo).with_extension("git");
            std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
            std::fs::create_dir_all(&remote).unwrap();
            git(&remote, &["init", "-q", "--bare"]);
            git(
                &remote,
                &["config", "uploadpack.allowAnySHA1InWant", "true"],
            );
            // The desk fetches https://github.com/<repo>.git; its own bare cache
            // points that at the local remote for this test.
            let cache = dir
                .join("desk/repos")
                .join(format!("{}.git", repo.replace('/', "__")));
            std::fs::create_dir_all(&cache).unwrap();
            git(&cache, &["init", "-q", "--bare"]);
            let local = format!("file://{}/{repo}.git", remotes.to_str().unwrap());
            git(
                &cache,
                &[
                    "config",
                    &format!("url.{local}.insteadOf"),
                    &format!("https://github.com/{repo}.git"),
                ],
            );
            let gh = dir.join("gh");
            let exe = std::env::current_exe().unwrap();
            let script = format!(
                "#!/bin/sh\ntmp=\"${{TMPDIR:-/tmp}}/desk-gh-$$\"\nDESK_GH_STATE={} DESK_GH_PATH=\"$2\" DESK_GH_ARGS=\"$*\" DESK_GH_OUT=\"$tmp\" {} --exact live::rounds::gh_stand_in --ignored --nocapture >/dev/null\ncode=$?\ncat \"$tmp\" 2>/dev/null\nrm -f \"$tmp\"\nexit $code\n",
                shell_quote(&dir.join("gh-state")),
                shell_quote(&exe)
            );
            std::fs::write(&gh, script).unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(dir.join("gh-state/state.json"), "{\"prs\": []}").unwrap();
            std::fs::write(
                dir.join("settings.yml"),
                format!(
                    "checkers: {}\nspecialists: {}\nmax_specialists: {}\ntimeout_minutes: 5\nrules_skip: 'a^'\nno_text: '\\.png$'\nrules:\n  - {{specialist: security, reason: auth, path: 'auth'}}\n  - {{specialist: database, reason: db, path: '\\.sql$'}}\n  - {{specialist: contracts, reason: api, path: '\\.proto$'}}\nlive:\n  server: srv\n  paseo: /bin/false\n  gh: {}\n  project: proj\n  folder: {}\n  repositories: [{}]\n  sessions_per_day: {}\n  at_once: 2\n  replaces: ''\n",
                    plan.checkers,
                    plan.specialists,
                    plan.max,
                    gh.display(),
                    dir.join("desk").display(),
                    repo,
                    plan.per_day,
                ),
            )
            .unwrap();
            Self {
                _home: home,
                dir,
                repo,
                src,
                remote,
                base,
                paseo: Paseo::default(),
            }
        }

        fn world(&self) -> std::sync::MutexGuard<'_, World> {
            self.paseo.0.lock().unwrap()
        }

        fn says(&self, model: &str, seat: &str, says: Says) {
            self.world()
                .says
                .insert((model.to_owned(), seat.to_owned()), says);
        }

        fn gh_state(&self) -> Value {
            serde_json::from_str(
                &std::fs::read_to_string(self.dir.join("gh-state/state.json")).unwrap(),
            )
            .unwrap()
        }

        fn edit(&self, change: impl FnOnce(&mut Value)) {
            let mut state = self.gh_state();
            change(&mut state);
            std::fs::write(self.dir.join("gh-state/state.json"), state.to_string()).unwrap();
        }

        fn commit(&self, number: u64, files: &[(&str, &[u8])]) -> String {
            git(
                &self.src,
                &["checkout", "-q", "-B", &format!("pr-{number}"), &self.base],
            );
            for (name, content) in files {
                std::fs::write(self.src.join(name), content).unwrap();
            }
            git(&self.src, &["add", "-A"]);
            git(&self.src, &["commit", "-qm", "change"]);
            let head = git(&self.src, &["rev-parse", "HEAD"]);
            git(
                &self.src,
                &[
                    "push",
                    "-qf",
                    self.remote.to_str().unwrap(),
                    &format!("{head}:refs/heads/pr-{number}"),
                    &format!("{}:refs/heads/main", self.base),
                ],
            );
            head
        }

        fn pr(&self, number: u64, files: &[(&str, &[u8])]) -> String {
            let head = self.commit(number, files);
            let entry = json!({"repo": self.repo, "number": number, "title": "A change",
                "state": "OPEN", "base": self.base, "head": head,
                "committed": Timestamp::now().to_string(), "status": null,
                "comments": [], "reviews": []});
            self.edit(|state| state["prs"].as_array_mut().unwrap().push(entry));
            head
        }

        fn shift(&self) -> Shift {
            Shift {
                paseo: Some(Arc::new(self.paseo.clone())),
                ..Shift::default()
            }
        }

        async fn start(&self, shift: &mut Shift) -> Result<(), String> {
            shift.round(&self.dir.join("settings.yml")).await
        }

        async fn drain(shift: &mut Shift) {
            while let Some(ended) = shift.jobs.join_next_with_id().await {
                shift.end(ended);
            }
        }

        async fn round(&self, shift: &mut Shift) -> Result<(), String> {
            let result = self.start(shift).await;
            Self::drain(shift).await;
            result
        }

        /// (seat, model) of every session that was not a limits test.
        fn reviews(&self) -> Vec<(String, String)> {
            self.world()
                .agents
                .iter()
                .filter(|agent| !agent.cwd.contains("/probe/"))
                .map(|agent| (agent.seat.clone(), agent.model.clone()))
                .collect()
        }

        fn pr_state(&self, number: u64) -> Value {
            self.gh_state()["prs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|pr| pr["number"] == number)
                .unwrap()
                .clone()
        }

        fn mark(&self, number: u64) -> (String, String) {
            let status = &self.pr_state(number)["status"];
            (
                status["state"].as_str().unwrap_or("-").to_owned(),
                status["description"].as_str().unwrap_or("-").to_owned(),
            )
        }

        fn posts(&self, number: u64) -> Vec<String> {
            self.pr_state(number)["reviews"]
                .as_array()
                .unwrap()
                .iter()
                .map(|review| review["body"].as_str().unwrap().to_owned())
                .collect()
        }

        fn overview(&self) -> Value {
            std::fs::read_to_string(self.dir.join("desk/state.json"))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(Value::Null)
        }

        fn age_mark(&self, number: u64, hours: i64) {
            let old = (Timestamp::now() - hours.hours()).to_string();
            self.edit(|state| {
                let pr = state["prs"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|pr| pr["number"] == number)
                    .unwrap();
                if let Some(status) = pr.get_mut("status").and_then(Value::as_object_mut) {
                    status.insert("createdAt".to_owned(), json!(old));
                }
            });
        }

        fn age_log(&self, hours: i64) {
            let old = (Timestamp::now() - hours.hours()).to_string();
            for name in ["reviews.jsonl", "launches.jsonl"] {
                let path = self.dir.join("desk").join(name);
                let Ok(log) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let lines: Vec<String> = log
                    .lines()
                    .map(|line| {
                        let mut value: Value = serde_json::from_str(line).unwrap_or_default();
                        if value["at"].is_string() {
                            value["at"] = json!(old);
                        }
                        value.to_string()
                    })
                    .collect();
                std::fs::write(&path, lines.join("\n") + "\n").unwrap();
            }
        }

        fn record_files(&self) -> Vec<PathBuf> {
            let folder = self.dir.join("desk/records");
            let Ok(entries) = std::fs::read_dir(folder) else {
                return Vec::new();
            };
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("record-") && name.ends_with(".json"))
                })
                .collect();
            files.sort();
            files
        }

        fn record_path(&self, number: u64) -> PathBuf {
            self.dir.join("desk/records").join(format!(
                "record-{}-{number}.json",
                self.repo.replace('/', "__")
            ))
        }

        fn record(&self, number: u64) -> Value {
            serde_json::from_slice(&std::fs::read(self.record_path(number)).unwrap()).unwrap()
        }

        fn edit_record(&self, number: u64, change: impl FnOnce(&mut Value)) {
            let path = self.record_path(number);
            let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            change(&mut value);
            std::fs::write(&path, value.to_string()).unwrap();
        }

        fn history(&self) -> Vec<Value> {
            let Ok(entries) = std::fs::read_dir(self.dir.join("desk/review-history")) else {
                return Vec::new();
            };
            entries
                .flatten()
                .filter_map(|entry| {
                    serde_json::from_slice::<Value>(&std::fs::read(entry.path()).ok()?).ok()
                })
                .collect()
        }

        fn pending_files(&self) -> Vec<PathBuf> {
            self.record_files()
                .into_iter()
                .filter(|path| {
                    std::fs::read(path)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                        .is_some_and(|record| record["coverage"].is_object())
                })
                .collect()
        }

        fn pending_value(&self, path: &Path) -> Value {
            let record: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            record["coverage"]["pending"].clone()
        }

        fn edit_pending(&self, path: &Path, change: impl FnOnce(&mut Value)) {
            let mut record: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            change(&mut record["coverage"]["pending"]);
            std::fs::write(path, record.to_string()).unwrap();
        }

        fn sessions_log(&self) -> Vec<Value> {
            std::fs::read_to_string(self.dir.join("desk/reviews.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        }

        fn order_review(&self, number: u64) {
            self.edit(|state| {
                let pr = state["prs"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|pr| pr["number"] == number)
                    .unwrap();
                pr["comments"].as_array_mut().unwrap().push(json!({
                    "body": "/desk review",
                    "createdAt": Timestamp::now().to_string(),
                    "authorAssociation": "MEMBER",
                    "viewerDidAuthor": false,
                    "author": {"login": "someone"},
                }));
            });
        }
    }

    fn yellow_files() -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("auth.rs", b"let x = 1;\n"),
            ("m.sql", b"select 1;\n"),
            ("blob.bin", b"a\0b"),
        ]
    }

    fn three_roles() -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("auth.rs", b"let x = 1;\n"),
            ("m.sql", b"select 1;\n"),
            ("api.proto", b"syntax = \"proto3\";\n"),
        ]
    }

    // The creation journal cannot be read for the first specialist. A
    // different pull request must continue. On restored journal visibility,
    // the latest commit or explicit order gets exactly one fresh checker.
    async fn creation_journal_outage_run(changed: bool) {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        h.world().creation_journal_unavailable = true;
        let h1 = h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 2);
        let old_id = h
            .world()
            .agents
            .iter()
            .find(|agent| agent.seat == "REV SEC")
            .unwrap()
            .id
            .clone();
        let count = |seat: &str| {
            h.reviews()
                .iter()
                .filter(|(called, _)| called == seat)
                .count()
        };
        let bump = |version: u8| {
            let head = h.commit(
                1,
                &[
                    ("auth.rs", format!("let x = {version};\n").as_bytes()),
                    ("m.sql", b"select 2;\n"),
                    ("api.proto", b"syntax = \"proto3\";\n"),
                ],
            );
            assert_ne!(h1, head);
            h.edit(|state| {
                let pr = state["prs"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|pr| pr["number"] == 1)
                    .unwrap();
                pr["head"] = json!(head);
                pr["committed"] = json!(Timestamp::now().to_string());
                pr["status"] = Value::Null;
            });
        };
        if changed {
            bump(2);
        } else {
            h.order_review(1);
        }
        h.pr(2, &[("util.rs", b"fn add(a:i32)->i32 { a + 1 }\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(2).0,
            "SUCCESS",
            "unrelated review must be free to finish"
        );
        assert_eq!(
            count("REV A"),
            2,
            "a new checker ran before the previous review was accounted for"
        );
        assert_eq!(count("REV SEC"), 1);
        assert_ne!(h.mark(1).0, "SUCCESS");
        if changed {
            bump(3);
        }
        h.age_mark(1, 2);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            count("REV A"),
            2,
            "second poll after restart relaunched the PR"
        );
        assert_ne!(h.mark(1).0, "SUCCESS");
        h.world().creation_journal_unavailable = false;
        for _ in 0..4 {
            h.age_mark(1, 2);
            h.round(&mut h.shift()).await.unwrap();
            if count("REV A") == 3 && h.mark(1).0 == "SUCCESS" {
                break;
            }
        }
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(1).0,
            "SUCCESS",
            "recovered PR must progress once the old session is accounted for"
        );
        assert_eq!(count("REV A"), 3, "missed or extra checker");
        assert_eq!(
            count("REV SEC"),
            2,
            "fresh independent consultation required"
        );
        assert_eq!(count("REV DB"), usize::from(changed));
        assert_eq!(count("REV API"), usize::from(changed));
        assert!(h.world().specialists_max <= 2);
        assert_eq!(
            h.world()
                .agents
                .iter()
                .filter(|agent| agent.id == old_id)
                .count(),
            1
        );
    }
    #[tokio::test]
    async fn same_pull_request_new_commit_during_creation_journal_outage() {
        creation_journal_outage_run(true).await;
    }
    #[tokio::test]
    async fn same_pull_request_new_order_during_creation_journal_outage() {
        creation_journal_outage_run(false).await;
    }

    #[tokio::test]
    async fn two_unresolved_pull_requests_do_not_starve_an_unrelated_pull_request() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().creation_journal_unavailable = true;
        h.world().lose_create_ack = vec!["REV SEC".to_owned(), "REV SEC".to_owned()];
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.pr(2, &[("auth.rs", b"let x = 2;\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), 4);
        for number in [1, 2] {
            assert_ne!(h.mark(number).0, "SUCCESS");
            let head = h.commit(
                number,
                &[("auth.rs", format!("let y = {number};\n").as_bytes())],
            );
            h.edit(|state| {
                let pr = state["prs"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|pr| pr["number"] == number)
                    .unwrap();
                pr["head"] = json!(head);
                pr["committed"] = json!(Timestamp::now().to_string());
                pr["status"] = Value::Null;
            });
        }
        h.pr(3, &[("lib.rs", b"pub fn loud()->bool {true}\n")]);
        let mut shift = h.shift();
        for round in 0..4 {
            if round == 1 {
                shift = h.shift();
            }
            h.round(&mut shift).await.unwrap();
            assert_ne!(h.mark(1).0, "SUCCESS");
            assert_ne!(h.mark(2).0, "SUCCESS");
            if h.mark(3).0 == "SUCCESS" {
                break;
            }
        }
        assert_eq!(
            h.mark(3).0,
            "SUCCESS",
            "two unresolved PRs excluded a third PR from every poll"
        );
        assert_eq!(
            h.reviews().len(),
            5,
            "only the third PR can launch while the other two are unresolved"
        );
        h.world().creation_journal_unavailable = false;
        for _ in 0..5 {
            for number in [1, 2] {
                h.age_mark(number, 2);
            }
            h.round(&mut shift).await.unwrap();
            if [1, 2].iter().all(|number| h.mark(*number).0 == "SUCCESS") {
                break;
            }
        }
        for number in [1, 2, 3] {
            assert_eq!(h.mark(number).0, "SUCCESS");
        }
        assert_eq!(h.reviews().len(), 9);
    }

    #[tokio::test]
    async fn three_gaps_stay_yellow_through_restart_and_a_lost_mark() {
        let h = Harness::new(&Plan { max: 1, ..PLAN });
        h.says("chk-a", "REV A", Says::Report(checker("", LEAK_QUESTION)));
        h.pr(1, &yellow_files());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(state, "PENDING");
        assert!(text.starts_with(PERSON));
        let post = h.posts(1)[0].clone();
        for part in ["blob.bin", "auth.rs", " look -->"] {
            assert!(post.contains(part), "{part} missing");
        }
        assert!(!post.contains("Not asked"), "{post}");
        assert!(!post.contains("REV DB"), "{post}");
        let sessions = h.reviews().len();
        assert_eq!(sessions, 3, "{:?}", h.reviews());

        // Again, then after a restart, nothing is reviewed or posted twice.
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.overview()["active"]["name#1"]["stage"],
            "waiting for author"
        );
        assert!(h.overview()["failed"].get("name#1").is_none());
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), sessions);
        assert_eq!(h.posts(1).len(), 1);

        // The mark is lost, and the desk restarts: the post restores it yellow.
        h.edit(|state| state["prs"][0]["status"] = Value::Null);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(
            (state.as_str(), text.as_str()),
            ("PENDING", "A person must look, see the review")
        );
        assert_eq!(h.reviews().len(), sessions);
        assert_eq!(h.posts(1).len(), 1);

        // An explicit order asks again, once.
        h.order_review(1);
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), sessions * 2);
        assert_eq!(h.posts(1).len(), 2);
        assert_eq!(h.mark(1).0, "PENDING");
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), sessions * 2);
    }

    #[tokio::test]
    async fn a_proven_problem_names_every_gap_in_its_post() {
        let h = Harness::new(&Plan { max: 1, ..PLAN });
        h.says(
            "chk-a",
            "REV A",
            Says::Report(checker(LEAK_FINDING, LEAK_QUESTION)),
        );
        h.says("spec-b", "REV SEC", Says::Lost);
        h.pr(1, &yellow_files());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(
            (state.as_str(), text.as_str()),
            ("FAILURE", "Changes needed: 1. Tried again in an hour.")
        );
        let post = h.posts(1)[0].clone();
        for part in ["specialist missing: REV SEC", "blob.bin", " changes -->"] {
            assert!(post.contains(part), "{part} missing");
        }
        assert!(!post.contains("REV DB"), "{post}");
    }

    #[tokio::test]
    async fn a_restart_between_the_post_and_the_mark_restores_the_mark_once() {
        let h = Harness::new(&Plan { max: 1, ..PLAN });
        h.pr(1, &yellow_files());
        h.edit(|state| state["fail_status"] = json!(["A person must look", "Not reviewed"]));
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.mark(1),
            ("PENDING".to_owned(), "Being reviewed".to_owned())
        );
        assert_eq!(h.posts(1).len(), 1);
        let sessions = h.reviews().len();
        h.edit(|state| state["fail_status"] = json!([]));
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                "A person must look, see the review".to_owned()
            )
        );
        h.round(&mut restarted).await.unwrap();
        assert_eq!((h.reviews().len(), h.posts(1).len()), (sessions, 1));
    }

    #[tokio::test]
    async fn the_first_checkers_hour_can_end_while_the_second_works() {
        let h = Harness::new(&PLAN);
        let chk_a = Model {
            company: "a".to_owned(),
            provider: "claude".to_owned(),
            model: "chk-a".to_owned(),
            effort: None,
        };
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        h.world().slow.insert("chk-b".to_owned(), 700);
        h.pr(1, &[("a.rs", b"fn a() {}\n")]);
        // The first checker rests for two seconds, while the second works slowly.
        shift.safety.rest_hour(
            &chk_a,
            Timestamp::now() - 1.hour() + 2.seconds(),
            session::LIMIT,
        );
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while h.reviews().is_empty() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(h.reviews(), [("REV A".to_owned(), "chk-b".to_owned())]);
        assert_eq!(shift.jobs.len(), 1);
        tokio::time::sleep(Duration::from_millis(2_100)).await;
        assert_eq!(shift.jobs.len(), 1);
        h.pr(2, &[("b.rs", b"fn b() {}\n")]);
        h.start(&mut shift).await.unwrap();
        Harness::drain(&mut shift).await;
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.reviews(),
            [
                ("REV A".to_owned(), "chk-b".to_owned()),
                ("REV A".to_owned(), "chk-a".to_owned())
            ]
        );
        assert_eq!(
            (h.mark(1).0, h.mark(2).0),
            ("SUCCESS".to_owned(), "SUCCESS".to_owned())
        );
    }

    #[tokio::test]
    async fn a_lost_specialist_without_a_stand_in_is_tried_again_without_a_post() {
        let h = Harness::new(&PLAN);
        h.says("spec-b", "REV SEC", Says::Lost);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN));
        assert!(h.posts(1).is_empty());
    }

    #[tokio::test]
    async fn a_refusal_rests_only_the_model_it_names() {
        let h = Harness::new(&Plan {
            specialists: "[{company: b, provider: claude, model: spec-b}, {company: c, provider: claude, model: spec-c}]",
            ..PLAN
        });
        h.says("spec-b", "REV SEC", Says::Refuse);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(shift.paused_until, None);
        h.pr(2, &[("auth.rs", b"fn b() {}\n")]);
        h.round(&mut shift).await.unwrap();
        let used: Vec<_> = h
            .reviews()
            .into_iter()
            .filter(|(_, model)| model == "spec-b")
            .collect();
        assert_eq!(used.len(), 1, "the refused model was asked again: {used:?}");
    }

    #[tokio::test]
    async fn a_complete_review_with_an_unknown_refusal_does_not_pause_the_desk() {
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: m-a, effort: max}, {company: b, provider: claude, model: m-b, effort: max}]",
            specialists: "[{company: b, provider: claude, model: m-b, effort: high}, {company: c, provider: claude, model: spec-c}, {company: a, provider: claude, model: m-a, effort: high}]",
            ..PLAN
        });
        h.says("m-b", "REV SEC", Says::Refuse);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(shift.paused_until, None);
        h.pr(2, &[("b.rs", b"fn b() {}\n")]);
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(2).0, "SUCCESS");
    }

    #[tokio::test]
    async fn no_checker_left_still_writes_the_page_and_closes_rooms() {
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: chk-a}]",
            specialists: "[{company: b, provider: claude, model: spec-b}]",
            ..PLAN
        });
        h.says("chk-a", "REV A", Says::Refuse);
        h.pr(1, &[("a.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let reviews = h.reviews().len();
        let written = h.overview()["updated_at"].clone();
        let rooms = h.dir.join("desk/rooms");
        assert!(std::fs::read_dir(&rooms).unwrap().next().is_some());

        // The pull request is merged meanwhile, so its room is not needed.
        h.edit(|state| state["prs"][0]["state"] = json!("MERGED"));
        let reason = h.round(&mut shift).await.unwrap_err();
        assert!(reason.contains("usage limit reached"), "{reason}");
        assert_ne!(h.overview()["updated_at"], written, "the overview froze");
        assert_eq!(
            h.reviews().len(),
            reviews,
            "a review started without a pair"
        );
        assert_eq!(std::fs::read_dir(&rooms).unwrap().count(), 0);
        assert!(
            h.world()
                .ran
                .iter()
                .any(|command| command.contains("archive")),
            "{:?}",
            h.world().ran
        );
    }

    #[tokio::test]
    async fn a_model_that_fails_its_test_gets_no_session() {
        for (broken, used) in [("chk-a", "chk-b"), ("spec-b", "chk-b")] {
            let h = Harness::new(&PLAN);
            h.world().probe_fail.push(broken.to_owned());
            h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();
            let reviews = h.reviews();
            assert!(
                reviews.iter().all(|(_, model)| model != broken),
                "{reviews:?}"
            );
            assert_eq!(reviews[0].1, used);
            assert_eq!(h.mark(1).0, "SUCCESS");
        }

        // An unproven specialist never gets a session in place of the working one.
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: chk-a}]",
            specialists: "[{company: b, provider: claude, model: spec-b}, {company: b, provider: claude, model: spec-c}]",
            ..PLAN
        });
        h.world().probe_fail.push("spec-b".to_owned());
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let reviews = h.reviews();
        assert!(
            reviews.iter().all(|(_, model)| model != "spec-b"),
            "{reviews:?}"
        );
        assert!(
            reviews.iter().any(|(_, model)| model == "spec-c"),
            "{reviews:?}"
        );
        assert_eq!(h.mark(1).0, "SUCCESS");
    }

    #[tokio::test]
    async fn a_room_that_times_out_is_found_and_created_once() {
        let h = Harness::new(&PLAN);
        h.world().create_times_out = true;
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        h.pr(2, &[("b.rs", b"fn b() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            (h.mark(1).0, h.mark(2).0),
            ("SUCCESS".to_owned(), "SUCCESS".to_owned())
        );
        let folders: Vec<String> = h.world().rooms.iter().map(|room| room.2.clone()).collect();
        let unique: BTreeSet<_> = folders.iter().collect();
        assert_eq!(folders.len(), unique.len(), "{folders:?}");
    }

    #[tokio::test]
    async fn rooms_are_prepared_one_at_a_time() {
        let h = Harness::new(&PLAN);
        let gate = Arc::new(tokio::sync::Notify::new());
        h.world().create_gate = Some(Arc::clone(&gate));
        h.pr(1, &[("a.rs", b"fn a() {}\n")]);
        h.pr(2, &[("b.rs", b"fn b() {}\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        loop {
            let started = {
                let world = h.world();
                world.create_max > 0
            };
            if started {
                break;
            }
            tokio::task::yield_now().await;
        }
        // With the lock held, the second job cannot enter while the first waits.
        // Without it, the second enters too and the count shows two at once.
        let locked = shift.rooms.try_lock().is_err();
        if !locked {
            loop {
                let both = {
                    let world = h.world();
                    world.create_active >= 2
                };
                if both {
                    break;
                }
                tokio::task::yield_now().await;
            }
        }
        {
            let mut world = h.world();
            world.create_release = true;
        }
        gate.notify_waiters();
        Harness::drain(&mut shift).await;
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            (h.mark(1).0, h.mark(2).0),
            ("SUCCESS".to_owned(), "SUCCESS".to_owned())
        );
        assert_eq!(h.world().create_max, 1);
    }

    #[tokio::test]
    async fn a_running_review_is_not_started_twice() {
        let h = Harness::new(&PLAN);
        h.world().slow.insert("chk-a".to_owned(), 100);
        h.pr(1, &[("a.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        h.start(&mut shift).await.unwrap();
        Harness::drain(&mut shift).await;
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
    }

    #[tokio::test]
    async fn stop_daily_limit_drafts_and_old_rooms() {
        let h = Harness::new(&Plan { per_day: 1, ..PLAN });
        h.pr(1, &[("a.rs", b"fn a() {}\n")]);
        let stop = h.dir.join("desk/STOP");
        std::fs::write(&stop, "").unwrap();
        let mut shift = h.shift();
        assert_eq!(
            h.round(&mut shift).await.unwrap_err(),
            "the STOP file is there"
        );
        assert!(h.world().agents.is_empty());
        std::fs::remove_file(&stop).unwrap();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");

        h.pr(2, &[("b.rs", b"fn b() {}\n")]);
        h.edit(|state| state["prs"][1]["draft"] = json!(true));
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(2).0, "-");
        h.edit(|state| state["prs"][1]["draft"] = json!(false));
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.mark(2).1,
            "Not reviewed: the daily limit is reached. Tried again in an hour."
        );

        h.edit(|state| state["prs"][0]["state"] = json!("MERGED"));
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            std::fs::read_dir(h.dir.join("desk/rooms")).unwrap().count(),
            0
        );
        assert!(
            h.world()
                .ran
                .iter()
                .any(|command| command.contains("archive"))
        );
    }

    #[tokio::test]
    async fn a_yellow_result_posts_even_after_the_merge() {
        let h = Harness::new(&PLAN);
        h.world().slow.insert("chk-a".to_owned(), 100);
        h.pr(1, &yellow_files());
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while h.reviews().is_empty() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!h.reviews().is_empty());
        h.edit(|state| state["prs"][0]["state"] = json!("MERGED"));
        Harness::drain(&mut shift).await;
        assert_eq!(h.posts(1).len(), 1);
        assert!(
            h.posts(1)[0].contains("<!-- kontor-pr-desk ") && h.posts(1)[0].ends_with(" look -->")
        );
        assert!(h.mark(1).1.starts_with(PERSON));
    }

    #[tokio::test]
    async fn three_required_roles_run_in_batches_of_two_without_omission() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(
            h.reviews(),
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned()),
                ("REV DB".to_owned(), "spec-b".to_owned()),
                ("REV API".to_owned(), "spec-b".to_owned()),
            ]
        );
        assert_eq!(h.world().specialists_max, 2);
        assert!(h.pending_files().is_empty());
        assert!(h.posts(1).is_empty());
    }

    #[tokio::test]
    async fn a_grave_data_loss_question_is_never_left_out() {
        let h = Harness::new(&Plan { max: 1, ..PLAN });
        let data_question = r#"{"file":"data.rs","line":1,"question":"Is stored data lost?","harm":"data","ask":"database"}"#;
        h.says("chk-a", "REV A", Says::Report(checker("", data_question)));
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(1, "no_problem")),
        );
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews(),
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned()),
                ("REV DB".to_owned(), "spec-b".to_owned()),
            ]
        );
        assert_eq!(h.world().specialists_max, 1);
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn an_unavailable_role_is_recovered_after_restart_without_repeating_completed_ones() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        let head = h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
        assert!(h.posts(1).is_empty());
        assert_eq!(h.reviews().len(), 4);
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        assert_eq!(h.pending_value(&pending[0])["head"], json!(head));

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert!(h.pending_files().is_empty());
        let count = |seat: &str| {
            h.reviews()
                .iter()
                .filter(|(called, _)| called == seat)
                .count()
        };
        assert_eq!((count("REV A"), count("REV DB")), (1, 2));
        assert_eq!((count("REV SEC"), count("REV API")), (1, 1));
    }

    #[tokio::test]
    async fn daily_limit_blocks_resume_until_the_quota_resets() {
        let h = Harness::new(&Plan {
            max: 2,
            per_day: 4,
            ..PLAN
        });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.contains("daily limit"), "{:?}", h.mark(1));
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);
        assert!(h.posts(1).is_empty());

        h.age_log(25);
        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 5);
        assert_eq!(h.reviews()[4], ("REV DB".to_owned(), "spec-b".to_owned()));
        assert!(h.pending_files().is_empty());
        let log = h.sessions_log();
        let last_start = log
            .iter()
            .rev()
            .find(|line| line["event"] == "start")
            .unwrap();
        assert_eq!(last_start["checker"], false);
        let last_end = log
            .iter()
            .rev()
            .find(|line| line["event"] == "end")
            .unwrap();
        assert_eq!(last_end["specialists"], 1);
    }

    #[tokio::test]
    async fn stop_keeps_unfinished_evidence_until_it_is_removed() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let stop = h.dir.join("desk/STOP");
        std::fs::write(&stop, "").unwrap();
        let mut restarted = h.shift();
        assert_eq!(
            h.round(&mut restarted).await.unwrap_err(),
            "the STOP file is there"
        );
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);
        std::fs::remove_file(&stop).unwrap();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV DB")
                .count(),
            2
        );
        assert_eq!(h.reviews().len(), 5);
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn a_changed_head_never_reuses_unfinished_evidence() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        let old_head = h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);

        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let new_head = h.commit(
            1,
            &[
                ("auth.rs", b"let x = 2;\n"),
                ("m.sql", b"select 2;\n"),
                ("api.proto", b"syntax = \"proto3\";\n"),
            ],
        );
        assert_ne!(old_head, new_head);
        h.edit(|state| {
            let pr = state["prs"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|pr| pr["number"] == 1)
                .unwrap();
            pr["head"] = json!(new_head);
            pr["committed"] = json!(Timestamp::now().to_string());
            pr["status"] = Value::Null;
        });
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let count = |seat: &str| {
            h.reviews()
                .iter()
                .filter(|(called, _)| called == seat)
                .count()
        };
        assert_eq!(
            (
                count("REV A"),
                count("REV SEC"),
                count("REV DB"),
                count("REV API")
            ),
            (2, 2, 2, 2)
        );
        assert!(h.pending_files().is_empty());
        assert!(
            h.history().iter().any(|item| {
                item["head"] == json!(old_head)
                    || item["coverage"]["pending"]["head"] == json!(old_head)
            }),
            "old unfinished evidence is preserved in history"
        );
    }

    #[tokio::test]
    async fn a_changed_policy_never_reuses_unfinished_evidence() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 4);
        let old_pending = h.pending_files();
        assert_eq!(old_pending.len(), 1);
        let old_policy = h.pending_value(&old_pending[0])["policy"].clone();

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let settings_path = h.dir.join("settings.yml");
        let text = std::fs::read_to_string(&settings_path).unwrap();
        std::fs::write(
            &settings_path,
            text.replace("reason: auth", "reason: auth changed"),
        )
        .unwrap();
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 8);
        assert!(h.pending_files().is_empty());
        assert!(
            h.history().iter().any(|item| {
                item["policy"] == old_policy || item["coverage"]["pending"]["policy"] == old_policy
            }),
            "old policy evidence is preserved in history"
        );
    }

    #[tokio::test]
    async fn a_confirmed_blocker_survives_recovery_of_a_missing_role() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert!(h.mark(1).1.ends_with(AGAIN));
        assert_eq!(h.posts(1).len(), 1);
        assert!(h.posts(1)[0].contains("Anybody reads it"));
        assert!(h.posts(1)[0].contains("REV DB"));
        assert_eq!(h.pending_files().len(), 1);
        assert_eq!(h.reviews().len(), 4);

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.posts(1).len(), 2);
        assert!(h.posts(1)[1].contains("Anybody reads it"));
        assert!(!h.posts(1)[1].contains("REV DB"));
        assert_eq!(h.reviews().len(), 5);
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV DB")
                .count(),
            2
        );
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn invalid_unfinished_evidence_is_not_overwritten_as_absent() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 4);
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        let bad = b"not a saved review".to_vec();
        std::fs::write(&pending[0], &bad).unwrap();

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(std::fs::read(&pending[0]).unwrap(), bad);
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
    }

    #[tokio::test]
    async fn inconsistent_saved_coverage_is_not_reused_or_overwritten() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        let mut saved = h.pending_value(&pending[0]);
        // The completed Security seat used company b; a same-company
        // substitution for checker company a is not acceptable evidence.
        saved["seats"][0]["model"]["company"] = json!("a");
        h.edit_pending(&pending[0], |pending| *pending = saved);
        let bad = std::fs::read(&pending[0]).unwrap();

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(std::fs::read(&pending[0]).unwrap(), bad);
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
    }

    #[tokio::test]
    async fn a_changed_head_or_base_before_publication_is_not_published() {
        for change_base in [false, true] {
            let h = Harness::new(&PLAN);
            h.world().slow.insert("chk-a".to_owned(), 100);
            h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
            let mut shift = h.shift();
            h.start(&mut shift).await.unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while h.reviews().is_empty() && std::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!h.reviews().is_empty());
            h.edit(|state| {
                let pr = &mut state["prs"][0];
                if change_base {
                    pr["base"] = json!("c".repeat(40));
                } else {
                    pr["head"] = json!("c".repeat(40));
                    pr["status"] = Value::Null;
                }
            });
            Harness::drain(&mut shift).await;
            assert!(h.posts(1).is_empty(), "base={change_base}");
            assert!(
                !matches!(h.mark(1).0.as_str(), "SUCCESS" | "FAILURE"),
                "base={change_base}: {:?}",
                h.mark(1)
            );
            assert_eq!(h.pending_files().len(), 1, "base={change_base}");
        }
    }

    #[tokio::test]
    async fn stop_between_batches_keeps_missing_roles_and_evidence() {
        let h = Harness::new(&Plan { max: 1, ..PLAN });
        let stop = h.dir.join("desk/STOP");
        h.world().stop_after = Some((stop.clone(), 1));
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
        assert!(h.posts(1).is_empty());
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        let saved = h.pending_value(&pending[0]);
        let states: Vec<&str> = saved["consultations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|consultation| {
                if consultation["report"].get("Ok").is_some() {
                    "ok"
                } else {
                    "missing"
                }
            })
            .collect();
        assert_eq!(states, ["ok", "missing", "missing"]);

        std::fs::remove_file(&stop).unwrap();
        h.age_mark(1, 2);
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn resumed_missing_consultation_is_not_abandoned_at_the_retry_limit() {
        let h = Harness::new(&Plan { max: 1, ..PLAN });
        h.says("spec-b", "REV SEC", Says::Lost);
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN));
        assert_eq!(h.pending_files().len(), 1);

        for _ in 0..2 {
            h.age_mark(1, 2);
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.mark(1).0, "ERROR");
            assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
            assert_eq!(h.pending_files().len(), 1);
        }
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            3
        );

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV SEC",
            Says::Report(specialist(0, "no_problem")),
        );
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV A")
                .count(),
            1
        );
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            4
        );
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn resume_validates_completed_seats_while_their_model_rests() {
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: chk-a}]",
            specialists: "[{company: b, provider: claude, model: spec-b}, {company: c, provider: claude, model: spec-c}]",
            max: 2,
            per_day: 100,
        });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.says("spec-c", "REV DB", Says::Lost);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN));
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        h.says(
            "spec-c",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV DB")
                .count(),
            3
        );
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV API")
                .count(),
            1
        );
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn session_exhaustion_between_batches_keeps_evidence_and_recovers() {
        let h = Harness::new(&Plan {
            max: 2,
            per_day: 3,
            ..PLAN
        });
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
        assert!(h.posts(1).is_empty());
        assert_eq!(
            h.reviews(),
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned()),
                ("REV DB".to_owned(), "spec-b".to_owned()),
            ]
        );
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        h.age_log(25);
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.reviews()[3], ("REV API".to_owned(), "spec-b".to_owned()));
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn fresh_checker_retry_limit_does_not_strand_missing_role_after_third_attempt() {
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: chk-a}]",
            specialists: "[{company: b, provider: claude, model: spec-b}]",
            max: 2,
            per_day: 100,
        });
        h.says("chk-a", "REV A", Says::Lost);
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        for _ in 0..2 {
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.mark(1).0, "ERROR");
            assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
            assert!(h.pending_files().is_empty());
            h.age_mark(1, 2);
        }
        // The third fresh checker succeeds but leaves a specialist missing.
        // It must still be retried after the hour rather than dead-ending.
        h.world()
            .says
            .remove(&("chk-a".to_owned(), "REV A".to_owned()));
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(AGAIN), "{:?}", h.mark(1));
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert!(h.pending_files().is_empty());
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV A")
                .count(),
            3
        );
    }

    #[tokio::test]
    async fn lost_create_acknowledgement_holds_slot_then_reconciles_without_reasking() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().lose_create_ack = vec!["REV SEC".to_owned(), "REV DB".to_owned()];
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert_eq!(h.world().specialists_max, 2);
        assert_eq!(h.reviews().len(), 3);
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 4);
        assert!(h.pending_files().is_empty());
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV DB")
                .count(),
            1
        );
        assert!(h.world().specialists_max <= 2);
    }

    #[tokio::test]
    async fn stop_exit_zero_with_active_session_holds_capacity() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().reject_options = vec!["REV SEC".to_owned(), "REV DB".to_owned()];
        h.world().stop_ignored = vec!["REV SEC".to_owned(), "REV DB".to_owned()];
        h.world().slow.insert("spec-b".to_owned(), 1_000);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let world = h.world();
        let peak = world.specialists_max;
        let active = world.specialists_active;
        let stop_calls = world
            .ran
            .iter()
            .filter(|call| call.contains("agent stop"))
            .count();
        drop(world);
        assert_eq!(h.mark(1).0, "ERROR");
        assert_eq!(active, 2);
        assert!(peak <= 2, "{peak}");
        assert!(stop_calls >= 2, "{stop_calls}");
        assert_eq!(h.reviews().len(), 3);
        assert_eq!(h.pending_files().len(), 1);
    }

    #[tokio::test]
    async fn restart_after_accepted_launches_recovers_reports_without_repeating_agents() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().slow.insert("spec-b".to_owned(), 1000);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let acks = std::fs::read_to_string(h.dir.join("desk/launches.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter(|line| line.contains("\"event\":\"launch_ack\""))
                .count();
            if acks >= 3 && h.pending_files().len() == 1 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "launches were not accepted in time"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        shift.jobs.abort_all();
        Harness::drain(&mut shift).await;
        {
            let mut world = h.world();
            for agent in &mut world.agents {
                agent.running = 0;
            }
        }
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV DB")
                .count(),
            1
        );
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn stale_title_or_body_is_not_published_green() {
        for field in ["title", "body"] {
            let h = Harness::new(&Plan { max: 2, ..PLAN });
            h.world().slow.insert("chk-a".to_owned(), 100);
            h.pr(1, &three_roles());
            let mut shift = h.shift();
            h.start(&mut shift).await.unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while h.reviews().is_empty() && std::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(!h.reviews().is_empty());
            h.edit(|state| {
                state["prs"][0][field] = json!("Changed while reviewing");
            });
            Harness::drain(&mut shift).await;
            assert_ne!(h.mark(1).0, "SUCCESS", "{field}: {:?}", h.mark(1));
            assert!(h.posts(1).is_empty(), "{field}");
            assert_eq!(h.pending_files().len(), 1, "{field}");
        }
    }

    #[tokio::test]
    async fn changed_base_does_not_restore_a_head_only_success_post() {
        for changed_base in [false, true] {
            let h = Harness::new(&Plan { max: 3, ..PLAN });
            let suggestion = r#"{"blocking":[],"questions":[],"suggestions":[{"file":"auth.rs","line":1,"text":"Consider a helper","harm":"none","claimed_solved":false}],"unread":[]}"#;
            h.says("chk-a", "REV A", Says::Report(suggestion.to_owned()));
            h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
            h.edit(|state| {
                state["fail_status"] = json!(["Passed", "Not reviewed"]);
            });
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.posts(1).len(), 1);
            let first_sessions = h.reviews().len();
            assert_eq!(
                h.mark(1),
                ("PENDING".to_owned(), "Being reviewed".to_owned())
            );
            h.edit(|state| {
                state["fail_status"] = json!([]);
                if changed_base {
                    state["prs"][0]["base"] = json!("c".repeat(40));
                }
            });
            if changed_base {
                h.says("chk-a", "REV A", Says::Refuse);
                h.says("chk-b", "REV A", Says::Refuse);
            }
            let mut restarted = h.shift();
            h.round(&mut restarted).await.unwrap();
            if changed_base {
                assert_ne!(h.mark(1).0, "SUCCESS");
                assert_eq!(h.posts(1).len(), 1);
            } else {
                assert_eq!(h.mark(1).0, "SUCCESS");
                assert_eq!(h.reviews().len(), first_sessions);
                assert_eq!(h.posts(1).len(), 1);
            }
        }
    }

    #[tokio::test]
    async fn stop_before_fallback_never_launches_fallback() {
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: chk-a}]",
            specialists: "[{company: b, provider: claude, model: spec-b}, {company: c, provider: claude, model: spec-c}]",
            max: 2,
            per_day: 100,
        });
        let stop = h.dir.join("desk/STOP");
        h.world().stop_after = Some((stop, 1));
        h.says("spec-b", "REV SEC", Says::Lost);
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.reviews(),
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned())
            ]
        );
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.pending_files().len(), 1);
    }

    #[tokio::test]
    async fn changed_title_or_body_does_not_restore_the_old_post() {
        for field in ["title", "body"] {
            let h = Harness::new(&Plan { max: 3, ..PLAN });
            let suggestion = r#"{"blocking":[],"questions":[],"suggestions":[{"file":"auth.rs","line":1,"text":"Consider a helper","harm":"none","claimed_solved":false}],"unread":[]}"#;
            h.says("chk-a", "REV A", Says::Report(suggestion.to_owned()));
            h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
            h.edit(|state| {
                state["fail_status"] = json!(["Passed", "Not reviewed"]);
            });
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.posts(1).len(), 1, "{field}");
            let first_sessions = h.reviews().len();
            assert_eq!(
                h.mark(1),
                ("PENDING".to_owned(), "Being reviewed".to_owned()),
                "{field}"
            );
            h.edit(|state| {
                state["fail_status"] = json!([]);
                state["prs"][0][field] = json!("Changed while reviewing");
            });
            let mut restarted = h.shift();
            h.round(&mut restarted).await.unwrap();
            assert_eq!(h.mark(1).0, "SUCCESS", "{field}");
            assert!(h.reviews().len() > first_sessions, "{field}");
            assert_eq!(h.posts(1).len(), 2, "{field}");
            h.round(&mut restarted).await.unwrap();
            assert_eq!(h.posts(1).len(), 2, "{field}");
        }
    }

    #[tokio::test]
    async fn stopping_during_room_preparation_never_starts_a_checker() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let gate = Arc::new(tokio::sync::Notify::new());
        h.world().create_gate = Some(Arc::clone(&gate));
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let waiting = h
                .world()
                .rooms
                .iter()
                .any(|(_, _, folder)| !folder.contains("/probe/"));
            if waiting {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "room was not started");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let stop = h.dir.join("desk/STOP");
        std::fs::write(&stop, "").unwrap();
        {
            let mut world = h.world();
            world.create_release = true;
        }
        gate.notify_waiters();
        Harness::drain(&mut shift).await;
        assert!(h.reviews().is_empty(), "{:?}", h.reviews());
        assert_ne!(h.mark(1).0, "SUCCESS");
    }

    #[tokio::test]
    async fn stop_at_create_writer_after_wait_records_an_unsent_reservation() {
        let h = Harness::new(&Plan {
            max: 2,
            per_day: 1,
            ..PLAN
        });
        let gate = Arc::new(tokio::sync::Notify::new());
        {
            let mut world = h.world();
            world.create_gate = Some(Arc::clone(&gate));
            world.create_gate_agents_only = true;
        }
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let ledger_path = h.dir.join("desk/launches.jsonl");
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let ledger = std::fs::read_to_string(&ledger_path).unwrap_or_default();
            if ledger.contains("\"event\":\"launch\"") {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the launch was not reserved in time"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let stop = h.dir.join("desk/STOP");
        std::fs::write(&stop, "").unwrap();
        {
            let mut world = h.world();
            world.create_release = true;
        }
        gate.notify_waiters();
        Harness::drain(&mut shift).await;
        assert!(h.reviews().is_empty(), "{:?}", h.reviews());
        let ledger = std::fs::read_to_string(&ledger_path).unwrap();
        assert_eq!(
            ledger
                .lines()
                .filter(|line| line.contains("\"event\":\"launch\""))
                .count(),
            1
        );
        assert!(
            ledger
                .lines()
                .any(|line| line.contains("\"event\":\"launch_end\"")
                    && line.contains("\"status\":\"unsent\"")),
            "{ledger}"
        );

        std::fs::remove_file(&stop).unwrap();
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        let reviews = h.reviews();
        assert_eq!(reviews.len(), 1, "{reviews:?}");
        assert_eq!(reviews[0].0, "REV A");
        assert_eq!(
            std::fs::read_to_string(&ledger_path)
                .unwrap()
                .lines()
                .filter(|line| line.contains("\"event\":\"launch\""))
                .count(),
            2,
            "the unsent reservation did not consume the daily allowance"
        );
    }

    #[tokio::test]
    async fn simultaneous_jobs_share_one_atomic_daily_budget() {
        let h = Harness::new(&Plan {
            max: 2,
            per_day: 1,
            ..PLAN
        });
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.pr(2, &[("auth.rs", b"let x = 2;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        assert!(
            h.mark(1).1.contains("daily limit") || h.mark(2).1.contains("daily limit"),
            "{:?} {:?}",
            h.mark(1),
            h.mark(2)
        );
    }

    #[tokio::test]
    async fn fallback_launches_are_charged_before_they_spend() {
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: chk-a}]",
            specialists: "[{company: b, provider: claude, model: spec-b}, {company: c, provider: claude, model: spec-c}]",
            max: 1,
            per_day: 2,
        });
        h.says("spec-b", "REV SEC", Says::Refuse);
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.mark(1).0, "ERROR");
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        h.age_log(25);
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 3);
        assert_eq!(h.reviews()[2], ("REV SEC".to_owned(), "spec-c".to_owned()));
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn removed_checkpoint_holds_without_replaying_work() {
        let h = Harness::new(&Plan {
            max: 2,
            per_day: 3,
            ..PLAN
        });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 3);
        let saved = h.pending_files();
        assert_eq!(saved.len(), 1);
        let proof_files = std::fs::read_dir(h.dir.join("desk/evidence"))
            .unwrap()
            .count();
        assert!(proof_files > 0);
        h.edit_record(1, |record| record["coverage"] = Value::Null);
        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let path = h.dir.join("settings.yml");
        let current = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            current.replace("sessions_per_day: 3", "sessions_per_day: 7"),
        )
        .unwrap();
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 3);
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert!(h.pending_files().is_empty());
        assert_eq!(
            std::fs::read_dir(h.dir.join("desk/evidence"))
                .unwrap()
                .count(),
            proof_files,
            "the immutable proof is retained"
        );
    }

    #[tokio::test]
    async fn unfinished_answer_charges_survive_a_removed_end_log() {
        let h = Harness::new(&Plan {
            max: 1,
            per_day: 2,
            ..PLAN
        });
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.pending_files().len(), 1);
        let events = h.sessions_log();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["event"], "start");
        std::fs::write(h.dir.join("desk/reviews.jsonl"), format!("{}\n", events[0])).unwrap();
        h.edit(|state| {
            state["prs"][0]["status"]["state"] = json!("PENDING");
            state["prs"][0]["status"]["description"] = json!("Being reviewed");
        });
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert!(h.mark(1).1.contains("daily limit"), "{:?}", h.mark(1));
    }

    #[tokio::test]
    async fn copied_completed_session_is_not_reused_or_overwritten() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        let mut saved = h.pending_value(&pending[0]);
        saved["consultations"][2] = saved["consultations"][0].clone();
        saved["seats"][2] = saved["seats"][0].clone();
        saved["receipts"][2] = saved["receipts"][0].clone();
        h.edit_pending(&pending[0], |pending| *pending = saved);
        let bad = std::fs::read(&pending[0]).unwrap();
        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(std::fs::read(&pending[0]).unwrap(), bad);
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.mark(1).0, "ERROR");
        assert_ne!(h.mark(1).0, "SUCCESS");
    }

    #[tokio::test]
    async fn new_order_after_an_accepted_post_runs_once_without_reposting() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.edit(|state| state["fail_status"] = json!(["Changes needed", "Not reviewed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(1),
            ("PENDING".to_owned(), "Being reviewed".to_owned())
        );
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.posts(1).len(), 1);

        h.order_review(1);
        h.edit(|state| state["fail_status"] = json!([]));
        h.says(
            "spec-b",
            "REV SEC",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.posts(1).len(), 1, "the accepted post was not repeated");
        assert_eq!(h.reviews().len(), 4, "the newer order ran once");
        assert_eq!(h.mark(1).0, "SUCCESS");
    }

    #[tokio::test]
    async fn inconsistent_publication_state_cannot_restore_green() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        h.edit(|state| state["fail_status"] = json!(["Not reviewed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "PENDING");
        assert_eq!(h.posts(1).len(), 0);
        assert_eq!(h.reviews().len(), 4);
        let record = h.record(1);
        assert_eq!(record["publication"]["mark_set"], false);
        assert_eq!(record["publication"]["last"]["state"], "error");
        h.edit_record(1, |record| {
            record["publication"]["last"]["state"] = json!("success");
        });
        h.edit(|state| state["fail_status"] = json!([]));

        h.round(&mut h.shift()).await.unwrap();
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);
    }

    #[tokio::test]
    async fn policy_change_during_review_is_not_published_as_current_green() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().slow.insert("chk-a".to_owned(), 100);
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while h.reviews().is_empty() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!h.reviews().is_empty());
        let settings = h.dir.join("settings.yml");
        let text = std::fs::read_to_string(&settings).unwrap();
        std::fs::write(
            &settings,
            text.replace(
                "  - {specialist: contracts, reason: api, path: '\\.proto$'}",
                "  - {specialist: contracts, reason: api, path: '\\.proto$'}\n  - {specialist: contracts, reason: api, path: 'auth'}",
            ),
        )
        .unwrap();
        Harness::drain(&mut shift).await;
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert!(h.posts(1).is_empty());
        assert_eq!(h.reviews().len(), 2);
        // Simulate an older terminal mark that would otherwise suppress the
        // current policy scope. The verified supersession must still admit it.
        h.edit(|state| {
            state["prs"][0]["status"]["state"] = json!("SUCCESS");
            state["prs"][0]["status"]["description"] = json!("Passed");
        });

        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 5);
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV API")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn missing_role_recovers_without_a_paired_checker() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);

        h.world().probe_fail = vec!["chk-a".to_owned(), "chk-b".to_owned()];
        h.edit(|state| {
            state["prs"][0]["status"]["state"] = json!("PENDING");
            state["prs"][0]["status"]["description"] = json!("Being reviewed");
            state["fail_status"] = json!(["Being reviewed"]);
        });
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 5);
        assert_eq!(h.reviews()[4], ("REV DB".to_owned(), "spec-b".to_owned()));
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn publication_failures_do_not_block_missing_role_recovery_or_blocker() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        h.edit(|state| state["fail_status"] = json!(["Being reviewed"]));
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.edit(|state| state["fail_status"] = json!(["Changes needed"]));
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 5);
        assert_eq!(h.pending_files().len(), 1);
        assert_eq!(h.posts(1).len(), 2);
        assert!(h.posts(1)[1].contains("Anybody reads it"));
        assert!(!h.posts(1)[1].contains("REV DB"));
        assert_eq!(h.mark(1).0, "FAILURE");

        h.edit(|state| state["fail_status"] = json!([]));
        h.age_mark(1, 2);
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert!(h.pending_files().is_empty());
        assert_eq!(h.posts(1).len(), 2);
        assert_eq!(h.reviews().len(), 5);
    }

    #[tokio::test]
    async fn uncertain_post_is_not_resent_and_reconciles_by_marker() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        let head = h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.edit(|state| state["fail_post"] = json!(true));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.posts(1).len(), 0);
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.gh_state()["review_posts"], 1);
        assert_eq!(h.mark(1).0, "PENDING");

        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.gh_state()["review_posts"], 1, "the post was not resent");
        assert_eq!(h.posts(1).len(), 0);
        assert_eq!(h.reviews().len(), 2);

        let record = h.record(1);
        let marker = record["publication"]["last"]["marker"]
            .as_str()
            .unwrap()
            .to_owned();
        let body = format!("delayed post\n\n{marker}\n\n<!-- kontor-pr-desk {head} changes -->");
        h.edit(|state| {
            state["fail_post"] = json!(false);
            state["prs"][0]["reviews"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "body": body,
                    "createdAt": Timestamp::now().to_string(),
                    "authorAssociation": "MEMBER",
                    "viewerDidAuthor": true,
                    "author": {"login": "desk"},
                }));
        });
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(h.gh_state()["review_posts"], 1);
        assert_eq!(h.reviews().len(), 2);
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn uncertain_blocker_post_still_resumes_the_missing_role() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        h.edit(|state| state["fail_post"] = json!(true));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.posts(1).len(), 0);
        assert_eq!(h.reviews().len(), 4);
        let record = h.record(1);
        let marker = record["publication"]["last"]["marker"]
            .as_str()
            .unwrap()
            .to_owned();
        let head = record["publication"]["head"].as_str().unwrap().to_owned();

        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.edit(|state| state["fail_post"] = json!(false));
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 5);
        assert_eq!(h.reviews()[4].0, "REV DB");
        assert!(!h.pending_files().is_empty());

        let body = format!("delayed post\n\n{marker}\n\n<!-- kontor-pr-desk {head} changes -->");
        h.edit(|state| {
            state["prs"][0]["reviews"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "body": body,
                    "createdAt": Timestamp::now().to_string(),
                    "authorAssociation": "MEMBER",
                    "viewerDidAuthor": true,
                    "author": {"login": "desk"}
                }));
        });
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.posts(1).len(), 2);
    }

    #[tokio::test]
    async fn checker_only_status_failure_retains_its_checkpoint() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.pr(1, &[("README", b"changed\n")]);
        h.edit(|state| state["fail_status"] = json!(["Passed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "PENDING");
        assert!(!h.pending_files().is_empty());

        h.edit(|state| state["fail_status"] = json!([]));
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert!(h.pending_files().is_empty());
        assert_eq!(h.reviews().len(), 1);
    }

    #[tokio::test]
    async fn green_restore_needs_current_fixed_rule_coverage() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.edit(|state| state["fail_status"] = json!(["Passed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "PENDING");
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        let mut saved = h.pending_value(&pending[0]);
        saved["risks"] = json!([]);
        saved["consultations"] = json!([]);
        saved["seats"] = json!([]);
        saved["receipts"] = json!([]);
        h.edit_pending(&pending[0], |pending| *pending = saved);

        h.edit(|state| state["fail_status"] = json!([]));
        let reviews = h.reviews().len();
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), reviews);
    }

    #[tokio::test]
    async fn a_missing_owner_record_holds_while_launch_ledger_entries_remain() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().lose_create_ack = vec!["REV SEC".to_owned(), "REV DB".to_owned()];
        h.pr(1, &three_roles());
        h.round(&mut h.shift()).await.unwrap();
        let reviews = h.reviews().len();
        assert_eq!(reviews, 3);
        assert_eq!(h.pending_files().len(), 1);
        assert!(h.record_path(1).exists());

        std::fs::remove_file(h.record_path(1)).unwrap();
        h.age_mark(1, 2);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), reviews);
        assert_ne!(h.mark(1).0, "SUCCESS");
        let held = h.overview()["held"]["name#1"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(held.contains("ownership record is missing"), "{held}");

        let ledger_path = h.dir.join("desk/launches.jsonl");
        let legacy: Vec<String> = std::fs::read_to_string(&ledger_path)
            .unwrap()
            .lines()
            .map(|line| {
                let mut value: Value = serde_json::from_str(line).unwrap();
                if value["event"] == "launch" {
                    value.as_object_mut().unwrap().remove("attempt");
                }
                value.to_string()
            })
            .collect();
        std::fs::write(&ledger_path, format!("{}\n", legacy.join("\n"))).unwrap();
        h.age_mark(1, 2);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), reviews);
        let held = h.overview()["held"]["name#1"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(held.contains("ownership record is missing"), "{held}");
    }

    #[tokio::test]
    async fn a_refused_no_checker_retry_status_admits_a_fresh_checker() {
        let h = Harness::new(&Plan {
            checkers: "[{company: a, provider: claude, model: chk-a}]",
            specialists: "[{company: b, provider: claude, model: spec-b}]",
            max: 2,
            per_day: 100,
        });
        h.says("chk-a", "REV A", Says::Refuse);
        h.pr(1, &[("README", b"changed\n")]);
        h.edit(|state| state["fail_status"] = json!(["Not reviewed"]));
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        assert_eq!(h.mark(1).0, "PENDING");
        let record = h.record(1);
        assert_eq!(record["publication"]["mark_set"], json!(false));
        assert_eq!(record["publication"]["last"]["state"], json!("error"));
        assert_eq!(
            record["publication"]["statuses"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["receipt"],
            json!("refused")
        );

        h.edit(|state| state["fail_status"] = json!([]));
        h.world()
            .says
            .remove(&("chk-a".to_owned(), "REV A".to_owned()));
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews().len(),
            2,
            "one fresh checker runs after recovery"
        );
        assert!(h.pending_files().is_empty());
        assert!(h.record(1)["publication"].is_null());
        assert!(h.record(1)["last_terminal"].is_object());
    }

    #[tokio::test]
    async fn an_admitted_order_survives_pr_body_drift() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.pr(1, &[("README", b"changed\n")]);
        let mut first = h.shift();
        h.round(&mut first).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 1);

        h.order_review(1);
        h.world().slow.insert("chk-a".to_owned(), 100);
        let mut second = h.shift();
        h.start(&mut second).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while h.reviews().len() < 2 {
            assert!(
                std::time::Instant::now() < deadline,
                "the ordered review did not start"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        h.edit(|state| state["prs"][0]["body"] = json!("Changed while reviewing"));
        Harness::drain(&mut second).await;
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 2);
        let old_evidence = h.pending_files();
        assert_eq!(old_evidence.len(), 1, "stale evidence stays retained");
        let old_pending = h.pending_value(&old_evidence[0]);

        h.world().slow.remove("chk-a");
        let mut third = h.shift();
        h.round(&mut third).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews().len(),
            3,
            "the admitted order moved to the new review inputs"
        );
        assert!(h.pending_files().is_empty());
        assert!(
            h.history().iter().any(|item| {
                item["head"] == old_pending["head"]
                    && item["body"] == old_pending["body"]
                    && item["attempt"] == old_pending["attempt"]
            }),
            "stale evidence is preserved in history"
        );
        let mut fourth = h.shift();
        h.round(&mut fourth).await.unwrap();
        assert_eq!(h.reviews().len(), 3, "the covered order does not run again");
    }

    #[tokio::test]
    async fn checkpointed_answer_survives_readback_outage_and_ledger_reconciles() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.pending_files().len(), 1);
        let folder = h.dir.join("desk");
        let sec_id = h
            .world()
            .agents
            .iter()
            .find(|agent| agent.seat == "REV SEC" && !agent.cwd.contains("/probe/"))
            .unwrap()
            .id
            .clone();
        let ledger = folder.join("launches.jsonl");
        let data = std::fs::read_to_string(&ledger).unwrap();
        let mut interrupted = String::new();
        for line in data.lines() {
            let item: Value = serde_json::from_str(line).unwrap();
            if item["event"] == "launch_end"
                && item["status"] == "consumed"
                && item["id"] == sec_id.as_str()
            {
                continue;
            }
            interrupted.push_str(line);
            interrupted.push('\n');
        }
        std::fs::write(&ledger, interrupted).unwrap();
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == sec_id)
            .unwrap()
            .lost = true;
        h.age_mark(1, 2);
        h.round(&mut h.shift()).await.unwrap();
        let files = h.pending_files();
        assert_eq!(files.len(), 1, "finished review evidence was erased");
        assert!(
            std::fs::read_to_string(&files[0])
                .unwrap()
                .contains("Anybody reads it")
        );
        let state = launch::state(&folder, &sec_id).unwrap().unwrap();
        assert_eq!(
            state.end.map(|end| end.status),
            Some(launch::EndStatus::Consumed),
            "the exact checkpoint receipt must settle its launch without session readback"
        );
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == sec_id)
            .unwrap()
            .lost = false;
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        for _ in 0..3 {
            h.age_mark(1, 2);
            h.round(&mut h.shift()).await.unwrap();
        }
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert!(h.pending_files().is_empty());
        assert!(h.posts(1).last().unwrap().contains("Anybody reads it"));
    }

    #[tokio::test]
    async fn untrusted_checkpoint_or_launch_identity_holds_without_erasing_evidence() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        let reviews = h.reviews().len();
        let folder = h.dir.join("desk");
        let sec_id = h
            .world()
            .agents
            .iter()
            .find(|agent| agent.seat == "REV SEC" && !agent.cwd.contains("/probe/"))
            .unwrap()
            .id
            .clone();
        let ledger = folder.join("launches.jsonl");
        let data = std::fs::read_to_string(&ledger).unwrap();
        let mut interrupted = String::new();
        for line in data.lines() {
            let item: Value = serde_json::from_str(line).unwrap();
            if item["event"] == "launch_end"
                && item["status"] == "consumed"
                && item["id"] == sec_id.as_str()
            {
                continue;
            }
            interrupted.push_str(line);
            interrupted.push('\n');
        }
        std::fs::write(&ledger, &interrupted).unwrap();
        let pending_path = h.pending_files()[0].clone();
        let original = std::fs::read_to_string(&pending_path).unwrap();
        let mut tampered = h.pending_value(&pending_path);
        tampered["receipts"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|receipt| receipt.is_string())
            .unwrap()
            .clone_from(&json!("tampered"));
        h.edit_pending(&pending_path, |pending| *pending = tampered);
        let tampered_bytes = std::fs::read_to_string(&pending_path).unwrap();
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == sec_id)
            .unwrap()
            .lost = true;
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), reviews);
        assert_eq!(
            std::fs::read_to_string(&pending_path).unwrap(),
            tampered_bytes,
            "the held checkpoint was rewritten"
        );
        assert_eq!(
            launch::state(&folder, &sec_id)
                .unwrap()
                .unwrap()
                .end
                .map(|end| end.status),
            Some(launch::EndStatus::Ok),
            "a tampered receipt must not confirm the launch"
        );
        std::fs::write(&pending_path, &original).unwrap();
        let mut wrong_ledger = String::new();
        for line in interrupted.lines() {
            let mut item: Value = serde_json::from_str(line).unwrap();
            if item["event"] == "launch" && item["id"] == sec_id.as_str() {
                item["model"]["model"] = json!("another-model");
            }
            wrong_ledger.push_str(&item.to_string());
            wrong_ledger.push('\n');
        }
        std::fs::write(&ledger, &wrong_ledger).unwrap();
        h.age_mark(1, 2);
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), reviews);
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&pending_path).unwrap()).unwrap();
        let original_value: Value = serde_json::from_str(&original).unwrap();
        assert_eq!(
            saved["coverage"], original_value["coverage"],
            "unmatched launch identity erased the completed answer"
        );
        assert_eq!(
            saved["attempt"]["attempt"], original_value["attempt"]["attempt"],
            "the attempt identity is preserved"
        );
        assert_eq!(
            saved["publication"], original_value["publication"],
            "the publication evidence is preserved"
        );
        assert_eq!(
            launch::state(&folder, &sec_id)
                .unwrap()
                .unwrap()
                .end
                .map(|end| end.status),
            Some(launch::EndStatus::Ok),
            "an untrusted launch identity must not consume the launch"
        );
        std::fs::write(&ledger, &interrupted).unwrap();
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == sec_id)
            .unwrap()
            .lost = false;
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        for _ in 0..3 {
            h.age_mark(1, 2);
            h.round(&mut restarted).await.unwrap();
        }
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert!(h.pending_files().is_empty());
        assert!(h.posts(1).last().unwrap().contains("Anybody reads it"));
    }

    #[tokio::test]
    async fn exact_old_head_status_reconciles_when_available_and_holds_while_unavailable() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let old_head = h.pr(1, &[("README", b"old\n")]);
        h.edit(|state| state["lose_success_ack"] = json!(true));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        let history = h.gh_state()["statuses_by_head"][old_head.as_str()].clone();
        let entries = history.as_array().unwrap();
        assert!(!entries.is_empty());
        assert!(entries.iter().all(|entry| {
            entry["target_url"]
                .as_str()
                .is_some_and(|url| url.contains("#kontor-review-attempt-"))
        }));
        assert!(entries.iter().any(|entry| entry["state"] == "success"));
        let folder = h.dir.join("desk");
        let record = h.record(1);
        let last_dispatch = record["publication"]["statuses"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(last_dispatch["receipt"], "attempted");
        assert!(
            last_dispatch["target_url"]
                .as_str()
                .is_some_and(|url| url.contains("#kontor-review-attempt-"))
        );
        let new_head = h.commit(1, &[("README", b"new\n")]);
        h.edit(|state| {
            let pr = state["prs"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|pr| pr["number"] == 1)
                .unwrap();
            pr["head"] = json!(new_head);
            pr["committed"] = json!(Timestamp::now().to_string());
            pr["status"] = Value::Null;
        });
        h.order_review(1);
        h.pr(2, &[("lib.rs", b"pub fn independent() {}\n")]);
        h.edit(|state| {
            state["lose_success_ack"] = json!(false);
            state["fail_status_read"] = json!(true);
        });
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(2).0,
            "SUCCESS",
            "an unrelated review still finishes while the old head is unreadable"
        );
        assert_eq!(h.reviews().len(), 2);
        assert!(
            h.overview()["held"]["name#1"]["reason"]
                .as_str()
                .unwrap_or_default()
                .contains("result mark")
        );
        h.edit(|state| state["fail_status_read"] = json!(false));
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 3, "the new head runs exactly once");
        let pr = room::PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A change".to_owned(),
            body: "B".to_owned(),
            base: h.base.clone(),
            head: new_head,
        };
        assert_eq!(
            publication::load_orders(&folder, &pr)
                .unwrap()
                .unwrap()
                .consumed,
            ["comment-1-0".to_owned()]
        );
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 3);
    }

    #[tokio::test]
    async fn status_provenance_rejects_missing_or_mismatched_attempt_url() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let head = h.pr(1, &[("README", b"one\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(h.reviews().len(), 1);
        h.order_review(1);
        h.edit(|state| state["fail_status_write"] = json!(true));
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        let record = h.record(1);
        assert_eq!(record["publication"]["mark_set"], false);
        let dispatch = record["publication"]["statuses"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(dispatch["receipt"], "attempted");
        let target_url = dispatch["target_url"].as_str().unwrap().to_owned();
        assert_eq!(dispatch["state"], "success");
        assert_eq!(dispatch["text"], "Passed");
        assert_eq!(dispatch["attempt"], record["attempt"]["attempt"]);
        h.edit(|state| state["fail_status_write"] = json!(false));
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert!(h.overview()["held"]["name#1"].is_object());
        let now = Timestamp::now().to_string();
        h.edit(|state| {
            state["statuses_by_head"][head.as_str()]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "state": "success", "description": "Passed",
                    "context": "kontor-pr-desk", "createdAt": now,
                }));
        });
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert!(h.overview()["held"]["name#1"].is_object());
        h.edit(|state| {
            let mismatched = format!("{target_url}-other");
            state["statuses_by_head"][head.as_str()]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "state": "success", "description": "Passed",
                    "context": "kontor-pr-desk", "target_url": mismatched,
                    "createdAt": now,
                }));
        });
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert!(h.overview()["held"]["name#1"].is_object());
        let before_exact = h.gh_state()["statuses_by_head"][head.as_str()]
            .as_array()
            .unwrap()
            .len();
        h.edit(|state| {
            state["lose_success_ack"] = json!(true);
            state["statuses_by_head"][head.as_str()]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "state": "success", "description": dispatch["text"],
                    "context": "kontor-pr-desk", "target_url": target_url,
                    "createdAt": now,
                }));
            state["prs"][0]["status"] = json!({
                "state": "SUCCESS", "description": dispatch["text"], "createdAt": now
            });
        });
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        let record = h.record(1);
        assert!(record["publication"].is_null(), "{record}");
        assert_eq!(record["last_terminal"]["attempt"], dispatch["attempt"]);
        assert_eq!(record["consumed_orders"], json!(["comment-1-0"]));
        assert_eq!(
            record["last_terminal"]["statuses"],
            json!([{
                "at": dispatch["at"],
                "attempt": dispatch["attempt"],
                "detail": "",
                "head": dispatch["head"],
                "id": dispatch["id"],
                "receipt": "accepted",
                "result": dispatch["result"],
                "state": dispatch["state"],
                "target_url": target_url,
                "text": dispatch["text"],
            }]),
            "finalization uses the exact accepted final dispatch"
        );
        assert_eq!(
            h.gh_state()["statuses_by_head"][head.as_str()]
                .as_array()
                .unwrap()
                .len(),
            before_exact + 1,
            "finalization must not write a second restore status"
        );
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 2, "no new review ran for the restore");
        assert!(h.overview()["held"]["name#1"].is_null());
    }

    #[tokio::test]
    async fn journal_unknown_native_proof_holds_while_unavailable_then_recovers() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        h.world().creation_unknown_seats = vec!["REV SEC".to_owned()];
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        let id = h
            .world()
            .agents
            .iter()
            .find(|agent| agent.seat == "REV SEC" && !agent.cwd.contains("/probe/"))
            .unwrap()
            .id
            .clone();
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == id)
            .unwrap()
            .lost = true;
        h.pr(2, &[("util.rs", b"fn add(a:i32)->i32 { a + 1 }\n")]);
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(2).0, "SUCCESS");
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert!(h.overview()["held"]["name#1"].is_object());
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == id)
            .unwrap()
            .lost = false;
        for _ in 0..3 {
            h.age_mark(1, 2);
            h.round(&mut restarted).await.unwrap();
            if h.mark(1).0 == "FAILURE" {
                break;
            }
        }
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.reviews().len(), 3);
        assert_eq!(h.posts(1).len(), 1);
        assert!(h.posts(1)[0].contains("Anybody reads it"));
    }

    #[tokio::test]
    async fn journal_unknown_closed_native_and_missing_owner_hand_off() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        h.world().creation_unknown_seats = vec!["REV SEC".to_owned()];
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        let id = h
            .world()
            .agents
            .iter()
            .find(|agent| agent.seat == "REV SEC" && !agent.cwd.contains("/probe/"))
            .unwrap()
            .id
            .clone();
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == id)
            .unwrap()
            .archived = true;
        std::fs::remove_file(h.record_path(1)).unwrap();
        h.order_review(1);
        let mut restarted = h.shift();
        for _ in 0..3 {
            h.round(&mut restarted).await.unwrap();
            if h.mark(1).0 == "SUCCESS" {
                break;
            }
        }
        assert_eq!(h.mark(1).0, "SUCCESS");
        let old = launch::state(&h.dir.join("desk"), &id).unwrap().unwrap();
        assert!(!old.recoverable());
        assert_eq!(old.end.unwrap().status, launch::EndStatus::Failed);
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            2,
            "a fresh attempt runs after the archived launch is settled"
        );
        assert_eq!(
            h.world()
                .agents
                .iter()
                .filter(|agent| agent.id == id)
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn legacy_missing_owner_launch_without_prompt_keeps_the_hold() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.round(&mut h.shift()).await.unwrap();
        let reviews = h.reviews().len();
        let ledger = h.dir.join("desk/launches.jsonl");
        let legacy: Vec<String> = std::fs::read_to_string(&ledger)
            .unwrap()
            .lines()
            .map(|line| {
                let mut value: Value = serde_json::from_str(line).unwrap();
                if value["event"] == "launch"
                    && value["role"] == "REV SEC"
                    && let Some(object) = value.as_object_mut()
                {
                    object.remove("attempt");
                    object.remove("prompt");
                    object.remove("keyed");
                }
                value.to_string()
            })
            .collect();
        std::fs::write(&ledger, format!("{}\n", legacy.join("\n"))).unwrap();
        std::fs::remove_file(h.record_path(1)).unwrap();
        h.age_mark(1, 2);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), reviews);
        let held = h.overview()["held"]["name#1"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(held.contains("ownership record is missing"), "{held}");
        assert!(held.contains("no persisted prompt"), "{held}");
    }

    #[tokio::test]
    async fn admitted_owner_survives_interruption_before_publication_or_launch() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let head = h.pr(1, &[("README", b"ready\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 1);
        h.order_review(1);
        let old_time = (Timestamp::now() - 2.hours()).to_string();
        h.edit(|state| {
            let comments = state["prs"][0]["comments"].as_array_mut().unwrap();
            comments.last_mut().unwrap()["createdAt"] = json!(old_time);
        });
        let folder = h.dir.join("desk");
        let policy = pending::policy(
            &Settings::parse(&std::fs::read_to_string(h.dir.join("settings.yml")).unwrap())
                .unwrap(),
        );
        let pr = room::PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A change".to_owned(),
            body: "B".to_owned(),
            base: h.base.clone(),
            head,
        };
        let owner = ReviewOwner::new(
            &pr,
            &policy,
            "admitted-interrupted".to_owned(),
            vec!["comment-1-0".to_owned()],
            Timestamp::now(),
        );
        ownership::create(&folder, &owner).unwrap();
        assert!(
            publication::load_orders(&folder, &pr)
                .unwrap()
                .is_none_or(|book| book.consumed.is_empty())
        );
        let mut restarted = h.shift();
        for _ in 0..3 {
            h.round(&mut restarted).await.unwrap();
        }
        assert_eq!(
            h.reviews().len(),
            2,
            "the admitted order must run once instead of being consumed by preflight"
        );
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            publication::load_orders(&folder, &pr)
                .unwrap()
                .unwrap()
                .consumed,
            ["comment-1-0".to_owned()]
        );
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
    }

    #[tokio::test]
    async fn report_epoch_change_after_first_turn_holds_until_reproved() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        {
            let mut world = h.world();
            world
                .projected_epoch
                .insert("REV SEC".to_owned(), "epoch-2".to_owned());
            world
                .projected_answer
                .insert("REV SEC".to_owned(), specialist(0, "no_problem"));
        }
        h.age_mark(1, 2);
        h.round(&mut h.shift()).await.unwrap();
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 2);
        assert!(h.posts(1).is_empty());
        {
            let mut world = h.world();
            world.projected_epoch.remove("REV SEC");
            world.projected_answer.remove("REV SEC");
        }
        for _ in 0..3 {
            h.age_mark(1, 2);
            h.round(&mut h.shift()).await.unwrap();
            if h.mark(1).0 == "FAILURE" {
                break;
            }
        }
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(h.posts(1).len(), 1);
        assert!(h.posts(1)[0].contains("Anybody reads it"));
    }

    #[tokio::test]
    async fn terminal_proof_survives_cleanup_failure_and_restart_finishes_cleanup() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.pr(1, &[("README", b"ready\n")]);
        h.order_review(1);
        // Make the cleanup snapshot fail after the atomic proof revision.
        let history = h.dir.join("desk/review-history");
        std::fs::write(&history, "blocked").unwrap();
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 1);
        let record = h.record(1);
        assert!(record["pending_final"].is_object(), "{record}");
        assert!(record["coverage"].is_object(), "{record}");
        assert_eq!(record["consumed_orders"], json!(["comment-1-0"]));
        assert_eq!(
            record["pending_final"]["orders"],
            json!(["comment-1-0"]),
            "terminal proof carries consumed orders"
        );

        std::fs::remove_file(&history).unwrap();
        let reviews = h.reviews().len();
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        let record = h.record(1);
        assert!(record["attempt"].is_null(), "{record}");
        assert!(record["coverage"].is_null(), "{record}");
        assert!(record["publication"].is_null(), "{record}");
        assert!(record["pending_final"].is_null(), "{record}");
        assert!(record["last_terminal"].is_object(), "{record}");
        assert_eq!(
            record["last_terminal"]["orders"],
            json!(["comment-1-0"]),
            "terminal proof preserves consumed orders"
        );
        assert_eq!(record["consumed_orders"], json!(["comment-1-0"]));
        assert_eq!(h.reviews().len(), reviews, "cleanup repeats no sessions");
        assert_eq!(h.mark(1).0, "SUCCESS");
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), reviews);
        assert!(h.pending_files().is_empty());
        let states = launch::states(&h.dir.join("desk")).unwrap();
        assert!(
            states.iter().all(|state| !state.recoverable()),
            "terminal cleanup consumes every launch"
        );
    }

    #[tokio::test]
    async fn accepted_terminal_status_before_proof_finishes_without_repeating_sessions() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.pr(1, &[("README", b"ready\n")]);
        h.order_review(1);
        h.edit(|state| state["lose_status_ack"] = json!(["Passed"]));
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        let record = h.record(1);
        assert!(record["pending_final"].is_null(), "{record}");
        assert_eq!(record["consumed_orders"], json!([]));
        let dispatch = record["publication"]["statuses"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(dispatch["receipt"], "attempted");
        assert_eq!(dispatch["state"], "success");
        assert_eq!(dispatch["text"], "Passed");
        assert_eq!(record["publication"]["final_result"], true);

        h.edit(|state| state["lose_status_ack"] = json!([]));
        h.age_mark(1, 2);
        let reviews = h.reviews().len();
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), reviews, "no session is repeated");
        assert_eq!(h.mark(1).0, "SUCCESS");
        let record = h.record(1);
        assert!(record["pending_final"].is_null(), "{record}");
        assert!(record["last_terminal"].is_object(), "{record}");
        assert_eq!(
            record["last_terminal"]["orders"],
            json!(["comment-1-0"]),
            "orders are consumed with the terminal proof"
        );
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn identical_status_writes_in_one_attempt_have_unique_identities_and_block_handoff() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Lost);
        h.says("spec-b", "REV API", Says::Lost);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let first = h.record(1);
        assert_eq!(h.mark(1).0, "FAILURE");
        let first_dispatch = first["publication"]["statuses"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|dispatch| dispatch["state"] == "failure")
            .cloned()
            .unwrap();
        let text = first_dispatch["text"].as_str().unwrap().to_owned();
        assert!(text.starts_with("Changes needed"), "{text}");

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.edit(|state| state["lose_status_ack"] = json!([text.clone()]));
        h.round(&mut shift).await.unwrap();
        let second = h.record(1);
        assert_eq!(
            second["attempt"]["attempt"], first["attempt"]["attempt"],
            "both writes belong to one attempt"
        );
        let statuses = second["publication"]["statuses"].as_array().unwrap();
        let same_text: Vec<&Value> = statuses
            .iter()
            .filter(|dispatch| dispatch["text"] == json!(text))
            .collect();
        assert_eq!(
            same_text.len(),
            2,
            "two identical status texts in one attempt"
        );
        assert_ne!(same_text[0]["id"], same_text[1]["id"]);
        assert_ne!(same_text[0]["target_url"], same_text[1]["target_url"]);
        assert_eq!(same_text[0]["receipt"], "accepted");
        assert_eq!(same_text[1]["receipt"], "attempted");
        let head = second["attempt"]["head"].as_str().unwrap().to_owned();
        let second_url = same_text[1]["target_url"].as_str().unwrap().to_owned();

        // Hold the second accepted row back to model a delayed landing. The
        // earlier identical row must not settle this exact dispatch.
        let mut delayed = Value::Null;
        h.edit(|state| {
            let rows = state["statuses_by_head"][head.as_str()]
                .as_array_mut()
                .unwrap();
            let at = rows
                .iter()
                .rposition(|row| row["target_url"] == json!(second_url))
                .unwrap();
            delayed = rows.remove(at);
            state["lose_status_ack"] = json!([]);
        });
        assert!(delayed.is_object());
        let reviews = h.reviews().len();
        h.order_review(1);
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.reviews().len(),
            reviews,
            "an unresolved older status write blocks handoff"
        );
        assert!(h.overview()["held"]["name#1"].is_object());
        let held = h.record(1);
        assert_eq!(
            held["attempt"]["attempt"], first["attempt"]["attempt"],
            "no successor attempt starts while the older write is pending"
        );
        assert_eq!(
            held["publication"]["statuses"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["receipt"],
            "attempted"
        );

        h.world().says.insert(
            ("spec-b".to_owned(), "REV SEC".to_owned()),
            Says::Report(specialist(0, "no_problem")),
        );
        h.world().says.insert(
            ("spec-b".to_owned(), "REV API".to_owned()),
            Says::Report(specialist(0, "no_problem")),
        );
        h.edit(|state| {
            state["statuses_by_head"][head.as_str()]
                .as_array_mut()
                .unwrap()
                .push(delayed);
        });
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let final_record = h.record(1);
        assert!(final_record["last_terminal"].is_object(), "{final_record}");
        assert_eq!(final_record["consumed_orders"], json!(["comment-1-0"]));
        let final_attempt = final_record["last_terminal"]["attempt"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(
            final_attempt,
            first["attempt"]["attempt"].as_str().unwrap(),
            "the admitted order starts a successor attempt"
        );
        assert!(
            final_record["last_terminal"]["statuses"]
                .as_array()
                .unwrap()
                .iter()
                .any(|dispatch| {
                    dispatch["state"] == "success"
                        && dispatch["target_url"].as_str().is_some_and(|url| {
                            url.contains(&format!(
                                "#kontor-review-attempt-{final_attempt}-dispatch-"
                            ))
                        })
                }),
            "the successor writes its own exact status identity"
        );
        assert!(
            h.reviews().len() > reviews,
            "the admitted order runs once after exact settlement"
        );
    }

    #[tokio::test]
    async fn status_read_outage_still_finishes_and_checkpoints_missing_consultation() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        h.edit(|state| state["lose_status_ack"] = json!(["Changes needed"]));
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let after_first = h.record(1);
        let first_dispatch = after_first["publication"]["statuses"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(first_dispatch["receipt"], "attempted");
        assert!(h.pending_files().len() == 1);

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.edit(|state| {
            state["fail_status_read"] = json!(true);
            state["lose_status_ack"] = json!([]);
        });
        let reviews = h.reviews().len();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.reviews().len(),
            reviews + 1,
            "the missing consultation finishes during the status outage"
        );
        let record = h.record(1);
        let pending = record["coverage"]["pending"].clone();
        assert!(
            pending["consultations"]
                .as_array()
                .unwrap()
                .iter()
                .all(|consultation| consultation["report"].get("Ok").is_some()),
            "the completed consultation is checkpointed: {pending}"
        );
        assert_eq!(
            record["publication"]["statuses"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["receipt"],
            "attempted",
            "the pending publication receipt is preserved"
        );
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.reviews().len(),
            reviews + 1,
            "a later poll during the outage starts no work"
        );
        assert!(h.overview()["held"]["name#1"].is_object());

        h.edit(|state| state["fail_status_read"] = json!(false));
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert_eq!(h.reviews().len(), reviews + 1, "no work is replayed");
        assert!(h.pending_files().is_empty());
        assert!(h.record(1)["last_terminal"].is_object());
    }

    #[tokio::test]
    async fn archived_exact_native_answer_recovers_across_journal_error() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says(
            "spec-b",
            "REV SEC",
            Says::Report(specialist(0, "no_problem")),
        );
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        h.world().creation_journal_unavailable = true;
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert_ne!(h.mark(1).0, "SUCCESS");
        let id = h
            .world()
            .agents
            .iter()
            .find(|agent| agent.seat == "REV SEC" && !agent.cwd.contains("/probe/"))
            .unwrap()
            .id
            .clone();
        h.world()
            .agents
            .iter_mut()
            .find(|agent| agent.id == id)
            .unwrap()
            .archived = true;
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews().len(),
            2,
            "the archived answer is recovered without a fresh session"
        );
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1
        );
        assert!(h.pending_files().is_empty());
        assert_eq!(
            h.world()
                .agents
                .iter()
                .filter(|agent| agent.id == id)
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn legacy_same_input_checkpoint_resumes_without_a_fresh_attempt() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let pending_files = h.pending_files();
        assert_eq!(pending_files.len(), 1);
        let old_pending = h.pending_value(&pending_files[0]);
        let policy = old_pending["policy"].as_str().unwrap().to_owned();
        let hash = pending::stable_hash(&format!(
            "{}\u{1f}{}\u{1f}{}",
            policy,
            old_pending["title"].as_str().unwrap(),
            old_pending["body"].as_str().unwrap()
        ));
        let legacy_path = h.dir.join("desk/results").join(format!(
            "pending-{}-1-{}-{}-{:016x}.json",
            h.repo.replace('/', "__"),
            old_pending["head"].as_str().unwrap(),
            old_pending["base"].as_str().unwrap(),
            hash
        ));
        std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        let legacy_bytes = serde_json::to_vec(&old_pending).unwrap();
        std::fs::write(&legacy_path, &legacy_bytes).unwrap();
        std::fs::remove_file(h.record_path(1)).unwrap();
        let old_attempt = old_pending["attempt"].as_str().unwrap().to_owned();
        let reviews = h.reviews().len();

        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            h.reviews().len(),
            reviews + 1,
            "only the missing consultation runs"
        );
        assert_eq!(std::fs::read(&legacy_path).unwrap(), legacy_bytes);
        let record = h.record(1);
        assert_eq!(
            record["last_terminal"]["attempt"], old_attempt,
            "the same attempt resumed instead of starting a fresh one"
        );
    }

    #[tokio::test]
    async fn held_launch_room_is_retained_across_merge_and_cleanup() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().creation_journal_unavailable = true;
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let rooms = h.dir.join("desk/rooms");
        let before: Vec<PathBuf> = std::fs::read_dir(&rooms)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        assert!(!before.is_empty());
        h.edit(|state| state["prs"][0]["state"] = json!("MERGED"));
        h.round(&mut shift).await.unwrap();
        for room in &before {
            assert!(
                room.exists(),
                "a held launch still needs its room {}",
                room.display()
            );
        }
    }

    #[tokio::test]
    async fn order_hidden_behind_ten_newer_comments_runs_after_terminal_mark() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.world().slow.insert("chk-a".to_owned(), 100);
        h.pr(1, &[("README", b"old\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while h.reviews().is_empty() {
            assert!(std::time::Instant::now() < deadline, "review did not start");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        h.order_review(1);
        let at = Timestamp::now();
        h.edit(|state| {
            let comments = state["prs"][0]["comments"].as_array_mut().unwrap();
            for index in 1..=10i64 {
                comments.push(json!({
                    "body": format!("ordinary comment {index}"),
                    "createdAt": (at + index.seconds()).to_string(),
                    "authorAssociation": "MEMBER",
                    "viewerDidAuthor": false,
                    "author": {"login": "someone"},
                }));
            }
        });
        Harness::drain(&mut shift).await;
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 1);
        h.world().slow.remove("chk-a");
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.reviews().len(),
            2,
            "the older explicit order was discovered before admission"
        );
        assert_eq!(h.mark(1).0, "SUCCESS");
        let pr = room::PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A change".to_owned(),
            body: "B".to_owned(),
            base: h.base.clone(),
            head: h.record(1)["last_terminal"]["head"]
                .as_str()
                .unwrap()
                .to_owned(),
        };
        assert!(
            publication::load_orders(&h.dir.join("desk"), &pr)
                .unwrap()
                .unwrap()
                .consumed
                .contains(&"comment-1-0".to_owned())
        );
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2, "the covered order does not run again");
    }

    #[tokio::test]
    async fn exact_status_on_a_later_page_releases_old_head_and_unrelated_pr() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let settings = h.dir.join("settings.yml");
        let text = std::fs::read_to_string(&settings).unwrap();
        std::fs::write(&settings, text.replace("at_once: 2", "at_once: 1")).unwrap();
        let old_head = h.pr(1, &[("README", b"old\n")]);
        h.edit(|state| state["lose_success_ack"] = json!(true));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        let record = h.record(1);
        let dispatch = record["publication"]["statuses"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(dispatch["receipt"], "attempted");
        let exact_url = dispatch["target_url"].as_str().unwrap().to_owned();
        h.edit(|state| {
            let rows = state["statuses_by_head"][old_head.as_str()]
                .as_array()
                .unwrap()
                .clone();
            let exact = rows
                .iter()
                .find(|row| row["target_url"] == json!(exact_url))
                .cloned()
                .unwrap();
            let now = Timestamp::now();
            let mut newer: Vec<Value> = (0..30i64)
                .map(|index| {
                    json!({
                        "state": "success",
                        "description": "Passed",
                        "context": format!("another-check-{index}"),
                        "createdAt": (now + index.seconds()).to_string(),
                    })
                })
                .collect();
            newer.push(exact);
            state["statuses_by_head"][old_head.as_str()] = json!(newer);
            state["lose_success_ack"] = json!(false);
        });
        let new_head = h.commit(1, &[("README", b"new\n")]);
        h.edit(|state| {
            let pr = state["prs"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|pr| pr["number"] == 1)
                .unwrap();
            pr["head"] = json!(new_head);
            pr["committed"] = json!(Timestamp::now().to_string());
            pr["status"] = Value::Null;
        });
        h.order_review(1);
        h.pr(2, &[("lib.rs", b"pub fn unrelated() {}\n")]);
        let mut restarted = h.shift();
        for _ in 0..3 {
            h.round(&mut restarted).await.unwrap();
            if h.mark(1).0 == "SUCCESS" && h.mark(2).0 == "SUCCESS" {
                break;
            }
        }
        assert_eq!(h.mark(2).0, "SUCCESS", "unrelated PR proceeds");
        assert_eq!(
            h.mark(1).0,
            "SUCCESS",
            "the old-head status settles on page two"
        );
        assert_eq!(h.reviews().len(), 3, "the new head runs once");
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 3);
    }

    #[tokio::test]
    async fn inconsistent_saved_status_identity_holds_order_while_unrelated_review_runs() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let head = h.pr(1, &[("README", b"one\n")]);
        h.order_review(1);
        h.edit(|state| state["fail_status_write"] = json!(true));
        let mut first = h.shift();
        h.round(&mut first).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        let path = h.record_path(1);
        let original = std::fs::read_to_string(&path).unwrap();
        let mut tampered: Value = serde_json::from_str(&original).unwrap();
        assert_eq!(
            tampered["attempt"]["admitted_orders"],
            json!(["comment-1-0"])
        );
        let attempt = tampered["attempt"]["attempt"].as_str().unwrap().to_owned();
        let statuses = tampered["publication"]["statuses"].as_array_mut().unwrap();
        assert!(!statuses.is_empty());
        for (index, dispatch) in statuses.iter_mut().enumerate() {
            dispatch["target_url"] = json!(format!(
                "https://github.com/{}/pull/1#kontor-review-attempt-{attempt}-dispatch-wrong-{index}",
                h.repo
            ));
        }
        std::fs::write(&path, tampered.to_string()).unwrap();

        h.edit(|state| state["fail_status_write"] = json!(false));
        h.pr(2, &[("lib.rs", b"pub fn independent() {}\n")]);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(2).0, "SUCCESS");
        assert_eq!(
            h.reviews().len(),
            2,
            "the inconsistent PR is held while the unrelated review runs once"
        );
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.mark(1).0, "-");
        let held = h.overview()["held"]["name#1"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            held.contains("cannot be trusted") && held.contains("another attempt identity"),
            "{held}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            tampered.to_string(),
            "the inconsistent record and its admitted order are preserved"
        );
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["attempt"]["admitted_orders"], json!(["comment-1-0"]));
        assert_eq!(saved["consumed_orders"], json!([]));
        assert!(saved["last_terminal"].is_null());
        assert!(
            h.gh_state()["statuses_by_head"]
                .get(head.as_str())
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty),
            "no status write is attempted for the held record"
        );
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2, "the held record is not retried");
    }

    #[tokio::test]
    async fn accepted_final_dispatch_finishes_before_newer_order_and_new_status_write() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.pr(1, &[("README", b"ready\n")]);
        h.order_review(1);
        h.edit(|state| state["lose_status_ack"] = json!(["Passed"]));
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        let first = h.record(1);
        let old_attempt = first["attempt"]["attempt"].as_str().unwrap().to_owned();
        assert_eq!(first["publication"]["final_result"], true);
        assert_eq!(first["consumed_orders"], json!([]));
        assert!(first["pending_final"].is_null());

        h.order_review(1);
        h.edit(|state| {
            state["lose_status_ack"] = json!([]);
            state["fail_status_write"] = json!(true);
        });
        h.age_mark(1, 2);
        let head = h.record(1)["attempt"]["head"].as_str().unwrap().to_owned();
        let before_rows = h.gh_state()["statuses_by_head"][head.as_str()]
            .as_array()
            .unwrap()
            .len();
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();

        let record = h.record(1);
        assert_eq!(record["last_terminal"]["attempt"], old_attempt);
        assert_eq!(record["last_terminal"]["orders"], json!(["comment-1-0"]));
        assert_eq!(record["consumed_orders"], json!(["comment-1-0"]));
        assert_eq!(
            record["attempt"]["admitted_orders"],
            json!(["comment-1-1"]),
            "the newer order starts a successor only after the old proof"
        );
        assert_ne!(record["attempt"]["attempt"], old_attempt);
        assert_eq!(h.reviews().len(), 2, "the successor review runs once");
        let rows = h.gh_state()["statuses_by_head"][head.as_str()]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(
            rows.len(),
            before_rows,
            "no restore or successor status write was accepted while writes failed"
        );
        assert!(
            rows.iter()
                .all(|row| { row["description"] != json!("No blocking problem, see the review") })
        );
    }

    #[tokio::test]
    async fn admitted_order_stays_durable_through_missing_role_and_budget_pause() {
        let h = Harness::new(&Plan {
            max: 2,
            per_day: 4,
            ..PLAN
        });
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        h.order_review(1);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let record = h.record(1);
        assert_eq!(record["attempt"]["admitted_orders"], json!(["comment-1-0"]));
        assert_eq!(record["consumed_orders"], json!([]));
        assert!(record["last_terminal"].is_null());
        assert_eq!(h.reviews().len(), 4);
        assert_eq!(h.pending_files().len(), 1);

        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert_eq!(
            h.reviews().len(),
            4,
            "the daily budget pause starts no session"
        );
        let record = h.record(1);
        assert_eq!(record["attempt"]["admitted_orders"], json!(["comment-1-0"]));
        assert_eq!(record["consumed_orders"], json!([]));
        assert!(record["last_terminal"].is_null());

        h.age_log(25);
        h.age_mark(1, 2);
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 5);
        let record = h.record(1);
        assert_eq!(record["last_terminal"]["orders"], json!(["comment-1-0"]));
        assert_eq!(record["consumed_orders"], json!(["comment-1-0"]));
        assert!(h.pending_files().is_empty());
    }

    #[tokio::test]
    async fn changed_scope_after_green_terminal_is_admitted_and_stale_in_overview() {
        for change in ["base", "body", "policy"] {
            let h = Harness::new(&Plan { max: 2, ..PLAN });
            h.pr(1, &[("README", b"ready\n")]);
            let mut first = h.shift();
            h.round(&mut first).await.unwrap();
            assert_eq!(h.mark(1).0, "SUCCESS", "{change}");
            assert_eq!(h.reviews().len(), 1, "{change}");
            assert!(h.record(1)["last_terminal"].is_object(), "{change}");
            let mut expected_base = None;
            match change {
                "base" => {
                    let next = h.commit(99, &[("README", b"baseline\n")]);
                    expected_base = Some(next.clone());
                    h.edit(|state| state["prs"][0]["base"] = json!(next));
                }
                "body" => h.edit(|state| state["prs"][0]["body"] = json!("Changed body")),
                "policy" => {
                    let path = h.dir.join("settings.yml");
                    let text = std::fs::read_to_string(&path).unwrap();
                    std::fs::write(&path, text.replace("reason: auth", "reason: auth changed"))
                        .unwrap();
                }
                _ => unreachable!(),
            }
            let gate = Arc::new(tokio::sync::Notify::new());
            h.world().create_gate = Some(Arc::clone(&gate));
            let mut second = h.shift();
            h.start(&mut second).await.unwrap();
            let overview = h.overview();
            assert_eq!(
                overview["active"]["name#1"]["stale"],
                json!(true),
                "{change}: {overview}"
            );
            assert_ne!(
                overview["active"]["name#1"]["stage"], "done",
                "{change}: {overview}"
            );
            h.world().create_release = true;
            gate.notify_waiters();
            Harness::drain(&mut second).await;
            assert_eq!(h.mark(1).0, "SUCCESS", "{change}");
            assert_eq!(h.reviews().len(), 2, "{change}");
            let record = h.record(1);
            assert!(record["last_terminal"].is_object(), "{change}: {record}");
            match change {
                "base" => assert_eq!(record["last_terminal"]["base"], expected_base.unwrap()),
                "body" => assert_eq!(record["last_terminal"]["body"], "Changed body"),
                "policy" => assert!(
                    record["last_terminal"]["policy"]
                        .as_str()
                        .unwrap()
                        .contains("auth changed")
                ),
                _ => unreachable!(),
            }
        }
    }

    #[tokio::test]
    async fn completed_answer_survives_loss_of_active_answer_seat_and_receipt() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        let path = pending[0].clone();
        let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let proof = raw["coverage"]["proof"].as_str().unwrap().to_owned();
        let proof_text = std::fs::read_to_string(
            h.dir
                .join("desk/evidence")
                .join(format!("proof-{proof}.json")),
        )
        .unwrap();
        assert!(
            proof_text.contains("Anybody reads it"),
            "immutable proof retains the completed blocker"
        );
        let index = raw["coverage"]["pending"]["consultations"]
            .as_array()
            .unwrap()
            .iter()
            .position(|consultation| consultation["specialist"] == "security")
            .unwrap();
        assert!(
            raw["coverage"]["pending"]["consultations"][index]["report"]
                .get("Ok")
                .is_some()
        );
        raw["coverage"]["pending"]["consultations"][index]["report"] =
            json!({"Err": "lost active answer"});
        raw["coverage"]["pending"]["seats"][index] = Value::Null;
        raw["coverage"]["pending"]["receipts"][index] = Value::Null;
        std::fs::write(&path, raw.to_string()).unwrap();

        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "FAILURE");
        assert!(h.posts(1).last().unwrap().contains("Anybody reads it"));
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV SEC")
                .count(),
            1,
            "the restored completed answer is not relaunched"
        );
        assert_eq!(
            h.reviews()
                .iter()
                .filter(|(seat, _)| seat == "REV DB")
                .count(),
            2
        );
        assert!(h.pending_files().is_empty());
        let record = h.record(1);
        assert!(record["last_terminal"].is_object(), "{record}");
    }

    #[tokio::test]
    async fn changed_completed_answer_checkpoint_is_held_without_relaunch() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        let blocker = format!(
            "{{\"blocking\":[{LEAK_FINDING}],\"questions\":[],\"suggestions\":[],\"answers\":[],\"unread\":[]}}"
        );
        h.says("spec-b", "REV SEC", Says::Report(blocker));
        h.says("spec-b", "REV DB", Says::Refuse);
        h.pr(1, &three_roles());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let pending = h.pending_files();
        assert_eq!(pending.len(), 1);
        let path = pending[0].clone();
        let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let index = raw["coverage"]["pending"]["consultations"]
            .as_array()
            .unwrap()
            .iter()
            .position(|consultation| consultation["specialist"] == "security")
            .unwrap();
        raw["coverage"]["pending"]["consultations"][index]["report"]["Ok"]["blocking"] = json!([]);
        std::fs::write(&path, raw.to_string()).unwrap();
        let reviews = h.reviews().len();

        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "no_problem")),
        );
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), reviews);
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert!(h.overview()["held"]["name#1"].is_object());
        assert!(
            path.exists(),
            "the inconsistent active checkpoint is preserved"
        );
    }

    #[tokio::test]
    async fn archived_transient_timeline_failure_keeps_launch_until_recovered() {
        let h = Harness::new(&Plan { max: 2, ..PLAN });
        h.says(
            "spec-b",
            "REV SEC",
            Says::Report(specialist(0, "no_problem")),
        );
        h.world().lose_create_ack = vec!["REV SEC".to_owned()];
        h.world().creation_journal_unavailable = true;
        h.pr(1, &[("auth.rs", b"let x = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 2);
        assert_ne!(h.mark(1).0, "SUCCESS");
        let id = h
            .world()
            .agents
            .iter()
            .find(|agent| agent.seat == "REV SEC" && !agent.cwd.contains("/probe/"))
            .unwrap()
            .id
            .clone();
        {
            let mut world = h.world();
            world
                .agents
                .iter_mut()
                .find(|agent| agent.id == id)
                .unwrap()
                .archived = true;
            world.fail_timeline = vec!["REV SEC".to_owned()];
        }
        h.age_mark(1, 2);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 2, "no replacement session is started");
        assert_ne!(h.mark(1).0, "SUCCESS");
        let folder = h.dir.join("desk");
        let states = launch::states(&folder).unwrap();
        assert!(
            states.iter().any(|state| {
                state.launch.repository == h.repo
                    && state.launch.number == 1
                    && !state.launch.checker
                    && state.recoverable()
            }),
            "the archived launch remains recoverable while its timeline is unreadable"
        );
        assert!(h.overview()["held"]["name#1"].is_object());

        h.world().fail_timeline.clear();
        h.age_mark(1, 2);
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(
            h.world()
                .agents
                .iter()
                .filter(|agent| agent.id == id)
                .count(),
            1
        );
        assert!(h.pending_files().is_empty());
    }

    #[test]
    #[ignore = "stand-in for the gh command in round tests"]
    fn gh_stand_in() {
        let (Ok(state), Ok(path), Ok(out)) = (
            std::env::var("DESK_GH_STATE"),
            std::env::var("DESK_GH_PATH"),
            std::env::var("DESK_GH_OUT"),
        ) else {
            return;
        };
        let args = std::env::var("DESK_GH_ARGS").unwrap_or_default();
        let code = {
            let state_dir = Path::new(&state);
            let _guard = GhLock::take(state_dir);
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input).unwrap();
            let body: Value = serde_json::from_str(&input).expect("gh body is JSON");
            let state_file = state_dir.join("state.json");
            let mut current: Value =
                serde_json::from_str(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
            match gh_answer(&path, &body, &mut current, &args) {
                Ok(answer) => {
                    std::fs::write(&state_file, current.to_string()).unwrap();
                    std::fs::write(&out, answer.to_string()).unwrap();
                    0
                }
                Err(reason) => {
                    std::fs::write(&state_file, current.to_string()).unwrap();
                    eprintln!("gh: {reason}");
                    1
                }
            }
        };
        std::process::exit(code);
    }

    struct GhLock(PathBuf);

    impl GhLock {
        fn take(dir: &Path) -> Self {
            let lock = dir.join("lock");
            for _ in 0..2_000 {
                match OpenOptions::new().write(true).create_new(true).open(&lock) {
                    Ok(_) => return Self(lock),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("gh stand-in lock: {error}"),
                }
            }
            panic!("gh stand-in lock timed out");
        }
    }

    impl Drop for GhLock {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn with_ids(items: Option<&Value>, prefix: &str, number: &Value) -> Vec<Value> {
        let Some(items) = items.and_then(Value::as_array) else {
            return Vec::new();
        };
        let number = number.as_u64().unwrap_or(0);
        items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let mut item = item.clone();
                if item
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    item["id"] = json!(format!("{prefix}-{number}-{index}"));
                }
                item
            })
            .collect()
    }

    fn post_page(all: Vec<Value>, prefix: &str, number: u64, talk: usize) -> (Vec<Value>, Value) {
        let start = all.len().saturating_sub(talk);
        let nodes = all[start..].to_vec();
        let has_previous = start > 0;
        let start_cursor = has_previous.then(|| format!("cursor-{prefix}-{number}-{start}"));
        (
            nodes,
            json!({"hasPreviousPage": has_previous, "startCursor": start_cursor}),
        )
    }

    fn gh_node(pr: &Value, talk: usize) -> Value {
        let status = pr.get("status").filter(|status| !status.is_null());
        let number = pr["number"].as_u64().unwrap_or(0);
        let comments = with_ids(pr.get("comments"), "comment", &pr["number"]);
        let reviews = with_ids(pr.get("reviews"), "review", &pr["number"]);
        let (comment_nodes, comment_page) = post_page(comments, "comments", number, talk);
        let (review_nodes, review_page) = post_page(reviews, "reviews", number, talk);
        json!({
            "number": pr["number"], "title": pr["title"],
            "body": pr.get("body").and_then(Value::as_str).unwrap_or("B"),
            "state": pr["state"],
            "isDraft": pr.get("draft").and_then(Value::as_bool).unwrap_or(false),
            "baseRefOid": pr["base"], "headRefOid": pr["head"],
            "author": {"__typename": "User"},
            "repository": {"nameWithOwner": pr["repo"]},
            "commits": {"nodes": [{"commit": {
                "committedDate": pr["committed"],
                "status": status.map(|status| json!({"context": status})),
            }}]},
            "comments": {"pageInfo": comment_page, "nodes": comment_nodes},
            "reviews": {"pageInfo": review_page, "nodes": review_nodes},
        })
    }

    fn gh_answer(path: &str, body: &Value, state: &mut Value, args: &str) -> Result<Value, String> {
        if path == "graphql" {
            let query = body["query"].as_str().unwrap_or_default();
            if query.contains("search(") {
                let talk = body["variables"]["talk"].as_u64().unwrap_or(10) as usize;
                let nodes: Vec<Value> = state["prs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|pr| pr["state"] == "OPEN" && !pr["draft"].as_bool().unwrap_or(false))
                    .map(|pr| gh_node(pr, talk))
                    .collect();
                let mut data = json!({"search": {
                    "issueCount": nodes.len(),
                    "pageInfo": {"endCursor": null},
                    "nodes": nodes,
                }});
                let find = body["variables"]["find"].as_str().unwrap_or_default();
                for (number, repo) in find
                    .split_whitespace()
                    .filter_map(|word| word.strip_prefix("repo:"))
                    .enumerate()
                {
                    data[format!("r{number}")] = json!({"nameWithOwner": repo});
                }
                return Ok(json!({"data": data}));
            }
            let number = query
                .split("pullRequest(number:")
                .nth(1)
                .and_then(|rest| rest.split(')').next())
                .and_then(|number| number.parse::<u64>().ok());
            let repo = format!(
                "{}/{}",
                body["variables"]["owner"].as_str().unwrap_or_default(),
                body["variables"]["name"].as_str().unwrap_or_default()
            );
            let found = state["prs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|pr| pr["repo"] == repo.as_str() && pr["number"].as_u64() == number);
            for (kind, prefix) in [("comments", "comment"), ("reviews", "review")] {
                let marker = format!("{kind}(last:$talk,before:$before)");
                if query.contains(&marker) {
                    let Some(pr) = found else {
                        return Ok(json!({"data": {"repository": {"pullRequest": null}}}));
                    };
                    let number = pr["number"].as_u64().unwrap_or(0);
                    let talk = body["variables"]["talk"].as_u64().unwrap_or(100) as usize;
                    let all = with_ids(pr.get(kind), prefix, &pr["number"]);
                    let before = body["variables"]["before"].as_str().unwrap_or_default();
                    let cursor_prefix = format!("cursor-{kind}-{number}-");
                    let end = before
                        .strip_prefix(&cursor_prefix)
                        .and_then(|rest| rest.parse::<usize>().ok())
                        .unwrap_or(all.len())
                        .min(all.len());
                    let start = end.saturating_sub(talk);
                    let nodes = all[start..end].to_vec();
                    let has_previous = start > 0;
                    let start_cursor = format!("cursor-{kind}-{number}-{start}");
                    return Ok(json!({"data": {"repository": {"pullRequest": {
                        kind: {
                            "pageInfo": {"hasPreviousPage": has_previous, "startCursor": start_cursor},
                            "nodes": nodes,
                        }
                    }}}}));
                }
            }
            let talk = body["variables"]["talk"].as_u64().unwrap_or(100) as usize;
            let found = found.map(|pr| gh_node(pr, talk));
            return Ok(json!({"data": {"repository": {"pullRequest": found}}}));
        }
        if path.contains("/statuses/") {
            let text = body["description"].as_str().unwrap_or_default().to_owned();
            let blocked = state
                .get("fail_status")
                .and_then(Value::as_array)
                .is_some_and(|prefixes| {
                    prefixes
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|prefix| text.starts_with(prefix))
                });
            if blocked {
                return Err("Not Found (HTTP 404)".to_owned());
            }
            if state.get("fail_status_write").and_then(Value::as_bool) == Some(true) {
                return Err("Bad Gateway (HTTP 502)".to_owned());
            }
            let head = path.rsplit('/').next().unwrap_or_default();
            let now = Timestamp::now().to_string();
            let state_word = body["state"].as_str().unwrap_or_default().to_uppercase();
            let status = json!({
                "state": state_word.to_ascii_lowercase(),
                "description": text,
                "context": body["context"].as_str().unwrap_or("kontor-pr-desk"),
                "target_url": body.get("target_url").cloned().unwrap_or(Value::Null),
                "createdAt": now,
            });
            let history = state
                .as_object_mut()
                .unwrap()
                .entry("statuses_by_head")
                .or_insert_with(|| json!({}));
            let mut entries = history
                .get(head)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            entries.push(status);
            history[head] = Value::Array(entries);
            for pr in state["prs"].as_array_mut().unwrap() {
                if pr["head"] == head {
                    pr["status"] =
                        json!({"state": state_word, "description": text, "createdAt": now});
                }
            }
            let lose_listed_ack = state
                .get("lose_status_ack")
                .and_then(Value::as_array)
                .is_some_and(|prefixes| {
                    prefixes
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|prefix| text.starts_with(prefix))
                });
            if lose_listed_ack
                || (state.get("lose_success_ack").and_then(Value::as_bool) == Some(true)
                    && state_word == "SUCCESS")
            {
                return Err("Bad Gateway (HTTP 502)".to_owned());
            }
            return Ok(json!({}));
        }
        if let Some((_, rest)) = path.split_once("/commits/")
            && let Some((commit, suffix)) = rest.split_once('/')
            && matches!(suffix, "status" | "statuses")
        {
            if state.get("fail_status_read").and_then(Value::as_bool) == Some(true) {
                return Err("Bad Gateway (HTTP 502)".to_owned());
            }
            let entries = state
                .get("statuses_by_head")
                .and_then(|map| map.get(commit))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if suffix == "statuses" {
                if args.contains("--paginate") && args.contains("--slurp") {
                    let size = state
                        .get("status_page_size")
                        .and_then(Value::as_u64)
                        .unwrap_or(30) as usize;
                    let pages: Vec<Value> = entries
                        .chunks(size.max(1))
                        .map(|page| Value::Array(page.to_vec()))
                        .collect();
                    return Ok(Value::Array(pages));
                }
                return Ok(Value::Array(entries));
            }
            let state_word = entries
                .last()
                .and_then(|entry| entry["state"].as_str())
                .unwrap_or("pending");
            return Ok(json!({"sha": commit, "state": state_word, "statuses": entries}));
        }
        if path.ends_with("/reviews") {
            if state.get("fail_post").and_then(Value::as_bool) == Some(true) {
                let attempts = state
                    .get("review_posts")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    + 1;
                state["review_posts"] = json!(attempts);
                return Err("Bad Gateway (HTTP 502)".to_owned());
            }
            let text = body["body"].as_str().unwrap_or_default();
            if text.chars().count() > 65_536 {
                return Err("Validation Failed: body is too long (HTTP 422)".to_owned());
            }
            let parts: Vec<&str> = path.split('/').collect();
            let repo = format!("{}/{}", parts[1], parts[2]);
            let number = parts[4].parse::<u64>().map_err(|error| error.to_string())?;
            for pr in state["prs"].as_array_mut().unwrap() {
                if pr["repo"] == repo.as_str() && pr["number"].as_u64() == Some(number) {
                    pr["reviews"].as_array_mut().unwrap().push(json!({
                        "body": text,
                        "createdAt": Timestamp::now().to_string(),
                        "authorAssociation": "MEMBER",
                        "viewerDidAuthor": true,
                        "author": {"login": "desk"},
                    }));
                }
            }
            return Ok(json!({}));
        }
        Err("unexpected path (HTTP 404)".to_owned())
    }
}
