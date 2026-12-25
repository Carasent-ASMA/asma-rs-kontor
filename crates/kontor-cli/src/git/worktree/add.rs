//! `kontor worktree add <issue> --mod <module>`.

use std::fs;
use std::path::{Path, PathBuf};

use clap::ArgMatches;

use crate::output::ExitClass;

use super::super::base::{self, FetchFailure};
use super::super::checkout::process::{self, display_command, error, say};
use super::super::checkout::{self, selection};
use super::super::{config, jira, name};
use super::{
    check_plain_directory, current_dir, module_root, option, parse_issue, refuse_if_existing_path,
    refuse_superproject, resolve_single_module, verbose, worktrees_root,
};

struct TargetState {
    worktrees_existed: bool,
    parent_existed: bool,
}

pub(super) fn run(matches: &ArgMatches) -> ExitClass {
    process::install_interrupt_handler();
    let raw_issue = option(matches, "issue").unwrap_or_default();
    let raw_mod = option(matches, "mod").unwrap_or_default();
    let dry_run = matches.get_flag("dry_run");
    let verbose = verbose(matches);
    let config_dir = option(matches, "config_dir");
    let project_root = option(matches, "project_root");

    let cwd = match current_dir() {
        Ok(path) => path,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let (settings, branch_config, root) =
        match config::load_branch(config_dir.as_deref()).and_then(|values| {
            let root = super::super::resolve_workspace_root(
                &cwd,
                project_root.as_deref(),
                &values.0.repository_catalog,
            )?;
            Ok((values.0, values.1, root))
        }) {
            Ok((settings, branch_config, root)) => (settings, branch_config, root),
            Err(problem) => {
                error(problem);
                return ExitClass::Local;
            }
        };
    let root_alias = selection::root_alias(&root, &settings);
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
    let entry = match resolve_single_module(&raw_mod, &entries) {
        Ok(entry) => entry,
        Err(class) => return class,
    };
    let canonical = match module_root(&entry, &root) {
        Ok(path) => path,
        Err(class) => return class,
    };
    if !(canonical.join(".git").exists()) {
        error(format!(
            "Module {} is not on disk (no Git checkout found); refusing to create a worktree from it.",
            jira::sanitize(&entry.path)
        ));
        return ExitClass::Unexpected;
    }
    let project_key = match jira::tracker_project_key(&branch_config) {
        Ok(key) => key,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let Some((normalized_key, slug)) = parse_issue(&raw_issue, &project_key) else {
        error(format!(
            "Worktree branch blocked by policy: '{}' is not a Jira key (branch_key_missing)",
            jira::sanitize(&raw_issue)
        ));
        say(format!(
            "Use: kontor worktree add {project_key}-<number> --mod <module>"
        ));
        for line in name::policy_hint_lines(&branch_config) {
            say(line);
        }
        return ExitClass::Unexpected;
    };

    let root_worktrees = worktrees_root(&root);
    let target = root_worktrees.join(&slug).join(entry.repo_name());
    let state = match prepare_target(&root, &target) {
        Ok(state) => state,
        Err(class) => return class,
    };
    if branch_config.branch_types.is_none() {
        error("project.branch.types is missing");
        return ExitClass::Local;
    }
    if process::interrupted() {
        error("Worktree creation interrupted");
        return ExitClass::Code(130);
    }
    let issue = match jira::resolve_issue(&branch_config, &normalized_key, "auto", None, false) {
        Ok(issue) => issue,
        Err(class) => return class,
    };
    if process::interrupted() {
        error("Worktree creation interrupted");
        return ExitClass::Code(130);
    }
    let effective_type = name::resolve_branch_type(
        "auto",
        &issue,
        branch_config.branch_types.as_deref().unwrap_or(&[]),
    );
    let branch_name = match name::build_branch_name(
        &branch_config,
        &effective_type,
        &issue.key,
        &issue.summary,
    ) {
        Ok(branch) => branch,
        Err(problem) => {
            error(format!("Branch creation blocked by policy: {problem}"));
            for line in name::policy_hint_lines(&branch_config) {
                say(line);
            }
            return ExitClass::Unexpected;
        }
    };
    say(format!("Branch name: {branch_name}"));
    say(format!(
        "Jira: {} · {} · {}",
        jira::sanitize(&issue.key),
        jira::sanitize(&issue.issue_type),
        jira::sanitize(&issue.summary)
    ));
    if branch_exists(&canonical, &branch_name, verbose) {
        error(format!("Failed to create worktree for {}", entry.path));
        say(format!(
            "fatal: a branch named '{branch_name}' already exists"
        ));
        return ExitClass::Code(128);
    }
    let Some(base_branch) = settings.base_branch.clone() else {
        error("project.forge.base_branch is missing");
        return ExitClass::Local;
    };
    let source = match base::fetch_base_commit(&canonical, &base_branch, dry_run, verbose) {
        Ok(commit) => commit,
        Err(FetchFailure::Interrupted) => {
            error("Worktree creation interrupted");
            return ExitClass::Code(130);
        }
        Err(FetchFailure::Message(problem)) => {
            error(problem);
            return ExitClass::Unexpected;
        }
    };
    if process::interrupted() {
        error("Worktree creation interrupted");
        return ExitClass::Code(130);
    }
    let target_text = target.to_string_lossy().into_owned();
    let args = [
        "worktree",
        "add",
        target_text.as_str(),
        "-b",
        branch_name.as_str(),
        source.as_str(),
    ];
    if dry_run {
        say(display_command(&canonical, &args));
        say(format!(
            "Dry run: would create worktree {} ({})",
            target.display(),
            branch_name
        ));
        return ExitClass::Success;
    }
    let result = process::write_git(&canonical, &args, verbose);
    let interrupted = process::interrupted();
    let success = result.success() && !interrupted && target.is_dir();
    if success {
        say(format!(
            "Worktree ready: {} ({})",
            target.display(),
            branch_name
        ));
        return ExitClass::Success;
    }
    rollback(
        &canonical,
        &target,
        &root_worktrees,
        &branch_name,
        &source,
        &state,
        verbose,
    );
    if interrupted || result.interrupted {
        error("Worktree creation interrupted");
        return ExitClass::Code(130);
    }
    error(format!("Failed to create worktree for {}", entry.path));
    let detail = result.detail();
    if !detail.is_empty() {
        say(detail);
    }
    let code = if result.code > 0 { result.code } else { 1 };
    ExitClass::Code(checkout::clamp_code(code))
}

fn branch_exists(canonical: &Path, branch: &str, verbose: bool) -> bool {
    let reference = format!("refs/heads/{branch}");
    process::read_git(
        canonical,
        &["show-ref", "--verify", "--quiet", reference.as_str()],
        verbose,
    )
    .success()
}

fn prepare_target(root: &Path, target: &Path) -> Result<TargetState, ExitClass> {
    let root_worktrees = worktrees_root(root);
    if !target.starts_with(&root_worktrees) || target == root_worktrees {
        error(format!(
            "Refusing to create a worktree outside {}: {}",
            super::WORKTREES_DIR_NAME,
            target.display()
        ));
        return Err(ExitClass::Unexpected);
    }
    let worktrees_existed = check_plain_directory(&root_worktrees, true)?;
    let parent = target.parent().ok_or_else(|| {
        error("Worktree target has no parent folder");
        ExitClass::Unexpected
    })?;
    let parent_existed = check_plain_directory(parent, true)?;
    if worktrees_existed && parent_existed {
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
    }
    refuse_if_existing_path(target)?;
    Ok(TargetState {
        worktrees_existed,
        parent_existed,
    })
}

fn rollback(
    canonical: &Path,
    target: &Path,
    root_worktrees: &Path,
    branch: &str,
    source_sha: &str,
    state: &TargetState,
    verbose: bool,
) {
    let target_text = target.to_string_lossy().into_owned();
    let listed =
        super::super::gitcmd::worktree_stdout(canonical, &["worktree", "list", "--porcelain"])
            .unwrap_or_default();
    let registered = listed.lines().any(|line| {
        line.strip_prefix("worktree ")
            .is_some_and(|value| Path::new(value.trim()) == target)
    });
    let admin_dir = registered
        .then(|| created_worktree_admin(canonical, target))
        .flatten();
    if registered {
        let _ = process::write_git(
            canonical,
            &["worktree", "remove", target_text.as_str()],
            verbose,
        );
    }
    if let Ok(meta) = fs::symlink_metadata(target)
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
    let branch_ref = format!("refs/heads/{branch}");
    if let Some(oid) = super::super::gitcmd::worktree_stdout(
        canonical,
        &["rev-parse", "--verify", branch_ref.as_str()],
    )
    .map(|value| value.trim().to_owned())
        && oid == source_sha
    {
        let _ = process::write_git(
            canonical,
            &["update-ref", "-d", branch_ref.as_str(), source_sha],
            verbose,
        );
    }
    if !state.parent_existed
        && let Some(parent) = target.parent()
        && fs::symlink_metadata(parent)
            .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
    {
        let _ = fs::remove_dir(parent);
    }
    if !state.worktrees_existed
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
