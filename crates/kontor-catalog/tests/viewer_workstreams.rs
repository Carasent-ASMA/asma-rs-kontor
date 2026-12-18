//! Viewer-scoped workstream discovery: isolation between viewers, sites and
//! projects, label rules, revocation, failures without stale fallback, late
//! responses, invalidation during pagination and expiry. Each viewer reads
//! through its own scripted relay with synthetic sites, accounts and projects.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use kontor_catalog::viewer_workstreams::{
    ViewerCommit, ViewerWorkstreamCache, ViewerWorkstreamRead, ViewerWorkstreamView,
};
use kontor_jira::{
    JIRA_MYSELF_PATH, JIRA_PROJECT_PATH, JIRA_TENANT_PATH, JiraReadFailure, JiraReadLimits,
    JiraRelay, JiraRelayAnswer, JiraRetryPolicy, JiraViewer, JiraViewerConnection,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

const SITE_1: &str = "0f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b";
const SITE_2: &str = "1a2b3c4d-5e6f-4a1b-8c2d-3e4f5a6b7c8d";
const P1: &str = "10001";
const P2: &str = "10002";
const WINDOW: Duration = Duration::from_secs(60);

/// A project id and its search answers in order.
type ProjectAnswers = (&'static str, Vec<(u16, Value)>);

/// One person's relay: a fixed site and account, and search answers per
/// project in order (the last repeats).
struct Relay {
    site: &'static str,
    account: &'static str,
    searches: Mutex<Vec<ProjectAnswers>>,
    hold_second_page: Option<Arc<Notify>>,
}

impl Relay {
    fn new(site: &'static str, account: &'static str) -> Self {
        Self {
            site,
            account,
            searches: Mutex::new(Vec::new()),
            hold_second_page: None,
        }
    }

    fn answers(self, project: &'static str, answers: Vec<(u16, Value)>) -> Self {
        self.searches.lock().unwrap().push((project, answers));
        self
    }
}

fn body(status: u16, value: &Value) -> JiraRelayAnswer {
    JiraRelayAnswer {
        status,
        retry_after: None,
        body: serde_json::to_vec(value).unwrap(),
    }
}

#[async_trait]
impl JiraRelay for Relay {
    async fn get(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<JiraRelayAnswer, JiraReadFailure> {
        if path == JIRA_TENANT_PATH {
            return Ok(body(200, &json!({"cloudId": self.site})));
        }
        if path == JIRA_MYSELF_PATH {
            return Ok(body(200, &json!({"accountId": self.account})));
        }
        if let Some(project) = path.strip_prefix(JIRA_PROJECT_PATH) {
            return Ok(body(
                200,
                &json!({"id": project, "key": "SYN", "name": "Synthetic"}),
            ));
        }
        let jql = &query.iter().find(|(name, _)| name == "jql").unwrap().1;
        if query.iter().any(|(name, _)| name == "nextPageToken")
            && let Some(hold) = &self.hold_second_page
        {
            hold.notified().await;
        }
        let mut searches = self.searches.lock().unwrap();
        let (_, answers) = searches
            .iter_mut()
            .find(|(project, _)| *jql == format!("project = {project} AND hierarchyLevel = 1"))
            .unwrap_or_else(|| panic!("no answer for {jql}"));
        let (status, value) = if answers.len() > 1 {
            answers.remove(0)
        } else {
            answers[0].clone()
        };
        Ok(body(status, &value))
    }
}

fn connect(relay: Relay) -> JiraViewerConnection {
    let limits = JiraReadLimits {
        max_issues: 100,
        max_pages: 10,
        page_size: 50,
        ..JiraReadLimits::default()
    };
    let retry = JiraRetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
        max_retry_after: Duration::from_secs(1),
    };
    JiraViewerConnection::new(Arc::new(relay), limits, retry).unwrap()
}

fn issue(id: &str, project: &str, level: i64, labels: &[&str]) -> Value {
    json!({
        "id": id,
        "key": format!("SYN-{id}"),
        "fields": {
            "issuetype": {"name": if level == 1 { "Epic" } else { "Story" }, "hierarchyLevel": level},
            "project": {"id": project, "key": "SYN"},
            "summary": format!("Synthetic {id}"),
            "labels": labels,
            "status": {"name": "In Progress", "statusCategory": {"key": "indeterminate"}},
            "updated": "2026-10-25T10:00:00.000+0100"
        }
    })
}

fn epic(id: &str, project: &str, labels: &[&str]) -> Value {
    issue(id, project, 1, labels)
}

fn page(issues: Vec<Value>) -> (u16, Value) {
    (200, json!({"issues": issues, "isLast": true}))
}

fn ready(read: ViewerWorkstreamRead) -> ViewerWorkstreamView {
    match read {
        ViewerWorkstreamRead::Ready(view) => view,
        other => panic!("expected a ready view, got {other:?}"),
    }
}

fn keys(view: &ViewerWorkstreamView) -> Vec<&str> {
    view.workstreams().collect()
}

async fn viewer(connection: &JiraViewerConnection) -> JiraViewer {
    connection.verify().await.expect("Jira verifies the relay")
}

#[tokio::test]
async fn two_viewers_on_one_host_see_only_what_each_can_read() {
    // A reads alpha, shared and an unlabelled epic; B reads beta and shared.
    // Alpha's restricted sibling never reaches B, so nothing of it can leak.
    let a_conn = connect(Relay::new(SITE_1, "account-a").answers(
        P1,
        vec![page(vec![
            epic("1", P1, &["ws:alpha"]),
            epic("2", P1, &["ws:shared"]),
            epic("5", P1, &[]),
        ])],
    ));
    let b_conn = connect(Relay::new(SITE_1, "account-b").answers(
        P1,
        vec![page(vec![
            epic("3", P1, &["ws:beta"]),
            epic("2", P1, &["ws:shared"]),
        ])],
    ));
    let (a, b) = (viewer(&a_conn).await, viewer(&b_conn).await);
    let cache = ViewerWorkstreamCache::new(WINDOW);
    let now = Instant::now();
    assert_eq!(cache.read(&a, P1, now), ViewerWorkstreamRead::Pending);
    assert_eq!(
        cache.refresh(&a_conn, &a, P1, now).await,
        Some(ViewerCommit::Published)
    );
    assert_eq!(
        cache.refresh(&b_conn, &b, P1, now).await,
        Some(ViewerCommit::Published)
    );

    let a_view = ready(cache.read(&a, P1, now));
    let b_view = ready(cache.read(&b, P1, now));
    assert_eq!(keys(&a_view), vec!["alpha", "shared"]);
    assert_eq!(a_view.unlabelled_epics(), 1);
    assert_eq!(keys(&b_view), vec!["beta", "shared"]);
    assert_eq!(b_view.unlabelled_epics(), 0);

    // Signing A out forgets A at once and leaves B untouched.
    cache.invalidate_viewer(&a);
    assert_eq!(cache.read(&a, P1, now), ViewerWorkstreamRead::Pending);
    assert_eq!(
        keys(&ready(cache.read(&b, P1, now))),
        vec!["beta", "shared"]
    );
}

#[tokio::test]
async fn colliding_keys_stay_separate_across_projects_and_sites() {
    let site_1 = connect(
        Relay::new(SITE_1, "account-a")
            .answers(P1, vec![page(vec![epic("1", P1, &["ws:alpha"])])])
            .answers(
                P2,
                vec![page(vec![
                    epic("2", P2, &["ws:alpha"]),
                    epic("3", P2, &["ws:gamma"]),
                ])],
            ),
    );
    let site_2 = connect(Relay::new(SITE_2, "account-a").answers(P1, vec![page(vec![])]));
    let (on_1, on_2) = (viewer(&site_1).await, viewer(&site_2).await);
    assert_eq!(on_1.account_id(), on_2.account_id());
    assert_ne!(on_1, on_2, "one account on two sites is two viewers");
    let cache = ViewerWorkstreamCache::new(WINDOW);
    let now = Instant::now();
    for (connection, who, project) in [
        (&site_1, &on_1, P1),
        (&site_1, &on_1, P2),
        (&site_2, &on_2, P1),
    ] {
        assert_eq!(
            cache.refresh(connection, who, project, now).await,
            Some(ViewerCommit::Published)
        );
    }
    let p1 = ready(cache.read(&on_1, P1, now));
    let p2 = ready(cache.read(&on_1, P2, now));
    let other_site = ready(cache.read(&on_2, P1, now));
    assert_eq!(
        (p1.cloud_id(), p1.project_id(), keys(&p1)),
        (SITE_1, P1, vec!["alpha"])
    );
    assert_eq!((p2.project_id(), keys(&p2)), (P2, vec!["alpha", "gamma"]));
    assert_eq!(
        (other_site.cloud_id(), keys(&other_site)),
        (SITE_2, Vec::<&str>::new())
    );

    cache.invalidate_viewer(&on_1);
    assert_eq!(cache.read(&on_1, P2, now), ViewerWorkstreamRead::Pending);
    assert_eq!(other_site, ready(cache.read(&on_2, P1, now)));
}

#[tokio::test]
async fn only_actual_epics_with_one_valid_key_make_a_workstream() {
    let connection = connect(Relay::new(SITE_1, "account-a").answers(
        P1,
        vec![page(vec![
            epic("1", P1, &["ws:alpha", "frontend"]),
            // Valid but in no registry: still discovered, with the key as its name.
            epic("2", P1, &["ws:brand-new"]),
            epic("3", P1, &["team-x"]),
            epic("4", P1, &["ws:alpha", "ws:beta"]),
            epic("5", P1, &["ws:Bad_Key"]),
            epic("6", P1, &["ws:"]),
            issue("7", P1, 0, &["ws:story-only"]),
            issue("8", P1, -1, &["ws:subtask-only"]),
        ])],
    ));
    let who = viewer(&connection).await;
    let view = ViewerWorkstreamView::from_sweep(&connection.sweep_epics(&who, P1).await.unwrap());
    assert_eq!(keys(&view), vec!["alpha", "brand-new"]);
    assert_eq!(view.unlabelled_epics(), 1);
    assert_eq!(view.conflicting_epics(), 1);
    assert_eq!(view.invalid_epics(), 2);
}

#[tokio::test]
async fn revocation_without_an_issue_edit_removes_the_epic_then_the_workstream() {
    // The issues never change; only what this viewer may read does.
    let connection = connect(Relay::new(SITE_1, "account-a").answers(
        P1,
        vec![
            page(vec![
                epic("1", P1, &["ws:alpha"]),
                epic("2", P1, &["ws:alpha"]),
                epic("3", P1, &["ws:beta"]),
            ]),
            page(vec![epic("1", P1, &["ws:alpha"])]),
            page(vec![]),
        ],
    ));
    let who = viewer(&connection).await;
    let cache = ViewerWorkstreamCache::new(WINDOW);
    let now = Instant::now();
    let mut seen = Vec::new();
    for _ in 0..3 {
        assert_eq!(
            cache.refresh(&connection, &who, P1, now).await,
            Some(ViewerCommit::Published)
        );
        seen.push(keys(&ready(cache.read(&who, P1, now))).join(","));
    }
    assert_eq!(seen, vec!["alpha,beta", "alpha", ""]);
}

#[tokio::test]
async fn a_failed_refresh_clears_the_scope_without_stale_fallback() {
    let partial = (
        200,
        json!({"issues": [epic("9", P1, &["ws:alpha"])], "isLast": false}),
    );
    let stray = page(vec![epic("9", P2, &["ws:alpha"])]);
    let cases = [
        ("401", (401, json!({})), ViewerWorkstreamRead::NoAccess),
        ("403", (403, json!({})), ViewerWorkstreamRead::NoAccess),
        ("404", (404, json!({})), ViewerWorkstreamRead::NoAccess),
        ("429", (429, json!({})), ViewerWorkstreamRead::Unavailable),
        ("500", (500, json!({})), ViewerWorkstreamRead::Unavailable),
        ("partial", partial, ViewerWorkstreamRead::Unavailable),
        (
            "outside the project",
            stray,
            ViewerWorkstreamRead::Unavailable,
        ),
    ];
    for (name, failure, expected) in cases {
        let connection = connect(
            Relay::new(SITE_1, "account-a")
                .answers(P1, vec![page(vec![epic("1", P1, &["ws:alpha"])]), failure]),
        );
        let who = viewer(&connection).await;
        let cache = ViewerWorkstreamCache::new(WINDOW);
        let now = Instant::now();
        assert_eq!(
            cache.refresh(&connection, &who, P1, now).await,
            Some(ViewerCommit::Published),
            "{name}"
        );
        assert_eq!(
            cache.refresh(&connection, &who, P1, now).await,
            Some(ViewerCommit::Cleared),
            "{name}"
        );
        assert_eq!(cache.read(&who, P1, now), expected, "{name}");
    }
}

#[tokio::test]
async fn late_and_superseded_refreshes_are_fenced() {
    let connection = connect(
        Relay::new(SITE_1, "account-a")
            .answers(P1, vec![page(vec![epic("1", P1, &["ws:alpha"])])])
            .answers(P2, vec![page(vec![epic("2", P2, &["ws:beta"])])]),
    );
    let who = viewer(&connection).await;
    let sweep = connection.sweep_epics(&who, P1).await.unwrap();
    let cache = ViewerWorkstreamCache::new(WINDOW);
    let now = Instant::now();

    // Sign-out while the sweep was in flight: the late answer lands nowhere.
    let late = cache.begin(&who, P1, now).unwrap();
    cache.invalidate_viewer(&who);
    assert_eq!(cache.commit(late, Ok(&sweep)), ViewerCommit::Fenced);
    assert_eq!(cache.read(&who, P1, now), ViewerWorkstreamRead::Pending);

    // A running refresh deduplicates; one abandoned for a whole window is
    // superseded, and its late answer is fenced.
    let stuck = cache.begin(&who, P1, now).unwrap();
    assert!(cache.begin(&who, P1, now + WINDOW / 2).is_none());
    let later = now + WINDOW;
    let fresh = cache.begin(&who, P1, later).unwrap();
    assert_eq!(cache.commit(stuck, Ok(&sweep)), ViewerCommit::Fenced);
    assert_eq!(cache.read(&who, P1, later), ViewerWorkstreamRead::Pending);
    assert_eq!(cache.commit(fresh, Ok(&sweep)), ViewerCommit::Published);
    assert_eq!(keys(&ready(cache.read(&who, P1, later))), vec!["alpha"]);

    // A clear-all fences too.
    let pending = cache.begin(&who, P1, later).unwrap();
    cache.invalidate_all();
    assert_eq!(cache.commit(pending, Ok(&sweep)), ViewerCommit::Fenced);
    assert_eq!(cache.read(&who, P1, later), ViewerWorkstreamRead::Pending);

    // Another project's sweep never fills this project's slot.
    let other = connection.sweep_epics(&who, P2).await.unwrap();
    let mismatched = cache.begin(&who, P1, later).unwrap();
    assert_eq!(cache.commit(mismatched, Ok(&other)), ViewerCommit::Cleared);
    assert_eq!(
        cache.read(&who, P1, later),
        ViewerWorkstreamRead::Unavailable
    );
    assert_eq!(cache.read(&who, P2, later), ViewerWorkstreamRead::Pending);
}

#[tokio::test]
async fn sign_out_during_pagination_fences_the_sweep() {
    let hold = Arc::new(Notify::new());
    let mut relay = Relay::new(SITE_1, "account-a").answers(
        P1,
        vec![
            (200, json!({"issues": [epic("1", P1, &["ws:alpha"])], "nextPageToken": "p2", "isLast": false})),
            page(vec![epic("2", P1, &["ws:beta"])]),
        ],
    );
    relay.hold_second_page = Some(Arc::clone(&hold));
    let connection = connect(relay);
    let who = viewer(&connection).await;
    let cache = ViewerWorkstreamCache::new(WINDOW);
    let now = Instant::now();
    let refresh = cache.refresh(&connection, &who, P1, now);
    let sign_out = async {
        // The first page has been read and the second is held: sign out now.
        tokio::task::yield_now().await;
        cache.invalidate_viewer(&who);
        hold.notify_one();
    };
    let (committed, ()) = tokio::join!(refresh, sign_out);
    assert_eq!(committed, Some(ViewerCommit::Fenced));
    assert_eq!(cache.read(&who, P1, now), ViewerWorkstreamRead::Pending);
}

#[tokio::test]
async fn a_view_is_denied_once_its_stale_window_has_passed() {
    let connection = connect(
        Relay::new(SITE_1, "account-a").answers(P1, vec![page(vec![epic("1", P1, &["ws:alpha"])])]),
    );
    let who = viewer(&connection).await;
    let cache = ViewerWorkstreamCache::new(WINDOW);
    let start = Instant::now();
    cache.refresh(&connection, &who, P1, start).await;
    let edge = start + WINDOW - Duration::from_millis(1);
    assert_eq!(keys(&ready(cache.read(&who, P1, edge))), vec!["alpha"]);
    assert_eq!(
        cache.read(&who, P1, start + WINDOW),
        ViewerWorkstreamRead::Pending
    );
    assert_eq!(
        cache.read(&who, P1, edge),
        ViewerWorkstreamRead::Pending,
        "an expired view is gone"
    );
}
