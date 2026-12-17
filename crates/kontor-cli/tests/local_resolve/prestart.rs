//! ASMA-9240: `fleet-policy-resolve --pending-role stdin`, the opt-in
//! pre-start path. Every case runs the binary against a real activated bundle
//! with the intent on standard input. The realm's chain is `sol` on `codex-b`
//! (openai) at step 1, then `opus` on `claude-a` (anthropic) at step 2.

use std::path::Path;

use assert_cmd::Command;
use kontor_fleet::VERDICT_RUNG_LIMIT;
use kontor_policy::VerdictRung;
use serde_json::{Value, json};

use super::{Realm, TEAM, resolve};

const AS_OF: &str = "2026-12-15T10:00:00Z";
const FRESH: &str = "2026-12-15T09:59:30Z";
const STALE: &str = "2026-12-15T09:00:00Z";
const SOL: (&str, &str) = ("codex-b", "gpt-5.6-sol");
const OPUS: (&str, &str) = ("claude-a", "claude-opus-5");

/// Run `fleet-policy-resolve --binding-key TEAM --pending-role <role>` with
/// `intent` on standard input.
fn run(root: &Path, role: &str, extra: &[&str], intent: &Value) -> (i32, Value) {
    run_as(root, "admin", TEAM, role, extra, intent)
}

/// Like `run`, at `tier` and with `key` as `--binding-key`.
fn run_as(
    root: &Path,
    tier: &str,
    key: &str,
    role: &str,
    extra: &[&str],
    intent: &Value,
) -> (i32, Value) {
    let output = Command::cargo_bin("kontor")
        .expect("the kontor binary")
        .arg("--state-root")
        .arg(root)
        .args([
            "--tier",
            tier,
            "fleet-policy-resolve",
            "--binding-key",
            key,
            "--pending-role",
            role,
        ])
        .args(extra)
        .write_stdin(intent.to_string())
        .output()
        .expect("kontor runs");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    let document = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("one JSON document, got {stdout:?}: {error}"));
    (output.status.code().expect("an exit code"), document)
}

fn prestart(root: &Path, extra: &[&str], intent: &Value) -> (i32, Value) {
    run(root, "stdin", extra, intent)
}

/// One `standard`-mode observation of `route` at `xhigh`, read at `at`.
fn seen((account, model): (&str, &str), at: &str, coverage: &str, revision: &str) -> Value {
    json!({
        "account": account,
        "model": model,
        "effort": "xhigh",
        "mode": "standard",
        "state": "available",
        "observed_at": at,
        "revision": revision,
        "coverage": coverage,
    })
}

/// A startable work intent naming `policy_hash`, with `observations`.
fn intent(policy_hash: &str, observations: &[Value]) -> Value {
    json!({
        "intent_id": "intent-1",
        "binding_key": TEAM,
        "authority_generation": 7,
        "material_source_revision": "source-1",
        "policy_hash": policy_hash,
        "boundary": "pending",
        "attempts_remaining": 1,
        "budget_remaining": 1,
        "produces": "work",
        "evidence": {
            "as_of": AS_OF,
            "max_age_seconds": 60,
            "mode": "standard",
            "observations": observations,
        },
    })
}

/// The activated policy hash, read through the unchanged single mode.
fn policy_hash(realm: &Realm) -> String {
    let (status, document) = resolve(realm.path(), TEAM, &[]);
    assert_eq!(status, 0, "{document}");
    document["body"]["provenance"]["policy_hash"]
        .as_str()
        .expect("the policy hash")
        .to_owned()
}

/// The canonical reason each considered route was passed over, in order.
fn reasons(selection: &Value) -> Vec<Value> {
    selection["considered"]
        .as_array()
        .expect("the considered routes")
        .iter()
        .map(|route| route["excluded"].clone())
        .collect()
}

/// A refusal of the pre-start path itself, under `rule`.
fn assert_refused_by((status, document): &(i32, Value), rule: &str) {
    assert_ne!(*status, 0, "{document}");
    assert_eq!(
        document["tool"], "kontor_fleet_policy_resolve",
        "{document}"
    );
    assert_eq!(document["code"], "invalid_request", "{document}");
    assert_eq!(document["rule"], rule, "{document}");
}

/// The verify binding the priority realms add beside `TEAM`.
fn reviewer() -> String {
    TEAM.replace("/implement", "/verify")
}

