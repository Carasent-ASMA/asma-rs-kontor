//! The reader binary over stdio, with this test as the person's relay: fixed
//! read paths out, identity for confirmation, nothing read before an explicit
//! start, a minimal view after it, and a clean stop when the relay goes away.
//! Confirmed access loss stops the reader for good; a rate limit, an outage or
//! an empty project does not. After the first read it reads again only when
//! the person asks, and never inside Jira's backoff.

use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const SITE: &str = "0f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b";

struct Reader {
    child: Child,
    input: Option<ChildStdin>,
    output: Lines<BufReader<ChildStdout>>,
    paths: Vec<String>,
}

fn epic(id: &str, labels: &[&str]) -> Value {
    json!({"id": id, "key": format!("SYN-{id}"), "fields": {
        "issuetype": {"name": "Epic", "hierarchyLevel": 1},
        "project": {"id": "10001", "key": "SYN"},
        "summary": "Synthetic", "labels": labels,
        "status": {"name": "Open", "statusCategory": {"key": "new"}},
        "updated": "2026-10-25T10:00:00.000+0100"}})
}

/// Jira's synthetic answer for one relayed read.
fn jira(path: &str, myself_status: u16) -> (u16, Value) {
    match path {
        "_edge/tenant_info" => (200, json!({"cloudId": SITE})),
        "rest/api/3/myself" => (
            myself_status,
            json!({"accountId": "account-a", "displayName": "Synthetic Person"}),
        ),
        "rest/api/3/project/SYN" | "rest/api/3/project/10001" => (
            200,
            json!({"id": "10001", "key": "SYN", "name": "Synthetic project"}),
        ),
        "rest/api/3/search/jql" => (
            200,
            json!({"issues": [epic("1", &["ws:alpha"]), epic("2", &["ws:beta"]), epic("3", &[])], "isLast": true}),
        ),
        other => panic!("the reader asked for an unexpected path {other}"),
    }
}

impl Reader {
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kontor-viewer-reader"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("the reader starts");
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            child,
            input,
            output,
            paths: Vec::new(),
        }
    }

    async fn send(&mut self, message: Value) {
        let input = self.input.as_mut().unwrap();
        input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        input.flush().await.unwrap();
    }

    /// Answer every relayed read until the reader says something else.
    async fn next(&mut self, myself_status: u16) -> Value {
        self.next_with(|path| jira(path, myself_status)).await
    }

    /// The same, with `answer` as Jira.
    async fn next_with(&mut self, answer: impl Fn(&str) -> (u16, Value)) -> Value {
        loop {
            let message = self.line().await;
            if message["type"] != "get" {
                return message;
            }
            self.reply(&message, &answer).await;
        }
    }

    async fn line(&mut self) -> Value {
        let line = self.output.next_line().await.unwrap().expect("a line");
        serde_json::from_str(&line).unwrap()
    }

    /// Answer one relayed read as `answer` says Jira would.
    async fn reply(&mut self, message: &Value, answer: impl Fn(&str) -> (u16, Value)) {
        let path = message["path"].as_str().unwrap().to_owned();
        if path == "rest/api/3/search/jql" {
            let query = message["query"].as_array().unwrap();
            assert!(query.contains(&json!(["jql", "project = 10001 AND hierarchyLevel = 1"])));
        }
        let (status, body) = answer(&path);
        self.paths.push(path);
        let id = message["id"].clone();
        // A long Retry-After ends the read at once instead of retrying it.
        let retry_after = (status == 429).then_some("120");
        self.send(json!({"type": "answer", "id": id, "status": status, "retryAfter": retry_after, "body": body.to_string()}))
            .await;
    }

    /// Nothing at all from the reader for half a second: no read, no message.
    async fn quiet(&mut self) -> bool {
        tokio::time::timeout(Duration::from_millis(500), self.output.next_line())
            .await
            .is_err()
    }

    async fn stop(mut self) -> (Option<i32>, Vec<String>) {
        drop(self.input.take());
        let status = self.child.wait().await.unwrap();
        (status.code(), self.paths)
    }
}

