#![allow(dead_code, unreachable_pub, unused_imports)]
//! Stand-in Confluence server and CLI fixture for the local tests.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

mod handlers;
mod handlers_api;
mod handlers_store;
mod server;

pub use server::{EMAIL, Failure, Folder, LoggedRequest, Page, Server, TOKEN};

pub fn fixture(server: &Server) -> (TempDir, PathBuf) {
    fixture_with_url(&server.url, "SPACE")
}

pub fn fixture_with_url(base_url: &str, space: &str) -> (TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    std::fs::create_dir_all(config.join("orchestration")).unwrap();
    std::fs::write(
        config.join("orchestration/tooling.yml"),
        format!(
            "schema_version: 1\nservices:\n  confluence_base_url: '{base_url}'\n  confluence_space: '{space}'\n"
        ),
    )
    .unwrap();
    (temp, config)
}

pub fn clean_env(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy().into_owned();
        if key.starts_with("KONTOR_")
            || key.starts_with("CONFLUENCE_")
            || key.starts_with("JIRA_")
            || key == "COMPLETE"
        {
            command.env_remove(key);
        }
    }
}

pub fn run(config: &Path, args: &[&str]) -> Output {
    run_env(config, args, &[])
}

pub fn run_env(config: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kontor"));
    clean_env(&mut command);
    command
        .current_dir(config.parent().unwrap_or(config))
        .env("HOME", config.parent().unwrap_or(config))
        .env("CONFLUENCE_API_EMAIL", EMAIL)
        .env("CONFLUENCE_API_TOKEN", TOKEN);
    for (key, value) in env {
        command.env(key, value);
    }
    command.arg("confluence");
    command.args(args);
    command.arg("--config-dir").arg(config);
    command.output().unwrap()
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
