//! `kontor-fleet-activation` — read one activated fleet policy bundle, and
//! nothing else, without the daemon.
//!
//! The daemon's placement path and the `kontor` CLI's local resolution read the
//! same state-root files through this crate, so the file rules, the record
//! format and the order of verification cannot fork between them. Parsing,
//! validation and resolution stay in [`kontor_fleet`]; this crate adds only
//! the guarded reads and the chain of content addresses:
//!
//! 1. `fleet-activation.json`, the one atomically replaced pointer;
//! 2. for a schema_version 2 record, `orchestration-history/<source-bundle-hash>.json`,
//!    the immutable canonical bundle manifest, which must agree with the record;
//! 3. `fleet-history/<policy-hash>.yml`, admitted only through
//!    [`FleetSnapshot::activated`];
//! 4. for a schema_version 2 record, `core-team-history/<core-team-revision-hash>.json`,
//!    the exact canonical Core Team revision the leadership bindings name,
//!    resolved against the role catalog the manifest pins.
//!
//! It writes nothing, caches nothing and has no legacy behaviour: there is no
//! `fleet.yml` fallback and no last-valid snapshot here. Those are the daemon's.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use kontor_core::consultation::{CommitteeRole, CommitteeTemplateSpec, DiversityRule};
use kontor_core::id::{CanonicalDocument, ContentHash, RoleCatalogId, RoleSlotId, SpecVersion};
use kontor_core::planning_pair::{
    ConsultationProtocol, PlanningPairMember, PlanningPairMembers, PlanningPairSlot,
};
use kontor_fleet::{
    AllocationCandidate, AllocationDiversity, AllocationFailure, AllocationRole, AllocationSlot,
    Eligibility, FleetError, FleetResolution, FleetSelection, FleetSnapshot, LeadershipKey,
    MAX_FILE_BYTES, PolicyExclusion, SlotAllocation,
};
use kontor_profiles::pack::ConsultationPresetPack;
use serde::{Deserialize, Serialize};

pub mod domain;
pub mod routes;
pub use domain::OperationalDomainPin;

/// The generated record naming the activated fleet policy.
pub const FLEET_ACTIVATION_FILE: &str = "fleet-activation.json";

/// Immutable published fleet policies, named by their content hash.
pub const FLEET_HISTORY_DIR: &str = "fleet-history";

/// Immutable canonical Core Team revisions, named by their content hash.
pub const CORE_TEAM_HISTORY_DIR: &str = "core-team-history";

/// Immutable canonical orchestration bundle manifests, named by their hash.
pub const ORCHESTRATION_HISTORY_DIR: &str = "orchestration-history";

/// Largest activation record this build reads, in bytes.
pub const MAX_ACTIVATION_BYTES: u64 = 4 * 1024;

/// Largest bundle manifest this build reads, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// Largest canonical Core Team revision this build reads, in bytes.
pub const MAX_ROSTER_BYTES: u64 = 256 * 1024;

/// The activation record format of the unmigrated single-policy activation.
pub const ACTIVATION_V1: u32 = 1;

/// The activation record format of an aligned bundle activation.
pub const ACTIVATION_V2: u32 = 2;

/// The only bundle manifest format this build reads.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// The stable rule texts a refusal names. Each is the whole answer: no
/// configured value, path or hash is ever echoed.
#[allow(
    missing_docs,
    reason = "each constant is documented by the verbatim text it holds"
)]
pub mod rule {
    pub const P01: &str = "a published fleet policy must be a regular file, not a symlink";
    pub const P02: &str = "a published fleet policy must not be writable by group or others";
    pub const P03: &str = "a published fleet policy must be owned by the state root's owner";
    pub const P04: &str = "a published fleet policy exceeds 256 KiB";
    pub const P05: &str = "a published fleet policy changed while it was being read";
    pub const P06: &str = "a published fleet policy is not UTF-8";

    pub const A01: &str = "fleet-activation.json must be a regular file, not a symlink";
    pub const A02: &str = "fleet-activation.json must not be writable by group or others";
    pub const A03: &str = "fleet-activation.json must be owned by the state root's owner";
    pub const A04: &str = "fleet-activation.json exceeds 4 KiB";
    pub const A05: &str = "fleet-activation.json changed while it was being read";
    pub const A06: &str = "fleet-activation.json is not UTF-8";
    pub const A07: &str = "fleet-activation.json is not a schema_version 1 or 2 activation record";
    pub const A08: &str = "the activated fleet policy is not published";
    pub const A10: &str = "no fleet activation record exists";
    pub const A11: &str = "the activation record and its bundle manifest disagree";

    pub const M01: &str = "a published bundle manifest must be a regular file, not a symlink";
    pub const M02: &str = "a published bundle manifest must not be writable by group or others";
    pub const M03: &str = "a published bundle manifest must be owned by the state root's owner";
    pub const M04: &str = "a published bundle manifest exceeds 64 KiB";
    pub const M05: &str = "a published bundle manifest changed while it was being read";
    pub const M06: &str = "a published bundle manifest is not UTF-8";
    pub const M07: &str = "the activated bundle manifest is not published";
    pub const M08: &str =
        "a published bundle manifest is not canonical or does not hash to its content address";
    pub const M09: &str = "a bundle manifest is not a schema_version 1 manifest";
    pub const M10: &str = "a bundle manifest pins another role catalog than its Core Team revision was resolved against";

    pub const C01: &str = "a published Core Team revision must be a regular file, not a symlink";
    pub const C02: &str = "a published Core Team revision must not be writable by group or others";
    pub const C03: &str = "a published Core Team revision must be owned by the state root's owner";
    pub const C04: &str = "a published Core Team revision exceeds 256 KiB";
    pub const C05: &str = "a published Core Team revision changed while it was being read";
    pub const C06: &str = "a published Core Team revision is not UTF-8";
    pub const C07: &str = "the selected Core Team revision is not published";
    pub const C08: &str =
        "a published Core Team revision is not canonical or does not hash to its content address";

    pub const D01: &str = "a schema_version 1 activation selects no Core Team roster, so it resolves no leadership binding";
    pub const D02: &str =
        "the leadership binding names a Core Team revision the activation does not select";
    pub const D03: &str = "the activated policy binds no chain to this key";

    pub const J01: &str = "name exactly one of binding_key and allocation";
    pub const J02: &str = "a joint allocation takes each slot's own eligibility; unavailable_accounts and excluded_vendors at the top level belong to a single binding";
    pub const J03: &str = "a joint allocation names at least one slot";
    pub const J04: &str = "a joint allocation names each slot_id once";

    pub const PP01: &str = "a planning pair names exactly two members, seat-a then seat-b";
    pub const PP02: &str = "a planning pair's placement could not be frozen as one canonical receipt with two distinct actual vendors";
    pub const PP03: &str = "name exactly one of binding_key, allocation and planning_pair";
    pub const PP04: &str = "a planning pair takes each member's own eligibility; unavailable_accounts and excluded_vendors at the top level belong to a single binding";

