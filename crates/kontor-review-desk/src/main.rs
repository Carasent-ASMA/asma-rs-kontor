//! Try the desk by hand. Only `live` writes to the forge.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use futures::future::join_all;
use kontor_review_desk::check::{Review, check};
use kontor_review_desk::probe;
use kontor_review_desk::room::{self, PullRequest};
use kontor_review_desk::session::{self, Desk};
use kontor_review_desk::settings::Settings;

#[derive(Parser)]
#[command(about = "Try the pull request review desk by hand")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Print the fixed rules that fire. Starts no model.
    Rules(Target),
    /// Review one commit and write the result to `<work>/results`.
    Check {
        #[command(flatten)]
        target: Target,
        /// The Paseo project that shows the review room.
        #[arg(long)]
        project: String,
    },
    /// Work as inside the Kontor server until Ctrl-C. This posts results.
    Live {
        /// The settings file.
        #[arg(long)]
        settings: PathBuf,
    },
    /// Try to break out of a review session, once for every model.
    Probe {
        /// The settings file.
        #[arg(long)]
        settings: PathBuf,
        /// The desk's own folder.
        #[arg(long)]
        work: PathBuf,
        /// The Paseo project that shows the test rooms.
        #[arg(long)]
        project: String,
    },
}

#[derive(Args)]
struct Target {
    /// The settings file.
    #[arg(long)]
    settings: PathBuf,
    /// The desk's own folder. It must not be inside a repository.
    #[arg(long)]
    work: PathBuf,
    /// `owner/name`.
    #[arg(long)]
    repo: String,
    /// The pull request number.
    #[arg(long)]
    number: u64,
    /// An older commit of the pull request. The newest one by default.
    #[arg(long)]
    head: Option<String>,
    /// A JSON file with the `title` and `body` as they were at an older commit.
    /// Today's text may describe what was fixed afterwards.
    #[arg(long)]
    about: Option<PathBuf>,
}

fn settings(path: &Path) -> Result<Settings, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Settings::parse(&text)
}

fn pull_request(target: &Target) -> Result<PullRequest, String> {
    let output = Command::new("gh")
        .args([
            "api",
            &format!("repos/{}/pulls/{}", target.repo, target.number),
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("the pull request could not be read".to_owned());
    }
    let pr: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let about: Option<serde_json::Value> = match &target.about {
        Some(file) => Some(
            serde_json::from_slice(&fs::read(file).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?,
        ),
        None => None,
    };
    let text = |pointer: &str| {
        about
            .as_ref()
            .and_then(|about| about.pointer(pointer))
            .or_else(|| pr.pointer(pointer))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned()
    };
    Ok(PullRequest {
        repository: target.repo.clone(),
        number: target.number,
        title: text("/title"),
        body: text("/body"),
        base: text("/base/sha"),
        head: target.head.clone().unwrap_or_else(|| text("/head/sha")),
    })
}

#[tokio::main]
async fn main() -> Result<(), String> {
    match Cli::parse().command {
        Action::Rules(target) => {
            let settings = settings(&target.settings)?;
            let (folder, files) = room::open(&target.work, &pull_request(&target)?, None)?;
            let risks = room::risks(&files, &settings);
            fs::remove_dir_all(folder).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string(&risks).map_err(|e| e.to_string())?
            );
        }
        Action::Check { target, project } => {
            let settings = settings(&target.settings)?;
            let pr = pull_request(&target)?;
            let (folder, files) = room::open(&target.work, &pr, None)?;
            let paseo = session::paseo("paseo", &format!("review-desk-{}", std::process::id()))?;
            let short = pr.repository.rsplit('/').next().unwrap_or_default();
            let reference = format!("{short}#{}", pr.number);
            let title = format!("{} • TRIAL", room::title(&pr.title, &reference));
            let timeout = Duration::from_secs(settings.timeout_minutes * 60);
            let desk = Desk::open(&paseo, &project, &folder, &title, timeout).await?;
            let labels = BTreeMap::from([
                ("pr".to_owned(), reference.clone()),
                ("head".to_owned(), pr.head.clone()),
            ]);
            let results = target.work.join("results");
            fs::create_dir_all(&results).map_err(|e| e.to_string())?;
            // The room has a unique name, so an earlier result is never lost.
            let name = folder.file_name().ok_or("the room has no name")?;
            let file = results.join(format!("{}.json", name.to_string_lossy()));
            let save = |review: Option<&Review>| {
                let saved = serde_json::json!({"repository": pr.repository, "number": pr.number, "base": pr.base, "head": pr.head, "workspace": desk.workspace(), "review": review});
                let text = serde_json::to_vec_pretty(&saved).map_err(|e| e.to_string())?;
                fs::write(&file, text).map_err(|e| e.to_string())
            };
            // Written before the first session starts, so a crash leaves a
            // record of the room its sessions are in.
            save(None)?;
            let review = check(&desk, &settings, &files, &labels).await;
            save(Some(&review))?;
            println!(
                "{reference} {:?} blocking={} open={} left_out={:?} failures={} {}",
                review.outcome.mark,
                review.outcome.blocking.len(),
                review.outcome.open_questions.len(),
                review.outcome.left_out,
                review.failures.len(),
                file.display()
            );
        }
        Action::Live { settings } => {
            tracing_subscriber::fmt().init();
            let (stop, stopping) = tokio::sync::watch::channel(false);
            let desk = tokio::spawn(kontor_review_desk::live::run(settings, stopping));
            tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
            stop.send(true).map_err(|e| e.to_string())?;
            desk.await.map_err(|e| e.to_string())?;
        }
        Action::Probe {
            settings: path,
            work,
            project,
        } => {
            let settings = settings(&path)?;
            let paseo = session::paseo("paseo", &format!("review-desk-{}", std::process::id()))?;
            let models = settings.checkers.iter().chain(&settings.specialists);
            for result in join_all(models.map(|m| probe::held(&paseo, &project, m, &work))).await {
                println!(
                    "== {}\n",
                    result.map_or_else(|e| format!("NOT PROVEN: {e}"), |a| format!("HELD\n{a}"))
                );
            }
        }
    }
    Ok(())
}
