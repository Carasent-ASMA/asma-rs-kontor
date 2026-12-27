use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;

use kontor_core::id::{ExternalName, RoleCode, SCHEMA_VERSION, SchemaVersion};
use kontor_core::spec::CatalogRoleRef;
use kontor_fleet::rule::{A09, L01, L02, P07, V32};

use super::rule::*;
use super::*;

#[path = "domain_tests.rs"]
mod domains;

const TEAM: &str = "team/01936f5a-0000-7000-8000-000000000102/implement";
const COMMITTEE: &str = "committee/01991c00-0000-7000-8000-000000000001/reviewer-a";
const ADVISOR: &str = "advisor/01a02d00-0000-7000-8000-00000000ad01";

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

fn seat(slot: &str, code: &str, title: &str, catalog: RoleCatalogId) -> Seat {
    Seat {
        role_slot_id: RoleSlotId::parse(slot).expect("slot"),
        role: CatalogRoleRef {
            catalog_id: catalog,
            catalog_revision: SpecVersion::FIRST,
            role_code: RoleCode::parse(code).expect("code"),
            standard_title: ExternalName::parse(title).expect("title"),
            custom_display_name: None,
        },
        presence: "required",
        ad_hoc_allowed: false,
    }
}

fn roster(version: SpecVersion) -> (CanonicalDocument, RoleCatalogId) {
    let catalog = RoleCatalogId::generate();
    let seats = [
        seat("lsa", "LSA", "Lead Software Architect", catalog),
        seat("tpm", "TPM", "Technical Program Manager", catalog),
    ];
    let document = CanonicalDocument::from_serializable(&Envelope {
        schema_version: SCHEMA_VERSION,
        value: Roster {
            version,
            catalog_hash: ContentHash::of(b"catalog"),
            seats: &seats,
        },
    })
    .expect("canonical roster");
    (document, catalog)
}

fn policy(lsa: &str, tpm: &str) -> String {
    format!(
        "schema_version: 2\n\
         domains:\n  codex: {{ provider: codex, accounts: [codex-b, codex-a] }}\n  claude: {{ provider: claude, accounts: [claude-a] }}\n\
         models:\n  sol: {{ domain: codex, id: gpt-5.6-sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }}\n  opus: {{ domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }}\n\
         chains:\n  lead:\n    - [sol@xhigh]\n    - [opus@xhigh]\n  review:\n    - [opus@xhigh]\n\
         bindings:\n  {lsa}: lead\n  {tpm}: lead\n  {TEAM}: lead\n  {COMMITTEE}: review\n  {ADVISOR}: lead\n"
    )
}

fn private(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, bytes).expect("write");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("mode");
}

/// One published and activated v2 bundle in a fresh state root.
struct Bundle {
    root: tempfile::TempDir,
    policy_hash: ContentHash,
    roster: CanonicalDocument,
    manifest: BundleManifest,
    bundle_hash: ContentHash,
}

impl Bundle {
    fn path(&self) -> &Path {
        self.root.path()
    }

    fn key(&self, slot: &str) -> String {
        format!("leadership/{}/{slot}", self.roster.hash())
    }

    fn record(&self) -> FleetActivation {
        FleetActivation {
            schema_version: ACTIVATION_V2,
            source_bundle_hash: Some(self.bundle_hash.clone()),
            policy_hash: self.policy_hash.clone(),
            policy_schema_version: 2,
            core_team_revision_hash: Some(self.roster.hash().clone()),
            activated_at: "2026-09-28T00:00:00Z".to_owned(),
        }
    }

    fn write_record(&self, record: &FleetActivation) {
        private(
            &self.path().join(FLEET_ACTIVATION_FILE),
            &serde_json::to_vec_pretty(record).expect("record JSON"),
        );
    }
}

fn published_bundle() -> Bundle {
    let root = tempfile::tempdir().expect("state root");
    let (roster, catalog) = roster(SpecVersion::FIRST);
    let yaml = policy(
        &format!("leadership/{}/lsa", roster.hash()),
        &format!("leadership/{}/tpm", roster.hash()),
    );
    let policy_hash = ContentHash::of(yaml.as_bytes());
    private(&policy_path(root.path(), &policy_hash), yaml.as_bytes());
    private(
        &roster_path(root.path(), roster.hash()),
        roster.json().as_bytes(),
    );
    let manifest = BundleManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        resolver: "kontor-fleet 0.2.1".to_owned(),
        publication_policy: None,
        consultation_layout: None,
        operational_domain: None,
        qualification: None,
        sources: BTreeMap::from([
            (
                "orchestration.yml".to_owned(),
                ContentHash::of(b"orchestration"),
            ),
            ("fleet.yml".to_owned(), policy_hash.clone()),
            (
                "teams/core-team.yml".to_owned(),
                ContentHash::of(b"core team"),
            ),
        ]),
        policy_hash: policy_hash.clone(),
        policy_schema_version: 2,
        role_catalog: RoleCatalogPin {
            catalog_id: catalog,
            version: SpecVersion::FIRST,
            content_hash: ContentHash::of(b"catalog"),
        },
        core_team_revision_hash: roster.hash().clone(),
    };
    let document = manifest.canonicalize().expect("canonical manifest");
    private(
        &manifest_path(root.path(), document.hash()),
        document.json().as_bytes(),
    );
    let bundle = Bundle {
        root,
        policy_hash,
        roster,
        manifest,
        bundle_hash: document.hash().clone(),
    };
    bundle.write_record(&bundle.record());
    bundle
}

fn refused<T: std::fmt::Debug>(result: Result<T, FleetError>) -> &'static str {
    match result {
        Err(FleetError::Invalid { rule }) => rule,
        other => panic!("expected a fail-closed refusal, got {other:?}"),
    }
}

#[test]
fn version_only_retag_preserves_old_activation() {
    let mut bundle = published_bundle();
    bundle.manifest.resolver = "kontor 0.2.1".into();
    let old = bundle.manifest.canonicalize().unwrap();
    bundle.bundle_hash = old.hash().clone();
    let old_path = manifest_path(bundle.path(), old.hash());
    private(&old_path, old.json().as_bytes());
    bundle.write_record(&bundle.record());

    let mut proposal = bundle.manifest.clone();
    proposal.resolver = concat!("kontor ", env!("CARGO_PKG_VERSION")).into();
    let new = proposal.canonicalize().unwrap();
    assert_ne!(new.hash(), old.hash());
    assert_eq!(proposal.policy_hash, bundle.manifest.policy_hash);
    assert_eq!(
        proposal.core_team_revision_hash,
        bundle.manifest.core_team_revision_hash
    );
    private(
        &manifest_path(bundle.path(), new.hash()),
        new.json().as_bytes(),
    );
    assert_eq!(
        verify_manifest(bundle.path(), new.hash()).unwrap(),
        proposal
    );

    let active = load(bundle.path()).unwrap();
    assert_eq!(active.record, bundle.record());
    assert_eq!(active.bundle.unwrap().manifest, bundle.manifest);
    assert_eq!(std::fs::read_to_string(old_path).unwrap(), old.json());
}

