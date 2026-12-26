//! `kontor confluence pull`: page path, number or browser address to Markdown.

use std::path::{Path, PathBuf};

use kontor_jira::confluence::frontmatter::{
    body_after_front_matter, md5_hex, split_front_matter, title_to_filename,
};
use kontor_jira::confluence::reverse::storage_to_markdown;
use kontor_jira::confluence::{ConfluenceClient, ConfluencePage};
use url::Url;

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::jira::client::ClientSettings;
use crate::jira::common::{error, info, success};

use super::api::{build_client, error_text, load_default_space, resolve_destination};
use super::fs_write::write_atomic;
use super::parents::{PlaceHint, SpaceRoot, lookup_parent_chain_with_tail, place_error};
use super::progress::Progress;

pub(crate) struct PullOptions {
    pub destination: String,
    pub output_dir: PathBuf,
    pub dry_run: bool,
    pub config_dir: Option<String>,
}

pub(crate) struct FetchedPage {
    pub page: ConfluencePage,
    pub storage: String,
    pub space_key: String,
    pub title: String,
}

pub(crate) fn run(options: PullOptions) -> crate::output::ExitClass {
    use crate::output::ExitClass;
    let client = match build_client(options.config_dir.as_deref(), ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => {
            error(&problem);
            return ExitClass::Unexpected;
        }
    };
    let default_space = match load_default_space(options.config_dir.as_deref()) {
        Ok(space) => space,
        Err(problem) => {
            error(&problem);
            return ExitClass::Unexpected;
        }
    };
    let output_abs = absolute(&options.output_dir);
    info(&format!(
        "Pulling: {} → {}",
        options.destination,
        output_abs.display()
    ));
    if options.dry_run {
        info("--dry-run enabled: previewing without downloading");
    }
    process::install_interrupt_handler();
    let progress = Progress::default();
    progress.set_current(options.destination.clone());
    match run_future(run_future_interruptible(pull(
        &client,
        &default_space,
        &options.destination,
        &options.output_dir,
        options.dry_run,
        &progress,
    ))) {
        Err(Interrupted) => {
            error(&progress.interrupted_message("pull"));
            ExitClass::Code(130)
        }
        Ok(Ok((message, unknown, notes))) => {
            for note in notes {
                info(&note);
            }
            success(&message);
            if unknown > 0 {
                info(&format!(
                    "{unknown} Confluence macro(s) could not be converted and are shown as notes."
                ));
            }
            ExitClass::Success
        }
        Ok(Err(problem)) => {
            error(&problem);
            ExitClass::Unexpected
        }
    }
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

async fn pull(
    client: &ConfluenceClient,
    default_space: &str,
    destination: &str,
    output_dir: &Path,
    dry_run: bool,
    progress: &Progress,
) -> Result<(String, usize, Vec<String>), String> {
    let (fetched, notes) = fetch_page(client, default_space, destination).await?;
    let reversed = storage_to_markdown(&fetched.storage);
    let full = render_pulled(&fetched, &reversed.markdown);
    let file_name = format!("{}.md", title_to_filename(&fetched.title, &fetched.page.id));
    let output_path = output_dir.join(file_name);
    check_existing(&output_path, &full, &fetched.page.id)?;
    if dry_run {
        return Ok((
            format!(
                "🔍 [DRY RUN] Would pull '{}' → {} ({} chars)",
                fetched.title,
                output_path.display(),
                reversed.markdown.chars().count()
            ),
            reversed.unknown_macros.len(),
            notes,
        ));
    }
    write_pulled(&output_path, &full)?;
    progress.completed(format!("downloaded page '{}'", fetched.title));
    Ok((
        format!("⬇ Downloaded: {}", output_path.display()),
        reversed.unknown_macros.len(),
        notes,
    ))
}

/// Resolve a page path, numeric id or browser address and read its storage.
pub(crate) async fn fetch_page(
    client: &ConfluenceClient,
    default_space: &str,
    destination: &str,
) -> Result<(FetchedPage, Vec<String>), String> {
    let trimmed = destination.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok((
            fetch_by_id(client, default_space, trimmed).await?,
            Vec::new(),
        ));
    }
    if trimmed.contains("://") {
        let url = Url::parse(trimmed)
            .map_err(|_| format!("Could not read a Confluence address '{trimmed}'"))?;
        if !client.is_on_site(&url) {
            return Err(format!(
                "Address '{trimmed}' is not on the configured Confluence site"
            ));
        }
        if let Some(id) = page_id_from_url(&url) {
            return Ok((fetch_by_id(client, default_space, &id).await?, Vec::new()));
        }
        if let Some((space, title)) = display_address(&url) {
            return fetch_by_path(client, default_space, &format!("{space}/{title}"), false).await;
        }
        return Err(format!(
            "Could not read a page identifier from the address '{trimmed}'"
        ));
    }
    fetch_by_path(client, default_space, trimmed, true).await
}

async fn fetch_by_id(
    client: &ConfluenceClient,
    default_space: &str,
    id: &str,
) -> Result<FetchedPage, String> {
    let (page, storage) = client
        .page_storage(id)
        .await
        .map_err(|failure| format!("Confluence pull failed: {}", error_text(&failure)))?;
    let space_key = if page.space_key.is_empty() {
        default_space.to_owned()
    } else {
        page.space_key.clone()
    };
    let title = page.title.clone();
    Ok(FetchedPage {
        page,
        storage,
        space_key,
        title,
    })
}

