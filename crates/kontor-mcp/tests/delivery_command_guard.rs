//! Offline PreToolUse requests. No fixture command is sent to a shell.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const CONFIG: &str = "/fixture/shared.git/config";

fn run(args: &[&str], request: &[u8]) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kontor-mcp"))
        .arg("--delivery-command-guard")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the guard binary");
    child.stdin.take().unwrap().write_all(request).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).expect("one hook response")
}

fn event(command: &str) -> Value {
    json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": command},
        "cwd": "/fixture/delivery",
        "permission_mode": "bypassPermissions"
    })
}

fn decide(command: &str) -> Value {
    run(&[CONFIG], &serde_json::to_vec(&event(command)).unwrap())
}

fn denied(reply: &Value) {
    assert_eq!(reply["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert_eq!(reply["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(reply["hookSpecificOutput"]["permissionDecisionReason"].is_string());
}

#[test]
fn refuses_every_named_pattern_with_permissions_bypassed() {
    for (rule, fixture) in [
        ("Git submodule update", "git submodule update --init"),
        ("Git submodule deinit", "git submodule deinit fixture"),
        ("Git rm --cached", "git rm --cached fixture"),
        ("Git clean with flags", "git clean -fd fixture"),
        ("Recursive forced removal", "rm -rf fixture"),
        ("Git --no-verify", "git commit --no-verify -m fixture"),
        (
            "Changing Git core.hooksPath",
            "git -c core.hooksPath=fixture status",
        ),
        ("Git stash", "git stash push fixture"),
        (
            "Writing shared Git configuration",
            "git config --local example.key fixture",
        ),
    ] {
        let reply = decide(fixture);
        assert_eq!(
            reply["hookSpecificOutput"]["permissionDecision"], "deny",
            "{rule}: expected denial, got {reply}"
        );
        denied(&reply);
        assert!(
            reply["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .starts_with(rule),
            "{rule}: {reply}"
        );
    }
}

#[test]
fn refuses_literal_variants_at_command_and_config_boundaries() {
    for command in [
        "pwd && /usr/bin/git -C /fixture 'submodule' update",
        "pwd; git\tclean -f fixture",
        "pwd\n /bin/rm -f -R fixture",
        "git commit '--no-verify'",
        "git config --global core.hookspath fixture",
        "git config set example.key fixture",
        "git config --worktree --unset example.key",
        "git config --file /fixture/shared.git/config example.key fixture",
        "printf '%s' fixture > /fixture/shared.git/config",
        "printf '%s' fixture >> ../shared.git/config",
        "printf '%s' fixture > .git/config",
        "printf '%s' fixture | tee /fixture/shared.git/config",
        "cp fixture /fixture/shared.git/config",
        "sed -i '' s/old/new/ /fixture/shared.git/config",
        "sed -Ei s/old/new/ /fixture/shared.git/config",
        "perl -pi -e s/old/new/ /fixture/shared.git/config",
    ] {
        denied(&decide(command));
    }
}

#[test]
fn recognizes_literal_statements_in_groups_and_launchers() {
    // Every wrapper uses a harmless, synthetic scratch write as parser data.
    let fixture = format!("touch {CONFIG}");
    for (kind, command) in [
        ("brace", format!("{{ {fixture}; }}")),
        ("loop condition", format!("while {fixture}; do :; done")),
        ("function body", format!("function sample {{ {fixture}; }}")),
        (
            "branch",
            format!("if false; then :; elif {fixture}; then :; fi"),
        ),
        ("time", format!("time -p {fixture}")),
        ("command", format!("command -- {fixture}")),
        ("exec", format!("exec -a fixture {fixture}")),
        ("env", format!("/usr/bin/env -i SAMPLE=fixture {fixture}")),
        ("nice", format!("nice -n 1 {fixture}")),
        ("nohup", format!("nohup {fixture}")),
        ("timeout", format!("timeout -s TERM 1 {fixture}")),
        ("sudo", format!("sudo -u fixture {fixture}")),
        ("xargs", format!("xargs -n 1 {fixture}")),
        ("find", format!("find /fixture -exec {fixture} \\;")),
        ("shell", format!("/bin/sh -c '{fixture}'")),
        (
            "nested shell",
            format!("env -i bash -lc 'sh -c \"{fixture}\"'"),
        ),
    ] {
        let reply = decide(&command);
        assert_eq!(
            reply["hookSpecificOutput"]["permissionDecisionReason"],
            "Writing shared Git configuration is blocked.",
            "{kind}"
        );
    }
    assert_eq!(
        decide("command -- git stash list")["hookSpecificOutput"]["permissionDecisionReason"],
        "Git stash is blocked."
    );
}

#[test]
fn recognizes_the_literal_short_commit_option() {
    assert_eq!(
        decide("git commit -n")["hookSpecificOutput"]["permissionDecisionReason"],
        "Git --no-verify is blocked."
    );
}

#[test]
fn recognizes_literal_commit_option_clusters_before_the_terminator() {
    for (case, command) in [
        ("flag after a", "git commit -an"),
        ("flag after v", "git commit -vn -- fixture"),
        ("flag before another flag", "git commit -na"),
        ("flag after a message value", "git commit -m fixture -sn"),
    ] {
        assert_eq!(
            decide(command)["hookSpecificOutput"]["permissionDecisionReason"],
            "Git --no-verify is blocked.",
            "{case}"
        );
    }
}

#[test]
fn defers_commit_option_values_and_terminated_paths() {
    for (case, command) in [
        ("attached message", "git commit -ammention"),
        ("separate message", "git commit -m -an"),
        ("separate long message", "git commit --message -an"),
        ("attached signing key", "git commit -Sname"),
        ("attached untracked mode", "git commit -unormal"),
        ("terminated path", "git commit -a -- -an"),
        ("different subcommand", "git grep -an fixture"),
    ] {
        assert_eq!(decide(command), json!({}), "{case}");
    }
}

#[test]
fn refuses_paired_literal_git_hooks_path_environment() {
    // These strings go to the guard's JSON stdin only.
    for (case, command) in [
        (
            "leading assignments",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture git status",
        ),
        (
            "env launcher and empty value",
            "env -i GIT_CONFIG_VALUE_1='' GIT_CONFIG_COUNT=2 GIT_CONFIG_KEY_1=CORE.HOOKSPATH \
             GIT_CONFIG_KEY_0=user.name GIT_CONFIG_VALUE_0=fixture command -- git status",
        ),
        (
            "split across literal nested launcher",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath \
             env GIT_CONFIG_VALUE_0=fixture sh -c 'git status'",
        ),
    ] {
        let reply = decide(command);
        denied(&reply);
        assert_eq!(
            reply["hookSpecificOutput"]["permissionDecisionReason"],
            "Changing Git core.hooksPath is blocked.",
            "{case}"
        );
    }
}

#[test]
fn defers_benign_git_environment_and_unpaired_literals() {
    for (case, command) in [
        (
            "unrelated Git setting",
            "env GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.name GIT_CONFIG_VALUE_0=fixture git status",
        ),
        (
            "unpaired indices",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_1=fixture git status",
        ),
        (
            "missing literal count",
            "GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture git status",
        ),
        (
            "index outside count",
            "GIT_CONFIG_COUNT=0 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture git status",
        ),
        (
            "reassigned key",
            "env GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath \
             GIT_CONFIG_KEY_0=user.name GIT_CONFIG_VALUE_0=fixture git status",
        ),
        (
            "cleared environment",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture \
             env -i git status",
        ),
        (
            "unset value",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture \
             env --unset=GIT_CONFIG_VALUE_0 git status",
        ),
        (
            "unrelated statement",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture pwd; git status",
        ),
    ] {
        assert_eq!(decide(command), json!({}), "{case}");
    }
}

#[test]
fn recognizes_paired_hooks_path_with_noncanonical_literal_counts() {
    for (case, count) in [
        ("leading plus", "+2"),
        ("leading space", " 2"),
        ("space, tab and plus", " \t+02"),
        ("vertical tab and plus", "\u{000b}+2"),
    ] {
        let command = format!(
            "GIT_CONFIG_COUNT='{count}' GIT_CONFIG_KEY_1=core.hooksPath \
             GIT_CONFIG_VALUE_1=fixture git status"
        );
        assert_eq!(
            decide(&command)["hookSpecificOutput"]["permissionDecisionReason"],
            "Changing Git core.hooksPath is blocked.",
            "{case}"
        );
    }
}

#[test]
fn recognizes_signed_counts_that_wrap_to_relevant_slots() {
    // Git parses its count with strtoul. These inert requests use that width;
    // no shell command or Git configuration write is executed by this test.
    for (count, slot) in [
        (format!("-{}", std::os::raw::c_ulong::MAX), 0),
        (format!(" \t-{}", std::os::raw::c_ulong::MAX - 1), 1),
    ] {
        let command = format!(
            "GIT_CONFIG_COUNT='{count}' GIT_CONFIG_KEY_{slot}=core.hooksPath \
             GIT_CONFIG_VALUE_{slot}=fixture git status"
        );
        denied(&decide(&command));
    }
}

#[test]
fn defers_signed_counts_without_an_effective_hooks_pair() {
    let count = format!("-{}", std::os::raw::c_ulong::MAX);
    for (case, command) in [
        ("unrelated key", format!("GIT_CONFIG_COUNT={count} GIT_CONFIG_KEY_0=fixture.value GIT_CONFIG_VALUE_0=fixture git status")),
        ("missing value", format!("GIT_CONFIG_COUNT={count} GIT_CONFIG_KEY_0=core.hooksPath git status")),
        ("outside wrapped count", format!("GIT_CONFIG_COUNT={count} GIT_CONFIG_KEY_1=core.hooksPath GIT_CONFIG_VALUE_1=fixture git status")),
        ("overridden count", format!("GIT_CONFIG_COUNT={count} GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture env GIT_CONFIG_COUNT=0 git status")),
        ("unset count", format!("GIT_CONFIG_COUNT={count} GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture env -u GIT_CONFIG_COUNT git status")),
        ("negative zero", "GIT_CONFIG_COUNT=-0 GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture git status".to_owned()),
        ("invalid trailing space", format!("GIT_CONFIG_COUNT='{count} ' GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=fixture git status")),
    ] {
        assert_eq!(decide(&command), json!({}), "{case}");
    }
}

#[test]
fn defers_noncanonical_counts_without_a_relevant_pair() {
    for (case, command) in [
        (
            "unrelated key",
            "GIT_CONFIG_COUNT='+1' GIT_CONFIG_KEY_0=fixture.ownedValue \
             GIT_CONFIG_VALUE_0=fixture git status",
        ),
        (
            "slot outside count",
            "GIT_CONFIG_COUNT=' +1' GIT_CONFIG_KEY_1=core.hooksPath \
             GIT_CONFIG_VALUE_1=fixture git status",
        ),
        (
            "missing value",
            "GIT_CONFIG_COUNT=' 1' GIT_CONFIG_KEY_0=core.hooksPath git status",
        ),
        (
            "invalid trailing space",
            "GIT_CONFIG_COUNT='1 ' GIT_CONFIG_KEY_0=core.hooksPath \
             GIT_CONFIG_VALUE_0=fixture git status",
        ),
    ] {
        assert_eq!(decide(command), json!({}), "{case}");
    }
}

#[cfg(unix)]
#[test]
fn protects_an_existing_config_by_filesystem_identity() {
    let root = tempfile::tempdir().unwrap();
    let case_dir = root.path().join("original");
    std::fs::create_dir(&case_dir).unwrap();
    let config = case_dir.join("config");
    std::fs::write(&config, b"fixture").unwrap();
    let distinct = root.path().join("distinct");
    std::fs::create_dir(&distinct).unwrap();
    std::fs::hard_link(&config, distinct.join("CONFIG")).unwrap();
    for (path, expected) in [
        (distinct.join("CONFIG"), true),
        (root.path().join("unrelated/CONFIG"), false),
    ] {
        let input = event(&format!("touch '{}'", path.display()));
        let reply = run(
            &[config.to_str().unwrap()],
            &serde_json::to_vec(&input).unwrap(),
        );
        assert_eq!(
            reply["hookSpecificOutput"]["permissionDecision"] == "deny",
            expected
        );
    }
}

#[test]
fn leaves_benign_commands_to_normal_permission_handling() {
    for command in [
        "pwd",
        "git status --short",
        "git submodule status",
        "git config --get core.hooksPath",
        "git config get example.key",
        "git config example.key",
        "git config example.key 2>/dev/null",
        "git config --global example.key fixture",
        "git config --file fixture example.key fixture",
        "git diff -- .git/config",
        "cat /fixture/shared.git/config",
        "cp /fixture/shared.git/config fixture",
        "rm fixture",
        "printf '%s' 'git stash; rm -rf fixture; git commit --no-verify'",
        "pwd # git stash",
        "cat <<'FIXTURE'\ngit stash\nFIXTURE",
        "cat <<< 'git stash'",
        "some-command --no-verify",
        "git diff -- --no-verify",
        "git grep -n fixture",
        "command -v git",
        "env -u SAMPLE sh -c 'printf %s fixture'",
        "printf '%s' touch /fixture/shared.git/config",
        "find /fixture -name 'touch /fixture/shared.git/config'",
    ] {
        assert_eq!(decide(command), json!({}), "{command}");
    }
}

#[test]
fn malformed_and_oversized_requests_fail_closed() {
    let malformed = [
        b"".to_vec(),
        b"null".to_vec(),
        b"\xff".to_vec(),
        b"{} trailing".to_vec(),
        b"{\"hook_event_name\":\"PreToolUse\",\"hook_event_name\":\"PreToolUse\"}".to_vec(),
        serde_json::to_vec(&json!({"tool_name":"Bash", "tool_input": {}})).unwrap(),
        vec![b' '; 1024 * 1024 + 1],
    ];
    for request in malformed {
        denied(&run(&[CONFIG], &request));
    }
    for (field, value) in [
        ("hook_event_name", json!("Stop")),
        ("tool_name", json!("Read")),
        ("cwd", json!("relative")),
        ("tool_input", json!({"command":7})),
        ("tool_input", json!({"command":""})),
    ] {
        let mut request = event("pwd");
        request[field] = value;
        denied(&run(&[CONFIG], &serde_json::to_vec(&request).unwrap()));
    }
    let request = serde_json::to_vec(&event("pwd")).unwrap();
    for args in [&[][..], &["relative"][..], &[CONFIG, "unexpected"][..]] {
        denied(&run(args, &request));
    }
}
