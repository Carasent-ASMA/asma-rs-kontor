//! `kontor prompt`: generate a work-start prompt from a Jira issue.

mod attachments;
mod clipboard;
mod design;
mod field;
mod ocr;
mod render;
mod sanitize;

use std::io::Write as _;

use clap::ArgMatches;
use kontor_jira::{JiraReadError, JiraReadFailure, JiraReadOnly};
use serde_json::Value;

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::commit::auto::prompt::load_prompt_file;
use crate::git::commit::auto::service::{self, Outcome};
use crate::jira::client::{
    ClientSettings, SearchMode, build_client, build_search_jql, build_search_query,
    looks_like_issue_key, normalize_issue_key,
};
use crate::output::ExitClass;
use crate::screen::SecretSet;
use crate::work_settings::load_prompt_project;

use render::{DEFAULT_WORK_PROMPT_TEMPLATE, ResolvedIssue, render};

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    crate::git::checkout::process::install_interrupt_handler();
    let Some(from) = matches
        .get_one::<String>("from")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        eprintln!("❌ prompt needs --from KEY_OR_SEARCH");
        return ExitClass::Local;
    };
    let appends: Vec<String> = matches
        .get_many::<String>("append")
        .map(|values| values.cloned().collect())
        .unwrap_or_default();
    let config_dir = matches.get_one::<String>("config_dir").map(String::as_str);
    let project = match load_prompt_project(config_dir) {
        Ok(project) => project,
        Err(problem) => {
            let secrets = SecretSet::default();
            eprintln!("❌ {}", secrets.line(&problem));
            return ExitClass::Unexpected;
        }
    };
    let secrets = SecretSet::for_project(&project.project);
    let tracker = project.tracker.clone();
    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            eprintln!("❌ {}", secrets.line(&problem));
            return ExitClass::Unexpected;
        }
    };
    let project_key = client.project_key().to_owned();
    let (issue, resolved_payload) = match resolve_issue(&client, &from, &project_key, &secrets) {
        ResolveOutcome::Issue {
            issue,
            payload,
            note,
        } => {
            if let Some(note) = note {
                eprintln!("ℹ {}", secrets.line(&note));
            }
            (issue, payload)
        }
        ResolveOutcome::NoMatch => {
            eprintln!(
                "❌ {}",
                secrets.line(&format!("No Jira issues matched --from '{from}'"))
            );
            eprintln!(
                "ℹ {}",
                secrets.line(&format!(
                    "Try a more specific term or key prefix (examples: {project_key}-3, modules)"
                ))
            );
            return ExitClass::Unexpected;
        }
        ResolveOutcome::Multiple(issues) => {
            eprintln!(
                "❌ {}",
                secrets.line(&format!("Multiple Jira issues matched --from '{from}'"))
            );
            for (key, summary) in issues.into_iter().take(10) {
                eprintln!("› {}", secrets.line(&format!("- {key} · {summary}")));
            }
            return ExitClass::Unexpected;
        }
        ResolveOutcome::Failed(problem) => {
            eprintln!(
                "❌ {}",
                secrets.line(&format!(
                    "Jira integration failed while resolving --from: {problem}"
                ))
            );
            return ExitClass::Unexpected;
        }
        ResolveOutcome::Interrupted => {
            eprintln!("❌ Prompt generation interrupted");
            return ExitClass::Code(130);
        }
    };
    let payload = match resolved_payload {
        Some(payload) => payload,
        None => match run_future(run_future_interruptible(
            client.issue_payload_value(&issue.key),
        )) {
            Err(Interrupted) => {
                eprintln!("❌ Prompt generation interrupted");
                return ExitClass::Code(130);
            }
            Ok(Err(error)) => {
                print_jira_failure(
                    &secrets,
                    "Jira integration failed while building prompt",
                    &error,
                );
                return ExitClass::Unexpected;
            }
            Ok(Ok(Value::Object(payload))) => Value::Object(payload),
            Ok(Ok(_)) => {
                eprintln!(
                    "❌ {}",
                    secrets.line(
                        "Jira integration failed while building prompt: issue payload was not a JSON object"
                    )
                );
                return ExitClass::Unexpected;
            }
        },
    };
    let template = match project.settings.prompt_file.as_deref() {
        Some(relative) => match load_prompt_file(relative, &project.root, "work prompt") {
            Ok(template) => template,
            Err(problem) => {
                eprintln!("❌ {}", secrets.line(&problem));
                return ExitClass::Unexpected;
            }
        },
        None => DEFAULT_WORK_PROMPT_TEMPLATE.to_owned(),
    };
    let rendered = match run_future(run_future_interruptible(render(
        &client,
        tracker.site.as_deref(),
        &issue,
        &payload,
        &project.settings,
        &template,
        &appends,
        &secrets,
    ))) {
        Err(Interrupted) => {
            eprintln!("❌ Prompt generation interrupted");
            return ExitClass::Code(130);
        }
        Ok(rendered) => rendered,
    };
    if matches.get_flag("print_prompt") {
        print_preview(&rendered, &secrets);
    }
    let service_settings = project.settings.service_settings();
    let content = match service::generate_for(
        &service_settings,
        "project.work_prompt",
        "work prompt",
        &rendered.input,
    ) {
        Outcome::Interrupted => {
            eprintln!("❌ Prompt generation interrupted");
            return ExitClass::Code(130);
        }
        Outcome::Failed(reason) => {
            eprintln!("❌ {}", secrets.line("Prompt generation failed"));
            eprintln!("ℹ {}", secrets.line(&format!("Reason: {reason}")));
            return ExitClass::Unexpected;
        }
        Outcome::Answer(content) => content,
    };
    let sanitized = sanitize_generated_prompt(&content);
    if sanitized.is_empty() {
        eprintln!("❌ {}", secrets.line("AI backend response was empty"));
        return ExitClass::Unexpected;
    }
    let generated = secrets.screen(&sanitized);
    let should_print = matches.get_flag("stdout") || !matches.get_flag("copy");
    if should_print {
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(generated.as_bytes());
        let _ = stdout.write_all(b"\n");
        let _ = stdout.flush();
    }
    if matches.get_flag("copy")
        && let Err(problem) = clipboard::copy(&generated, &secrets)
    {
        eprintln!("❌ {}", secrets.line(&problem));
        return ExitClass::Unexpected;
    }
    if matches.get_flag("write_field") {
        match field::write_field(
            &client,
            &issue.key,
            &project.settings,
            &generated,
            matches.get_flag("force"),
        ) {
            field::FieldOutcome::Written => {}
            field::FieldOutcome::Interrupted(problem) => {
                eprintln!("❌ {}", secrets.line(&problem));
                return ExitClass::Code(130);
            }
            field::FieldOutcome::Failed(problem) => {
                eprintln!("❌ {}", secrets.line(&problem));
                return ExitClass::Unexpected;
            }
        }
    }
    ExitClass::Success
}

