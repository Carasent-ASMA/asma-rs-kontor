//! One test configuration for the crate: settings, role texts and activation.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use kontor_core::id::{
    ContentHash, ExternalName, RoleCatalogId, RoleCode, RoleSlotId, SCHEMA_VERSION, SpecVersion,
};
use kontor_core::spec::CatalogRoleRef;
use kontor_fleet::FleetSnapshot;
use kontor_fleet_activation::routes::{self, QualificationPin};
use kontor_fleet_activation::{
    ACTIVATION_V2, BundleManifest, FLEET_ACTIVATION_FILE, FleetActivation, MANIFEST_SCHEMA_VERSION,
    RoleCatalogPin,
};
use serde::Serialize;

use crate::roles::DeskConfig;

pub(crate) const SETTINGS: &str = r"
reviewer: team/pr-review-desk/reviewer
advisors: [security, database, contracts]
max_advisors: 3
companies: [deepseek, meta, openai, anthropic]
timeout_minutes: 5
rules_skip: '\.md$|(^|/)tests?/'
no_text: '\.png$'
rules:
  - {advisor: security, reason: auth, path: 'auth'}
  - {advisor: security, reason: permissions, code: '(?i)\bpermissions?\b'}
  - {advisor: database, reason: db, path: '\.sql$'}
  - {advisor: database, reason: stored data, path: '(^|/)migrations/'}
";

pub(crate) const ROLES: &str = r#"
schema_version: 1
reviewer:
  personality: Calm and careful.
  looks_for: Look for whole-change failures.
  skills: []
advisors:
  security:
    seat: REV SEC
    settles: login, permissions, personal data
    harms: [leak]
    personality: Suspicious by default.
    looks_for: Your subject is security and personal data.
    skills: []
  database:
    seat: REV DB
    settles: schema, migrations, stored data
    harms: [data]
    personality: Conservative and concrete.
    looks_for: Your subject is the database and stored data.
    skills: []
  contracts:
    seat: REV API
    settles: what other code or services expect
    harms: [user_error, broken_service]
    personality: Literal and patient.
    looks_for: Your subject is what other code and other services expect.
    skills: []
"#;

pub(crate) const ORCHESTRATION: &str = r"schema_version: 1
project:
  runtime:
    matrix:
      - {harness: opencode, provider: opencode}
      - {harness: paseo, provider: claude}
      - {harness: paseo, provider: codex}
      - {harness: acp-agent, provider: glm-acp-agent}
";

pub(crate) fn config() -> DeskConfig {
    DeskConfig::parse(SETTINGS, ROLES).unwrap()
}

#[derive(Serialize)]
struct Envelope<'a> {
    schema_version: kontor_core::id::SchemaVersion,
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

fn seat(slot: &str, code: &str, title: &str, catalog: RoleCatalogId) -> Seat {
    Seat {
        role_slot_id: RoleSlotId::parse(slot).unwrap(),
        role: CatalogRoleRef {
            catalog_id: catalog,
            catalog_revision: SpecVersion::FIRST,
            role_code: RoleCode::parse(code).unwrap(),
            standard_title: ExternalName::parse(title).unwrap(),
            custom_display_name: None,
        },
        presence: "required",
        ad_hoc_allowed: false,
    }
}

fn private(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// Publish and activate a schema 2 bundle around a policy, with the route
/// matrix and optional qualification bytes retained by the activation.
pub(crate) fn activate_routes(
    state: &Path,
    yaml: &str,
    orchestration: &str,
    qualifications: Option<&str>,
) {
    let catalog = RoleCatalogId::generate();
    let seats = [
        seat("lsa", "LSA", "Lead Software Architect", catalog),
        seat("tpm", "TPM", "Technical Program Manager", catalog),
    ];
    let roster = kontor_core::id::CanonicalDocument::from_serializable(&Envelope {
        schema_version: SCHEMA_VERSION,
        value: Roster {
            version: SpecVersion::FIRST,
            catalog_hash: ContentHash::of(b"catalog"),
            seats: &seats,
        },
    })
    .unwrap();
    let snapshot = FleetSnapshot::parse_policy(yaml).unwrap();
    let policy_hash = snapshot.hash().clone();
    private(
        &kontor_fleet_activation::policy_path(state, &policy_hash),
        yaml.as_bytes(),
    );
    private(
        &kontor_fleet_activation::roster_path(state, roster.hash()),
        roster.json().as_bytes(),
    );
    let project_hash = ContentHash::of(orchestration.as_bytes());
    private(
        &routes::source_path(state, &project_hash),
        orchestration.as_bytes(),
    );
    let mut sources = BTreeMap::from([
        ("fleet.yml".to_owned(), policy_hash.clone()),
        (
            "orchestration.yml".to_owned(),
            ContentHash::of(b"orchestration"),
        ),
        (
            "teams/core-team.yml".to_owned(),
            ContentHash::of(b"core team"),
        ),
        (routes::PROJECT_SOURCE.to_owned(), project_hash),
    ]);
    let mut qualification = None;
    if let Some(text) = qualifications {
        let hash = ContentHash::of(text.as_bytes());
        private(&routes::source_path(state, &hash), text.as_bytes());
        sources.insert(routes::QUALIFICATION_SOURCE.to_owned(), hash.clone());
        qualification = Some(QualificationPin {
            source: routes::QUALIFICATION_SOURCE.to_owned(),
            source_hash: hash,
        });
    }
    let manifest = BundleManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        resolver: "kontor-fleet 0.3.0".to_owned(),
        publication_policy: None,
        consultation_layout: None,
        operational_domain: None,
        qualification,
        sources,
        policy_hash: policy_hash.clone(),
        policy_schema_version: 2,
        role_catalog: RoleCatalogPin {
            catalog_id: catalog,
            version: SpecVersion::FIRST,
            content_hash: ContentHash::of(b"catalog"),
        },
        core_team_revision_hash: roster.hash().clone(),
    };
    let document = manifest.canonicalize().unwrap();
    private(
        &kontor_fleet_activation::manifest_path(state, document.hash()),
        document.json().as_bytes(),
    );
    let record = FleetActivation {
        schema_version: ACTIVATION_V2,
        source_bundle_hash: Some(document.hash().clone()),
        policy_hash,
        policy_schema_version: 2,
        core_team_revision_hash: Some(roster.hash().clone()),
        activated_at: "2026-12-26T00:00:00Z".to_owned(),
    };
    private(
        &state.join(FLEET_ACTIVATION_FILE),
        &serde_json::to_vec_pretty(&record).unwrap(),
    );
}

pub(crate) fn activate(state: &Path, yaml: &str) {
    activate_routes(state, yaml, ORCHESTRATION, None);
}