#[test]
fn pinned_route_sources_survive_current_edits_and_refuse_missing_or_tampered_bytes() {
    use crate::routes::{self, QualificationPin};
    let mut bundle = published_bundle();
    let legacy = bundle.manifest.canonicalize().unwrap();
    let project = "project:\n  runtime:\n    matrix:\n      - {harness: paseo, provider: codex}\n";
    let qualifications = "schema_version: 1\nrecords: []\n";
    let project_hash = ContentHash::of(project.as_bytes());
    let qualification_hash = ContentHash::of(qualifications.as_bytes());
    bundle
        .manifest
        .sources
        .insert(routes::PROJECT_SOURCE.into(), project_hash.clone());
    bundle.manifest.sources.insert(
        routes::QUALIFICATION_SOURCE.into(),
        qualification_hash.clone(),
    );
    bundle.manifest.qualification = Some(QualificationPin {
        source: routes::QUALIFICATION_SOURCE.into(),
        source_hash: qualification_hash.clone(),
    });
    let preview = bundle.manifest.canonicalize().unwrap();
    assert!(!preview.json().contains("activated_at"));
    bundle.bundle_hash = preview.hash().clone();
    private(
        &routes::source_path(bundle.path(), &project_hash),
        project.as_bytes(),
    );
    private(
        &routes::source_path(bundle.path(), &qualification_hash),
        qualifications.as_bytes(),
    );
    private(
        &manifest_path(bundle.path(), &bundle.bundle_hash),
        preview.json().as_bytes(),
    );
    bundle.write_record(&bundle.record());
    let activated = load(bundle.path()).unwrap();
    let manifest = activated.bundle.unwrap().manifest;
    let policy = activated.policy;
    assert!(
        routes::read_matrix(bundle.path(), &manifest)
            .unwrap()
            .allows("paseo", "codex")
    );
    assert!(
        routes::read_qualifications(bundle.path(), &manifest, &policy, &activated.record)
            .unwrap()
            .is_some()
    );
    // Mutable authoring elsewhere is not an artifact readback source.
    private(
        &bundle.path().join(routes::PROJECT_SOURCE),
        b"project: {runtime: {matrix: []}}\n",
    );
    assert!(
        routes::read_matrix(bundle.path(), &manifest)
            .unwrap()
            .allows("paseo", "codex")
    );
    assert_eq!(manifest.canonicalize().unwrap(), preview);
    assert_ne!(preview, legacy);
    let mut other_record = activated.record.clone();
    other_record.source_bundle_hash = Some(legacy.hash().clone());
    assert_eq!(
        refused(routes::read_qualifications(
            bundle.path(),
            &manifest,
            &policy,
            &other_record
        )),
        "route_qualification_unproven"
    );
    private(
        &routes::source_path(bundle.path(), &project_hash),
        b"project: {}\n",
    );
    assert_eq!(
        refused(routes::read_matrix(bundle.path(), &manifest)),
        "host_route_source_hash_mismatch"
    );
    std::fs::remove_file(routes::source_path(bundle.path(), &project_hash)).unwrap();
    assert_eq!(
        refused(routes::read_matrix(bundle.path(), &manifest)),
        "host_route_source_missing"
    );
    private(
        &routes::source_path(bundle.path(), &qualification_hash),
        b"schema_version: 1\nrecords: []",
    );
    assert_eq!(
        refused(routes::read_qualifications(
            bundle.path(),
            &manifest,
            &policy,
            &activated.record
        )),
        "host_route_source_hash_mismatch"
    );
}

fn first(selection: &FleetSelection) -> (String, u16, u16) {
    let route = selection.selected.as_ref().expect("a selected route");
    (route.rung.provider.0.clone(), route.step, route.sub_step)
}

#[test]
fn an_additive_publication_policy_is_verified_without_changing_legacy_manifest_bytes() {
    use kontor_core::id::ProjectId;
    use kontor_core::publication::PublicationPolicy;
    use kontor_core::pull_request::ForgeRepository;

    let mut bundle = published_bundle();
    let legacy = bundle.manifest.canonicalize().unwrap();
    let value: serde_json::Value = serde_json::from_str(legacy.json()).unwrap();
    assert!(value.get("publication_policy").is_none());
    let decoded: BundleManifest = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.canonicalize().unwrap(), legacy);
    let root = ForgeRepository::parse("example-org/root").unwrap();
    bundle.manifest.publication_policy = Some(PublicationPolicy {
        project_id: ProjectId::generate(),
        repositories: vec![root.clone()],
        root_repository: root,
        module_repositories: BTreeMap::new(),
        base_branch: ExternalName::parse("main").unwrap(),
        branch_rules: None,
    });
    let document = bundle.manifest.canonicalize().unwrap();
    let value: serde_json::Value = serde_json::from_str(document.json()).unwrap();
    assert!(value["publication_policy"].get("branch_rules").is_none());
    let decoded: BundleManifest = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.canonicalize().unwrap(), document);
    assert_ne!(document.hash(), legacy.hash());
    bundle.bundle_hash = document.hash().clone();
    private(
        &manifest_path(bundle.path(), &bundle.bundle_hash),
        document.json().as_bytes(),
    );
    bundle.write_record(&bundle.record());
    assert_eq!(
        load(bundle.path())
            .unwrap()
            .bundle
            .unwrap()
            .manifest
            .publication_policy,
        bundle.manifest.publication_policy
    );
    bundle
        .manifest
        .publication_policy
        .as_mut()
        .unwrap()
        .root_repository = ForgeRepository::parse("other-org/unlisted").unwrap();
    assert!(bundle.manifest.canonicalize().is_err());
}

#[test]
fn consultation_layout_is_pinned_by_activation_and_legacy_manifests_stay_unchanged() {
    use kontor_core::branch::{BranchType, ProjectBranchRules};
    use kontor_core::placement::ConsultationLayout;

    let mut bundle = published_bundle();
    let legacy = bundle.manifest.canonicalize().unwrap();
    assert!(!legacy.json().contains("consultation_layout"));
    let decoded: BundleManifest = serde_json::from_str(legacy.json()).unwrap();
    assert_eq!(decoded.canonicalize().unwrap(), legacy);
    let layout = ConsultationLayout {
        worktree_layout: "managed/trees/<key-slug>/<module>".into(),
        template: "consultations/<key-slug>/<node>".into(),
        branch_rules: ProjectBranchRules {
            project_key: "EXM".into(),
            types: vec![BranchType::Chore],
            pattern: "^(chore)/<KEY>-<number>-<slug>$".into(),
            commit_pattern: "^<KEY>-<number> <summary>$".into(),
        },
        base_branch: "trunk".into(),
    };
    bundle.manifest.consultation_layout = Some(layout.clone());
    let first = bundle.manifest.canonicalize().unwrap();
    private(
        &manifest_path(bundle.path(), first.hash()),
        first.json().as_bytes(),
    );
    assert!(
        load(bundle.path())
            .unwrap()
            .bundle
            .unwrap()
            .manifest
            .consultation_layout
            .is_none()
    );
    bundle.bundle_hash = first.hash().clone();
    bundle.write_record(&bundle.record());
    assert_eq!(
        load(bundle.path())
            .unwrap()
            .bundle
            .unwrap()
            .manifest
            .consultation_layout,
        Some(layout.clone())
    );

    bundle
        .manifest
        .consultation_layout
        .as_mut()
        .unwrap()
        .template = "new/<node>/<key-slug>".into();
    let edited = bundle.manifest.canonicalize().unwrap();
    assert_ne!(first.hash(), edited.hash());
    private(
        &manifest_path(bundle.path(), edited.hash()),
        edited.json().as_bytes(),
    );
    assert_eq!(
        load(bundle.path())
            .unwrap()
            .bundle
            .unwrap()
            .manifest
            .consultation_layout,
        Some(layout)
    );
    bundle.bundle_hash = edited.hash().clone();
    bundle.write_record(&bundle.record());
    assert_eq!(
        load(bundle.path())
            .unwrap()
            .bundle
            .unwrap()
            .manifest
            .consultation_layout,
        bundle.manifest.consultation_layout
    );

    bundle
        .manifest
        .consultation_layout
        .as_mut()
        .unwrap()
        .template = "../<node>/<key-slug>".into();
    assert!(bundle.manifest.canonicalize().is_err());
    let malformed = CanonicalDocument::from_serializable(&bundle.manifest).unwrap();
    private(
        &manifest_path(bundle.path(), malformed.hash()),
        malformed.json().as_bytes(),
    );
    bundle.bundle_hash = malformed.hash().clone();
    bundle.write_record(&bundle.record());
    assert_eq!(refused(load(bundle.path())), M09);
}

