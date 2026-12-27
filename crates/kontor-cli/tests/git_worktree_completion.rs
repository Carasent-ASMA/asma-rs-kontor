//! Dynamic completion for `kontor worktree` in zsh and fish.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::path::Path;
use std::process::{Command, Output};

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

fn candidates(output: &Output, shell: &str) -> Vec<String> {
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
                line.split_once(':')
                    .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
            } else {
                line.split_once('\t')
                    .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
            }
        })
        .filter(|value| !value.starts_with('-'))
        .collect()
}

fn init_workspace() -> (Fixture, String, String) {
    let server = JiraServer::start(vec![
        jira_issue(
            101,
            "EXM-101",
            "Bug",
            "Billing bug",
            "2026-01-01T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            102,
            "EXM-102",
            "Bug",
            "Login crash",
            "2026-01-03T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            103,
            "EXM-103",
            "Story",
            "Other work",
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
    ]);
    let fixture = Fixture::new_with_site(
        &["shared/one", "shared/two", "other/three"],
        Some(&server.url),
    );
    let one = fixture.module("shared/one");
    let two = fixture.module("shared/two");
    let _three = fixture.module("other/three");
    for (module, module_path, issue) in [
        (&one, "shared/one", "EXM-101"),
        (&one, "shared/one", "EXM-102"),
        (&two, "shared/two", "EXM-103"),
    ] {
        let mut command = fixture.command(module);
        fixture.with_jira(&mut command, &server.url);
        let output = command
            .arg("worktree")
            .args(["add", issue, "--mod", module_path])
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    }
    let config = fixture.config.to_string_lossy().into_owned();
    (fixture, config, server.url)
}

#[test]
fn completion_offers_modules_issues_and_worktrees_in_zsh_and_fish() {
    let (fixture, config, site) = init_workspace();
    let root = fixture.root.to_string_lossy().into_owned();
    let module = fixture.root.join("shared/one");
    for shell in ["zsh", "fish"] {
        // --mod on add, list and remove proposes catalog module paths.
        for subcommand in ["add", "list", "remove"] {
            let output = run_completion(
                fixture.command(&module),
                shell,
                &[
                    "kontor",
                    "worktree",
                    subcommand,
                    "--config-dir",
                    &config,
                    "--project-root",
                    &root,
                    "--mod",
                    "",
                ],
            );
            assert_eq!(
                candidates(&output, shell),
                vec!["other/three", "shared/one", "shared/two"],
                "{shell} {subcommand}"
            );
        }
        {
            let command = fixture.command(&module);
            let output = run_completion(
                command,
                shell,
                &[
                    "kontor",
                    "worktree",
                    "add",
                    "--config-dir",
                    &config,
                    "--project-root",
                    &root,
                    "--mod",
                    "shared/",
                ],
            );
            let values = candidates(&output, shell);
            assert_eq!(values, vec!["shared/one", "shared/two"], "{shell}: prefix");
        }

        // Jira issues for add.
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &site);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "worktree",
                "add",
                "--config-dir",
                &config,
                "--project-root",
                &root,
                "--mod",
                "shared/one",
                "",
            ],
        );
        assert_eq!(
            candidates(&output, shell),
            vec!["EXM-102", "EXM-103", "EXM-101"],
            "{shell} add issues"
        );
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &site);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "worktree",
                "add",
                "--config-dir",
                &config,
                "--project-root",
                &root,
                "--mod",
                "shared/one",
                "EXM-101",
            ],
        );
        assert_eq!(
            candidates(&output, shell),
            vec!["EXM-101"],
            "{shell} issue prefix"
        );

        // Existing worktrees of the selected module for remove.
        let output = run_completion(
            fixture.command(&module),
            shell,
            &[
                "kontor",
                "worktree",
                "remove",
                "--config-dir",
                &config,
                "--project-root",
                &root,
                "--mod",
                "shared/one",
                "",
            ],
        );
        assert_eq!(
            candidates(&output, shell),
            vec!["exm-101", "exm-102"],
            "{shell} remove one"
        );
        let output = run_completion(
            fixture.command(&module),
            shell,
            &[
                "kontor",
                "worktree",
                "remove",
                "--config-dir",
                &config,
                "--project-root",
                &root,
                "--mod",
                "shared/two",
                "",
            ],
        );
        assert_eq!(
            candidates(&output, shell),
            vec!["exm-103"],
            "{shell} remove two"
        );
        let output = run_completion(
            fixture.command(&module),
            shell,
            &[
                "kontor",
                "worktree",
                "remove",
                "--config-dir",
                &config,
                "--project-root",
                &root,
                "",
            ],
        );
        assert_eq!(
            candidates(&output, shell),
            vec!["exm-101", "exm-102", "exm-103"],
            "{shell} remove all"
        );
        let output = run_completion(
            fixture.command(&module),
            shell,
            &[
                "kontor",
                "worktree",
                "remove",
                "--config-dir",
                &config,
                "--project-root",
                &root,
                "--mod",
                "shared/one",
                "exm-10",
            ],
        );
        assert_eq!(
            candidates(&output, shell),
            vec!["exm-101", "exm-102"],
            "{shell} remove prefix"
        );
    }
}

#[test]
fn completion_is_silent_without_config_or_workspace() {
    let temp = tempfile::tempdir().unwrap();
    for shell in ["zsh", "fish"] {
        for words in [
            vec!["kontor", "worktree", "add", "--mod", ""],
            vec!["kontor", "worktree", "add", "--mod", "shared/one", "EXM"],
            vec!["kontor", "worktree", "remove", "--mod", "shared/one", "exm"],
            vec!["kontor", "worktree", "list", "--mod", "s"],
        ] {
            let mut command = Command::new(binary());
            clean_environment(&mut command);
            command
                .current_dir(temp.path())
                .env("XDG_STATE_HOME", temp.path().join("state"));
            let output = run_completion(command, shell, &words);
            assert!(output.status.success(), "{shell} {words:?}");
            assert!(
                output.stdout.is_empty(),
                "{shell} {words:?}: {:?}",
                output.stdout
            );
            assert!(
                output.stderr.is_empty(),
                "{shell} {words:?}: {:?}",
                output.stderr
            );
        }
    }
    let _ = Path::new("");
}
