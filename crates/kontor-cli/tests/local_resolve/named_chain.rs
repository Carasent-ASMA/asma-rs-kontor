//! ASMA-9240: `fleet-policy-resolve --named-chain stdin`, the explicit named
//! chain preview. Every document is synthetic and inline. Every case runs
//! against an empty state root: nothing is activated there, so any answer
//! shows the path reads no activation. Chain `lsa-direct` walks `sol` on
//! `codex-a` then `codex-b` at step 1, then `opus` on `claude-a` at step 2.

use std::path::Path;

use assert_cmd::Command;
use kontor_core::id::ContentHash;
use kontor_fleet::{ExclusionReason, rule};
use serde_json::{Value, json};

use super::TEAM;

const AS_OF: &str = "2026-12-15T10:00:00Z";
const FRESH: &str = "2026-12-15T09:59:30Z";
const STALE: &str = "2026-12-15T09:00:00Z";
const BASE: &str = "schema_version: 2\n\
    domains:\n  codex: { provider: codex, accounts: [codex-a, codex-b] }\n  claude: { provider: claude, accounts: [claude-a] }\n\
    models:\n  sol: { domain: codex, id: sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }\n  opus: { domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }\n\
    chains:\n  lsa-direct:\n    - [sol@xhigh]\n    - [opus@xhigh]\n\
    bindings:\n  team/01936f5a-0000-7000-8000-000000000102/implement: lsa-direct\n";
const OVERLAY: &str = "models:\n  sol-mini: { domain: codex, id: sol-mini, vendor: openai }\n";
const MATRIX: &str =
    "project:\n  runtime:\n    matrix:\n      - { harness: paseo, provider: codex }\n";

/// A durable seat declaration with one LSA row per name.
fn declaration(names: &[&str]) -> String {
    let mut yaml = String::from("owner: synthetic\ndurable_seats:\n");
    for name in names {
        yaml.push_str(&format!(
            "  - {{ name: {name}, workspace: LSA, role: LSA, model_chain: lsa-direct, skill: delivery, decided_by: operator, date: '2026-12-01' }}\n"
        ));
    }
    yaml
}

/// A synthetic offline host: one `(slot, domain, harness)` account each, on
/// the domain's own provider, routed in the given order. Every alias and
/// reference is a placeholder; no credential exists.
fn host_with(accounts: &[(&str, &str, &str)]) -> String {
    let mut yaml = String::from("schema_version: 1\nprovider_accounts:\n");
    for (slot, domain, harness) in accounts {
        let serves = if *domain == "claude" {
            "{ opus: claude-opus-5, claude-opus-5: claude-opus-5 }"
        } else {
            "{ sol: sol }"
        };
        yaml.push_str(&format!(
            "  {slot}:\n    provider: {domain}\n    harness: {harness}\n    native_alias: placeholder-{slot}\n    credential: keychain:placeholder-{slot}\n    serves: {serves}\n    efforts: [xhigh]\n"
        ));
    }
    yaml.push_str("routes:\n");
    for domain in ["codex", "claude"] {
        let slots: Vec<&str> = accounts
            .iter()
            .filter(|(_, of, _)| *of == domain)
            .map(|(slot, _, _)| *slot)
            .collect();
        if !slots.is_empty() {
            yaml.push_str(&format!("  {domain}: [{}]\n", slots.join(", ")));
        }
    }
    yaml
}

/// A synthetic offline host serving `slots` of the `codex` domain through the
/// `paseo` harness.
fn host(slots: &[&str]) -> String {
    let accounts: Vec<(&str, &str, &str)> =
        slots.iter().map(|slot| (*slot, "codex", "paseo")).collect();
    host_with(&accounts)
}

/// A runtime matrix allowing each `(harness, provider)` pair.
fn matrix(pairs: &[(&str, &str)]) -> String {
    let pairs: String = pairs
        .iter()
        .map(|(harness, provider)| {
            format!("      - {{ harness: {harness}, provider: {provider} }}\n")
        })
        .collect();
    format!("project:\n  runtime:\n    matrix:\n{pairs}")
}

fn document(yaml: &str) -> Value {
    json!({ "yaml": yaml, "sha256": ContentHash::of(yaml.as_bytes()).to_string() })
}

fn request(seat: &str, host: &str, observations: &[Value]) -> Value {
    json!({
        "operation_id": "operation-1",
        "intent_id": "intent-1",
        "authority_generation": 7,
        "material_source_revision": "source-1",
        "boundary": "pending",
        "attempts_remaining": 1,
        "budget_remaining": 1,
        "seat": { "name": seat, "workspace": "LSA", "role": "LSA", "model_chain": "lsa-direct" },
        "documents": {
            "base": document(BASE),
            "overlay": document(OVERLAY),
            "declaration": document(&declaration(&["lsa-a", "lsa-b"])),
            "host": document(host),
            "runtime_matrix": document(MATRIX),
        },
        "eligibility": { "unavailable_accounts": [], "excluded_vendors": [] },
        "evidence": { "as_of": AS_OF, "max_age_seconds": 60, "mode": "auto-review", "observations": observations },
    })
}

/// `value` with the field at `path` set to `replacement`.
fn with(value: &Value, path: &[&str], replacement: Value) -> Value {
    let mut changed = value.clone();
    let field = path
        .iter()
        .fold(&mut changed, |field, key| &mut field[*key]);
    *field = replacement;
    changed
}

