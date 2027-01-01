use kontor_core::id::{
    CanonicalDocument, ContentHash, ExternalName, RoleCatalogId, RoleCode, RoleSlotId,
    SCHEMA_VERSION, SchemaVersion, SpecVersion,
};
use kontor_core::spec::{CatalogRoleRef, EffortLevel};
use serde::Serialize;
use std::collections::BTreeSet;

use super::rule::*;
use super::*;

const EXAMPLE: &str = include_str!("../../../tests/fixtures/config/fleet.yml");
const NEUTRAL_EXAMPLE: &str = include_str!("../../../config/examples/orchestration/fleet.yml");

const TEAM: &str = "team/01936f5a-0000-7000-8000-000000000102/implement";
const TICKETS_BASIC: &str = "team/01936f5a-0000-7000-8000-000000000105";
const COMMITTEE: &str = "committee/01991c00-0000-7000-8000-000000000001/reviewer-a";
const ADVISOR: &str = "advisor/01a02d00-0000-7000-8000-00000000ad01";

/// The `kontor-teams` hashing envelope around a Core Team revision.
#[derive(Serialize)]
struct Envelope<'a> {
    schema_version: SchemaVersion,
    value: Roster<'a>,
}

#[derive(Serialize)]
struct Roster<'a> {
    version: SpecVersion,
    catalog_hash: ContentHash,
    seats: &'a [Seat],
}

#[derive(Clone, Serialize)]
struct Seat {
    role_slot_id: RoleSlotId,
    role: CatalogRoleRef,
    presence: &'static str,
    ad_hoc_allowed: bool,
}

fn role(code: &str, title: &str, catalog_id: RoleCatalogId) -> CatalogRoleRef {
    CatalogRoleRef {
        catalog_id,
        catalog_revision: SpecVersion::FIRST,
        role_code: RoleCode::parse(code).expect("role code"),
        standard_title: ExternalName::parse(title).expect("title"),
        custom_display_name: None,
    }
}

fn seat(slot: &str, role: CatalogRoleRef) -> Seat {
    Seat {
        role_slot_id: RoleSlotId::parse(slot).expect("slot"),
        role,
        presence: "required",
        ad_hoc_allowed: false,
    }
}

fn leadership_seats() -> Vec<Seat> {
    let catalog = RoleCatalogId::generate();
    vec![
        seat("tpm", role("TPM", "Technical Program Manager", catalog)),
        seat("lsa", role("LSA", "Lead Software Architect", catalog)),
    ]
}

fn revision(version: SpecVersion, seats: &[Seat]) -> CanonicalDocument {
    CanonicalDocument::from_serializable(&Envelope {
        schema_version: SCHEMA_VERSION,
        value: Roster {
            version,
            catalog_hash: ContentHash::of(b"catalog"),
            seats,
        },
    })
    .expect("canonical revision")
}

fn key(revision: &CanonicalDocument, seat: &Seat) -> LeadershipKey {
    LeadershipKey::for_pinned_seat(revision, &seat.role_slot_id, &seat.role).expect("proved seat")
}

/// One schema_version 2 policy binding every seat class this successor covers.
fn policy(lsa: &str, tpm: &str) -> String {
    format!(
        "\
schema_version: 2
domains:
  claude: {{ provider: claude, accounts: [claude-a, claude-b] }}
  codex: {{ provider: codex, accounts: [codex-b] }}
  cursor: {{ provider: cursor, accounts: [cursor] }}
models:
  opus-5.5: {{ domain: claude, id: claude-opus-5-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: false }}
  opus-5: {{ domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }}
  sol: {{ domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }}
  grok-4.6: {{ domain: cursor, id: grok-4.6, vendor: xai, efforts: [high], vision: true, calibrated: true }}
chains:
  claude-first:
    - [opus-5@xhigh]
    - [sol@xhigh]
  codex-first:
    - [sol@xhigh]
    - [opus-5.5@xhigh, opus-5@xhigh]
  review:
    - [grok-4.6@high]
    - [sol@xhigh]
bindings:
  {TEAM}: claude-first
  {COMMITTEE}: review
  {ADVISOR}: codex-first
  {lsa}: codex-first
  {tpm}: claude-first
rules:
  calibration_required: [{lsa}]
"
    )
}

fn refused(result: Result<FleetSnapshot, FleetError>) -> &'static str {
    match result {
        Err(FleetError::Invalid { rule }) => rule,
        other => panic!("expected a rule refusal, got {other:?}"),
    }
}

fn accounts(resolution: &FleetResolution) -> Vec<(&str, &str, u16, u16)> {
    resolution
        .routes
        .iter()
        .map(|route| {
            (
                route.rung.provider.0.as_str(),
                route.rung.model.0.as_str(),
                route.step,
                route.sub_step,
            )
        })
        .collect()
}

#[test]
fn the_neutral_example_is_a_schema_2_policy_with_placeholder_accounts() {
    let snapshot =
        FleetSnapshot::parse_policy(NEUTRAL_EXAMPLE).expect("the neutral example is valid");
    assert_eq!(snapshot.schema_version(), 2);
    assert!(NEUTRAL_EXAMPLE.contains("leadership/"));
    for alias in ["opencode-deepseek", "opencode-meta"] {
        assert!(
            NEUTRAL_EXAMPLE.contains(alias),
            "the neutral example names {alias}"
        );
    }
    for owner_alias in [
        concat!("claude", "-work"),
        concat!("claude", "-personal"),
        concat!("codex", "-work"),
        concat!("codex", "-personal"),
    ] {
        assert!(
            !NEUTRAL_EXAMPLE.contains(owner_alias),
            "the neutral example must not name {owner_alias}"
        );
    }
    for key in [
        "team/01936f5a-0000-7000-8000-000000000001/implement",
        "committee/01991c00-0000-7000-8000-000000000001/reviewer-a",
        "advisor/01a02d00-0000-7000-8000-00000000ad01",
    ] {
        assert!(
            snapshot.routes_for(key).is_some(),
            "the neutral example binds {key}"
        );
    }
}

#[test]
fn a_v1_document_reads_the_same_through_both_entry_points() {
    let fleet = FleetSnapshot::parse(EXAMPLE).expect("the fleet reader accepts the example");
    let policy = FleetSnapshot::parse_policy(EXAMPLE).expect("the policy reader accepts it too");
    assert_eq!(fleet.hash(), policy.hash());
    assert_eq!(policy.schema_version(), 1);
    for key in [TEAM, COMMITTEE, ADVISOR] {
        assert_eq!(fleet.resolve(key), policy.resolve(key), "{key}");
        assert!(policy.resolve(key).is_some(), "{key} is bound");
    }
}

#[test]
fn the_tickets_basic_team_resolves_both_slots() {
    let snapshot = FleetSnapshot::parse(EXAMPLE).expect("the fleet reader accepts the example");
    let mut first_vendors = Vec::new();
    for (slot, chain) in [
        ("implement", "open-first-build"),
        ("verify", "open-first-verify"),
    ] {
        let key = format!("{TICKETS_BASIC}/{slot}");
        let resolution = snapshot.resolve(&key).expect("the seat is bound");
        assert_eq!(resolution.provenance.binding_key, key);
        assert_eq!(resolution.provenance.chain, chain);
        assert!(!resolution.routes.is_empty(), "{key} resolves to a route");
        let first = resolution.routes.first().expect("a resolved route");
        first_vendors.push(first.vendor.clone());
    }
    assert_eq!(first_vendors.len(), 2);
    assert_ne!(
        first_vendors[0], first_vendors[1],
        "the Tickets basic slots resolve their first routes to different vendors"
    );
    let verify = format!("{TICKETS_BASIC}/verify");
    let implement = format!("{TICKETS_BASIC}/implement");
    assert_eq!(snapshot.independent_of(&verify), Some(implement.as_str()));
}

#[test]
fn a_v1_document_gains_no_successor_key_through_the_policy_reader() {
    let seats = leadership_seats();
    let revision = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&revision, &seats[1]);
    for spelling in [
        format!("core/{}", "01936f5a-0000-7000-8000-000000000101/scope"),
        lsa.as_str().to_owned(),
    ] {
        let yaml = EXAMPLE.replacen(
            "  team/01936f5a-0000-7000-8000-000000000101/scope:",
            &format!("  {spelling}:"),
            1,
        );
        assert_eq!(refused(FleetSnapshot::parse(&yaml)), V23, "{spelling}");
        assert_eq!(
            refused(FleetSnapshot::parse_policy(&yaml)),
            V23,
            "{spelling}"
        );
    }
}

