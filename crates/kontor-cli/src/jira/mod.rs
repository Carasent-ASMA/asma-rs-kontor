//! `kontor jira`: human-facing Jira commands with no daemon, tool or route.

pub(crate) mod client;
mod completion;
pub(crate) mod config;
mod picker;
mod search;
mod time;
mod transition;
mod transition_errors;
mod transition_select;

use std::ffi::OsStr;

use clap::ArgMatches;
use clap_complete::engine::CompletionCandidate;

use crate::output::{self, ExitClass};

pub(crate) fn capture_completion_context() {
    completion::capture_completion_context();
}

pub(crate) fn issue_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    completion::issue_candidates(current)
}

pub(crate) fn transition_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    completion::transition_candidates(current)
}

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some((name, sub)) = matches.subcommand() else {
        output::note("jira needs a command, such as search");
        return ExitClass::Local;
    };
    match name {
        "search" => search::run(search::SearchOptions {
            query: option(sub, "query").unwrap_or_default(),
            issue_class: option(sub, "class"),
            include_done: sub.get_flag("all"),
            limit: sub.get_one::<u32>("limit").copied().unwrap_or(50),
            config_dir: option(sub, "config_dir"),
        }),
        "transition" => {
            let Some(key) = option(sub, "key") else {
                output::note("jira transition needs a KEY");
                return ExitClass::Local;
            };
            let Some(to) = option(sub, "to") else {
                output::note("jira transition needs --to STATUS");
                return ExitClass::Local;
            };
            transition::run(transition::TransitionOptions {
                key,
                to,
                dry_run: sub.get_flag("dry_run"),
                config_dir: option(sub, "config_dir"),
            })
        }
        other => {
            output::note(format!("unknown jira command: {other}"));
            ExitClass::Local
        }
    }
}

fn option(matches: &ArgMatches, name: &str) -> Option<String> {
    matches.get_one::<String>(name).cloned()
}