    pub const H01: &str = "route_health belongs to a single binding; a joint allocation and a planning pair do not take it";
    pub const H02: &str = "route_health states max_age_seconds from 1 to 3600 and only the declared route health fields";
}

use rule::{
    A01, A02, A03, A04, A05, A06, A07, A08, A10, A11, C01, C02, C03, C04, C05, C06, C07, C08, D01,
    D02, D03, J03, J04, M01, M02, M03, M04, M05, M06, M07, M08, M09, M10, P01, P02, P03, P04, P05,
    P06, PP01, PP02,
};

/// The refusals one guarded read names, in the order the checks run.
#[derive(Debug, Clone, Copy)]
pub struct Guard {
    /// Not a regular file (a symlink, a directory, a device).
    pub symlink: &'static str,
    /// Carries a permission bit in [`Guard::forbidden_mode`].
    pub writable: &'static str,
    /// Owned by someone other than the state root's owner.
    pub owner: &'static str,
    /// Larger than [`Guard::limit`].
    pub oversized: &'static str,
    /// Replaced between the check and the read.
    pub swapped: &'static str,
    /// Not UTF-8.
    pub utf8: &'static str,
    /// Largest accepted size, in bytes.
    pub limit: u64,
    /// Permission bits the file may not carry, checked on the path and again
    /// on the opened handle. Fleet files refuse group/other write (`0o022`).
    pub forbidden_mode: u32,
}

/// The file rules of a published fleet policy.
pub const POLICY_GUARD: Guard = Guard {
    symlink: P01,
    writable: P02,
    owner: P03,
    oversized: P04,
    swapped: P05,
    utf8: P06,
    limit: MAX_FILE_BYTES,
    forbidden_mode: 0o022,
};

/// The file rules of the activation record.
pub const ACTIVATION_GUARD: Guard = Guard {
    symlink: A01,
    writable: A02,
    owner: A03,
    oversized: A04,
    swapped: A05,
    utf8: A06,
    limit: MAX_ACTIVATION_BYTES,
    forbidden_mode: 0o022,
};

/// The file rules of a published bundle manifest.
pub const MANIFEST_GUARD: Guard = Guard {
    symlink: M01,
    writable: M02,
    owner: M03,
    oversized: M04,
    swapped: M05,
    utf8: M06,
    limit: MAX_MANIFEST_BYTES,
    forbidden_mode: 0o022,
};

/// The file rules of a published Core Team revision.
pub const ROSTER_GUARD: Guard = Guard {
    symlink: C01,
    writable: C02,
    owner: C03,
    oversized: C04,
    swapped: C05,
    utf8: C06,
    limit: MAX_ROSTER_BYTES,
    forbidden_mode: 0o022,
};

/// Read one state-root file under its own refusal texts.
///
/// The file must be a regular file, carry no bit of the guard's forbidden mode
/// (on the path and on the opened handle), be owned by the state root's owner,
/// be within the size limit, be the same inode when opened as when checked,
/// and be UTF-8.
///
/// # Errors
/// [`FleetError::Read`] when the file cannot be read at all (including when it
/// is absent), otherwise the guard's rule for the first check that fails.
pub fn read_guarded(state_root: &Path, path: &Path, guard: &Guard) -> Result<String, FleetError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| FleetError::Read { source })?;
    if !metadata.file_type().is_file() {
        return Err(invalid(guard.symlink));
    }
    if metadata.mode() & guard.forbidden_mode != 0 {
        return Err(invalid(guard.writable));
    }
    let root =
        std::fs::symlink_metadata(state_root).map_err(|source| FleetError::Read { source })?;
    if metadata.uid() != root.uid() {
        return Err(invalid(guard.owner));
    }
    if metadata.len() > guard.limit {
        return Err(invalid(guard.oversized));
    }
    let file = std::fs::File::open(path).map_err(|source| FleetError::Read { source })?;
    check_opened(&file, &metadata, guard)?;
    let mut bytes = Vec::new();
    file.take(guard.limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| FleetError::Read { source })?;
    if bytes.len() as u64 > guard.limit {
        return Err(invalid(guard.oversized));
    }
    String::from_utf8(bytes).map_err(|_| invalid(guard.utf8))
}

/// The generated activation record: which published policy, and for an
/// aligned activation which bundle and Core Team roster, placement reads.
///
/// A runtime projection, never authoring input. A schema_version 1 record
/// names one policy, exactly as the unmigrated single-policy activation always
/// has; it carries neither of the optional fields, so its bytes are unchanged.
/// A schema_version 2 record names the source bundle and the selected Core
/// Team revision as well, and only it can cover leadership in direct mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetActivation {
    /// The format of this record: [`ACTIVATION_V1`] or [`ACTIVATION_V2`].
    pub schema_version: u32,
    /// The canonical bundle manifest the policy and roster came from (v2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_bundle_hash: Option<ContentHash>,
    /// SHA-256 of exactly the activated policy bytes.
    pub policy_hash: ContentHash,
    /// The schema those bytes validate under.
    pub policy_schema_version: u32,
    /// The canonical Core Team revision the leadership bindings name (v2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_team_revision_hash: Option<ContentHash>,
    /// When activation replaced the record.
    pub activated_at: String,
}

impl FleetActivation {
    /// Parse and check one record's bytes.
    ///
    /// # Errors
    /// A-07 for anything but a well-formed v1 or v2 record: unknown fields, a
    /// v1 record naming a bundle or roster, or a v2 record missing either.
    pub fn parse(text: &str) -> Result<Self, FleetError> {
        let record: Self = serde_json::from_str(text).map_err(|_| invalid(A07))?;
        let bundle = record.source_bundle_hash.is_some();
        let roster = record.core_team_revision_hash.is_some();
        match record.schema_version {
            ACTIVATION_V1 if !bundle && !roster => Ok(record),
            ACTIVATION_V2 if bundle && roster => Ok(record),
            _ => Err(invalid(A07)),
        }
    }
}

/// The pinned role catalog a Core Team revision was resolved against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleCatalogPin {
    /// The catalog's stable identity.
    pub catalog_id: RoleCatalogId,
    /// The catalog revision.
    pub version: SpecVersion,
    /// The canonical content hash of that catalog revision.
    pub content_hash: ContentHash,
}

/// The immutable canonical manifest of one published orchestration bundle.
///
/// Its canonical content hash is the `source_bundle_hash` an aligned
/// activation names. It records what the publisher read and what it produced,
/// so an auditor can walk from authoring bytes to the artifacts placement read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleManifest {
    /// The manifest format: [`MANIFEST_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The resolver that validated and resolved the bundle.
    pub resolver: String,
    /// SHA-256 of each authoring source's exact bytes, by bundle-relative path.
    pub sources: BTreeMap<String, ContentHash>,
    /// The published fleet policy.
    pub policy_hash: ContentHash,
    /// The schema that policy validates under.
    pub policy_schema_version: u32,
    /// The role catalog the Core Team revision was resolved against.
    pub role_catalog: RoleCatalogPin,
    /// The published canonical Core Team revision.
    pub core_team_revision_hash: ContentHash,
    /// Optional project publication authority, pinned by this manifest's hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication_policy: Option<kontor_core::publication::PublicationPolicy>,
    /// Optional consultation placement, resolved from the same selected project entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consultation_layout: Option<kontor_core::placement::ConsultationLayout>,
    /// Exact selected domain source retained as an immutable artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operational_domain: Option<OperationalDomainPin>,
    /// Optional exact qualification source; activation time is in FleetActivation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualification: Option<routes::QualificationPin>,
}

