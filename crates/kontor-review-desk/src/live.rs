//! The desk at work: once a minute it looks for commits nobody has checked.
//!
//! It runs inside the Kontor server and stops with it. The settings file is read
//! again every minute, so a change counts at once and removing it turns the desk
//! off. A file named `STOP` in the desk's folder stops new reviews.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::Duration;

use jiff::{Timestamp, ToSpan};
use kontor_runtime_paseo::client::{PaseoCommand, PaseoTransport};
use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};
use tokio::task::{Id, JoinSet};
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

use crate::attempt::{self, Journal};
use crate::check::{self, DAILY_LIMIT, Review};
use crate::forge::{self, AGAIN, Forge, Open, Retry, SOON};
use crate::plan::{self, Models, Plan};
use crate::probe;
use crate::report::{Mark, Outcome, PERSON};
use crate::roles::DeskConfig;
use crate::room;
use crate::session::{self, Desk};
use crate::settings::{Live, Model};

const EVERY: Duration = Duration::from_secs(60);
/// How often one commit is tried in 24 hours.
const MOST_TRIES: usize = 3;
/// One line for every start and every end of a review.
const LOG: &str = "reviews.jsonl";
const PARTIAL_REVIEW: &str = "General review complete. Checks pending";
/// Overview failure text while a publication awaits confirmation.
const UNCONFIRMED_ERROR: &str = "Not reviewed: Waiting for confirmation";
/// Overview failure text while a definitively refused status waits one hour.
const REFUSED_RETRY_ERROR: &str = "Not reviewed: Status refused. Retrying in an hour.";

static OWNED_FOLDERS: OnceLock<StdMutex<BTreeSet<PathBuf>>> = OnceLock::new();

/// The one live desk allowed to work in a folder, across processes and within
/// this process. It is dropped when the last job holding it ends.
#[derive(Debug)]
struct FolderLock {
    file: File,
    key: PathBuf,
}

impl FolderLock {
    fn key(folder: &Path) -> PathBuf {
        fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
    }

    fn matches(&self, folder: &Path) -> bool {
        self.key == Self::key(folder)
    }

    fn acquire(folder: &Path) -> Result<Self, String> {
        let key = Self::key(folder);
        let owned = OWNED_FOLDERS.get_or_init(|| StdMutex::new(BTreeSet::new()));
        {
            let mut set = owned
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !set.insert(key.clone()) {
                warn!(
                    origin = "in-process",
                    "a desk already holds the in-process folder claim"
                );
                return Err("another desk is working in this folder".to_owned());
            }
        }
        let result = (|| -> Result<File, String> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(folder.join("desk.lock"))
                .map_err(|_| "the desk folder could not be locked".to_owned())?;
            file.try_lock().map_err(|_| {
                warn!(
                    origin = "filesystem",
                    "another desk holds the folder file lock"
                );
                "another desk is working in this folder".to_owned()
            })?;
            Ok(file)
        })();
        match result {
            Ok(file) => Ok(Self { file, key }),
            Err(error) => {
                if let Ok(mut set) = owned.lock() {
                    set.remove(&key);
                }
                Err(error)
            }
        }
    }
}

#[cfg(test)]
impl FolderLock {
    /// Whether this process currently holds the in-process claim for a folder.
    fn claimed(folder: &Path) -> bool {
        let key = Self::key(folder);
        let owned = OWNED_FOLDERS.get_or_init(|| StdMutex::new(BTreeSet::new()));
        owned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&key)
    }
}

impl Drop for FolderLock {
    fn drop(&mut self) {
        // A concurrent fork can temporarily inherit the open file description.
        // Relinquish the OS lease before making the in-process slot available.
        let _ = self.file.unlock();
        if let Some(owned) = OWNED_FOLDERS.get()
            && let Ok(mut set) = owned.lock()
        {
            set.remove(&self.key);
        }
    }
}

