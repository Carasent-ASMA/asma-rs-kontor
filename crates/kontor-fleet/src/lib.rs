//! `kontor-fleet` — the one fleet policy parser, validator and route resolver.
//!
//! A fleet policy names model domains, models, ordered chains and the seat keys
//! bound to them. This crate reads that YAML, enforces every rule on it, and
//! turns a bound seat key into its ordered routes. Nothing here touches the
//! filesystem, a store or a runtime: the daemon owns reading, activation,
//! history and decision evidence, and direct-mode orchestration reads the same
//! activated bytes through this same code. There is no second interpreter.
//!
//! Two schema versions are read:
//!
//! - **schema_version 1** is the live-fleet document of ASMA-8255. The rules
//!   are Appendix B of the live-fleet plan, copied verbatim and checked in table
//!   order so the first refusal is deterministic. [`FleetSnapshot::parse`] reads
//!   only this version and is what the unmigrated state-root `fleet.yml` uses.
//! - **schema_version 2** is its successor for one activated policy shared by
//!   both orchestration modes (ASMA-8280). It keeps every v1 section, rule and
//!   binding family and adds exactly one key family,
//!   `leadership/<core-team-revision-hash>/<role-slot-id>`, which only
//!   [`LeadershipKey::for_pinned_seat`] can build. [`FleetSnapshot::parse_policy`]
//!   reads either version and is what activation uses.

mod allocation;
pub mod host_routes;
mod leadership;
mod permissions;
mod providers;

use std::collections::{BTreeMap, BTreeSet};

use kontor_core::id::{ContentHash, RoleSlotId, SignedDuration, Timestamp};
use kontor_core::spec::{EffortLevel, ModelRef, ModelRung, ProviderRef};
use kontor_core::{DomainError, DomainResult};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value as YamlValue;

pub use allocation::{
    AllocationCandidate, AllocationConstraints, AllocationDiversity, AllocationExclusion,
    AllocationFailure, AllocationRole, AllocationSlot, ConsideredCandidate,
    INDEPENDENT_REVIEW_CAPPED_SEATS, INDEPENDENT_REVIEW_CAPPED_VENDOR,
    INDEPENDENT_REVIEW_TEMPLATE_ID, JointAllocation, SlotAllocation, VERDICT_RUNG_LIMIT, VendorCap,
    allocate, allocate_constrained, committee_constraints, committee_template_of,
};
pub use leadership::LeadershipKey;
pub use permissions::ConsultationPermissions;
pub use providers::{normalize_provider, provider_family};

/// Largest fleet document this build accepts, in bytes.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

/// Sanity ceiling on the number of steps in one chain.
pub const MAX_STEPS: usize = 16;

/// Sanity ceiling on the number of flattened routes in one chain.
pub const MAX_ROUTES: usize = 64;

/// The stable rule texts a refusal names.
///
/// `F04` and `V01`–`V30` are Appendix B of the live-fleet plan, verbatim. `V31`
/// and `V32` are the schema_version 2 successor's; `L01`–`L03` refuse a
/// leadership key whose pinned Core Team seat cannot be proved; `N01`–`N09`
/// refuse a named chain opportunity for a durable seat.
#[allow(
    missing_docs,
    reason = "each Appendix B constant is documented by the verbatim text it holds"
)]
pub mod rule {
    /// The document is larger than [`crate::MAX_FILE_BYTES`].
    pub const F04: &str = "fleet.yml exceeds 256 KiB";

    pub const V01: &str = "schema_version must be 1";
    pub const V02: &str = "a domain name must be a lowercase slug";
    pub const V03: &str = "a domain provider must be claude, codex, cursor or opencode";
    pub const V04: &str = "a domain must list at least one account";
    pub const V05: &str =
        "an account alias must be its domain's provider or start with the provider and a hyphen";
    pub const V06: &str = "a domain lists an account twice";
    pub const V07: &str =
        "domains that share an account must each declare a different model prefix";
    pub const V08: &str = "a model name must be a lowercase slug";
    pub const V09: &str = "a model names an unknown domain";
    pub const V10: &str = "a model id must be non-empty and start with its domain's model prefix";
    pub const V11: &str = "a model vendor must be a lowercase slug";
    pub const V12: &str = "a model effort is not in the runtime effort vocabulary";
    pub const V13: &str = "a model lists an effort twice";
    pub const V15: &str = "a chain name must be a lowercase slug";
    pub const V16: &str = "a chain must have 1 to 16 non-empty steps";
    pub const V17: &str = "a chain entry names an unknown model";
    pub const V18: &str = "a chain entry effort does not match the model's efforts";
    pub const V19: &str = "every entry in one step must use the same domain";
    pub const V20: &str = "a chain uses the same domain in two steps";
    pub const V21: &str = "a chain repeats a model";
    pub const V22: &str = "a chain flattens to more than 64 routes";
    pub const V23: &str =
        "a binding key must be team/<id>/<slot>, committee/<id>/<slot> or advisor/<id>";
    pub const V24: &str = "a binding names an unknown chain";
    pub const V25: &str =
        "a Committee, Advisor or independent seat chain may not use a model with vendor unknown";
    pub const V26: &str = "an unavailable domain is not declared";
    pub const V27: &str = "an unavailable account is not in any domain";
    pub const V28: &str = "a rule names a seat key that has no binding";
    pub const V29: &str = "a seat cannot be independent of itself";
    pub const V30: &str = "independent_of pairs must be two seats of the same team template";

    /// A policy names a schema this build does not read.
    pub const V31: &str = "schema_version must be 1 or 2";
    /// A published policy names a value that could identify or authenticate
    /// an account, or locate a provider home.
    pub const V33: &str = "a fleet policy value must not carry credential material, a filesystem path or an email address";
    /// A schema_version 2 binding key is outside the five families.
    pub const V32: &str = "a binding key must be team/<id>/<slot>, committee/<id>/<slot>, advisor/<id> or leadership/<core-team-revision-hash>/<role-slot-id>";

    /// Advisory text belongs only to a team present in the same policy.
    pub const V34: &str = "a team description must be one short line for a bound team";

    /// Policy bytes do not hash to the content address they are read under.
    pub const P07: &str = "a published fleet policy does not hash to its content address";
    /// Activated bytes validate under another schema than the record names.
    pub const A09: &str =
        "the activated fleet policy's schema_version differs from its activation record";

    /// The document handed in is not a canonical Core Team revision.
    pub const L01: &str =
        "a leadership key needs the canonical document of a complete Core Team revision";
    /// The slot is absent from, or repeated in, the pinned revision.
    pub const L02: &str =
        "a leadership seat must occur exactly once in its pinned Core Team revision";
    /// The seat's role is not the frozen role snapshot the revision pins.
    pub const L03: &str =
        "a leadership seat's role must match the frozen role snapshot of its slot";
    pub const N01: &str =
        "N01 the named-chain overlay is at most MAX_FILE_BYTES bytes and hashes to its pin";
    pub const N02: &str = "N02 the named-chain overlay is one YAML mapping without duplicate keys, holding only nonempty domains, models, chains, bindings and rules.independent_of sections of exact text keys and well-formed entries";
    pub const N03: &str = "N03 no named-chain overlay key names, or differs only in ASCII case from, an entry of the same base section";
    pub const N04: &str =
        "N04 the durable seat declaration is at most MAX_FILE_BYTES bytes and hashes to its pin";
    pub const N05: &str = "N05 the durable seat declaration is one YAML mapping without duplicate keys whose durable_seats sequence holds only exact name, workspace, role, model_chain, skill, decided_by and date rows, each name at most once across the whole roster";
    pub const N06: &str = "N06 exactly one durable seat row matches the requested name, workspace, role and model_chain";
    pub const N07: &str = "N07 a named chain is exactly one base chain, even in ASCII case, and no overlay binding names it";
    pub const N08: &str = "N08 every slot of a named chain resolves to one model, domain, account and effort, once, at ordinals that fit";
    pub const N09: &str = "N09 a durable seat row's selection is one fleet-order-v1 mapping of nonempty routes, each an exactly stated domain, provider, harness and mode with an included or after_exhaustion condition, one per domain even in ASCII case";
}

use rule::{
    A09, F04, P07, V01, V02, V03, V04, V05, V06, V07, V08, V09, V10, V11, V12, V13, V15, V16, V17,
    V18, V19, V20, V21, V22, V23, V24, V25, V26, V27, V28, V29, V30, V31, V32, V33, V34,
};

/// Why a fleet document could not be used as written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FleetError {
    /// The file exists but could not be read.
    #[error("the fleet configuration could not be read")]
    Read {
        /// The underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// A validated policy or its activation record could not be written.
    #[error("the fleet policy could not be written")]
    Write {
        /// The underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// The document is not valid YAML for schema version 1.
    #[error("the fleet configuration is not a valid schema_version 1 document")]
    Document,
    /// The policy is not valid YAML for a schema version this build reads.
    #[error("the fleet policy is not a valid schema_version 1 or 2 document")]
    PolicyDocument,
    /// The document is structurally valid but unsafe or contradictory.
    #[error("the fleet configuration is invalid: {rule}")]
    Invalid {
        /// The stable rule, never a configured value.
        rule: &'static str,
    },
}

/// Which entry point is reading: the v1-only `fleet.yml` or a published policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reader {
    Fleet,
    Policy,
}

/// The schema a document was validated under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Schema {
    V1,
    V2,
}

impl Schema {
    fn accepts_key(self, key: &str) -> bool {
        match self {
            Self::V1 => is_binding_key(key),
            Self::V2 => is_binding_key(key) || is_leadership_key(key),
        }
    }

