//! The viewer connection against a scripted relay: identity from Jira's
//! answers, immutable site and project, level-1 pagination, and refusal of
//! anything that would mix accounts, sites or projects into one sweep.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;

const SITE: &str = "0f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b";
const OTHER_SITE: &str = "1a2b3c4d-5e6f-4a1b-8c2d-3e4f5a6b7c8d";
const PROJECT: &str = "10001";
const JQL: &str = "project = 10001 AND hierarchyLevel = 1";

type Calls = Vec<(String, Vec<(String, String)>)>;

/// Answers by path; a sequence repeats its last element.
#[derive(Default)]
struct Script {
    sites: Mutex<Vec<&'static str>>,
    accounts: Mutex<Vec<&'static str>>,
    project: Mutex<Option<(u16, Value)>>,
    pages: Mutex<HashMap<Option<String>, (u16, Value)>>,
    calls: Mutex<Calls>,
    fail: bool,
}

fn next<T: Clone>(sequence: &Mutex<Vec<T>>) -> T {
    let mut sequence = sequence.lock().unwrap();
    if sequence.len() > 1 {
        sequence.remove(0)
    } else {
        sequence[0].clone()
    }
}

fn answer(status: u16, body: &Value) -> JiraRelayAnswer {
    JiraRelayAnswer {
        status,
        retry_after: None,
        body: serde_json::to_vec(body).unwrap(),
    }
}

#[async_trait]
impl JiraRelay for Script {
    async fn get(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<JiraRelayAnswer, JiraReadFailure> {
        self.calls
            .lock()
            .unwrap()
            .push((path.to_owned(), query.to_vec()));
        if self.fail {
            return Err(JiraReadFailure::Transport);
        }
        let token = query
            .iter()
            .find(|(name, _)| name == "nextPageToken")
            .map(|(_, value)| value.clone());
        Ok(match path {
            JIRA_TENANT_PATH => answer(200, &json!({"cloudId": next(&self.sites)})),
            JIRA_MYSELF_PATH => answer(
                200,
                &json!({"accountId": next(&self.accounts), "displayName": "Synthetic Person"}),
            ),
            "rest/api/3/search/jql" => {
                let (status, body) = self.pages.lock().unwrap()[&token].clone();
                answer(status, &body)
            }
            _ if path.starts_with(JIRA_PROJECT_PATH) => {
                let (status, body) = self.project.lock().unwrap().clone().unwrap();
                answer(status, &body)
            }
            other => panic!("unexpected relay path {other}"),
        })
    }
}

fn script() -> Script {
    let script = Script {
        sites: Mutex::new(vec![SITE]),
        accounts: Mutex::new(vec!["account-a"]),
        ..Script::default()
    };
    *script.project.lock().unwrap() = Some((
        200,
        json!({"id": PROJECT, "key": "SYN", "name": "Synthetic project"}),
    ));
    script
}

fn issue(id: &str, key: &str, project: Option<&str>, kind: &str, level: i64) -> Value {
    let mut fields = json!({
        "issuetype": {"name": kind, "hierarchyLevel": level},
        "summary": format!("Synthetic {key}"),
        "labels": ["ws:alpha"],
        "status": {"name": "In Progress", "statusCategory": {"key": "indeterminate"}},
        "updated": "2026-10-25T10:00:00.000+0100"
    });
    if let Some(project) = project {
        fields["project"] = json!({"id": project, "key": "SYN"});
    }
    json!({"id": id, "key": key, "fields": fields})
}

fn epic(id: &str) -> Value {
    issue(id, &format!("SYN-{id}"), Some(PROJECT), "Epic", 1)
}

fn last_page(script: &Script, issues: Vec<Value>) {
    script
        .pages
        .lock()
        .unwrap()
        .insert(None, (200, json!({"issues": issues, "isLast": true})));
}

fn connect(script: Arc<Script>) -> JiraViewerConnection {
    let limits = JiraReadLimits {
        max_issues: 100,
        max_pages: 10,
        page_size: 2,
        ..JiraReadLimits::default()
    };
    let retry = JiraRetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
        max_retry_after: Duration::from_secs(1),
    };
    JiraViewerConnection::new(script, limits, retry).unwrap()
}

async fn sweep(script: Script) -> (Result<JiraViewerSweep, JiraReadError>, Calls) {
    let script = Arc::new(script);
    let connection = connect(Arc::clone(&script));
    let viewer = connection.verify().await.expect("the viewer verifies");
    let result = connection.sweep_epics(&viewer, PROJECT).await;
    let calls = script.calls.lock().unwrap().clone();
    (result, calls)
}

#[test]
fn cloud_and_account_ids_are_exact() {
    assert!(valid_cloud_id(SITE));
    assert!(!valid_cloud_id(&SITE.to_uppercase()));
    assert!(!valid_cloud_id("example.atlassian.net"));
    assert!(valid_account_id(
        "557058:0f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b"
    ));
    assert!(!valid_account_id(""));
    assert!(!valid_account_id("a/b"));
    assert!(!valid_account_id(&"a".repeat(MAX_ACCOUNT_ID + 1)));
}

