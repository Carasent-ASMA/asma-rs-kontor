//! Tab completion for `kontor jira`: issues for the transition key and live
//! transition targets for `--to`. Missing inputs, login or network stay silent.

use std::ffi::OsStr;
use std::process::Command;
use std::sync::OnceLock;

use clap_complete::engine::CompletionCandidate;

use crate::async_run::run_future;
use crate::screen::SecretSet;

use super::client::{
    ClientSettings, build_client, completion_issues, normalize_issue_key, safe_text,
};
use super::config::{read_project, tracker_settings};
use super::transition_select::{completion_candidates, parse_transitions};

#[derive(Default, Clone)]
struct Context {
    config_dir: Option<String>,
    project_root: Option<String>,
    args: Vec<String>,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

pub(crate) fn capture_completion_context() {
    let mut context = Context::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            continue;
        };
        context.args.push(text.to_owned());
        if let Some(value) = text.strip_prefix("--config-dir=") {
            context.config_dir = Some(value.to_owned());
            continue;
        }
        if text == "--config-dir" {
            if let Some(value) = args.next().and_then(|value| value.into_string().ok()) {
                context.args.push(value.clone());
                context.config_dir = Some(value);
            }
            continue;
        }
        if let Some(value) = text.strip_prefix("--project-root=") {
            context.project_root = Some(value.to_owned());
            continue;
        }
        if text == "--project-root"
            && let Some(value) = args.next().and_then(|value| value.into_string().ok())
        {
            context.args.push(value.clone());
            context.project_root = Some(value);
        }
    }
    let _ = CONTEXT.set(context);
}

pub(crate) fn captured_config_dir() -> Option<String> {
    CONTEXT.get().and_then(|context| context.config_dir.clone())
}

pub(crate) fn captured_project_root() -> Option<String> {
    CONTEXT
        .get()
        .and_then(|context| context.project_root.clone())
}

pub(crate) fn issue_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let context = CONTEXT.get().cloned().unwrap_or_default();
    let Ok(project) = read_project(context.config_dir.as_deref()) else {
        return Vec::new();
    };
    let Ok(tracker) = tracker_settings(&project) else {
        return Vec::new();
    };
    let secrets = SecretSet::for_project(&project);
    let Some(issues) = completion_issues(&tracker, current) else {
        return Vec::new();
    };
    issues
        .into_iter()
        .map(|issue| {
            let summary = secrets.line(&safe_text(&issue.summary));
            let summary: String = summary.chars().take(80).collect();
            let help = format!(
                "{}: {}",
                secrets.line(&safe_text(&issue.issue_type)),
                summary
            );
            CompletionCandidate::new(issue.key).help(Some(safe_text(&secrets.line(&help)).into()))
        })
        .collect()
}

pub(crate) fn transition_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let context = CONTEXT.get().cloned().unwrap_or_default();
    let Ok(project) = read_project(context.config_dir.as_deref()) else {
        return Vec::new();
    };
    let Ok(tracker) = tracker_settings(&project) else {
        return Vec::new();
    };
    let secrets = SecretSet::for_project(&project);
    let Ok(client) = build_client(&tracker, ClientSettings::completion()) else {
        return Vec::new();
    };
    let project_key = client.project_key().to_owned();
    let Some(key) = resolve_issue_key(&context, &project_key) else {
        return Vec::new();
    };
    let Ok(value) = run_future(client.issue_transitions_value(&key)) else {
        return Vec::new();
    };
    let transitions = parse_transitions(&value);
    completion_candidates(&transitions, current)
        .into_iter()
        .map(|(value, help)| {
            CompletionCandidate::new(value).help(Some(secrets.line(&safe_text(&help)).into()))
        })
        .collect()
}

pub(crate) fn transition_candidates_for(
    config_dir: Option<&str>,
    key: &str,
    current: &OsStr,
) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return Vec::new();
    };
    let Ok(project) = read_project(config_dir) else {
        return Vec::new();
    };
    let Ok(tracker) = tracker_settings(&project) else {
        return Vec::new();
    };
    let secrets = SecretSet::for_project(&project);
    let Ok(client) = build_client(&tracker, ClientSettings::completion()) else {
        return Vec::new();
    };
    let key = normalize_issue_key(key);
    let Ok(value) = run_future(client.issue_transitions_value(&key)) else {
        return Vec::new();
    };
    let transitions = parse_transitions(&value);
    completion_candidates(&transitions, current)
        .into_iter()
        .map(|(value, help)| {
            CompletionCandidate::new(value).help(Some(secrets.line(&safe_text(&help)).into()))
        })
        .collect()
}

fn resolve_issue_key(context: &Context, project_key: &str) -> Option<String> {
    for arg in &context.args {
        let normalized = normalize_issue_key(arg);
        if let Some(rest) = normalized.strip_prefix(&format!("{project_key}-"))
            && !rest.is_empty()
            && rest.as_bytes()[0] != b'0'
            && rest.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Some(normalized);
        }
    }
    let branch = branch_name(context)?;
    issue_key_from_branch_name(&branch, project_key)
}

fn branch_name(context: &Context) -> Option<String> {
    let mut command = Command::new("git");
    if let Some(root) = context
        .project_root
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        command.arg("-C").arg(root);
    }
    command.args(["rev-parse", "--abbrev-ref", "HEAD"]);
    let secrets = read_project(context.config_dir.as_deref())
        .map(|project| SecretSet::for_project(&project))
        .unwrap_or_default();
    secrets.scrub_command(&mut command);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8(output.stdout).ok()?;
    Some(branch.trim().to_owned())
}

pub(crate) fn issue_key_from_branch_name(branch: &str, project_key: &str) -> Option<String> {
    let prefix = format!("{project_key}-");
    let bytes = branch.as_bytes();
    let mut start = 0;
    while let Some(offset) = branch[start..].find(&prefix) {
        let index = start + offset;
        let after = index + prefix.len();
        let before_ok = index == 0
            || !(bytes[index - 1].is_ascii_uppercase() || bytes[index - 1].is_ascii_digit());
        let digits = branch[after..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if before_ok && digits > 0 {
            let end = after + digits;
            let after_ok = end == bytes.len()
                || !(bytes[end].is_ascii_uppercase() || bytes[end].is_ascii_digit());
            if after_ok {
                return Some(branch[index..end].to_owned());
            }
        }
        start = index + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_issue_key_matches_the_selected_project_only() {
        assert_eq!(
            issue_key_from_branch_name("chore/EXM-9788-demo-branch", "EXM").as_deref(),
            Some("EXM-9788")
        );
        assert_eq!(issue_key_from_branch_name("feat/OTHER-12-x", "EXM"), None);
        assert_eq!(issue_key_from_branch_name("feat/XEXM-12-x", "EXM"), None);
        assert_eq!(
            issue_key_from_branch_name("feat/EXM-12x-y", "EXM").as_deref(),
            Some("EXM-12")
        );
        assert_eq!(issue_key_from_branch_name("feat/EXM-12X-y", "EXM"), None);
    }
}