    fn key_rule(self) -> &'static str {
        match self {
            Self::V1 => V23,
            Self::V2 => V32,
        }
    }
}

/// Whether `key` has a shape a schema version 2 policy accepts as a binding
/// key: `team/<template>/<slot>`, `committee/<template>/<seat>`,
/// `advisor/<profile>` or `leadership/<core-team-revision-hash>/<role-slot-id>`.
///
/// Pure: it reads no policy and says nothing about whether any policy binds
/// `key`. No schema version 1 or 2 policy can bind a key it refuses.
#[must_use]
pub fn is_binding_key_shape(key: &str) -> bool {
    Schema::V2.accepts_key(key)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FleetDocument {
    schema_version: u32,
    domains: BTreeMap<String, DomainSpec>,
    #[serde(default)]
    unavailable: UnavailableSpec,
    models: BTreeMap<String, ModelSpec>,
    /// chain name -> ordered steps -> entries written `model` or `model@effort`
    chains: BTreeMap<String, Vec<Vec<String>>>,
    bindings: BTreeMap<String, String>,
    // Preserve scalar types and reject duplicate keys. Only the lead reads this prose.
    #[serde(default)]
    team_descriptions: serde_yaml_ng::Mapping,
    #[serde(default)]
    rules: RulesSpec,
    #[serde(default)]
    consultation_permissions: Vec<permissions::PermissionSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DomainSpec {
    provider: String,
    accounts: Vec<String>,
    #[serde(default)]
    model_prefix: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelSpec {
    domain: String,
    id: String,
    vendor: String,
    #[serde(default)]
    efforts: Vec<String>,
    #[serde(default)]
    vision: bool,
    #[serde(default)]
    calibrated: bool,
    #[serde(default)]
    permission_eligible: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct UnavailableSpec {
    #[serde(default)]
    domains: Vec<String>,
    #[serde(default)]
    accounts: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RulesSpec {
    #[serde(default)]
    calibration_required: Vec<String>,
    #[serde(default)]
    vision_required: Vec<String>,
    #[serde(default)]
    independent_of: BTreeMap<String, String>,
}

/// One admissible flattened route of a fleet chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FleetRoute {
    /// The exact account alias, model and effort.
    pub rung: ModelRung,
    /// The chain step, counted from one.
    pub step: u16,
    /// The route's position inside its step, counted from one.
    pub sub_step: u16,
    /// The model's maker.
    pub vendor: String,
}

/// Which policy bytes and which binding produced a resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FleetProvenance {
    /// SHA-256 of exactly the policy bytes that were validated.
    pub policy_hash: ContentHash,
    /// The schema those bytes were validated under.
    pub schema_version: u32,
    /// The seat key that was looked up.
    pub binding_key: String,
    /// The chain that key is bound to.
    pub chain: String,
}

/// The ordered routes one bound seat key may walk, and where they came from.
///
/// `routes` may be empty when the unavailable, calibration and vision rules
/// removed every route; the caller turns that into its placement refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FleetResolution {
    /// The exact policy and binding that selected these routes.
    pub provenance: FleetProvenance,
    /// Model-major, then account, in declared order.
    pub routes: Vec<FleetRoute>,
    /// What the policy itself removed from the chain, and why, in chain order.
    pub excluded: Vec<PolicyExclusion>,
}

/// Why a chain entry offers no route, or why a route was passed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    /// The policy lists the model's domain under `unavailable.domains`.
    UnavailableDomain,
    /// The policy lists the account under `unavailable.accounts`.
    UnavailableAccount,
    /// The seat is calibration-scoped and the model is not calibrated.
    NotCalibrated,
    /// The seat is vision-scoped and the model has no vision.
    NoVision,
    /// The caller observed the account unavailable for this selection.
    AccountUnavailableNow,
    /// The seat must avoid the model's vendor for this selection.
    VendorExcluded,
    /// Route health was stated and no observation covers this route.
    RouteUnobserved,
    /// The route's health is unknown: the read could not tell, several
    /// observations cover the route, or the one that does is dated after the
    /// selection.
    RouteHealthUnknown,
    /// The route's observation is older than the stated maximum age.
    RouteHealthStale,
    /// The route was observed unable to take a seat now.
    RouteUnavailableNow,
}

/// One chain entry, or one of its accounts, that the policy removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PolicyExclusion {
    /// The chain step, counted from one.
    pub step: u16,
    /// The provider-native model id.
    pub model: String,
    /// The account alias, when one account alone was removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Why it offers no route.
    pub reason: ExclusionReason,
}

/// The runtime facts one selection is made under. None of this is policy:
/// it is what the caller observes now, stated explicitly so the choice can be
/// reproduced from the receipt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Eligibility {
    /// Account aliases that cannot take a seat right now — exhausted, signed
    /// out or blocked by an operator.
    pub unavailable_accounts: BTreeSet<String>,
    /// Vendors the seat must avoid, such as the vendor of the seat it must be
    /// independent of.
    pub excluded_vendors: BTreeSet<String>,
}

/// The longest [`RouteHealth::max_age_seconds`] a caller may state.
pub const MAX_ROUTE_HEALTH_AGE_SECONDS: u32 = 3600;

/// What one host read said about one route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteHealthState {
    /// The read positively showed the route can take a seat.
    Available,
    /// The read showed the route cannot take a seat.
    Unavailable,
    /// The read could not tell.
    Unknown,
}

/// One observation of one exact route: its account, model and effort, under
/// the permission mode the seat would keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteObservation {
    /// The account alias the route runs on.
    pub account: String,
    /// The provider-native model id.
    pub model: String,
    /// The raw effort, or none when the route exposes no lever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortLevel>,
    /// The permission mode the read holds for, or none when it is not
    /// mode-specific.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// What the read said.
    pub state: RouteHealthState,
    /// When the read was made.
    pub observed_at: Timestamp,
    /// The host evidence the read came from, so it can be traced.
    pub revision: String,
}

/// Positive per-route health for one selection, as the caller observed it.
///
/// Without it a selection is negative-only: every route the [`Eligibility`]
/// does not exclude is admitted. With it, a route is admitted only on exactly
/// one observation of its account, model, effort and `mode` that says
/// `available` and is at most `max_age_seconds` old at `as_of`. No
/// observation, several, an `unknown` one, a stale one or one dated after
/// `as_of` is not availability, and neither is an empty exclusion set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteHealth {
    /// The instant the selection is judged at. It is stated, never read from
    /// a clock, so the receipt reproduces the choice.
    pub as_of: Timestamp,
    /// How old, in seconds before `as_of`, an observation may be and still
    /// count.
    pub max_age_seconds: u32,
    /// The permission mode the seat keeps; only an observation of this mode
    /// counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The observations, in any order.
    pub observations: Vec<RouteObservation>,
}

impl RouteHealth {
    /// Why the observations do not admit `rung`, or `None` when they do.
    #[must_use]
    pub fn verdict(&self, rung: &ModelRung) -> Option<ExclusionReason> {
        self.admit(rung).err()
    }

    /// The one observation that covers `rung` exactly — its account, model
    /// and effort, under this health's mode — with its index, or why there is
    /// not exactly one. Every lookup of a route's evidence goes through here.
    pub fn observation_of(
        &self,
        rung: &ModelRung,
    ) -> Result<(usize, &RouteObservation), ExclusionReason> {
        let mut covering = self
            .observations
            .iter()
            .enumerate()
            .filter(|(_, observation)| {
                observation.account == rung.provider.0
                    && observation.model == rung.model.0
                    && observation.effort == rung.effort
                    && observation.mode == self.mode
            });
        match (covering.next(), covering.next()) {
            (Some(found), None) => Ok(found),
            (None, _) => Err(ExclusionReason::RouteUnobserved),
            (Some(_), Some(_)) => Err(ExclusionReason::RouteHealthUnknown),
        }
    }

    /// The validity of the one observation that covers `rung` when it says
    /// `available`, is not dated after `as_of` and is at most
    /// `max_age_seconds` old there: the admission every selection shares.
    ///
    /// # Errors
    ///
    /// Why the route is not admitted: no observation, several, a future or
    /// stale one, or one that says `unavailable` or `unknown`.
    pub fn admit(&self, rung: &ModelRung) -> Result<RouteValidity, ExclusionReason> {
        let observation = self.fresh(rung)?;
        match observation.state {
            RouteHealthState::Available => self.validity(observation),
            RouteHealthState::Unavailable => Err(ExclusionReason::RouteUnavailableNow),
            RouteHealthState::Unknown => Err(ExclusionReason::RouteHealthUnknown),
        }
    }

    /// The validity of the one fresh observation that covers `rung` and says
    /// `unavailable`: explicit evidence that the route cannot take a seat now.
    /// No observation, several, a future, stale, `available` or `unknown` one
    /// is never that evidence.
    #[must_use]
    pub fn unavailable_until(&self, rung: &ModelRung) -> Option<RouteValidity> {
        let observation = self.fresh(rung).ok()?;
        if observation.state == RouteHealthState::Unavailable {
            self.validity(observation).ok()
        } else {
            None
        }
    }

    /// The one observation that covers `rung`, when it is not dated after
    /// `as_of` and is at most `max_age_seconds` old there.
    fn fresh(&self, rung: &ModelRung) -> Result<&RouteObservation, ExclusionReason> {
        let (_, observation) = self.observation_of(rung)?;
        let age = self.as_of.duration_since(observation.observed_at);
        if age.is_negative() {
            Err(ExclusionReason::RouteHealthUnknown)
        } else if age > SignedDuration::from_secs(i64::from(self.max_age_seconds)) {
            Err(ExclusionReason::RouteHealthStale)
        } else {
            Ok(observation)
        }
    }