/// A realm binding `TEAM`, and a reviewer independent of it, to one chain
/// that puts `opus` (anthropic) at `position` among the single-route openai
/// steps `sol`, `alt` and `tail`, with every calibration flag replaced by
/// `flag`.
fn priority_realm(position: u16, flag: &str) -> Realm {
    let reviewer = reviewer();
    Realm::aligned_with(|roster| {
        let mut slots = vec!["sol", "alt", "tail"];
        slots.insert(usize::from(position - 1), "opus");
        let chain: String = slots
            .iter()
            .map(|model| format!("    - [{model}@xhigh]\n"))
            .collect();
        let base = super::policy(roster);
        assert!(
            base.contains(", calibrated: true"),
            "the base declares calibration"
        );
        let text = (base
            + &format!(
                "  {reviewer}: codex-first\nrules:\n  independent_of:\n    {reviewer}: {TEAM}\n  calibration_required: []\n"
            ))
            .replace("    - [sol@xhigh]\n    - [opus@xhigh]\n", &chain)
            .replace(
                "  claude: { provider:",
                "  extra: { provider: codex, accounts: [codex-c] }\n  last: { provider: codex, accounts: [codex-d] }\n  claude: { provider:",
            )
            .replace(
                "  opus: ",
                "  alt: { domain: extra, id: gpt-5.6-alt, vendor: openai, efforts: [xhigh], vision: true }\n  tail: { domain: last, id: gpt-5.6-tail, vendor: openai, efforts: [xhigh], vision: true }\n  opus: ",
            )
            .replace(", calibrated: true", flag);
        assert!(text.contains(&chain), "the chain was reordered");
        text
    })
}

/// ASMA-9240: a qualified chain's order is a priority only. A pending verdict
/// proposes the first admitted route at every position of the configured
/// order, past the shared verdict step limit and whatever each calibration
/// flag says, while every actor, evidence, binding, policy, permission and
/// budget control still refuses and a work intent answers as before; nothing
/// is authorized to act.
#[test]
fn a_pending_verdict_uses_every_position_of_the_configured_order() {
    let reviewer = reviewer();
    let floor = VerdictRung::VERDICT_THRESHOLD.get();
    let mut past_shared_limit = false;
    for (label, flag) in [
        ("true", ", calibrated: true"),
        ("false", ", calibrated: false"),
        ("omitted", ""),
    ] {
        for position in 1..=4 {
            past_shared_limit |= position > VERDICT_RUNG_LIMIT;
            let case = format!("position {position}, calibrated {label}");
            let at = usize::from(position - 1);
            let realm = priority_realm(position, flag);
            let hash = policy_hash(&realm);
            let opus =
                |observed: &str| intent(&hash, &[seen(OPUS, observed, "included", "read-opus")]);
            let verdict = |author: &str, rung: u32, observed: &str| {
                let mut document = opus(observed);
                document["binding_key"] = json!(reviewer);
                document["produces"] = json!("verdict");
                document["author_vendor"] = json!(author);
                document["actor_rung"] = json!(rung);
                document
            };
            let ask = |tier: &str, key: &str, document: &Value| {
                run_as(realm.path(), tier, key, "stdin", &[], document)
            };
            let review = |document: &Value| ask("admin", reviewer.as_str(), document);
            let assert_no_cap = |body: &Value| {
                for check in body["checks"].as_array().expect("the checks") {
                    assert_eq!(check["beyond_verdict_step_limit"], false, "{case}: {body}");
                }
            };

            // Reordered: the author's vendor removes every openai step.
            let (status, document) = review(&verdict("openai", floor, FRESH));
            assert_eq!(status, 0, "{case}: {document}");
            let body = &document["body"];
            assert_eq!(body["native_actuation_authorized"], false, "{case}");
            assert_eq!(
                body["selection"]["selected"]["step"], position,
                "{case}: {document}"
            );
            assert_eq!(body["evidence"]["revision"], "read-opus", "{case}");
            let expected: Vec<Value> = (1..=4)
                .map(|step| {
                    if step == position {
                        Value::Null
                    } else {
                        json!("vendor_excluded")
                    }
                })
                .collect();
            assert_eq!(reasons(&body["selection"]), expected, "{case}");
            assert_no_cap(body);

            // Later fallback: under an unrelated author every earlier openai
            // step is admitted, falls to its missing evidence, and the walk
            // goes on.
            let (status, document) = review(&verdict("google", floor, FRESH));
            assert_eq!(status, 0, "{case}: {document}");
            let body = &document["body"];
            assert_eq!(
                body["selection"]["selected"]["step"], position,
                "{case}: {document}"
            );
            let passed = reasons(&body["selection"]);
            assert!(
                passed[..at]
                    .iter()
                    .all(|reason| !reason.is_null() && *reason != "vendor_excluded"),
                "{case}: {document}"
            );
            assert!(passed[at].is_null(), "{case}: {document}");
            assert_no_cap(body);

            // Collision: the author's own vendor never reviews it.
            let (status, document) = review(&verdict("anthropic", floor, FRESH));
            assert_ne!(status, 0, "{case}: {document}");
            let proposal = &document["body"]["proposal"];
            assert!(
                proposal["selection"]["selected"].is_null(),
                "{case}: {document}"
            );
            assert_eq!(
                reasons(&proposal["selection"])[at],
                "vendor_excluded",
                "{case}"
            );

            assert_refused_by(
                &review(&verdict("openai", floor - 1, FRESH)),
                "prestart_verdict",
            );
            assert_ne!(
                review(&verdict("openai", floor, STALE)).0,
                0,
                "{case}: stale evidence"
            );
            let mut denied = verdict("openai", floor, FRESH);
            denied["budget_remaining"] = json!(0);
            assert_ne!(review(&denied).0, 0, "{case}: no budget");
            let qualified = verdict("openai", floor, FRESH);
            assert_ne!(
                ask("observer", reviewer.as_str(), &qualified).0,
                0,
                "{case}: observer"
            );
            assert_ne!(ask("admin", TEAM, &qualified).0, 0, "{case}: wrong binding");
            let mut drifted = qualified.clone();
            drifted["policy_hash"] = json!("0".repeat(64));
            assert_ne!(review(&drifted).0, 0, "{case}: stale policy");

            // Legacy work on the same chain answers as before.
            let (status, document) = prestart(realm.path(), &[], &opus(FRESH));
            assert_eq!(status, 0, "{case}: {document}");
            let body = &document["body"];
            assert_eq!(body["native_actuation_authorized"], false, "{case}");
            assert_eq!(
                body["selection"]["selected"]["step"], position,
                "{case}: {document}"
            );
            assert_no_cap(body);
        }
    }
    assert!(
        past_shared_limit,
        "the regression reaches past the shared verdict step limit"
    );
}

