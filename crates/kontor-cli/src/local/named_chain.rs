//! ASMA-9240: `fleet-policy-resolve --named-chain stdin`, the explicit preview
//! of one declared durable LSA seat's named chain. It is never a fallback and
//! reads no activation. One bounded JSON request on standard input carries the
//! base policy, overlay, durable seat declaration, host and runtime matrix as
//! separate exact bytes beside their pins, and the route evidence. Nothing else
//! is read, and no runtime, credential or network is touched. The answer is a
//! first-step proposal that authorizes nothing: the effective placement is read
//! back elsewhere.
//!
//! `--named-chain fleet-order-v1` is the successor preview, opted into twice:
//! by that value, and by the seat's declaration row selecting
//! `fleet-order-v1`. It walks every step of the chain in policy order under
//! the row's per-domain rules, with evidence under each route's own mode. It
//! too authorizes nothing and verifies no effective placement or safeguard.

use std::collections::BTreeMap;
use std::io::Read;

use kontor_core::id::{ContentHash, Timestamp};
use kontor_core::spec::EffortLevel;
use kontor_fleet::host_routes::{HostRoutes, RuntimeMatrix};
use kontor_fleet::{
    ChainSlot, DurableSeatRequest, Eligibility, ExclusionReason, FLEET_ORDER_V1, FleetError,
    FleetOrder, FleetSnapshot, MAX_ROUTE_HEALTH_AGE_SECONDS, NamedChainResolution,
    NamedChainSelection, PinnedDocument, RouteCondition, RouteHealth, RouteHealthState,
    RouteObservation, RouteRule, RouteValidity,
};
use kontor_mcp::ToolSpec;
use serde::{Deserialize, Serialize};

use crate::output::{self, ExitClass};

use super::answer;

/// The largest request this path reads from standard input, in bytes: five
/// documents of at most 256 KiB each, escaped as JSON, and the evidence.
const MAX_REQUEST_BYTES: u64 = 2 * 1024 * 1024;
/// The one role this preview serves: durable work, never a verdict.
const ROLE: &str = "LSA";
/// The one workspace that role's durable seats are approved in.
const WORKSPACE: &str = "LSA";
/// The one permission mode that role keeps, bound exactly.
const MODE: &str = "auto-review";
/// The one step this preview places on; every later step is held.
const FIRST_STEP: u16 = 1;
/// A document its parser refused without a rule. The parser's text is never
/// echoed.
const DOCUMENT: &str = "named_chain_document";
/// The host resolved a route other than the slot it was asked for.
const HOST_MISMATCH: &str = "named_chain_host_mismatch";
/// The one canonical provider whose slots keep that mode.
const MODE_PROVIDER: &str = "codex";
/// The one working harness that keeps that mode.
const MODE_HARNESS: &str = "paseo";
/// A served slot whose provider, logical account or harness cannot keep the
/// role's mode.
const MODE_UNSUPPORTED: &str = "named_chain_mode_unsupported";
/// The value that opts into the original first-step preview.
const FIRST_STEP_PREVIEW: &str = "stdin";
/// The evidence marker of a fleet order preview: every observation states its
/// route's actual mode, which the seat's declared rule names.
const PER_ROUTE: &str = "per-route";
/// The canonical model id prefix of a route through openrouter, in any ASCII
/// case.
const OPENROUTER: &str = "openrouter/";
/// The suffix of the only `openrouter/` model ids a fleet order may walk.
const FREE: &str = ":free";
/// The slot's exact domain has no rule in the seat's fleet order.
const ROUTE_UNRULED: &str = "named_chain_route_unruled";
/// The rule's provider is not the slot's canonical provider.
const ROUTE_PROVIDER: &str = "named_chain_route_provider";
/// The rule's mode is the evidence marker, never a route's mode.
const ROUTE_MODE: &str = "named_chain_route_mode";
/// An `openrouter/` model id that is not free: never walked.
const ROUTE_PAID: &str = "named_chain_route_paid";
/// A free `openrouter/` route declared other than after exhaustion: such a
/// route is walked only after exhaustion.
const ROUTE_CONDITION: &str = "named_chain_route_condition";
/// The resolved host route's provider or harness is not the rule's.
const ROUTE_UNSUPPORTED: &str = "named_chain_route_unsupported";
/// The conditional slots are not exactly the chain's final step, after at
/// least one earlier step.
const CONDITION_ORDER: &str = "named_chain_condition_order";
/// Some earlier slot has no fresh, explicit, proved exhaustion.
const EXHAUSTION_UNPROVEN: &str = "named_chain_exhaustion_unproven";

/// A refusal of this path: its rule, and what the caller can do about it.
type Refusal = (&'static str, &'static str);