    /// From `observation`'s instant to `max_age_seconds` after it.
    fn validity(&self, observation: &RouteObservation) -> Result<RouteValidity, ExclusionReason> {
        Ok(RouteValidity {
            observed_at: observation.observed_at,
            valid_until: observation
                .observed_at
                .checked_add(SignedDuration::from_secs(i64::from(self.max_age_seconds)))
                .map_err(|_| ExclusionReason::RouteHealthUnknown)?,
        })
    }
}

/// Inclusive validity of the exact positive observation admitted by the selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RouteValidity {
    /// The selected observation's instant, before which it is not evidence.
    pub observed_at: Timestamp,
    /// Last instant at which this observation admits the route, without another selection.
    pub valid_until: Timestamp,
}

/// One route a selection considered, and why it was passed over if it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsideredRoute {
    /// The route, in chain order.
    pub route: FleetRoute,
    /// `None` for the route selected or any eligible route after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded: Option<ExclusionReason>,
}

/// The policy's choice for one seat under stated eligibility: what a launch
/// receipt records.
///
/// `selected` is the first route in chain order that the eligibility admits;
/// `None` is the defined block result, and `considered` then says why every
/// route was passed over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FleetSelection {
    /// The exact policy and binding the choice came from.
    pub provenance: FleetProvenance,
    /// The eligibility the choice was made under.
    pub eligibility: Eligibility,
    /// The route health the choice was made under, when one was stated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_health: Option<RouteHealth>,
    /// The chosen route, or `None` when nothing is eligible.
    pub selected: Option<FleetRoute>,
    /// Bound to the selected positive observation; absent for blocked or negative-only selections.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_validity: Option<RouteValidity>,
    /// Every resolved route, in chain order, with its verdict.
    pub considered: Vec<ConsideredRoute>,
    /// What the policy removed before any selection.
    pub excluded_by_policy: Vec<PolicyExclusion>,
}

/// Untrusted document bytes and the canonical content hash they must have.
#[derive(Debug, Clone, Copy)]
pub struct PinnedDocument<'a> {
    /// The exact bytes the caller read.
    pub bytes: &'a str,
    /// The canonical content hash the bytes must hash to.
    pub pin: &'a str,
}

impl<'a> PinnedDocument<'a> {
    /// The bytes and their hash, when they are at most [`MAX_FILE_BYTES`] long
    /// and hash to the pin.
    fn verified(self) -> Option<(&'a str, ContentHash)> {
        let bounded = u64::try_from(self.bytes.len()).is_ok_and(|length| length <= MAX_FILE_BYTES);
        if !bounded {
            return None;
        }
        let hash = ContentHash::of(self.bytes.as_bytes());
        (hash.as_str() == self.pin).then_some((self.bytes, hash))
    }
}

/// The durable seat a named chain is asked for: the exact identity one
/// declaration row must match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurableSeatRequest {
    /// The seat's name.
    pub name: String,
    /// The workspace the seat belongs to.
    pub workspace: String,
    /// The seat's role.
    pub role: String,
    /// The base chain the seat asks to walk.
    pub model_chain: String,
}

/// One row of a durable seat declaration, as declared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DurableSeat {
    /// The seat's name.
    pub name: String,
    /// The workspace the seat belongs to.
    pub workspace: String,
    /// The seat's role.
    pub role: String,
    /// The base chain the seat may walk.
    pub model_chain: String,
    /// The skill the seat runs.
    pub skill: String,
    /// Who decided the seat is durable.
    pub decided_by: String,
    /// When that was decided, as declared.
    pub date: String,
    /// The fleet order this seat opts into, when its row selects one. A row
    /// without it keeps the original grammar. A requested constraint only, it
    /// grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<FleetOrder>,
}

impl DurableSeat {
    fn is_well_formed(&self) -> bool {
        [
            &self.name,
            &self.workspace,
            &self.role,
            &self.model_chain,
            &self.skill,
            &self.decided_by,
            &self.date,
        ]
        .into_iter()
        .map(String::as_str)
        .all(is_stated_text)
    }

    fn answers(&self, request: &DurableSeatRequest) -> bool {
        self.name == request.name
            && self.workspace == request.workspace
            && self.role == request.role
            && self.model_chain == request.model_chain
    }
}

/// The only fleet order grammar version.
pub const FLEET_ORDER_V1: &str = "fleet-order-v1";

/// A durable seat's opt-in to walking its whole named chain under one rule
/// per exact domain. It is a requested constraint, never authority: every
/// slot still needs its host route, evidence and every check, and nothing
/// here launches, funds or authorizes anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FleetOrder {
    /// The grammar version, exactly [`FLEET_ORDER_V1`].
    pub version: String,
    /// One rule per exact domain, in any order; the chain keeps its own.
    pub routes: Vec<RouteRule>,
}

/// What every slot of one exact domain requires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RouteRule {
    /// The exact policy domain the rule applies to.
    pub domain: String,
    /// The provider that both the slot's canonical domain and its resolved
    /// host route must name.
    pub provider: String,
    /// The working harness the resolved host route must name.
    pub harness: String,
    /// The actual permission mode the route's evidence must be observed under.
    pub mode: String,
    /// When a slot of the domain may be walked.
    pub condition: RouteCondition,
}

/// When a fleet order walks a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteCondition {
    /// In chain order, on included coverage.
    Included,
    /// Only once every earlier slot's exhaustion is explicitly proved.
    AfterExhaustion,
}

impl FleetOrder {
    /// The rule for exactly `domain`, if the order states one.
    #[must_use]
    pub fn rule_for(&self, domain: &str) -> Option<&RouteRule> {
        self.routes.iter().find(|rule| rule.domain == domain)
    }

    /// Version v1, at least one route, every text stated exactly, and one rule
    /// per domain even in ASCII case.
    fn is_well_formed(&self) -> bool {
        self.version == FLEET_ORDER_V1
            && !self.routes.is_empty()
            && self.routes.iter().enumerate().all(|(index, rule)| {
                [&rule.domain, &rule.provider, &rule.harness, &rule.mode]
                    .into_iter()
                    .map(String::as_str)
                    .all(is_stated_text)
                    && !self
                        .routes
                        .iter()
                        .take(index)
                        .any(|earlier| earlier.domain.eq_ignore_ascii_case(&rule.domain))
            })
    }
}
/// One slot of a named chain: every account of every model entry, blocked
/// ones included, at its original ordinals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ChainSlot {
    /// The native route: the account alias, exact model id and effort; the
    /// step from one; the sub-step from one across the step's entries
    /// model-major, then accounts, counting every account; and the vendor.
    pub route: FleetRoute,
    /// The account's position in its domain's declared accounts, from one.
    pub account_ordinal: u16,
    /// The model's alias in the policy, as the chain entry names it.
    pub alias: String,
    /// The model's domain.
    pub domain: String,
    /// The domain's provider, as the validated policy states it.
    pub provider: String,
    /// Why the policy itself blocks this slot, if it does: an unavailable
    /// domain or account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<ExclusionReason>,
}

/// Which documents and which declaration row produced a named chain
/// opportunity. No binding key is involved: a named chain never forges one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct NamedChainProvenance {
    /// SHA-256 of exactly the base policy bytes that were validated.
    pub policy_hash: ContentHash,
    /// The schema the base policy was validated under.
    pub schema_version: u32,
    /// SHA-256 of exactly the overlay bytes, equal to their pin.
    pub overlay_hash: ContentHash,
    /// SHA-256 of exactly the declaration bytes, equal to their pin.
    pub declaration_hash: ContentHash,
    /// The one declaration row that matched; its `model_chain` is the chain.
    pub seat: DurableSeat,
}

/// The named chain opportunity of one durable seat: the verified base chain
/// its declaration row names, projected slot by slot. Only
/// [`FleetSnapshot::named_chain`] builds one, so its slots are the policy's,
/// in the policy's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedChainResolution {
    provenance: NamedChainProvenance,
    slots: Vec<ChainSlot>,
}

impl NamedChainResolution {
    /// Which documents and which declaration row produced this opportunity.
    #[must_use]
    pub fn provenance(&self) -> &NamedChainProvenance {
        &self.provenance
    }

    /// Every slot of the chain in chain order, blocked ones included: the
    /// projection an adapter's ordered slots are checked against.
    #[must_use]
    pub fn projection(&self) -> &[ChainSlot] {
        &self.slots
    }

    /// Choose the first slot, in chain order, that the policy does not block,
    /// the eligibility admits, `guard` passes and a stated `health` admits,
    /// through the same walk as [`FleetResolution::select_with_guard`].
    ///
    /// The guard can only exclude: a slot blocked or excluded before it never
    /// reaches it, and every slot is recorded with its verdict.
    #[must_use]
    pub fn select_with_guard(
        &self,
        eligibility: &Eligibility,
        health: Option<&RouteHealth>,
        guard: impl FnMut(&FleetRoute) -> Result<(), ExclusionReason>,
    ) -> NamedChainSelection {
        let routes: Vec<FleetRoute> = self.slots.iter().map(|slot| slot.route.clone()).collect();
        let blocked = |index: usize| self.slots.get(index).and_then(|slot| slot.blocked);
        let choice = choose(&routes, blocked, eligibility, health, guard);
        NamedChainSelection {
            provenance: self.provenance.clone(),
            eligibility: eligibility.clone(),
            route_health: health.cloned(),
            selected: choice
                .selected
                .and_then(|index| self.slots.get(index))
                .cloned(),
            selected_validity: choice.validity,
            considered: self
                .slots
                .iter()
                .zip(choice.considered)
                .map(|(slot, considered)| ConsideredSlot {
                    slot: slot.clone(),
                    excluded: considered.excluded,
                })
                .collect(),
        }
    }
}

