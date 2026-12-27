//! Tab completion for `kontor jira transition` in zsh and fish: issues for the
//! key and live targets for `--to`, silent when inputs or Jira are missing.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

fn run_completion(mut command: Command, shell: &str, words: &[&str]) -> Output {
    command.env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
        command.env("_CLAP_IFS", "\n");
    }
    command.arg("--").args(words);
    command.output().unwrap()
}

fn parse_candidates(output: &Output, shell: &str) -> Vec<(String, String)> {
    assert!(
        output.status.success(),
        "{shell} completion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{shell} completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            if shell == "zsh" {
                match line.split_once(':') {
                    Some((value, help)) => (value.to_owned(), help.to_owned()),
                    None => (line.to_owned(), String::new()),
                }
            } else {
                match line.split_once('\t') {
                    Some((value, help)) => (value.to_owned(), help.to_owned()),
                    None => (line.to_owned(), String::new()),
                }
            }
        })
        .collect()
}

fn values(candidates: &[(String, String)]) -> Vec<&str> {
    candidates.iter().map(|(value, _)| value.as_str()).collect()
}

fn transition(id: &str, name: &str, to_status: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "to": {"name": to_status}
    })
}

fn fixture_for(server: &JiraServer) -> (Fixture, PathBuf) {
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    (fixture, module)
}

fn assert_no_cache_files(fixture: &Fixture) {
    fn count(root: &Path) -> usize {
        let mut total = 0;
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries {
                let entry = entry.unwrap();
                if entry.path().is_dir() {
                    total += count(&entry.path());
                } else {
                    total += 1;
                }
            }
        }
        total
    }
    assert_eq!(count(&fixture.home), 0, "completion wrote under HOME");
    assert_eq!(
        count(&fixture.xdg),
        0,
        "completion wrote under XDG_CONFIG_HOME"
    );
}

#[test]
fn completion_offers_issue_keys_and_transition_targets() {
    let server = JiraServer::start(vec![
        jira_issue(
            1,
            "EXM-31",
            "Bug",
            "Login crash\nwith \u{1b}[31mcolour",
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            2,
            "EXM-30",
            "Epic",
            "Older epic",
            "2026-01-01T00:00:00.000Z",
            &[],
        ),
    ]);
    server.set_transitions(
        "EXM-31",
        vec![
            transition("31", "Start Development", "In Progress"),
            transition(
                "32",
                &format!("Review\n\u{1b}[31m with {JIRA_TOKEN}"),
                "In Review",
            ),
            transition("31", "Duplicate Start", "In Progress"),
        ],
    );
    let (fixture, module) = fixture_for(&server);
    let config = fixture.config.to_string_lossy().into_owned();

    for shell in ["zsh", "fish"] {
        // Positional key completion reuses the shared issue search.
        let before = server.requests().len();
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "transition",
                "--config-dir",
                &config,
                "EXM-3",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["EXM-31", "EXM-30"],
            "{shell}: {candidates:?}"
        );
        assert!(
            candidates[0].1.contains("Bug: Login crash"),
            "{shell}: {candidates:?}"
        );
        assert!(
            !candidates[0].1.contains('\u{1b}'),
            "{shell}: {candidates:?}"
        );
        let requests = server.requests();
        assert_eq!(requests.len(), before + 1, "{shell}: one attempt");
        assert_eq!(
            requests[before].jql.as_deref(),
            Some("project = EXM AND key ~ \"EXM-3*\" ORDER BY created DESC"),
            "{shell}"
        );

        // Typed key: live transition ids, help with sanitized server text.
        let before = server.requests().len();
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "transition",
                "--config-dir",
                &config,
                "EXM-31",
                "--to",
                "",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["31", "32"],
            "{shell}: {candidates:?}"
        );
        assert_eq!(
            candidates[0].1, "Start Development -> In Progress",
            "{shell}"
        );
        assert!(
            candidates[1].1.starts_with("Review  [31m"),
            "{shell}: {candidates:?}"
        );
        assert!(
            candidates[1].1.contains("[redacted]"),
            "{shell}: {candidates:?}"
        );
        let raw = String::from_utf8_lossy(&output.stdout);
        assert!(!raw.contains('\u{1b}'), "{shell}: {raw:?}");
        assert_eq!(raw.lines().count(), 2, "{shell}: {raw:?}");
        assert!(!raw.contains(JIRA_TOKEN), "{shell}: {raw:?}");
        let requests = server.requests();
        assert_eq!(requests.len(), before + 1, "{shell}: one attempt");
        assert!(requests[before].path.ends_with("/issue/EXM-31/transitions"));
        assert!(
            requests[before].query.is_empty(),
            "{shell}: transitions GET has no query"
        );

        // Filtering matches id, name and destination status.
        for (typed, expected) in [
            ("rev", vec!["32"]),
            ("progress", vec!["31"]),
            ("in", vec!["31", "32"]),
        ] {
            let mut command = fixture.command(&module);
            fixture.with_jira(&mut command, &server.url);
            let output = run_completion(
                command,
                shell,
                &[
                    "kontor",
                    "jira",
                    "transition",
                    "--config-dir",
                    &config,
                    "EXM-31",
                    "--to",
                    typed,
                ],
            );
            let candidates = parse_candidates(&output, shell);
            assert_eq!(
                values(&candidates),
                expected,
                "{shell} {typed}: {candidates:?}"
            );
        }
    }
    assert_no_cache_files(&fixture);
}

