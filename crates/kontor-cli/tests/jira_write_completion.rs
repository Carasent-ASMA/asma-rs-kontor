//! Tab completion for `kontor jira create`, `describe` and `assign`.

#[path = "git_branch_support/mod.rs"]
mod support;
#[path = "jira_write_support/mod.rs"]
mod write_support;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use support::*;
use write_support::*;

fn run_completion(mut command: Command, shell: &str, words: &[&str]) -> Output {
    command.env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
        command.env("_CLAP_IFS", "\n");
    }
    command.arg("--").args(words);
    command.output().unwrap()
}

fn values(output: &Output, shell: &str) -> Vec<String> {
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
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let cut = if shell == "zsh" { ':' } else { '\t' };
            line.split_once(cut)
                .map_or(line, |(value, _)| value)
                .to_owned()
        })
        .collect()
}

fn count_files(root: &Path) -> usize {
    let mut total = 0;
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries {
            let entry = entry.unwrap();
            if entry.path().is_dir() {
                total += count_files(&entry.path());
            } else {
                total += 1;
            }
        }
    }
    total
}

#[test]
fn completion_offers_issue_keys_types_and_config_choices() {
    let server = JiraServer::start(vec![
        jira_issue(
            1,
            "EXM-31",
            "Bug",
            "Newest\n\u{1b}[31m",
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            2,
            "EXM-30",
            "Epic",
            "Older",
            "2026-01-01T00:00:00.000Z",
            &[],
        ),
    ]);
    let (fixture, module) = fixture_for(&server);
    let config = fixture.config.to_string_lossy().into_owned();

    for shell in ["zsh", "fish"] {
        for command_name in ["describe", "assign"] {
            let mut command = fixture.command(&module);
            fixture.with_jira(&mut command, &server.url);
            let output = run_completion(
                command,
                shell,
                &[
                    "kontor",
                    "jira",
                    command_name,
                    "--config-dir",
                    &config,
                    "EXM-3",
                ],
            );
            assert_eq!(
                values(&output, shell),
                vec!["EXM-31", "EXM-30"],
                "{shell} {command_name}"
            );
        }

        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "jira",
                "create",
                "--config-dir",
                &config,
                "--type",
                "",
            ],
        );
        assert_eq!(
            values(&output, shell),
            vec![
                "feature", "bug", "refactor", "perf", "test", "chore", "docs", "style", "security"
            ],
            "{shell} --type"
        );

        let cases: &[(&str, &str, Vec<&str>)] = &[
            (
                "--issue-type",
                "",
                vec!["Bug", "Task", "Tech tasks", "User Story"],
            ),
            ("--issue-type", "T", vec!["Task", "Tech tasks"]),
            ("--issue-type", "U", vec!["User Story"]),
            ("--type", "doc", vec!["docs"]),
            ("--product", "", vec!["Alpha Web", "Both", "Shared"]),
            ("--product", "S", vec!["Shared"]),
            ("--service", "C", vec!["Calendar"]),
            ("--severity", "", vec!["Critical", "High", "Low", "Medium"]),
        ];
        for (option, prefix, expected) in cases {
            let mut command = fixture.command(&module);
            fixture.with_jira(&mut command, &server.url);
            let output = run_completion(
                command,
                shell,
                &[
                    "kontor",
                    "jira",
                    "create",
                    "--config-dir",
                    &config,
                    option,
                    prefix,
                ],
            );
            assert_eq!(
                values(&output, shell),
                *expected,
                "{shell} {option} {prefix}"
            );
        }
        let output = run_completion(
            fixture.command(&module),
            shell,
            &[
                "kontor",
                "jira",
                "create",
                "--config-dir",
                &config,
                "--product",
                "B",
            ],
        );
        let candidates = values(&output, shell);
        assert_eq!(candidates, vec!["Both"], "{shell} missing login");

        let missing = fixture.temp.path().join("missing");
        let output = run_completion(
            fixture.command(&module),
            shell,
            &[
                "kontor",
                "jira",
                "create",
                "--config-dir",
                missing.to_str().unwrap(),
                "--product",
                "",
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{shell}");
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{shell}: no fallback to another config folder"
        );
    }
    assert_eq!(count_files(&fixture.home), 0, "completion wrote under HOME");
    assert_eq!(count_files(&fixture.xdg), 0, "completion wrote under XDG");
}