#[tokio::test]
async fn the_reader_confirms_then_views_and_stops_with_its_relay() {
    let mut reader = Reader::start(&["--project-key", "SYN"]);
    let verified = reader.next(200).await;
    assert_eq!(verified["type"], "verified");
    assert_eq!(verified["cloudId"], SITE);
    assert_eq!(verified["accountId"], "account-a");
    assert_eq!(verified["displayName"], "Synthetic Person");
    assert_eq!(
        verified["project"],
        json!({"id": "10001", "key": "SYN", "name": "Synthetic project"})
    );
    assert!(
        !reader.paths.iter().any(|path| path.contains("search")),
        "nothing is read before start"
    );

    let before_start = Instant::now();
    reader.send(json!({"type": "start"})).await;
    let swept = unix_ms();
    let view = reader.next(200).await;
    assert_eq!(view["type"], "view");
    assert_eq!(view["workstreams"], json!(["alpha", "beta"]));
    assert_eq!(view["unlabelled"], 1);
    // An absolute deadline counted from the sweep, not a duration a forwarder
    // could restart.
    let expires = view["expiresAtMs"].as_u64().unwrap();
    assert!(
        expires > swept + 290_000 && expires <= unix_ms() + 300_000,
        "{expires} vs {swept}"
    );
    // The same deadline on the monotonic clock since start: the sweep began
    // after start, and no later than now.
    assert_within(&view, 300_000, before_start.elapsed());
    let fields: Vec<&String> = view.as_object().unwrap().keys().collect();
    assert_eq!(
        fields.len(),
        7,
        "only the minimal view leaves the reader: {fields:?}"
    );

    let (code, paths) = reader.stop().await;
    assert_eq!(code, Some(0));
    assert!(paths.contains(&"rest/api/3/project/10001".to_owned()));
}

#[tokio::test]
async fn the_reader_stops_without_reading_when_never_started() {
    let mut reader = Reader::start(&["--project-key", "SYN"]);
    assert_eq!(reader.next(200).await["type"], "verified");
    let quiet = tokio::time::timeout(Duration::from_millis(500), reader.output.next_line()).await;
    assert!(
        quiet.is_err(),
        "the reader asked for nothing before start: {quiet:?}"
    );
    let (code, paths) = reader.stop().await;
    assert_eq!(code, Some(0));
    assert!(!paths.iter().any(|path| path.contains("search")));
}

#[tokio::test]
async fn a_refused_identity_ends_the_reader() {
    let mut reader = Reader::start(&["--project-key", "SYN"]);
    let error = reader.next(401).await;
    assert_eq!(error, json!({"type": "error", "failure": "permission"}));
    assert_eq!(reader.stop().await.0, Some(2));

    // There is no timer to set, and no view may outlive My work's window.
    for flags in [
        ["--refresh-seconds", "60"],
        ["--stale-seconds", "301"],
        ["--stale-seconds", "0"],
    ] {
        let mut usage = Reader::start(&["--project-key", "SYN", flags[0], flags[1]]);
        assert_eq!(usage.next(200).await["failure"], "usage", "{flags:?}");
        assert_eq!(usage.stop().await.0, Some(64), "{flags:?}");
    }
}

/// A view's monotonic deadline lies `stale_ms` after its sweep, which began
/// after start and at most `since_start` later.
fn assert_within(view: &Value, stale_ms: u64, since_start: Duration) {
    let after_start = view["expiresAfterStartMs"].as_u64().unwrap();
    let latest = stale_ms + u64::try_from(since_start.as_millis()).unwrap();
    assert!(
        (stale_ms..=latest).contains(&after_start),
        "{after_start} outside {stale_ms}..={latest}"
    );
}