#[tokio::test]
async fn the_identity_is_what_jira_answers_through_the_relay() {
    let script = Arc::new(script());
    let connection = connect(Arc::clone(&script));
    let identity = connection.identify().await.unwrap();
    assert_eq!(identity.viewer().cloud_id(), SITE);
    assert_eq!(identity.viewer().account_id(), "account-a");
    assert_eq!(identity.display_name(), "Synthetic Person");

    let project = connection.resolve_project("SYN").await.unwrap();
    assert_eq!(
        (project.id(), project.key(), project.name()),
        (PROJECT, "SYN", "Synthetic project")
    );
    let before = script.calls.lock().unwrap().len();
    let error = connection.resolve_project("syn/../x").await.unwrap_err();
    assert_eq!(error.failure, JiraReadFailure::Configuration);
    assert_eq!(
        script.calls.lock().unwrap().len(),
        before,
        "a bad key never reaches the relay"
    );

    let failing = connect(Arc::new(Script {
        fail: true,
        ..script_parts()
    }));
    assert_eq!(
        failing.verify().await.unwrap_err().failure,
        JiraReadFailure::Transport
    );
}

fn script_parts() -> Script {
    Script {
        sites: Mutex::new(vec![SITE]),
        accounts: Mutex::new(vec!["account-a"]),
        ..Script::default()
    }
}

#[tokio::test]
async fn a_sweep_pages_level_one_issues_of_the_bound_project() {
    let script = script();
    script.pages.lock().unwrap().insert(
        None,
        (
            200,
            json!({"issues": [epic("1"), epic("2")], "nextPageToken": "p2", "isLast": false}),
        ),
    );
    script.pages.lock().unwrap().insert(
        Some("p2".to_owned()),
        (
            200,
            json!({"issues": [
                epic("2"),
                issue("3", "RENAMED-3", Some(PROJECT), "Feature", 1),
                issue("4", "SYN-4", Some(PROJECT), "Story", 0)
            ], "isLast": true}),
        ),
    );
    let (result, calls) = sweep(script).await;
    let sweep = result.expect("a complete two-page sweep");
    let ids: Vec<&str> = sweep
        .issues()
        .iter()
        .map(|issue| issue.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["1", "2", "3"],
        "deduplicated, renamed type kept, non-epic dropped"
    );
    assert_eq!(sweep.project_id(), PROJECT);
    let searches: Vec<_> = calls
        .iter()
        .filter(|(path, _)| path == "rest/api/3/search/jql")
        .collect();
    assert_eq!(searches.len(), 2);
    for (_, query) in searches {
        assert!(
            query.contains(&("jql".to_owned(), JQL.to_owned())),
            "{query:?}"
        );
        assert!(
            query
                .iter()
                .any(|(name, value)| name == "fields" && value.ends_with(",project"))
        );
    }
    assert!(
        calls
            .iter()
            .any(|(path, _)| path == "rest/api/3/project/10001")
    );
}

#[tokio::test]
async fn an_empty_project_is_still_verified() {
    let empty = script();
    last_page(&empty, vec![]);
    let (result, _) = sweep(empty).await;
    assert!(result.unwrap().issues().is_empty());

    for (status, body, failure) in [
        (404, json!({}), JiraReadFailure::NotFound),
        (403, json!({}), JiraReadFailure::Permission),
        (
            200,
            json!({"id": "10002", "key": "SYN"}),
            JiraReadFailure::Malformed,
        ),
    ] {
        let script = script();
        *script.project.lock().unwrap() = Some((status, body));
        last_page(&script, vec![]);
        let (result, _) = sweep(script).await;
        assert_eq!(result.unwrap_err().failure, failure, "{status}");
    }
}

#[tokio::test]
async fn anything_outside_the_bound_project_refuses_the_sweep() {
    for stray in [
        issue("9", "SYN-9", Some("10002"), "Epic", 1),
        issue("9", "SYN-9", None, "Epic", 1),
        issue("9", "not-a-key", Some(PROJECT), "Epic", 1),
    ] {
        let script = script();
        last_page(&script, vec![epic("1"), stray]);
        let (result, _) = sweep(script).await;
        assert_eq!(result.unwrap_err().failure, JiraReadFailure::Malformed);
    }
    let script = script();
    let connection = connect(Arc::new(script));
    let viewer = connection.verify().await.unwrap();
    let error = connection.sweep_epics(&viewer, "SYN").await.unwrap_err();
    assert_eq!(
        error.failure,
        JiraReadFailure::Configuration,
        "a key never scopes a sweep"
    );
}

#[tokio::test]
async fn a_changed_account_or_site_refuses_the_sweep() {
    // verify, before, after: the third answer differs.
    let account = script();
    *account.accounts.lock().unwrap() = vec!["account-a", "account-a", "account-b"];
    last_page(&account, vec![epic("1")]);
    let site = script();
    *site.sites.lock().unwrap() = vec![SITE, SITE, OTHER_SITE];
    last_page(&site, vec![epic("1")]);
    for changed in [account, site] {
        let (result, calls) = sweep(changed).await;
        let error = result.unwrap_err();
        assert_eq!(error.failure, JiraReadFailure::Permission);
        assert!(
            calls
                .iter()
                .any(|(path, _)| path == "rest/api/3/search/jql"),
            "the pages ran before the recheck"
        );
    }

    let denied = script();
    denied.pages.lock().unwrap().insert(None, (401, json!({})));
    let (result, _) = sweep(denied).await;
    assert_eq!(result.unwrap_err().failure, JiraReadFailure::Permission);
}