/// Another argument, mode or evidence source is named.
const ALONE: Refusal = (
    "named_chain_mode",
    "send --named-chain stdin and no other argument; state eligibility and evidence inside the request",
);
/// The request is unreadable, oversized, mistyped or not stated exactly.
const INPUT: Refusal = (
    "named_chain_input",
    "send one typed JSON request of at most 2 MiB on standard input, with every id, revision and seat field non-blank and without surrounding whitespace, and a positive authority generation",
);
/// The boundary does not allow a start.
const BOUNDARY: Refusal = (
    "named_chain_boundary",
    "preview only from a pending, verified safe resume or config change boundary; settle any other outcome first",
);
/// No attempt or no budget remains.
const EXHAUSTED: Refusal = (
    "named_chain_exhausted",
    "preview only with attempts and budget remaining",
);
/// The seat is not one this preview serves.
const SEAT: Refusal = (
    "named_chain_seat",
    "name a durable LSA seat in the LSA workspace; this preview serves no other role, workspace or verdict",
);
/// The evidence is not bound to the role's mode, or its age is out of range.
const EVIDENCE: Refusal = (
    "named_chain_evidence",
    "state auto-review evidence with a maximum age of 1 to MAX_ROUTE_HEALTH_AGE_SECONDS seconds and every observation text non-blank and without surrounding whitespace",
);
/// A document does not hash to its pin.
const PIN: Refusal = (
    "named_chain_pin",
    "pin every document by the lowercase hexadecimal SHA-256 of its exact bytes",
);
/// The fleet order value is named with another argument.
const ALONE_ORDER: Refusal = (
    "named_chain_mode",
    "send --named-chain fleet-order-v1 and no other argument; state eligibility and evidence inside the request",
);
/// The fleet order evidence lacks the per-route marker, or its age is out of
/// range.
const EVIDENCE_ORDER: Refusal = (
    "named_chain_evidence",
    "state per-route evidence, each observation under its route's actual mode, with a maximum age of 1 to MAX_ROUTE_HEALTH_AGE_SECONDS seconds and every observation text non-blank and without surrounding whitespace",
);
/// The value and the seat's declaration row name different previews.
const VERSION: Refusal = (
    "named_chain_version",
    "send --named-chain fleet-order-v1 only for a seat whose declaration row selects fleet-order-v1, and --named-chain stdin only for a seat whose row selects nothing",
);

/// Which preview the caller opted into, by the `named_chain` value alone.
#[derive(Clone, Copy)]
enum Walk {
    /// `stdin`: the first step only, under the role's one mode.
    FirstStep,
    /// `fleet-order-v1`: every step, under the seat row's declared rules.
    FleetOrder,
}

/// One named chain preview request. Nothing else is read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation_id: String,
    intent_id: String,
    authority_generation: u64,
    material_source_revision: String,
    boundary: Boundary,
    attempts_remaining: u32,
    budget_remaining: u64,
    seat: DurableSeatRequest,
    documents: Documents,
    eligibility: Eligibility,
    evidence: Evidence,
}

/// The five documents, each kept apart: never merged or concatenated.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Documents {
    base: Document,
    overlay: Document,
    declaration: Document,
    host: Document,
    runtime_matrix: Document,
}

/// One document's exact bytes and the lowercase SHA-256 they must hash to.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    yaml: String,
    sha256: String,
}

impl Document {
    fn matches_pin(&self) -> bool {
        ContentHash::of(self.yaml.as_bytes()).as_str() == self.sha256
    }

    fn pinned(&self) -> PinnedDocument<'_> {
        PinnedDocument {
            bytes: &self.yaml,
            pin: &self.sha256,
        }
    }
}

/// Where the seat stands. Only the first three allow a start.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Boundary {
    Pending,
    VerifiedSafeResume,
    ConfigChange,
    Uncertain,
    Running,
    Stopped,
    Denied,
    AlreadyAttempted,
}

impl Boundary {
    const fn startable(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::VerifiedSafeResume | Self::ConfigChange
        )
    }
}

/// What the read says the account may spend on the route. Only `included`
/// admits: this path infers nothing and holds no paid approval.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Coverage {
    Included,
    Unknown,
    Exhausted,
    Metered,
}

impl Coverage {
    const fn exclusion(self) -> Option<ExclusionReason> {
        match self {
            Self::Included => None,
            Self::Unknown => Some(ExclusionReason::RouteHealthUnknown),
            Self::Exhausted => Some(ExclusionReason::AccountUnavailableNow),
            Self::Metered => Some(ExclusionReason::RouteUnavailableNow),
        }
    }
}

/// Route evidence, judged at the stated instant and never by a clock.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    as_of: Timestamp,
    max_age_seconds: u32,
    mode: String,
    observations: Vec<Observation>,
}

