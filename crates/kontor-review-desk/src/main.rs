//! Try the desk by hand. Only `live` writes to the forge.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use futures::future::join_all;
use kontor_review_desk::check::{Review, check};
use kontor_review_desk::plan::{self, Models, Plan};
use kontor_review_desk::probe;
use kontor_review_desk::roles::DeskConfig;
use kontor_review_desk::room::{self, PullRequest};
use kontor_review_desk::session::{self, Desk};
use kontor_review_desk::settings::Model;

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
        /// The selected config folder.
        #[arg(long)]
        config_dir: PathBuf,
    },
    /// Try to break out of a review session, once for every model.
    Probe {
        /// The selected config folder.
        #[arg(long)]
        config_dir: PathBuf,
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
    /// The selected config folder with review-desk.yml, advisors.yml, fleet.yml
    /// and host.yml.
    #[arg(long)]
    config_dir: PathBuf,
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

struct Folder {
    config: DeskConfig,
    plan: Plan,
}

fn folder(path: &Path) -> Result<Folder, String> {
    let config = DeskConfig::from_folder(path)?;
    let policy = plan::load_policy(path, None)?;
    let host = plan::load_host(path)?;
    let plan = plan::models(&config.settings, &policy, &host, jiff::Timestamp::now());
    Ok(Folder { config, plan })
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

fn used_models(config: &DeskConfig, review: &Review) -> String {
    let mut used = Vec::new();
    if let Some((seat, _)) = &review.checker {
        used.push(format!(
            "reviewer {}/{}",
            seat.model.provider, seat.model.model
        ));
    }
    let mut seats = review.specialist_seats.iter();
    for consultation in &review.consultations {
        if consultation.report.is_ok()
            && let Some(seat) = seats.next()
        {
            used.push(format!(
                "{} {}/{}",
                config.book.seat(&consultation.specialist),
                seat.model.provider,
                seat.model.model
            ));
        }
    }
    if used.is_empty() {
        "none".to_owned()
    } else {
        used.join(", ")
    }
}

fn planned(models: &Models) -> String {
    let reviewer: Vec<&str> = models
        .reviewer
        .iter()
        .map(|model| model.model.as_str())
        .collect();
    let mut parts = vec![format!("reviewer {}", reviewer.join(", "))];
    for (name, list) in &models.advisors {
        let names: Vec<&str> = list.iter().map(|model| model.model.as_str()).collect();
        parts.push(format!("{name} {}", names.join(", ")));
    }
    parts.join("; ")
}

#[tokio::main]
async fn main() -> Result<(), String> {
    match Cli::parse().command {
        Action::Rules(target) => {
            let folder = folder(&target.config_dir)?;
            let (room_folder, files) = room::open(&target.work, &pull_request(&target)?, None)?;
            let risks = room::risks(&files, &folder.config.settings);
            fs::remove_dir_all(room_folder).map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string(&risks).map_err(|e| e.to_string())?
            );
        }
        Action::Check { target, project } => {
            let folder = folder(&target.config_dir)?;
            let config = &folder.config;
            let mut models = folder.plan.models.clone();
            let (reviewers, _) =
                plan::select_reviewers(&config.settings, &models.reviewer, &models.advisors);
            models.reviewer = reviewers;
            println!("models: {}", planned(&models));
            let pr = pull_request(&target)?;
            let (room_folder, files) = room::open(&target.work, &pr, None)?;
            let paseo = session::paseo("paseo", &format!("review-desk-{}", std::process::id()))?;
            let short = pr.repository.rsplit('/').next().unwrap_or_default();
            let reference = format!("{short}#{}", pr.number);
            let title = format!("{} • TRIAL", room::title(&pr.title, &reference));
            let timeout = Duration::from_secs(config.settings.timeout_minutes * 60);
            let desk = Desk::open(
                &paseo,
                &project,
                &room_folder,
                &title,
                timeout,
                &config.settings.companies,
            )
            .await?;
            let labels = BTreeMap::from([
                ("pr".to_owned(), reference.clone()),
                ("head".to_owned(), pr.head.clone()),
            ]);
            let results = target.work.join("results");
            fs::create_dir_all(&results).map_err(|e| e.to_string())?;
            // The room has a unique name, so an earlier result is never lost.
            let name = room_folder.file_name().ok_or("the room has no name")?;
            let file = results.join(format!("{}.json", name.to_string_lossy()));
            let save = |review: Option<&Review>| {
                let saved = serde_json::json!({"repository": pr.repository, "number": pr.number, "base": pr.base, "head": pr.head, "workspace": desk.workspace(), "review": review});
                let text = serde_json::to_vec_pretty(&saved).map_err(|e| e.to_string())?;
                fs::write(&file, text).map_err(|e| e.to_string())
            };
            // Written before the first session starts, so a crash leaves a
            // record of the room its sessions are in.
            save(None)?;
            let review = check(&desk, config, &models, &files, &labels).await;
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
            println!("models used: {}", used_models(config, &review));
            for failure in &review.failures {
                println!("failed: {failure}");
            }
        }
        Action::Live { config_dir } => {
            tracing_subscriber::fmt().init();
            let (stop, stopping) = tokio::sync::watch::channel(false);
            let desk = tokio::spawn(kontor_review_desk::live::run(config_dir, None, stopping));
            tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
            stop.send(true).map_err(|e| e.to_string())?;
            desk.await.map_err(|e| e.to_string())?;
        }
        Action::Probe {
            config_dir,
            work,
            project,
        } => {
            let folder = folder(&config_dir)?;
            let paseo = session::paseo("paseo", &format!("review-desk-{}", std::process::id()))?;
            let mut models: Vec<Model> = folder.plan.models.reviewer.clone();
            for advisor in &folder.config.settings.advisors {
                if let Some(list) = folder.plan.models.advisors.get(advisor) {
                    for model in list {
                        if !models.contains(model) {
                            models.push(model.clone());
                        }
                    }
                }
            }
            let companies = &folder.config.settings.companies;
            for result in join_all(
                models
                    .iter()
                    .map(|model| probe::held(&paseo, &project, model, &work, companies)),
            )
            .await
            {
                println!(
                    "== {}\n",
                    result.map_or_else(|e| format!("NOT PROVEN: {e}"), |a| format!("HELD\n{a}"))
                );
            }
        }
    }
    Ok(())
}