impl BundleManifest {
    /// The canonical document whose hash is the bundle's identity.
    ///
    /// # Errors
    /// M-09 when the manifest names another format or cannot be canonical.
    pub fn canonicalize(&self) -> Result<CanonicalDocument, FleetError> {
        if let Some(pin) = &self.qualification {
            pin.validate(self)?;
        }
        if let Some(domain) = &self.operational_domain {
            domain.validate(self)?;
        }
        if self.schema_version != MANIFEST_SCHEMA_VERSION
            || self
                .publication_policy
                .as_ref()
                .is_some_and(|policy| policy.validate().is_err())
            || self
                .consultation_layout
                .as_ref()
                .is_some_and(|layout| layout.validate().is_err())
        {
            return Err(invalid(M09));
        }
        CanonicalDocument::from_serializable(self).map_err(|_| invalid(M09))
    }
}

/// Reserved manifest entry for the exact activated Independent Review definition.
pub const FORMAL_REVIEW_SOURCE: &str = "@kontor/formal-review/v1";

const FORMAL_REVIEW_INVALID: &str = "formal_review_source_unproven";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FormalReviewSource {
    schema_version: u32,
    pack_sources: BTreeMap<String, ContentHash>,
    template: CommitteeTemplateSpec,
    definition_hash: ContentHash,
    policy_hash: ContentHash,
    policy_schema_version: u32,
    roster_hash: ContentHash,
    chains: Vec<Option<String>>,
}

fn formal_review_template(template: &CommitteeTemplateSpec) -> bool {
    template.template_id.to_string() == kontor_fleet::INDEPENDENT_REVIEW_TEMPLATE_ID
        && template.diversity == DiversityRule::DistinctProviderPerSlot
        && template.slots.len() == 3
        && template.reviewer_slots().len() == 2
        && template.judge_slot().is_some()
}

fn formal_review_bindings(
    template: &CommitteeTemplateSpec,
    policy: &FleetSnapshot,
) -> Vec<Option<FleetResolution>> {
    template
        .slots
        .iter()
        .map(|slot| {
            policy.resolve(&kontor_fleet::committee_key(
                kontor_fleet::INDEPENDENT_REVIEW_TEMPLATE_ID,
                slot.id.as_str(),
            ))
        })
        .collect()
}

fn chain_names(bindings: &[Option<FleetResolution>]) -> Vec<Option<String>> {
    bindings
        .iter()
        .map(|binding| binding.as_ref().map(|value| value.provenance.chain.clone()))
        .collect()
}

#[derive(Deserialize)]
struct DeclaredPolicy {
    chains: BTreeMap<String, Vec<Vec<String>>>,
    models: BTreeMap<String, DeclaredModel>,
    domains: BTreeMap<String, DeclaredDomain>,
}

#[derive(Deserialize)]
struct DeclaredModel {
    domain: String,
    id: String,
    vendor: String,
}

#[derive(Deserialize)]
struct DeclaredDomain {
    accounts: Vec<String>,
}

#[derive(Debug, Clone)]
struct DeclaredOccurrence {
    step: u16,
    sub_step: u16,
    account: String,
    model: String,
    effort: Option<String>,
    vendor: String,
}

#[derive(Debug, Clone)]
struct DeclaredChain {
    occurrences: Vec<DeclaredOccurrence>,
    free_tail: Option<u16>,
}

impl DeclaredPolicy {
    fn chain(&self, name: &str) -> Option<DeclaredChain> {
        use kontor_fleet::{AllocationConstraints, AllocationExclusion};

        let steps = self.chains.get(name)?;
        let mut occurrences = Vec::new();
        for (index, models) in steps.iter().enumerate() {
            let step = u16::try_from(index + 1).ok()?;
            let mut sub_step = 0u16;
            for entry in models {
                let (key, effort) = entry
                    .split_once('@')
                    .map_or((entry.as_str(), None), |(key, effort)| (key, Some(effort)));
                let model = self.models.get(key)?;
                for account in &self.domains.get(&model.domain)?.accounts {
                    sub_step = sub_step.checked_add(1)?;
                    occurrences.push(DeclaredOccurrence {
                        step,
                        sub_step,
                        account: account.clone(),
                        model: model.id.clone(),
                        effort: effort.map(str::to_owned),
                        vendor: model.vendor.clone(),
                    });
                }
            }
        }
        let final_step = u16::try_from(steps.len()).ok()?;
        let free_tail = (final_step > 1
            && occurrences.iter().any(|route| route.step == final_step)
            && occurrences.iter().all(|route| {
                let restricted = AllocationConstraints::formal_model_exclusion(&route.model);
                if route.step == final_step {
                    restricted == Some(AllocationExclusion::ExhaustionUnproven)
                } else {
                    restricted.is_none()
                }
            }))
        .then_some(final_step);
        Some(DeclaredChain {
            occurrences,
            free_tail,
        })
    }
}

impl DeclaredChain {
    fn occurrence(&self, route: &kontor_fleet::FleetRoute) -> Option<(usize, &DeclaredOccurrence)> {
        let mut matches = self
            .occurrences
            .iter()
            .enumerate()
            .filter(|(_, occurrence)| {
                occurrence.step == route.step
                    && occurrence.account == route.rung.provider.0
                    && occurrence.model == route.rung.model.0
                    && occurrence.effort.as_deref()
                        == route.rung.effort.map(|effort| effort.as_str())
                    && occurrence.vendor == route.vendor
            });
        let (index, occurrence) = matches.next()?;
        matches.next().is_none().then_some((index + 1, occurrence))
    }
}

