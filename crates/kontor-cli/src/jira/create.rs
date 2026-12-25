//! `kontor jira create`: validate every field locally, send one POST, then read
//! the created issue back before claiming success.

use std::ffi::OsStr;
use std::path::Path;

use clap_complete::engine::CompletionCandidate;
use serde_json::Value;

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::output::ExitClass;

use super::client::{ClientSettings, build_client, casefold, normalize_issue_key, safe_text};
use super::common::{
    Failure, client_problem, create_answer_is_unclear, create_failure, error, info,
    looks_like_credential_or_address, lookup_failure, refuse_if_governed, success, usage_error,
    validate_assignee_target, warn,
};
use super::config::{TrackerSettings, load_tracker};
use super::create_fields::{build_fields, check_readback, verify_fields};
use super::site::{SiteConfig, load_site};

pub(crate) const TICKET_TYPES: &[&str] = &[
    "feature", "bug", "refactor", "perf", "test", "chore", "docs", "style", "security",
];

pub(crate) struct CreateOptions {
    pub summary: String,
    pub ticket_type: Option<String>,
    pub issue_type: Option<String>,
    pub description: Option<String>,
    pub description_file: Option<String>,
    pub parent: Option<String>,
    pub labels: Vec<String>,
    pub acceptance_criteria_file: Option<String>,
    pub repro_steps_file: Option<String>,
    pub product: Option<String>,
    pub service: Option<String>,
    pub severity: Option<String>,
    pub assignee: String,
    pub no_assignee: bool,
    pub dry_run: bool,
    pub config_dir: Option<String>,
}

pub(crate) fn type_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let prefix = current.to_string_lossy();
    TICKET_TYPES
        .iter()
        .filter(|value| value.starts_with(prefix.as_ref()))
        .map(|value| CompletionCandidate::new(*value))
        .collect()
}

pub(crate) fn issue_type_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let prefix = current.to_string_lossy();
    let Ok(site) = load_site(super::completion::captured_config_dir().as_deref()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = site.issue_types.values().map(|t| t.name.clone()).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter(|name| name.starts_with(prefix.as_ref()))
        .map(|name| CompletionCandidate::new(safe_text(&name)))
        .collect()
}

pub(crate) fn option_candidates(field: &'static str, current: &OsStr) -> Vec<CompletionCandidate> {
    let prefix = current.to_string_lossy();
    let Ok(site) = load_site(super::completion::captured_config_dir().as_deref()) else {
        return Vec::new();
    };
    site.option_names(field)
        .into_iter()
        .filter(|name| name.starts_with(prefix.as_ref()))
        .map(|name| CompletionCandidate::new(safe_text(&name)))
        .collect()
}

