//! Sync decisions shared by single-file and folder plans.

use std::path::Path;

use kontor_jira::confluence::frontmatter::{
    FrontMatter, body_after_front_matter, md5_hex, split_front_matter,
};
use kontor_jira::confluence::{ConfluenceClient, ConfluencePage};

use super::api::error_text;
use super::parents::{ChainLookup, PlaceHint, find_target_page, lookup_parent_chain};
use super::publish::{check_local_title, publish_title, read_markdown_file};
use super::sync_plan::{Action, Plan};

pub(super) async fn single_plan(
    client: &ConfluenceClient,
    source: &Path,
    space: String,
    parent_path: String,
    force: Option<&str>,
) -> Result<Plan, String> {
    let Some(markdown) = read_markdown_file(source, false)? else {
        return Err(format!(
            "Confluence sync refused: '{}' was skipped",
            source.display()
        ));
    };
    refuse_conflict_markers(source, &markdown)?;
    check_local_title(&markdown, source)?;
    let front = split_front_matter(&markdown).front;
    let page_title = publish_title(&markdown, source);
    let mut notes = Vec::new();
    let mut remote = None;
    let mut chain: Option<ChainLookup> = None;
    if let Some(id) = front
        .confluence_id
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        match client.page_by_id(id).await {
            Ok(page) => remote = Some(page),
            Err(failure) if failure.status == Some(404) => {}
            Err(failure) => {
                return Err(format!("Confluence sync failed: {}", error_text(&failure)));
            }
        }
    }
    if remote.is_none() {
        let target = find_target_page(
            client,
            &space,
            &parent_path,
            &page_title,
            "Confluence sync failed",
            PlaceHint::PublishTo,
        )
        .await?;
        notes.extend(target.notes);
        remote = target.page;
        chain = Some(target.chain);
    }
    if let (Some(front_id), Some(page)) = (
        front
            .confluence_id
            .as_deref()
            .filter(|value| !value.is_empty()),
        remote.as_ref(),
    ) && front_id != page.id
    {
        return Err(format!(
            "Confluence sync refused: '{}' belongs to Confluence page {front_id}, not page {}; not syncing",
            source.display(),
            page.id
        ));
    }
    let action = decide_action(
        client,
        source,
        &markdown,
        &front,
        remote,
        &space,
        force,
        &page_title,
    )
    .await?;
    let actions: Vec<Action> = action.into_iter().collect();
    let has_new = actions
        .iter()
        .any(|action| matches!(action, Action::PushNew { .. }));
    let missing_parents = if has_new && !parent_path.trim().is_empty() {
        let lookup = match chain {
            Some(chain) => chain,
            None => {
                let lookup = lookup_parent_chain(
                    client,
                    &space,
                    &parent_path,
                    "Confluence sync failed",
                    PlaceHint::PublishTo,
                )
                .await?;
                for note in &lookup.notes {
                    if !notes.contains(note) {
                        notes.push(note.clone());
                    }
                }
                lookup
            }
        };
        lookup.missing
    } else {
        Vec::new()
    };
    let already = if actions.is_empty() {
        Some(format!("Already in sync: {page_title}"))
    } else {
        None
    };
    Ok(Plan {
        space,
        parent_path,
        source_is_folder: false,
        missing_parents,
        actions,
        already,
        notes,
    })
}

pub(super) fn refuse_conflict_markers(path: &Path, markdown: &str) -> Result<(), String> {
    if markdown.contains("<<<<<<< LOCAL") {
        return Err(format!(
            "Confluence sync refused: '{}' contains unresolved conflict markers (<<<<<<< LOCAL); resolve them before syncing",
            path.display()
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn decide_action(
    client: &ConfluenceClient,
    local_path: &Path,
    markdown: &str,
    front: &FrontMatter,
    remote: Option<ConfluencePage>,
    space: &str,
    force: Option<&str>,
    local_title: &str,
) -> Result<Option<Action>, String> {
    let Some(remote) = remote else {
        return Ok(Some(Action::PushNew {
            path: local_path.to_path_buf(),
            title: local_title.to_owned(),
        }));
    };
    let full = if remote.version > 0 {
        remote
    } else {
        client
            .page_by_id(&remote.id)
            .await
            .map_err(|failure| format!("Confluence sync failed: {}", error_text(&failure)))?
    };
    let synced_version = front.confluence_version.unwrap_or(0);
    let local_changed = match front.confluence_content_hash.as_deref() {
        Some(stored) => {
            let body = body_after_front_matter(markdown);
            md5_hex(body.trim()) != stored
        }
        None => true,
    };
    let remote_changed = full.version > synced_version;
    let title = full.title.clone();
    if force == Some("local") {
        return Ok(Some(Action::PushUpdate {
            path: local_path.to_path_buf(),
            title,
            page: full,
            forced: true,
        }));
    }
    if force == Some("confluence") {
        return Ok(Some(Action::Pull {
            page: full,
            target: local_path.to_path_buf(),
            title,
            space_key: space.to_owned(),
            forced: true,
        }));
    }
    if local_changed && remote_changed {
        return Ok(Some(Action::Conflict {
            path: local_path.to_path_buf(),
            page: full,
            space_key: space.to_owned(),
        }));
    }
    if remote_changed {
        return Ok(Some(Action::Pull {
            page: full,
            target: local_path.to_path_buf(),
            title,
            space_key: space.to_owned(),
            forced: false,
        }));
    }
    if local_changed {
        return Ok(Some(Action::PushUpdate {
            path: local_path.to_path_buf(),
            title,
            page: full,
            forced: false,
        }));
    }
    Ok(None)
}