#[test]
fn the_fleet_reader_does_not_read_the_successor() {
    let seats = leadership_seats();
    let revision = revision(SpecVersion::FIRST, &seats);
    let yaml = policy(
        key(&revision, &seats[1]).as_str(),
        key(&revision, &seats[0]).as_str(),
    );
    assert_eq!(refused(FleetSnapshot::parse(&yaml)), V01);
    assert_eq!(
        FleetSnapshot::parse_policy(&yaml)
            .expect("the policy reader accepts it")
            .schema_version(),
        2
    );
}

#[test]
fn the_policy_reader_refuses_other_schema_versions() {
    for version in ["0", "3", "10"] {
        let yaml = EXAMPLE.replacen(
            "schema_version: 1",
            &format!("schema_version: {version}"),
            1,
        );
        assert_eq!(
            refused(FleetSnapshot::parse_policy(&yaml)),
            V31,
            "{version}"
        );
    }
    assert!(matches!(
        FleetSnapshot::parse_policy("schema_version: [2"),
        Err(FleetError::PolicyDocument)
    ));
}

#[test]
fn every_leadership_spelling_other_than_the_pinned_revision_is_refused() {
    let hash = ContentHash::of(b"roster");
    let upper = hash.as_str().to_ascii_uppercase();
    let short = &hash.as_str()[..63];
    for spelling in [
        "leadership/lsa".to_owned(),
        "leadership/tpm".to_owned(),
        "leadership/LSA".to_owned(),
        "core/lsa".to_owned(),
        "core/LSA".to_owned(),
        format!("leadership/{upper}/lsa"),
        format!("leadership/{short}/lsa"),
        format!("leadership/{hash}/LSA"),
        format!("leadership/{hash}/lsa/extra"),
        format!("leadership/{hash}/"),
        "leadership//lsa".to_owned(),
        "leadership/project-1/lsa".to_owned(),
    ] {
        let yaml = policy(&spelling, &format!("leadership/{hash}/tpm"));
        assert_eq!(
            refused(FleetSnapshot::parse_policy(&yaml)),
            V32,
            "{spelling}"
        );
    }
}

#[test]
fn the_successor_adds_no_section_or_field() {
    let seats = leadership_seats();
    let revision = revision(SpecVersion::FIRST, &seats);
    let yaml = policy(
        key(&revision, &seats[1]).as_str(),
        key(&revision, &seats[0]).as_str(),
    );
    for extended in [
        yaml.replacen(
            "schema_version: 2",
            "schema_version: 2\noperator_exceptions: []",
            1,
        ),
        yaml.replacen("rules:", "rules:\n  operator_exception: [cursor]", 1),
        yaml.replacen(
            "calibrated: true }",
            "calibrated: true, operator_accepted: true }",
            1,
        ),
        yaml.replacen(
            "accounts: [cursor] }",
            "accounts: [cursor], exception: true }",
            1,
        ),
    ] {
        assert!(
            matches!(
                FleetSnapshot::parse_policy(&extended),
                Err(FleetError::PolicyDocument)
            ),
            "{extended}"
        );
    }
}

#[test]
fn a_leadership_key_names_the_complete_pinned_revision() {
    let seats = leadership_seats();
    let first = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&first, &seats[1]);
    assert_eq!(lsa.as_str(), format!("leadership/{}/lsa", first.hash()));
    assert_eq!(lsa.core_team_revision_hash(), first.hash());
    assert_eq!(lsa.core_team_version(), SpecVersion::FIRST);
    assert_eq!(lsa.role_slot_id().as_str(), "lsa");

    // Version, catalog hash and seat order are all part of the identity: the
    // same slot in a different revision is a different key.
    let next = revision(SpecVersion::FIRST.next().expect("next"), &seats);
    let reordered = revision(SpecVersion::FIRST, &[seats[1].clone(), seats[0].clone()]);
    assert_ne!(key(&next, &seats[1]), lsa);
    assert_ne!(key(&reordered, &seats[1]), lsa);
}

#[test]
fn a_leadership_seat_must_occur_exactly_once() {
    let seats = leadership_seats();
    let without_lsa = revision(SpecVersion::FIRST, &seats[..1]);
    let twice = revision(
        SpecVersion::FIRST,
        &[seats[0].clone(), seats[1].clone(), seats[1].clone()],
    );
    for document in [&without_lsa, &twice] {
        assert!(matches!(
            LeadershipKey::for_pinned_seat(document, &seats[1].role_slot_id, &seats[1].role),
            Err(FleetError::Invalid { rule }) if rule == L02
        ));
    }
}

#[test]
fn a_leadership_seat_must_carry_its_frozen_role() {
    let seats = leadership_seats();
    let document = revision(SpecVersion::FIRST, &seats);
    let mut relabelled = seats[1].role.clone();
    relabelled.standard_title = ExternalName::parse("Architect").expect("title");
    let mut other_catalog = seats[1].role.clone();
    other_catalog.catalog_id = RoleCatalogId::generate();
    for role in [&relabelled, &other_catalog, &seats[0].role] {
        assert!(matches!(
            LeadershipKey::for_pinned_seat(&document, &seats[1].role_slot_id, role),
            Err(FleetError::Invalid { rule }) if rule == L03
        ));
    }
}

#[test]
fn a_document_that_is_not_a_core_team_revision_builds_no_key() {
    #[derive(Serialize)]
    struct NotARoster {
        schema_version: SchemaVersion,
        value: &'static str,
    }
    let seats = leadership_seats();
    let document = CanonicalDocument::from_serializable(&NotARoster {
        schema_version: SCHEMA_VERSION,
        value: "lsa",
    })
    .expect("canonical");
    assert!(matches!(
        LeadershipKey::for_pinned_seat(&document, &seats[1].role_slot_id, &seats[1].role),
        Err(FleetError::Invalid { rule }) if rule == L01
    ));
}

#[test]
fn one_policy_resolves_leadership_delivery_and_consultation_with_provenance() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let (tpm, lsa) = (key(&roster, &seats[0]), key(&roster, &seats[1]));
    let snapshot =
        FleetSnapshot::parse_policy(&policy(lsa.as_str(), tpm.as_str())).expect("valid policy");

    let lsa_resolution = snapshot.resolve_leadership(&lsa).expect("LSA is bound");
    let tpm_resolution = snapshot.resolve_leadership(&tpm).expect("TPM is bound");
    let team = snapshot.resolve(TEAM).expect("delivery seat is bound");
    let committee = snapshot.resolve(COMMITTEE).expect("reviewer is bound");
    let advisor = snapshot.resolve(ADVISOR).expect("advisor is bound");

    for (resolution, binding_key, chain) in [
        (&lsa_resolution, lsa.as_str(), "codex-first"),
        (&tpm_resolution, tpm.as_str(), "claude-first"),
        (&team, TEAM, "claude-first"),
        (&committee, COMMITTEE, "review"),
        (&advisor, ADVISOR, "codex-first"),
    ] {
        assert_eq!(
            resolution.provenance,
            FleetProvenance {
                policy_hash: snapshot.hash().clone(),
                schema_version: 2,
                binding_key: binding_key.to_owned(),
                chain: chain.to_owned(),
            }
        );
    }
    // The LSA and the Advisor share one chain, and only the LSA key is
    // calibration-scoped: the uncalibrated Opus 5.5 drops out of the LSA's
    // routes alone, so rules apply to a leadership key as to any other key.
    assert_eq!(
        accounts(&advisor),
        [
            ("codex-b", "gpt-5.6-sol", 1, 1),
            ("claude-a", "claude-opus-5-5", 2, 1),
            ("claude-b", "claude-opus-5-5", 2, 2),
            ("claude-a", "claude-opus-5", 2, 3),
            ("claude-b", "claude-opus-5", 2, 4),
        ]
    );
    assert_eq!(
        accounts(&lsa_resolution),
        [
            ("codex-b", "gpt-5.6-sol", 1, 1),
            ("claude-a", "claude-opus-5", 2, 1),
            ("claude-b", "claude-opus-5", 2, 2),
        ]
    );
    assert_eq!(
        accounts(&tpm_resolution),
        [
            ("claude-a", "claude-opus-5", 1, 1),
            ("claude-b", "claude-opus-5", 1, 2),
            ("codex-b", "gpt-5.6-sol", 2, 1),
        ]
    );
    assert_eq!(accounts(&team), accounts(&tpm_resolution));
    assert_eq!(
        accounts(&committee),
        [
            ("cursor", "grok-4.6", 1, 1),
            ("codex-b", "gpt-5.6-sol", 2, 1)
        ]
    );
    assert_eq!(
        committee.routes[0].rung.effort,
        Some(EffortLevel::High),
        "effort is parsed by the one vocabulary"
    );
}

