//! Plan execution for `kontor confluence sync`.

use std::path::Path;

use kontor_jira::confluence::frontmatter::{
    body_after_front_matter, filename_to_title, md5_hex, split_front_matter, stamp_head,
};
use kontor_jira::confluence::reverse::storage_to_markdown;
use kontor_jira::confluence::{ConfluenceClient, ConfluencePage, convert::markdown_to_storage};

use crate::jira::common::{success, warn};

use super::api::error_text;
use super::fs_write::write_atomic;
use super::parents::{PlaceHint, ensure_parent_chain, lookup_parent_chain};
use super::progress::Progress;
use super::publish::{read_markdown_file, warn_missing_images};
use super::publish_write::{create_page_verified, update_page_verified};
use super::pull::{FetchedPage, check_existing, check_target_page, render_pulled, write_pulled};
use super::sync::file_name;
use super::sync_plan::{Action, Plan};

pub(super) async fn execute_plan(
    client: &ConfluenceClient,
    plan: &Plan,
    progress: &Progress,
) -> Result<usize, String> {
    let mut total = plan.actions.len();
    let mut done = 0usize;
    let mut conflicts = 0usize;
    let needs_parent = plan
        .actions
        .iter()
        .any(|action| matches!(action, Action::PushNew { .. }));
    let parent_id = if needs_parent && !plan.parent_path.trim().is_empty() {
        let lookup = match lookup_parent_chain(
            client,
            &plan.space,
            &plan.parent_path,
            "Confluence sync failed",
            PlaceHint::PublishTo,
        )
        .await
        {
            Ok(lookup) => lookup,
            Err(problem) => {
                return Err(format!(
                    "{problem}; stopped: {done} action(s) done, {} not done",
                    total - done
                ));
            }
        };
        progress.begin_write();
        let ensured = ensure_parent_chain(
            client,
            &plan.space,
            "Confluence sync failed",
            PlaceHint::PublishTo,
            &lookup,
        )
        .await;
        progress.end_write();
        match ensured {
            Ok(parent) => {
                if !lookup.missing.is_empty() {
                    progress.completed(format!(
                        "created parent page(s) {}",
                        lookup.missing.join(", ")
                    ));
                }
                parent
            }
            Err(problem) => {
                return Err(format!(
                    "{problem}; stopped: {done} action(s) done, {} not done",
                    total - done
                ));
            }
        }
    } else {
        None
    };
    for action in &plan.actions {
        progress.set_current(action_label(action));
        match execute_action(client, plan, action, parent_id.clone(), progress).await {
            Ok(Some(message)) => {
                if message.starts_with("⚠ CONFLICT") {
                    conflicts += 1;
                    warn(&message);
                } else {
                    success(&message);
                }
                done += 1;
                progress.clear_current();
            }
            Ok(None) => {
                progress.clear_current();
                total = total.saturating_sub(1);
            }
            Err(problem) => {
                return Err(format!(
                    "{problem}; stopped: {done} action(s) done, {} not done",
                    total - done
                ));
            }
        }
    }
    if plan.actions.is_empty() {
        success(
            plan.already
                .as_deref()
                .unwrap_or("Already in sync — nothing to do."),
        );
    }
    Ok(conflicts)
}

fn action_label(action: &Action) -> String {
    match action {
        Action::PushNew { path, title } | Action::PushUpdate { path, title, .. } => {
            format!("'{}' → page '{}'", path.display(), title)
        }
        Action::Pull { page, target, .. } => {
            format!("'{}' → page '{}'", target.display(), page.title)
        }
        Action::Conflict { path, .. } => path.display().to_string(),
    }
}

async fn execute_action(
    client: &ConfluenceClient,
    plan: &Plan,
    action: &Action,
    parent_id: Option<String>,
    progress: &Progress,
) -> Result<Option<String>, String> {
    match action {
        Action::PushNew { path, title } => {
            let Some(markdown) = read_local(path, plan.source_is_folder)? else {
                return Ok(None);
            };
            let base = path.parent().unwrap_or_else(|| Path::new("."));
            let converted = markdown_to_storage(&markdown, Some(base))
                .map_err(|problem| format!("Confluence sync failed: {problem}"))?;
            warn_missing_images(path, &converted);
            progress.begin_write();
            let result = create_page_verified(
                client,
                &plan.space,
                title,
                &converted.storage,
                &converted.images,
                parent_id,
            )
            .await;
            progress.end_write();
            let outcome = result?;
            progress.completed(format!("created page '{title}'"));
            stamp_local(path, &markdown, &outcome, &plan.space)?;
            Ok(Some(format!("📤 {}", outcome.message)))
        }
        Action::PushUpdate {
            path,
            page,
            title,
            forced,
        } => {
            let Some(markdown) = read_local(path, plan.source_is_folder)? else {
                return Ok(None);
            };
            let front = split_front_matter(&markdown).front;
            let base = path.parent().unwrap_or_else(|| Path::new("."));
            let converted = markdown_to_storage(&markdown, Some(base))
                .map_err(|problem| format!("Confluence sync failed: {problem}"))?;
            warn_missing_images(path, &converted);
            let guard = if *forced {
                None
            } else {
                front.confluence_version
            };
            progress.begin_write();
            let result = update_page_verified(
                client,
                page,
                title,
                &converted.storage,
                &converted.images,
                guard,
                false,
            )
            .await;
            progress.end_write();
            let outcome = result?;
            progress.completed(format!("updated page '{title}'"));
            stamp_local(path, &markdown, &outcome, &plan.space)?;
            Ok(Some(format!("📤 {}", outcome.message)))
        }
        Action::Pull {
            page,
            target,
            title,
            space_key,
            forced,
        } => {
            let moved = pull_page_for_sync(client, page, target, title, space_key, *forced).await?;
            progress.completed(format!("pulled page '{title}' into {}", target.display()));
            Ok(Some(format!("📥 {moved}")))
        }
        Action::Conflict {
            path,
            page,
            space_key,
        } => {
            let Some(message) =
                conflict_action(client, path, page, space_key, plan.source_is_folder).await?
            else {
                return Ok(None);
            };
            progress.completed(format!("wrote conflict markers to {}", path.display()));
            Ok(Some(message))
        }
    }
}

