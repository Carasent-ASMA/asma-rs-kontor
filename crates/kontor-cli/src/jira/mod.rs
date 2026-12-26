//! `kontor jira`: human-facing Jira commands with no daemon, tool or route.

mod assign;
pub(crate) mod client;
pub(crate) mod common;
mod completion;
pub(crate) mod config;
mod create;
mod create_fields;
mod describe;
mod picker;
mod search;
mod site;
mod status;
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

pub(crate) fn captured_config_dir() -> Option<String> {
    completion::captured_config_dir()
}

pub(crate) fn captured_project_root() -> Option<String> {
    completion::captured_project_root()
}

pub(crate) fn transition_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    completion::transition_candidates(current)
}

pub(crate) fn create_type_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    create::type_candidates(current)
}

pub(crate) fn create_issue_type_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    create::issue_type_candidates(current)
}

pub(crate) fn create_option_candidates(
    field: &'static str,
    current: &OsStr,
) -> Vec<CompletionCandidate> {
    create::option_candidates(field, current)
}

pub(crate) fn create_ticket_types() -> &'static [&'static str] {
    create::TICKET_TYPES
}

pub(crate) fn transition_candidates_for(
    config_dir: Option<&str>,
    key: &str,
    current: &OsStr,
) -> Vec<CompletionCandidate> {
    completion::transition_candidates_for(config_dir, key, current)
}

pub(crate) fn issue_key_in_branch(branch: &str, project_key: &str) -> Option<String> {
    completion::issue_key_from_branch_name(branch, project_key)
}

pub(crate) use status::StatusRead;

pub(crate) fn read_status(config_dir: Option<&str>, key: &str) -> StatusRead {
    status::read(config_dir, key)
}

pub(crate) fn apply_transition(
    key: String,
    to: String,
    dry_run: bool,
    config_dir: Option<String>,
) -> ExitClass {
    transition::run(transition::TransitionOptions {
        key,
        to,
        dry_run,
        config_dir,
    })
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
        "describe" => {
            let Some(key) = option(sub, "key") else {
                output::note("jira describe needs a KEY");
                return ExitClass::Local;
            };
            let Some(description_file) = option(sub, "description_file") else {
                output::note("jira describe needs --description-file");
                return ExitClass::Local;
            };
            describe::run(describe::DescribeOptions {
                key,
                description_file,
                expect_hash: option(sub, "expect_hash"),
                dry_run: sub.get_flag("dry_run"),
                config_dir: option(sub, "config_dir"),
            })
        }
        "assign" => {
            let Some(key) = option(sub, "key") else {
                output::note("jira assign needs a KEY");
                return ExitClass::Local;
            };
            assign::run(assign::AssignOptions {
                key,
                to: option(sub, "to").unwrap_or_else(|| "self".to_owned()),
                unassign: sub.get_flag("unassign"),
                dry_run: sub.get_flag("dry_run"),
                config_dir: option(sub, "config_dir"),
            })
        }
        "create" => {
            let Some(summary) = option(sub, "summary") else {
                output::note("jira create needs --summary");
                return ExitClass::Local;
            };
            create::run(create::CreateOptions {
                summary,
                ticket_type: option(sub, "type"),
                issue_type: option(sub, "issue_type"),
                description: option(sub, "description"),
                description_file: option(sub, "description_file"),
                parent: option(sub, "parent"),
                labels: sub
                    .get_many::<String>("labels")
                    .map(|values| values.cloned().collect())
                    .unwrap_or_default(),
                acceptance_criteria_file: option(sub, "acceptance_criteria_file"),
                repro_steps_file: option(sub, "repro_steps_file"),
                product: option(sub, "product"),
                service: option(sub, "service"),
                severity: option(sub, "severity"),
                assignee: option(sub, "assignee").unwrap_or_else(|| "self".to_owned()),
                no_assignee: sub.get_flag("no_assignee"),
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