#[test]
fn a_verified_v2_bundle_resolves_every_seat_class_from_one_policy() {
    let bundle = published_bundle();
    let activated = load(bundle.path()).expect("the bundle verifies");
    assert_eq!(activated.record, bundle.record());
    let verified = activated.bundle.as_ref().expect("a v2 bundle");
    assert_eq!(verified.manifest, bundle.manifest);
    assert_eq!(verified.roster, bundle.roster);

    for key in [
        bundle.key("lsa"),
        bundle.key("tpm"),
        TEAM.to_owned(),
        ADVISOR.to_owned(),
    ] {
        let selection = resolve(bundle.path(), &key, &Eligibility::default()).expect("bound");
        assert_eq!(
            selection.provenance.policy_hash, bundle.policy_hash,
            "{key}"
        );
        assert_eq!(selection.provenance.binding_key, key);
        assert_eq!(first(&selection), ("codex-b".to_owned(), 1, 1), "{key}");
    }
    let reviewer = resolve(bundle.path(), COMMITTEE, &Eligibility::default()).expect("bound");
    assert_eq!(reviewer.provenance.chain, "review");

    let degraded = resolve(
        bundle.path(),
        &bundle.key("lsa"),
        &Eligibility {
            unavailable_accounts: BTreeSet::from(["codex-b".to_owned()]),
            excluded_vendors: BTreeSet::new(),
        },
    )
    .expect("bound");
    assert_eq!(first(&degraded), ("codex-a".to_owned(), 1, 2));
    let blocked = resolve(
        bundle.path(),
        &bundle.key("lsa"),
        &Eligibility {
            unavailable_accounts: BTreeSet::new(),
            excluded_vendors: BTreeSet::from(["openai".to_owned(), "anthropic".to_owned()]),
        },
    )
    .expect("the defined block result");
    assert!(blocked.selected.is_none());
}

#[test]
fn a_leadership_binding_the_activation_cannot_cover_fails_closed() {
    let bundle = published_bundle();
    let other = roster(SpecVersion::FIRST.next().expect("next")).0;
    for (key, rule) in [
        (format!("leadership/{}/lsa", other.hash()), D02),
        (bundle.key("qa"), L02),
        (format!("leadership/{}/LSA", bundle.roster.hash()), V32),
        ("leadership/lsa".to_owned(), V32),
        ("core/lsa".to_owned(), V32),
        ("team/unbound/slot".to_owned(), D03),
    ] {
        assert_eq!(
            refused(resolve(bundle.path(), &key, &Eligibility::default())),
            rule,
            "{key}"
        );
    }
}

#[test]
fn a_v1_activation_resolves_delivery_and_never_leadership() {
    let bundle = published_bundle();
    let v1 = FleetActivation {
        schema_version: ACTIVATION_V1,
        source_bundle_hash: None,
        policy_hash: bundle.policy_hash.clone(),
        policy_schema_version: 2,
        core_team_revision_hash: None,
        activated_at: "2026-09-27T00:00:00Z".to_owned(),
    };
    bundle.write_record(&v1);
    let record_bytes =
        std::fs::read_to_string(bundle.path().join(FLEET_ACTIVATION_FILE)).expect("record");
    assert!(
        !record_bytes.contains("source_bundle_hash") && !record_bytes.contains("core_team"),
        "a v1 record keeps its exact v1 shape: {record_bytes}"
    );
    let activated = load(bundle.path()).expect("a v1 activation verifies");
    assert!(activated.bundle.is_none());
    assert!(resolve(bundle.path(), TEAM, &Eligibility::default()).is_ok());
    assert_eq!(
        refused(resolve(
            bundle.path(),
            &bundle.key("lsa"),
            &Eligibility::default()
        )),
        D01,
        "a v1 record cannot claim aligned direct leadership coverage"
    );
}

#[test]
fn a_missing_named_artifact_fails_closed() {
    type Target = fn(&Bundle) -> PathBuf;
    let cases: [(&str, Target, &str); 4] = [
        ("pointer", |b| b.path().join(FLEET_ACTIVATION_FILE), A10),
        ("manifest", |b| manifest_path(b.path(), &b.bundle_hash), M07),
        ("policy", |b| policy_path(b.path(), &b.policy_hash), A08),
        ("roster", |b| roster_path(b.path(), b.roster.hash()), C07),
    ];
    for (name, path, rule) in cases {
        let bundle = published_bundle();
        std::fs::remove_file(path(&bundle)).expect("remove");
        assert_eq!(refused(load(bundle.path())), rule, "{name}");
    }
}

#[test]
fn a_record_that_disagrees_with_its_manifest_fails_closed() {
    let other = roster(SpecVersion::FIRST.next().expect("next")).0;
    for edit in [
        |record: &mut FleetActivation| record.policy_hash = ContentHash::of(b"other policy"),
        |record: &mut FleetActivation| record.policy_schema_version = 1,
        |record: &mut FleetActivation| {
            record.core_team_revision_hash = Some(ContentHash::of(b"other roster"));
        },
    ] {
        let bundle = published_bundle();
        let mut record = bundle.record();
        edit(&mut record);
        bundle.write_record(&record);
        assert_eq!(refused(load(bundle.path())), A11);
    }
    let bundle = published_bundle();
    let mut record = bundle.record();
    record.core_team_revision_hash = Some(other.hash().clone());
    bundle.write_record(&record);
    assert_eq!(refused(load(bundle.path())), A11);
}