pub(crate) fn run(options: CreateOptions) -> ExitClass {
    process::install_interrupt_handler();
    for (path, label) in [
        (&options.description_file, "description file"),
        (
            &options.acceptance_criteria_file,
            "acceptance criteria file",
        ),
        (&options.repro_steps_file, "repro steps file"),
    ] {
        if let Some(path) = path
            && !Path::new(path).is_file()
        {
            return usage_error(&format!("{label} does not exist or is not a file: {path}"));
        }
    }
    if options.no_assignee && options.assignee != "self" {
        return usage_error("Pass either --assignee or --no-assignee, not both");
    }
    if let Err(problem) = validate_assignee_target(&options.assignee) {
        return usage_error(&problem);
    }
    if options.ticket_type.is_some() == options.issue_type.is_some() {
        return usage_error("Pass exactly one of --type or --issue-type");
    }
    if options.description.is_some() == options.description_file.is_some() {
        return usage_error("Pass exactly one of --description or --description-file");
    }
    let tracker = match load_tracker(options.config_dir.as_deref()) {
        Ok(tracker) => tracker,
        Err(problem) => {
            error(&format!("Jira create failed: {problem}"));
            return ExitClass::Unexpected;
        }
    };
    let site = match load_site(options.config_dir.as_deref()) {
        Ok(site) => site,
        Err(problem) => {
            error(&format!("Jira create failed: {problem}"));
            return ExitClass::Unexpected;
        }
    };
    let (issue_type, labels) = match resolve_issue_type(&options, &site) {
        Ok(resolved) => resolved,
        Err(problem) => {
            error(&format!("Jira create failed: {problem}"));
            return ExitClass::Unexpected;
        }
    };
    if let Some(class) = refuse_if_governed(&tracker, "create", options.dry_run) {
        return class;
    }
    let description = match &options.description {
        Some(text) => text.clone(),
        None => match read_text(options.description_file.as_deref()) {
            Ok(text) => text,
            Err(problem) => return usage_error(&problem),
        },
    };
    let acceptance = match read_optional(options.acceptance_criteria_file.as_deref()) {
        Ok(text) => text,
        Err(problem) => return usage_error(&problem),
    };
    let repro = match read_optional(options.repro_steps_file.as_deref()) {
        Ok(text) => text,
        Err(problem) => return usage_error(&problem),
    };
    let mut assignee_account: Option<String> = None;
    if !options.no_assignee {
        if options.assignee == "self" {
            match build_client(&tracker, ClientSettings::command()) {
                Ok(client) => match read_self(&client) {
                    SelfOutcome::Interrupted => {
                        error("Jira create interrupted");
                        return ExitClass::Code(130);
                    }
                    SelfOutcome::Account(account) => assignee_account = Some(account),
                    SelfOutcome::Failed(failure) => {
                        warn(&format!(
                            "could not resolve the authenticated Jira account ({}: {}); creating unassigned",
                            failure.reason, failure.details
                        ));
                    }
                },
                Err(problem) => {
                    let failure = client_problem(problem);
                    warn(&format!(
                        "could not resolve the authenticated Jira account ({}: {}); creating unassigned",
                        failure.reason, failure.details
                    ));
                }
            }
        } else {
            assignee_account = Some(options.assignee.clone());
        }
    }
    let fields = match build_fields(
        &tracker,
        &site,
        &options,
        &description,
        issue_type.clone(),
        &labels,
        acceptance.as_deref(),
        repro.as_deref(),
        assignee_account.as_deref(),
    ) {
        Ok(fields) => fields,
        Err(details) => {
            error(&format!(
                "Jira create failed: Jira issue create failed: {details}"
            ));
            return ExitClass::Unexpected;
        }
    };
    if options.dry_run {
        let Some(text) = super::common::python_json_pretty(&fields) else {
            error("Jira create failed: the dry-run document could not be rendered");
            return ExitClass::Unexpected;
        };
        println!("{text}");
        return ExitClass::Success;
    }
    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            let failure = client_problem(problem);
            error(&format!(
                "Jira create failed: Jira issue create failed: {}",
                failure.details
            ));
            return ExitClass::Unexpected;
        }
    };
    let applied = run_future(run_future_interruptible(client.create_issue(&fields)));
    let key = match applied {
        Err(Interrupted) => {
            error("Jira create interrupted after the request was sent");
            report_may_exist(&options.summary, &tracker);
            return ExitClass::Code(130);
        }
        Ok(Ok(key)) => key,
        Ok(Err(problem)) if create_answer_is_unclear(&problem) => {
            let failure = create_failure(&problem);
            error(&format!(
                "Jira create failed: {}",
                format_create_failure(&failure)
            ));
            report_may_exist(&options.summary, &tracker);
            return ExitClass::Unexpected;
        }
        Ok(Err(problem)) => {
            let failure = create_failure(&problem);
            error(&format!(
                "Jira create failed: {}",
                format_create_failure(&failure)
            ));
            return ExitClass::Unexpected;
        }
    };
    let read_key = normalize_issue_key(&key);
    let wanted = verify_fields(&site, &fields);
    let readback = run_future(run_future_interruptible(
        client.issue_fields_value(&read_key, &wanted.join(",")),
    ));
    let observed = match readback {
        Err(Interrupted) => {
            error("Jira create interrupted while reading back after the request was sent");
            report_created_address(&key, &tracker, true);
            return ExitClass::Code(130);
        }
        Ok(Err(problem)) => {
            let failure = lookup_failure(&problem);
            error(&format!(
                "Jira create failed: Jira issue create failed: unverified: Jira created {key} but the issue could not be read back ({}: {})",
                failure.reason, failure.details
            ));
            report_created_address(&key, &tracker, true);
            return ExitClass::Unexpected;
        }
        Ok(Ok(value)) => value,
    };
    if let Err(problem) = check_readback(&site, &fields, &observed) {
        error(&format!(
            "Jira create failed: Jira issue create failed: unverified: {problem}"
        ));
        report_created_address(&key, &tracker, true);
        return ExitClass::Unexpected;
    }
    success(&format!("Created {key}"));
    report_created_address(&key, &tracker, false);
    ExitClass::Success
}

