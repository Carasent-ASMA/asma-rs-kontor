//! Bounded, silent Tab completion for Confluence `--to`: spaces, pages and folders.

use std::ffi::OsStr;
use std::time::Duration;

use clap_complete::engine::CompletionCandidate;
use kontor_jira::confluence::{ConfluenceChild, ConfluenceClient};

use crate::async_run::run_future;
use crate::jira::client::{ClientSettings, safe_text};

use super::api::{build_client, load_default_space, looks_like_space_key};
use super::parents::{ParentKind, find_parent_segment};

const COMPLETION_DEADLINE: Duration = Duration::from_millis(1500);
const MAX_RESULTS: usize = 50;

pub(crate) fn space_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let Some(current) = current.to_str().map(str::to_owned) else {
        return Vec::new();
    };
    let config_dir = crate::jira::captured_config_dir();
    let candidates = run_future(async move {
        tokio::time::timeout(
            COMPLETION_DEADLINE,
            complete(config_dir.as_deref(), &current),
        )
        .await
        .ok()
        .flatten()
    });
    candidates
        .unwrap_or_default()
        .into_iter()
        .map(|(value, help)| {
            let value = safe_text(&value);
            let help = safe_text(&help);
            CompletionCandidate::new(value).help(Some(help.into()))
        })
        .collect()
}

async fn complete(config_dir: Option<&str>, current: &str) -> Option<Vec<(String, String)>> {
    let client = build_client(config_dir, ClientSettings::completion()).ok()?;
    let default_space = load_default_space(config_dir).ok()?;
    if current.contains('/') {
        page_candidates(&client, &default_space, current).await
    } else {
        root_candidates(&client, &default_space, current).await
    }
}

async fn root_candidates(
    client: &ConfluenceClient,
    default_space: &str,
    current: &str,
) -> Option<Vec<(String, String)>> {
    let term = current.trim().to_lowercase();
    let (spaces, children) = tokio::join!(
        client.spaces(MAX_RESULTS as u32),
        client.root_children(default_space)
    );
    let mut found = Vec::new();
    if let Ok(spaces) = spaces {
        for space in spaces {
            if term.is_empty()
                || space.key.to_lowercase().contains(&term)
                || space.name.to_lowercase().contains(&term)
            {
                found.push((space.key.clone(), format!("Space: {}", space.name)));
                if found.len() >= MAX_RESULTS {
                    return Some(found);
                }
            }
        }
    }
    if let Ok(children) = children {
        for child in children {
            let title = child.title();
            if term.is_empty() || title.to_lowercase().contains(&term) {
                if found.iter().any(|(value, _)| value == title) {
                    continue;
                }
                let kind = if child.is_folder() { "Folder" } else { "Page" };
                found.push((title.to_owned(), format!("{kind} under {default_space}")));
                if found.len() >= MAX_RESULTS {
                    break;
                }
            }
        }
    }
    Some(found)
}

async fn page_candidates(
    client: &ConfluenceClient,
    default_space: &str,
    current: &str,
) -> Option<Vec<(String, String)>> {
    let trimmed = current.trim();
    let parts: Vec<&str> = trimmed.split('/').collect();
    let first = parts.first().copied().unwrap_or("").trim();
    let (space, segments): (String, Vec<&str>) = if looks_like_space_key(&first.to_uppercase()) {
        let space = first.to_uppercase();
        let rest = parts[1..].to_vec();
        (space, rest)
    } else {
        (default_space.to_owned(), parts.clone())
    };
    let split = segments.len().saturating_sub(1);
    let last = segments.get(split).copied().unwrap_or("").trim();
    let parents = &segments[..split];
    let mut parent: Option<super::parents::ParentRef> = None;
    let mut resolved = space.clone();
    for segment in parents {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let previous = parent.as_ref().map(|found| found.id.as_str());
        let found = find_parent_segment(
            client,
            &space,
            segment,
            previous,
            "Confluence completion failed",
        )
        .await
        .ok()??;
        resolved = format!("{resolved}/{}", found.title);
        parent = Some(found);
    }
    let children = match parent.as_ref() {
        Some(found) => match found.kind {
            ParentKind::Page => client.page_children(&found.id).await.ok()?,
            ParentKind::Folder => client.folder_children(&found.id).await.ok()?,
        },
        None => client.root_children(&space).await.ok()?,
    };
    let term = last.to_lowercase();
    let found = children
        .into_iter()
        .filter(|child| term.is_empty() || child.title().to_lowercase().contains(&term))
        .take(MAX_RESULTS)
        .map(|child| match child {
            ConfluenceChild::Page(page) => (
                format!("{resolved}/{}", page.title),
                format!("Page: {}", page.title),
            ),
            ConfluenceChild::Folder(folder) => (
                format!("{resolved}/{}", folder.title),
                format!("Folder: {}", folder.title),
            ),
        })
        .collect();
    Some(found)
}