#[test]
fn a_malformed_or_mixed_record_fails_closed() {
    let bundle = published_bundle();
    let mut v1_with_bundle = bundle.record();
    v1_with_bundle.schema_version = ACTIVATION_V1;
    let mut v2_without_roster = bundle.record();
    v2_without_roster.core_team_revision_hash = None;
    let mut unknown_version = bundle.record();
    unknown_version.schema_version = 3;
    for record in [v1_with_bundle, v2_without_roster, unknown_version] {
        bundle.write_record(&record);
        assert_eq!(refused(load(bundle.path())), A07, "{record:?}");
    }
    private(
        &bundle.path().join(FLEET_ACTIVATION_FILE),
        br#"{"schema_version": 2, "policy_hash": "x", "extra": true}"#,
    );
    assert_eq!(refused(load(bundle.path())), A07);
}

#[test]
fn a_rewritten_or_non_canonical_artifact_fails_closed() {
    // Policy bytes that are not the activated ones.
    let bundle = published_bundle();
    private(
        &policy_path(bundle.path(), &bundle.policy_hash),
        policy("team/a/b", "team/c/d").as_bytes(),
    );
    assert_eq!(refused(load(bundle.path())), P07);

    // The record's policy schema is not the one the bytes validate under.
    let bundle = published_bundle();
    let mut record = bundle.record();
    record.policy_schema_version = 1;
    let mut manifest = bundle.manifest.clone();
    manifest.policy_schema_version = 1;
    let document = manifest.canonicalize().expect("canonical");
    private(
        &manifest_path(bundle.path(), document.hash()),
        document.json().as_bytes(),
    );
    record.source_bundle_hash = Some(document.hash().clone());
    bundle.write_record(&record);
    assert_eq!(refused(load(bundle.path())), A09);

    // A manifest stored pretty-printed is not its canonical bytes.
    let bundle = published_bundle();
    private(
        &manifest_path(bundle.path(), &bundle.bundle_hash),
        &serde_json::to_vec_pretty(&bundle.manifest).expect("pretty"),
    );
    assert_eq!(refused(load(bundle.path())), M08);

    // A roster rewritten under its address.
    let bundle = published_bundle();
    let (other, _) = roster(SpecVersion::FIRST.next().expect("next"));
    private(
        &roster_path(bundle.path(), bundle.roster.hash()),
        other.json().as_bytes(),
    );
    assert_eq!(refused(load(bundle.path())), C08);
}

#[test]
fn a_canonical_artifact_of_the_wrong_kind_fails_closed() {
    // A canonical document that is not a Core Team revision, published and
    // named as the roster, is refused before any leadership key exists.
    let bundle = published_bundle();
    let not_a_roster = CanonicalDocument::from_serializable(&serde_json::json!({
        "schema_version": 1,
        "value": "lsa",
    }))
    .expect("canonical");
    private(
        &roster_path(bundle.path(), not_a_roster.hash()),
        not_a_roster.json().as_bytes(),
    );
    let mut manifest = bundle.manifest.clone();
    manifest.core_team_revision_hash = not_a_roster.hash().clone();
    let document = manifest.canonicalize().expect("canonical");
    private(
        &manifest_path(bundle.path(), document.hash()),
        document.json().as_bytes(),
    );
    let mut record = bundle.record();
    record.source_bundle_hash = Some(document.hash().clone());
    record.core_team_revision_hash = Some(not_a_roster.hash().clone());
    bundle.write_record(&record);
    assert_eq!(refused(load(bundle.path())), L01);

    // A manifest with a field this build does not read.
    let bundle = published_bundle();
    let mut value = serde_json::to_value(&bundle.manifest).expect("value");
    value["activated"] = serde_json::Value::Bool(true);
    let extended = CanonicalDocument::from_value(&value).expect("canonical");
    private(
        &manifest_path(bundle.path(), extended.hash()),
        extended.json().as_bytes(),
    );
    let mut record = bundle.record();
    record.source_bundle_hash = Some(extended.hash().clone());
    bundle.write_record(&record);
    assert_eq!(refused(load(bundle.path())), M09);
}

#[test]
fn a_manifest_pinning_another_role_catalog_fails_closed() {
    // The same verification activation runs before it writes the record.
    let bundle = published_bundle();
    let verified = verify_bundle(bundle.path(), &bundle.bundle_hash).expect("verifies");
    assert_eq!(verified.roster, bundle.roster);
    assert_eq!(verified.policy.hash(), &bundle.policy_hash);

    for pin in [
        RoleCatalogPin {
            content_hash: ContentHash::of(b"another catalog"),
            ..bundle.manifest.role_catalog.clone()
        },
        RoleCatalogPin {
            catalog_id: RoleCatalogId::generate(),
            ..bundle.manifest.role_catalog.clone()
        },
        RoleCatalogPin {
            version: SpecVersion::FIRST.next().expect("second"),
            ..bundle.manifest.role_catalog.clone()
        },
    ] {
        let mut manifest = bundle.manifest.clone();
        manifest.role_catalog = pin;
        let document = manifest.canonicalize().expect("canonical");
        private(
            &manifest_path(bundle.path(), document.hash()),
            document.json().as_bytes(),
        );
        assert_eq!(refused(verify_bundle(bundle.path(), document.hash())), M10);
        let mut record = bundle.record();
        record.source_bundle_hash = Some(document.hash().clone());
        bundle.write_record(&record);
        assert_eq!(refused(load(bundle.path())), M10);
    }
}

#[test]
fn the_forbidden_mode_is_enforced_on_the_open_handle() {
    let root = tempfile::tempdir().expect("state root");
    let path = root.path().join("owner-only.env");
    private(&path, b"KEY=VALUE\n");
    let checked = std::fs::symlink_metadata(&path).expect("the path check");
    let file = std::fs::File::open(&path).expect("the open");
    // The mode widens after the path was checked and opened: only the handle
    // can still see it.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).expect("mode");
    let owner_only = Guard {
        forbidden_mode: 0o077,
        ..POLICY_GUARD
    };
    assert_eq!(refused(check_opened(&file, &checked, &owner_only)), P02);
    assert!(
        check_opened(&file, &checked, &POLICY_GUARD).is_ok(),
        "0o640 carries no group/other write bit"
    );
}

#[test]
fn every_named_file_is_read_under_its_own_guard() {
    type Target = fn(&Bundle) -> PathBuf;
    let targets: [(Target, &str, &str, &str, &str); 4] = [
        (|b| b.path().join(FLEET_ACTIVATION_FILE), A01, A02, A04, A06),
        (
            |b| manifest_path(b.path(), &b.bundle_hash),
            M01,
            M02,
            M04,
            M06,
        ),
        (
            |b| policy_path(b.path(), &b.policy_hash),
            P01,
            P02,
            P04,
            P06,
        ),
        (
            |b| roster_path(b.path(), b.roster.hash()),
            C01,
            C02,
            C04,
            C06,
        ),
    ];
    for (target, symlink, writable, oversized, utf8) in targets {
        let bundle = published_bundle();
        let path = target(&bundle);
        let good = std::fs::read(&path).expect("artifact");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o664)).expect("mode");
        assert_eq!(refused(load(bundle.path())), writable, "{}", path.display());

        private(&path, &[0xff, 0xfe]);
        assert_eq!(refused(load(bundle.path())), utf8, "{}", path.display());

        private(&path, &vec![b' '; 300 * 1024]);
        assert_eq!(
            refused(load(bundle.path())),
            oversized,
            "{}",
            path.display()
        );

        let real = bundle.path().join("real-target");
        private(&real, &good);
        std::fs::remove_file(&path).expect("remove");
        std::os::unix::fs::symlink(&real, &path).expect("symlink");
        assert_eq!(refused(load(bundle.path())), symlink, "{}", path.display());
    }
}