#[test]
fn a_leadership_binding_is_never_resolved_from_text() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let (tpm, lsa) = (key(&roster, &seats[0]), key(&roster, &seats[1]));
    let snapshot =
        FleetSnapshot::parse_policy(&policy(lsa.as_str(), tpm.as_str())).expect("valid policy");
    assert!(snapshot.resolve_leadership(&lsa).is_some());
    for text in [lsa.as_str(), "leadership/lsa", "core/lsa"] {
        assert!(snapshot.resolve(text).is_none(), "{text}");
        assert!(snapshot.routes_for(text).is_none(), "{text}");
    }
}

#[test]
fn equal_policy_bytes_resolve_identically() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let (tpm, lsa) = (key(&roster, &seats[0]), key(&roster, &seats[1]));
    let yaml = policy(lsa.as_str(), tpm.as_str());
    let one = FleetSnapshot::parse_policy(&yaml).expect("valid policy");
    let two = FleetSnapshot::parse_policy(&yaml).expect("valid policy");
    assert_eq!(one.hash(), two.hash());
    assert_eq!(one.raw(), two.raw());
    assert_eq!(one.resolve_leadership(&lsa), two.resolve_leadership(&lsa));
    for key in [TEAM, COMMITTEE, ADVISOR] {
        assert_eq!(one.resolve(key), two.resolve(key), "{key}");
    }
}

#[test]
fn every_successor_rule_string_is_stable() {
    assert_eq!(V31, "schema_version must be 1 or 2");
    assert_eq!(
        V32,
        "a binding key must be team/<id>/<slot>, committee/<id>/<slot>, advisor/<id> or leadership/<core-team-revision-hash>/<role-slot-id>"
    );
    assert_eq!(
        L01,
        "a leadership key needs the canonical document of a complete Core Team revision"
    );
    assert_eq!(
        L02,
        "a leadership seat must occur exactly once in its pinned Core Team revision"
    );
    assert_eq!(
        L03,
        "a leadership seat's role must match the frozen role snapshot of its slot"
    );
}

#[test]
fn a_requested_route_is_admitted_only_as_the_chain_offers_it() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let (tpm, lsa) = (key(&roster, &seats[0]), key(&roster, &seats[1]));
    let snapshot =
        FleetSnapshot::parse_policy(&policy(lsa.as_str(), tpm.as_str())).expect("valid policy");
    let resolution = snapshot.resolve_leadership(&lsa).expect("LSA is bound");
    let rung = |provider: &str, model: &str, effort: Option<EffortLevel>| ModelRung {
        provider: ProviderRef(provider.to_owned()),
        model: ModelRef(model.to_owned()),
        effort,
    };
    let offered = resolution
        .route_for(&rung("claude-b", "claude-opus-5", Some(EffortLevel::Xhigh)))
        .expect("step 2 offers Opus 5 on the work login");
    assert_eq!((offered.step, offered.sub_step), (2, 2));
    for refused in [
        // The chain's own model on an effort it does not name.
        rung("claude-b", "claude-opus-5", Some(EffortLevel::High)),
        // A model the chain lists but the LSA's calibration rule removed.
        rung("claude-b", "claude-opus-5-5", Some(EffortLevel::Xhigh)),
        // A listed model on an account the domain does not declare.
        rung("claude", "claude-opus-5", Some(EffortLevel::Xhigh)),
        // A route no chain binds to this seat.
        rung("cursor", "grok-4.6", Some(EffortLevel::High)),
    ] {
        assert!(resolution.route_for(&refused).is_none(), "{refused:?}");
    }
}

#[test]
fn a_runtime_family_route_is_authorized_only_by_selected_fleet_data() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let (tpm, lsa) = (key(&roster, &seats[0]), key(&roster, &seats[1]));
    let snapshot =
        FleetSnapshot::parse_policy(&policy(lsa.as_str(), tpm.as_str())).expect("valid policy");
    let rung = |provider: &str, model: &str, effort: EffortLevel| ModelRung {
        provider: ProviderRef(provider.to_owned()),
        model: ModelRef(model.to_owned()),
        effort: Some(effort),
    };

    let family = rung("codex", "gpt-5.6-sol", EffortLevel::Xhigh);
    assert!(snapshot.lists_family_route(&family));
    assert!(
        !snapshot.lists(&family),
        "a family-level runtime route is not an account-level placement route"
    );
    assert!(!snapshot.lists_family_route(&rung("claude", "gpt-5.6-sol", EffortLevel::Xhigh,)));
    assert!(!snapshot.lists_family_route(&rung("codex", "gpt-5.6-sol", EffortLevel::High,)));
    assert!(!snapshot.lists_family_route(&rung("codex", "unlisted-model", EffortLevel::Xhigh,)));
}

/// ASMA-8433: a characterization guard for the fleet gate the host-local pool
/// edit depends on — no `kontor-fleet` production change is involved. A host
/// that lists the ZeroSub pool's plain `claude` account first admits the
/// launch receipt that names it; the same receipt is refused on the unamended
/// policy, which is the non-opted-in host.
#[test]
fn a_fleet_that_lists_the_pool_provider_first_admits_its_route() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let (tpm, lsa) = (key(&roster, &seats[0]), key(&roster, &seats[1]));
    let yaml = policy(lsa.as_str(), tpm.as_str()).replace(
        "claude: { provider: claude, accounts: [claude-a, claude-b] }",
        "claude: { provider: claude, accounts: [claude, claude-b, claude-a] }",
    );
    let snapshot = FleetSnapshot::parse_policy(&yaml).expect("valid pool policy");
    let resolution = snapshot.resolve(TEAM).expect("TEAM is bound");
    let rung = |provider: &str, model: &str, effort: Option<EffortLevel>| ModelRung {
        provider: ProviderRef(provider.to_owned()),
        model: ModelRef(model.to_owned()),
        effort,
    };
    let pooled = resolution
        .route_for(&rung("claude", "claude-opus-5", Some(EffortLevel::Xhigh)))
        .expect("the pool route the launch receipt names");
    assert_eq!((pooled.step, pooled.sub_step), (1, 1));
    assert_eq!(
        accounts(&resolution)[0],
        ("claude", "claude-opus-5", 1, 1),
        "the pool comes first"
    );
    assert_eq!(
        resolution
            .select(&Eligibility::default())
            .selected
            .expect("the pool is eligible")
            .rung
            .provider
            .0,
        "claude"
    );

    // The same receipt is refused on the unamended policy, which is the
    // non-opted-in host: `claude` is not an account of its Claude domain.
    let unamended =
        FleetSnapshot::parse_policy(&policy(lsa.as_str(), tpm.as_str())).expect("valid policy");
    assert!(
        unamended
            .resolve(TEAM)
            .expect("TEAM is bound")
            .route_for(&rung("claude", "claude-opus-5", Some(EffortLevel::Xhigh)))
            .is_none(),
        "the non-opted-in host must keep refusing the pool route"
    );
}

/// A policy with one route of every exclusion kind, for selection tests.
fn selection_policy(lsa: &str) -> String {
    format!(
        "\
schema_version: 2
domains:
  claude: {{ provider: claude, accounts: [claude-a, claude-b] }}
  codex: {{ provider: codex, accounts: [codex-b, codex-a] }}
  cursor: {{ provider: cursor, accounts: [cursor] }}
unavailable:
  domains: [cursor]
  accounts: [codex-a]
models:
  opus-5.5: {{ domain: claude, id: claude-opus-5-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: false }}
  opus-5: {{ domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }}
  sol: {{ domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }}
  grok-4.6: {{ domain: cursor, id: grok-4.6, vendor: xai, efforts: [high], vision: true, calibrated: true }}
chains:
  lead:
    - [opus-5.5@xhigh, opus-5@xhigh]
    - [sol@xhigh]
    - [grok-4.6@high]
bindings:
  {lsa}: lead
  {TEAM}: lead
  {ADVISOR}: lead
rules:
  calibration_required: [{lsa}]
"
    )
}

/// Provider, model, step and sub-step of one route.
type Position<'a> = (&'a str, &'a str, u16, u16);

/// Step, model, account and reason of one policy exclusion.
type Removed<'a> = (u16, &'a str, Option<&'a str>, ExclusionReason);

fn route_of(route: &FleetRoute) -> Position<'_> {
    (
        route.rung.provider.0.as_str(),
        route.rung.model.0.as_str(),
        route.step,
        route.sub_step,
    )
}