/// One slot a named selection considered, and why it was passed over if it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ConsideredSlot {
    /// The slot, in chain order.
    pub slot: ChainSlot,
    /// `None` for the slot selected or any eligible slot after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded: Option<ExclusionReason>,
}

/// A named chain's choice for one durable seat: a typed proposal only, which
/// authorizes nothing. `selected` is `None` for the defined block result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NamedChainSelection {
    provenance: NamedChainProvenance,
    eligibility: Eligibility,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_health: Option<RouteHealth>,
    selected: Option<ChainSlot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_validity: Option<RouteValidity>,
    considered: Vec<ConsideredSlot>,
}

impl NamedChainSelection {
    /// The documents and declaration row the choice came from.
    #[must_use]
    pub fn provenance(&self) -> &NamedChainProvenance {
        &self.provenance
    }

    /// The eligibility the choice was made under.
    #[must_use]
    pub fn eligibility(&self) -> &Eligibility {
        &self.eligibility
    }

    /// The route health the choice was made under, when one was stated.
    #[must_use]
    pub fn route_health(&self) -> Option<&RouteHealth> {
        self.route_health.as_ref()
    }

    /// The chosen slot, or `None` when nothing is eligible.
    #[must_use]
    pub fn selected(&self) -> Option<&ChainSlot> {
        self.selected.as_ref()
    }

    /// Bound to the selected positive observation, when one was stated.
    #[must_use]
    pub fn selected_validity(&self) -> Option<&RouteValidity> {
        self.selected_validity.as_ref()
    }

    /// Every slot, in chain order, with its verdict.
    #[must_use]
    pub fn considered(&self) -> &[ConsideredSlot] {
        &self.considered
    }
}

/// What one walk over ordered routes chose: the index of the first admitted
/// route, its positive validity, and every route's verdict in order.
struct Choice {
    selected: Option<usize>,
    validity: Option<RouteValidity>,
    considered: Vec<ConsideredRoute>,
}

/// The one selection walk every path shares. A route is passed over, in this
/// order, when `blocked` names a reason for its index, the eligibility
/// excludes it, `guard` refuses it, or a stated `health` does not admit it.
/// `guard` sees each route nothing before it excluded, once, in order, also
/// after a route is selected, so the considered list stays complete.
fn choose(
    routes: &[FleetRoute],
    blocked: impl Fn(usize) -> Option<ExclusionReason>,
    eligibility: &Eligibility,
    health: Option<&RouteHealth>,
    mut guard: impl FnMut(&FleetRoute) -> Result<(), ExclusionReason>,
) -> Choice {
    let mut selected = None;
    let mut validity = None;
    let considered = routes
        .iter()
        .enumerate()
        .map(|(index, route)| {
            let admission = if let Some(reason) = blocked(index) {
                Err(reason)
            } else if eligibility
                .unavailable_accounts
                .contains(&route.rung.provider.0)
            {
                Err(ExclusionReason::AccountUnavailableNow)
            } else if eligibility.excluded_vendors.contains(&route.vendor) {
                Err(ExclusionReason::VendorExcluded)
            } else if let Err(reason) = guard(route) {
                Err(reason)
            } else {
                health.map(|health| health.admit(&route.rung)).transpose()
            };
            if let Ok(admitted) = &admission
                && selected.is_none()
            {
                selected = Some(index);
                validity = admitted.clone();
            }
            ConsideredRoute {
                route: route.clone(),
                excluded: admission.err(),
            }
        })
        .collect();
    Choice {
        selected,
        validity,
        considered,
    }
}

impl FleetSnapshot {
    /// The named chain opportunity of one durable seat, against this validated
    /// base policy.
    ///
    /// `overlay` is the separately pinned overlay an external adapter accepts
    /// beside the base. It is verified, never merged: it must be bounded, hash
    /// to its pin, be one YAML mapping without duplicate keys, and hold only
    /// nonempty `domains`, `models`, `chains`, `bindings` and
    /// `rules.independent_of` sections whose keys are disjoint from the base's,
    /// even in ASCII case, and none of whose bindings names the chain.
    /// `declaration` is the separately pinned durable seat declaration; exactly
    /// one of its well-formed `durable_seats` rows must match `request`. The
    /// chain must be exactly one base chain. Nothing here reads a file, grants
    /// a permission or makes a binding.
    ///
    /// # Errors
    ///
    /// [`FleetError::Invalid`] naming the first failed rule: `V10` first, for a
    /// base model whose `id` the document did not write as a string with text
    /// in it, at whatever step a chain names the model; then, in the order
    /// `N01`–`N03` and `N07` for the overlay, where a model entry needs such an
    /// `id` too; `N04`, then `N09` and `N05` row by row, then `N06` for the
    /// declaration; `N07` for the chain and `N08` for its slots. A row's
    /// `selection`, when present, is one requested fleet order; it grants
    /// nothing. [`FleetError::PolicyDocument`] when the base bytes are not one
    /// YAML value without duplicate keys.
    pub fn named_chain(
        &self,
        overlay: PinnedDocument<'_>,
        declaration: PinnedDocument<'_>,
        request: &DurableSeatRequest,
    ) -> Result<NamedChainResolution, FleetError> {
        self.verify_model_ids()?;
        let (overlay, overlay_hash) = overlay.verified().ok_or_else(|| invalid(rule::N01))?;
        self.verify_overlay(overlay, &request.model_chain)?;
        let (declaration, declaration_hash) =
            declaration.verified().ok_or_else(|| invalid(rule::N04))?;
        let seat = durable_seat(declaration, request)?;
        let chain = self.base_chain(&seat.model_chain)?;
        let slots = self.chain_slots(chain)?;
        Ok(NamedChainResolution {
            provenance: NamedChainProvenance {
                policy_hash: self.hash.clone(),
                schema_version: self.document.schema_version,
                overlay_hash,
                declaration_hash,
                seat,
            },
            slots,
        })
    }

    /// Hold every base model's `id` to how the document wrote it: an actual
    /// YAML string with text in it. The typed reader coerces a plain `17`,
    /// `true`, `null` or `~` into text, so the written value is read here,
    /// before the overlay or any slot, whichever step names the model.
    fn verify_model_ids(&self) -> Result<(), FleetError> {
        let root: YamlValue =
            serde_yaml_ng::from_str(&self.raw).map_err(|_| FleetError::PolicyDocument)?;
        let written = root
            .get("models")
            .and_then(YamlValue::as_mapping)
            .is_some_and(|models| {
                models
                    .values()
                    .all(|model| model.get("id").is_some_and(is_model_id))
            });
        if written { Ok(()) } else { Err(invalid(V10)) }
    }

    fn verify_overlay(&self, overlay: &str, chain: &str) -> Result<(), FleetError> {
        let malformed = || invalid(rule::N02);
        let root: YamlValue = serde_yaml_ng::from_str(overlay).map_err(|_| malformed())?;
        let sections = root
            .as_mapping()
            .filter(|sections| !sections.is_empty())
            .ok_or_else(malformed)?;
        let base = &self.document;
        for (section, entries) in sections {
            match section.as_str() {
                Some("domains") => overlay_section(entries, &base.domains, is_entry_mapping)?,
                Some("models") => overlay_section(entries, &base.models, is_entry_model)?,
                Some("chains") => overlay_section(entries, &base.chains, is_entry_chain)?,
                Some("bindings") => {
                    overlay_section(entries, &base.bindings, is_entry_text)?;
                    let binds_chain = entries.as_mapping().is_some_and(|bindings| {
                        bindings
                            .values()
                            .any(|target| target.as_str() == Some(chain))
                    });
                    if binds_chain {
                        return Err(invalid(rule::N07));
                    }
                }
                Some("rules") => {
                    let independent_of = entries
                        .as_mapping()
                        .filter(|rules| rules.len() == 1)
                        .and_then(|rules| rules.get("independent_of"))
                        .ok_or_else(malformed)?;
                    overlay_section(independent_of, &base.rules.independent_of, is_entry_text)?;
                }
                _ => return Err(malformed()),
            }
        }
        Ok(())
    }

    fn base_chain(&self, name: &str) -> Result<&[Vec<String>], FleetError> {
        let chains = &self.document.chains;
        let alike = chains
            .keys()
            .filter(|chain| chain.eq_ignore_ascii_case(name))
            .count();
        match chains.get(name) {
            Some(chain) if alike == 1 => Ok(chain.as_slice()),
            _ => Err(invalid(rule::N07)),
        }
    }

