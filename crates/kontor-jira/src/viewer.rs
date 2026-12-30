//! Personal Jira reads for viewer-scoped discovery.
//!
//! The catalog's [`crate::JiraReadOnly`] authenticates with one realm keychain
//! document, so its answers say what the *host* may read. A personal read is
//! the other shape: a [`JiraRelay`] started by the person on their own machine
//! owns their Jira site and credential, and this module only sends it fixed
//! read paths and judges the answers. Kontor never holds the credential, picks
//! the site, or learns the identity from anything but Jira's answers. Which
//! project tooling supplies the relay is not this module's concern.
//!
//! * The site is the immutable cloud id Jira answers at `/_edge/tenant_info`,
//!   never a DNS name.
//! * The account is whatever Jira's `/myself` answers through the relay. A
//!   sweep checks site and account before and after its pages.
//! * The project is its immutable id. A configured key is resolved once, for
//!   the person to confirm; afterwards Jira must answer that id for this
//!   viewer, even when it has no epics, and every issue must carry it.
//! * Epics are hierarchy level 1, in the search and in the result, whatever
//!   the site calls the type.
//! * One relay serves the whole connection, so one credential serves every
//!   request, page and retry. A sweep is complete or it is an error.
//!
//! [`JiraViewer`], [`JiraProject`] and [`JiraViewerSweep`] have no public
//! constructor: the only way to hold one is an answer Jira gave.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::read_only::{
    JiraReadError, JiraReadFailure, JiraReadIssue, JiraReadLimits, JiraReadOnly, JiraReadStats,
    JiraRetryPolicy, valid_jira_id, valid_project_key,
};

/// Jira's hierarchy level for an epic, whatever the site names the type.
pub const JIRA_EPIC_LEVEL: i64 = 1;

/// The unauthenticated path that names a site's immutable cloud id.
pub const JIRA_TENANT_PATH: &str = "_edge/tenant_info";

/// The path that names the account behind the relay's credential.
pub const JIRA_MYSELF_PATH: &str = "rest/api/3/myself";

/// The path prefix of one project, by immutable id or configured key.
pub const JIRA_PROJECT_PATH: &str = "rest/api/3/project/";

const MAX_ACCOUNT_ID: usize = 128;
const MAX_NAME: usize = 255;

/// One read-only GET relayed by the person's own process.
///
/// The relay owns the site and the credential, loads the credential once and
/// keeps it for its whole life, and refuses any path or query outside the
/// fixed reads this module sends.
#[async_trait]
pub trait JiraRelay: Send + Sync {
    /// Read `path` with `query` on the relay's own site and return Jira's
    /// status and body unchanged.
    ///
    /// # Errors
    /// [`JiraReadFailure::Timeout`] or [`JiraReadFailure::Transport`] when no
    /// answer arrived.
    async fn get(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<JiraRelayAnswer, JiraReadFailure>;
}

/// Jira's answer as the relay received it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraRelayAnswer {
    /// The HTTP status.
    pub status: u16,
    /// The `Retry-After` header, when Jira sent one.
    pub retry_after: Option<String>,
    /// The response body.
    pub body: Vec<u8>,
}

/// A Jira-verified viewer: one account on one Jira Cloud site.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JiraViewer {
    cloud_id: String,
    account_id: String,
}

impl JiraViewer {
    /// The site's immutable cloud id.
    #[must_use]
    pub fn cloud_id(&self) -> &str {
        &self.cloud_id
    }

    /// The account id Jira answered for the relay's credential.
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }
}

/// A viewer with the name Jira shows for it, for the person to confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraIdentity {
    viewer: JiraViewer,
    display_name: String,
}

impl JiraIdentity {
    /// The verified viewer.
    #[must_use]
    pub const fn viewer(&self) -> &JiraViewer {
        &self.viewer
    }

    /// Jira's display name for the account; it may change and never
    /// identifies anyone.
    #[must_use]
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
}

