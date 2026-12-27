//! Parent path lookup, target-page rules and preview lines.

use kontor_jira::confluence::{ConfluenceClient, ConfluenceFolder, ConfluencePage};

use crate::jira::common::create_answer_is_unclear;

use super::api::error_text;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParentKind {
    Page,
    Folder,
}

#[derive(Debug, Clone)]
pub(crate) struct ParentRef {
    pub id: String,
    pub title: String,
    pub kind: ParentKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaceHint {
    PublishTo,
    PullPath,
}

/// The space homepage id decides which parents are at the top level.
#[derive(Debug, Clone)]
pub(crate) struct SpaceRoot {
    homepage_id: Option<String>,
}

impl SpaceRoot {
    pub(crate) async fn load(
        client: &ConfluenceClient,
        space_key: &str,
        context: &str,
    ) -> Result<Self, String> {
        let homepage_id = client
            .space_homepage_id(space_key)
            .await
            .map_err(|failure| format!("{context}: {}", error_text(&failure)))?;
        Ok(Self { homepage_id })
    }

    pub(crate) fn is_top_level(&self, parent_id: Option<&str>) -> bool {
        is_top_level_parent(parent_id, self.homepage_id.as_deref())
    }

    fn is_homepage(&self, id: &str) -> bool {
        self.homepage_id.as_deref() == Some(id)
    }
}

/// One rule for both real top-level shapes: below the homepage, or with no parent.
pub(crate) fn is_top_level_parent(parent_id: Option<&str>, homepage_id: Option<&str>) -> bool {
    parent_id.is_none() || (homepage_id.is_some() && parent_id == homepage_id)
}

pub(crate) struct ChainLookup {
    /// Root shape of the space, shared by every lookup.
    pub(crate) root: SpaceRoot,
    /// Missing segments, from the first missing part to the end.
    pub missing: Vec<String>,
    /// Deepest existing part before the first missing part.
    pub parent: Option<ParentRef>,
    /// One-line notes for names that differ only by the title rule.
    pub notes: Vec<String>,
}

pub(crate) struct TargetLookup {
    pub page: Option<ConfluencePage>,
    pub notes: Vec<String>,
    pub chain: ChainLookup,
}

#[derive(Clone)]
enum Scope {
    Root,
    Existing(String),
    Missing,
}

enum Part {
    Page(ConfluencePage),
    Folder(ConfluenceFolder),
    Missing,
}

impl ParentRef {
    fn from_page(page: ConfluencePage) -> Self {
        Self {
            id: page.id,
            title: page.title,
            kind: ParentKind::Page,
        }
    }

    fn from_folder(folder: ConfluenceFolder) -> Self {
        Self {
            id: folder.id,
            title: folder.title,
            kind: ParentKind::Folder,
        }
    }
}

fn has_segments(path: &str) -> bool {
    path.split('/').any(|segment| !segment.trim().is_empty())
}

fn parent_matches(actual: Option<&str>, scope: &Scope, root: &SpaceRoot) -> bool {
    match scope {
        Scope::Root => root.is_top_level(actual),
        Scope::Existing(id) => actual == Some(id.as_str()),
        Scope::Missing => false,
    }
}

fn ambiguous_folders(context: &str, segment: &str, folders: &[ConfluenceFolder]) -> String {
    let listed = folders
        .iter()
        .map(|folder| format!("'{}' (id {})", folder.title, folder.id))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{context}: Confluence has several folders with the title '{segment}': {listed}; refusing to choose and creating no page"
    )
}

async fn entity_path(
    client: &ConfluenceClient,
    space_key: &str,
    root: &SpaceRoot,
    title: &str,
    parent_id: Option<&str>,
) -> String {
    let mut parts = vec![title.to_owned()];
    let mut parent = parent_id.map(str::to_owned);
    for _ in 0..20 {
        let Some(id) = parent else {
            break;
        };
        if root.is_homepage(&id) {
            break;
        }
        if let Ok(found) = client.page_by_id(&id).await {
            parts.push(found.title.clone());
            parent = found.parent_id.clone();
        } else if let Ok(found) = client.folder_by_id(&id).await {
            parts.push(found.title.clone());
            parent = found.parent_id.clone();
        } else {
            parts.push(format!("id {id}"));
            break;
        }
    }
    parts.reverse();
    format!("{space_key}/{}", parts.join("/"))
}

