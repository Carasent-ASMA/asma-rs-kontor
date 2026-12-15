//! ASMA-9240: the opt-in pre-start path of `fleet-policy-resolve`.
//!
//! `--pending-role stdin` reads one pending role intent from standard input
//! and proposes the first route of the bound chain that the stated
//! eligibility, the intent's own positive evidence and, for a verdict, the
//! author's vendor, the actor's rung and the verdict step limit admit. The
//! chain's order is the only order; nothing in the intent names or reorders a
//! route.
//!
//! A free `openrouter/` model id is the policy's final fallback. Its routes
//! are proposed only from a complete final step after at least one earlier
//! step, counting what the policy removed, and only while every earlier route
//! is proved exhausted by its own exact, fresh observation saying
//! `unavailable` with `exhausted` coverage; the proposal then holds only until
//! the earliest such proof. A paid `openrouter/` id is never proposed.
//!
//! Every check that needs no policy runs first, so an intent that cannot
//! start reads nothing. The activated resolution is then read, matched against
//! the intent's binding and policy hash, selected through the one selector and
//! read again; any difference refuses. The answer is a proposal: it starts,
//! grants and persists nothing, and says so. The downstream transaction owner
//! verifies the actual identity, refresh, authority and sponsor, and persists
//! its own record.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use kontor_core::id::Timestamp;
use kontor_fleet::{
    Eligibility, ExclusionReason, FleetError, FleetResolution, FleetRoute, FleetSelection,
    MAX_ROUTE_HEALTH_AGE_SECONDS, RouteHealth, RouteHealthState, RouteObservation,
    VERDICT_RUNG_LIMIT,
};
use kontor_mcp::ToolSpec;
use kontor_policy::VerdictRung;
use serde::{Deserialize, Serialize};

use crate::output::{self, ExitClass};

use super::fallback::{Fallback, earlier, earliest, final_group};
use super::{answer, refuse};

/// The largest intent this path reads from standard input, in bytes.
const MAX_INTENT_BYTES: u64 = 128 * 1024;

/// A refusal of this path: its rule, and what the caller can do about it.
type Refusal = (&'static str, &'static str);

/// The request names another mode or another evidence source.
const MODE: Refusal = (
    "prestart_mode",
    "send --pending-role stdin with --binding-key, without --allocation, --planning-pair or --route-health; state route evidence inside the intent",
);
/// The intent is unreadable, oversized, malformed or names another binding.
const INPUT: Refusal = (
    "prestart_input",
    "send one JSON pending role intent of at most 128 KiB on standard input, naming the --binding-key, with every id, revision and mode non-blank and without surrounding whitespace, and every time stated",
);
/// The binding key has a shape no policy can bind; the rule is the fleet's.
const KEY: Refusal = (
    kontor_fleet::rule::V32,
    "name a binding key shaped team/<template>/<slot>, committee/<template>/<seat>, advisor/<profile> or leadership/<core-team-revision-hash>/<role-slot-id>",
);
/// The intent's boundary does not allow a start.
const BOUNDARY: Refusal = (
    "prestart_boundary",
    "start only from a pending, verified safe resume or config change boundary; settle any other outcome first",
);
/// No attempt or no budget remains.
const EXHAUSTED: Refusal = (
    "prestart_exhausted",
    "start only with attempts and budget remaining",
);
/// A verdict without its author's vendor or an actor rung that may write it.
const VERDICT: Refusal = (
    "prestart_verdict",
    "a verdict names its author's canonical lowercase vendor id and an actor rung that may write a verdict; work names neither",
);
/// The activated resolution is not the one the intent names, or it changed.
const DRIFT: Refusal = (
    "prestart_policy_drift",
    "re-read the activated policy and send an intent naming its binding and policy hash",
);
/// A paid `openrouter/` route: never proposed.
const FALLBACK_PAID: &str = "prestart_fallback_paid";
/// The `openrouter/` entries, counting those the policy removed, are not
/// exactly the chain's final step after at least one earlier step.
const FALLBACK_ORDER: &str = "prestart_fallback_order";
/// Some earlier entry of the chain is not proved exhausted.
const EXHAUSTION_UNPROVEN: &str = "prestart_exhaustion_unproven";