/// A project Jira answered for this viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraProject {
    id: String,
    key: String,
    name: String,
}

impl JiraProject {
    /// The immutable project id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The current, mutable project key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The current project name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// One complete, bounded, account-verified epic sweep of one project.
#[derive(Debug, Clone)]
pub struct JiraViewerSweep {
    viewer: JiraViewer,
    project_id: String,
    issues: Vec<JiraReadIssue>,
    stats: JiraReadStats,
}

impl JiraViewerSweep {
    /// The viewer Jira confirmed before and after the pages.
    #[must_use]
    pub const fn viewer(&self) -> &JiraViewer {
        &self.viewer
    }

    /// The immutable project id Jira answered and every issue carried.
    #[must_use]
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// Every level-1 issue Jira returned for this viewer, deduplicated by id.
    #[must_use]
    pub fn issues(&self) -> &[JiraReadIssue] {
        &self.issues
    }

    /// Counters for every request of the sweep.
    #[must_use]
    pub const fn stats(&self) -> &JiraReadStats {
        &self.stats
    }
}

/// One person's connection through one relay.
#[derive(Debug)]
pub struct JiraViewerConnection {
    reader: JiraReadOnly,
}

impl JiraViewerConnection {
    /// Read through `relay` with the given bounds.
    ///
    /// # Errors
    /// Refused limits.
    pub fn new(
        relay: Arc<dyn JiraRelay>,
        limits: JiraReadLimits,
        retry: JiraRetryPolicy,
    ) -> Result<Self, JiraReadError> {
        Ok(Self {
            reader: JiraReadOnly::for_relay(relay, limits, retry)?,
        })
    }

    /// Ask Jira which site the relay reads and who its credential belongs to.
    ///
    /// # Errors
    /// A refusal, or an answer without a supported cloud id or account id.
    pub async fn identify(&self) -> Result<JiraIdentity, JiraReadError> {
        self.identity().await.map(|(identity, _)| identity)
    }

    /// The verified viewer alone.
    ///
    /// # Errors
    /// As [`Self::identify`].
    pub async fn verify(&self) -> Result<JiraViewer, JiraReadError> {
        self.identify().await.map(|identity| identity.viewer)
    }

    /// Resolve a configured project key to the project Jira answers for this
    /// viewer. Use it once, for the person to confirm; sweep by the id.
    ///
    /// # Errors
    /// A malformed key, a refusal, or an answer without a supported project.
    pub async fn resolve_project(&self, key: &str) -> Result<JiraProject, JiraReadError> {
        if !valid_project_key(key) {
            return Err(configuration("the project key is not a Jira project key"));
        }
        self.project(key).await.map(|(project, _)| project)
    }

    /// Read every epic of one project the verified viewer can read.
    ///
    /// Site and account are checked before and after the pages, Jira must
    /// answer the project itself, and every issue must carry `project_id`.
    /// Anything else refuses the whole sweep.
    ///
    /// # Errors
    /// A malformed project id, a changed site or account, an unreadable or
    /// different project, an issue outside the project, or any read refusal
    /// or bound.
    pub async fn sweep_epics(
        &self,
        viewer: &JiraViewer,
        project_id: &str,
    ) -> Result<JiraViewerSweep, JiraReadError> {
        if !valid_jira_id(project_id) {
            return Err(configuration("the project id is not an immutable Jira id"));
        }
        let mut stats = self.confirm(viewer).await?;
        let (project, project_stats) = self
            .project(project_id)
            .await
            .map_err(|error| with_prior(error, &stats))?;
        stats.merge(&project_stats);
        if project.id != project_id {
            return Err(JiraReadError::new(
                JiraReadFailure::Malformed,
                stats,
                "Jira answered another project than the bound id",
            ));
        }
        let search = self
            .reader
            .search_all(&format!(
                "project = {project_id} AND hierarchyLevel = {JIRA_EPIC_LEVEL}"
            ))
            .await
            .map_err(|error| with_prior(error, &stats))?;
        stats.merge(&search.stats);
        if search
            .issues
            .iter()
            .any(|issue| issue.project_id.as_deref() != Some(project_id))
        {
            return Err(JiraReadError::new(
                JiraReadFailure::Malformed,
                stats,
                "Jira answered an issue outside the bound project",
            ));
        }
        let after = self
            .confirm(viewer)
            .await
            .map_err(|error| with_prior(error, &stats))?;
        stats.merge(&after);
        Ok(JiraViewerSweep {
            viewer: viewer.clone(),
            project_id: project_id.to_owned(),
            issues: search
                .issues
                .into_iter()
                .filter(|issue| issue.level == JIRA_EPIC_LEVEL)
                .collect(),
            stats,
        })
    }