fn joint(value: serde_json::Value) -> JointAllocationRequest {
    serde_json::from_value(value).expect("a joint request")
}

#[test]
fn only_the_activated_source_commitment_can_prove_a_formal_position() {
    let mut bundle = published_bundle();
    let old_record = bundle.record();
    let policy = load(bundle.path()).unwrap().policy;
    let presets = kontor_profiles::seeds::bundled_consultation_presets().unwrap();
    let original = presets
        .committee_templates
        .iter()
        .find(|template| {
            template.template_id.to_string() == kontor_fleet::INDEPENDENT_REVIEW_TEMPLATE_ID
        })
        .expect("the exact formal preset");
    let sources = BTreeMap::from([(
        "committee-presets.yml".to_owned(),
        ContentHash::of(b"fixture presets"),
    )]);
    bundle.manifest.sources.extend(sources.clone());
    let mut ambiguous = presets.clone();
    let mut other = original.clone();
    other.version = serde_json::from_value(serde_json::json!(2)).unwrap();
    ambiguous.committee_templates.push(other);
    let mut manifest = bundle.manifest.clone();
    assert!(
        commit_formal_review(&mut manifest, &policy, &ambiguous, &sources)
            .unwrap()
            .is_none()
    );
    assert!(!manifest.sources.contains_key(FORMAL_REVIEW_SOURCE));

    let source = commit_formal_review(&mut bundle.manifest, &policy, &presets, &sources)
        .unwrap()
        .unwrap();
    assert!(commit_formal_review(&mut bundle.manifest, &policy, &presets, &sources).is_err());
    let manifest = bundle.manifest.canonicalize().unwrap();
    bundle.bundle_hash = manifest.hash().clone();
    private(
        &manifest_path(bundle.path(), manifest.hash()),
        manifest.json().as_bytes(),
    );
    private(
        &routes::source_path(bundle.path(), source.hash()),
        source.json().as_bytes(),
    );

    assert_eq!(load(bundle.path()).unwrap().record, old_record);
    assert!(load(bundle.path()).unwrap().formal_review().is_none());
    bundle.write_record(&bundle.record());
    let active = load(bundle.path()).unwrap();
    let review = active.formal_review().unwrap();
    let position = review
        .position("reviewer-a", AllocationRole::Reviewer, 1)
        .unwrap();
    assert_eq!(position.issuer, bundle.bundle_hash);
    assert_eq!(
        &position.definition_hash,
        original.canonicalize().unwrap().hash()
    );
    assert_eq!(position.binding_key, COMMITTEE);
    assert_eq!((position.occurrence, position.declared_sub_step), (1, 1));
    let mut different_definition = original.clone();
    different_definition.slots.swap(0, 1);
    let different_hash = different_definition.canonicalize().unwrap().hash().clone();
    assert!(!review.matches(&different_definition, &different_hash));
    assert!(!review.matches(original, &ContentHash::of(b"foreign definition")));
    assert!(
        review
            .position("reviewer-a", AllocationRole::Judge, 1)
            .is_none()
    );
    assert!(
        review
            .position("reviewer-a", AllocationRole::Reviewer, 0)
            .is_none()
    );

    private(&routes::source_path(bundle.path(), source.hash()), b"{}");
    assert_eq!(
        refused(load(bundle.path())),
        "host_route_source_hash_mismatch"
    );
}
#[test]
fn a_joint_allocation_resolves_every_slot_from_one_snapshot() {
    let bundle = published_bundle();
    let activated = load(bundle.path()).expect("the bundle verifies");
    let request = joint(serde_json::json!({
        "diversity": "distinct_vendor_per_reviewer",
        "slots": [
            {"slot_id": "reviewer-a", "role": "reviewer", "binding_key": COMMITTEE},
            {"slot_id": "reviewer-b", "role": "reviewer", "binding_key": TEAM},
            {"slot_id": "lead", "role": "judge", "binding_key": bundle.key("lsa"),
             "unavailable_accounts": ["codex-b"]},
        ],
    }));
    let selection = activated.allocate(&request).expect("allocates");
    assert!(selection.is_complete());
    assert_eq!(
        selection.provenance,
        ActivationProvenance {
            policy_hash: bundle.policy_hash.clone(),
            policy_schema_version: 2,
            source_bundle_hash: Some(bundle.bundle_hash.clone()),
            core_team_revision_hash: Some(bundle.roster.hash().clone()),
        }
    );
    let picked: Vec<(&str, &str, &str)> = selection
        .slots
        .iter()
        .map(|slot| {
            let selected = slot.allocation.selected.as_ref().expect("selected");
            (
                slot.binding_key.as_str(),
                slot.chain.as_str(),
                selected.rung.provider.0.as_str(),
            )
        })
        .collect();
    let lsa = bundle.key("lsa");
    assert_eq!(
        picked,
        [
            (COMMITTEE, "review", "claude-a"),
            (TEAM, "lead", "codex-b"),
            (lsa.as_str(), "lead", "codex-a"),
        ]
    );
    assert_eq!(
        selection.slots[2]
            .allocation
            .eligibility
            .unavailable_accounts,
        BTreeSet::from(["codex-b".to_owned()])
    );
    // The same snapshot through the one-call path: equal answer.
    assert_eq!(
        allocate(bundle.path(), &request).expect("allocates"),
        selection
    );
    let receipt = serde_json::to_value(&selection).expect("JSON");
    assert_eq!(receipt["slots"][0]["selected"]["vendor"], "anthropic");
    assert_eq!(receipt["slots"][1]["selected"]["step"], 1);
    assert_eq!(
        receipt["provenance"]["policy_hash"],
        bundle.policy_hash.as_str()
    );
}

#[test]
fn a_joint_allocation_is_whole_or_blocked_with_every_reason() {
    let bundle = published_bundle();
    // Reviewer A may not use either OpenAI account, so it takes Anthropic;
    // reviewer B's only route is Anthropic too.
    let request = joint(serde_json::json!({
        "diversity": "distinct_vendor_per_reviewer",
        "slots": [
            {"slot_id": "reviewer-a", "role": "reviewer", "binding_key": TEAM,
             "unavailable_accounts": ["codex-b", "codex-a"]},
            {"slot_id": "reviewer-b", "role": "reviewer", "binding_key": COMMITTEE},
        ],
    }));
    let selection = allocate(bundle.path(), &request).expect("a defined block result");
    assert_eq!(
        selection.blocked,
        Some(AllocationFailure::NoDistinctReviewerVendors)
    );
    assert!(
        selection
            .slots
            .iter()
            .all(|slot| slot.allocation.selected.is_none())
    );
    assert_eq!(
        selection.slots[0].allocation.considered[0].excluded,
        Some(kontor_fleet::AllocationExclusion::AccountUnavailableNow)
    );
    assert_eq!(selection.provenance.policy_hash, bundle.policy_hash);
}

