//! Pointer verification results, summary and issue reporting.

use std::collections::{BTreeMap, BTreeSet};
use std::io::IsTerminal as _;
use std::path::Path;

use super::checkout::process::{error, say};

pub(crate) const AHEAD_OF_ORIGIN: &str = "ahead_of_origin";
pub(crate) const BEHIND_ORIGIN: &str = "behind_origin";
pub(crate) const DETACHED_HEAD: &str = "detached_head";
pub(crate) const DIRTY: &str = "dirty";
pub(crate) const FETCH_FAILED: &str = "fetch_failed";
pub(crate) const MISSING_REF: &str = "missing_ref";
pub(crate) const PATH_MISSING: &str = "path_missing";
pub(crate) const STATUS_PROBE_FAILED: &str = "status_failed";

pub(crate) const STATUS_OK: &str = "ok";
pub(crate) const STATUS_FAILED: &str = "failed";
pub(crate) const STATUS_MISSING: &str = "missing";
pub(crate) const STATUS_SKIPPED: &str = "skipped";

#[derive(Debug, Clone)]
pub(crate) struct VerifyResult {
    pub path: String,
    pub status: &'static str,
    pub detail: String,
    pub counted_as_checked: bool,
    pub reason: &'static str,
}

pub(crate) fn reason_label(reason: &str) -> &str {
    match reason {
        AHEAD_OF_ORIGIN => "local commits not on remote branch",
        BEHIND_ORIGIN => "behind remote branch",
        DETACHED_HEAD => "detached HEAD",
        DIRTY => "uncommitted changes",
        FETCH_FAILED => "fetch failed",
        MISSING_REF => "missing target ref",
        PATH_MISSING => "missing module path",
        STATUS_PROBE_FAILED => "git status failed",
        "internal_error" => "internal error",
        other => other,
    }
}

pub(crate) struct PointerTracker {
    pub total: usize,
    pub branch_ref: String,
    pub verbose_results: bool,
    pub completed: usize,
    pub checked: usize,
    pub failures: usize,
    pub ok_count: usize,
    pub failed_count: usize,
    pub missing_count: usize,
    pub skipped_count: usize,
    pub reason_counts: BTreeMap<String, usize>,
    pub failure_details: Vec<(String, String)>,
    pub warning_details: Vec<(String, String)>,
    pub failure_reasons: BTreeMap<String, Vec<(String, String)>>,
    pub warning_reasons: BTreeMap<String, Vec<(String, String)>>,
    pub fix_candidates: BTreeSet<String>,
    last_bucket: i64,
    last_event: String,
}

impl PointerTracker {
    pub(crate) fn new(total: usize, branch_ref: String, verbose_results: bool) -> Self {
        Self {
            total,
            branch_ref,
            verbose_results,
            completed: 0,
            checked: 0,
            failures: 0,
            ok_count: 0,
            failed_count: 0,
            missing_count: 0,
            skipped_count: 0,
            reason_counts: BTreeMap::new(),
            failure_details: Vec::new(),
            warning_details: Vec::new(),
            failure_reasons: BTreeMap::new(),
            warning_reasons: BTreeMap::new(),
            fix_candidates: BTreeSet::new(),
            last_bucket: -1,
            last_event: "starting".to_owned(),
        }
    }

    fn interactive(&self) -> bool {
        !self.verbose_results && std::io::stdout().is_terminal()
    }

    fn bucket(&self) -> i64 {
        if self.total == 0 {
            0
        } else {
            ((self.completed as f64 / self.total as f64) * 10.0) as i64
        }
    }

    fn bar(&self) -> String {
        let width = 24usize;
        let filled = if self.total == 0 {
            0
        } else {
            ((self.completed as f64 / self.total as f64) * width as f64) as usize
        }
        .min(width);
        format!("[{}{}]", "#".repeat(filled), ".".repeat(width - filled))
    }

    pub(crate) fn emit_progress(&mut self, force: bool) {
        if !self.interactive() {
            return;
        }
        let bucket = self.bucket();
        if !force && bucket == self.last_bucket {
            return;
        }
        self.last_bucket = bucket;
        say(format!(
            "Verify progress: {} {}/{} (ok={}, failed={}, missing={}, skipped={}) last={}",
            self.bar(),
            self.completed,
            self.total,
            self.ok_count,
            self.failed_count,
            self.missing_count,
            self.skipped_count,
            self.last_event
        ));
    }