fn place_advice(
    space_key: &str,
    actual: &str,
    hint: PlaceHint,
    parent_tail: Option<&str>,
    noun: &str,
) -> String {
    let parent_path = actual
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or(space_key);
    let to_path = if parent_path == space_key {
        format!("{space_key}/")
    } else {
        parent_path.to_owned()
    };
    let actual_with_tail = match parent_tail {
        Some(tail) if !tail.is_empty() => format!("{actual}/{tail}"),
        _ => actual.to_owned(),
    };
    match (hint, parent_tail) {
        (PlaceHint::PublishTo, None) => {
            format!("name its place instead: --to {to_path}, or rename the {noun}")
        }
        (PlaceHint::PublishTo, Some(_)) => {
            format!("name its place instead: --to {actual_with_tail}, or rename the {noun}")
        }
        (PlaceHint::PullPath, None) => format!("name it as {actual_with_tail} instead"),
        (PlaceHint::PullPath, Some(_)) => {
            format!("name the path as {actual_with_tail} instead")
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn place_error(
    client: &ConfluenceClient,
    space_key: &str,
    root: &SpaceRoot,
    page: &ConfluencePage,
    requested: &str,
    context: &str,
    hint: PlaceHint,
    parent_tail: Option<&str>,
) -> String {
    let actual = entity_path(
        client,
        space_key,
        root,
        &page.title,
        page.parent_id.as_deref(),
    )
    .await;
    let advice = place_advice(space_key, &actual, hint, parent_tail, "page");
    format!(
        "{context}: page '{requested}' exists at {actual}, not directly below the parent named by the path; {advice}"
    )
}

#[allow(clippy::too_many_arguments)]
async fn place_folder_error(
    client: &ConfluenceClient,
    space_key: &str,
    root: &SpaceRoot,
    folders: &[ConfluenceFolder],
    requested: &str,
    context: &str,
    hint: PlaceHint,
    parent_tail: Option<&str>,
) -> String {
    let mut places = Vec::new();
    for folder in folders {
        places.push(
            entity_path(
                client,
                space_key,
                root,
                &folder.title,
                folder.parent_id.as_deref(),
            )
            .await,
        );
    }
    let actual = places
        .first()
        .cloned()
        .unwrap_or_else(|| format!("{space_key}/{requested}"));
    let listed = places.join(", ");
    let advice = place_advice(space_key, &actual, hint, parent_tail, "folder");
    format!(
        "{context}: folder '{requested}' exists at {listed}, not directly below the parent named by the path; {advice}"
    )
}

#[allow(clippy::too_many_arguments)]
async fn lookup_page(
    client: &ConfluenceClient,
    space_key: &str,
    root: &SpaceRoot,
    segment: &str,
    scope: &Scope,
    context: &str,
    hint: PlaceHint,
    tail: &str,
) -> Result<Option<ConfluencePage>, String> {
    let Some(page) = client
        .page_by_title(space_key, segment)
        .await
        .map_err(|failure| format!("{context}: {}", error_text(&failure)))?
    else {
        return Ok(None);
    };
    if parent_matches(page.parent_id.as_deref(), scope, root) {
        Ok(Some(page))
    } else {
        Err(place_error(
            client,
            space_key,
            root,
            &page,
            segment,
            context,
            hint,
            Some(tail),
        )
        .await)
    }
}

#[allow(clippy::too_many_arguments)]
async fn lookup_folder(
    client: &ConfluenceClient,
    space_key: &str,
    root: &SpaceRoot,
    segment: &str,
    scope: &Scope,
    context: &str,
    hint: PlaceHint,
    tail: &str,
) -> Result<Option<ConfluenceFolder>, String> {
    let folders = client
        .folders_by_title(space_key, segment)
        .await
        .map_err(|failure| format!("{context}: {}", error_text(&failure)))?;
    if folders.is_empty() {
        return Ok(None);
    }
    let exact: Vec<ConfluenceFolder> = folders
        .iter()
        .filter(|folder| folder.title == segment)
        .cloned()
        .collect();
    let candidates = if exact.is_empty() { folders } else { exact };
    if candidates.len() > 1 && matches!(scope, Scope::Existing(_)) {
        let mut matching = Vec::new();
        for folder in &candidates {
            let detail = client
                .folder_by_id(&folder.id)
                .await
                .map_err(|failure| format!("{context}: {}", error_text(&failure)))?;
            if parent_matches(detail.parent_id.as_deref(), scope, root) {
                matching.push(detail);
            }
        }
        return match matching.len() {
            0 => Err(place_folder_error(
                client,
                space_key,
                root,
                &candidates,
                segment,
                context,
                hint,
                Some(tail),
            )
            .await),
            1 => Ok(Some(matching.remove(0))),
            _ => Err(ambiguous_folders(context, segment, &matching)),
        };
    }
    let mut matching: Vec<ConfluenceFolder> = candidates
        .iter()
        .filter(|folder| parent_matches(folder.parent_id.as_deref(), scope, root))
        .cloned()
        .collect();
    match matching.len() {
        0 => Err(place_folder_error(
            client,
            space_key,
            root,
            &candidates,
            segment,
            context,
            hint,
            Some(tail),
        )
        .await),
        1 => Ok(Some(matching.remove(0))),
        _ => Err(ambiguous_folders(context, segment, &matching)),
    }
}

#[allow(clippy::too_many_arguments)]
async fn find_part(
    client: &ConfluenceClient,
    space_key: &str,
    root: &SpaceRoot,
    segment: &str,
    scope: &Scope,
    context: &str,
    hint: PlaceHint,
    tail: &str,
) -> Result<Part, String> {
    if let Some(page) =
        lookup_page(client, space_key, root, segment, scope, context, hint, tail).await?
    {
        return Ok(Part::Page(page));
    }
    if let Some(folder) =
        lookup_folder(client, space_key, root, segment, scope, context, hint, tail).await?
    {
        return Ok(Part::Folder(folder));
    }
    Ok(Part::Missing)
}

/// Resolve the path without writing anything; missing parts are pages to create.
pub(crate) async fn lookup_parent_chain(
    client: &ConfluenceClient,
    space_key: &str,
    parent_path: &str,
    context: &str,
    hint: PlaceHint,
) -> Result<ChainLookup, String> {
    lookup_parent_chain_with_tail(client, space_key, parent_path, context, hint, "").await
}

/// Resolve the path, with a trailing part (the page title for `pull`) named in advice.
pub(crate) async fn lookup_parent_chain_with_tail(
    client: &ConfluenceClient,
    space_key: &str,
    parent_path: &str,
    context: &str,
    hint: PlaceHint,
    advice_tail: &str,
) -> Result<ChainLookup, String> {
    let root = SpaceRoot::load(client, space_key, context).await?;
    lookup_parent_chain_with_root(
        client,
        space_key,
        &root,
        parent_path,
        context,
        hint,
        advice_tail,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn lookup_parent_chain_with_root(
    client: &ConfluenceClient,
    space_key: &str,
    root: &SpaceRoot,
    parent_path: &str,
    context: &str,
    hint: PlaceHint,
    advice_tail: &str,
) -> Result<ChainLookup, String> {
    let mut lookup = ChainLookup {
        root: root.clone(),
        missing: Vec::new(),
        parent: None,
        notes: Vec::new(),
    };
    let mut scope = Scope::Root;
    let segments: Vec<&str> = parent_path
        .split('/')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect();
    for (index, segment) in segments.iter().enumerate() {
        let mut tail = segments[index + 1..].join("/");
        if !advice_tail.is_empty() {
            if !tail.is_empty() {
                tail.push('/');
            }
            tail.push_str(advice_tail);
        }
        match find_part(
            client, space_key, root, segment, &scope, context, hint, &tail,
        )
        .await?
        {
            Part::Page(page) if root.is_homepage(&page.id) && matches!(&scope, Scope::Root) => {
                // Naming the home page as the first part still means the top level.
            }
            Part::Page(page) => {
                if page.title != *segment {
                    lookup.notes.push(format!(
                        "uses the existing page \"{}\" for \"{}\"",
                        page.title, segment
                    ));
                }
                let parent = ParentRef::from_page(page);
                scope = Scope::Existing(parent.id.clone());
                lookup.parent = Some(parent);
            }
            Part::Folder(folder) => {
                if folder.title != *segment {
                    lookup.notes.push(format!(
                        "uses the existing folder \"{}\" for \"{}\"",
                        folder.title, segment
                    ));
                }
                let parent = ParentRef::from_folder(folder);
                scope = Scope::Existing(parent.id.clone());
                lookup.parent = Some(parent);
            }
            Part::Missing => {
                lookup.missing.push((*segment).to_owned());
                scope = Scope::Missing;
            }
        }
    }
    Ok(lookup)
}

/// Find the target page and verify its parent against a named `--to` path.
pub(crate) async fn find_target_page(
    client: &ConfluenceClient,
    space_key: &str,
    parent_path: &str,
    title: &str,
    context: &str,
    hint: PlaceHint,
) -> Result<TargetLookup, String> {
    let root = SpaceRoot::load(client, space_key, context).await?;
    let named_parent = has_segments(parent_path);
    let chain = if named_parent {
        lookup_parent_chain_with_root(client, space_key, &root, parent_path, context, hint, "")
            .await?
    } else {
        ChainLookup {
            root: root.clone(),
            missing: Vec::new(),
            parent: None,
            notes: Vec::new(),
        }
    };
    let page = client
        .page_by_title(space_key, title)
        .await
        .map_err(|failure| format!("{context}: {}", error_text(&failure)))?;
    let mut notes = chain.notes.clone();
    if let Some(found) = page.as_ref() {
        if named_parent {
            if !chain.missing.is_empty() {
                return Err(place_error(
                    client, space_key, &root, found, title, context, hint, None,
                )
                .await);
            }
            let parent_ok = match chain.parent.as_ref() {
                Some(parent) => found.parent_id.as_deref() == Some(parent.id.as_str()),
                None => root.is_top_level(found.parent_id.as_deref()),
            };
            if !parent_ok {
                return Err(place_error(
                    client, space_key, &root, found, title, context, hint, None,
                )
                .await);
            }
        } else {
            notes.push(format!(
                "page '{}' is updated where it is: {}",
                found.title,
                entity_path(
                    client,
                    space_key,
                    &root,
                    &found.title,
                    found.parent_id.as_deref()
                )
                .await
            ));
        }
        if found.title != title {
            notes.push(format!("\"{}\" gets the title \"{}\"", found.title, title));
        }
    }
    Ok(TargetLookup { page, notes, chain })
}

/// Resolve and verify one parent path segment for Tab completion.
pub(crate) async fn find_parent_segment(
    client: &ConfluenceClient,
    space_key: &str,
    segment: &str,
    previous_id: Option<&str>,
    context: &str,
) -> Result<Option<ParentRef>, String> {
    let root = SpaceRoot::load(client, space_key, context).await?;
    let scope = match previous_id {
        Some(id) => Scope::Existing(id.to_owned()),
        None => Scope::Root,
    };
    match find_part(
        client,
        space_key,
        &root,
        segment,
        &scope,
        context,
        PlaceHint::PublishTo,
        "",
    )
    .await?
    {
        Part::Page(page) => Ok(Some(ParentRef::from_page(page))),
        Part::Folder(folder) => Ok(Some(ParentRef::from_folder(folder))),
        Part::Missing => Ok(None),
    }
}

/// Create missing parent pages after the lookup, under the deepest existing part.
pub(crate) async fn ensure_parent_chain(
    client: &ConfluenceClient,
    space_key: &str,
    context: &str,
    hint: PlaceHint,
    lookup: &ChainLookup,
) -> Result<Option<String>, String> {
    let mut current = lookup.parent.as_ref().map(|parent| parent.id.clone());
    for (index, segment) in lookup.missing.iter().enumerate() {
        let tail = lookup.missing[index + 1..].join("/");
        match client
            .create_page(
                space_key,
                segment,
                &placeholder_page(segment),
                current.as_deref(),
            )
            .await
        {
            Ok(page) => current = Some(page.id),
            Err(failure) if create_answer_is_unclear(&failure) => {
                return Err(format!(
                    "{context}: {}; the parent page '{segment}' may exist and the create was not sent again",
                    error_text(&failure)
                ));
            }
            Err(failure) if already_exists(&failure) => {
                let found = client
                    .page_by_title(space_key, segment)
                    .await
                    .map_err(|read| format!("{context}: {}", error_text(&read)))?;
                match found {
                    Some(page)
                        if parent_matches(
                            page.parent_id.as_deref(),
                            &match &current {
                                Some(id) => Scope::Existing(id.clone()),
                                None => Scope::Root,
                            },
                            &lookup.root,
                        ) =>
                    {
                        current = Some(page.id)
                    }
                    Some(page) => {
                        return Err(place_error(
                            client,
                            space_key,
                            &lookup.root,
                            &page,
                            segment,
                            context,
                            hint,
                            Some(&tail),
                        )
                        .await);
                    }
                    None => {
                        return Err(format!(
                            "{context}: page '{segment}' already exists in space '{space_key}' but could not be found: {}",
                            error_text(&failure)
                        ));
                    }
                }
            }
            Err(failure) => {
                return Err(format!(
                    "{context}: {} (creating parent '{segment}')",
                    error_text(&failure)
                ));
            }
        }
    }
    Ok(current)
}

fn already_exists(failure: &kontor_jira::JiraReadError) -> bool {
    failure
        .server_reason()
        .is_some_and(|reason| reason.to_lowercase().contains("already exists"))
}

pub(crate) fn placeholder_page(title: &str) -> String {
    let escaped = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<ac:confluence><p>Placeholder page for \"{escaped}\". Content will be added later.</p></ac:confluence>"
    )
}

pub(crate) fn missing_parent_lines(missing: &[String]) -> Vec<String> {
    missing
        .iter()
        .map(|name| format!("🔍 [DRY RUN] Would create the parent page '{name}'"))
        .collect()
}
