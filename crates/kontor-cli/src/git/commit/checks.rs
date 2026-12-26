//! Read-only preflight checks and NUL-safe status parsing for `kontor git
//! commit`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::super::checkout::process::{self, display_command, say};
use super::super::gitcmd;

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

pub(super) fn nul_paths(paths: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend_from_slice(path);
        bytes.push(0);
    }
    bytes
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
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if detail.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            detail
        });
    }
    Ok(output.stdout)
}

pub(super) fn git_path(repo: &Path, name: &str, verbose: bool) -> Result<PathBuf, String> {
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

pub(super) fn unmerged_paths(repo: &Path, verbose: bool) -> Result<Vec<Vec<u8>>, String> {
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
    let fields = raw.split(|byte| *byte == 0);
    let mut entries = Vec::new();
    for field in fields {
        if field.is_empty() {
            continue;
        }
        if field.len() < 4 || field[2] != b' ' {
            return Err("unexpected git status output".to_owned());
        }
        let x = field[0];
        let y = field[1];
        let path = field[3..].to_vec();
        entries.push(StatusEntry { x, y, path });
    }
    Ok(entries)
}

#[derive(Debug)]
pub(super) struct Selection {
    pub chosen: Vec<Vec<u8>>,
    pub chosen_status: Vec<String>,
    pub untracked: Vec<Vec<u8>>,
    /// Chosen paths whose working-tree content must replace the index content
    /// in a commit snapshot: untracked files plus tracked unstaged changes
    /// when `--include-unstaged` is set.
    pub stage_worktree: Vec<Vec<u8>>,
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
    let mut chosen_status = Vec::new();
    let mut chosen_seen = BTreeSet::new();
    let mut untracked = Vec::new();
    let mut stage_worktree = Vec::new();
    let mut stage_seen = BTreeSet::new();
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
                    chosen_status.push(format!("{}{}", entry.x as char, entry.y as char));
                }
                if stage_seen.insert(entry.path.clone()) {
                    stage_worktree.push(entry.path.clone());
                }
                untracked.push(entry.path);
            }
            continue;
        }
        if entry.x == b'?' || entry.y == b'?' {
            continue;
        }
        let index_changed = entry.x != b' ';
        let worktree_changed = entry.y != b' ';
        if (index_changed || (include_unstaged && worktree_changed))
            && chosen_seen.insert(entry.path.clone())
        {
            if include_unstaged && worktree_changed && stage_seen.insert(entry.path.clone()) {
                stage_worktree.push(entry.path.clone());
            }
            chosen.push(entry.path);
            chosen_status.push(format!("{}{}", entry.x as char, entry.y as char));
        }
    }
    Ok(Selection {
        chosen,
        chosen_status,
        untracked,
        stage_worktree,
        any_status,
    })
}

pub(super) fn branch_ref(repo_path: &Path, verbose: bool) -> Result<Option<String>, String> {
    let result = process::read_git(repo_path, &["symbolic-ref", "--quiet", "HEAD"], verbose);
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
            "cannot read the current branch".to_owned()
        } else {
            detail
        })
    }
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

/// Number of changed or untracked paths Git leaves in the working tree.
pub(super) fn remaining_count(repo_path: &Path, verbose: bool) -> Result<usize, String> {
    Ok(status_entries(repo_path, verbose)?
        .into_iter()
        .filter(|entry| !(entry.x == b'!' && entry.y == b'!'))
        .count())
}

/// Paths changed between two commits, or introduced by a root commit.
pub(super) fn committed_paths(
    repo_path: &Path,
    old_head: Option<&str>,
    new_head: &str,
    verbose: bool,
) -> Result<Vec<Vec<u8>>, String> {
    let mut args = vec![
        "diff-tree",
        "--no-commit-id",
        "--name-only",
        "-r",
        "-z",
        "--no-renames",
    ];
    if let Some(old) = old_head {
        args.push(old);
    } else {
        args.push("--root");
    }
    args.push(new_head);
    let raw = raw_capture(repo_path, &args, verbose)?;
    Ok(raw
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}
