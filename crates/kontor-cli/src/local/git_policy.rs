//! Inspect the selected project's Git rules without granting publication authority.

use std::collections::BTreeSet;
use std::path::Path;

use kontor_core::branch::{
    BranchName, BranchType, ProjectBranchRules, TrackerKey, valid_base_branch,
};
use kontor_core::placement::managed_root;
use kontor_core::publication::title_key;
use kontor_core::pull_request::ForgeRepository;
use kontor_mcp::{Envelope, ToolSpec};
use serde_json::{Value, json};
use serde_yaml_ng::Value as Yaml;

use crate::output::{self, ExitClass};

mod commit;
mod worktree;

pub(super) use worktree::{task::integrate, worktree_add};

/// Read only the selected entry, without any host, credential or realm state.
fn entry(root: &Path) -> Result<Yaml, &'static str> {
    let path = root
        .join("orchestration/orchestration.yml")
        .canonicalize()
        .map_err(|_| "missing orchestration/orchestration.yml")?;
    if !path.starts_with(root) || !path.is_file() {
        return Err("orchestration/orchestration.yml must be a file inside config_dir");
    }
    let bytes = std::fs::read(path).map_err(|_| "unreadable orchestration/orchestration.yml")?;
    let value: Yaml =
        serde_yaml_ng::from_slice(&bytes).map_err(|_| "invalid orchestration YAML")?;
    if value["schema_version"].as_u64() != Some(1) {
        return Err("unsupported orchestration schema_version");
    }
    validate_cli(&value["project"])?;
    Ok(value)
}

fn validate_cli(project: &Yaml) -> Result<(), &'static str> {
    let Some(cli) = project.get("cli") else {
        return Ok(());
    };
    let cli = cli.as_mapping().ok_or("invalid project.cli")?;
    for key in cli.keys() {
        if !matches!(
            key.as_str(),
            Some("command" | "verbs" | "operations" | "alias")
        ) {
            return Err("unknown project.cli field");
        }
    }
    if let Some(alias) = cli.get("alias") {
        let alias = alias.as_str().ok_or("invalid project.cli.alias")?;
        if !super::shell_init::valid_alias(alias) {
            return Err("invalid project.cli.alias");
        }
    }
    Ok(())
}

/// Separate presentation order from the canonical grammar used by publication.
fn rules(project: &Yaml) -> Result<(ProjectBranchRules, Vec<BranchType>), &'static str> {
    let key = project["key"].as_str().ok_or("invalid project.key")?;
    if project["tracker"]["project_key"].as_str() != Some(key) {
        return Err("project.tracker.project_key must match project.key");
    }
    if let Some(pattern) = project["tracker"].get("key_pattern") {
        // The shipped template describes the shape of a key. The selected
        // project is still checked exactly on every branch and subject.
        let valid = match pattern.as_str() {
            Some("^[A-Z][A-Z0-9]{1,9}-[0-9]+$") => (2..=10).contains(&key.len()),
            Some("^<KEY>-[0-9]+$") => true,
            Some(text) => text == format!("^{key}-[0-9]+$"),
            None => false,
        };
        if !valid {
            return Err("project.tracker.key_pattern must match project.key");
        }
    }
    let mut branch = project["branch"].clone();
    let fields = branch.as_mapping_mut().ok_or("invalid project.branch")?;
    if fields.insert("project_key".into(), key.into()).is_some() {
        return Err("unexpected project.branch.project_key");
    }
    let order = fields.remove("display_order");
    let rules: ProjectBranchRules =
        serde_yaml_ng::from_value(branch).map_err(|_| "invalid project.branch")?;
    rules.validate()?;
    let display_order = match order {
        None => rules.types.clone(),
        Some(value) => {
            let order: Vec<BranchType> = serde_yaml_ng::from_value(value)
                .map_err(|_| "invalid project.branch.display_order")?;
            if order.len() != rules.types.len()
                || !rules.types.iter().all(|kind| order.contains(kind))
            {
                return Err(
                    "project.branch.display_order must be a permutation of project.branch.types",
                );
            }
            order
        }
    };
    Ok((rules, display_order))
}

fn subject_key(
    subject: &str,
    project: &str,
    settings: Option<&commit::Settings>,
) -> Result<Option<TrackerKey>, &'static str> {
    if subject.chars().any(char::is_control) {
        return Err("invalid commit_subject");
    }
    let (head, summary) = subject.split_once(' ').ok_or("invalid commit_subject")?;
    let key = if let Some(prefix) = head.strip_suffix(':') {
        settings
            .ok_or("pr_title_key_missing")?
            .conventional(prefix)?;
        // A conventional summary starts after ": ", even when it begins
        // with a ticket. Its initial is the ticket's first letter.
        title_key(summary)
    } else {
        Some(title_key(subject).ok_or("pr_title_key_missing")?)
    };
    if summary.is_empty() || summary.starts_with(char::is_whitespace) {
        return Err("invalid commit_subject");
    }
    if key
        .as_ref()
        .is_some_and(|key| key.as_str().split_once('-').map(|(prefix, _)| prefix) != Some(project))
    {
        return Err("commit_subject_project_mismatch");
    }
    if let Some(settings) = settings {
        settings.check(subject, summary)?;
    }
    Ok(key)
}