    /// Every slot of `chain`, blocked ones included, at original ordinals.
    fn chain_slots(&self, chain: &[Vec<String>]) -> Result<Vec<ChainSlot>, FleetError> {
        let broken = || invalid(rule::N08);
        let document = &self.document;
        let mut slots: Vec<ChainSlot> = Vec::new();
        for (index, step) in chain.iter().enumerate() {
            let step_number = index
                .checked_add(1)
                .and_then(|number| u16::try_from(number).ok())
                .ok_or_else(broken)?;
            let mut sub_step = 0u16;
            for entry in step {
                let (name, effort_text) = entry_parts(entry);
                let model = document.models.get(name).ok_or_else(broken)?;
                let domain = document.domains.get(&model.domain).ok_or_else(broken)?;
                let domain_blocked = document.unavailable.domains.contains(&model.domain);
                let mut account_ordinal = 0u16;
                for account in &domain.accounts {
                    sub_step = sub_step.checked_add(1).ok_or_else(broken)?;
                    account_ordinal = account_ordinal.checked_add(1).ok_or_else(broken)?;
                    let rung = ModelRung {
                        provider: ProviderRef(account.clone()),
                        model: ModelRef(model.id.clone()),
                        effort: effort_text
                            .map(parse_effort)
                            .transpose()
                            .map_err(|_| broken())?,
                    };
                    if slots.iter().any(|slot| slot.route.rung == rung) {
                        return Err(broken());
                    }
                    let blocked = if domain_blocked {
                        Some(ExclusionReason::UnavailableDomain)
                    } else if document.unavailable.accounts.contains(account) {
                        Some(ExclusionReason::UnavailableAccount)
                    } else {
                        None
                    };
                    slots.push(ChainSlot {
                        route: FleetRoute {
                            rung,
                            step: step_number,
                            sub_step,
                            vendor: model.vendor.clone(),
                        },
                        account_ordinal,
                        alias: name.to_owned(),
                        domain: model.domain.clone(),
                        provider: domain.provider.clone(),
                        blocked,
                    });
                }
            }
        }
        Ok(slots)
    }
}

/// The one row of a verified durable seat declaration that answers
/// `request`. The declaration's other top-level keys are not read.
fn durable_seat(
    declaration: &str,
    request: &DurableSeatRequest,
) -> Result<DurableSeat, FleetError> {
    let malformed = || invalid(rule::N05);
    let root: YamlValue = serde_yaml_ng::from_str(declaration).map_err(|_| malformed())?;
    let rows = root
        .get("durable_seats")
        .and_then(YamlValue::as_sequence)
        .ok_or_else(malformed)?;
    let mut seats: Vec<DurableSeat> = Vec::with_capacity(rows.len());
    for row in rows {
        // A selection is checked on its own: an explicit null, an unknown
        // field, another version, a blank text or an ambiguous domain is
        // refused by its own rule. A row without one keeps the original grammar.
        if let Some(selection) = row.get("selection") {
            let order: Option<FleetOrder> = serde_yaml_ng::from_value(selection.clone()).ok();
            if !order.as_ref().is_some_and(FleetOrder::is_well_formed) {
                return Err(invalid(rule::N09));
            }
        }
        let seat: DurableSeat = serde_yaml_ng::from_value(row.clone()).map_err(|_| malformed())?;
        // A name is a seat's identity across the whole roster, whatever its
        // workspace or role, and a repeat is refused before any row is matched.
        let same_name = |other: &DurableSeat| other.name == seat.name;
        if !seat.is_well_formed() || seats.iter().any(same_name) {
            return Err(malformed());
        }
        seats.push(seat);
    }
    let mut answering = seats.into_iter().filter(|seat| seat.answers(request));
    match (answering.next(), answering.next()) {
        (Some(seat), None) => Ok(seat),
        _ => Err(invalid(rule::N06)),
    }
}

/// One overlay section: a nonempty mapping of exact text keys, each holding
/// an entry `admits`, none naming an entry of the same base section or
/// differing from one only in ASCII case.
fn overlay_section<V>(
    entries: &YamlValue,
    base: &BTreeMap<String, V>,
    admits: fn(&YamlValue) -> bool,
) -> Result<(), FleetError> {
    let entries = entries
        .as_mapping()
        .filter(|entries| !entries.is_empty())
        .ok_or_else(|| invalid(rule::N02))?;
    for (key, entry) in entries {
        let name = key
            .as_str()
            .filter(|name| is_stated_text(name) && admits(entry))
            .ok_or_else(|| invalid(rule::N02))?;
        if base.keys().any(|taken| taken.eq_ignore_ascii_case(name)) {
            return Err(invalid(rule::N03));
        }
    }
    Ok(())
}

/// A nonempty mapping entry, such as a domain.
fn is_entry_mapping(entry: &YamlValue) -> bool {
    entry.as_mapping().is_some_and(|fields| !fields.is_empty())
}

/// A model entry: a nonempty mapping whose `id` is written as text. Its other
/// fields are the overlay's own and are not read here.
fn is_entry_model(entry: &YamlValue) -> bool {
    is_entry_mapping(entry) && entry.get("id").is_some_and(is_model_id)
}

/// A model id as YAML wrote it: an actual string, never a number, boolean or
/// null the typed reader would coerce into text, and not only whitespace.
fn is_model_id(id: &YamlValue) -> bool {
    id.as_str().is_some_and(|id| !id.trim().is_empty())
}

/// An exact text entry, such as a binding's chain or a seat it is independent of.
fn is_entry_text(entry: &YamlValue) -> bool {
    entry.as_str().is_some_and(is_stated_text)
}

/// A chain entry: nonempty steps of nonempty entry lists, written as text.
fn is_entry_chain(entry: &YamlValue) -> bool {
    entry.as_sequence().is_some_and(|steps| {
        !steps.is_empty()
            && steps.iter().all(|step| {
                step.as_sequence()
                    .is_some_and(|entries| !entries.is_empty() && entries.iter().all(is_entry_text))
            })
    })
}

/// Text stated as itself: not empty, without surrounding whitespace.
fn is_stated_text(text: &str) -> bool {
    !text.is_empty() && text.trim() == text
}

impl FleetResolution {
    /// Choose the first route the stated eligibility admits.
    ///
    /// Deterministic: equal policy bytes, key and eligibility give an equal
    /// selection in every mode, because the order is the chain's and nothing
    /// else is read.
    #[must_use]
    pub fn select(&self, eligibility: &Eligibility) -> FleetSelection {
        self.select_observed(eligibility, None)
    }

    /// [`Self::select`], where a route the eligibility admits must also be
    /// admitted by `health` when one is stated.
    ///
    /// Equally deterministic: `health` carries its own `as_of`, and nothing
    /// reads a clock.
    #[must_use]
    pub fn select_observed(
        &self,
        eligibility: &Eligibility,
        health: Option<&RouteHealth>,
    ) -> FleetSelection {
        self.select_with_guard(eligibility, health, |_| Ok(()))
    }

    /// [`Self::select_observed`], where a route the eligibility admits must
    /// also pass `guard` before `health` is consulted.
    ///
    /// The guard can only exclude, with the reason it returns: a route the
    /// eligibility excludes never reaches it, and a route it passes must still
    /// pass `health`. It sees every other route once, in chain order, also
    /// after a route is selected, so the considered list stays complete.
    /// Deterministic when the guard is: nothing else is read.
    #[must_use]
    pub fn select_with_guard(
        &self,
        eligibility: &Eligibility,
        health: Option<&RouteHealth>,
        guard: impl FnMut(&FleetRoute) -> Result<(), ExclusionReason>,
    ) -> FleetSelection {
        let choice = choose(&self.routes, |_| None, eligibility, health, guard);
        FleetSelection {
            provenance: self.provenance.clone(),
            eligibility: eligibility.clone(),
            route_health: health.cloned(),
            selected: choice
                .selected
                .and_then(|index| self.routes.get(index))
                .cloned(),
            selected_validity: choice.validity,
            considered: choice.considered,
            excluded_by_policy: self.excluded.clone(),
        }
    }

    /// The resolved route that is exactly `rung`, or `None` when the bound
    /// chain does not admit it.
    ///
    /// This is the one answer to "may a caller name this route for this seat":
    /// the account alias, model and effort must all match a route the chain
    /// still offers after the unavailable, calibration and vision rules.
    #[must_use]
    pub fn route_for(&self, rung: &ModelRung) -> Option<&FleetRoute> {
        self.routes.iter().find(|route| route.rung == *rung)
    }
}

/// One exact account/model entry; catalog recognition grants no placement or permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FleetModel {
    /// Exact declared account slot.
    pub account: String,
    /// Normalized provider declared by the model domain.
    pub provider: String,
    /// Symbolic policy model key.
    pub model: String,
    /// Native model id.
    pub id: String,
    /// Model maker, independent of its serving account.
    pub vendor: String,
    /// Explicit supported effort vocabulary.
    pub efforts: Vec<String>,
    /// Model supports vision.
    pub vision: bool,
    /// Model has been calibrated.
    pub calibrated: bool,
    /// Model is eligible for an explicit consultation permission allowance.
    pub permission_eligible: bool,
}

/// A validated, hashed view of one fleet document.
#[derive(Debug)]
pub struct FleetSnapshot {
    document: FleetDocument,
    raw: String,
    hash: ContentHash,
}

impl FleetSnapshot {
    /// Exact consultation exceptions from these validated policy bytes.
    #[must_use]
    pub fn consultation_permissions(&self) -> ConsultationPermissions {
        permissions::resolve(self.hash(), &self.document)
    }
    /// Parse and fully validate a schema_version 1 document.
    ///
    /// This is the unmigrated `fleet.yml` reader, and it reads no successor:
    /// any other `schema_version` is refused with V-01.
    ///
    /// # Errors
    /// Returns [`FleetError::Document`] for malformed YAML or unknown fields and
    /// [`FleetError::Invalid`] for the first violated rule of Appendix B.
    pub fn parse(document: &str) -> Result<Self, FleetError> {
        Self::read(document, Reader::Fleet)
    }

