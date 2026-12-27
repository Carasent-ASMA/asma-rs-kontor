//! `kontor jira describe`: whole-body guarded description replacement with a
//! canonical ADF hash and a confirming read-back.

use std::io::Write as _;

use kontor_jira::markdown::{canonical_adf_hash, markdown_to_adf};
use serde_json::{Value, json};

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::output::ExitClass;

use super::client::{ClientSettings, build_client, normalize_issue_key};
use super::common::{
    Failure, client_problem, error, lookup_failure, refuse_if_governed, report_failure, success,
    update_answer_is_unclear, update_failure, usage_error,
};
use super::config::load_tracker;

pub(crate) struct DescribeOptions {
    pub key: String,
    pub description_file: String,
    pub expect_hash: Option<String>,
    pub dry_run: bool,
    pub config_dir: Option<String>,
}

pub(crate) fn run(options: DescribeOptions) -> ExitClass {
    process::install_interrupt_handler();
    let key = normalize_issue_key(&options.key);
    let tracker = match load_tracker(options.config_dir.as_deref()) {
        Ok(tracker) => tracker,
        Err(problem) => {
            report_failure("describe", &Failure::new("missing configuration", problem));
            return ExitClass::Unexpected;
        }
    };
    if let Some(class) = refuse_if_governed(&tracker, "describe", options.dry_run) {
        return class;
    }
    let body = match std::fs::read_to_string(&options.description_file) {
        Ok(body) => body,
        Err(_) => {
            return usage_error("description file cannot be read or does not exist");
        }
    };
    if body.trim().is_empty() {
        return usage_error("description file is empty; refusing to blank the description");
    }
    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            report_failure("describe", &client_problem(problem));
            return ExitClass::Unexpected;
        }
    };
    let current = match read_description(&client, &key) {
        ReadOutcome::Value(value) => value,
        ReadOutcome::Interrupted => {
            error("Jira describe interrupted");
            return ExitClass::Code(130);
        }
        ReadOutcome::Failed(failure) => {
            report_failure("describe", &failure);
            return ExitClass::Unexpected;
        }
    };
    let new_adf = match markdown_to_adf(&body) {
        Ok(document) => document,
        Err(problem) => {
            error(&format!("Jira describe failed: Description: {problem}"));
            return ExitClass::Unexpected;
        }
    };
    let current_hash = canonical_adf_hash(&current);
    let new_hash = canonical_adf_hash(&new_adf);
    let changed = current_hash != new_hash;
    if options.dry_run {
        let document = json!({
            "issueKey": key,
            "changed": changed,
            "currentHash": current_hash,
            "newHash": new_hash,
            "currentAdf": current,
            "newAdf": new_adf,
        });
        let Some(text) = super::common::python_json_pretty(&document) else {
            error("Jira describe failed: the dry-run document could not be rendered");
            return ExitClass::Unexpected;
        };
        let _ = writeln!(std::io::stdout(), "{text}");
        return ExitClass::Success;
    }
    let Some(expect_hash) = options.expect_hash else {
        return usage_error(
            "--expect-hash is required to apply; run --dry-run and review the current hash first",
        );
    };
    if expect_hash != current_hash {
        report_failure(
            "describe",
            &Failure::new(
                "baseline changed",
                format!(
                    "expected {expect_hash}, observed {current_hash}; re-run --dry-run and review the new baseline before retrying"
                ),
            ),
        );
        return ExitClass::Unexpected;
    }
    if !changed {
        success(&format!("{key} description unchanged (verified no-op)"));
        return ExitClass::Success;
    }
    let fields = json!({"description": new_adf});
    let applied = run_future(run_future_interruptible(
        client.update_issue_fields(&key, &fields),
    ));
    match applied {
        Err(Interrupted) => {
            error("Jira describe interrupted after the change was sent");
            report_unknown(&key);
            ExitClass::Code(130)
        }
        Ok(Ok(())) => confirm_description(&client, &key, &new_hash, false, None),
        Ok(Err(problem)) if update_answer_is_unclear(&problem) => {
            let failure = update_failure(&problem);
            confirm_description(&client, &key, &new_hash, true, Some(&failure))
        }
        Ok(Err(problem)) => {
            report_failure("describe", &update_failure(&problem));
            ExitClass::Unexpected
        }
    }
}

enum ReadOutcome {
    Value(Value),
    Interrupted,
    Failed(Failure),
}

fn read_description(client: &kontor_jira::JiraReadOnly, key: &str) -> ReadOutcome {
    match run_future(run_future_interruptible(
        client.issue_fields_value(key, "description"),
    )) {
        Err(Interrupted) => ReadOutcome::Interrupted,
        Ok(Err(problem)) => ReadOutcome::Failed(lookup_failure(&problem)),
        Ok(Ok(value)) if !value.is_object() => ReadOutcome::Failed(Failure::new(
            "schema mismatch",
            "Jira issue payload was not a JSON object",
        )),
        Ok(Ok(value)) => ReadOutcome::Value(
            value
                .get("fields")
                .and_then(Value::as_object)
                .and_then(|fields| fields.get("description"))
                .cloned()
                .unwrap_or(Value::Null),
        ),
    }
}

fn confirm_description(
    client: &kontor_jira::JiraReadOnly,
    key: &str,
    new_hash: &str,
    answer_unclear: bool,
    unclear: Option<&Failure>,
) -> ExitClass {
    let observed = match read_description(client, key) {
        ReadOutcome::Value(value) => canonical_adf_hash(&value),
        ReadOutcome::Interrupted => {
            error("Jira describe interrupted while reading back after the change was sent");
            report_unknown(key);
            return ExitClass::Code(130);
        }
        ReadOutcome::Failed(failure) => {
            let prefix = if answer_unclear {
                format!(
                    "description unverified: write answer was unclear ({}: {}); read back failed",
                    unclear
                        .map(|value| value.reason.as_str())
                        .unwrap_or("unknown"),
                    unclear
                        .map(|value| value.details.as_str())
                        .unwrap_or("unknown")
                )
            } else {
                "description unverified: read back failed".to_owned()
            };
            error(&format!(
                "Jira describe failed: {prefix} ({}: {})",
                failure.reason, failure.details
            ));
            return ExitClass::Unexpected;
        }
    };
    if observed == new_hash {
        success(&format!("{key} description updated and read back"));
        return ExitClass::Success;
    }
    if answer_unclear {
        let failure = unclear;
        error(&format!(
            "Jira describe failed: description unverified: write answer was unclear ({}: {}); read back {observed}, sent {new_hash}; reconcile before retrying",
            failure
                .map(|value| value.reason.as_str())
                .unwrap_or("unknown"),
            failure
                .map(|value| value.details.as_str())
                .unwrap_or("unknown")
        ));
    } else {
        error(&format!(
            "Jira describe failed: description not confirmed: read back {observed}, sent {new_hash}; treat the write as unverified and reconcile before retrying"
        ));
    }
    ExitClass::Unexpected
}

fn report_unknown(key: &str) {
    super::common::info(&format!(
        "The result is unknown; check the issue description with: kontor jira search --query {key}"
    ));
}
