//! Viewer-scoped workstream discovery for My work.
//!
//! This is deliberately not the observational catalog. The catalog keeps a
//! prior fact through permission loss so historical accounting stays honest;
//! a viewer's visibility must do the opposite. Here a complete, account-verified
//! sweep replaces the previous answer, a failure removes it, and an answer older
//! than the stale-permission window is denied. Nothing in this module touches
//! the catalog store, so historical accounting is unchanged.
//!
//! A workstream is visible when at least one epic the viewer can read carries
//! exactly one valid `ws:<key>` label. Registration is not required, and
//! nothing about an unreadable sibling exists to keep: a view holds keys and
//! counts of the viewer's own epics only, partitioned by Jira site, account and
//! immutable project id.
//!
//! A view is built only from a [`JiraViewerSweep`], which only a Jira answer
//! can produce, and is read only with a [`JiraViewer`] Jira verified.
//!
//! A failed sweep that carries Jira's backoff (`Retry-After`, or the reader's
//! own exhausted retry delay) holds its scope until that deadline: no sweep
//! starts before it, and the scope stays withheld meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kontor_core::id::Timestamp;
use kontor_jira::{
    JiraReadError, JiraReadFailure, JiraViewer, JiraViewerConnection, JiraViewerSweep,
};

use crate::config::valid_workstream;

/// The default longest time a verified view may be shown without a newer
/// complete sweep. It is the demonstrated upper bound on revocation lag.
pub const DEFAULT_VIEWER_STALE_WINDOW: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ViewerScope {
    cloud_id: String,
    account_id: String,
    project_id: String,
}

impl ViewerScope {
    fn of(viewer: &JiraViewer, project_id: &str) -> Self {
        Self {
            cloud_id: viewer.cloud_id().to_owned(),
            account_id: viewer.account_id().to_owned(),
            project_id: project_id.to_owned(),
        }
    }

    fn belongs_to(&self, viewer: &JiraViewer) -> bool {
        self.cloud_id == viewer.cloud_id() && self.account_id == viewer.account_id()
    }
}

/// The workstreams one viewer can see in one project of one site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerWorkstreamView {
    scope: ViewerScope,
    workstreams: BTreeSet<String>,
    unlabelled: usize,
    conflicting: usize,
    invalid: usize,
}

impl ViewerWorkstreamView {
    /// Project one verified sweep. The sweep holds only actual level-1 epics; a
    /// label never makes an issue an epic, and a title, plan or session never
    /// makes a membership.
    #[must_use]
    pub fn from_sweep(sweep: &JiraViewerSweep) -> Self {
        let mut view = Self {
            scope: ViewerScope::of(sweep.viewer(), sweep.project_id()),
            workstreams: BTreeSet::new(),
            unlabelled: 0,
            conflicting: 0,
            invalid: 0,
        };
        for issue in sweep.issues() {
            let mut keys = issue
                .labels
                .iter()
                .filter_map(|label| label.strip_prefix("ws:"));
            match (keys.next(), keys.next()) {
                (None, _) => view.unlabelled += 1,
                (Some(_), Some(_)) => view.conflicting += 1,
                (Some(key), None) if valid_workstream(key) => {
                    view.workstreams.insert(key.to_owned());
                }
                (Some(_), None) => view.invalid += 1,
            }
        }
        view
    }

    /// The Jira site's immutable cloud id.
    #[must_use]
    pub fn cloud_id(&self) -> &str {
        &self.scope.cloud_id
    }

    /// The immutable project id.
    #[must_use]
    pub fn project_id(&self) -> &str {
        &self.scope.project_id
    }

    /// The visible workstream keys, sorted.
    pub fn workstreams(&self) -> impl Iterator<Item = &str> {
        self.workstreams.iter().map(String::as_str)
    }

    /// The viewer's epics without a `ws:` label.
    #[must_use]
    pub const fn unlabelled_epics(&self) -> usize {
        self.unlabelled
    }

    /// The viewer's epics with more than one `ws:` label.
    #[must_use]
    pub const fn conflicting_epics(&self) -> usize {
        self.conflicting
    }

    /// The viewer's epics whose one `ws:` label is not a valid key.
    #[must_use]
    pub const fn invalid_epics(&self) -> usize {
        self.invalid
    }
}

