//! Read-only sync planning: find pages, compare both sides, validate targets.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use kontor_jira::confluence::frontmatter::{
    FrontMatter, filename_to_title, normalize_title, split_front_matter, title_to_filename,
};
use kontor_jira::confluence::{ConfluenceClient, ConfluencePage};

use super::api::{error_text, resolve_destination};
use super::parents::{ParentKind, PlaceHint, lookup_parent_chain, place_error};
use super::publish::{check_local_title, publish_title, read_markdown_file, warn_skipped_link};
use super::pull::check_target_page;
use super::sync_decide::{decide_action, refuse_conflict_markers, single_plan};

pub(super) struct Plan {
    pub(super) space: String,
    pub(super) parent_path: String,
    pub(super) source_is_folder: bool,
    pub(super) missing_parents: Vec<String>,
    pub(super) actions: Vec<Action>,
    pub(super) already: Option<String>,
    pub(super) notes: Vec<String>,
}

pub(super) enum Action {
    PushNew {
        path: PathBuf,
        title: String,
    },
    PushUpdate {
        path: PathBuf,
        page: ConfluencePage,
        title: String,
        forced: bool,
    },
    Pull {
        page: ConfluencePage,
        target: PathBuf,
        title: String,
        space_key: String,
        forced: bool,
    },
    Conflict {
        path: PathBuf,
        page: ConfluencePage,
        space_key: String,
    },
}

struct LocalEntry {
    key: String,
    path: PathBuf,
    markdown: String,
    front: FrontMatter,
    title: String,
}

pub(super) async fn build_plan(
    client: &ConfluenceClient,
    default_space: &str,
    source: &Path,
    destination: &str,
    recursive: bool,
    force: Option<&str>,
) -> Result<Plan, String> {
    let (space, parent_path) = resolve_destination(client, destination, default_space)
        .await
        .map_err(|failure| format!("Confluence sync failed: {}", error_text(&failure)))?;
    if source.is_file() {
        return single_plan(client, source, space, parent_path, force).await;
    }
    if !source.is_dir() {
        return Err(format!("Not a directory: {}", source.display()));
    }
    folder_plan(client, source, space, parent_path, recursive, force).await
}

