//! `kontor fleet apply` hands over to the workflow pack's own program.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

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
fn the_program_gets_the_choice_and_its_exit_code_returns() {
    let home = installed();
    let folder = home.path().canonicalize().expect("a folder");
    let named = format!("[--config-dir={}]\n[apply]\n", folder.display());
    kontor(home.path())
        .args(["fleet", "apply"])
        .assert()
        .code(7)
        .stdout(named.clone());
    kontor(home.path())
        .args(["fleet", "apply", "--yes", "abc", "--config-dir"])
        .arg(home.path())
        .assert()
        .code(7)
        .stdout(format!("{named}[--yes=abc]\n"));
    kontor(home.path())
        .env("KONTOR_CONFIG_DIR", home.path())
        .args(["fleet", "apply"])
        .assert()
        .code(7)
        .stdout(named);
}

#[test]
fn a_wrong_choice_starts_nothing() {
    let home = installed();
    for (arguments, reason) in [
        (
            vec!["fleet", "apply", "--config-dir", "/absent-folder"],
            "does not exist",
        ),
        (
            vec!["fleet", "apply", "--base-url", "http://127.0.0.1:1"],
            "takes no --base-url",
        ),
        (
            vec!["fleet", "apply", "--state-root", "/another-realm"],
            "takes no --state-root",
        ),
        (vec!["fleet", "apply", "extra"], "unexpected argument"),
        (vec!["fleet"], "apply"),
    ] {
        kontor(home.path())
            .args(arguments)
            .assert()
            .code(2)
            .stdout("")
            .stderr(predicate::str::contains(reason));
    }
}

#[test]
fn a_missing_or_blocked_program_is_named() {
    let home = tempfile::tempdir().expect("a folder");
    let refused = |reason: &str| {
        kontor(home.path())
            .args(["fleet", "apply"])
            .assert()
            .code(2)
            .stdout("")
            .stderr(predicate::str::contains(reason.to_owned()));
    };
    refused("kontor-fleet is not installed");
    std::fs::write(home.path().join("kontor-fleet"), FAKE).expect("a file");
    refused("kontor-fleet cannot be started");
}

#[test]
fn preflight_rejects_execution_options_before_starting_the_program() {
    let home = installed();
    for flags in [
        &["--preflight", "--issue-guidance"][..],
        &["--placement", "place.json"],
        &["--preflight", "--placement", "place.json"],
        &["--workflow-pair", "pair.json"],
    ] {
        kontor(home.path())
            .args(["fleet", "resolve", "--binding-key", "team/example/audit"])
            .args(flags)
            .assert()
            .code(2)
            .stdout("");
    }
}

#[test]
fn every_agent_work_command_forwards_explicit_options_one_by_one() {
    let home = installed();
    let folder = home.path().canonicalize().expect("a folder");
    let named = format!("[--config-dir={}]\n", folder.display());
    let cases: Vec<(Vec<&str>, String)> = vec![
        (
            vec!["fleet", "show", "--teams", "--config-dir"],
            "[show]\n[--teams]\n".to_owned(),
        ),
        (
            vec!["fleet", "show", "--sync", "--config-dir"],
            "[show]\n[--sync]\n".to_owned(),
        ),
        (
            vec![
                "fleet",
                "resolve",
                "--config-dir",
                "--binding-key",
                "team/example/make",
                "--host-file",
                "host.yml",
                "--unavailable-account",
                "one",
                "--unavailable-account",
                "two",
                "--excluded-vendor",
                "red",
                "--assignment",
                "assignment.json",
                "--issue-guidance",
            ],
            "[resolve]\n[--binding-key=team/example/make]\n[--host-file=host.yml]\n\
             [--unavailable-account=one]\n[--unavailable-account=two]\n\
             [--excluded-vendor=red]\n[--assignment=assignment.json]\n[--issue-guidance]\n"
                .to_owned(),
        ),
        (
            vec![
                "fleet",
                "resolve",
                "--config-dir",
                "--binding-key",
                "team/example/audit",
                "--assignment",
                "audit.json",
                "--preflight",
                "--placement",
                "place.json",
                "--workflow-pair",
                "pair.json",
            ],
            "[resolve]\n[--binding-key=team/example/audit]\n[--assignment=audit.json]\n\
             [--preflight]\n[--placement=place.json]\n[--workflow-pair=pair.json]\n"
                .to_owned(),
        ),
        (
            vec![
                "fleet",
                "dispatch",
                "--config-dir",
                "--binding-key",
                "team/example/make",
                "--host-file",
                "host.yml",
                "--assignment",
                "assignment.json",
                "--placement",
                "placement.json",
                "--observe",
                "--no-supervise",
                "--excluded-vendor",
                "red",
                "--excluded-vendor",
                "blue",
            ],
            "[dispatch]\n[--binding-key=team/example/make]\n[--host-file=host.yml]\n\
             [--assignment=assignment.json]\n[--placement=placement.json]\n\
             [--excluded-vendor=red]\n[--excluded-vendor=blue]\n[--observe]\n\
             [--no-supervise]\n"
                .to_owned(),
        ),
        (
            vec![
                "fleet",
                "dispatch",
                "--config-dir",
                "--binding-key",
                "team/example/make",
                "--assignment",
                "assignment.json",
                "--placement",
                "placement.json",
                "--supervise",
                "--side-work",
                "--label",
                "example.watcher",
            ],
            "[dispatch]\n[--binding-key=team/example/make]\n\
             [--assignment=assignment.json]\n[--placement=placement.json]\n\
             [--side-work]\n[--supervise]\n\
             [--label=example.watcher]\n"
                .to_owned(),
        ),
        (
            vec![
                "fleet",
                "result",
                "--config-dir",
                "--result",
                "result.json",
                "--pin",
                "0123456789abcdef0123456789abcdef01234567",
            ],
            "[result]\n[--result=result.json]\n\
             [--pin=0123456789abcdef0123456789abcdef01234567]\n"
                .to_owned(),
        ),
        (
            vec![
                "fleet",
                "recover",
                "--config-dir",
                "--digest",
                "0123456789abcdef0123456789abcdef01234567",
                "--label",
                "example.watcher",
            ],
            "[recover]\n[--digest=0123456789abcdef0123456789abcdef01234567]\n\
             [--label=example.watcher]\n"
                .to_owned(),
        ),
        (
            vec![
                "fleet",
                "authorize-recovery",
                "--config-dir",
                "--standing-sha256",
                "abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcd",
                "--binding-key",
                "team/example/make",
                "--binding-key",
                "team/example/verify",
            ],
            "[authorize-recovery]\n\
             [--standing-sha256=abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcd]\n\
             [--binding-key=team/example/make]\n\
             [--binding-key=team/example/verify]\n"
                .to_owned(),
        ),
    ];
    for (arguments, tail) in cases {
        let mut args = arguments;
        let folder_text = folder.to_str().expect("a path");
        if let Some(position) = args.iter().position(|arg| *arg == "--config-dir") {
            args.insert(position + 1, folder_text);
        } else {
            args.push("--config-dir");
            args.push(folder_text);
        }
        kontor(home.path())
            .args(&args)
            .assert()
            .code(7)
            .stdout(format!("{named}{tail}"));
    }
    kontor(home.path())
        .env("KONTOR_CONFIG_DIR", home.path())
        .args(["fleet", "show"])
        .assert()
        .code(7)
        .stdout(format!("{named}[show]\n"));
}