    /// Parse and fully validate a published policy of schema_version 1 or 2.
    ///
    /// A version 1 document is held to exactly the checks [`Self::parse`]
    /// applies. A version 2 document is held to the same checks and may also
    /// bind `leadership/<core-team-revision-hash>/<role-slot-id>` keys.
    ///
    /// # Errors
    /// Returns [`FleetError::PolicyDocument`] for malformed YAML or unknown
    /// fields, V-31 for any other version, and [`FleetError::Invalid`] for the
    /// first violated rule.
    pub fn parse_policy(document: &str) -> Result<Self, FleetError> {
        Self::read(document, Reader::Policy)
    }

    /// Re-admit policy bytes read back under the content address they were
    /// published at.
    ///
    /// # Errors
    /// P-07 when the bytes are not that address, then as [`Self::parse_policy`].
    pub fn published(hash: &ContentHash, document: &str) -> Result<Self, FleetError> {
        if ContentHash::of(document.as_bytes()) != *hash {
            return Err(invalid(P07));
        }
        Self::parse_policy(document)
    }

    /// Admit the policy an activation record selects: exactly the bytes at its
    /// content address, validating under the schema it names.
    ///
    /// This is the one activation decision every reader shares — the daemon
    /// and any direct-mode reader alike. Bytes that are not the activated
    /// ones, however valid, are refused, so an edited authoring file, an
    /// unactivated publication or a rewritten artifact never becomes the
    /// policy a placement reads.
    ///
    /// # Errors
    /// As [`Self::published`], and A-09 when the schema differs from the record.
    pub fn activated(
        hash: &ContentHash,
        schema_version: u32,
        document: &str,
    ) -> Result<Self, FleetError> {
        let snapshot = Self::published(hash, document)?;
        if snapshot.schema_version() != schema_version {
            return Err(invalid(A09));
        }
        Ok(snapshot)
    }

    fn read(document: &str, reader: Reader) -> Result<Self, FleetError> {
        if document.len() as u64 > MAX_FILE_BYTES {
            return Err(invalid(F04));
        }
        let parsed: FleetDocument =
            serde_yaml_ng::from_str(document).map_err(|_| match reader {
                Reader::Fleet => FleetError::Document,
                Reader::Policy => FleetError::PolicyDocument,
            })?;
        let schema = match (parsed.schema_version, reader) {
            (1, _) => Schema::V1,
            (2, Reader::Policy) => Schema::V2,
            (_, Reader::Policy) => return Err(invalid(V31)),
            (_, Reader::Fleet) => return Err(invalid(V01)),
        };
        if reader == Reader::Policy {
            // Keep credential refusal ahead of stricter account-id normalization.
            parsed.validate_publishable()?;
        }
        parsed.validate(schema)?;
        Ok(Self {
            document: parsed,
            raw: document.to_owned(),
            hash: ContentHash::of(document.as_bytes()),
        })
    }

    /// The SHA-256 of exactly the bytes that were read.
    #[must_use]
    pub fn hash(&self) -> &ContentHash {
        &self.hash
    }

    /// The validated document, byte for byte.
    #[must_use]
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// The schema version the document was validated under.
    #[must_use]
    pub fn schema_version(&self) -> u32 {
        self.document.schema_version
    }

    /// The flattened routes bound to a team, committee or advisor key, or
    /// `None` when nothing binds it.
    ///
    /// The result may be `Some(vec![])` when every route was filtered out; the
    /// caller turns that into the R-01 placement refusal.
    #[must_use]
    pub fn routes_for(&self, key: &str) -> Option<Vec<FleetRoute>> {
        self.resolve(key).map(|resolution| resolution.routes)
    }

    /// Resolve a team, committee or advisor key, with its provenance.
    ///
    /// A leadership key is never resolved from text: the string form of one is
    /// `None` here even when the policy binds it. Use
    /// [`Self::resolve_leadership`] with a key built from the pinned seat.
    #[must_use]
    pub fn resolve(&self, key: &str) -> Option<FleetResolution> {
        if !is_binding_key(key) {
            return None;
        }
        self.resolve_bound(key)
    }

    /// Resolve one proved leadership seat, with its provenance.
    #[must_use]
    pub fn resolve_leadership(&self, key: &LeadershipKey) -> Option<FleetResolution> {
        self.resolve_bound(key.as_str())
    }

    fn resolve_bound(&self, key: &str) -> Option<FleetResolution> {
        let chain_name = self.document.bindings.get(key)?;
        let chain = self.document.chains.get(chain_name)?;
        let calibration_required = self
            .document
            .rules
            .calibration_required
            .iter()
            .any(|listed| listed == key);
        let vision_required = self
            .document
            .rules
            .vision_required
            .iter()
            .any(|listed| listed == key);
        let mut routes = Vec::new();
        let mut excluded = Vec::new();
        for (index, step) in chain.iter().enumerate() {
            let step_number = u16::try_from(index + 1).unwrap_or(u16::MAX);
            let mut sub_step = 0u16;
            for entry in step {
                let (name, effort_text) = entry_parts(entry);
                let Some(model) = self.document.models.get(name) else {
                    continue;
                };
                let whole_model = if self
                    .document
                    .unavailable
                    .domains
                    .iter()
                    .any(|domain| domain == &model.domain)
                {
                    Some(ExclusionReason::UnavailableDomain)
                } else if calibration_required && !model.calibrated {
                    Some(ExclusionReason::NotCalibrated)
                } else if vision_required && !model.vision {
                    Some(ExclusionReason::NoVision)
                } else {
                    None
                };
                if let Some(reason) = whole_model {
                    excluded.push(PolicyExclusion {
                        step: step_number,
                        model: model.id.clone(),
                        account: None,
                        reason,
                    });
                    continue;
                }
                let Some(domain) = self.document.domains.get(&model.domain) else {
                    continue;
                };
                for account in &domain.accounts {
                    if self
                        .document
                        .unavailable
                        .accounts
                        .iter()
                        .any(|listed| listed == account)
                    {
                        excluded.push(PolicyExclusion {
                            step: step_number,
                            model: model.id.clone(),
                            account: Some(account.clone()),
                            reason: ExclusionReason::UnavailableAccount,
                        });
                        continue;
                    }
                    sub_step = sub_step.saturating_add(1);
                    let effort = effort_text.and_then(|text| parse_effort(text).ok());
                    routes.push(FleetRoute {
                        rung: ModelRung {
                            provider: ProviderRef(account.clone()),
                            model: ModelRef(model.id.clone()),
                            effort,
                        },
                        step: step_number,
                        sub_step,
                        vendor: model.vendor.clone(),
                    });
                }
            }
        }
        Some(FleetResolution {
            provenance: FleetProvenance {
                policy_hash: self.hash.clone(),
                schema_version: self.document.schema_version,
                binding_key: key.to_owned(),
                chain: chain_name.clone(),
            },
            routes,
            excluded,
        })
    }

    /// Whether the snapshot lists this route: matching account, model and effort.
    #[must_use]
    pub fn lists(&self, rung: &ModelRung) -> bool {
        let Some(model) = self.model_of(rung) else {
            return false;
        };
        if model.efforts.is_empty() {
            return rung.effort.is_none();
        }
        rung.effort
            .is_some_and(|effort| model.efforts.iter().any(|listed| listed == effort.as_str()))
    }

    /// Whether this snapshot lists a family-level runtime fallback.
    ///
    /// Runtime settings name a provider family, while placement names one of
    /// that family's logical accounts. The selected fleet remains the model and
    /// effort authority for both forms.
    #[must_use]
    pub fn lists_family_route(&self, rung: &ModelRung) -> bool {
        let Some(provider) = normalize_provider(&rung.provider.0) else {
            return false;
        };
        let mut matches = self.document.models.values().filter(|model| {
            model.id == rung.model.0
                && self
                    .document
                    .domains
                    .get(&model.domain)
                    .is_some_and(|domain| domain.provider == provider)
        });
        let Some(model) = matches.next() else {
            return false;
        };
        if matches.next().is_some() {
            return false;
        }
        if model.efforts.is_empty() {
            return rung.effort.is_none();
        }
        rung.effort
            .is_some_and(|effort| model.efforts.iter().any(|listed| listed == effort.as_str()))
    }

    /// The model's maker for a route the snapshot lists, if any.
    #[must_use]
    pub fn vendor_of(&self, rung: &ModelRung) -> Option<&str> {
        self.model_of(rung).map(|model| model.vendor.as_str())
    }

    /// The seat key that `key` must differ from, when the rules declare one.
    #[must_use]
    pub fn independent_of(&self, key: &str) -> Option<&str> {
        self.document
            .rules
            .independent_of
            .get(key)
            .map(String::as_str)
    }

    fn model_of(&self, rung: &ModelRung) -> Option<&ModelSpec> {
        let mut matches = self.document.models.values().filter(|model| {
            model.id == rung.model.0
                && self
                    .document
                    .domains
                    .get(&model.domain)
                    .is_some_and(|domain| {
                        normalize_provider(&rung.provider.0) == Some(domain.provider.as_str())
                            && domain.accounts.contains(&rung.provider.0)
                    })
        });
        let model = matches.next()?;
        matches.next().is_none().then_some(model)
    }

    /// Account-keyed model metadata from these exact validated policy bytes.
    #[must_use]
    pub fn model_catalog(&self) -> Vec<FleetModel> {
        self.document
            .models
            .iter()
            .flat_map(|(name, model)| {
                let domain = &self.document.domains[&model.domain];
                domain
                    .accounts
                    .iter()
                    .filter(move |account| {
                        self.model_of(&ModelRung {
                            provider: ProviderRef((*account).clone()),
                            model: ModelRef(model.id.clone()),
                            effort: None,
                        })
                        .is_some()
                    })
                    .map(move |account| FleetModel {
                        account: account.clone(),
                        provider: domain.provider.clone(),
                        model: name.clone(),
                        id: model.id.clone(),
                        vendor: model.vendor.clone(),
                        efforts: model.efforts.clone(),
                        vision: model.vision,
                        calibrated: model.calibrated,
                        permission_eligible: model.permission_eligible,
                    })
            })
            .collect()
    }
}