fn run(root: &Path, arguments: &[&str], request: &Value) -> (i32, Value) {
    let output = Command::cargo_bin("kontor")
        .expect("the kontor binary")
        .arg("--state-root")
        .arg(root)
        .args(arguments)
        .write_stdin(request.to_string())
        .output()
        .expect("kontor runs");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    let out = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("one JSON document, got {stdout:?}: {error}"));
    (output.status.code().expect("an exit code"), out)
}

fn named(root: &Path, tier: &str, request: &Value) -> (i32, Value) {
    let arguments = [
        "--tier",
        tier,
        "fleet-policy-resolve",
        "--named-chain",
        "stdin",
    ];
    run(root, &arguments, request)
}

/// The blocked preview with no evidence: the source identity and host route
/// hashes that evidence must name.
fn discover(root: &Path, seat: &str, host: &str) -> Value {
    let (status, out) = named(root, "operator", &request(seat, host, &[]));
    assert_eq!((status, out["status"].as_u64()), (3, Some(409)), "{out}");
    out["body"]["preview"].clone()
}

/// A positive auto-review observation of slot `index`, bound to `preview`.
fn seen(preview: &Value, index: usize, at: &str, coverage: &str) -> Value {
    let slot = &preview["slots"][index];
    let host_route_hash = slot["host"]["served"]["host_route_hash"]
        .as_str()
        .map_or_else(|| "0".repeat(64), str::to_owned);
    json!({
        "step": slot["step"],
        "sub_step": slot["sub_step"],
        "account_ordinal": slot["account_ordinal"],
        "account": slot["account"],
        "model": slot["model"],
        "effort": slot["effort"],
        "mode": "auto-review",
        "state": "available",
        "observed_at": at,
        "revision": format!("evidence-{index}"),
        "account_revision": format!("account-revision-{index}"),
        "host_route_hash": host_route_hash,
        "source_identity": preview["source_identity"],
        "coverage": coverage,
    })
}

fn slots(preview: &Value) -> &[Value] {
    preview["slots"].as_array().expect("slots")
}

fn ordinals(value: &Value) -> Value {
    json!([value["step"], value["sub_step"], value["account_ordinal"]])
}

fn reason(reason: ExclusionReason) -> Value {
    serde_json::to_value(reason).expect("a reason renders")
}

#[test]
fn each_declared_lsa_seat_previews_its_first_served_slot() {
    let root = tempfile::tempdir().expect("state root");
    let host = host(&["codex-a", "codex-b"]);
    let mut identities = Vec::new();
    for seat in ["lsa-a", "lsa-b"] {
        let preview = discover(root.path(), seat, &host);
        let derived: Vec<Value> = slots(&preview).iter().map(ordinals).collect();
        assert_eq!(
            Value::from(derived),
            json!([[1, 1, 1], [1, 2, 2], [2, 1, 1]])
        );
        let first = &preview["slots"][0];
        assert_eq!(
            json!([
                first["account"],
                first["alias"],
                first["model"],
                first["effort"],
                first["provider"]
            ]),
            json!(["codex-a", "sol", "sol", "xhigh", "codex"])
        );
        let observed = [
            seen(&preview, 0, FRESH, "included"),
            seen(&preview, 1, FRESH, "included"),
        ];
        let (status, out) = named(root.path(), "operator", &request(seat, &host, &observed));
        assert_eq!(status, 0, "{out}");
        let body = &out["body"];
        assert_eq!(body["native_actuation_authorized"], false);
        assert_eq!(body["source_identity"], preview["source_identity"]);
        assert_eq!(ordinals(&body["bound"]), json!([1, 1, 1]));
        assert_eq!(body["bound"]["revision"], "evidence-0");
        assert_eq!(
            body["bound"]["host_route_hash"],
            first["host"]["served"]["host_route_hash"]
        );
        assert_eq!(body["slots"][2]["later_step"], true);
        assert!(
            !out.to_string().contains("placeholder-"),
            "no host alias or reference"
        );
        identities.push(preview["source_identity"].clone());
    }
    assert_ne!(
        identities[0], identities[1],
        "the seat is part of the source identity"
    );
}

#[test]
fn the_next_first_step_slot_serves_when_the_first_cannot() {
    let root = tempfile::tempdir().expect("state root");
    let host = host(&["codex-a", "codex-b"]);
    let preview = discover(root.path(), "lsa-a", &host);
    let first = |at, coverage| seen(&preview, 0, at, coverage);
    let cases = [
        (
            "unavailable",
            first(FRESH, "included"),
            json!(["codex-a"]),
            ExclusionReason::AccountUnavailableNow,
        ),
        (
            "metered",
            first(FRESH, "metered"),
            json!([]),
            ExclusionReason::RouteUnavailableNow,
        ),
        (
            "stale",
            first(STALE, "included"),
            json!([]),
            ExclusionReason::RouteHealthStale,
        ),
        (
            "foreign source",
            with(
                &first(FRESH, "included"),
                &["source_identity"],
                json!("0".repeat(64)),
            ),
            json!([]),
            ExclusionReason::RouteHealthUnknown,
        ),
        (
            "echoed account",
            with(
                &first(FRESH, "included"),
                &["account_revision"],
                json!("codex-a"),
            ),
            json!([]),
            ExclusionReason::RouteHealthUnknown,
        ),
    ];
    for (case, observation, unavailable, excluded) in cases {
        let observed = [observation, seen(&preview, 1, FRESH, "included")];
        let ask = with(
            &request("lsa-a", &host, &observed),
            &["eligibility", "unavailable_accounts"],
            unavailable,
        );
        let (status, out) = named(root.path(), "operator", &ask);
        assert_eq!(status, 0, "{case}: {out}");
        assert_eq!(ordinals(&out["body"]["bound"]), json!([1, 2, 2]), "{case}");
        assert_eq!(
            out["body"]["slots"][0]["excluded"],
            reason(excluded),
            "{case}"
        );
    }
}