    fn bump(&mut self, reason: &str) {
        *self.reason_counts.entry(reason.to_owned()).or_insert(0) += 1;
    }

    fn last_event(&mut self, tag: &str, path: &str) {
        let compact = if path.chars().count() <= 28 {
            path.to_owned()
        } else {
            let tail: String = path
                .chars()
                .rev()
                .take(25)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            format!("...{tail}")
        };
        self.last_event = format!("{tag}:{compact}");
    }

    pub(crate) fn record_internal_error(&mut self, path: &str, detail: &str) {
        self.completed += 1;
        self.failures += 1;
        self.failed_count += 1;
        let text = format!("internal error: {detail}");
        self.bump("internal_error");
        self.failure_details.push((path.to_owned(), text.clone()));
        self.failure_reasons
            .entry("internal_error".to_owned())
            .or_default()
            .push((path.to_owned(), text));
        self.last_event("err", path);
        self.emit_progress(false);
    }

    pub(crate) fn record_result(&mut self, result: VerifyResult) {
        self.completed += 1;
        if result.counted_as_checked {
            self.checked += 1;
        }
        if result.status == STATUS_OK {
            self.ok_count += 1;
            self.bump(STATUS_OK);
            self.last_event("ok", &result.path);
            if self.verbose_results {
                say(format!("{}: {}", result.path, result.detail));
            }
            self.emit_progress(false);
            return;
        }
        self.bump(result.reason);
        if result.status == STATUS_SKIPPED {
            self.skipped_count += 1;
            self.warning_details
                .push((result.path.clone(), result.detail.clone()));
            self.warning_reasons
                .entry(result.reason.to_owned())
                .or_default()
                .push((result.path.clone(), result.detail.clone()));
            self.last_event("skip", &result.path);
            if self.verbose_results {
                say(format!("{}: {}", result.path, result.detail));
            }
            self.emit_progress(false);
            return;
        }
        if result.status == STATUS_MISSING {
            self.failures += 1;
            self.missing_count += 1;
            self.warning_details
                .push((result.path.clone(), result.detail.clone()));
            self.warning_reasons
                .entry(result.reason.to_owned())
                .or_default()
                .push((result.path.clone(), result.detail.clone()));
            self.last_event("warn", &result.path);
            if self.verbose_results {
                say(format!("{}: {}", result.path, result.detail));
            }
            self.emit_progress(false);
            return;
        }
        self.failures += 1;
        self.failed_count += 1;
        self.failure_details
            .push((result.path.clone(), result.detail.clone()));
        self.failure_reasons
            .entry(result.reason.to_owned())
            .or_default()
            .push((result.path.clone(), result.detail.clone()));
        if result.reason == BEHIND_ORIGIN {
            self.fix_candidates.insert(result.path.clone());
        }
        self.last_event("err", &result.path);
        if self.verbose_results {
            say(format!("{}: {}", result.path, result.detail));
        }
        self.emit_progress(false);
    }

    pub(crate) fn remove_fixed(&mut self, fixed: &BTreeSet<String>) {
        if fixed.is_empty() {
            return;
        }
        let mut details = Vec::new();
        let mut reasons: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        let mut unresolved = 0usize;
        for (reason, entries) in &self.failure_reasons {
            for (path, detail) in entries {
                if reason == BEHIND_ORIGIN && fixed.contains(path) {
                    continue;
                }
                details.push((path.clone(), detail.clone()));
                reasons
                    .entry(reason.clone())
                    .or_default()
                    .push((path.clone(), detail.clone()));
                unresolved += 1;
            }
        }
        let removed = self.failed_count.saturating_sub(unresolved);
        if removed == 0 {
            return;
        }
        self.failures = self.failures.saturating_sub(removed);
        self.failed_count = unresolved;
        self.failure_details = details;
        self.failure_reasons = reasons;
        if let Some(count) = self.reason_counts.get_mut(BEHIND_ORIGIN) {
            *count = count.saturating_sub(removed);
        }
    }

