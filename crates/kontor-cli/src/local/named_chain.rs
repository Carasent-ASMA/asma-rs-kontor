//! ASMA-9240: `fleet-policy-resolve --named-chain stdin`, the explicit preview
//! of one declared durable LSA seat's named chain. It is never a fallback and
//! reads no activation. One bounded JSON request on standard input carries the
//! base policy, overlay, durable seat declaration, host and runtime matrix as
//! separate exact bytes beside their pins, and the route evidence. Nothing else
//! is read, and no runtime, credential or network is touched. The answer is a
//! first-step proposal that authorizes nothing: the effective placement is read
//! back elsewhere.

use std::io::Read;

use kontor_core::id::{ContentHash, Timestamp};
use kontor_core::spec::EffortLevel;
use kontor_fleet::host_routes::{HostRoutes, RuntimeMatrix};
use kontor_fleet::{
    ChainSlot, DurableSeatRequest, Eligibility, ExclusionReason, FleetError, FleetSnapshot,
    MAX_ROUTE_HEALTH_AGE_SECONDS, NamedChainResolution, NamedChainSelection, PinnedDocument,
    RouteHealth, RouteHealthState, RouteObservation,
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
                .map(|observation| RouteObservation {
                    account: observation.account.clone(),
                    model: observation.model.clone(),
                    effort: observation.effort,
                    mode: Some(observation.mode.clone()),
                    state: observation.state,
                    observed_at: observation.observed_at,
                    revision: observation.revision.clone(),
                })
                .collect(),
        }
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

/// This path's own facts about one slot. A later step has no host.
struct Check {
    host: Option<Host>,
    coverage: Option<Coverage>,
    unproven: Option<Unproven>,
}

impl Check {
    fn of(
        slot: &ChainSlot,
        host: Option<Host>,
        health: &RouteHealth,
        observations: &[Observation],
        identity: &ContentHash,
    ) -> Self {
        let (coverage, unproven) = match &host {
            Some(Host::Served { host_route_hash }) => {
                proof(slot, host_route_hash, health, observations, identity)
            }
            _ => (None, None),
        };
        Self {
            host,
            coverage,
            unproven,
        }
    }

