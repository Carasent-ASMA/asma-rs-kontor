//! Cross-check explicitly selected Git inputs. The project folder can be an
//! immutable snapshot on another volume, so never guess an adjacent catalog.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;

use kontor_core::branch::{
    BranchName, BranchType, ProjectBranchRules, TrackerKey, valid_base_branch,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Catalog {
    version: u32,
    #[serde(default)]
    defaults: Defaults,
    modules: Vec<Module>,
}

#[derive(Default, Deserialize)]
struct Defaults {
    branch: Option<String>,
}

#[derive(Deserialize)]
struct Module {
    path: String,
    url: String,
    branch: Option<String>,
}

#[derive(Serialize)]
struct Checkout {
    #[serde(skip)]
    url: String,
    checkout_name: String,
    path: String,
    base_branch: String,
}

fn input(path: &str) -> Result<Vec<u8>, &'static str> {
    const MAX: u64 = 4 * 1024 * 1024;
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= MAX) {
        return Err("expected a regular Git settings file up to 4 MiB");
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX + 1).read_to_end(&mut bytes))
        .map_err(|_| "unreadable Git settings")?;
    if bytes.len() as u64 > MAX {
        return Err("oversized Git settings");
    }
    Ok(bytes)
}

fn safe_part(text: &str) -> bool {
    !matches!(text, "" | "." | "..")
        && !text.eq_ignore_ascii_case(".git")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn catalog(
    path: &str,
    base: &str,
    root: Option<&str>,
) -> Result<BTreeMap<String, Checkout>, &'static str> {
    let catalog: Catalog =
        serde_yaml_ng::from_slice(&input(path)?).map_err(|_| "invalid module catalog")?;
    if catalog.version != 1 {
        return Err("unsupported catalog version");
    }
    let default = catalog.defaults.branch.unwrap_or_else(|| base.to_owned());
    if default == "HEAD" || !valid_base_branch(&default) {
        return Err("invalid catalog default branch");
    }

    let mut aliases = BTreeSet::from([
        root.unwrap_or_default().to_ascii_lowercase(),
        "all".into(),
        "root".into(),
    ]);
    let mut names = aliases.clone();
    let mut result = BTreeMap::new();
    for module in catalog.modules {
        let (_, repo) = module
            .url
            .rsplit_once('/')
            .ok_or("missing catalog repository alias")?;
        let alias = repo.strip_suffix(".git").unwrap_or(repo);
        if !safe_part(alias)
            || !alias
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            || !aliases.insert(alias.to_ascii_lowercase())
        {
            return Err("unsafe or ambiguous repository alias");
        }
        // A remote alias identifies the repository. Its checkout directory
        // supplies the worktree leaf, even when a project has renamed it.
        let checkout = module
            .path
            .rsplit('/')
            .next()
            .ok_or("invalid module path")?;
        if !module.path.split('/').all(safe_part) || !names.insert(checkout.to_ascii_lowercase()) {
            return Err("unsafe or ambiguous module path");
        }
        let branch = module.branch.unwrap_or_else(|| default.clone());
        if !valid_base_branch(&branch) || branch == "HEAD" {
            return Err("invalid module base branch");
        }
        result.insert(
            alias.to_owned(),
            Checkout {
                url: module.url,
                checkout_name: checkout.to_owned(),
                path: module.path,
                base_branch: branch,
            },
        );
    }
    Ok(result)
}

pub(super) fn extend(
    args: &Value,
    rules: &ProjectBranchRules,
    mut body: Value,
) -> Result<(Value, Option<String>), &'static str> {
    if let Some(path) = args["publication_policy"].as_str() {
        let ci: Value = serde_json::from_slice(&input(path)?).map_err(|_| "invalid CI policy")?;
        if ci["schema_version"] != 1
            || ci["project_key"] != rules.project_key
            || ci["default_branch"] != body["base_branch"]
            || ci["branch_types"] != body["branch_types"]
        {
            return Err("CI publication policy differs from selected project");
        }
        body["publication_policy_matches"] = true.into();
    }
    let mut selected_url = None;
    if let Some(path) = args["catalog"].as_str() {
        let modules = catalog(
            path,
            body["base_branch"].as_str().ok_or("missing base")?,
            body["repository_root_alias"].as_str(),
        )?;
        body["modules"] = json!(modules);
        selected_url = args["module"]
            .as_str()
            .and_then(|n| modules.get(n))
            .map(|m| m.url.clone());
    }
    if ["ticket", "summary", "branch_type", "module"]
        .iter()
        .any(|field| !args[*field].is_null())
    {
        body["preview"] = preview(args, rules, &body)?;
    }
    Ok((body, selected_url))
}

fn preview(args: &Value, rules: &ProjectBranchRules, body: &Value) -> Result<Value, &'static str> {
    if !args["branch"].is_null() || !args["commit_subject"].is_null() {
        return Err("supply existing names or generate a preview separately");
    }
    let ticket = TrackerKey::parse(args["ticket"].as_str().ok_or("missing ticket")?)
        .map_err(|r| r.rule())?;
    let (branch, subject) = if let Some(text) = args["target_branch"].as_str() {
        // An existing task branch is already named. Never synthesize a
        // checkpoint subject or truncate a slug to make it match the ticket.
        let branch = BranchName::parse(text).map_err(|r| r.rule())?;
        if branch.key() != Some(&ticket) || branch.branch_type() == BranchType::Releases {
            return Err("task_branch_mismatch");
        }
        (branch, None)
    } else {
        let kind = BranchType::parse(args["branch_type"].as_str().ok_or("missing branch_type")?)
            .map_err(|_| "invalid branch_type")?;
        let summary = args["summary"]
            .as_str()
            .filter(|s| !s.is_empty() && s.trim() == *s && !s.chars().any(char::is_control))
            .ok_or("invalid summary")?;
        (
            BranchName::derive(kind, &ticket, summary),
            Some(format!("{ticket} {summary}")),
        )
    };
    rules.ensure_branch(&branch).map_err(|r| r.rule())?;
    let root = body["repository_root_alias"].as_str();
    let name = args["module"].as_str().or(root).ok_or("select a module")?;
    let (base, checkout) = if Some(name) == root {
        (&body["base_branch"], name)
    } else {
        let item = &body["modules"][name];
        (
            &item["base_branch"],
            item["checkout_name"]
                .as_str()
                .ok_or("unknown module in selected catalog")?,
        )
    };
    if base == branch.as_str() || body["base_branch"] == branch.as_str() {
        return Err("protected_branch");
    }
    let mut key = ticket.as_str().to_ascii_lowercase();
    if let Some(placement) = args["key_slug"].as_str() {
        if !placement.strip_prefix(&format!("{key}-")).is_some_and(|s| {
            s.split('-').all(|p| {
                !p.is_empty()
                    && p.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
        }) {
            return Err("invalid_task_placement");
        }
        key = placement.to_owned();
    }
    let worktree = body["worktree_layout"]
        .as_str()
        .ok_or("missing worktree layout")?
        .replace("<key-slug>", &key)
        .replace("<module>", checkout);
    Ok(json!({"branch":branch.as_str(),"commit_subject":subject,
        "base_branch":base,"worktree":worktree,"module":name,"tracker_verified":false}))
}
