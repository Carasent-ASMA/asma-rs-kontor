//! `kontor plan` hands over to the workflow pack's own program.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Command as ProcessCommand;

use assert_cmd::Command;
use predicates::prelude::*;

/// A program that reports its arguments, and ends with a class of its own.
const FAKE: &str = "#!/bin/sh\nfor part in \"$@\"; do echo \"[$part]\"; done\nexit 7\n";

fn kontor(path: &Path) -> Command {
    let state = path.join("kontor-state");
    let folder = path.canonicalize().expect("a folder");
    std::fs::create_dir_all(folder.join("orchestration")).expect("config folder");
    std::fs::write(
        folder.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject:\n  key: EXM\n  resource_roots:\n    project: example-org/example-project\n",
    )
    .expect("project entry");
    let identity = kontor_config::verify_project(&folder)
        .expect("project identity")
        .identity;
    let project = state.join("kontor/projects").join(&identity);
    std::fs::create_dir_all(&project).expect("project state");
    let record = project.join("source.json");
    std::fs::write(
        &record,
        serde_json::json!({
            "schema_version": 1,
            "config_dir": folder.to_str().expect("utf-8 path"),
            "project": identity,
            "source": "local",
        })
        .to_string(),
    )
    .expect("record");
    std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600)).expect("mode");
    let mut command = Command::cargo_bin("kontor").expect("the kontor binary");
    command
        .env_clear()
        .env("PATH", path)
        .env("HOME", path)
        .env("XDG_STATE_HOME", &state);
    command
}

fn installed() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("a folder");
    let program = home.path().join("kontor-fleet");
    std::fs::write(&program, FAKE).expect("a program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).expect("a mode");
    home
}

#[test]
fn plan_commands_forward_explicit_options_and_file_separator() {
    let home = installed();
    let folder = home.path().canonicalize().expect("a folder");
    let named = format!("[--config-dir={}]\n", folder.display());
    let cases: Vec<(Vec<&str>, String)> = vec![
        (
            vec![
                "plan",
                "validate",
                "--config-dir",
                "--for-launch",
                "--tasks",
                "T-1,T-2",
                "--",
                "a.md",
                "b plan.md",
            ],
            "[plan]\n[validate]\n[--require-bindings]\n[--tasks=T-1,T-2]\n\
             [--]\n[a.md]\n[b plan.md]\n"
                .to_owned(),
        ),
        (
            vec!["plan", "sync", "--config-dir", "a.md"],
            "[plan]\n[sync]\n[--]\n[a.md]\n".to_owned(),
        ),
        (
            vec!["plan", "export", "--config-dir", "a.md"],
            "[plan]\n[export]\n[--]\n[a.md]\n".to_owned(),
        ),
        (
            vec!["plan", "render", "--config-dir", "a.md"],
            "[plan]\n[render]\n[--]\n[a.md]\n".to_owned(),
        ),
        (
            vec!["plan", "check-changes", "--config-dir", "--staged"],
            "[plan]\n[check-changes]\n[--staged]\n".to_owned(),
        ),
        (
            vec![
                "plan",
                "check-changes",
                "--config-dir",
                "--head",
                "HEAD",
                "--base",
                "HEAD~1",
            ],
            "[plan]\n[check-changes]\n[--head=HEAD]\n[--base=HEAD~1]\n".to_owned(),
        ),
        (
            vec![
                "plan",
                "validate",
                "--config-dir",
                "--project-key",
                "DEMO",
                "a.md",
            ],
            "[--project-key=DEMO]\n[plan]\n[validate]\n[--]\n[a.md]\n".to_owned(),
        ),
    ];
    for (arguments, tail) in cases {
        let mut args = arguments;
        let folder_text = folder.to_str().expect("a path");
        if let Some(position) = args.iter().position(|arg| *arg == "--config-dir") {
            args.insert(position + 1, folder_text);
        }
        kontor(home.path())
            .args(&args)
            .assert()
            .code(7)
            .stdout(format!("{named}{tail}"));
    }
    kontor(home.path())
        .env("KONTOR_CONFIG_DIR", home.path())
        .args(["plan", "validate", "a.md"])
        .assert()
        .code(7)
        .stdout(format!("{named}[plan]\n[validate]\n[--]\n[a.md]\n"));
}

