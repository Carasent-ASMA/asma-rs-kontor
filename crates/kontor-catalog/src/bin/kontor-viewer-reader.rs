//! `kontor-viewer-reader`: the private reader behind My work's personal Jira
//! view.
//!
//! The person's own relay process starts it and talks to it over stdio, one
//! JSON object per line. The reader never holds a credential, a URL or a
//! session: it asks the relay for fixed read paths, judges Jira's answers with
//! [`kontor_jira::JiraViewerConnection`], projects them with
//! [`kontor_catalog::viewer_workstreams`], and writes only identity for the
//! person to confirm, then minimal views and statuses.
//!
//! Out (stdout):
//! * `{"type":"get","id":N,"path":P,"query":[[K,V],...]}` asks the relay;
//! * `{"type":"verified","cloudId","accountId","displayName","project":{"id","key","name"}}`;
//! * `{"type":"view","workstreams":[...],"unlabelled","conflicting","invalid","expiresAtMs"}`;
//! * `{"type":"status","state":"pending"|"no_access"|"unavailable"}`;
//! * `{"type":"error","failure":F}` before a non-zero exit.
//!
//! `expiresAtMs` is the view's own deadline in Unix milliseconds on this
//! machine's clock, counted from the sweep that verified it: forwarding never
//! extends it. `no_access` is final: Jira refused the account or project, or
//! the connection no longer reads as the verified person. The reader forgets
//! everything and exits 3; reading again needs a new pairing. A rate limit, an
//! outage or an empty project keeps it running.
//!
//! In (stdin):
//! * `{"type":"answer","id":N,"status":S,"retryAfter":R|null,"body":TEXT}`;
//! * `{"type":"failed","id":N,"timeout":BOOL}`;
//! * `{"type":"start"}` after the person confirmed; end of input stops it.

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use kontor_catalog::viewer_workstreams::{ViewerWorkstreamCache, ViewerWorkstreamRead};
use kontor_jira::{
    JiraReadFailure, JiraReadLimits, JiraRelay, JiraRelayAnswer, JiraRetryPolicy,
    JiraViewerConnection,
};
use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};

const MAX_LINE: usize = 6 * 1024 * 1024;
const RELAY_BOUND: Duration = Duration::from_secs(45);
const DEFAULT_REFRESH: Duration = Duration::from_secs(60);
const DEFAULT_STALE: Duration = Duration::from_secs(300);
const MIN_REFRESH: Duration = Duration::from_secs(15);

type Answer = Result<JiraRelayAnswer, JiraReadFailure>;

#[derive(Default)]
struct StdioRelay {
    next: AtomicU64,
    closed: AtomicBool,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Answer>>>,
}

#[async_trait]
impl JiraRelay for StdioRelay {
    async fn get(&self, path: &str, query: &[(String, String)]) -> Answer {
        if self.closed.load(Ordering::Acquire) {
            return Err(JiraReadFailure::Transport);
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (sender, receiver) = oneshot::channel();
        lock(&self.waiting).insert(id, sender);
        emit(&json!({"type": "get", "id": id, "path": path, "query": query}));
        match tokio::time::timeout(RELAY_BOUND, receiver).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(JiraReadFailure::Transport),
            Err(_) => {
                lock(&self.waiting).remove(&id);
                Err(JiraReadFailure::Timeout)
            }
        }
    }
}

impl StdioRelay {
    fn settle(&self, id: u64, answer: Answer) {
        if let Some(sender) = lock(&self.waiting).remove(&id) {
            let _ = sender.send(answer);
        }
    }

    /// The relay is gone: every waiting read fails.
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        lock(&self.waiting).clear();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn emit(value: &Value) {
    let mut out = std::io::stdout().lock();
    // A closed relay ends the reader through its input; a failed write here
    // has nothing further to tell.
    let _ = writeln!(out, "{value}").and_then(|()| out.flush());
}

struct Args {
    project_key: String,
    refresh: Duration,
    stale: Duration,
}

fn args() -> Result<Args, &'static str> {
    let mut project_key = None;
    let (mut refresh, mut stale) = (DEFAULT_REFRESH, DEFAULT_STALE);
    let mut raw = std::env::args().skip(1);
    while let Some(flag) = raw.next() {
        let value = raw.next().ok_or("a flag is missing its value")?;
        match flag.as_str() {
            "--project-key" => project_key = Some(value),
            "--refresh-seconds" => {
                refresh = Duration::from_secs(value.parse().map_err(|_| "bad --refresh-seconds")?);
            }
            "--stale-seconds" => {
                stale = Duration::from_secs(value.parse().map_err(|_| "bad --stale-seconds")?);
            }
            _ => return Err("unknown flag"),
        }
    }
    if refresh < MIN_REFRESH || stale <= refresh {
        return Err("the refresh must be at least 15 seconds and shorter than the stale window");
    }
    Ok(Args {
        project_key: project_key.ok_or("--project-key is required")?,
        refresh,
        stale,
    })
}

