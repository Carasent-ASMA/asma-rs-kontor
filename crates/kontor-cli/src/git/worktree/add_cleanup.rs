//! Claimed folders and owned rollback for `kontor worktree add`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::output::ExitClass;

use super::super::checkout::process::{self, error};
use super::list::{list_records, list_records_for_recovery};
use super::{check_plain_directory, worktrees_root};

#[derive(Default)]
pub(super) struct Created {
    pub(super) branch: bool,
    pub(super) root_worktrees: bool,
    pub(super) parent: bool,
    pub(super) folder: bool,
    pub(super) worktree: bool,
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

pub(super) fn refuse_existing_record(
    canonical: &Path,
    target: &Path,
    verbose: bool,
) -> Result<(), ExitClass> {
    let Some(records) = list_records(canonical, verbose) else {
        if process::interrupted() {
            error("Worktree creation interrupted");
            return Err(ExitClass::Code(130));
        }
        error(format!(
            "Refusing to create worktree at {}: cannot read Git worktree list.",
            target.display()
        ));
        return Err(ExitClass::Unexpected);
    };
    if let Some(record) = records
        .iter()
        .find(|record| same_path(&record.path, target))
    {
        let branch = record.branch.as_deref().unwrap_or("detached");
        let short: String = record.head.chars().take(12).collect();
        let state = if record.prunable { ", prunable" } else { "" };
        error(format!(
            "Refusing to create worktree at {}: Git already records a worktree there ({branch} at {short}{state}). Remove or prune that old record before adding a new worktree.",
            target.display()
        ));
        return Err(ExitClass::Unexpected);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TargetOwner {
    Absent,
    Ours,
    Foreign,
    Unknown,
}

pub(super) fn target_owner(canonical: &Path, target: &Path, branch: &str) -> TargetOwner {
    let Some(records) = list_records_for_recovery(canonical) else {
        return TargetOwner::Unknown;
    };
    let Some(record) = records
        .iter()
        .find(|record| same_path(&record.path, target))
    else {
        return TargetOwner::Absent;
    };
    if record.branch.as_deref() == Some(branch) {
        TargetOwner::Ours
    } else {
        TargetOwner::Foreign
    }
}

fn ensure_plain_directory(path: &Path, label: &str) -> Result<bool, ExitClass> {
    match fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(problem) if problem.kind() == std::io::ErrorKind::AlreadyExists => {
            if check_plain_directory(path, false)? {
                Ok(false)
            } else {
                error(format!("Cannot inspect {} {}", label, path.display()));
                Err(ExitClass::Unexpected)
            }
        }
        Err(problem) => {
            error(format!(
                "Cannot create {label} {}: {problem}",
                path.display()
            ));
            Err(ExitClass::Unexpected)
        }
    }
}

pub(super) fn claim_target(
    root: &Path,
    target: &Path,
    created: &mut Created,
) -> Result<(), ExitClass> {
    let root_worktrees = worktrees_root(root);
    if !target.starts_with(&root_worktrees) || target == root_worktrees {
        error(format!(
            "Refusing to create a worktree outside {}: {}",
            super::WORKTREES_DIR_NAME,
            target.display()
        ));
        return Err(ExitClass::Unexpected);
    }
    let parent = target.parent().ok_or_else(|| {
        error("Worktree target has no parent folder");
        ExitClass::Unexpected
    })?;
    created.root_worktrees = ensure_plain_directory(&root_worktrees, "worktrees folder")?;
    created.parent = ensure_plain_directory(parent, "worktree issue folder")?;
    let safe_parent = match (parent.canonicalize(), root_worktrees.canonicalize()) {
        (Ok(real_parent), Ok(real_root)) => {
            real_parent != real_root && real_parent.starts_with(&real_root)
        }
        _ => false,
    };
    if !safe_parent {
        error(format!(
            "Refusing to create a worktree through an unsafe parent: {}",
            parent.display()
        ));
        return Err(ExitClass::Unexpected);
    }
    match fs::create_dir(target) {
        Ok(()) => {
            created.folder = true;
            Ok(())
        }
        Err(problem) if problem.kind() == std::io::ErrorKind::AlreadyExists => {
            let suffix =
                if fs::symlink_metadata(target).is_ok_and(|meta| meta.file_type().is_symlink()) {
                    " (symlink)"
                } else {
                    ""
                };
            error(format!(
                "Refusing to reuse existing path: {} already exists{}",
                target.display(),
                suffix
            ));
            Err(ExitClass::Unexpected)
        }
        Err(problem) => {
            error(format!(
                "Cannot create worktree folder {}: {problem}",
                target.display()
            ));
            Err(ExitClass::Unexpected)
        }
    }
}

pub(super) fn rollback(
    canonical: &Path,
    target: &Path,
    root_worktrees: &Path,
    branch: &str,
    source_sha: &str,
    created: &Created,
    verbose: bool,
) {
    let target_text = target.to_string_lossy().into_owned();
    let owner = target_owner(canonical, target, branch);
    let own_worktree = created.worktree && owner == TargetOwner::Ours;
    let foreign_target = matches!(owner, TargetOwner::Foreign | TargetOwner::Unknown);
    let mut admin_dir = None;
    if own_worktree {
        admin_dir = created_worktree_admin(canonical, target);
        let _ = process::write_git(
            canonical,
            &["worktree", "remove", target_text.as_str()],
            verbose,
        );
    }
    if created.folder
        && !foreign_target
        && let Ok(meta) = fs::symlink_metadata(target)
        && !meta.file_type().is_symlink()
    {
        if meta.is_dir() {
            let _ = fs::remove_dir_all(target);
        } else {
            let _ = fs::remove_file(target);
        }
    }
    if let Some(admin) = admin_dir
        && admin.is_dir()
    {
        let _ = fs::remove_dir_all(admin);
    }
    if created.branch {
        let branch_ref = format!("refs/heads/{branch}");
        // created.branch records that this run made the ref at source_sha.
        // The old-value guard keeps a ref another actor moved afterwards.
        let _ = process::write_git(
            canonical,
            &["update-ref", "-d", branch_ref.as_str(), source_sha],
            verbose,
        );
    }
    if created.parent
        && let Some(parent) = target.parent()
        && fs::symlink_metadata(parent)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
    {
        let _ = fs::remove_dir(parent);
    }
    if created.root_worktrees
        && fs::symlink_metadata(root_worktrees)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
    {
        let _ = fs::remove_dir(root_worktrees);
    }
}

fn created_worktree_admin(canonical: &Path, target: &Path) -> Option<PathBuf> {
    let common =
        super::super::gitcmd::worktree_stdout(canonical, &["rev-parse", "--git-common-dir"])?;
    let common = super::super::gitcmd::resolve_git_path(canonical, &common);
    let admin =
        super::super::gitcmd::worktree_stdout(target, &["rev-parse", "--absolute-git-dir"])?;
    let admin = PathBuf::from(admin.trim()).canonicalize().ok()?;
    let allowed = common.canonicalize().ok()?.join("worktrees");
    (admin.starts_with(&allowed) && admin != allowed).then_some(admin)
}