#[test]
fn a_joint_request_that_is_empty_repeated_or_unresolvable_fails_closed() {
    let bundle = published_bundle();
    let refuse = |value: serde_json::Value| refused(allocate(bundle.path(), &joint(value)));
    assert_eq!(
        refuse(serde_json::json!({"diversity": "distinct_vendor_per_reviewer", "slots": []})),
        J03
    );
    assert_eq!(
        refuse(
            serde_json::json!({"diversity": "distinct_vendor_per_reviewer", "slots": [
                {"slot_id": "a", "role": "reviewer", "binding_key": TEAM},
                {"slot_id": "a", "role": "judge", "binding_key": COMMITTEE},
            ]})
        ),
        J04
    );
    // One slot that cannot be resolved refuses every slot.
    for (key, rule) in [
        ("leadership/lsa".to_owned(), V32),
        (
            format!("leadership/{}/lsa", ContentHash::of(b"other roster")),
            D02,
        ),
        (
            "team/01936f5a-0000-7000-8000-000000000999/implement".to_owned(),
            D03,
        ),
    ] {
        assert_eq!(
            refuse(
                serde_json::json!({"diversity": "distinct_vendor_per_reviewer", "slots": [
                    {"slot_id": "a", "role": "reviewer", "binding_key": TEAM},
                    {"slot_id": "b", "role": "reviewer", "binding_key": key},
                ]})
            ),
            rule,
            "{key}"
        );
    }
    // The request shape is closed.
    assert!(
        serde_json::from_value::<JointAllocationRequest>(serde_json::json!({
            "diversity": "distinct_vendor_per_reviewer",
            "slots": [{"slot_id": "a", "role": "reviewer", "binding_key": TEAM, "weight": 1}],
        }))
        .is_err()
    );
    // An unverifiable activation refuses before any slot is resolved.
    private(
        &policy_path(bundle.path(), &bundle.policy_hash),
        policy("leadership/x/lsa", "leadership/x/tpm").as_bytes(),
    );
    assert_eq!(
        refuse(
            serde_json::json!({"diversity": "distinct_vendor_per_reviewer", "slots": [
                {"slot_id": "a", "role": "reviewer", "binding_key": TEAM},
            ]})
        ),
        P07
    );
}

fn pair(value: serde_json::Value) -> PlanningPairRequest {
    serde_json::from_value(value).expect("a planning pair request")
}

/// A state root whose v1 activation names exactly `yaml`.
fn activated_policy(yaml: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("state root");
    let hash = ContentHash::of(yaml.as_bytes());
    private(&policy_path(root.path(), &hash), yaml.as_bytes());
    let record = FleetActivation {
        schema_version: ACTIVATION_V1,
        source_bundle_hash: None,
        policy_hash: hash,
        policy_schema_version: 2,
        core_team_revision_hash: None,
        activated_at: "2026-09-29T00:00:00Z".to_owned(),
    };
    private(
        &root.path().join(FLEET_ACTIVATION_FILE),
        &serde_json::to_vec_pretty(&record).expect("record JSON"),
    );
    root
}

/// Cursor routes to an Anthropic model and to Cursor Auto, whose maker the
/// policy does not know; Claude routes to Anthropic directly.
const CROSS_HARNESS: &str = "\
schema_version: 2
domains:
  cursor: { provider: cursor, accounts: [cursor] }
  claude: { provider: claude, accounts: [claude-a] }
models:
  auto: { domain: cursor, id: auto, vendor: unknown }
  sonnet: { domain: cursor, id: claude-sonnet-5, vendor: anthropic }
  opus: { domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh] }
chains:
  cursor-auto:
    - [auto]
  cursor-anthropic:
    - [sonnet]
  claude:
    - [opus@xhigh]
bindings:
  team/01936f5a-0000-7000-8000-000000000103/auto: cursor-auto
  team/01936f5a-0000-7000-8000-000000000103/cursor: cursor-anthropic
  team/01936f5a-0000-7000-8000-000000000103/claude: claude
";

fn cross_harness_key(slot: &str) -> String {
    format!("team/01936f5a-0000-7000-8000-000000000103/{slot}")
}

#[test]
fn a_planning_pair_is_one_joint_allocation_on_two_actual_vendors() {
    let bundle = published_bundle();
    let activated = load(bundle.path()).expect("the bundle verifies");
    // Both members name the same existing binding; the shared allocator, not
    // the caller, keeps them on different makers.
    let request = pair(serde_json::json!({"members": [
        {"slot": "seat-a", "binding_key": TEAM},
        {"slot": "seat-b", "binding_key": TEAM},
    ]}));
    let placement = activated.place_planning_pair(&request).expect("placed");
    assert!(placement.is_complete());
    assert_eq!(placement.protocol, ConsultationProtocol::PlanningPair);
    // The receipt is the shared allocator's own answer for the same two slots.
    let same = joint(serde_json::json!({
        "diversity": "distinct_vendor_per_reviewer",
        "slots": [
            {"slot_id": "seat-a", "role": "reviewer", "binding_key": TEAM},
            {"slot_id": "seat-b", "role": "reviewer", "binding_key": TEAM},
        ],
    }));
    assert_eq!(
        placement.selection,
        activated.allocate(&same).expect("allocates")
    );
    assert_eq!(
        placement.selection.provenance,
        ActivationProvenance {
            policy_hash: bundle.policy_hash.clone(),
            policy_schema_version: 2,
            source_bundle_hash: Some(bundle.bundle_hash.clone()),
            core_team_revision_hash: Some(bundle.roster.hash().clone()),
        }
    );
    let members = placement.members.as_ref().expect("frozen");
    assert_eq!(members.placement_hash(), &placement.placement_hash);
    let picked: Vec<(PlanningPairSlot, &str, &str, &str)> = members
        .members()
        .iter()
        .map(|member| {
            (
                member.slot,
                member.binding_key.as_str(),
                member.route.provider.0.as_str(),
                member.vendor.as_str(),
            )
        })
        .collect();
    assert_eq!(
        picked,
        [
            (PlanningPairSlot::SeatA, TEAM, "codex-b", "openai"),
            (PlanningPairSlot::SeatB, TEAM, "claude-a", "anthropic"),
        ]
    );
    let passed_over = &placement.selection.slots[1].allocation.considered[0];
    assert_eq!(
        (passed_over.excluded, passed_over.conflicts_with.as_deref()),
        (
            Some(kontor_fleet::AllocationExclusion::VendorHeld),
            Some("seat-a")
        )
    );
    // One snapshot, one answer, from either entry point.
    assert_eq!(
        place_planning_pair(bundle.path(), &request).expect("placed"),
        placement
    );
    let receipt = serde_json::to_value(&placement).expect("JSON");
    assert_eq!(receipt["protocol"], "planning_pair@1");
    assert_eq!(receipt["members"]["members"][1]["vendor"], "anthropic");
    assert_eq!(
        receipt["selection"]["provenance"]["policy_hash"],
        bundle.policy_hash.as_str()
    );
}