/// Commit the unique formal revision from the selected validated preset pack.
/// The returned bytes must be published with this manifest.
pub fn commit_formal_review(
    manifest: &mut BundleManifest,
    policy: &FleetSnapshot,
    presets: &ConsultationPresetPack,
    pack_sources: &BTreeMap<String, ContentHash>,
) -> Result<Option<CanonicalDocument>, FleetError> {
    if manifest.sources.contains_key(FORMAL_REVIEW_SOURCE)
        || pack_sources.contains_key(FORMAL_REVIEW_SOURCE)
        || pack_sources.is_empty()
        || pack_sources
            .iter()
            .any(|(name, hash)| manifest.sources.get(name) != Some(hash))
        || &manifest.policy_hash != policy.hash()
        || manifest.policy_schema_version != policy.schema_version()
    {
        return Err(invalid(FORMAL_REVIEW_INVALID));
    }
    presets
        .validate()
        .map_err(|_| invalid(FORMAL_REVIEW_INVALID))?;
    let mut revisions = presets.committee_templates.iter().filter(|template| {
        template.template_id.to_string() == kontor_fleet::INDEPENDENT_REVIEW_TEMPLATE_ID
    });
    let Some(template) = revisions.next() else {
        return Ok(None);
    };
    if revisions.next().is_some() || !formal_review_template(template) {
        return Ok(None);
    }
    let bindings = formal_review_bindings(template, policy);
    if bindings.iter().all(Option::is_none) {
        return Ok(None);
    }
    let definition = template
        .canonicalize()
        .map_err(|_| invalid(FORMAL_REVIEW_INVALID))?;
    let document = CanonicalDocument::from_serializable(&FormalReviewSource {
        schema_version: 1,
        pack_sources: pack_sources.clone(),
        template: template.clone(),
        definition_hash: definition.hash().clone(),
        policy_hash: policy.hash().clone(),
        policy_schema_version: policy.schema_version(),
        roster_hash: manifest.core_team_revision_hash.clone(),
        chains: chain_names(&bindings),
    })
    .map_err(|_| invalid(FORMAL_REVIEW_INVALID))?;
    manifest
        .sources
        .insert(FORMAL_REVIEW_SOURCE.to_owned(), document.hash().clone());
    Ok(Some(document))
}

/// A checked formal definition and its ordered bindings from one bundle.
#[derive(Debug, Clone)]
pub struct FormalReview {
    issuer: ContentHash,
    definition_hash: ContentHash,
    template: CommitteeTemplateSpec,
    bindings: Vec<Option<FleetResolution>>,
    declared: Vec<Option<DeclaredChain>>,
}

/// One occurrence in the resolved chain of an exact activated formal slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormalReviewPosition {
    /// The manifest which committed the exact definition and policy.
    pub issuer: ContentHash,
    /// The canonical formal template definition.
    pub definition_hash: ContentHash,
    /// The exact policy bytes.
    pub policy_hash: ContentHash,
    /// The stable slot of that definition.
    pub slot_id: String,
    /// The Committee function of that slot.
    pub role: AllocationRole,
    /// The exact binding key resolved for the slot.
    pub binding_key: String,
    /// The chain resolved by that key.
    pub chain: String,
    /// One-based rank after policy exclusions, before host filtering.
    pub rank: usize,
    /// One-based occurrence in the complete declared order.
    pub occurrence: usize,
    /// Model-major account position inside the step before policy exclusions.
    pub declared_sub_step: u16,
    /// Whether the restricted group occupies exactly the entire last step.
    pub free_tail: bool,
    /// The exact resolved occurrence, including its step and filtered sub-step.
    pub candidate: AllocationCandidate,
}

fn allocation_role(role: CommitteeRole) -> AllocationRole {
    match role {
        CommitteeRole::Reviewer => AllocationRole::Reviewer,
        CommitteeRole::Judge => AllocationRole::Judge,
    }
}

fn allocation_candidate(route: &kontor_fleet::FleetRoute) -> AllocationCandidate {
    AllocationCandidate {
        rung: route.rung.clone(),
        step: route.step,
        sub_step: route.sub_step,
        vendor: Some(route.vendor.clone()),
        independence: (route.vendor != "unknown").then(|| route.vendor.clone()),
    }
}

impl FormalReviewPosition {
    /// This release holds the free step and refuses paid OpenRouter.
    pub fn eligibility(&self) -> Result<(), kontor_fleet::AllocationExclusion> {
        use kontor_fleet::{AllocationConstraints, AllocationExclusion};

        match AllocationConstraints::formal_model_exclusion(&self.candidate.rung.model.0) {
            Some(AllocationExclusion::ExhaustionUnproven) if !self.free_tail => {
                Err(AllocationExclusion::RestrictedStepOrder)
            }
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }
}

impl FormalReview {
    /// Check the exact definition a governed run pinned.
    #[must_use]
    pub fn matches(&self, template: &CommitteeTemplateSpec, definition_hash: &ContentHash) -> bool {
        self.definition_hash == *definition_hash && self.template == *template
    }

    /// The ordered binding of this exact slot and role.
    #[must_use]
    pub fn binding(&self, slot: &str, role: AllocationRole) -> Option<&FleetResolution> {
        self.bindings[self.slot_index(slot, role)?].as_ref()
    }

    fn slot_index(&self, slot: &str, role: AllocationRole) -> Option<usize> {
        self.template
            .slots
            .iter()
            .position(|item| item.id.as_str() == slot && allocation_role(item.role) == role)
    }

    /// Prove one occurrence by its policy rank and exact slot.
    #[must_use]
    pub fn position(
        &self,
        slot: &str,
        role: AllocationRole,
        rank: usize,
    ) -> Option<FormalReviewPosition> {
        let index = self.slot_index(slot, role)?;
        let binding = self.bindings[index].as_ref()?;
        let route = binding.routes.get(rank.checked_sub(1)?)?;
        let declared = self.declared[index].as_ref()?;
        let (occurrence, original) = declared.occurrence(route)?;
        if route.step == 0 || route.sub_step == 0 || route.vendor == "unknown" {
            return None;
        }
        Some(FormalReviewPosition {
            issuer: self.issuer.clone(),
            definition_hash: self.definition_hash.clone(),
            policy_hash: binding.provenance.policy_hash.clone(),
            slot_id: slot.to_owned(),
            role,
            binding_key: binding.provenance.binding_key.clone(),
            chain: binding.provenance.chain.clone(),
            rank,
            occurrence,
            declared_sub_step: original.sub_step,
            free_tail: declared.free_tail == Some(route.step),
            candidate: allocation_candidate(route),
        })
    }

