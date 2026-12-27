//! Fast-forward eligible pointer verification findings through shared sync logic.

use std::collections::BTreeSet;
use std::path::Path;

use super::catalog::RepoEntry;
use super::checkout::process::say;
use super::sync::{FAST_FORWARD, plan_repo_sync};
use super::sync_exec::execute_fast_forward;
use super::workspace::{self, Location};

pub(crate) fn fix_candidates(
    root: &Path,
    entries: &[RepoEntry],
    candidates: &BTreeSet<String>,
    remote: &str,
) -> (BTreeSet<String>, Vec<(String, String)>) {
    let mut targets: Vec<&RepoEntry> = entries
        .iter()
        .filter(|entry| candidates.contains(&entry.path))
        .collect();
    targets.sort_by(|left, right| left.path.cmp(&right.path));
    let mut fixed = BTreeSet::new();
    let mut failed = Vec::new();
    if targets.is_empty() {
        say("No fast-forwardable modules detected");
        return (fixed, failed);
    }
    say(format!("Fast-forwarding {} module(s)...", targets.len()));
    for entry in targets {
        let path = match workspace::checked_module_path(root, &entry.path) {
            Ok(path) => path,
            Err(reason) => {
                if std::fs::symlink_metadata(root.join(&entry.path)).is_err() {
                    failed.push((entry.path.clone(), "repo path missing".to_owned()));
                } else {
                    failed.push((entry.path.clone(), reason));
                }
                continue;
            }
        };
        if matches!(workspace::classify_module(&path), Location::Missing) {
            failed.push((entry.path.clone(), "repo path missing".to_owned()));
            continue;
        }
        let plan = plan_repo_sync(root, entry, false);
        if plan.action != FAST_FORWARD {
            let reason = if plan.reason.is_empty() {
                format!("not eligible for fast-forward ({})", plan.action)
            } else {
                plan.reason
            };
            failed.push((entry.path.clone(), reason));
            continue;
        }
        let outcome = execute_fast_forward(root, entry, remote, true);
        if outcome.interrupted {
            failed.push((entry.path.clone(), "interrupted".to_owned()));
        } else if outcome.action == FAST_FORWARD && outcome.ok {
            fixed.insert(entry.path.clone());
        } else {
            let detail = if !outcome.detail.is_empty() {
                outcome.detail
            } else {
                format!("cannot fast-forward to {remote}/{}", entry.branch)
            };
            failed.push((entry.path.clone(), detail));
        }
    }
    (fixed, failed)
}
