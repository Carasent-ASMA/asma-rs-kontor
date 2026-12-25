//! A Jira change whose answer is lost is read back, never posted twice.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

fn transition(id: &str, name: &str, to_status: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "to": {"name": to_status, "statusCategory": {"key": "indeterminate", "name": to_status}}
    })
}

#[derive(Clone, Debug)]
struct RawRequest {
    method: String,
    path: String,
    body: String,
}

struct RawJira {
    url: String,
    requests: Arc<Mutex<Vec<RawRequest>>>,
}

impl RawJira {
    fn start(apply_effect: bool, stall_seconds: Option<u64>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        let status = Arc::new(Mutex::new(String::from("Open")));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let recorded = Arc::clone(&recorded);
                let status = Arc::clone(&status);
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let request = read_request(&mut stream);
                    recorded.lock().unwrap().push(request.clone());
                    let is_transitions = request.path.contains("/transitions");
                    if request.method == "POST" && is_transitions {
                        if apply_effect {
                            *status.lock().unwrap() = "In Progress".to_owned();
                        }
                        if let Some(seconds) = stall_seconds {
                            std::thread::sleep(Duration::from_secs(seconds));
                        }
                        return;
                    }
                    let body = if is_transitions {
                        json!({
                            "transitions": [transition("31", "Start", "In Progress")]
                        })
                        .to_string()
                    } else {
                        let current = status.lock().unwrap().clone();
                        let key = if current == "In Progress" {
                            "indeterminate"
                        } else {
                            "new"
                        };
                        json!({
                            "fields": {
                                "status": {
                                    "name": current,
                                    "statusCategory": {"key": key, "name": current}
                                }
                            }
                        })
                        .to_string()
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                });
            }
        });
        RawJira {
            url: format!("http://{addr}"),
            requests,
        }
    }

    fn count(&self, method: &str, needle: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.method == method && request.path.contains(needle))
            .count()
    }

    fn post_bodies(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.method == "POST")
            .map(|request| request.body.clone())
            .collect()
    }
}

fn read_request(stream: &mut std::net::TcpStream) -> RawRequest {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).unwrap_or(0);
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find_bytes(&buffer, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..position]).into_owned();
            let content_length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let start = position + 4;
            while buffer.len() < start + content_length {
                let read = stream.read(&mut chunk).unwrap_or(0);
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            let body =
                String::from_utf8_lossy(&buffer[start..buffer.len().min(start + content_length)])
                    .into_owned();
            let mut first = head.lines().next().unwrap_or("").split_whitespace();
            let method = first.next().unwrap_or("").to_owned();
            let path = first.next().unwrap_or("").to_owned();
            return RawRequest { method, path, body };
        }
    }
    RawRequest {
        method: String::new(),
        path: String::new(),
        body: String::new(),
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn run_against_raw(fixture: &Fixture, module: &Path, url: &str, args: &[&str]) -> Output {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, url);
    command.args(["jira", "transition", "--config-dir"]);
    command.arg(&fixture.config);
    command.args(args);
    command.output().unwrap()
}

fn open_issue() -> Value {
    let mut issue = jira_issue(
        500,
        "EXM-31",
        "Bug",
        "Transition me",
        "2026-01-01T00:00:00.000Z",
        &[],
    );
    issue["fields"]["status"] = json!({
        "name": "Open",
        "statusCategory": {"key": "new", "name": "To Do"}
    });
    issue
}

fn fixture_for(server: &JiraServer) -> (Fixture, PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    (fixture, module)
}

fn run_transition(fixture: &Fixture, module: &Path, server: &JiraServer, args: &[&str]) -> Output {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, &server.url);
    command.arg("jira").arg("transition");
    command.arg("--config-dir").arg(&fixture.config);
    command.args(args);
    command.output().unwrap()
}

#[test]
fn transition_server_error_without_change_reads_status_and_reports_unknown() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    server.set_post_status(500);
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let combined = combined(&output);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stderr
            .contains("Jira transition answer was lost; the issue status is Open, not In Progress"),
        "{stderr}"
    );
    assert!(stdout.contains("result is unknown"), "{stdout}");
    assert!(
        stdout.contains("kontor jira search --query EXM-31"),
        "{stdout}"
    );
    assert!(!stdout.contains("Jira issue transitioned"));
    assert!(!combined.contains(JIRA_EMAIL), "{combined:?}");
    assert!(!combined.contains(JIRA_TOKEN), "{combined:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 3);
    assert!(
        server.requests()[2]
            .path
            .ends_with("/rest/api/3/issue/EXM-31")
    );
    assert!(server.requests()[2].query.contains("fields=status"));
}

#[test]
fn transition_gateway_error_after_change_reads_status_and_reports_success() {
    let server = JiraServer::start(vec![open_issue()]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    server.set_post_status_after_change(502);
    let (fixture, module) = fixture_for(&server);
    let output = run_transition(&fixture, &module, &server, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let combined = combined(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ Jira issue transitioned: EXM-31 -> In Progress (Start)\n"
    );
    assert!(!combined.contains(JIRA_EMAIL), "{combined:?}");
    assert!(!combined.contains(JIRA_TOKEN), "{combined:?}");
    assert_eq!(server.changes().len(), 1);
    assert_eq!(server.requests().len(), 3);
    assert!(
        server.requests()[2]
            .path
            .ends_with("/rest/api/3/issue/EXM-31")
    );
    assert!(server.requests()[2].query.contains("fields=status"));
}

#[test]
fn transition_lost_answer_reads_the_status_and_never_posts_twice() {
    let raw = RawJira::start(true, None);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&raw.url));
    let module = fixture.module("shared/one");
    let output = run_against_raw(&fixture, &module, &raw.url, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ Jira issue transitioned: EXM-31 -> In Progress (Start)\n"
    );
    assert_eq!(raw.count("POST", "/transitions"), 1);
    assert_eq!(raw.count("GET", "fields=status"), 1);
    assert_eq!(raw.post_bodies(), vec!["{\"transition\":{\"id\":\"31\"}}"]);

    let raw = RawJira::start(false, None);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&raw.url));
    let module = fixture.module("shared/one");
    let output = run_against_raw(&fixture, &module, &raw.url, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .contains("Jira transition answer was lost; the issue status is Open, not In Progress"),
        "{stderr}"
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("result is unknown"), "{stdout}");
    assert!(
        stdout.contains("kontor jira search --query EXM-31"),
        "{stdout}"
    );
    assert_eq!(raw.count("POST", "/transitions"), 1);
    assert_eq!(raw.count("GET", "fields=status"), 1);
}

#[test]
fn transition_timeout_after_send_is_bounded_and_reads_the_status() {
    let raw = RawJira::start(true, Some(12));
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&raw.url));
    let module = fixture.module("shared/one");
    let started = Instant::now();
    let output = run_against_raw(&fixture, &module, &raw.url, &["EXM-31", "--to", "Start"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(started.elapsed() < Duration::from_secs(12));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "ℹ Jira issue transitioned: EXM-31 -> In Progress (Start)\n"
    );
    assert_eq!(raw.count("POST", "/transitions"), 1);
    assert_eq!(raw.count("GET", "fields=status"), 1);
}