/// One immutable observation of one exact slot, with its proof.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    /// The original ordinals of the slot it was made for.
    step: u16,
    sub_step: u16,
    account_ordinal: u16,
    account: String,
    model: String,
    /// `null` when the slot names no effort.
    effort: Option<EffortLevel>,
    mode: String,
    state: RouteHealthState,
    observed_at: Timestamp,
    revision: String,
    /// The runtime's opaque proof of the effective account.
    account_revision: String,
    /// The host route the observation was made through.
    host_route_hash: String,
    /// The source identity it was made for.
    source_identity: String,
    coverage: Coverage,
}

impl Observation {
    /// This observation as the canonical route health reads it.
    fn canonical(&self) -> RouteObservation {
        RouteObservation {
            account: self.account.clone(),
            model: self.model.clone(),
            effort: self.effort,
            mode: Some(self.mode.clone()),
            state: self.state,
            observed_at: self.observed_at,
            revision: self.revision.clone(),
        }
    }
}

impl Evidence {
    /// The canonical route health of these observations, in the same order.
    fn health(&self) -> RouteHealth {
        RouteHealth {
            as_of: self.as_of,
            max_age_seconds: self.max_age_seconds,
            mode: Some(MODE.to_owned()),
            observations: self
                .observations
                .iter()
                .map(Observation::canonical)
                .collect(),
        }
    }
}

/// One canonical route health, and each of its observations' place in the
/// request, so a route's one observation is always read back as stated.
struct ModeHealth {
    health: RouteHealth,
    places: Vec<usize>,
}

impl ModeHealth {
    /// Every observation, judged under the role's one first-step mode.
    fn first_step(evidence: &Evidence) -> Self {
        Self {
            health: evidence.health(),
            places: (0..evidence.observations.len()).collect(),
        }
    }

    /// Only the observations made under `mode`, judged under it: one health
    /// per declared mode, never one per slot.
    fn of(evidence: &Evidence, mode: &str) -> Self {
        let places: Vec<usize> = evidence
            .observations
            .iter()
            .enumerate()
            .filter(|(_, observation)| observation.mode == mode)
            .map(|(place, _)| place)
            .collect();
        let observations = places
            .iter()
            .filter_map(|place| evidence.observations.get(*place))
            .map(Observation::canonical)
            .collect();
        Self {
            health: RouteHealth {
                as_of: evidence.as_of,
                max_age_seconds: evidence.max_age_seconds,
                mode: Some(mode.to_owned()),
                observations,
            },
            places,
        }
    }

    /// The one observation this health holds for `slot`, as the request
    /// stated it, or `None` for none or several.
    fn observation<'a>(&self, evidence: &'a Evidence, slot: &ChainSlot) -> Option<&'a Observation> {
        let (index, _) = self.health.observation_of(&slot.route.rung).ok()?;
        evidence.observations.get(*self.places.get(index)?)
    }
}
/// Everything a preview is a function of. Its compact JSON, in this field
/// order, hashes to the source identity every counted observation names.
#[derive(Serialize)]
struct Source<'a> {
    base: &'a str,
    overlay: &'a str,
    declaration: &'a str,
    host: &'a str,
    runtime_matrix: &'a str,
    operation_id: &'a str,
    intent_id: &'a str,
    authority_generation: u64,
    seat: &'a DurableSeatRequest,
    material_source_revision: &'a str,
}

/// What the host says of one first-step slot. A host alias or reference never
/// leaves this module: only the host route hash does.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Host {
    /// The host serves exactly this slot on a runtime the matrix allows.
    Served { host_route_hash: ContentHash },
    /// The host does not, by this rule.
    Refused { rule: &'static str },
}

/// Why the one observation of a served slot does not count.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Unproven {
    ForeignSource,
    ForeignSlot,
    ForeignHost,
    /// Its effective account proof only repeats the proposed account.
    EchoedAccount,
}

/// This path's own facts about one slot. A slot the walk does not resolve has
/// no host. Only a fleet order states a rule, a skip, the canonical health
/// under the rule's mode, an exhaustion proof and prerequisites.
struct Check<'a> {
    host: Option<Host>,
    coverage: Option<Coverage>,
    unproven: Option<Unproven>,
    /// The declared rule for the slot's exact domain.
    rule: Option<&'a RouteRule>,
    /// Why the fleet order does not walk the slot, before any evidence.
    skipped: Option<&'static str>,
    /// The canonical health's admission under the rule's mode.
    health: Option<Result<RouteValidity, ExclusionReason>>,
    /// The last instant the slot's explicit, fresh exhaustion is proved.
    exhausted_until: Option<Timestamp>,
    /// For a conditional slot, the last instant every earlier slot's
    /// exhaustion stays proved.
    prerequisites_until: Option<Timestamp>,
}

