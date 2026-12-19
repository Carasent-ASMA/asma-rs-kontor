//! ASMA-8280 B-1: `kontor fleet-policy-resolve` is the registry's local
//! operation. It runs against `--state-root` alone — no daemon, credential
//! file or base URL — through the shared verified reader, and prints the
//! `FleetSelection` the one resolver chose, or fails closed. ASMA-8282 adds
//! its `planning_pair@1` mode: the shared reader's `PlanningPairPlacement`,
//! printed verbatim.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use assert_cmd::Command;
use kontor_core::id::ContentHash;
use kontor_daemon::fleet::{ActivationFence, FleetSource};
use kontor_daemon::orchestration::{
    BundleSources, propose_core_team, propose_orchestration, resolve_bundle,
};
use kontor_fleet::Eligibility;
use kontor_fleet_activation::rule;

#[path = "local_resolve/direct_policy.rs"]
mod direct_policy;
#[path = "local_resolve/named_chain.rs"]
mod named_chain;
#[path = "local_resolve/prestart.rs"]
mod prestart;

const TEAM: &str = "team/01936f5a-0000-7000-8000-000000000102/implement";

/// A v2 policy: both leadership slots of `roster`, and one delivery key.
fn policy(roster: &str) -> String {
    format!(
        "schema_version: 2\n\
         domains:\n  codex: {{ provider: codex, accounts: [codex-b] }}\n  claude: {{ provider: claude, accounts: [claude-a] }}\n\
         models:\n  sol: {{ domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }}\n  opus: {{ domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }}\n\
         chains:\n  codex-first:\n    - [sol@xhigh]\n    - [opus@xhigh]\n\
         bindings:\n  leadership/{roster}/lsa: codex-first\n  leadership/{roster}/tpm: codex-first\n  {TEAM}: codex-first\n"
    )
}

/// A fresh state root holding one published and activated aligned bundle,
/// and nothing else: no credential file, no endpoint file, no daemon.
struct Realm {
    root: tempfile::TempDir,
    roster: String,
}

impl Realm {
    fn aligned() -> Self {
        Self::aligned_with(policy)
    }

    /// Like [`Self::aligned`], under the fleet policy `policy` writes for a
    /// roster hash; inside, `policy` is that builder.
    fn aligned_with(policy: impl Fn(&str) -> String) -> Self {
        Self::aligned_policy(policy, false)
    }

    fn aligned_policy(policy: impl Fn(&str) -> String, formal: bool) -> Self {
        let root = tempfile::tempdir().expect("state root");
        let catalog = kontor_profiles::bundled_operational_domain()
            .expect("the bundled domain")
            .role_catalogs
            .remove(0);
        let orchestration = propose_orchestration().expect("selector");
        let core_team = propose_core_team(
            &catalog,
            &kontor_profiles::bundled_operational_domain().unwrap(),
        )
        .expect("proposal");
        // The roster hash the policy's leadership keys name comes from the
        // proposal itself, resolved once with a policy binding no leadership.
        let roster = resolve_bundle(
            &BundleSources {
                orchestration: &orchestration,
                fleet: &policy("0000000000000000000000000000000000000000000000000000000000000000"),
                core_team: &core_team,
            },
            &catalog,
            &kontor_profiles::bundled_operational_domain().unwrap(),
        )
        .expect("the proposal resolves")
        .roster
        .hash()
        .to_string();
        let fleet = policy(&roster);
        let mut bundle = resolve_bundle(
            &BundleSources {
                orchestration: &orchestration,
                fleet: &fleet,
                core_team: &core_team,
            },
            &catalog,
            &kontor_profiles::bundled_operational_domain().unwrap(),
        )
        .expect("the bundle resolves");
        assert_eq!(bundle.roster.hash().as_str(), roster);
        let source = FleetSource::at(root.path());
        let published = if formal {
            let presets = kontor_profiles::seeds::bundled_consultation_presets().unwrap();
            let sources = std::collections::BTreeMap::from([(
                "committee-presets.yml".to_owned(),
                ContentHash::of(b"selected synthetic preset source"),
            )]);
            bundle.manifest.sources.extend(sources.clone());
            let definition = kontor_fleet_activation::commit_formal_review(
                &mut bundle.manifest,
                &bundle.policy,
                &presets,
                &sources,
            )
            .unwrap()
            .unwrap();
            source.publish_bundle_with_formal_review(&bundle, Some(&definition))
        } else {
            source.publish_bundle(&bundle)
        }
        .expect("published");
        source
            .activate_bundle(&published.bundle_hash, &ActivationFence::default())
            .expect("activated");
        Self { root, roster }
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn leadership(&self, slot: &str) -> String {
        format!("leadership/{}/{slot}", self.roster)
    }
}

/// Run one command against `root` and read its one document and exit code.
fn kontor(root: &Path, arguments: &[&str]) -> (i32, serde_json::Value) {
    let output = Command::cargo_bin("kontor")
        .expect("the kontor binary")
        .arg("--state-root")
        .arg(root)
        .args(arguments)
        .output()
        .expect("kontor runs");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    let document = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("one JSON document, got {stdout:?}: {error}"));
    (output.status.code().expect("an exit code"), document)
}

fn resolve(root: &Path, key: &str, extra: &[&str]) -> (i32, serde_json::Value) {
    let mut arguments = vec![
        "--tier",
        "admin",
        "fleet-policy-resolve",
        "--binding-key",
        key,
    ];
    arguments.extend_from_slice(extra);
    kontor(root, &arguments)
}

