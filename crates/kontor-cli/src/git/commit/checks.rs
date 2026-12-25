//! Read-only preflight checks, NUL-safe status parsing and index backup for
//! `kontor git commit`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::super::checkout::process::{self, display_command, say};
use super::super::gitcmd;
use super::process as git_process;

pub(super) fn display_path(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut display = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            display.extend(character.escape_default());
        } else {
            display.push(character);
        }
    }
    display
}

fn raw_capture(repo: &Path, args: &[&str], verbose: bool) -> Result<Vec<u8>, String> {
    if verbose {
        say(display_command(repo, args));
    }
    let output = gitcmd::read_only(repo)
        .args(args)
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !output.status.success() {
        let detail =
            git_process::redact_url_credentials(String::from_utf8_lossy(&output.stderr).trim());
        return Err(if detail.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            detail
        });
    }
    Ok(output.stdout)
}

fn git_path(repo: &Path, name: &str, verbose: bool) -> Result<PathBuf, String> {
    let result = process::read_git(repo, &["rev-parse", "--git-path", name], verbose);
    if !result.success() {
        let detail = result.detail();
        return Err(if detail.is_empty() {
            format!("cannot locate Git path {name}")
        } else {
            detail
        });
    }
    let value = result.stdout.trim();
    if value.is_empty() {
        return Err(format!("cannot locate Git path {name}"));
    }
    Ok(gitcmd::resolve_git_path(repo, value))
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn unmerged_paths(repo: &Path, verbose: bool) -> Result<Vec<Vec<u8>>, String> {
    let raw = raw_capture(repo, &["ls-files", "--unmerged", "-z"], verbose)?;
    let mut seen = BTreeSet::new();
    let mut paths = Vec::new();
    for field in raw
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
    {
        let Some(tab) = field.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let path = field[tab + 1..].to_vec();
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    Ok(paths)
}

fn describe_paths(paths: &[Vec<u8>], limit: usize) -> String {
    let mut names: Vec<String> = paths
        .iter()
        .take(limit)
        .map(|path| display_path(path))
        .collect();
    if paths.len() > limit {
        names.push(format!("and {} more", paths.len() - limit));
    }
    names.join(", ")
}

/// Check repository state before the first change. A merge whose conflicts
/// were all resolved is allowed so Git can finish the merge commit as usual.
pub(super) fn preflight_repository(
    repo_path: &Path,
    label: &str,
    verbose: bool,
) -> Result<(), String> {
    if !repo_path.is_dir() {
        return Err(format!(
            "{label}: repository path is missing: {}",
            repo_path.display()
        ));
    }
    let top = process::read_git(repo_path, &["rev-parse", "--show-toplevel"], verbose);
    if !top.success() {
        let detail = top.detail();
        return Err(if detail.is_empty() {
            format!("{label}: not a Git repository")
        } else {
            format!("{label}: not a Git repository ({detail})")
        });
    }
    let actual = Path::new(top.stdout.trim())
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(top.stdout.trim()));
    let expected = repo_path
        .canonicalize()
        .unwrap_or_else(|_| repo_path.to_path_buf());
    if actual != expected {
        return Err(format!("{label}: path is not a Git checkout root"));
    }

    let conflicts = unmerged_paths(repo_path, verbose)?;
    let mut operations = Vec::new();
    let merge_head = git_path(repo_path, "MERGE_HEAD", verbose)?;
    let cherry_head = git_path(repo_path, "CHERRY_PICK_HEAD", verbose)?;
    let revert_head = git_path(repo_path, "REVERT_HEAD", verbose)?;
    let rebase_merge = git_path(repo_path, "rebase-merge", verbose)?;
    let rebase_apply = git_path(repo_path, "rebase-apply", verbose)?;
    let sequencer = git_path(repo_path, "sequencer", verbose)?;
    let merge_in_progress = exists(&merge_head);
    if exists(&rebase_merge) || exists(&rebase_apply) {
        operations.push("rebase");
    }
    if exists(&cherry_head) || exists(&sequencer) {
        operations.push("cherry-pick or revert sequence");
    }
    if exists(&revert_head) {
        operations.push("revert");
    }
    if !conflicts.is_empty() {
        let mut message = format!(
            "{label}: conflicted files: {}",
            describe_paths(&conflicts, 20)
        );
        if !operations.is_empty() {
            message.push_str(&format!(
                "\n{label}: unfinished {} in progress",
                operations.join(", ")
            ));
        } else if merge_in_progress {
            message.push_str(&format!("\n{label}: unresolved merge in progress"));
        }
        return Err(message);
    }
    if !operations.is_empty() {
        return Err(format!(
            "{label}: unfinished {} in progress; finish or abort it before committing",
            operations.join(", ")
        ));
    }

    let branch = process::read_git(repo_path, &["symbolic-ref", "--quiet", "HEAD"], verbose);
    if !branch.success() || branch.stdout.trim().is_empty() {
        return Err(format!(
            "{label}: detached HEAD; check out a branch before committing"
        ));
    }

    let lock = git_path(repo_path, "index.lock", verbose)?;
    if exists(&lock) {
        return Err(format!("{label}: index.lock exists: {}", lock.display()));
    }
    Ok(())
}

#[derive(Debug)]
struct StatusEntry {
    x: u8,
    y: u8,
    path: Vec<u8>,
}

fn status_entries(repo_path: &Path, verbose: bool) -> Result<Vec<StatusEntry>, String> {
    let raw = raw_capture(
        repo_path,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
        verbose,
    )?;
    let mut fields = raw.split(|byte| *byte == 0);
    let mut entries = Vec::new();
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        if field.len() < 4 || field[2] != b' ' {
            return Err("unexpected git status output".to_owned());
        }
        let x = field[0];
        let y = field[1];
        let path = field[3..].to_vec();
        // --no-renames makes this unreachable, but consume the second path if
        // a configured status format ever supplies one.
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            let _ = fields.next();
        }
        entries.push(StatusEntry { x, y, path });
    }
    Ok(entries)
}