impl Check<'_> {
    fn of(
        slot: &ChainSlot,
        host: Option<Host>,
        observation: Option<&Observation>,
        identity: &ContentHash,
    ) -> Self {
        let (coverage, unproven) = match &host {
            Some(Host::Served { host_route_hash }) => {
                proof(slot, host_route_hash, observation, identity)
            }
            _ => (None, None),
        };
        Self {
            host,
            coverage,
            unproven,
            rule: None,
            skipped: None,
            health: None,
            exhausted_until: None,
            prerequisites_until: None,
        }
    }

    /// Whether a fleet order walks the slot only after exhaustion.
    fn conditional(&self) -> bool {
        self.rule
            .is_some_and(|rule| rule.condition == RouteCondition::AfterExhaustion)
    }

    /// The canonical reason the shared walk passes this slot over: a skip, an
    /// unresolved or unserved slot, a failed proof, coverage not included, or,
    /// under a fleet order, the canonical health under the rule's mode. On the
    /// first step alone, freshness and state stay the selection's.
    fn exclusion(&self) -> Option<ExclusionReason> {
        if self.skipped.is_some() || !matches!(self.host, Some(Host::Served { .. })) {
            Some(ExclusionReason::RouteUnavailableNow)
        } else if self.unproven.is_some() {
            Some(ExclusionReason::RouteHealthUnknown)
        } else {
            self.coverage.and_then(Coverage::exclusion).or_else(|| {
                self.health
                    .as_ref()
                    .and_then(|health| health.as_ref().err().copied())
            })
        }
    }
}

/// One derived slot in chain order, at its original ordinals, with every
/// consideration of it.
#[derive(Serialize)]
struct Row<'a> {
    step: u16,
    sub_step: u16,
    account_ordinal: u16,
    domain: &'a str,
    provider: &'a str,
    account: &'a str,
    alias: &'a str,
    model: &'a str,
    /// `null` when the entry names no effort, distinct from any stated one.
    effort: Option<EffortLevel>,
    vendor: &'a str,
    blocked: Option<ExclusionReason>,
    later_step: bool,
    host: Option<&'a Host>,
    coverage: Option<Coverage>,
    unproven: Option<Unproven>,
    excluded: Option<ExclusionReason>,
    /// Fleet order only: what the slot's domain requires, as declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    requires: Option<&'a RouteRule>,
    /// Fleet order only: why the slot is not walked, before any evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<&'static str>,
    /// Fleet order only: the last instant its explicit exhaustion is proved.
    #[serde(skip_serializing_if = "Option::is_none")]
    exhausted_until: Option<Timestamp>,
}

impl<'a> Row<'a> {
    fn of(
        slot: &'a ChainSlot,
        check: &'a Check<'a>,
        excluded: Option<ExclusionReason>,
        walk: Walk,
    ) -> Self {
        let route = &slot.route;
        Self {
            step: route.step,
            sub_step: route.sub_step,
            account_ordinal: slot.account_ordinal,
            domain: &slot.domain,
            provider: &slot.provider,
            account: &route.rung.provider.0,
            alias: &slot.alias,
            model: &route.rung.model.0,
            effort: route.rung.effort,
            vendor: &route.vendor,
            blocked: slot.blocked,
            later_step: matches!(walk, Walk::FirstStep) && route.step != FIRST_STEP,
            host: check.host.as_ref(),
            coverage: check.coverage,
            unproven: check.unproven,
            excluded,
            requires: check.rule,
            skipped: check.skipped,
            exhausted_until: check.exhausted_until,
        }
    }
}

/// The selected slot bound to the observation that admitted it: what final
/// locked revalidation rechecks, before `valid_until`, against readback.
#[derive(Serialize)]
struct Bound<'a> {
    step: u16,
    sub_step: u16,
    account_ordinal: u16,
    host_route_hash: &'a str,
    revision: &'a str,
    account_revision: &'a str,
    observed_at: Timestamp,
    valid_until: Timestamp,
    /// Fleet order only: the mode the admitting observation was made under.
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<&'a str>,
    /// Fleet order only: the admitting observation's own last instant;
    /// `valid_until` is the earlier of it and every prerequisite's.
    #[serde(skip_serializing_if = "Option::is_none")]
    observation_valid_until: Option<Timestamp>,
}

/// What a fleet order preview does not verify. Its input is untrusted and it
/// is a projection only: native compatibility, effective identity,
/// authorization and revalidation stay downstream.
#[derive(Serialize)]
struct Unverified {
    version: &'static str,
    effective_placement_verified: bool,
    safeguards_verified: bool,
}

/// The answer: a typed proposal only.
#[derive(Serialize)]
struct Preview<'a> {
    /// Always false. The effective placement is read back elsewhere, and this
    /// answer never stands in for it.
    native_actuation_authorized: bool,
    source_identity: ContentHash,
    source: Source<'a>,
    boundary: Boundary,
    slots: Vec<Row<'a>>,
    bound: Option<Bound<'a>>,
    selection: &'a NamedChainSelection,
    /// Fleet order only: what this preview does not verify.
    #[serde(skip_serializing_if = "Option::is_none")]
    fleet_order: Option<Unverified>,
}