impl FleetDocument {
    fn validate(&self, schema: Schema) -> Result<(), FleetError> {
        self.validate_domains(schema)?;
        self.validate_models()?;
        self.validate_chains()?;
        self.validate_bindings(schema)?;
        self.validate_unavailable()?;
        self.validate_rules()?;
        permissions::validate(self, schema)
    }

    fn validate_domains(&self, schema: Schema) -> Result<(), FleetError> {
        for name in self.domains.keys() {
            if !is_generic_slug(name) {
                return Err(invalid(V02));
            }
        }
        for domain in self.domains.values() {
            if !providers::fleet_domain_provider(&domain.provider) {
                return Err(invalid(V03));
            }
        }
        for domain in self.domains.values() {
            if domain.accounts.is_empty() {
                return Err(invalid(V04));
            }
        }
        for domain in self.domains.values() {
            for account in &domain.accounts {
                let named = if schema == Schema::V1 {
                    // Preserve the historical reader's data shape; route lookup still
                    // requires normalized identity and publication rejects sensitive values.
                    account == &domain.provider
                        || account
                            .strip_prefix(domain.provider.as_str())
                            .is_some_and(|suffix| suffix.starts_with('-'))
                } else {
                    normalize_provider(account) == Some(domain.provider.as_str())
                };
                if !named {
                    return Err(invalid(V05));
                }
            }
        }
        for domain in self.domains.values() {
            let unique: BTreeSet<&str> = domain.accounts.iter().map(String::as_str).collect();
            if unique.len() != domain.accounts.len() {
                return Err(invalid(V06));
            }
        }
        let names: Vec<&String> = self.domains.keys().collect();
        for (index, first) in names.iter().enumerate() {
            for second in &names[index + 1..] {
                let one = &self.domains[*first];
                let two = &self.domains[*second];
                let shared = one
                    .accounts
                    .iter()
                    .any(|account| two.accounts.contains(account));
                if shared {
                    let distinct = one.model_prefix.is_some()
                        && two.model_prefix.is_some()
                        && one.model_prefix != two.model_prefix;
                    if !distinct {
                        return Err(invalid(V07));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_models(&self) -> Result<(), FleetError> {
        let mut native_ids = BTreeSet::new();
        for model in self.models.values() {
            if !native_ids.insert((&model.domain, &model.id)) {
                return Err(invalid(
                    "models contain a duplicate native model id within one domain",
                ));
            }
        }
        for name in self.models.keys() {
            if !is_model_slug(name) {
                return Err(invalid(V08));
            }
        }
        for model in self.models.values() {
            if !self.domains.contains_key(&model.domain) {
                return Err(invalid(V09));
            }
        }
        for model in self.models.values() {
            let Some(domain) = self.domains.get(&model.domain) else {
                return Err(invalid(V09));
            };
            let prefixed = domain
                .model_prefix
                .as_ref()
                .is_some_and(|prefix| !model.id.starts_with(prefix));
            if model.id.is_empty() || prefixed {
                return Err(invalid(V10));
            }
        }
        for model in self.models.values() {
            if !is_vendor_id(&model.vendor) {
                return Err(invalid(V11));
            }
        }
        for model in self.models.values() {
            if model
                .efforts
                .iter()
                .any(|effort| parse_effort(effort).is_err())
            {
                return Err(invalid(V12));
            }
        }
        for model in self.models.values() {
            let unique: BTreeSet<&str> = model.efforts.iter().map(String::as_str).collect();
            if unique.len() != model.efforts.len() {
                return Err(invalid(V13));
            }
        }
        Ok(())
    }

    fn validate_chains(&self) -> Result<(), FleetError> {
        for name in self.chains.keys() {
            if !is_generic_slug(name) {
                return Err(invalid(V15));
            }
        }
        for steps in self.chains.values() {
            if steps.is_empty() || steps.len() > MAX_STEPS || steps.iter().any(Vec::is_empty) {
                return Err(invalid(V16));
            }
        }
        for steps in self.chains.values() {
            for entry in steps.iter().flatten() {
                if !self.models.contains_key(entry_parts(entry).0) {
                    return Err(invalid(V17));
                }
            }
        }
        for steps in self.chains.values() {
            for entry in steps.iter().flatten() {
                let (name, effort) = entry_parts(entry);
                let Some(model) = self.models.get(name) else {
                    return Err(invalid(V17));
                };
                if !effort_matches(effort, &model.efforts) {
                    return Err(invalid(V18));
                }
            }
        }
        for steps in self.chains.values() {
            for step in steps {
                let mut domain: Option<&str> = None;
                for entry in step {
                    let Some(model) = self.models.get(entry_parts(entry).0) else {
                        return Err(invalid(V17));
                    };
                    match domain {
                        None => domain = Some(model.domain.as_str()),
                        Some(current) if current == model.domain.as_str() => {}
                        Some(_) => return Err(invalid(V19)),
                    }
                }
            }
        }
        for steps in self.chains.values() {
            let mut used: BTreeSet<&str> = BTreeSet::new();
            for step in steps {
                let Some(domain) = step
                    .first()
                    .and_then(|entry| self.models.get(entry_parts(entry).0))
                    .map(|model| model.domain.as_str())
                else {
                    return Err(invalid(V17));
                };
                if !used.insert(domain) {
                    return Err(invalid(V20));
                }
            }
        }
        for steps in self.chains.values() {
            let mut seen: BTreeSet<(&str, Option<&str>)> = BTreeSet::new();
            for entry in steps.iter().flatten() {
                if !seen.insert(entry_parts(entry)) {
                    return Err(invalid(V21));
                }
            }
        }
        for steps in self.chains.values() {
            let mut total: usize = 0;
            for entry in steps.iter().flatten() {
                let Some(model) = self.models.get(entry_parts(entry).0) else {
                    return Err(invalid(V17));
                };
                total = total.saturating_add(
                    self.domains
                        .get(&model.domain)
                        .map_or(0, |domain| domain.accounts.len()),
                );
            }
            if total > MAX_ROUTES {
                return Err(invalid(V22));
            }
        }
        Ok(())
    }

    fn validate_bindings(&self, schema: Schema) -> Result<(), FleetError> {
        for key in self.bindings.keys() {
            if !schema.accepts_key(key) {
                return Err(invalid(schema.key_rule()));
            }
        }
        if !self.team_descriptions.is_empty() {
            let teams: BTreeSet<_> = self
                .bindings
                .keys()
                .filter_map(|key| team_template(key))
                .collect();
            for (team, description) in &self.team_descriptions {
                if !team.as_str().is_some_and(|id| teams.contains(id))
                    || !description.as_str().is_some_and(|text| {
                        !text.trim().is_empty()
                            && text.chars().count() <= 240
                            && !text.chars().any(char::is_control)
                    })
                {
                    return Err(invalid(V34));
                }
            }
        }
        for chain in self.bindings.values() {
            if !self.chains.contains_key(chain) {
                return Err(invalid(V24));
            }
        }
        let mut independent: BTreeSet<&str> = BTreeSet::new();
        for (key, value) in &self.rules.independent_of {
            independent.insert(key.as_str());
            independent.insert(value.as_str());
        }
        for key in self.bindings.keys() {
            let special = key.starts_with("committee/")
                || key.starts_with("advisor/")
                || independent.contains(key.as_str());
            if !special {
                continue;
            }
            let Some(chain) = self.bindings.get(key) else {
                continue;
            };
            let Some(steps) = self.chains.get(chain) else {
                continue;
            };
            if self.chain_has_unknown_vendor(steps) {
                return Err(invalid(V25));
            }
        }
        Ok(())
    }

    fn validate_unavailable(&self) -> Result<(), FleetError> {
        for domain in &self.unavailable.domains {
            if !self.domains.contains_key(domain) {
                return Err(invalid(V26));
            }
        }
        let known: BTreeSet<&str> = self
            .domains
            .values()
            .flat_map(|domain| domain.accounts.iter().map(String::as_str))
            .collect();
        for account in &self.unavailable.accounts {
            if !known.contains(account.as_str()) {
                return Err(invalid(V27));
            }
        }
        Ok(())
    }

    fn validate_rules(&self) -> Result<(), FleetError> {
        for key in self
            .rules
            .calibration_required
            .iter()
            .chain(self.rules.vision_required.iter())
        {
            if !self.bindings.contains_key(key) {
                return Err(invalid(V28));
            }
        }
        for (key, value) in &self.rules.independent_of {
            if !self.bindings.contains_key(key) || !self.bindings.contains_key(value) {
                return Err(invalid(V28));
            }
        }
        for (key, value) in &self.rules.independent_of {
            if key == value {
                return Err(invalid(V29));
            }
        }
        for (key, value) in &self.rules.independent_of {
            if !same_team_template(key, value) {
                return Err(invalid(V30));
            }
        }
        Ok(())
    }

    /// The publication rule: no value a published policy carries may be a
    /// credential, a filesystem path (a provider home) or an email address (a
    /// provider-native account identity). Account aliases, model ids and keys
    /// are names; anything that authenticates or locates an account stays in
    /// the Realm's credential homes, never in shared policy.
    fn validate_publishable(&self) -> Result<(), FleetError> {
        let mut values: Vec<&str> = Vec::new();
        for (name, domain) in &self.domains {
            values.extend([name.as_str(), domain.provider.as_str()]);
            values.extend(domain.accounts.iter().map(String::as_str));
            values.extend(domain.model_prefix.as_deref());
        }
        values.extend(self.unavailable.domains.iter().map(String::as_str));
        values.extend(self.unavailable.accounts.iter().map(String::as_str));
        for (name, model) in &self.models {
            values.extend([
                name.as_str(),
                model.domain.as_str(),
                model.id.as_str(),
                model.vendor.as_str(),
            ]);
            values.extend(model.efforts.iter().map(String::as_str));
        }
        for (name, steps) in &self.chains {
            values.push(name.as_str());
            for entry in steps.iter().flatten() {
                let (model, effort) = entry_parts(entry);
                values.push(model);
                values.extend(effort);
            }
        }
        for (key, chain) in &self.bindings {
            values.extend([key.as_str(), chain.as_str()]);
        }
        values.extend(
            self.team_descriptions
                .values()
                .filter_map(YamlValue::as_str),
        );
        values.extend(self.rules.calibration_required.iter().map(String::as_str));
        values.extend(self.rules.vision_required.iter().map(String::as_str));
        for (key, other) in &self.rules.independent_of {
            values.extend([key.as_str(), other.as_str()]);
        }
        for value in values {
            let located = value.starts_with('/') || value.starts_with('~') || value.contains('\\');
            if located
                || value.contains('@')
                || kontor_core::id::reject_sensitive_text("fleet", value).is_err()
            {
                return Err(invalid(V33));
            }
        }
        Ok(())
    }

    fn chain_has_unknown_vendor(&self, steps: &[Vec<String>]) -> bool {
        steps.iter().flatten().any(|entry| {
            self.models
                .get(entry_parts(entry).0)
                .is_some_and(|model| model.vendor == "unknown")
        })
    }
}

/// The seat key for one role slot of one team template.
#[must_use]
pub fn team_key(template_id: &str, slot: &str) -> String {
    format!("team/{template_id}/{slot}")
}

/// The seat key for one role slot of one Committee template.
#[must_use]
pub fn committee_key(template_id: &str, slot: &str) -> String {
    format!("committee/{template_id}/{slot}")
}

/// The seat key for one Advisor profile.
#[must_use]
pub fn advisor_key(profile_id: &str) -> String {
    format!("advisor/{profile_id}")
}

/// The independence key of a route, or `None` when it must not fill a reviewer.
///
/// With a fleet, the model's maker wins, so a Cursor route to Grok is `xai` and
/// no longer collides with an OpenCode route to GLM. Cursor Auto is `unknown`
/// and can never fill a reviewer slot. Without a fleet this is a pure renaming
/// of today's provider family, so legacy allocation is unchanged.
#[must_use]
pub fn independence_key(rung: &ModelRung, fleet: Option<&FleetSnapshot>) -> Option<String> {
    if let Some(vendor) = fleet.and_then(|fleet| fleet.vendor_of(rung)) {
        return if vendor == "unknown" {
            None
        } else {
            Some(vendor.to_owned())
        };
    }
    match normalize_provider(&rung.provider.0)? {
        "claude" => Some("anthropic".to_owned()),
        "codex" => Some("openai".to_owned()),
        other => Some(other.to_owned()),
    }
}

/// Parse one effort in the runtime effort vocabulary.
///
/// # Errors
/// Rejects a spelling outside the vocabulary.
pub fn parse_effort(effort: &str) -> DomainResult<EffortLevel> {
    match effort {
        "off" => Ok(EffortLevel::Off),
        "low" => Ok(EffortLevel::Low),
        "medium" => Ok(EffortLevel::Medium),
        "high" => Ok(EffortLevel::High),
        "xhigh" => Ok(EffortLevel::Xhigh),
        "max" => Ok(EffortLevel::Max),
        "ultra" => Ok(EffortLevel::Ultra),
        "ultracode" => Ok(EffortLevel::Ultracode),
        _ => Err(DomainError::invalid(
            "ModelRung",
            "effort is not in the runtime effort vocabulary",
        )),
    }
}

fn invalid(rule: &'static str) -> FleetError {
    FleetError::Invalid { rule }
}

fn entry_parts(entry: &str) -> (&str, Option<&str>) {
    entry
        .split_once('@')
        .map_or((entry, None), |(model, effort)| (model, Some(effort)))
}

fn effort_matches(effort: Option<&str>, model_efforts: &[String]) -> bool {
    match (effort, model_efforts.is_empty()) {
        (None, true) => true,
        (Some(entry), false) => model_efforts.iter().any(|listed| listed == entry),
        _ => false,
    }
}

/// Whether `vendor` is a canonical vendor id, the form rule V11 requires of
/// every model's `vendor`: a lowercase ASCII letter, then lowercase ASCII
/// letters, digits and hyphens, 32 bytes at most. A caller naming a vendor to
/// exclude checks it here, so no other spelling can evade the exclusion.
#[must_use]
pub fn is_vendor_id(vendor: &str) -> bool {
    is_generic_slug(vendor)
}

fn is_generic_slug(name: &str) -> bool {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    name.len() <= 32
        && characters.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
}

fn is_model_slug(name: &str) -> bool {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => {}
        _ => return false,
    }
    name.len() <= 48
        && characters.all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '.'
                || character == '-'
        })
}

fn is_binding_key(key: &str) -> bool {
    let mut parts = key.split('/');
    let kind = parts.next();
    let first = parts.next();
    let second = parts.next();
    if parts.next().is_some() {
        return false;
    }
    match kind {
        Some("advisor") => second.is_none() && first.is_some_and(is_key_segment),
        Some("team" | "committee") => {
            first.is_some_and(is_key_segment) && second.is_some_and(is_key_segment)
        }
        _ => false,
    }
}

/// `leadership/<core-team-revision-hash>/<role-slot-id>`, and nothing shorter.
///
/// The hash must be a full canonical content hash, so a role code, a slot id or
/// a display label in that position is refused rather than read as a roster.
fn is_leadership_key(key: &str) -> bool {
    let mut parts = key.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("leadership"), Some(hash), Some(slot), None) => {
            ContentHash::parse(hash).is_ok() && RoleSlotId::parse(slot).is_ok()
        }
        _ => false,
    }
}