#[test]
fn nothing_is_proposed_when_no_first_step_slot_qualifies() {
    let root = tempfile::tempdir().expect("state root");
    // The host serves `codex-b` alone; `codex-a` keeps its ordinals regardless.
    let host = host(&["codex-b"]);
    let preview = discover(root.path(), "lsa-a", &host);
    assert!(
        preview["slots"][0]["host"]["refused"]["rule"].is_string(),
        "{preview}"
    );
    let observed = [
        seen(&preview, 0, FRESH, "included"),
        seen(&preview, 1, STALE, "included"),
        seen(&preview, 2, FRESH, "included"),
    ];
    let (status, out) = named(root.path(), "operator", &request("lsa-a", &host, &observed));
    assert_eq!(
        (status, out["body"]["code"].as_str()),
        (3, Some("placement_blocked")),
        "{out}"
    );
    let preview = &out["body"]["preview"];
    let excluded: Vec<Value> = slots(preview)
        .iter()
        .map(|slot| slot["excluded"].clone())
        .collect();
    assert_eq!(
        Value::from(excluded),
        json!([
            reason(ExclusionReason::RouteUnavailableNow),
            reason(ExclusionReason::RouteHealthStale),
            reason(ExclusionReason::RouteUnavailableNow),
        ])
    );
    assert_eq!(
        json!([
            preview["slots"][2]["later_step"],
            preview["slots"][2]["host"]
        ]),
        json!([true, null])
    );
    assert!(preview["bound"].is_null());
    assert_eq!(
        preview["selection"]["considered"].as_array().map(Vec::len),
        Some(3)
    );
}

#[test]
fn altered_pins_and_unfaithful_documents_are_refused_by_rule() {
    let root = tempfile::tempdir().expect("state root");
    let good = request("lsa-a", &host(&["codex-a", "codex-b"]), &[]);
    let pin = ContentHash::of(BASE.as_bytes()).to_string();
    let base_pin = ["documents", "base", "sha256"];
    let cases = [
        (
            "altered pin",
            with(
                &good,
                &base_pin,
                json!(ContentHash::of(b"other").to_string()),
            ),
            "named_chain_pin",
        ),
        (
            "uppercase pin",
            with(&good, &base_pin, json!(pin.to_uppercase())),
            "named_chain_pin",
        ),
        (
            "unavailable in overlay",
            with(
                &good,
                &["documents", "overlay"],
                document("unavailable:\n  accounts: [codex-a]\n"),
            ),
            rule::N02,
        ),
        (
            "overlay shadows the chain",
            with(
                &good,
                &["documents", "overlay"],
                document("chains:\n  lsa-direct:\n    - [sol@xhigh]\n"),
            ),
            rule::N03,
        ),
        (
            "duplicate seat row",
            with(
                &good,
                &["documents", "declaration"],
                document(&declaration(&["lsa-a", "lsa-a"])),
            ),
            rule::N05,
        ),
        (
            "undeclared seat",
            with(&good, &["seat", "name"], json!("lsa-z")),
            rule::N06,
        ),
    ];
    for (case, ask, expected) in cases {
        let (status, out) = named(root.path(), "operator", &ask);
        assert_eq!(
            (status, out["rule"].as_str()),
            (2, Some(expected)),
            "{case}: {out}"
        );
    }
}

#[test]
fn intake_refuses_before_any_document_is_read() {
    let root = tempfile::tempdir().expect("state root");
    // The base is neither a policy nor its pin: only intake can answer below.
    let good = with(
        &request("lsa-a", &host(&["codex-a"]), &[]),
        &["documents", "base"],
        json!({ "yaml": "not: [a policy", "sha256": "0" }),
    );
    let operator = ["--tier", "operator", "fleet-policy-resolve"];
    let modes: [&[&str]; 4] = [
        &["--named-chain", "stdin", "--binding-key", TEAM],
        &["--pending-role", "stdin", "--named-chain", "stdin"],
        &[
            "--named-chain",
            "stdin",
            "--unavailable-accounts",
            "[\"codex-a\"]",
        ],
        &["--named-chain", "file"],
    ];
    for mode in modes {
        let (status, out) = run(root.path(), &[operator.as_slice(), mode].concat(), &good);
        assert_eq!(
            (status, out["rule"].as_str()),
            (2, Some("named_chain_mode")),
            "{mode:?}: {out}"
        );
    }
    let cases: [(&[&str], Value, &str); 11] = [
        (&["produces"], json!("verdict"), "named_chain_input"),
        (
            &["operation_id"],
            json!(" operation-1"),
            "named_chain_input",
        ),
        (&["authority_generation"], json!(0), "named_chain_input"),
        (&["boundary"], json!("resumed"), "named_chain_input"),
        (&["boundary"], json!("running"), "named_chain_boundary"),
        (
            &["boundary"],
            json!("already_attempted"),
            "named_chain_boundary",
        ),
        (&["attempts_remaining"], json!(0), "named_chain_exhausted"),
        (&["seat", "role"], json!("QA"), "named_chain_seat"),
        (&["seat", "workspace"], json!("TPM"), "named_chain_seat"),
        (
            &["evidence", "mode"],
            json!("full-access"),
            "named_chain_evidence",
        ),
        (
            &["evidence", "max_age_seconds"],
            json!(0),
            "named_chain_evidence",
        ),
    ];
    for (path, value, expected) in cases {
        let (status, out) = named(root.path(), "operator", &with(&good, path, value));
        assert_eq!(
            (status, out["rule"].as_str()),
            (2, Some(expected)),
            "{path:?}: {out}"
        );
    }
    let (status, out) = named(root.path(), "operator", &good);
    assert_eq!(
        (status, out["rule"].as_str()),
        (2, Some("named_chain_pin")),
        "{out}"
    );
}