#[tokio::test]
async fn a_shorter_stale_window_bounds_both_deadlines() {
    let mut reader = Reader::start(&["--project-key", "SYN", "--stale-seconds", "5"]);
    assert_eq!(reader.next(200).await["type"], "verified");
    let before_start = Instant::now();
    reader.send(json!({"type": "start"})).await;
    let swept = unix_ms();
    let view = reader.next(200).await;
    let expires = view["expiresAtMs"].as_u64().unwrap();
    assert!(
        expires > swept + 4_000 && expires <= unix_ms() + 5_000,
        "{expires} vs {swept}"
    );
    assert_within(&view, 5_000, before_start.elapsed());
    assert_eq!(reader.stop().await.0, Some(0));
}

fn unix_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// A started reader whose sweeps Jira answers with `answer`.
async fn started(answer: impl Fn(&str) -> (u16, Value)) -> (Reader, Value) {
    let mut reader = Reader::start(&["--project-key", "SYN"]);
    assert_eq!(reader.next(200).await["type"], "verified");
    reader.send(json!({"type": "start"})).await;
    let first = reader.next_with(answer).await;
    (reader, first)
}

/// Whether the reader exits by itself within half a second, and how.
async fn exits_alone(reader: &mut Reader) -> Option<i32> {
    tokio::time::timeout(Duration::from_millis(500), reader.child.wait())
        .await
        .ok()
        .map(|status| status.unwrap().code().unwrap_or(-1))
}

#[tokio::test]
async fn confirmed_access_loss_stops_the_reader_for_good() {
    for (case, refused) in [
        ("401 on the search", ("rest/api/3/search/jql", 401)),
        ("403 on the search", ("rest/api/3/search/jql", 403)),
        ("403 on the project", ("rest/api/3/project/10001", 403)),
        ("404 on the project", ("rest/api/3/project/10001", 404)),
    ] {
        let (mut reader, status) = started(|path| {
            if path == refused.0 {
                (refused.1, json!({}))
            } else {
                jira(path, 200)
            }
        })
        .await;
        assert_eq!(
            status,
            json!({"type": "status", "state": "no_access"}),
            "{case}"
        );
        assert_eq!(
            exits_alone(&mut reader).await,
            Some(3),
            "{case}: it stops itself"
        );
        assert_eq!(
            reader.output.next_line().await.unwrap(),
            None,
            "{case}: nothing follows"
        );
    }
}

#[tokio::test]
async fn another_account_on_the_same_connection_stops_the_reader() {
    let (mut reader, status) = started(|path| {
        if path == "rest/api/3/myself" {
            (
                200,
                json!({"accountId": "account-b", "displayName": "Someone else"}),
            )
        } else {
            jira(path, 200)
        }
    })
    .await;
    assert_eq!(status, json!({"type": "status", "state": "no_access"}));
    assert_eq!(exits_alone(&mut reader).await, Some(3));
    assert!(
        !reader.paths.iter().any(|path| path.contains("search")),
        "nothing of the other account is read"
    );
}

#[tokio::test]
async fn a_rate_limit_an_outage_or_an_empty_project_keeps_the_reader() {
    for (case, status, expected) in [
        (
            "429",
            429,
            json!({"type": "status", "state": "unavailable"}),
        ),
        (
            "400",
            400,
            json!({"type": "status", "state": "unavailable"}),
        ),
        (
            "503",
            503,
            json!({"type": "status", "state": "unavailable"}),
        ),
    ] {
        let (mut reader, answer) = started(|path| {
            if path == "rest/api/3/search/jql" {
                (status, json!({}))
            } else {
                jira(path, 200)
            }
        })
        .await;
        assert_eq!(answer, expected, "{case}");
        assert_eq!(
            exits_alone(&mut reader).await,
            None,
            "{case}: it keeps running"
        );
        assert_eq!(reader.stop().await.0, Some(0), "{case}");
    }
    let (mut reader, view) = started(|path| {
        if path == "rest/api/3/search/jql" {
            (200, json!({"issues": [], "isLast": true}))
        } else {
            jira(path, 200)
        }
    })
    .await;
    assert_eq!(view["type"], "view");
    assert_eq!(view["workstreams"], json!([]));
    assert_eq!(exits_alone(&mut reader).await, None, "empty is an answer");
    assert_eq!(reader.stop().await.0, Some(0));
}

