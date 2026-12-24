//! The desk at work: once a minute it looks for commits nobody has checked.
//!
//! It runs inside the Kontor server and stops with it. The settings file is read
//! again every minute, so a change counts at once and removing it turns the desk
//! off. A file named `STOP` in the desk's folder stops new reviews.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use jiff::{Timestamp, ToSpan};
use kontor_runtime_paseo::PaseoLiveTransport;
use kontor_runtime_paseo::client::{PaseoCommand, PaseoTransport};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::{Id, JoinSet};
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

use crate::check::check;
use crate::forge::{self, AGAIN, Forge, Open};
use crate::probe;
use crate::report::{Mark, Outcome};
use crate::room;
use crate::session::{self, Desk};
use crate::settings::{Live, Settings};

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
                        Some(reason) => warn!(%reason, "the review desk is not at work"),
                        None => info!("the review desk is at work"),
                    }
                    trouble = now;
                }
            }
        }
    }
}

/// What is going on right now. Losing it loses no result.
#[derive(Default)]
struct Shift {
    paseo: Option<Arc<PaseoLiveTransport>>,
    /// Each review says whether a company refused more work.
    jobs: JoinSet<bool>,
    active: HashMap<Id, Open>,
    /// When the limits of a session were last tried, and with what.
    proven: Option<(Timestamp, String)>,
    paused_until: Option<Timestamp>,
}

impl Shift {
    fn end(&mut self, ended: Result<(Id, bool), tokio::task::JoinError>) {
        let (id, refused) = match ended {
            Ok(ended) => ended,
            Err(error) => {
                warn!(%error, "a review broke off");
                (error.id(), false)
            }
        };
        self.active.remove(&id);
        if refused {
            self.paused_until = Some(Timestamp::now() + 1.hour());
        }
    }

