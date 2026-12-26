//! Stand-in Confluence server state and lifecycle.

use axum::http::{HeaderMap, Method, Uri};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::oneshot;

pub const EMAIL: &str = "confluence-person@example.invalid";
pub const TOKEN: &str = "confluence-secret-canary";

#[derive(Clone)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub space_key: String,
    pub parent_id: Option<String>,
    pub version: u32,
    pub body: String,
}

#[derive(Clone)]
pub struct Folder {
    pub id: String,
    pub title: String,
    pub space_key: String,
    pub parent_id: Option<String>,
}

#[derive(Clone)]
pub(super) struct Space {
    pub key: String,
    pub name: String,
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct LoggedRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub body: String,
    pub has_auth: bool,
    pub has_atlassian_token: bool,
}

#[derive(Debug, Clone)]
pub enum Failure {
    Status(u16, String),
    Raw(u16, String),
    Huge(usize),
    Slow(Duration),
    CreateThen500,
    UpdateThen500,
    Mismatch,
}

#[derive(Debug, Clone)]
pub struct FailureRule {
    pub(super) method: String,
    pub(super) path_contains: String,
    pub(super) failure: Failure,
}

pub struct State {
    pub(super) spaces: Mutex<Vec<Space>>,
    pub(super) pages: Mutex<Vec<Page>>,
    pub(super) folders: Mutex<Vec<Folder>>,
    pub(super) attachments: Mutex<Vec<(String, String, String)>>,
    pub(super) requests: Mutex<Vec<LoggedRequest>>,
    pub(super) rules: Mutex<VecDeque<FailureRule>>,
    pub(super) next_id: AtomicU64,
    pub(super) next_folder: AtomicU64,
    pub(super) next_attachment: AtomicU64,
    pub(super) next_space: AtomicU64,
    pub(super) list_page_size: AtomicUsize,
}

