//! Freeze what the public resolver actually serializes. Assignment history
//! belongs to the caller. The records below are synthetic, never launch proof.

use kontor_core::id::ContentHash;
use kontor_fleet::{Eligibility, FleetSelection, FleetSnapshot, RouteHealth};
use serde_yaml_ng::{Value, from_str, to_value};

const BINDING: &str = "team/01936f5a-0000-7000-8000-000000000102/implement";
const POLICY: &str = r"
schema_version: 2
domains:
  first: { provider: claude, accounts: [claude-retired, claude-writer] }
  second: { provider: codex, accounts: [codex-busy, codex-ready, codex-spare] }
unavailable:
  accounts: [claude-retired]
models:
  alpha: { domain: first, id: alpha, vendor: north, efforts: [xhigh], vision: true, calibrated: true }
  beta: { domain: second, id: beta, vendor: south, efforts: [xhigh], vision: true, calibrated: true }
chains:
  sample:
    - [alpha@xhigh]
    - [beta@xhigh]
bindings:
  team/01936f5a-0000-7000-8000-000000000102/implement: sample
  team/01936f5a-0000-7000-8000-000000000102/verify: sample
rules: {}
";

fn health() -> RouteHealth {
    from_str(
        r"
as_of: '2026-01-01T00:01:00Z'
max_age_seconds: 60
mode: read
observations:
  - { account: codex-ready, model: beta, effort: xhigh, mode: read, state: available, observed_at: '2026-01-01T00:00:00Z', revision: sample-1 }
",
    )
    .expect("synthetic observation")
}

fn eligibility() -> Eligibility {
    Eligibility {
        excluded_vendors: ["north".into()].into(),
        unavailable_accounts: ["codex-busy".into()].into(),
    }
}

fn select(health: Option<&RouteHealth>) -> FleetSelection {
    FleetSnapshot::parse_policy(POLICY)
        .expect("valid policy")
        .resolve(BINDING)
        .expect("bound")
        .select_observed(&eligibility(), health)
}

fn yaml(text: &str) -> Value {
    from_str(text).expect("expected YAML")
}

#[test]
fn serialized_receipt_keeps_policy_and_runtime_exclusions_separate() {
    let health = health();
    let receipt = to_value(select(Some(&health))).unwrap();
    assert_eq!(receipt["provenance"]["binding_key"], BINDING);
    assert_eq!(receipt["provenance"]["chain"], "sample");
    assert_eq!(receipt["provenance"]["schema_version"], 2);
    assert_eq!(
        receipt["provenance"]["policy_hash"],
        to_value(ContentHash::of(POLICY.as_bytes())).unwrap()
    );
    assert_eq!(
        receipt["eligibility"],
        yaml("{excluded_vendors: [north], unavailable_accounts: [codex-busy]}")
    );
    assert_eq!(receipt["route_health"], to_value(&health).unwrap());
    assert_eq!(
        receipt["excluded_by_policy"],
        yaml("[{step: 1, model: alpha, account: claude-retired, reason: unavailable_account}]")
    );
    assert_eq!(
        receipt["considered"],
        yaml(
            r"
- route: {rung: {provider: claude-writer, model: alpha, effort: xhigh}, step: 1, sub_step: 1, vendor: north}
  excluded: vendor_excluded
- route: {rung: {provider: codex-busy, model: beta, effort: xhigh}, step: 2, sub_step: 1, vendor: south}
  excluded: account_unavailable_now
- route: {rung: {provider: codex-ready, model: beta, effort: xhigh}, step: 2, sub_step: 2, vendor: south}
- route: {rung: {provider: codex-spare, model: beta, effort: xhigh}, step: 2, sub_step: 3, vendor: south}
  excluded: route_unobserved
"
        )
    );
    assert_eq!(receipt["selected"], receipt["considered"][2]["route"]);
    assert_eq!(
        receipt["selected_validity"],
        yaml("{observed_at: '2026-01-01T00:00:00Z', valid_until: '2026-01-01T00:01:00Z'}")
    );
}

#[test]
fn positive_evidence_expires_and_cannot_cross_permission_modes() {
    let mut observation = health();
    let at_deadline = select(Some(&observation));
    assert!(at_deadline.selected.is_some());
    assert_eq!(
        at_deadline
            .selected_validity
            .map(|window| window.valid_until),
        Some(observation.as_of)
    );
    observation.as_of = "2026-01-01T00:01:01Z".parse().unwrap();
    let stale = to_value(select(Some(&observation))).unwrap();
    assert_eq!(stale["considered"][2]["excluded"], "route_health_stale");
    assert_eq!(stale.get("selected"), Some(&Value::Null));
    assert!(stale.get("selected_validity").is_none());

    let mut wrong_mode = health();
    wrong_mode.mode = Some("write".into());
    let blocked = to_value(select(Some(&wrong_mode))).unwrap();
    assert_eq!(blocked["considered"][2]["excluded"], "route_unobserved");
    assert_eq!(blocked.get("selected"), Some(&Value::Null));
    assert!(blocked.get("selected_validity").is_none());
}

#[test]
fn negative_only_selection_has_no_positive_validity_window() {
    let receipt = to_value(select(None)).unwrap();
    assert_eq!(receipt["selected"]["rung"]["provider"], "codex-ready");
    assert!(receipt.get("selected_validity").is_none());
    assert!(receipt.get("route_health").is_none());
    let mut empty = health();
    empty.observations.clear();
    let unobserved = select(Some(&empty));
    assert!(unobserved.selected.is_none());
    assert!(unobserved.selected_validity.is_none());
}

// A caller joining a synthetic retry to a pinned decision must check both
// its history and the receipt. A matching model alone identifies neither.
fn matches_retry(record: &Value, pinned: &Value) -> bool {
    record["assignment"] == "sample-job"
        && record["operation"] == "retry-2"
        && record["attempt"] == 2
        && record["predecessor"] == "start-1"
        && record["decision"] == *pinned
}

#[test]
fn synthetic_retry_rejects_cross_assignment_and_cross_policy_evidence() {
    let pinned = to_value(select(Some(&health()))).unwrap();
    let mut retry =
        yaml("{assignment: sample-job, operation: retry-2, attempt: 2, predecessor: start-1}");
    retry["decision"] = pinned.clone();
    assert!(matches_retry(&retry, &pinned));
    for field in ["assignment", "operation", "attempt", "predecessor"] {
        let mut unrelated = retry.clone();
        unrelated[field] = if field == "attempt" {
            Value::from(3)
        } else {
            Value::from("other")
        };
        assert!(
            !matches_retry(&unrelated, &pinned),
            "accepted changed {field}"
        );
    }

    // Same route under a different binding or a byte-distinct policy.
    let revised = format!("{POLICY}\n# revision two\n");
    for (policy, binding) in [
        (POLICY, "team/01936f5a-0000-7000-8000-000000000102/verify"),
        (revised.as_str(), BINDING),
    ] {
        let receipt = FleetSnapshot::parse_policy(policy)
            .unwrap()
            .resolve(binding)
            .unwrap()
            .select_observed(&eligibility(), Some(&health()));
        retry["decision"] = to_value(receipt).unwrap();
        assert_eq!(retry["decision"]["selected"], pinned["selected"]);
        assert!(
            !matches_retry(&retry, &pinned),
            "accepted changed provenance for {binding}"
        );
    }
}
