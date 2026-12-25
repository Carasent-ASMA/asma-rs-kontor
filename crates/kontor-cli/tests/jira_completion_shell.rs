//! Real fish/zsh completion functions for `kontor jira transition`.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use support::*;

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

fn write_shell_init(fixture: &Fixture, shell: &str) -> PathBuf {
    let mut command = fixture.command(fixture.temp.path());
    let output = command
        .args(["shell-init", "--shell", shell])
        .arg("--config-dir")
        .arg(&fixture.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{shell} shell-init failed: {output:?}"
    );
    let path = fixture.temp.path().join(format!("init.{shell}"));
    fs::write(&path, output.stdout).unwrap();
    path
}

fn find_program(name: &str) -> Option<PathBuf> {
    let output = Command::new("which").arg(name).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn run_interactive(
    shell: &Path,
    script: &str,
    cwd: &Path,
    fixture: &Fixture,
    jira_url: &str,
) -> Output {
    let mut command = Command::new(shell);
    let is_zsh = shell.file_name().and_then(|name| name.to_str()) == Some("zsh");
    if is_zsh {
        command.args(["-f", "-i", "-c", script]);
    } else {
        command.args(["--no-config", "-i", "-c", script]);
    }
    command
        .current_dir(cwd)
        .env("TERM", "dumb")
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .env("JIRA_EMAIL", JIRA_EMAIL)
        .env("JIRA_API_TOKEN", JIRA_TOKEN)
        .env("JIRA_BASE_URL", jira_url)
        .env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .output()
        .unwrap()
}

fn section<'a>(stdout: &'a str, name: &str) -> &'a str {
    stdout
        .split(name)
        .nth(1)
        .unwrap_or_else(|| panic!("missing section {name} in {stdout}"))
        .split("===")
        .next()
        .unwrap_or("")
}

#[test]
fn real_fish_completion_offers_jira_keys_and_targets() {
    let Some(fish) = find_program("fish") else {
        eprintln!("SKIPPED: fish is not installed; real fish jira completion was not run");
        return;
    };
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-31",
        "Bug",
        "Login crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_transitions(
        "EXM-31",
        vec![transition("31", "Start Development", "In Progress")],
    );
    let (fixture, module) = fixture_for(&server);
    let init = write_shell_init(&fixture, "fish");
    let config = fixture.config.to_string_lossy().into_owned();
    let script = format!(
        "source '{}'\necho ===KEY===; complete -C 'kontor jira transition --config-dir {} '\necho ===TO===; complete -C 'kontor jira transition --config-dir {} EXM-31 --to '",
        init.display(),
        config,
        config
    );
    let output = run_interactive(&fish, &script, &module, &fixture, &server.url);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "fish completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let key = section(&stdout, "===KEY===");
    assert!(key.contains("EXM-31"), "fish key: {stdout}");
    let to = section(&stdout, "===TO===");
    assert!(to.contains("31"), "fish target: {stdout}");
    assert!(to.contains("Start Development"), "fish help: {stdout}");
}

#[test]
fn real_zsh_completion_offers_jira_keys_and_targets() {
    let Some(zsh) = find_program("zsh") else {
        eprintln!("SKIPPED: zsh is not installed; real zsh jira completion was not run");
        return;
    };
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-31",
        "Bug",
        "Login crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_transitions(
        "EXM-31",
        vec![transition("31", "Start Development", "In Progress")],
    );
    let (fixture, module) = fixture_for(&server);
    let init = write_shell_init(&fixture, "zsh");
    let dump = fixture.temp.path().join("zcompdump");
    let config = fixture.config.to_string_lossy().into_owned();
    let script = format!(
        "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\ntypeset -A compstate\n\
         _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
         _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
         print -r -- '===KEY==='; _complete kontor jira transition --config-dir '{}' ''\n\
         print -r -- '===TO==='; _complete kontor jira transition --config-dir '{}' EXM-31 --to ''",
        dump.display(),
        init.display(),
        config,
        config
    );
    let output = run_interactive(&zsh, &script, &module, &fixture, &server.url);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "zsh completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let key = section(&stdout, "===KEY===");
    assert!(key.contains("EXM-31"), "zsh key: {stdout}");
    let to = section(&stdout, "===TO===");
    assert!(to.contains("31"), "zsh target: {stdout}");
    assert!(to.contains("Start Development"), "zsh help: {stdout}");
}