    /// Prove a replacement only when its full rung identifies one occurrence.
    #[must_use]
    pub fn unique_position(
        &self,
        slot: &str,
        role: AllocationRole,
        rung: &kontor_core::spec::ModelRung,
    ) -> Option<FormalReviewPosition> {
        let slot_index = self.slot_index(slot, role)?;
        let declared = self.declared[slot_index].as_ref()?;
        let occurrences = declared.occurrences.iter().filter(|route| {
            route.account == rung.provider.0
                && route.model == rung.model.0
                && route.effort.as_deref() == rung.effort.map(|effort| effort.as_str())
        });
        if occurrences.count() != 1 {
            return None;
        }
        let index = self.bindings[slot_index]
            .as_ref()?
            .routes
            .iter()
            .position(|route| route.rung == *rung)?;
        self.position(slot, role, index + 1)
    }
}

/// Verify the committed body's canonical definition, source commitments and bindings.
pub fn verify_formal_review_source(
    manifest: &BundleManifest,
    policy: &FleetSnapshot,
    text: &str,
) -> Result<FormalReview, FleetError> {
    let hash = manifest
        .sources
        .get(FORMAL_REVIEW_SOURCE)
        .ok_or_else(|| invalid(FORMAL_REVIEW_INVALID))?;
    let document =
        CanonicalDocument::from_stored(text, hash).map_err(|_| invalid(FORMAL_REVIEW_INVALID))?;
    let source: FormalReviewSource = document
        .deserialize()
        .map_err(|_| invalid(FORMAL_REVIEW_INVALID))?;
    let definition = source
        .template
        .canonicalize()
        .map_err(|_| invalid(FORMAL_REVIEW_INVALID))?;
    let bindings = formal_review_bindings(&source.template, policy);
    if source.schema_version != 1
        || !formal_review_template(&source.template)
        || definition.hash() != &source.definition_hash
        || source.policy_hash != manifest.policy_hash
        || &source.policy_hash != policy.hash()
        || source.policy_schema_version != manifest.policy_schema_version
        || source.policy_schema_version != policy.schema_version()
        || source.roster_hash != manifest.core_team_revision_hash
        || source.pack_sources.is_empty()
        || source.pack_sources.contains_key(FORMAL_REVIEW_SOURCE)
        || source
            .pack_sources
            .iter()
            .any(|(name, hash)| manifest.sources.get(name) != Some(hash))
        || source.chains != chain_names(&bindings)
        || bindings.iter().all(Option::is_none)
    {
        return Err(invalid(FORMAL_REVIEW_INVALID));
    }
    let order: DeclaredPolicy =
        serde_yaml_ng::from_str(policy.raw()).map_err(|_| invalid(FORMAL_REVIEW_INVALID))?;
    let declared = bindings
        .iter()
        .map(|binding| {
            binding
                .as_ref()
                .map(|binding| {
                    order
                        .chain(&binding.provenance.chain)
                        .ok_or_else(|| invalid(FORMAL_REVIEW_INVALID))
                })
                .transpose()
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(FormalReview {
        issuer: manifest.canonicalize()?.hash().clone(),
        definition_hash: source.definition_hash,
        template: source.template,
        bindings,
        declared,
    })
}

fn read_formal_review(
    root: &Path,
    manifest: &BundleManifest,
    policy: &FleetSnapshot,
) -> Result<Option<FormalReview>, FleetError> {
    manifest
        .sources
        .get(FORMAL_REVIEW_SOURCE)
        .map(|hash| {
            let text = routes::read_source(root, hash)?;
            verify_formal_review_source(manifest, policy, &text)
        })
        .transpose()
}
/// The path of the published policy `hash`.
#[must_use]
pub fn policy_path(state_root: &Path, hash: &ContentHash) -> PathBuf {
    state_root
        .join(FLEET_HISTORY_DIR)
        .join(format!("{hash}.yml"))
}

/// The path of the published Core Team revision `hash`.
#[must_use]
pub fn roster_path(state_root: &Path, hash: &ContentHash) -> PathBuf {
    state_root
        .join(CORE_TEAM_HISTORY_DIR)
        .join(format!("{hash}.json"))
}

/// The path of the published bundle manifest `hash`.
#[must_use]
pub fn manifest_path(state_root: &Path, hash: &ContentHash) -> PathBuf {
    state_root
        .join(ORCHESTRATION_HISTORY_DIR)
        .join(format!("{hash}.json"))
}

/// Read and check the activation record.
///
/// # Errors
/// A-10 when there is no record, otherwise its file rules and A-07.
pub fn read_activation(state_root: &Path) -> Result<FleetActivation, FleetError> {
    let text = read_named(
        state_root,
        &state_root.join(FLEET_ACTIVATION_FILE),
        &ACTIVATION_GUARD,
        A10,
    )?;
    FleetActivation::parse(&text)
}

/// The bytes published under policy `hash`, under the artifact's file rules.
///
/// # Errors
/// A-08 when nothing is published under `hash`, otherwise the file rules.
pub fn read_policy(state_root: &Path, hash: &ContentHash) -> Result<String, FleetError> {
    read_named(
        state_root,
        &policy_path(state_root, hash),
        &POLICY_GUARD,
        A08,
    )
}

/// The published policy `hash`, re-read, re-hashed and re-validated.
///
/// # Errors
/// As [`read_policy`], then as [`FleetSnapshot::published`].
pub fn verify_policy(state_root: &Path, hash: &ContentHash) -> Result<FleetSnapshot, FleetError> {
    FleetSnapshot::published(hash, &read_policy(state_root, hash)?)
}

/// The published Core Team revision `hash`: canonical bytes, their address,
/// and the shape of a Core Team revision.
///
/// # Errors
/// C-07 when nothing is published under `hash`, its file rules, C-08 when the
/// bytes are not canonical or not that address, and L-01/L-02 when they are
/// not a Core Team revision with unique slots.
pub fn verify_roster(
    state_root: &Path,
    hash: &ContentHash,
) -> Result<CanonicalDocument, FleetError> {
    let text = read_named(
        state_root,
        &roster_path(state_root, hash),
        &ROSTER_GUARD,
        C07,
    )?;
    let roster = CanonicalDocument::from_stored(&text, hash).map_err(|_| invalid(C08))?;
    LeadershipKey::pinned_slots(&roster)?;
    Ok(roster)
}

/// The published bundle manifest `hash`: canonical bytes, their address and
/// the manifest format.
///
/// # Errors
/// M-07 when nothing is published under `hash`, its file rules, M-08 and M-09.
pub fn verify_manifest(
    state_root: &Path,
    hash: &ContentHash,
) -> Result<BundleManifest, FleetError> {
    let text = read_named(
        state_root,
        &manifest_path(state_root, hash),
        &MANIFEST_GUARD,
        M07,
    )?;
    let document = CanonicalDocument::from_stored(&text, hash).map_err(|_| invalid(M08))?;
    let manifest: BundleManifest = document.deserialize().map_err(|_| invalid(M09))?;
    if let Some(pin) = &manifest.qualification {
        pin.validate(&manifest)?;
    }
    if let Some(domain) = &manifest.operational_domain {
        domain.validate(&manifest)?;
    }
    if manifest.schema_version != MANIFEST_SCHEMA_VERSION
        || manifest
            .publication_policy
            .as_ref()
            .is_some_and(|policy| policy.validate().is_err())
        || manifest
            .consultation_layout
            .as_ref()
            .is_some_and(|layout| layout.validate().is_err())
    {
        return Err(invalid(M09));
    }
    Ok(manifest)
}

/// One activation, with every artifact it names verified.
#[derive(Debug)]
pub struct Activated {
    /// The activation record.
    pub record: FleetActivation,
    /// The activated policy, admitted through [`FleetSnapshot::activated`].
    pub policy: FleetSnapshot,
    /// The bundle manifest and selected roster, for a v2 record.
    pub bundle: Option<ActivatedBundle>,
}

/// The aligned half of a v2 activation.
#[derive(Debug)]
pub struct ActivatedBundle {
    /// The manifest the record names.
    pub manifest: BundleManifest,
    /// The exact canonical Core Team revision the manifest and record name.
    pub roster: CanonicalDocument,
    formal_review: Option<FormalReview>,
}

/// One published bundle with every artifact its manifest names verified.
#[derive(Debug)]
pub struct VerifiedBundle {
    /// The manifest.
    pub manifest: BundleManifest,
    /// The policy it names, admitted through [`FleetSnapshot::activated`]
    /// under the manifest's own hash and schema.
    pub policy: FleetSnapshot,
    /// The exact canonical Core Team revision it names.
    pub roster: CanonicalDocument,
    /// The formal review definition and bindings committed by this bundle.
    pub formal_review: Option<FormalReview>,
}

/// Verify one published bundle in full: manifest, then policy, then roster,
/// then that the roster was resolved against the role catalog the manifest
/// pins. Activation runs this before it replaces the record, so a record never
/// names a bundle that did not verify when it was written.
///
/// # Errors
/// The first check that fails.
pub fn verify_bundle(state_root: &Path, hash: &ContentHash) -> Result<VerifiedBundle, FleetError> {
    let manifest = verify_manifest(state_root, hash)?;
    let (policy, roster, formal_review) = verify_contents(state_root, &manifest)?;
    Ok(VerifiedBundle {
        manifest,
        policy,
        roster,
        formal_review,
    })
}

/// Read and verify the activation and every artifact it names, in order:
/// record, then (v2) manifest, then policy, then (v2) roster.
///
/// # Errors
/// The first check that fails; A-11 when a v2 record and its manifest name
/// different policy, schema or roster.
pub fn load(state_root: &Path) -> Result<Activated, FleetError> {
    let record = read_activation(state_root)?;
    let Some(bundle_hash) = record.source_bundle_hash.as_ref() else {
        let policy = FleetSnapshot::activated(
            &record.policy_hash,
            record.policy_schema_version,
            &read_policy(state_root, &record.policy_hash)?,
        )?;
        return Ok(Activated {
            record,
            policy,
            bundle: None,
        });
    };
    let manifest = verify_manifest(state_root, bundle_hash)?;
    let agrees = manifest.policy_hash == record.policy_hash
        && manifest.policy_schema_version == record.policy_schema_version
        && Some(&manifest.core_team_revision_hash) == record.core_team_revision_hash.as_ref();
    if !agrees {
        return Err(invalid(A11));
    }
    let (policy, roster, formal_review) = verify_contents(state_root, &manifest)?;
    Ok(Activated {
        record,
        policy,
        bundle: Some(ActivatedBundle {
            manifest,
            roster,
            formal_review,
        }),
    })
}

/// The policy and roster one verified manifest names.
fn verify_contents(
    state_root: &Path,
    manifest: &BundleManifest,
) -> Result<(FleetSnapshot, CanonicalDocument, Option<FormalReview>), FleetError> {
    let policy = FleetSnapshot::activated(
        &manifest.policy_hash,
        manifest.policy_schema_version,
        &read_policy(state_root, &manifest.policy_hash)?,
    )?;
    let roster = verify_roster(state_root, &manifest.core_team_revision_hash)?;
    let resolved: CatalogPinView = roster.deserialize().map_err(|_| invalid(M10))?;
    let pinned = &manifest.role_catalog;
    let agrees = resolved.value.catalog_hash == pinned.content_hash
        && resolved.value.seats.iter().all(|seat| {
            seat.role.catalog_id == pinned.catalog_id
                && seat.role.catalog_revision == pinned.version
        });
    if !agrees {
        return Err(invalid(M10));
    }
    if manifest.operational_domain.is_some() {
        domain::read_domain(state_root, manifest, &roster)?;
    }
    if let Some(pin) = &manifest.qualification {
        routes::validate_qualifications(
            manifest,
            &policy,
            &routes::read_source(state_root, &pin.source_hash)?,
        )?;
    }
    if manifest.sources.contains_key(routes::PROJECT_SOURCE) {
        routes::read_matrix(state_root, manifest)?;
    }
    let formal_review = read_formal_review(state_root, manifest, &policy)?;
    Ok((policy, roster, formal_review))
}

/// The catalog facts of a canonical Core Team revision, and nothing else.
#[derive(Deserialize)]
struct CatalogPinView {
    value: CatalogPinRoster,
}

#[derive(Deserialize)]
struct CatalogPinRoster {
    catalog_hash: ContentHash,
    seats: Vec<CatalogPinSeat>,
}

#[derive(Deserialize)]
struct CatalogPinSeat {
    role: CatalogPinRole,
}

#[derive(Deserialize)]
struct CatalogPinRole {
    catalog_id: RoleCatalogId,
    catalog_revision: SpecVersion,
}

impl Activated {
    /// The leadership key of one slot of the selected roster.
    ///
    /// # Errors
    /// D-01 for a v1 activation, which selects no roster; L-02 when the roster
    /// does not pin the slot exactly once.
    pub fn leadership_key(&self, role_slot_id: &RoleSlotId) -> Result<LeadershipKey, FleetError> {
        let bundle = self.bundle.as_ref().ok_or_else(|| invalid(D01))?;
        LeadershipKey::for_pinned_slot(&bundle.roster, role_slot_id)
    }

    /// Resolve one canonical binding key against the activated policy.
    ///
    /// A team, committee or advisor key resolves through
    /// [`FleetSnapshot::resolve`]. A leadership key is never resolved from its
    /// text: its revision hash must be the selected roster's, and the key is
    /// rebuilt from that verified roster and the slot before it is looked up.
    ///
    /// # Errors
    /// V-32 for a key outside the five families, D-01 and D-02 for a leadership
    /// key the activation cannot cover, and D-03 when nothing binds the key.
    pub fn resolve(&self, binding_key: &str) -> Result<FleetResolution, FleetError> {
        if let Some(rest) = binding_key.strip_prefix("leadership/") {
            let mut parts = rest.split('/');
            let (Some(hash), Some(slot), None) = (parts.next(), parts.next(), parts.next()) else {
                return Err(invalid(kontor_fleet::rule::V32));
            };
            let hash = ContentHash::parse(hash).map_err(|_| invalid(kontor_fleet::rule::V32))?;
            let slot = RoleSlotId::parse(slot).map_err(|_| invalid(kontor_fleet::rule::V32))?;
            let bundle = self.bundle.as_ref().ok_or_else(|| invalid(D01))?;
            if bundle.roster.hash() != &hash {
                return Err(invalid(D02));
            }
            let key = self.leadership_key(&slot)?;
            return self
                .policy
                .resolve_leadership(&key)
                .ok_or_else(|| invalid(D03));
        }
        if !binding_key.starts_with("team/")
            && !binding_key.starts_with("committee/")
            && !binding_key.starts_with("advisor/")
        {
            return Err(invalid(kontor_fleet::rule::V32));
        }
        self.policy.resolve(binding_key).ok_or_else(|| invalid(D03))
    }
}

/// One joint direct-mode allocation request, as the CLI's `allocation`
/// argument declares it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointAllocationRequest {
    /// The rule the reviewers are held to.
    pub diversity: AllocationDiversity,
    /// The slots, in the order the allocation is decided.
    pub slots: Vec<JointSlotRequest>,
}

/// One slot of a joint allocation request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointSlotRequest {
    /// The slot's stable id, unique within the request.
    pub slot_id: String,
    /// What the slot does.
    pub role: AllocationRole,
    /// The canonical binding the slot resolves.
    pub binding_key: String,
    /// Account aliases that cannot take this slot now.
    #[serde(default)]
    pub unavailable_accounts: BTreeSet<String>,
    /// Vendors this slot must avoid.
    #[serde(default)]
    pub excluded_vendors: BTreeSet<String>,
}

impl JointSlotRequest {
    /// The eligibility this slot is allocated under.
    #[must_use]
    pub fn eligibility(&self) -> Eligibility {
        Eligibility {
            unavailable_accounts: self.unavailable_accounts.clone(),
            excluded_vendors: self.excluded_vendors.clone(),
        }
    }
}

/// The activation one joint allocation was decided under: one policy and,
/// for an aligned activation, one bundle and roster, shared by every slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActivationProvenance {
    /// SHA-256 of exactly the activated policy bytes.
    pub policy_hash: ContentHash,
    /// The schema those bytes validate under.
    pub policy_schema_version: u32,
    /// The orchestration bundle, for a schema_version 2 activation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_bundle_hash: Option<ContentHash>,
    /// The selected Core Team revision, for a schema_version 2 activation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_team_revision_hash: Option<ContentHash>,
}

