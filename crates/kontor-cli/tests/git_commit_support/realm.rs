#![allow(dead_code)]

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

pub const OPERATOR_SECRET: &str = "realm-operator-secret";

#[derive(Clone, Debug)]
pub struct RealmRequest {
    pub method: String,
    pub path: String,
    pub idempotency_key: Option<String>,
    pub authorization: Option<String>,
    pub body: Option<Value>,
}

#[derive(Clone)]
struct RealmState {
    projects: Arc<Mutex<Value>>,
    attest_responses: Arc<Mutex<VecDeque<(u16, Value)>>>,
    attest_requests: Arc<Mutex<Vec<RealmRequest>>>,
    project_requests: Arc<Mutex<usize>>,
    attest_delay: Arc<Mutex<Option<Duration>>>,
}

pub struct RealmServer {
    pub url: String,
    state: RealmState,
}

impl RealmServer {
    pub fn start(projects: Value) -> Self {
        let state = RealmState {
            projects: Arc::new(Mutex::new(projects)),
            attest_responses: Arc::new(Mutex::new(VecDeque::new())),
            attest_requests: Arc::new(Mutex::new(Vec::new())),
            project_requests: Arc::new(Mutex::new(0)),
            attest_delay: Arc::new(Mutex::new(None)),
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/v1/projects", get(realm_projects))
            .route(
                "/v1/projects/{project_id}/publication:attest",
                post(realm_attest),
            )
            .with_state(state.clone());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let _ = axum::serve(listener, app).await;
            });
        });
        RealmServer {
            url: format!("http://{addr}"),
            state,
        }
    }

    pub fn set_attest_response(&self, status: u16, body: Value) {
        self.state
            .attest_responses
            .lock()
            .unwrap()
            .push_back((status, body));
    }

    pub fn set_attest_delay(&self, delay: Duration) {
        *self.state.attest_delay.lock().unwrap() = Some(delay);
    }

    pub fn attest_requests(&self) -> Vec<RealmRequest> {
        self.state.attest_requests.lock().unwrap().clone()
    }

    pub fn project_requests(&self) -> usize {
        *self.state.project_requests.lock().unwrap()
    }
}

async fn realm_projects(State(state): State<RealmState>) -> Response {
    *state.project_requests.lock().unwrap() += 1;
    Json(state.projects.lock().unwrap().clone()).into_response()
}

async fn realm_attest(
    State(state): State<RealmState>,
    method: Method,
    AxumPath(project_id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    state.attest_requests.lock().unwrap().push(RealmRequest {
        method: method.to_string(),
        path: format!("/v1/projects/{project_id}/publication:attest"),
        idempotency_key: key,
        authorization,
        body: Some(body),
    });
    let delay = *state.attest_delay.lock().unwrap();
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    let response = state
        .attest_responses
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or((
            200,
            json!({"accepted": true, "attestation_id": "att-1", "reasons": []}),
        ));
    let status = StatusCode::from_u16(response.0).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(response.1)).into_response()
}

pub fn write_realm_state(dir: &Path, base_url: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("credentials.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "observer": "realm-observer-secret",
            "operator": OPERATOR_SECRET,
            "admin": "realm-admin-secret",
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        dir.join("endpoint.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "base_url": base_url,
        }))
        .unwrap(),
    )
    .unwrap();
    dir.to_path_buf()
}

/// Make the repository fetch from the fixture's local bare remote while its
/// real push address is GitHub, so attestation applies.
pub fn use_github_push_with_local_fetch(module: &Path, bare: &Path, slug: &str) {
    let url = format!("https://github.com/{slug}.git");
    super::git(
        module,
        &["remote", "set-url", "origin", bare.to_str().unwrap()],
    );
    super::git(module, &["config", "remote.origin.pushurl", &url]);
}

/// Make the repository fetch from GitHub while its real push address is local.
pub fn use_github_fetch_with_local_push(module: &Path, bare: &Path, slug: &str) {
    let url = format!("https://github.com/{slug}.git");
    super::git(module, &["remote", "set-url", "origin", &url]);
    super::git(
        module,
        &["config", "remote.origin.pushurl", bare.to_str().unwrap()],
    );
}

pub fn project_entry(project_id: &str, root: &Path) -> Value {
    json!({
        "project_id": project_id,
        "root_path": root.canonicalize().unwrap_or_else(|_| root.to_path_buf()).to_string_lossy(),
    })
}