#[test]
fn completion_uses_the_branch_name_only_when_the_project_matches() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-31",
        "Bug",
        "Branch work",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);
    let config = fixture.config.to_string_lossy().into_owned();

    for shell in ["zsh", "fish"] {
        // Branch-name fallback when no key is typed yet.
        git(
            &module,
            &["checkout", "-q", "-B", "feat/EXM-31-branch-work"],
        );
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "transition",
                "--config-dir",
                &config,
                "--to",
                "",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(values(&candidates), vec!["31"], "{shell}: {candidates:?}");

        // Another project's key in the branch name resolves nothing.
        git(&module, &["checkout", "-q", "-B", "feat/OTHER-9-work"]);
        let before = server.requests().len();
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "transition",
                "--config-dir",
                &config,
                "--to",
                "",
            ],
        );
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stdout.is_empty(), "{shell}: {:?}", output.stdout);
        assert_eq!(server.requests().len(), before, "{shell}: no request");
    }
    assert_no_cache_files(&fixture);
}

#[test]
fn completion_is_silent_when_config_login_or_jira_fails() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-31",
        "Bug",
        "Work",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_transitions("EXM-31", vec![transition("31", "Start", "In Progress")]);
    let (fixture, module) = fixture_for(&server);
    let config = fixture.config.to_string_lossy().into_owned();

    for shell in ["zsh", "fish"] {
        // Missing config: silent, exit 0.
        let missing = fixture.temp.path().join("missing");
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "transition",
                "--config-dir",
                missing.to_str().unwrap(),
                "EXM-31",
                "--to",
                "",
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{shell}");
        assert!(output.stdout.is_empty() && output.stderr.is_empty());

        // Missing login: silent, no request.
        let before = server.requests().len();
        let command = fixture.command(&module);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "transition",
                "--config-dir",
                &config,
                "EXM-31",
                "--to",
                "",
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{shell}");
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
        assert_eq!(server.requests().len(), before);

        // Unauthorized: silent.
        server.set_status(401);
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "transition",
                "--config-dir",
                &config,
                "EXM-31",
                "--to",
                "",
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{shell}");
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{shell}"
        );
        server.set_status(0);
    }

    // Slow Jira: one attempt, returns within the completion budget.
    server.set_delay(Duration::from_millis(2600));
    let before = server.requests().len();
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    let started = Instant::now();
    let output = run_completion(
        command,
        "fish",
        &[
            "kontor",
            "jira",
            "transition",
            "--config-dir",
            &config,
            "EXM-31",
            "--to",
            "",
        ],
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(server.requests().len(), before + 1);
    assert_no_cache_files(&fixture);
}