/// Until when a free fallback route may be proposed, or why it may not.
type Standing = Result<Timestamp, &'static str>;

/// One pending role intent, exactly as stated; nothing in it defaults to a
/// grant.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    intent_id: String,
    binding_key: String,
    authority_generation: u64,
    material_source_revision: String,
    policy_hash: String,
    boundary: Boundary,
    attempts_remaining: u32,
    budget_remaining: u64,
    produces: Produces,
    author_vendor: Option<String>,
    actor_rung: Option<VerdictRung>,
    evidence: Evidence,
}

/// Where the seat stands.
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
    /// Whether a start may be proposed from here. Every other boundary has an
    /// outcome to settle first, so nothing is proposed after an unknown one.
    const fn startable(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::VerifiedSafeResume | Self::ConfigChange
        )
    }
}

/// What the seat will produce. A verdict carries the verdict rules; work
/// carries no cap.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Produces {
    Work,
    Verdict,
}

/// The intent's positive route evidence, judged at its own `as_of`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    as_of: serde_json::Value,
    max_age_seconds: u32,
    mode: String,
    observations: Vec<Observation>,
}

/// One host read of one exact route, with its coverage. `effort` is `null`
/// when the route exposes no lever; `effort`, `observed_at` and `as_of` are
/// parsed by the canonical route health types.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    account: String,
    model: String,
    effort: serde_json::Value,
    mode: String,
    state: RouteHealthState,
    observed_at: serde_json::Value,
    revision: String,
    coverage: Coverage,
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
    /// The canonical reason a route on this coverage is passed over.
    const fn exclusion(self) -> Option<ExclusionReason> {
        match self {
            Self::Included => None,
            Self::Unknown => Some(ExclusionReason::RouteHealthUnknown),
            Self::Exhausted => Some(ExclusionReason::AccountUnavailableNow),
            Self::Metered => Some(ExclusionReason::RouteUnavailableNow),
        }
    }
}

impl Evidence {
    /// The canonical route health these observations state, with each
    /// observation's coverage in the same order, or `None` when an observation
    /// is not traceable to one mode and one host revision, or a time is not
    /// one.
    fn health(&self) -> Option<(RouteHealth, Vec<Coverage>)> {
        if !exact(&self.mode) || !(1..=MAX_ROUTE_HEALTH_AGE_SECONDS).contains(&self.max_age_seconds)
        {
            return None;
        }
        let mut observations = Vec::with_capacity(self.observations.len());
        let mut coverage = Vec::with_capacity(self.observations.len());
        for observation in &self.observations {
            if !exact(&observation.mode) || !exact(&observation.revision) {
                return None;
            }
            observations.push(RouteObservation {
                account: observation.account.clone(),
                model: observation.model.clone(),
                effort: parse(&observation.effort)?,
                mode: Some(observation.mode.clone()),
                state: observation.state,
                observed_at: parse(&observation.observed_at)?,
                revision: observation.revision.clone(),
            });
            coverage.push(observation.coverage);
        }
        let health = RouteHealth {
            as_of: parse(&self.as_of)?,
            max_age_seconds: self.max_age_seconds,
            mode: Some(self.mode.clone()),
            observations,
        };
        Some((health, coverage))
    }
}

/// What the checks before any policy read admitted.
struct Request {
    intent: Intent,
    eligibility: Eligibility,
    health: RouteHealth,
    coverage: Vec<Coverage>,
}

/// Every reason the intent gives against one route the eligibility admitted,
/// so the receipt keeps them all, not only the first.
#[derive(Serialize)]
struct RouteCheck {
    step: u16,
    sub_step: u16,
    /// The host revision of the route's one observation, when exactly one.
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<Coverage>,
    /// The canonical health verdict, when it does not admit the route.
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<ExclusionReason>,
    beyond_verdict_step_limit: bool,
    /// Why the free fallback restriction holds an `openrouter/` route back.
    #[serde(skip_serializing_if = "Option::is_none")]
    fallback: Option<&'static str>,
    /// For a free fallback route, the last instant every earlier exhaustion
    /// proof holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    prerequisites_valid_until: Option<Timestamp>,
}