/// A local refusal: nothing was dispatched, and the rule is the reader's.
fn assert_refused(answer: &(i32, serde_json::Value), exit: i32, code: &str, rule: &str) {
    let (status, document) = answer;
    assert_eq!(*status, exit, "{document}");
    assert_eq!(
        document["tool"], "kontor_fleet_policy_resolve",
        "{document}"
    );
    assert_eq!(document["code"], code, "{document}");
    assert_eq!(document["rule"], rule, "{document}");
    assert_eq!(document["dispatched"], false, "{document}");
}

fn write_private(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, bytes).expect("write");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("mode");
}

#[test]
fn an_aligned_bundle_resolves_every_seat_class_without_a_daemon() {
    let realm = Realm::aligned();
    assert!(
        !realm.path().join("credentials.json").exists(),
        "no credential file exists to be read"
    );
    for key in [
        realm.leadership("lsa"),
        realm.leadership("tpm"),
        TEAM.to_owned(),
    ] {
        let (exit, envelope) = resolve(realm.path(), &key, &[]);
        assert_eq!(exit, 0, "{envelope}");
        assert_eq!(envelope["tool"], "kontor_fleet_policy_resolve");
        assert_eq!(envelope["status"], 200);
        let expected =
            kontor_fleet_activation::resolve(realm.path(), &key, &Eligibility::default())
                .expect("the shared reader resolves");
        assert_eq!(
            envelope["body"],
            serde_json::to_value(&expected).expect("JSON"),
            "the CLI prints the one resolver's selection verbatim"
        );
        assert_eq!(envelope["body"]["provenance"]["binding_key"], key.as_str());
        assert_eq!(envelope["body"]["selected"]["rung"]["provider"], "codex-b");
    }

    // The stated eligibility is what the choice is made under, and is echoed.
    let (exit, envelope) = resolve(
        realm.path(),
        &realm.leadership("lsa"),
        &["--unavailable-accounts", r#"["codex-b"]"#],
    );
    assert_eq!(exit, 0, "{envelope}");
    assert_eq!(envelope["body"]["selected"]["rung"]["provider"], "claude-a");
    assert_eq!(
        envelope["body"]["eligibility"]["unavailable_accounts"],
        serde_json::json!(["codex-b"])
    );

    // Nothing eligible is the defined block result: printed in full, refused.
    let (exit, envelope) = resolve(
        realm.path(),
        &realm.leadership("lsa"),
        &["--excluded-vendors", r#"["openai", "anthropic"]"#],
    );
    assert_eq!(exit, 3, "{envelope}");
    assert_eq!(envelope["status"], 409);
    assert_eq!(envelope["body"]["code"], "placement_blocked");
    assert!(envelope["body"]["selection"]["selected"].is_null());
    assert_eq!(
        envelope["body"]["selection"]["considered"]
            .as_array()
            .expect("considered routes")
            .len(),
        2
    );
}

#[test]
fn the_local_read_fails_closed_and_never_falls_back() {
    // No activation: an unmigrated fleet.yml is never read in its place.
    let root = tempfile::tempdir().expect("state root");
    write_private(
        &root.path().join("fleet.yml"),
        policy("0".repeat(64).as_str()).as_bytes(),
    );
    assert_refused(&resolve(root.path(), TEAM, &[]), 6, "not_found", rule::A10);

    // A schema_version 1 activation serves delivery, never leadership.
    let fleet = policy(&"1".repeat(64));
    let hash = ContentHash::of(fleet.as_bytes());
    write_private(
        &root
            .path()
            .join("fleet-history")
            .join(format!("{hash}.yml")),
        fleet.as_bytes(),
    );
    write_private(
        &root.path().join("fleet-activation.json"),
        serde_json::json!({
            "schema_version": 1,
            "policy_hash": hash.as_str(),
            "policy_schema_version": 2,
            "activated_at": "2026-09-28T00:00:00Z",
        })
        .to_string()
        .as_bytes(),
    );
    let (exit, envelope) = resolve(root.path(), TEAM, &[]);
    assert_eq!(exit, 0, "{envelope}");
    assert_eq!(envelope["body"]["provenance"]["policy_hash"], hash.as_str());
    assert_refused(
        &resolve(
            root.path(),
            &format!("leadership/{}/lsa", "1".repeat(64)),
            &[],
        ),
        6,
        "not_found",
        rule::D01,
    );

    let realm = Realm::aligned();
    // A key outside the five families, and a roster the activation does not select.
    assert_refused(
        &resolve(realm.path(), "leadership/lsa", &[]),
        2,
        "invalid_request",
        kontor_fleet::rule::V32,
    );
    assert_refused(
        &resolve(
            realm.path(),
            &format!("leadership/{}/lsa", "2".repeat(64)),
            &[],
        ),
        2,
        "invalid_request",
        rule::D02,
    );
    assert_refused(
        &resolve(
            realm.path(),
            "team/01936f5a-0000-7000-8000-000000000999/implement",
            &[],
        ),
        6,
        "not_found",
        rule::D03,
    );

    // A group-writable pointer, then a rewritten roster: each refused by its rule.
    let pointer = realm.path().join("fleet-activation.json");
    std::fs::set_permissions(&pointer, std::fs::Permissions::from_mode(0o660)).expect("mode");
    assert_refused(
        &resolve(realm.path(), TEAM, &[]),
        2,
        "invalid_request",
        rule::A02,
    );
    std::fs::set_permissions(&pointer, std::fs::Permissions::from_mode(0o600)).expect("mode");
    let roster = realm
        .path()
        .join("core-team-history")
        .join(format!("{}.json", realm.roster));
    write_private(&roster, b"{}");
    assert_refused(
        &resolve(realm.path(), &realm.leadership("lsa"), &[]),
        2,
        "invalid_request",
        rule::C08,
    );
}

#[test]
fn the_local_read_keeps_its_tier_its_schema_and_takes_no_base_url() {
    let realm = Realm::aligned();
    let key = realm.leadership("lsa");
    let at = |tier: &str| {
        kontor(
            realm.path(),
            &[
                "--tier",
                tier,
                "fleet-policy-resolve",
                "--binding-key",
                &key,
            ],
        )
    };
    // An observer is not admitted to actionable placement selection.
    let (exit, document) = at("observer");
    assert_eq!(exit, 3, "{document}");
    assert_eq!(document["code"], "forbidden", "{document}");
    assert_eq!(document["dispatched"], false);
    // Operator is the declared tier, and admin inherits it; both answer the
    // same selection without a credential file, a daemon or a base URL.
    let (exit, operator) = at("operator");
    assert_eq!(exit, 0, "{operator}");
    let (exit, admin) = at("admin");
    assert_eq!(exit, 0, "{admin}");
    assert_eq!(operator, admin);
    assert!(!realm.path().join("credentials.json").exists());
    let (exit, document) = resolve(realm.path(), &key, &["--base-url", "http://127.0.0.1:1"]);
    assert_eq!(exit, 2, "{document}");
    assert_eq!(document["code"], "invalid_request");
    let (exit, document) = resolve(
        realm.path(),
        &key,
        &["--unavailable-accounts", r#"{"codex-b": true}"#],
    );
    assert_eq!(exit, 2, "{document}");
    assert_eq!(document["code"], "invalid_request");
    assert!(
        document["rule"]
            .as_str()
            .is_some_and(|rule| rule.contains("unavailable_accounts")),
        "{document}"
    );
}

/// Joint mode at the operator tier.
fn allocate(
    root: &Path,
    allocation: &serde_json::Value,
    extra: &[&str],
) -> (i32, serde_json::Value) {
    let allocation = allocation.to_string();
    let mut arguments = vec![
        "--tier",
        "operator",
        "fleet-policy-resolve",
        "--allocation",
        allocation.as_str(),
    ];
    arguments.extend_from_slice(extra);
    kontor(root, &arguments)
}

#[test]
fn a_joint_allocation_is_one_snapshot_through_the_shared_allocator() {
    let realm = Realm::aligned();
    let request = serde_json::json!({
        "diversity": "distinct_vendor_per_reviewer",
        "slots": [
            {"slot_id": "reviewer-a", "role": "reviewer", "binding_key": TEAM},
            {"slot_id": "reviewer-b", "role": "reviewer", "binding_key": realm.leadership("lsa")},
            {"slot_id": "judge", "role": "judge", "binding_key": realm.leadership("tpm")},
        ],
    });
    let (exit, envelope) = allocate(realm.path(), &request, &[]);
    assert_eq!(exit, 0, "{envelope}");
    assert_eq!(envelope["status"], 200);
    let expected = kontor_fleet_activation::allocate(
        realm.path(),
        &serde_json::from_value(request.clone()).expect("a joint request"),
    )
    .expect("the shared reader allocates");
    assert_eq!(
        envelope["body"],
        serde_json::to_value(&expected).expect("JSON"),
        "the CLI prints the one allocator's answer verbatim"
    );
    let providers: Vec<_> = envelope["body"]["slots"]
        .as_array()
        .expect("slots")
        .iter()
        .map(|slot| slot["selected"]["rung"]["provider"].clone())
        .collect();
    assert_eq!(
        providers,
        [
            serde_json::json!("codex-b"),
            serde_json::json!("claude-a"),
            serde_json::json!("codex-b"),
        ],
        "reviewers take distinct vendors; the judge is unconstrained"
    );
    assert_eq!(
        envelope["body"]["slots"][1]["considered"][0]["excluded"],
        "vendor_held"
    );
    assert_eq!(
        envelope["body"]["slots"][1]["considered"][0]["conflicts_with"],
        "reviewer-a"
    );
    assert!(envelope["body"]["provenance"]["source_bundle_hash"].is_string());

    // Both reviewers forced onto one vendor: blocked whole, with every reason.
    let request = serde_json::json!({
        "diversity": "distinct_vendor_per_reviewer",
        "slots": [
            {"slot_id": "reviewer-a", "role": "reviewer", "binding_key": TEAM,
             "unavailable_accounts": ["claude-a"]},
            {"slot_id": "reviewer-b", "role": "reviewer", "binding_key": realm.leadership("lsa"),
             "unavailable_accounts": ["claude-a"]},
        ],
    });
    let (exit, envelope) = allocate(realm.path(), &request, &[]);
    assert_eq!(exit, 3, "{envelope}");
    assert_eq!(envelope["status"], 409);
    assert_eq!(envelope["body"]["code"], "placement_blocked");
    assert_eq!(
        envelope["body"]["allocation"]["blocked"],
        "no_distinct_reviewer_vendors"
    );
    assert!(
        envelope["body"]["allocation"]["slots"]
            .as_array()
            .expect("slots")
            .iter()
            .all(|slot| slot["selected"].is_null())
    );
}

#[test]
fn local_formal_allocation_proposes_the_activated_deep_occurrences() {
    let template = kontor_fleet::INDEPENDENT_REVIEW_TEMPLATE_ID;
    for (second_case, expected) in [
        (
            false,
            [
                ("openai", 1, 1, 1),
                ("anthropic", 1, 1, 1),
                ("deepseek", 3, 1, 2),
            ],
        ),
        (
            true,
            [
                ("openai", 1, 1, 1),
                ("deepseek", 4, 1, 3),
                ("zhipu", 1, 1, 1),
            ],
        ),
    ] {
        let build = |_: &str| {
            let (reviewer_b, judge, unavailable) = if second_case {
                (
                    "[ [sol@xhigh], [opus@xhigh], [grok@xhigh], [deepseek] ]",
                    "[[glm]]",
                    "[claude, cursor]",
                )
            } else {
                (
                    "[[opus@xhigh]]",
                    "[ [opus@xhigh], [grok@xhigh], [deepseek] ]",
                    "[cursor]",
                )
            };
            format!(
                "schema_version: 2
domains:
  codex: {{provider: codex, accounts: [codex-b, codex-a]}}
  claude: {{provider: claude, accounts: [claude-b]}}
  cursor: {{provider: cursor, accounts: [cursor]}}
  deepseek: {{provider: opencode, accounts: [opencode-b]}}
  zhipu: {{provider: opencode, accounts: [opencode-a]}}
models:
  sol: {{domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh]}}
  opus: {{domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh]}}
  grok: {{domain: cursor, id: grok-4.7, vendor: xai, efforts: [xhigh]}}
  deepseek: {{domain: deepseek, id: deepseek/deepseek-flash, vendor: deepseek}}
  glm: {{domain: zhipu, id: z-ai/glm-5.3-flash, vendor: zhipu}}
unavailable: {{domains: {unavailable}}}
chains:
  review-a: [[sol@xhigh]]
  review-b: {reviewer_b}
  judge: {judge}
bindings:
  committee/{template}/reviewer-a: review-a
  committee/{template}/reviewer-b: review-b
  committee/{template}/judge: judge
"
            )
        };
        let realm = Realm::aligned_policy(build, true);
        let legacy = Realm::aligned_policy(build, false);
        let request = serde_json::json!({
            "diversity":"distinct_vendor_per_reviewer",
            "slots":[
                {"slot_id":"reviewer-a","role":"reviewer","binding_key":format!("committee/{template}/reviewer-a")},
                {"slot_id":"reviewer-b","role":"reviewer","binding_key":format!("committee/{template}/reviewer-b")},
                {"slot_id":"judge","role":"judge","binding_key":format!("committee/{template}/judge")}
            ],
        });
        let (exit, envelope) = allocate(realm.path(), &request, &[]);
        assert_eq!(exit, 0, "{envelope}");
        let body = &envelope["body"];
        for (index, (vendor, step, sub_step, rank)) in expected.into_iter().enumerate() {
            let slot = &body["slots"][index];
            assert_eq!(slot["selected"]["vendor"], vendor);
            assert_eq!(slot["selected"]["step"], step);
            assert_eq!(slot["selected"]["sub_step"], sub_step);
            assert_eq!(slot["formal_review_position"]["rank"], rank);
            let occurrence = if second_case && index == 1 {
                5
            } else if !second_case && index == 2 {
                3
            } else {
                1
            };
            assert_eq!(slot["formal_review_position"]["occurrence"], occurrence);
            assert_eq!(slot["formal_review_position"]["declared_sub_step"], 1);
            assert_eq!(
                slot["formal_review_position"]["issuer"],
                body["provenance"]["source_bundle_hash"]
            );
            assert_eq!(
                slot["formal_review_position"]["binding_key"],
                slot["binding_key"]
            );
        }
        let (exit, legacy_body) = allocate(legacy.path(), &request, &[]);
        assert_eq!(exit, 3, "{legacy_body}");
        assert_eq!(legacy_body["status"], 409);
        let deep = if second_case { 1 } else { 2 };
        let mut reordered = request.clone();
        reordered["slots"].as_array_mut().unwrap().swap(0, deep);
        assert_eq!(allocate(realm.path(), &reordered, &[]).0, 3);
        let mut swapped_keys = request.clone();
        swapped_keys["slots"][deep]["binding_key"] = request["slots"][0]["binding_key"].clone();
        swapped_keys["slots"][0]["binding_key"] = request["slots"][deep]["binding_key"].clone();
        let (exit, refused) = allocate(realm.path(), &swapped_keys, &[]);
        assert_eq!(exit, 3, "{refused}");
        assert_eq!(refused["status"], 409);
    }
}

#[test]
fn local_formal_review_refuses_paid_and_holds_the_whole_free_tail() {
    let template = kontor_fleet::INDEPENDENT_REVIEW_TEMPLATE_ID;
    for (tail, refused_reason) in [
        ("", None),
        ("    - [fallback]\n", Some("exhaustion_unproven")),
        ("    - [paid]\n", Some("paid_open_router")),
    ] {
        let realm = Realm::aligned_policy(
            |_| {
                format!(
                    "schema_version: 2
domains:
  codex: {{provider: codex, accounts: [codex-b]}}
  claude: {{provider: claude, accounts: [claude-b]}}
  router: {{provider: opencode, accounts: [opencode-a]}}
models:
  sol: {{domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh]}}
  opus: {{domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh]}}
  fallback: {{domain: router, id: OpenRouter/example/review:free, vendor: deepseek}}
  paid: {{domain: router, id: OpEnRoUtEr/example/review, vendor: deepseek}}
chains:
  reviewer-a: [[sol@xhigh]]
  reviewer-b: [[opus@xhigh]]
  judge:
    - [sol@xhigh]
{tail}bindings:
  committee/{template}/reviewer-a: reviewer-a
  committee/{template}/reviewer-b: reviewer-b
  committee/{template}/judge: judge
"
                )
            },
            true,
        );
        let mut request = serde_json::json!({
            "diversity": "distinct_vendor_per_reviewer",
            "slots": [
                {"slot_id":"reviewer-a","role":"reviewer","binding_key":format!("committee/{template}/reviewer-a")},
                {"slot_id":"reviewer-b","role":"reviewer","binding_key":format!("committee/{template}/reviewer-b")},
                {"slot_id":"judge","role":"judge","binding_key":format!("committee/{template}/judge")},
            ],
        });
        let (exit, document) = allocate(realm.path(), &request, &[]);
        assert_eq!(exit, 0, "{document}");
        for slot in document["body"]["slots"].as_array().unwrap() {
            assert_eq!(slot["selected"]["step"], 1);
        }
        request["slots"][2]["unavailable_accounts"] = serde_json::json!(["codex-b"]);
        let (exit, document) = allocate(realm.path(), &request, &[]);
        assert_eq!(exit, 3, "{document}");
        assert_eq!(document["status"], 409);
        let judge = &document["body"]["allocation"]["slots"][2];
        assert!(judge["selected"].is_null());
        if let Some(reason) = refused_reason {
            assert_eq!(judge["considered"][1]["excluded"], reason);
        } else {
            assert_eq!(judge["considered"].as_array().unwrap().len(), 1);
        }
        for slot in 0..3 {
            let mut claimed = request.clone();
            claimed["slots"][slot]["fallback_evidence"] = serde_json::json!({
                "schema_version": 1, "unavailable": true, "coverage": "exhausted",
            });
            let (exit, refusal) = allocate(realm.path(), &claimed, &[]);
            assert_eq!(exit, 2, "{refusal}");
            assert_eq!(refusal["code"], "invalid_request");
            assert!(
                refusal["rule"]
                    .as_str()
                    .unwrap()
                    .contains("fallback_evidence")
            );
            assert_eq!(refusal["dispatched"], false);
        }
    }
}
#[test]
fn a_joint_request_names_one_mode_and_the_declared_shape() {
    let realm = Realm::aligned();
    let slots = |extra: serde_json::Value| {
        let mut slot = serde_json::json!({"slot_id": "a", "role": "reviewer", "binding_key": TEAM});
        for (name, value) in extra.as_object().expect("an object") {
            slot[name] = value.clone();
        }
        serde_json::json!({"diversity": "distinct_vendor_per_reviewer", "slots": [slot]})
    };

    // Both modes, then neither.
    let (exit, document) = allocate(
        realm.path(),
        &slots(serde_json::json!({})),
        &["--binding-key", TEAM],
    );
    assert_refused(&(exit, document), 2, "invalid_request", rule::J01);
    let (exit, document) = kontor(
        realm.path(),
        &["--tier", "operator", "fleet-policy-resolve"],
    );
    assert_refused(&(exit, document), 2, "invalid_request", rule::J01);
    // Top-level eligibility belongs to a single binding.
    let (exit, document) = allocate(
        realm.path(),
        &slots(serde_json::json!({})),
        &["--unavailable-accounts", r#"["codex-b"]"#],
    );
    assert_refused(&(exit, document), 2, "invalid_request", rule::J02);
    // A repeated slot id is ambiguous.
    let repeated = serde_json::json!({"diversity": "distinct_vendor_per_reviewer", "slots": [
        {"slot_id": "a", "role": "reviewer", "binding_key": TEAM},
        {"slot_id": "a", "role": "judge", "binding_key": TEAM},
    ]});
    assert_refused(
        &allocate(realm.path(), &repeated, &[]),
        2,
        "invalid_request",
        rule::J04,
    );

    // The declared nested schema refuses an unknown field, an unknown role,
    // another diversity rule and a missing binding before anything is read.
    for (request, property) in [
        (
            slots(serde_json::json!({"weight": 1})),
            "allocation.slots[0].weight",
        ),
        (
            slots(serde_json::json!({"role": "chair"})),
            "allocation.slots[0].role",
        ),
        (
            serde_json::json!({"diversity": "none", "slots": []}),
            "allocation.diversity",
        ),
        (
            serde_json::json!({"diversity": "distinct_vendor_per_reviewer",
                               "slots": [{"slot_id": "a", "role": "reviewer"}]}),
            "allocation.slots[0].binding_key",
        ),
    ] {
        let (exit, document) = allocate(realm.path(), &request, &[]);
        assert_eq!(exit, 2, "{document}");
        assert_eq!(document["code"], "invalid_request", "{document}");
        assert!(
            document["rule"]
                .as_str()
                .is_some_and(|rule| rule.contains(property)),
            "{property}: {document}"
        );
    }

    // An observer is refused joint mode too.
    let (exit, document) = kontor(
        realm.path(),
        &[
            "--tier",
            "observer",
            "fleet-policy-resolve",
            "--allocation",
            &slots(serde_json::json!({})).to_string(),
        ],
    );
    assert_eq!(exit, 3, "{document}");
    assert_eq!(document["code"], "forbidden");
}

/// Planning pair mode at the operator tier.
fn place(root: &Path, pair: &serde_json::Value, extra: &[&str]) -> (i32, serde_json::Value) {
    let pair = pair.to_string();
    let mut arguments = vec![
        "--tier",
        "operator",
        "fleet-policy-resolve",
        "--planning-pair",
        pair.as_str(),
    ];
    arguments.extend_from_slice(extra);
    kontor(root, &arguments)
}

fn member(slot: &str, binding_key: &str) -> serde_json::Value {
    serde_json::json!({"slot": slot, "binding_key": binding_key})
}

#[test]
fn a_planning_pair_is_one_placement_through_the_shared_reader() {
    let realm = Realm::aligned();
    let lsa = realm.leadership("lsa");
    let request = serde_json::json!({"members": [member("seat-a", TEAM), member("seat-b", &lsa)]});
    let (exit, envelope) = place(realm.path(), &request, &[]);
    assert_eq!(exit, 0, "{envelope}");
    assert_eq!(envelope["tool"], "kontor_fleet_policy_resolve");
    assert_eq!(envelope["status"], 200);
    let expected = kontor_fleet_activation::place_planning_pair(
        realm.path(),
        &serde_json::from_value(request.clone()).expect("a planning pair request"),
    )
    .expect("the shared reader places the pair");
    assert_eq!(
        envelope["body"],
        serde_json::to_value(&expected).expect("JSON"),
        "the CLI prints the shared reader's placement verbatim"
    );
    // The receipt is the one joint allocation the allocation mode answers for
    // the same two slots: no second allocator stands behind this mode.
    let (exit, joint) = allocate(
        realm.path(),
        &serde_json::json!({
            "diversity": "distinct_vendor_per_reviewer",
            "slots": [
                {"slot_id": "seat-a", "role": "reviewer", "binding_key": TEAM},
                {"slot_id": "seat-b", "role": "reviewer", "binding_key": lsa},
            ],
        }),
        &[],
    );
    assert_eq!(exit, 0, "{joint}");
    let body = &envelope["body"];
    assert_eq!(body["selection"], joint["body"]);
    assert_eq!(body["protocol"], "planning_pair@1");
    assert_eq!(body["members"]["placement_hash"], body["placement_hash"]);
    let picked: Vec<(String, String, String)> = body["members"]["members"]
        .as_array()
        .expect("two members")
        .iter()
        .map(|member| {
            (
                member["slot"].as_str().expect("slot").to_owned(),
                member["route"]["provider"]
                    .as_str()
                    .expect("provider")
                    .to_owned(),
                member["vendor"].as_str().expect("vendor").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        picked,
        [
            ("seat-a".into(), "codex-b".into(), "openai".into()),
            ("seat-b".into(), "claude-a".into(), "anthropic".into()),
        ]
    );
    assert_eq!(
        body["selection"]["slots"][1]["considered"][0]["excluded"],
        "vendor_held"
    );
    assert_eq!(
        body["selection"]["slots"][1]["considered"][0]["conflicts_with"],
        "seat-a"
    );
    assert!(body["selection"]["provenance"]["source_bundle_hash"].is_string());
    // Placement evidence only: exactly these four keys, and none a verdict.
    let keys: BTreeSet<&str> = body
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["members", "placement_hash", "protocol", "selection"])
    );

    // Operator is the declared tier and admin inherits it; an observer is refused.
    let pair = request.to_string();
    let at = |tier: &str| {
        kontor(
            realm.path(),
            &[
                "--tier",
                tier,
                "fleet-policy-resolve",
                "--planning-pair",
                &pair,
            ],
        )
    };
    assert_eq!(at("admin"), (0, envelope.clone()));
    let (exit, document) = at("observer");
    assert_eq!(exit, 3, "{document}");
    assert_eq!(document["code"], "forbidden");
    assert_eq!(document["dispatched"], false);
}

#[test]
fn a_planning_pair_on_one_actual_vendor_is_blocked_whole() {
    let realm = Realm::aligned();
    let lsa = realm.leadership("lsa");
    for request in [
        // Anthropic excluded: both members can reach only OpenAI.
        serde_json::json!({"members": [
            {"slot": "seat-a", "binding_key": TEAM, "excluded_vendors": ["anthropic"]},
            {"slot": "seat-b", "binding_key": lsa, "excluded_vendors": ["anthropic"]},
        ]}),
        // The same, stated as the Claude account being unavailable now.
        serde_json::json!({"members": [
            {"slot": "seat-a", "binding_key": TEAM, "unavailable_accounts": ["claude-a"]},
            {"slot": "seat-b", "binding_key": TEAM, "unavailable_accounts": ["claude-a"]},
        ]}),
    ] {
        let (exit, envelope) = place(realm.path(), &request, &[]);
        assert_eq!(exit, 3, "{envelope}");
        assert_eq!(envelope["status"], 409);
        assert_eq!(envelope["body"]["code"], "placement_blocked");
        let placement = &envelope["body"]["placement"];
        assert_eq!(
            placement["selection"]["blocked"],
            "no_distinct_reviewer_vendors"
        );
        assert!(
            placement["members"].is_null(),
            "nothing is frozen from a blocked placement: {placement}"
        );
        assert!(
            placement["selection"]["slots"]
                .as_array()
                .expect("slots")
                .iter()
                .all(|slot| slot["selected"].is_null())
        );
        let expected = kontor_fleet_activation::place_planning_pair(
            realm.path(),
            &serde_json::from_value(request.clone()).expect("a planning pair request"),
        )
        .expect("the defined block result");
        assert_eq!(*placement, serde_json::to_value(&expected).expect("JSON"));
    }
}

#[test]
fn a_planning_pair_names_seat_a_then_seat_b_and_resolvable_bindings() {
    let realm = Realm::aligned();
    let a = member("seat-a", TEAM);
    let b = member("seat-b", TEAM);
    for members in [
        serde_json::json!([b, a]),
        serde_json::json!([a]),
        serde_json::json!([b]),
        serde_json::json!([a, a]),
        serde_json::json!([a, b, b]),
        serde_json::json!([]),
    ] {
        assert_refused(
            &place(realm.path(), &serde_json::json!({"members": members}), &[]),
            2,
            "invalid_request",
            rule::PP01,
        );
    }
    // A member whose binding the activation does not bind refuses the pair.
    assert_refused(
        &place(
            realm.path(),
            &serde_json::json!({"members": [
                a,
                member("seat-b", "team/01936f5a-0000-7000-8000-000000000999/implement"),
            ]}),
            &[],
        ),
        6,
        "not_found",
        rule::D03,
    );
}

#[test]
fn the_three_request_forms_are_mutually_exclusive() {
    let realm = Realm::aligned();
    let pair = serde_json::json!({"members": [member("seat-a", TEAM), member("seat-b", TEAM)]})
        .to_string();
    let allocation = serde_json::json!({"diversity": "distinct_vendor_per_reviewer", "slots": [
        {"slot_id": "a", "role": "reviewer", "binding_key": TEAM},
    ]})
    .to_string();
    let run = |extra: &[&str]| {
        let mut arguments = vec!["--tier", "operator", "fleet-policy-resolve"];
        arguments.extend_from_slice(extra);
        kontor(realm.path(), &arguments)
    };
    for extra in [
        vec!["--planning-pair", &pair, "--binding-key", TEAM],
        vec!["--planning-pair", &pair, "--allocation", &allocation],
        vec![
            "--planning-pair",
            &pair,
            "--binding-key",
            TEAM,
            "--allocation",
            &allocation,
        ],
    ] {
        assert_refused(&run(&extra), 2, "invalid_request", rule::PP03);
    }
    // The two earlier forms keep their own refusal, unchanged.
    assert_refused(
        &run(&["--binding-key", TEAM, "--allocation", &allocation]),
        2,
        "invalid_request",
        rule::J01,
    );
    assert_refused(&run(&[]), 2, "invalid_request", rule::J01);
    // Each member states its own eligibility; the top level belongs to a single binding.
    for extra in [
        ["--unavailable-accounts", r#"["codex-b"]"#],
        ["--excluded-vendors", r#"["openai"]"#],
    ] {
        assert_refused(
            &run(&["--planning-pair", &pair, extra[0], extra[1]]),
            2,
            "invalid_request",
            rule::PP04,
        );
    }

    // The declared nested schema has no role, Judge slot or diversity to set,
    // and refuses a member without a binding, before anything is read.
    for (request, property) in [
        (
            serde_json::json!({"members": [member("seat-a", TEAM),
                {"slot": "seat-b", "binding_key": TEAM, "role": "judge"}]}),
            "planning_pair.members[1].role",
        ),
        (
            serde_json::json!({"members": [member("seat-a", TEAM), member("judge", TEAM)]}),
            "planning_pair.members[1].slot",
        ),
        (
            serde_json::json!({"diversity": "none",
                "members": [member("seat-a", TEAM), member("seat-b", TEAM)]}),
            "planning_pair.diversity",
        ),
        (
            serde_json::json!({"members": [member("seat-a", TEAM), {"slot": "seat-b"}]}),
            "planning_pair.members[1].binding_key",
        ),
        (serde_json::json!({}), "planning_pair.members"),
    ] {
        let (exit, document) = place(realm.path(), &request, &[]);
        assert_eq!(exit, 2, "{document}");
        assert_eq!(document["code"], "invalid_request", "{document}");
        assert_eq!(document["dispatched"], false, "{document}");
        assert!(
            document["rule"]
                .as_str()
                .is_some_and(|rule| rule.contains(property)),
            "{property}: {document}"
        );
    }
}

/// Frontier C, C-M: a planning pair request carries no caller authority. The
/// closed schema refuses a caller seat, a caller or member generation, a
/// native id and labels before anything is read, and the answer to a valid
/// request is still exactly the placement: no readiness, launch or
/// authorization field a consumer could read as authority.
#[test]
fn a_planning_pair_request_carries_no_caller_or_native_authority() {
    let realm = Realm::aligned();
    let lsa = realm.leadership("lsa");
    let pair = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut request =
            serde_json::json!({"members": [member("seat-a", TEAM), member("seat-b", &lsa)]});
        edit(&mut request);
        request
    };
    for (request, property) in [
        (
            pair(&|request| {
                request["caller_seat_binding_id"] = "01991c00-0000-7000-8000-000000000001".into();
            }),
            "planning_pair.caller_seat_binding_id",
        ),
        (
            pair(&|request| request["caller_occupancy_generation"] = 7.into()),
            "planning_pair.caller_occupancy_generation",
        ),
        (
            pair(&|request| request["labels"] = serde_json::json!({"kontor.caller": "lsa"})),
            "planning_pair.labels",
        ),
        (
            pair(&|request| request["members"][0]["occupancy_generation"] = 1.into()),
            "planning_pair.members[0].occupancy_generation",
        ),
        (
            pair(&|request| request["members"][1]["native_id"] = "native-member-b".into()),
            "planning_pair.members[1].native_id",
        ),
    ] {
        let (exit, document) = place(realm.path(), &request, &[]);
        assert_eq!(exit, 2, "{property}: {document}");
        assert_eq!(document["code"], "invalid_request", "{document}");
        assert_eq!(document["dispatched"], false, "{document}");
        assert!(
            document["rule"]
                .as_str()
                .is_some_and(|rule| rule.contains(property)),
            "{property}: {document}"
        );
    }
    let (exit, envelope) = place(realm.path(), &pair(&|_| {}), &[]);
    assert_eq!(exit, 0, "{envelope}");
    let keys: BTreeSet<&str> = envelope["body"]
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["members", "placement_hash", "protocol", "selection"]),
        "placement evidence only"
    );
}

