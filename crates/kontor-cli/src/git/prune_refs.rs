//! Reading and checking branches for `kontor git prune-branches`.

use std::collections::BTreeSet;
use std::path::Path;

use super::checkout::process;
use super::sync_lock::common_git_dir;
use super::workspace::first_line;

pub(super) struct Branch {
    pub name: String,
    pub sha: String,
    pub upstream: String,
}

pub(super) fn current_branch(path: &Path) -> String {
    let result = process::read_git(path, &["rev-parse", "--abbrev-ref", "HEAD"], false);
    if !result.success() {
        return "unknown".to_owned();
    }
    let value = result.stdout.trim();
    if value.is_empty() {
        "unknown".to_owned()
    } else {
        value.to_owned()
    }
}

fn record_operation_branch(dir: &Path, branches: &mut BTreeSet<String>) {
    for relative in [
        "rebase-merge/head-name",
        "rebase-apply/head-name",
        "BISECT_START",
    ] {
        let Ok(content) = std::fs::read_to_string(dir.join(relative)) else {
            continue;
        };
        let raw = content.trim();
        if raw.is_empty() || raw == "detached HEAD" {
            continue;
        }
        let branch = raw.strip_prefix("refs/heads/").unwrap_or(raw);
        if !branch.is_empty() {
            branches.insert(branch.to_owned());
        }
    }
}

pub(super) fn worktree_branches(path: &Path) -> Result<BTreeSet<String>, String> {
    let mut branches = BTreeSet::new();
    let result = process::read_git(path, &["worktree", "list", "--porcelain"], false);
    if !result.success() {
        let output = if !result.stderr.trim().is_empty() {
            result.stderr
        } else {
            result.stdout
        };
        let detail = first_line(&output);
        return Err(if detail.is_empty() {
            "cannot list worktrees".to_owned()
        } else {
            detail
        });
    }
    for line in result.stdout.lines() {
        if let Some(name) = line.trim().strip_prefix("branch refs/heads/") {
            branches.insert(name.to_owned());
        }
    }
    let common = common_git_dir(path)?;
    record_operation_branch(&common, &mut branches);
    let worktrees = common.join("worktrees");
    if let Ok(entries) = std::fs::read_dir(&worktrees) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if dir.is_dir() {
                record_operation_branch(&dir, &mut branches);
            }
        }
    }
    Ok(branches)
}

pub(super) fn gone_branches_after_fetch(path: &Path) -> Result<Vec<Branch>, (i32, String)> {
    let result = process::read_git(
        path,
        &[
            "for-each-ref",
            "--format=%(refname)\t%(upstream)\t%(upstream:track)\t%(objectname)",
            "refs/heads",
        ],
        false,
    );
    if !result.success() {
        let output = if !result.stderr.trim().is_empty() {
            result.stderr
        } else {
            result.stdout
        };
        let code = if result.code == 0 { 1 } else { result.code };
        return Err((code, first_line(&output)));
    }
    let mut branches = Vec::new();
    for raw in result.stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let Some(name) = parts[0].trim().strip_prefix("refs/heads/") else {
            continue;
        };
        let upstream = parts[1].trim().to_owned();
        let tracking = parts[2].trim();
        let sha = parts[3].trim().to_owned();
        if !name.is_empty() && tracking.contains("[gone]") {
            branches.push(Branch {
                name: name.to_owned(),
                sha,
                upstream,
            });
        }
    }
    Ok(branches)
}

pub(super) fn gone_branches_from_server(
    path: &Path,
    remote: &str,
) -> Result<Vec<Branch>, (i32, String)> {
    let listed = process::network_git(path, &["ls-remote", "--heads", remote], false);
    if listed.interrupted || process::interrupted() {
        return Err((130, "interrupted".to_owned()));
    }
    if !listed.success() {
        let output = if !listed.stderr.trim().is_empty() {
            listed.stderr
        } else {
            listed.stdout
        };
        let code = if listed.code == 0 { 1 } else { listed.code };
        return Err((code, first_line(&output)));
    }
    let mut remote_heads = BTreeSet::new();
    for line in listed.stdout.lines() {
        if let Some((_, reference)) = line.trim().split_once('\t')
            && let Some(name) = reference.strip_prefix("refs/heads/")
        {
            remote_heads.insert(name.to_owned());
        }
    }
    let result = process::read_git(
        path,
        &[
            "for-each-ref",
            "--format=%(refname)\t%(upstream)\t%(upstream:remotename)\t%(objectname)",
            "refs/heads",
        ],
        false,
    );
    if !result.success() {
        let code = if result.code == 0 { 1 } else { result.code };
        return Err((code, first_line(&result.stderr)));
    }
    let mut branches = Vec::new();
    let prefix = format!("refs/remotes/{remote}/");
    for raw in result.stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let Some(name) = parts[0].trim().strip_prefix("refs/heads/") else {
            continue;
        };
        let upstream = parts[1].trim().to_owned();
        let upstream_remote = parts[2].trim();
        let sha = parts[3].trim().to_owned();
        if upstream_remote == remote
            && let Some(remote_branch) = upstream.strip_prefix(&prefix)
            && !remote_heads.contains(remote_branch)
            && !name.is_empty()
        {
            branches.push(Branch {
                name: name.to_owned(),
                sha,
                upstream,
            });
        }
    }
    Ok(branches)
}

pub(super) fn branch_merged(path: &Path, branch: &Branch) -> Result<bool, String> {
    let upstream_exists = !branch.upstream.is_empty()
        && process::read_git(
            path,
            &["show-ref", "--verify", "--quiet", &branch.upstream],
            false,
        )
        .success();
    let target = if upstream_exists {
        branch.upstream.as_str()
    } else {
        "HEAD"
    };
    let result = process::read_git(
        path,
        &["merge-base", "--is-ancestor", &branch.sha, target],
        false,
    );
    if result.success() {
        return Ok(true);
    }
    if result.code == 1 && !result.interrupted {
        return Ok(false);
    }
    let detail = first_line(if result.stderr.trim().is_empty() {
        &result.stdout
    } else {
        &result.stderr
    });
    Err(if detail.is_empty() {
        "cannot verify merge state".to_owned()
    } else {
        detail
    })
}

pub(super) fn remove_branch_config(path: &Path, name: &str) {
    let section = format!("branch.{name}");
    let _ = process::write_git(
        path,
        &["config", "--local", "--remove-section", &section],
        false,
    );
}
