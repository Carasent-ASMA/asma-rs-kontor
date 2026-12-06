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
    ] {
        denied(&decide(command));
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
