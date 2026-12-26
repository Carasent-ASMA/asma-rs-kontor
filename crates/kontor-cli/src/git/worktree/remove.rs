//! `kontor worktree remove`: publication gate and safe worktree deletion.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use clap::ArgMatches;

use crate::output::ExitClass;

use super::super::catalog::RepoEntry;
use super::super::checkout::process::{self, display_command, error, say};
use super::super::checkout::{self, selection};
use super::super::gitcmd::{resolve_git_path, worktree_stdout};
use super::super::publication::{PublicationState, collect_worktree_publication};
use super::list::{WorktreeRecord, is_under, list_records, parse_worktree_porcelain};
use super::{
    WORKTREES_DIR_NAME, check_plain_directory, is_root_scope, module_root, option,
    parse_removal_slug, project_key_from_settings, refuse_superproject, resolve_single_module,
    validate_module_token, verbose, worktrees_root,
};

pub(super) fn run_remove(matches: &ArgMatches) -> ExitClass {
    process::install_interrupt_handler();
    let raw_issue = option(matches, "issue").unwrap_or_default();
    let raw_mod = option(matches, "mod").unwrap_or_default();
    let force = matches.get_flag("force");
    let dry_run = matches.get_flag("dry_run");
    let verbose = verbose(matches);
    let config_dir = option(matches, "config_dir");
    let project_root = option(matches, "project_root");
    let (settings, root, root_alias) = match super::load_settings(
        config_dir.as_deref(),
        project_root.as_deref(),
        super::super::WorkspaceChange::Change(Some(raw_mod.as_str())),
    ) {
        Ok(values) => values,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    if let Err(class) = refuse_superproject(&raw_mod, &root_alias) {
        return class;
    }
    let mut entries = match super::super::catalog::load(&root, &settings.repository_catalog) {
        Ok(entries) => entries,
        Err(problem) => {
            error(problem);
            return ExitClass::Unexpected;
        }
    };
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let workspace = super::Workspace {
        settings,
        root,
        root_alias,
        entries,
    };
    let entry = match resolve_single_module(&raw_mod, &workspace.entries) {
        Ok(entry) => entry,
        Err(class) => return class,
    };
    let canonical = match module_root(&entry, &workspace.root) {
        Ok(path) => path,
        Err(class) => return class,
    };
    if !(canonical.join(".git").exists()) {
        error(format!(
            "Module {} is not on disk (no Git checkout found); cannot remove a worktree of it.",
            super::jira::safe_text(&entry.path)
        ));
        return ExitClass::Unexpected;
    }
    let project_key = match project_key_from_settings(&workspace.settings) {
        Ok(key) => key,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let Some(slug) = parse_removal_slug(&raw_issue, &project_key) else {
        error(format!(
            "Refusing to remove worktree: '{}' is not a Jira key or worktree slug (project {project_key})",
            super::jira::safe_text(&raw_issue)
        ));
        return ExitClass::Unexpected;
    };
    let root_worktrees = worktrees_root(&workspace.root);
    let target = root_worktrees.join(&slug).join(entry.repo_name());
    if same_path(&target, &canonical) {
        error(format!(
            "Refusing to remove the canonical clone of {}. kontor worktree remove only ever removes a child worktree.",
            entry.path
        ));
        return ExitClass::Unexpected;
    }
    if !target.starts_with(&root_worktrees)
        || target == root_worktrees
        || !is_under(&target, &root_worktrees)
    {
        error(format!(
            "Refusing to remove a path outside {}: {}",
            WORKTREES_DIR_NAME,
            target.display()
        ));
        return ExitClass::Unexpected;
    }
    if fs::symlink_metadata(&target)
        .is_err_and(|problem| problem.kind() == std::io::ErrorKind::NotFound)
    {
        error(format!("No worktree at {}", target.display()));
        return ExitClass::Unexpected;
    }
    let Some(records) = list_records(&canonical, verbose) else {
        if process::interrupted() {
            error("Worktree removal interrupted");
            return ExitClass::Code(130);
        }
        error(format!(
            "Refusing to remove {}: cannot read Git worktree list.",
            target.display()
        ));
        return ExitClass::Unexpected;
    };
    let matching: Vec<&WorktreeRecord> = records
        .iter()
        .filter(|record| record.path == target || same_existing_path(&record.path, &target))
        .collect();
    let Some(record) = matching.first().copied() else {
        if fs::symlink_metadata(&target).is_err() {
            error(format!("No worktree at {}", target.display()));
        } else {
            error(format!(
                "Refusing to remove {}: Git has no worktree recorded at that path.",
                target.display()
            ));
        }
        return ExitClass::Unexpected;
    };
    if matching.len() > 1 {
        error(format!(
            "Refusing to remove {}: multiple Git worktrees match this path.",
            target.display()
        ));
        return ExitClass::Unexpected;
    }
    if let Some(reason) = &record.locked {
        let suffix = reason
            .as_deref()
            .map(|value| format!(" (lock reason: {})", super::jira::safe_text(value)))
            .unwrap_or_default();
        error(format!(
            "Refusing to remove {}: worktree is locked{}",
            target.display(),
            suffix
        ));
        return ExitClass::Code(128);
    }
    if record.prunable {
        error(format!(
            "Refusing to remove {}: worktree folder is gone or prunable.",
            target.display()
        ));
        return ExitClass::Unexpected;
    }
    if let Err(class) = check_real_worktree(&workspace.root, &canonical, &entry, &target) {
        return class;
    }
    let publication = collect_worktree_publication(&target, true);
    if let Some(problem) = publication.probe_error {
        if problem == "cannot read target HEAD reflog" && record.branch.is_none() {
            error(format!(
                "Refusing to remove {}: the detached HEAD reflog is empty or expired, so commits that exist only there cannot be checked; nothing is removed; commit to a branch or check by hand.",
                target.display()
            ));
        } else {
            error(format!(
                "Refusing to remove {}: cannot confirm publication safety ({}).",
                target.display(),
                problem
            ));
        }
        return ExitClass::Unexpected;
    }
    let unpublished = !publication.unpushed.is_empty() || !publication.dangling.is_empty();
    let summary = publication_summary(&publication);
    if unpublished && !force {
        error(format!(
            "Refusing to remove {}: {}. Push or preserve these commits, or repeat with --force to discard this worktree's access to them.",
            target.display(),
            summary
        ));
        return ExitClass::Unexpected;
    }
    if unpublished {
        say(format!(
            "Force removal discards this worktree's access to: {summary}"
        ));
    }
    if let Err((message, code)) = worktree_removal_blocker(&target, verbose) {
        error(message);
        return ExitClass::Code(code);
    }
    let target_text = target.to_string_lossy().into_owned();
    let args = ["worktree", "remove", target_text.as_str()];
    if dry_run {
        say(display_command(&canonical, &args));
        say(format!(
            "Dry run: would remove worktree {}",
            target.display()
        ));
        return ExitClass::Success;
    }
    if process::interrupted() {
        error("Worktree removal interrupted");
        return ExitClass::Code(130);
    }
    let result = process::write_git(&canonical, &args, verbose);
    if !result.success() {
        error(format!("Failed to remove worktree {}", target.display()));
        let detail = result.detail();
        if !detail.is_empty() {
            say(detail);
        }
        let code = if result.code > 0 { result.code } else { 1 };
        return ExitClass::Code(checkout::clamp_code(code));
    }
    if let Some(parent) = target.parent()
        && fs::symlink_metadata(parent)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
    {
        let _ = fs::remove_dir(parent);
    }
    if process::interrupted() {
        error("Worktree removal interrupted");
        return ExitClass::Code(130);
    }
    say(format!("Worktree removed: {}", target.display()));
    ExitClass::Success
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.canonicalize().unwrap_or_else(|_| left.to_path_buf())
        == right.canonicalize().unwrap_or_else(|_| right.to_path_buf())
}

fn same_existing_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn publication_summary(publication: &PublicationState) -> String {
    let mut parts = Vec::new();
    for (label, hashes) in [
        ("commit(s) absent from remotes", &publication.unpushed),
        ("dangling commit(s)", &publication.dangling),
    ] {
        if !hashes.is_empty() {
            let identities: Vec<String> = hashes
                .iter()
                .map(|sha| sha.chars().take(12).collect())
                .collect();
            parts.push(format!(
                "{} {} [{}]",
                hashes.len(),
                label,
                identities.join(", ")
            ));
        }
    }
    parts.join("; ")
}

fn check_real_worktree(
    root: &Path,
    canonical: &Path,
    entry: &RepoEntry,
    target: &Path,
) -> Result<(), ExitClass> {
    let root_worktrees = worktrees_root(root);
    check_plain_directory(&root_worktrees, false)?;
    let Some(parent) = target.parent() else {
        error(format!("No worktree at {}", target.display()));
        return Err(ExitClass::Unexpected);
    };
    if !check_plain_directory(parent, false)? {
        error(format!("No worktree at {}", target.display()));
        return Err(ExitClass::Unexpected);
    }
    match fs::symlink_metadata(target) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(meta) if meta.file_type().is_symlink() => {
            error(format!(
                "Refusing to remove {}: target is a symlink.",
                target.display()
            ));
            return Err(ExitClass::Unexpected);
        }
        _ => {
            error(format!("No worktree at {}", target.display()));
            return Err(ExitClass::Unexpected);
        }
    }
    let real_target = target.canonicalize().map_err(|_| {
        error(format!(
            "Refusing to remove {}: folder cannot be resolved.",
            target.display()
        ));
        ExitClass::Unexpected
    })?;
    let real_root = root_worktrees.canonicalize().map_err(|_| {
        error(format!(
            "Refusing to remove {}: {} cannot be resolved.",
            target.display(),
            WORKTREES_DIR_NAME
        ));
        ExitClass::Unexpected
    })?;
    if real_target == real_root || !real_target.starts_with(&real_root) {
        error(format!(
            "Refusing to remove a path outside {}: {}",
            WORKTREES_DIR_NAME,
            target.display()
        ));
        return Err(ExitClass::Unexpected);
    }
    let module_real = canonical
        .canonicalize()
        .unwrap_or_else(|_| canonical.to_path_buf());
    if real_target == module_real {
        error(format!(
            "Refusing to remove the canonical clone of {}.",
            entry.path
        ));
        return Err(ExitClass::Unexpected);
    }
    let module_common = worktree_stdout(canonical, &["rev-parse", "--git-common-dir"])
        .map(|value| resolve_git_path(canonical, &value));
    let target_common = worktree_stdout(target, &["rev-parse", "--git-common-dir"])
        .map(|value| resolve_git_path(target, &value));
    let top = worktree_stdout(target, &["rev-parse", "--show-toplevel"])
        .map(|value| value.trim().to_owned())
        .and_then(|value| PathBuf::from(value).canonicalize().ok());
    if module_common.is_none()
        || target_common.is_none()
        || module_common != target_common
        || top.as_ref() != Some(&real_target)
    {
        error(format!(
            "Refusing to remove {}: the real folder does not match the worktree Git recorded for {}.",
            target.display(),
            entry.path
        ));
        return Err(ExitClass::Unexpected);
    }
    Ok(())
}

fn worktree_removal_blocker(target: &Path, verbose: bool) -> Result<(), (String, u8)> {
    let index = process::read_git(target, &["ls-files", "--stage", "-z"], verbose);
    if !index.success() {
        return Err((
            format!(
                "Refusing to remove {}: cannot inspect its index.",
                target.display()
            ),
            1,
        ));
    }
    if index
        .stdout
        .split('\0')
        .any(|entry| entry.starts_with("160000 "))
    {
        return Err((
            format!(
                "Refusing to remove {}: working trees containing submodules cannot be moved or removed",
                target.display()
            ),
            128,
        ));
    }
    let status = process::read_git(
        target,
        &["status", "--porcelain", "--untracked-files=all"],
        verbose,
    );
    if !status.success() {
        return Err((
            format!(
                "Refusing to remove {}: cannot inspect its working tree.",
                target.display()
            ),
            1,
        ));
    }
    if !status.stdout.trim().is_empty() {
        return Err((
            format!(
                "Refusing to remove {}: contains modified or untracked files",
                target.display()
            ),
            128,
        ));
    }
    Ok(())
}

pub(super) fn completion_entries(
    root: &Path,
    settings: &super::super::config::Settings,
    entries: &[RepoEntry],
    explicit_mod: Option<&str>,
) -> Vec<RepoEntry> {
    let alias = selection::root_alias(root, settings);
    let raw = explicit_mod
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let selected: Vec<RepoEntry> = match raw {
        None => entries.to_vec(),
        Some(token) if token == "all" || is_root_scope(token, &alias) => entries.to_vec(),
        Some(token) => {
            let Ok(token) = validate_module_token(token) else {
                return Vec::new();
            };
            super::super::scope::resolve(&token, entries)
        }
    };
    selected
        .into_iter()
        .filter(|entry| {
            super::safe_module_path(&entry.path) && super::safe_repo_name(entry.repo_name())
        })
        .collect()
}

pub(super) fn worktree_slugs(canonical: &Path, root_worktrees: &Path) -> BTreeSet<String> {
    let mut slugs = BTreeSet::new();
    let Some(output) = worktree_stdout(canonical, &["worktree", "list", "--porcelain"]) else {
        return slugs;
    };
    for record in parse_worktree_porcelain(&output) {
        if !is_under(&record.path, root_worktrees) {
            continue;
        }
        let Ok(relative) = record.path.strip_prefix(root_worktrees) else {
            continue;
        };
        if let Some(first) = relative.components().next()
            && let Some(name) = first.as_os_str().to_str()
            && !name.is_empty()
        {
            slugs.insert(name.to_owned());
        }
    }
    slugs
}