impl RouteCheck {
    /// The check of `route`, through the canonical observation lookup and the
    /// canonical health verdict, with the free fallback `standing` judged
    /// before the selection when `route` is an `openrouter/` one.
    fn of(
        route: &FleetRoute,
        health: &RouteHealth,
        coverage: &[Coverage],
        produces: Produces,
        standing: Standing,
    ) -> Self {
        let single = health.observation_of(&route.rung).ok();
        let fallback = match Fallback::of(&route.rung.model.0) {
            Fallback::Ordinary => Ok(None),
            Fallback::Free => standing.map(Some),
            Fallback::Paid => Err(FALLBACK_PAID),
        };
        Self {
            step: route.step,
            sub_step: route.sub_step,
            revision: single.map(|(_, observation)| observation.revision.clone()),
            coverage: single.and_then(|(index, _)| coverage.get(index).copied()),
            evidence: health.verdict(&route.rung),
            beyond_verdict_step_limit: beyond_verdict_step_limit(produces, route.step),
            fallback: fallback.err(),
            prerequisites_valid_until: fallback.ok().flatten(),
        }
    }

    /// The first reason, in the order evidence, coverage, step limit, free
    /// fallback.
    fn reason(&self) -> Option<ExclusionReason> {
        [
            self.evidence,
            self.coverage.and_then(Coverage::exclusion),
            self.beyond_verdict_step_limit
                .then_some(ExclusionReason::RouteUnavailableNow),
            self.fallback
                .is_some()
                .then_some(ExclusionReason::RouteUnavailableNow),
        ]
        .into_iter()
        .flatten()
        .next()
    }
}

/// The answer: a proposal carrying what a downstream owner needs to
/// correlate it, and never an authorization to act on it.
#[derive(Serialize)]
struct Proposal<'a> {
    native_actuation_authorized: bool,
    intent_id: &'a str,
    authority_generation: u64,
    material_source_revision: &'a str,
    policy_hash: &'a str,
    boundary: Boundary,
    produces: Produces,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<&'a RouteCheck>,
    checks: &'a [RouteCheck],
    selection: &'a FleetSelection,
}

/// Propose one route for one pending role intent, or refuse.
pub(super) fn resolve(
    tool: &'static ToolSpec,
    state_root: &Path,
    arguments: &serde_json::Value,
) -> ExitClass {
    let Request {
        intent,
        eligibility,
        health,
        coverage,
    } = match intake(arguments) {
        Ok(request) => request,
        Err(refusal) => return deny(tool, refusal),
    };
    let key = intent.binding_key.as_str();
    let resolution = match activated(state_root, key) {
        Ok(resolution) => resolution,
        Err(error) => return refuse(tool, &error),
    };
    if resolution.provenance.binding_key != key
        || resolution.provenance.policy_hash.as_str() != intent.policy_hash
    {
        return deny(tool, DRIFT);
    }
    let standing = fallback_standing(&resolution, &eligibility, &health, &coverage);
    let mut checks = Vec::new();
    let mut selection = resolution.select_with_guard(&eligibility, Some(&health), |route| {
        let check = RouteCheck::of(route, &health, &coverage, intent.produces, standing);
        let reason = check.reason();
        checks.push(check);
        reason.map_or(Ok(()), Err)
    });
    match activated(state_root, key) {
        Ok(again) if again == resolution => {}
        Ok(_) => return deny(tool, DRIFT),
        Err(error) => return refuse(tool, &error),
    }
    let chosen = selection
        .selected
        .as_ref()
        .map(|route| (route.step, route.sub_step));
    let evidence = checks
        .iter()
        .find(|check| Some((check.step, check.sub_step)) == chosen);
    // A free fallback route holds only while every earlier exhaustion proof
    // does: its validity ends at the earliest of them and its own.
    if let (Some(until), Some(validity)) = (
        evidence.and_then(|check| check.prerequisites_valid_until),
        selection.selected_validity.as_mut(),
    ) {
        validity.valid_until = earlier(validity.valid_until, until);
    }
    let proposal = Proposal {
        native_actuation_authorized: false,
        intent_id: &intent.intent_id,
        authority_generation: intent.authority_generation,
        material_source_revision: &intent.material_source_revision,
        policy_hash: &intent.policy_hash,
        boundary: intent.boundary,
        produces: intent.produces,
        evidence,
        checks: &checks,
        selection: &selection,
    };
    let Ok(document) = serde_json::to_value(&proposal) else {
        output::note("the pre-start proposal could not be rendered as JSON");
        return ExitClass::Unexpected;
    };
    answer(
        tool,
        selection.selected.is_some(),
        document,
        "proposal",
        "no route in the bound chain is eligible under the stated eligibility, evidence and pending role",
    )
}

