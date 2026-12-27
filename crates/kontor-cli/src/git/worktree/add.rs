//! `kontor worktree add <issue> --mod <module>`.

use std::path::Path;

use clap::ArgMatches;

use crate::output::ExitClass;

use super::super::base::{self, FetchFailure};
use super::super::checkout::process::{self, RunResult, display_command, error, say};
use super::super::checkout::{self, selection};
use super::super::{config, jira, name};
use super::add_cleanup::{
    Created, TargetOwner, claim_target, refuse_existing_record, rollback, target_owner,
};
use super::{
    check_plain_directory, module_root, option, parse_issue, refuse_if_existing_path,
    refuse_superproject, resolve_single_module, verbose, worktrees_root,
};

pub(super) fn run(matches: &ArgMatches) -> ExitClass {
    process::install_interrupt_handler();
    let raw_issue = option(matches, "issue").unwrap_or_default();
    let raw_mod = option(matches, "mod").unwrap_or_default();
    let dry_run = matches.get_flag("dry_run");
    let verbose = verbose(matches);
    let config_dir = option(matches, "config_dir");
    let project_root = option(matches, "project_root");

    let cwd = match super::super::repo::current_dir() {
        Ok(path) => path,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let (settings, branch_config, root) = match crate::selection::selected_config(
        config_dir.as_deref().map(Path::new),
    )
    .and_then(|selected| {
        let (settings, branch) = config::load_branch_from_root(&selected.root)?;
        let root = super::super::resolve_workspace_root(
            &cwd,
            project_root.as_deref(),
            &selected.root,
            &settings.repository_catalog,
            super::super::WorkspaceChange::Change(Some(raw_mod.as_str())),
        )?;
        Ok((settings, branch, root))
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
            jira::safe_text(&entry.path)
        ));
        return ExitClass::Unexpected;
    }
    let project_key = match jira::tracker_project_key_for_branch(&branch_config) {
        Ok(key) => key,
        Err(problem) => {
            error(problem);
            return ExitClass::Local;
        }
    };
    let Some((normalized_key, slug)) = parse_issue(&raw_issue, &project_key) else {
        error(format!(
            "Worktree branch blocked by policy: '{}' is not a Jira key (branch_key_missing)",
            jira::safe_text(&raw_issue)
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
    if let Err(class) = prepare_target(&root, &target) {
        return class;
    }
    if let Err(class) = refuse_existing_record(&canonical, &target, verbose) {
        return class;
    }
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
        jira::safe_text(&issue.key),
        jira::safe_text(&issue.issue_type),
        jira::safe_text(&issue.summary)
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
    let source =
        match base::fetch_base_commit(&canonical, &base_branch, dry_run, verbose, "worktree") {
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
    let branch_args = [
        "branch",
        "--no-track",
        branch_name.as_str(),
        source.as_str(),
    ];
    let add_args = [
        "worktree",
        "add",
        target_text.as_str(),
        branch_name.as_str(),
    ];
    if dry_run {
        say(display_command(&canonical, &branch_args));
        say(display_command(&canonical, &add_args));
        say(format!(
            "Dry run: would create worktree {} ({})",
            target.display(),
            branch_name
        ));
        return ExitClass::Success;
    }

    let mut created = Created::default();
    let branch_result = process::write_git(&canonical, &branch_args, verbose);
    created.branch = branch_result.success();
    if !created.branch {
        if process::interrupted() {
            error("Worktree creation interrupted");
            return ExitClass::Code(130);
        }
        return creation_failure(&entry.path, &branch_result);
    }
    if process::interrupted() {
        rollback(
            &canonical,
            &target,
            &root_worktrees,
            &branch_name,
            &source,
            &created,
            verbose,
        );
        error("Worktree creation interrupted");
        return ExitClass::Code(130);
    }
    if let Err(class) = claim_target(&root, &target, &mut created) {
        rollback(
            &canonical,
            &target,
            &root_worktrees,
            &branch_name,
            &source,
            &created,
            verbose,
        );
        return class;
    }
    if process::interrupted() {
        rollback(
            &canonical,
            &target,
            &root_worktrees,
            &branch_name,
            &source,
            &created,
            verbose,
        );
        error("Worktree creation interrupted");
        return ExitClass::Code(130);
    }
    let result = process::write_git(&canonical, &add_args, verbose);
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
    if result.success() {
        created.worktree = true;
    } else {
        match target_owner(&canonical, &target, &branch_name) {
            TargetOwner::Ours => created.worktree = true,
            TargetOwner::Foreign | TargetOwner::Unknown => created.folder = false,
            TargetOwner::Absent => {}
        }
    }
    rollback(
        &canonical,
        &target,
        &root_worktrees,
        &branch_name,
        &source,
        &created,
        verbose,
    );
    if interrupted || result.interrupted {
        error("Worktree creation interrupted");
        return ExitClass::Code(130);
    }
    creation_failure(&entry.path, &result)
}

fn creation_failure(entry_path: &str, result: &RunResult) -> ExitClass {
    error(format!("Failed to create worktree for {entry_path}"));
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

fn prepare_target(root: &Path, target: &Path) -> Result<(), ExitClass> {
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
    Ok(())
}