    async fn round(&mut self, path: &Path) -> Result<(), String> {
        let text = fs::read_to_string(path).map_err(|_| "it has no settings file")?;
        let settings = Settings::parse(&text)?;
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
        let resting = self.paused_until.is_some_and(|until| now < until);
        let models = || settings.checkers.iter().chain(&settings.specialists);
        let with = format!("{:?} {:?}", server.version, models().collect::<Vec<_>>());
        let proven = self.proven.as_ref();
        if proven.is_none_or(|(at, before)| *before != with || now > *at + 24.hours()) {
            self.proven = None;
            if resting {
                return Err("nobody has proved yet that a session can only read".to_owned());
            }
            let tried = models().map(|m| probe::held(&paseo, &live.project, m, &live.folder));
            let tried: Result<Vec<_>, _> = join_all(tried).await.into_iter().collect();
            if let Err(reason) = tried {
                self.paused_until = Some(now + 1.hour());
                return Err(reason);
            }
            self.proven = Some((now, with));
        }

        let forge = Forge {
            gh: live.gh.clone(),
        };
        let lists = join_all(live.repositories.iter().map(|name| forge.open(name))).await;
        let (lists, missing): (Vec<_>, Vec<_>) = lists.into_iter().partition(Result::is_ok);
        let all: Vec<Open> = lists.into_iter().flatten().flatten().collect();

        let job = Arc::new(Job {
            settings,
            live,
            paseo,
            forge,
        });
        for open in all.iter().filter(|open| !resting && open.waits(now)) {
            let reference = open.reference();
            if self.jobs.len() >= job.live.at_once {
                break;
            }
            if !(self.active.values()).any(|active| active.reference() == reference) {
                let task = self.jobs.spawn(Arc::clone(&job).run(open.clone()));
                self.active.insert(task.id(), open.clone());
            }
        }
        if let Some(Err(reason)) = missing.into_iter().next() {
            return Err(reason);
        }
        let active: Vec<&Open> = self.active.values().collect();
        replace(
            &job.live.folder.join("state.json"),
            &overview(&all, &active, now),
        )?;
        job.close_rooms(&all, &active).await
    }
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
            // A complete review starts the count again.
            let whole = !started && line["failures"].as_array().is_some_and(Vec::is_empty);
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

/// The mark for one result, in GitHub's words and in ours.
fn verdict(outcome: &Outcome, again: bool) -> (&'static str, String) {
    let grave = outcome.open_questions.iter().any(|q| q.harm.is_grave());
    match (&outcome.mark, outcome.open_questions.len()) {
        (Mark::Passed, 0) if !outcome.doubts() => ("success", "Passed".to_owned()),
        (Mark::Passed, _) if grave => (
            "success",
            "Nothing proven, but an open question about a leak or lost data".to_owned(),
        ),
        (Mark::Passed, _) if !outcome.left_out.is_empty() => (
            "success",
            "Nothing proven, but not every specialist was asked".to_owned(),
        ),
        (Mark::Passed, open) => ("success", format!("Passed, open questions: {open}")),
        (Mark::ChangesNeeded, _) => (
            "failure",
            format!("Changes needed: {}", outcome.blocking.len()),
        ),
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

    async fn run(self: Arc<Self>, open: Open) -> bool {
        match self.review(&open).await {
            Ok(refused) => refused,
            Err((reason, again)) => {
                warn!(pull_request = %open.reference(), %reason, "a review failed");
                let text = not_reviewed(&reason, again);
                if let Err(reason) = self.forge.mark(&open.pr, "error", &text).await {
                    warn!(%reason, "the failure could not be marked");
                }
                false
            }
        }
    }

    /// Returns whether a company refused more work. An error says whether trying
    /// again can help.
    async fn review(&self, open: &Open) -> Result<bool, (String, bool)> {
        let pr = &open.pr;
        let fresh = || self.forge.one(&pr.repository, pr.number);
        let now = fresh().await.map_err(|e| (e, true))?;
        if now.pr.head != pr.head || !now.open || !now.waits(Timestamp::now()) {
            return Ok(false);
        }
        if let Some(mark) = now.posted() {
            // Only the mark is missing.
            let state = match mark {
                Mark::Passed => ("success", "No blocking problem, see the review"),
                Mark::ChangesNeeded => ("failure", "Changes needed, see the review"),
                Mark::NotReviewed(_) => ("error", "Not reviewed, see the review"),
            };
            let marked = self.forge.mark(pr, state.0, state.1).await;
            return marked.map(|()| false).map_err(|e| (e, true));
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

    async fn work(&self, open: &Open, started: Timestamp, again: bool) -> Result<bool, String> {
        let (pr, reference) = (&open.pr, open.reference());
        self.note(&json!({"event": "start", "at": started, "repository": pr.repository, "number": pr.number, "head": pr.head}))?;
        self.forge.mark(pr, "pending", "Being reviewed").await?;

        let (folder, asked, earlier) = (self.live.folder.clone(), pr.clone(), open.earlier());
        let (room, files) =
            tokio::task::spawn_blocking(move || room::open(&folder, &asked, earlier.as_deref()))
                .await
                .map_err(|e| e.to_string())??;
        let title = room::title(&pr.title, &reference);
        let timeout = Duration::from_secs(self.settings.timeout_minutes * 60);
        let desk = Desk::open(&*self.paseo, &self.live.project, &room, &title, timeout).await?;
        fs::write(workspace_of(&room), desk.workspace()).map_err(|e| e.to_string())?;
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
        let refused = failed && review.failures.iter().any(|f| f.contains(session::LIMIT));
        let again = again && failed;
        let after = self.forge.one(&pr.repository, pr.number).await?;
        // After the merge only a blocking problem is worth a comment. A review
        // that is tried again posts when it is complete.
        if let Some(text) = forge::post(outcome, &pr.head)
            .filter(|_| !again && (after.open || !outcome.blocking.is_empty()))
            && let Err(reason) = self.forge.post(pr, &text).await
        {
            // GitHub refuses a commit that was replaced. It may also have taken
            // the post without saying so.
            let after = self.forge.one(&pr.repository, pr.number).await?;
            if after.pr.head == pr.head && after.posted().is_none() {
                return Err(reason);
            }
        }
        let (state, text) = verdict(outcome, again);
        self.forge.mark(pr, state, &text).await?;
        self.note(&json!({"event": "end", "at": Timestamp::now(), "started": started, "committed": open.committed,
            "repository": pr.repository, "number": pr.number, "head": pr.head, "mark": text, "open": after.open,
            "blocking": outcome.blocking.len(), "questions": outcome.open_questions.len(),
            "suggestions": outcome.suggestions.len(), "specialists": review.consultations.len() + review.failures.len(), "failures": review.failures}))?;
        Ok(refused)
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
    use crate::report::{Harm, Question};
    use crate::room::PullRequest;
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
        assert_eq!(spent(&(log + "\n" + whole), "h", now()).1, 0);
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
        let (state, text) = mark(Mark::NotReviewed("why".to_owned()));
        assert_eq!((state, text.ends_with(AGAIN)), ("error", true));
    }

    #[test]
    fn kontor_shows_every_state_with_its_reason() {
        let all = [
            open(1, None),
            open(2, Some("SUCCESS")),
            open(3, Some("FAILURE")),
            open(4, Some("ERROR")),
            open(5, Some("PENDING")),
        ];
        let shown = overview(&all, &[&all[4]], now());
        assert_eq!(shown["queue"][0]["pr"], "name#1");
        assert_eq!(shown["active"]["name#2"]["stage"], "done");
        assert_eq!(shown["active"]["name#3"]["stage"], "waiting for author");
        assert_eq!(shown["failed"]["name#4"]["error"], "Not reviewed: why");
        assert_eq!(shown["active"]["name#5"]["stage"], "reviewing");
        assert_eq!(shown["active"]["name#5"]["key"], "KEY-1");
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