fn read_local(path: &Path, folder_entry: bool) -> Result<Option<String>, String> {
    let Some(markdown) = read_markdown_file(path, folder_entry)? else {
        return Ok(None);
    };
    if markdown.contains("<<<<<<< LOCAL") {
        return Err(format!(
            "Confluence sync refused: '{}' still contains conflict markers (<<<<<<< LOCAL); resolve them before syncing",
            path.display()
        ));
    }
    Ok(Some(markdown))
}

fn stamp_local(
    path: &Path,
    markdown: &str,
    outcome: &super::publish_write::WriteOutcome,
    space: &str,
) -> Result<(), String> {
    let hash = md5_hex(body_after_front_matter(markdown).trim());
    let stamped = stamp_head(markdown, &outcome.page_id, space, outcome.version, &hash);
    if stamped != markdown {
        write_atomic(path, &stamped).map_err(|problem| {
            format!(
                "page was written ({}) but the local head could not be updated: {problem}",
                outcome.message
            )
        })?;
    }
    Ok(())
}

async fn pull_page_for_sync(
    client: &ConfluenceClient,
    page: &ConfluencePage,
    target: &Path,
    title: &str,
    space_key: &str,
    forced: bool,
) -> Result<String, String> {
    let (full, storage) = client
        .page_storage(&page.id)
        .await
        .map_err(|failure| format!("Confluence sync failed: {}", error_text(&failure)))?;
    let reversed = storage_to_markdown(&storage);
    let fetched = FetchedPage {
        page: full,
        storage,
        space_key: space_key.to_owned(),
        title: title.to_owned(),
    };
    let content = render_pulled(&fetched, &reversed.markdown);
    if forced {
        check_target_page(target, &page.id)?;
    } else {
        check_existing(target, &content, &page.id)?;
    }
    write_pulled(target, &content)?;
    let count = reversed.unknown_macros.len();
    let note = if count > 0 {
        format!(" ({count} macro(s) shown as notes)")
    } else {
        String::new()
    };
    Ok(format!("⬇ Downloaded: {}{note}", target.display()))
}

async fn conflict_action(
    client: &ConfluenceClient,
    path: &Path,
    page: &ConfluencePage,
    space_key: &str,
    folder_entry: bool,
) -> Result<Option<String>, String> {
    let name = file_name(path);
    let local_content = match read_markdown_file(path, folder_entry) {
        Ok(Some(content)) => content,
        Ok(None) => return Ok(None),
        Err(_) => {
            return Err(format!(
                "Confluence sync refused: conflict file '{}' cannot be read; not writing conflict markers",
                path.display()
            ));
        }
    };
    let (_, storage) = client
        .page_storage(&page.id)
        .await
        .map_err(|failure| format!("Confluence sync failed: {}", error_text(&failure)))?;
    let remote_md = storage_to_markdown(&storage).markdown;
    let conflict = conflict_text(path, &local_content, &remote_md, page, space_key);
    write_atomic(path, &conflict).map_err(|problem| {
        format!(
            "Confluence sync refused: conflict markers for '{}' could not be written: {problem}",
            path.display()
        )
    })?;
    Ok(Some(format!(
        "⚠ CONFLICT: '{name}' changed on both sides. See markers in file: edit → resolve → re-sync."
    )))
}

fn conflict_text(
    path: &Path,
    local_content: &str,
    remote_md: &str,
    page: &ConfluencePage,
    space_key: &str,
) -> String {
    let parsed = split_front_matter(local_content);
    let local_title = parsed
        .front
        .title
        .clone()
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| filename_to_title(path));
    let local_body = parsed.body;
    format!(
        "---\ntitle: \"{local_title} (CONFLICT)\"\nconfluence_id: \"{}\"\nconfluence_space: \"{space_key}\"\nconfluence_version: {}\n---\n\n> **⚠️ CONFLICT:** This page was changed on both sides.\n> Edit the content below, remove the conflict markers, and re-run `kontor confluence sync`.\n\n<<<<<<< LOCAL (your changes)\n{}\n=======\n{}\n>>>>>>> CONFLUENCE (version {})\n",
        page.id,
        page.version,
        local_body.trim(),
        remote_md.trim(),
        page.version
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kontor_jira::JiraReadLimits;

    #[test]
    fn conflict_refuses_when_the_local_file_cannot_be_read() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("missing.md");
        let client = ConfluenceClient::with_credentials(
            "http://127.0.0.1:9/wiki",
            "user@example.invalid",
            "token",
            JiraReadLimits::default(),
        )
        .unwrap();
        let page = ConfluencePage {
            id: "100".to_owned(),
            title: "Missing".to_owned(),
            space_key: "SPACE".to_owned(),
            parent_id: None,
            version: 2,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let error = runtime
            .block_on(conflict_action(&client, &path, &page, "SPACE", true))
            .unwrap_err();
        assert!(error.contains("cannot be read"), "{error}");
        assert!(
            !path.exists(),
            "refusal must not create an empty conflict file"
        );
    }
}
