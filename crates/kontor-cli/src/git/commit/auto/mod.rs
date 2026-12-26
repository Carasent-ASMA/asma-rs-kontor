//! Automatic commit-message generation with a simple heuristic fallback.

mod answer;
mod diff;
mod heuristic;
pub(crate) mod prompt;
pub(crate) mod service;
mod ticket;

use std::path::Path;

use crate::git::checkout::process::interrupted;
use crate::git::config::CommitMessageSettings as Settings;
use crate::jira::config::TrackerSettings;

use super::checks;
use super::message::{self, Rules};
use super::report;

pub(super) const FILES_CHANGED: &str = "The files changed while the message was written; nothing was committed. Run the same command again.";

pub(super) struct GeneratedMessage {
    pub message: String,
    pub tree: String,
}

pub(super) enum Generated {
    Message(GeneratedMessage),
    Interrupted,
    Refused(String),
}

pub(super) struct Input<'a> {
    pub repo: &'a Path,
    pub repo_name: &'a str,
    pub root_alias: &'a str,
    pub rules: &'a Rules,
    pub selection: &'a checks::Selection,
    pub include_unstaged: bool,
    pub old_head: Option<&'a str>,
    pub settings: &'a Settings,
    pub config_root: &'a Path,
    pub provider: &'a str,
    pub print_prompt: bool,
    pub label: &'a str,
    pub branch: &'a str,
    pub project_key: Option<&'a str>,
    pub tracker: &'a TrackerSettings,
}

fn print_prompt(prompt: &str) {
    report::say("AI prompt preview:");
    for line in prompt.lines() {
        report::say(line);
    }
}

fn fallback_warning(label: &str, reason: &str) {
    report::warn(format!(
        "AI commit message generation failed for {label}; falling back to heuristic message"
    ));
    report::say(format!("Reason: {}", service::reason_line(reason)));
}

fn heuristic(input: &Input<'_>) -> Generated {
    if interrupted() {
        return Generated::Interrupted;
    }
    let generated = match heuristic::generate(
        input.repo,
        input.repo_name,
        input.root_alias,
        input.rules,
        input.selection,
        input.include_unstaged,
        input.old_head,
    ) {
        Ok((message, tree)) => Generated::Message(GeneratedMessage { message, tree }),
        Err(reason) => Generated::Refused(reason),
    };
    if interrupted() {
        return Generated::Interrupted;
    }
    generated
}

fn fallback(input: &Input<'_>, reason: &str) -> Generated {
    if interrupted() {
        return Generated::Interrupted;
    }
    if reason == FILES_CHANGED {
        return Generated::Refused(reason.to_owned());
    }
    let generated = heuristic(input);
    if matches!(&generated, Generated::Refused(problem) if problem == FILES_CHANGED) {
        return generated;
    }
    fallback_warning(input.label, reason);
    generated
}

pub(super) fn generate(input: &Input<'_>) -> Generated {
    match generate_message(input) {
        Generated::Message(generated) => ticket::apply(
            generated.message,
            generated.tree,
            input.branch,
            input.rules,
            input.project_key,
            input.tracker,
        ),
        other => other,
    }
}

pub(super) fn verify_snapshot(
    repo: &Path,
    selection: &checks::Selection,
    include_unstaged: bool,
    old_head: Option<&str>,
    old_branch: &str,
    expected_tree: &str,
) -> Result<bool, String> {
    let current_head = checks::head_oid(repo, false)?;
    if current_head.as_deref() != old_head {
        return Ok(false);
    }
    if checks::branch_ref(repo, false)?.as_deref() != Some(old_branch) {
        return Ok(false);
    }
    let current_tree = diff::snapshot_tree(repo, selection, include_unstaged, old_head)?;
    Ok(current_tree == expected_tree)
}

fn generate_message(input: &Input<'_>) -> Generated {
    if input.provider == "heuristic" {
        return heuristic(input);
    }
    let prompt = match prompt::build_prompt(
        input.repo,
        input.repo_name,
        input.rules,
        input.selection,
        input.include_unstaged,
        input.old_head,
        input.settings,
        input.config_root,
    ) {
        Ok(prompt) => prompt,
        Err(reason) => return fallback(input, &reason),
    };
    if interrupted() {
        return Generated::Interrupted;
    }
    if input.print_prompt {
        print_prompt(&prompt.text);
        if interrupted() {
            return Generated::Interrupted;
        }
    }
    let outcome = service::generate(input.settings, &prompt.text);
    if interrupted() {
        return Generated::Interrupted;
    }
    match outcome {
        service::Outcome::Interrupted => Generated::Interrupted,
        service::Outcome::Failed(reason) => fallback(input, &reason),
        service::Outcome::Answer(content) => {
            let Some(message) =
                answer::extract_commit_message(&content, input.rules, input.project_key)
            else {
                return fallback(
                    input,
                    "commit message service answer contained no valid commit subject",
                );
            };
            if let Err(problem) =
                message::validate_subject(&message, input.rules, input.project_key)
            {
                return fallback(
                    input,
                    &format!("commit message service answer failed the subject rules: {problem}"),
                );
            }
            Generated::Message(GeneratedMessage {
                message,
                tree: prompt.tree,
            })
        }
    }
}