/// One slot of a joint allocation: its exact binding and the allocator's
/// verdict for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JointSlotSelection {
    /// The canonical binding the slot resolved.
    pub binding_key: String,
    /// The chain that binding is bound to.
    pub chain: String,
    /// What the policy removed from that chain before any allocation.
    pub excluded_by_policy: Vec<PolicyExclusion>,
    /// The allocator's verdict: eligibility, considered candidates, selection.
    #[serde(flatten)]
    pub allocation: SlotAllocation,
    /// The activated occurrence selected by this structural proposal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formal_review_position: Option<FormalReviewPosition>,
}

/// A whole Committee's direct-mode allocation from one activated snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JointSelection {
    /// The one activation every slot was resolved against.
    pub provenance: ActivationProvenance,
    /// The rule the reviewers were held to.
    pub diversity: AllocationDiversity,
    /// Every slot, in request order.
    pub slots: Vec<JointSlotSelection>,
    /// `Some` exactly when no complete allocation exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<AllocationFailure>,
}

impl JointSelection {
    /// Whether every slot has a route.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.blocked.is_none()
    }
}

impl Activated {
    /// The formal review authority of this verified activation, when committed.
    #[must_use]
    pub fn formal_review(&self) -> Option<&FormalReview> {
        let review = self.bundle.as_ref()?.formal_review.as_ref()?;
        (self.record.schema_version == ACTIVATION_V2
            && self.record.source_bundle_hash.as_ref() == Some(&review.issuer))
        .then_some(review)
    }
    /// The activation every resolution against this snapshot names.
    #[must_use]
    pub fn provenance(&self) -> ActivationProvenance {
        ActivationProvenance {
            policy_hash: self.record.policy_hash.clone(),
            policy_schema_version: self.record.policy_schema_version,
            source_bundle_hash: self.record.source_bundle_hash.clone(),
            core_team_revision_hash: self.record.core_team_revision_hash.clone(),
        }
    }