#[test]
fn falls_back_in_chain_order_and_authorizes_nothing() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [
        seen(OPUS, FRESH, "included", "read-2"),
        seen(SOL, FRESH, "metered", "read-1"),
    ];
    let (status, document) = prestart(realm.path(), &[], &intent(&hash, &observations));
    assert_eq!(status, 0, "{document}");
    let body = &document["body"];
    assert_eq!(body["native_actuation_authorized"], false);
    assert_eq!(body["intent_id"], "intent-1");
    assert_eq!(body["authority_generation"], 7);
    assert_eq!(body["material_source_revision"], "source-1");
    assert_eq!(body["policy_hash"], hash.as_str());
    assert_eq!(body["selection"]["selected"]["step"], 2);
    assert_eq!(body["selection"]["selected"]["sub_step"], 1);
    assert_eq!(body["evidence"]["revision"], "read-2");
    assert_eq!(body["checks"][0]["coverage"], "metered");
    assert_eq!(
        reasons(&body["selection"]),
        [json!("route_unavailable_now"), Value::Null]
    );
}

#[test]
fn no_included_credit_is_blocked_with_every_reason() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [
        seen(SOL, FRESH, "exhausted", "read-1"),
        seen(OPUS, FRESH, "unknown", "read-2"),
    ];
    let (status, document) = prestart(realm.path(), &[], &intent(&hash, &observations));
    assert_ne!(status, 0, "{document}");
    assert_eq!(document["status"], 409);
    assert_eq!(document["body"]["code"], "placement_blocked");
    let proposal = &document["body"]["proposal"];
    assert_eq!(proposal["native_actuation_authorized"], false);
    assert!(proposal["selection"]["selected"].is_null());
    assert!(proposal.get("evidence").is_none());
    assert_eq!(
        reasons(&proposal["selection"]),
        [
            json!("account_unavailable_now"),
            json!("route_health_unknown")
        ]
    );
    assert_eq!(proposal["checks"][0]["coverage"], "exhausted");
    assert_eq!(proposal["checks"][1]["coverage"], "unknown");
}

#[test]
fn stale_duplicate_and_unmatched_evidence_each_keep_their_reason() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [
        seen(SOL, STALE, "included", "read-1"),
        seen(OPUS, FRESH, "included", "read-2"),
        seen(OPUS, FRESH, "included", "read-3"),
    ];
    let (status, document) = prestart(realm.path(), &[], &intent(&hash, &observations));
    assert_ne!(status, 0, "{document}");
    let proposal = &document["body"]["proposal"];
    assert_eq!(
        reasons(&proposal["selection"]),
        [json!("route_health_stale"), json!("route_health_unknown")]
    );
    assert_eq!(proposal["checks"][0]["revision"], "read-1");
    assert_eq!(proposal["checks"][0]["evidence"], "route_health_stale");
    assert!(proposal["checks"][1]["revision"].is_null());

    let mut other_mode = seen(SOL, FRESH, "included", "read-4");
    other_mode["mode"] = json!("other");
    let (_, document) = prestart(realm.path(), &[], &intent(&hash, &[other_mode]));
    assert_eq!(
        reasons(&document["body"]["proposal"]["selection"]),
        [json!("route_unobserved"), json!("route_unobserved")]
    );
}

