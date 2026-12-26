//! `kontor confluence`: local publish, pull, sync and spaces commands.

mod api;
mod completion;
mod fs_write;
mod parents;
mod progress;
mod publish;
mod publish_write;
mod pull;
mod settings;
mod sync;
mod sync_decide;
mod sync_exec;
mod sync_plan;

use std::path::PathBuf;

use clap::ArgMatches;

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::jira::client::{ClientSettings, safe_text};
use crate::jira::common::{error, info};
use crate::output::ExitClass;

use progress::Progress;

use api::{build_client, error_text};

pub(crate) use completion::space_candidates;

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some((name, sub)) = matches.subcommand() else {
        error("confluence needs a command: publish, pull, sync or spaces");
        return ExitClass::Local;
    };
    let config_dir = sub.get_one::<String>("config_dir").cloned();
    match name {
        "spaces" => run_spaces(config_dir),
        "publish" => {
            let source = sub
                .get_one::<String>("source")
                .map(PathBuf::from)
                .unwrap_or_default();
            let Some(destination) = sub.get_one::<String>("to").cloned() else {
                return crate::jira::common::usage_error("confluence publish needs --to PATH");
            };
            publish::run(publish::PublishOptions {
                source,
                destination,
                title: sub.get_one::<String>("title").cloned(),
                dry_run: sub.get_flag("dry_run"),
                config_dir,
            })
        }
        "pull" => {
            let Some(destination) = sub.get_one::<String>("page").cloned() else {
                return crate::jira::common::usage_error("confluence pull needs PAGE");
            };
            pull::run(pull::PullOptions {
                destination,
                output_dir: sub
                    .get_one::<String>("to")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(".")),
                dry_run: sub.get_flag("dry_run"),
                config_dir,
            })
        }
        "sync" => {
            let source = sub
                .get_one::<String>("source")
                .map(PathBuf::from)
                .unwrap_or_default();
            let Some(destination) = sub.get_one::<String>("to").cloned() else {
                return crate::jira::common::usage_error("confluence sync needs --to PATH");
            };
            let recursive = !sub.get_flag("no_recursive");
            sync::run(sync::SyncOptions {
                source,
                destination,
                recursive,
                dry_run: sub.get_flag("dry_run"),
                force: sub.get_one::<String>("force").cloned(),
                config_dir,
            })
        }
        other => {
            error(&format!("unknown confluence command: {other}"));
            ExitClass::Local
        }
    }
}

fn run_spaces(config_dir: Option<String>) -> ExitClass {
    let client = match build_client(config_dir.as_deref(), ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            error(&problem);
            return ExitClass::Unexpected;
        }
    };
    process::install_interrupt_handler();
    let progress = Progress::default();
    progress.set_current("Confluence spaces");
    match run_future(run_future_interruptible(client.spaces(200))) {
        Err(Interrupted) => {
            error(&progress.interrupted_message("spaces"));
            ExitClass::Code(130)
        }
        Ok(Ok(spaces)) => {
            if spaces.is_empty() {
                info("No Confluence spaces found.");
                return ExitClass::Success;
            }
            println!();
            for space in spaces {
                println!("  {:<20} {}", safe_text(&space.key), safe_text(&space.name));
            }
            println!();
            ExitClass::Success
        }
        Ok(Err(failure)) => {
            error(&format!("Failed to list spaces: {}", error_text(&failure)));
            ExitClass::Unexpected
        }
    }
}