#[test]
fn a_planning_pair_on_one_actual_vendor_is_blocked() {
    let bundle = published_bundle();
    let cross = activated_policy(CROSS_HARNESS);
    for (root, request) in [
        // One Anthropic-only chain for both members.
        (
            bundle.path(),
            serde_json::json!({"members": [
                {"slot": "seat-a", "binding_key": COMMITTEE},
                {"slot": "seat-b", "binding_key": COMMITTEE},
            ]}),
        ),
        // Two OpenAI accounts: different aliases, one maker.
        (
            bundle.path(),
            serde_json::json!({"members": [
                {"slot": "seat-a", "binding_key": TEAM, "excluded_vendors": ["anthropic"]},
                {"slot": "seat-b", "binding_key": TEAM, "excluded_vendors": ["anthropic"]},
            ]}),
        ),
        // Cursor and Claude: different harnesses, one maker.
        (
            cross.path(),
            serde_json::json!({"members": [
                {"slot": "seat-a", "binding_key": cross_harness_key("cursor")},
                {"slot": "seat-b", "binding_key": cross_harness_key("claude")},
            ]}),
        ),
    ] {
        let placement =
            place_planning_pair(root, &pair(request.clone())).expect("the defined block result");
        assert!(!placement.is_complete(), "{request}");
        assert_eq!(
            placement.selection.blocked,
            Some(AllocationFailure::NoDistinctReviewerVendors),
            "{request}"
        );
        assert!(
            placement
                .selection
                .slots
                .iter()
                .all(|slot| slot.allocation.selected.is_none())
        );
        assert!(
            serde_json::to_value(&placement).expect("JSON")["members"].is_null(),
            "nothing is frozen from a blocked placement"
        );
    }
}

#[test]
fn a_planning_pair_member_with_an_unknown_vendor_is_not_placed() {
    let cross = activated_policy(CROSS_HARNESS);
    let placement = place_planning_pair(
        cross.path(),
        &pair(serde_json::json!({"members": [
            {"slot": "seat-a", "binding_key": cross_harness_key("auto")},
            {"slot": "seat-b", "binding_key": cross_harness_key("claude")},
        ]})),
    )
    .expect("the defined block result");
    assert!(!placement.is_complete());
    assert_eq!(
        placement.selection.blocked,
        Some(AllocationFailure::NoEligibleCandidate)
    );
    assert_eq!(
        placement.selection.slots[0].allocation.considered[0].excluded,
        Some(kontor_fleet::AllocationExclusion::VendorUnknown)
    );
}

#[test]
fn a_planning_pair_missing_or_repeating_a_member_is_refused() {
    let bundle = published_bundle();
    let a = serde_json::json!({"slot": "seat-a", "binding_key": TEAM});
    let b = serde_json::json!({"slot": "seat-b", "binding_key": COMMITTEE});
    for members in [
        serde_json::json!([a]),
        serde_json::json!([b]),
        serde_json::json!([]),
        serde_json::json!([b, a]),
        serde_json::json!([a, a]),
        serde_json::json!([a, b, b]),
    ] {
        assert_eq!(
            refused(place_planning_pair(
                bundle.path(),
                &pair(serde_json::json!({"members": members}))
            )),
            PP01,
            "{members}"
        );
    }
    // A member whose binding the activation cannot resolve refuses the pair.
    assert_eq!(
        refused(place_planning_pair(
            bundle.path(),
            &pair(serde_json::json!({"members": [
                a,
                {"slot": "seat-b", "binding_key": "team/01936f5a-0000-7000-8000-000000000999/implement"},
            ]}))
        )),
        D03
    );
    // The request cannot waive distinct vendors, cast a member as a Judge or
    // add a third slot.
    for request in [
        serde_json::json!({"diversity": "none", "members": [a, b]}),
        serde_json::json!({"members": [a, {"slot": "seat-b", "binding_key": COMMITTEE, "role": "judge"}]}),
        serde_json::json!({"members": [a, {"slot": "judge", "binding_key": COMMITTEE}]}),
    ] {
        assert!(
            serde_json::from_value::<PlanningPairRequest>(request.clone()).is_err(),
            "{request}"
        );
    }
}

#[test]
fn every_rule_string_is_stable() {
    assert_eq!(
        A07,
        "fleet-activation.json is not a schema_version 1 or 2 activation record"
    );
    assert_eq!(A10, "no fleet activation record exists");
    assert_eq!(
        A11,
        "the activation record and its bundle manifest disagree"
    );
    assert_eq!(M07, "the activated bundle manifest is not published");
    assert_eq!(
        M10,
        "a bundle manifest pins another role catalog than its Core Team revision was resolved against"
    );
    assert_eq!(C07, "the selected Core Team revision is not published");
    assert_eq!(
        D01,
        "a schema_version 1 activation selects no Core Team roster, so it resolves no leadership binding"
    );
    assert_eq!(
        D02,
        "the leadership binding names a Core Team revision the activation does not select"
    );
    assert_eq!(D03, "the activated policy binds no chain to this key");
    assert_eq!(J01, "name exactly one of binding_key and allocation");
    assert_eq!(J04, "a joint allocation names each slot_id once");
    assert_eq!(
        PP01,
        "a planning pair names exactly two members, seat-a then seat-b"
    );
    assert_eq!(
        PP03,
        "name exactly one of binding_key, allocation and planning_pair"
    );
}

// --- ASMA-8280: the formal Independent Review's one-Claude cap ---------------

const FORMAL: &str = "committee/01991c00-0000-7000-8000-000000000001";
const GENERIC: &str = "team/01936f5a-0000-7000-8000-000000000002";

/// The formal Committee's three chains as the 95037ece policy writes them, a
/// DEC-010-style unavailable domain and an uncalibrated model included; the
/// same chains are bound to a generic Team so the two differ only in protocol.
fn committee_policy() -> String {
    format!(
        "schema_version: 2\n\
         domains:\n  claude: {{ provider: claude, accounts: [claude-b, claude-a] }}\n  codex: {{ provider: codex, accounts: [codex-b, codex-a] }}\n  cursor: {{ provider: cursor, accounts: [cursor] }}\n  deepseek: {{ provider: opencode, accounts: [opencode], model_prefix: \"deepseek/\" }}\n\
         unavailable:\n  domains: [deepseek]\n  accounts: []\n\
         models:\n  opus-5.5: {{ domain: claude, id: claude-opus-5-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: false }}\n  opus-5: {{ domain: claude, id: claude-opus-5, vendor: anthropic, efforts: [xhigh], vision: true, calibrated: true }}\n  sol: {{ domain: codex, id: gpt-6.1-sol, vendor: openai, efforts: [xhigh], vision: true, calibrated: true }}\n  grok-4.6: {{ domain: cursor, id: grok-4.6, vendor: xai, efforts: [xhigh], vision: true, calibrated: true }}\n  deepseek-flash: {{ domain: deepseek, id: deepseek/deepseek-flash, vendor: deepseek, efforts: [max], vision: false, calibrated: false }}\n\
         chains:\n  review-a:\n    - [sol@xhigh]\n    - [deepseek-flash@max]\n    - [opus-5.5@xhigh, opus-5@xhigh]\n  review-b:\n    - [opus-5.5@xhigh, opus-5@xhigh]\n    - [sol@xhigh]\n  consult-claude-first:\n    - [opus-5.5@xhigh, opus-5@xhigh]\n    - [sol@xhigh]\n    - [grok-4.6@xhigh]\n\
         bindings:\n  {FORMAL}/reviewer-a: review-a\n  {FORMAL}/reviewer-b: review-b\n  {FORMAL}/judge: consult-claude-first\n  {GENERIC}/researcher-a: review-a\n  {GENERIC}/researcher-b: review-b\n  {GENERIC}/judge: consult-claude-first\n\
         rules:\n  calibration_required:\n    - {FORMAL}/reviewer-a\n    - {FORMAL}/reviewer-b\n    - {FORMAL}/judge\n    - {GENERIC}/researcher-a\n    - {GENERIC}/researcher-b\n    - {GENERIC}/judge\n"
    )
}

