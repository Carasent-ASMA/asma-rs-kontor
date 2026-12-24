//! Workspace status collection across declared repositories.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::catalog::RepoEntry;
use super::gitcmd::{resolve_git_path, worktree_stdout};
use super::publication::{
    PublicationState, collect_module_publication, collect_worktree_publication,
};
use super::scope;

/// The maximum number of Git processes one status refresh may have in flight.
pub(crate) const MAX_GIT_WORKERS: usize = 8;

#[derive(Debug, Clone)]
pub(crate) struct RepoStatus {
    pub path: String,
    pub branch: String,
    pub modified: usize,
    pub untracked: usize,
    pub deleted: usize,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<String>,
    pub missing: bool,
    pub unpushed: usize,
    pub dangling: usize,
}

impl RepoStatus {
    fn empty(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            branch: "HEAD".to_owned(),
            modified: 0,
            untracked: 0,
            deleted: 0,
            ahead: 0,
            behind: 0,
            files: Vec::new(),
            missing: false,
            unpushed: 0,
            dangling: 0,
        }
    }

    fn missing(path: &str) -> Self {
        Self {
            missing: true,
            ..Self::empty(path)
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.missing || self.modified > 0 || self.untracked > 0 || self.deleted > 0
    }

    pub(crate) fn actionable(&self) -> bool {
        self.dirty() || self.unpushed > 0 || self.dangling > 0
    }
}

pub(crate) struct CollectContext {
    pub root: PathBuf,
    pub root_alias: String,
    pub worktree_root: String,
    root_common: Option<PathBuf>,
    root_worktree_bases: Vec<PathBuf>,
}

impl CollectContext {
    pub(crate) fn new(root: PathBuf, root_alias: String, worktree_root: String) -> Self {
        let root_common = worktree_stdout(&root, &["rev-parse", "--git-common-dir"])
            .map(|output| resolve_git_path(&root, output.trim()));
        let root_worktree_bases = root_common
            .as_ref()
            .and_then(|common| std::fs::read_dir(common.join("worktrees")).ok())
            .map(|read| read.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        Self {
            root,
            root_alias,
            worktree_root,
            root_common,
            root_worktree_bases,
        }
    }
}

pub(crate) enum CollectFailure {
    ScopeNotFound(String),
}

pub(crate) fn collect_for_scope(
    context: &CollectContext,
    entries: &[RepoEntry],
    scope: Option<&str>,
    deep: bool,
) -> Result<Vec<RepoStatus>, CollectFailure> {
    let mut worktree_scope = false;
    let (selected, include_root) = match scope {
        None => (entries.to_vec(), true),
        Some(scope) if is_root_scope(scope, &context.root_alias) => (entries.to_vec(), true),
        Some(scope) => {
            let resolved = scope::resolve(scope, entries);
            if resolved.is_empty() {
                let Some(entry) =
                    scope::worktree_entry(&context.root, &context.worktree_root, scope)
                else {
                    return Err(CollectFailure::ScopeNotFound(scope.to_owned()));
                };
                worktree_scope = true;
                (vec![entry], false)
            } else {
                (resolved, false)
            }
        }
    };

    let mut statuses = collect_entries(context, &selected, deep, worktree_scope);
    if include_root {
        statuses.push(collect_root_status(context, deep));
    }
    Ok(statuses)
}

fn is_root_scope(scope: &str, root_alias: &str) -> bool {
    scope == root_alias || matches!(scope, "root" | ".")
}

fn collect_entries(
    context: &CollectContext,
    selected: &[RepoEntry],
    deep: bool,
    worktree_scope: bool,
) -> Vec<RepoStatus> {
    let count = selected.len();
    if count == 0 {
        return Vec::new();
    }
    let workers = count.min(MAX_GIT_WORKERS);
    let next = AtomicUsize::new(0);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let sender = sender.clone();
            let next = &next;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        break;
                    }
                    let status = collect_status(context, &selected[index], deep, worktree_scope);
                    if sender.send((index, status)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
    });
    let mut slots: Vec<Option<Option<RepoStatus>>> = (0..count).map(|_| None).collect();
    for (index, status) in receiver {
        slots[index] = Some(status);
    }
    slots
        .into_iter()
        .filter_map(|slot| slot.flatten())
        .collect()
}