async fn fetch_by_path(
    client: &ConfluenceClient,
    default_space: &str,
    destination: &str,
    strict_path: bool,
) -> Result<(FetchedPage, Vec<String>), String> {
    let (space_key, parent_path) = resolve_destination(client, destination, default_space)
        .await
        .map_err(|failure| format!("Confluence pull failed: {}", error_text(&failure)))?;
    let parts: Vec<&str> = parent_path
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let Some(page_title) = parts.last().copied() else {
        return Err(format!(
            "Could not determine page title from destination '{destination}'"
        ));
    };
    let parent_segments = parts[..parts.len() - 1].join("/");
    let mut notes = Vec::new();
    let chain = if strict_path && !parent_segments.is_empty() {
        let lookup = lookup_parent_chain_with_tail(
            client,
            &space_key,
            &parent_segments,
            "Confluence pull failed",
            PlaceHint::PullPath,
            page_title,
        )
        .await?;
        if !lookup.missing.is_empty() {
            return Err(format!(
                "Confluence pull failed: page path '{destination}' does not exist: parent '{}' was not found in space '{space_key}'",
                lookup.missing[0]
            ));
        }
        notes.extend(lookup.notes.iter().cloned());
        Some(lookup)
    } else {
        None
    };
    let root = match chain.as_ref() {
        Some(lookup) => lookup.root.clone(),
        None => SpaceRoot::load(client, &space_key, "Confluence pull failed").await?,
    };
    let page = client
        .page_by_title(&space_key, page_title)
        .await
        .map_err(|failure| format!("Confluence pull failed: {}", error_text(&failure)))?
        .ok_or_else(|| format!("Page '{page_title}' not found in space '{space_key}'"))?;
    if strict_path {
        let parent_ok = match chain.as_ref().and_then(|lookup| lookup.parent.as_ref()) {
            Some(parent) => page.parent_id.as_deref() == Some(parent.id.as_str()),
            None => root.is_top_level(page.parent_id.as_deref()),
        };
        if !parent_ok {
            return Err(place_error(
                client,
                &space_key,
                &root,
                &page,
                page_title,
                "Confluence pull failed",
                PlaceHint::PullPath,
                None,
            )
            .await);
        }
    }
    if page.title != page_title {
        notes.push(format!(
            "uses the existing page \"{}\" for \"{}\"",
            page.title, page_title
        ));
    }
    let (full_page, storage) = client
        .page_storage(&page.id)
        .await
        .map_err(|failure| format!("Confluence pull failed: {}", error_text(&failure)))?;
    let title = full_page.title.clone();
    Ok((
        FetchedPage {
            page: full_page,
            storage,
            space_key,
            title,
        },
        notes,
    ))
}

fn page_id_from_url(url: &Url) -> Option<String> {
    for (key, value) in url.query_pairs() {
        if key == "pageId" && !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Some(value.into_owned());
        }
    }
    let segments: Vec<&str> = url.path_segments()?.collect();
    for window in segments.windows(2) {
        if window[0] == "pages"
            && !window[1].is_empty()
            && window[1].bytes().all(|byte| byte.is_ascii_digit())
        {
            return Some(window[1].to_owned());
        }
    }
    None
}

fn display_address(url: &Url) -> Option<(String, String)> {
    let path = url.path();
    let index = path.find("/display/")?;
    let rest = &path[index + "/display/".len()..];
    let (space, tail) = rest.split_once('/')?;
    if space.is_empty() || tail.is_empty() {
        return None;
    }
    let title = percent_decode(tail.trim_end_matches('/').replace('+', " ").as_str());
    if title.is_empty() {
        return None;
    }
    Some((space.to_ascii_uppercase(), title))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Build pulled front matter and Markdown without touching the filesystem.
pub(crate) fn render_pulled(page: &FetchedPage, markdown: &str) -> String {
    let escaped_title = page.title.replace('\\', "\\\\").replace('"', "\\\"");
    let hash = md5_hex(markdown.trim());
    format!(
        "---\ntitle: \"{escaped_title}\"\nconfluence_id: \"{}\"\nconfluence_space: \"{}\"\nconfluence_version: {}\nconfluence_content_hash: \"{}\"\n---\n\n{}",
        page.page.id, page.space_key, page.page.version, hash, markdown
    )
}

/// Refuse a target file that belongs to another Confluence page.
pub(crate) fn check_target_page(path: &Path, page_id: &str) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(path).map_err(|_| {
        format!(
            "Existing local file '{}' cannot be read; not overwriting",
            path.display()
        )
    })?;
    let parsed = split_front_matter(&existing);
    if let Some(existing_id) = parsed
        .front
        .confluence_id
        .as_deref()
        .filter(|value| !value.is_empty())
        && existing_id != page_id
    {
        return Err(format!(
            "Existing local file '{}' belongs to Confluence page {existing_id}, not page {page_id}; not overwriting",
            path.display()
        ));
    }
    Ok(())
}

/// Refuse to overwrite a local file changed since its last pull.
pub(crate) fn check_existing(path: &Path, new_content: &str, page_id: &str) -> Result<(), String> {
    check_target_page(path, page_id)?;
    if !path.exists() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(path).map_err(|_| {
        format!(
            "Existing local file '{}' cannot be read; not overwriting",
            path.display()
        )
    })?;
    if existing == new_content {
        return Ok(());
    }
    let parsed = split_front_matter(&existing);
    match parsed.front.confluence_content_hash {
        Some(stored) => {
            let body = body_after_front_matter(&existing);
            if md5_hex(body.trim()) != stored {
                return Err(format!(
                    "Existing local file '{}' was changed since the last pull; not overwriting",
                    path.display()
                ));
            }
            Ok(())
        }
        None => Err(format!(
            "Existing local file '{}' was changed since the last pull; not overwriting",
            path.display()
        )),
    }
}

/// Write a rendered pull to an explicit path through a temporary file beside it.
pub(crate) fn write_pulled(path: &Path, content: &str) -> Result<(), String> {
    write_atomic(path, content)
}
