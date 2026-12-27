//! Bounded Confluence Cloud client for the local command surface.
//!
//! It reuses the Jira transport limits, credential validation and error
//! vocabulary: HTTPS (or explicit loopback), no redirects, bounded responses,
//! one attempt per write and secrets kept out of debug output.

mod api;
pub mod convert;
mod convert_html;
mod convert_images;
mod entities;
pub mod frontmatter;
pub mod reverse;
mod reverse_html;
mod reverse_protect;
mod transport;

pub use entities::visible_text;

use reqwest::{Client, Method, Url};
use serde_json::{Value, json};

use crate::credentials::{JiraCredentials, direct_credentials};
use crate::read_only::{JiraReadError, JiraReadFailure, JiraReadLimits, JiraReadStats};

/// The largest image attachment accepted for publishing.
pub const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfluenceSpace {
    pub key: String,
    pub name: String,
    pub id: String,
}

pub(crate) struct SpaceInfo {
    pub(crate) id: String,
    pub(crate) homepage_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfluencePage {
    pub id: String,
    pub title: String,
    pub space_key: String,
    pub parent_id: Option<String>,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfluenceFolder {
    pub id: String,
    pub title: String,
    pub space_key: String,
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfluenceChild {
    Page(ConfluencePage),
    Folder(ConfluenceFolder),
}

impl ConfluenceChild {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Page(page) => &page.id,
            Self::Folder(folder) => &folder.id,
        }
    }

    #[must_use]
    pub fn title(&self) -> &str {
        match self {
            Self::Page(page) => &page.title,
            Self::Folder(folder) => &folder.title,
        }
    }

    #[must_use]
    pub fn is_folder(&self) -> bool {
        matches!(self, Self::Folder(_))
    }
}

pub struct ConfluenceClient {
    base: String,
    origin: Url,
    client: Client,
    credentials: JiraCredentials,
    limits: JiraReadLimits,
}

impl std::fmt::Debug for ConfluenceClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConfluenceClient")
            .field("base", &self.base)
            .field("credential", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl ConfluenceClient {
    /// Build a client with directly supplied e-mail and API token.
    ///
    /// # Errors
    /// Refuses a non-HTTPS (outside loopback) or credential-bearing address,
    /// unsupported credentials or out-of-range limits.
    pub fn with_credentials(
        endpoint: impl Into<String>,
        email: impl Into<String>,
        api_token: impl Into<String>,
        limits: JiraReadLimits,
    ) -> Result<Self, JiraReadError> {
        let base = validated_endpoint(endpoint.into().trim())?;
        let origin = Url::parse(&format!("{base}/")).map_err(|_| configuration("endpoint URL"))?;
        validate_limits(limits)?;
        let credentials = direct_credentials(email.into(), api_token.into()).map_err(|_| {
            JiraReadError::new(
                JiraReadFailure::Credential,
                JiraReadStats::default(),
                "the supplied credential is not supported",
            )
        })?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(limits.connect_timeout)
            .timeout(limits.request_timeout)
            .build()
            .map_err(|_| configuration("client"))?;
        Ok(Self {
            base,
            origin,
            client,
            credentials,
            limits,
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base
    }

    #[must_use]
    pub fn limits(&self) -> JiraReadLimits {
        self.limits
    }

    #[must_use]
    pub fn page_url(&self, page_id: &str) -> String {
        format!("{}/pages/viewpage.action?pageId={page_id}", self.base)
    }

    #[must_use]
    pub fn history_url(&self, page_id: &str) -> String {
        format!(
            "{}/pages/viewpreviousversions.action?pageId={page_id}",
            self.base
        )
    }

    #[must_use]
    pub fn is_on_site(&self, url: &Url) -> bool {
        transport::same_origin(url, &self.origin)
            && url.username().is_empty()
            && url.password().is_none()
    }

    /// Create or replace an attachment in one call (PUT, file and minorEdit).
    ///
    /// # Errors
    /// Any transport, permission, refusal or response-shape failure.
    pub async fn upload_attachment(
        &self,
        page_id: &str,
        filename: &str,
        bytes: &[u8],
        content_type: &str,
    ) -> Result<(), JiraReadError> {
        let path = format!(
            "rest/api/content/{}/child/attachment",
            encode_segment(page_id)
        );
        let boundary = "----KontorConfluenceBoundary7MA4YWxkTrZu0gW";
        let safe_name = filename.replace(['"', '\\', '\r', '\n'], "_");
        let mut body = Vec::with_capacity(bytes.len() + 384);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"file\"; filename=\"{safe_name}\"\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            b"Content-Disposition: form-data; name=\"minorEdit\"\r\n\r\ntrue\r\n",
        );
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let url = self.url(&path, &[])?;
        let response = self
            .send(
                Method::PUT,
                url,
                Some(body),
                Some(format!("multipart/form-data; boundary={boundary}")),
                Some("nocheck"),
            )
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.failure_from_response(response).await);
        }
        let stats = JiraReadStats {
            requests: 1,
            last_status: Some(status.as_u16()),
            ..JiraReadStats::default()
        };
        let _ = self.read_bounded(response, &stats).await?;
        Ok(())
    }

    /// Create a page and return the page the server answered with.
    ///
    /// # Errors
    /// Any transport, refusal or unreadable accepted answer.
    pub async fn create_page(
        &self,
        space_key: &str,
        title: &str,
        content: &str,
        parent_id: Option<&str>,
    ) -> Result<ConfluencePage, JiraReadError> {
        let Some(space) = self.space_info(space_key).await? else {
            return Err(JiraReadError::new(
                JiraReadFailure::NotFound,
                JiraReadStats::default(),
                format!("Confluence space '{space_key}' was not found"),
            ));
        };
        let mut body = json!({
            "spaceId": space.id,
            "status": "current",
            "title": title,
            "body": {"representation": "storage", "value": content},
        });
        if let Some(parent) = parent_id {
            body["parentId"] = json!(parent);
        }
        let (value, status) = self.write_json(Method::POST, "api/v2/pages", &body).await?;
        parse_page(&value).ok_or_else(|| accepted_unreadable(status))
    }

    /// Update a page (version + 1) and return the page the server answered with.
    ///
    /// # Errors
    /// Any transport, refusal or unreadable accepted answer.
    pub async fn update_page(
        &self,
        page_id: &str,
        title: &str,
        content: &str,
        version: u32,
    ) -> Result<ConfluencePage, JiraReadError> {
        let path = format!("api/v2/pages/{}", encode_segment(page_id));
        let body = json!({
            "id": page_id,
            "status": "current",
            "title": title,
            "body": {"representation": "storage", "value": content},
            "version": {"number": version + 1},
        });
        let (value, status) = self.write_json(Method::PUT, &path, &body).await?;
        parse_page(&value).ok_or_else(|| accepted_unreadable(status))
    }
}

fn validated_endpoint(raw: &str) -> Result<String, JiraReadError> {
    if raw.is_empty() {
        return Err(configuration("empty endpoint"));
    }
    let mut url = Url::parse(raw).map_err(|_| configuration("endpoint URL"))?;
    let loopback = url
        .host_str()
        .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1"));
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(JiraReadError::new(
            JiraReadFailure::Configuration,
            JiraReadStats::default(),
            "the Confluence address must use HTTPS (or explicit loopback HTTP)",
        ));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(JiraReadError::new(
            JiraReadFailure::Configuration,
            JiraReadStats::default(),
            "the Confluence address may not contain credentials, query or fragment",
        ));
    }
    let trimmed = url.path().trim_end_matches('/').to_owned();
    url.set_path(if trimmed.is_empty() { "/" } else { &trimmed });
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn validate_limits(limits: JiraReadLimits) -> Result<(), JiraReadError> {
    if limits.max_response_bytes < 1024
        || limits.max_response_bytes > 64 * 1024 * 1024
        || limits.connect_timeout.is_zero()
        || limits.request_timeout.is_zero()
    {
        return Err(configuration("limits"));
    }
    Ok(())
}

fn configuration(detail: &'static str) -> JiraReadError {
    JiraReadError::new(
        JiraReadFailure::Configuration,
        JiraReadStats::default(),
        match detail {
            "endpoint URL" => "the Confluence address is not an absolute URL",
            "client" => "the Confluence client could not be built",
            "limits" => "a Confluence limit is outside its supported range",
            "request URL" => "a Confluence request path could not be formed",
            "request origin" => "a Confluence request may not leave the configured origin",
            "pagination link" => "a Confluence list page link is not a usable path",
            "pagination origin" => "a Confluence list page link leaves the configured site",
            "pagination path" => "a Confluence list page link leaves the configured base path",
            "address URL" => "the Confluence address is not an absolute URL",
            "empty endpoint" => "the Confluence address is empty",
            _ => "the Confluence configuration is invalid",
        },
    )
}

fn malformed_page() -> JiraReadError {
    JiraReadError::new(
        JiraReadFailure::Malformed,
        JiraReadStats::default(),
        "Confluence returned a page without a usable id and title",
    )
}

fn accepted_unreadable(status: u16) -> JiraReadError {
    JiraReadError::with_status(
        JiraReadFailure::Malformed,
        status,
        JiraReadStats::default(),
        "Confluence accepted the request but the page could not be read",
    )
}

fn encode_segment(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or("").to_owned()
}

fn parse_page(item: &Value) -> Option<ConfluencePage> {
    let object = item.as_object()?;
    let id = text(object.get("id"));
    let title = text(object.get("title"));
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let space_key = object
        .get("space")
        .and_then(|space| space.get("key"))
        .map(|value| text(Some(value)))
        .unwrap_or_default();
    let version = object
        .get("version")
        .and_then(|version| version.get("number"))
        .and_then(Value::as_u64)
        .map_or(0, |number| number as u32);
    let parent_id = parse_parent_id(object);
    Some(ConfluencePage {
        id,
        title,
        space_key,
        parent_id,
        version,
    })
}

fn parse_folder(item: &Value) -> Option<ConfluenceFolder> {
    let object = item.as_object()?;
    let id = text(object.get("id"));
    let title = text(object.get("title"));
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let space_key = object
        .get("space")
        .and_then(|space| space.get("key"))
        .map(|value| text(Some(value)))
        .unwrap_or_default();
    Some(ConfluenceFolder {
        id,
        title,
        space_key,
        parent_id: parse_parent_id(object),
    })
}

fn parse_parent_id(object: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(value) = object.get("parentId") {
        return value
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
    }
    object
        .get("ancestors")
        .and_then(Value::as_array)
        .and_then(|ancestors| ancestors.last())
        .and_then(|ancestor| ancestor.get("id"))
        .map(|value| text(Some(value)))
        .filter(|id| !id.is_empty())
}

fn malformed_folder() -> JiraReadError {
    JiraReadError::new(
        JiraReadFailure::Malformed,
        JiraReadStats::default(),
        "Confluence returned a folder without a usable id and title",
    )
}

fn missing_results() -> JiraReadError {
    JiraReadError::new(
        JiraReadFailure::Malformed,
        JiraReadStats::default(),
        "Confluence response is missing the results list",
    )
}