fn collect_status(
    context: &CollectContext,
    entry: &RepoEntry,
    deep: bool,
    worktree_scope: bool,
) -> Option<RepoStatus> {
    let repo_path = context.root.join(&entry.path);
    if !repo_path.exists() {
        return Some(RepoStatus::missing(&entry.path));
    }
    let Some(rev) = worktree_stdout(
        &repo_path,
        &["rev-parse", "--show-toplevel", "--git-common-dir"],
    ) else {
        return Some(RepoStatus::missing(&entry.path));
    };
    let mut lines = rev.lines();
    let Some(top) = lines
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Some(RepoStatus::missing(&entry.path));
    };
    let common = lines
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| resolve_git_path(&repo_path, value));
    let Ok(actual) = Path::new(top).canonicalize() else {
        return Some(RepoStatus::missing(&entry.path));
    };
    let Ok(expected) = repo_path.canonicalize() else {
        return Some(RepoStatus::missing(&entry.path));
    };
    if actual != expected {
        return if actual == context.root {
            Some(RepoStatus::missing(&entry.path))
        } else {
            None
        };
    }
    let Some(porcelain) = worktree_stdout(&repo_path, &["status", "--porcelain=v1", "-b"]) else {
        return Some(RepoStatus::missing(&entry.path));
    };
    let mut status = parse_porcelain(&entry.path, &porcelain);
    let publication = if worktree_scope {
        collect_worktree_publication(&repo_path, deep)
    } else {
        collect_module_publication(&context.root_worktree_bases, &entry.path, common, deep)
    };
    apply_publication(&mut status, &publication);
    Some(status)
}

fn collect_root_status(context: &CollectContext, deep: bool) -> RepoStatus {
    let Some(porcelain) = worktree_stdout(
        &context.root,
        &["status", "--porcelain=v1", "-b", "--ignore-submodules=all"],
    ) else {
        return RepoStatus::missing(".");
    };
    let mut status = parse_porcelain(".", &porcelain);
    let publication = collect_module_publication(
        &context.root_worktree_bases,
        ".",
        context.root_common.clone(),
        deep,
    );
    apply_publication(&mut status, &publication);
    status
}

fn apply_publication(status: &mut RepoStatus, publication: &PublicationState) {
    status.unpushed = publication.unpushed.len();
    status.dangling = publication.dangling.len();
}

pub(crate) fn parse_porcelain(path: &str, output: &str) -> RepoStatus {
    let mut status = RepoStatus::empty(path);
    for line in output.lines() {
        if let Some(header) = line.strip_prefix("##") {
            let header = header.trim();
            status.branch = if header.starts_with("HEAD ") {
                "HEAD".to_owned()
            } else {
                header
                    .split_once("...")
                    .map_or(header, |(before, _)| before)
                    .to_owned()
            };
            status.ahead = header_count(header, "ahead");
            status.behind = header_count(header, "behind");
            continue;
        }
        if line.chars().count() < 3 {
            continue;
        }
        let state: String = line.chars().take(2).collect();
        if state == "??" {
            status.untracked += 1;
        } else if state.contains('D') {
            status.deleted += 1;
        } else {
            status.modified += 1;
        }
        status.files.push(line.to_owned());
    }
    status
}

fn header_count(header: &str, label: &str) -> usize {
    let marker = format!("{label} ");
    let Some((_, rest)) = header.split_once(&marker) else {
        return 0;
    };
    let before_comma = rest.split_once(',').map_or(rest, |(before, _)| before);
    let token = before_comma
        .split_once(']')
        .map_or(before_comma, |(before, _)| before);
    token.parse::<usize>().unwrap_or(0)
}
