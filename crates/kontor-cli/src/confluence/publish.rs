//! `kontor confluence publish`: one file or folder to the Confluence tree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kontor_jira::confluence::frontmatter::{
    FrontMatter, extract_title, filename_to_title, normalize_title, split_front_matter,
};
use kontor_jira::confluence::{
    ConfluenceClient, ConfluencePage,
    convert::{Converted, markdown_to_storage},
};

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process;
use crate::jira::client::ClientSettings;
use crate::jira::common::{error, info, success, warning};

use super::api::{build_client, error_text, load_default_space, resolve_destination};
use super::parents::{
    PlaceHint, ensure_parent_chain, find_target_page, lookup_parent_chain, missing_parent_lines,
};
use super::progress::Progress;
use super::publish_write::{create_page_verified, update_page_verified};

pub(crate) struct PublishOptions {
    pub source: PathBuf,
    pub destination: String,
    pub title: Option<String>,
    pub dry_run: bool,
    pub config_dir: Option<String>,
}

struct Report {
    notes: Vec<String>,
    messages: Vec<String>,
}

struct Resolved {
    notes: Vec<String>,
    message: String,
}

pub(crate) fn run(options: PublishOptions) -> crate::output::ExitClass {
    use crate::output::ExitClass;
    if !options.source.exists() {
        error(&format!(
            "Source does not exist: {}",
            options.source.display()
        ));
        return ExitClass::Local;
    }
    if options
        .title
        .as_deref()
        .is_some_and(|title| title.trim().is_empty())
    {
        error("Confluence publish refused: the title is empty");
        return ExitClass::Unexpected;
    }
    if options.source.is_file()
        && !matches!(
            options.source.extension().and_then(|value| value.to_str()),
            Some("md" | "markdown")
        )
    {
        error(&format!(
            "Source file '{}' is not a Markdown file (.md or .markdown)",
            options.source.display()
        ));
        return ExitClass::Unexpected;
    }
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
    process::install_interrupt_handler();
    let progress = Progress::default();
    if options.source.is_file() {
        info(&format!(
            "Publishing: {} → {}",
            options.source.display(),
            options.destination
        ));
        if options.dry_run {
            info("--dry-run enabled: previewing without publishing");
        }
        progress.set_current(options.source.display().to_string());
        match run_future(run_future_interruptible(publish_one(
            &client,
            &default_space,
            &options.source,
            &options.destination,
            options.title.as_deref(),
            options.dry_run,
            &progress,
        ))) {
            Err(Interrupted) => {
                error(&progress.interrupted_message("publish"));
                ExitClass::Code(130)
            }
            Ok(Ok(report)) => {
                for note in report.notes {
                    info(&note);
                }
                for message in report.messages {
                    success(&message);
                }
                ExitClass::Success
            }
            Ok(Err(problem)) => {
                error(&problem);
                ExitClass::Unexpected
            }
        }
    } else if options.source.is_dir() {
        info(&format!(
            "Publishing folder: {} → {}",
            options.source.display(),
            options.destination
        ));
        if options.dry_run {
            info("--dry-run enabled: previewing without publishing");
        }
        progress.set_current(options.source.display().to_string());
        match run_future(run_future_interruptible(publish_folder(
            &client,
            &default_space,
            &options.source,
            &options.destination,
            options.title.as_deref(),
            options.dry_run,
            &progress,
        ))) {
            Err(Interrupted) => {
                error(&progress.interrupted_message("publish"));
                ExitClass::Code(130)
            }
            Ok(Ok(())) => ExitClass::Success,
            Ok(Err(problem)) => {
                error(&problem);
                ExitClass::Unexpected
            }
        }
    } else {
        error(&format!(
            "Source is neither a file nor a folder: {}",
            options.source.display()
        ));
        ExitClass::Unexpected
    }
}