#[test]
fn an_observer_cannot_ask_for_a_preview() {
    let root = tempfile::tempdir().expect("state root");
    let (status, out) = named(
        root.path(),
        "observer",
        &request("lsa-a", &host(&["codex-a"]), &[]),
    );
    assert_eq!(
        (status, out["code"].as_str()),
        (3, Some("forbidden")),
        "{out}"
    );
}

#[test]
fn a_served_claude_first_step_cannot_keep_auto_review() {
    let root = tempfile::tempdir().expect("state root");
    let swapped = BASE.replace(
        "    - [sol@xhigh]\n    - [opus@xhigh]\n",
        "    - [opus@xhigh]\n    - [sol@xhigh]\n",
    );
    assert_ne!(swapped, BASE, "the first two steps are swapped");
    let host = host_with(&[
        ("claude-a", "claude", "paseo"),
        ("codex-a", "codex", "paseo"),
        ("codex-b", "codex", "paseo"),
    ]);
    let pairs = matrix(&[("paseo", "codex"), ("paseo", "claude")]);
    let ask = |observations: &[Value]| {
        let swapped_base = document(&swapped);
        let ask = with(
            &request("lsa-a", &host, observations),
            &["documents", "base"],
            swapped_base,
        );
        with(&ask, &["documents", "runtime_matrix"], document(&pairs))
    };
    let (status, out) = named(root.path(), "operator", &ask(&[]));
    assert_eq!((status, out["status"].as_u64()), (3, Some(409)), "{out}");
    let preview = out["body"]["preview"].clone();
    let first = &preview["slots"][0];
    assert_eq!(
        json!([
            ordinals(first),
            first["account"],
            first["provider"],
            first["host"]["refused"]["rule"]
        ]),
        json!([
            [1, 1, 1],
            "claude-a",
            "claude",
            "named_chain_mode_unsupported"
        ])
    );
    let observed = [seen(&preview, 0, FRESH, "included")];
    let (status, out) = named(root.path(), "operator", &ask(&observed));
    assert_eq!(
        (status, out["body"]["code"].as_str()),
        (3, Some("placement_blocked")),
        "{out}"
    );
    let blocked = &out["body"]["preview"];
    assert_eq!(
        blocked["slots"][0]["excluded"],
        reason(ExclusionReason::RouteUnavailableNow)
    );
    assert!(blocked["bound"].is_null());
    let auto = with(&ask(&observed), &["evidence", "mode"], json!("auto"));
    let (status, out) = named(root.path(), "operator", &auto);
    assert_eq!(
        (status, out["rule"].as_str()),
        (2, Some("named_chain_evidence")),
        "{out}"
    );
}

#[test]
fn an_unsupported_harness_is_passed_over_for_the_next_paseo_account() {
    let root = tempfile::tempdir().expect("state root");
    // One codex domain: `codex-a` works through the `codex` harness, which the
    // matrix allows, and `codex-b` through `paseo`.
    let host = host_with(&[("codex-a", "codex", "codex"), ("codex-b", "codex", "paseo")]);
    let pairs = matrix(&[("paseo", "codex"), ("codex", "codex")]);
    let ask = |observations: &[Value]| {
        let pairs = document(&pairs);
        with(
            &request("lsa-a", &host, observations),
            &["documents", "runtime_matrix"],
            pairs,
        )
    };
    let (status, out) = named(root.path(), "operator", &ask(&[]));
    assert_eq!((status, out["status"].as_u64()), (3, Some(409)), "{out}");
    let preview = out["body"]["preview"].clone();
    assert_eq!(
        preview["slots"][0]["host"]["refused"]["rule"],
        "named_chain_mode_unsupported"
    );
    assert!(preview["slots"][1]["host"]["served"]["host_route_hash"].is_string());
    let observed = [
        seen(&preview, 0, FRESH, "included"),
        seen(&preview, 1, FRESH, "included"),
    ];
    let (status, out) = named(root.path(), "operator", &ask(&observed));
    assert_eq!(status, 0, "{out}");
    let body = &out["body"];
    assert_eq!(ordinals(&body["slots"][0]), json!([1, 1, 1]));
    assert_eq!(
        body["slots"][0]["excluded"],
        reason(ExclusionReason::RouteUnavailableNow)
    );
    assert_eq!(ordinals(&body["bound"]), json!([1, 2, 2]));
}

// Fleet order chain, all synthetic: `sol` on `codex-a` (paseo), `opus` on
// `claude-a` (paseo), `kimi` on `opencode-a` then `opencode-b` (opencode), and
// a free `openrouter/` model on `opencode-c` as the final step.
const ORDER_BASE: &str = "schema_version: 2\n\
    domains:\n  codex: { provider: codex, accounts: [codex-a] }\n  claude: { provider: claude, accounts: [claude-a] }\n  opencode: { provider: opencode, accounts: [opencode-a, opencode-b] }\n  openrouter: { provider: opencode, accounts: [opencode-c] }\n\
    models:\n  sol: { domain: codex, id: sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }\n  opus: { domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }\n  kimi: { domain: opencode, id: kimi, vendor: moonshot, efforts: [xhigh], vision: true, calibrated: true }\n  free: { domain: openrouter, id: 'openrouter/zeta:free', vendor: zeta, efforts: [xhigh], vision: true, calibrated: true }\n\
    chains:\n  lsa-direct:\n    - [sol@xhigh]\n    - [opus@xhigh]\n    - [kimi@xhigh]\n    - [free@xhigh]\n\
    bindings:\n  team/01936f5a-0000-7000-8000-000000000102/implement: lsa-direct\n";
