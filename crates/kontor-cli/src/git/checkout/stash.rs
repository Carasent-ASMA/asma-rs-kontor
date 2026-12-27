//! Safe-carry stash identity and restore. The stash list is shared by every
//! linked worktree, so entries are found by unique message, applied by object
//! id and never popped or dropped.

use std::path::{Path, PathBuf};

use super::process::{
    cleanup_git, cleanup_read_git, display_command, error, say, unique_token, write_git,
};

const STASH_MESSAGE_PREFIX: &str = "kontor-safe-carry-checkout";

#[derive(Debug, Clone)]
pub(super) enum StashOrigin {
    Branch { name: String, commit: String },
    Commit(String),
    Unknown,
}

impl StashOrigin {
    fn capture(path: &Path, verbose: bool) -> Self {
        let branch = cleanup_read_git(
            path,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            verbose,
        );
        let branch_name = if branch.success() {
            let name = branch.stdout.trim();
            (!name.is_empty()).then(|| name.to_owned())
        } else {
            None
        };
        let commit = cleanup_read_git(path, &["rev-parse", "--verify", "HEAD"], verbose);
        let commit_oid = if commit.success() {
            let oid = commit.stdout.trim();
            (!oid.is_empty()).then(|| oid.to_owned())
        } else {
            None
        };
        match (branch_name, commit_oid) {
            (Some(name), Some(commit)) => Self::Branch { name, commit },
            (None, Some(commit)) => Self::Commit(commit),
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct SavedStash {
    pub label: String,
    pub path: PathBuf,
    pub oid: Option<String>,
    pub message: String,
    pub origin: StashOrigin,
}

fn saved_stash(
    label: &str,
    path: &Path,
    oid: Option<String>,
    message: String,
    origin: &StashOrigin,
) -> SavedStash {
    SavedStash {
        label: label.to_owned(),
        path: path.to_path_buf(),
        oid,
        message,
        origin: origin.clone(),
    }
}

pub(super) struct StashOutcome {
    pub saved: Option<SavedStash>,
    pub failure: Option<String>,
    pub code: i32,
}

pub(super) struct RestoreReport {
    pub failures: Vec<(String, i32)>,
}

pub(super) fn stash_repo(path: &Path, label: &str, verbose: bool) -> StashOutcome {
    let origin = StashOrigin::capture(path, verbose);
    let message = format!("{STASH_MESSAGE_PREFIX}-{}", unique_token());
    say(format!("{label}: safe-carry stash"));
    let result = write_git(
        path,
        &["stash", "push", "-u", "-m", message.as_str()],
        verbose,
    );
    if !result.success() {
        let detail = result.detail();
        let base = if detail.is_empty() {
            format!("{label}: failed to stash changes for safe-carry")
        } else {
            format!("{label}: failed to stash changes for safe-carry: {detail}")
        };
        return stash_failed(
            path,
            label,
            message,
            base,
            nonzero(result.code),
            verbose,
            &origin,
        );
    }
    match find_stash_oids(path, &message, verbose) {
        Ok(oids) if oids.len() == 1 => {
            let oid = oids.into_iter().next().unwrap_or_default();
            StashOutcome {
                saved: Some(saved_stash(label, path, Some(oid), message, &origin)),
                failure: None,
                code: 0,
            }
        }
        Ok(oids) => {
            let count = oids.len();
            let reason = if count == 0 {
                "git stash list showed no matching entry".to_owned()
            } else {
                format!("git stash list showed {count} matching entries")
            };
            let failure = format!(
                "{label}: safe-carry stash was created but its object id could not be determined ({reason}); look for this stash message in git stash list: {message}"
            );
            StashOutcome {
                saved: Some(saved_stash(label, path, None, message, &origin)),
                failure: Some(failure),
                code: 1,
            }
        }
        Err(reason) => {
            let failure = format!(
                "{label}: safe-carry stash was created but its object id could not be read ({reason}); look for this stash message in git stash list: {message}"
            );
            StashOutcome {
                saved: Some(saved_stash(label, path, None, message, &origin)),
                failure: Some(failure),
                code: 1,
            }
        }
    }
}

fn stash_failed(
    path: &Path,
    label: &str,
    message: String,
    base: String,
    code: i32,
    verbose: bool,
    origin: &StashOrigin,
) -> StashOutcome {
    match find_stash_oids(path, &message, verbose) {
        Ok(oids) if oids.len() == 1 => {
            let oid = oids.into_iter().next().unwrap_or_default();
            StashOutcome {
                saved: Some(saved_stash(label, path, Some(oid), message, origin)),
                failure: Some(base),
                code,
            }
        }
        Ok(oids) if oids.is_empty() => {
            let folder_state = match folder_has_local_changes(path, verbose) {
                Some(true) => "your changes are still in the folder".to_owned(),
                Some(false) => "the folder has no local changes now; another program may have stashed them, see git stash list".to_owned(),
                None => "the folder state could not be read; check git status and git stash list".to_owned(),
            };
            let failure = format!("{base}; no stash entry was created; {folder_state}");
            StashOutcome {
                saved: None,
                failure: Some(failure),
                code,
            }
        }
        Ok(oids) => {
            let reason = format!("git stash list showed {} matching entries", oids.len());
            let failure = format!(
                "{base}; safe-carry stash entry could not be identified ({reason}); look for this stash message in git stash list: {message}"
            );
            StashOutcome {
                saved: Some(saved_stash(label, path, None, message, origin)),
                failure: Some(failure),
                code,
            }
        }
        Err(reason) => {
            let failure = format!(
                "{base}; git stash list failed while checking for the entry ({reason}); look for this stash message in git stash list: {message}"
            );
            StashOutcome {
                saved: Some(saved_stash(label, path, None, message, origin)),
                failure: Some(failure),
                code,
            }
        }
    }
}

fn folder_has_local_changes(path: &Path, verbose: bool) -> Option<bool> {
    let status = cleanup_read_git(path, &["status", "--porcelain=v1"], verbose);
    status.success().then(|| !status.stdout.trim().is_empty())
}

fn find_stash_oids(path: &Path, message: &str, verbose: bool) -> Result<Vec<String>, String> {
    let result = cleanup_read_git(path, &["stash", "list", "--format=%H%x00%gs"], verbose);
    if !result.success() {
        return Err("git stash list failed".to_owned());
    }
    let suffix = format!(": {message}");
    let mut matches = Vec::new();
    for line in result.stdout.split('\n') {
        let line = line.trim_end_matches('\r');
        let Some((oid, subject)) = line.split_once('\0') else {
            continue;
        };
        if subject.ends_with(&suffix) && !oid.trim().is_empty() {
            matches.push(oid.trim().to_owned());
        }
    }
    Ok(matches)
}

/// Restore every saved stash, continuing past a failure so no repository is
/// left without either its changes or its recovery command.
pub(super) fn restore_stashes(stashes: &[SavedStash], verbose: bool) -> RestoreReport {
    let mut order: Vec<usize> = (0..stashes.len()).collect();
    order.sort_by(|left, right| {
        let left_parts = stashes[*left].path.components().count();
        let right_parts = stashes[*right].path.components().count();
        left_parts
            .cmp(&right_parts)
            .then_with(|| stashes[*left].path.cmp(&stashes[*right].path))
    });
    let mut restored = 0usize;
    let mut failures = Vec::new();
    for index in order {
        let item = &stashes[index];
        say(format!("{}: safe-carry restore", item.label));
        let oid = match item.oid.clone() {
            Some(oid) => Some(oid),
            None => find_stash_oids(&item.path, &item.message, verbose)
                .ok()
                .and_then(|mut matches| (matches.len() == 1).then(|| matches.pop()).flatten()),
        };
        let Some(oid) = oid else {
            error(format!(
                "{}: safe-carry stash could not be identified",
                item.label
            ));
            say(format!(
                "Look for this safe-carry stash message in git stash list: {}",
                item.message
            ));
            say(display_command(&item.path, &["stash", "list"]));
            failures.push((item.label.clone(), 1));
            continue;
        };
        let args = ["stash", "apply", "--index", oid.as_str()];
        let result = cleanup_git(&item.path, &args, verbose);
        if result.success() {
            restored += 1;
            say(format!(
                "{}: restored; recovery copy retained: {oid}",
                item.label
            ));
        } else {
            let detail = result.detail();
            if detail.is_empty() {
                error(format!(
                    "{}: failed to restore safe-carry stash {oid}",
                    item.label
                ));
            } else {
                error(format!(
                    "{}: failed to restore safe-carry stash {oid}: {detail}",
                    item.label
                ));
            }
            say(format!("Recovery copy retained: {oid}"));
            let conflicts = cleanup_read_git(
                &item.path,
                &["diff", "--name-only", "--diff-filter=U"],
                verbose,
            );
            let has_conflicts = conflicts.success() && !conflicts.stdout.trim().is_empty();
            if has_conflicts {
                say(format!(
                    "{}: conflicts are marked in the files and must be resolved there",
                    item.label
                ));
                say(format!("The complete copy is stash {oid}"));
            } else {
                match &item.origin {
                    StashOrigin::Branch { name, commit } => {
                        let branch_ref = format!("refs/heads/{name}");
                        let current = cleanup_read_git(
                            &item.path,
                            &["rev-parse", "--verify", branch_ref.as_str()],
                            verbose,
                        );
                        let unchanged =
                            current.success() && current.stdout.trim() == commit.as_str();
                        if unchanged {
                            let switch = [
                                "switch",
                                "--no-recurse-submodules",
                                "--no-overwrite-ignore",
                                "--",
                                name.as_str(),
                            ];
                            say(format!(
                                "Switch back with: {}",
                                display_command(&item.path, &switch)
                            ));
                        } else {
                            let switch = [
                                "switch",
                                "--no-overwrite-ignore",
                                "--detach",
                                commit.as_str(),
                            ];
                            say(format!(
                                "Switch back with: {}",
                                display_command(&item.path, &switch)
                            ));
                        }
                    }
                    StashOrigin::Commit(commit) => {
                        let switch = [
                            "switch",
                            "--no-overwrite-ignore",
                            "--detach",
                            commit.as_str(),
                        ];
                        say(format!(
                            "Switch back with: {}",
                            display_command(&item.path, &switch)
                        ));
                    }
                    StashOrigin::Unknown => {
                        say(
                            "Switch back to the branch or commit where the stash was made, then restore",
                        );
                    }
                }
                say(format!(
                    "Restore with: {}",
                    display_command(&item.path, &args)
                ));
            }
            failures.push((item.label.clone(), nonzero(result.code)));
        }
    }
    if failures.is_empty() {
        say(format!("Safe-carry: restored {restored} repo(s)"));
    } else {
        say(format!(
            "Safe-carry: restored {restored} of {} repo(s)",
            stashes.len()
        ));
    }
    RestoreReport { failures }
}

fn nonzero(code: i32) -> i32 {
    if code <= 0 || code > 255 { 1 } else { code }
}