#[allow(clippy::too_many_arguments)]
async fn publish_one(
    client: &ConfluenceClient,
    default_space: &str,
    path: &Path,
    destination: &str,
    title: Option<&str>,
    dry_run: bool,
    progress: &Progress,
) -> Result<Report, String> {
    let Some(prepared) = prepare_publish(path, title, false)? else {
        return Err(format!(
            "Confluence publish refused: '{}' was skipped",
            path.display()
        ));
    };
    warn_missing_images(path, &prepared.converted);
    let (space_key, parent_path) = resolve_destination(client, destination, default_space)
        .await
        .map_err(|failure| format!("Confluence publish failed: {}", error_text(&failure)))?;
    if dry_run {
        let target = find_target_page(
            client,
            &space_key,
            &parent_path,
            &prepared.title,
            "Confluence publish failed",
            PlaceHint::PublishTo,
        )
        .await?;
        let is_new = target.page.is_none();
        let mut messages = Vec::new();
        if is_new {
            let lookup = lookup_parent_chain(
                client,
                &space_key,
                &parent_path,
                "Confluence publish failed",
                PlaceHint::PublishTo,
            )
            .await?;
            messages.extend(missing_parent_lines(&lookup.missing));
        }
        messages.push(preview_line(
            &space_key,
            &parent_path,
            path,
            &prepared,
            is_new,
        ));
        return Ok(Report {
            notes: target.notes,
            messages,
        });
    }
    let resolved = publish_prepared(client, &space_key, &parent_path, &prepared, progress).await?;
    Ok(Report {
        notes: resolved.notes,
        messages: vec![resolved.message],
    })
}

async fn publish_folder(
    client: &ConfluenceClient,
    default_space: &str,
    folder: &Path,
    destination: &str,
    title: Option<&str>,
    dry_run: bool,
    progress: &Progress,
) -> Result<(), String> {
    let folder_title = title
        .map(str::to_owned)
        .unwrap_or_else(|| filename_to_title(folder));
    validate_title(&folder_title, &folder.display().to_string())?;
    let mut files = Vec::new();
    collect_markdown(folder, &mut files).map_err(|_| {
        format!(
            "Confluence publish failed: cannot read folder {}",
            folder.display()
        )
    })?;
    files.sort();
    if files.is_empty() {
        return Err(format!(
            "Confluence publish failed: No .md files found in: {}",
            folder.display()
        ));
    }
    validate_folder_titles(&mut files)?;
    let mut total = files.len();
    let (space_key, mut parent_path) = resolve_destination(client, destination, default_space)
        .await
        .map_err(|failure| format!("Confluence publish failed: {}", error_text(&failure)))?;
    if parent_path.is_empty() {
        parent_path = folder_title;
    } else {
        parent_path = format!("{parent_path}/{folder_title}");
    }
    let mut done = 0usize;
    if dry_run {
        let mut previews = Vec::new();
        for file in &files {
            progress.set_current(file.display().to_string());
            match prepare_publish(file, None, true) {
                Ok(Some(prepared)) => {
                    warn_missing_images(file, &prepared.converted);
                    let target = find_target_page(
                        client,
                        &space_key,
                        &parent_path,
                        &prepared.title,
                        "Confluence publish failed",
                        PlaceHint::PublishTo,
                    )
                    .await;
                    match target {
                        Ok(target) => {
                            let is_new = target.page.is_none();
                            for note in target.notes {
                                info(&note);
                            }
                            previews.push((
                                preview_line(&space_key, &parent_path, file, &prepared, is_new),
                                is_new,
                            ));
                            done += 1;
                        }
                        Err(problem) => {
                            return Err(format!(
                                "{problem}; stopped: {done} file(s) done, {} not done",
                                total - done
                            ));
                        }
                    }
                }
                Ok(None) => {
                    progress.clear_current();
                    total = total.saturating_sub(1);
                }
                Err(problem) => {
                    return Err(format!(
                        "{problem}; stopped: {done} file(s) done, {} not done",
                        total - done
                    ));
                }
            }
        }
        if previews.iter().any(|(_, is_new)| *is_new) {
            let lookup = lookup_parent_chain(
                client,
                &space_key,
                &parent_path,
                "Confluence publish failed",
                PlaceHint::PublishTo,
            )
            .await?;
            for line in missing_parent_lines(&lookup.missing) {
                success(&line);
            }
        }
        for (message, _) in previews {
            success(&message);
        }
        success(&format!("Would publish {done} file(s)"));
        return Ok(());
    }
    for file in files {
        progress.set_current(file.display().to_string());
        match publish_resolved(client, &space_key, &parent_path, &file, None, progress).await {
            Ok(Some(resolved)) => {
                for note in resolved.notes {
                    info(&note);
                }
                success(&resolved.message);
                progress.clear_current();
                done += 1;
            }
            Ok(None) => {
                progress.clear_current();
                total = total.saturating_sub(1);
            }
            Err(problem) => {
                return Err(format!(
                    "{problem}; stopped: {done} file(s) done, {} not done",
                    total - done
                ));
            }
        }
    }
    progress.clear_current();
    success(&format!("Published {done} file(s)"));
    Ok(())
}

fn collect_markdown(folder: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            warn_skipped_link(&path);
        } else if kind.is_dir() {
            collect_markdown(&path, found)?;
        } else if path.extension().and_then(|value| value.to_str()) == Some("md") {
            found.push(path);
        }
    }
    Ok(())
}