const RULE_CODEX: &str =
    "domain: codex, provider: codex, harness: paseo, mode: auto-review, condition: included";
const RULE_CLAUDE: &str =
    "domain: claude, provider: claude, harness: paseo, mode: auto, condition: included";
const RULE_OPENCODE: &str =
    "domain: opencode, provider: opencode, harness: opencode, mode: build, condition: included";
const RULE_FREE: &str = "domain: openrouter, provider: opencode, harness: opencode, mode: build, condition: after_exhaustion";
const ROUTES: [&str; 4] = [RULE_CODEX, RULE_CLAUDE, RULE_OPENCODE, RULE_FREE];

/// A declaration whose `lsa-a` row selects `routes` under fleet-order-v1 and
/// whose `lsa-b` row selects nothing.
fn ordered_declaration(routes: &[&str]) -> String {
    let routes: String = routes
        .iter()
        .map(|rule| format!("        - {{ {rule} }}\n"))
        .collect();
    format!(
        "owner: synthetic\ndurable_seats:\n  - name: lsa-a\n    workspace: LSA\n    role: LSA\n    model_chain: lsa-direct\n    skill: delivery\n    decided_by: operator\n    date: '2026-12-01'\n    selection:\n      version: fleet-order-v1\n      routes:\n{routes}  - {{ name: lsa-b, workspace: LSA, role: LSA, model_chain: lsa-direct, skill: delivery, decided_by: operator, date: '2026-12-01' }}\n"
    )
}

/// A synthetic offline host for the fleet order chain: every account on its
/// domain's provider and harness, serving its domain's one model.
fn order_host() -> String {
    let accounts = [
        ("codex-a", "codex", "paseo", "sol", "sol"),
        ("claude-a", "claude", "paseo", "opus", "claude-opus-5"),
        ("opencode-a", "opencode", "opencode", "kimi", "kimi"),
        ("opencode-b", "opencode", "opencode", "kimi", "kimi"),
        (
            "opencode-c",
            "opencode",
            "opencode",
            "free",
            "openrouter/zeta:free",
        ),
    ];
    let mut yaml = String::from("schema_version: 1\nprovider_accounts:\n");
    for (slot, provider, harness, alias, id) in accounts {
        yaml.push_str(&format!(
            "  {slot}:\n    provider: {provider}\n    harness: {harness}\n    native_alias: placeholder-{slot}\n    credential: keychain:placeholder-{slot}\n    serves:\n      {alias}: '{id}'\n"
        ));
    }
    yaml.push_str("routes:\n  codex: [codex-a]\n  claude: [claude-a]\n  opencode: [opencode-a, opencode-b]\n  openrouter: [opencode-c]\n");
    yaml
}

/// The `lsa-a` fleet order request against the chain above, with per-route
/// evidence.
fn order_request(declaration: &str, observations: &[Value]) -> Value {
    let pairs = matrix(&[
        ("paseo", "codex"),
        ("paseo", "claude"),
        ("opencode", "opencode"),
    ]);
    let ask = request("lsa-a", &order_host(), observations);
    let ask = with(&ask, &["documents", "base"], document(ORDER_BASE));
    let ask = with(&ask, &["documents", "declaration"], document(declaration));
    let ask = with(&ask, &["documents", "runtime_matrix"], document(&pairs));
    with(&ask, &["evidence", "mode"], json!("per-route"))
}

fn ordered(root: &Path, request: &Value) -> (i32, Value) {
    let arguments = [
        "--tier",
        "operator",
        "fleet-policy-resolve",
        "--named-chain",
        "fleet-order-v1",
    ];
    run(root, &arguments, request)
}

/// The blocked fleet order preview with no evidence.
fn order_discover(root: &Path, declaration: &str) -> Value {
    let (status, out) = ordered(root, &order_request(declaration, &[]));
    assert_eq!((status, out["status"].as_u64()), (3, Some(409)), "{out}");
    out["body"]["preview"].clone()
}

/// An observation of slot `index` under `mode`, bound to `preview`.
fn noted(
    preview: &Value,
    index: usize,
    mode: &str,
    at: &str,
    state: &str,
    coverage: &str,
) -> Value {
    let observed = with(&seen(preview, index, at, coverage), &["mode"], json!(mode));
    with(&observed, &["state"], json!(state))
}

/// Fresh, explicit exhaustion of slot `index` under `mode`.
fn exhausted(preview: &Value, index: usize, mode: &str, at: &str) -> Value {
    noted(preview, index, mode, at, "unavailable", "exhausted")
}