/// What My work may show for one viewer and project right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerWorkstreamRead {
    /// A complete verified view inside the stale window.
    Ready(ViewerWorkstreamView),
    /// Nothing verified to show: never swept, invalidated, expired or still
    /// refreshing.
    Pending,
    /// Jira refused this viewer's access or the connection has no token.
    NoAccess,
    /// The last sweep failed or was incomplete; nothing older is shown.
    Unavailable,
}

/// The outcome of committing one refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerCommit {
    /// The sweep replaced the previous view.
    Published,
    /// The refresh failed and the scope now shows nothing.
    Cleared,
    /// An invalidation or a newer refresh superseded this one; nothing changed.
    Fenced,
}

/// A started refresh. Commit it once; an invalidation in between fences it.
#[derive(Debug)]
pub struct ViewerRefresh {
    scope: ViewerScope,
    generation: u64,
    started: Instant,
    /// The real clock at `begin`, so a commit knows how long the sweep took.
    clock: Instant,
}

#[derive(Debug)]
enum Answer {
    None,
    Ready {
        verified_at: Instant,
        view: ViewerWorkstreamView,
    },
    NoAccess,
    Unavailable,
}

/// A backoff deadline, or one too far to represent, which never comes.
#[derive(Debug, Clone, Copy)]
enum Hold {
    Until(Instant),
    Forever,
}

impl Hold {
    fn remaining(self, now: Instant) -> Option<Duration> {
        match self {
            Self::Until(deadline) => deadline
                .checked_duration_since(now)
                .filter(|left| !left.is_zero()),
            Self::Forever => Some(Duration::MAX),
        }
    }
}

#[derive(Debug)]
struct Slot {
    generation: u64,
    refreshing_since: Option<Instant>,
    /// Jira's backoff from the last failed sweep: no sweep before it.
    not_before: Option<Hold>,
    answer: Answer,
}

#[derive(Debug, Default)]
struct CacheState {
    next_generation: u64,
    slots: BTreeMap<ViewerScope, Slot>,
}

/// The private in-memory cache of viewer views, one slot per site, account
/// and project. A restart starts empty; nothing is written to disk.
#[derive(Debug)]
pub struct ViewerWorkstreamCache {
    stale_window: Duration,
    state: Mutex<CacheState>,
}

impl ViewerWorkstreamCache {
    /// A cache whose views expire `stale_window` after their sweep began.
    #[must_use]
    pub fn new(stale_window: Duration) -> Self {
        Self {
            stale_window,
            state: Mutex::new(CacheState::default()),
        }
    }

    /// What this viewer may see for `project_id` at `now`. It never calls Jira.
    pub fn read(
        &self,
        viewer: &JiraViewer,
        project_id: &str,
        now: Instant,
    ) -> ViewerWorkstreamRead {
        let mut state = self.state();
        let Some(slot) = state.slots.get_mut(&ViewerScope::of(viewer, project_id)) else {
            return ViewerWorkstreamRead::Pending;
        };
        match &slot.answer {
            Answer::Ready { verified_at, view } => {
                if now.saturating_duration_since(*verified_at) < self.stale_window {
                    ViewerWorkstreamRead::Ready(view.clone())
                } else {
                    slot.answer = Answer::None;
                    ViewerWorkstreamRead::Pending
                }
            }
            Answer::None => ViewerWorkstreamRead::Pending,
            Answer::NoAccess => ViewerWorkstreamRead::NoAccess,
            Answer::Unavailable => ViewerWorkstreamRead::Unavailable,
        }
    }

    /// How long a verified view of this scope stays valid from `now`; `None`
    /// when there is no current view. A view's validity counts from its own
    /// sweep, never from a later read.
    pub fn valid_for(
        &self,
        viewer: &JiraViewer,
        project_id: &str,
        now: Instant,
    ) -> Option<Duration> {
        match &self
            .state()
            .slots
            .get(&ViewerScope::of(viewer, project_id))?
            .answer
        {
            Answer::Ready { verified_at, .. } => self
                .stale_window
                .checked_sub(now.saturating_duration_since(*verified_at))
                .filter(|left| !left.is_zero()),
            _ => None,
        }
    }

    /// How long this scope must still wait for Jira's backoff at `now`;
    /// `None` when no backoff holds it.
    pub fn retry_after(
        &self,
        viewer: &JiraViewer,
        project_id: &str,
        now: Instant,
    ) -> Option<Duration> {
        self.state()
            .slots
            .get(&ViewerScope::of(viewer, project_id))?
            .not_before?
            .remaining(now)
    }

