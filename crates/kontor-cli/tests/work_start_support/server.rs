use std::collections::{HashMap, HashSet};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    pub query: String,
    pub authorization: Option<String>,
    pub body: String,
}

#[derive(Clone)]
struct Attachment {
    bytes: Vec<u8>,
    content_type: String,
    redirect: Option<String>,
}

#[derive(Clone)]
struct StandInState {
    issues: Arc<Mutex<Vec<Value>>>,
    unindexed: Arc<Mutex<HashSet<String>>>,
    requests: Arc<Mutex<Vec<Recorded>>>,
    attachments: Arc<Mutex<HashMap<String, Attachment>>>,
    apply_updates: Arc<Mutex<bool>>,
    tamper_readback: Arc<Mutex<bool>>,
    update_status_after_change: Arc<Mutex<Option<u16>>>,
    update_delay: Arc<Mutex<Option<Duration>>>,
    issue_redirect: Arc<Mutex<Option<String>>>,
}

pub struct JiraStandIn {
    pub url: String,
    state: StandInState,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl JiraStandIn {
    pub fn start() -> Self {
        let state = StandInState {
            issues: Arc::new(Mutex::new(Vec::new())),
            unindexed: Arc::new(Mutex::new(HashSet::new())),
            requests: Arc::new(Mutex::new(Vec::new())),
            attachments: Arc::new(Mutex::new(HashMap::new())),
            apply_updates: Arc::new(Mutex::new(true)),
            tamper_readback: Arc::new(Mutex::new(false)),
            update_status_after_change: Arc::new(Mutex::new(None)),
            update_delay: Arc::new(Mutex::new(None)),
            issue_redirect: Arc::new(Mutex::new(None)),
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/rest/api/3/search/jql", get(handle_search))
            .route(
                "/rest/api/3/issue/{key}",
                get(handle_issue).put(handle_update),
            )
            .route("/attachment/{name}", get(handle_attachment))
            .fallback(handle_fallback)
            .with_state(state.clone());
        let (shutdown, receiver) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let server = tokio::spawn(async move {
                    let _ = axum::serve(listener, app).await;
                });
                let _ = receiver.await;
                server.abort();
            });
        });
        Self {
            url: format!("http://{addr}"),
            state,
            shutdown: Some(shutdown),
            thread: Some(thread),
        }
    }

    pub fn add_issue(&self, issue: Value) {
        self.state.issues.lock().unwrap().push(issue);
    }

    pub fn add_unindexed_issue(&self, issue: Value) {
        if let Some(key) = issue["key"].as_str() {
            self.state
                .unindexed
                .lock()
                .unwrap()
                .insert(key.to_uppercase());
        }
        self.add_issue(issue);
    }

    pub fn set_issue_field(&self, key: &str, field: &str, value: Value) {
        let mut issues = self.state.issues.lock().unwrap();
        if let Some(issue) = issues.iter_mut().find(|issue| issue["key"] == key)
            && let Some(fields) = issue["fields"].as_object_mut()
        {
            fields.insert(field.to_owned(), value);
        }
    }

    pub fn field(&self, key: &str, field: &str) -> Value {
        self.state
            .issues
            .lock()
            .unwrap()
            .iter()
            .find(|issue| issue["key"] == key)
            .and_then(|issue| issue["fields"].get(field).cloned())
            .unwrap_or(Value::Null)
    }

    pub fn add_attachment(&self, name: &str, bytes: &[u8], content_type: &str) {
        self.state.attachments.lock().unwrap().insert(
            format!("/attachment/{name}"),
            Attachment {
                bytes: bytes.to_vec(),
                content_type: content_type.to_owned(),
                redirect: None,
            },
        );
    }

    pub fn add_redirect_attachment(&self, name: &str, location: &str) {
        self.state.attachments.lock().unwrap().insert(
            format!("/attachment/{name}"),
            Attachment {
                bytes: Vec::new(),
                content_type: "image/png".to_owned(),
                redirect: Some(location.to_owned()),
            },
        );
    }

    pub fn set_issue_redirect(&self, location: &str) {
        *self.state.issue_redirect.lock().unwrap() = Some(location.to_owned());
    }

    pub fn set_apply_updates(&self, apply: bool) {
        *self.state.apply_updates.lock().unwrap() = apply;
    }

    pub fn set_tamper_readback(&self, tamper: bool) {
        *self.state.tamper_readback.lock().unwrap() = tamper;
    }

    pub fn set_update_status_after_change(&self, status: Option<u16>) {
        *self.state.update_status_after_change.lock().unwrap() = status;
    }

    pub fn set_update_delay(&self, delay: Option<Duration>) {
        *self.state.update_delay.lock().unwrap() = delay;
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.state.requests.lock().unwrap().clone()
    }

    pub fn clear_requests(&self) {
        self.state.requests.lock().unwrap().clear();
    }

    pub fn attachment_requests(&self) -> Vec<Recorded> {
        self.requests()
            .into_iter()
            .filter(|request| request.path.starts_with("/attachment/"))
            .collect()
    }
}

impl Drop for JiraStandIn {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub struct ForeignServer {
    pub url: String,
    hits: Arc<AtomicUsize>,
}

impl ForeignServer {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                use std::io::{Read as _, Write as _};
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 18\r\n\r\n{\"content\":\"bad\"}",
                );
            }
        });
        Self {
            url: format!("http://{addr}"),
            hits,
        }
    }

    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

fn record(
    state: &StandInState,
    method: &str,
    path: &str,
    query: &str,
    headers: &HeaderMap,
    body: String,
) {
    state.requests.lock().unwrap().push(Recorded {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        authorization: headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned),
        body,
    });
}