#[test]
fn the_last_supervision_switch_wins() {
    let home = installed();
    let base = [
        "fleet",
        "dispatch",
        "--binding-key",
        "team/example/make",
        "--host-file",
        "host.yml",
        "--assignment",
        "assignment.json",
        "--placement",
        "placement.json",
    ];
    for (flags, expected) in [
        (vec!["--no-supervise", "--supervise"], "[--supervise]"),
        (vec!["--supervise", "--no-supervise"], "[--no-supervise]"),
    ] {
        let output = kontor(home.path())
            .args(base)
            .args(flags)
            .output()
            .expect("the program runs");
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        let switches: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| *line == "[--supervise]" || *line == "[--no-supervise]")
            .map(str::to_owned)
            .collect();
        assert_eq!(switches, vec![expected], "{output:?}");
    }
}

#[test]
fn values_are_passed_on_as_one_word() {
    let home = installed();
    let folder = home.path().canonicalize().expect("a folder");
    let output = kontor(home.path())
        .args([
            "fleet",
            "dispatch",
            "--binding-key=-dash",
            "--host-file=",
            "--assignment=assignment.json",
            "--placement=placement.json",
            "--no-supervise",
        ])
        .output()
        .expect("the program runs");
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "[--config-dir={}]\n[dispatch]\n[--binding-key=-dash]\n[--host-file=]\n\
             [--assignment=assignment.json]\n[--placement=placement.json]\n[--no-supervise]\n",
            folder.display()
        ),
        "{output:?}"
    );
}

#[test]
fn every_agent_work_command_has_help_and_refuses_missing_options() {
    let home = installed();
    for (command, options) in [
        (
            "bind",
            vec![
                "--repository",
                "--shared-fleet",
                "--branch",
                "--rebind",
                "--config-dir",
            ],
        ),
        ("apply", vec!["--yes", "--label", "--config-dir"]),
        (
            "show",
            vec!["--sync", "--pin", "--worktree", "--config-dir"],
        ),
        (
            "resolve",
            vec![
                "--binding-key",
                "--host-file",
                "--unavailable-account",
                "--excluded-vendor",
                "--assignment",
                "--config-dir",
            ],
        ),
        (
            "dispatch",
            vec![
                "--binding-key",
                "--host-file",
                "--assignment",
                "--placement",
                "--unavailable-account",
                "--excluded-vendor",
                "--observe",
                "--side-work",
                "--supervise",
                "--no-supervise",
                "--label",
                "--config-dir",
            ],
        ),
        ("result", vec!["--result", "--pin", "--config-dir"]),
        ("recover", vec!["--digest", "--label", "--config-dir"]),
        (
            "authorize-recovery",
            vec![
                "--standing-sha256",
                "--binding-key",
                "--label",
                "--config-dir",
            ],
        ),
    ] {
        let output = kontor(home.path())
            .args(["fleet", command, "--help"])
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
    for arguments in [
        vec!["fleet", "resolve"],
        vec!["fleet", "dispatch", "--binding-key", "team/example/make"],
        vec!["fleet", "result"],
        vec!["fleet", "recover"],
        vec!["fleet", "authorize-recovery", "--standing-sha256", "x"],
        vec!["fleet", "show", "--config-dir", "/absent-folder"],
    ] {
        kontor(home.path())
            .args(&arguments)
            .assert()
            .code(2)
            .stdout("")
            .stderr(predicate::str::is_empty().not());
    }
}
