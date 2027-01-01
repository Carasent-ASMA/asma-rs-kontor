//! Short root help, the full list, hidden commands and completion fallback.

use std::process::{Command, Output};

fn kontor(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kontor"))
        .env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .env("HOME", "/private/tmp/kontor-help-no-home")
        .env("XDG_STATE_HOME", "/private/tmp/kontor-help-no-state")
        .args(args)
        .output()
        .unwrap()
}

fn completion(words: &[&str]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kontor"));
    command
        .env_remove("KONTOR_CONFIG_DIR")
        .env("HOME", "/private/tmp/kontor-help-no-home")
        .env("XDG_STATE_HOME", "/private/tmp/kontor-help-no-state")
        .env("KONTOR_COMPLETE", "fish")
        .arg("--")
        .args(words);
    let output = command.output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn short_help_lists_only_human_commands_and_names_the_full_list() {
    let output = kontor(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.lines().count() <= 50, "{help}");
    for command in [
        "acp",
        "acpupr",
        "config",
        "confluence",
        "fleet",
        "git",
        "jira",
        "plan",
        "session",
        "sync",
        "worktree",
        "project-init",
        "shell-init",
    ] {
        assert!(help.contains(command), "missing {command}: {help}");
    }
    assert!(help.contains("kontor help --all"), "{help}");
    assert!(!help.contains("realm-get"), "{help}");
    assert!(!help.contains("epic-apply"), "{help}");

    let all = kontor(&["help", "--all"]);
    assert_eq!(all.status.code(), Some(0));
    let all = String::from_utf8_lossy(&all.stdout);
    assert!(all.lines().count() > help.lines().count());
    for command in [
        "realm-get",
        "epic-apply",
        "gate-rejection-recover",
        "git",
        "confluence",
    ] {
        assert!(all.contains(command), "all help missing {command}");
    }
}

#[test]
fn help_prints_short_help_topics_and_accepts_a_global_flag_before_all() {
    let root = kontor(&["--help"]);
    assert_eq!(root.status.code(), Some(0));
    let root_help = String::from_utf8_lossy(&root.stdout).into_owned();

    let bare = kontor(&["help"]);
    assert_eq!(bare.status.code(), Some(0));
    assert!(bare.stderr.is_empty());
    assert_eq!(String::from_utf8_lossy(&bare.stdout), root_help);

    let git = kontor(&["help", "git"]);
    assert_eq!(git.status.code(), Some(0));
    assert!(git.stderr.is_empty());
    let git_help = String::from_utf8_lossy(&git.stdout);
    assert!(git_help.contains("kontor git"), "{git_help}");
    assert!(git_help.contains("status"), "{git_help}");

    let hidden = kontor(&["help", "epic-apply"]);
    assert_eq!(hidden.status.code(), Some(0));
    assert!(hidden.stderr.is_empty());
    let hidden_help = String::from_utf8_lossy(&hidden.stdout);
    assert!(hidden_help.contains("kontor epic-apply"), "{hidden_help}");

    let all = kontor(&["help", "--all"]);
    assert_eq!(all.status.code(), Some(0));
    let all_help = String::from_utf8_lossy(&all.stdout).into_owned();
    for arguments in [
        vec!["--tier", "operator", "help", "--all"],
        vec![
            "--state-root",
            "/private/tmp/kontor-help-state-root",
            "help",
            "--all",
        ],
    ] {
        let output = kontor(&arguments);
        assert_eq!(output.status.code(), Some(0), "{arguments:?}");
        assert!(output.stderr.is_empty(), "{arguments:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), all_help);
    }
}

#[test]
fn hidden_commands_run_help_and_complete_when_no_visible_name_fits() {
    let output = kontor(&["epic-apply", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("epic-apply"));

    let output = kontor(&["git", "status", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("--config-dir"));

    let visible = completion(&["kontor", ""]);
    assert!(visible.contains("git"), "{visible}");
    assert!(!visible.contains("realm-get"), "{visible}");
    let hidden_prefix = completion(&["kontor", "ep"]);
    assert!(hidden_prefix.contains("epic-apply"), "{hidden_prefix}");
    let realm_prefix = completion(&["kontor", "realm"]);
    assert!(realm_prefix.contains("realm-get"), "{realm_prefix}");
    let git_prefix = completion(&["kontor", "git"]);
    assert!(git_prefix.contains("git"), "{git_prefix}");
}