    pub(crate) fn emit_summary(
        &self,
        root: &Path,
        root_alias: &str,
        elapsed: f64,
        fix_requested: bool,
    ) {
        say(format!("Module verification summary ({})", self.branch_ref));
        say(format!(
            "checked={}/{} ok={} failed={} missing={} skipped={} duration={elapsed:.1}s",
            self.checked,
            self.total,
            self.ok_count,
            self.failed_count,
            self.missing_count,
            self.skipped_count
        ));
        self.emit_breakdown();
        self.emit_failure_details();
        self.emit_warning_details();
        self.emit_proposed_fixes(root);
        if self.reason_counts.get(BEHIND_ORIGIN).copied().unwrap_or(0) > 0 && !fix_requested {
            say(format!(
                "Hint: run `kontor git verify-pointers --fix` to fast-forward the eligible checkouts; it stages nothing in {root_alias}"
            ));
        }
    }

    fn emit_breakdown(&self) {
        if self.failed_count == 0 && self.missing_count == 0 && self.skipped_count == 0 {
            return;
        }
        let mut items: Vec<(&String, &usize)> = self
            .reason_counts
            .iter()
            .filter(|(reason, _)| reason.as_str() != STATUS_OK)
            .collect();
        items.sort_by(|left, right| right.1.cmp(left.1).then_with(|| left.0.cmp(right.0)));
        if items.is_empty() {
            return;
        }
        say("Issue breakdown:");
        for (reason, count) in items {
            say(format!("- {}: {count}", reason_label(reason)));
        }
    }

    fn emit_failure_details(&self) {
        if self.failure_details.is_empty() {
            return;
        }
        error("Verification failures:");
        if self.verbose_results {
            say(
                "Detailed failure results were already printed during execution (--verbose-results)",
            );
            return;
        }
        for (path, detail) in self.failure_details.iter().take(12) {
            say(format!("{path}: {detail}"));
        }
        let remaining = self.failure_details.len().saturating_sub(12);
        if remaining > 0 {
            say(format!("...and {remaining} more failure(s)"));
        }
    }

    fn emit_warning_details(&self) {
        if self.warning_details.is_empty() {
            return;
        }
        error("Verification warnings:");
        if self.verbose_results {
            say(
                "Detailed warning results were already printed during execution (--verbose-results)",
            );
            return;
        }
        for (path, detail) in self.warning_details.iter().take(12) {
            say(format!("{path}: {detail}"));
        }
        let remaining = self.warning_details.len().saturating_sub(12);
        if remaining > 0 {
            say(format!("...and {remaining} more warning(s)"));
        }
    }

    fn emit_proposed_fixes(&self, root: &Path) {
        let mut suggestions = Vec::new();
        if let Some(items) = self.failure_reasons.get(BEHIND_ORIGIN) {
            for (path, _) in items.iter().take(5) {
                suggestions.push(format!(
                    "Fast-forward {path}: git -C {} merge --ff-only {}",
                    root.join(path).display(),
                    self.branch_ref
                ));
            }
        }
        if let Some(items) = self.failure_reasons.get(AHEAD_OF_ORIGIN) {
            for (path, _) in items.iter().take(5) {
                suggestions.push(format!(
                    "Push or merge the local commit(s) in {path}; verification never rewrites them"
                ));
            }
        }
        if let Some(items) = self.failure_reasons.get(DETACHED_HEAD) {
            for (path, _) in items.iter().take(5) {
                suggestions.push(format!(
                    "Put {path} back on its catalog branch: git -C {} switch <branch>",
                    root.join(path).display()
                ));
            }
        }
        if let Some(items) = self.warning_reasons.get(DIRTY) {
            for (path, _) in items.iter().take(5) {
                suggestions.push(format!("Commit or stash the local changes in {path}"));
            }
        }
        if let Some(items) = self.warning_reasons.get(PATH_MISSING) {
            for (path, _) in items.iter().take(5) {
                suggestions.push(format!("Materialize {path}: kontor sync"));
            }
        }
        if suggestions.is_empty() {
            return;
        }
        say("Proposed fixes:");
        for suggestion in suggestions {
            say(format!("  - {suggestion}"));
        }
    }
}