/// Answer one named chain preview: intake, pins, each document alone, the
/// version both the value and the seat's row name, then the one shared walk
/// over the derived projection.
pub(super) fn resolve(tool: &'static ToolSpec, arguments: &serde_json::Value) -> ExitClass {
    let (request, walk) = match intake(arguments) {
        Ok(admitted) => admitted,
        Err(refusal) => return deny(tool, refusal),
    };
    let documents = &request.documents;
    let all = [
        &documents.base,
        &documents.overlay,
        &documents.declaration,
        &documents.host,
        &documents.runtime_matrix,
    ];
    if !all.into_iter().all(Document::matches_pin) {
        return deny(tool, PIN);
    }
    let (base, resolution, routes, matrix) = match admit(&request) {
        Ok(admitted) => admitted,
        Err(error) => return fail(tool, &error),
    };
    let order = match (walk, resolution.provenance().seat.selection.as_ref()) {
        (Walk::FirstStep, None) => None,
        (Walk::FleetOrder, Some(order)) => Some(order),
        _ => return deny(tool, VERSION),
    };
    let source = Source {
        base: &documents.base.sha256,
        overlay: &documents.overlay.sha256,
        declaration: &documents.declaration.sha256,
        host: &documents.host.sha256,
        runtime_matrix: &documents.runtime_matrix.sha256,
        operation_id: &request.operation_id,
        intent_id: &request.intent_id,
        authority_generation: request.authority_generation,
        seat: &request.seat,
        material_source_revision: &request.material_source_revision,
    };
    let Ok(source_bytes) = serde_json::to_vec(&source) else {
        return unrendered();
    };
    let identity = ContentHash::of(&source_bytes);
    let evidence = &request.evidence;
    let first_step = ModeHealth::first_step(evidence);
    let modes = order
        .map(|order| mode_healths(order, evidence))
        .unwrap_or_default();
    let hosts = Hosts {
        routes: &routes,
        base: &base,
        matrix: &matrix,
        policy_hash: &resolution.provenance().policy_hash,
        as_of: evidence.as_of,
    };
    let slots = resolution.projection();
    let checks: Vec<Check<'_>> = match order {
        None => slots
            .iter()
            .map(|slot| {
                let host = (slot.route.step == FIRST_STEP).then(|| served(&hosts, slot, None));
                Check::of(
                    slot,
                    host,
                    first_step.observation(evidence, slot),
                    &identity,
                )
            })
            .collect(),
        Some(order) => order_checks(
            slots,
            order,
            &modes,
            &hosts,
            evidence,
            &request.eligibility,
            &identity,
        ),
    };
    let health = order.is_none().then_some(&first_step.health);
    let selection = resolution.select_with_guard(&request.eligibility, health, |route| {
        slots
            .iter()
            .position(|slot| slot.route == *route)
            .and_then(|index| checks.get(index))
            .map_or(Err(ExclusionReason::RouteHealthUnknown), |check| {
                check.exclusion().map_or(Ok(()), Err)
            })
    });
    let bound = match order {
        None => bind(&selection, &first_step, evidence),
        Some(_) => bind_order(&selection, slots, &checks, &modes, evidence),
    };
    let placed = bound.is_some();
    let rows = slots
        .iter()
        .zip(&checks)
        .zip(selection.considered())
        .map(|((slot, check), considered)| Row::of(slot, check, considered.excluded, walk))
        .collect();
    let preview = Preview {
        native_actuation_authorized: false,
        source_identity: identity,
        source,
        boundary: request.boundary,
        slots: rows,
        bound,
        selection: &selection,
        fleet_order: order.is_some().then_some(Unverified {
            version: FLEET_ORDER_V1,
            effective_placement_verified: false,
            safeguards_verified: false,
        }),
    };
    let Ok(document) = serde_json::to_value(&preview) else {
        return unrendered();
    };
    let message = match walk {
        Walk::FirstStep => "no first-step slot of the named chain is eligible now",
        Walk::FleetOrder => {
            "no slot of the named chain is eligible now under the seat's fleet order"
        }
    };
    answer(tool, placed, document, "preview", message)
}