fn is_key_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        })
}

fn team_template(key: &str) -> Option<&str> {
    let mut parts = key.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("team"), Some(id), Some(_), None) => Some(id),
        _ => None,
    }
}

fn same_team_template(first: &str, second: &str) -> bool {
    matches!(
        (team_template(first), team_template(second)),
        (Some(one), Some(two)) if one == two
    )
}

#[cfg(test)]
mod prestart_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod named_chain_tests {
    use super::{DurableSeat, DurableSeatRequest, FleetError, durable_seat, rule};

    /// One declaration row: name, workspace and role.
    type Row<'a> = (&'a str, &'a str, &'a str);

    /// A declaration with one row per `(name, workspace, role)`, all on one chain.
    fn roster(rows: &[(&str, &str, &str)]) -> String {
        let rows: String = rows
            .iter()
            .map(|(name, workspace, role)| {
                format!(
                    "  - {{ name: {name}, workspace: {workspace}, role: {role}, model_chain: lsa-direct, skill: delivery, decided_by: operator, date: '2026-12-01' }}\n"
                )
            })
            .collect();
        format!("owner: synthetic\ndurable_seats:\n{rows}")
    }

    fn refused_by(result: Result<DurableSeat, FleetError>, expected: &str) -> bool {
        matches!(result, Err(FleetError::Invalid { rule: found }) if found == expected)
    }

    #[test]
    fn durable_seat_names_are_unique_across_the_whole_roster() {
        let request = DurableSeatRequest {
            name: "lsa-a".to_owned(),
            workspace: "LSA".to_owned(),
            role: "LSA".to_owned(),
            model_chain: "lsa-direct".to_owned(),
        };
        let unique = roster(&[
            ("lsa-a", "LSA", "LSA"),
            ("lsa-b", "LSA", "LSA"),
            ("tpm-a", "TPM", "TPM"),
        ]);
        let found = durable_seat(&unique, &request)
            .ok()
            .map(|seat| (seat.name, seat.workspace, seat.role, seat.model_chain));
        let expected = (
            "lsa-a".to_owned(),
            "LSA".to_owned(),
            "LSA".to_owned(),
            "lsa-direct".to_owned(),
        );
        assert_eq!(found, Some(expected));
        let duplicates: [(&str, &[Row<'_>]); 5] = [
            (
                "exact duplicate",
                &[("lsa-a", "LSA", "LSA"), ("lsa-a", "LSA", "LSA")],
            ),
            (
                "other workspace",
                &[("lsa-a", "LSA", "LSA"), ("lsa-a", "TPM", "LSA")],
            ),
            (
                "other role",
                &[("lsa-a", "LSA", "LSA"), ("lsa-a", "LSA", "TPM")],
            ),
            (
                "other workspace and role",
                &[("lsa-a", "LSA", "LSA"), ("lsa-a", "TPM", "TPM")],
            ),
            (
                "elsewhere in the roster",
                &[
                    ("lsa-a", "LSA", "LSA"),
                    ("tpm-a", "TPM", "TPM"),
                    ("tpm-a", "QA", "QA"),
                ],
            ),
        ];
        for (case, rows) in duplicates {
            assert!(
                refused_by(durable_seat(&roster(rows), &request), rule::N05),
                "{case}"
            );
        }
    }
}