#[test]
fn fleet_order_needs_the_value_and_a_marked_row_together() {
    let root = tempfile::tempdir().expect("state root");
    let declaration = ordered_declaration(&ROUTES);
    let preview = order_discover(root.path(), &declaration);
    assert_eq!(
        json!([
            preview["fleet_order"]["version"],
            preview["native_actuation_authorized"]
        ]),
        json!(["fleet-order-v1", false])
    );
    let marked = order_request(&declaration, &[]);
    let first_step_marker = with(&marked, &["evidence", "mode"], json!("auto-review"));
    let nulled = document(
        "owner: synthetic\ndurable_seats:\n  - { name: lsa-a, workspace: LSA, role: LSA, model_chain: lsa-direct, skill: delivery, decided_by: operator, date: '2026-12-01', selection: null }\n",
    );
    let order = [
        "--tier",
        "operator",
        "fleet-policy-resolve",
        "--named-chain",
        "fleet-order-v1",
    ];
    let stdin = [
        "--tier",
        "operator",
        "fleet-policy-resolve",
        "--named-chain",
        "stdin",
    ];
    let cases: [(&[&str], Value, &str); 4] = [
        (
            &order,
            with(&marked, &["seat", "name"], json!("lsa-b")),
            "named_chain_version",
        ),
        (&stdin, first_step_marker.clone(), "named_chain_version"),
        (&order, first_step_marker, "named_chain_evidence"),
        (
            &order,
            with(&marked, &["documents", "declaration"], nulled),
            rule::N09,
        ),
    ];
    for (arguments, ask, expected) in cases {
        let (status, out) = run(root.path(), arguments, &ask);
        assert_eq!(
            (status, out["rule"].as_str()),
            (2, Some(expected)),
            "{arguments:?}: {out}"
        );
    }
}

/// Model ids the typed reader would coerce into text, and a blank one.
const MALFORMED_IDS: [&str; 5] = ["null", "17", "true", "~", "'   '"];

/// Answer `ask` on the fleet order walk, or on the stdin walk.
fn walk(root: &Path, fleet_order: bool, ask: &Value) -> (i32, Value) {
    if fleet_order {
        ordered(root, ask)
    } else {
        named(root, "operator", ask)
    }
}

/// `ask` with the pin of document `name` altered.
fn repinned(ask: &Value, name: &str) -> Value {
    with(
        ask,
        &["documents", name, "sha256"],
        json!(ContentHash::of(b"other").to_string()),
    )
}

/// A whole-request refusal: exit 2 as an invalid request under one of
/// `rules`, nothing dispatched, and no preview, slot, proposal or selection.
fn assert_refused((status, out): (i32, Value), rules: &[&str], case: &str) {
    assert_eq!(status, 2, "{case}: {out}");
    assert!(
        out["rule"]
            .as_str()
            .is_some_and(|refused| rules.contains(&refused)),
        "{case}: {out}"
    );
    let text = out.to_string();
    assert!(text.contains("\"invalid_request\""), "{case}: {out}");
    for answer in [
        "\"dispatched\":true",
        "\"preview\"",
        "\"slots\"",
        "\"proposal\"",
        "\"selection\"",
    ] {
        assert!(!text.contains(answer), "{case}: {answer} in {out}");
    }
}

/// The `lsa-a` stdin request on `base` and `host`, with `observations`.
fn based(base: &str, host: &str, observations: &[Value]) -> Value {
    with(
        &request("lsa-a", host, observations),
        &["documents", "base"],
        document(base),
    )
}

/// The blocked preview of `base` on `host`, then the answer to the same
/// request with fresh, included evidence for every slot it derived.
fn preview_then_select(root: &Path, base: &str, host: &str) -> (Value, (i32, Value)) {
    let (status, out) = named(root, "operator", &based(base, host, &[]));
    assert_eq!((status, out["status"].as_u64()), (3, Some(409)), "{out}");
    let preview = out["body"]["preview"].clone();
    let observed: Vec<Value> = (0..slots(&preview).len())
        .map(|index| seen(&preview, index, FRESH, "included"))
        .collect();
    let selected = named(root, "operator", &based(base, host, &observed));
    (preview, selected)
}

/// The keys of an answer's body, for comparing what two answers carry.
fn body_keys(answer: &Value) -> Vec<String> {
    answer["body"]
        .as_object()
        .map(|body| body.keys().cloned().collect())
        .unwrap_or_default()
}

/// A base model id the document did not write as a string with text in it is
/// refused on both walks before anything is derived, at a first or a later
/// step, while a wrong pin keeps its precedence. A plain `~` is coerced to a
/// text the publication rule may refuse first as a home path; either refusal
/// is a whole-request refusal.
#[test]
fn base_model_ids_not_written_as_text_are_refused_on_both_walks() {
    let root = tempfile::tempdir().expect("state root");
    let host = host(&["codex-a", "codex-b"]);
    let order = ordered_declaration(&ROUTES);
    for written in MALFORMED_IDS {
        let id = format!("id: {written},");
        let rules: &[&str] = if written == "~" {
            &[rule::V10, rule::V33]
        } else {
            &[rule::V10]
        };
        let positions = [
            ("stdin step 1", false, BASE.replace("id: sol,", &id)),
            (
                "stdin step 2",
                false,
                BASE.replace("id: claude-opus-5,", &id),
            ),
            (
                "fleet order step 3",
                true,
                ORDER_BASE.replace("id: kimi,", &id),
            ),
            (
                "fleet order step 4",
                true,
                ORDER_BASE.replace("id: 'openrouter/zeta:free',", &id),
            ),
        ];
        for (position, fleet_order, base) in positions {
            let case = format!("{written} at {position}");
            assert!(base.contains(&id), "{case}: the id was rewritten");
            let ask = if fleet_order {
                order_request(&order, &[])
            } else {
                request("lsa-a", &host, &[])
            };
            let ask = with(&ask, &["documents", "base"], document(&base));
            assert_refused(walk(root.path(), fleet_order, &ask), rules, &case);
            assert_refused(
                walk(root.path(), fleet_order, &repinned(&ask, "base")),
                &["named_chain_pin"],
                &format!("{case} under a wrong pin"),
            );
        }
    }
}