/// The request and the preview it opts into. Refused before any document is
/// read unless the value names one preview alone, and the request is typed,
/// exact, startable, for the LSA role, and carries that preview's evidence
/// marker.
fn intake(arguments: &serde_json::Value) -> Result<(Request, Walk), Refusal> {
    let walk = match arguments
        .get("named_chain")
        .and_then(serde_json::Value::as_str)
    {
        Some(FIRST_STEP_PREVIEW) => Walk::FirstStep,
        Some(FLEET_ORDER_V1) => Walk::FleetOrder,
        _ => return Err(ALONE),
    };
    let alone = arguments.as_object().is_some_and(|fields| {
        fields
            .iter()
            .all(|(name, value)| name == "named_chain" || value.is_null())
    });
    if !alone {
        return Err(match walk {
            Walk::FirstStep => ALONE,
            Walk::FleetOrder => ALONE_ORDER,
        });
    }
    let request = read_request().ok_or(INPUT)?;
    let seat = &request.seat;
    let texts = [
        &request.operation_id,
        &request.intent_id,
        &request.material_source_revision,
        &seat.name,
        &seat.workspace,
        &seat.role,
        &seat.model_chain,
    ];
    if !texts.into_iter().all(|text| exact(text)) || request.authority_generation == 0 {
        return Err(INPUT);
    }
    if !request.boundary.startable() {
        return Err(BOUNDARY);
    }
    if request.attempts_remaining == 0 || request.budget_remaining == 0 {
        return Err(EXHAUSTED);
    }
    if seat.workspace != WORKSPACE || seat.role != ROLE {
        return Err(SEAT);
    }
    let evidence = &request.evidence;
    let stated = evidence.observations.iter().all(|observation| {
        [
            &observation.account,
            &observation.model,
            &observation.mode,
            &observation.revision,
            &observation.account_revision,
            &observation.host_route_hash,
            &observation.source_identity,
        ]
        .into_iter()
        .all(|text| exact(text))
    });
    let (marker, refusal) = match walk {
        Walk::FirstStep => (MODE, EVIDENCE),
        Walk::FleetOrder => (PER_ROUTE, EVIDENCE_ORDER),
    };
    if evidence.mode != marker
        || !(1..=MAX_ROUTE_HEALTH_AGE_SECONDS).contains(&evidence.max_age_seconds)
        || !stated
    {
        return Err(refusal);
    }
    Ok((request, walk))
}

/// The verified base, the seat's named chain, and the host inputs, each
/// parsed alone from its own pinned bytes.
fn admit(
    request: &Request,
) -> Result<
    (
        FleetSnapshot,
        NamedChainResolution,
        HostRoutes,
        RuntimeMatrix,
    ),
    FleetError,
> {
    let documents = &request.documents;
    let base = &documents.base.yaml;
    let base = FleetSnapshot::published(&ContentHash::of(base.as_bytes()), base)?;
    let resolution = base.named_chain(
        documents.overlay.pinned(),
        documents.declaration.pinned(),
        &request.seat,
    )?;
    let routes = HostRoutes::parse(&documents.host.yaml)?;
    let matrix = RuntimeMatrix::parse(&documents.runtime_matrix.yaml)?;
    Ok((base, resolution, routes, matrix))
}

/// The verified inputs a slot's host route is resolved against.
struct Hosts<'a> {
    routes: &'a HostRoutes,
    base: &'a FleetSnapshot,
    matrix: &'a RuntimeMatrix,
    policy_hash: &'a ContentHash,
    as_of: Timestamp,
}

/// What the host says of one slot, through the one host resolver with no
/// qualification set: anything but this exact slot cannot qualify. On the
/// first step alone, a slot that cannot keep the role's mode is refused by
/// name; under a fleet order, so is one whose resolved provider or harness is
/// not the rule's.
fn served(hosts: &Hosts<'_>, slot: &ChainSlot, rule: Option<&RouteRule>) -> Host {
    let rung = &slot.route.rung;
    match hosts
        .routes
        .resolve(hosts.base, rung, hosts.matrix, None, hosts.as_of)
    {
        Ok(route)
            if route.slot == rung.provider.0
                && route.canonical_model == rung.model.0
                && route.canonical_effort == rung.effort
                && route.canonical_vendor == slot.route.vendor
                && route.policy_hash == *hosts.policy_hash =>
        {
            let keeps = rule.map_or_else(
                || keeps_mode(slot, &route.route_provider, &route.route_harness),
                |rule| rule.provider == route.route_provider && rule.harness == route.route_harness,
            );
            match (keeps, rule) {
                (true, _) => Host::Served {
                    host_route_hash: route.host_route_hash,
                },
                (false, None) => Host::Refused {
                    rule: MODE_UNSUPPORTED,
                },
                (false, Some(_)) => Host::Refused {
                    rule: ROUTE_UNSUPPORTED,
                },
            }
        }
        Ok(_) => Host::Refused {
            rule: HOST_MISMATCH,
        },
        Err(error) => Host::Refused {
            rule: rule_of(&error),
        },
    }
}

/// Whether `auto-review` runs on this slot. Only a canonical `codex` slot
/// keeps it, on a `codex` logical account as the legacy seat mode reads it
/// (the alias before its first hyphen), routed to the `codex` provider
/// through the `paseo` harness. No alias, credential or effective identity is
/// read or inferred.
fn keeps_mode(slot: &ChainSlot, route_provider: &str, route_harness: &str) -> bool {
    slot.provider == MODE_PROVIDER
        && slot.route.rung.provider.0.split('-').next() == Some(MODE_PROVIDER)
        && route_provider == MODE_PROVIDER
        && route_harness == MODE_HARNESS
}