#[test]
fn the_policy_explains_every_route_it_removed() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&roster, &seats[1]);
    let snapshot = FleetSnapshot::parse_policy(&selection_policy(lsa.as_str())).expect("valid");
    let resolution = snapshot.resolve_leadership(&lsa).expect("bound");
    let excluded: Vec<Removed<'_>> = resolution
        .excluded
        .iter()
        .map(|exclusion| {
            (
                exclusion.step,
                exclusion.model.as_str(),
                exclusion.account.as_deref(),
                exclusion.reason,
            )
        })
        .collect();
    assert_eq!(
        excluded,
        [
            (1, "claude-opus-5-5", None, ExclusionReason::NotCalibrated),
            (
                2,
                "gpt-5.6-sol",
                Some("codex-a"),
                ExclusionReason::UnavailableAccount
            ),
            (3, "grok-4.6", None, ExclusionReason::UnavailableDomain),
        ]
    );
    // The same chain on an unscoped key keeps the uncalibrated model.
    let team = snapshot.resolve(TEAM).expect("bound");
    assert!(
        team.excluded
            .iter()
            .all(|exclusion| exclusion.reason != ExclusionReason::NotCalibrated)
    );
    assert_eq!(
        route_of(&team.routes[0]),
        ("claude-a", "claude-opus-5-5", 1, 1)
    );
}

#[test]
fn a_policy_chooses_the_first_eligible_route_and_says_why_it_passed_the_rest() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&roster, &seats[1]);
    let snapshot = FleetSnapshot::parse_policy(&selection_policy(lsa.as_str())).expect("valid");
    let resolution = snapshot.resolve_leadership(&lsa).expect("bound");

    let open = resolution.select(&Eligibility::default());
    assert_eq!(
        open.selected.as_ref().map(route_of),
        Some(("claude-a", "claude-opus-5", 1, 1)),
        "with nothing unavailable the chain's first route is the choice"
    );
    assert_eq!(open.provenance, resolution.provenance);
    assert_eq!(open.excluded_by_policy, resolution.excluded);

    let eligibility = Eligibility {
        unavailable_accounts: BTreeSet::from(["claude-a".to_owned()]),
        excluded_vendors: BTreeSet::new(),
    };
    let degraded = resolution.select(&eligibility);
    assert_eq!(
        degraded.selected.as_ref().map(route_of),
        Some(("claude-b", "claude-opus-5", 1, 2)),
        "the next account of the same step before the next step"
    );
    assert_eq!(degraded.eligibility, eligibility);
    let verdicts: Vec<(Position<'_>, Option<ExclusionReason>)> = degraded
        .considered
        .iter()
        .map(|considered| (route_of(&considered.route), considered.excluded))
        .collect();
    assert_eq!(
        verdicts,
        [
            (
                ("claude-a", "claude-opus-5", 1, 1),
                Some(ExclusionReason::AccountUnavailableNow)
            ),
            (("claude-b", "claude-opus-5", 1, 2), None),
            (("codex-b", "gpt-5.6-sol", 2, 1), None),
        ]
    );

    let independent = resolution.select(&Eligibility {
        unavailable_accounts: BTreeSet::new(),
        excluded_vendors: BTreeSet::from(["anthropic".to_owned()]),
    });
    assert_eq!(
        independent.selected.as_ref().map(route_of),
        Some(("codex-b", "gpt-5.6-sol", 2, 1)),
        "a seat that must avoid a vendor descends past it"
    );
}

#[test]
fn an_eligibility_that_admits_nothing_is_the_defined_block() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&roster, &seats[1]);
    let snapshot = FleetSnapshot::parse_policy(&selection_policy(lsa.as_str())).expect("valid");
    let resolution = snapshot.resolve_leadership(&lsa).expect("bound");
    let blocked = resolution.select(&Eligibility {
        unavailable_accounts: BTreeSet::from(["codex-b".to_owned()]),
        excluded_vendors: BTreeSet::from(["anthropic".to_owned()]),
    });
    assert!(blocked.selected.is_none(), "no fallback to any other route");
    assert!(
        blocked
            .considered
            .iter()
            .all(|considered| considered.excluded.is_some()),
        "every passed route says why"
    );
    assert_eq!(blocked.considered.len(), resolution.routes.len());
}

fn health_at() -> Timestamp {
    "2026-10-25T09:00:00Z".parse().expect("timestamp")
}

/// One `default`-mode observation of an xhigh route, `seconds` before
/// [`health_at`]; negative is after it.
fn observed(account: &str, model: &str, state: RouteHealthState, seconds: i64) -> RouteObservation {
    RouteObservation {
        account: account.to_owned(),
        model: model.to_owned(),
        effort: Some(EffortLevel::Xhigh),
        mode: Some("default".to_owned()),
        state,
        observed_at: health_at()
            .checked_sub(SignedDuration::from_secs(seconds))
            .expect("in range"),
        revision: format!("{account}@{seconds}"),
    }
}

fn health(observations: Vec<RouteObservation>) -> RouteHealth {
    RouteHealth {
        as_of: health_at(),
        max_age_seconds: 60,
        mode: Some("default".to_owned()),
        observations,
    }
}

fn health_verdicts(selection: &FleetSelection) -> Vec<Option<ExclusionReason>> {
    selection
        .considered
        .iter()
        .map(|considered| considered.excluded)
        .collect()
}

#[test]
fn stated_route_health_admits_only_one_fresh_positive_observation() {
    use ExclusionReason::{
        AccountUnavailableNow, RouteHealthStale, RouteHealthUnknown, RouteUnavailableNow,
        RouteUnobserved,
    };
    use RouteHealthState::{Available, Unavailable, Unknown};
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&roster, &seats[1]);
    let snapshot = FleetSnapshot::parse_policy(&selection_policy(lsa.as_str())).expect("valid");
    let resolution = snapshot.resolve_leadership(&lsa).expect("bound");
    let open = Eligibility::default();

    // An empty exclusion set and no observation are not availability.
    let unobserved = resolution.select_observed(&open, Some(&health(Vec::new())));
    assert!(unobserved.selected.is_none());
    assert!(unobserved.selected_validity.is_none());
    assert_eq!(health_verdicts(&unobserved), [Some(RouteUnobserved); 3]);

    // Unknown and stale pass a route over; the first fresh positive one wins.
    let walked = resolution.select_observed(
        &open,
        Some(&health(vec![
            observed("claude-a", "claude-opus-5", Unknown, 5),
            observed("claude-b", "claude-opus-5", Available, 61),
            observed("codex-b", "gpt-5.6-sol", Available, 60),
        ])),
    );
    assert_eq!(
        walked.selected.as_ref().map(route_of),
        Some(("codex-b", "gpt-5.6-sol", 2, 1))
    );
    assert_eq!(
        health_verdicts(&walked),
        [Some(RouteHealthUnknown), Some(RouteHealthStale), None]
    );

    assert_eq!(
        walked.selected_validity.as_ref().unwrap().valid_until,
        health_at()
    );
    assert_eq!(
        walked.selected_validity.as_ref().unwrap().observed_at,
        health_at()
            .checked_sub(SignedDuration::from_secs(60))
            .unwrap()
    );

    // Unavailable, dated after the selection, and contradicting observations.
    let refused = resolution.select_observed(
        &open,
        Some(&health(vec![
            observed("claude-a", "claude-opus-5", Unavailable, 1),
            observed("claude-b", "claude-opus-5", Available, -1),
            observed("codex-b", "gpt-5.6-sol", Available, 1),
            observed("codex-b", "gpt-5.6-sol", Unavailable, 2),
        ])),
    );
    assert!(refused.selected.is_none());
    assert_eq!(
        health_verdicts(&refused),
        [
            Some(RouteUnavailableNow),
            Some(RouteHealthUnknown),
            Some(RouteHealthUnknown)
        ]
    );

    // An observation of another mode or effort is not this route's.
    let mut other_mode = observed("claude-a", "claude-opus-5", Available, 1);
    other_mode.mode = Some("bypassPermissions".to_owned());
    let mut other_effort = observed("claude-b", "claude-opus-5", Available, 1);
    other_effort.effort = Some(EffortLevel::High);
    let elsewhere =
        resolution.select_observed(&open, Some(&health(vec![other_mode, other_effort])));
    assert_eq!(health_verdicts(&elsewhere), [Some(RouteUnobserved); 3]);

    // A stated exclusion still wins, and both inputs are echoed.
    let eligibility = Eligibility {
        unavailable_accounts: BTreeSet::from(["claude-a".to_owned()]),
        excluded_vendors: BTreeSet::new(),
    };
    let stated = health(vec![
        observed("claude-a", "claude-opus-5", Available, 1),
        observed("claude-b", "claude-opus-5", Available, 1),
    ]);
    let chosen = resolution.select_observed(&eligibility, Some(&stated));
    assert_eq!(
        chosen.selected.as_ref().map(route_of),
        Some(("claude-b", "claude-opus-5", 1, 2))
    );
    assert_eq!(health_verdicts(&chosen)[0], Some(AccountUnavailableNow));
    assert_eq!(chosen.eligibility, eligibility);
    assert_eq!(chosen.route_health, Some(stated));
    assert_eq!(
        chosen.selected_validity.as_ref().unwrap().valid_until,
        health_at()
            .checked_add(SignedDuration::from_secs(59))
            .unwrap()
    );

    // Without stated health nothing changes, and none is echoed.
    assert_eq!(
        resolution.select_observed(&open, None),
        resolution.select(&open)
    );
    assert!(resolution.select(&open).route_health.is_none());
    assert!(resolution.select(&open).selected_validity.is_none());
}

