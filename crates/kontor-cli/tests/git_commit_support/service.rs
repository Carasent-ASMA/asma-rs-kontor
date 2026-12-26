#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct ServiceRequest {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    pub content_type: Option<String>,
    pub body: String,
}

impl ServiceRequest {
    pub fn json_body(&self) -> Value {
        serde_json::from_str(&self.body).expect("service request body is JSON")
    }
}

#[derive(Clone)]
enum Mode {
    Content(String),
    HeldContent(String),
    Raw { status: u16, body: Vec<u8> },
    Redirect,
    Hang(Duration),
}

#[derive(Clone)]
struct Config {
    mode: Mode,
    delay: Duration,
}

#[derive(Clone)]
struct MainState {
    requests: Arc<Mutex<Vec<ServiceRequest>>>,
    config: Arc<Mutex<Config>>,
    redirect_url: String,
    hold_release: Arc<tokio::sync::watch::Sender<bool>>,
}

#[derive(Clone)]
struct RedirectState {
    hits: Arc<AtomicUsize>,
}

pub struct MessageService {
    pub url: String,
    pub redirect_url: String,
    requests: Arc<Mutex<Vec<ServiceRequest>>>,
    redirect_hits: Arc<AtomicUsize>,
    config: Arc<Mutex<Config>>,
    hold_release: Arc<tokio::sync::watch::Sender<bool>>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

async fn handle(State(state): State<MainState>, request: axum::extract::Request) -> Response {
    let method = request.method().clone();
    let uri = request.uri().clone();
    let path = uri
        .path_and_query()
        .map(|value| value.as_str().to_owned())
        .unwrap_or_else(|| uri.path().to_owned());
    let authorization = header_text(request.headers(), "authorization");
    let content_type = header_text(request.headers(), "content-type");
    let body = axum::body::to_bytes(request.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap_or_default();
    state.requests.lock().unwrap().push(ServiceRequest {
        method: method.to_string(),
        path,
        authorization,
        content_type,
        body: String::from_utf8_lossy(&body).into_owned(),
    });
    let config = state.config.lock().unwrap().clone();
    if !config.delay.is_zero() {
        tokio::time::sleep(config.delay).await;
    }
    let held = matches!(&config.mode, Mode::HeldContent(_));
    if held {
        let mut release = state.hold_release.subscribe();
        loop {
            if *release.borrow() {
                break;
            }
            if release.changed().await.is_err() {
                break;
            }
        }
    }
    match config.mode {
        Mode::Content(content) | Mode::HeldContent(content) => {
            let body = serde_json::json!({ "content": content }).to_string();
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Mode::Raw { status, body } => Response::builder()
            .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        Mode::Redirect => Response::builder()
            .status(StatusCode::FOUND)
            .header("location", state.redirect_url)
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        Mode::Hang(duration) => {
            tokio::time::sleep(duration).await;
            Response::builder()
                .status(StatusCode::OK)
                .body(Body::from(r#"{"content":"feat: Too late"}"#))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    }
}

async fn handle_redirect(State(state): State<RedirectState>) -> Response {
    state.hits.fetch_add(1, Ordering::SeqCst);
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"content":"feat: Redirected"}"#))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

impl MessageService {
    pub fn start() -> Self {
        let main_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        main_listener.set_nonblocking(true).unwrap();
        let redirect_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        redirect_listener.set_nonblocking(true).unwrap();
        let main_port = main_listener.local_addr().unwrap().port();
        let redirect_port = redirect_listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{main_port}/generate-commit");
        let redirect_url = format!("http://127.0.0.1:{redirect_port}/redirected");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let redirect_hits = Arc::new(AtomicUsize::new(0));
        let config = Arc::new(Mutex::new(Config {
            mode: Mode::Content("feat: Generated by service".to_owned()),
            delay: Duration::ZERO,
        }));
        let (hold_sender, _) = tokio::sync::watch::channel(false);
        let hold_release = Arc::new(hold_sender);
        let main_state = MainState {
            requests: requests.clone(),
            config: config.clone(),
            redirect_url: redirect_url.clone(),
            hold_release: hold_release.clone(),
        };
        let redirect_state = RedirectState {
            hits: redirect_hits.clone(),
        };
        let (shutdown, receiver) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let main = tokio::net::TcpListener::from_std(main_listener).unwrap();
                let redirect = tokio::net::TcpListener::from_std(redirect_listener).unwrap();
                let app = Router::new().fallback(handle).with_state(main_state);
                let redirect_app = Router::new()
                    .fallback(handle_redirect)
                    .with_state(redirect_state);
                let main_server = tokio::spawn(async move {
                    let _ = axum::serve(main, app).await;
                });
                let redirect_server = tokio::spawn(async move {
                    let _ = axum::serve(redirect, redirect_app).await;
                });
                let _ = receiver.await;
                main_server.abort();
                redirect_server.abort();
            });
        });
        Self {
            url,
            redirect_url,
            requests,
            redirect_hits,
            config,
            hold_release,
            shutdown: Some(shutdown),
            thread: Some(thread),
        }
    }

    fn update(&self, mode: Mode, delay: Duration) {
        let mut config = self.config.lock().unwrap();
        config.mode = mode;
        config.delay = delay;
    }

    pub fn set_content(&self, content: &str) {
        self.update(Mode::Content(content.to_owned()), Duration::ZERO);
    }

    pub fn set_content_delayed(&self, content: &str, delay: Duration) {
        self.update(Mode::Content(content.to_owned()), delay);
    }

    pub fn set_content_held(&self, content: &str) {
        self.hold_release.send_replace(false);
        self.update(Mode::HeldContent(content.to_owned()), Duration::ZERO);
    }

    pub fn release_held(&self) {
        self.hold_release.send_replace(true);
    }

    pub fn set_raw(&self, status: u16, body: &str) {
        self.update(
            Mode::Raw {
                status,
                body: body.as_bytes().to_vec(),
            },
            Duration::ZERO,
        );
    }

    pub fn set_delay(&self, delay: Duration) {
        let mode = self.config.lock().unwrap().mode.clone();
        self.update(mode, delay);
    }

    pub fn set_redirect(&self) {
        self.update(Mode::Redirect, Duration::ZERO);
    }

    pub fn set_hang(&self, duration: Duration) {
        self.update(Mode::Hang(duration), Duration::ZERO);
    }

    pub fn requests(&self) -> Vec<ServiceRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn clear_requests(&self) {
        self.requests.lock().unwrap().clear();
    }

    pub fn redirect_hits(&self) -> usize {
        self.redirect_hits.load(Ordering::SeqCst)
    }
}

impl Drop for MessageService {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