    /// The canonical reason the shared walk passes this slot over: a later
    /// step or unserved slot, a failed proof, or coverage not included.
    /// Freshness and state stay the canonical health's.
    fn exclusion(&self) -> Option<ExclusionReason> {
        if !matches!(self.host, Some(Host::Served { .. })) {
            Some(ExclusionReason::RouteUnavailableNow)
        } else if self.unproven.is_some() {
            Some(ExclusionReason::RouteHealthUnknown)
        } else {
            self.coverage.and_then(Coverage::exclusion)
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
}

impl<'a> Row<'a> {
    fn of(slot: &'a ChainSlot, check: &'a Check, excluded: Option<ExclusionReason>) -> Self {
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
            later_step: route.step != FIRST_STEP,
            host: check.host.as_ref(),
            coverage: check.coverage,
            unproven: check.unproven,
            excluded,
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
}

/// Answer one named chain preview: intake, pins, each document alone, then the
/// one shared walk over the derived projection.
pub(super) fn resolve(tool: &'static ToolSpec, arguments: &serde_json::Value) -> ExitClass {
    let request = match intake(arguments) {
        Ok(request) => request,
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
    let health = evidence.health();
    let policy_hash = &resolution.provenance().policy_hash;
    let slots = resolution.projection();
    let checks: Vec<Check> = slots
        .iter()
        .map(|slot| {
            let host = (slot.route.step == FIRST_STEP)
                .then(|| served(&routes, &base, &matrix, slot, policy_hash, evidence.as_of));
            Check::of(slot, host, &health, &evidence.observations, &identity)
        })
        .collect();
    let selection = resolution.select_with_guard(&request.eligibility, Some(&health), |route| {
        slots
            .iter()
            .position(|slot| slot.route == *route)
            .and_then(|index| checks.get(index))
            .map_or(Err(ExclusionReason::RouteHealthUnknown), |check| {
                check.exclusion().map_or(Ok(()), Err)
            })
    });
    let bound = bind(&selection, &health, evidence);
    let placed = bound.is_some();
    let rows = slots
        .iter()
        .zip(&checks)
        .zip(selection.considered())
        .map(|((slot, check), considered)| Row::of(slot, check, considered.excluded))
        .collect();
    let preview = Preview {
        native_actuation_authorized: false,
        source_identity: identity,
        source,
        boundary: request.boundary,
        slots: rows,
        bound,
        selection: &selection,
    };
    let Ok(document) = serde_json::to_value(&preview) else {
        return unrendered();
    };
    answer(
        tool,
        placed,
        document,
        "preview",
        "no first-step slot of the named chain is eligible now",
    )
}

/// The request, refused before any document is read unless it is this mode
/// alone, typed, exact, startable, for the LSA role and its mode.
fn intake(arguments: &serde_json::Value) -> Result<Request, Refusal> {
    let alone = arguments.as_object().is_some_and(|fields| {
        fields
            .iter()
            .all(|(name, value)| name == "named_chain" || value.is_null())
    });
    if !alone
        || arguments
            .get("named_chain")
            .and_then(serde_json::Value::as_str)
            != Some("stdin")
    {
        return Err(ALONE);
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
    if evidence.mode != MODE
        || !(1..=MAX_ROUTE_HEALTH_AGE_SECONDS).contains(&evidence.max_age_seconds)
        || !stated
    {
        return Err(EVIDENCE);
    }
    Ok(request)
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

/// What the host says of one first-step slot, through the one host resolver
/// with no qualification set: anything but this exact slot cannot qualify,
/// and a slot that cannot keep the role's mode is refused by name.
fn served(
    routes: &HostRoutes,
    base: &FleetSnapshot,
    matrix: &RuntimeMatrix,
    slot: &ChainSlot,
    policy_hash: &ContentHash,
    as_of: Timestamp,
) -> Host {
    let rung = &slot.route.rung;
    match routes.resolve(base, rung, matrix, None, as_of) {
        Ok(route)
            if route.slot == rung.provider.0
                && route.canonical_model == rung.model.0
                && route.canonical_effort == rung.effort
                && route.canonical_vendor == slot.route.vendor
                && route.policy_hash == *policy_hash =>
        {
            if keeps_mode(slot, &route.route_provider, &route.route_harness) {
                Host::Served {
                    host_route_hash: route.host_route_hash,
                }
            } else {
                Host::Refused {
                    rule: MODE_UNSUPPORTED,
                }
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

/// The coverage of the one observation of a served slot, and the first way
/// its proof fails, if any. No observation, or several, is left to the
/// canonical health to name.
fn proof(
    slot: &ChainSlot,
    host_route_hash: &ContentHash,
    health: &RouteHealth,
    observations: &[Observation],
    identity: &ContentHash,
) -> (Option<Coverage>, Option<Unproven>) {
    let Some(observation) = health
        .observation_of(&slot.route.rung)
        .ok()
        .and_then(|(index, _)| observations.get(index))
    else {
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
    health: &RouteHealth,
    evidence: &'a Evidence,
) -> Option<Bound<'a>> {
    let slot = selection.selected()?;
    let validity = selection.selected_validity()?;
    let (index, _) = health.observation_of(&slot.route.rung).ok()?;
    let observation = evidence.observations.get(index)?;
    Some(Bound {
        step: slot.route.step,
        sub_step: slot.route.sub_step,
        account_ordinal: slot.account_ordinal,
        host_route_hash: &observation.host_route_hash,
        revision: &observation.revision,
        account_revision: &observation.account_revision,
        observed_at: validity.observed_at,
        valid_until: validity.valid_until,
    })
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
