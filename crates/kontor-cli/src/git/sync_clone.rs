//! Safe clone staging for missing and empty workspace modules.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::catalog::RepoEntry;
use super::checkout::process::{self, say};
use super::sync::{CLONE, SyncResult};
use super::sync_exec::{interrupted_result, sleep_unless_interrupted, transient};
use super::workspace::{self, Location, combined_output, first_line};

const MAX_ATTEMPTS: u32 = 4;
const BASE_RETRY_MS: u64 = 500;

struct TempGuard(Option<PathBuf>);

impl TempGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn unique_temp(parent: &Path) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    for _ in 0..100 {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".kontor-sync-{}-{}-{}",
            std::process::id(),
            nanos,
            counter
        ));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    parent.join(format!(".kontor-sync-{}-fallback", std::process::id()))
}

fn failed(path: &str, detail: impl Into<String>) -> SyncResult {
    SyncResult {
        path: path.to_owned(),
        action: CLONE,
        ok: false,
        detail: detail.into(),
        interrupted: false,
    }
}

fn clone_into_temp(
    root: &Path,
    entry: &RepoEntry,
    parent: &Path,
) -> Result<(PathBuf, TempGuard), SyncResult> {
    let mut last_detail = String::new();
    for attempt in 1..=MAX_ATTEMPTS {
        let temp = unique_temp(parent);
        let guard = TempGuard::new(temp.clone());
        let temp_text = temp.to_string_lossy().into_owned();
        let args = [
            "clone",
            "--branch",
            entry.branch.as_str(),
            "--single-branch",
            "--",
            entry.url.as_str(),
            temp_text.as_str(),
        ];
        let cloned = process::network_git(root, &args, false);
        if cloned.interrupted || process::interrupted() {
            return Err(interrupted_result(&entry.path, CLONE));
        }
        if cloned.success() && std::fs::symlink_metadata(temp.join(".git")).is_ok() {
            return Ok((temp, guard));
        }
        let output = combined_output(&cloned);
        let detail = first_line(&output);
        last_detail = if detail.is_empty() {
            "clone failed".to_owned()
        } else {
            detail
        };
        if cloned.success() {
            return Err(failed(&entry.path, last_detail));
        }
        if attempt < MAX_ATTEMPTS && !cloned.timed_out && transient(&output) {
            let delay_ms = BASE_RETRY_MS << (attempt - 1);
            say(format!(
                "{}: transient Git transport failure; retry {attempt}/{} in {:.1}s",
                entry.path,
                MAX_ATTEMPTS - 1,
                delay_ms as f64 / 1000.0
            ));
            sleep_unless_interrupted(delay_ms);
            if process::interrupted() {
                return Err(interrupted_result(&entry.path, CLONE));
            }
            continue;
        }
        return Err(failed(&entry.path, last_detail));
    }
    Err(failed(&entry.path, last_detail))
}

pub(crate) fn execute_clone(root: &Path, entry: &RepoEntry) -> SyncResult {
    if let Err(reason) = workspace::validate_url(&entry.url) {
        return failed(&entry.path, reason);
    }
    if let Err(reason) = workspace::validate_branch(&entry.branch) {
        return failed(&entry.path, reason);
    }
    let target = match workspace::checked_module_path(root, &entry.path) {
        Ok(path) => path,
        Err(reason) => return failed(&entry.path, reason),
    };
    let Some(parent) = target.parent() else {
        return failed(&entry.path, "invalid module path");
    };
    if std::fs::create_dir_all(parent).is_err() {
        return failed(&entry.path, "module parent cannot be created");
    }
    let target = match workspace::checked_module_path(root, &entry.path) {
        Ok(path) => path,
        Err(reason) => return failed(&entry.path, reason),
    };
    match workspace::classify_module(&target) {
        Location::Missing | Location::Empty => {}
        _ => return failed(&entry.path, "destination path changed before clone"),
    }
    let (temp_path, mut guard) = match clone_into_temp(root, entry, parent) {
        Ok(result) => result,
        Err(outcome) => return outcome,
    };
    if process::interrupted() {
        return interrupted_result(&entry.path, CLONE);
    }
    let target = match workspace::checked_module_path(root, &entry.path) {
        Ok(path) => path,
        Err(reason) => return failed(&entry.path, reason),
    };
    match workspace::classify_module(&target) {
        Location::Missing => {}
        Location::Empty => {
            if std::fs::remove_dir(&target).is_err() {
                return failed(&entry.path, "destination path changed before clone");
            }
            if let Err(reason) = workspace::checked_module_path(root, &entry.path) {
                return failed(&entry.path, reason);
            }
        }
        _ => return failed(&entry.path, "destination path changed before clone"),
    }
    if process::interrupted() {
        return interrupted_result(&entry.path, CLONE);
    }
    if std::fs::rename(&temp_path, &target).is_err() {
        return failed(&entry.path, "clone failed");
    }
    guard.disarm();
    SyncResult {
        path: entry.path.clone(),
        action: CLONE,
        ok: true,
        detail: format!("cloned {}", entry.branch),
        interrupted: false,
    }
}