fn validate_folder_titles(files: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut seen: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    let mut kept = Vec::new();
    for file in files.iter() {
        let Some(markdown) = read_markdown_file(file, true)? else {
            continue;
        };
        let parsed = split_front_matter(&markdown);
        if parsed
            .front
            .title
            .as_deref()
            .is_some_and(|title| title.trim().is_empty())
        {
            return Err(format!(
                "Confluence publish refused: '{}' has an empty title",
                file.display()
            ));
        }
        let title = extract_title(&markdown).unwrap_or_else(|| filename_to_title(file));
        validate_title(&title, &file.display().to_string())?;
        let key = normalize_title(&title);
        if let Some((other, other_title)) = seen.get(&key) {
            return Err(format!(
                "Confluence publish refused: '{}' and '{}' have the same title '{}'; rename one of them",
                other.display(),
                file.display(),
                other_title
            ));
        }
        seen.insert(key, (file.clone(), title));
        kept.push(file.clone());
    }
    *files = kept;
    Ok(())
}

fn validate_title(title: &str, source: &str) -> Result<(), String> {
    if title.trim().is_empty() {
        return Err(format!(
            "Confluence publish refused: the title for '{source}' is empty"
        ));
    }
    Ok(())
}

pub(crate) fn warn_skipped_link(path: &Path) {
    warning(&format!(
        "Skipped linked file or folder '{}' (links are not followed)",
        path.display()
    ));
}

/// The one reader for local Markdown source files; a folder entry that became
/// a link is skipped with the scan note, and a named file is checked again.
pub(crate) fn read_markdown_file(
    path: &Path,
    folder_entry: bool,
) -> Result<Option<String>, String> {
    if folder_entry {
        let is_link = std::fs::symlink_metadata(path)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if is_link {
            warn_skipped_link(path);
            return Ok(None);
        }
    } else {
        ensure_named_file_inside(path)?;
    }
    std::fs::read_to_string(path)
        .map(Some)
        .map_err(|_| format!("Markdown file not found: {}", path.display()))
}

/// Refuse a named file that resolves outside its checkout (or folder).
pub(crate) fn ensure_named_file_inside(path: &Path) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let canonical_parent = parent.canonicalize().map_err(|_| {
        format!(
            "Confluence refused: cannot resolve the folder of '{}'",
            path.display()
        )
    })?;
    let resolved = path
        .canonicalize()
        .map_err(|_| format!("Confluence refused: cannot resolve '{}'", path.display()))?;
    let checkout = find_checkout_root(&canonical_parent);
    let boundary = checkout.unwrap_or_else(|| canonical_parent.clone());
    if !resolved.starts_with(&boundary) {
        return Err(format!(
            "Confluence refused: '{}' leads outside its checkout or folder and is never read",
            path.display()
        ));
    }
    Ok(())
}

