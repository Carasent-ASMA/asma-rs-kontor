//! User-facing report lines and failure handling for `kontor git commit`.

use std::collections::BTreeSet;
use std::path::Path;

use crate::output::ExitClass;

use super::super::checkout;
use super::super::checkout::process::{
    display_command, error as checkout_error, say as checkout_say,
};
use super::checks;
use super::process;
use super::target::{Options, Target};

const MAX_SHOWN_FILES: usize = 20;

pub(crate) fn say(text: impl std::fmt::Display) {
    checkout_say(text);
}

pub(crate) fn error(text: impl std::fmt::Display) {
    checkout_error(text);
}

pub(crate) fn warn(text: impl std::fmt::Display) {
    say(format!("Warning: {text}"));
}

pub(super) fn clamp_code(code: i32) -> u8 {
    if code <= 0 {
        1
    } else {
        u8::try_from(code).unwrap_or(1)
    }
}

pub(super) fn commit_args(message: &str, include_unstaged: bool) -> Vec<String> {
    let mut args = vec!["commit".to_owned()];
    if include_unstaged {
        args.push("-a".to_owned());
    }
    args.push("-m".to_owned());
    args.push(message.to_owned());
    args
}

fn preview_args(repo: &Path, args: &[String]) -> String {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    display_command(repo, &refs)
}

pub(super) fn commit_preview(repo: &Path, message: &str, include_unstaged: bool) -> String {
    let preview_message = if message.contains('\n') {
        format!("{} [body omitted]", super::message::first_line(message))
    } else {
        message.to_owned()
    };
    preview_args(repo, &commit_args(&preview_message, include_unstaged))
}

pub(super) fn print_selected_files(selected: &[Vec<u8>]) {
    say(format!("Selected files ({}):", selected.len()));
    for path in selected.iter().take(MAX_SHOWN_FILES) {
        say(format!("  {}", checks::display_path(path)));
    }
    if selected.len() > MAX_SHOWN_FILES {
        say(format!(
            "  ... and {} more",
            selected.len() - MAX_SHOWN_FILES
        ));
    }
}

pub(super) fn print_commit_message(message: &str) {
    say("Commit message:");
    for line in message.lines() {
        say(format!("  {line}"));
    }
}

fn print_output(outcome: &process::Outcome) {
    for line in outcome.output.lines() {
        if !line.trim().is_empty() {
            say(format!("  {}", line.trim_end()));
        }
    }
}

fn print_remaining(repo: &Path, label: &str, verbose: bool) {
    if let Ok(count) = checks::remaining_count(repo, verbose) {
        say(format!("Uncommitted files remaining in {label}: {count}"));
    }
}

pub(super) fn report_problem(problem: &str) {
    for line in problem.lines() {
        error(line);
    }
}

pub(super) fn interrupted_before_change() -> ExitClass {
    error("Commit interrupted before any change");
    ExitClass::Code(130)
}

fn rollback_untracked(target: &Target, untracked: &[Vec<u8>]) {
    if untracked.is_empty() {
        return;
    }
    let result = process::run_input(
        &target.path,
        &[
            "--literal-pathspecs",
            "reset",
            "-q",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        &checks::nul_paths(untracked),
    );
    if result.success() {
        say(format!(
            "Un-added {} file(s) staged by this command",
            untracked.len()
        ));
    } else {
        error(format!("Could not un-add staged files in {}", target.label));
        print_output(&result);
    }
}

pub(super) fn failed_commit(
    target: &Target,
    options: &Options,
    outcome: process::Outcome,
    interrupted: bool,
    untracked: &[Vec<u8>],
) -> ExitClass {
    rollback_untracked(target, untracked);
    if interrupted || outcome.interrupted || checkout::process::interrupted() {
        error(format!(
            "Commit interrupted in {}; no commit was created",
            target.label
        ));
        print_output(&outcome);
        print_remaining(&target.path, &target.label, options.verbose);
        return ExitClass::Code(130);
    }
    let code = if outcome.code == 0 {
        1
    } else {
        clamp_code(outcome.code)
    };
    error(format!("Commit failed in {}", target.label));
    print_output(&outcome);
    if outcome.timed_out {
        say("Reason: the Git command timed out");
    }
    print_remaining(&target.path, &target.label, options.verbose);
    ExitClass::Code(code)
}

pub(super) fn report_extras(
    repo: &Path,
    old_head: Option<&str>,
    new_head: &str,
    selected: &[Vec<u8>],
) {
    let Ok(committed) = checks::committed_paths(repo, old_head, new_head, false) else {
        return;
    };
    fn normalized(path: &[u8]) -> &[u8] {
        path.strip_suffix(b"/").unwrap_or(path)
    }
    let shown: BTreeSet<&[u8]> = selected
        .iter()
        .map(|path| normalized(path.as_slice()))
        .collect();
    let extra: BTreeSet<&[u8]> = committed
        .iter()
        .map(|path| normalized(path.as_slice()))
        .filter(|path| !shown.contains(path))
        .collect();
    if !extra.is_empty() {
        let names: Vec<String> = extra
            .iter()
            .map(|path| checks::display_path(path))
            .collect();
        say(format!(
            "Also committed (not selected): {}",
            names.join(", ")
        ));
    }
}