async fn handle_search(
    AxumState(state): AxumState<StandInState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    record(
        &state,
        "GET",
        uri.path(),
        uri.query().unwrap_or_default(),
        &headers,
        String::new(),
    );
    let jql = query.get("jql").cloned().unwrap_or_default();
    let unindexed = state.unindexed.lock().unwrap().clone();
    let mut matching: Vec<Value> = state
        .issues
        .lock()
        .unwrap()
        .iter()
        .filter(|issue| {
            !issue["key"]
                .as_str()
                .is_some_and(|key| unindexed.contains(&key.to_uppercase()))
                && matches_jql(issue, &jql)
        })
        .cloned()
        .collect();
    matching.sort_by(|left, right| {
        let left_created = left["fields"]["created"].as_str().unwrap_or("");
        let right_created = right["fields"]["created"].as_str().unwrap_or("");
        right_created.cmp(left_created)
    });
    Json(json!({"issues": matching, "isLast": true})).into_response()
}

fn matches_jql(issue: &Value, jql: &str) -> bool {
    let key = issue["key"].as_str().unwrap_or("").to_uppercase();
    let summary = issue["fields"]["summary"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    let filters = jql.split(" ORDER BY ").next().unwrap_or(jql);
    for part in filters.split(" AND ") {
        let part = part.trim();
        if let Some(project) = part.strip_prefix("project = ") {
            if !key.starts_with(&format!("{}-", project.trim().to_uppercase())) {
                return false;
            }
        } else if let Some(rest) = part.strip_prefix("key = ") {
            let expected = rest.trim().trim_matches('"').to_uppercase();
            if key != expected {
                return false;
            }
        } else if let Some(rest) = part.strip_prefix("key ~ ") {
            let prefix = rest
                .trim()
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap_or("")
                .trim_end_matches('*')
                .to_uppercase();
            if !key.starts_with(&prefix) {
                return false;
            }
        } else if let Some(rest) = part.strip_prefix("summary ~ ") {
            let token = rest
                .trim()
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap_or("")
                .trim_end_matches('*')
                .to_lowercase();
            if !summary.contains(&token) {
                return false;
            }
        }
    }
    true
}

async fn handle_issue(
    AxumState(state): AxumState<StandInState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    AxumPath(key): AxumPath<String>,
) -> Response {
    record(
        &state,
        "GET",
        uri.path(),
        uri.query().unwrap_or_default(),
        &headers,
        String::new(),
    );
    if let Some(location) = state.issue_redirect.lock().unwrap().clone() {
        return Response::builder()
            .status(StatusCode::FOUND)
            .header("location", location)
            .body(Body::empty())
            .unwrap();
    }
    let wanted = key.to_uppercase();
    let found = state
        .issues
        .lock()
        .unwrap()
        .iter()
        .find(|issue| {
            issue["key"]
                .as_str()
                .is_some_and(|key| key.to_uppercase() == wanted)
        })
        .cloned();
    match found {
        Some(issue) => Json(issue).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"errorMessages": ["not found"]})),
        )
            .into_response(),
    }
}

async fn handle_update(
    AxumState(state): AxumState<StandInState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    AxumPath(key): AxumPath<String>,
    body: String,
) -> Response {
    record(
        &state,
        "PUT",
        uri.path(),
        uri.query().unwrap_or_default(),
        &headers,
        body.clone(),
    );
    let update = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| value.get("fields").cloned())
        .unwrap_or(Value::Null);
    if *state.apply_updates.lock().unwrap() {
        let wanted = key.to_uppercase();
        let mut issues = state.issues.lock().unwrap();
        if let Some(issue) = issues.iter_mut().find(|issue| {
            issue["key"]
                .as_str()
                .is_some_and(|key| key.to_uppercase() == wanted)
        }) && let Some(fields) = issue["fields"].as_object_mut()
            && let Some(object) = update.as_object()
        {
            for (name, value) in object {
                if *state.tamper_readback.lock().unwrap() {
                    fields.insert(
                        name.clone(),
                        json!({"type": "doc", "version": 1, "content": []}),
                    );
                } else {
                    fields.insert(name.clone(), value.clone());
                }
            }
        }
    }
    let delay = *state.update_delay.lock().unwrap();
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    let status = *state.update_status_after_change.lock().unwrap();
    if let Some(status) = status
        && let Ok(code) = StatusCode::from_u16(status)
    {
        return code.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn handle_attachment(
    AxumState(state): AxumState<StandInState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    AxumPath(name): AxumPath<String>,
) -> Response {
    record(
        &state,
        "GET",
        uri.path(),
        uri.query().unwrap_or_default(),
        &headers,
        String::new(),
    );
    let path = format!("/attachment/{name}");
    let found = state.attachments.lock().unwrap().get(&path).cloned();
    let Some(attachment) = found else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Some(location) = attachment.redirect {
        return Response::builder()
            .status(StatusCode::FOUND)
            .header("location", location)
            .body(Body::empty())
            .unwrap();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", attachment.content_type)
        .body(Body::from(attachment.bytes))
        .unwrap()
}

async fn handle_fallback(
    AxumState(state): AxumState<StandInState>,
    headers: HeaderMap,
    method: axum::http::Method,
    uri: axum::http::Uri,
) -> Response {
    record(
        &state,
        method.as_str(),
        uri.path(),
        uri.query().unwrap_or_default(),
        &headers,
        String::new(),
    );
    StatusCode::NOT_FOUND.into_response()
}