/// An overlay model entry whose `id` is missing or not written as text is
/// malformed under N02 on both walks, while a wrong pin keeps its precedence.
/// A quoted lookalike id is kept, and the overlay's other model fields stay
/// its own: no base model shape is imposed on them.
#[test]
fn overlay_model_entries_need_an_id_written_as_text() {
    let root = tempfile::tempdir().expect("state root");
    let host = host(&["codex-a", "codex-b"]);
    let order = ordered_declaration(&ROUTES);
    for fleet_order in [false, true] {
        let good = if fleet_order {
            order_request(&order, &[])
        } else {
            request("lsa-a", &host, &[])
        };
        let overlaid = |entry: &str| {
            with(
                &good,
                &["documents", "overlay"],
                document(&format!("models:\n  sol-mini: {entry}\n")),
            )
        };
        let malformed = std::iter::once("{ domain: codex, vendor: openai }".to_owned()).chain(
            MALFORMED_IDS
                .iter()
                .map(|written| format!("{{ domain: codex, id: {written}, vendor: openai }}")),
        );
        for entry in malformed {
            let case = format!("fleet order {fleet_order}: {entry}");
            let ask = overlaid(&entry);
            assert_refused(walk(root.path(), fleet_order, &ask), &[rule::N02], &case);
            assert_refused(
                walk(root.path(), fleet_order, &repinned(&ask, "overlay")),
                &["named_chain_pin"],
                &format!("{case} under a wrong pin"),
            );
        }
        for entry in [
            "{ domain: codex, id: '17', vendor: openai }",
            "{ domain: codex, id: 'null', vendor: openai }",
            "{ id: sol-desk, desk_lane: review }",
        ] {
            let (status, out) = walk(root.path(), fleet_order, &overlaid(entry));
            assert_eq!(
                (status, out["status"].as_u64()),
                (3, Some(409)),
                "fleet order {fleet_order}: {entry}: {out}"
            );
        }
    }
}

/// Quoted ids that only look like a number, a null or a boolean are actual
/// strings: each is kept exactly as written, at a first step and at a later
/// one, and the chain is previewed and selected as it is with an ordinary id.
#[test]
fn quoted_lookalike_model_ids_are_kept_as_written() {
    let root = tempfile::tempdir().expect("state root");
    let host = host(&["codex-a", "codex-b"]);
    let (ordinary, (status, selected)) = preview_then_select(root.path(), BASE, &host);
    assert_ne!(status, 2, "the ordinary chain is not refused: {selected}");
    let order = ordered_declaration(&ROUTES);
    let ordinary_order = order_discover(root.path(), &order);
    for (written, id) in [("'17'", "17"), ("'null'", "null"), ("\"true\"", "true")] {
        let text = format!("\"{id}\"");
        let base = BASE.replace("id: sol,", &format!("id: {written},"));
        let served = host.replace("{ sol: sol }", &format!("{{ sol: {written} }}"));
        let (preview, (quoted_status, quoted)) = preview_then_select(root.path(), &base, &served);
        assert_eq!(
            slots(&preview).iter().map(ordinals).collect::<Vec<_>>(),
            slots(&ordinary).iter().map(ordinals).collect::<Vec<_>>(),
            "{id}: the same slots"
        );
        let first = &preview["slots"][0];
        assert_eq!(first["alias"], json!("sol"), "{id}: {first}");
        assert!(
            first.to_string().contains(&text),
            "{id} kept as written: {first}"
        );
        assert_eq!(
            quoted_status, status,
            "{id}: selected as the ordinary id is: {quoted}"
        );
        assert_eq!(body_keys(&quoted), body_keys(&selected), "{id}: {quoted}");

        let base = ORDER_BASE.replace("id: kimi,", &format!("id: {written},"));
        let served = order_host().replace("kimi: 'kimi'", &format!("kimi: {written}"));
        let ask = with(
            &order_request(&order, &[]),
            &["documents", "base"],
            document(&base),
        );
        let ask = with(&ask, &["documents", "host"], document(&served));
        let (order_status, out) = ordered(root.path(), &ask);
        assert_eq!(
            (order_status, out["status"].as_u64()),
            (3, Some(409)),
            "{id}: {out}"
        );
        let preview = &out["body"]["preview"];
        assert_eq!(
            slots(preview).iter().map(ordinals).collect::<Vec<_>>(),
            slots(&ordinary_order)
                .iter()
                .map(ordinals)
                .collect::<Vec<_>>(),
            "{id}: the same fleet order slots"
        );
        let later: Vec<&Value> = slots(preview)
            .iter()
            .filter(|slot| slot["alias"] == "kimi")
            .collect();
        assert!(
            !later.is_empty() && later.iter().all(|slot| slot.to_string().contains(&text)),
            "{id} kept at a later step: {preview}"
        );
    }
}

