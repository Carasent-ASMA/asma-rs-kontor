//! `kontor fleet apply` hands over to the workflow pack's own program.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;

/// A program that reports its arguments, and ends with a class of its own.
const FAKE: &str = "#!/bin/sh\nfor part in \"$@\"; do echo \"[$part]\"; done\nexit 7\n";

fn kontor(path: &Path) -> Command {
    let mut command = Command::cargo_bin("kontor").expect("the kontor binary");
    command.env_clear().env("PATH", path);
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
    kontor(home.path())
        .args(["fleet", "apply"])
        .assert()
        .code(7)
        .stdout("[apply]\n");
    let folder = home.path().canonicalize().expect("a folder");
    let named = format!("[--config-dir]\n[{}]\n[apply]\n", folder.display());
    kontor(home.path())
        .args(["fleet", "apply", "--yes", "abc", "--config-dir"])
        .arg(home.path())
        .assert()
        .code(7)
        .stdout(format!("{named}[--yes]\n[abc]\n"));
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
