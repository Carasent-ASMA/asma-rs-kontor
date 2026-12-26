//! Shell completion for sync scope, `--repo` and `--remote`.

#[path = "git_workspace_support/mod.rs"]
mod support;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use support::*;

fn run_completion(fixture: &Fixture, shell: &str, words: &[&str]) -> Output {
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    command
        .current_dir(&fixture.root)
        .env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        command
            .env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string())
            .env("_CLAP_IFS", "\n");
    }
    command.arg("--").args(words).output().unwrap()
}

fn candidates(output: &Output, shell: &str) -> Vec<String> {
    assert!(
        output.status.success(),
        "{shell} completion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            if shell == "zsh" {
                line.split_once(':')
                    .map_or(line, |(value, _)| value)
                    .to_owned()
            } else {
                line.split_once('\t')
                    .map_or(line, |(value, _)| value)
                    .to_owned()
            }
        })
        .filter(|value| !value.starts_with('-'))
        .collect()
}

fn count_files(root: &Path) -> usize {
    fn walk(path: &Path) -> usize {
        let mut total = 0;
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    total += walk(&entry.path());
                } else {
                    total += 1;
                }
            }
        }
        total
    }
    walk(root)
}

#[test]
fn scope_positional_repo_and_remote_complete_in_zsh_and_fish() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let one = fixture.module("shared/one");
    git(
        &one,
        &[
            "remote",
            "add",
            "upstream",
            fixture.origin("shared/one").to_str().unwrap(),
        ],
    );
    for shell in ["zsh", "fish"] {
        let scope = run_completion(&fixture, shell, &["kontor", "sync", ""]);
        let values = candidates(&scope, shell);
        for expected in ["one", "two", "example-work", "root", "all", "*"] {
            assert!(
                values.iter().any(|value| value == expected),
                "{shell}: {expected} missing from {values:?}"
            );
        }
        assert!(
            values.iter().all(|value| !value.starts_with('-')),
            "{shell}: {values:?}"
        );

        let repo = run_completion(&fixture, shell, &["kontor", "git", "--repo", ""]);
        let values = candidates(&repo, shell);
        for expected in ["one", "two", "example-work", "root", "all", "*"] {
            assert!(
                values.iter().any(|value| value == expected),
                "{shell}: {expected} missing from --repo {values:?}"
            );
        }

        let remote = run_completion(
            &fixture,
            shell,
            &[
                "kontor",
                "git",
                "--repo",
                "shared/one",
                "prune-branches",
                "--remote",
                "",
            ],
        );
        let values = candidates(&remote, shell);
        assert_eq!(values, vec!["origin", "upstream"], "{shell}: {values:?}");

        let filtered = run_completion(
            &fixture,
            shell,
            &[
                "kontor",
                "git",
                "--repo",
                "shared/one",
                "verify-pointers",
                "--remote",
                "u",
            ],
        );
        let values = candidates(&filtered, shell);
        assert_eq!(values, vec!["upstream"], "{shell}: {values:?}");

        let sync_check = run_completion(
            &fixture,
            shell,
            &[
                "kontor",
                "git",
                "--repo",
                "shared/one",
                "sync-check",
                "--remote",
                "o",
            ],
        );
        let values = candidates(&sync_check, shell);
        assert_eq!(values, vec!["origin"], "{shell}: {values:?}");
    }
    assert_eq!(count_files(&fixture.home), 0, "completion wrote under HOME");
    assert_eq!(
        count_files(&fixture.xdg),
        0,
        "completion wrote under XDG_CONFIG_HOME"
    );
}

#[test]
fn scope_completion_prefers_prefix_matches_and_prefers_missing_config_silently() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let output = run_completion(&fixture, "fish", &["kontor", "sync", "o"]);
    let values = candidates(&output, "fish");
    assert_eq!(
        values.first().map(String::as_str),
        Some("one"),
        "{values:?}"
    );
    assert!(values.iter().any(|value| value == "root"), "{values:?}");

    let mut command = Command::new(binary());
    clean_environment(&mut command);
    command
        .current_dir(&fixture.root)
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .env("KONTOR_COMPLETE", "fish")
        .args(["--", "kontor", "sync", ""]);
    let missing = command.output().unwrap();
    assert!(missing.status.success());
    assert!(candidates(&missing, "fish").is_empty());
}
