//! Read-only detection of commits that exist only in local Git object stores.
//!
//! Ported from the present command's publication rules: module status counts
//! unpublished commits across the canonical store and superproject-worktree
//! module stores; a worktree scope narrows both halves to what that worktree
//! owns and drops commits whose content tree is already reachable from a
//! remote.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::gitcmd::{dir_result, dir_stdout, resolve_git_path, worktree_stdout};

#[derive(Debug, Clone, Default)]
pub(crate) struct PublicationState {
    pub unpushed: BTreeSet<String>,
    pub dangling: BTreeSet<String>,
    pub probe_error: Option<&'static str>,
}

impl PublicationState {
    fn new(unpushed: BTreeSet<String>, dangling: BTreeSet<String>) -> Self {
        Self {
            unpushed,
            dangling,
            probe_error: None,
        }
    }
}

pub(crate) fn collect_module_publication(
    root_worktree_bases: &[PathBuf],
    module_path: &str,
    canonical_common: Option<PathBuf>,
    deep: bool,
) -> PublicationState {
    let mut stores = BTreeSet::new();
    if let Some(common) = canonical_common {
        stores.insert(common);
    }
    for worktree_base in root_worktree_bases {
        let candidate = worktree_base.join("modules").join(module_path);
        if candidate.is_dir() {
            stores.insert(resolve_path(&candidate));
        }
    }
    let mut unpushed = BTreeSet::new();
    let mut dangling = BTreeSet::new();
    for store in stores {
        let state = collect_store_publication(&store, None, deep, false);
        unpushed.extend(state.unpushed);
        dangling.extend(state.dangling);
    }
    let dangling: BTreeSet<_> = dangling.difference(&unpushed).cloned().collect();
    PublicationState::new(unpushed, dangling)
}

fn resolve_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

pub(crate) fn collect_worktree_publication(worktree_path: &Path, deep: bool) -> PublicationState {
    let Some(common) = worktree_stdout(worktree_path, &["rev-parse", "--git-common-dir"])
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return PublicationState {
            probe_error: Some("cannot resolve Git common directory"),
            ..PublicationState::default()
        };
    };
    let Some(head) = worktree_stdout(worktree_path, &["rev-parse", "HEAD"])
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return PublicationState {
            probe_error: Some("cannot resolve target HEAD"),
            ..PublicationState::default()
        };
    };
    let store = resolve_git_path(worktree_path, &common);
    let state = collect_store_publication(&store, Some(std::slice::from_ref(&head)), deep, true);
    if state.probe_error.is_some() {
        return state;
    }
    let state = if state.dangling.is_empty() {
        state
    } else {
        let reflog = head_reflog_commits(worktree_path);
        if reflog.is_empty() {
            return PublicationState {
                unpushed: state.unpushed,
                dangling: state.dangling,
                probe_error: Some("cannot read target HEAD reflog"),
            };
        }
        let owned: BTreeSet<_> = state.dangling.intersection(&reflog).cloned().collect();
        PublicationState::new(state.unpushed, owned)
    };
    filter_tree_published(&store, &head, &state)
}

fn filter_tree_published(store: &Path, head: &str, state: &PublicationState) -> PublicationState {
    let mut candidates: BTreeSet<String> = state.unpushed.clone();
    candidates.extend(state.dangling.iter().cloned());
    if candidates.is_empty() {
        return state.clone();
    }
    let Some(remote_trees) = remote_tree_objects(store, head) else {
        return state.clone();
    };
    if remote_trees.is_empty() {
        return state.clone();
    }
    let mut commit_trees = BTreeMap::new();
    let mut commit_parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for commit in &candidates {
        let Some(tree) = commit_tree_object(store, commit) else {
            return state.clone();
        };
        let Some(parents) = commit_parents_of(store, commit) else {
            return state.clone();
        };
        commit_trees.insert(commit.clone(), tree);
        commit_parents.insert(commit.clone(), parents);
    }
    let mut published = BTreeSet::new();
    for commit in &candidates {
        let Some(tree) = commit_trees.get(commit) else {
            continue;
        };
        if !remote_trees.contains(tree) {
            continue;
        }
        let parents = commit_parents.get(commit).map(Vec::as_slice).unwrap_or(&[]);
        if parents.is_empty() {
            published.insert(commit.clone());
            continue;
        }
        let Some(ancestor_trees) = ancestor_tree_objects(store, parents) else {
            return state.clone();
        };
        if !ancestor_trees.contains(tree) {
            published.insert(commit.clone());
        }
    }
    add_candidate_ancestors(&mut published, &commit_parents, &candidates);
    let unpushed: BTreeSet<_> = state.unpushed.difference(&published).cloned().collect();
    let dangling: BTreeSet<_> = state.dangling.difference(&published).cloned().collect();
    PublicationState {
        unpushed,
        dangling,
        probe_error: state.probe_error,
    }
}

