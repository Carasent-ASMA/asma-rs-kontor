//! A direct policy is supplied explicitly and can only propose a route.

use assert_cmd::Command;
use kontor_core::id::ContentHash;
use serde_json::{Value, json};

use super::{Realm, TEAM, observation, policy, resolve, route_health};

fn request(yaml: &str) -> Value {
    json!({"policy_yaml": yaml, "policy_sha256": ContentHash::of(yaml.as_bytes())})
}

fn direct(key: &str, input: &Value, extra: &[&str]) -> (i32, Value) {
    let root = tempfile::tempdir().unwrap();
    let absent = root.path().join("absent");
    let result = direct_at(&absent, key, input, extra);
    assert!(!absent.exists());
    result
}

fn direct_at(root: &std::path::Path, key: &str, input: &Value, extra: &[&str]) -> (i32, Value) {
    let out = Command::cargo_bin("kontor")
        .unwrap()
        .arg("--state-root")
        .arg(root)
        .args([
            "--tier",
            "operator",
            "fleet-policy-resolve",
            "--direct-policy",
            "stdin",
            "--binding-key",
            key,
        ])
        .args(extra)
        .write_stdin(input.to_string())
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private-canary"));
    let document: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!document.to_string().contains("private-canary"));
    (out.status.code().unwrap(), document)
}

#[test]
fn pinned_input_neither_falls_back_to_nor_replaces_an_activation() {
    let realm = Realm::aligned();
    let before = resolve(realm.path(), TEAM, &[]);
    assert_eq!(before.0, 0);
    let yaml = policy(&"0".repeat(64)).replace("codex-b", "codex-c");
    let mut input = request(&yaml);
    let (_, proposal) = direct_at(realm.path(), TEAM, &input, &[]);
    assert_eq!(proposal["body"]["selected"]["rung"]["provider"], "codex-c");
    input["policy_sha256"] = json!("0".repeat(64));
    let (exit, refusal) = direct_at(realm.path(), TEAM, &input, &[]);
    assert_eq!(exit, 2);
    assert_eq!(refusal["rule"], kontor_fleet::rule::P07);
    assert_eq!(resolve(realm.path(), TEAM, &[]), before);
}

#[test]
fn changed_policy_and_eligibility_change_only_the_proposal() {
    let yaml = policy(&"0".repeat(64));
    let input = request(&yaml);
    let (exit, response) = direct(TEAM, &input, &[]);
    assert_eq!(exit, 0, "{response}");
    let body = &response["body"];
    assert_eq!(body["proposal_only"], true);
    assert_eq!(body["native_actuation_authorized"], false);
    assert_eq!(body["provenance"]["policy_hash"], input["policy_sha256"]);
    assert_eq!(body["selected"]["rung"]["provider"], "codex-b");
    let next = request(&yaml.replace("codex-b", "codex-c"));
    let (_, changed) = direct(TEAM, &next, &[]);
    assert_eq!(changed["body"]["selected"]["rung"]["provider"], "codex-c");
    assert_eq!(
        changed["body"]["provenance"]["policy_hash"],
        next["policy_sha256"]
    );
    let (_, other) = direct(TEAM, &input, &["--unavailable-accounts", r#"["codex-b"]"#]);
    assert_eq!(other["body"]["selected"]["rung"]["provider"], "claude-a");
}

#[test]
fn only_positive_matching_route_health_may_supply_an_alternative() {
    let input = request(&policy(&"0".repeat(64)));
    let health = route_health(&json!([
        observation("codex-b", "gpt-5.6-sol", "unknown", "2026-10-25T09:00:00Z"),
        observation(
            "claude-a",
            "claude-opus-5",
            "available",
            "2026-10-25T09:00:00Z"
        )
    ]))
    .to_string();
    let (_, response) = direct(TEAM, &input, &["--route-health", &health]);
    assert_eq!(response["body"]["selected"]["rung"]["provider"], "claude-a");
    let (exit, blocked) = direct(
        TEAM,
        &input,
        &[
            "--route-health",
            &health,
            "--excluded-vendors",
            r#"["anthropic"]"#,
        ],
    );
    assert_eq!(exit, 3, "{blocked}");
    assert_eq!(blocked["body"]["code"], "placement_blocked");
    assert_eq!(blocked["body"]["selection"]["proposal_only"], true);
    assert!(blocked["body"]["selection"]["selected"].is_null());
}

#[test]
fn invalid_unpinned_or_extended_inputs_refuse_without_echoing_yaml() {
    let yaml = policy(&"0".repeat(64));
    let mut changed = request(&yaml);
    changed["policy_yaml"] = json!(format!("{yaml}# private-canary\n"));
    let mut extended = request(&yaml);
    extended["approved"] = json!(true);
    for invalid in [
        changed,
        extended,
        request("private-canary: true"),
        json!({}),
    ] {
        let (exit, result) = direct(TEAM, &invalid, &[]);
        assert_eq!(exit, 2, "{result}");
        assert_eq!(result["dispatched"], false);
    }
}

#[test]
fn no_committee_leadership_or_mixed_modes() {
    let roster = "0".repeat(64);
    let committee = "committee/01936f5a-0000-7000-8000-000000000102/reviewer";
    let input = request(&format!("{}  {committee}: codex-first\n", policy(&roster)));
    assert_eq!(direct(TEAM, &input, &[]).0, 0);
    for key in [committee, &format!("leadership/{roster}/lsa")] {
        assert_eq!(direct(key, &input, &[]).0, 2);
    }
    for other in ["--pending-role", "--named-chain"] {
        assert_eq!(direct(TEAM, &input, &[other, "stdin"]).0, 2);
    }
}