#[derive(Debug)]
pub(super) struct Selection {
    pub chosen: Vec<Vec<u8>>,
    pub tracked_to_stage: Vec<Vec<u8>>,
    pub untracked_to_stage: Vec<Vec<u8>>,
    pub any_status: bool,
}

pub(super) fn selected_changes(
    repo_path: &Path,
    include_unstaged: bool,
    include_untracked: bool,
    verbose: bool,
) -> Result<Selection, String> {
    let entries = status_entries(repo_path, verbose)?;
    let mut chosen = Vec::new();
    let mut chosen_seen = BTreeSet::new();
    let mut tracked = Vec::new();
    let mut tracked_seen = BTreeSet::new();
    let mut untracked = Vec::new();
    let mut untracked_seen = BTreeSet::new();
    let mut any_status = false;
    for entry in entries {
        if entry.x == b'!' && entry.y == b'!' {
            continue;
        }
        any_status = true;
        if entry.x == b'?' && entry.y == b'?' {
            if include_untracked {
                if chosen_seen.insert(entry.path.clone()) {
                    chosen.push(entry.path.clone());
                }
                if untracked_seen.insert(entry.path.clone()) {
                    untracked.push(entry.path);
                }
            }
            continue;
        }
        if entry.x == b'?' || entry.y == b'?' {
            continue;
        }
        let index_changed = entry.x != b' ';
        let worktree_changed = entry.y != b' ';
        if index_changed && chosen_seen.insert(entry.path.clone()) {
            chosen.push(entry.path.clone());
        }
        if include_unstaged && worktree_changed {
            if tracked_seen.insert(entry.path.clone()) {
                tracked.push(entry.path.clone());
            }
            if chosen_seen.insert(entry.path.clone()) {
                chosen.push(entry.path);
            }
        }
    }
    Ok(Selection {
        chosen,
        tracked_to_stage: tracked,
        untracked_to_stage: untracked,
        any_status,
    })
}

pub(super) fn head_oid(repo_path: &Path, verbose: bool) -> Result<Option<String>, String> {
    let result = process::read_git(
        repo_path,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        verbose,
    );
    if result.success() {
        let value = result.stdout.trim();
        if value.is_empty() {
            Ok(None)
        } else {
            Ok(Some(value.to_owned()))
        }
    } else if result.code == 1 {
        Ok(None)
    } else {
        let detail = result.detail();
        Err(if detail.is_empty() {
            "cannot read HEAD".to_owned()
        } else {
            detail
        })
    }
}

pub(super) fn commit_subject(repo_path: &Path, verbose: bool) -> Option<String> {
    let result = process::read_git(repo_path, &["log", "-1", "--format=%s", "HEAD"], verbose);
    if !result.success() {
        return None;
    }
    let value = result.stdout.trim_end_matches(['\r', '\n']);
    (!value.is_empty()).then(|| value.to_owned())
}

/// Remaining working tree changes as Git leaves them, for reporting after
/// hooks run.
pub(super) fn remaining_status(repo_path: &Path, verbose: bool) -> Result<Vec<String>, String> {
    let entries = status_entries(repo_path, verbose)?;
    Ok(entries
        .into_iter()
        .filter(|entry| !(entry.x == b'!' && entry.y == b'!'))
        .map(|entry| {
            format!(
                "{}{} {}",
                char::from(entry.x),
                char::from(entry.y),
                display_path(&entry.path)
            )
        })
        .collect())
}

pub(super) struct IndexBackup {
    path: PathBuf,
    original: Option<Vec<u8>>,
}

impl IndexBackup {
    pub(super) fn capture(repo_path: &Path, verbose: bool) -> Result<Self, String> {
        let path = git_path(repo_path, "index", verbose)?;
        let original = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(format!(
                    "cannot back up the Git index {}: {error}",
                    path.display()
                ));
            }
        };
        Ok(Self { path, original })
    }

    pub(super) fn restore(&self) -> Result<(), String> {
        match &self.original {
            Some(bytes) => std::fs::write(&self.path, bytes).map_err(|error| {
                format!(
                    "could not restore the Git index {}: {error}",
                    self.path.display()
                )
            }),
            None => match std::fs::remove_file(&self.path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(format!(
                    "could not restore the Git index {}: {error}",
                    self.path.display()
                )),
            },
        }
    }
}
