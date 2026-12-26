//! `kontor git sync-check`: compare local HEAD with a remote branch.

use std::path::{Path, PathBuf};
use std::time::Instant;

use clap::ArgMatches;

use crate::output::ExitClass;

use super::checkout::process::{self, display_command, say};
use super::repo;
use super::workspace::{self, Location, first_line, rev_count};

const DEFAULT_REMOTE: &str = "origin";
const DEFAULT_JOBS: u64 = 40;

struct Options {
    scope: Option<String>,
    remote: String,
    branch: Option<String>,
    fetch: bool,
    jobs: u64,
    verbose: bool,
    config_dir: Option<String>,
    project_root: Option<String>,
}

struct CheckResult {
    label: String,
    status: &'static str,
    ahead: Option<usize>,
    behind: Option<usize>,
    message: String,
}

#[allow(clippy::too_many_arguments)]
fn check_repo(
    root: &Path,
    raw_path: &Path,
    label: &str,
    remote: &str,
    branch: &str,
    fetch: bool,
    verbose: bool,
    root_target: bool,
) -> CheckResult {
    let mut validated = None;
    if !root_target {
        match workspace::checked_module_path(root, label) {
            Ok(checked) => match workspace::classify_module(&checked) {
                Location::OwnedSelf => validated = Some(checked),
                Location::Unsafe(reason) => {
                    return CheckResult {
                        label: label.to_owned(),
                        status: "fail",
                        ahead: None,
                        behind: None,
                        message: reason,
                    };
                }
                _ => {
                    return CheckResult {
                        label: label.to_owned(),
                        status: "fail",
                        ahead: None,
                        behind: None,
                        message: "not a standalone git checkout".to_owned(),
                    };
                }
            },
            Err(reason) => {
                return CheckResult {
                    label: label.to_owned(),
                    status: "fail",
                    ahead: None,
                    behind: None,
                    message: reason,
                };
            }
        }
    }
    let path = validated.as_deref().unwrap_or(raw_path);
    if fetch {
        let display = display_command(path, &["fetch", "--prune", remote]);
        if verbose {
            say(display);
        }
        let fetched = process::network_git(path, &["fetch", "--prune", remote], false);
        if !fetched.success() {
            let output = if !fetched.stderr.trim().is_empty() {
                fetched.stderr.clone()
            } else {
                fetched.stdout.clone()
            };
            let reason = first_line(&output);
            return CheckResult {
                label: label.to_owned(),
                status: "fail",
                ahead: None,
                behind: None,
                message: if reason.is_empty() {
                    format!("fetch failed for remote '{remote}'")
                } else {
                    reason
                },
            };
        }
    }
    let ref_name = format!("refs/remotes/{remote}/{branch}");
    let exists = process::read_git(
        path,
        &["show-ref", "--verify", "--quiet", ref_name.as_str()],
        false,
    );
    if !exists.success() {
        return CheckResult {
            label: label.to_owned(),
            status: "fail",
            ahead: None,
            behind: None,
            message: format!("missing {remote}/{branch}"),
        };
    }
    let ahead = rev_count(path, &format!("{ref_name}..HEAD"));
    let behind = rev_count(path, &format!("HEAD..{ref_name}"));
    let (Some(ahead), Some(behind)) = (ahead, behind) else {
        return CheckResult {
            label: label.to_owned(),
            status: "fail",
            ahead: None,
            behind: None,
            message: "failed to compute ahead/behind".to_owned(),
        };
    };
    if ahead == 0 && behind == 0 {
        CheckResult {
            label: label.to_owned(),
            status: "ok",
            ahead: Some(0),
            behind: Some(0),
            message: String::new(),
        }
    } else {
        CheckResult {
            label: label.to_owned(),
            status: "out",
            ahead: Some(ahead),
            behind: Some(behind),
            message: String::new(),
        }
    }
}

type Target = (PathBuf, String, bool);
type Targets = (Vec<Target>, Vec<String>);