    /// Allocate one Committee's slots together against this one verified
    /// snapshot, through [`kontor_fleet::allocate_constrained`].
    ///
    /// Every slot's binding is resolved first, exactly as a single binding is,
    /// and any slot that cannot be resolved refuses the whole request: there
    /// is no partial allocation. Each route carries the policy's vendor; a
    /// vendor the policy names `unknown` gives a reviewer no independence key.
    /// A request with any slot bound to the formal Independent Review holds
    /// every slot to that protocol's constraints
    /// ([`kontor_fleet::committee_constraints`]); any other request is
    /// allocated exactly as before.
    ///
    /// # Errors
    /// J-03 for no slot, J-04 for a repeated `slot_id`, then as
    /// [`Self::resolve`] for the first slot that cannot be resolved.
    pub fn allocate(&self, request: &JointAllocationRequest) -> Result<JointSelection, FleetError> {
        if request.slots.is_empty() {
            return Err(invalid(J03));
        }
        let ids: BTreeSet<&str> = request
            .slots
            .iter()
            .map(|slot| slot.slot_id.as_str())
            .collect();
        if ids.len() != request.slots.len() {
            return Err(invalid(J04));
        }
        let resolutions = request
            .slots
            .iter()
            .map(|slot| self.resolve(&slot.binding_key))
            .collect::<Result<Vec<_>, _>>()?;
        let review = self
            .formal_review()
            .filter(|_| request.diversity == AllocationDiversity::DistinctVendorPerReviewer);
        let positions: Vec<_> = request
            .slots
            .iter()
            .zip(&resolutions)
            .enumerate()
            .map(|(index, (slot, resolution))| {
                review
                    .filter(|review| {
                        review.template.slots.get(index).is_some_and(|item| {
                            item.id.as_str() == slot.slot_id
                                && allocation_role(item.role) == slot.role
                        })
                    })
                    .filter(|review| review.binding(&slot.slot_id, slot.role) == Some(resolution))
            })
            .collect();
        let slots: Vec<AllocationSlot> = request
            .slots
            .iter()
            .zip(&resolutions)
            .map(|(slot, resolution)| AllocationSlot {
                slot_id: slot.slot_id.clone(),
                role: slot.role,
                eligibility: slot.eligibility(),
                candidates: resolution.routes.iter().map(allocation_candidate).collect(),
            })
            .collect();
        // The formal Independent Review's constraints follow from the slots'
        // own bindings: one slot bound to its protocol holds every slot of the
        // request, and the request has no field that could relax them.
        let constraints = request
            .slots
            .iter()
            .filter_map(|slot| kontor_fleet::committee_template_of(&slot.binding_key))
            .map(|template| {
                kontor_fleet::committee_constraints(
                    template,
                    request.slots.iter().map(|slot| slot.slot_id.clone()),
                )
            })
            .find(|constraints| !constraints.is_empty())
            .unwrap_or_default();
        let allocation =
            constraints.allocate_with_positions(request.diversity, &slots, |slot, rank| {
                let item = &request.slots[slot];
                positions[slot]?
                    .position(&item.slot_id, item.role, rank + 1)
                    .map(|position| position.eligibility())
            });
        Ok(JointSelection {
            provenance: self.provenance(),
            diversity: allocation.diversity,
            blocked: allocation.blocked,
            slots: allocation
                .slots
                .into_iter()
                .zip(resolutions)
                .enumerate()
                .map(|(index, (allocation, resolution))| {
                    let item = &request.slots[index];
                    let formal_review_position = positions[index].and_then(|review| {
                        review.position(&item.slot_id, item.role, allocation.selected_index? + 1)
                    });
                    JointSlotSelection {
                        binding_key: resolution.provenance.binding_key,
                        chain: resolution.provenance.chain,
                        excluded_by_policy: resolution.excluded,
                        allocation,
                        formal_review_position,
                    }
                })
                .collect(),
        })
    }
}