#[test]
fn a_stale_first_step_falls_back_to_a_fresh_runner_up() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [
        seen(SOL, STALE, "included", "read-1"),
        seen(OPUS, FRESH, "included", "read-2"),
    ];
    let (status, document) = prestart(realm.path(), &[], &intent(&hash, &observations));
    assert_eq!(status, 0, "{document}");
    let body = &document["body"];
    assert_eq!(body["selection"]["selected"]["step"], 2);
    assert_eq!(body["evidence"]["revision"], "read-2");
    assert_eq!(body["checks"][0]["evidence"], "route_health_stale");
    assert_eq!(
        reasons(&body["selection"]),
        [json!("route_health_stale"), Value::Null]
    );
}

#[test]
fn policy_drift_and_another_binding_are_refused() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [seen(SOL, FRESH, "included", "read-1")];
    let drifted = format!("{hash}-drifted");
    let answer = prestart(realm.path(), &[], &intent(&drifted, &observations));
    assert_refused_by(&answer, "prestart_policy_drift");
    let mut elsewhere = intent(&hash, &observations);
    elsewhere["binding_key"] = json!("advisor/elsewhere");
    assert_refused_by(&prestart(realm.path(), &[], &elsewhere), "prestart_input");
}

#[test]
fn a_verdict_excludes_its_author_and_needs_the_floor() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [
        seen(SOL, FRESH, "included", "read-1"),
        seen(OPUS, FRESH, "included", "read-2"),
    ];
    let verdict = |author: Option<&str>, rung: u32| {
        let mut document = intent(&hash, &observations);
        document["produces"] = json!("verdict");
        document["actor_rung"] = json!(rung);
        if let Some(author) = author {
            document["author_vendor"] = json!(author);
        }
        prestart(realm.path(), &[], &document)
    };
    let floor = VerdictRung::VERDICT_THRESHOLD.get();
    let below = VerdictRung::parse(floor - 1).expect("a rung");
    assert!(!below.may_write_verdict());
    assert_refused_by(&verdict(Some("openai"), floor - 1), "prestart_verdict");
    assert_refused_by(&verdict(None, floor), "prestart_verdict");
    let longest = "abcdefghijklmnopqrstuvwxyz012345";
    assert_eq!(longest.len(), 32);
    let too_long = format!("{longest}6");
    for malformed in [
        "OpenAI",
        "openai ",
        " ",
        "",
        "1openai",
        "-openai",
        too_long.as_str(),
    ] {
        assert_refused_by(&verdict(Some(malformed), 2), "prestart_verdict");
    }
    let (status, document) = verdict(Some(longest), 2);
    assert_eq!(status, 0, "{document}");
    assert_eq!(
        document["body"]["selection"]["eligibility"]["excluded_vendors"],
        json!([longest])
    );
    let (status, document) = verdict(Some("anthropic"), 2);
    let body = &document["body"];
    assert_eq!(status, 0, "{document}");
    assert_eq!(body["selection"]["selected"]["step"], 1);
    assert_eq!(
        reasons(&body["selection"]),
        [Value::Null, json!("vendor_excluded")]
    );
    assert_eq!(body["checks"][0]["beyond_verdict_step_limit"], false);

    let (status, document) = verdict(Some("openai"), floor);
    let body = &document["body"];
    assert_eq!(status, 0, "{document}");
    assert_eq!(reasons(&body["selection"])[0], "vendor_excluded");
    assert_eq!(body["checks"][0]["step"], 2);
    assert_eq!(body["checks"][0]["beyond_verdict_step_limit"], false);
    assert_eq!(
        body["selection"]["eligibility"]["excluded_vendors"],
        json!(["openai"])
    );
}

#[test]
fn hard_exclusions_hold_against_fresh_included_evidence() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [
        seen(SOL, FRESH, "included", "read-1"),
        seen(OPUS, FRESH, "included", "read-2"),
    ];
    let exclusions = [
        "--unavailable-accounts",
        r#"["codex-b"]"#,
        "--excluded-vendors",
        r#"["anthropic"]"#,
    ];
    let (status, document) = prestart(realm.path(), &exclusions, &intent(&hash, &observations));
    assert_ne!(status, 0, "{document}");
    let proposal = &document["body"]["proposal"];
    assert_eq!(
        reasons(&proposal["selection"]),
        [json!("account_unavailable_now"), json!("vendor_excluded")]
    );
    assert_eq!(proposal["checks"], json!([]));
    assert_eq!(
        proposal["selection"]["eligibility"],
        json!({"unavailable_accounts": ["codex-b"], "excluded_vendors": ["anthropic"]})
    );
}