/// Read the relay's lines on a plain thread: dispatch answers, signal start,
/// and close everything at end of input or on a line it cannot accept.
fn listen(relay: Arc<StdioRelay>, start: watch::Sender<bool>, closed: watch::Sender<bool>) {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    loop {
        let mut line = Vec::new();
        let read = (&mut input)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line);
        if !matches!(read, Ok(1..)) || line.len() > MAX_LINE {
            break;
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            break;
        };
        let id = message.get("id").and_then(Value::as_u64).unwrap_or(0);
        match message.get("type").and_then(Value::as_str) {
            Some("answer") => {
                let status = message.get("status").and_then(Value::as_u64);
                let body = message.get("body").and_then(Value::as_str);
                let (Some(status), Some(body)) = (status, body) else {
                    break;
                };
                relay.settle(
                    id,
                    Ok(JiraRelayAnswer {
                        status: u16::try_from(status).unwrap_or(0),
                        retry_after: message
                            .get("retryAfter")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned),
                        body: body.as_bytes().to_vec(),
                    }),
                );
            }
            Some("failed") => {
                let timeout = message.get("timeout").and_then(Value::as_bool) == Some(true);
                relay.settle(
                    id,
                    Err(if timeout {
                        JiraReadFailure::Timeout
                    } else {
                        JiraReadFailure::Transport
                    }),
                );
            }
            Some("start") => {
                let _ = start.send(true);
            }
            _ => break,
        }
    }
    relay.close();
    let _ = closed.send(true);
}

/// The pause before the next sweep: the refresh interval, or Jira's backoff
/// when that is longer.
fn next_wait(refresh: Duration, backoff: Option<Duration>) -> Duration {
    backoff.map_or(refresh, |backoff| backoff.max(refresh))
}

/// A view's deadline in Unix milliseconds: `left` of its validity from the
/// wall clock `now`. An unrepresentable one is the epoch, which every
/// receiver refuses as expired.
fn expires_at_ms(now: SystemTime, left: Duration) -> u64 {
    now.checked_add(left)
        .and_then(|deadline| deadline.duration_since(SystemTime::UNIX_EPOCH).ok())
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

fn fail(failure: JiraReadFailure) -> ExitCode {
    emit(&json!({"type": "error", "failure": failure.as_str()}));
    ExitCode::from(2)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args = match args() {
        Ok(args) => args,
        Err(detail) => {
            emit(&json!({"type": "error", "failure": "usage", "detail": detail}));
            return ExitCode::from(64);
        }
    };
    let relay = Arc::new(StdioRelay::default());
    let (start, mut started) = watch::channel(false);
    let (closed_tx, mut closed) = watch::channel(false);
    let listener = Arc::clone(&relay);
    std::thread::spawn(move || listen(listener, start, closed_tx));

    let connection = match JiraViewerConnection::new(
        relay,
        JiraReadLimits::default(),
        JiraRetryPolicy::default(),
    ) {
        Ok(connection) => connection,
        Err(error) => return fail(error.failure),
    };
    let identity = match connection.identify().await {
        Ok(identity) => identity,
        Err(error) => return fail(error.failure),
    };
    let project = match connection.resolve_project(&args.project_key).await {
        Ok(project) => project,
        Err(error) => return fail(error.failure),
    };
    emit(&json!({
        "type": "verified",
        "cloudId": identity.viewer().cloud_id(),
        "accountId": identity.viewer().account_id(),
        "displayName": identity.display_name(),
        "project": {"id": project.id(), "key": project.key(), "name": project.name()},
    }));
    // Only an explicit start after the person's confirmation begins reading.
    tokio::select! {
        biased;
        _ = closed.wait_for(|closed| *closed) => return ExitCode::SUCCESS,
        outcome = started.wait_for(|started| *started) => {
            if outcome.is_err() {
                return ExitCode::SUCCESS;
            }
        }
    }

    let viewer = identity.viewer();
    let cache = ViewerWorkstreamCache::new(args.stale);
    loop {
        let began = Instant::now();
        tokio::select! {
            _ = cache.refresh(&connection, viewer, project.id(), began) => {}
            _ = closed.wait_for(|closed| *closed) => break,
        }
        let now = Instant::now();
        let read = cache.read(viewer, project.id(), now);
        emit(&match &read {
            ViewerWorkstreamRead::Ready(view) => json!({
                "type": "view",
                "workstreams": view.workstreams().collect::<Vec<_>>(),
                "unlabelled": view.unlabelled_epics(),
                "conflicting": view.conflicting_epics(),
                "invalid": view.invalid_epics(),
                // Counted from the view's own sweep, so a reread never extends it.
                "expiresAtMs": expires_at_ms(
                    SystemTime::now(),
                    cache.valid_for(viewer, project.id(), now).unwrap_or_default(),
                ),
            }),
            ViewerWorkstreamRead::Pending => json!({"type": "status", "state": "pending"}),
            ViewerWorkstreamRead::NoAccess => json!({"type": "status", "state": "no_access"}),
            ViewerWorkstreamRead::Unavailable => json!({"type": "status", "state": "unavailable"}),
        });
        if read == ViewerWorkstreamRead::NoAccess {
            // Refused or no longer the verified person: nothing is retried on
            // this pairing.
            cache.invalidate_all();
            return ExitCode::from(3);
        }
        // Jira's backoff outlasts a refresh interval when it says so.
        let wait = next_wait(
            args.refresh,
            cache.retry_after(viewer, project.id(), Instant::now()),
        );
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = closed.wait_for(|closed| *closed) => break,
        }
    }
    cache.invalidate_all();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_deadline_is_absolute_and_never_overflows() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_micros(1_000_999);
        assert_eq!(expires_at_ms(at, Duration::from_secs(300)), 301_000);
        assert_eq!(expires_at_ms(at, Duration::ZERO), 1_000);
        assert_eq!(expires_at_ms(at, Duration::MAX), 0);
    }

    #[test]
    fn jira_backoff_outlasts_the_refresh_interval() {
        let refresh = Duration::from_secs(60);
        assert_eq!(next_wait(refresh, None), refresh);
        assert_eq!(next_wait(refresh, Some(Duration::from_secs(5))), refresh);
        assert_eq!(
            next_wait(refresh, Some(Duration::from_secs(120))),
            Duration::from_secs(120)
        );
    }
}