/// One `default`-mode xhigh observation for single-mode route health.
fn observation(account: &str, model: &str, state: &str, at: &str) -> serde_json::Value {
    serde_json::json!({
        "account": account, "model": model, "effort": "xhigh", "mode": "default",
        "state": state, "observed_at": at, "revision": format!("{account}@{at}"),
    })
}

fn route_health(observations: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "as_of": "2026-10-25T09:00:00Z", "max_age_seconds": 60, "mode": "default",
        "observations": observations,
    })
}

fn excluded(envelope: &serde_json::Value, path: &str) -> Vec<serde_json::Value> {
    envelope["body"]
        .pointer(path)
        .and_then(serde_json::Value::as_array)
        .expect("considered routes")
        .iter()
        .map(|considered| considered["excluded"].clone())
        .collect()
}

#[test]
fn stated_route_health_is_the_only_availability_and_fails_closed() {
    let realm = Realm::aligned();
    let key = realm.leadership("lsa");
    let with = |health: &serde_json::Value| {
        resolve(realm.path(), &key, &["--route-health", &health.to_string()])
    };

    // No observation is not availability: the defined block, not a route.
    let (exit, envelope) = with(&route_health(&serde_json::json!([])));
    assert_eq!(exit, 3, "{envelope}");
    assert_eq!(envelope["body"]["code"], "placement_blocked");
    assert_eq!(
        excluded(&envelope, "/selection/considered"),
        ["route_unobserved", "route_unobserved"]
    );

    // An unknown first route is passed over; a fresh positive one is chosen,
    // and the stated health is echoed so the receipt reproduces the choice.
    let health = route_health(&serde_json::json!([
        observation("codex-b", "gpt-5.6-sol", "unknown", "2026-10-25T08:59:59Z"),
        observation(
            "claude-a",
            "claude-opus-5",
            "available",
            "2026-10-25T08:59:00Z"
        ),
    ]));
    let (exit, envelope) = with(&health);
    assert_eq!(exit, 0, "{envelope}");
    assert_eq!(envelope["body"]["selected"]["rung"]["provider"], "claude-a");
    assert_eq!(
        excluded(&envelope, "/considered"),
        [
            serde_json::json!("route_health_unknown"),
            serde_json::Value::Null
        ]
    );
    assert_eq!(envelope["body"]["route_health"], health);
    assert_eq!(
        envelope["body"]["selected_validity"],
        serde_json::json!({ "observed_at": "2026-10-25T08:59:00Z", "valid_until": "2026-10-25T09:00:00Z" })
    );

    // Stale, unavailable and later-dated observations admit nothing.
    let (exit, envelope) = with(&route_health(&serde_json::json!([
        observation(
            "codex-b",
            "gpt-5.6-sol",
            "available",
            "2026-10-25T08:58:59Z"
        ),
        observation(
            "claude-a",
            "claude-opus-5",
            "available",
            "2026-10-25T09:00:01Z"
        ),
    ])));
    assert_eq!(exit, 3, "{envelope}");
    assert_eq!(
        excluded(&envelope, "/selection/considered"),
        ["route_health_stale", "route_health_unknown"]
    );
    let (exit, envelope) = with(&route_health(&serde_json::json!([observation(
        "codex-b",
        "gpt-5.6-sol",
        "unavailable",
        "2026-10-25T08:59:59Z"
    )])));
    assert_eq!(exit, 3, "{envelope}");
    assert_eq!(
        excluded(&envelope, "/selection/considered"),
        ["route_unavailable_now", "route_unobserved"]
    );

    // An observer is still refused; the tier is unchanged.
    let (exit, document) = kontor(
        realm.path(),
        &[
            "--tier",
            "observer",
            "fleet-policy-resolve",
            "--binding-key",
            &key,
            "--route-health",
            &health.to_string(),
        ],
    );
    assert_eq!(exit, 3, "{document}");
    assert_eq!(document["code"], "forbidden");

    // Out-of-range age, and route health outside single mode, are refused.
    for age in [0, 3601] {
        let mut wide = health.clone();
        wide["max_age_seconds"] = serde_json::json!(age);
        assert_refused(&with(&wide), 2, "invalid_request", rule::H02);
    }
    let allocation = serde_json::json!({
        "diversity": "distinct_vendor_per_reviewer",
        "slots": [{"slot_id": "judge", "role": "judge", "binding_key": TEAM}],
    })
    .to_string();
    let (exit, document) = kontor(
        realm.path(),
        &[
            "--tier",
            "admin",
            "fleet-policy-resolve",
            "--allocation",
            &allocation,
            "--route-health",
            &health.to_string(),
        ],
    );
    assert_eq!(exit, 2, "{document}");
    assert_eq!(document["rule"], rule::H01);

    // Undeclared fields and non-canonical times never reach the selector.
    for (field, value) in [
        ("policy", serde_json::json!({})),
        ("as_of", serde_json::json!("2026-10-25T10:00:00+01:00")),
    ] {
        let mut smuggled = health.clone();
        smuggled[field] = value;
        let (exit, document) = with(&smuggled);
        assert_eq!(exit, 2, "{document}");
        assert_eq!(document["code"], "invalid_request", "{document}");
        assert_eq!(document["dispatched"], false);
    }
}
