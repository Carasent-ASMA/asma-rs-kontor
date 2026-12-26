//! `kontor confluence sync`: one read-only plan first, then its effects.

use std::path::{Path, PathBuf};

use kontor_jira::confluence::ConfluenceClient;

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::jira::client::ClientSettings;
use crate::jira::common::{error, info, success};

use super::api::{build_client, load_default_space};
use super::progress::Progress;
use super::sync_exec::execute_plan;
use super::sync_plan::{Action, Plan, build_plan};

pub(crate) struct SyncOptions {
    pub source: PathBuf,
    pub destination: String,
    pub recursive: bool,
    pub dry_run: bool,
    pub force: Option<String>,
    pub config_dir: Option<String>,
}

pub(crate) fn run(options: SyncOptions) -> crate::output::ExitClass {
    use crate::output::ExitClass;
    if !options.source.exists() {
        error(&format!(
            "Source does not exist: {}",
            options.source.display()
        ));
        return ExitClass::Local;
    }
    if options.source.is_file()
        && !matches!(
            options.source.extension().and_then(|value| value.to_str()),
            Some("md" | "markdown")
        )
    {
        error(&format!(
            "Not a Markdown file: {}",
            options.source.display()
        ));
        return ExitClass::Unexpected;
    }
    let client = match build_client(options.config_dir.as_deref(), ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            error(&problem);
            return ExitClass::Unexpected;
        }
    };
    let default_space = match load_default_space(options.config_dir.as_deref()) {
        Ok(space) => space,
        Err(problem) => {
            error(&problem);
            return ExitClass::Unexpected;
        }
    };
    let label = if options.source.is_file() {
        options
            .source
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        options.source.display().to_string()
    };
    if let Some(force) = options.force.as_deref() {
        info(&format!(
            "--force {force}: always {}",
            if force == "local" { "push" } else { "pull" }
        ));
    }
    info(&format!("Syncing: {label} ↔ {}", options.destination));
    if options.dry_run {
        info("--dry-run enabled: previewing without making changes");
    }
    process::install_interrupt_handler();
    let progress = Progress::default();
    progress.set_current(label);
    let outcome = run_future(run_future_interruptible(run_sync(
        &client,
        &default_space,
        &options,
        &progress,
    )));
    match outcome {
        Err(Interrupted) => {
            error(&progress.interrupted_message("sync"));
            ExitClass::Code(130)
        }
        Ok(Ok(conflicts)) if conflicts > 0 => {
            error(&format!(
                "Confluence sync finished with {conflicts} conflict(s); resolve the markers in the file(s) and run sync again"
            ));
            ExitClass::Code(1)
        }
        Ok(Ok(_)) => ExitClass::Success,
        Ok(Err(problem)) => {
            error(&problem);
            ExitClass::Unexpected
        }
    }
}

async fn run_sync(
    client: &ConfluenceClient,
    default_space: &str,
    options: &SyncOptions,
    progress: &Progress,
) -> Result<usize, String> {
    let plan = build_plan(
        client,
        default_space,
        &options.source,
        &options.destination,
        options.recursive,
        options.force.as_deref(),
    )
    .await?;
    for note in &plan.notes {
        info(note);
    }
    if options.dry_run {
        for parent in &plan.missing_parents {
            success(&format!(
                "🔍 [DRY RUN] Would create the parent page '{parent}'"
            ));
        }
        for action in &plan.actions {
            success(&dry_run_message(action, &plan));
        }
        if plan.actions.is_empty() && plan.missing_parents.is_empty() {
            success(
                plan.already
                    .as_deref()
                    .unwrap_or("Already in sync — nothing to do."),
            );
        }
        return Ok(0);
    }
    execute_plan(client, &plan, progress).await
}

fn dry_run_message(action: &Action, plan: &Plan) -> String {
    match action {
        Action::PushNew { path, title } => {
            let parent = if plan.parent_path.is_empty() {
                plan.space.clone()
            } else {
                format!("{}/{}", plan.space, plan.parent_path)
            };
            format!(
                "🔍 [DRY RUN] Would create page '{}' → {parent}/{title}",
                file_name(path)
            )
        }
        Action::PushUpdate { path, forced, .. } => {
            if *forced {
                format!(
                    "🔍 [DRY RUN] Would force-replace page '{}'",
                    file_name(path)
                )
            } else {
                format!("🔍 [DRY RUN] Would replace page '{}'", file_name(path))
            }
        }
        Action::Pull {
            page,
            target,
            forced,
            ..
        } => {
            if *forced {
                format!(
                    "🔍 [DRY RUN] Would force-pull '{}' → {}",
                    page.title,
                    target.display()
                )
            } else {
                format!(
                    "🔍 [DRY RUN] Would pull newer '{}' → {}",
                    page.title,
                    target.display()
                )
            }
        }
        Action::Conflict { path, .. } => format!(
            "🔍 [DRY RUN] Would write conflict markers to '{}'",
            file_name(path)
        ),
    }
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}