#[test]
fn an_unsettled_or_exhausted_intent_is_refused_before_any_read_or_effect() {
    let empty = tempfile::tempdir().expect("state root");
    let observations = [seen(SOL, FRESH, "included", "read-1")];
    for boundary in [
        "uncertain",
        "running",
        "stopped",
        "denied",
        "already_attempted",
    ] {
        let mut document = intent("unread", &observations);
        document["boundary"] = json!(boundary);
        assert_refused_by(&prestart(empty.path(), &[], &document), "prestart_boundary");
    }
    for spent in ["attempts_remaining", "budget_remaining"] {
        let mut document = intent("unread", &observations);
        document[spent] = json!(0);
        assert_refused_by(
            &prestart(empty.path(), &[], &document),
            "prestart_exhausted",
        );
    }
    let entries = std::fs::read_dir(empty.path())
        .expect("the state root")
        .count();
    assert_eq!(entries, 0, "nothing was written");
}

#[test]
fn blank_or_untrimmed_text_is_refused_before_any_read() {
    let empty = tempfile::tempdir().expect("state root");
    let observations = [seen(SOL, FRESH, "included", "read-1")];
    for (pointer, value) in [
        ("/intent_id", "   "),
        ("/intent_id", " intent-1"),
        ("/material_source_revision", "source-1 "),
        ("/evidence/mode", "standard\t"),
        ("/evidence/observations/0/mode", " standard"),
        ("/evidence/observations/0/revision", "read-1\n"),
    ] {
        let mut document = intent("unread", &observations);
        *document.pointer_mut(pointer).expect("a stated field") = json!(value);
        assert_refused_by(&prestart(empty.path(), &[], &document), "prestart_input");
    }
}

#[test]
fn a_blank_or_padded_binding_key_is_refused_before_any_read() {
    let empty = tempfile::tempdir().expect("state root");
    let observations = [seen(SOL, FRESH, "included", "read-1")];
    let padded = format!("{TEAM} ");
    for key in ["   ", padded.as_str()] {
        let mut document = intent("unread", &observations);
        document["binding_key"] = json!(key);
        let answer = run_as(empty.path(), "admin", key, "stdin", &[], &document);
        assert_refused_by(&answer, "prestart_input");
    }
    let entries = std::fs::read_dir(empty.path())
        .expect("the state root")
        .count();
    assert_eq!(entries, 0, "nothing was written");
}

#[test]
fn an_observer_is_forbidden_on_the_pre_start_path() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [seen(SOL, FRESH, "included", "read-1")];
    let (exit, document) = run_as(
        realm.path(),
        "observer",
        TEAM,
        "stdin",
        &[],
        &intent(&hash, &observations),
    );
    assert_eq!(exit, 3, "{document}");
    assert_eq!(document["code"], "forbidden", "{document}");
    assert_eq!(document["dispatched"], false);
}

#[test]
fn an_impossible_binding_key_is_refused_under_v32_before_any_read() {
    let empty = tempfile::tempdir().expect("state root");
    let observations = [seen(SOL, FRESH, "included", "read-1")];
    let roster = "0".repeat(64);
    let short = format!("leadership/{}/lsa", "0".repeat(63));
    let nonhex = format!("leadership/{}/lsa", "z".repeat(64));
    let no_slot = format!("leadership/{roster}/");
    let bad_slot = format!("leadership/{roster}/lsa!");
    let four_parts = format!("leadership/{roster}/lsa/x");
    for key in [
        "bad-family",
        "bad-family/x/y",
        "team",
        "team/x",
        "team//verify",
        "team/x/",
        "team/x/y/z",
        "team/x y/slot",
        "committee/x",
        "committee//seat",
        "committee/x/y/z",
        "advisor",
        "advisor/",
        "advisor/x/y",
        "leadership",
        "leadership/lsa",
        short.as_str(),
        nonhex.as_str(),
        no_slot.as_str(),
        bad_slot.as_str(),
        four_parts.as_str(),
    ] {
        let mut document = intent("unread", &observations);
        document["binding_key"] = json!(key);
        let answer = run_as(empty.path(), "admin", key, "stdin", &[], &document);
        assert_refused_by(&answer, kontor_fleet::rule::V32);
    }
    let entries = std::fs::read_dir(empty.path())
        .expect("the state root")
        .count();
    assert_eq!(entries, 0, "nothing was written");
}