fn format_create_failure(failure: &Failure) -> String {
    if let Some(status) = failure.reason.strip_prefix("http ") {
        format!("Jira issue create failed ({status}): {}", failure.details)
    } else {
        format!("Jira issue create failed: {}", failure.details)
    }
}

fn report_may_exist(summary: &str, tracker: &TrackerSettings) {
    let query: String = summary
        .chars()
        .map(|character| {
            if character.is_control() || character == '"' {
                ' '
            } else {
                character
            }
        })
        .collect();
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    info(&format!(
        "The issue may exist; check with: kontor jira search --query \"{query}\""
    ));
    if let Some(site) = tracker
        .site
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        info(&format!(
            "Configured tracker: {}",
            site.trim_end_matches('/')
        ));
    }
}

fn report_created_address(key: &str, tracker: &TrackerSettings, may_exist: bool) {
    let Some(site) = tracker
        .site
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let address = format!("{}/browse/{key}", site.trim_end_matches('/'));
    if may_exist {
        info(&format!("The issue may exist: {address}"));
    } else {
        info(&address);
    }
}

fn resolve_issue_type(
    options: &CreateOptions,
    site: &SiteConfig,
) -> Result<(String, Vec<String>), String> {
    if let Some(issue_type) = &options.issue_type {
        return Ok((
            issue_type.clone(),
            canonicalize_labels(options.labels.iter().cloned()),
        ));
    }
    let ticket_type = options.ticket_type.as_deref().unwrap_or_default();
    let Some(mapping) = site.issue_types.get(ticket_type) else {
        let mut declared: Vec<&str> = site.issue_types.keys().map(String::as_str).collect();
        declared.sort();
        let declared = if declared.is_empty() {
            "none".to_owned()
        } else {
            declared.join(", ")
        };
        return Err(format!(
            "unknown --type '{ticket_type}': tracker/jira.yml declares no issue type mapping for it (declared: {declared})"
        ));
    };
    let labels = mapping
        .labels
        .iter()
        .cloned()
        .chain(options.labels.iter().cloned());
    Ok((mapping.name.clone(), canonicalize_labels(labels)))
}

fn canonicalize_labels(labels: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for label in labels {
        let key = casefold(label.trim());
        let canonical = if key == "orchestration-kontor" || key == "kontor-governed" {
            "orchestration-kontor".to_owned()
        } else {
            label
        };
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    out
}

fn read_text(path: Option<&str>) -> Result<String, String> {
    let path = path.ok_or_else(|| "description file is missing".to_owned())?;
    std::fs::read_to_string(path).map_err(|_| format!("cannot read file: {path}"))
}

fn read_optional(path: Option<&str>) -> Result<Option<String>, String> {
    match path {
        None => Ok(None),
        Some(path) => std::fs::read_to_string(path)
            .map(Some)
            .map_err(|_| format!("cannot read file: {path}")),
    }
}

enum SelfOutcome {
    Account(String),
    Interrupted,
    Failed(Failure),
}

fn read_self(client: &kontor_jira::JiraReadOnly) -> SelfOutcome {
    match run_future(run_future_interruptible(client.myself_value())) {
        Err(Interrupted) => SelfOutcome::Interrupted,
        Ok(Err(problem)) => SelfOutcome::Failed(super::common::myself_failure(&problem)),
        Ok(Ok(value)) => match value.as_object() {
            None => SelfOutcome::Failed(Failure::new(
                "schema mismatch",
                "Jira /myself payload was not a JSON object",
            )),
            Some(payload) => match payload
                .get("accountId")
                .and_then(Value::as_str)
                .filter(|account| !account.is_empty())
            {
                Some(account) if !looks_like_credential_or_address(account) => {
                    SelfOutcome::Account(account.to_owned())
                }
                Some(_) => SelfOutcome::Failed(Failure::new(
                    "schema mismatch",
                    "Jira /myself payload carried a credential-like accountId",
                )),
                None => SelfOutcome::Failed(Failure::new(
                    "schema mismatch",
                    "Jira /myself payload carried no accountId",
                )),
            },
        },
    }
}
