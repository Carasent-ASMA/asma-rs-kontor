//! Verified write, attachment and read-back helpers for publish.

use std::path::PathBuf;

use kontor_jira::confluence::{ConfluenceClient, ConfluencePage, visible_text};

use crate::jira::common::{create_answer_is_unclear, update_answer_is_unclear};

use super::api::error_text;

pub(crate) struct WriteOutcome {
    pub page_id: String,
    pub version: u32,
    pub message: String,
}

pub(crate) async fn create_page_verified(
    client: &ConfluenceClient,
    space_key: &str,
    title: &str,
    storage: &str,
    images: &[PathBuf],
    parent_id: Option<String>,
) -> Result<WriteOutcome, String> {
    let created = match client
        .create_page(space_key, title, storage, parent_id.as_deref())
        .await
    {
        Ok(page) => page,
        Err(failure) if create_answer_is_unclear(&failure) => {
            return Err(format!(
                "Confluence publish failed: {}; the page '{title}' may exist and the create was not sent again",
                error_text(&failure)
            ));
        }
        Err(failure) => {
            return Err(format!(
                "Confluence publish failed: {} (creating '{title}')",
                error_text(&failure)
            ));
        }
    };
    upload_images(client, &created.id, images).await?;
    let observed = verify_written(client, &created.id, title, storage, 1, false).await?;
    Ok(WriteOutcome {
        page_id: created.id,
        version: observed.version,
        message: format!(
            "Created: {} (version {}){}",
            client.page_url(&observed.id),
            observed.version,
            attachment_note(images)
        ),
    })
}

/// Update one page (with the version guard when present), read it back.
pub(crate) async fn update_page_verified(
    client: &ConfluenceClient,
    page: &ConfluencePage,
    title: &str,
    storage: &str,
    images: &[PathBuf],
    guard_version: Option<u32>,
    announce_history: bool,
) -> Result<WriteOutcome, String> {
    if let Some(expected) = guard_version
        && page.version != expected
    {
        return Err(format!(
            "Confluence publish refused: page '{title}' is at version {}, not the expected confluence_version {expected}; the file was not published",
            page.version
        ));
    }
    let replaced = page.version;
    let result = client.update_page(&page.id, title, storage, replaced).await;
    match result {
        Ok(_) => {}
        Err(failure) if failure.status == Some(409) => {
            return Err(format!(
                "Confluence publish refused: somebody changed the page in the meantime ('{title}', HTTP 409); reconcile before retrying"
            ));
        }
        Err(failure) if update_answer_is_unclear(&failure) => {
            let observed = match verify_written(
                client,
                &page.id,
                title,
                storage,
                replaced + 1,
                true,
            )
            .await
            {
                Ok(observed) => observed,
                Err(readback) => {
                    return Err(format!(
                        "Confluence publish failed: page write answer was unclear ({}); {readback}; reconcile before retrying",
                        error_text(&failure)
                    ));
                }
            };
            upload_images(client, &page.id, images).await?;
            let message = format_updated(
                client,
                &page.id,
                replaced,
                observed.version,
                images,
                announce_history,
                true,
            );
            return Ok(WriteOutcome {
                page_id: page.id.clone(),
                version: observed.version,
                message,
            });
        }
        Err(failure) => {
            return Err(format!(
                "Confluence publish failed: {} (updating '{title}')",
                error_text(&failure)
            ));
        }
    }
    upload_images(client, &page.id, images).await?;
    let observed = verify_written(client, &page.id, title, storage, replaced + 1, false).await?;
    let message = format_updated(
        client,
        &page.id,
        replaced,
        observed.version,
        images,
        announce_history,
        false,
    );
    Ok(WriteOutcome {
        page_id: page.id.clone(),
        version: observed.version,
        message,
    })
}

fn format_updated(
    client: &ConfluenceClient,
    page_id: &str,
    replaced: u32,
    observed_version: u32,
    images: &[PathBuf],
    announce_history: bool,
    confirmed_after_unclear: bool,
) -> String {
    let note = if confirmed_after_unclear {
        " (write answer was unclear; read back confirmed)"
    } else {
        ""
    };
    let history = if announce_history {
        format!("; history: {}", client.history_url(page_id))
    } else {
        String::new()
    };
    format!(
        "Updated: {} (replaced version {replaced} with version {observed_version}{history}){}{note}",
        client.page_url(page_id),
        attachment_note(images)
    )
}

async fn upload_images(
    client: &ConfluenceClient,
    page_id: &str,
    images: &[PathBuf],
) -> Result<(), String> {
    for image in images {
        let bytes = std::fs::read(image).map_err(|_| {
            format!(
                "Confluence publish failed: cannot read image {}",
                image.display()
            )
        })?;
        if bytes.len() as u64 > kontor_jira::confluence::MAX_IMAGE_BYTES {
            return Err(format!(
                "Confluence publish failed: image '{}' is too large",
                image.display()
            ));
        }
        let filename = image
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        client
            .upload_attachment(page_id, &filename, &bytes, content_type(&filename))
            .await
            .map_err(|failure| format!("Confluence publish failed: {}", error_text(&failure)))?;
    }
    Ok(())
}

fn content_type(filename: &str) -> &'static str {
    let lower = filename.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    match extension {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn attachment_note(images: &[PathBuf]) -> String {
    if images.is_empty() {
        String::new()
    } else {
        format!(
            " (📎 {} image{})",
            images.len(),
            if images.len() == 1 { "" } else { "s" }
        )
    }
}

async fn verify_written(
    client: &ConfluenceClient,
    page_id: &str,
    title: &str,
    storage: &str,
    expected_version: u32,
    unclear: bool,
) -> Result<ConfluencePage, String> {
    match client.page_storage(page_id).await {
        Ok((observed, body)) => {
            if observed.id != page_id
                || observed.title != title
                || observed.version != expected_version
            {
                return Err(format!(
                    "Confluence publish failed: page write was not confirmed: read back id matched {}, title matched {}, version {} (wanted {expected_version}); reconcile before retrying",
                    observed.id == page_id,
                    observed.title == title,
                    observed.version
                ));
            }
            if visible_text(storage) != visible_text(&body) {
                if unclear {
                    return Err(
                        "Confluence publish failed: page write was not confirmed: the text read back differs"
                            .to_owned(),
                    );
                }
                return Err(format!(
                    "Confluence publish failed: written, but the text read back differs (page {page_id}, version {})",
                    observed.version
                ));
            }
            Ok(observed)
        }
        Err(failure) => Err(format!(
            "Confluence publish failed: page write could not be verified: read back failed ({})",
            error_text(&failure)
        )),
    }
}
