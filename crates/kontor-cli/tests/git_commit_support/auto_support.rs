#![allow(dead_code)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use super::commit_command;
use super::fixture::Fixture;

pub const AI_USER_ENV: &str = "KONTOR_TEST_AI_USER";
pub const AI_TOKEN_ENV: &str = "KONTOR_TEST_AI_TOKEN";
pub const AI_USER_EMAIL: &str = "zq9user@example.invalid";
pub const AI_USER_NAME: &str = "zq9user";
pub const AI_TOKEN: &str = "zq9-token-value";
pub const AI_BASIC: &str = "enE5dXNlcjp6cTktdG9rZW4tdmFsdWU=";
pub const AI_HEADER: &str = "Bearer enE5dXNlcjp6cTktdG9rZW4tdmFsdWU=";

pub fn configure_commit_message(
    fixture: &Fixture,
    service: Option<&str>,
    prompt_file: Option<&str>,
    user_env: &str,
    token_env: &str,
) {
    configure_commit_message_optional(fixture, service, prompt_file, user_env, Some(token_env));
}

pub fn configure_commit_message_without_token_env(
    fixture: &Fixture,
    service: Option<&str>,
    prompt_file: Option<&str>,
    user_env: &str,
) {
    configure_commit_message_optional(fixture, service, prompt_file, user_env, None);
}

fn configure_commit_message_optional(
    fixture: &Fixture,
    service: Option<&str>,
    prompt_file: Option<&str>,
    user_env: &str,
    token_env: Option<&str>,
) {
    let path = fixture.config.join("orchestration/orchestration.yml");
    let text = fs::read_to_string(&path).unwrap();
    let mut block = String::from("  commit_message:\n");
    if let Some(service) = service {
        block.push_str(&format!("    service: '{service}'\n"));
    }
    if let Some(prompt_file) = prompt_file {
        block.push_str(&format!("    prompt_file: '{prompt_file}'\n"));
    }
    block.push_str(&format!("    user_env: {user_env}\n"));
    if let Some(token_env) = token_env {
        block.push_str(&format!("    token_env: {token_env}\n"));
    }
    let text = text.replacen("  forge:\n", &format!("{block}  forge:\n"), 1);
    assert!(text.contains("commit_message:"), "config was updated");
    fs::write(&path, text).unwrap();
}

pub fn write_prompt_file(fixture: &Fixture, relative: &str, content: &str) {
    let path = fixture.config.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

pub fn auto_envs() -> [(&'static str, &'static str); 2] {
    [(AI_USER_ENV, AI_USER_EMAIL), (AI_TOKEN_ENV, AI_TOKEN)]
}

fn apply_envs(command: &mut Command, envs: &[(&str, &str)]) {
    command.env_remove(AI_USER_ENV);
    command.env_remove(AI_TOKEN_ENV);
    for (key, _) in envs {
        command.env_remove(key);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
}

pub fn auto_commit_command(
    fixture: &Fixture,
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> Command {
    let mut command = commit_command(fixture, cwd, args);
    apply_envs(&mut command, envs);
    command
}

pub fn run_auto_commit(
    fixture: &Fixture,
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> Output {
    auto_commit_command(fixture, cwd, args, envs)
        .output()
        .unwrap()
}

pub fn auto_top_command(
    fixture: &Fixture,
    cwd: &Path,
    subcommand: &str,
    args: &[&str],
    envs: &[(&str, &str)],
) -> Command {
    let mut command = fixture.command(cwd);
    apply_envs(&mut command, envs);
    command
        .arg(subcommand)
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    command.args(args);
    command
}

pub fn run_auto_top(
    fixture: &Fixture,
    cwd: &Path,
    subcommand: &str,
    args: &[&str],
    envs: &[(&str, &str)],
) -> Output {
    auto_top_command(fixture, cwd, subcommand, args, envs)
        .output()
        .unwrap()
}