#[test]
fn route_health_refuses_fields_it_does_not_declare() {
    let accepted: RouteHealth = serde_yaml_ng::from_str(
        r#"{"as_of": "2026-10-25T09:00:00Z", "max_age_seconds": 60, "observations": [
            {"account": "codex-b", "model": "gpt-5.6-sol", "effort": "xhigh", "state": "available",
             "observed_at": "2026-10-25T08:59:30Z", "revision": "r1"}]}"#,
    )
    .expect("a declared document");
    assert_eq!(accepted.observations[0].effort, Some(EffortLevel::Xhigh));
    assert!(accepted.mode.is_none());
    for refused in [
        r#"{"as_of": "2026-10-25T09:00:00Z", "max_age_seconds": 60, "observations": [], "policy": {}}"#,
        r#"{"as_of": "2026-10-25T09:00:00Z", "max_age_seconds": 60, "observations": [
            {"account": "a", "model": "m", "state": "available", "observed_at": "2026-10-25T09:00:00Z",
             "revision": "r", "quota": 1}]}"#,
        r#"{"as_of": "2026-10-25T09:00:00Z", "max_age_seconds": 60, "observations": [
            {"account": "a", "model": "m", "state": "ready", "observed_at": "2026-10-25T09:00:00Z", "revision": "r"}]}"#,
    ] {
        assert!(
            serde_yaml_ng::from_str::<RouteHealth>(refused).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn equal_policy_bytes_and_eligibility_choose_identically() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&roster, &seats[1]);
    let yaml = selection_policy(lsa.as_str());
    let eligibility = Eligibility {
        unavailable_accounts: BTreeSet::from(["claude-a".to_owned()]),
        excluded_vendors: BTreeSet::new(),
    };
    let choose = |key: &str| {
        let snapshot = FleetSnapshot::parse_policy(&yaml).expect("valid");
        (
            snapshot
                .resolve_leadership(&lsa)
                .expect("LSA")
                .select(&eligibility),
            snapshot.resolve(key).expect("bound").select(&eligibility),
        )
    };
    for key in [TEAM, ADVISOR] {
        assert_eq!(choose(key), choose(key), "{key}");
    }
}

#[test]
fn only_the_activated_bytes_are_admitted() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    let lsa = key(&roster, &seats[1]);
    let activated = selection_policy(lsa.as_str());
    let hash = ContentHash::of(activated.as_bytes());

    let admitted = FleetSnapshot::activated(&hash, 2, &activated).expect("the activated bytes");
    assert_eq!(admitted.hash(), &hash);

    // An authoring edit, however valid, is not the activated policy.
    let edited = activated.replacen("    - [sol@xhigh]\n", "", 1);
    assert!(
        FleetSnapshot::parse_policy(&edited).is_ok(),
        "the edit is valid"
    );
    for (candidate, schema, rule) in [
        (edited.as_str(), 2, P07),
        (EXAMPLE, 2, P07),
        (activated.as_str(), 1, A09),
    ] {
        assert!(matches!(
            FleetSnapshot::activated(&hash, schema, candidate),
            Err(FleetError::Invalid { rule: refused }) if refused == rule
        ));
    }
    assert!(matches!(
        FleetSnapshot::published(&ContentHash::of(b"schema_version: ["), "schema_version: ["),
        Err(FleetError::PolicyDocument)
    ));
}

#[test]
fn a_published_policy_carries_no_credential_path_or_email() {
    let yaml = |account: &str, prefix: &str, model: &str| {
        format!(
            "schema_version: 2\n\
             domains:\n  codex: {{ provider: codex, accounts: [{account}]{prefix} }}\n\
             models:\n  sol: {{ domain: codex, id: {model}, vendor: openai, efforts: [xhigh] }}\n\
             chains:\n  c:\n    - [sol@xhigh]\n\
             bindings:\n  team/t/s: c\n"
        )
    };
    assert!(FleetSnapshot::parse_policy(&yaml("codex", "", "gpt-5.6-sol")).is_ok());
    for (account, prefix, model) in [
        ("codex-sk-abcdefghijklmnopqrstuvwxyz0123", "", "gpt-5.6-sol"),
        ("codex-operator@example.invalid", "", "gpt-5.6-sol"),
        (
            "codex",
            ", model_prefix: \"/Users/operator/provider-homes/\"",
            "/Users/operator/provider-homes/sol",
        ),
        ("codex", "", "~/.codex/sol"),
        ("codex", "", "ghp_abcdefghijklmnopqrstuvwxyz0123"),
        ("codex", "", "gpt-5.6-sol@work"),
    ] {
        let published = yaml(account, prefix, model);
        assert_eq!(
            refused(FleetSnapshot::parse_policy(&published)),
            V33,
            "{published}"
        );
        // The unmigrated fleet.yml reader keeps its exact v1 checks.
        assert!(
            FleetSnapshot::parse(&published.replacen("schema_version: 2", "schema_version: 1", 1))
                .is_ok(),
            "{published}"
        );
    }
    // No section or field exists to carry a credential in the first place.
    for field in ["token", "credential", "api_key", "provider_home", "quota"] {
        let extended = yaml("codex", &format!(", {field}: x"), "gpt-5.6-sol");
        assert!(matches!(
            FleetSnapshot::parse_policy(&extended),
            Err(FleetError::PolicyDocument)
        ));
    }
}

#[test]
fn an_older_roster_revision_keeps_its_own_leadership_binding() {
    let seats = leadership_seats();
    let first = revision(SpecVersion::FIRST, &seats);
    let second = revision(SpecVersion::FIRST.next().expect("next"), &seats);
    let (old_lsa, new_lsa) = (key(&first, &seats[1]), key(&second, &seats[1]));
    let yaml = format!(
        "schema_version: 2\n\
         domains:\n  codex: {{ provider: codex, accounts: [codex-b] }}\n  claude: {{ provider: claude, accounts: [claude-b] }}\n\
         models:\n  sol: {{ domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh] }}\n  opus: {{ domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh] }}\n\
         chains:\n  old:\n    - [sol@xhigh]\n  new:\n    - [opus@xhigh]\n\
         bindings:\n  {old_lsa}: old\n  {new_lsa}: new\n"
    );
    let snapshot = FleetSnapshot::parse_policy(&yaml).expect("valid");
    let chosen = |key: &LeadershipKey| {
        snapshot
            .resolve_leadership(key)
            .expect("bound")
            .select(&Eligibility::default())
            .selected
            .map(|route| route.rung.provider.0)
    };
    assert_eq!(
        chosen(&old_lsa).as_deref(),
        Some("codex-b"),
        "the pinned epic keeps its route"
    );
    assert_eq!(chosen(&new_lsa).as_deref(), Some("claude-b"));
}

#[test]
fn every_direct_mode_rule_string_is_stable() {
    assert_eq!(
        V33,
        "a fleet policy value must not carry credential material, a filesystem path or an email address"
    );
    assert_eq!(
        P07,
        "a published fleet policy does not hash to its content address"
    );
    assert_eq!(
        A09,
        "the activated fleet policy's schema_version differs from its activation record"
    );
}

#[test]
fn a_verified_roster_and_a_slot_build_the_same_key_as_the_pinned_seat() {
    let seats = leadership_seats();
    let roster = revision(SpecVersion::FIRST, &seats);
    for seat in &seats {
        let from_slot =
            LeadershipKey::for_pinned_slot(&roster, &seat.role_slot_id).expect("a pinned slot");
        assert_eq!(from_slot, key(&roster, seat), "{}", seat.role_slot_id);
    }
    let absent = RoleSlotId::parse("qa").expect("slot");
    assert!(matches!(
        LeadershipKey::for_pinned_slot(&roster, &absent),
        Err(FleetError::Invalid { rule }) if rule == L02
    ));
    let twice = revision(
        SpecVersion::FIRST,
        &[seats[0].clone(), seats[1].clone(), seats[1].clone()],
    );
    assert!(matches!(
        LeadershipKey::for_pinned_slot(&twice, &seats[1].role_slot_id),
        Err(FleetError::Invalid { rule }) if rule == L02
    ));
}