async fn folder_plan(
    client: &ConfluenceClient,
    source: &Path,
    space: String,
    parent_path: String,
    recursive: bool,
    force: Option<&str>,
) -> Result<Plan, String> {
    let mut files = Vec::new();
    collect_files(source, recursive, &mut files).map_err(|_| {
        format!(
            "Confluence sync failed: cannot read folder {}",
            source.display()
        )
    })?;
    files.sort();
    let mut entries = Vec::new();
    let mut seen_keys: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    let mut seen_titles: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    for file in files {
        let Some(markdown) = read_markdown_file(&file, true)? else {
            continue;
        };
        refuse_conflict_markers(&file, &markdown)?;
        check_local_title(&markdown, &file)?;
        let file_title = filename_to_title(&file);
        let key = normalize_title(&file_title);
        if let Some((other, _)) = seen_keys.get(&key) {
            return Err(format!(
                "Confluence sync refused: '{}' and '{}' have the same title '{}'; rename one of them",
                other.display(),
                file.display(),
                file_title
            ));
        }
        seen_keys.insert(key.clone(), (file.clone(), file_title));
        let front = split_front_matter(&markdown).front;
        let title = publish_title(&markdown, &file);
        let title_key = normalize_title(&title);
        if let Some((other, other_title)) = seen_titles.get(&title_key) {
            return Err(format!(
                "Confluence sync refused: '{}' and '{}' have the same title '{}'; rename one of them",
                other.display(),
                file.display(),
                other_title
            ));
        }
        seen_titles.insert(title_key, (file.clone(), title.clone()));
        entries.push(LocalEntry {
            key,
            path: file,
            markdown,
            front,
            title,
        });
    }
    let lookup_client = lookup_parent_chain(
        client,
        &space,
        &parent_path,
        "Confluence sync failed",
        PlaceHint::PublishTo,
    )
    .await?;
    let root = lookup_client.root.clone();
    let initial_missing = lookup_client.missing;
    let parent_ref = lookup_client.parent;
    let mut notes = lookup_client.notes;
    let remote_pages = if parent_path.trim().is_empty() {
        client
            .root_pages(&space, 200)
            .await
            .map_err(|failure| format!("Confluence sync failed: {}", error_text(&failure)))?
    } else if initial_missing.is_empty() {
        match parent_ref.as_ref() {
            Some(parent) => match parent.kind {
                ParentKind::Page => client
                    .child_pages(&space, Some(&parent.id), 200)
                    .await
                    .map_err(|failure| {
                        format!("Confluence sync failed: {}", error_text(&failure))
                    })?,
                ParentKind::Folder => {
                    client
                        .folder_child_pages(&parent.id)
                        .await
                        .map_err(|failure| {
                            format!("Confluence sync failed: {}", error_text(&failure))
                        })?
                }
            },
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let mut remote_by_id = BTreeMap::new();
    let mut remote_by_title = BTreeMap::new();
    for page in &remote_pages {
        remote_by_id.insert(page.id.clone(), page.clone());
        remote_by_title.insert(normalize_title(&page.title), page.clone());
    }
    let mut actions = Vec::new();
    let mut matched = BTreeSet::new();
    for entry in &entries {
        let mut remote_page = None;
        if let Some(id) = entry
            .front
            .confluence_id
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            if let Some(page) = remote_by_id.get(id) {
                remote_page = Some(page.clone());
            } else {
                match client.page_by_id(id).await {
                    Ok(page) => remote_page = Some(page),
                    Err(failure) if failure.status == Some(404) => {}
                    Err(failure) => {
                        return Err(format!("Confluence sync failed: {}", error_text(&failure)));
                    }
                }
            }
        }
        if remote_page.is_none()
            && entry
                .front
                .confluence_id
                .as_deref()
                .is_none_or(str::is_empty)
        {
            remote_page = remote_by_title
                .get(&normalize_title(&entry.title))
                .or_else(|| remote_by_title.get(&entry.key))
                .cloned();
            if remote_page.is_none() {
                let existing =
                    client
                        .page_by_title(&space, &entry.title)
                        .await
                        .map_err(|failure| {
                            format!("Confluence sync failed: {}", error_text(&failure))
                        })?;
                if let Some(page) = existing {
                    return Err(place_error(
                        client,
                        &space,
                        &root,
                        &page,
                        &entry.title,
                        "Confluence sync failed",
                        PlaceHint::PublishTo,
                        None,
                    )
                    .await);
                }
            }
        }
        if let Some(page) = &remote_page {
            if let Some(front_id) = entry
                .front
                .confluence_id
                .as_deref()
                .filter(|value| !value.is_empty())
                && front_id != page.id
            {
                return Err(format!(
                    "Confluence sync refused: '{}' belongs to Confluence page {front_id}, not page {}; not syncing",
                    entry.path.display(),
                    page.id
                ));
            }
            if entry
                .front
                .confluence_id
                .as_deref()
                .is_none_or(str::is_empty)
                && page.title != entry.title
            {
                let note = format!(
                    "uses the existing page \"{}\" for \"{}\"",
                    page.title, entry.title
                );
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
            matched.insert(page.id.clone());
        }
        let action = decide_action(
            client,
            &entry.path,
            &entry.markdown,
            &entry.front,
            remote_page,
            &space,
            force,
            &entry.title,
        )
        .await?;
        if let Some(action) = action {
            actions.push(action);
        }
    }
    for page in &remote_pages {
        if matched.contains(&page.id) {
            continue;
        }
        actions.push(Action::Pull {
            page: page.clone(),
            target: source.join(format!("{}.md", title_to_filename(&page.title, &page.id))),
            title: page.title.clone(),
            space_key: space.clone(),
            forced: false,
        });
    }
    validate_pull_targets(&actions)?;
    let has_new = actions
        .iter()
        .any(|action| matches!(action, Action::PushNew { .. }));
    let missing_parents = if has_new { initial_missing } else { Vec::new() };
    let already = if actions.is_empty() && missing_parents.is_empty() {
        Some("Already in sync — nothing to do.".to_owned())
    } else {
        None
    };
    Ok(Plan {
        space,
        parent_path,
        source_is_folder: true,
        missing_parents,
        actions,
        already,
        notes,
    })
}

fn validate_pull_targets(actions: &[Action]) -> Result<(), String> {
    let mut owners: BTreeMap<PathBuf, (String, String)> = BTreeMap::new();
    for action in actions {
        if let Action::Pull {
            page,
            target,
            title,
            ..
        } = action
        {
            if let Some((other_id, other_title)) = owners.get(target)
                && other_id != &page.id
            {
                return Err(format!(
                    "Confluence sync refused: pages '{}' and '{}' map to the same local file '{}'; rename one title",
                    other_title,
                    title,
                    target.display()
                ));
            }
            owners.insert(target.clone(), (page.id.clone(), title.clone()));
            check_target_page(target, &page.id)?;
        }
    }
    Ok(())
}

fn collect_files(folder: &Path, recursive: bool, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            warn_skipped_link(&path);
        } else if kind.is_dir() {
            if recursive {
                collect_files(&path, recursive, found)?;
            }
        } else if path.extension().and_then(|value| value.to_str()) == Some("md") {
            found.push(path);
        }
    }
    Ok(())
}