fn find_checkout_root(base: &Path) -> Option<PathBuf> {
    for ancestor in base.ancestors() {
        if ancestor.join(".git").exists() {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

pub(crate) fn warn_missing_images(path: &Path, converted: &Converted) {
    for missing in &converted.missing_images {
        warning(&format!(
            "Missing picture '{missing}' in '{}': the page was published without that picture",
            path.display()
        ));
    }
}

struct Prepared {
    title: String,
    front: FrontMatter,
    converted: Converted,
}

fn prepare_publish(
    path: &Path,
    title_override: Option<&str>,
    folder_entry: bool,
) -> Result<Option<Prepared>, String> {
    let Some(markdown) = read_markdown_file(path, folder_entry)? else {
        return Ok(None);
    };
    if markdown.contains("<<<<<<< LOCAL") {
        return Err(format!(
            "Confluence publish refused: '{}' contains unresolved conflict markers (<<<<<<< LOCAL); resolve them before publishing",
            path.display()
        ));
    }
    let parsed = split_front_matter(&markdown);
    let title = match title_override {
        Some(title) => {
            validate_title(title, &path.display().to_string())?;
            title.to_owned()
        }
        None => {
            if parsed
                .front
                .title
                .as_deref()
                .is_some_and(|title| title.trim().is_empty())
            {
                return Err(format!(
                    "Confluence publish refused: '{}' has an empty title",
                    path.display()
                ));
            }
            let title = extract_title(&markdown).unwrap_or_else(|| filename_to_title(path));
            validate_title(&title, &path.display().to_string())?;
            title
        }
    };
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let converted = markdown_to_storage(&markdown, Some(base_dir))
        .map_err(|problem| format!("Confluence publish failed: {problem}"))?;
    Ok(Some(Prepared {
        title,
        front: parsed.front,
        converted,
    }))
}

fn location(space_key: &str, parent_path: &str, title: &str) -> String {
    if parent_path.is_empty() {
        format!("{space_key}/{title}")
    } else {
        format!("{space_key}/{parent_path}/{title}")
    }
}

fn attachment_note(converted: &Converted) -> String {
    let count = converted.images.len();
    if count == 0 {
        String::new()
    } else {
        format!(
            " + {count} image attachment{}",
            if count == 1 { "" } else { "s" }
        )
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn preview_line(
    space_key: &str,
    parent_path: &str,
    path: &Path,
    prepared: &Prepared,
    is_new: bool,
) -> String {
    let verb = if is_new { "create" } else { "replace" };
    let location = location(space_key, parent_path, &prepared.title);
    let attachments = attachment_note(&prepared.converted);
    format!(
        "🔍 [DRY RUN] Would {verb} page '{}' → {location}{attachments}",
        display_name(path)
    )
}

async fn publish_resolved(
    client: &ConfluenceClient,
    space_key: &str,
    parent_path: &str,
    path: &Path,
    title_override: Option<&str>,
    progress: &Progress,
) -> Result<Option<Resolved>, String> {
    let Some(prepared) = prepare_publish(path, title_override, true)? else {
        return Ok(None);
    };
    warn_missing_images(path, &prepared.converted);
    publish_prepared(client, space_key, parent_path, &prepared, progress)
        .await
        .map(Some)
}

async fn publish_prepared(
    client: &ConfluenceClient,
    space_key: &str,
    parent_path: &str,
    prepared: &Prepared,
    progress: &Progress,
) -> Result<Resolved, String> {
    let target = find_target_page(
        client,
        space_key,
        parent_path,
        &prepared.title,
        "Confluence publish failed",
        PlaceHint::PublishTo,
    )
    .await?;
    let notes = target.notes;
    match target.page {
        Some(page) => {
            let page = refresh_version(client, page).await?;
            let guard = prepared.front.confluence_version;
            progress.begin_write();
            let result = update_page_verified(
                client,
                &page,
                &prepared.title,
                &prepared.converted.storage,
                &prepared.converted.images,
                guard,
                guard.is_none(),
            )
            .await;
            progress.end_write();
            let outcome = result?;
            progress.completed(format!("updated page '{}'", prepared.title));
            Ok(Resolved {
                notes,
                message: outcome.message,
            })
        }
        None => {
            progress.begin_write();
            let ensured = ensure_parent_chain(
                client,
                space_key,
                "Confluence publish failed",
                PlaceHint::PublishTo,
                &target.chain,
            )
            .await;
            progress.end_write();
            let parent_id = ensured?;
            if !target.chain.missing.is_empty() {
                progress.completed(format!(
                    "created parent page(s) {}",
                    target.chain.missing.join(", ")
                ));
            }
            progress.begin_write();
            let result = create_page_verified(
                client,
                space_key,
                &prepared.title,
                &prepared.converted.storage,
                &prepared.converted.images,
                parent_id,
            )
            .await;
            progress.end_write();
            let outcome = result?;
            progress.completed(format!("created page '{}'", prepared.title));
            Ok(Resolved {
                notes,
                message: outcome.message,
            })
        }
    }
}

async fn refresh_version(
    client: &ConfluenceClient,
    page: ConfluencePage,
) -> Result<ConfluencePage, String> {
    if page.version > 0 {
        return Ok(page);
    }
    client
        .page_by_id(&page.id)
        .await
        .map_err(|failure| format!("Confluence publish failed: {}", error_text(&failure)))
}

/// Resolve the publish title for a local Markdown file.
pub(crate) fn publish_title(markdown: &str, path: &Path) -> String {
    extract_title(markdown).unwrap_or_else(|| filename_to_title(path))
}

/// Refuse an explicitly empty or blank title before any request.
pub(crate) fn check_local_title(markdown: &str, path: &Path) -> Result<(), String> {
    let parsed = split_front_matter(markdown);
    if parsed
        .front
        .title
        .as_deref()
        .is_some_and(|title| title.trim().is_empty())
    {
        return Err(format!(
            "Confluence sync refused: '{}' has an empty title",
            path.display()
        ));
    }
    let title = publish_title(markdown, path);
    if title.trim().is_empty() {
        return Err(format!(
            "Confluence sync refused: the title for '{}' is empty",
            path.display()
        ));
    }
    Ok(())
}