// --- ASMA-8280 G-5: the one joint allocator ---------------------------------

fn candidate(provider: &str, step: u16, vendor: Option<&str>) -> AllocationCandidate {
    AllocationCandidate {
        rung: ModelRung {
            provider: ProviderRef(provider.to_owned()),
            model: ModelRef(format!("{provider}-model")),
            effort: Some(EffortLevel::Xhigh),
        },
        step,
        sub_step: 1,
        vendor: vendor.map(ToOwned::to_owned),
        independence: vendor.map(ToOwned::to_owned),
    }
}

fn slot(id: &str, role: AllocationRole, candidates: Vec<AllocationCandidate>) -> AllocationSlot {
    AllocationSlot {
        slot_id: id.to_owned(),
        role,
        eligibility: Eligibility::default(),
        candidates,
    }
}

fn chosen_providers(allocation: &JointAllocation) -> Vec<String> {
    allocation
        .slots
        .iter()
        .map(|slot| {
            slot.selected
                .as_ref()
                .map_or_else(String::new, |selected| selected.rung.provider.0.clone())
        })
        .collect()
}

#[test]
fn reviewers_take_distinct_vendors_and_the_judge_is_unconstrained() {
    let slots = [
        slot(
            "reviewer-a",
            AllocationRole::Reviewer,
            vec![candidate("codex-b", 1, Some("openai"))],
        ),
        slot(
            "reviewer-b",
            AllocationRole::Reviewer,
            vec![
                candidate("codex-a", 1, Some("openai")),
                candidate("claude-a", 2, Some("anthropic")),
            ],
        ),
        slot(
            "judge",
            AllocationRole::Judge,
            vec![candidate("codex-a", 1, Some("openai"))],
        ),
    ];
    let allocation = allocate(AllocationDiversity::DistinctVendorPerReviewer, &slots);
    assert!(allocation.is_complete());
    assert_eq!(
        chosen_providers(&allocation),
        ["codex-b", "claude-a", "codex-a"]
    );
    assert_eq!(allocation.chosen(), Some(vec![0, 1, 0]));
    // The passed-over candidate names the slot that holds its vendor.
    let passed = &allocation.slots[1].considered[0];
    assert_eq!(passed.excluded, Some(AllocationExclusion::VendorHeld));
    assert_eq!(passed.conflicts_with.as_deref(), Some("reviewer-a"));
    assert_eq!(allocation.slots[1].considered[1].excluded, None);

    // Without a diversity rule the same reviewers may share a vendor.
    let shared = allocate(AllocationDiversity::None, &slots);
    assert_eq!(chosen_providers(&shared), ["codex-b", "codex-a", "codex-a"]);
}

#[test]
fn the_search_backtracks_and_slot_order_breaks_the_tie() {
    // A's first route would leave B without a vendor of its own.
    let a = slot(
        "reviewer-a",
        AllocationRole::Reviewer,
        vec![
            candidate("codex-b", 1, Some("openai")),
            candidate("claude-a", 2, Some("anthropic")),
        ],
    );
    let b = slot(
        "reviewer-b",
        AllocationRole::Reviewer,
        vec![candidate("codex-a", 1, Some("openai"))],
    );
    let allocation = allocate(
        AllocationDiversity::DistinctVendorPerReviewer,
        &[a.clone(), b.clone()],
    );
    assert_eq!(chosen_providers(&allocation), ["claude-a", "codex-a"]);
    assert_eq!(
        allocation.slots[0].considered[0].excluded,
        Some(AllocationExclusion::NoCompleteAllocation)
    );

    // The same slots in the other order: B is decided first.
    let reordered = allocate(AllocationDiversity::DistinctVendorPerReviewer, &[b, a]);
    assert_eq!(chosen_providers(&reordered), ["codex-a", "claude-a"]);
    assert_eq!(
        reordered.slots[1].considered[0].conflicts_with.as_deref(),
        Some("reviewer-b")
    );

    // Deterministic: equal input, equal allocation.
    assert_eq!(
        allocate(
            AllocationDiversity::DistinctVendorPerReviewer,
            &[slot(
                "reviewer-a",
                AllocationRole::Reviewer,
                vec![candidate("codex-b", 1, Some("openai"))]
            ),]
        ),
        allocate(
            AllocationDiversity::DistinctVendorPerReviewer,
            &[slot(
                "reviewer-a",
                AllocationRole::Reviewer,
                vec![candidate("codex-b", 1, Some("openai"))]
            ),]
        )
    );
}

#[test]
fn each_slot_is_judged_by_its_own_eligibility_and_an_unknown_vendor() {
    let mut reviewer = slot(
        "reviewer-a",
        AllocationRole::Reviewer,
        vec![
            candidate("opencode", 1, None),
            candidate("codex-b", 1, Some("openai")),
            candidate("claude-a", 2, Some("anthropic")),
            candidate("claude-b", 2, Some("anthropic")),
        ],
    );
    reviewer.eligibility = Eligibility {
        unavailable_accounts: BTreeSet::from(["claude-a".to_owned()]),
        excluded_vendors: BTreeSet::from(["openai".to_owned()]),
    };
    let judge = slot(
        "judge",
        AllocationRole::Judge,
        vec![candidate("opencode", 1, None)],
    );
    let allocation = allocate(
        AllocationDiversity::DistinctVendorPerReviewer,
        &[reviewer, judge],
    );
    assert_eq!(chosen_providers(&allocation), ["claude-b", "opencode"]);
    let verdicts: Vec<_> = allocation.slots[0]
        .considered
        .iter()
        .map(|considered| considered.excluded)
        .collect();
    assert_eq!(
        verdicts,
        [
            Some(AllocationExclusion::VendorUnknown),
            Some(AllocationExclusion::VendorExcluded),
            Some(AllocationExclusion::AccountUnavailableNow),
            None,
        ]
    );
    assert_eq!(
        allocation.slots[0].eligibility.excluded_vendors,
        BTreeSet::from(["openai".to_owned()]),
        "the receipt carries the exact eligibility"
    );
}

#[test]
fn there_is_no_partial_allocation() {
    // One slot with nothing eligible blocks every slot.
    let mut empty = slot(
        "reviewer-b",
        AllocationRole::Reviewer,
        vec![candidate("claude-a", 1, Some("anthropic"))],
    );
    empty.eligibility.unavailable_accounts = BTreeSet::from(["claude-a".to_owned()]);
    let a = slot(
        "reviewer-a",
        AllocationRole::Reviewer,
        vec![candidate("codex-b", 1, Some("openai"))],
    );
    let blocked = allocate(
        AllocationDiversity::DistinctVendorPerReviewer,
        &[a.clone(), empty],
    );
    assert_eq!(
        blocked.blocked,
        Some(AllocationFailure::NoEligibleCandidate)
    );
    assert!(blocked.slots.iter().all(|slot| slot.selected.is_none()));
    assert_eq!(blocked.chosen(), None);
    assert_eq!(blocked.slots[0].failure, None);
    assert_eq!(
        blocked.slots[1].failure,
        Some(AllocationFailure::NoEligibleCandidate)
    );
    assert_eq!(
        blocked.slots[0].considered[0].excluded,
        Some(AllocationExclusion::NoCompleteAllocation)
    );

    // Two reviewers with one vendor between them cannot both be seated.
    let b = slot(
        "reviewer-b",
        AllocationRole::Reviewer,
        vec![candidate("codex-a", 1, Some("openai"))],
    );
    let collision = allocate(AllocationDiversity::DistinctVendorPerReviewer, &[a, b]);
    assert_eq!(
        collision.blocked,
        Some(AllocationFailure::NoDistinctReviewerVendors)
    );
    assert!(collision.slots.iter().all(|slot| slot.selected.is_none()
        && slot.failure == Some(AllocationFailure::NoDistinctReviewerVendors)));
    let receipt = serde_yaml_ng::to_string(&collision).expect("the receipt serializes");
    assert!(
        receipt.contains("blocked: no_distinct_reviewer_vendors"),
        "{receipt}"
    );
    assert!(
        receipt.contains("diversity: distinct_vendor_per_reviewer"),
        "{receipt}"
    );
}