fn resolve_targets(
    workspace: &workspace::Workspace,
    scope: Option<&str>,
) -> Result<Targets, ExitClass> {
    let entries = match workspace::load_modules(workspace) {
        Ok(entries) => entries,
        Err(problem) => {
            process::error(problem);
            return Err(ExitClass::Local);
        }
    };
    let mut targets: Vec<Target> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let effective = scope.unwrap_or("");
    if effective.is_empty() || matches!(effective, "all" | "*") {
        for entry in &entries {
            if entry.path == "." {
                continue;
            }
            let raw = workspace.root.join(&entry.path);
            if std::fs::symlink_metadata(&raw).is_err() {
                missing.push(entry.path.clone());
            }
            targets.push((raw, entry.path.clone(), false));
        }
        if targets.is_empty() {
            process::error("No submodules found for sync-check");
            return Err(ExitClass::Unexpected);
        }
    } else if workspace::is_root_scope(effective, &workspace.root_alias) {
        targets.push((workspace.root.clone(), workspace.root_alias.clone(), true));
    } else {
        let registry = workspace::load_registry(workspace);
        let selected = workspace::resolve_scope(effective, &entries, registry.as_ref());
        if selected.is_empty() {
            process::error(format!("Scope not found: {effective}"));
            return Err(ExitClass::Unexpected);
        }
        for entry in selected {
            if entry.path == "." {
                targets.push((workspace.root.clone(), workspace.root_alias.clone(), true));
                continue;
            }
            let raw = workspace.root.join(&entry.path);
            if std::fs::symlink_metadata(&raw).is_ok() {
                targets.push((raw, entry.path, false));
            } else {
                missing.push(entry.path);
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut deduped = Vec::new();
    for (path, label, root_target) in targets {
        let key = if root_target {
            "<root>".to_owned()
        } else {
            label.clone()
        };
        if seen.insert(key) {
            deduped.push((path, label, root_target));
        }
    }
    Ok((deduped, missing))
}

fn say_missing(missing: &[String]) {
    if !missing.is_empty() {
        say(format!(
            "Skipped, folder is missing: {}",
            missing.join(", ")
        ));
    }
}

fn run_checks(
    root: &Path,
    targets: &[(PathBuf, String, bool)],
    options: &Options,
    branch: &str,
) -> Vec<CheckResult> {
    let results = workspace::parallel_map(targets, options.jobs, |_, target| {
        let (path, label, root_target) = target;
        check_repo(
            root,
            path,
            label,
            &options.remote,
            branch,
            options.fetch,
            options.verbose,
            *root_target,
        )
    });
    results.into_iter().flatten().collect()
}

fn execute(options: Options) -> ExitClass {
    process::install_interrupt_handler();
    let started = Instant::now();
    let workspace = match workspace::load_workspace(
        options.config_dir.as_deref(),
        options.project_root.as_deref(),
        super::WorkspaceChange::Read,
    ) {
        Ok(workspace) => workspace,
        Err(problem) => {
            process::error(problem);
            return ExitClass::Local;
        }
    };
    let Some(base_branch) = workspace.settings.base_branch.clone() else {
        process::error("project.forge.base_branch is missing");
        return ExitClass::Local;
    };
    if let Err(problem) = workspace::validate_remote(&options.remote) {
        process::error(problem);
        return ExitClass::Local;
    }
    let branch = options.branch.clone().unwrap_or(base_branch);
    if let Err(problem) = workspace::validate_branch(&branch) {
        process::error(problem);
        return ExitClass::Local;
    }
    let cwd = std::env::current_dir()
        .and_then(|path| path.canonicalize())
        .unwrap_or_else(|_| workspace.root.clone());
    let scope = if options.scope.is_some() {
        options.scope.clone()
    } else {
        let entries = workspace::load_modules(&workspace).unwrap_or_default();
        repo::infer_branch_scope(&workspace.root, &entries, &workspace.root_alias, &cwd)
    };
    let (targets, missing) = match resolve_targets(&workspace, scope.as_deref()) {
        Ok(targets) => targets,
        Err(class) => return class,
    };
    let max_workers = if targets.is_empty() {
        0
    } else {
        options.jobs.max(1).min(targets.len() as u64)
    };
    let results = run_checks(&workspace.root, &targets, &options, &branch);
    if process::interrupted() {
        process::error("Sync check interrupted");
        say_missing(&missing);
        return ExitClass::Code(130);
    }
    say(format!(
        "Sync check: repos={} remote={} branch={} fetch={} jobs={max_workers}",
        targets.len(),
        options.remote,
        branch,
        if options.fetch { "yes" } else { "no" }
    ));
    let mut compared = 0usize;
    let mut out_of_sync = 0usize;
    let mut failures = 0usize;
    for (result, (path, _, _)) in results.iter().zip(targets.iter()) {
        let padded = format!("{:<45}", result.label);
        match result.status {
            "ok" => {
                compared += 1;
                say(format!("✅ {padded} status=sync  ahead=0 behind=0"));
            }
            "out" => {
                compared += 1;
                out_of_sync += 1;
                say(format!(
                    "⚠️  {padded} status=out   ahead={} behind={}",
                    result.ahead.unwrap_or(0),
                    result.behind.unwrap_or(0)
                ));
            }
            _ => {
                failures += 1;
                if options.verbose {
                    say(format!(
                        "❌ {padded} status=error repo={} message={}",
                        path.display(),
                        result.message
                    ));
                } else {
                    say(format!(
                        "❌ {padded} status=error message={}",
                        result.message
                    ));
                }
            }
        }
    }
    if compared == 0 && failures == 0 {
        process::error("No repositories were checked");
        say_missing(&missing);
        return ExitClass::Unexpected;
    }
    let elapsed = started.elapsed().as_secs_f64();
    if out_of_sync > 0 || failures > 0 {
        process::error(format!(
            "Sync check failed: {out_of_sync} out-of-sync, {failures} failed, {compared} compared (remote={}, branch={branch}, took={elapsed:.1}s)",
            options.remote
        ));
        say_missing(&missing);
        return ExitClass::Unexpected;
    }
    say(format!(
        "Sync check passed for {compared} repo(s) (remote={}, branch={branch}, took={elapsed:.1}s)",
        options.remote
    ));
    say_missing(&missing);
    ExitClass::Success
}

pub(crate) fn run(git_matches: &ArgMatches, matches: &ArgMatches) -> ExitClass {
    let options = Options {
        scope: workspace::repo_option(git_matches, matches),
        remote: workspace::option(matches, "remote").unwrap_or_else(|| DEFAULT_REMOTE.to_owned()),
        branch: workspace::option(matches, "branch"),
        fetch: !matches.get_flag("no_fetch"),
        jobs: matches
            .get_one::<u64>("jobs")
            .copied()
            .unwrap_or(DEFAULT_JOBS),
        verbose: matches.get_flag("verbose"),
        config_dir: workspace::option(matches, "config_dir"),
        project_root: workspace::option(matches, "project_root"),
    };
    execute(options)
}
