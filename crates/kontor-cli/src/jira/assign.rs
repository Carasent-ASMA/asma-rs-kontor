//! `kontor jira assign`: set, re-point or clear one issue's assignee, at most
//! once, then read the live assignee back before claiming success.

use serde_json::{Value, json};

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::output::ExitClass;

use super::client::{ClientSettings, build_client, normalize_issue_key};
use super::common::{
    Failure, client_problem, error, info, looks_like_credential_or_address, lookup_failure,
    myself_failure, refuse_if_governed, report_failure, success, update_answer_is_unclear,
    update_failure, usage_error, validate_assignee_target,
};
use super::config::load_tracker;

pub(crate) struct AssignOptions {
    pub key: String,
    pub to: String,
    pub unassign: bool,
    pub dry_run: bool,
    pub config_dir: Option<String>,
}

pub(crate) fn run(options: AssignOptions) -> ExitClass {
    process::install_interrupt_handler();
    let key = normalize_issue_key(&options.key);
    if options.unassign && options.to != "self" {
        return usage_error("Pass either --to or --unassign, not both");
    }
    if let Err(problem) = validate_assignee_target(&options.to) {
        return usage_error(&problem);
    }
    let tracker = match load_tracker(options.config_dir.as_deref()) {
        Ok(tracker) => tracker,
        Err(problem) => {
            report_failure("assign", &Failure::new("missing configuration", problem));
            return ExitClass::Unexpected;
        }
    };
    if let Some(class) = refuse_if_governed(&tracker, "assign", options.dry_run) {
        return class;
    }
    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            report_failure("assign", &client_problem(problem));
            return ExitClass::Unexpected;
        }
    };
    let account_id: Option<String> = if options.unassign {
        None
    } else if options.to != "self" {
        Some(options.to.clone())
    } else {
        match read_self(&client) {
            SelfOutcome::Account(account) => Some(account),
            SelfOutcome::Interrupted => {
                error("Jira assign interrupted");
                return ExitClass::Code(130);
            }
            SelfOutcome::Failed(failure) => {
                error(&format!(
                    "could not resolve the authenticated Jira account ({}: {})",
                    failure.reason, failure.details
                ));
                return ExitClass::Unexpected;
            }
        }
    };
    let target = account_id.clone().unwrap_or_else(|| "nobody".to_owned());
    if options.dry_run {
        info(&format!("would set {key} assignee to {target}"));
        return ExitClass::Success;
    }
    let assignee = match &account_id {
        Some(account) => json!({"accountId": account}),
        None => Value::Null,
    };
    let fields = json!({"assignee": assignee});
    let applied = run_future(run_future_interruptible(
        client.update_issue_fields(&key, &fields),
    ));
    match applied {
        Err(Interrupted) => {
            error("Jira assign interrupted after the change was sent");
            info(&format!(
                "The result is unknown; check the issue assignee with: kontor jira search --query {key}"
            ));
            ExitClass::Code(130)
        }
        Ok(Ok(())) => confirm_assignee(&client, &key, account_id.as_deref(), &target, false, None),
        Ok(Err(problem)) if update_answer_is_unclear(&problem) => {
            let failure = update_failure(&problem);
            confirm_assignee(
                &client,
                &key,
                account_id.as_deref(),
                &target,
                true,
                Some(&failure),
            )
        }
        Ok(Err(problem)) => {
            report_failure("assign", &update_failure(&problem));
            ExitClass::Unexpected
        }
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
        Ok(Err(problem)) => SelfOutcome::Failed(myself_failure(&problem)),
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

enum ObservedOutcome {
    Value(Option<String>),
    Interrupted,
    Failed(Failure),
}

fn read_assignee(client: &kontor_jira::JiraReadOnly, key: &str) -> ObservedOutcome {
    match run_future(run_future_interruptible(
        client.issue_fields_value(key, "assignee"),
    )) {
        Err(Interrupted) => ObservedOutcome::Interrupted,
        Ok(Err(problem)) => ObservedOutcome::Failed(lookup_failure(&problem)),
        Ok(Ok(value)) => match observed_assignee(&value) {
            Ok(observed) => ObservedOutcome::Value(observed),
            Err(problem) => ObservedOutcome::Failed(Failure::new("schema mismatch", problem)),
        },
    }
}

fn observed_assignee(value: &Value) -> Result<Option<String>, &'static str> {
    let Some(fields) = value.get("fields").and_then(Value::as_object) else {
        return Err("Jira issue payload had no fields object");
    };
    match fields.get("assignee") {
        Some(Value::Null) => Ok(None),
        Some(assignee) => {
            let account = assignee
                .as_object()
                .and_then(|object| object.get("accountId"))
                .and_then(Value::as_str)
                .filter(|account| !account.is_empty())
                .ok_or("Jira issue payload had an invalid assignee field")?;
            Ok(Some(account.to_owned()))
        }
        None => Err("Jira issue payload had an invalid assignee field"),
    }
}

