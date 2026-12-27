//! Modern Confluence v2 lookups plus the remaining search endpoint.

use serde_json::Value;

use crate::read_only::{JiraReadError, JiraReadFailure, JiraReadStats};

use super::frontmatter::normalize_title;
use super::{
    ConfluenceChild, ConfluenceClient, ConfluenceFolder, ConfluencePage, ConfluenceSpace,
    SpaceInfo, encode_segment, malformed_folder, malformed_page, missing_results, parse_folder,
    parse_page, text,
};

const MAX_PAGES: usize = 20;
const LIST_LIMIT: &str = "250";

impl ConfluenceClient {
    /// List global spaces, following every page link.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn spaces(&self, _limit: u32) -> Result<Vec<ConfluenceSpace>, JiraReadError> {
        let items = self
            .get_pages(
                "api/v2/spaces",
                &[
                    ("limit", LIST_LIMIT.to_owned()),
                    ("type", "global".to_owned()),
                    ("status", "current".to_owned()),
                ],
            )
            .await?;
        Ok(items
            .iter()
            .filter_map(|item| {
                let object = item.as_object()?;
                Some(ConfluenceSpace {
                    key: text(object.get("key")),
                    name: text(object.get("name")),
                    id: text(object.get("id")),
                })
            })
            .collect())
    }

    /// Find one space id and homepage id by its key.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub(crate) async fn space_info(
        &self,
        space_key: &str,
    ) -> Result<Option<SpaceInfo>, JiraReadError> {
        let items = self
            .get_pages("api/v2/spaces", &[("keys", space_key.to_owned())])
            .await?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return Err(malformed_space());
        };
        let homepage_id = item
            .get("homepageId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        Ok(Some(SpaceInfo {
            id: id.to_owned(),
            homepage_id,
        }))
    }

    /// The space homepage content id, if the space and homepage exist.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn space_homepage_id(
        &self,
        space_key: &str,
    ) -> Result<Option<String>, JiraReadError> {
        Ok(self
            .space_info(space_key)
            .await?
            .and_then(|info| info.homepage_id))
    }

    /// Whether the space exists; other failures propagate.
    ///
    /// # Errors
    /// Any failure other than a missing space.
    pub async fn space_exists(&self, space_key: &str) -> Result<bool, JiraReadError> {
        match self.space_info(space_key).await {
            Ok(info) => Ok(info.is_some()),
            Err(error) if error.status == Some(404) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Direct child pages of a parent (or of the space homepage when none).
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn child_pages(
        &self,
        space_key: &str,
        parent_id: Option<&str>,
        _limit: u32,
    ) -> Result<Vec<ConfluencePage>, JiraReadError> {
        let target = match parent_id {
            Some(parent) => parent.to_owned(),
            None => match self.space_info(space_key).await? {
                Some(info) => match info.homepage_id {
                    Some(homepage) => homepage,
                    None => return Ok(Vec::new()),
                },
                None => return Ok(Vec::new()),
            },
        };
        let path = format!("api/v2/pages/{}/direct-children", encode_segment(&target));
        let items = self
            .get_pages(&path, &[("limit", LIST_LIMIT.to_owned())])
            .await?;
        Ok(items
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("page"))
            .filter_map(parse_page)
            .collect())
    }

    /// Direct child pages below a folder.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn folder_child_pages(
        &self,
        folder_id: &str,
    ) -> Result<Vec<ConfluencePage>, JiraReadError> {
        let path = format!(
            "api/v2/folders/{}/direct-children",
            encode_segment(folder_id)
        );
        let items = self
            .get_pages(&path, &[("limit", LIST_LIMIT.to_owned())])
            .await?;
        Ok(items
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("page"))
            .filter_map(parse_page)
            .collect())
    }

    /// Direct children (pages and folders) below a page.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn page_children(
        &self,
        page_id: &str,
    ) -> Result<Vec<ConfluenceChild>, JiraReadError> {
        let path = format!("api/v2/pages/{}/direct-children", encode_segment(page_id));
        self.child_entries(&path).await
    }

    /// Direct children (pages and folders) below a folder.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn folder_children(
        &self,
        folder_id: &str,
    ) -> Result<Vec<ConfluenceChild>, JiraReadError> {
        let path = format!(
            "api/v2/folders/{}/direct-children",
            encode_segment(folder_id)
        );
        self.child_entries(&path).await
    }

    /// Direct children below the space homepage, both pages and folders.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn root_children(
        &self,
        space_key: &str,
    ) -> Result<Vec<ConfluenceChild>, JiraReadError> {
        let Some(info) = self.space_info(space_key).await? else {
            return Ok(Vec::new());
        };
        let Some(homepage) = info.homepage_id else {
            return Ok(Vec::new());
        };
        self.page_children(&homepage).await
    }

    async fn child_entries(&self, path: &str) -> Result<Vec<ConfluenceChild>, JiraReadError> {
        let items = self
            .get_pages(path, &[("limit", LIST_LIMIT.to_owned())])
            .await?;
        Ok(items
            .iter()
            .filter_map(|item| match item.get("type").and_then(Value::as_str) {
                Some("page") => parse_page(item).map(ConfluenceChild::Page),
                Some("folder") => parse_folder(item).map(ConfluenceChild::Folder),
                _ => None,
            })
            .collect())
    }

    /// Find folders with exactly this title in a space.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn folders_by_title(
        &self,
        space_key: &str,
        title: &str,
    ) -> Result<Vec<ConfluenceFolder>, JiraReadError> {
        let escaped = escape_cql(title);
        let cql = format!("type=folder AND space=\"{space_key}\" AND title~\"{escaped}\"");
        let value = self
            .get_json(
                "rest/api/content/search",
                &[("cql", cql), ("limit", "50".to_owned())],
            )
            .await?;
        let results = value
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(missing_results)?;
        let wanted = normalize_title(title);
        Ok(results
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("folder"))
            .filter_map(parse_folder)
            .filter(|folder| normalize_title(&folder.title) == wanted)
            .collect())
    }

    /// Fetch one folder's metadata by id.
    ///
    /// # Errors
    /// Any transport or response-shape refusal.
    pub async fn folder_by_id(&self, folder_id: &str) -> Result<ConfluenceFolder, JiraReadError> {
        let path = format!("api/v2/folders/{}", encode_segment(folder_id));
        let value = self.get_json(&path, &[]).await?;
        parse_folder(&value).ok_or_else(malformed_folder)
    }

    /// Top-level pages: below the space homepage and pages with no parent.
    ///
    /// # Errors
    /// Any transport, permission, response-shape or pagination refusal.
    pub async fn root_pages(
        &self,
        space_key: &str,
        limit: u32,
    ) -> Result<Vec<ConfluencePage>, JiraReadError> {
        let Some(info) = self.space_info(space_key).await? else {
            return Ok(Vec::new());
        };
        let mut pages = Vec::new();
        if let Some(homepage) = info.homepage_id.as_deref() {
            pages = self.child_pages(space_key, Some(homepage), limit).await?;
        }
        let path = format!("api/v2/spaces/{}/pages", encode_segment(&info.id));
        let items = self
            .get_pages(
                &path,
                &[
                    ("depth", "root".to_owned()),
                    ("limit", LIST_LIMIT.to_owned()),
                ],
            )
            .await?;
        for item in items {
            let Some(page) = parse_page(&item) else {
                continue;
            };
            if page.parent_id.is_some()
                || Some(&page.id) == info.homepage_id.as_ref()
                || pages.iter().any(|seen| seen.id == page.id)
            {
                continue;
            }
            pages.push(page);
        }
        Ok(pages)
    }

    /// Find a page by exact title first, else one similar title.
    ///
    /// # Errors
    /// Any transport, permission, response-shape refusal, or more than one
    /// similar title.
    pub async fn page_by_title(
        &self,
        space_key: &str,
        title: &str,
    ) -> Result<Option<ConfluencePage>, JiraReadError> {
        let Some(info) = self.space_info(space_key).await? else {
            return Ok(None);
        };
        let direct = self
            .get_pages(
                "api/v2/pages",
                &[
                    ("space-id", info.id.clone()),
                    ("title", title.to_owned()),
                    ("status", "current".to_owned()),
                ],
            )
            .await?;
        let mut candidates: Vec<ConfluencePage> = direct.iter().filter_map(parse_page).collect();
        if let Some(exact) = candidates.iter().find(|page| page.title == title) {
            return Ok(Some(exact.clone()));
        }

        let escaped = escape_cql(title);
        let cql = format!("space=\"{space_key}\" AND type=\"page\" AND title~\"{escaped}\"");
        let value = self
            .get_json(
                "rest/api/content/search",
                &[
                    ("cql", cql),
                    ("limit", "50".to_owned()),
                    ("expand", "version,ancestors,body.storage,space".to_owned()),
                ],
            )
            .await?;
        let results = value
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(missing_results)?;
        for item in results {
            if let Some(page) = parse_page(item) {
                if page.title == title {
                    return Ok(Some(page));
                }
                if !candidates.iter().any(|seen| seen.id == page.id) {
                    candidates.push(page);
                }
            }
        }
        let normalized = normalize_title(title);
        let matches: Vec<ConfluencePage> = candidates
            .into_iter()
            .filter(|page| normalize_title(&page.title) == normalized)
            .collect();
        match matches.len() {
            0 => Ok(None),
            1 => Ok(matches.into_iter().next()),
            _ => {
                let names: Vec<String> = matches.into_iter().map(|page| page.title).collect();
                Err(JiraReadError::new(
                    JiraReadFailure::Malformed,
                    JiraReadStats::default(),
                    format!(
                        "Confluence has several similar pages for '{title}': {}",
                        names.join(", ")
                    ),
                ))
            }
        }
    }

    /// Fetch one page's metadata by content id.
    ///
    /// # Errors
    /// Any transport or response-shape refusal.
    pub async fn page_by_id(&self, page_id: &str) -> Result<ConfluencePage, JiraReadError> {
        let (page, _storage) = self.fetch_page(page_id).await?;
        Ok(page)
    }

    /// Fetch one page and its storage body together; a missing body is an error.
    ///
    /// # Errors
    /// Any transport or response-shape refusal.
    pub async fn page_storage(
        &self,
        page_id: &str,
    ) -> Result<(ConfluencePage, String), JiraReadError> {
        self.fetch_page(page_id).await
    }

    async fn fetch_page(&self, page_id: &str) -> Result<(ConfluencePage, String), JiraReadError> {
        let path = format!("api/v2/pages/{}", encode_segment(page_id));
        let value = self
            .get_json(&path, &[("body-format", "storage".to_owned())])
            .await?;
        let page = parse_page(&value).ok_or_else(malformed_page)?;
        let storage = value
            .get("body")
            .and_then(|body| body.get("storage"))
            .and_then(|storage| storage.get("value"))
            .and_then(Value::as_str)
            .ok_or_else(missing_body)?;
        Ok((page, storage.to_owned()))
    }

    async fn get_pages(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<Value>, JiraReadError> {
        let mut url = self.url(path, query)?;
        let mut items = Vec::new();
        for page_index in 0..MAX_PAGES {
            let value = self.get_json_url(url).await?;
            let Some(results) = value.get("results").and_then(Value::as_array) else {
                return Err(missing_results());
            };
            items.extend(results.iter().cloned());
            let next = value
                .get("_links")
                .and_then(|links| links.get("next"))
                .and_then(Value::as_str)
                .filter(|next| !next.is_empty());
            match next {
                None => return Ok(items),
                Some(next) => {
                    if page_index + 1 >= MAX_PAGES {
                        return Err(JiraReadError::new(
                            JiraReadFailure::Bounded,
                            JiraReadStats::default(),
                            "Confluence list has more than 20 pages",
                        ));
                    }
                    url = self.resolve_next(next)?;
                }
            }
        }
        Err(JiraReadError::new(
            JiraReadFailure::Bounded,
            JiraReadStats::default(),
            "Confluence list has more than 20 pages",
        ))
    }
}

fn escape_cql(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\'', "\\'")
}

fn malformed_space() -> JiraReadError {
    JiraReadError::new(
        JiraReadFailure::Malformed,
        JiraReadStats::default(),
        "Confluence returned a space without a usable id",
    )
}

fn missing_body() -> JiraReadError {
    JiraReadError::new(
        JiraReadFailure::Malformed,
        JiraReadStats::default(),
        "Confluence returned a page without its storage body",
    )
}