/// Every check that needs neither the policy nor the state root, in order:
/// nothing is read for an intent that cannot start.
fn intake(arguments: &serde_json::Value) -> Result<Request, Refusal> {
    let text = |name: &str| arguments.get(name).and_then(serde_json::Value::as_str);
    let stated = |name: &str| arguments.get(name).is_some_and(|value| !value.is_null());
    if text("pending_role") != Some("stdin")
        || text("binding_key").is_none()
        || ["allocation", "planning_pair", "route_health"]
            .into_iter()
            .any(stated)
    {
        return Err(MODE);
    }
    let unavailable_accounts = set(arguments, "unavailable_accounts").ok_or(MODE)?;
    let mut excluded_vendors = set(arguments, "excluded_vendors").ok_or(MODE)?;
    let intent = read_intent().ok_or(INPUT)?;
    if text("binding_key") != Some(intent.binding_key.as_str())
        || !exact(&intent.binding_key)
        || !exact(&intent.intent_id)
        || !exact(&intent.material_source_revision)
        || !exact(&intent.policy_hash)
    {
        return Err(INPUT);
    }
    if !kontor_fleet::is_binding_key_shape(&intent.binding_key) {
        return Err(KEY);
    }
    if !intent.boundary.startable() {
        return Err(BOUNDARY);
    }
    if intent.attempts_remaining == 0 || intent.budget_remaining == 0 {
        return Err(EXHAUSTED);
    }
    match (intent.produces, &intent.author_vendor, intent.actor_rung) {
        (Produces::Work, None, None) => {}
        (Produces::Verdict, Some(vendor), Some(rung))
            if kontor_fleet::is_vendor_id(vendor) && rung.may_write_verdict() =>
        {
            excluded_vendors.insert(vendor.clone());
        }
        _ => return Err(VERDICT),
    }
    let (health, coverage) = intent.evidence.health().ok_or(INPUT)?;
    Ok(Request {
        intent,
        eligibility: Eligibility {
            unavailable_accounts,
            excluded_vendors,
        },
        health,
        coverage,
    })
}

/// Until when a free fallback route may be proposed, or why it may not,
/// judged once before the selection from the resolution and the intent alone.
///
/// The `openrouter/` entries, counting those the policy removed, must be
/// exactly the chain's final step after at least one earlier step. Every
/// earlier entry must then be a resolved route, outside the stated
/// eligibility's exclusions, proved exhausted; a policy removal is never
/// proof. The standing ends at the earliest proof.
fn fallback_standing(
    resolution: &FleetResolution,
    eligibility: &Eligibility,
    health: &RouteHealth,
    coverage: &[Coverage],
) -> Standing {
    let restricted = |model: &str| Fallback::of(model) != Fallback::Ordinary;
    let mut entries: Vec<(u16, bool)> = resolution
        .routes
        .iter()
        .map(|route| (route.step, restricted(route.rung.model.0.as_str())))
        .chain(
            resolution
                .excluded
                .iter()
                .map(|removed| (removed.step, restricted(removed.model.as_str()))),
        )
        .collect();
    // A policy removal has no position inside its step, and the group check
    // answers the same under any order inside a step, so sorting by step is
    // enough.
    entries.sort_by_key(|&(step, _)| step);
    let group = final_group(&entries)
        .filter(|&(_, final_step)| final_step)
        .and_then(|(start, _)| entries.get(start))
        .map(|&(step, _)| step)
        .ok_or(FALLBACK_ORDER)?;
    if resolution
        .excluded
        .iter()
        .any(|removed| removed.step < group)
    {
        return Err(EXHAUSTION_UNPROVEN);
    }
    earliest(
        resolution
            .routes
            .iter()
            .filter(|route| route.step < group)
            .map(|route| exhausted_until(route, eligibility, health, coverage)),
    )
    .ok_or(EXHAUSTION_UNPROVEN)
}