    /// Start a refresh, or `None` when one for the same scope is already
    /// running or Jira's backoff still holds it. A refresh outstanding for a
    /// whole stale window is abandoned and a new one fences it.
    pub fn begin(
        &self,
        viewer: &JiraViewer,
        project_id: &str,
        now: Instant,
    ) -> Option<ViewerRefresh> {
        let mut state = self.state();
        state.next_generation += 1;
        let generation = state.next_generation;
        let scope = ViewerScope::of(viewer, project_id);
        let slot = state.slots.entry(scope.clone()).or_insert(Slot {
            generation: 0,
            refreshing_since: None,
            not_before: None,
            answer: Answer::None,
        });
        if slot
            .refreshing_since
            .is_some_and(|since| now.saturating_duration_since(since) < self.stale_window)
            || slot
                .not_before
                .is_some_and(|hold| hold.remaining(now).is_some())
        {
            return None;
        }
        slot.generation = generation;
        slot.refreshing_since = Some(now);
        Some(ViewerRefresh {
            scope,
            generation,
            started: now,
            clock: Instant::now(),
        })
    }

    /// Publish a complete sweep or clear the scope on failure. A sweep for
    /// another viewer or project than the refresh names clears it too.
    pub fn commit(
        &self,
        refresh: ViewerRefresh,
        result: Result<&JiraViewerSweep, &JiraReadError>,
    ) -> ViewerCommit {
        let mut state = self.state();
        let Some(slot) = state
            .slots
            .get_mut(&refresh.scope)
            .filter(|slot| slot.generation == refresh.generation)
        else {
            return ViewerCommit::Fenced;
        };
        slot.refreshing_since = None;
        slot.not_before = None;
        match result {
            Ok(sweep) if ViewerScope::of(sweep.viewer(), sweep.project_id()) == refresh.scope => {
                slot.answer = Answer::Ready {
                    verified_at: refresh.started,
                    view: ViewerWorkstreamView::from_sweep(sweep),
                };
                ViewerCommit::Published
            }
            Ok(_) => {
                slot.answer = Answer::Unavailable;
                ViewerCommit::Cleared
            }
            Err(error) => {
                // The sweep ended about now on the caller's clock; Jira's
                // deadline counts from there.
                let finished = refresh
                    .started
                    .checked_add(refresh.clock.elapsed())
                    .unwrap_or(refresh.started);
                slot.not_before = backoff(error).map(|wait| {
                    finished
                        .checked_add(wait)
                        .map_or(Hold::Forever, Hold::Until)
                });
                slot.answer = match error.failure {
                    JiraReadFailure::Permission
                    | JiraReadFailure::NotFound
                    | JiraReadFailure::Credential => Answer::NoAccess,
                    _ => Answer::Unavailable,
                };
                ViewerCommit::Cleared
            }
        }
    }

    /// Sweep one project for one viewer and commit the answer; `None` when a
    /// refresh for that scope is already running.
    pub async fn refresh(
        &self,
        connection: &JiraViewerConnection,
        viewer: &JiraViewer,
        project_id: &str,
        now: Instant,
    ) -> Option<ViewerCommit> {
        let refresh = self.begin(viewer, project_id, now)?;
        let result = connection.sweep_epics(viewer, project_id).await;
        Some(self.commit(refresh, result.as_ref()))
    }

    /// Forget every project of one viewer and fence its running refreshes:
    /// sign-out, disconnect, account change or lost authorization.
    pub fn invalidate_viewer(&self, viewer: &JiraViewer) {
        self.state()
            .slots
            .retain(|scope, _| !scope.belongs_to(viewer));
    }

    /// Forget everything and fence every running refresh.
    pub fn invalidate_all(&self) {
        self.state().slots.clear();
    }

    fn state(&self) -> MutexGuard<'_, CacheState> {
        // A panic while holding the lock leaves nothing trustworthy: fail
        // closed by forgetting every view.
        self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            state.slots.clear();
            state
        })
    }
}

/// What remains of a failed read's backoff deadline: the reader sets it from
/// Jira's `Retry-After`, or from its own retry delay when Jira sent none.
fn backoff(error: &JiraReadError) -> Option<Duration> {
    let until = error.backoff_until.as_deref()?.parse::<Timestamp>().ok()?;
    Duration::try_from(until.duration_since(Timestamp::now()))
        .ok()
        .filter(|wait| !wait.is_zero())
}

impl Default for ViewerWorkstreamCache {
    fn default() -> Self {
        Self::new(DEFAULT_VIEWER_STALE_WINDOW)
    }
}