#[test]
fn a_well_formed_binding_key_passes_the_shape_check() {
    let realm = Realm::aligned();
    let hash = policy_hash(&realm);
    let observations = [seen(SOL, FRESH, "included", "read-1")];
    let at = |key: &str| {
        let mut document = intent(&hash, &observations);
        document["binding_key"] = json!(key);
        run_as(realm.path(), "admin", key, "stdin", &[], &document)
    };
    let leadership = realm.leadership("lsa");
    for key in [leadership.as_str(), TEAM] {
        let (status, document) = at(key);
        assert_eq!(status, 0, "{document}");
        assert_eq!(
            document["body"]["selection"]["provenance"]["binding_key"],
            key
        );
        assert_eq!(document["body"]["selection"]["selected"]["step"], 1);
    }
    for key in [
        "team/unbound/slot",
        "committee/unbound/seat",
        "advisor/unbound",
    ] {
        let (status, document) = at(key);
        assert_ne!(status, 0, "{document}");
        assert_eq!(document["code"], "not_found", "{document}");
        assert_ne!(document["rule"], kontor_fleet::rule::V32, "{document}");
    }
}

#[test]
fn other_modes_and_other_evidence_sources_are_refused() {
    let realm = Realm::aligned();
    let document = intent("unread", &[]);
    let health = json!({"as_of": AS_OF, "max_age_seconds": 60, "observations": []});
    let health = health.to_string();
    let answer = prestart(realm.path(), &["--route-health", &health], &document);
    assert_refused_by(&answer, "prestart_mode");
    assert_refused_by(&run(realm.path(), "file", &[], &document), "prestart_mode");
}

// The free fallback: the delivery key walks `chain` over the realm's two
// models and a free and a paid `openrouter/` model on `opencode-a`, all
// synthetic; leadership keeps the realm's own chain.
const ZETA: (&str, &str) = ("opencode-a", "openrouter/zeta:free");
const PAID: (&str, &str) = ("opencode-a", "openrouter/zeta");
const ORDINARY: (&str, &str) = ("opencode-a", "other/ordinary");
const FALLBACK: &str = "    - [sol@xhigh]\n    - [opus@xhigh]\n    - [free@xhigh]\n";

/// The realm's policy, with the delivery key on `chain` and `unavailable`
/// appended.
fn fallback_policy(roster: &str, chain: &str, unavailable: &str) -> String {
    format!(
        "schema_version: 2\n\
         domains:\n  codex: {{ provider: codex, accounts: [codex-b] }}\n  claude: {{ provider: claude, accounts: [claude-a] }}\n  openrouter: {{ provider: opencode, accounts: [opencode-a] }}\n\
         models:\n  sol: {{ domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }}\n  opus: {{ domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }}\n  free: {{ domain: openrouter, id: 'openrouter/zeta:free', vendor: zeta, efforts: [xhigh], vision: true, calibrated: true }}\n  paid: {{ domain: openrouter, id: 'openrouter/zeta', vendor: zeta, efforts: [xhigh], vision: true, calibrated: true }}\n  ordinary: {{ domain: openrouter, id: 'other/ordinary', vendor: zeta, efforts: [xhigh], vision: true, calibrated: true }}\n\
         chains:\n  codex-first:\n    - [sol@xhigh]\n    - [opus@xhigh]\n  fallback:\n{chain}\
         bindings:\n  leadership/{roster}/lsa: codex-first\n  leadership/{roster}/tpm: codex-first\n  {TEAM}: fallback\n{unavailable}"
    )
}

/// An activated realm under [`fallback_policy`].
fn fallback_realm(chain: &str, unavailable: &str) -> Realm {
    Realm::aligned_with(|roster| fallback_policy(roster, chain, unavailable))
}

/// Explicit exhaustion of `route` read at `at`: `unavailable` and `exhausted`.
fn spent(route: (&str, &str), at: &str, revision: &str) -> Value {
    let mut observation = seen(route, at, "exhausted", revision);
    observation["state"] = json!("unavailable");
    observation
}

/// `value` as the canonical instant, whatever its rendering.
fn instant(value: &Value) -> kontor_core::id::Timestamp {
    serde_json::from_value(value.clone())
        .unwrap_or_else(|error| panic!("an instant, got {value}: {error}"))
}

