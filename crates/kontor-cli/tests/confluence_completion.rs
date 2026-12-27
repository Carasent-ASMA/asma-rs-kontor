//! Tab completion for `kontor confluence --to`: spaces, pages, time bound.

#[path = "confluence_support/mod.rs"]
mod support;

use std::process::{Command, Output};
use std::time::Instant;
use support::*;

fn run_completion(config: &std::path::Path, shell: &str, words: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kontor"));
    clean_env(&mut command);
    command
        .env("HOME", config.parent().unwrap_or(config))
        .env("CONFLUENCE_API_EMAIL", EMAIL)
        .env("CONFLUENCE_API_TOKEN", TOKEN)
        .env("KONTOR_COMPLETE", shell);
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
        "completion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "completion must be silent: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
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
        .collect()
}

fn root_server() -> Server {
    let server = Server::start();
    server.add_space("OTHER", "Other Space");
    let guide = server.add_page("SPACE", "Guide Page", None, "<p>guide</p>");
    server.add_page("SPACE", "Other Page", None, "<p>other</p>");
    server.add_page("SPACE", "Child Page", Some(&guide), "<p>child</p>");
    server
}

#[test]
fn completion_offers_spaces_and_pages_for_to() {
    let server = root_server();
    let (_temp, config) = fixture(&server);
    let config_text = config.to_string_lossy().into_owned();
    for shell in ["zsh", "fish"] {
        let words = [
            "kontor",
            "confluence",
            "publish",
            "--config-dir",
            &config_text,
            "--to",
            "S",
        ];
        let output = run_completion(&config, shell, &words);
        let found = values(&output, shell);
        assert!(
            found.iter().any(|value| value == "SPACE"),
            "{shell}: {found:?}"
        );
        let words = [
            "kontor",
            "confluence",
            "sync",
            "--config-dir",
            &config_text,
            "--to",
            "G",
        ];
        let output = run_completion(&config, shell, &words);
        let found = values(&output, shell);
        assert!(
            found.iter().any(|value| value == "Guide Page"),
            "{shell}: {found:?}"
        );
        let words = [
            "kontor",
            "confluence",
            "publish",
            "--config-dir",
            &config_text,
            "--to",
            "SPACE/Guide Page/Ch",
        ];
        let output = run_completion(&config, shell, &words);
        let found = values(&output, shell);
        assert!(
            found
                .iter()
                .any(|value| value == "SPACE/Guide Page/Child Page"),
            "{shell}: {found:?}"
        );
    }
}

#[test]
fn completion_shows_folders_and_steps_into_them() {
    let server = Server::start();
    let folder = server.add_folder("SPACE", "Project Folder", None);
    let nested = server.add_folder("SPACE", "Nested Folder", Some(&folder));
    server.add_page("SPACE", "Inside Page", Some(&folder), "<p>inside</p>");
    server.add_page("SPACE", "Deep Page", Some(&nested), "<p>deep</p>");
    let (_temp, config) = fixture(&server);
    let config_text = config.to_string_lossy().into_owned();
    for shell in ["zsh", "fish"] {
        let words = [
            "kontor",
            "confluence",
            "publish",
            "--config-dir",
            &config_text,
            "--to",
            "Pro",
        ];
        let output = run_completion(&config, shell, &words);
        let found = values(&output, shell);
        assert!(
            found.iter().any(|value| value == "Project Folder"),
            "{shell}: {found:?}"
        );

        let words = [
            "kontor",
            "confluence",
            "publish",
            "--config-dir",
            &config_text,
            "--to",
            "SPACE/Project Folder/",
        ];
        let output = run_completion(&config, shell, &words);
        let found = values(&output, shell);
        assert!(
            found
                .iter()
                .any(|value| value == "SPACE/Project Folder/Inside Page"),
            "{shell}: {found:?}"
        );
        assert!(
            found
                .iter()
                .any(|value| value == "SPACE/Project Folder/Nested Folder"),
            "{shell}: {found:?}"
        );

        let words = [
            "kontor",
            "confluence",
            "sync",
            "--config-dir",
            &config_text,
            "--to",
            "SPACE/Project Folder/Nested Folder/De",
        ];
        let output = run_completion(&config, shell, &words);
        let found = values(&output, shell);
        assert!(
            found
                .iter()
                .any(|value| value == "SPACE/Project Folder/Nested Folder/Deep Page"),
            "{shell}: {found:?}"
        );
    }
}

#[test]
fn completion_is_bounded_to_two_seconds_and_silent_on_slow_or_failed_answers() {
    let server = root_server();
    let (_temp, config) = fixture(&server);
    let config_text = config.to_string_lossy().into_owned();
    server.push_failure(
        "GET",
        "/api/v2/",
        Failure::Slow(std::time::Duration::from_secs(30)),
    );
    let start = Instant::now();
    let words = [
        "kontor",
        "confluence",
        "publish",
        "--config-dir",
        &config_text,
        "--to",
        "G",
    ];
    let output = run_completion(&config, "zsh", &words);
    assert!(
        start.elapsed() < std::time::Duration::from_secs(10),
        "completion took {:?}",
        start.elapsed()
    );
    assert!(values(&output, "zsh").is_empty());
    assert!(output.stderr.is_empty());

    for _ in 0..4 {
        server.push_failure(
            "GET",
            "/api/v2/",
            Failure::Status(500, "unavailable".to_owned()),
        );
    }
    let output = run_completion(&config, "zsh", &words);
    assert!(values(&output, "zsh").is_empty());
    assert!(output.stderr.is_empty());
}