/// A checkout shorthand comes only from a declared root, never the caller's cwd.
fn root_alias(project: &Yaml) -> Result<Option<&str>, &'static str> {
    let repositories = project["forge"]["repositories"]
        .as_sequence()
        .filter(|items| !items.is_empty())
        .ok_or("invalid project.forge.repositories")?;
    let mut allowed = BTreeSet::new();
    for name in repositories {
        let name = name.as_str().ok_or("invalid project.forge.repositories")?;
        if ForgeRepository::parse(name).is_err() || !allowed.insert(name) {
            return Err("invalid project.forge.repositories");
        }
    }
    let roots = project["resource_roots"]
        .as_mapping()
        .filter(|entries| !entries.is_empty())
        .ok_or("invalid project.resource_roots")?;
    if !roots
        .values()
        .all(|value| value.as_str().is_some_and(|name| allowed.contains(name)))
    {
        return Err("unlisted project.resource_roots");
    }
    let Some(root) = roots
        .get("modules")
        .or_else(|| roots.get("project"))
        .or_else(|| (roots.len() == 1).then(|| roots.values().next()).flatten())
    else {
        // A multi-root project may have no distinguished checkout.
        return Ok(None);
    };
    let (_, name) = root
        .as_str()
        .and_then(|name| name.split_once('/'))
        .ok_or("invalid root alias")?;
    let alias = name.strip_suffix(".git").unwrap_or(name);
    if matches!(alias, "root" | "all")
        || !alias
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err("invalid root alias");
    }
    Ok(Some(alias))
}

fn check_runs(project: &Yaml) -> Result<Vec<&str>, &'static str> {
    let checks = project["check_runs"]
        .as_sequence()
        .filter(|items| !items.is_empty())
        .ok_or("invalid project.check_runs")?;
    let mut result = Vec::new();
    for item in checks {
        let check = item
            .as_str()
            .filter(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
            .ok_or("invalid project.check_runs")?;
        if result.contains(&check) {
            return Err("duplicate project.check_runs");
        }
        result.push(check);
    }
    Ok(result)
}

/// The public preview omits the raw catalog URL and project settings.
struct Selection {
    body: Value,
    project: Yaml,
    module_url: Option<String>,
}

fn inspect(arguments: &Value) -> Result<Selection, &'static str> {
    let directory = arguments["config_dir"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("missing config_dir")?;
    let directory = Path::new(directory)
        .canonicalize()
        .map_err(|_| "invalid config_dir")?;
    let config = entry(&directory)?;
    let git = commit::load(&directory)?;
    let project = &config["project"];
    let (rules, display_order) = rules(project)?;
    let base = project["forge"]["base_branch"]
        .as_str()
        .filter(|name| *name != "HEAD" && valid_base_branch(name))
        .ok_or("invalid project.forge.base_branch")?;
    let protected = BTreeSet::from([base, "main", "master"]);
    let layout = project["worktree_layout"]
        .as_str()
        .ok_or("invalid project.worktree_layout")?;
    let root = managed_root(layout)?;
    let alias = root_alias(project)?;
    let checks = check_runs(project)?;
    let prefixes: Vec<_> = rules.types.iter().map(|kind| format!("{kind}/")).collect();
    let branch = arguments["branch"]
        .as_str()
        .map(|text| {
            if protected.contains(text) {
                return Err("protected_branch");
            }
            let branch = BranchName::parse(text).map_err(|reason| reason.rule())?;
            rules
                .ensure_branch(&branch)
                .map_err(|reason| reason.rule())?;
            Ok(branch)
        })
        .transpose()?;
    let subject = arguments["commit_subject"].as_str();
    let commit = subject
        .map(|text| subject_key(text, &rules.project_key, git.as_ref()))
        .transpose()?
        .flatten();
    let branch_key = branch.as_ref().and_then(BranchName::key);
    if subject.is_some() && branch_key.is_some() && branch_key != commit.as_ref() {
        return Err("pr_title_key_mismatch");
    }
    let body = json!({
        "git": git,
        "project_key": rules.project_key,
        "key_prefix": format!("{}-", rules.project_key),
        "repository_root_alias": alias,
        "worktree_layout": layout,
        "worktree_root": root,
        "check_runs": checks,
        "branch_prefixes": prefixes,
        "base_branch": base,
        "protected_branches": protected,
        "branch_types": rules.types,
        "display_order": display_order,
        "pattern": rules.pattern,
        "commit_pattern": rules.commit_pattern,
        "branch_key": branch_key.map(TrackerKey::as_str),
        "commit_key": commit.as_ref().map(TrackerKey::as_str),
        "publication_authority": false,
    });
    let (body, module_url) = super::git_setup::extend(arguments, &rules, body)?;
    if let Some(preview) = body["preview"]["commit_subject"].as_str() {
        subject_key(preview, &rules.project_key, git.as_ref())?;
    }
    Ok(Selection {
        body,
        project: project.clone(),
        module_url,
    })
}

/// Return a policy snapshot or a local refusal, never raw YAML or proposed text.
pub(super) fn run(tool: &'static ToolSpec, arguments: &Value) -> ExitClass {
    match inspect(arguments) {
        Ok(Selection { body, .. }) => output::emit(&Envelope {
            tool: tool.name.to_owned(),
            status: 200,
            body,
        }),
        Err(rule) => output::emit_local(
            tool.name,
            "invalid_request",
            rule,
            "check the selected project's Git settings, branch and commit subject",
        ),
    }
}