/// The coverage of `observation`, the one observation of a served slot, and
/// the first way its proof fails, if any. No observation, or several, is left
/// to the canonical health to name.
fn proof(
    slot: &ChainSlot,
    host_route_hash: &ContentHash,
    observation: Option<&Observation>,
    identity: &ContentHash,
) -> (Option<Coverage>, Option<Unproven>) {
    let Some(observation) = observation else {
        return (None, None);
    };
    let ordinals = (slot.route.step, slot.route.sub_step, slot.account_ordinal);
    let unproven = if observation.source_identity != identity.as_str() {
        Some(Unproven::ForeignSource)
    } else if (
        observation.step,
        observation.sub_step,
        observation.account_ordinal,
    ) != ordinals
    {
        Some(Unproven::ForeignSlot)
    } else if observation.host_route_hash != host_route_hash.as_str() {
        Some(Unproven::ForeignHost)
    } else if observation.account_revision == observation.account {
        Some(Unproven::EchoedAccount)
    } else {
        None
    };
    (Some(observation.coverage), unproven)
}
/// The selected slot bound to the one observation that admitted it.
fn bind<'a>(
    selection: &NamedChainSelection,
    health: &ModeHealth,
    evidence: &'a Evidence,
) -> Option<Bound<'a>> {
    let slot = selection.selected()?;
    let validity = selection.selected_validity()?;
    let observation = health.observation(evidence, slot)?;
    Some(Bound {
        step: slot.route.step,
        sub_step: slot.route.sub_step,
        account_ordinal: slot.account_ordinal,
        host_route_hash: &observation.host_route_hash,
        revision: &observation.revision,
        account_revision: &observation.account_revision,
        observed_at: validity.observed_at,
        valid_until: validity.valid_until,
        mode: None,
        observation_valid_until: None,
    })
}

/// Under a fleet order, the selected slot bound to the one observation that
/// admitted it under its rule's mode. It is valid until the earlier of that
/// observation's last instant and every prerequisite's.
fn bind_order<'a>(
    selection: &NamedChainSelection,
    slots: &[ChainSlot],
    checks: &[Check<'a>],
    modes: &BTreeMap<&str, ModeHealth>,
    evidence: &'a Evidence,
) -> Option<Bound<'a>> {
    let slot = selection.selected()?;
    let check = slots
        .iter()
        .position(|candidate| candidate == slot)
        .and_then(|index| checks.get(index))?;
    let rule = check.rule?;
    let validity = check.health.as_ref()?.as_ref().ok()?;
    let observation = modes.get(rule.mode.as_str())?.observation(evidence, slot)?;
    Some(Bound {
        step: slot.route.step,
        sub_step: slot.route.sub_step,
        account_ordinal: slot.account_ordinal,
        host_route_hash: &observation.host_route_hash,
        revision: &observation.revision,
        account_revision: &observation.account_revision,
        observed_at: validity.observed_at,
        valid_until: check
            .prerequisites_until
            .map_or(validity.valid_until, |until| {
                earlier(until, validity.valid_until)
            }),
        mode: Some(&rule.mode),
        observation_valid_until: Some(validity.valid_until),
    })
}