fn add_candidate_ancestors(
    published: &mut BTreeSet<String>,
    parents_by_commit: &BTreeMap<String, Vec<String>>,
    candidates: &BTreeSet<String>,
) {
    let mut pending: Vec<String> = published.iter().cloned().collect();
    while let Some(commit) = pending.pop() {
        if let Some(parents) = parents_by_commit.get(&commit) {
            for parent in parents {
                if candidates.contains(parent) && published.insert(parent.clone()) {
                    pending.push(parent.clone());
                }
            }
        }
    }
}

fn remote_tree_objects(store: &Path, head: &str) -> Option<BTreeSet<String>> {
    let (success, output) = dir_result(
        store,
        &[
            "rev-list",
            "--remotes",
            "--not",
            head,
            "--no-commit-header",
            "--format=%T",
        ],
    );
    success.then(|| {
        output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    })
}

fn commit_tree_object(store: &Path, commit: &str) -> Option<String> {
    let revision = format!("{commit}^{{tree}}");
    let output = dir_stdout(store, &["rev-parse", &revision])?;
    let tree = output.trim();
    (!tree.is_empty()).then(|| tree.to_owned())
}

fn commit_parents_of(store: &Path, commit: &str) -> Option<Vec<String>> {
    let revision = format!("{commit}^@");
    let output = dir_stdout(store, &["rev-parse", &revision])?;
    Some(output.split_whitespace().map(ToOwned::to_owned).collect())
}

fn ancestor_tree_objects(store: &Path, parents: &[String]) -> Option<BTreeSet<String>> {
    if parents.is_empty() {
        return Some(BTreeSet::new());
    }
    let mut args = vec!["rev-list"];
    args.extend(parents.iter().map(String::as_str));
    args.extend(["--no-commit-header", "--format=%T"]);
    let output = dir_stdout(store, &args)?;
    Some(
        output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
    )
}

fn collect_store_publication(
    store: &Path,
    revisions: Option<&[String]>,
    deep: bool,
    fail_closed: bool,
) -> PublicationState {
    let starts: Vec<String> = match revisions {
        None => {
            let mut starts = vec!["--branches".to_owned()];
            starts.extend(store_heads(store));
            starts
        }
        Some(revisions) if !revisions.is_empty() => revisions.to_vec(),
        Some(_) => return PublicationState::default(),
    };
    let mut rev_args = vec!["rev-list"];
    rev_args.extend(starts.iter().map(String::as_str));
    rev_args.extend(["--not", "--remotes"]);
    let (rev_ok, rev_output) = dir_result(store, &rev_args);
    let unpushed: BTreeSet<String> = if rev_ok || fail_closed {
        rev_output
            .split_whitespace()
            .map(ToOwned::to_owned)
            .collect()
    } else {
        BTreeSet::new()
    };
    let mut probe_error = if fail_closed && !rev_ok {
        Some("git rev-list failed")
    } else {
        None
    };
    let mut dangling = BTreeSet::new();
    if deep {
        let (fsck_ok, fsck_output) = dir_result(store, &["fsck", "--unreachable", "--no-reflogs"]);
        if fsck_ok || fail_closed {
            for line in fsck_output.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() == 3
                    && matches!(parts[0], "dangling" | "unreachable")
                    && parts[1] == "commit"
                {
                    dangling.insert(parts[2].to_owned());
                }
            }
        }
        if fail_closed && !fsck_ok {
            probe_error = Some("git fsck failed");
        }
    }
    let dangling: BTreeSet<_> = dangling.difference(&unpushed).cloned().collect();
    PublicationState {
        unpushed,
        dangling,
        probe_error,
    }
}

fn store_heads(store: &Path) -> Vec<String> {
    let output = dir_stdout(store, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    output
        .lines()
        .filter_map(|line| {
            line.strip_prefix("HEAD ")
                .map(|rest| rest.trim().to_owned())
        })
        .collect()
}

fn head_reflog_commits(worktree_path: &Path) -> BTreeSet<String> {
    worktree_stdout(worktree_path, &["reflog", "show", "--format=%H", "HEAD"])
        .map(|output| output.split_whitespace().map(ToOwned::to_owned).collect())
        .unwrap_or_default()
}