/// Work until `stop` changes. `state_root` selects the activated fleet policy
/// in the server; `None` reads the draft `orchestration/fleet.yml` of the folder.
pub async fn run(folder: PathBuf, state_root: Option<PathBuf>, mut stop: watch::Receiver<bool>) {
    let mut shift = Shift::default();
    let mut tick = tokio::time::interval(EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut trouble = Some("just started".to_owned());
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            Some(ended) = shift.jobs.join_next_with_id() => shift.end(ended),
            _ = tick.tick() => {
                let now = shift.round(&folder, state_root.as_deref()).await.err();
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

/// What is going on right now. Losing it loses no result.
#[derive(Default)]
struct Shift {
    paseo: Option<Arc<dyn PaseoTransport>>,
    /// Each review says whether a company refused more work and which model.
    jobs: JoinSet<Refusal>,
    active: HashMap<Id, Open>,
    /// Each model's own limits test and hour of rest.
    safety: probe::Safety,
    /// Only when a company refused and the result did not say which model.
    paused_until: Option<Timestamp>,
    /// One room is prepared and opened at a time; reviews still run side by side.
    rooms: Arc<Mutex<()>>,
    /// The omitted routes as they were last written to the log.
    omitted_logged: Vec<String>,
    /// The day's allowance, shared by every job of this desk run.
    daily: Option<Arc<check::Daily>>,
    daily_folder: PathBuf,
    /// The folder lock held while jobs of this shift are live.
    lease: Option<Weak<FolderLock>>,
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
        self.active.remove(&id);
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

    async fn round(&mut self, folder: &Path, state_root: Option<&Path>) -> Result<(), String> {
        let config = Arc::new(DeskConfig::from_folder(folder)?);
        let live = config
            .settings
            .live
            .clone()
            .ok_or("it has no `live` settings")?;
        if live.folder.join("STOP").exists() {
            return Err("the STOP file is there".to_owned());
        }
        let owner = fs::metadata(&live.folder)
            .map_err(|_| "its folder is not there")?
            .uid();
        let lease = match self.lease.as_ref().and_then(Weak::upgrade) {
            Some(lease) => {
                if !lease.matches(&live.folder) {
                    return Err(
                        "the desk folder changed while reviews are still running".to_owned()
                    );
                }
                lease
            }
            None => {
                let lease = Arc::new(FolderLock::acquire(&live.folder)?);
                self.lease = Some(Arc::downgrade(&lease));
                lease
            }
        };
        let idle = self.jobs.is_empty() && self.active.is_empty();
        if self.daily.is_some() && !idle && self.daily_folder != live.folder {
            return Err("the desk folder changed while reviews are still running".to_owned());
        }
        if !live.replaces.is_empty() {
            refuse_second_desk(owner, &live.replaces).await?;
        }
        let paseo = match &self.paseo {
            Some(paseo) => Arc::clone(paseo),
            None => {
                let command = live.paseo.to_str().ok_or("the paseo path is not text")?;
                let paseo: Arc<dyn PaseoTransport> =
                    Arc::new(session::paseo(command, "kontor-review-desk")?.with_review_history());
                Arc::clone(self.paseo.insert(paseo))
            }
        };
        let server = paseo.server_identity().await.map_err(|e| e.to_string())?;
        if server.server_id != live.server {
            return Err("its settings belong to another computer".to_owned());
        }

        let now = Timestamp::now();
        let policy = plan::load_policy(folder, state_root)?;
        let host = plan::load_host(folder)?;
        let plan = plan::models(&config.settings, &policy, &host, now);
        let omitted: Vec<String> = plan.omitted.iter().map(plan::Omitted::line).collect();
        if omitted != self.omitted_logged {
            if omitted.is_empty() {
                info!("no model is left out of the review desk");
            } else {
                for line in &omitted {
                    warn!(detail = %line, "a model is left out of the review desk");
                }
            }
            self.omitted_logged = omitted;
        }

        let paused = self.paused_until.is_some_and(|until| now < until);
        let mut unavailable = None;
        let mut models = plan.models.clone();
        let passed_reviewers;
        let mut passed_advisors: BTreeMap<String, Vec<Model>> = BTreeMap::new();
        if !paused {
            self.safety.new_version(&format!("{:?}", server.version));
            let companies = &config.settings.companies;
            passed_reviewers = self
                .safety
                .test_list(
                    &*paseo,
                    &live.project,
                    &live.folder,
                    &plan.models.reviewer,
                    now,
                    companies,
                )
                .await;
            for advisor in &config.settings.advisors {
                let list = plan
                    .models
                    .advisors
                    .get(advisor)
                    .cloned()
                    .unwrap_or_default();
                let passed = self
                    .safety
                    .test_list(&*paseo, &live.project, &live.folder, &list, now, companies)
                    .await;
                passed_advisors.insert(advisor.clone(), passed);
            }
        } else {
            passed_reviewers = self.safety.passed(&plan.models.reviewer, now);
            for advisor in &config.settings.advisors {
                let list = plan
                    .models
                    .advisors
                    .get(advisor)
                    .cloned()
                    .unwrap_or_default();
                passed_advisors.insert(advisor.clone(), self.safety.passed(&list, now));
            }
        }
        let (selected, fully_covered) =
            plan::select_reviewers(&config.settings, &passed_reviewers, &passed_advisors);
        if !paused {
            if selected.is_empty() {
                unavailable = Some(no_checker_reason(
                    &self.safety,
                    &plan,
                    &passed_reviewers,
                    now,
                ));
            } else {
                models.reviewer = selected.clone();
                models.advisors = passed_advisors.clone();
            }
        }
        let reviewer_mode = if selected.is_empty() {
            "none"
        } else if fully_covered {
            "covered"
        } else {
            "general"
        };
        let missing_advisors = if reviewer_mode == "none" {
            Vec::new()
        } else {
            plan::missing_advisors(&config.settings, &selected, &passed_advisors)
        };
        let availability = Availability {
            reviewer: reviewer_mode.to_owned(),
            missing_advisors: seats_for(&config, &missing_advisors),
            at: now,
        };

        let policy = policy_token(&config, &plan.models);
        let forge = Forge {
            gh: live.gh.clone(),
        };
        let all = forge.open(&live.repositories).await?;
        let daily = if self.daily.is_none() || idle {
            let daily = check::Daily::new(Some(live.folder.clone()), live.sessions_per_day);
            lower_daily(&daily, &live.folder, live.sessions_per_day)?;
            self.daily = Some(Arc::clone(&daily));
            self.daily_folder = live.folder.clone();
            daily
        } else {
            let daily = Arc::clone(
                self.daily
                    .as_ref()
                    .ok_or("the daily allowance is not ready")?,
            );
            lower_daily(&daily, &live.folder, live.sessions_per_day)?;
            daily
        };

        let job = Arc::new(Job {
            config,
            models,
            live,
            paseo,
            forge,
            rooms: Arc::clone(&self.rooms),
            daily,
            policy,
            _lease: lease,
        });
        let available = !paused && unavailable.is_none();
        let mut held = BTreeMap::new();
        let mut ready = Vec::new();
        for open in all.iter() {
            let reference = open.reference();
            if (self.active.values()).any(|active| active.reference() == reference) {
                continue;
            }
            let mut found = decision(&job.live.folder, &job.policy, open, now, false, &job.models);
            if !available {
                match found {
                    Decision::Blocked { reason, error } => {
                        held.insert(reference, Held { reason, error });
                    }
                    Decision::CheckPublication => {
                        held.insert(
                            reference,
                            Held {
                                reason: "the earlier review post could not be confirmed".to_owned(),
                                error: UNCONFIRMED_ERROR,
                            },
                        );
                    }
                    Decision::Recover => {
                        held.insert(
                            reference,
                            Held {
                                reason:
                                    "the earlier review publication is waiting for confirmation"
                                        .to_owned(),
                                error: UNCONFIRMED_ERROR,
                            },
                        );
                    }
                    _ => {}
                }
                continue;
            }
            if matches!(found, Decision::CheckPublication) {
                match job.forge.one(&open.pr.repository, open.pr.number).await {
                    Ok(deep) => {
                        found =
                            decision(&job.live.folder, &job.policy, &deep, now, true, &job.models);
                    }
                    Err(error) => {
                        warn!(
                            detail = %error,
                            "the review post could not be checked on a deeper read"
                        );
                        found = Decision::Blocked {
                            reason: "the earlier review post could not be confirmed".to_owned(),
                            error: UNCONFIRMED_ERROR,
                        };
                    }
                }
            }
            match found {
                Decision::Skip | Decision::CheckPublication => continue,
                Decision::Blocked { reason, error } => {
                    held.insert(reference, Held { reason, error });
                    continue;
                }
                _ => ready.push(open),
            }
        }
        for open in ready {
            if self.jobs.len() >= job.live.at_once {
                break;
            }
            let task = self.jobs.spawn(Arc::clone(&job).run(open.clone()));
            self.active.insert(task.id(), open.clone());
        }
        let active: Vec<&Open> = self.active.values().collect();
        replace(
            &job.live.folder.join("state.json"),
            &overview(&all, &active, &held, now, &availability),
        )?;
        job.close_rooms(&all, &active).await?;
        unavailable.map_or(Ok(()), Err)
    }
}

/// One desk-wide availability snapshot derived fresh from the current eligible
/// reviewer and advisor lists. A later healthy snapshot overwrites every gap.
#[derive(Debug, Clone, serde::Serialize)]
struct Availability {
    reviewer: String,
    missing_advisors: Vec<String>,
    at: Timestamp,
}

/// A seat label safe to show on the board: bounded ASCII tokens only, never
/// arbitrary role text, model names, hosts or paths. Anything outside the
/// closed shape is replaced by a generic word, never copied through.
fn safe_seat(text: &str) -> String {
    let trimmed = text.trim();
    let valid = !trimmed.is_empty()
        && trimmed.chars().count() <= 24
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '_' || c == '-');
    if valid {
        trimmed.to_owned()
    } else {
        "specialist".to_owned()
    }
}

fn seats_for(config: &DeskConfig, advisors: &[String]) -> Vec<String> {
    let mut seats = Vec::new();
    for advisor in advisors {
        let seat = safe_seat(config.book.seat(advisor));
        if !seats.contains(&seat) {
            seats.push(seat);
        }
    }
    seats
}

/// Says why no reviewer passed the current limits checks. Route and model
/// detail stays in the daemon log and is never written to the board state.
fn no_checker_reason(
    safety: &probe::Safety,
    plan: &Plan,
    passed_reviewers: &[Model],
    now: Timestamp,
) -> String {
    let mut parts: Vec<String> = plan.omitted.iter().map(plan::Omitted::line).collect();
    for reviewer in &plan.models.reviewer {
        let name = format!("{}/{}", reviewer.company, reviewer.model);
        if !passed_reviewers.contains(reviewer) {
            let why = safety
                .why_not(reviewer, now)
                .unwrap_or_else(|| "not available".to_owned());
            parts.push(format!("{name}: {why}"));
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
fn not_checked(config: &DeskConfig, review: &Review, files: &[room::ChangedFile]) -> Vec<String> {
    let mut found = Vec::new();
    let missing: Vec<&str> = review
        .consultations
        .iter()
        .filter(|consultation| consultation.report.is_err())
        .map(|consultation| config.book.seat(&consultation.specialist))
        .collect();
    if !missing.is_empty() {
        found.push(format!("specialist missing: {}", missing.join(", ")));
    }
    let unreadable: Vec<&str> = files
        .iter()
        .filter(|file| !file.readable)
        .map(|file| file.path.as_str())
        .filter(|path| !config.settings.no_text.0.is_match(path))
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
pub(crate) fn replace(file: &Path, content: &Value) -> Result<(), String> {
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
    held: &BTreeMap<String, Held>,
    now: Timestamp,
    availability: &Availability,
) -> Value {
    let (mut shown, mut seen, mut failed, mut held_out) = (
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
    );
    let mut queue = Vec::new();
    for open in all.iter().filter(|open| open.ready) {
        let (reference, key) = (open.reference(), room::ticket(&open.pr.title));
        let hold = held.get(&reference);
        let entry = match hold {
            Some(held) => json!({"status": "open", "key": key, "repo": open.pr.repository,
                "held": held.reason, "reason": held.reason}),
            None => json!({"status": "open", "key": key, "repo": open.pr.repository}),
        };
        seen.insert(reference.clone(), entry);
        if let Some(held) = hold {
            held_out.insert(
                reference.clone(),
                json!({"key": key, "repo": open.pr.repository, "reason": held.reason,
                    "error": held.error, "at": now}),
            );
            failed.insert(
                reference,
                json!({"key": key, "failed_at": now, "error": held.error}),
            );
            continue;
        }
        let stage = match &open.mark {
            _ if active.iter().any(|a| a.reference() == reference) => "reviewing",
            Some(mark) if mark.state == "SUCCESS" => "done",
            Some(mark)
                if mark.state == "FAILURE"
                    || (mark.state == "PENDING" && mark.text.starts_with(PERSON)) =>
            {
                "waiting for author"
            }
            Some(mark) if mark.state == "ERROR" => {
                // Paseo strips this prefix from desk errors. Without it the
                // panel treats the status as a workspace setup failure.
                let error = if mark.text.starts_with(PARTIAL_REVIEW) {
                    format!("Not reviewed: {}", mark.text)
                } else {
                    mark.text.clone()
                };
                failed.insert(
                    reference,
                    json!({"key": key, "failed_at": mark.at, "error": error}),
                );
                continue;
            }
            _ => {
                if open.waits(now) {
                    queue.push(json!({"pr": reference, "since": open.committed}));
                }
                continue;
            }
        };
        let at = open.mark.as_ref().map(|mark| mark.at);
        shown.insert(
            reference,
            json!({"stage": stage, "repo": open.pr.repository, "key": key, "draft": false,
                "github_head": open.pr.head, "head_sha": open.pr.head, "last_event_at": at,
                "reviewed_at": at.filter(|_| stage != "reviewing")}),
        );
    }
    json!({"schema_version": 1, "updated_at": now, "active": shown, "seen": seen, "queue": queue,
        "failed": failed, "held": held_out, "availability": availability})
}

/// A stable fingerprint of everything in the review policy that can change a
/// result, independent of temporary model availability.
fn policy_token(config: &DeskConfig, models: &Models) -> String {
    let mut text = String::new();
    let settings = &config.settings;
    text.push_str(&format!(
        "reviewer={}|advisors={:?}|max={}|companies={:?}|timeout={}|skip={}|notext={}\n",
        settings.reviewer,
        settings.advisors,
        settings.max_advisors,
        settings.companies,
        settings.timeout_minutes,
        settings.rules_skip.0.as_str(),
        settings.no_text.0.as_str()
    ));
    for rule in &settings.rules {
        let path = rule.path.as_ref().map_or("", |pattern| pattern.0.as_str());
        let code = rule.code.as_ref().map_or("", |pattern| pattern.0.as_str());
        text.push_str(&format!(
            "rule={}|{}|{}|{}\n",
            rule.advisor, rule.reason, path, code
        ));
    }
    let reviewer = &config.book.reviewer;
    text.push_str(&format!(
        "reviewer-role={}|{}|{}\n",
        reviewer.personality,
        reviewer.looks_for.as_deref().unwrap_or(""),
        reviewer.skill_text()
    ));
    for (name, role) in &config.book.advisors {
        text.push_str(&format!(
            "advisor={name}|{}|{}|{:?}|{}|{}|{}\n",
            role.seat,
            role.settles,
            role.harms,
            role.personality,
            role.looks_for,
            role.skill_text()
        ));
    }
    let model = |model: &Model| {
        format!(
            "{}:{}:{}:{}",
            model.company,
            model.provider,
            model.model,
            model.effort.as_deref().unwrap_or("")
        )
    };
    for reviewer in &models.reviewer {
        text.push_str(&format!("reviewer-model={}\n", model(reviewer)));
    }
    for (name, list) in &models.advisors {
        for advisor in list {
            text.push_str(&format!("advisor-model={name}={}\n", model(advisor)));
        }
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Lower the shared daily budget under the same lock as every spend, counting
/// the durable ledger and legacy log entries freshly at that moment.
fn lower_daily(daily: &check::Daily, folder: &Path, per_day: usize) -> Result<(), String> {
    let log_path = folder.join(LOG);
    daily.lower_to_with(per_day, || {
        let log = match fs::read_to_string(&log_path) {
            Ok(log) => log,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.to_string()),
        };
        let spends = check::spend_times(folder)?;
        let now = Timestamp::now();
        Ok(sessions_used(&spends, &log, now))
    })
}

/// Sessions recorded in the log that are still counted, skipping new ledger
/// lines when their durable spend files are already counted.
fn sessions_from_log(log: &str, now: Timestamp, skip_ledger: bool) -> usize {
    let mut sessions = 0;
    for line in log.lines() {
        let line: Value = serde_json::from_str(line).unwrap_or_default();
        if skip_ledger && line["ledger"] == true {
            continue;
        }
        let at = line["at"].as_str().and_then(|at| at.parse().ok());
        if at.is_none_or(|at: Timestamp| at < now - 24.hours()) {
            continue;
        }
        sessions += if line["event"] == "start" {
            1
        } else {
            usize::try_from(line["specialists"].as_u64().unwrap_or(0)).unwrap_or(0)
        };
    }
    sessions
}

/// All actual session spends in the last 24 hours: durable ledger entries plus
/// old pre-ledger log lines only, so each launch is counted once on restart.
fn sessions_used(spends: &[Timestamp], log: &str, now: Timestamp) -> usize {
    let cutoff = now - 24.hours();
    let durable = spends.iter().filter(|at| **at >= cutoff).count();
    durable + sessions_from_log(log, now, true)
}

/// One held publication and the short text shown in the overview failure map.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    reason: String,
    error: &'static str,
}

/// What admission decided from the saved attempt before any GitHub shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Decision {
    Skip,
    Restore,
    RestoreHold,
    Recover,
    Work,
    Hold {
        reason: String,
        keep_record: bool,
    },
    /// A visible local hold without a worker or any GitHub write.
    Blocked {
        reason: String,
        error: &'static str,
    },
    /// The shallow scan could not see an outstanding post; read deeper first.
    CheckPublication,
}

fn inspect_record(
    folder: &Path,
    pr: &room::PullRequest,
) -> Result<Option<attempt::Record>, String> {
    match attempt::draft_evidence(folder, pr) {
        Ok(true) => {
            return Err("older draft review evidence is present for this pull request".to_owned());
        }
        Ok(false) => {}
        Err(_) => return Err("the review folder could not be read".to_owned()),
    }
    attempt::read(folder, pr).map_err(|error| {
        warn!(detail = %error, "the review attempt record could not be read");
        "the earlier review record could not be read".to_owned()
    })
}

/// Whether the current read shows the exact frozen status of a publication.
fn pinned_status(open: &Open, publication: &attempt::Publication) -> bool {
    open.pr.head == publication.head
        && open.mark.as_ref().is_some_and(|mark| {
            mark.state.eq_ignore_ascii_case(&publication.state)
                && mark.text == publication.text
                && mark.token.as_deref() == Some(publication.token.as_str())
        })
}

/// Whether a definitively refused status has waited its hour and may try once.
fn publication_retry_due(publication: &attempt::Publication, now: Timestamp) -> bool {
    let Some(retry_after) = publication.retry_after.as_deref() else {
        return true;
    };
    retry_after.parse::<Timestamp>().is_ok_and(|at| now >= at)
}

/// Whether this pull request and policy still match the frozen publication.
fn publication_matches(
    open: &Open,
    record: &attempt::Record,
    publication: &attempt::Publication,
    policy: &str,
) -> Result<(), &'static str> {
    if publication.attempt != record.attempt
        || publication.repository != open.pr.repository
        || publication.number != open.pr.number
        || publication.base != open.pr.base
        || publication.head != open.pr.head
        || publication.title != open.pr.title
        || publication.body != open.pr.body
    {
        return Err("the pull request changed while the earlier result was being published");
    }
    if publication.policy != record.policy || (!record.policy.is_empty() && record.policy != policy)
    {
        return Err("the review policy changed while the earlier result was being published");
    }
    Ok(())
}

/// Whether the commit already shows a hold result.
fn hold_visible(open: &Open) -> bool {
    open.mark.as_ref().is_some_and(|mark| {
        (mark.state == "PENDING" && mark.text.starts_with(PERSON)) || mark.state == "FAILURE"
    })
}

/// Never post a second unsettled-attempt hold for one commit. If the hold post
/// is already there but its status mark is missing, restore the mark instead.
fn settle_hold(open: &Open, reason: &str, keep_record: bool) -> Decision {
    if hold_visible(open) {
        return Decision::Skip;
    }
    if open.has_hold_post() {
        return Decision::RestoreHold;
    }
    Decision::Hold {
        reason: reason.to_owned(),
        keep_record,
    }
}

/// The single admission and recovery decision for a pull request.
fn decision(
    folder: &Path,
    policy: &str,
    open: &Open,
    now: Timestamp,
    deep: bool,
    models: &Models,
) -> Decision {
    if !open.open || !open.ready {
        return Decision::Skip;
    }
    let waiting = open.waits(now);
    let latest_order = open.latest_order();
    let ordered_after_mark =
        latest_order.is_some_and(|at| open.mark.as_ref().is_none_or(|mark| at > mark.at));
    let record = match inspect_record(folder, &open.pr) {
        Ok(record) => record,
        Err(reason) => {
            return if waiting || hold_visible(open) || open.has_hold_post() {
                settle_hold(open, &reason, false)
            } else {
                Decision::Skip
            };
        }
    };
    let Some(record) = record else {
        let restore_hold = open.has_hold_post() && !ordered_after_mark;
        if !waiting && !restore_hold && !hold_visible(open) {
            return Decision::Skip;
        }
        return if open
            .mark
            .as_ref()
            .is_some_and(|mark| mark.state == "PENDING" && !mark.text.starts_with(PERSON))
            || restore_hold
            || hold_visible(open)
        {
            settle_hold(open, "the earlier review attempt has no record", false)
        } else {
            Decision::Work
        };
    };
    if let Some(publication) = &record.publication {
        if !publication_retry_due(publication, now) {
            return Decision::Blocked {
                reason: "the earlier review status was refused; retrying in an hour".to_owned(),
                error: REFUSED_RETRY_ERROR,
            };
        }
        if let Err(reason) = publication_matches(open, &record, publication, policy) {
            return Decision::Blocked {
                reason: reason.to_owned(),
                error: UNCONFIRMED_ERROR,
            };
        }
        if publication.status_attempted && !pinned_status(open, publication) {
            return Decision::Blocked {
                reason: "the earlier review status could not be confirmed".to_owned(),
                error: UNCONFIRMED_ERROR,
            };
        }
        if publication.post && !open.has_attempt_post(&publication.token) {
            if !deep {
                return Decision::CheckPublication;
            }
            return Decision::Blocked {
                reason: "the earlier review post could not be confirmed".to_owned(),
                error: UNCONFIRMED_ERROR,
            };
        }
        return Decision::Recover;
    }
    let inputs = record.same_inputs(&open.pr);
    let policy_ok = record.policy.is_empty() || record.policy == policy;
    let newer_order = latest_order.is_some_and(|at| record.order_at().is_none_or(|seen| at > seen));
    let retry_due = open
        .mark
        .as_ref()
        .is_some_and(|mark| now > mark.at + 1.hour());
    if !inputs || !policy_ok {
        if record.finished {
            return Decision::Work;
        }
        if record.has_started() {
            return if waiting || open.mark.is_none() || hold_visible(open) || open.has_hold_post() {
                settle_hold(open, "the earlier review attempt was interrupted", true)
            } else {
                Decision::Skip
            };
        }
        if newer_order {
            return Decision::Work;
        }
        let base_same = record.base == open.pr.base;
        let head_same = record.head == open.pr.head;
        let text_same = record.title == open.pr.title && record.body == open.pr.body;
        if policy_ok && base_same && (!head_same || !text_same) {
            return Decision::Work;
        }
        return if waiting
            || open.mark.is_none()
            || retry_due
            || hold_visible(open)
            || open.has_hold_post()
        {
            settle_hold(open, "the earlier review attempt is not settled", false)
        } else {
            Decision::Skip
        };
    }
    if record.finished {
        if newer_order {
            return Decision::Work;
        }
        if waiting {
            return if open.posted().is_some() {
                Decision::Restore
            } else {
                Decision::Work
            };
        }
        return Decision::Skip;
    }
    if record.has_started() {
        return if waiting || open.mark.is_none() || hold_visible(open) || open.has_hold_post() {
            settle_hold(open, "the earlier review attempt was interrupted", true)
        } else {
            Decision::Skip
        };
    }
    // An outage is not a failed session. Only wake when a previously
    // missing role can run independently of the accepted reviewer.
    if !newer_order
        && !record.waiting_for.is_empty()
        && let Some(seat) = record.checker.as_ref().and_then(|c| c.seat.as_ref())
    {
        let ready = record.waiting_for.iter().any(|role| {
            models
                .advisors
                .get(role)
                .is_some_and(|routes| routes.iter().any(|route| route.independent_of(&seat.model)))
        });
        return if ready {
            Decision::Work
        } else {
            Decision::Skip
        };
    }
    if newer_order || waiting || retry_due || record.checker.is_none() {
        Decision::Work
    } else {
        Decision::Skip
    }
}

fn spent(log: &str, head: &str, now: Timestamp) -> (usize, usize) {
    let (mut sessions, mut tries) = (0, 0);
    for line in log.lines() {
        let line: Value = serde_json::from_str(line).unwrap_or_default();
        let at = line["at"].as_str().and_then(|at| at.parse().ok());
        if at.is_none_or(|at: Timestamp| at < now - 24.hours()) {
            continue;
        }
        let started = line["event"] == "start";
        if line["head"] == head {
            // A complete review, including a yellow one, starts the count again.
            let person = line["mark"]
                .as_str()
                .is_some_and(|mark| mark.starts_with(PERSON));
            let whole =
                !started && (person || line["failures"].as_array().is_some_and(Vec::is_empty));
            tries = if whole {
                0
            } else {
                tries + usize::from(started)
            };
        }
        // The checker counts at the start, so a review that breaks off counts.
        sessions += if started {
            1
        } else {
            usize::try_from(line["specialists"].as_u64().unwrap_or(0)).unwrap_or(0)
        };
    }
    (sessions, tries)
}

fn not_reviewed(reason: &str, retry: Retry) -> String {
    incomplete_text("Not reviewed", reason, retry)
}

fn incomplete_text(prefix: &str, reason: &str, retry: Retry) -> String {
    let end = match retry {
        Retry::Never => "",
        Retry::Hour => AGAIN,
        Retry::Soon => SOON,
    };
    retry_text(prefix, reason, end)
}

fn retry_text(prefix: &str, reason: &str, end: &str) -> String {
    // GitHub refuses a longer text, and the end must stay readable.
    let room = 140usize.saturating_sub(prefix.chars().count() + 4 + end.chars().count());
    let reason: String = reason.chars().take(room).collect();
    format!("{prefix}: {reason}. {end}").trim_end().to_owned()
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

/// The result word stored in a review post and a pending publication.
fn result_word(mark: &Mark) -> &'static str {
    match mark {
        Mark::Passed => "passed",
        Mark::ChangesNeeded => "changes",
        Mark::NeedsPerson(_) => "look",
        Mark::NotReviewed(_) => "none",
    }
}

/// The mark for one result, in GitHub's words and in ours.
fn verdict(outcome: &Outcome, retry: Retry) -> (&'static str, String) {
    match (&outcome.mark, outcome.open_questions.len()) {
        (Mark::Passed, 0) => ("success", "Passed".to_owned()),
        (Mark::Passed, open) => ("success", format!("Passed, open questions: {open}")),
        (Mark::ChangesNeeded, _) => (
            "failure",
            format!("Changes needed: {}", outcome.blocking.len()),
        ),
        (Mark::NeedsPerson(reason), _) => ("pending", person_text(reason)),
        (Mark::NotReviewed(reason), _) => ("error", not_reviewed(reason, retry)),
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

/// Everything one review needs.
struct Job {
    config: Arc<DeskConfig>,
    models: Models,
    live: Live,
    paseo: Arc<dyn PaseoTransport>,
    forge: Forge,
    rooms: Arc<Mutex<()>>,
    daily: Arc<check::Daily>,
    policy: String,
    _lease: Arc<FolderLock>,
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

    async fn run(self: Arc<Self>, open: Open) -> Refusal {
        match self.review(&open).await {
            Ok(refusal) => refusal,
            Err((reason, retry)) => {
                warn!(detail = %reason, "the review of {} failed", open.reference());
                let pending = attempt::read(&self.live.folder, &open.pr)
                    .ok()
                    .flatten()
                    .is_some_and(|record| record.publication.is_some());
                if pending {
                    warn!(
                        "the review publication is still pending; its status is left for recovery"
                    );
                    return Refusal::None;
                }
                let text = not_reviewed(&reason, retry);
                if let Err(reason) = self.forge.mark(&open.pr, "error", &text).await {
                    warn!(detail = %reason, "the failure could not be marked");
                }
                Refusal::None
            }
        }
    }

    /// Returns whether a company refused more work and which model. An error
    /// says whether trying again can help.
    async fn review(&self, open: &Open) -> Result<Refusal, (String, Retry)> {
        let pr = &open.pr;
        let now = self
            .forge
            .one(&pr.repository, pr.number)
            .await
            .map_err(|e| (e, Retry::Hour))?;
        match decision(
            &self.live.folder,
            &self.policy,
            &now,
            Timestamp::now(),
            true,
            &self.models,
        ) {
            Decision::Skip => return Ok(Refusal::None),
            Decision::Blocked { reason, .. } => {
                warn!(detail = %reason, "the review publication is held");
                return Ok(Refusal::None);
            }
            Decision::CheckPublication => return Ok(Refusal::None),
            Decision::Restore => {
                let Some(mark) = now.posted() else {
                    return Ok(Refusal::None);
                };
                let (state, text) = restored(mark);
                return self
                    .forge
                    .mark(&now.pr, state, &text)
                    .await
                    .map(|()| Refusal::None)
                    .map_err(|e| (e, Retry::Hour));
            }
            Decision::RestoreHold => {
                let Some(mark) = now.hold_post() else {
                    return Ok(Refusal::None);
                };
                let (state, text) = restored(mark);
                return self
                    .forge
                    .mark(&now.pr, state, &text)
                    .await
                    .map(|()| Refusal::None)
                    .map_err(|e| (e, Retry::Hour));
            }
            Decision::Recover => return self.recover(&now).await,
            Decision::Hold {
                reason,
                keep_record,
            } => {
                let held = if keep_record {
                    match attempt::read(&self.live.folder, &now.pr) {
                        Ok(Some(record)) => self.hold_record(&now, &record, &reason).await,
                        _ => self.hold(&now, &reason).await,
                    }
                } else {
                    self.hold(&now, &reason).await
                };
                return held.map_err(|e| (e, Retry::Hour));
            }
            Decision::Work => {}
        }
        let log = match fs::read_to_string(self.live.folder.join(LOG)) {
            Ok(log) => log,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err((error.to_string(), Retry::Hour)),
        };
        let started = Timestamp::now();
        let (_, tries) = spent(&log, &now.pr.head, started);
        if tries >= MOST_TRIES {
            return Err(("it failed too often today".to_owned(), Retry::Never));
        }
        let again = tries + 1 < MOST_TRIES;
        self.work(&now, started, again).await.map_err(|reason| {
            let retry = if reason == DAILY_LIMIT || reason == check::STOPPED || again {
                Retry::Hour
            } else {
                Retry::Never
            };
            (reason, retry)
        })
    }

    async fn work(&self, open: &Open, started: Timestamp, again: bool) -> Result<Refusal, String> {
        let (pr, reference) = (&open.pr, open.reference());
        let folder = self.live.folder.clone();
        match attempt::draft_evidence(&folder, pr) {
            Ok(true) => {
                return self
                    .hold(
                        open,
                        "older draft review evidence is present for this pull request",
                    )
                    .await;
            }
            Ok(false) => {}
            Err(_) => {
                return self.hold(open, "the review folder could not be read").await;
            }
        }
        let existing = match attempt::read(&folder, pr) {
            Ok(record) => record,
            Err(error) => {
                warn!(detail = %error, "the review attempt record could not be read");
                return self
                    .hold(open, "the earlier review record could not be read")
                    .await;
            }
        };
        let latest_order = open.latest_order().map(|at| at.to_string());
        let journal = match existing {
            Some(record) => {
                let inputs = record.same_inputs(pr);
                let policy_ok = record.policy.is_empty() || record.policy == self.policy;
                let newer_order = open
                    .latest_order()
                    .is_some_and(|at| record.order_at().is_none_or(|seen| at > seen));
                if record.publication.is_some() {
                    return self.recover(open).await.map_err(|(reason, _)| reason);
                }
                if record.has_started() {
                    return self
                        .hold_record(open, &record, "the earlier review attempt was interrupted")
                        .await;
                }
                let safe_refresh = !record.finished
                    && policy_ok
                    && record.base == pr.base
                    && (record.head != pr.head
                        || record.title != pr.title
                        || record.body != pr.body);
                if !inputs || !policy_ok {
                    if record.finished || newer_order || safe_refresh {
                        if self.daily.left() == 0 {
                            return Err(DAILY_LIMIT.to_owned());
                        }
                        if let Err(error) = attempt::archive(&folder, pr, &record) {
                            warn!(detail = %error, "the earlier review record could not be preserved");
                            return self
                                .hold(open, "the earlier review record could not be preserved")
                                .await;
                        }
                        match Journal::replace(
                            &folder,
                            pr,
                            &record,
                            started,
                            &self.policy,
                            latest_order.as_deref(),
                        ) {
                            Ok(journal) => journal,
                            Err(error) => {
                                warn!(detail = %error, "the earlier review record could not be replaced");
                                return self
                                    .hold(open, "the earlier review record could not be replaced")
                                    .await;
                            }
                        }
                    } else {
                        return self
                            .hold(open, "the earlier review attempt is not settled")
                            .await;
                    }
                } else if record.finished || newer_order {
                    if self.daily.left() == 0 {
                        return Err(DAILY_LIMIT.to_owned());
                    }
                    if let Err(error) = attempt::archive(&folder, pr, &record) {
                        warn!(detail = %error, "the earlier review record could not be preserved");
                        return self
                            .hold(open, "the earlier review record could not be preserved")
                            .await;
                    }
                    match Journal::replace(
                        &folder,
                        pr,
                        &record,
                        started,
                        &self.policy,
                        latest_order.as_deref(),
                    ) {
                        Ok(journal) => journal,
                        Err(error) => {
                            warn!(detail = %error, "the earlier review record could not be replaced");
                            return self
                                .hold(open, "the earlier review record could not be replaced")
                                .await;
                        }
                    }
                } else {
                    Journal::load(&folder, pr, record)
                }
            }
            None => {
                if open
                    .mark
                    .as_ref()
                    .is_some_and(|mark| mark.state == "PENDING" && !mark.text.starts_with(PERSON))
                {
                    return self
                        .hold(open, "the earlier review attempt has no record")
                        .await;
                }
                if self.daily.left() == 0 {
                    return Err(DAILY_LIMIT.to_owned());
                }
                Journal::create(&folder, pr, started, &self.policy, latest_order.as_deref())?
            }
        };
        self.note(&json!({"event": "start", "at": started, "repository": pr.repository, "number": pr.number, "head": pr.head, "ledger": true}))?;
        self.forge.mark(pr, "pending", "Being reviewed").await?;

        let (folder, asked, earlier) = (self.live.folder.clone(), pr.clone(), open.earlier());
        let turn = self.rooms.lock().await;
        let waiting = journal.snapshot().limited.into_values().next();
        let previous = waiting.as_ref().map(|t| t.room.clone());
        let (room, files) = tokio::task::spawn_blocking(move || match previous {
            Some(name) => room::reopen(&folder, &asked, &name),
            None => room::open(&folder, &asked, earlier.as_deref()),
        })
        .await
        .map_err(|e| e.to_string())??;
        let timeout = Duration::from_secs(self.config.settings.timeout_minutes * 60);
        let companies = &self.config.settings.companies;
        let desk = if let Some(saved) = waiting {
            if fs::read_to_string(workspace_of(&room)).ok().as_deref()
                != Some(saved.workspace.as_str())
            {
                return Err("the limited chat's workspace no longer matches".into());
            }
            Desk::reopen(
                &*self.paseo,
                &self.live.project,
                &room,
                &saved.workspace,
                timeout,
                companies,
            )
            .await?
        } else {
            let title = room::title(&pr.title, &reference);
            let desk = Desk::open(
                &*self.paseo,
                &self.live.project,
                &room,
                &title,
                timeout,
                companies,
            )
            .await?;
            fs::write(workspace_of(&room), desk.workspace()).map_err(|e| e.to_string())?;
            desk
        }
        .with_stop(self.live.folder.join("STOP"));
        drop(turn);
        let labels = BTreeMap::from([
            ("pr".to_owned(), reference),
            ("head".to_owned(), pr.head.clone()),
            ("reviewAttempt".into(), journal.snapshot().attempt),
        ]);
        let review = check::check_with(
            &desk,
            &self.config,
            &self.models,
            &files,
            &labels,
            check::Sharing {
                journal: Some(&journal),
                daily: Arc::clone(&self.daily),
            },
        )
        .await;
        let after = self.forge.one(&pr.repository, pr.number).await?;
        if !forge::same_scope(&after.pr, pr) {
            warn!(
                "the pull request changed while it was being reviewed; its frozen review is not published"
            );
            return Ok(Refusal::None);
        }

        let results = self.live.folder.join("results");
        fs::create_dir_all(&results).map_err(|e| e.to_string())?;
        let name = room.file_name().ok_or("the room has no name")?;
        replace(
            &results.join(format!("{}.json", name.to_string_lossy())),
            &json!({"repository": pr.repository, "number": pr.number, "base": pr.base, "head": pr.head, "workspace": desk.workspace(), "review": review}),
        )?;

        let outcome = &review.outcome;
        let daily = matches!(&outcome.mark, Mark::NotReviewed(reason) if reason == DAILY_LIMIT);
        let stopped =
            matches!(&outcome.mark, Mark::NotReviewed(reason) if reason == check::STOPPED);
        let incomplete = matches!(outcome.mark, Mark::NotReviewed(_))
            && (!review.failures.is_empty() || check::missing_work(&review));
        let mut used: Vec<&Model> = self.models.reviewer.iter().collect();
        for advisor in &self.config.settings.advisors {
            if let Some(list) = self.models.advisors.get(advisor) {
                used.extend(list.iter());
            }
        }
        let refusal = refused(&used, &review.failures);
        let refusal = if incomplete || !matches!(refusal, Refusal::Unknown) {
            refusal
        } else {
            Refusal::None
        };
        let mut waiting_for = Vec::new();
        if incomplete
            && !daily
            && !stopped
            && review.failures.is_empty()
            && let Some((seat, _)) = &review.checker
        {
            for missing in review.consultations.iter().filter(|c| c.report.is_err()) {
                if self
                    .models
                    .advisors
                    .get(&missing.specialist)
                    .is_some_and(|routes| {
                        routes.iter().any(|route| route.independent_of(&seat.model))
                    })
                {
                    waiting_for.clear();
                    break;
                }
                waiting_for.push(missing.specialist.clone());
            }
        }
        let retry = if daily || stopped || !waiting_for.is_empty() {
            Retry::Hour
        } else if !incomplete || !again {
            Retry::Never
        } else {
            match &refusal {
                Refusal::Models(resting)
                    if plan::pair_left(&self.config.settings, &self.models, resting) =>
                {
                    Retry::Soon
                }
                _ => Retry::Hour,
            }
        };
        let partial = check::missing_work(&review) && self.config.settings.max_advisors > 0;
        // A partial result retried for the last time is as final as any other
        // third failure, so it cannot keep retrying the spend check every hour.
        let exhausted = incomplete && !again;
        let mut complete = retry == Retry::Never && (!partial || exhausted);
        if journal.snapshot().has_started() {
            complete = false;
        }
        // After the merge only a blocking problem is worth a comment. A yellow
        // result always posts. Share actionable feedback once during a gap.
        let person = matches!(outcome.mark, Mark::NeedsPerson(_));
        let missed = not_checked(&self.config, &review, &files);
        // A partial review still has an error status and the same receipt word.
        // Keep the retry suffix intact and never infer coverage from error text.
        let progress = match &outcome.mark {
            Mark::NotReviewed(reason) if check::missing_work(&review) => {
                let detail = if daily || stopped {
                    format!("{}. {reason}", missed.join(", "))
                } else {
                    reason.clone()
                };
                Some(if waiting_for.is_empty() {
                    incomplete_text(PARTIAL_REVIEW, &detail, retry)
                } else {
                    retry_text(PARTIAL_REVIEW, &detail, "Waiting for coverage.")
                })
            }
            _ => None,
        };
        let post_text = forge::post_with_progress(
            outcome,
            &pr.head,
            &missed,
            &self.config.book,
            progress.as_deref(),
        )
        .filter(|_| {
            (retry == Retry::Never && (person || after.open || !outcome.blocking.is_empty()))
                || (progress.is_some()
                    && !daily
                    && !stopped
                    && after.open
                    && (!outcome.suggestions.is_empty() || !outcome.open_questions.is_empty())
                    && !after.has_own_post(&pr.head))
        });
        let (state, text) =
            progress.map_or_else(|| verdict(outcome, retry), |text| ("error", text));
        let text: String = text.chars().take(140).collect();
        let token = forge::publication_token(pr);
        let publication = attempt::Publication {
            attempt: journal.snapshot().attempt,
            token: token.clone(),
            result: result_word(&outcome.mark).to_owned(),
            state: state.to_owned(),
            text: text.clone(),
            post: post_text.is_some(),
            status_attempted: false,
            retry_after: None,
            complete,
            failures: review.failures.clone(),
            specialists: review.consultations.len() + review.failures.len(),
            blocking: outcome.blocking.len(),
            questions: outcome.open_questions.len(),
            suggestions: outcome.suggestions.len(),
            open: after.open,
            repository: pr.repository.clone(),
            number: pr.number,
            base: pr.base.clone(),
            head: pr.head.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            policy: self.policy.clone(),
        };
        if let Err(error) = journal.publish_waiting_for(publication.clone(), waiting_for) {
            return Err(format!(
                "the review publication could not be recorded: {error}"
            ));
        }
        if let Some(body) = post_text {
            let body = forge::stamp(body, &token);
            self.forge.post_tagged(pr, &body, &token).await?;
            let before_mark = self.forge.one(&pr.repository, pr.number).await?;
            if !forge::same_scope(&before_mark.pr, pr) {
                warn!(
                    "the pull request changed while its result was being posted; it is not marked"
                );
                return Ok(Refusal::None);
            }
            if !before_mark.has_attempt_post(&token) {
                warn!(
                    "the review post could not be confirmed by its receipt; its status is left pending"
                );
                return Ok(Refusal::None);
            }
        }
        if let Err(error) = journal.publication_attempted() {
            return Err(format!(
                "the review status dispatch could not be recorded: {error}"
            ));
        }
        if let Err(reason) = self.forge.mark_tagged_once(pr, state, &text, &token).await {
            if Forge::clearly_refused(&reason)
                && let Err(error) = journal.publication_refused()
            {
                warn!(detail = %error, "the refused status could not be deferred");
            }
            return Err(reason);
        }
        let started_text = journal.snapshot().started;
        if let Err(error) = self.finish_publication(&journal, &publication, &started_text, &after) {
            warn!(detail = %error, "the review publication could not be settled");
            return Err(error);
        }
        Ok(refusal)
    }

    /// Recover one persisted publication before any new session or blind re-post.
    async fn recover(&self, open: &Open) -> Result<Refusal, (String, Retry)> {
        let folder = &self.live.folder;
        let record = match attempt::read(folder, &open.pr) {
            Ok(Some(record)) => record,
            Ok(None) => return Ok(Refusal::None),
            Err(error) => {
                warn!(detail = %error, "the review attempt record could not be read");
                return self
                    .hold(open, "the earlier review record could not be read")
                    .await
                    .map_err(|e| (e, Retry::Hour));
            }
        };
        let Some(publication) = record.publication.clone() else {
            return Ok(Refusal::None);
        };
        if !publication_retry_due(&publication, Timestamp::now()) {
            return Ok(Refusal::None);
        }
        if let Err(reason) = publication_matches(open, &record, &publication, &self.policy) {
            warn!(detail = reason, "the earlier review publication is held");
            return Ok(Refusal::None);
        }
        if publication.post && !open.has_attempt_post(&publication.token) {
            warn!("the earlier review post could not be confirmed; its status is left pending");
            return Ok(Refusal::None);
        }
        let started_text = record.started.clone();
        let journal = Journal::load(folder, &open.pr, record);
        if publication.status_attempted {
            if !pinned_status(open, &publication) {
                warn!("the earlier review status could not be confirmed; it is left pending");
                return Ok(Refusal::None);
            }
            if let Err(error) = self.finish_publication(&journal, &publication, &started_text, open)
            {
                warn!(detail = %error, "the review publication could not be settled");
                return Err((error, Retry::Hour));
            }
            return Ok(Refusal::None);
        }
        if let Err(error) = journal.publication_attempted() {
            return Err((error, Retry::Hour));
        }
        if let Err(reason) = self
            .forge
            .mark_tagged_once(
                &open.pr,
                &publication.state,
                &publication.text,
                &publication.token,
            )
            .await
        {
            if Forge::clearly_refused(&reason)
                && let Err(error) = journal.publication_refused()
            {
                warn!(detail = %error, "the refused status could not be deferred");
            }
            return Err((reason, Retry::Hour));
        }
        if let Err(error) = self.finish_publication(&journal, &publication, &started_text, open) {
            warn!(detail = %error, "the review publication could not be settled");
            return Err((error, Retry::Hour));
        }
        Ok(Refusal::None)
    }

    /// Append this publication's completion accounting once, then retire its
    /// pending intent. A retry after a local save failure sees the token in the
    /// log and does not account for the same completion twice.
    fn finish_publication(
        &self,
        journal: &Journal,
        publication: &attempt::Publication,
        started: &str,
        open: &Open,
    ) -> Result<(), String> {
        let log = self.live.folder.join(LOG);
        let logged = match fs::read_to_string(&log) {
            Ok(text) => text
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .any(|line| line["event"] == "end" && line["token"] == publication.token.as_str()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(format!("the log could not be read: {error}")),
        };
        if !logged {
            self.note(&json!({
                "event": "end", "at": Timestamp::now(), "started": started,
                "committed": open.committed, "repository": publication.repository,
                "number": publication.number, "head": publication.head,
                "mark": publication.text, "open": publication.open,
                "blocking": publication.blocking, "questions": publication.questions,
                "suggestions": publication.suggestions, "specialists": publication.specialists,
                "failures": publication.failures, "ledger": true, "token": publication.token
            }))?;
        }
        journal
            .published(publication.complete)
            .map_err(|error| format!("the review attempt record could not be settled: {error}"))
    }

    /// A visible yellow hold that waits for a person and changes no record.
    async fn hold(&self, open: &Open, reason: &str) -> Result<Refusal, String> {
        let outcome = Outcome {
            mark: Mark::NeedsPerson(reason.to_owned()),
            blocking: vec![],
            suggestions: vec![],
            open_questions: vec![],
            left_out: vec![],
        };
        self.publish_hold(open, &outcome).await
    }

    /// Hold an interrupted attempt, keeping any accepted blocker and gaps.
    async fn hold_record(
        &self,
        open: &Open,
        record: &attempt::Record,
        reason: &str,
    ) -> Result<Refusal, String> {
        let outcome = check::held_outcome(&self.config, record, reason);
        self.publish_hold(open, &outcome).await
    }

    async fn publish_hold(&self, open: &Open, outcome: &Outcome) -> Result<Refusal, String> {
        let pr = &open.pr;
        let (state, text) = verdict(outcome, Retry::Never);
        if open.has_hold_post() {
            if !hold_visible(open)
                && let Some(mark) = open.hold_post()
            {
                let (state, text) = restored(mark);
                self.forge.mark(pr, state, &text).await?;
            }
            return Ok(Refusal::None);
        }
        if let Some(body) = forge::post(outcome, &pr.head, &[], &self.config.book) {
            self.forge.post(pr, &body).await?;
        }
        self.forge.mark(pr, state, &text).await?;
        Ok(Refusal::None)
    }

    /// Close the rooms nobody needs any more and delete their copies.
    async fn close_rooms(&self, all: &[Open], active: &[&Open]) -> Result<(), String> {
        let folder = self.live.folder.join("rooms");
        let Ok(entries) = fs::read_dir(&folder) else {
            return Ok(());
        };
        let rooms = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        for name in old_rooms(rooms, all, active) {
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
    use crate::forge::{Marked, Post};
    use crate::report::Consultation;
    use crate::room::{ChangedFile, PullRequest};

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
                token: None,
            }),
            posts: vec![],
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
    fn the_durable_spend_ledger_counts_once_with_legacy_logs() {
        let log = concat!(
            "{\"event\":\"start\",\"at\":\"2026-01-20T11:50:00Z\",\"head\":\"h\",\"ledger\":true}\n",
            "{\"event\":\"end\",\"at\":\"2026-01-20T11:51:00Z\",\"head\":\"h\",\"specialists\":2,\"ledger\":true}\n",
            "{\"event\":\"start\",\"at\":\"2026-01-20T11:40:00Z\",\"head\":\"old\"}\n"
        );
        let spends = [now(), now() - 2.hours(), now() - 25.hours()];
        assert_eq!(sessions_used(&spends, log, now()), 3);
        assert_eq!(sessions_used(&[], log, now()), 1);
    }

    #[test]
    fn a_mark_fits_and_keeps_its_end() {
        let text = not_reviewed(&"long ".repeat(60), Retry::Hour);
        assert!(text.chars().count() <= 140 && text.ends_with(AGAIN));
        assert_eq!(not_reviewed("why", Retry::Never), "Not reviewed: why.");
        let text = not_reviewed(&"long ".repeat(60), Retry::Soon);
        assert!(text.chars().count() <= 140 && text.ends_with(SOON));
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
        let mark = |mark| verdict(&outcome(mark), Retry::Hour);
        assert_eq!(mark(Mark::Passed), ("success", "Passed".to_owned()));
        assert_eq!(mark(Mark::ChangesNeeded).0, "failure");
        let (state, text) = mark(Mark::NeedsPerson("nobody can read: a.bin".to_owned()));
        assert_eq!(state, "pending");
        assert!(text.starts_with(PERSON) && text.contains("a.bin"));
        let (state, text) = mark(Mark::NotReviewed("why".to_owned()));
        assert_eq!((state, text.ends_with(AGAIN)), ("error", true));
        let (state, text) = verdict(&outcome(Mark::NotReviewed("why".to_owned())), Retry::Soon);
        assert_eq!((state, text.ends_with(SOON)), ("error", true));
    }

    #[test]
    fn kontor_shows_every_state_with_its_reason() {
        let mut yellow = open(6, Some("PENDING"));
        yellow.mark = Some(Marked {
            state: "PENDING".to_owned(),
            text: format!("{PERSON}: nobody can read: a.bin"),
            at: now(),
            token: None,
        });
        let mut partial = open(7, Some("ERROR"));
        partial.mark.as_mut().unwrap().text =
            "General review complete. Checks pending: REV DB.".to_owned();
        let all = [
            open(1, None),
            open(2, Some("SUCCESS")),
            open(3, Some("FAILURE")),
            open(4, Some("ERROR")),
            open(5, Some("PENDING")),
            yellow,
            partial,
        ];
        let mut held = BTreeMap::new();
        held.insert(
            "name#1".to_owned(),
            Held {
                reason: "the earlier review post could not be confirmed".to_owned(),
                error: UNCONFIRMED_ERROR,
            },
        );
        let availability = Availability {
            reviewer: "covered".to_owned(),
            missing_advisors: vec![],
            at: now(),
        };
        let shown = overview(&all, &[&all[4]], &held, now(), &availability);
        assert!(shown["queue"].as_array().unwrap().is_empty());
        assert_eq!(shown["failed"]["name#1"]["error"], UNCONFIRMED_ERROR);
        assert_eq!(
            shown["held"]["name#1"]["reason"],
            "the earlier review post could not be confirmed"
        );
        assert_eq!(shown["held"]["name#1"]["error"], UNCONFIRMED_ERROR);
        assert_eq!(
            shown["seen"]["name#1"]["held"],
            "the earlier review post could not be confirmed"
        );
        assert!(shown["active"].get("name#1").is_none());
        assert_eq!(shown["active"]["name#2"]["stage"], "done");
        assert_eq!(shown["active"]["name#3"]["stage"], "waiting for author");
        assert_eq!(shown["failed"]["name#4"]["error"], "Not reviewed: why");
        assert_eq!(
            shown["failed"]["name#7"]["error"],
            "Not reviewed: General review complete. Checks pending: REV DB."
        );
        assert_eq!(shown["active"]["name#5"]["stage"], "reviewing");
        assert_eq!(shown["active"]["name#5"]["key"], "KEY-1");
        assert_eq!(shown["active"]["name#6"]["stage"], "waiting for author");
        assert!(shown["failed"].get("name#6").is_none());
        assert_eq!(shown["availability"]["reviewer"], "covered");
        assert!(
            shown["availability"]["missing_advisors"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn pending_publication_priority_and_depth_are_visible_and_non_mutating() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let pr = open(1, Some("PENDING")).pr;
        let journal = Journal::create(folder, &pr, now(), "policy-a", None).unwrap();
        let token = "token-pending".to_owned();
        journal
            .begin_publication(attempt::Publication {
                attempt: journal.snapshot().attempt,
                token: token.clone(),
                result: "passed".to_owned(),
                state: "success".to_owned(),
                text: "Passed".to_owned(),
                post: true,
                status_attempted: false,
                retry_after: None,
                complete: true,
                failures: vec![],
                specialists: 1,
                blocking: 0,
                questions: 0,
                suggestions: 0,
                open: true,
                repository: pr.repository.clone(),
                number: pr.number,
                base: pr.base.clone(),
                head: pr.head.clone(),
                title: pr.title.clone(),
                body: pr.body.clone(),
                policy: "policy-a".to_owned(),
            })
            .unwrap();
        let mut current = open(1, Some("PENDING"));
        current.mark = Some(Marked {
            state: "PENDING".to_owned(),
            text: "Being reviewed".to_owned(),
            at: now(),
            token: None,
        });
        assert_eq!(
            decision(
                folder,
                "policy-a",
                &current,
                now(),
                false,
                &Models::default()
            ),
            Decision::CheckPublication
        );
        assert!(matches!(
            decision(folder, "policy-a", &current, now(), true, &Models::default()),
            Decision::Blocked { reason, .. } if reason.contains("post could not be confirmed")
        ));

        let mut buried = current.clone();
        buried.posts.push(Post {
            by: "desk".to_owned(),
            at: now(),
            body: forge::stamp(
                format!(
                    "Review feedback.\n\n<!-- kontor-pr-desk {} passed -->",
                    pr.head
                ),
                &token,
            ),
            member: true,
            own: true,
        });
        assert_eq!(
            decision(folder, "policy-a", &buried, now(), true, &Models::default()),
            Decision::Recover
        );
        // A newer order waits for this matching publication; recovery does not consume it.
        buried.posts.push(Post {
            by: "tester".to_owned(),
            at: now(),
            body: "/desk review".to_owned(),
            member: true,
            own: false,
        });
        assert_eq!(
            decision(folder, "policy-a", &buried, now(), true, &Models::default()),
            Decision::Recover
        );
        let mut changed = buried.clone();
        changed.pr.title = "Changed title".to_owned();
        assert!(matches!(
            decision(folder, "policy-a", &changed, now(), false, &Models::default()),
            Decision::Blocked { reason, .. } if reason.contains("pull request changed")
        ));
        assert!(matches!(
            decision(folder, "policy-b", &buried, now(), false, &Models::default()),
            Decision::Blocked { reason, .. } if reason.contains("policy changed")
        ));
        journal.publication_refused().unwrap();
        let mut old_mark = buried.clone();
        old_mark.mark = Some(Marked {
            state: "PENDING".to_owned(),
            text: "Being reviewed".to_owned(),
            at: now() - 2.hours(),
            token: None,
        });
        assert!(matches!(
            decision(folder, "policy-a", &old_mark, now(), true, &Models::default()),
            Decision::Blocked { error, .. } if error == REFUSED_RETRY_ERROR
        ));
        assert_eq!(
            decision(
                folder,
                "policy-a",
                &old_mark,
                Timestamp::now() + 2.hours(),
                true,
                &Models::default()
            ),
            Decision::Recover
        );
    }

    #[test]
    fn competing_desks_are_refused_and_a_release_hands_off_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let first = FolderLock::acquire(folder).unwrap();
        assert!(FolderLock::claimed(folder));
        assert_eq!(
            FolderLock::acquire(folder).unwrap_err(),
            "another desk is working in this folder"
        );
        assert!(
            FolderLock::claimed(folder),
            "a refused claim removed the owner"
        );
        let inherited = first.file.try_clone().unwrap();
        drop(first);
        assert!(!FolderLock::claimed(folder));
        drop(FolderLock::acquire(folder).unwrap());
        drop(inherited);

        let external = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join("desk.lock"))
            .unwrap();
        external.try_lock().unwrap();
        assert_eq!(
            FolderLock::acquire(folder).unwrap_err(),
            "another desk is working in this folder"
        );
        assert!(!FolderLock::claimed(folder), "a file refusal left a claim");
        drop(external);
        let again = FolderLock::acquire(folder).unwrap();
        drop(again);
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

    use crate::test_support::config;

    #[test]
    fn what_was_not_checked_is_named_under_changes_needed() {
        let config = config();
        let review = Review {
            risks: vec![],
            checker: None,
            consultations: vec![Consultation {
                specialist: "database".to_owned(),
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
        let missed = not_checked(&config, &review, &files);
        assert_eq!(
            missed,
            [
                "specialist missing: REV DB".to_owned(),
                "nobody can read: a.bin".to_owned()
            ]
        );
        let text = forge::post(&review.outcome, "h", &missed, &config.book).unwrap();
        assert!(text.contains("REV DB") && text.contains("a.bin") && !text.contains("pic.png"));
    }

    #[test]
    fn no_checker_left_says_why() {
        let now = now();
        let first = model("a", "one");
        let second = model("b", "two");
        let mut safety = probe::Safety::default();
        safety.new_version("1");
        safety.rest_hour(&first, now, "limits did not hold");
        let plan = Plan {
            models: Models {
                reviewer: vec![first, second],
                advisors: BTreeMap::new(),
            },
            omitted: vec![],
        };
        let reason = no_checker_reason(&safety, &plan, &[], now);
        assert!(reason.contains("limits did not hold"), "{reason}");
        assert!(
            !reason.contains("no working advisor from another company"),
            "an advisor shortage must not prevent a general review: {reason}"
        );
    }

    #[test]
    fn a_seat_on_the_board_is_bounded_ascii_without_role_text() {
        let config = config();
        assert_eq!(seats_for(&config, &["database".to_owned()]), ["REV DB"]);
        let mut odd = config.clone();
        odd.book.advisors.get_mut("database").unwrap().seat =
            "  REV\tDB /private/path@example  ".to_owned();
        assert_eq!(seats_for(&odd, &["database".to_owned()]), ["specialist"]);
        assert_eq!(safe_seat("--"), "specialist");
        assert_eq!(safe_seat("/private/path"), "specialist");
        assert_eq!(safe_seat("REV API"), "REV API");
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
}

#[cfg(test)]
mod rounds {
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
    use crate::room::PullRequest;
    use crate::test_support::{ORCHESTRATION, ROLES, SETTINGS, activate};

    #[derive(Debug, Clone)]
    enum Says {
        Report(String),
        Refuse,
        Lost,
    }

    #[derive(Debug, Clone)]
    struct Agent {
        id: String,
        workspace: String,
        previous: Vec<String>,
        labels: Value,
        mode: Value,
        effort: Value,
        provider: String,
        model: String,
        seat: String,
        cwd: String,
        options: Value,
        answer: String,
        lost: bool,
        running: usize,
        turn: u64,
        active: bool,
    }

    #[derive(Debug, Default)]
    struct World {
        zero_resumed: bool,
        zero_case: &'static str,
        zero_interim: bool,
        zero_relapse: bool,
        old_paseo: bool,
        switched_running: usize,
        bad_move: bool,
        sends: usize,
        says: BTreeMap<(String, String), Says>,
        probe_fail: Vec<String>,
        stop_fails: bool,
        slow: BTreeMap<String, usize>,
        create_times_out: bool,
        create_gate: Option<Arc<tokio::sync::Notify>>,
        create_release: bool,
        create_active: usize,
        create_max: usize,
        /// (id, project, folder)
        rooms: Vec<(String, String, String)>,
        agents: Vec<Agent>,
        ran: Vec<String>,
        active_reviews: usize,
        max_active_reviews: usize,
        /// Seat and how many review sessions were active when it started.
        started_with: Vec<(String, usize)>,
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
        json!({"id": agent.id,"workspaceId": agent.workspace, "labels":agent.labels,"currentModeId":agent.mode,"effectiveThinkingOptionId":agent.effort, "provider": agent.provider, "model": agent.model, "cwd": agent.cwd,
            "status": status, "runtimeInfo": {"model": agent.model}, "options": agent.options})
    }

    #[async_trait::async_trait]
    impl PaseoTransport for Paseo {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            Ok(serde_json::from_value(json!({"serverId": "srv", "version": if self.0.lock().unwrap().old_paseo {"0.21.0"} else {"0.22.4"},"features":{"agentRequestReceipts":true}})).unwrap())
        }

        async fn run(&self, command: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            let mut world = self.0.lock().unwrap();
            let shown = format!("{command:?}");
            world.ran.push(shown.clone());
            let stop_failed = world.stop_fails && shown.contains("stop");
            Ok(PaseoOutput::new(
                if stop_failed { 1 } else { 0 },
                String::new(),
            ))
        }

        async fn request_unless_stopped(
            &self,
            request: &PaseoRpc,
            stop: &std::path::Path,
        ) -> RuntimeResult<Option<PaseoFrame>> {
            if stop.exists() {
                return Ok(None);
            }
            self.request(request).await.map(Some)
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
                        if probe {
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
                "create_agent_request" => {
                    let config = &message["config"];
                    let provider = text(&config["provider"]);
                    let model = text(&config["model"]);
                    let cwd = text(&config["cwd"]);
                    let seat = text(&config["title"]);
                    let prompt = text(&message["initialPrompt"]);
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
                    let agent = Agent {
                        workspace: text(&message["workspaceId"]),
                        previous: vec![],
                        labels: message["labels"].clone(),
                        mode: config["modeId"].clone(),
                        effort: config["thinkingOptionId"].clone(),
                        id: format!("agent-{}", world.agents.len() + 1),
                        provider,
                        running: if probe {
                            0
                        } else {
                            world.slow.get(&model).copied().unwrap_or(0)
                        },
                        model,
                        seat,
                        cwd,
                        options: config["providerOptions"].clone(),
                        answer,
                        lost: is_lost,
                        turn: 0,
                        active: !probe,
                    };
                    if !probe {
                        let active = world.active_reviews;
                        world.started_with.push((agent.seat.clone(), active));
                        world.active_reviews += 1;
                        world.max_active_reviews =
                            world.max_active_reviews.max(world.active_reviews);
                    }
                    let created = agent_json(&agent, "idle");
                    world.agents.push(agent);
                    json!({"status": "agent_created", "agent": created})
                }
                "agent.provider.switch.request" => {
                    let id = text(&message["agentId"]);
                    let index = world.agents.iter().position(|a| a.id == id).unwrap();
                    let model = text(&message["model"]);
                    let seat = world.agents[index].seat.clone();
                    let says = world.says.get(&(model.clone(), seat.clone())).cloned();
                    let bad = world.bad_move;
                    let running = world.switched_running;
                    let a = &mut world.agents[index];
                    assert!(!a.active);
                    assert!(message["providerOptions"].is_object());
                    a.running = running;
                    a.options = message["providerOptions"].clone();
                    a.mode = message["modeId"].clone();
                    a.effort = message["thinkingOptionId"].clone();
                    if bad {
                        a.options = json!({});
                    }
                    a.previous.push(a.model.clone());
                    a.provider = text(&message["provider"]);
                    a.model = model;
                    a.turn += 1;
                    a.lost = matches!(says, Some(Says::Lost));
                    a.answer = match says {
                        Some(Says::Report(body)) => body,
                        Some(Says::Refuse) => "You've hit your limit".into(),
                        _ if seat == "REV A" => checker("", ""),
                        _ => specialist(0, "cannot_tell"),
                    };
                    json!({"agentId":id,"accepted":true,"agent":agent_json(a,"idle")})
                }
                "fetch_agent_request" => {
                    let id = text(&message["agentId"]);
                    let interim = world.zero_interim && world.sends == 2;
                    if interim {
                        // Finish streaming independently of subsequent timeline reads.
                        world.zero_interim = false;
                    }
                    let (status, finished) = {
                        let agent = world
                            .agents
                            .iter_mut()
                            .find(|agent| agent.id == id)
                            .unwrap();
                        let status = if interim {
                            "running"
                        } else if agent.lost {
                            "lost"
                        } else if agent.running > 0 {
                            agent.running -= 1;
                            "running"
                        } else {
                            "idle"
                        };
                        let finished = status != "running" && agent.active;
                        if finished {
                            agent.active = false;
                        }
                        (status, finished)
                    };
                    if finished {
                        world.active_reviews = world.active_reviews.saturating_sub(1);
                    }
                    if status == "lost" {
                        return Err(lost());
                    }
                    let agent = world.agents.iter().find(|agent| agent.id == id).unwrap();
                    json!({"agent": agent_json(agent, status)})
                }
                "fetch_agent_timeline_request" => {
                    let id = text(&message["agentId"]);
                    let agent = world.agents.iter().find(|agent| agent.id == id).unwrap();
                    let crossing = world.zero_case.starts_with("cross-");
                    let seq = if crossing { 5 } else { agent.turn * 3 + 1 };
                    let mut entries = vec![
                        json!({"item":{"type":"assistant_message","text":agent.answer},"seqStart":seq,"seqEnd":seq}),
                    ];
                    if agent.answer == "You've hit your limit"
                        && agent.provider.starts_with("claude")
                    {
                        let resumed = world.zero_resumed;
                        entries.push(json!({"seqStart":seq+1,"seqEnd":seq+1,"item":{"type":"plugin","pluginId":"zerosub","kind":"zerosub-switch","version":1,"data":{
                            "family":"claude","from":"one","to":if resumed{"two"}else{"one"},"reason":if resumed{"limit"}else{"exhausted"},"outcome":if resumed{"switched"}else{"stayed"},
                            "continued":resumed,"continuedIn":null,"toProvider":null,"toFamily":null}}}));
                        if resumed && world.sends > 0 {
                            let message = if world.zero_case == "quota" {
                                json!({"blocking":[],"questions":[],"unread":[],"suggestions":[{"file":"plain.rs","line":1,"harm":"none","text":"Explain rate_limit","claimed_solved":false}]}).to_string()
                            } else if world.zero_relapse {
                                "You've hit your session limit".to_owned()
                            } else if world.zero_interim && world.sends == 1 {
                                "Working".to_owned()
                            } else {
                                checker("", "")
                            };
                            let mut next = seq + 2;
                            if matches!(world.zero_case, "native" | "foreign") {
                                let text = if world.zero_case == "native" {
                                    "You were interrupted by a usage limit; that has been sorted out. Continue exactly where you left off."
                                } else {
                                    "Do something else."
                                };
                                entries.push(json!({"seqStart":next,"seqEnd":next,"item":{"type":"user_message","text":text}}));
                                next += 1;
                            }
                            if matches!(world.zero_case, "overlap" | "hole") {
                                // A projected call has an opening and closing event.
                                // Interleaved tool calls own the positions between them.
                                entries.push(json!({"seqStart":next,"seqEnd":next+3,
                                    "sourceSeqRanges":[{"startSeq":next,"endSeq":next},{"startSeq":next+3,"endSeq":next+3}],
                                    "item":{"type":"tool_call","callId":"outer"}}));
                                entries.push(json!({"seqStart":next+1,"seqEnd":next+1,"item":{"type":"reasoning"}}));
                                if world.zero_case == "overlap" {
                                    entries.push(json!({"seqStart":next+2,"seqEnd":next+2,"item":{"type":"tool_call","callId":"inner"}}));
                                }
                                next += 4;
                            }
                            if matches!(world.zero_case, "long" | "disjoint") {
                                for _ in 0..48 {
                                    entries.push(json!({"seqStart":next,"seqEnd":next,"item":{"type":"tool_call"}}));
                                    next += 1;
                                }
                            }
                            entries.push(json!({"seqStart":next,"seqEnd":next,"item":{"type":"assistant_message","text":message}}));
                            if world.zero_relapse {
                                entries.push(json!({"seqStart":seq+3,"seqEnd":seq+3,"item":{"type":"plugin","pluginId":"zerosub","kind":"zerosub-switch","version":1,"data":{
                                    "family":"claude","from":"two","to":"two","reason":"exhausted","outcome":"stayed",
                                    "continued":false,"continuedIn":null,"toProvider":null,"toFamily":null}}}));
                            }
                        }
                        world.sends += 1;
                    }
                    if crossing && entries.len() == 3 {
                        // The refusal at 5 is already visible on the middle page,
                        // but only the oldest call can account for position 7.
                        let (start, mut end, rows) = match message["cursor"]["seq"].as_u64() {
                            None => {
                                entries[2]["seqStart"] = json!(9);
                                entries[2]["seqEnd"] = json!(9);
                                (
                                    8,
                                    9,
                                    vec![
                                        json!({"seqStart":8,"seqEnd":8,"item":{"type":"reasoning"}}),
                                        entries[2].clone(),
                                    ],
                                )
                            }
                            Some(8) => (
                                3,
                                7,
                                vec![
                                    json!({"seqStart":3,"seqEnd":3,"item":{"type":"tool_call"}}),
                                    json!({"seqStart":4,"seqEnd":4,"item":{"type":"reasoning"}}),
                                    entries[0].clone(),
                                    entries[1].clone(),
                                ],
                            ),
                            Some(3) => {
                                let finish = if world.zero_case == "cross-hole" {
                                    2
                                } else {
                                    7
                                };
                                (
                                    1,
                                    2,
                                    vec![
                                        json!({"seqStart":1,"seqEnd":1,"item":{"type":"reasoning"}}),
                                        json!({"seqStart":2,"seqEnd":finish,"item":{"type":"tool_call"}}),
                                    ],
                                )
                            }
                            other => panic!("unexpected cursor {other:?}"),
                        };
                        if start == 3 && world.zero_case == "cross-cursor" {
                            end -= 1;
                        }
                        json!({"agentId":id,"direction":message["direction"],"projection":"projected","epoch":"first","entries":rows,
                            "startCursor":{"epoch":"first","seq":start},"endCursor":{"epoch":"first","seq":end},"hasOlder":start>1})
                    } else {
                        let earlier = message["direction"] == "before";
                        let more = entries.len() > 40 && !earlier;
                        if more {
                            entries = entries.split_off(entries.len() - 40);
                        }
                        if earlier {
                            let from = message["cursor"]["seq"].as_u64().unwrap();
                            entries.retain(|e| {
                                e["seqEnd"].as_u64().unwrap()
                                    + u64::from(world.zero_case == "disjoint")
                                    < from
                            });
                        }
                        json!({"agentId":id,"direction":message["direction"],"projection":"projected","epoch":"first","entries":entries,
                        "startCursor":{"epoch":"first","seq":entries[0]["seqStart"]},"hasOlder":more})
                    }
                }
                "set_agent_model_request" => {
                    let id = text(&message["agentId"]);
                    let agent = world.agents.iter_mut().find(|a| a.id == id).unwrap();
                    assert_eq!(message["expectedProvider"], agent.provider);
                    agent.previous.push(agent.model.clone());
                    agent.model = text(&message["modelId"]);
                    json!({"agentId":id,"accepted":true})
                }
                "send_agent_message_request" => {
                    let id = text(&message["agentId"]);
                    let prior = world
                        .agents
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| (a.model.clone(), a.seat.clone()));
                    let response = prior.as_ref().and_then(|p| world.says.get(p)).cloned();
                    if let Some(agent) = world.agents.iter_mut().find(|agent| agent.id == id) {
                        if agent.answer == "You've hit your limit" {
                            if agent.previous.len() <= agent.turn as usize {
                                agent.previous.push(agent.model.clone());
                            }
                            agent.answer = match response {
                                Some(Says::Report(body)) => body,
                                Some(Says::Refuse) => "You've hit your limit".into(),
                                _ => checker("", ""),
                            };
                        }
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

    const FLEET_MODELS: &[(&str, &str, &str)] = &[
        ("chk-a", "claude", "a"),
        ("chk-b", "claude", "b"),
        ("chk-c", "claude", "c"),
        ("spec-a", "claude", "a"),
        ("spec-b", "claude", "b"),
        ("spec-c", "claude", "c"),
        ("extra-a", "claude", "a"),
        ("extra-b", "claude", "b"),
        ("extra-c", "claude", "c"),
        ("codex-a", "codex", "a"),
        ("codex-b", "codex", "b"),
    ];

    fn account(provider: &str, symbol: &str) -> String {
        format!("{provider}-{symbol}")
    }

    const HOST_EXTRA_ACCOUNTS: &[&str] = &["claude-a", "claude-b", "claude-c", "claude-d"];

    fn host_yaml() -> String {
        let mut out = String::from("schema_version: 1\nprovider_accounts:\n");
        for name in HOST_EXTRA_ACCOUNTS {
            let serves = match *name {
                "claude-a" => "{ma: m-a}",
                "claude-b" => "{mb1: m-b}",
                "claude-c" => "{mb2: m-b}",
                _ => "{sc: spec-c}",
            };
            out.push_str(&format!(
                "  {name}:\n    provider: claude\n    harness: paseo\n    native_alias: {name}\n    credential: env:EXAMPLE_{}\n    serves: {serves}\n",
                name.to_uppercase().replace('-', "_")
            ));
        }
        for (symbol, provider, _) in FLEET_MODELS {
            let name = account(provider, symbol);
            out.push_str(&format!(
                "  {name}:\n    provider: {provider}\n    harness: paseo\n    native_alias: {name}\n    credential: env:EXAMPLE_{}\n    serves: {{{symbol}: {symbol}}}\n",
                name.to_uppercase().replace('-', "_")
            ));
        }
        out.push_str("routes:\n");
        for (symbol, provider, _) in FLEET_MODELS {
            let name = account(provider, symbol);
            out.push_str(&format!("  d-{symbol}: [{name}]\n"));
        }
        out.push_str("  da: [claude-a]\n  db: [claude-b]\n  dc: [claude-c]\n  dd: [claude-d]\n");
        out
    }

    fn chain_lines(models: &[&str]) -> String {
        if models.is_empty() {
            return String::new();
        }
        models
            .iter()
            .map(|model| format!("    - [{model}]\n"))
            .collect()
    }

    fn fleet_yaml(plan: &Plan) -> String {
        let mut out = String::from("schema_version: 2\ndomains:\n");
        for (symbol, provider, _) in FLEET_MODELS {
            out.push_str(&format!(
                "  d-{symbol}: {{provider: {provider}, accounts: [{}]}}\n",
                account(provider, symbol)
            ));
        }
        out.push_str("models:\n");
        for (symbol, _, vendor) in FLEET_MODELS {
            out.push_str(&format!(
                "  {symbol}: {{domain: d-{symbol}, id: {symbol}, vendor: {vendor}}}\n"
            ));
        }
        out.push_str("chains:\n");
        out.push_str(&format!("  reviewer:\n{}", chain_lines(plan.reviewer)));
        out.push_str(&format!("  security:\n{}", chain_lines(plan.security)));
        out.push_str(&format!("  database:\n{}", chain_lines(plan.database)));
        out.push_str(&format!("  contracts:\n{}", chain_lines(plan.contracts)));
        out.push_str("bindings:\n  team/pr-review-desk/reviewer: reviewer\n  advisor/security: security\n  advisor/database: database\n  advisor/contracts: contracts\n");
        out
    }

    fn settings_yaml(plan: &Plan, gh: &Path, folder: &Path, repo: &str) -> String {
        let settings = SETTINGS
            .replace("max_advisors: 3", &format!("max_advisors: {}", plan.max))
            .replace(
                "companies: [deepseek, meta, openai, anthropic]",
                &format!("companies: {}", plan.companies),
            );
        format!(
            "{settings}live:\n  server: srv\n  paseo: /bin/false\n  gh: {}\n  project: proj\n  folder: {}\n  repositories: [{}]\n  sessions_per_day: {}\n  at_once: 2\n  replaces: ''\n",
            gh.display(),
            folder.display(),
            repo,
            plan.per_day,
        )
    }

    struct Harness {
        _home: tempfile::TempDir,
        dir: PathBuf,
        config: PathBuf,
        repo: String,
        src: PathBuf,
        remote: PathBuf,
        base: String,
        paseo: Paseo,
    }

    #[derive(Clone, Copy)]
    struct Plan {
        reviewer: &'static [&'static str],
        security: &'static [&'static str],
        database: &'static [&'static str],
        contracts: &'static [&'static str],
        max: usize,
        per_day: usize,
        companies: &'static str,
    }

    const PLAN: Plan = Plan {
        reviewer: &["chk-a", "chk-b"],
        security: &["spec-b", "spec-a"],
        database: &["spec-b", "spec-a"],
        contracts: &["spec-b", "spec-a"],
        max: 3,
        per_day: 100,
        companies: "[a, b, c]",
    };

    impl Harness {
        fn new(plan: &Plan) -> Self {
            let home = tempfile::tempdir().unwrap();
            let dir = home.path().to_path_buf();
            let config = dir.join("config");
            std::fs::create_dir_all(dir.join("desk")).unwrap();
            std::fs::create_dir_all(dir.join("gh-state")).unwrap();
            std::fs::create_dir_all(config.join("orchestration")).unwrap();
            std::fs::create_dir_all(config.join("packs")).unwrap();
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
                "#!/bin/sh\ntmp=\"${{TMPDIR:-/tmp}}/desk-gh-$$\"\nDESK_GH_STATE={} DESK_GH_PATH=\"$2\" DESK_GH_OUT=\"$tmp\" {} --exact live::rounds::gh_stand_in --ignored --nocapture >/dev/null\ncode=$?\ncat \"$tmp\" 2>/dev/null\nrm -f \"$tmp\"\nexit $code\n",
                shell_quote(&dir.join("gh-state")),
                shell_quote(&exe)
            );
            std::fs::write(&gh, script).unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(dir.join("gh-state/state.json"), "{\"prs\": []}").unwrap();
            std::fs::write(
                config.join("orchestration/review-desk.yml"),
                settings_yaml(plan, &gh, &dir.join("desk"), &repo),
            )
            .unwrap();
            std::fs::write(config.join("packs/advisors.yml"), ROLES).unwrap();
            std::fs::write(config.join("orchestration/fleet.yml"), fleet_yaml(plan)).unwrap();
            std::fs::write(
                config.join("orchestration/orchestration.yml"),
                ORCHESTRATION,
            )
            .unwrap();
            std::fs::write(config.join("host.yml"), host_yaml()).unwrap();
            Self {
                _home: home,
                dir,
                config,
                repo,
                src,
                remote,
                base,
                paseo: Paseo::default(),
            }
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.config.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, text).unwrap();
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
            shift.round(&self.config, None).await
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
                .flat_map(|agent| {
                    agent
                        .previous
                        .iter()
                        .chain([&agent.model])
                        .map(|m| (agent.seat.clone(), m.clone()))
                })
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

        fn settings_text(&self, plan: &Plan) -> String {
            settings_yaml(
                plan,
                &self.dir.join("gh"),
                &self.dir.join("desk"),
                &self.repo,
            )
        }

        async fn round_active(&self, shift: &mut Shift, state: &Path) -> Result<(), String> {
            let result = shift.round(&self.config, Some(state)).await;
            Self::drain(shift).await;
            result
        }

        fn log(&self) -> Vec<Value> {
            std::fs::read_to_string(self.dir.join("desk/reviews.jsonl"))
                .unwrap_or_default()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }

        fn results(&self) -> Vec<Value> {
            let mut files: Vec<PathBuf> = std::fs::read_dir(self.dir.join("desk/results"))
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                        .collect()
                })
                .unwrap_or_default();
            files.sort();
            files
                .iter()
                .map(|path| serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
                .collect()
        }

        fn probe_models(&self) -> Vec<String> {
            self.world()
                .agents
                .iter()
                .filter(|agent| agent.cwd.contains("/probe/"))
                .map(|agent| agent.model.clone())
                .collect()
        }

        fn max_active_reviews(&self) -> usize {
            self.world().max_active_reviews
        }

        fn started_with(&self, seat: &str) -> usize {
            self.world()
                .started_with
                .iter()
                .find(|(seen, _)| seen == seat)
                .map_or(0, |(_, active)| *active)
        }

        fn attempt_path(&self, number: u64) -> PathBuf {
            crate::attempt::path(
                &self.dir.join("desk"),
                &PullRequest {
                    repository: self.repo.clone(),
                    number,
                    title: String::new(),
                    body: String::new(),
                    base: self.base.clone(),
                    head: String::new(),
                },
            )
        }
    }

    async fn restart_after_drain(h: &Harness, drained: Shift) -> Shift {
        assert!(drained.jobs.is_empty(), "the drained shift still has jobs");
        assert!(
            drained.active.is_empty(),
            "the drained shift still has active reviews"
        );
        assert!(
            drained.lease.as_ref().and_then(Weak::upgrade).is_none(),
            "the drained shift still holds an upgraded lease"
        );
        let folder = h.dir.join("desk");
        assert!(
            !FolderLock::claimed(&folder),
            "the drained shift still holds the folder claim"
        );
        drop(drained);
        let mut restarted = h.shift();
        for attempt in 0..5 {
            match h.round(&mut restarted).await {
                Ok(()) => return restarted,
                Err(error)
                    if error == "another desk is working in this folder" && attempt + 1 < 5 =>
                {
                    assert!(restarted.jobs.is_empty());
                    assert!(restarted.active.is_empty());
                    assert!(
                        restarted.lease.as_ref().and_then(Weak::upgrade).is_none(),
                        "a retry cannot hold a new lease"
                    );
                    assert!(
                        !FolderLock::claimed(&folder),
                        "a retry cannot hold the folder claim"
                    );
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("the restarted shift failed: {error}"),
            }
        }
        unreachable!("the restarted shift loop returns or panics")
    }

    fn test_timestamp_old() -> String {
        (Timestamp::now() - 2.hours()).to_string()
    }

    fn age_publication_retry(h: &Harness, number: u64) {
        let file = h.attempt_path(number);
        let mut record: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        record["publication"]["retry_after"] = json!((Timestamp::now() - 2.hours()).to_string());
        std::fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
    }

    fn yellow_files() -> Vec<(&'static str, &'static [u8])> {
        vec![
            ("auth.rs", b"let x = 1;\n"),
            ("m.sql", b"select 1;\n"),
            ("blob.bin", b"a\0b"),
        ]
    }

    #[tokio::test]
    async fn three_gaps_stay_yellow_through_restart_and_a_lost_mark() {
        let h = Harness::new(&Plan { max: 0, ..PLAN });
        h.says("chk-a", "REV A", Says::Report(checker("", LEAK_QUESTION)));
        h.pr(1, &yellow_files());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(state, "PENDING");
        assert!(text.starts_with(PERSON));
        let post = h.posts(1)[0].clone();
        for part in ["blob.bin", "REV DB", "auth.rs", " look -->"] {
            assert!(post.contains(part), "{part} missing");
        }
        let sessions = h.reviews().len();
        assert_eq!(sessions, 1, "{:?}", h.reviews());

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
        h.edit(|state| {
            state["prs"][0]["comments"].as_array_mut().unwrap().push(
                json!({"body": "/desk review",
                    "createdAt": Timestamp::now().to_string(), "authorAssociation": "MEMBER",
                    "viewerDidAuthor": false, "author": {"login": "someone"}}),
            );
        });
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), sessions * 2);
        assert_eq!(h.posts(1).len(), 2);
        assert_eq!(h.mark(1).0, "PENDING");
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), sessions * 2);
    }

    fn manual_report() -> String {
        json!({
            "blocking": [], "unread": [], "questions": [],
            "suggestions": [{"file":"guide.md", "line":1, "text":"Warn before switching modes too.",
                "harm":"data", "claimed_solved":false}]
        })
        .to_string()
    }

    #[tokio::test]
    async fn a_manual_warning_is_reviewed_without_a_database_session() {
        let h = Harness::new(&PLAN);
        h.says("chk-a", "REV A", Says::Report(manual_report()));
        h.pr(
            1,
            &[
                ("guide.md", b"Save before switching users.\n"),
                ("index.md", b"See guide.\n"),
            ],
        );
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews(), [("REV A".to_owned(), "chk-a".to_owned())]);
        assert_eq!(h.mark(1).0, "SUCCESS");
        let posts = h.posts(1);
        assert_eq!(posts.len(), 1);
        assert!(posts[0].contains("Suggestions (1)"));
        assert!(posts[0].contains("Warn before switching modes too."));
        assert!(!posts[0].contains("lost data"));
    }

    #[tokio::test]
    async fn a_missing_independent_advisor_keeps_the_general_review_visible() {
        let h = Harness::new(&PLAN);
        h.says("spec-b", "REV DB", Says::Refuse);
        h.says("chk-a", "REV A", Says::Report(manual_report()));
        let head = h.pr(
            1,
            &[
                ("guide.md", b"Save before switching.\n"),
                ("save.sql", b"select 1;\n"),
            ],
        );
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "ERROR");
        assert!(h.mark(1).1.ends_with(SOON));
        assert!(h.mark(1).1.contains("General review complete"));
        assert!(h.mark(1).1.contains("REV DB"));
        let first = h.reviews();
        assert_eq!(
            first,
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV DB".to_owned(), "spec-b".to_owned())
            ]
        );
        h.world().probe_fail.push("spec-b".to_owned());
        h.round(&mut h.shift()).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR");
        assert_eq!(h.reviews(), first);
        assert!(
            text.contains("General review complete") && text.contains("REV DB"),
            "{text}"
        );
        let posts = h.posts(1);
        assert_eq!(posts.len(), 1);
        let post = &posts[0];
        assert!(
            post.starts_with("### PR desk: General review complete"),
            "{post}"
        );
        assert!(post.contains("REV DB") && post.contains("Warn before switching modes too."));
        assert_eq!(forge::desk_marker(post), Some((head.as_str(), "none")));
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
        h.says("spec-b", "REV DB", Says::Lost);
        h.pr(1, &yellow_files());
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(
            (state.as_str(), text.as_str()),
            ("FAILURE", "Changes needed: 1")
        );
        let post = h.posts(1)[0].clone();
        for part in [
            "specialist missing: REV SEC",
            "blob.bin",
            "REV DB",
            " changes -->",
        ] {
            assert!(post.contains(part), "{part} missing");
        }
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
        age_publication_retry(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                "A person must look: nobody can read: blob.bin".to_owned()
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
            provider: "claude-chk-a".to_owned(),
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
            security: &["spec-b", "spec-c"],
            database: &["spec-b", "spec-a"],
            contracts: &["spec-b", "spec-a"],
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
        let h = Harness::new(&PLAN);
        h.write(
            "orchestration/fleet.yml",
            r"schema_version: 2
domains:
  da: {provider: claude, accounts: [claude-a]}
  db: {provider: claude, accounts: [claude-b]}
  dc: {provider: claude, accounts: [claude-c]}
  dd: {provider: claude, accounts: [claude-d]}
models:
  ma: {domain: da, id: m-a, vendor: a, efforts: [max]}
  mb1: {domain: db, id: m-b, vendor: b, efforts: [max]}
  mb2: {domain: dc, id: m-b, vendor: b, efforts: [high]}
  sc: {domain: dd, id: spec-c, vendor: c}
chains:
  reviewer:
    - [ma@max]
    - [mb1@max]
  security:
    - [mb2@high]
    - [sc]
  database:
    - [sc]
  contracts:
    - [sc]
bindings:
  team/pr-review-desk/reviewer: reviewer
  advisor/security: security
  advisor/database: database
  advisor/contracts: contracts
",
        );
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
            reviewer: &["chk-a"],
            security: &["spec-b"],
            database: &["spec-b"],
            contracts: &["spec-b"],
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
            reviewer: &["chk-a"],
            security: &["spec-b", "spec-c"],
            database: &["spec-b", "spec-c"],
            contracts: &["spec-b", "spec-c"],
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
    async fn an_active_chain_change_changes_models_without_a_restart() {
        let h = Harness::new(&PLAN);
        let state = tempfile::tempdir().unwrap();
        let active_a = fleet_yaml(&Plan {
            reviewer: &["chk-a"],
            security: &["spec-a", "spec-b"],
            database: &["spec-a", "spec-b"],
            contracts: &["spec-a", "spec-b"],
            ..PLAN
        });
        activate(state.path(), &active_a);
        let mut shift = h.shift();
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        h.round_active(&mut shift, state.path()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let first = h.reviews();
        assert!(
            first.contains(&("REV A".to_owned(), "chk-a".to_owned())),
            "{first:?}"
        );
        assert!(
            first.contains(&("REV SEC".to_owned(), "spec-b".to_owned())),
            "advisor must be from another company than the reviewer: {first:?}"
        );
        assert!(
            !first.contains(&("REV SEC".to_owned(), "spec-a".to_owned())),
            "{first:?}"
        );

        // A new active fleet policy changes the chains for the next round,
        // while the draft fleet file still names the first reviewer.
        let active_b = fleet_yaml(&Plan {
            reviewer: &["chk-b"],
            security: &["spec-b", "spec-a"],
            database: &["spec-b", "spec-a"],
            contracts: &["spec-b", "spec-a"],
            ..PLAN
        });
        activate(state.path(), &active_b);
        let before = h.reviews().len();
        h.pr(2, &[("auth.rs", b"fn b() {}\n")]);
        h.round_active(&mut shift, state.path()).await.unwrap();
        assert_eq!(h.mark(2).0, "SUCCESS");
        let second = &h.reviews()[before..];
        assert!(
            second.contains(&("REV A".to_owned(), "chk-b".to_owned())),
            "{second:?}"
        );
        assert!(
            second.contains(&("REV SEC".to_owned(), "spec-a".to_owned())),
            "{second:?}"
        );
        assert!(
            !second.contains(&("REV SEC".to_owned(), "spec-b".to_owned())),
            "{second:?}"
        );
    }

    #[tokio::test]
    async fn a_draft_chain_change_changes_models_without_a_restart() {
        let h = Harness::new(&PLAN);
        let mut shift = h.shift();
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        h.round(&mut shift).await.unwrap();
        assert!(
            h.reviews()
                .contains(&("REV A".to_owned(), "chk-a".to_owned()))
        );
        h.write(
            "orchestration/fleet.yml",
            &fleet_yaml(&Plan {
                reviewer: &["chk-b"],
                ..PLAN
            }),
        );
        h.pr(2, &[("auth.rs", b"fn b() {}\n")]);
        h.round(&mut shift).await.unwrap();
        assert!(
            h.reviews()
                .iter()
                .filter(|(seat, model)| seat == "REV A" && model == "chk-b")
                .count()
                >= 1
        );
    }

    #[tokio::test]
    async fn first_reviewer_refusal_uses_next_model_and_names_the_failed_one() {
        let h = Harness::new(&PLAN);
        h.says("chk-a", "REV A", Says::Refuse);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let reviews = h.reviews();
        assert!(
            reviews.contains(&("REV A".to_owned(), "chk-a".to_owned()))
                && reviews.contains(&("REV A".to_owned(), "chk-b".to_owned())),
            "{reviews:?}"
        );
        assert!(
            reviews.contains(&("REV SEC".to_owned(), "spec-a".to_owned())),
            "advisor must follow the actual reviewer company: {reviews:?}"
        );
        let results = h.results();
        let failures = results.last().unwrap()["review"]["failures"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        assert!(
            failures
                .iter()
                .any(|failure| failure.contains("REV A on chk-a")
                    && failure.contains(session::LIMIT)),
            "{failures:?}"
        );
        // The failed model rests; the next review does not ask it again.
        h.pr(2, &[("auth.rs", b"fn b() {}\n")]);
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(2).0, "SUCCESS");
        let first_checker_tries = h
            .reviews()
            .iter()
            .filter(|(seat, model)| seat == "REV A" && model == "chk-a")
            .count();
        assert_eq!(first_checker_tries, 1, "{:?}", h.reviews());
    }

    #[tokio::test]
    async fn a_partial_refusal_keeps_its_checker_until_its_advisor_returns() {
        let h = Harness::new(&PLAN);
        h.says("spec-b", "REV SEC", Says::Refuse);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR");
        assert!(text.ends_with(SOON), "{text}");
        assert!(h.posts(1).is_empty());
        let first = h.reviews();
        assert_eq!(
            first,
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned())
            ]
        );

        // With spec-b unavailable, the pair changes but the accepted checker
        // answer is not repeated and no replacement session starts.
        h.world().probe_fail.push("spec-b".to_owned());
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews(), first, "completed or refused work was repeated");
        assert_ne!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.mark(1).0, "ERROR");

        // When spec-b is available again, only the missing advisor resumes.
        h.world().probe_fail.clear();
        h.says(
            "spec-b",
            "REV SEC",
            Says::Report(specialist(0, "cannot_tell")),
        );
        h.edit(|state| state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old()));
        let mut resumed = h.shift();
        h.round(&mut resumed).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            &h.reviews()[first.len()..],
            &[("REV SEC".to_owned(), "spec-b".to_owned())],
            "the checker or prior refusal was duplicated"
        );
        assert_eq!(
            h.world()
                .agents
                .iter()
                .filter(|a| a.seat == "REV SEC" && !a.cwd.contains("/probe/"))
                .count(),
            1,
            "a retry must keep the same advisor chat"
        );
    }

    #[tokio::test]
    async fn database_outage_does_not_exhaust_or_repeat_the_checker() {
        let plan = Plan {
            reviewer: &["chk-a", "chk-b"],
            security: &["spec-c"],
            database: &["spec-b", "chk-a"],
            contracts: &["spec-c"],
            ..PLAN
        };
        let h = Harness::new(&plan);
        h.world()
            .probe_fail
            .extend(["spec-b".to_owned(), "chk-b".to_owned()]);
        h.pr(1, &[("migration.sql", b"select 1;\n")]);
        h.pr(2, &[("plain.rs", b"fn p() {}\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(2).0, "SUCCESS");
        assert_eq!(h.mark(1).0, "ERROR");
        assert_eq!(
            h.overview()["availability"]["missing_advisors"],
            json!(["REV DB"])
        );
        let first = h.reviews();
        let log = h.log();
        for _ in 0..4 {
            h.edit(|state| state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old()));
            h.round(&mut h.shift()).await.unwrap();
        }
        assert_eq!(h.reviews(), first);
        assert_eq!(h.log(), log);
        h.world().probe_fail.clear();
        h.round(&mut h.shift()).await.unwrap();
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(
            &h.reviews()[first.len()..],
            &[("REV DB".to_owned(), "spec-b".to_owned())]
        );
    }

    #[tokio::test]
    async fn general_reviews_run_during_an_advisor_outage_and_recover_without_repeating_work() {
        let plan = Plan {
            reviewer: &["chk-a", "chk-b"],
            security: &["spec-b"],
            database: &["spec-c"],
            contracts: &["spec-c"],
            ..PLAN
        };
        let h = Harness::new(&plan);
        let settings = h.settings_text(&plan).replace("at_once: 2", "at_once: 4");
        h.write("orchestration/review-desk.yml", &settings);
        h.world().probe_fail.push("spec-b".to_owned());
        h.world().probe_fail.push("chk-b".to_owned());

        // The outage is visible even while no pull request exists.
        h.round(&mut h.shift()).await.unwrap();
        let empty = h.overview();
        assert_eq!(empty["availability"]["reviewer"], "general");
        assert_eq!(
            empty["availability"]["missing_advisors"],
            json!(["REV SEC"])
        );

        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        h.pr(2, &[("m.sql", b"select 1;\n")]);
        h.pr(3, &[("plain.rs", b"fn p() {}\n")]);
        h.round(&mut h.shift()).await.unwrap();
        let first = h.reviews();
        assert_eq!(first.len(), 4, "{first:?}");
        assert_eq!(
            first
                .iter()
                .filter(|(seat, model)| seat == "REV A" && model == "chk-a")
                .count(),
            3,
            "one checker session per pull request: {first:?}"
        );
        assert_eq!(
            first
                .iter()
                .filter(|(seat, model)| seat == "REV DB" && model == "spec-c")
                .count(),
            1,
            "{first:?}"
        );
        assert!(
            first
                .iter()
                .all(|(_, model)| model != "spec-b" && model != "chk-b"),
            "a failed model received work: {first:?}"
        );
        assert!(
            !first.iter().any(|(seat, _)| seat == "REV SEC"),
            "an unavailable advisor session started: {first:?}"
        );
        assert!(
            !first.iter().any(|(seat, _)| seat == "REV API"),
            "an irrelevant advisor was required: {first:?}"
        );

        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR", "{text}");
        assert!(text.contains("specialist missing: REV SEC"), "{text}");
        assert!(text.ends_with("Waiting for coverage."), "{text}");
        assert!(h.posts(1).is_empty());
        assert_eq!(h.mark(2), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(h.mark(3), ("SUCCESS".to_owned(), "Passed".to_owned()));

        // The next round refreshes the visible state without repeating work.
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews().len(), first.len());
        let partial = h.overview();
        assert_eq!(partial["availability"]["reviewer"], "general");
        assert_eq!(
            partial["availability"]["missing_advisors"],
            json!(["REV SEC"])
        );
        assert!(
            partial["failed"]["name#1"]["error"]
                .as_str()
                .unwrap()
                .contains("specialist missing: REV SEC"),
            "{partial}"
        );
        assert_eq!(partial["active"]["name#2"]["stage"], "done");
        assert_eq!(partial["active"]["name#3"]["stage"], "done");

        // No timer advance. The very first healthy round resumes only missing advice.
        h.world().probe_fail.clear();
        let before = h.reviews().len();
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            &h.reviews()[before..],
            &[("REV SEC".to_owned(), "spec-b".to_owned())],
            "the checker or completed work was repeated"
        );
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        h.round(&mut h.shift()).await.unwrap();
        let recovered = h.overview();
        assert_eq!(recovered["availability"]["reviewer"], "covered");
        assert!(
            recovered["availability"]["missing_advisors"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(recovered["active"]["name#1"]["stage"], "done");
        assert!(recovered["failed"].get("name#1").is_none());
    }

    #[tokio::test]
    async fn a_reviewer_question_still_requires_advice_when_that_advisor_is_out() {
        let plan = Plan {
            reviewer: &["chk-a"],
            security: &["spec-b"],
            database: &["spec-c"],
            contracts: &["spec-c"],
            ..PLAN
        };
        let h = Harness::new(&plan);
        h.world().probe_fail.push("spec-b".to_owned());
        let question = r#"{"file":"plain.rs","line":1,"question":"Who may read this?","harm":"leak","ask":"security"}"#;
        h.says("chk-a", "REV A", Says::Report(checker("", question)));
        h.pr(1, &[("plain.rs", b"fn p() {}\n")]);
        h.round(&mut h.shift()).await.unwrap();
        let first = h.reviews();
        assert_eq!(first, [("REV A".to_owned(), "chk-a".to_owned())]);
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR", "{text}");
        assert!(text.contains("specialist missing: REV SEC"), "{text}");
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews(), first);
        assert_eq!(h.overview()["availability"]["reviewer"], "general");
        assert_eq!(
            h.overview()["availability"]["missing_advisors"],
            json!(["REV SEC"])
        );
    }

    #[tokio::test]
    async fn no_reviewer_is_visible_and_recovers_to_a_review() {
        let h = Harness::new(&PLAN);
        h.world().probe_fail.push("chk-a".to_owned());
        h.world().probe_fail.push("chk-b".to_owned());
        let error = h.round(&mut h.shift()).await.unwrap_err();
        assert!(error.contains("no checker is left"), "{error}");
        let none = h.overview();
        assert_eq!(none["availability"]["reviewer"], "none");
        assert!(
            none["availability"]["missing_advisors"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(h.reviews().is_empty());

        h.pr(1, &[("plain.rs", b"fn p() {}\n")]);
        let error = h.round(&mut h.shift()).await.unwrap_err();
        assert!(error.contains("no checker is left"), "{error}");
        assert!(h.reviews().is_empty());
        assert_eq!(h.mark(1).0, "-");

        h.world().probe_fail.clear();
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(h.reviews(), [("REV A".to_owned(), "chk-a".to_owned())]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.overview()["availability"]["reviewer"], "covered");
        assert_eq!(h.overview()["active"]["name#1"]["stage"], "done");
    }

    #[tokio::test]
    async fn a_general_review_never_uses_a_same_company_or_irrelevant_advisor_session() {
        let plan = Plan {
            reviewer: &["chk-a"],
            security: &["spec-a"],
            database: &["spec-c"],
            contracts: &["spec-c"],
            ..PLAN
        };
        let h = Harness::new(&plan);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.reviews(),
            [("REV A".to_owned(), "chk-a".to_owned())],
            "a same-company or irrelevant advisor received work"
        );
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR", "{text}");
        assert!(text.contains("specialist missing: REV SEC"), "{text}");
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.overview()["availability"]["reviewer"], "general");
        assert_eq!(
            h.overview()["availability"]["missing_advisors"],
            json!(["REV SEC"])
        );
    }

    #[tokio::test]
    async fn a_refusal_without_a_working_pair_waits_an_hour() {
        let h = Harness::new(&Plan {
            security: &["spec-b"],
            database: &["spec-b"],
            contracts: &["spec-b"],
            ..PLAN
        });
        h.says("spec-b", "REV SEC", Says::Refuse);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR");
        assert!(text.ends_with(AGAIN), "{text}");
        let before = h.reviews().len();
        let _ = h.round(&mut shift).await;
        assert_eq!(h.reviews().len(), before, "the hour has not passed");
        assert!(h.mark(1).1.ends_with(AGAIN));
    }

    #[tokio::test]
    async fn a_third_failed_try_is_not_tried_again() {
        let h = Harness::new(&PLAN);
        h.says("chk-a", "REV A", Says::Refuse);
        h.says("chk-b", "REV A", Says::Refuse);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        for (try_number, expect_retry) in [(1, true), (2, true), (3, false)] {
            let mut shift = h.shift();
            if try_number > 1 {
                h.edit(|state| {
                    state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old());
                });
            }
            h.round(&mut shift).await.unwrap();
            let (state, text) = h.mark(1);
            assert_eq!(state, "ERROR");
            assert_eq!(
                text.ends_with(AGAIN),
                expect_retry,
                "try {try_number}: {text}"
            );
            if try_number == 3 {
                assert_eq!(text, "Not reviewed: no checker available.");
            }
        }
        let before = h.reviews().len();
        let mut restarted = h.shift();
        h.edit(|state| {
            state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old());
        });
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), before, "a third failure is final");
        assert_eq!(
            h.world()
                .agents
                .iter()
                .filter(|a| a.seat == "REV A" && !a.cwd.contains("/probe/"))
                .count(),
            1,
            "the review must stay in the same chat after the chain is exhausted"
        );
        assert!(
            h.log()
                .iter()
                .filter(|line| line["event"] == "start")
                .count()
                == 3
        );
    }

    #[tokio::test]
    async fn an_explicit_order_after_three_failed_tries_starts_no_fourth_try() {
        let h = Harness::new(&PLAN);
        h.says("chk-a", "REV A", Says::Refuse);
        h.says("chk-b", "REV A", Says::Refuse);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        for try_number in 1..=3 {
            let mut shift = h.shift();
            if try_number > 1 {
                h.edit(|state| {
                    state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old());
                });
            }
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.mark(1).0, "ERROR");
        }
        let before = h.reviews().len();
        let starts = || {
            h.log()
                .iter()
                .filter(|line| line["event"] == "start")
                .count()
        };
        assert_eq!(starts(), 3);
        assert_eq!(
            h.mark(1),
            (
                "ERROR".to_owned(),
                "Not reviewed: no checker available.".to_owned()
            )
        );

        h.edit(|state| {
            state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old());
            state["prs"][0]["comments"].as_array_mut().unwrap().push(
                json!({"body": "/desk review",
                    "createdAt": Timestamp::now().to_string(), "authorAssociation": "MEMBER",
                    "viewerDidAuthor": false, "author": {"login": "someone"}}),
            );
        });
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "ERROR".to_owned(),
                "Not reviewed: it failed too often today.".to_owned()
            )
        );
        assert_eq!(starts(), 3);
        assert_eq!(h.reviews().len(), before, "no fourth review runs");

        // Another restart does not start it either.
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "ERROR".to_owned(),
                "Not reviewed: it failed too often today.".to_owned()
            )
        );
        assert_eq!(starts(), 3);
        assert_eq!(h.reviews().len(), before, "no review runs after a restart");
    }

    #[tokio::test]
    async fn an_advisor_uses_its_own_chain_and_another_company() {
        let h = Harness::new(&Plan {
            reviewer: &["chk-a"],
            security: &["spec-a", "spec-b"],
            database: &["spec-c", "spec-a"],
            contracts: &["extra-b", "extra-a"],
            ..PLAN
        });
        let settings = h.settings_text(&PLAN).replace(
            "rules:\n",
            "rules:\n  - {advisor: contracts, reason: api, path: 'api'}\n",
        );
        h.write("orchestration/review-desk.yml", &settings);
        h.pr(
            1,
            &[
                ("auth.rs", b"fn a() {}\n"),
                ("m.sql", b"select 1;\n"),
                ("api.rs", b"pub fn api() {}\n"),
            ],
        );
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let reviews = h.reviews();
        for expected in [
            ("REV SEC", "spec-b"),
            ("REV DB", "spec-c"),
            ("REV API", "extra-b"),
        ] {
            assert!(
                reviews.contains(&(expected.0.to_owned(), expected.1.to_owned())),
                "missing {expected:?}: {reviews:?}"
            );
        }
        for forbidden in [
            ("REV SEC", "spec-a"),
            ("REV DB", "spec-a"),
            ("REV API", "extra-a"),
        ] {
            assert!(
                !reviews.contains(&(forbidden.0.to_owned(), forbidden.1.to_owned())),
                "same company received code: {reviews:?}"
            );
        }
    }

    #[tokio::test]
    async fn claims_without_a_called_advisor_go_to_one_advisor() {
        let h = Harness::new(&PLAN);
        let roles = ROLES
            .replace("    harms: [data]\n", "    harms: [data, broken_service]\n")
            .replace(
                "    harms: [user_error, broken_service]\n",
                "    harms: [user_error]\n",
            );
        h.write("packs/advisors.yml", &roles);
        let finding = |line: u32, problem: &str, failure: &str, harm: &str| {
            format!(
                r#"{{"file":"plain.rs","line":{line},"problem":"{problem}","failure":"{failure}","harm":"{harm}","normal_use":true}}"#
            )
        };
        let broken = finding(2, "Worker stops", "queue halts", "broken_service");
        let user_error = finding(1, "Wrong total", "user sees wrong total", "user_error");
        // The report lists the worse claim last; the desk still picks its owner first.
        let report = checker(&format!("{broken},{user_error}"), "");
        h.says("chk-a", "REV A", Says::Report(report));
        h.pr(1, &[("plain.rs", b"fn plain() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let reviews = h.reviews();
        assert!(
            reviews.contains(&("REV API".to_owned(), "spec-b".to_owned())),
            "{reviews:?}"
        );
        assert!(
            !reviews.contains(&("REV DB".to_owned(), "spec-b".to_owned())),
            "one report called several advisors: {reviews:?}"
        );
        let results = h.results();
        let consultations = results.last().unwrap()["review"]["consultations"]
            .as_array()
            .unwrap();
        assert_eq!(consultations.len(), 1, "{consultations:?}");
        assert_eq!(consultations[0]["specialist"], "contracts");
        assert_eq!(consultations[0]["questions"].as_array().unwrap().len(), 2);

        // With a called advisor, the first called one gets every claim.
        h.pr(2, &[("auth.rs", b"fn auth() {}\n")]);
        h.round(&mut shift).await.unwrap();
        let results = h.results();
        let consultations = results.last().unwrap()["review"]["consultations"]
            .as_array()
            .unwrap();
        assert_eq!(consultations.len(), 1, "{consultations:?}");
        assert_eq!(consultations[0]["specialist"], "security");
        assert_eq!(consultations[0]["questions"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn zero_max_advisors_starts_no_advisor_even_with_a_claim() {
        let h = Harness::new(&Plan { max: 0, ..PLAN });
        let claim = r#"{"file":"plain.rs","line":1,"problem":"Wrong total","failure":"user sees wrong total","harm":"user_error","normal_use":true}"#;
        h.says("chk-a", "REV A", Says::Report(checker(claim, "")));
        h.pr(1, &[("plain.rs", b"fn plain() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews(), [("REV A".to_owned(), "chk-a".to_owned())]);
        assert_eq!(
            h.mark(1),
            ("SUCCESS".to_owned(), "Passed, open questions: 1".to_owned())
        );
        let results = h.results();
        let last = results.last().unwrap();
        assert!(!last["review"]["checker"].is_null(), "{last}");
        let consultations = last["review"]["consultations"].as_array().unwrap();
        assert!(consultations.is_empty(), "{consultations:?}");
    }

    #[tokio::test]
    async fn a_new_speciality_is_added_in_the_settings_alone() {
        let h = Harness::new(&PLAN);
        // The contracts advisor keeps user_error and billing owns broken_service.
        let roles = ROLES.replace(
            "    harms: [user_error, broken_service]",
            "    harms: [user_error]",
        ) + "  billing:\n    seat: REV BILL\n    settles: billing and invoices\n    harms: [broken_service]\n    personality: Exact.\n    looks_for: Your subject is billing.\n    skills: []\n";
        h.write("packs/advisors.yml", &roles);
        let settings = h
            .settings_text(&PLAN)
            .replace("max_advisors: 3", "max_advisors: 4")
            .replace(
                "advisors: [security, database, contracts]",
                "advisors: [security, database, contracts, billing]",
            )
            .replace(
                "rules:\n",
                "rules:\n  - {advisor: billing, reason: bills, path: 'bill'}\n",
            );
        h.write("orchestration/review-desk.yml", &settings);
        let fleet = fleet_yaml(&PLAN)
            .replace(
                "  contracts:\n    - [spec-b]\n    - [spec-a]\n",
                "  contracts:\n    - [spec-b]\n    - [spec-a]\n  billing:\n    - [spec-b]\n    - [spec-a]\n",
            )
            .replace(
                "  advisor/contracts: contracts\n",
                "  advisor/contracts: contracts\n  advisor/billing: billing\n",
            );
        h.write("orchestration/fleet.yml", &fleet);

        h.pr(1, &[("bill.rs", b"let total = 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert!(
            h.reviews().iter().any(|(seat, _)| seat == "REV BILL"),
            "the rule asked the new advisor: {:?}",
            h.reviews()
        );

        let question = r#"{"file":"bill.rs","line":1,"question":"Can the invoice be wrong?","harm":"leak","ask":"billing"}"#;
        h.says("chk-a", "REV A", Says::Report(checker("", question)));
        h.pr(2, &[("bill.rs", b"let total = 2;\n")]);
        h.round(&mut shift).await.unwrap();
        let last = h.results().into_iter().last().unwrap();
        let consultations = last["review"]["consultations"].as_array().unwrap();
        assert!(
            consultations.iter().any(|c| c["specialist"] == "billing"),
            "the question asked the new advisor: {consultations:?}"
        );
    }

    #[tokio::test]
    async fn disallowed_companies_and_uncontained_providers_never_get_a_session() {
        let h = Harness::new(&Plan {
            reviewer: &["codex-a", "chk-c", "chk-a"],
            security: &["codex-b", "spec-b"],
            database: &["spec-b"],
            contracts: &["spec-b"],
            companies: "[a, b]",
            ..PLAN
        });
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let reviews = h.reviews();
        assert!(
            reviews
                .iter()
                .all(|(_, model)| !model.starts_with("codex-") && model != "chk-c"),
            "{reviews:?}"
        );
        assert!(
            reviews.contains(&("REV A".to_owned(), "chk-a".to_owned())),
            "{reviews:?}"
        );
        let omitted = shift.omitted_logged.join("\n");
        assert!(
            omitted.contains("cannot be limited to reading"),
            "{omitted}"
        );
        assert!(
            omitted.contains("company `c` is not in companies"),
            "{omitted}"
        );
    }

    #[tokio::test]
    async fn the_limits_test_checks_each_model_once() {
        let h = Harness::new(&PLAN);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let probes = h.probe_models();
        for model in ["chk-a", "chk-b", "spec-a", "spec-b"] {
            assert_eq!(
                probes.iter().filter(|seen| seen.as_str() == model).count(),
                1,
                "{model} was tested more than once: {probes:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_broken_fleet_does_not_break_a_running_review() {
        let h = Harness::new(&PLAN);
        h.world().slow.insert("chk-a".to_owned(), 100);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        h.write("orchestration/fleet.yml", "schema_version: 2\nchains: [\n");
        let error = h.start(&mut shift).await.unwrap_err();
        assert!(error.contains("orchestration/fleet.yml"), "{error}");
        Harness::drain(&mut shift).await;
        assert_eq!(h.mark(1).0, "SUCCESS");
    }

    #[tokio::test]
    async fn three_required_roles_complete_within_two_slots() {
        let h = Harness::new(&Plan {
            reviewer: &["chk-a"],
            security: &["spec-b"],
            database: &["spec-c"],
            contracts: &["spec-b"],
            max: 2,
            ..PLAN
        });
        let question = r#"{"file":"auth.rs","line":1,"question":"Can data leak?","harm":"leak","ask":"contracts"}"#;
        h.says("chk-a", "REV A", Says::Report(checker("", question)));
        h.says(
            "spec-b",
            "REV API",
            Says::Report(specialist(1, "no_problem")),
        );
        h.world().slow.insert("spec-b".to_owned(), 30);
        h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let reviews = h.reviews();
        for seat in ["REV A", "REV SEC", "REV DB", "REV API"] {
            assert!(
                reviews.iter().any(|(seen, _)| seen == seat),
                "missing {seat}: {reviews:?}"
            );
        }
        assert_eq!(h.max_active_reviews(), 2, "ran past two slots: {reviews:?}");
        assert_eq!(
            h.started_with("REV API"),
            1,
            "the third role did not start in the freed slot while the slow one worked: {reviews:?}"
        );
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        let last = h.results().into_iter().last().unwrap();
        assert_eq!(last["review"]["consultations"].as_array().unwrap().len(), 3);
        assert_eq!(
            last["review"]["outcome"]["left_out"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn zero_slots_starts_no_advisor_and_holds_required_work() {
        let h = Harness::new(&Plan { max: 0, ..PLAN });
        h.says("chk-a", "REV A", Says::Report(checker("", LEAK_QUESTION)));
        h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews(), [("REV A".to_owned(), "chk-a".to_owned())]);
        let (state, text) = h.mark(1);
        assert_eq!(state, "PENDING");
        assert!(text.starts_with(PERSON), "{text}");
        let post = h.posts(1)[0].clone();
        for part in ["REV SEC", "REV DB"] {
            assert!(post.contains(part), "{part} missing in {post}");
        }
        let last = h.results().into_iter().last().unwrap();
        assert_eq!(
            last["review"]["outcome"]["left_out"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            last["review"]["consultations"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_lost_reply_resumes_only_missing_work_after_the_retry_delay() {
        let h = Harness::new(&Plan {
            reviewer: &["chk-a"],
            security: &["spec-b"],
            database: &["spec-b"],
            contracts: &["spec-b"],
            max: 2,
            ..PLAN
        });
        h.says("spec-b", "REV DB", Says::Lost);
        h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR");
        assert!(text.ends_with(AGAIN), "{text}");
        assert!(h.posts(1).is_empty());
        let first = h.reviews();
        for seat in ["REV A", "REV SEC", "REV DB"] {
            assert!(first.iter().any(|(seen, _)| seen == seat), "{first:?}");
        }
        let record = crate::attempt::read(
            &h.dir.join("desk"),
            &PullRequest {
                repository: h.repo.clone(),
                number: 1,
                title: String::new(),
                body: String::new(),
                base: h.base.clone(),
                head: first_head(&h, 1),
            },
        )
        .unwrap()
        .unwrap();
        assert!(!record.finished);
        assert_eq!(
            record
                .advisors
                .iter()
                .find(|advisor| advisor.specialist == "security")
                .unwrap()
                .status,
            crate::attempt::Status::Done
        );
        assert_eq!(
            record
                .advisors
                .iter()
                .find(|advisor| advisor.specialist == "database")
                .unwrap()
                .status,
            crate::attempt::Status::Failed
        );

        h.edit(|state| {
            state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old());
        });
        h.says(
            "spec-b",
            "REV DB",
            Says::Report(specialist(0, "cannot_tell")),
        );
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        let second = &h.reviews()[first.len()..];
        assert_eq!(
            second,
            [("REV DB".to_owned(), "spec-b".to_owned())],
            "{second:?}"
        );
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
    }

    fn first_head(h: &Harness, number: u64) -> String {
        h.pr_state(number)["head"].as_str().unwrap().to_owned()
    }

    fn done_seat(company: &str, name: &str) -> crate::session::Seat {
        crate::session::Seat {
            agent: format!("agent-{name}"),
            model: Model {
                company: company.to_owned(),
                provider: "provider".to_owned(),
                model: name.to_owned(),
                effort: None,
            },
            corrected: false,
            seconds: 1,
        }
    }

    fn clean_report() -> crate::report::Report {
        crate::report::Report {
            blocking: vec![],
            suggestions: vec![],
            questions: vec![],
            answers: vec![],
            unread: vec![],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn done_attempt(
        h: &Harness,
        number: u64,
        attempt: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
        policy: &str,
        checker: crate::report::Report,
        advisor: crate::report::Report,
    ) -> crate::attempt::Record {
        crate::attempt::Record {
            schema_version: 1,
            attempt: attempt.to_owned(),
            repository: h.repo.clone(),
            number,
            base: base.to_owned(),
            head: head.to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
            started: Timestamp::now().to_string(),
            policy: policy.to_owned(),
            order: None,
            checker: Some(crate::attempt::Checker {
                attempt: attempt.to_owned(),
                request: format!("{attempt}-checker"),
                status: crate::attempt::Status::Done,
                failures: vec![],
                seat: Some(done_seat("a", "chk-a")),
                report: Some(checker),
            }),
            advisors: vec![crate::attempt::Advisor {
                attempt: attempt.to_owned(),
                request: format!("{attempt}-security"),
                specialist: "security".to_owned(),
                status: crate::attempt::Status::Done,
                questions: vec![],
                failures: vec![],
                error: None,
                seat: Some(done_seat("b", "spec-b")),
                report: Some(advisor),
            }],
            publication: None,
            finished: false,
            waiting_for: vec![],
        }
    }

    fn write_attempt(h: &Harness, record: &crate::attempt::Record) -> (PathBuf, Vec<u8>) {
        record.check().unwrap();
        let file = h.attempt_path(record.number);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let bytes = serde_json::to_vec(record).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        (file, bytes)
    }

    fn history_file(h: &Harness, number: u64, attempt: &str) -> PathBuf {
        let key = crate::room::key(&h.repo, number);
        h.dir
            .join(format!("desk/attempts/history/{key}-{attempt}.json"))
    }

    fn age_mark(h: &Harness, number: u64) {
        h.edit(|state| {
            let pr = state["prs"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|pr| pr["number"] == json!(number))
                .unwrap();
            pr["status"]["createdAt"] = json!(test_timestamp_old());
        });
    }

    fn add_order(h: &Harness, number: u64) {
        h.edit(|state| {
            let pr = state["prs"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|pr| pr["number"] == json!(number))
                .unwrap();
            pr["comments"].as_array_mut().unwrap().push(json!({
                "body": "/desk review", "createdAt": Timestamp::now().to_string(),
                "authorAssociation": "MEMBER", "viewerDidAuthor": false,
                "author": {"login": "someone"}
            }));
        });
    }

    #[tokio::test]
    async fn an_interrupted_attempt_holds_only_that_pull_request_and_keeps_its_progress() {
        let h = Harness::new(&Plan {
            reviewer: &["chk-a"],
            security: &["spec-b"],
            database: &["spec-c"],
            contracts: &["spec-b"],
            max: 1,
            ..PLAN
        });
        let question = r#"{"file":"auth.rs","line":1,"question":"Can data leak?","harm":"leak","ask":"contracts"}"#;
        h.says("chk-a", "REV A", Says::Report(checker("", question)));
        h.world().slow.insert("spec-c".to_owned(), 10_000);
        let head = h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !h.reviews().iter().any(|(seat, _)| seat == "REV DB") {
            assert!(
                std::time::Instant::now() < deadline,
                "database never started"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        shift.jobs.abort_all();
        while shift.jobs.join_next().await.is_some() {}
        let file = h.attempt_path(1);
        let bytes = std::fs::read(&file).unwrap();
        let before = h.reviews();
        assert!(before.iter().any(|(seat, _)| seat == "REV SEC"));

        h.pr(2, &[("plain.rs", b"fn p() {}\n")]);
        h.says("chk-a", "REV A", Says::Report(checker("", "")));
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review attempt was interrupted"),
            )
        );
        assert!(h.posts(1)[0].contains("the earlier review attempt was interrupted"));
        assert_eq!(
            h.reviews().len(),
            before.len() + 1,
            "the held pull request started new sessions: {:?}",
            &h.reviews()[before.len()..]
        );
        assert_eq!(h.reviews().last().unwrap().0, "REV A");
        assert_eq!(h.mark(2).0, "SUCCESS");
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let _ = head;
    }

    #[tokio::test]
    async fn a_partial_blocker_stays_visible_when_a_request_is_uncertain() {
        use crate::report::{Finding, Harm, Report as AnswerReport};
        use crate::session::Seat as SessionSeat;
        use crate::settings::Model;
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let model = |company: &str, name: &str| Model {
            company: company.to_owned(),
            provider: "claude".to_owned(),
            model: name.to_owned(),
            effort: None,
        };
        let seat = |company: &str, name: &str| SessionSeat {
            agent: "agent-1".to_owned(),
            model: model(company, name),
            corrected: false,
            seconds: 1,
        };
        let record = crate::attempt::Record {
            limited: BTreeMap::new(),
            schema_version: 1,
            attempt: "attempt-1".to_owned(),
            repository: h.repo.clone(),
            number: 1,
            base: h.base.clone(),
            head: head.clone(),
            title: "A change".to_owned(),
            body: "B".to_owned(),
            started: Timestamp::now().to_string(),
            policy: String::new(),
            order: None,
            checker: Some(crate::attempt::Checker {
                attempt: "attempt-1".to_owned(),
                request: "checker-1".to_owned(),
                status: crate::attempt::Status::Done,
                failures: vec![],
                seat: Some(seat("a", "chk-a")),
                report: Some(AnswerReport {
                    blocking: vec![],
                    suggestions: vec![],
                    questions: vec![],
                    answers: vec![],
                    unread: vec![],
                }),
            }),
            advisors: vec![
                crate::attempt::Advisor {
                    attempt: "attempt-1".to_owned(),
                    request: "security-1".to_owned(),
                    specialist: "security".to_owned(),
                    status: crate::attempt::Status::Done,
                    questions: vec![],
                    failures: vec![],
                    error: None,
                    seat: Some(seat("b", "spec-b")),
                    report: Some(AnswerReport {
                        blocking: vec![Finding {
                            file: "auth.rs".to_owned(),
                            line: 1,
                            problem: "Anybody reads it".to_owned(),
                            failure: "a stranger reads rows".to_owned(),
                            harm: Harm::Leak,
                            normal_use: true,
                        }],
                        suggestions: vec![],
                        questions: vec![],
                        answers: vec![],
                        unread: vec![],
                    }),
                },
                crate::attempt::Advisor {
                    attempt: "attempt-1".to_owned(),
                    request: "database-1".to_owned(),
                    specialist: "database".to_owned(),
                    status: crate::attempt::Status::Started,
                    questions: vec![],
                    failures: vec![],
                    error: None,
                    seat: None,
                    report: None,
                },
            ],
            publication: None,
            finished: false,
            waiting_for: vec![],
        };
        record.check().unwrap();
        let file = h.attempt_path(1);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let bytes = serde_json::to_vec(&record).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.mark(1),
            ("FAILURE".to_owned(), "Changes needed: 1".to_owned())
        );
        assert!(h.posts(1)[0].contains("Anybody reads it"));
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
    }

    #[tokio::test]
    async fn unreadable_records_hold_only_their_pull_requests_while_stale_heads_refresh() {
        let h = Harness::new(&PLAN);
        h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        h.pr(2, &[("plain.rs", b"fn b() {}\n")]);
        h.pr(3, &[("plain.rs", b"fn c() {}\n")]);
        let bad = h.attempt_path(1);
        std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
        let bad_bytes = b"{not json".to_vec();
        std::fs::write(&bad, &bad_bytes).unwrap();
        let stale = crate::attempt::Record {
            limited: BTreeMap::new(),
            schema_version: 1,
            attempt: "old-attempt".to_owned(),
            repository: h.repo.clone(),
            number: 2,
            base: h.base.clone(),
            head: "old-head".to_owned(),
            title: "A change".to_owned(),
            body: "B".to_owned(),
            started: Timestamp::now().to_string(),
            policy: String::new(),
            order: None,
            checker: None,
            advisors: vec![],
            publication: None,
            finished: false,
            waiting_for: vec![],
        };
        stale.check().unwrap();
        let stale_file = h.attempt_path(2);
        let stale_bytes = serde_json::to_vec(&stale).unwrap();
        std::fs::write(&stale_file, &stale_bytes).unwrap();
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review record could not be read"),
            )
        );
        assert_eq!(h.mark(2), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(
            std::fs::read(history_file(&h, 2, "old-attempt")).unwrap(),
            stale_bytes
        );
        assert_ne!(std::fs::read(&stale_file).unwrap(), stale_bytes);
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(3), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(
            h.reviews(),
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV A".to_owned(), "chk-a".to_owned())
            ]
        );
        assert_eq!(std::fs::read(&bad).unwrap(), bad_bytes);
    }

    #[tokio::test]
    async fn old_draft_evidence_is_preserved_and_holds_only_that_pull_request() {
        let h = Harness::new(&PLAN);
        h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        h.pr(2, &[("plain.rs", b"fn b() {}\n")]);
        let key1 = "owner__name-1";
        let draft = h.dir.join(format!("desk/records/record-{key1}.json"));
        std::fs::create_dir_all(draft.parent().unwrap()).unwrap();
        let draft_bytes = b"old draft record".to_vec();
        std::fs::write(&draft, &draft_bytes).unwrap();
        let legacy = h.dir.join("desk/results/owner__name-2-0001.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let legacy_bytes = b"{\"legacy\": true}".to_vec();
        std::fs::write(&legacy, &legacy_bytes).unwrap();
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: older draft review evidence is present for this pull request"),
            )
        );
        assert_eq!(h.mark(2), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(h.reviews(), [("REV A".to_owned(), "chk-a".to_owned())]);
        assert_eq!(std::fs::read(&draft).unwrap(), draft_bytes);
        assert_eq!(std::fs::read(&legacy).unwrap(), legacy_bytes);
    }

    #[tokio::test]
    async fn the_daily_allowance_covers_the_checker_and_stops_further_sessions() {
        let h = Harness::new(&Plan { per_day: 2, ..PLAN });
        h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let reviews = h.reviews();
        assert_eq!(reviews.len(), 2, "{reviews:?}");
        assert_eq!(reviews[0], ("REV A".to_owned(), "chk-a".to_owned()));
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR");
        assert!(text.ends_with(AGAIN), "{text}");
        assert!(h.posts(1).is_empty());

        h.edit(|state| {
            state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old());
        });
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.reviews().len(),
            reviews.len(),
            "the allowance was exceeded"
        );
    }

    #[tokio::test]
    async fn two_pull_requests_share_the_daily_allowance() {
        let h = Harness::new(&Plan { per_day: 2, ..PLAN });
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        h.pr(2, &[("auth.rs", b"fn b() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.reviews().len(), 2, "{:?}", h.reviews());
        for number in [1, 2] {
            let (state, text) = h.mark(number);
            assert!(
                (state == "ERROR" && text.ends_with(AGAIN)) || state == "SUCCESS",
                "{number}: {state}: {text}"
            );
        }
        assert!(h.posts(1).is_empty() && h.posts(2).is_empty());
    }

    #[tokio::test]
    async fn a_pull_request_change_during_review_is_not_published_stale() {
        let h = Harness::new(&PLAN);
        h.world().slow.insert("chk-a".to_owned(), 50);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while h.reviews().is_empty() {
            assert!(std::time::Instant::now() < deadline, "review never started");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        h.edit(|state| state["prs"][0]["title"] = json!("A new title"));
        Harness::drain(&mut shift).await;
        assert!(h.posts(1).is_empty(), "a stale review was posted");
        assert_eq!(
            h.mark(1),
            ("PENDING".to_owned(), "Being reviewed".to_owned())
        );
        let first = h.reviews().len();
        h.edit(|state| {
            state["prs"][0]["comments"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "body": "/desk review", "createdAt": Timestamp::now().to_string(),
                    "authorAssociation": "MEMBER", "viewerDidAuthor": false,
                    "author": {"login": "someone"}
                }));
        });
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert!(h.posts(1).is_empty());
        assert!(
            h.reviews().len() > first,
            "the changed pull request was not reviewed again"
        );
        let history = h.dir.join("desk/attempts/history");
        assert_eq!(
            std::fs::read_dir(history).unwrap().count(),
            1,
            "the unfinished old record was not preserved separately"
        );
    }

    #[tokio::test]
    async fn an_edited_title_and_description_starts_one_fresh_review_without_holds() {
        let h = Harness::new(&PLAN);
        h.world().slow.insert("chk-a".to_owned(), 50);
        let head = h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while h.reviews().is_empty() {
            assert!(std::time::Instant::now() < deadline, "review never started");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        h.edit(|state| {
            state["prs"][0]["title"] = json!("A new title");
            state["prs"][0]["body"] = json!("A new description");
        });
        Harness::drain(&mut shift).await;
        assert!(h.posts(1).is_empty(), "a stale review was posted");
        assert_eq!(
            h.mark(1),
            ("PENDING".to_owned(), "Being reviewed".to_owned())
        );
        let old_file = h.attempt_path(1);
        let old_bytes = std::fs::read(&old_file).unwrap();
        let old_record: Value = serde_json::from_slice(&old_bytes).unwrap();
        assert_eq!(old_record["finished"], false);
        assert!(old_record["publication"].is_null());
        assert!(old_record["order"].is_null());
        assert_eq!(old_record["checker"]["status"], "done");
        let advisors = old_record["advisors"].as_array().unwrap();
        assert!(!advisors.is_empty());
        assert!(advisors.iter().all(|advisor| advisor["status"] == "done"));
        let old_attempt = old_record["attempt"].as_str().unwrap().to_owned();
        let first = h.reviews();

        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert!(h.posts(1).is_empty(), "an unsettled hold was posted");
        let fresh = &h.reviews()[first.len()..];
        assert_eq!(
            fresh,
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned()),
                ("REV DB".to_owned(), "spec-b".to_owned())
            ],
            "the current text was not reviewed fresh"
        );
        assert_eq!(
            std::fs::read(history_file(&h, 1, &old_attempt)).unwrap(),
            old_bytes,
            "the old record was not archived safely"
        );
        let current = PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A new title".to_owned(),
            body: "A new description".to_owned(),
            base: h.base.clone(),
            head: head.clone(),
        };
        let record = crate::attempt::read(&h.dir.join("desk"), &current)
            .unwrap()
            .unwrap();
        assert_ne!(record.attempt, old_attempt);
        assert!(record.finished && record.publication.is_none());
        assert_eq!(record.title, "A new title");
        assert_eq!(record.body, "A new description");

        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(h.posts(1).len(), 0);
        assert_eq!(h.reviews().len(), fresh.len() + first.len());
    }

    #[tokio::test]
    async fn stale_findings_are_not_accepted_for_edited_text_and_the_old_record_is_archived() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let mut blocking = clean_report();
        blocking.blocking.push(crate::report::Finding {
            file: "plain.rs".to_owned(),
            line: 1,
            problem: "Anybody reads it".to_owned(),
            failure: "a stranger reads rows".to_owned(),
            harm: crate::report::Harm::Leak,
            normal_use: true,
        });
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            &h.base,
            "Old title",
            "Old description",
            "",
            blocking,
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);

        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert!(h.posts(1).is_empty(), "stale findings were posted");
        assert_eq!(
            h.reviews(),
            [("REV A".to_owned(), "chk-a".to_owned())],
            "the edited pull request was not reviewed on its current text"
        );
        assert_eq!(
            std::fs::read(history_file(&h, 1, "old-attempt")).unwrap(),
            old_bytes
        );
        assert_ne!(std::fs::read(&file).unwrap(), old_bytes);
        let current = PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A change".to_owned(),
            body: "B".to_owned(),
            base: h.base.clone(),
            head: head.clone(),
        };
        let record = crate::attempt::read(&h.dir.join("desk"), &current)
            .unwrap()
            .unwrap();
        assert!(record.finished);
        assert_eq!(record.title, "A change");
        assert_eq!(record.body, "B");

        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        assert!(h.posts(1).is_empty());
    }

    #[tokio::test]
    async fn a_new_head_starts_one_fresh_review_and_archives_the_old_record() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            "old-head",
            &h.base,
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);
        h.edit(|state| {
            state["prs"][0]["reviews"].as_array_mut().unwrap().push(json!({
                "body": "### PR desk: A person must look\n\nOld hold.\n\n<!-- kontor-pr-desk old-head look -->",
                "createdAt": Timestamp::now().to_string(),
                "authorAssociation": "MEMBER", "viewerDidAuthor": true,
                "author": {"login": "desk"}
            }));
        });

        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(
            h.reviews(),
            [("REV A".to_owned(), "chk-a".to_owned())],
            "the new head was not reviewed fresh"
        );
        assert_eq!(
            h.posts(1).len(),
            1,
            "a new hold was posted for the new head"
        );
        assert_eq!(
            std::fs::read(history_file(&h, 1, "old-attempt")).unwrap(),
            old_bytes
        );
        assert_ne!(std::fs::read(&file).unwrap(), old_bytes);
        let current = PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A change".to_owned(),
            body: "B".to_owned(),
            base: h.base.clone(),
            head: head.clone(),
        };
        let record = crate::attempt::read(&h.dir.join("desk"), &current)
            .unwrap()
            .unwrap();
        assert!(record.finished);
        assert_eq!(record.head, head);

        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.reviews().len(), 1);
        assert_eq!(h.posts(1).len(), 1);
    }

    #[tokio::test]
    async fn a_base_change_is_held_once_across_hours_restarts_and_lost_marks() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            "old-base",
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);

        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review attempt is not settled")
            )
        );
        assert_eq!(h.posts(1).len(), 1);
        assert!(h.reviews().is_empty(), "a stale base was reviewed");
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();

        h.round(&mut shift).await.unwrap();
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);

        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.posts(1).len(),
            1,
            "the hold was posted again after an hour"
        );
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);

        h.edit(|state| state["prs"][0]["status"] = Value::Null);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                "A person must look, see the review".to_owned()
            )
        );
        assert_eq!(h.posts(1).len(), 1, "a lost mark reposted the hold");
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes + 1);
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes + 1);
    }

    #[tokio::test]
    async fn a_hold_whose_status_mark_failed_is_not_reposted_after_restart() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            "old-base",
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);
        h.edit(|state| state["fail_status"] = json!(["A person must look"]));

        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.posts(1).len(), 1, "the hold post was not written");
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
        assert_eq!(h.mark(1).0, "ERROR");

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
        assert_eq!(h.posts(1).len(), 1, "the hold was posted a second time");
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);
    }

    #[tokio::test]
    async fn a_visible_person_mark_stops_the_timed_repeat_when_the_hold_post_is_not_listed() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            "old-base",
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review attempt is not settled")
            )
        );
        assert_eq!(h.posts(1).len(), 1);
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        // The post list is bounded: the earlier hold post is no longer listed.
        h.edit(|state| state["prs"][0]["reviews"] = json!([]));
        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.posts(1).len(), 0, "the timed repeat posted a second hold");
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review attempt is not settled")
            )
        );
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
    }

    #[tokio::test]
    async fn restoring_a_missing_hold_does_not_prefer_a_stale_passed_result() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            "old-base",
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);
        h.edit(|state| {
            let reviews = state["prs"][0]["reviews"].as_array_mut().unwrap();
            reviews.push(json!({
                "body": format!("### PR desk: A person must look\n\nEarlier hold.\n\n<!-- kontor-pr-desk {head} look -->"),
                "createdAt": (Timestamp::now() - 2.hours()).to_string(),
                "authorAssociation": "MEMBER", "viewerDidAuthor": true,
                "author": {"login": "desk"}
            }));
            reviews.push(json!({
                "body": format!("### PR desk: Passed\n\nStale result.\n\n<!-- kontor-pr-desk {head} passed -->"),
                "createdAt": (Timestamp::now() - 1.hour()).to_string(),
                "authorAssociation": "MEMBER", "viewerDidAuthor": true,
                "author": {"login": "desk"}
            }));
        });
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                "A person must look, see the review".to_owned()
            )
        );
        assert_eq!(h.posts(1).len(), 2, "a hold was posted again");
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
    }

    #[tokio::test]
    async fn an_explicit_order_starts_a_fresh_review_after_a_guarded_hold() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            "old-base",
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review attempt is not settled")
            )
        );
        assert_eq!(h.posts(1).len(), 1);
        age_mark(&h, 1);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);

        add_order(&h, 1);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(
            h.reviews(),
            [("REV A".to_owned(), "chk-a".to_owned())],
            "the explicit order did not start a fresh review"
        );
        assert_eq!(h.posts(1).len(), 1, "the explicit order added a hold post");
        assert_eq!(
            std::fs::read(history_file(&h, 1, "old-attempt")).unwrap(),
            old_bytes
        );
        let current = PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A change".to_owned(),
            body: "B".to_owned(),
            base: h.base.clone(),
            head,
        };
        let record = crate::attempt::read(&h.dir.join("desk"), &current)
            .unwrap()
            .unwrap();
        assert!(record.finished);
        assert_eq!(record.base, h.base);
        assert!(record.order.is_some());
    }

    #[tokio::test]
    async fn an_explicit_order_on_a_matching_unfinished_record_starts_a_fresh_attempt() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            &h.base,
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);
        add_order(&h, 1);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(
            h.reviews(),
            [("REV A".to_owned(), "chk-a".to_owned())],
            "the explicit order reused the old answers"
        );
        assert_eq!(
            std::fs::read(history_file(&h, 1, "old-attempt")).unwrap(),
            old_bytes
        );
        assert_ne!(std::fs::read(&file).unwrap(), old_bytes);
        let current = PullRequest {
            repository: h.repo.clone(),
            number: 1,
            title: "A change".to_owned(),
            body: "B".to_owned(),
            base: h.base.clone(),
            head,
        };
        let record = crate::attempt::read(&h.dir.join("desk"), &current)
            .unwrap()
            .unwrap();
        assert!(record.finished && record.order.is_some());
        assert_ne!(record.attempt, "old-attempt");
    }

    #[tokio::test]
    async fn a_real_failed_review_still_retries_after_its_hour() {
        let h = Harness::new(&PLAN);
        h.says("chk-a", "REV A", Says::Refuse);
        h.says("chk-b", "REV A", Says::Refuse);
        h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        h.round(&mut h.shift()).await.unwrap();
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR");
        assert!(text.ends_with(AGAIN), "{text}");
        let first = h.reviews();
        assert!(!first.is_empty());
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.reviews(), first, "the hour had not passed");

        h.says("chk-a", "REV A", Says::Report(checker("", "")));
        age_mark(&h, 1);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert!(
            h.reviews().len() > first.len(),
            "the real retry did not run"
        );
    }

    #[tokio::test]
    async fn a_matching_started_session_is_kept_and_its_hold_is_not_reposted() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        let mut record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            &h.base,
            "A change",
            "B",
            "",
            clean_report(),
            clean_report(),
        );
        record.advisors[0].status = crate::attempt::Status::Started;
        record.advisors[0].seat = None;
        record.advisors[0].report = None;
        let (file, old_bytes) = write_attempt(&h, &record);

        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review attempt was interrupted")
            )
        );
        assert_eq!(h.posts(1).len(), 1);
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);

        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.posts(1).len(), 1);
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);

        h.edit(|state| state["prs"][0]["status"] = Value::Null);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                "A person must look, see the review".to_owned()
            )
        );
        assert_eq!(
            h.posts(1).len(),
            1,
            "an interrupted session reposted its hold"
        );
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
    }

    #[tokio::test]
    async fn a_policy_change_without_order_holds_once_instead_of_accepting_stale_findings() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let mut blocking = clean_report();
        blocking.blocking.push(crate::report::Finding {
            file: "plain.rs".to_owned(),
            line: 1,
            problem: "Anybody reads it".to_owned(),
            failure: "a stranger reads rows".to_owned(),
            harm: crate::report::Harm::Leak,
            normal_use: true,
        });
        let record = done_attempt(
            &h,
            1,
            "old-attempt",
            &head,
            &h.base,
            "A change",
            "B",
            "old-policy",
            blocking,
            clean_report(),
        );
        let (file, old_bytes) = write_attempt(&h, &record);

        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(1),
            (
                "PENDING".to_owned(),
                format!("{PERSON}: the earlier review attempt is not settled")
            )
        );
        assert_eq!(h.posts(1).len(), 1);
        assert!(!h.posts(1)[0].contains("Anybody reads it"));
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);

        age_mark(&h, 1);
        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.posts(1).len(), 1, "the policy hold was posted again");
        assert!(h.reviews().is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), old_bytes);
    }

    #[tokio::test]
    async fn an_uncertain_stop_ends_the_chain_and_keeps_its_capacity() {
        let h = Harness::new(&Plan {
            reviewer: &["chk-a"],
            security: &["spec-b", "spec-c"],
            database: &["spec-b"],
            contracts: &["spec-b"],
            max: 1,
            ..PLAN
        });
        h.world().stop_fails = true;
        h.says("spec-b", "REV SEC", Says::Lost);
        h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        let reviews = h.reviews();
        assert_eq!(
            reviews,
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned())
            ],
            "a fallback or successor started after an uncertain stop"
        );
        let (state, text) = h.mark(1);
        assert_eq!(state, "PENDING");
        assert!(text.starts_with(PERSON), "{text}");
        assert!(text.contains("outcome is unknown"), "{text}");
        let record = crate::attempt::read(
            &h.dir.join("desk"),
            &PullRequest {
                repository: h.repo.clone(),
                number: 1,
                title: "A change".to_owned(),
                body: "B".to_owned(),
                base: h.base.clone(),
                head: first_head(&h, 1),
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(record.advisors[0].status, crate::attempt::Status::Started);
        assert_eq!(record.advisors.len(), 1);
    }

    #[tokio::test]
    async fn no_session_starts_after_the_daily_allowance_is_spent_on_a_fallback() {
        let h = Harness::new(&Plan {
            reviewer: &["chk-a"],
            security: &["spec-b", "spec-c"],
            database: &["spec-b"],
            contracts: &["spec-b"],
            max: 1,
            per_day: 2,
            ..PLAN
        });
        h.says("spec-b", "REV SEC", Says::Lost);
        h.pr(1, &[("auth.rs", b"fn a() {}\n"), ("m.sql", b"select 1;\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.reviews(),
            [
                ("REV A".to_owned(), "chk-a".to_owned()),
                ("REV SEC".to_owned(), "spec-b".to_owned())
            ],
            "a slot was refunded that was never acquired"
        );
        let (state, text) = h.mark(1);
        assert_eq!(state, "ERROR");
        assert!(text.ends_with(AGAIN), "{text}");
    }

    #[tokio::test]
    async fn recovered_status_completions_do_not_consume_the_retry_bound() {
        let h = Harness::new(&PLAN);
        let head = h.pr(1, &[("plain.rs", b"fn one() {}\n")]);
        for round in 0..4 {
            if round > 0 {
                h.edit(|state| {
                    state["prs"][0]["comments"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({
                            "body": "/desk review", "createdAt": Timestamp::now().to_string(),
                            "authorAssociation": "MEMBER", "viewerDidAuthor": false,
                            "author": {"login": "someone"}
                        }));
                });
            }
            if round < 3 {
                h.edit(|state| state["lose_status"] = json!(["Passed"]));
            }
            let before = h.reviews().len();
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.mark(1).0, "SUCCESS", "round {round}");
            assert!(
                h.reviews().len() > before,
                "order {} was not admitted",
                round + 1
            );
            let sessions = h.reviews().len();
            let writes = h.gh_state()["status_writes"].as_u64().unwrap();
            let restarted = restart_after_drain(&h, shift).await;
            assert!(
                restarted.jobs.is_empty() && restarted.active.is_empty(),
                "round {round} left work in the restarted shift"
            );
            assert_eq!(h.reviews().len(), sessions, "round {round} repeated work");
            assert_eq!(
                h.gh_state()["status_writes"].as_u64().unwrap(),
                writes,
                "round {round} repeated its status"
            );
            assert_eq!(h.mark(1).0, "SUCCESS");
            let log = std::fs::read_to_string(h.dir.join("desk/reviews.jsonl")).unwrap();
            assert_eq!(spent(&log, &head, Timestamp::now()).1, 0);
            assert_eq!(
                h.log()
                    .iter()
                    .filter(|line| line["event"] == "end" && line["head"] == head.as_str())
                    .count(),
                round + 1,
                "round {round} completion accounting"
            );
        }
        assert_eq!(h.reviews().len(), 4);
    }

    #[tokio::test]
    async fn an_unsettled_publication_does_not_starve_another_pull_request() {
        let h = Harness::new(&PLAN);
        let settings = h.settings_text(&PLAN).replace("at_once: 2", "at_once: 1");
        assert!(settings.contains("at_once: 1"));
        h.write("orchestration/review-desk.yml", &settings);
        h.pr(1, &[("first.rs", b"fn a() {}\n")]);
        h.edit(|state| state["lose_status"] = json!(["Passed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let accepted = h.pr_state(1)["status"].clone();
        h.edit(|state| {
            state["prs"][0]["status"] = json!({
                "state": "PENDING", "description": "Being reviewed",
                "createdAt": Timestamp::now().to_string()
            });
        });
        h.pr(2, &[("second.rs", b"fn b() {}\n")]);
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.mark(2).0,
            "SUCCESS",
            "another pull request was starved by the pending publication"
        );
        assert_eq!(h.mark(1).0, "PENDING");
        assert_eq!(h.reviews().len(), 2);
        assert_eq!(
            h.overview()["held"]["name#1"]["reason"],
            "the earlier review status could not be confirmed"
        );

        h.edit(|state| state["prs"][0]["status"] = accepted);
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        let sessions = h.reviews().len();
        let ends = h.log().iter().filter(|line| line["event"] == "end").count();
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);
        assert_eq!(h.reviews().len(), sessions);
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            ends + 1
        );
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            ends + 1,
            "the settled publication completed twice"
        );
    }

    #[tokio::test]
    async fn a_definitively_refused_status_waits_then_retries_once() {
        let h = Harness::new(&PLAN);
        let settings = h.settings_text(&PLAN).replace("at_once: 2", "at_once: 1");
        assert!(settings.contains("at_once: 1"));
        h.write("orchestration/review-desk.yml", &settings);
        h.pr(1, &yellow_files());
        h.edit(|state| state["fail_status"] = json!(["A person must look"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(
            h.mark(1),
            ("PENDING".to_owned(), "Being reviewed".to_owned())
        );
        let record = crate::attempt::read(
            &h.dir.join("desk"),
            &PullRequest {
                repository: h.repo.clone(),
                number: 1,
                title: "A change".to_owned(),
                body: "B".to_owned(),
                base: h.base.clone(),
                head: first_head(&h, 1),
            },
        )
        .unwrap()
        .unwrap();
        let publication = record.publication.as_ref().expect("pending publication");
        assert!(!publication.status_attempted);
        let retry_after: Timestamp = publication
            .retry_after
            .as_deref()
            .expect("refused retry deadline")
            .parse()
            .unwrap();
        assert!(retry_after > Timestamp::now());
        let sessions = h.reviews().len();
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            0
        );

        h.pr(2, &[("second.rs", b"fn b() {}\n")]);
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(2).0, "SUCCESS");
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        for _ in 0..2 {
            h.round(&mut shift).await.unwrap();
        }
        assert_eq!(
            h.gh_state()["status_writes"].as_u64().unwrap(),
            writes,
            "the refused status was retried before its hour"
        );
        assert_eq!(h.mark(2).0, "SUCCESS");
        assert_eq!(h.posts(1).len(), 1, "the refused publication was reposted");
        assert_eq!(h.reviews().len(), sessions + 1);
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            1,
            "only the other pull request completed while the refusal waited"
        );
        let overview = h.overview();
        assert_eq!(overview["failed"]["name#1"]["error"], REFUSED_RETRY_ERROR);
        assert!(overview["active"].get("name#1").is_none());
        assert!(
            overview["queue"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["pr"] != "name#1")
        );
        assert!(overview["seen"]["name#1"].get("held").is_some());
        assert_eq!(overview["held"]["name#1"]["error"], REFUSED_RETRY_ERROR);
        assert_eq!(
            h.mark(1),
            ("PENDING".to_owned(), "Being reviewed".to_owned())
        );

        age_publication_retry(&h, 1);
        h.edit(|state| state["fail_status"] = json!([]));
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        let sessions = h.reviews().len();
        let ends = h.log().iter().filter(|line| line["event"] == "end").count();
        h.round(&mut shift).await.unwrap();
        assert_eq!(
            h.gh_state()["status_writes"].as_u64().unwrap(),
            writes + 1,
            "the due retry did not dispatch the status once"
        );
        assert_eq!(h.mark(1).0, "PENDING");
        assert!(h.mark(1).1.starts_with(PERSON));
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(h.reviews().len(), sessions);
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            ends + 1
        );
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes + 1);
        assert_eq!(h.posts(1).len(), 1);
        assert_eq!(h.reviews().len(), sessions);
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            ends + 1
        );
    }

    #[tokio::test]
    async fn a_stale_success_with_changed_title_is_shown_only_as_failed_publication() {
        let h = Harness::new(&PLAN);
        h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        h.edit(|state| state["lose_status"] = json!(["Passed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        let sessions = h.reviews().len();
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            0
        );
        h.edit(|state| {
            let pr = &mut state["prs"][0];
            pr["title"] = json!("Changed title");
            pr["comments"].as_array_mut().unwrap().push(json!({
                "body": "/desk review", "createdAt": Timestamp::now().to_string(),
                "authorAssociation": "MEMBER", "viewerDidAuthor": false,
                "author": {"login": "someone"}
            }));
        });
        h.round(&mut h.shift()).await.unwrap();
        let overview = h.overview();
        assert_eq!(overview["failed"]["name#1"]["error"], UNCONFIRMED_ERROR);
        assert!(overview["active"].get("name#1").is_none());
        assert!(
            overview["queue"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["pr"] != "name#1")
        );
        assert!(overview["seen"]["name#1"].get("held").is_some());
        assert!(overview["held"]["name#1"]["reason"].as_str().is_some());
        assert_eq!(overview["held"]["name#1"]["error"], UNCONFIRMED_ERROR);
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);
        assert_eq!(h.reviews().len(), sessions);
        assert_eq!(
            h.log().iter().filter(|line| line["event"] == "end").count(),
            0
        );
        let record = crate::attempt::read(
            &h.dir.join("desk"),
            &PullRequest {
                repository: h.repo.clone(),
                number: 1,
                title: "A change".to_owned(),
                body: "B".to_owned(),
                base: h.base.clone(),
                head: first_head(&h, 1),
            },
        )
        .unwrap()
        .unwrap();
        assert!(record.publication.is_some() && !record.finished);
    }

    #[tokio::test]
    async fn a_paused_desk_keeps_a_pending_publication_failed_and_worker_idle() {
        let h = Harness::new(&PLAN);
        h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        h.edit(|state| state["lose_status"] = json!(["Passed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        h.edit(|state| {
            let pr = &mut state["prs"][0];
            pr["title"] = json!("Changed title");
            pr["comments"].as_array_mut().unwrap().push(json!({
                "body": "/desk review", "createdAt": Timestamp::now().to_string(),
                "authorAssociation": "MEMBER", "viewerDidAuthor": false,
                "author": {"login": "someone"}
            }));
        });
        let record_file = h.attempt_path(1);
        let record_before = std::fs::read(&record_file).unwrap();
        let log_file = h.dir.join("desk/reviews.jsonl");
        let log_before = std::fs::read(&log_file).unwrap();
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        let sessions = h.reviews().len();
        let posts = h.posts(1).len();

        let mut shift = h.shift();
        shift.paused_until = Some(Timestamp::now() + 1.hour());
        h.round(&mut shift).await.unwrap();
        assert!(shift.jobs.is_empty() && shift.active.is_empty());
        let overview = h.overview();
        assert_eq!(overview["failed"]["name#1"]["error"], UNCONFIRMED_ERROR);
        assert!(overview["active"].get("name#1").is_none());
        assert!(
            overview["queue"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["pr"] != "name#1")
        );
        assert!(overview["seen"]["name#1"].get("held").is_some());
        assert_eq!(overview["held"]["name#1"]["error"], UNCONFIRMED_ERROR);
        assert_eq!(h.mark(1).0, "SUCCESS");
        assert_eq!(std::fs::read(&record_file).unwrap(), record_before);
        assert_eq!(std::fs::read(&log_file).unwrap(), log_before);
        assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);
        assert_eq!(h.reviews().len(), sessions);
        assert_eq!(h.posts(1).len(), posts);
    }

    #[tokio::test]
    async fn no_checker_keeps_a_pending_publication_failed_across_restart() {
        let h = Harness::new(&PLAN);
        h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        h.edit(|state| state["lose_status"] = json!(["Passed"]));
        h.round(&mut h.shift()).await.unwrap();
        assert_eq!(h.mark(1).0, "SUCCESS");
        h.edit(|state| {
            let pr = &mut state["prs"][0];
            pr["title"] = json!("Changed title");
            pr["comments"].as_array_mut().unwrap().push(json!({
                "body": "/desk review", "createdAt": Timestamp::now().to_string(),
                "authorAssociation": "MEMBER", "viewerDidAuthor": false,
                "author": {"login": "someone"}
            }));
        });
        let record_file = h.attempt_path(1);
        let record_before = std::fs::read(&record_file).unwrap();
        let log_file = h.dir.join("desk/reviews.jsonl");
        let log_before = std::fs::read(&log_file).unwrap();
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        let sessions = h.reviews().len();
        let posts = h.posts(1).len();
        for model in ["chk-a", "chk-b", "spec-a", "spec-b"] {
            h.world().probe_fail.push(model.to_owned());
        }

        for restart in 0..2 {
            let mut shift = h.shift();
            let error = h.round(&mut shift).await.unwrap_err();
            assert!(error.contains("no checker is left"), "{error}");
            assert!(
                shift.jobs.is_empty() && shift.active.is_empty(),
                "restart {restart} launched work without a checker"
            );
            let overview = h.overview();
            assert_eq!(overview["failed"]["name#1"]["error"], UNCONFIRMED_ERROR);
            assert!(overview["active"].get("name#1").is_none());
            assert!(
                overview["queue"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|row| row["pr"] != "name#1")
            );
            assert!(overview["seen"]["name#1"].get("held").is_some());
            assert_eq!(overview["held"]["name#1"]["error"], UNCONFIRMED_ERROR);
            assert_eq!(h.mark(1).0, "SUCCESS");
            assert_eq!(std::fs::read(&record_file).unwrap(), record_before);
            assert_eq!(std::fs::read(&log_file).unwrap(), log_before);
            assert_eq!(h.gh_state()["status_writes"].as_u64().unwrap(), writes);
            assert_eq!(h.reviews().len(), sessions);
            assert_eq!(h.posts(1).len(), posts);
        }
    }

    #[tokio::test]
    async fn a_folder_change_waits_for_the_drained_lease_before_probes() {
        let h = Harness::new(&PLAN);
        h.world().slow.insert("chk-a".to_owned(), 300);
        h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
        let mut shift = h.shift();
        h.start(&mut shift).await.unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while h.reviews().is_empty() {
            assert!(std::time::Instant::now() < deadline, "review never started");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let old = h.dir.join("desk");
        let new = h.dir.join("desk2");
        std::fs::create_dir_all(&new).unwrap();
        assert!(FolderLock::claimed(&old));
        assert!(!FolderLock::claimed(&new));
        let probes = h.probe_models().len();
        assert_eq!(probes, 4, "{:?}", h.probe_models());
        let before_settings = h.settings_text(&PLAN);
        let settings = before_settings.replace(
            &format!("folder: {}", old.display()),
            &format!("folder: {}", new.display()),
        );
        assert_ne!(settings, before_settings);
        h.write("orchestration/review-desk.yml", &settings);
        shift.safety = probe::Safety::default();
        let error = h.start(&mut shift).await.unwrap_err();
        assert_eq!(
            error,
            "the desk folder changed while reviews are still running"
        );
        assert_eq!(
            h.probe_models().len(),
            probes,
            "due probes ran in the new folder before the old lease drained"
        );
        assert!(FolderLock::claimed(&old));
        assert!(!FolderLock::claimed(&new));

        Harness::drain(&mut shift).await;
        assert!(
            !FolderLock::claimed(&old),
            "the old folder claim survived drain"
        );
        assert_eq!(h.mark(1).0, "SUCCESS");

        h.pr(2, &[("other.rs", b"fn b() {}\n")]);
        shift.safety = probe::Safety::default();
        let before = h.probe_models().len();
        h.start(&mut shift).await.unwrap();
        assert_eq!(
            h.probe_models().len(),
            before + 4,
            "due probes did not run after the drained handover"
        );
        assert!(FolderLock::claimed(&new));
        assert!(!FolderLock::claimed(&old));
        Harness::drain(&mut shift).await;
        assert!(!FolderLock::claimed(&new));
    }

    #[tokio::test]
    async fn an_accepted_status_with_a_lost_reply_is_finalized_by_readback() {
        let h = Harness::new(&PLAN);
        h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
        h.edit(|state| state["lose_status"] = json!(["Passed"]));
        let mut shift = h.shift();
        h.round(&mut shift).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        let writes = h.gh_state()["status_writes"].as_u64().unwrap();
        let first = h.reviews().len();
        let record = crate::attempt::read(
            &h.dir.join("desk"),
            &PullRequest {
                repository: h.repo.clone(),
                number: 1,
                title: "A change".to_owned(),
                body: "B".to_owned(),
                base: h.base.clone(),
                head: first_head(&h, 1),
            },
        )
        .unwrap()
        .unwrap();
        assert!(!record.finished);
        assert!(
            record
                .publication
                .as_ref()
                .is_some_and(|publication| publication.status_attempted)
        );

        let mut restarted = h.shift();
        h.round(&mut restarted).await.unwrap();
        assert_eq!(h.mark(1), ("SUCCESS".to_owned(), "Passed".to_owned()));
        assert_eq!(
            h.gh_state()["status_writes"].as_u64().unwrap(),
            writes,
            "recovery sent a duplicate status"
        );
        assert_eq!(h.reviews().len(), first);
        let record = crate::attempt::read(
            &h.dir.join("desk"),
            &PullRequest {
                repository: h.repo.clone(),
                number: 1,
                title: "A change".to_owned(),
                body: "B".to_owned(),
                base: h.base.clone(),
                head: first_head(&h, 1),
            },
        )
        .unwrap()
        .unwrap();
        assert!(record.finished && record.publication.is_none());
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
        let code = {
            let state_dir = Path::new(&state);
            let _guard = GhLock::take(state_dir);
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input).unwrap();
            let body: Value = serde_json::from_str(&input).expect("gh body is JSON");
            let state_file = state_dir.join("state.json");
            let mut current: Value =
                serde_json::from_str(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
            match gh_answer(&path, &body, &mut current) {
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

    fn gh_node(pr: &Value) -> Value {
        let status = pr.get("status").filter(|status| !status.is_null());
        json!({
            "number": pr["number"], "title": pr["title"],
            "body": pr.get("body").and_then(Value::as_str).unwrap_or("B"), "state": pr["state"],
            "isDraft": pr.get("draft").and_then(Value::as_bool).unwrap_or(false),
            "baseRefOid": pr["base"], "headRefOid": pr["head"],
            "author": {"__typename": "User"},
            "repository": {"nameWithOwner": pr["repo"]},
            "commits": {"nodes": [{"commit": {
                "committedDate": pr["committed"],
                "status": status.map(|status| json!({"context": status})),
            }}]},
            "comments": {"nodes": pr.get("comments").cloned().unwrap_or_else(|| json!([]))},
            "reviews": {"nodes": pr.get("reviews").cloned().unwrap_or_else(|| json!([]))},
        })
    }

    fn gh_answer(path: &str, body: &Value, state: &mut Value) -> Result<Value, String> {
        if path == "graphql" {
            let query = body["query"].as_str().unwrap_or_default();
            if query.contains("search(") {
                let nodes: Vec<Value> = state["prs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|pr| pr["state"] == "OPEN" && !pr["draft"].as_bool().unwrap_or(false))
                    .map(gh_node)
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
                .find(|pr| pr["repo"] == repo.as_str() && pr["number"].as_u64() == number)
                .map(gh_node);
            return Ok(json!({"data": {"repository": {"pullRequest": found}}}));
        }
        if path.contains("/statuses/") {
            let writes = state["status_writes"].as_u64().unwrap_or(0) + 1;
            state["status_writes"] = json!(writes);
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
            let head = path.rsplit('/').next().unwrap_or_default();
            let now = Timestamp::now().to_string();
            let state_word = body["state"].as_str().unwrap_or_default().to_uppercase();
            let target = body.get("target_url").cloned().unwrap_or(Value::Null);
            for pr in state["prs"].as_array_mut().unwrap() {
                if pr["head"] == head {
                    pr["status"] = json!({"state": state_word, "description": text,
                        "createdAt": now, "targetUrl": target});
                }
            }
            let lost = state
                .get("lose_status")
                .and_then(Value::as_array)
                .is_some_and(|prefixes| {
                    prefixes
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|prefix| text.starts_with(prefix))
                });
            if lost {
                state["lose_status"] = json!([]);
                return Err("Bad Gateway (HTTP 502)".to_owned());
            }
            return Ok(json!({}));
        }
        if path.ends_with("/reviews") {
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

    /// A review limit fallback must continue
    /// in the existing native chat without copying context into a second
    /// chat, and an ambiguous fallback result must not trigger another
    /// fallback.
    mod same_chat_fallback {
        use super::*;

        /// Synthetic review chats created in the fake Paseo, keyed by native
        /// id and the model currently reported for that chat. Probe sessions
        /// are not review chats.
        fn review_chats(h: &Harness, seat: &str) -> Vec<(String, String)> {
            h.world()
                .agents
                .iter()
                .filter(|agent| agent.seat == seat && !agent.cwd.contains("/probe/"))
                .map(|agent| (agent.id.clone(), agent.model.clone()))
                .collect()
        }

        fn show(chats: &[(String, String)]) -> Vec<String> {
            chats
                .iter()
                .map(|(id, model)| format!("{id}={model}"))
                .collect()
        }

        #[tokio::test]
        async fn unsupported_switch_is_not_an_unaccounted_session() {
            let h = Harness::new(&PLAN);
            h.world().old_paseo = true;
            h.says("chk-a", "REV A", Says::Refuse);
            h.pr(1, &[("plain.rs", b"fn a() {}")]);
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.mark(1).0, "ERROR");
            assert!(h.mark(1).1.contains("same-chat"), "{:?}", h.mark(1));
            let before = review_chats(&h, "REV A");
            assert_eq!(before.len(), 1);
            h.world().old_paseo = false;
            h.edit(|state| state["prs"][0]["status"]["createdAt"] = json!(test_timestamp_old()));
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.mark(1).0, "SUCCESS");
            assert_eq!(
                review_chats(&h, "REV A"),
                vec![(before[0].0.clone(), "chk-b".into())]
            );
        }

        async fn resumed_case(case: &'static str, expect_success: bool) {
            let h = Harness::new(&PLAN);
            h.world().zero_resumed = true;
            h.world().zero_case = case;
            h.says("chk-a", "REV A", Says::Refuse);
            h.pr(1, &[("plain.rs", b"fn a() {}")]);
            h.round(&mut h.shift()).await.unwrap();
            assert_eq!(
                h.mark(1).0 == "SUCCESS",
                expect_success,
                "{case} {:?}",
                h.mark(1)
            );
            assert_eq!(h.reviews().len(), 1);
        }
        #[tokio::test]
        async fn zero_sub_accepts_only_its_exact_resume_instruction() {
            resumed_case("foreign", false).await;
            resumed_case("native", true).await;
        }
        #[tokio::test]
        async fn zero_sub_parses_reports_before_limit_phrases() {
            resumed_case("quota", true).await;
        }
        #[tokio::test]
        async fn zero_sub_reads_the_complete_original_turn() {
            resumed_case("disjoint", false).await;
            resumed_case("long", true).await;
        }
        #[tokio::test]
        async fn zero_sub_recovers_overlapping_tools_but_not_an_uncovered_sequence() {
            resumed_case("hole", false).await;
            resumed_case("overlap", true).await;
        }
        #[tokio::test]
        async fn zero_sub_fills_a_later_page_only_with_verified_older_calls() {
            resumed_case("cross-hole", false).await;
            resumed_case("cross-cursor", false).await;
            resumed_case("cross-complete", true).await;
        }
        #[tokio::test]
        async fn advisor_switch_wait_explains_the_missing_role() {
            let h = Harness::new(&Plan {
                reviewer: &["chk-a"],
                security: &["spec-b", "spec-c"],
                ..PLAN
            });
            h.world().old_paseo = true;
            h.says("spec-b", "REV SEC", Says::Refuse);
            h.pr(1, &[("auth.rs", b"fn a() {}")]);
            h.round(&mut h.shift()).await.unwrap();
            let (state, text) = h.mark(1);
            assert_eq!(state, "ERROR");
            assert!(
                text.contains("REV SEC") && text.contains("same-chat unavailable"),
                "{text}"
            );
        }
        #[tokio::test]
        async fn zero_sub_progress_is_not_a_finished_review() {
            let h = Harness::new(&PLAN);
            h.world().zero_resumed = true;
            h.world().zero_interim = true;
            h.says("chk-a", "REV A", Says::Refuse);
            h.pr(1, &[("plain.rs", b"fn a() {}")]);
            h.round(&mut h.shift()).await.unwrap();
            assert_eq!(h.mark(1).0, "SUCCESS");
            assert_eq!(h.reviews().len(), 1);
        }

        #[tokio::test]
        async fn zero_sub_second_limit_requires_exhaustion_before_switch() {
            let h = Harness::new(&PLAN);
            h.world().zero_resumed = true;
            h.world().zero_relapse = true;
            h.says("chk-a", "REV A", Says::Refuse);
            h.pr(1, &[("plain.rs", b"fn a() {}")]);
            h.round(&mut h.shift()).await.unwrap();
            assert_eq!(h.mark(1).0, "SUCCESS");
            assert_eq!(
                h.reviews(),
                vec![
                    ("REV A".into(), "chk-a".into()),
                    ("REV A".into(), "chk-b".into())
                ]
            );
            assert_eq!(review_chats(&h, "REV A").len(), 1);
        }

        #[tokio::test]
        async fn zero_sub_continues_without_a_second_vendor_or_prompt() {
            let h = Harness::new(&PLAN);
            h.world().zero_resumed = true;
            h.says("chk-a", "REV A", Says::Refuse);
            h.pr(1, &[("plain.rs", b"fn a() {}")]);
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();
            assert_eq!(h.reviews(), vec![("REV A".into(), "chk-a".into())]);
            assert_eq!(h.mark(1).0, "SUCCESS");
        }
        #[tokio::test]
        async fn a_continued_turn_timeout_requests_cleanup_without_another_launch() {
            let h = Harness::new(&PLAN);
            let desk = crate::session::Desk::open(
                &h.paseo,
                "project",
                &h.dir,
                "room",
                std::time::Duration::from_millis(180),
                &["a".into(), "b".into()],
            )
            .await
            .unwrap();
            let first = Model {
                company: "a".into(),
                provider: "claude".into(),
                model: "first".into(),
                effort: Some("xhigh".into()),
            };
            let second = Model {
                company: "b".into(),
                provider: "opencode".into(),
                model: "b/second".into(),
                effort: Some("max".into()),
            };
            h.says("first", "REV A", Says::Refuse);
            let labels = BTreeMap::from([("reviewAttempt".to_owned(), "one".to_owned())]);
            let failure = desk
                .review(&first, "REV A", &labels, "review", |_| {
                    Err::<(), _>("limited".to_owned())
                })
                .await
                .unwrap_err();
            let turn = *failure.continuation.unwrap();
            let chat = h.world().agents[0].id.clone();
            assert!(!turn.compatible(&Model {
                effort: None,
                ..first.clone()
            }));
            let before = desk
                .resume(turn.clone(), &second, "review", |_| Ok(()), || true)
                .await
                .unwrap_err();
            assert_eq!(before.disposition, crate::session::Disposition::Stopped);
            assert!(h.world().agents[0].previous.is_empty());
            h.world().switched_running = 10000;
            let err = desk
                .resume(turn, &second, "review", |_| Ok(()), || false)
                .await
                .unwrap_err();
            assert_eq!(err.disposition, crate::session::Disposition::Uncertain);
            let w = h.world();
            assert_eq!(w.agents.len(), 1);
            assert!(
                w.ran
                    .iter()
                    .any(|a| a.contains(&chat) && a.contains("stop")),
                "{:?}",
                w.ran
            );
        }

        #[tokio::test]
        async fn exhausted_claude_can_move_to_an_independent_opencode_model_in_place() {
            let h = Harness::new(&PLAN);
            let desk = crate::session::Desk::open(
                &h.paseo,
                "project",
                &h.dir,
                "room",
                std::time::Duration::from_secs(2),
                &["a".into(), "b".into()],
            )
            .await
            .unwrap();
            let first = Model {
                company: "a".into(),
                provider: "claude".into(),
                model: "first".into(),
                effort: Some("xhigh".into()),
            };
            let second = Model {
                company: "b".into(),
                provider: "opencode".into(),
                model: "b/second".into(),
                effort: Some("max".into()),
            };
            h.says("first", "REV A", Says::Refuse);
            let labels = BTreeMap::from([("reviewAttempt".to_owned(), "one".to_owned())]);
            let failure = desk
                .review(&first, "REV A", &labels, "review", |_| {
                    Err::<(), _>("limited".to_owned())
                })
                .await
                .unwrap_err();
            let turn = *failure.continuation.unwrap();
            let chat = h.world().agents[0].id.clone();
            let (_, seat) = desk
                .resume(
                    turn,
                    &second,
                    "review",
                    |t| {
                        if t.starts_with('{') {
                            Ok(())
                        } else {
                            Err("bad".into())
                        }
                    },
                    || false,
                )
                .await
                .unwrap();
            assert_eq!(seat.agent, chat);
            assert_eq!(seat.model, second);
            let world = h.world();
            assert_eq!(world.agents.len(), 1);
            assert_eq!(world.agents[0].mode, "build");
            assert_eq!(world.agents[0].options["permission"]["*"], "deny");
        }

        #[tokio::test]
        async fn a_changed_attempt_holds_before_any_switch_or_resend() {
            let h = Harness::new(&PLAN);
            let desk = crate::session::Desk::open(
                &h.paseo,
                "project",
                &h.dir,
                "room",
                std::time::Duration::from_secs(2),
                &["a".into()],
            )
            .await
            .unwrap();
            let first = Model {
                company: "a".into(),
                provider: "opencode".into(),
                model: "first".into(),
                effort: None,
            };
            h.says("first", "REV A", Says::Refuse);
            let labels = BTreeMap::from([("reviewAttempt".to_owned(), "one".to_owned())]);
            let failure = desk
                .review(&first, "REV A", &labels, "review", |_| {
                    Err::<(), _>("limited".to_owned())
                })
                .await
                .unwrap_err();
            h.world().agents[0].labels["reviewAttempt"] = json!("two");
            let second = Model {
                model: "second".into(),
                ..first
            };
            assert!(
                desk.resume(
                    *failure.continuation.unwrap(),
                    &second,
                    "review",
                    |_| Ok(()),
                    || false
                )
                .await
                .is_err()
            );
            assert_eq!(h.reviews(), vec![("REV A".into(), "first".into())]);
            assert_eq!(h.world().agents[0].turn, 0);
        }

        #[tokio::test]
        async fn same_account_continues_on_its_next_model_in_place() {
            let h = Harness::new(&PLAN);
            let desk = crate::session::Desk::open(
                &h.paseo,
                "project",
                &h.dir,
                "room",
                std::time::Duration::from_secs(2),
                &["a".into()],
            )
            .await
            .unwrap();
            let model = Model {
                company: "a".into(),
                provider: "opencode".into(),
                model: "first".into(),
                effort: None,
            };
            h.says("first", "REV A", Says::Refuse);
            let failure = desk
                .review(&model, "REV A", &Default::default(), "review", |_| {
                    Err::<(), _>("unavailable".to_owned())
                })
                .await
                .unwrap_err();
            let id = h.world().agents[0].id.clone();
            let second = Model {
                model: "second".into(),
                ..model
            };
            let (_, seat) = desk
                .resume(
                    *failure.continuation.unwrap(),
                    &second,
                    "review",
                    |t| {
                        if t.starts_with('{') {
                            Ok(())
                        } else {
                            Err("bad".into())
                        }
                    },
                    || false,
                )
                .await
                .unwrap();
            assert_eq!(seat.agent, id);
            assert_eq!(seat.model, second);
            assert_eq!(h.world().agents.len(), 1);
        }
        #[tokio::test]
        async fn wrong_restrictions_hold_after_switch_across_restart() {
            let h = Harness::new(&PLAN);
            h.world().bad_move = true;
            h.says("chk-a", "REV A", Says::Refuse);
            h.pr(1, &[("plain.rs", b"fn a() {}")]);
            for _ in 0..2 {
                let mut shift = h.shift();
                h.round(&mut shift).await.unwrap();
                assert_ne!(h.mark(1).0, "SUCCESS");
                assert_eq!(review_chats(&h, "REV A").len(), 1);
            }
        }
        #[tokio::test]
        async fn reviewer_refusal_continues_in_same_chat_without_copy() {
            let h = Harness::new(&PLAN);
            h.says("chk-a", "REV A", Says::Refuse);
            h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();

            let created = review_chats(&h, "REV A");
            let ids = show(&created);
            assert_eq!(
                created.len(),
                1,
                "no-copy: refusal fallback created a replacement chat; created review chats: {ids:?}"
            );
            assert_eq!(
                created[0].1, "chk-b",
                "the original chat did not switch to the next rung; created review chats: {ids:?}"
            );
            assert_eq!(
                h.mark(1).0,
                "SUCCESS",
                "same-chat fallback did not finish the review: {:?}",
                h.mark(1)
            );
        }

        #[tokio::test]
        async fn advisor_refusal_continues_in_same_chat_without_copy() {
            let h = Harness::new(&Plan {
                reviewer: &["chk-a"],
                security: &["spec-b", "spec-c"],
                ..PLAN
            });
            h.says("spec-b", "REV SEC", Says::Refuse);
            h.pr(1, &[("auth.rs", b"fn a() {}\n")]);
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();

            let created = review_chats(&h, "REV SEC");
            let ids = show(&created);
            assert_eq!(
                created.len(),
                1,
                "no-copy: advisor refusal fallback created a replacement chat; created review chats: {ids:?}"
            );
            assert_eq!(
                created[0].1, "spec-c",
                "the advisor chat did not switch to the next rung; created review chats: {ids:?}"
            );
            assert_eq!(
                h.mark(1).0,
                "SUCCESS",
                "same-chat advisor fallback did not finish the review: {:?}",
                h.mark(1)
            );
        }

        #[tokio::test]
        async fn ambiguous_fallback_result_does_not_repeat_fallback() {
            let h = Harness::new(&Plan {
                reviewer: &["chk-a", "chk-b", "chk-c"],
                ..PLAN
            });
            h.says("chk-a", "REV A", Says::Refuse);
            h.says("chk-b", "REV A", Says::Lost);
            h.pr(1, &[("plain.rs", b"fn a() {}\n")]);
            let mut shift = h.shift();
            h.round(&mut shift).await.unwrap();

            let created = review_chats(&h, "REV A");
            let ids = show(&created);
            assert_eq!(
                created.len(),
                1,
                "ambiguous fallback result must not create another chat or repeat the fallback; created review chats: {ids:?}"
            );
            assert_eq!(
                created[0].1, "chk-b",
                "the original chat did not perform the single fallback; created review chats: {ids:?}"
            );
            assert!(
                created.iter().all(|(_, model)| model != "chk-c"),
                "ambiguous fallback result started a duplicate fallback chat; created review chats: {ids:?}"
            );
            assert_ne!(
                h.mark(1).0,
                "SUCCESS",
                "an ambiguous fallback result was published as a completed review: {:?}",
                h.mark(1)
            );
        }
    }
}