/// Every slot's facts under the seat's fleet order, in chain order. Each slot
/// is checked against its own domain's rule, host route, proof, and the
/// canonical health under the rule's mode. A slot the rule does not support
/// is skipped where it stands, so no ordinal moves and no later slot waits on
/// it. The conditional slots must be exactly the chain's final step, after at
/// least one earlier step, and are walked only while every earlier slot's
/// explicit, fresh exhaustion
/// is proved; a hard block, doubt or absence is never exhaustion.
fn order_checks<'a>(
    slots: &[ChainSlot],
    order: &'a FleetOrder,
    modes: &BTreeMap<&str, ModeHealth>,
    hosts: &Hosts<'_>,
    evidence: &Evidence,
    eligibility: &Eligibility,
    identity: &ContentHash,
) -> Vec<Check<'a>> {
    let mut checks: Vec<Check<'a>> = slots
        .iter()
        .map(|slot| {
            let rule = order.rule_for(&slot.domain);
            let skipped = unsupported(slot, rule);
            let Some(rule) = rule else {
                let mut check = Check::of(slot, None, None, identity);
                check.skipped = skipped;
                return check;
            };
            let mode = modes.get(rule.mode.as_str());
            let observation = mode.and_then(|mode| mode.observation(evidence, slot));
            let mut check = Check::of(
                slot,
                Some(served(hosts, slot, Some(rule))),
                observation,
                identity,
            );
            let hard_blocked = slot.blocked.is_some()
                || eligibility
                    .unavailable_accounts
                    .contains(&slot.route.rung.provider.0)
                || eligibility.excluded_vendors.contains(&slot.route.vendor);
            let exhaustible = !hard_blocked
                && skipped.is_none()
                && matches!(check.host, Some(Host::Served { .. }))
                && check.unproven.is_none()
                && matches!(check.coverage, Some(Coverage::Exhausted));
            check.rule = Some(rule);
            check.skipped = skipped;
            check.health = mode.map(|mode| mode.health.admit(&slot.route.rung));
            check.exhausted_until = mode
                .filter(|_| exhaustible)
                .and_then(|mode| mode.health.unavailable_until(&slot.route.rung))
                .map(|validity| validity.valid_until);
            check
        })
        .collect();
    let Some(start) = checks.iter().position(Check::conditional) else {
        return checks;
    };
    let group_step = slots.get(start).map(|slot| slot.route.step);
    let opens_step = start
        .checked_sub(1)
        .and_then(|before| slots.get(before))
        .zip(group_step)
        .is_some_and(|(before, step)| step > before.route.step);
    // The group is the whole final step: every slot from its first one on is
    // conditional and in that one step.
    let final_step = checks
        .iter()
        .zip(slots)
        .skip(start)
        .all(|(check, slot)| check.conditional() && Some(slot.route.step) == group_step);
    let standing = if opens_step && final_step {
        checks
            .iter()
            .take(start)
            .try_fold(None, |earliest: Option<Timestamp>, check| {
                check
                    .exhausted_until
                    .map(|until| Some(earliest.map_or(until, |before| earlier(before, until))))
            })
            .flatten()
            .ok_or(EXHAUSTION_UNPROVEN)
    } else {
        Err(CONDITION_ORDER)
    };
    for check in checks
        .iter_mut()
        .skip(start)
        .filter(|check| check.conditional())
    {
        match standing {
            Ok(until) => check.prerequisites_until = Some(until),
            Err(reason) => {
                check.skipped.get_or_insert(reason);
            }
        }
    }
    checks
}

/// Why the fleet order does not walk `slot`, before any host or evidence is
/// read: no rule for its exact domain, a provider other than its canonical
/// one, the evidence marker as a mode, a paid `openrouter/` model, or a free
/// one declared other than after exhaustion. The harness is the rule's, held
/// only to the resolved host route and the runtime matrix, never to a fixed
/// list. A condition is declared, never inferred from a provider, an alias or
/// an ordinal, and any declared group may be after exhaustion.
fn unsupported(slot: &ChainSlot, rule: Option<&RouteRule>) -> Option<&'static str> {
    let Some(rule) = rule else {
        return Some(ROUTE_UNRULED);
    };
    let model = slot.route.rung.model.0.as_str();
    let openrouter = model
        .get(..OPENROUTER.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(OPENROUTER));
    if rule.provider != slot.provider {
        Some(ROUTE_PROVIDER)
    } else if rule.mode == PER_ROUTE {
        Some(ROUTE_MODE)
    } else if openrouter && !model.ends_with(FREE) {
        Some(ROUTE_PAID)
    } else if openrouter && rule.condition != RouteCondition::AfterExhaustion {
        Some(ROUTE_CONDITION)
    } else {
        None
    }
}

/// One canonical health per mode the fleet order declares, never one per slot.
fn mode_healths<'a>(order: &'a FleetOrder, evidence: &Evidence) -> BTreeMap<&'a str, ModeHealth> {
    let mut modes = BTreeMap::new();
    for rule in &order.routes {
        modes
            .entry(rule.mode.as_str())
            .or_insert_with(|| ModeHealth::of(evidence, &rule.mode));
    }
    modes
}

/// The earlier of two instants.
fn earlier(left: Timestamp, right: Timestamp) -> Timestamp {
    if left.duration_since(right).is_negative() {
        left
    } else {
        right
    }
}

/// One request from standard input, refused past [`MAX_REQUEST_BYTES`].
fn read_request() -> Option<Request> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > MAX_REQUEST_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// Text stated as itself: not empty, without surrounding whitespace.
fn exact(text: &str) -> bool {
    !text.is_empty() && text.trim() == text
}

/// The stable rule of a fleet refusal, never its text.
fn rule_of(error: &FleetError) -> &'static str {
    match error {
        FleetError::Invalid { rule } => rule,
        // Any other variant may carry parser text: none is echoed.
        #[allow(unreachable_patterns)]
        _ => DOCUMENT,
    }
}

fn deny(tool: &'static ToolSpec, (rule, action): Refusal) -> ExitClass {
    output::emit_local(tool.name, "invalid_request", rule, action)
}

fn fail(tool: &'static ToolSpec, error: &FleetError) -> ExitClass {
    output::emit_local(
        tool.name,
        "invalid_request",
        rule_of(error),
        "state documents the fleet admits, each as its own exact pinned bytes, declaring this seat once",
    )
}

fn unrendered() -> ExitClass {
    output::note("the named chain preview could not be rendered as JSON");
    ExitClass::Unexpected
}