fn repr(observed: Option<&str>) -> String {
    match observed {
        Some(value) => format!("'{value}'"),
        None => "None".to_owned(),
    }
}

fn confirm_assignee(
    client: &kontor_jira::JiraReadOnly,
    key: &str,
    wanted: Option<&str>,
    target: &str,
    answer_unclear: bool,
    unclear: Option<&Failure>,
) -> ExitClass {
    let observed = match read_assignee(client, key) {
        ObservedOutcome::Value(value) => value,
        ObservedOutcome::Interrupted => {
            error("Jira assign interrupted while reading back after the change was sent");
            info(&format!(
                "The result is unknown; check the issue assignee with: kontor jira search --query {key}"
            ));
            return ExitClass::Code(130);
        }
        ObservedOutcome::Failed(failure) => {
            let detail = if answer_unclear {
                format!(
                    "write answer was unclear ({}: {}); read back failed",
                    unclear
                        .map(|value| value.reason.as_str())
                        .unwrap_or("unknown"),
                    unclear
                        .map(|value| value.details.as_str())
                        .unwrap_or("unknown")
                )
            } else {
                "read back failed".to_owned()
            };
            error(&format!(
                "Jira assign failed: assignee unverified: {detail} ({}: {})",
                failure.reason, failure.details
            ));
            return ExitClass::Unexpected;
        }
    };
    if observed.as_deref() == wanted {
        success(&format!("{key} assignee set to {target}"));
        return ExitClass::Success;
    }
    if answer_unclear {
        error(&format!(
            "Jira assign failed: assignee unverified: write answer was unclear ({}: {}); Jira still reports {} after the write",
            unclear
                .map(|value| value.reason.as_str())
                .unwrap_or("unknown"),
            unclear
                .map(|value| value.details.as_str())
                .unwrap_or("unknown"),
            repr(observed.as_deref())
        ));
    } else {
        error(&format!(
            "Jira assign failed: assignee not confirmed: Jira still reports {} after the write (unverified)",
            repr(observed.as_deref())
        ));
    }
    ExitClass::Unexpected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observed_assignee_requires_an_explicit_valid_field() {
        assert_eq!(
            observed_assignee(&json!({"fields": {"assignee": null}})),
            Ok(None)
        );
        assert_eq!(
            observed_assignee(&json!({"fields": {"assignee": {"accountId": "acct-1"}}})),
            Ok(Some("acct-1".to_owned()))
        );
        for payload in [
            json!({}),
            json!({"fields": {}}),
            json!({"fields": {"assignee": {}}}),
            json!({"fields": {"assignee": {"accountId": ""}}}),
            json!({"fields": {"assignee": "acct-1"}}),
        ] {
            assert!(
                observed_assignee(&payload).is_err(),
                "{payload}: {:?}",
                observed_assignee(&payload)
            );
        }
    }
}