pub struct Server {
    pub url: String,
    state: Arc<State>,
    shutdown: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start() -> Self {
        let state = Arc::new(State {
            spaces: Mutex::new(vec![Space {
                key: "SPACE".to_owned(),
                name: "Example Space".to_owned(),
                id: "1".to_owned(),
            }]),
            pages: Mutex::new(vec![Page {
                id: "1".to_owned(),
                title: "Example Home".to_owned(),
                space_key: "SPACE".to_owned(),
                parent_id: None,
                version: 1,
                body: "<p>space home</p>".to_owned(),
            }]),
            folders: Mutex::new(Vec::new()),
            attachments: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
            rules: Mutex::new(VecDeque::new()),
            next_id: AtomicU64::new(100),
            next_folder: AtomicU64::new(300),
            next_attachment: AtomicU64::new(500),
            next_space: AtomicU64::new(2),
            list_page_size: AtomicUsize::new(0),
        });
        let app = super::handlers::router(state.clone());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown, rx) = oneshot::channel();
        let handle = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let _ = axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        let _ = rx.await;
                    })
                    .await;
            });
        });
        Self {
            url: format!("http://{address}"),
            state,
            shutdown: Some(shutdown),
            handle: Some(handle),
        }
    }

    pub fn stop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    pub fn add_space(&self, key: &str, name: &str) {
        let mut spaces = self.state.spaces.lock().unwrap();
        if !spaces.iter().any(|existing| existing.key == key) {
            let id = self
                .state
                .next_space
                .fetch_add(1, Ordering::SeqCst)
                .to_string();
            let homepage_id = id.clone();
            spaces.push(Space {
                key: key.to_owned(),
                name: name.to_owned(),
                id,
            });
            drop(spaces);
            self.state.pages.lock().unwrap().push(Page {
                id: homepage_id,
                title: format!("{key} Home"),
                space_key: key.to_owned(),
                parent_id: None,
                version: 1,
                body: "<p>space home</p>".to_owned(),
            });
        }
    }

    pub fn set_list_page_size(&self, size: usize) {
        self.state.list_page_size.store(size, Ordering::SeqCst);
    }

    pub fn homepage_id(&self, space: &str) -> Option<String> {
        self.state
            .spaces
            .lock()
            .unwrap()
            .iter()
            .find(|existing| existing.key == space)
            .map(|existing| existing.id.clone())
    }

    pub fn homepage_title(&self, space: &str) -> Option<String> {
        let id = self.homepage_id(space)?;
        self.page(&id).map(|page| page.title)
    }

    fn push_page(&self, space: &str, title: &str, parent_id: Option<String>, body: &str) -> String {
        let id = self
            .state
            .next_id
            .fetch_add(1, Ordering::SeqCst)
            .to_string();
        self.state.pages.lock().unwrap().push(Page {
            id: id.clone(),
            title: title.to_owned(),
            space_key: space.to_owned(),
            parent_id,
            version: 1,
            body: body.to_owned(),
        });
        id
    }

    /// Add a page at the real top level: directly below the home page.
    pub fn add_page(
        &self,
        space: &str,
        title: &str,
        parent_id: Option<&str>,
        body: &str,
    ) -> String {
        let parent = parent_id
            .map(str::to_owned)
            .or_else(|| self.homepage_id(space));
        self.push_page(space, title, parent, body)
    }

    /// Add a page whose parentId is null beside the home page.
    pub fn add_page_null_parent(&self, space: &str, title: &str, body: &str) -> String {
        self.push_page(space, title, None, body)
    }

    pub fn add_page_versioned(
        &self,
        space: &str,
        title: &str,
        parent_id: Option<&str>,
        body: &str,
        version: u32,
    ) -> String {
        let id = self.add_page(space, title, parent_id, body);
        if let Some(page) = self
            .state
            .pages
            .lock()
            .unwrap()
            .iter_mut()
            .find(|page| page.id == id)
        {
            page.version = version;
        }
        id
    }

    pub fn add_folder(&self, space: &str, title: &str, parent_id: Option<&str>) -> String {
        let parent = parent_id
            .map(str::to_owned)
            .or_else(|| self.homepage_id(space));
        self.push_folder(space, title, parent)
    }

    /// Add a folder whose parentId is null beside the home page.
    pub fn add_folder_null_parent(&self, space: &str, title: &str) -> String {
        self.push_folder(space, title, None)
    }

    fn push_folder(&self, space: &str, title: &str, parent_id: Option<String>) -> String {
        let id = self
            .state
            .next_folder
            .fetch_add(1, Ordering::SeqCst)
            .to_string();
        self.state.folders.lock().unwrap().push(Folder {
            id: id.clone(),
            title: title.to_owned(),
            space_key: space.to_owned(),
            parent_id,
        });
        id
    }

    pub fn page(&self, id: &str) -> Option<Page> {
        self.state
            .pages
            .lock()
            .unwrap()
            .iter()
            .find(|page| page.id == id)
            .cloned()
    }

    pub fn folder(&self, id: &str) -> Option<Folder> {
        self.state
            .folders
            .lock()
            .unwrap()
            .iter()
            .find(|folder| folder.id == id)
            .cloned()
    }

    pub fn page_by_title(&self, space: &str, title: &str) -> Option<Page> {
        self.state
            .pages
            .lock()
            .unwrap()
            .iter()
            .find(|page| page.space_key == space && page.title == title)
            .cloned()
    }

    pub fn bump_page(&self, id: &str, body: &str) {
        let mut pages = self.state.pages.lock().unwrap();
        if let Some(page) = pages.iter_mut().find(|page| page.id == id) {
            page.version += 1;
            page.body = body.to_owned();
        }
    }

    pub fn attachments(&self) -> Vec<(String, String, String)> {
        self.state.attachments.lock().unwrap().clone()
    }

    pub fn push_failure(&self, method: &str, path_contains: &str, failure: Failure) {
        self.state.rules.lock().unwrap().push_back(FailureRule {
            method: method.to_owned(),
            path_contains: path_contains.to_owned(),
            failure,
        });
    }

    pub fn requests(&self) -> Vec<LoggedRequest> {
        self.state.requests.lock().unwrap().clone()
    }

    pub fn clear_requests(&self) {
        self.state.requests.lock().unwrap().clear();
    }
}

impl State {
    pub(super) fn record(&self, method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) {
        let body = if body.is_empty() {
            String::new()
        } else {
            let text = String::from_utf8_lossy(body).into_owned();
            text.chars().take(4000).collect()
        };
        self.requests.lock().unwrap().push(LoggedRequest {
            method: method.as_str().to_owned(),
            path: uri.path().to_owned(),
            query: uri.query().unwrap_or("").to_owned(),
            body,
            has_auth: headers.contains_key("authorization"),
            has_atlassian_token: headers
                .get("x-atlassian-token")
                .is_some_and(|value| value == "nocheck"),
        });
    }

    pub(super) fn take_failure(&self, method: &str, path: &str) -> Option<Failure> {
        let mut rules = self.rules.lock().unwrap();
        let index = rules
            .iter()
            .position(|rule| rule.method == method && path.contains(rule.path_contains.as_str()))?;
        rules.remove(index).map(|rule| rule.failure)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}