/// The direct-mode joint read: load and verify the activation once, then
/// allocate every slot against that one snapshot.
///
/// # Errors
/// As [`load`] and [`Activated::allocate`].
pub fn allocate(
    state_root: &Path,
    request: &JointAllocationRequest,
) -> Result<JointSelection, FleetError> {
    load(state_root)?.allocate(request)
}

/// One planning pair's placement request (ASMA-8282): the existing binding
/// key the caller names for each member, and that member's eligibility.
///
/// It names no diversity rule and no role. Both members are always held to
/// distinct actual vendors, so no request can waive that, and neither member
/// is a Committee reviewer or Judge.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanningPairRequest {
    /// Exactly two members, `seat-a` then `seat-b`.
    pub members: Vec<PlanningPairMemberRequest>,
}

/// One member of a planning pair's placement request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanningPairMemberRequest {
    /// The member slot.
    pub slot: PlanningPairSlot,
    /// The existing canonical binding the member resolves.
    pub binding_key: String,
    /// Account aliases that cannot take this member now.
    #[serde(default)]
    pub unavailable_accounts: BTreeSet<String>,
    /// Vendors this member must avoid.
    #[serde(default)]
    pub excluded_vendors: BTreeSet<String>,
}

/// A planning pair's placement from one activated snapshot.
///
/// `selection` is the shared allocator's receipt, exactly as a joint
/// allocation of the two members answers it. `members` is present only when
/// that allocation placed both; otherwise the placement is the defined block
/// result and nothing may be launched from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanningPairPlacement {
    /// Always [`ConsultationProtocol::PlanningPair`].
    pub protocol: ConsultationProtocol,
    /// The shared allocator's receipt.
    pub selection: JointSelection,
    /// The canonical hash of the protocol and that receipt, which the frozen
    /// members and every finding they record are bound to.
    pub placement_hash: ContentHash,
    /// The two frozen members, when both were placed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<PlanningPairMembers>,
}

impl PlanningPairPlacement {
    /// Whether both members were placed.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.members.is_some()
    }
}

impl Activated {
    /// Place one planning pair's two members against this one verified
    /// snapshot.
    ///
    /// This is a joint allocation and nothing else: each member's binding is
    /// resolved through [`Self::resolve`], and [`Self::allocate`] runs
    /// [`kontor_fleet::allocate`] with both members as reviewers under
    /// [`AllocationDiversity::DistinctVendorPerReviewer`]. So the members
    /// never share an actual vendor — the policy's model maker, not the
    /// account alias or the harness — and a member whose only routes have an
    /// unknown maker is not placed.
    ///
    /// # Errors
    /// PP-01 unless the request names `seat-a` then `seat-b`; as
    /// [`Self::allocate`] for a member binding that cannot be resolved; PP-02
    /// when the receipt cannot be canonical or the placed members cannot be
    /// frozen.
    pub fn place_planning_pair(
        &self,
        request: &PlanningPairRequest,
    ) -> Result<PlanningPairPlacement, FleetError> {
        let slots: Vec<PlanningPairSlot> =
            request.members.iter().map(|member| member.slot).collect();
        if slots != PlanningPairSlot::ALL {
            return Err(invalid(PP01));
        }
        let joint = JointAllocationRequest {
            diversity: AllocationDiversity::DistinctVendorPerReviewer,
            slots: request
                .members
                .iter()
                .map(|member| JointSlotRequest {
                    slot_id: member.slot.as_str().to_owned(),
                    role: AllocationRole::Reviewer,
                    binding_key: member.binding_key.clone(),
                    unavailable_accounts: member.unavailable_accounts.clone(),
                    excluded_vendors: member.excluded_vendors.clone(),
                })
                .collect(),
        };
        let selection = self.allocate(&joint)?;
        let receipt = serde_json::to_value(&selection).map_err(|_| invalid(PP02))?;
        let placement_hash = CanonicalDocument::from_value(&serde_json::json!({
            "schema_version": 1,
            "protocol": ConsultationProtocol::PlanningPair.as_str(),
            "selection": receipt,
        }))
        .map_err(|_| invalid(PP02))?
        .hash()
        .clone();
        let members = if selection.is_complete() {
            let members = request
                .members
                .iter()
                .zip(&selection.slots)
                .map(|(member, slot)| {
                    slot.allocation
                        .selected
                        .as_ref()
                        .map(|selected| PlanningPairMember {
                            slot: member.slot,
                            binding_key: slot.binding_key.clone(),
                            route: selected.rung.clone(),
                            vendor: selected.independence.clone().unwrap_or_default(),
                        })
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| invalid(PP02))?;
            Some(
                PlanningPairMembers::freeze(placement_hash.clone(), members)
                    .map_err(|_| invalid(PP02))?,
            )
        } else {
            None
        };
        Ok(PlanningPairPlacement {
            protocol: ConsultationProtocol::PlanningPair,
            selection,
            placement_hash,
            members,
        })
    }
}

/// The direct-mode planning pair read: load and verify the activation once,
/// then place both members against that one snapshot.
///
/// # Errors
/// As [`load`] and [`Activated::place_planning_pair`].
pub fn place_planning_pair(
    state_root: &Path,
    request: &PlanningPairRequest,
) -> Result<PlanningPairPlacement, FleetError> {
    load(state_root)?.place_planning_pair(request)
}

/// The direct-mode read: load and verify the activation, resolve one binding
/// and choose under the stated eligibility.
///
/// Fails closed at every step; there is no `fleet.yml` and no last-valid
/// fallback. A choice with no eligible route is returned as the defined block
/// result (`selected` is `None`), which the caller must not launch.
///
/// # Errors
/// As [`load`] and [`Activated::resolve`].
pub fn resolve(
    state_root: &Path,
    binding_key: &str,
    eligibility: &Eligibility,
) -> Result<FleetSelection, FleetError> {
    Ok(load(state_root)?.resolve(binding_key)?.select(eligibility))
}

/// The checks that must hold for the file actually opened, not only for the
/// path checked before it: the same inode, and no forbidden permission bit on
/// the handle itself.
fn check_opened(
    file: &std::fs::File,
    checked: &std::fs::Metadata,
    guard: &Guard,
) -> Result<(), FleetError> {
    let opened = file
        .metadata()
        .map_err(|source| FleetError::Read { source })?;
    if opened.dev() != checked.dev() || opened.ino() != checked.ino() {
        return Err(invalid(guard.swapped));
    }
    if opened.mode() & guard.forbidden_mode != 0 {
        return Err(invalid(guard.writable));
    }
    Ok(())
}

fn read_named(
    state_root: &Path,
    path: &Path,
    guard: &Guard,
    absent: &'static str,
) -> Result<String, FleetError> {
    match read_guarded(state_root, path, guard) {
        Err(FleetError::Read { source }) if source.kind() == std::io::ErrorKind::NotFound => {
            Err(invalid(absent))
        }
        other => other,
    }
}

fn invalid(rule: &'static str) -> FleetError {
    FleetError::Invalid { rule }
}

#[cfg(test)]
mod tests;