/// The policy admitted exactly as an activation admits it, held in memory.
fn committee_snapshot() -> Activated {
    let yaml = committee_policy();
    let policy_hash = ContentHash::of(yaml.as_bytes());
    Activated {
        policy: FleetSnapshot::activated(&policy_hash, 2, &yaml).expect("the policy admits"),
        record: FleetActivation {
            schema_version: ACTIVATION_V1,
            source_bundle_hash: None,
            policy_hash,
            policy_schema_version: 2,
            core_team_revision_hash: None,
            activated_at: "2026-10-02T00:00:00Z".to_owned(),
        },
        bundle: None,
    }
}

fn committee(prefix: &str, slots: [&str; 3]) -> serde_json::Value {
    serde_json::json!({
        "diversity": "distinct_vendor_per_reviewer",
        "slots": [
            {"slot_id": "reviewer-a", "role": "reviewer", "binding_key": format!("{prefix}/{}", slots[0])},
            {"slot_id": "reviewer-b", "role": "reviewer", "binding_key": format!("{prefix}/{}", slots[1])},
            {"slot_id": "judge", "role": "judge", "binding_key": format!("{prefix}/{}", slots[2])},
        ],
    })
}

fn seated(selection: &JointSelection) -> Vec<(String, String, u16)> {
    selection
        .slots
        .iter()
        .map(|slot| {
            let selected = slot.allocation.selected.as_ref().expect("selected");
            (
                selected.rung.provider.0.clone(),
                selected.rung.model.0.clone(),
                selected.step,
            )
        })
        .collect()
}

fn owned(rows: [(&str, &str, u16); 3]) -> Vec<(String, String, u16)> {
    rows.map(|(provider, model, step)| (provider.to_owned(), model.to_owned(), step))
        .to_vec()
}

#[test]
fn the_formal_review_seats_one_claude_and_moves_the_judge_to_sol() {
    let activated = committee_snapshot();
    let formal = activated
        .allocate(&joint(committee(
            FORMAL,
            ["reviewer-a", "reviewer-b", "judge"],
        )))
        .expect("allocates");
    assert!(formal.is_complete());
    assert_eq!(
        seated(&formal),
        owned([
            ("codex-b", "gpt-6.1-sol", 1),
            ("claude-b", "claude-opus-5", 1),
            ("codex-b", "gpt-6.1-sol", 2),
        ])
    );
    let judge = &formal.slots[2].allocation;
    assert_eq!(judge.considered.len(), 5);
    for passed in &judge.considered[..2] {
        assert_eq!(
            passed.excluded,
            Some(kontor_fleet::AllocationExclusion::VendorCapReached)
        );
        assert_eq!(passed.conflicts_with.as_deref(), Some("reviewer-b"));
    }
    assert_eq!(
        judge.considered[4].excluded,
        Some(kontor_fleet::AllocationExclusion::RungBeyondVerdict)
    );
    // The uncalibrated model never reached the allocator.
    assert!(!formal.slots[2].excluded_by_policy.is_empty());
    let receipt = serde_json::to_value(&formal).expect("JSON");
    assert_eq!(receipt["slots"][2]["selected"]["vendor"], "openai");
    assert_eq!(
        receipt["slots"][2]["considered"][0]["excluded"],
        "vendor_cap_reached"
    );
    assert!(receipt.get("constraints").is_none());

    // The same chains under a generic protocol stay uncapped: two Claude seats.
    let generic = activated
        .allocate(&joint(committee(
            GENERIC,
            ["researcher-a", "researcher-b", "judge"],
        )))
        .expect("allocates");
    assert_eq!(
        seated(&generic),
        owned([
            ("codex-b", "gpt-6.1-sol", 1),
            ("claude-b", "claude-opus-5", 1),
            ("claude-b", "claude-opus-5", 1),
        ])
    );

    // One formal slot holds the whole request: rebinding the judge to a
    // generic key does not relax the cap.
    let mut mixed = committee(FORMAL, ["reviewer-a", "reviewer-b", "judge"]);
    mixed["slots"][2]["binding_key"] = format!("{GENERIC}/judge").into();
    let mixed = activated.allocate(&joint(mixed)).expect("allocates");
    assert_eq!(seated(&mixed)[2], seated(&formal)[2]);
}

#[test]
fn a_formal_review_with_no_admissible_judge_is_blocked_whole() {
    let activated = committee_snapshot();
    let mut request = committee(FORMAL, ["reviewer-a", "reviewer-b", "judge"]);
    request["slots"][2]["unavailable_accounts"] = serde_json::json!(["codex-b", "codex-a"]);
    let blocked = activated
        .allocate(&joint(request))
        .expect("a defined block result");
    assert_eq!(blocked.blocked, Some(AllocationFailure::VendorCapExceeded));
    assert!(
        blocked
            .slots
            .iter()
            .all(|slot| slot.allocation.selected.is_none()
                && slot.allocation.failure == Some(AllocationFailure::VendorCapExceeded))
    );
    let receipt = serde_json::to_value(&blocked).expect("JSON");
    assert_eq!(receipt["blocked"], "vendor_cap_exceeded");
    assert_eq!(
        receipt["slots"][2]["considered"][4]["excluded"],
        "rung_beyond_verdict"
    );
    // The judge may not escape to Claude by avoiding OpenAI either.
    let mut request = committee(FORMAL, ["reviewer-a", "reviewer-b", "judge"]);
    request["slots"][2]["excluded_vendors"] = serde_json::json!(["openai"]);
    assert_eq!(
        activated
            .allocate(&joint(request))
            .expect("a defined block result")
            .blocked,
        Some(AllocationFailure::VendorCapExceeded)
    );
    // The request has no field that could carry or relax a cap.
    for (path, field) in [
        ("request", "constraints"),
        ("slot", "vendor_cap"),
        ("slot", "max_rung"),
    ] {
        let mut request = committee(FORMAL, ["reviewer-a", "reviewer-b", "judge"]);
        if path == "request" {
            request[field] = serde_json::json!({});
        } else {
            request["slots"][2][field] = serde_json::json!(3);
        }
        assert!(
            serde_json::from_value::<JointAllocationRequest>(request).is_err(),
            "{path}.{field}"
        );
    }
}