#[test]
fn a_free_fallback_waits_for_every_earlier_route_proved_exhausted() {
    let realm = fallback_realm(FALLBACK, "");
    let hash = policy_hash(&realm);
    let with = |mut observation: Value, field: &str, value: &str| {
        observation[field] = json!(value);
        observation
    };
    let cases = [
        ("missing", vec![]),
        (
            "unknown",
            vec![with(
                seen(OPUS, FRESH, "unknown", "read-2"),
                "state",
                "unknown",
            )],
        ),
        ("stale", vec![spent(OPUS, STALE, "read-2")]),
        (
            "future",
            vec![spent(OPUS, "2026-12-15T10:00:30Z", "read-2")],
        ),
        (
            "ambiguous",
            vec![spent(OPUS, FRESH, "read-2"), spent(OPUS, FRESH, "read-4")],
        ),
        (
            "unavailable alone",
            vec![with(spent(OPUS, FRESH, "read-2"), "coverage", "included")],
        ),
        (
            "exhausted alone",
            vec![seen(OPUS, FRESH, "exhausted", "read-2")],
        ),
        (
            "metered",
            vec![with(spent(OPUS, FRESH, "read-2"), "coverage", "metered")],
        ),
        (
            "another account",
            vec![with(spent(OPUS, FRESH, "read-2"), "account", "claude-b")],
        ),
    ];
    for (case, opus) in cases {
        let observations = [
            vec![spent(SOL, FRESH, "read-1")],
            opus,
            vec![seen(ZETA, FRESH, "included", "read-3")],
        ]
        .concat();
        let (status, document) = prestart(realm.path(), &[], &intent(&hash, &observations));
        assert_ne!(status, 0, "{case}: {document}");
        let proposal = &document["body"]["proposal"];
        assert!(proposal["selection"]["selected"].is_null(), "{case}");
        assert_eq!(proposal["native_actuation_authorized"], false, "{case}");
        let held = &proposal["checks"][2];
        assert_eq!(held["fallback"], "prestart_exhaustion_unproven", "{case}");
        assert!(held.get("prerequisites_valid_until").is_none(), "{case}");
        assert_eq!(
            reasons(&proposal["selection"])[2],
            "route_unavailable_now",
            "{case}"
        );
    }
}

#[test]
fn a_proved_free_fallback_holds_only_until_the_earliest_proof() {
    let realm = fallback_realm(FALLBACK, "");
    let hash = policy_hash(&realm);
    let observations = [
        spent(SOL, "2026-12-15T09:59:10Z", "read-1"),
        spent(OPUS, FRESH, "read-2"),
        seen(ZETA, "2026-12-15T09:59:40Z", "included", "read-3"),
    ];
    let (status, document) = prestart(realm.path(), &[], &intent(&hash, &observations));
    assert_eq!(status, 0, "{document}");
    let body = &document["body"];
    assert_eq!(body["native_actuation_authorized"], false);
    assert_eq!(body["selection"]["selected"]["step"], 3);
    assert_eq!(body["evidence"]["revision"], "read-3");
    assert!(body["evidence"].get("fallback").is_none());
    // Its own read holds until 10:00:40; the first route's proof only until
    // 10:00:10.
    let earliest = instant(&json!("2026-12-15T10:00:10Z"));
    assert_eq!(
        instant(&body["evidence"]["prerequisites_valid_until"]),
        earliest
    );
    let validity = &body["selection"]["selected_validity"];
    assert_eq!(instant(&validity["valid_until"]), earliest);
    assert_eq!(
        instant(&validity["observed_at"]),
        instant(&json!("2026-12-15T09:59:40Z"))
    );
    assert_eq!(
        reasons(&body["selection"]),
        [
            json!("route_unavailable_now"),
            json!("route_unavailable_now"),
            Value::Null
        ]
    );

    // A reset: the first route is offered again and wins in chain order, and
    // the fallback is unproven.
    let mut reset = observations;
    reset[0] = seen(SOL, FRESH, "included", "read-1");
    let (status, document) = prestart(realm.path(), &[], &intent(&hash, &reset));
    assert_eq!(status, 0, "{document}");
    let body = &document["body"];
    assert_eq!(body["selection"]["selected"]["step"], 1);
    assert_eq!(
        body["checks"][2]["fallback"],
        "prestart_exhaustion_unproven"
    );
}

