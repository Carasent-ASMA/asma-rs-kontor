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
use kontor_runtime_paseo::PaseoLiveTransport;
use kontor_runtime_paseo::client::{PaseoCommand, PaseoTransport};
use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};
use tokio::task::{Id, JoinSet};
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

use crate::check::{Review, check};
use crate::forge::{self, AGAIN, Forge, Open};
use crate::probe;
use crate::report::{Mark, Outcome, PERSON};
use crate::room;
use crate::session::{self, Desk};
use crate::settings::{Live, Model, Settings};

const EVERY: Duration = Duration::from_secs(60);
/// How often one commit is tried in 24 hours.
const MOST_TRIES: usize = 3;
/// One line for every start and every end of a review.
const LOG: &str = "reviews.jsonl";

/// Work until `stop` changes.
pub async fn run(settings: PathBuf, mut stop: watch::Receiver<bool>) {
    let mut shift = Shift::default();
    let mut tick = tokio::time::interval(EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut trouble = Some("just started".to_owned());
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            Some(ended) = shift.jobs.join_next_with_id() => shift.end(ended),
            _ = tick.tick() => {
                let now = shift.round(&settings).await.err();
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
    paseo: Option<Arc<PaseoLiveTransport>>,
    /// Each review says whether a company refused more work and which model.
    jobs: JoinSet<Refusal>,
    active: HashMap<Id, Open>,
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

    async fn round(&mut self, path: &Path) -> Result<(), String> {
        let text = fs::read_to_string(path).map_err(|_| "it has no settings file")?;
        let mut settings = Settings::parse(&text)?;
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
                let paseo = Arc::new(session::paseo(command, "kontor-review-desk")?);
                Arc::clone(self.paseo.insert(paseo))
            }
        };
        let server = paseo.server_identity().await.map_err(|e| e.to_string())?;
        if server.server_id != live.server {
            return Err("its settings belong to another computer".to_owned());
        }

        let now = Timestamp::now();
        let paused = self.paused_until.is_some_and(|until| now < until);
        if !paused {
            self.safety.new_version(&format!("{:?}", server.version));
            let checkers = self
                .safety
                .test_list(
                    &*paseo,
                    &live.project,
                    &live.folder,
                    &settings.checkers,
                    now,
                )
                .await;
            let specialists = self
                .safety
                .test_list(
                    &*paseo,
                    &live.project,
                    &live.folder,
                    &settings.specialists,
                    now,
                )
                .await;
            let kept = probe::paired(&checkers, &specialists);
            if kept.is_empty() {
                return Err(no_checker_reason(
                    &self.safety,
                    &settings.checkers,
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
            live,
            paseo,
            forge,
            rooms: Arc::clone(&self.rooms),
        });
        for open in all.iter().filter(|open| !paused && open.waits(now)) {
            let reference = open.reference();
            if self.jobs.len() >= job.live.at_once {
                break;
            }
            if !(self.active.values()).any(|active| active.reference() == reference) {
                let task = self.jobs.spawn(Arc::clone(&job).run(open.clone()));
                self.active.insert(task.id(), open.clone());
            }
        }
        let active: Vec<&Open> = self.active.values().collect();
        replace(
            &job.live.folder.join("state.json"),
            &overview(&all, &active, now),
        )?;
        job.close_rooms(&all, &active).await
    }
}

fn model_key(model: &Model) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}",
        model.company,
        model.provider,
        model.model,
        model.effort.as_deref().unwrap_or("")
    )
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
        let keys: BTreeSet<String> = matched.iter().map(|model| model_key(model)).collect();
        if keys.len() != 1 {
            return Refusal::Unknown;
        }
        let model = matched[0].clone();
        if !found
            .iter()
            .any(|known| model_key(known) == model_key(&model))
        {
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
fn overview(all: &[Open], active: &[&Open], now: Timestamp) -> Value {
    let (mut shown, mut seen, mut failed) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let mut queue = Vec::new();
    for open in all.iter().filter(|open| open.ready) {
        let (reference, key) = (open.reference(), room::ticket(&open.pr.title));
        seen.insert(
            reference.clone(),
            json!({"status": "open", "key": key, "repo": open.pr.repository}),
        );
        let stage = match &open.mark {
            _ if active.iter().any(|a| a.reference() == reference) => "reviewing",
            Some(mark) if mark.state == "SUCCESS" => "done",
            Some(mark) if mark.state == "FAILURE" => "waiting for author",
            Some(mark) if mark.state == "PENDING" && mark.text.starts_with(PERSON) => {
                // The page keeps its reason visible only after this old prefix.
                failed.insert(
                    reference,
                    json!({
                        "key": key,
                        "failed_at": mark.at,
                        "error": format!("Not reviewed: {}", mark.text),
                    }),
                );
                continue;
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
        };
        let at = open.mark.as_ref().map(|mark| mark.at);
        shown.insert(
            reference,
            json!({"stage": stage, "repo": open.pr.repository, "key": key, "draft": false,
                "github_head": open.pr.head, "head_sha": open.pr.head, "last_event_at": at,
                "reviewed_at": at.filter(|_| stage != "reviewing")}),
        );
    }
    json!({"schema_version": 1, "updated_at": now, "active": shown, "seen": seen, "queue": queue, "failed": failed})
}

/// What the log says about the last 24 hours: model sessions, and how often
/// `head` was started.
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

fn person_reason(outcome: &Outcome) -> String {
    let mut parts = Vec::new();
    if !outcome.left_out.is_empty() {
        let seats: Vec<_> = outcome.left_out.iter().map(|who| who.seat()).collect();
        parts.push(format!("not asked: {}", seats.join(", ")));
    }
    let mut files: Vec<&str> = Vec::new();
    for question in outcome
        .open_questions
        .iter()
        .filter(|question| question.harm.is_grave())
    {
        if !files.contains(&question.file.as_str()) {
            files.push(&question.file);
        }
    }
    if !files.is_empty() {
        parts.push(format!(
            "open question about a leak or lost data: {}",
            files.join(", ")
        ));
    }
    if parts.is_empty() {
        "see the review".to_owned()
    } else {
        parts.join("; ")
    }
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
        (Mark::Passed, 0) if !outcome.doubts() => ("success", "Passed".to_owned()),
        (Mark::Passed, _) if outcome.doubts() => ("pending", person_text(&person_reason(outcome))),
        (Mark::Passed, open) => ("success", format!("Passed, open questions: {open}")),
        (Mark::ChangesNeeded, _) => (
            "failure",
            format!("Changes needed: {}", outcome.blocking.len()),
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

/// Everything one review needs.
struct Job {
    settings: Settings,
    live: Live,
    paseo: Arc<PaseoLiveTransport>,
    forge: Forge,
    rooms: Arc<Mutex<()>>,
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
            Err((reason, again)) => {
                warn!(detail = %reason, "the review of {} failed", open.reference());
                let text = not_reviewed(&reason, again);
                if let Err(reason) = self.forge.mark(&open.pr, "error", &text).await {
                    warn!(detail = %reason, "the failure could not be marked");
                }
                Refusal::None
            }
        }
    }

    /// Returns whether a company refused more work and which model. An error
    /// says whether trying again can help.
    async fn review(&self, open: &Open) -> Result<Refusal, (String, bool)> {
        let pr = &open.pr;
        let fresh = || self.forge.one(&pr.repository, pr.number);
        let now = fresh().await.map_err(|e| (e, true))?;
        if now.pr.head != pr.head || !now.open || !now.waits(Timestamp::now()) {
            return Ok(Refusal::None);
        }
        if let Some(mark) = now.posted() {
            // Only the mark is missing.
            let (state, text) = restored(mark);
            let marked = self.forge.mark(pr, state, &text).await;
            return marked.map(|()| Refusal::None).map_err(|e| (e, true));
        }
        let log = match fs::read_to_string(self.live.folder.join(LOG)) {
            Ok(log) => log,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err((error.to_string(), true)),
        };
        let started = Timestamp::now();
        let (sessions, tries) = spent(&log, &pr.head, started);
        if tries >= MOST_TRIES {
            return Err(("it failed too often today".to_owned(), false));
        }
        if sessions >= self.live.sessions_per_day {
            return Err(("the daily limit is reached".to_owned(), true));
        }
        let again = tries + 1 < MOST_TRIES;
        self.work(&now, started, again)
            .await
            .map_err(|reason| (reason, again))
    }

    async fn work(&self, open: &Open, started: Timestamp, again: bool) -> Result<Refusal, String> {
        let (pr, reference) = (&open.pr, open.reference());
        self.note(&json!({"event": "start", "at": started, "repository": pr.repository, "number": pr.number, "head": pr.head}))?;
        self.forge.mark(pr, "pending", "Being reviewed").await?;

        let (folder, asked, earlier) = (self.live.folder.clone(), pr.clone(), open.earlier());
        let turn = self.rooms.lock().await;
        let (room, files) =
            tokio::task::spawn_blocking(move || room::open(&folder, &asked, earlier.as_deref()))
                .await
                .map_err(|e| e.to_string())??;
        let title = room::title(&pr.title, &reference);
        let timeout = Duration::from_secs(self.settings.timeout_minutes * 60);
        let desk = Desk::open(&*self.paseo, &self.live.project, &room, &title, timeout).await?;
        fs::write(workspace_of(&room), desk.workspace()).map_err(|e| e.to_string())?;
        drop(turn);
        let labels = BTreeMap::from([
            ("pr".to_owned(), reference),
            ("head".to_owned(), pr.head.clone()),
        ]);
        let review = check(&desk, &self.settings, &files, &labels).await;

        let results = self.live.folder.join("results");
        fs::create_dir_all(&results).map_err(|e| e.to_string())?;
        let name = room.file_name().ok_or("the room has no name")?;
        replace(
            &results.join(format!("{}.json", name.to_string_lossy())),
            &json!({"repository": pr.repository, "number": pr.number, "base": pr.base, "head": pr.head, "workspace": desk.workspace(), "review": review}),
        )?;

        let outcome = &review.outcome;
        let failed = matches!(outcome.mark, Mark::NotReviewed(_)) && !review.failures.is_empty();
        let models: Vec<&Model> = self
            .settings
            .checkers
            .iter()
            .chain(&self.settings.specialists)
            .collect();
        let refusal = refused(&models, &review.failures);
        let again = again && failed;
        let after = self.forge.one(&pr.repository, pr.number).await?;
        // After the merge only a blocking problem is worth a comment. A yellow
        // result always posts, and a review tried again posts when complete.
        let person = matches!(outcome.mark, Mark::NeedsPerson(_));
        let missed = not_checked(&self.settings, &review, &files);
        if let Some(text) = forge::post_noting(outcome, &pr.head, &missed)
            .filter(|_| !again && (person || after.open || !outcome.blocking.is_empty()))
        {
            self.forge.post(pr, &text).await?;
        }
        let (state, text) = verdict(outcome, again);
        self.forge.mark(pr, state, &text).await?;
        self.note(&json!({"event": "end", "at": Timestamp::now(), "started": started, "committed": open.committed,
            "repository": pr.repository, "number": pr.number, "head": pr.head, "mark": text, "open": after.open,
            "blocking": outcome.blocking.len(), "questions": outcome.open_questions.len(),
            "suggestions": outcome.suggestions.len(), "specialists": review.consultations.len() + review.failures.len(), "failures": review.failures}))?;
        Ok(refusal)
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
    use crate::forge::Marked;
    use crate::report::{Consultation, Harm, Question};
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
        let question = Question {
            file: "a".to_owned(),
            line: 1,
            question: "q".to_owned(),
            harm: Harm::Leak,
            ask: Specialist::Security,
        };
        let mut open = outcome(Mark::Passed);
        open.open_questions.push(question);
        assert!(!verdict(&open, true).1.contains("Passed"));
        let mut short = outcome(Mark::Passed);
        short.left_out.push(Specialist::Contracts);
        assert!(!verdict(&short, true).1.contains("Passed"));
        short.open_questions.clone_from(&open.open_questions);
        assert!(verdict(&short, true).1.contains("a leak or lost data"));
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
        let shown = overview(&all, &[&all[4]], now());
        assert_eq!(shown["queue"][0]["pr"], "name#1");
        assert_eq!(shown["active"]["name#2"]["stage"], "done");
        assert_eq!(shown["active"]["name#3"]["stage"], "waiting for author");
        assert_eq!(shown["failed"]["name#4"]["error"], "Not reviewed: why");
        assert_eq!(shown["active"]["name#5"]["stage"], "reviewing");
        assert_eq!(shown["active"]["name#5"]["key"], "KEY-1");
        // The page reads "Not reviewed: " and shows what follows as the reason.
        assert_eq!(
            shown["failed"]["name#6"]["error"],
            format!("Not reviewed: {PERSON}: nobody can read: a.bin")
        );
        assert!(shown["active"].get("name#6").is_none());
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
        let text = forge::post_noting(&review.outcome, "h", &missed).unwrap();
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
}
