//! Execution of sync plans: bounded Git retries, fast-forward and safe clone.

use std::path::Path;
use std::time::Duration;

use super::catalog::RepoEntry;
use super::checkout::process::{self, RunResult, say};
use super::sync::{CLONE, FAST_FORWARD, SKIP, SyncPlan, SyncResult, plan_repo_sync};
use super::sync_lock::{LockError, UpdateRefLock, head_oid, worktree_layout};
use super::workspace::{self, Location, combined_output, first_line, rev_count};

const DEFAULT_REMOTE: &str = "origin";
const MAX_ATTEMPTS: u32 = 4;
const BASE_RETRY_MS: u64 = 500;
const TRANSIENT_MARKERS: &[&str] = &[
    "connection closed by",
    "closed by remote host",
    "connection reset by peer",
    "connection timed out",
    "could not resolve host",
    "early eof",
    "expected flush after ref listing",
    "operation timed out",
    "remote end hung up unexpectedly",
];

pub(crate) fn transient(output: &str) -> bool {
    let lowered = output.to_lowercase();
    TRANSIENT_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
}

pub(crate) fn sleep_unless_interrupted(delay_ms: u64) {
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_millis(delay_ms) {
        if process::interrupted() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn network_retry(cwd: &Path, args: &[&str], label: &str) -> RunResult {
    let mut result = process::network_git(cwd, args, false);
    for attempt in 1..MAX_ATTEMPTS {
        if result.success()
            || result.interrupted
            || result.timed_out
            || !transient(&combined_output(&result))
        {
            break;
        }
        let delay_ms = BASE_RETRY_MS << (attempt - 1);
        say(format!(
            "{label}: transient Git transport failure; retry {attempt}/{} in {:.1}s",
            MAX_ATTEMPTS - 1,
            delay_ms as f64 / 1000.0
        ));
        sleep_unless_interrupted(delay_ms);
        if process::interrupted() {
            break;
        }
        result = process::network_git(cwd, args, false);
    }
    result
}

pub(crate) fn interrupted_result(path: &str, action: &'static str) -> SyncResult {
    SyncResult {
        path: path.to_owned(),
        action,
        ok: false,
        detail: "interrupted".to_owned(),
        interrupted: true,
    }
}

pub(crate) fn execute_fast_forward(
    root: &Path,
    entry: &RepoEntry,
    remote: &str,
    retry: bool,
) -> SyncResult {
    let plan = plan_repo_sync(root, entry, false);
    if plan.action != FAST_FORWARD {
        return SyncResult {
            path: entry.path.clone(),
            action: SKIP,
            ok: true,
            detail: plan.reason,
            interrupted: false,
        };
    }
    let path = match workspace::checked_module_path(root, &entry.path) {
        Ok(path) => path,
        Err(reason) => {
            return SyncResult {
                path: entry.path.clone(),
                action: FAST_FORWARD,
                ok: false,
                detail: reason,
                interrupted: false,
            };
        }
    };
    if let Err(reason) = workspace::validate_remote(remote) {
        return SyncResult {
            path: entry.path.clone(),
            action: FAST_FORWARD,
            ok: false,
            detail: reason,
            interrupted: false,
        };
    }
    if let Err(reason) = workspace::validate_branch(&entry.branch) {
        return SyncResult {
            path: entry.path.clone(),
            action: FAST_FORWARD,
            ok: false,
            detail: reason,
            interrupted: false,
        };
    }
    let fetch_args = ["fetch", remote, entry.branch.as_str()];
    let fetched = if retry {
        network_retry(&path, &fetch_args, &entry.path)
    } else {
        process::network_git(&path, &fetch_args, false)
    };
    if fetched.interrupted || process::interrupted() {
        return interrupted_result(&entry.path, FAST_FORWARD);
    }
    if !fetched.success() {
        let output = combined_output(&fetched);
        let detail = first_line(&output);
        return SyncResult {
            path: entry.path.clone(),
            action: FAST_FORWARD,
            ok: false,
            detail: if detail.is_empty() {
                "fetch failed".to_owned()
            } else {
                detail
            },
            interrupted: false,
        };
    }
    let after_fetch = plan_repo_sync(root, entry, false);
    if after_fetch.action != FAST_FORWARD {
        return SyncResult {
            path: entry.path.clone(),
            action: SKIP,
            ok: true,
            detail: if after_fetch.reason.is_empty() {
                "checkout changed during sync".to_owned()
            } else {
                after_fetch.reason
            },
            interrupted: false,
        };
    }
    let short_ref = format!("{remote}/{}", entry.branch);
    let remote_ref = format!("refs/remotes/{remote}/{}", entry.branch);
    let Some(ahead) = rev_count(&path, &format!("{remote_ref}..HEAD")) else {
        return SyncResult {
            path: entry.path.clone(),
            action: SKIP,
            ok: true,
            detail: format!("missing {short_ref}"),
            interrupted: false,
        };
    };
    if ahead > 0 {
        return SyncResult {
            path: entry.path.clone(),
            action: SKIP,
            ok: true,
            detail: format!("{ahead} local commit(s) ahead"),
            interrupted: false,
        };
    }
    let Some(behind) = rev_count(&path, &format!("HEAD..{remote_ref}")) else {
        return SyncResult {
            path: entry.path.clone(),
            action: FAST_FORWARD,
            ok: false,
            detail: format!("cannot compare with {short_ref}"),
            interrupted: false,
        };
    };
    if behind == 0 {
        return SyncResult {
            path: entry.path.clone(),
            action: FAST_FORWARD,
            ok: true,
            detail: "already up to date".to_owned(),
            interrupted: false,
        };
    }
    let before_merge = plan_repo_sync(root, entry, false);
    if before_merge.action != FAST_FORWARD {
        return SyncResult {
            path: entry.path.clone(),
            action: SKIP,
            ok: true,
            detail: if before_merge.reason.is_empty() {
                "checkout changed during sync".to_owned()
            } else {
                before_merge.reason
            },
            interrupted: false,
        };
    }
    let merged = process::write_git(
        &path,
        &["merge", "--ff-only", "--no-overwrite-ignore", &remote_ref],
        false,
    );
    if !merged.success() {
        let detail = first_line(&merged.detail());
        return SyncResult {
            path: entry.path.clone(),
            action: FAST_FORWARD,
            ok: false,
            detail: if detail.is_empty() {
                "fast-forward failed".to_owned()
            } else {
                detail
            },
            interrupted: false,
        };
    }
    let branch_after = match branch_of(&path) {
        Ok(branch) => branch,
        Err(reason) => {
            return SyncResult {
                path: entry.path.clone(),
                action: FAST_FORWARD,
                ok: false,
                detail: format!("cannot confirm branch after fast-forward: {reason}"),
                interrupted: false,
            };
        }
    };
    if branch_after != entry.branch {
        let detail = format!(
            "checkout changed to branch {branch_after} during fast-forward; look at `{}` before you go on",
            process::display_command(&path, &["reflog", "show", &branch_after])
        );
        return SyncResult {
            path: entry.path.clone(),
            action: FAST_FORWARD,
            ok: false,
            detail,
            interrupted: false,
        };
    }
    SyncResult {
        path: entry.path.clone(),
        action: FAST_FORWARD,
        ok: true,
        detail: format!("+{behind} commit(s)"),
        interrupted: false,
    }
}

pub(crate) fn describe(entry: &RepoEntry, plan: &SyncPlan) -> String {
    let mut line = match plan.action {
        CLONE => format!(
            "clone        {} <- {} ({})",
            entry.path, entry.url, entry.branch
        ),
        FAST_FORWARD => format!(
            "fast-forward {} ({DEFAULT_REMOTE}/{})",
            entry.path, entry.branch
        ),
        _ => format!("skip         {}: {}", entry.path, plan.reason),
    };
    if plan.drops_local_changes {
        line.push_str(" [force-drop: discard local changes]");
    }
    line
}

enum DropOutcome {
    Dropped,
    Skip(String),
    Fail(String),
    Interrupted,
}

fn branch_of(path: &Path) -> Result<String, String> {
    let probe = process::read_git(path, &["rev-parse", "--abbrev-ref", "HEAD"], false);
    if !probe.success() {
        return Err("cannot resolve HEAD".to_owned());
    }
    let branch = probe.stdout.trim();
    if branch.is_empty() || branch == "unknown" {
        return Err("cannot resolve HEAD".to_owned());
    }
    if branch == "HEAD" {
        return Err("detached HEAD".to_owned());
    }
    Ok(branch.to_owned())
}

fn drop_catalog_checkout(root: &Path, entry: &RepoEntry) -> DropOutcome {
    let path = match workspace::checked_module_path(root, &entry.path) {
        Ok(path) => path,
        Err(reason) => return DropOutcome::Skip(reason),
    };
    if !matches!(workspace::classify_module(&path), Location::OwnedSelf) {
        return DropOutcome::Skip("not a standalone git checkout".to_owned());
    }
    let mut initial_branch = String::new();
    let branch_result = branch_of(&path).inspect(|branch| {
        initial_branch = branch.clone();
    });
    match branch_result {
        Ok(branch) if branch == entry.branch => {}
        Ok(branch) => return DropOutcome::Skip(format!("on branch {branch}")),
        Err(reason) => return DropOutcome::Skip(reason),
    }
    let layout = match worktree_layout(&path) {
        Ok(layout) => layout,
        Err(reason) => return DropOutcome::Skip(reason),
    };
    if layout.linked {
        return DropOutcome::Skip("linked worktree".to_owned());
    }
    if let Some(operation) = layout.operation {
        return DropOutcome::Skip(format!("{operation} in progress"));
    }
    let Some(oid) = head_oid(&path) else {
        return DropOutcome::Skip("cannot resolve HEAD".to_owned());
    };
    let mut lock = match UpdateRefLock::acquire(&path, &oid) {
        Ok(lock) => lock,
        Err(LockError::Unsupported(reason)) => return DropOutcome::Fail(reason),
        Err(LockError::Refused(reason)) => return DropOutcome::Skip(reason),
        Err(LockError::Interrupted) => return DropOutcome::Interrupted,
    };
    let locked_branch = match branch_of(&path) {
        Ok(branch) => branch,
        Err(reason) => {
            lock.finish();
            return DropOutcome::Skip(reason);
        }
    };
    if locked_branch != initial_branch {
        lock.finish();
        return DropOutcome::Skip(format!("branch changed to {locked_branch}"));
    }
    let locked_layout = match worktree_layout(&path) {
        Ok(layout) => layout,
        Err(reason) => {
            lock.finish();
            return DropOutcome::Skip(reason);
        }
    };
    if locked_layout.linked != layout.linked || locked_layout.linked {
        lock.finish();
        return DropOutcome::Skip("linked worktree".to_owned());
    }
    if locked_layout.operation != layout.operation || locked_layout.operation.is_some() {
        lock.finish();
        let operation = locked_layout.operation.unwrap_or("merge or rebase");
        return DropOutcome::Skip(format!("{operation} in progress"));
    }
    if process::interrupted() {
        lock.finish();
        return DropOutcome::Interrupted;
    }
    let path_before = match workspace::checked_module_path(root, &entry.path) {
        Ok(path_before) if path_before == path => path_before,
        _ => {
            lock.finish();
            return DropOutcome::Skip("checkout changed while cleaning".to_owned());
        }
    };
    if !matches!(
        workspace::classify_module(&path_before),
        Location::OwnedSelf
    ) {
        lock.finish();
        return DropOutcome::Skip("checkout changed while cleaning".to_owned());
    }
    let reset = process::write_git(&path, &["read-tree", "--reset", "-u", &oid], false);
    if !reset.success() {
        let detail = first_line(&combined_output(&reset));
        lock.finish();
        return DropOutcome::Fail(if detail.is_empty() {
            "reset failed".to_owned()
        } else {
            detail
        });
    }
    let path_after = match workspace::checked_module_path(root, &entry.path) {
        Ok(path_after) if path_after == path => path_after,
        _ => {
            lock.finish();
            return DropOutcome::Skip("checkout changed while cleaning".to_owned());
        }
    };
    if !matches!(workspace::classify_module(&path_after), Location::OwnedSelf) {
        lock.finish();
        return DropOutcome::Skip("checkout changed while cleaning".to_owned());
    }
    let clean = process::write_git(&path, &["clean", "-fd"], false);
    if !clean.success() {
        let detail = first_line(&combined_output(&clean));
        lock.finish();
        return DropOutcome::Fail(if detail.is_empty() {
            "clean failed".to_owned()
        } else {
            detail
        });
    }
    lock.finish();
    DropOutcome::Dropped
}

pub(crate) fn execute_one(root: &Path, entry: &RepoEntry, plan: &SyncPlan) -> SyncResult {
    if process::interrupted() {
        return interrupted_result(&entry.path, plan.action);
    }
    match plan.action {
        super::sync::CLONE => super::sync_clone::execute_clone(root, entry),
        FAST_FORWARD => {
            if plan.drops_local_changes {
                match drop_catalog_checkout(root, entry) {
                    DropOutcome::Dropped => {}
                    DropOutcome::Skip(reason) => {
                        return SyncResult {
                            path: entry.path.clone(),
                            action: SKIP,
                            ok: true,
                            detail: reason,
                            interrupted: false,
                        };
                    }
                    DropOutcome::Fail(detail) => {
                        return SyncResult {
                            path: entry.path.clone(),
                            action: FAST_FORWARD,
                            ok: false,
                            detail,
                            interrupted: false,
                        };
                    }
                    DropOutcome::Interrupted => {
                        return interrupted_result(&entry.path, FAST_FORWARD);
                    }
                }
            }
            if process::interrupted() {
                return interrupted_result(&entry.path, FAST_FORWARD);
            }
            execute_fast_forward(root, entry, DEFAULT_REMOTE, true)
        }
        _ => SyncResult {
            path: entry.path.clone(),
            action: SKIP,
            ok: true,
            detail: plan.reason.clone(),
            interrupted: false,
        },
    }
}
