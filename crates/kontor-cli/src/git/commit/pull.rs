//! `--pull` and `kontor acp --pull`: pull the target branch before anything
//! else. Conflicts stop the whole flow; a branch without upstream tracking is
//! skipped with a warning; a dry run only previews the command.

use crate::output::ExitClass;

use super::super::checkout::process::{self, display_command};
use super::checks;
use super::process as git_process;
use super::report::{self, clamp_code, error, say, warn};
use super::target::{Options, Target};

fn missing_tracking_info(output: &str) -> bool {
    let lowered = output.trim().to_lowercase();
    if lowered.is_empty() {
        return false;
    }
    lowered.contains("there is no tracking information for the current branch")
        || lowered.contains("no upstream configured for branch")
        || lowered.contains("has no upstream branch")
}

fn failure_lines(output: &str) -> Vec<String> {
    let lines: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let named = lines
        .iter()
        .find(|line| line.contains("refs/heads/"))
        .cloned();
    let reason = lines
        .iter()
        .find(|line| {
            let lowered = line.to_lowercase();
            lowered.contains("no such ref was fetched")
                || lowered.contains("couldn't find remote ref")
        })
        .cloned();
    let selected: Vec<String> = [named, reason].into_iter().flatten().collect();
    if selected.is_empty() {
        lines.into_iter().take(1).collect()
    } else {
        selected
    }
}

fn print_conflicts(conflicts: &[Vec<u8>]) {
    for path in conflicts.iter().take(8) {
        say(format!("  Conflict: {}", checks::display_path(path)));
    }
}

pub(super) fn run(target: &Target, options: &Options) -> Option<ExitClass> {
    let conflicts = match checks::unmerged_paths(&target.path, options.verbose) {
        Ok(conflicts) => conflicts,
        Err(problem) => {
            error(format!(
                "Cannot inspect {} before pull: {problem}",
                target.label
            ));
            return Some(ExitClass::Unexpected);
        }
    };
    if !conflicts.is_empty() {
        error(format!(
            "Cannot pull for {}: repository already has merge conflicts",
            target.label
        ));
        print_conflicts(&conflicts);
        say("Fix conflicts first, then retry with --pull");
        return Some(ExitClass::Unexpected);
    }

    say(display_command(&target.path, &["pull"]));
    if options.dry_run {
        return None;
    }
    if process::interrupted() {
        return Some(report::interrupted_before_change());
    }
    let outcome = git_process::run(&target.path, &["pull"], &[], true);
    if outcome.success() {
        say(format!("Pulled: {}", target.label));
        return None;
    }
    if outcome.interrupted || process::interrupted() {
        return Some(report::interrupted_before_change());
    }
    let conflicts = checks::unmerged_paths(&target.path, options.verbose).unwrap_or_default();
    if !conflicts.is_empty() {
        error(format!("{}: merge conflicts", target.label));
        print_conflicts(&conflicts);
        say("Fix conflicts first, commit or stash as needed, then retry");
        return Some(ExitClass::Unexpected);
    }
    if missing_tracking_info(&outcome.output) {
        warn(format!(
            "{}: skipping pull (current branch has no upstream tracking)",
            target.label
        ));
        if let Some(line) = failure_lines(&outcome.output).first() {
            say(format!("  {line}"));
        }
        return None;
    }
    error(format!("{}: pull failed", target.label));
    for line in failure_lines(&outcome.output) {
        say(format!("  {line}"));
    }
    Some(ExitClass::Code(clamp_code(outcome.code)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_upstream_messages_are_recognized() {
        assert!(missing_tracking_info(
            "There is no tracking information for the current branch."
        ));
        assert!(missing_tracking_info(
            "fatal: The current branch feat/x has no upstream branch."
        ));
        assert!(missing_tracking_info(
            "fatal: no upstream configured for branch 'x'"
        ));
        assert!(!missing_tracking_info("fatal: not a git repository"));
    }

    #[test]
    fn failure_lines_keep_named_ref_and_reason() {
        let output = "fatal: couldn't find remote ref refs/heads/x\nno such ref was fetched";
        let lines = failure_lines(output);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("refs/heads/x"));
    }
}