// --- ASMA-8280: the formal Independent Review's one-Claude cap ---------------

fn formal() -> AllocationConstraints {
    committee_constraints(
        INDEPENDENT_REVIEW_TEMPLATE_ID,
        ["reviewer-a", "reviewer-b", "judge"],
    )
}

#[test]
fn a_formal_route_must_name_both_parts_of_its_position() {
    let mut slots = shaped_committee();
    slots[2].candidates[0] = candidate("zero-step", 0, Some("deepseek"));
    slots[2].candidates[1] = candidate("zero-sub-step", 1, Some("deepseek"));
    slots[2].candidates[1].sub_step = 0;
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    let allocation = formal().allocate_with_positions(diversity, &slots, |slot, index| {
        (slot == 2 && index < 2).then_some(Ok(()))
    });
    let judge = &allocation.slots[2];
    assert_eq!(
        judge.considered[0].excluded,
        Some(AllocationExclusion::RungUnknown)
    );
    assert_eq!(
        judge.considered[1].excluded,
        Some(AllocationExclusion::RungUnknown)
    );
    assert_eq!(judge.selected_index, Some(2));
    assert_eq!(allocate(diversity, &slots).slots[2].selected_index, Some(0));
}

#[test]
fn formal_funding_hold_cannot_be_overridden_by_an_occurrence_claim() {
    let mut slots = shaped_committee();
    slots[2].candidates.truncate(3);
    let candidate = &mut slots[2].candidates[2];
    candidate.rung.model.0 = "OpEnRoUtEr/vendor/model".into();
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    for (model, reason) in [
        (
            "OpEnRoUtEr/vendor/model",
            AllocationExclusion::PaidOpenRouter,
        ),
        (
            "OPENROUTER/vendor/model:FREE",
            AllocationExclusion::PaidOpenRouter,
        ),
        (
            "OpenRouter/vendor/model:free",
            AllocationExclusion::ExhaustionUnproven,
        ),
    ] {
        slots[2].candidates[2].rung.model.0 = model.into();
        let allocation = formal().allocate_with_positions(diversity, &slots, |_, _| Some(Ok(())));
        assert!(allocation.chosen().is_none());
        assert_eq!(allocation.slots[2].considered[2].excluded, Some(reason));
        assert!(allocate(diversity, &slots).is_complete());
    }
    slots[2].candidates[2].rung.model.0 = "ordinary/vendor/model:free".into();
    assert!(allocate_constrained(diversity, &slots, &formal()).is_complete());
}
fn anthropic_seats(allocation: &JointAllocation) -> usize {
    allocation
        .slots
        .iter()
        .filter(|slot| {
            slot.selected
                .as_ref()
                .and_then(|selected| selected.vendor.as_deref())
                == Some("anthropic")
        })
        .count()
}

/// The shape the 95037ece policy gives the formal Committee: Sol for reviewer
/// A, Opus for reviewer B, and a judge chain of Opus, then Sol, then Grok.
fn shaped_committee() -> Vec<AllocationSlot> {
    vec![
        slot(
            "reviewer-a",
            AllocationRole::Reviewer,
            vec![
                candidate("codex-b", 1, Some("openai")),
                candidate("codex-a", 1, Some("openai")),
            ],
        ),
        slot(
            "reviewer-b",
            AllocationRole::Reviewer,
            vec![
                candidate("claude-b", 1, Some("anthropic")),
                candidate("claude-a", 1, Some("anthropic")),
            ],
        ),
        slot(
            "judge",
            AllocationRole::Judge,
            vec![
                candidate("claude-b", 1, Some("anthropic")),
                candidate("claude-a", 1, Some("anthropic")),
                candidate("codex-b", 2, Some("openai")),
                candidate("codex-a", 2, Some("openai")),
                candidate("cursor", 3, Some("xai")),
            ],
        ),
    ]
}

#[test]
fn the_formal_review_seats_one_claude_and_moves_the_judge_to_rung_two() {
    let slots = shaped_committee();
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    let generic = allocate(diversity, &slots);
    assert_eq!(
        chosen_providers(&generic),
        ["codex-b", "claude-b", "claude-b"]
    );
    assert_eq!(
        anthropic_seats(&generic),
        2,
        "a generic Committee is uncapped"
    );
    assert!(generic.constraints.is_none());

    let allocation = allocate_constrained(diversity, &slots, &formal());
    assert_eq!(
        chosen_providers(&allocation),
        ["codex-b", "claude-b", "codex-b"]
    );
    assert_eq!(anthropic_seats(&allocation), 1);
    let judge = &allocation.slots[2];
    assert_eq!(
        judge.selected.as_ref().map(|selected| selected.step),
        Some(2)
    );
    for passed in &judge.considered[..2] {
        assert_eq!(passed.excluded, Some(AllocationExclusion::VendorCapReached));
        assert_eq!(passed.conflicts_with.as_deref(), Some("reviewer-b"));
    }
    assert_eq!(judge.considered[2].excluded, None);
    assert_eq!(
        judge.considered[4].excluded,
        Some(AllocationExclusion::RungBeyondVerdict)
    );
    // Reviewer diversity binds reviewers only: the judge shares reviewer A's vendor.
    assert_eq!(
        allocation.slots[0]
            .selected
            .as_ref()
            .and_then(|selected| selected.vendor.as_deref()),
        judge
            .selected
            .as_ref()
            .and_then(|selected| selected.vendor.as_deref())
    );
    assert_eq!(allocation.constraints, Some(formal()));
    assert_eq!(
        allocate_constrained(diversity, &slots, &formal()),
        allocation
    );
}

#[test]
fn the_cap_counts_the_judge_and_every_alias_and_blocks_whole() {
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    // Neither Sol account can take the judge: below rung 3 only Claude is left.
    let mut slots = shaped_committee();
    slots[2].eligibility.unavailable_accounts =
        BTreeSet::from(["codex-b".to_owned(), "codex-a".to_owned()]);
    let blocked = allocate_constrained(diversity, &slots, &formal());
    assert_eq!(blocked.blocked, Some(AllocationFailure::VendorCapExceeded));
    assert!(blocked.chosen().is_none());
    for slot in &blocked.slots {
        assert!(slot.selected.is_none(), "{}", slot.slot_id);
        assert_eq!(slot.failure, Some(AllocationFailure::VendorCapExceeded));
        assert!(
            slot.considered
                .iter()
                .all(|passed| passed.excluded.is_some())
        );
    }
    assert_eq!(
        blocked.slots[2].considered[4].excluded,
        Some(AllocationExclusion::RungBeyondVerdict)
    );
    assert_eq!(anthropic_seats(&allocate(diversity, &slots)), 2);

    // Two account aliases are one physical vendor.
    let aliases = vec![
        slot(
            "reviewer-a",
            AllocationRole::Reviewer,
            vec![candidate("codex-b", 1, Some("openai"))],
        ),
        slot(
            "reviewer-b",
            AllocationRole::Reviewer,
            vec![candidate("claude-a", 1, Some("anthropic"))],
        ),
        slot(
            "judge",
            AllocationRole::Judge,
            vec![candidate("claude-b", 1, Some("anthropic"))],
        ),
    ];
    assert_eq!(
        allocate_constrained(diversity, &aliases, &formal()).blocked,
        Some(AllocationFailure::VendorCapExceeded)
    );
    assert!(allocate(diversity, &aliases).is_complete());
}

#[test]
fn the_cap_is_searched_jointly_not_greedily() {
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    // Reviewer A's first route is Claude; taking it would strand the judge,
    // whose only route is Claude too. The search moves reviewer A instead.
    let slots = vec![
        slot(
            "reviewer-a",
            AllocationRole::Reviewer,
            vec![
                candidate("claude-b", 1, Some("anthropic")),
                candidate("codex-b", 1, Some("openai")),
            ],
        ),
        slot(
            "reviewer-b",
            AllocationRole::Reviewer,
            vec![candidate("cursor", 1, Some("xai"))],
        ),
        slot(
            "judge",
            AllocationRole::Judge,
            vec![candidate("claude-a", 1, Some("anthropic"))],
        ),
    ];
    let allocation = allocate_constrained(diversity, &slots, &formal());
    assert_eq!(
        chosen_providers(&allocation),
        ["codex-b", "cursor", "claude-a"]
    );
    assert_eq!(
        allocation.slots[0].considered[0].excluded,
        Some(AllocationExclusion::VendorCapReached)
    );
    assert_eq!(
        allocation.slots[0].considered[0].conflicts_with.as_deref(),
        Some("judge")
    );
}