    async fn confirm(&self, viewer: &JiraViewer) -> Result<JiraReadStats, JiraReadError> {
        let (current, stats) = self.identity().await?;
        if current.viewer != *viewer {
            return Err(JiraReadError::new(
                JiraReadFailure::Permission,
                stats,
                "the personal Jira connection no longer reads as the verified viewer",
            ));
        }
        Ok(stats)
    }

    async fn identity(&self) -> Result<(JiraIdentity, JiraReadStats), JiraReadError> {
        let (tenant, mut stats) = self.reader.get_json(JIRA_TENANT_PATH, &[]).await?;
        let cloud_id = tenant
            .get("cloudId")
            .and_then(Value::as_str)
            .filter(|id| valid_cloud_id(id))
            .ok_or_else(|| malformed(&stats, "Jira did not answer a supported cloud id"))?
            .to_owned();
        let (myself, myself_stats) = self
            .reader
            .get_json(JIRA_MYSELF_PATH, &[])
            .await
            .map_err(|error| with_prior(error, &stats))?;
        stats.merge(&myself_stats);
        let account_id = myself
            .get("accountId")
            .and_then(Value::as_str)
            .filter(|id| valid_account_id(id))
            .ok_or_else(|| malformed(&stats, "Jira did not answer a supported account id"))?
            .to_owned();
        let display_name = bounded_text(&myself, "displayName").unwrap_or_default();
        Ok((
            JiraIdentity {
                viewer: JiraViewer {
                    cloud_id,
                    account_id,
                },
                display_name,
            },
            stats,
        ))
    }

    async fn project(
        &self,
        id_or_key: &str,
    ) -> Result<(JiraProject, JiraReadStats), JiraReadError> {
        let (value, stats) = self
            .reader
            .get_json(&format!("{JIRA_PROJECT_PATH}{id_or_key}"), &[])
            .await?;
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| valid_jira_id(id));
        let key = value
            .get("key")
            .and_then(Value::as_str)
            .filter(|key| valid_project_key(key));
        let (Some(id), Some(key)) = (id, key) else {
            return Err(malformed(&stats, "Jira did not answer a supported project"));
        };
        Ok((
            JiraProject {
                id: id.to_owned(),
                key: key.to_owned(),
                name: bounded_text(&value, "name").unwrap_or_default(),
            },
            stats,
        ))
    }
}

fn bounded_text(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(|text| {
        text.chars()
            .filter(|c| !c.is_control())
            .take(MAX_NAME)
            .collect()
    })
}

fn configuration(detail: &'static str) -> JiraReadError {
    JiraReadError::new(
        JiraReadFailure::Configuration,
        JiraReadStats::default(),
        detail,
    )
}

fn malformed(stats: &JiraReadStats, detail: &'static str) -> JiraReadError {
    JiraReadError::new(JiraReadFailure::Malformed, stats.clone(), detail)
}

fn with_prior(mut error: JiraReadError, prior: &JiraReadStats) -> JiraReadError {
    let mut merged = prior.clone();
    merged.merge(&error.stats);
    error.stats = Box::new(merged);
    error
}

fn valid_cloud_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        })
}

fn valid_account_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ACCOUNT_ID
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_'))
}

#[cfg(test)]
mod tests;