#[test]
fn excluded_or_policy_removed_earlier_routes_never_prove_exhaustion() {
    let observations = [
        spent(SOL, FRESH, "read-1"),
        spent(OPUS, FRESH, "read-2"),
        seen(ZETA, FRESH, "included", "read-3"),
    ];
    let realm = fallback_realm(FALLBACK, "");
    let hash = policy_hash(&realm);
    // An excluded route never reaches the intent's checks, so the fallback's
    // check is the second.
    for extra in [
        ["--unavailable-accounts", r#"["claude-a"]"#],
        ["--excluded-vendors", r#"["anthropic"]"#],
    ] {
        let (status, document) = prestart(realm.path(), &extra, &intent(&hash, &observations));
        assert_eq!(
            (status, document["body"]["code"].as_str()),
            (3, Some("placement_blocked")),
            "{extra:?}: {document}"
        );
        let held = &document["body"]["proposal"]["checks"][1];
        assert_eq!(held["step"], 3, "{extra:?}");
        assert_eq!(
            held["fallback"], "prestart_exhaustion_unproven",
            "{extra:?}"
        );
    }
    let removed = fallback_realm(
        FALLBACK,
        "unavailable:\n  domains: [claude]\n  accounts: []\n",
    );
    let hash = policy_hash(&removed);
    let (status, document) = prestart(removed.path(), &[], &intent(&hash, &observations));
    assert_ne!(status, 0, "{document}");
    let proposal = &document["body"]["proposal"];
    assert_eq!(
        proposal["selection"]["excluded_by_policy"][0]["reason"],
        "unavailable_domain"
    );
    assert_eq!(proposal["checks"][1]["step"], 3);
    assert_eq!(
        proposal["checks"][1]["fallback"],
        "prestart_exhaustion_unproven"
    );
}

#[test]
fn a_misplaced_mixed_or_paid_group_is_held_while_ordinary_routes_still_walk() {
    type Case<'a> = (&'a str, &'a [Value], Option<(u64, u64)>, usize, &'a str);
    let first = "    - [free@xhigh]\n    - [sol@xhigh]\n    - [opus@xhigh]\n";
    let middle = "    - [sol@xhigh]\n    - [free@xhigh]\n    - [opus@xhigh]\n";
    let mixed = "    - [sol@xhigh]\n    - [free@xhigh, ordinary@xhigh]\n";
    let paid = "    - [sol@xhigh]\n    - [opus@xhigh]\n    - [free@xhigh, paid@xhigh]\n";
    let offered = [
        spent(SOL, FRESH, "read-1"),
        seen(ZETA, FRESH, "included", "read-3"),
        seen(OPUS, FRESH, "included", "read-2"),
        seen(ORDINARY, FRESH, "included", "read-5"),
    ];
    let walked = [
        spent(SOL, FRESH, "read-1"),
        spent(OPUS, FRESH, "read-2"),
        seen(ZETA, FRESH, "metered", "read-3"),
        seen(PAID, FRESH, "included", "read-4"),
    ];
    // Each chain, its evidence, the route chosen, and the held check's index
    // and rule.
    let cases: [Case<'_>; 4] = [
        (first, &offered, Some((3, 1)), 0, "prestart_fallback_order"),
        (middle, &offered, Some((3, 1)), 1, "prestart_fallback_order"),
        (mixed, &offered, Some((2, 2)), 1, "prestart_fallback_order"),
        (paid, &walked, None, 3, "prestart_fallback_paid"),
    ];
    for (chain, observations, chosen, held, rule) in cases {
        let realm = fallback_realm(chain, "");
        let hash = policy_hash(&realm);
        let (status, document) = prestart(realm.path(), &[], &intent(&hash, observations));
        assert_eq!(status == 0, chosen.is_some(), "{chain}: {document}");
        let proposal = if status == 0 {
            &document["body"]
        } else {
            &document["body"]["proposal"]
        };
        let selected = &proposal["selection"]["selected"];
        let at = selected["step"].as_u64().zip(selected["sub_step"].as_u64());
        assert_eq!(at, chosen, "{chain}: {document}");
        assert_eq!(proposal["checks"][held]["fallback"], rule, "{chain}");
    }
}

#[test]
fn a_reordered_or_rolled_back_policy_is_drift_and_a_reordered_prefix_still_proves() {
    let observations = [
        spent(SOL, FRESH, "read-1"),
        spent(OPUS, FRESH, "read-2"),
        seen(ZETA, FRESH, "included", "read-3"),
    ];
    let named = fallback_realm(FALLBACK, "");
    let reordered = fallback_realm(
        "    - [opus@xhigh]\n    - [sol@xhigh]\n    - [free@xhigh]\n",
        "",
    );
    let rolled_back = Realm::aligned();
    let stale_intent = intent(&policy_hash(&named), &observations);
    for other in [&reordered, &rolled_back] {
        assert_refused_by(
            &prestart(other.path(), &[], &stale_intent),
            "prestart_policy_drift",
        );
    }
    let own = intent(&policy_hash(&reordered), &observations);
    let (status, document) = prestart(reordered.path(), &[], &own);
    assert_eq!(status, 0, "{document}");
    assert_eq!(document["body"]["selection"]["selected"]["step"], 3);
}