/// Jira with these epics as the project's whole answer.
fn epics(issues: Value) -> impl Fn(&str) -> (u16, Value) {
    move |path| {
        if path == "rest/api/3/search/jql" {
            (200, json!({"issues": issues.clone(), "isLast": true}))
        } else {
            jira(path, 200)
        }
    }
}

#[tokio::test]
async fn the_reader_reads_again_only_when_asked_and_reports_every_answer() {
    let (mut reader, first) = started(|path| jira(path, 200)).await;
    assert_eq!(first["workstreams"], json!(["alpha", "beta"]));
    assert!(reader.quiet().await, "no read without a request");

    // A removed label goes, a new one comes.
    reader.send(json!({"type": "refresh"})).await;
    let changed = reader
        .next_with(epics(json!([
            epic("2", &["ws:beta"]),
            epic("4", &["ws:gamma"])
        ])))
        .await;
    assert_eq!(changed["type"], "view");
    assert_eq!(changed["workstreams"], json!(["beta", "gamma"]));
    // A later sweep, a later deadline on the same origin: at least the quiet
    // half second later.
    let deadline = |view: &Value| view["expiresAfterStartMs"].as_u64().unwrap();
    assert!(
        deadline(&changed) >= deadline(&first) + 500,
        "{changed} after {first}"
    );
    assert!(reader.quiet().await, "one request, one read");

    // An empty project is an answer too.
    reader.send(json!({"type": "refresh"})).await;
    let empty = reader.next_with(epics(json!([]))).await;
    assert_eq!(empty["workstreams"], json!([]));
    assert_eq!(empty["unlabelled"], 0);
    assert_eq!(reader.stop().await.0, Some(0));
}

#[tokio::test]
async fn a_request_during_a_read_joins_it() {
    let mut reader = Reader::start(&["--project-key", "SYN"]);
    assert_eq!(reader.next(200).await["type"], "verified");
    reader.send(json!({"type": "start"})).await;
    let get = reader.line().await;
    assert_eq!(get["type"], "get");
    reader.send(json!({"type": "refresh"})).await;
    reader.send(json!({"type": "refresh"})).await;
    reader.reply(&get, |path| jira(path, 200)).await;
    assert_eq!(reader.next(200).await["type"], "view");
    assert!(
        reader.quiet().await,
        "the running read answered both requests"
    );
    assert_eq!(reader.stop().await.0, Some(0));
}

#[tokio::test]
async fn a_request_inside_jiras_backoff_waits_and_repeating_it_adds_nothing() {
    let (mut reader, first) = started(|path| {
        if path == "rest/api/3/search/jql" {
            (429, json!({}))
        } else {
            jira(path, 200)
        }
    })
    .await;
    assert_eq!(first, json!({"type": "status", "state": "unavailable"}));
    let searches = reader
        .paths
        .iter()
        .filter(|path| path.contains("search"))
        .count();

    for _ in 0..3 {
        reader.send(json!({"type": "refresh"})).await;
    }
    let held = reader.line().await;
    assert_eq!(held["type"], "held");
    let seconds = held["seconds"].as_u64().unwrap();
    assert!(
        (118..=120).contains(&seconds),
        "Jira's 120 seconds: {seconds}"
    );
    assert!(
        reader.quiet().await,
        "nothing reads, and the repeats say nothing more"
    );
    let (code, paths) = reader.stop().await;
    assert_eq!(code, Some(0));
    assert_eq!(
        paths.iter().filter(|path| path.contains("search")).count(),
        searches,
        "no search inside the backoff"
    );
}