#[test]
fn fleet_order_walks_past_an_exhausted_step_and_a_conflicting_harness_to_another_mode() {
    let root = tempfile::tempdir().expect("state root");
    let conflicting = RULE_CLAUDE.replace("harness: paseo", "harness: opencode");
    let declaration = ordered_declaration(&[RULE_CODEX, &conflicting, RULE_OPENCODE, RULE_FREE]);
    let preview = order_discover(root.path(), &declaration);
    let derived: Vec<Value> = slots(&preview).iter().map(ordinals).collect();
    assert_eq!(
        Value::from(derived),
        json!([[1, 1, 1], [2, 1, 1], [3, 1, 1], [3, 2, 2], [4, 1, 1]])
    );
    assert_eq!(
        preview["slots"][1]["host"]["refused"]["rule"],
        "named_chain_route_unsupported"
    );
    let third = &preview["slots"][2];
    assert_eq!(
        json!([
            third["requires"]["harness"],
            third["requires"]["mode"],
            third["later_step"]
        ]),
        json!(["opencode", "build", false])
    );
    let observed = [
        exhausted(&preview, 0, "auto-review", FRESH),
        noted(&preview, 2, "build", FRESH, "available", "included"),
    ];
    let (status, out) = ordered(root.path(), &order_request(&declaration, &observed));
    assert_eq!(status, 0, "{out}");
    let body = &out["body"];
    assert_eq!(ordinals(&body["bound"]), json!([3, 1, 1]));
    let unverified = &body["fleet_order"];
    assert_eq!(
        json!([
            body["bound"]["mode"],
            body["native_actuation_authorized"],
            unverified["effective_placement_verified"],
            unverified["safeguards_verified"],
        ]),
        json!(["build", false, false, false])
    );
    assert_eq!(
        json!([body["slots"][0]["excluded"], body["slots"][1]["excluded"]]),
        json!([
            reason(ExclusionReason::AccountUnavailableNow),
            reason(ExclusionReason::RouteUnavailableNow),
        ])
    );
    assert!(
        !out.to_string().contains("placeholder-"),
        "no host alias or reference"
    );
}

#[test]
fn fleet_order_counts_only_included_exact_evidence_under_the_declared_mode() {
    let root = tempfile::tempdir().expect("state root");
    let declaration = ordered_declaration(&ROUTES);
    let preview = order_discover(root.path(), &declaration);
    let first = |mode, coverage| noted(&preview, 2, mode, FRESH, "available", coverage);
    let included = first("build", "included");
    let cases = [
        (
            "metered",
            first("build", "metered"),
            ExclusionReason::RouteUnavailableNow,
        ),
        (
            "unknown coverage",
            first("build", "unknown"),
            ExclusionReason::RouteHealthUnknown,
        ),
        (
            "another mode",
            first("auto-review", "included"),
            ExclusionReason::RouteUnobserved,
        ),
        (
            "moved ordinals",
            with(&included, &["sub_step"], json!(2)),
            ExclusionReason::RouteHealthUnknown,
        ),
        (
            "another source",
            with(&included, &["source_identity"], json!("0".repeat(64))),
            ExclusionReason::RouteHealthUnknown,
        ),
    ];
    for (case, observation, excluded) in cases {
        let observed = [
            observation,
            noted(&preview, 3, "build", FRESH, "available", "included"),
        ];
        let (status, out) = ordered(root.path(), &order_request(&declaration, &observed));
        assert_eq!(status, 0, "{case}: {out}");
        assert_eq!(ordinals(&out["body"]["bound"]), json!([3, 2, 2]), "{case}");
        assert_eq!(
            out["body"]["slots"][2]["excluded"],
            reason(excluded),
            "{case}"
        );
    }
}

#[test]
fn a_free_final_step_walks_only_after_fresh_explicit_exhaustion() {
    let root = tempfile::tempdir().expect("state root");
    let declaration = ordered_declaration(&ROUTES);
    let preview = order_discover(root.path(), &declaration);
    let prerequisites = [
        exhausted(&preview, 0, "auto-review", "2026-12-15T09:59:10Z"),
        exhausted(&preview, 1, "auto", FRESH),
        exhausted(&preview, 2, "build", FRESH),
        exhausted(&preview, 3, "build", FRESH),
    ];
    let free = noted(
        &preview,
        4,
        "build",
        "2026-12-15T09:59:40Z",
        "available",
        "included",
    );
    let observe = |second: &[Value]| {
        [
            &prerequisites[..1],
            second,
            &prerequisites[2..],
            std::slice::from_ref(&free),
        ]
        .concat()
    };
    let ask = order_request(&declaration, &observe(&prerequisites[1..2]));
    let (status, out) = ordered(root.path(), &ask);
    assert_eq!(status, 0, "{out}");
    let body = &out["body"];
    assert_eq!(ordinals(&body["bound"]), json!([4, 1, 1]));
    assert_eq!(
        body["slots"][4]["requires"]["condition"],
        "after_exhaustion"
    );
    // The earliest prerequisite bounds the proposal, before the free route's
    // own evidence would expire.
    assert_eq!(
        body["bound"]["valid_until"],
        body["slots"][0]["exhausted_until"]
    );
    assert_ne!(
        body["bound"]["valid_until"],
        body["bound"]["observation_valid_until"]
    );
    let stale = [with(&prerequisites[1], &["observed_at"], json!(STALE))];
    let metered = [with(&prerequisites[1], &["coverage"], json!("metered"))];
    for (case, second) in [
        ("stale", &stale[..]),
        ("omitted", &[][..]),
        ("metered", &metered[..]),
    ] {
        let (status, out) = ordered(root.path(), &order_request(&declaration, &observe(second)));
        assert_eq!(
            (status, out["body"]["code"].as_str()),
            (3, Some("placement_blocked")),
            "{case}: {out}"
        );
        let skipped = &out["body"]["preview"]["slots"][4]["skipped"];
        assert_eq!(skipped, "named_chain_exhaustion_unproven", "{case}");
    }
    // An after-exhaustion group spread over two steps never walks.
    let spread_rule = RULE_OPENCODE.replace("included", "after_exhaustion");
    let spread = ordered_declaration(&[RULE_CODEX, RULE_CLAUDE, &spread_rule, RULE_FREE]);
    let preview = order_discover(root.path(), &spread);
    let skipped: Vec<Value> = slots(&preview)
        .iter()
        .map(|slot| slot["skipped"].clone())
        .collect();
    let order = "named_chain_condition_order";
    assert_eq!(
        Value::from(skipped),
        json!([null, null, order, order, order])
    );
}
