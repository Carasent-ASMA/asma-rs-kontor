//! `kontor jira transition`: choose one available workflow transition, apply
//! it at most once, then read the issue status to report only what is true.

use std::io::Write as _;

use kontor_jira::JiraReadFailure;

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::output::ExitClass;

use super::client::{ClientSettings, build_client, normalize_issue_key, safe_text};
use super::config::load_tracker;
use super::transition_errors::{
    Failure, apply_failure, client_problem, lookup_read_failure, parse_status_payload,
    status_read_failure,
};
use super::transition_select::{JiraTransition, parse_transitions, select_transition};

const LEGACY_JIRA_WRITE_REASON: &str = "legacy_connector_unavailable";

pub(crate) struct TransitionOptions {
    pub key: String,
    pub to: String,
    pub dry_run: bool,
    pub config_dir: Option<String>,
}

fn info(message: &str) {
    let _ = writeln!(std::io::stdout(), "ℹ {}", safe_text(message));
}

fn error(message: &str) {
    let _ = writeln!(std::io::stderr(), "❌ {}", safe_text(message));
}

fn stream(message: &str) {
    let _ = writeln!(std::io::stdout(), "› {}", safe_text(message));
}

pub(crate) fn run(options: TransitionOptions) -> ExitClass {
    process::install_interrupt_handler();
    let key = normalize_issue_key(&options.key);
    let tracker = match load_tracker(options.config_dir.as_deref()) {
        Ok(tracker) => tracker,
        Err(problem) => {
            return lookup_failure(&Failure::new("missing configuration", problem));
        }
    };
    if !options.dry_run
        && let Some(project_key) = tracker
            .project_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    {
        match crate::surface::kontor_governs(project_key) {
            Ok(true) => {
                error(&format!(
                    "Jira transition failed: {LEGACY_JIRA_WRITE_REASON}"
                ));
                let variable = crate::surface::surface_variable(project_key);
                info(&format!(
                    "direct Jira writes moved to Kontor; use the native Kontor Jira materialization or ticket-reconciliation operation, or run on the Paseo-direct surface ({variable}=paseo) where the CLI writes Jira itself"
                ));
                return ExitClass::Unexpected;
            }
            Ok(false) => {}
            Err(text) => {
                error(&text);
                return ExitClass::Unexpected;
            }
        }
    }
    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            let failure = client_problem(problem);
            return lookup_failure(&failure);
        }
    };
    let listed = run_future(run_future_interruptible(
        client.issue_transitions_value(&key),
    ));
    let value = match listed {
        Err(Interrupted) => {
            error("Jira transition interrupted");
            return ExitClass::Code(130);
        }
        Ok(Ok(value)) => value,
        Ok(Err(failure)) => {
            return lookup_failure(&lookup_read_failure(&failure));
        }
    };
    let transitions = parse_transitions(&value);
    let Some(selected) = select_transition(&transitions, &options.to) else {
        error(&format!("Transition not found: {}", options.to));
        if !transitions.is_empty() {
            info("Available transitions:");
            for item in &transitions {
                stream(&format!(
                    "- {} · {} -> {}",
                    item.id, item.name, item.to_status
                ));
            }
        }
        return ExitClass::Unexpected;
    };
    if options.dry_run {
        info(&format!(
            "[dry-run] would transition {key} via {} ({}) -> {}",
            selected.id, selected.name, selected.to_status
        ));
        return ExitClass::Success;
    }
    let applied = run_future(run_future_interruptible(
        client.apply_transition(&key, &selected.id),
    ));
    match applied {
        Err(Interrupted) => {
            error("Jira transition interrupted after the change was sent");
            report_unknown(&key);
            ExitClass::Code(130)
        }
        Ok(Ok(())) => readback_after_accepted(&client, &key, &selected),
        Ok(Err(failure)) if answer_is_unclear(&failure) => {
            readback_after_lost_answer(&client, &key, &selected)
        }
        Ok(Err(failure)) => {
            let failure = apply_failure(&failure);
            error(&format!("Jira transition failed: {}", failure.reason));
            if !failure.details.is_empty() {
                info(&failure.details);
            }
            ExitClass::Unexpected
        }
    }
}

fn answer_is_unclear(error: &kontor_jira::JiraReadError) -> bool {
    match error.status {
        Some(status) => status >= 500,
        None => matches!(
            error.failure,
            JiraReadFailure::Timeout | JiraReadFailure::Transport
        ),
    }
}

fn lookup_failure(failure: &Failure) -> ExitClass {
    error("Jira transition lookup failed");
    info(&format!("Reason: {}", failure.reason));
    info(&format!("Details: {}", failure.details));
    ExitClass::Unexpected
}

fn report_unknown(key: &str) {
    info(&format!(
        "The result is unknown; check the issue status with: kontor jira search --query {key}"
    ));
}

fn transitioned_message(key: &str, selected: &JiraTransition) -> String {
    format!(
        "Jira issue transitioned: {key} -> {} ({})",
        selected.to_status, selected.name
    )
}

fn readback_after_accepted(
    client: &kontor_jira::JiraReadOnly,
    key: &str,
    selected: &JiraTransition,
) -> ExitClass {
    let outcome = run_future(run_future_interruptible(client.issue_status_value(key)));
    match outcome {
        Err(Interrupted) => {
            error("Jira transition status read interrupted after the change was sent");
            report_unknown(key);
            ExitClass::Code(130)
        }
        Ok(Ok(value)) => match parse_status_payload(&value) {
            Ok((name, _)) if name == selected.to_status => {
                info(&transitioned_message(key, selected));
                ExitClass::Success
            }
            Ok((name, _)) => {
                error(&format!(
                    "Jira transition result unconfirmed: {key} status is {name}, not {}",
                    selected.to_status
                ));
                report_unknown(key);
                ExitClass::Unexpected
            }
            Err(failure) => {
                error(&format!(
                    "Jira transition status could not be read ({}: {})",
                    failure.reason, failure.details
                ));
                report_unknown(key);
                ExitClass::Unexpected
            }
        },
        Ok(Err(failure)) => {
            let failure = status_read_failure(&failure);
            error(&format!(
                "Jira transition status could not be read ({}: {})",
                failure.reason, failure.details
            ));
            report_unknown(key);
            ExitClass::Unexpected
        }
    }
}

fn readback_after_lost_answer(
    client: &kontor_jira::JiraReadOnly,
    key: &str,
    selected: &JiraTransition,
) -> ExitClass {
    let outcome = run_future(run_future_interruptible(client.issue_status_value(key)));
    match outcome {
        Err(Interrupted) => {
            error("Jira transition status read interrupted after the change was sent");
            report_unknown(key);
            ExitClass::Code(130)
        }
        Ok(Ok(value)) => match parse_status_payload(&value) {
            Ok((name, _)) if name == selected.to_status => {
                info(&transitioned_message(key, selected));
                ExitClass::Success
            }
            Ok((name, _)) => {
                error(&format!(
                    "Jira transition answer was lost; the issue status is {name}, not {}",
                    selected.to_status
                ));
                report_unknown(key);
                ExitClass::Unexpected
            }
            Err(failure) => {
                error(&format!(
                    "Jira transition answer was lost and the status could not be read ({}: {})",
                    failure.reason, failure.details
                ));
                report_unknown(key);
                ExitClass::Unexpected
            }
        },
        Ok(Err(failure)) => {
            let failure = status_read_failure(&failure);
            error(&format!(
                "Jira transition answer was lost and the status could not be read ({}: {})",
                failure.reason, failure.details
            ));
            report_unknown(key);
            ExitClass::Unexpected
        }
    }
}