enum ResolveOutcome {
    Issue {
        issue: ResolvedIssue,
        payload: Option<Value>,
        note: Option<String>,
    },
    NoMatch,
    Multiple(Vec<(String, String)>),
    Failed(String),
    Interrupted,
}

fn resolve_issue(
    client: &JiraReadOnly,
    query_text: &str,
    project_key: &str,
    secrets: &SecretSet,
) -> ResolveOutcome {
    let normalized = normalize_issue_key(query_text);
    if looks_like_issue_key(&normalized) {
        return resolve_exact_issue(client, &normalized, query_text, secrets);
    }
    let query = build_search_query(query_text, project_key);
    let jql = if query.mode == SearchMode::Key {
        format!(
            "project = {project_key} AND key = \"{}\"",
            query.term.replace('"', "")
        )
    } else {
        build_search_jql(project_key, &query)
    };
    let value = match run_future(run_future_interruptible(client.search_values_page(
        &jql,
        "summary,issuetype,status,parent",
        30,
        None,
    ))) {
        Err(Interrupted) => return ResolveOutcome::Interrupted,
        Ok(Err(error)) => return ResolveOutcome::Failed(failure_text(&error)),
        Ok(Ok(value)) => value,
    };
    let mut issues = Vec::new();
    let prefix = format!("{project_key}-");
    if let Some(items) = value.get("issues").and_then(Value::as_array) {
        for item in items {
            let Some(object) = item.as_object() else {
                continue;
            };
            let Some(key) = object.get("key").and_then(Value::as_str) else {
                continue;
            };
            let key = normalize_issue_key(key);
            if !key.starts_with(&prefix) {
                continue;
            }
            if query.mode == SearchMode::Key && key != query.term {
                continue;
            }
            let Some(fields) = object.get("fields").and_then(Value::as_object) else {
                continue;
            };
            let Some(summary) = fields.get("summary").and_then(Value::as_str) else {
                continue;
            };
            let Some(issue_type) = fields
                .get("issuetype")
                .and_then(Value::as_object)
                .and_then(|issue_type| issue_type.get("name"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            issues.push(ResolvedIssue {
                key,
                summary: summary.to_owned(),
                issue_type: issue_type.to_owned(),
            });
        }
    }
    match issues.len() {
        1 => {
            let issue = issues.remove(0);
            let note = format!(
                "Resolved --from '{}' -> {}",
                secrets.line(query_text),
                secrets.line(&issue.key)
            );
            ResolveOutcome::Issue {
                issue,
                payload: None,
                note: Some(note),
            }
        }
        0 => ResolveOutcome::NoMatch,
        _ => ResolveOutcome::Multiple(
            issues
                .into_iter()
                .map(|issue| (secrets.line(&issue.key), secrets.line(&issue.summary)))
                .collect(),
        ),
    }
}

fn resolve_exact_issue(
    client: &JiraReadOnly,
    key: &str,
    query_text: &str,
    secrets: &SecretSet,
) -> ResolveOutcome {
    let payload = match run_future(run_future_interruptible(client.issue_payload_value(key))) {
        Err(Interrupted) => return ResolveOutcome::Interrupted,
        Ok(Err(error))
            if error.failure == JiraReadFailure::NotFound || error.status == Some(404) =>
        {
            return ResolveOutcome::NoMatch;
        }
        Ok(Err(error)) => return ResolveOutcome::Failed(failure_text(&error)),
        Ok(Ok(value)) => value,
    };
    let issue = match resolved_issue_from_payload(&payload, key) {
        Ok(issue) => issue,
        Err(problem) => return ResolveOutcome::Failed(problem),
    };
    let note = format!(
        "Resolved --from '{}' -> {}",
        secrets.line(query_text),
        secrets.line(&issue.key)
    );
    ResolveOutcome::Issue {
        issue,
        payload: Some(payload),
        note: Some(note),
    }
}

fn resolved_issue_from_payload(
    payload: &Value,
    fallback_key: &str,
) -> Result<ResolvedIssue, String> {
    let Some(object) = payload.as_object() else {
        return Err("issue payload was not a JSON object".to_owned());
    };
    let key = object
        .get("key")
        .and_then(Value::as_str)
        .map(normalize_issue_key)
        .unwrap_or_else(|| fallback_key.to_owned());
    let Some(fields) = object.get("fields").and_then(Value::as_object) else {
        return Err("issue payload was missing fields".to_owned());
    };
    let Some(summary) = fields.get("summary").and_then(Value::as_str) else {
        return Err("issue payload was missing summary".to_owned());
    };
    let Some(issue_type) = fields
        .get("issuetype")
        .and_then(Value::as_object)
        .and_then(|issue_type| issue_type.get("name"))
        .and_then(Value::as_str)
    else {
        return Err("issue payload was missing issuetype.name".to_owned());
    };
    Ok(ResolvedIssue {
        key,
        summary: summary.to_owned(),
        issue_type: issue_type.to_owned(),
    })
}

fn print_preview(rendered: &render::RenderedPrompt, secrets: &SecretSet) {
    eprintln!("========");
    eprintln!("AI backend prompt preview");
    eprintln!("========");
    eprintln!("{}", rendered.input);
    if !rendered.ignored_keys.is_empty() {
        let names: Vec<String> = rendered
            .ignored_keys
            .iter()
            .map(|name| secrets.line(name))
            .collect();
        eprintln!("========");
        eprintln!("Ignored keys: {}", names.join(", "));
        eprintln!("========");
    }
}

fn sanitize_generated_prompt(output: &str) -> String {
    let stripped = output.trim();
    let unfenced = if stripped.starts_with("```") {
        let lines: Vec<&str> = stripped.lines().collect();
        if lines.len() >= 3 && lines.last().is_some_and(|line| line.trim() == "```") {
            lines[1..lines.len() - 1].join("\n").trim().to_owned()
        } else {
            stripped.to_owned()
        }
    } else {
        stripped.to_owned()
    };
    let prefix = "Here is the kickoff prompt:";
    let without_prefix = if unfenced
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    {
        unfenced[prefix.len()..].trim_start()
    } else {
        unfenced.as_str()
    };
    without_prefix.trim().to_owned()
}

fn print_jira_failure(secrets: &SecretSet, heading: &str, error: &JiraReadError) {
    eprintln!("❌ {}", secrets.line(heading));
    eprintln!(
        "ℹ {}",
        secrets.line(&format!("Reason: {}", failure_reason(error)))
    );
    eprintln!(
        "ℹ {}",
        secrets.line(&format!("Details: {}", failure_detail(error)))
    );
}

fn failure_reason(error: &JiraReadError) -> String {
    match error.failure {
        JiraReadFailure::Permission
        | JiraReadFailure::Rejected
        | JiraReadFailure::NotFound
        | JiraReadFailure::RateLimited => match error.status {
            Some(code) => format!("http {code}"),
            None => error.detail().to_owned(),
        },
        JiraReadFailure::Timeout => "timeout".to_owned(),
        JiraReadFailure::Transport => match error.status {
            Some(code) => format!("http {code}"),
            None => "network error".to_owned(),
        },
        JiraReadFailure::Malformed => "invalid response".to_owned(),
        JiraReadFailure::Oversized => "invalid response".to_owned(),
        JiraReadFailure::Credential => "missing authentication".to_owned(),
        JiraReadFailure::Configuration => "invalid request".to_owned(),
        JiraReadFailure::Bounded => "search too broad".to_owned(),
    }
}

fn failure_detail(error: &JiraReadError) -> String {
    match error.server_reason() {
        Some(reason) => reason.to_owned(),
        None => error.detail().to_owned(),
    }
}

fn failure_text(error: &JiraReadError) -> String {
    format!("{}: {}", failure_reason(error), failure_detail(error))
}