#[test]
fn plan_wrong_choices_and_missing_program_are_named() {
    let home = installed();
    for (arguments, reason) in [
        (
            vec![
                "plan",
                "validate",
                "--base-url",
                "http://127.0.0.1:1",
                "a.md",
            ],
            "takes no --base-url",
        ),
        (
            vec!["plan", "validate", "--state-root", "/another-realm", "a.md"],
            "takes no --state-root",
        ),
        (vec!["plan", "validate"], "PLANS"),
        (vec!["plan", "sync"], "PLAN"),
        (vec!["plan"], "validate"),
        (
            vec!["plan", "validate", "--config-dir", "/absent-folder", "a.md"],
            "does not exist",
        ),
    ] {
        kontor(home.path())
            .args(arguments)
            .assert()
            .code(2)
            .stderr(predicate::str::contains(reason));
    }
    let empty = tempfile::tempdir().expect("a folder");
    let refused = |reason: &str| {
        kontor(empty.path())
            .args(["plan", "validate", "a.md"])
            .assert()
            .code(2)
            .stdout("")
            .stderr(predicate::str::contains(reason.to_owned()));
    };
    refused("kontor-fleet is not installed");
    std::fs::write(empty.path().join("kontor-fleet"), FAKE).expect("a file");
    refused("kontor-fleet cannot be started");
}

#[test]
fn plan_help_names_commands_and_options() {
    let home = installed();
    let output = kontor(home.path())
        .args(["plan", "--help"])
        .output()
        .expect("help runs");
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    for command in ["validate", "sync", "render", "export", "check-changes"] {
        assert!(
            text.contains(command),
            "plan help is missing {command}: {text}"
        );
    }
    for (command, options) in [
        ("validate", vec!["--for-launch", "--tasks", "--config-dir"]),
        ("sync", vec!["--config-dir"]),
        ("render", vec!["--config-dir"]),
        ("export", vec!["--config-dir"]),
        (
            "check-changes",
            vec!["--staged", "--head", "--base", "--config-dir"],
        ),
    ] {
        let output = kontor(home.path())
            .args(["plan", command, "--help"])
            .output()
            .expect("help runs");
        assert!(output.status.success(), "{command}: {output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        for option in options {
            assert!(
                text.contains(option),
                "{command} help is missing {option}: {text}"
            );
        }
    }
}

#[test]
fn plan_completion_offers_commands_options_and_markdown_files() {
    let work = tempfile::tempdir().expect("a work folder");
    let home = tempfile::tempdir().expect("a home folder");
    std::fs::write(work.path().join("alpha.md"), "# one\n").expect("a file");
    std::fs::write(work.path().join("beta.md"), "# two\n").expect("a file");
    std::fs::write(work.path().join("notes.txt"), "no\n").expect("a file");
    std::fs::create_dir(work.path().join("plans")).expect("a folder");
    std::fs::write(work.path().join("plans/one.md"), "# one\n").expect("a file");
    std::fs::write(work.path().join("plans/two.txt"), "no\n").expect("a file");
    let run = |words: &[&str]| -> Vec<String> {
        let mut command = ProcessCommand::new(env!("CARGO_BIN_EXE_kontor"));
        command
            .env_clear()
            .env("HOME", home.path())
            .env("KONTOR_COMPLETE", "zsh")
            .env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string())
            .env("_CLAP_IFS", "\n")
            .current_dir(work.path())
            .arg("--")
            .args(words);
        let output = command.output().expect("completion runs");
        assert!(
            output.status.success(),
            "completion failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                line.split_once(':')
                    .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
            })
            .collect()
    };
    let commands = run(&["kontor", "plan", ""]);
    for command in ["validate", "sync", "render", "export", "check-changes"] {
        assert!(
            commands.iter().any(|candidate| candidate == command),
            "plan completion is missing {command}: {commands:?}"
        );
    }
    let options = run(&["kontor", "plan", "validate", "--"]);
    for option in ["--for-launch", "--tasks", "--config-dir"] {
        assert!(
            options.iter().any(|candidate| candidate == option),
            "validate completion is missing {option}: {options:?}"
        );
    }
    let files = |words: &[&str]| -> Vec<String> {
        run(words)
            .into_iter()
            .filter(|value| !value.starts_with('-'))
            .collect()
    };
    assert_eq!(
        files(&["kontor", "plan", "validate", ""]),
        vec!["alpha.md", "beta.md", "plans/"]
    );
    assert_eq!(files(&["kontor", "plan", "validate", "pl"]), vec!["plans/"]);
    assert_eq!(
        files(&["kontor", "plan", "sync", "plans/"]),
        vec!["plans/one.md"]
    );
}
