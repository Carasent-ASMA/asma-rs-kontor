//! Safe-carry stash identity and restore. The stash list is shared by every
//! linked worktree, so entries are found by unique message, applied by object
//! id and never popped or dropped.

use std::path::{Path, PathBuf};

use super::process::{
    cleanup_git, cleanup_read_git, display_command, error, say, unique_token, write_git,
};

const STASH_MESSAGE_PREFIX: &str = "kontor-safe-carry-checkout";

#[derive(Debug, Clone)]
pub(super) struct SavedStash {
    pub label: String,
    pub path: PathBuf,
    pub oid: Option<String>,
    pub message: String,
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
    let message = format!("{STASH_MESSAGE_PREFIX}-{}", unique_token());
    say(format!("{label}: safe-carry stash"));
    let result = write_git(
        path,
        &["stash", "push", "-u", "-m", message.as_str()],
        verbose,
    );
    if !result.success() {
        let detail = result.detail();
        let message_detail = if detail.is_empty() {
            format!("{label}: failed to stash changes for safe-carry")
        } else {
            format!("{label}: failed to stash changes for safe-carry: {detail}")
        };
        // A failed push can still have created the entry; keep it visible.
        let saved = find_stash_oids(path, &message, verbose)
            .ok()
            .and_then(|mut matches| (matches.len() == 1).then(|| matches.pop()).flatten())
            .map(|oid| SavedStash {
                label: label.to_owned(),
                path: path.to_path_buf(),
                oid: Some(oid),
                message: message.clone(),
            });
        return StashOutcome {
            saved,
            failure: Some(message_detail),
            code: nonzero(result.code),
        };
    }
    match find_stash_oids(path, &message, verbose) {
        Ok(oids) if oids.len() == 1 => {
            let oid = oids.into_iter().next().unwrap_or_default();
            StashOutcome {
                saved: Some(SavedStash {
                    label: label.to_owned(),
                    path: path.to_path_buf(),
                    oid: Some(oid),
                    message,
                }),
                failure: None,
                code: 0,
            }
        }
        Ok(_) | Err(_) => StashOutcome {
            saved: None,
            failure: Some(format!(
                "Cannot identify safe-carry stash for {}; no stash entry was created for message: {message}",
                path.display()
            )),
            code: 1,
        },
    }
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
                "{}: safe-carry stash identity is missing",
                item.label
            ));
            say(format!(
                "Recovery message retained in the stash list: {}",
                item.message
            ));
            failures.push((item.label.clone(), 1));
            continue;
        };
        let args = ["stash", "apply", "--index", oid.as_str()];
        say(display_command(&item.path, &args));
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
            say(format!(
                "Restore with: {}",
                display_command(&item.path, &args)
            ));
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