#[test]
fn an_unknown_maker_cannot_evade_the_cap() {
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    let mut slots = shaped_committee();
    slots[2].candidates = vec![
        candidate("cursor", 1, None),
        candidate("cursor-auto", 1, Some("unknown")),
        candidate("claude-a", 1, Some("anthropic")),
    ];
    let blocked = allocate_constrained(diversity, &slots, &formal());
    assert_eq!(blocked.blocked, Some(AllocationFailure::VendorCapExceeded));
    for unnamed in &blocked.slots[2].considered[..2] {
        assert_eq!(unnamed.excluded, Some(AllocationExclusion::VendorUnknown));
    }
    // A generic judge is never held to a known vendor and takes the first.
    assert_eq!(chosen_providers(&allocate(diversity, &slots))[2], "cursor");
}

#[test]
fn no_governed_slot_is_seated_below_rung_two() {
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    let slots = vec![
        slot(
            "reviewer-a",
            AllocationRole::Reviewer,
            vec![candidate("codex-b", 3, Some("openai"))],
        ),
        slot(
            "reviewer-b",
            AllocationRole::Reviewer,
            vec![candidate("claude-b", 1, Some("anthropic"))],
        ),
        slot(
            "judge",
            AllocationRole::Judge,
            vec![candidate("cursor", 2, Some("xai"))],
        ),
    ];
    let blocked = allocate_constrained(diversity, &slots, &formal());
    assert_eq!(
        blocked.blocked,
        Some(AllocationFailure::NoEligibleCandidate)
    );
    assert_eq!(
        blocked.slots[0].considered[0].excluded,
        Some(AllocationExclusion::RungBeyondVerdict)
    );
    assert_eq!(
        blocked.slots[0].failure,
        Some(AllocationFailure::NoEligibleCandidate)
    );
    assert!(
        allocate(diversity, &slots).is_complete(),
        "a generic Committee keeps every rung"
    );
}

#[test]
fn constraints_hold_only_the_protocols_slots() {
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    let slots = shaped_committee();
    let other = committee_constraints(
        "01991c00-0000-7000-8000-000000000999",
        ["reviewer-a", "reviewer-b", "judge"],
    );
    assert!(other.is_empty());
    assert_eq!(
        allocate_constrained(diversity, &slots, &other),
        allocate(diversity, &slots)
    );
    // Only the judge governed: one governed Claude seat is within the cap.
    let judge_only = committee_constraints(INDEPENDENT_REVIEW_TEMPLATE_ID, ["judge"]);
    assert_eq!(
        chosen_providers(&allocate_constrained(diversity, &slots, &judge_only)),
        ["codex-b", "claude-b", "claude-b"]
    );
}

#[test]
fn only_the_formal_independent_review_binding_names_the_protocol() {
    assert_eq!(
        committee_template_of(COMMITTEE),
        Some(INDEPENDENT_REVIEW_TEMPLATE_ID)
    );
    for key in [
        "committee/01991c00-0000-7000-8000-000000000001",
        "committee//judge",
        "committee/01991c00-0000-7000-8000-000000000001/judge/extra",
        "team/01991c00-0000-7000-8000-000000000001/judge",
        "Committee/01991c00-0000-7000-8000-000000000001/judge",
        "committee/01991c00-0000-7000-8000-0000000000011/judge",
    ] {
        assert_ne!(
            committee_template_of(key),
            Some(INDEPENDENT_REVIEW_TEMPLATE_ID),
            "{key}"
        );
    }
    let constraints = formal();
    assert_eq!(
        constraints.vendor_cap,
        Some(VendorCap {
            vendor: "anthropic".to_owned(),
            max: 1,
        })
    );
    assert_eq!(constraints.max_rung, Some(VERDICT_RUNG_LIMIT));
    assert_eq!(VERDICT_RUNG_LIMIT, 2);
    assert_eq!(
        constraints.slots,
        BTreeSet::from(["reviewer-a", "reviewer-b", "judge"].map(str::to_owned))
    );
}

#[test]
fn a_governed_slot_cannot_take_a_route_whose_rung_is_unstated() {
    let diversity = AllocationDiversity::DistinctVendorPerReviewer;
    let mut slots = shaped_committee();
    // Reviewer B's Opus route states no rung; its second account does.
    slots[1].candidates[0].step = 0;
    let allocation = allocate_constrained(diversity, &slots, &formal());
    assert_eq!(chosen_providers(&allocation)[1], "claude-a");
    assert_eq!(
        allocation.slots[1].considered[0].excluded,
        Some(AllocationExclusion::RungUnknown)
    );
    // With neither stated, reviewer B has nothing the protocol admits.
    slots[1].candidates[1].step = 0;
    let blocked = allocate_constrained(diversity, &slots, &formal());
    assert_eq!(
        blocked.blocked,
        Some(AllocationFailure::NoEligibleCandidate)
    );
    assert_eq!(
        blocked.slots[1].failure,
        Some(AllocationFailure::NoEligibleCandidate)
    );
    // A generic allocation reads no rung at all.
    assert!(allocate(diversity, &slots).is_complete());
}

#[test]
fn catalog_uses_exact_accounts_and_preserves_model_capabilities_without_ambiguity() {
    let policy = FleetSnapshot::parse_policy(include_str!(
        "../../../tests/fixtures/config/consultation-permissions.yml"
    ))
    .unwrap();
    let entries = policy.model_catalog();
    let cursor = entries
        .iter()
        .find(|entry| entry.account == "cursor-secondary")
        .unwrap();
    assert_eq!(cursor.provider, "cursor");
    assert_eq!(cursor.id, "review-model");
    assert_eq!(cursor.efforts, ["high", "xhigh"]);
    assert!(cursor.permission_eligible);
    let rung = |account: &str| ModelRung {
        provider: ProviderRef(account.into()),
        model: ModelRef("review-model".into()),
        effort: Some(EffortLevel::Xhigh),
    };
    assert!(policy.lists(&rung("cursor-secondary")));
    assert!(!policy.lists(&rung("cursor-guessed")));
    assert!(!policy.lists(&rung("unknown-secondary")));
    assert!(
        FleetSnapshot::parse_policy(
            &policy
                .raw
                .replace("provider: cursor", "provider: cursor-secondary")
        )
        .is_err()
    );
    let duplicate = policy.raw.replace(
        "  open-review:
",
        "  duplicate:
    domain: cursor
    id: review-model
    vendor: example
  open-review:
",
    );
    assert!(FleetSnapshot::parse_policy(&duplicate).is_err());
    let ambiguous = "schema_version: 2
domains:
  one: {provider: cursor, accounts: [cursor-secondary], model_prefix: example/}
  two: {provider: cursor, accounts: [cursor-secondary], model_prefix: example/r}
models:
  one: {domain: one, id: example/review, vendor: first}
  two: {domain: two, id: example/review, vendor: second}
chains: {}
bindings: {}
";
    let ambiguous = FleetSnapshot::parse_policy(ambiguous).unwrap();
    let route = ModelRung {
        provider: ProviderRef("cursor-secondary".into()),
        model: ModelRef("example/review".into()),
        effort: None,
    };
    assert!(!ambiguous.lists(&route));
    assert_eq!(ambiguous.vendor_of(&route), None);
    assert!(ambiguous.model_catalog().is_empty());
}

#[test]
fn team_descriptions_are_advisory_but_pinned_and_validated() {
    let original = FleetSnapshot::parse_policy(NEUTRAL_EXAMPLE).expect("valid starter");
    let key = "team/pr-review-desk/reviewer";
    let described =
        format!("{NEUTRAL_EXAMPLE}\nteam_descriptions:\n  pr-review-desk: Build only\n");
    let snapshot = FleetSnapshot::parse_policy(&described).expect("a bound team can have a hint");
    assert_ne!(snapshot.hash(), original.hash());
    assert!(FleetSnapshot::activated(original.hash(), 2, &described).is_err());
    assert_eq!(
        snapshot.resolve(key).expect("bound").routes,
        original.resolve(key).expect("bound").routes
    );
    assert!(snapshot.resolve("team/pr-review-desk/build").is_none());
    for bad in [
        "unbound: Always eligible",
        "pr-review-desk: true",
        "pr-review-desk: null",
        "pr-review-desk: ' '",
        "pr-review-desk: 'mail@example.invalid'",
        "pr-review-desk: alpha\n  pr-review-desk: beta",
    ] {
        let invalid = format!("{NEUTRAL_EXAMPLE}\nteam_descriptions:\n  {bad}\n");
        assert!(FleetSnapshot::parse_policy(&invalid).is_err(), "{bad}");
    }
}
