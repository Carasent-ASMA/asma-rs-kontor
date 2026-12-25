//! `kontor jira search` stays bounded when interrupted while reading.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use support::*;

fn fixture_for(server: &JiraServer) -> (Fixture, PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    (fixture, module)
}

fn wait_for_child(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("child did not exit within 5 seconds");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_requests(server: &JiraServer, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if server.requests().len() >= count {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {count} requests");
}

#[test]
fn search_is_interrupted_immediately_and_bounded() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Slow search",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let (fixture, module) = fixture_for(&server);
    server.set_delay(Duration::from_secs(30));
    let stdout_path = fixture.temp.path().join("search-out");
    let stderr_path = fixture.temp.path().join("search-err");
    let mut command: Command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command.args(["jira", "search", "--config-dir"]);
    command.arg(&fixture.config);
    let mut child = spawn_with_files(command, &stdout_path, &stderr_path);
    wait_for_requests(&server, 1);
    let started = Instant::now();
    send_int(child.id());
    let status = wait_for_child(&mut child);
    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "interrupt was not immediate"
    );
    let stderr = std::fs::read_to_string(&stderr_path).unwrap();
    assert!(
        stderr.contains("Jira search failed (interrupted)"),
        "{stderr:?}"
    );
    assert!(std::fs::read_to_string(&stdout_path).unwrap().is_empty());
    assert!(server.changes().is_empty());
}