/// Until when `route` is proved exhausted: outside the stated eligibility's
/// exclusions, with one exact, fresh observation that says `unavailable` and
/// whose coverage is `exhausted`. Either flag alone, and a missing, ambiguous,
/// future, stale or metered observation, proves nothing.
fn exhausted_until(
    route: &FleetRoute,
    eligibility: &Eligibility,
    health: &RouteHealth,
    coverage: &[Coverage],
) -> Option<Timestamp> {
    let (index, _) = health.observation_of(&route.rung).ok()?;
    let excluded = eligibility
        .unavailable_accounts
        .contains(&route.rung.provider.0)
        || eligibility.excluded_vendors.contains(&route.vendor);
    if excluded || !matches!(coverage.get(index), Some(Coverage::Exhausted)) {
        return None;
    }
    health
        .unavailable_until(&route.rung)
        .map(|validity| validity.valid_until)
}

/// The activated resolution of `key`, through the shared verified reader.
fn activated(state_root: &Path, key: &str) -> Result<FleetResolution, FleetError> {
    kontor_fleet_activation::load(state_root).and_then(|bundle| bundle.resolve(key))
}

/// One intent from standard input, refused past [`MAX_INTENT_BYTES`].
fn read_intent() -> Option<Intent> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_INTENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > MAX_INTENT_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// A stated text-array argument, empty when absent, `None` when malformed.
fn set(arguments: &serde_json::Value, name: &str) -> Option<BTreeSet<String>> {
    match arguments.get(name) {
        None | Some(serde_json::Value::Null) => Some(BTreeSet::new()),
        Some(value) => serde_json::from_value(value.clone()).ok(),
    }
}

/// `value` as the canonical type of the field it fills.
fn parse<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> Option<T> {
    serde_json::from_value(value.clone()).ok()
}

/// One refusal of this path, as the CLI's local refusal document.
fn deny(tool: &'static ToolSpec, (rule, action): Refusal) -> ExitClass {
    output::emit_local(tool.name, "invalid_request", rule, action)
}

/// Whether `text` is stated as itself: not blank, without surrounding
/// whitespace.
fn exact(text: &str) -> bool {
    !text.is_empty() && text.trim() == text
}

/// Whether a route at chain `step` is past the verdict step ceiling for a
/// seat producing `produces`. Work has no ceiling.
fn beyond_verdict_step_limit(produces: Produces, step: u16) -> bool {
    matches!(produces, Produces::Verdict) && step > VERDICT_RUNG_LIMIT
}

#[cfg(test)]
mod tests {
    use super::{Produces, VERDICT_RUNG_LIMIT, beyond_verdict_step_limit};

    #[test]
    fn the_verdict_step_ceiling_caps_verdicts_and_never_work() {
        for step in 1..=3 {
            assert_eq!(
                beyond_verdict_step_limit(Produces::Verdict, step),
                step > VERDICT_RUNG_LIMIT
            );
            assert!(!beyond_verdict_step_limit(Produces::Work, step));
        }
        assert!(!beyond_verdict_step_limit(Produces::Verdict, 1));
        assert!(!beyond_verdict_step_limit(
            Produces::Verdict,
            VERDICT_RUNG_LIMIT
        ));
        assert!(beyond_verdict_step_limit(
            Produces::Verdict,
            VERDICT_RUNG_LIMIT + 1
        ));
        assert_eq!(VERDICT_RUNG_LIMIT, 2);
        assert!(!beyond_verdict_step_limit(Produces::Verdict, 2));
        assert!(beyond_verdict_step_limit(Produces::Verdict, 3));
    }
}
