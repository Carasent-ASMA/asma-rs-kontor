//! Schema v77: the immutable Team Definition, its selection and epic pin, the
//! resumable identity-preserving migration intent, and legacy-compatible
//! consultation topic storage.

mod support;

use std::sync::{Arc, Barrier};

use kontor_core::consultation::{
    ConsultationFamily, ConsultationRunId, ConsultationRunState, ConsultationSubject,
};
use kontor_core::id::{
    AdvisorRunId, AggregateRevision, CanonicalDocument, CommandReceiptId, CommitteeRunId,
    ContentHash, ExternalId, ExternalName, IdempotencyKey, MiniProjectId, ProjectId, RoleCode,
    RoleSlotId, RuntimeKindKey, SeatBindingId, SpecVersion, TeamDefinitionMigrationId, Timestamp,
    TopologyKindKey, TopologyNodeId, parse_utc_timestamp,
};
use kontor_core::naming::NativeNameValues;
use kontor_core::realm::ReceiptEnvelope;
use kontor_core::receipt::{AggregateRef, CommandKind};
use kontor_core::repository::{
    LegacyConsultationTopicCorrection, MigrationObjectKind, MiniProjectTeamDefinitionSnapshot,
    MiniProjectTopologySnapshot, NativePlacement, NewLocalCommand, NewMiniProject,
    NewNativeContainerBinding, NewProject, NewSeatBinding, NewSessionTopologyNode,
    NewTeamDefinitionMigration, NewTeamDefinitionMigrationTarget, ProjectRepository,
    ProjectTeamDefinitionDefault, RepositoryError, StoredConsultationProfileRevision,
    StoredConsultationRun, StoredHostedTopologySeat, TeamDefinitionMigrationObservation,
    TeamDefinitionMigrationState, TeamDefinitionMigrationSubject,
    TeamDefinitionMigrationTargetState, TeamDefinitionRepository, TopologyRepository,
};
use kontor_core::spec::{
    CatalogRoleRef, ModelRef, ModelRung, ProviderRef, SeatAutonomy, Shareability, ShareabilityTier,
    TeamDefinitionSnapshot, TeamDefinitionSpec, TopologySnapshot,
};
use kontor_core::state::{NativeRuntimeIdentity, ObservedContainerKind};
use kontor_profiles::bundled_operational_domain;
use kontor_store::SqliteStore;
use tempfile::TempDir;

/// The advisor profile the topic fixtures freeze against.
const ADVISOR_PROFILE: &str = "01991c00-0000-7000-8000-00000000008a";

fn at(text: &str) -> Timestamp {
    parse_utc_timestamp(text).expect("a canonical instant")
}

fn name(text: &str) -> ExternalName {
    ExternalName::parse(text).expect("a valid name")
}

fn default_stamp() -> Shareability {
    Shareability::default_for(ShareabilityTier::ProjectKnowledge).expect("tier B classifies")
}

/// A project with the bundled topology published, plus one epic.
struct Fixture {
    home: TempDir,
    store: SqliteStore,
    project_id: ProjectId,
    mini_project_id: MiniProjectId,
    topology: TopologySnapshot,
    definition: TeamDefinitionSpec,
    created_at: Timestamp,
    /// A real ESW node of this epic; migration targets must name owned nodes.
    esw: TopologyNodeId,
    /// A real ECP node of this epic, used for several seats on one node.
    ecp: TopologyNodeId,
}

fn fixture() -> Fixture {
    let home = TempDir::new().expect("a temporary directory");
    let store = support::store_from_template(&home.path().join("kontor.db"));
    let project_id = ProjectId::generate();
    let mini_project_id = MiniProjectId::generate();
    let created_at = at("2026-09-01T12:00:00Z");
    store
        .create_project(&NewProject {
            id: project_id,
            name: name("Team definition project"),
            root_path: name("/tmp/team-definition-project"),
            created_at,
        })
        .expect("the project is created");
    store
        .create_mini_project(&NewMiniProject {
            id: mini_project_id,
            project_id,
            name: name("Team definition epic"),
            created_at,
        })
        .expect("the epic is created");

    let domain = bundled_operational_domain().expect("the bundled domain validates");
    let definition = domain
        .team_definitions
        .first()
        .expect("a bundled team definition")
        .clone();
    // The exact revision this definition names as its validator, not simply the
    // first one the pack happens to declare.
    let topology_spec = domain
        .topology_specs
        .iter()
        .find(|topology| {
            topology.spec_id == definition.topology.spec_id
                && topology.version == definition.topology.version
        })
        .expect("the definition's topology validator is bundled")
        .clone();
    let canonical_hash = store
        .publish_topology_spec(project_id, &topology_spec, &default_stamp(), created_at)
        .expect("the topology is published");
    let topology = TopologySnapshot {
        spec_id: topology_spec.spec_id,
        version: topology_spec.version,
        canonical_hash,
    };
    // A real epic carries both pins: topology legalizes the nodes it places,
    // and the Team Definition names them.
    store
        .pin_mini_project_topology(&MiniProjectTopologySnapshot {
            project_id,
            mini_project_id,
            topology: topology.clone(),
            pinned_at: created_at,
        })
        .expect("the epic pins its topology validator");
    let root = TopologyNodeId::generate();
    store
        .create_topology_node(&NewSessionTopologyNode {
            id: root,
            project_id,
            mini_project_id: None,
            topology: topology.clone(),
            kind: TopologyKindKey::parse("PSW").expect("the root kind"),
            parent_id: None,
            task_id: None,
            created_at,
        })
        .expect("the project root is created");
    let esw = TopologyNodeId::generate();
    store
        .create_topology_node(&NewSessionTopologyNode {
            id: esw,
            project_id,
            mini_project_id: Some(mini_project_id),
            topology: topology.clone(),
            kind: TopologyKindKey::parse("ESW").expect("the epic kind"),
            parent_id: Some(root),
            task_id: None,
            created_at,
        })
        .expect("the epic node is created");
    let ecp = TopologyNodeId::generate();
    store
        .create_topology_node(&NewSessionTopologyNode {
            id: ecp,
            project_id,
            mini_project_id: Some(mini_project_id),
            topology: topology.clone(),
            kind: TopologyKindKey::parse("ECP").expect("the control-plane kind"),
            parent_id: Some(esw),
            task_id: None,
            created_at,
        })
        .expect("the ECP node is created");

    Fixture {
        home,
        store,
        project_id,
        mini_project_id,
        topology,
        definition,
        created_at,
        esw,
        ecp,
    }
}

/// The four-part native identity of one object under test.
fn identity(native: &str) -> NativeRuntimeIdentity {
    NativeRuntimeIdentity {
        runtime_kind: RuntimeKindKey::parse("paseo").expect("a runtime kind"),
        host: name("localhost"),
        generation: 1,
        native_id: ExternalId::parse(native).expect("a native id"),
    }
}

/// Make a migration target part of the durable live-native census first.
fn bind_container(
    f: &Fixture,
    node: TopologyNodeId,
    native: &NativeRuntimeIdentity,
    observed_kind: ObservedContainerKind,
) {
    f.store
        .bind_topology_node_container(&NewNativeContainerBinding {
            topology_node_id: node,
            project_id: f.project_id,
            container_binding_id: ExternalId::parse(&format!("bind_{}", native.native_id.as_str()))
                .expect("a binding id"),
            identity: native.clone(),
            observed_kind,
            canonical_cwd: Some(name("/tmp/kontor")),
            readback: None,
            bound_at: f.created_at,
            observed_at: f.created_at,
        })
        .expect("the native container is bound before migration preflight");
}

/// Bind exact persistent control seats so seat migration targets are real
/// census subjects rather than caller-invented identifiers.
fn bind_hosted_seats(
    f: &Fixture,
    node: TopologyNodeId,
    seats: &[(SeatBindingId, &str, &str, NativeRuntimeIdentity)],
) {
    let catalog = bundled_operational_domain()
        .expect("the bundled domain validates")
        .role_catalogs
        .first()
        .expect("a role catalog")
        .clone();
    f.store
        .publish_role_catalog(&catalog, &default_stamp(), f.created_at)
        .expect("the role catalog publishes");
    let rung = ModelRung {
        provider: ProviderRef("codex".to_owned()),
        model: ModelRef("gpt-5.6".to_owned()),
        effort: None,
    };
    for (seat_binding_id, role_slot_id, role_code, native_identity) in seats {
        let entry = catalog
            .role(&RoleCode::parse(role_code).expect("a role code"))
            .expect("the catalog declares the hosted role");
        f.store
            .create_seat_binding(&NewSeatBinding {
                id: *seat_binding_id,
                project_id: f.project_id,
                topology_node_id: node,
                role_slot_id: RoleSlotId::parse(role_slot_id).expect("a role slot"),
                role: CatalogRoleRef {
                    catalog_id: catalog.catalog_id,
                    catalog_revision: catalog.version,
                    role_code: entry.role_code.clone(),
                    standard_title: entry.standard_title.clone(),
                    custom_display_name: None,
                },
                task_id: None,
                team_run_id: None,
                attach_deadline: at("2026-09-01T12:10:00Z"),
                parent_seat_binding_id: None,
                created_at: f.created_at,
            })
            .expect("the persistent hosted seat is created");
        f.store
            .bind_hosted_topology_seat(&StoredHostedTopologySeat {
                project_id: f.project_id,
                seat_binding_id: *seat_binding_id,
                model_rung: rung.clone(),
                native_identity: native_identity.clone(),
                autonomy: SeatAutonomy::Supervised,
                provider_session_id: None,
                observed_at: f.created_at,
            })
            .expect("the hosted seat native identity is bound");
    }
}

/// A workspace-container placement: the common case a retitle changes.
fn placement(title: &str) -> NativePlacement {
    NativePlacement {
        title: name(title),
        parent_native_id: Some(ExternalId::parse("wks_root").expect("a native id")),
        kind: MigrationObjectKind::WorkspaceContainer,
        canonical_cwd: Some(name("/tmp/kontor")),
    }
}

/// A native-root placement. A root has no container above it.
fn root_placement(title: &str) -> NativePlacement {
    NativePlacement {
        title: name(title),
        parent_native_id: None,
        kind: MigrationObjectKind::ProjectContainer,
        canonical_cwd: Some(name("/tmp/kontor")),
    }
}

/// A seat placement. A seat names the container it sits in and need not own a
/// working directory of its own.
fn seat_placement(title: &str, container: &str) -> NativePlacement {
    NativePlacement {
        title: name(title),
        parent_native_id: Some(ExternalId::parse(container).expect("a native id")),
        kind: MigrationObjectKind::Seat,
        canonical_cwd: None,
    }
}

/// The same definition at a later immutable revision.
fn next_revision(definition: &TeamDefinitionSpec, version: u32) -> TeamDefinitionSpec {
    let mut next = definition.clone();
    next.version = SpecVersion::parse(version).expect("a valid version");
    next
}

fn snapshot(definition: &TeamDefinitionSpec) -> TeamDefinitionSnapshot {
    TeamDefinitionSnapshot::from_revision(definition).expect("a snapshot")
}

/// Exercise every operational-domain export boundary against canonical bytes.
fn assert_operational_domain_export_boundary_matrix(
    source: &kontor_store::backup::KontorExportV1,
    has_pins: bool,
) {
    assert_eq!(
        kontor_store::SCHEMA_VERSION,
        145,
        "the release matrix is bound to the current migration tree"
    );
    for database_schema_version in [138_i64, 139, 140, 141, kontor_store::SCHEMA_VERSION] {
        for export_schema_version in [17_u32, 18] {
            let mut candidate = source.clone();
            candidate.database_schema_version = database_schema_version;
            candidate.schema_version = export_schema_version;
            let bytes = candidate.canonical_bytes().expect("canonical export bytes");
            let parsed = kontor_store::backup::KontorExportV1::parse(&bytes);
            let accepted = if has_pins {
                database_schema_version >= 141 && export_schema_version == 18
            } else {
                database_schema_version < 141 || export_schema_version == 18
            };

            if accepted {
                let parsed = parsed.unwrap_or_else(|error| {
                    panic!(
                        "DB {database_schema_version} format {export_schema_version} pins={has_pins} must be accepted: {error:?}"
                    )
                });
                assert_eq!(
                    parsed.canonical_bytes().expect("round-trip bytes"),
                    bytes,
                    "DB {database_schema_version} format {export_schema_version} pins={has_pins} must round-trip byte exactly"
                );
            } else {
                assert!(
                    parsed.is_err(),
                    "DB {database_schema_version} format {export_schema_version} pins={has_pins} must be refused"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Publication
// ---------------------------------------------------------------------------

#[test]
fn a_published_team_definition_revision_cannot_be_replaced_even_with_the_same_bytes() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("the definition is first published");
    assert!(
        f.store
            .publish_team_definition(f.project_id, &f.definition, f.created_at)
            .is_err(),
        "a published revision is append-only; idempotency belongs above the store"
    );
}

#[test]
fn a_definition_naming_an_unpublished_topology_revision_is_refused() {
    let home = TempDir::new().expect("a temporary directory");
    let store = support::store_from_template(&home.path().join("kontor.db"));
    let project_id = ProjectId::generate();
    let created_at = at("2026-09-01T12:00:00Z");
    store
        .create_project(&NewProject {
            id: project_id,
            name: name("Bare project"),
            root_path: name("/tmp/bare-project"),
            created_at,
        })
        .expect("the project is created");
    let definition = bundled_operational_domain()
        .expect("the bundled domain validates")
        .team_definitions
        .first()
        .expect("a bundled team definition")
        .clone();
    assert!(
        store
            .publish_team_definition(project_id, &definition, created_at)
            .is_err(),
        "a definition cannot cite a topology validator the project never published"
    );
}

#[test]
fn definitions_round_trip_byte_exactly_and_list_deterministically() {
    let f = fixture();
    let second = next_revision(&f.definition, 2);
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("v1 publishes");
    f.store
        .publish_team_definition(f.project_id, &second, f.created_at)
        .expect("v2 publishes");

    let read = f
        .store
        .get_team_definition(
            f.project_id,
            f.definition.definition_id,
            f.definition.version,
        )
        .expect("the read succeeds")
        .expect("the revision is present");
    assert_eq!(read, f.definition, "the exact published bytes come back");

    let listed = f
        .store
        .list_team_definitions(f.project_id)
        .expect("the list succeeds");
    assert_eq!(
        listed
            .iter()
            .map(|definition| definition.version)
            .collect::<Vec<_>>(),
        vec![f.definition.version, second.version],
        "revisions list in deterministic identity/version order"
    );
}

// ---------------------------------------------------------------------------
// Selection and epic pin
// ---------------------------------------------------------------------------

#[test]
fn domain_context_is_cas_bound_even_when_definition_is_unchanged_and_epics_keep_their_pin() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .unwrap();
    let first = ContentHash::of(b"authorized domain bundle A");
    let second = ContentHash::of(b"authorized domain bundle B");
    let mut selection = ProjectTeamDefinitionDefault {
        project_id: f.project_id,
        expected: None,
        definition: snapshot(&f.definition),
        operational_domain_bundle_hash: Some(first.clone()),
        selected_at: f.created_at,
    };
    f.store
        .set_project_team_definition_default(&selection, None)
        .unwrap();
    let pin = MiniProjectTeamDefinitionSnapshot {
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        definition: selection.definition.clone(),
        operational_domain_bundle_hash: Some(first.clone()),
        pinned_at: f.created_at,
    };
    f.store.pin_mini_project_team_definition(&pin).unwrap();
    selection.expected = Some(selection.definition.clone());
    selection.operational_domain_bundle_hash = Some(second.clone());
    let stale = f
        .store
        .set_project_team_definition_default(&selection, None)
        .unwrap_err();
    assert!(
        stale
            .to_string()
            .contains("operational_domain_selection_moved")
    );
    assert_eq!(
        f.store
            .get_project_team_definition_default(f.project_id)
            .unwrap()
            .unwrap()
            .operational_domain_bundle_hash,
        Some(first.clone())
    );
    f.store
        .set_project_team_definition_default(&selection, Some(&first))
        .unwrap();
    assert!(
        f.store
            .set_project_team_definition_default(&selection, Some(&first))
            .is_err()
    );
    assert_eq!(
        f.store
            .get_mini_project_team_definition(f.project_id, f.mini_project_id)
            .unwrap(),
        Some(pin.clone())
    );
    let mut forged = pin.clone();
    forged.operational_domain_bundle_hash = Some(second.clone());
    assert!(f.store.pin_mini_project_team_definition(&forged).is_err());
    assert!(
        f.store
            .get_mini_project_team_definition(ProjectId::generate(), f.mini_project_id)
            .unwrap()
            .is_none()
    );
    let exported = kontor_store::backup::export_realm(&f.store, f.created_at).unwrap();
    assert_eq!(
        exported.records.project_team_definition_defaults[0]
            .operational_domain_bundle_hash
            .as_deref(),
        Some(second.as_str())
    );
    assert_eq!(
        exported.records.mini_project_team_definition_snapshots[0]
            .operational_domain_bundle_hash
            .as_deref(),
        Some(first.as_str())
    );
    assert_operational_domain_export_boundary_matrix(&exported, true);
    let mut old_generation = exported.clone();
    old_generation.schema_version = 17;
    assert!(
        old_generation
            .verify()
            .unwrap_err()
            .to_string()
            .contains("operational domain pin completeness")
    );
    old_generation.database_schema_version = 138;
    assert!(
        old_generation.verify().is_err(),
        "old generation cannot carry new pin metadata"
    );
    let reopened = SqliteStore::open(&f.home.path().join("kontor.db")).unwrap();
    assert_eq!(
        reopened
            .get_project_team_definition_default(f.project_id)
            .unwrap()
            .unwrap()
            .operational_domain_bundle_hash,
        Some(second)
    );
    assert_eq!(
        reopened
            .get_mini_project_team_definition(f.project_id, f.mini_project_id)
            .unwrap(),
        Some(pin)
    );
}

#[test]
fn legacy_domain_context_stays_absent_and_upgrade_preserves_original_record_bytes() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .unwrap();
    let selection = ProjectTeamDefinitionDefault {
        project_id: f.project_id,
        expected: None,
        definition: snapshot(&f.definition),
        operational_domain_bundle_hash: None,
        selected_at: f.created_at,
    };
    f.store
        .set_project_team_definition_default(&selection, None)
        .unwrap();
    let pin = MiniProjectTeamDefinitionSnapshot {
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        definition: selection.definition.clone(),
        operational_domain_bundle_hash: None,
        pinned_at: f.created_at,
    };
    f.store.pin_mini_project_team_definition(&pin).unwrap();
    let original_selection = f
        .store
        .get_project_team_definition_default(f.project_id)
        .unwrap()
        .unwrap();
    let selection_bytes = serde_json::to_string(&original_selection).unwrap();
    let pin_bytes = serde_json::to_string(&pin).unwrap();
    assert!(!selection_bytes.contains("operational_domain"));
    assert!(!pin_bytes.contains("operational_domain"));
    assert_eq!(
        serde_json::from_str::<ProjectTeamDefinitionDefault>(&selection_bytes).unwrap(),
        original_selection
    );
    assert_eq!(
        serde_json::from_str::<MiniProjectTeamDefinitionSnapshot>(&pin_bytes).unwrap(),
        pin
    );
    let export = kontor_store::backup::export_realm(&f.store, f.created_at).unwrap();
    assert_operational_domain_export_boundary_matrix(&export, false);
    let records = export.canonical_records_bytes().unwrap();
    assert!(!String::from_utf8_lossy(&records).contains("operational_domain_bundle_hash"));
    // Reconstruct the pre-141 column shape in this disposable store only.
    let connection = rusqlite::Connection::open(f.home.path().join("kontor.db")).unwrap();
    let placements:i64=connection.query_row("SELECT count(*) FROM topology_nodes WHERE consultation_intent IS NOT NULL OR consultation_git_readback IS NOT NULL",[],|row|row.get(0)).unwrap();
    assert_eq!(
        placements, 0,
        "historical fixture must not erase consultation evidence"
    );
    connection.execute_batch("DROP TRIGGER consultation_intent_immutable; DROP TRIGGER consultation_readback_immutable; ALTER TABLE topology_nodes DROP COLUMN consultation_intent; ALTER TABLE topology_nodes DROP COLUMN consultation_intent_hash; ALTER TABLE topology_nodes DROP COLUMN consultation_git_readback;").unwrap();
    support::rewind_activation_name(&connection);
    connection.execute_batch("ALTER TABLE project_team_definition_defaults DROP COLUMN operational_domain_bundle_hash;
        ALTER TABLE mini_project_team_definition_snapshots DROP COLUMN operational_domain_bundle_hash;
        PRAGMA user_version = 140;").unwrap();
    drop(connection);
    drop(f.store);
    let reopened = SqliteStore::open(&f.home.path().join("kontor.db")).unwrap();
    assert_eq!(
        serde_json::to_string(
            &reopened
                .get_project_team_definition_default(f.project_id)
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        selection_bytes
    );
    assert_eq!(
        serde_json::to_string(
            &reopened
                .get_mini_project_team_definition(f.project_id, f.mini_project_id)
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        pin_bytes
    );
    assert_eq!(
        kontor_store::backup::export_realm(&reopened, f.created_at)
            .unwrap()
            .canonical_records_bytes()
            .unwrap(),
        records
    );
    let mut historical = export;
    historical.schema_version = 17;
    historical.database_schema_version = 138;
    let bytes = historical.canonical_bytes().unwrap();
    let decoded = kontor_store::backup::KontorExportV1::parse(&bytes).unwrap();
    assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
}

#[test]
fn definition_only_upgrade_cannot_reinterpret_an_epics_domain_pin() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .unwrap();
    let second = next_revision(&f.definition, 2);
    f.store
        .publish_team_definition(f.project_id, &second, f.created_at)
        .unwrap();
    let pin = MiniProjectTeamDefinitionSnapshot {
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        definition: snapshot(&f.definition),
        operational_domain_bundle_hash: Some(ContentHash::of(b"frozen domain")),
        pinned_at: f.created_at,
    };
    f.store.pin_mini_project_team_definition(&pin).unwrap();
    let request = NewTeamDefinitionMigration {
        id: TeamDefinitionMigrationId::generate(),
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        idempotency_key: IdempotencyKey::parse("domain-definition-only-upgrade").unwrap(),
        from: Some(pin.definition.clone()),
        to: snapshot(&second),
        targets: vec![],
        command_intent_hash: ContentHash::of(b"definition-only intent"),
        recorded_at: f.created_at,
    };
    let error = f
        .store
        .record_team_definition_migration(&request)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("operational_domain_upgrade_unsupported")
    );
    assert!(
        f.store
            .get_team_definition_migration(f.project_id, request.id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        f.store
            .get_mini_project_team_definition(f.project_id, f.mini_project_id)
            .unwrap(),
        Some(pin)
    );
}

#[test]
fn the_project_default_is_re_selectable_and_refuses_a_hash_that_was_never_published() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("v1 publishes");
    let second = next_revision(&f.definition, 2);
    f.store
        .publish_team_definition(f.project_id, &second, f.created_at)
        .expect("v2 publishes");

    f.store
        .set_project_team_definition_default(
            &ProjectTeamDefinitionDefault {
                operational_domain_bundle_hash: None,
                project_id: f.project_id,
                expected: None,
                definition: snapshot(&f.definition),
                selected_at: f.created_at,
            },
            None,
        )
        .expect("v1 is selected");
    f.store
        .set_project_team_definition_default(
            &ProjectTeamDefinitionDefault {
                operational_domain_bundle_hash: None,
                project_id: f.project_id,
                expected: Some(snapshot(&f.definition)),
                definition: snapshot(&second),
                selected_at: at("2026-09-01T13:00:00Z"),
            },
            None,
        )
        .expect("the default moves to v2");
    assert_eq!(
        f.store
            .get_project_team_definition_default(f.project_id)
            .expect("the read succeeds")
            .expect("a default is selected")
            .definition
            .version,
        second.version
    );

    let mut forged = snapshot(&f.definition);
    forged.canonical_hash = ContentHash::of(b"not these bytes");
    assert!(
        f.store
            .set_project_team_definition_default(
                &ProjectTeamDefinitionDefault {
                    operational_domain_bundle_hash: None,
                    project_id: f.project_id,
                    expected: Some(snapshot(&second)),
                    definition: forged,
                    selected_at: f.created_at,
                },
                None
            )
            .is_err(),
        "a selection must name the exact published bytes"
    );
}

#[test]
fn domain_context_cannot_be_attached_behind_an_inflight_legacy_migration() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .unwrap();
    let request = NewTeamDefinitionMigration {
        id: TeamDefinitionMigrationId::generate(),
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        idempotency_key: IdempotencyKey::parse("legacy-definition-intent").unwrap(),
        from: None,
        to: snapshot(&f.definition),
        targets: vec![],
        command_intent_hash: ContentHash::of(b"legacy retitle"),
        recorded_at: f.created_at,
    };
    let original = f.store.record_team_definition_migration(&request).unwrap();
    let pin = MiniProjectTeamDefinitionSnapshot {
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        definition: snapshot(&f.definition),
        operational_domain_bundle_hash: Some(ContentHash::of(b"new domain context")),
        pinned_at: f.created_at,
    };
    let error = f.store.pin_mini_project_team_definition(&pin).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("operational_domain_migration_in_flight")
    );
    assert_eq!(
        f.store
            .get_team_definition_migration(f.project_id, request.id)
            .unwrap(),
        Some(original)
    );
    assert!(
        f.store
            .get_mini_project_team_definition(f.project_id, f.mini_project_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_epic_keeps_its_frozen_definition_when_the_project_default_moves() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("v1 publishes");
    let second = next_revision(&f.definition, 2);
    f.store
        .publish_team_definition(f.project_id, &second, f.created_at)
        .expect("v2 publishes");
    f.store
        .pin_mini_project_team_definition(&MiniProjectTeamDefinitionSnapshot {
            operational_domain_bundle_hash: None,
            project_id: f.project_id,
            mini_project_id: f.mini_project_id,
            definition: snapshot(&f.definition),
            pinned_at: f.created_at,
        })
        .expect("the epic freezes v1");

    // Selecting a newer project default is exactly the mutant this kills: an
    // epic reads its own frozen pin, never the project's current preference.
    f.store
        .set_project_team_definition_default(
            &ProjectTeamDefinitionDefault {
                operational_domain_bundle_hash: None,
                project_id: f.project_id,
                expected: None,
                definition: snapshot(&second),
                selected_at: at("2026-09-01T13:00:00Z"),
            },
            None,
        )
        .expect("the project default moves to v2");

    assert_eq!(
        f.store
            .get_mini_project_team_definition(f.project_id, f.mini_project_id)
            .expect("the read succeeds")
            .expect("the epic is pinned")
            .definition
            .version,
        f.definition.version,
        "the epic still reads the revision it froze"
    );
}

#[test]
fn a_second_pin_for_the_same_epic_is_refused() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("v1 publishes");
    let pin = MiniProjectTeamDefinitionSnapshot {
        operational_domain_bundle_hash: None,
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        definition: snapshot(&f.definition),
        pinned_at: f.created_at,
    };
    f.store
        .pin_mini_project_team_definition(&pin)
        .expect("the first pin is accepted");
    assert!(
        f.store.pin_mini_project_team_definition(&pin).is_err(),
        "an epic freezes its definition once; moving it is the migration authority"
    );
}

// ---------------------------------------------------------------------------
// Resumable identity-preserving migration
// ---------------------------------------------------------------------------

struct Migration {
    fixture: Fixture,
    second: TeamDefinitionSpec,
    node: TopologyNodeId,
    native: NativeRuntimeIdentity,
}

fn migration_fixture() -> Migration {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("v1 publishes");
    let second = next_revision(&f.definition, 2);
    f.store
        .publish_team_definition(f.project_id, &second, f.created_at)
        .expect("v2 publishes");
    f.store
        .pin_mini_project_team_definition(&MiniProjectTeamDefinitionSnapshot {
            operational_domain_bundle_hash: None,
            project_id: f.project_id,
            mini_project_id: f.mini_project_id,
            definition: snapshot(&f.definition),
            pinned_at: f.created_at,
        })
        .expect("the epic freezes v1");
    Migration {
        second,
        node: f.esw,
        native: identity("wks_epic_root"),
        fixture: f,
    }
}

fn new_migration(m: &Migration, key: &str) -> NewTeamDefinitionMigration {
    bind_container(
        &m.fixture,
        m.node,
        &m.native,
        ObservedContainerKind::Workspace,
    );
    NewTeamDefinitionMigration {
        id: TeamDefinitionMigrationId::generate(),
        project_id: m.fixture.project_id,
        mini_project_id: m.fixture.mini_project_id,
        idempotency_key: IdempotencyKey::parse(key).expect("a key"),
        from: Some(snapshot(&m.fixture.definition)),
        to: snapshot(&m.second),
        targets: vec![NewTeamDefinitionMigrationTarget {
            subject: TeamDefinitionMigrationSubject::Container {
                topology_node_id: m.node,
            },
            identity: m.native.clone(),
            desired: placement("ESW • KBI-8049"),
        }],
        command_intent_hash: ContentHash::of(b"command-intent"),
        recorded_at: at("2026-09-01T14:00:00Z"),
    }
}

#[test]
fn a_migration_replays_under_its_key_instead_of_recording_a_rival() {
    let m = migration_fixture();
    let request = new_migration(&m, "migrate-kbi-8049");
    let first = m
        .fixture
        .store
        .record_team_definition_migration(&request)
        .expect("the intent is recorded");
    assert_eq!(first.state, TeamDefinitionMigrationState::Recorded);
    assert_eq!(first.targets.len(), 1);

    // A resumed apply presents the same key with a fresh intent id. It must get
    // the migration already in flight, not a second one racing it.
    let mut replay = new_migration(&m, "migrate-kbi-8049");
    replay.id = TeamDefinitionMigrationId::generate();
    let second = m
        .fixture
        .store
        .record_team_definition_migration(&replay)
        .expect("the replay resolves to the original");
    assert_eq!(second.id, first.id, "the same key is the same migration");
}

#[test]
fn an_unreceipted_v79_migration_is_explicitly_unrecoverable_not_not_found() {
    let m = migration_fixture();
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "legacy-unreceipted"))
        .expect("the migration is initially recorded");
    let database = m.fixture.home.path().join("kontor.db");
    let project_id = m.fixture.project_id;
    drop(m.fixture.store);

    // This is the exact row v80 writes for a v79 migration that has no bound
    // command receipt from which the original canonical request can be proved.
    let connection = rusqlite::Connection::open(&database).expect("the database reopens");
    connection
        .execute(
            "DROP TRIGGER team_definition_migration_command_intents_are_immutable",
            [],
        )
        .expect("the migration fixture may expose the legacy classification");
    connection
        .execute(
            "UPDATE team_definition_migration_command_intents
             SET intent_hash = NULL, source = 'legacy_unrecoverable'
             WHERE intent_id = ?1",
            rusqlite::params![recorded.id.to_string()],
        )
        .expect("the unprovable legacy intent is classified");
    drop(connection);

    let restarted = SqliteStore::open(&database).expect("the upgraded store reopens");
    let error = restarted
        .get_team_definition_migration(project_id, recorded.id)
        .expect_err("an unprovable command may not be resumed or mistaken for absence");
    assert!(
        matches!(
            error,
            RepositoryError::Conflict {
                subject: "team definition migration",
                rule: "the pre-v80 migration has no provable exact command intent"
            }
        ),
        "the refusal is an explicit recovery fence: {error}"
    );
}

#[test]
fn an_epic_may_have_only_one_migration_in_flight() {
    let m = migration_fixture();
    m.fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-once"))
        .expect("the first intent is recorded");
    assert!(
        m.fixture
            .store
            .record_team_definition_migration(&new_migration(&m, "migrate-twice"))
            .is_err(),
        "a second in-flight migration would interleave renames with the first"
    );
}

#[test]
fn the_fence_reports_the_in_flight_migration_and_clears_when_it_is_abandoned() {
    let m = migration_fixture();
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-then-abandon"))
        .expect("the intent is recorded");
    assert_eq!(
        m.fixture
            .store
            .get_in_flight_team_definition_migration(
                m.fixture.project_id,
                m.fixture.mini_project_id
            )
            .expect("the read succeeds")
            .expect("a migration fences the epic")
            .id,
        recorded.id
    );

    let failed = m
        .fixture
        .store
        .fail_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            at("2026-09-01T15:00:00Z"),
        )
        .expect("the migration is abandoned");
    assert_eq!(failed.state, TeamDefinitionMigrationState::Failed);
    assert!(
        m.fixture
            .store
            .get_in_flight_team_definition_migration(
                m.fixture.project_id,
                m.fixture.mini_project_id
            )
            .expect("the read succeeds")
            .is_none(),
        "an abandoned migration stops fencing the epic"
    );
    assert_eq!(
        m.fixture
            .store
            .get_mini_project_team_definition(m.fixture.project_id, m.fixture.mini_project_id)
            .expect("the read succeeds")
            .expect("the epic is pinned")
            .definition
            .version,
        m.fixture.definition.version,
        "an abandoned migration leaves the epic on the definition its natives render"
    );
}

#[test]
fn an_observation_whose_native_id_changed_is_refused() {
    let m = migration_fixture();
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-identity"))
        .expect("the intent is recorded");
    assert!(
        m.fixture
            .store
            .observe_team_definition_migration(
                m.fixture.project_id,
                recorded.id,
                &[TeamDefinitionMigrationObservation {
                    subject: TeamDefinitionMigrationSubject::Container {
                        topology_node_id: m.node,
                    },
                    identity: identity("wks_a_different_workspace"),
                    observed: Some(placement("ESW • KBI-8049")),
                    state: TeamDefinitionMigrationTargetState::Renamed,
                    observed_at: at("2026-09-01T15:00:00Z"),
                }],
                at("2026-09-01T15:00:00Z"),
            )
            .is_err(),
        "a readback carrying another native id did not observe this target"
    );
}

#[test]
fn the_pin_moves_only_after_every_target_reads_back_its_desired_title() {
    let m = migration_fixture();
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-readback"))
        .expect("the intent is recorded");

    // A rename that was asked for and not confirmed is recorded as exactly
    // that, and it is not enough to move the pin.
    let applying = m
        .fixture
        .store
        .observe_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            &[TeamDefinitionMigrationObservation {
                subject: TeamDefinitionMigrationSubject::Container {
                    topology_node_id: m.node,
                },
                identity: m.native.clone(),
                observed: None,
                state: TeamDefinitionMigrationTargetState::RenamePending,
                observed_at: at("2026-09-01T15:00:00Z"),
            }],
            at("2026-09-01T15:00:00Z"),
        )
        .expect("the pending observation is recorded");
    assert_eq!(applying.state, TeamDefinitionMigrationState::Applying);
    assert!(
        m.fixture
            .store
            .confirm_team_definition_migration(
                m.fixture.project_id,
                recorded.id,
                at("2026-09-01T15:01:00Z")
            )
            .is_err(),
        "a partial apply never becomes a confirmed pin"
    );
    assert_eq!(
        m.fixture
            .store
            .get_mini_project_team_definition(m.fixture.project_id, m.fixture.mini_project_id)
            .expect("the read succeeds")
            .expect("the epic is pinned")
            .definition
            .version,
        m.fixture.definition.version,
        "the epic still holds the old pin while the migration is in flight"
    );

    // The exact title reads back under the same native id, and only now does
    // the pin move.
    m.fixture
        .store
        .observe_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            &[TeamDefinitionMigrationObservation {
                subject: TeamDefinitionMigrationSubject::Container {
                    topology_node_id: m.node,
                },
                identity: m.native.clone(),
                observed: Some(placement("ESW • KBI-8049")),
                state: TeamDefinitionMigrationTargetState::Renamed,
                observed_at: at("2026-09-01T15:02:00Z"),
            }],
            at("2026-09-01T15:02:00Z"),
        )
        .expect("the confirmed readback is recorded");
    let confirmed = m
        .fixture
        .store
        .confirm_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            at("2026-09-01T15:03:00Z"),
        )
        .expect("every target read back, so the pin moves");
    assert_eq!(confirmed.state, TeamDefinitionMigrationState::Confirmed);
    assert_eq!(
        m.fixture
            .store
            .get_mini_project_team_definition(m.fixture.project_id, m.fixture.mini_project_id)
            .expect("the read succeeds")
            .expect("the epic is pinned")
            .definition
            .version,
        m.second.version,
        "the epic now holds the definition its natives render"
    );
    assert!(
        m.fixture
            .store
            .get_in_flight_team_definition_migration(
                m.fixture.project_id,
                m.fixture.mini_project_id
            )
            .expect("the read succeeds")
            .is_none(),
        "a confirmed migration stops fencing the epic"
    );
}

#[test]
fn a_recorded_migration_and_its_pin_survive_a_restart() {
    let m = migration_fixture();
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-restart"))
        .expect("the intent is recorded");
    let database = m.fixture.home.path().join("kontor.db");
    drop(m.fixture.store);

    let reopened = SqliteStore::open(&database).expect("the store reopens");
    let read = reopened
        .get_team_definition_migration(m.fixture.project_id, recorded.id)
        .expect("the read succeeds")
        .expect("the migration survived");
    assert_eq!(read.state, TeamDefinitionMigrationState::Recorded);
    assert_eq!(read.targets.len(), 1);
    assert_eq!(read.targets[0].identity, m.native);
    assert_eq!(read.targets[0].desired.title, name("ESW • KBI-8049"));
    assert_eq!(
        read.targets[0].state,
        TeamDefinitionMigrationTargetState::Pending
    );
    assert_eq!(
        read.from.expect("a prior pin").version,
        m.fixture.definition.version
    );
}

// ---------------------------------------------------------------------------
// Legacy-compatible consultation topic
// ---------------------------------------------------------------------------

/// Everything one fresh Advisor consultation needs, without inserting it.
fn prepared_consultation(
    f: &Fixture,
    topic: Option<ExternalName>,
    semantic_identity_hash: Option<ContentHash>,
) -> (StoredConsultationRun, NewSessionTopologyNode) {
    let domain = bundled_operational_domain().expect("the bundled domain validates");
    let catalog = domain
        .role_catalogs
        .first()
        .expect("a role catalog")
        .clone();
    f.store
        .publish_role_catalog(&catalog, &default_stamp(), f.created_at)
        .expect("the catalog publishes");

    // The fixture already placed this epic's ESW and ECP; a second project
    // root would exceed the topology's declared cardinality.
    let esw = f.esw;
    let ecp = f.ecp;

    let entry = catalog
        .role(&RoleCode::parse("LSA").expect("a standard role code"))
        .expect("the catalog has the role");
    let caller = SeatBindingId::generate();
    f.store
        .create_seat_binding(&NewSeatBinding {
            id: caller,
            project_id: f.project_id,
            topology_node_id: ecp,
            role_slot_id: RoleSlotId::parse("epic.lsa").expect("a role slot"),
            role: CatalogRoleRef {
                catalog_id: catalog.catalog_id,
                catalog_revision: catalog.version,
                role_code: entry.role_code.clone(),
                standard_title: entry.standard_title.clone(),
                custom_display_name: Some(name("Kontor LSA")),
            },
            task_id: None,
            team_run_id: None,
            attach_deadline: at("2026-09-01T12:10:00Z"),
            parent_seat_binding_id: None,
            created_at: f.created_at,
        })
        .expect("the caller seat is bound");

    // The run's profile revision has to exist: a consultation cites the exact
    // published definition it was frozen against.
    let profile = kontor_core::id::CanonicalDocument::from_serializable(&serde_json::json!({
        "schema_version": 1,
        "seats": ["SA"],
    }))
    .expect("a canonical advisor profile");
    f.store
        .publish_consultation_profile_revision(&StoredConsultationProfileRevision {
            project_id: f.project_id,
            family: ConsultationFamily::Advisor,
            profile_id: ADVISOR_PROFILE.to_owned(),
            version: SpecVersion::FIRST,
            name: name("Independent advisor"),
            definition: profile.json().to_owned(),
            definition_hash: profile.hash().clone(),
            published_at: f.created_at,
        })
        .expect("the advisor profile publishes");

    let question = kontor_core::id::BoundedText::parse(
        "Should the connector alias cleanup block the naming migration?",
    )
    .expect("a bounded question");
    let context = serde_json::json!({ "schema_version": 1 });
    let context_hash = kontor_core::id::CanonicalDocument::from_serializable(&context)
        .expect("canonical context")
        .hash()
        .clone();
    let asw = TopologyNodeId::generate();
    let run = StoredConsultationRun {
        id: ConsultationRunId::Advisor(AdvisorRunId::generate()),
        project_id: f.project_id,
        mini_project_id: f.mini_project_id,
        topic,
        profile_id: ADVISOR_PROFILE.to_owned(),
        profile_version: SpecVersion::FIRST,
        definition_hash: profile.hash().clone(),
        semantic_identity_hash,
        subject: Some(ConsultationSubject::Epic),
        question_hash: ContentHash::of(question.as_str().as_bytes()),
        question,
        context,
        context_hash,
        caller_seat_binding_id: caller,
        topology_node_id: asw,
        invoke_key: IdempotencyKey::parse("invoke-advisor-1").expect("a key"),
        invoke_intent_hash: ContentHash::of(b"invoke-intent"),
        state: ConsultationRunState::Materializing,
        round: 1,
        result: None,
        result_hash: None,
        revision: AggregateRevision::INITIAL,
        created_at: f.created_at,
        updated_at: f.created_at,
        settled_at: None,
    };
    let node = NewSessionTopologyNode {
        id: asw,
        project_id: f.project_id,
        mini_project_id: Some(f.mini_project_id),
        topology: f.topology.clone(),
        kind: TopologyKindKey::parse("ASW").expect("the advisor kind"),
        parent_id: Some(esw),
        task_id: None,
        created_at: f.created_at,
    };
    (run, node)
}

/// Create one Advisor consultation, with or without an authoritative topic.
fn consultation_with_topic(
    f: &Fixture,
    topic: Option<ExternalName>,
    semantic_identity_hash: Option<ContentHash>,
) -> StoredConsultationRun {
    let (run, node) = prepared_consultation(f, topic, semantic_identity_hash);
    f.store
        .create_consultation_run(&run, &node, &[])
        .expect("the consultation is frozen");
    run
}

#[test]
fn a_consultation_topic_round_trips_and_is_reachable_from_its_topology_node() {
    let f = fixture();
    let run = consultation_with_topic(&f, Some(name("Jira recovery")), None);

    let by_node = f
        .store
        .get_consultation_run_by_topology_node(f.project_id, run.topology_node_id)
        .expect("the read succeeds")
        .expect("the ASW node resolves to its consultation");
    assert_eq!(by_node.id, run.id);
    assert_eq!(
        by_node.topic.as_ref().map(ExternalName::as_str),
        Some("Jira recovery"),
        "the topic the ASW name renders comes back exactly"
    );
}

#[test]
fn a_fresh_invocation_key_cannot_freeze_the_same_semantic_consultation_twice() {
    let f = fixture();
    let identity = ContentHash::of(b"one server-derived consultation identity");
    let first = consultation_with_topic(
        &f,
        Some(name("Operational completion")),
        Some(identity.clone()),
    );

    let mut duplicate = first.clone();
    duplicate.id = ConsultationRunId::Advisor(AdvisorRunId::generate());
    duplicate.topology_node_id = TopologyNodeId::generate();
    duplicate.invoke_key = IdempotencyKey::parse("a-different-caller-retry-key").expect("a key");
    duplicate.invoke_intent_hash = ContentHash::of(b"a second invocation intent");

    let error = f
        .store
        .create_consultation_run(
            &duplicate,
            &NewSessionTopologyNode {
                id: duplicate.topology_node_id,
                project_id: f.project_id,
                mini_project_id: Some(f.mini_project_id),
                topology: f.topology.clone(),
                kind: TopologyKindKey::parse("ASW").expect("the advisor kind"),
                parent_id: Some(f.esw),
                task_id: None,
                created_at: f.created_at,
            },
            &[],
        )
        .expect_err("the semantic identity is the uniqueness boundary");
    assert!(
        error.to_string().contains("consultation semantic identity"),
        "the conflict names the duplicate identity: {error}"
    );
    match &error {
        RepositoryError::DuplicateConsultation { family, run_id } => {
            assert_eq!(*family, ConsultationFamily::Advisor);
            assert_eq!(
                *run_id, first.id,
                "the sequential duplicate already names the surviving run"
            );
        }
        other => panic!("the sequential duplicate must be the typed refusal: {other}"),
    }
    assert_eq!(
        f.store
            .get_consultation_run_by_semantic_identity(f.project_id, &identity)
            .expect("the identity lookup succeeds")
            .expect("the first run remains")
            .id,
        first.id
    );
}

/// Two real writers, one identity: the unique index still decides, and the
/// loser receives the same typed refusal the sequential pre-check produces,
/// naming the surviving run, with no row or node left by its own transaction.
#[test]
fn concurrent_semantic_identity_losers_get_the_typed_duplicate_naming_the_survivor() {
    let f = fixture();
    let database = f.home.path().join("kontor.db");
    let (base_run, base_node) =
        prepared_consultation(&f, Some(name("Concurrent completion")), None);
    // The run's own family must have a published revision it can cite.
    let committee_profile = CanonicalDocument::from_serializable(&serde_json::json!({
        "schema_version": 1,
        "slots": [],
    }))
    .expect("a canonical committee profile");
    f.store
        .publish_consultation_profile_revision(&StoredConsultationProfileRevision {
            project_id: f.project_id,
            family: ConsultationFamily::Committee,
            profile_id: "01991c00-0000-7000-8000-00000000008c".to_owned(),
            version: SpecVersion::FIRST,
            name: name("Concurrent committee"),
            definition: committee_profile.json().to_owned(),
            definition_hash: committee_profile.hash().clone(),
            published_at: f.created_at,
        })
        .expect("the committee profile publishes");
    for (family, seed) in [
        (
            ConsultationFamily::Advisor,
            b"concurrent advisor identity".as_slice(),
        ),
        (
            ConsultationFamily::Committee,
            b"concurrent committee identity".as_slice(),
        ),
    ] {
        let identity = ContentHash::of(seed);
        let barrier = Arc::new(Barrier::new(2));
        let mut writers = Vec::new();
        for suffix in ["a", "b"] {
            let key = format!("concurrent-{family}-{suffix}");
            let node_id = TopologyNodeId::generate();
            let mut run = base_run.clone();
            run.id = match family {
                ConsultationFamily::Advisor => ConsultationRunId::Advisor(AdvisorRunId::generate()),
                ConsultationFamily::Committee => {
                    run.profile_id = "01991c00-0000-7000-8000-00000000008c".to_owned();
                    run.definition_hash = committee_profile.hash().clone();
                    ConsultationRunId::Committee(CommitteeRunId::generate())
                }
                ConsultationFamily::PlanningPair => {
                    unreachable!(
                        "this fixture covers the released Advisor and Committee duplicate route"
                    )
                }
            };
            run.semantic_identity_hash = Some(identity.clone());
            run.topology_node_id = node_id;
            run.invoke_key = IdempotencyKey::parse(&key).expect("a key");
            run.invoke_intent_hash = ContentHash::of(key.as_bytes());
            let mut node = base_node.clone();
            node.id = node_id;
            let barrier = Arc::clone(&barrier);
            let database = database.clone();
            writers.push(std::thread::spawn(move || {
                let store = SqliteStore::open(&database).expect("a concurrent store");
                barrier.wait();
                let outcome = store.create_consultation_run(&run, &node, &[]);
                (node_id, outcome)
            }));
        }
        let results: Vec<_> = writers
            .into_iter()
            .map(|writer| writer.join().expect("the writer completes"))
            .collect();
        assert_eq!(
            results
                .iter()
                .filter(|(_, outcome)| outcome.is_ok())
                .count(),
            1,
            "exactly one writer may freeze {family}: {results:?}"
        );
        let survivor = f
            .store
            .get_consultation_run_by_semantic_identity(f.project_id, &identity)
            .expect("the identity lookup succeeds")
            .expect("the surviving run remains");
        let (loser_node, loser) = results
            .iter()
            .find(|(_, outcome)| outcome.is_err())
            .expect("one writer must lose");
        let loser = loser
            .as_ref()
            .expect_err("the losing writer's transaction is refused");
        match loser {
            RepositoryError::DuplicateConsultation {
                family: found,
                run_id,
            } => {
                assert_eq!(*found, family);
                assert_eq!(
                    *run_id, survivor.id,
                    "the transactional refusal must name the surviving run"
                );
            }
            other => panic!("the concurrent loser must get the typed duplicate: {other}"),
        }
        assert!(
            f.store
                .get_topology_node(f.project_id, *loser_node)
                .expect("the topology read succeeds")
                .is_none(),
            "the losing transaction must roll back its own node"
        );
        assert_eq!(
            f.store
                .list_consultation_runs(f.project_id, f.mini_project_id, family)
                .expect("the runs read succeeds")
                .len(),
            1,
            "the losing writer must leave no run row"
        );
    }
}

#[test]
fn a_legacy_topic_correction_preserves_the_run_and_replays_one_authority() {
    let f = fixture();
    let run = consultation_with_topic(&f, Some(name("ASMA-8111 operational completion")), None);
    let result = serde_json::json!({
        "schema_version": 1,
        "verdict": "compliant",
    });
    let result_hash = CanonicalDocument::from_serializable(&result)
        .expect("the settled result canonicalizes")
        .hash()
        .clone();
    let settled = f
        .store
        .advance_consultation_run(
            f.project_id,
            run.id,
            AggregateRevision::INITIAL,
            ConsultationRunState::Settled,
            Some((&result, &result_hash)),
            at("2026-09-01T12:01:00Z"),
        )
        .expect("the legacy consultation settles before its title is corrected");
    assert_eq!(settled.revision.get(), 2);
    let identity = ContentHash::of(b"corrected semantic consultation identity");
    let key = IdempotencyKey::parse("correct-legacy-consultation-topic").expect("a key");
    let intent = CanonicalDocument::from_serializable(&serde_json::json!({
        "schema_version": 1,
        "operation": "correct_consultation_topic",
        "project_id": f.project_id.to_string(),
        "epic_id": f.mini_project_id.to_string(),
        "committee_run_id": run.id.as_text(),
        "expected_run_revision": settled.revision.get(),
        "expected_prior_topic": "ASMA-8111 operational completion",
        "corrected_topic": "operational completion",
        "reason": "Remove the redundant confirmed Jira key",
        "preview_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    }))
    .expect("a canonical intent");
    let envelope = ReceiptEnvelope::new(
        f.store.realm_id(),
        NewLocalCommand {
            project_id: f.project_id,
            receipt_id: CommandReceiptId::generate(),
            idempotency_key: key,
            kind: CommandKind::ReconcileNativeNames,
            target: AggregateRef::MiniProject {
                mini_project_id: f.mini_project_id,
            },
            target_revision: AggregateRevision::INITIAL,
            intent,
            created_at: f.created_at,
        },
    );
    let correction = LegacyConsultationTopicCorrection {
        project_id: f.project_id,
        run_id: run.id,
        mini_project_id: f.mini_project_id,
        expected_run_revision: settled.revision,
        expected_prior_topic: name("ASMA-8111 operational completion"),
        corrected_topic: name("operational completion"),
        semantic_identity_hash: identity.clone(),
        reason: name("Remove the redundant confirmed Jira key"),
        corrected_at: f.created_at,
    };
    let (corrected, receipt, applied) = f
        .store
        .correct_legacy_consultation_topic_with_intent(
            &correction,
            AggregateRevision::INITIAL,
            &envelope,
        )
        .expect("the correction commits");
    assert_eq!(applied, kontor_store::Applied::Created);
    assert_eq!(corrected.id, run.id);
    assert_eq!(
        corrected.topic.as_ref().map(ExternalName::as_str),
        Some("operational completion")
    );
    assert_eq!(corrected.semantic_identity_hash, Some(identity));
    assert_eq!(corrected.revision.get(), 3);
    assert_eq!(corrected.state, ConsultationRunState::Settled);
    assert_eq!(corrected.result, settled.result);
    assert_eq!(corrected.result_hash, settled.result_hash);
    assert_eq!(corrected.settled_at, settled.settled_at);

    let rewritten_result = serde_json::json!({
        "schema_version": 1,
        "verdict": "non_compliant",
    });
    let rewritten_hash = CanonicalDocument::from_serializable(&rewritten_result)
        .expect("the attempted replacement result canonicalizes")
        .hash()
        .clone();
    let rewrite_error = f
        .store
        .advance_consultation_run(
            f.project_id,
            run.id,
            corrected.revision,
            ConsultationRunState::Settled,
            Some((&rewritten_result, &rewritten_hash)),
            at("2026-09-01T12:02:00Z"),
        )
        .expect_err("the correction exception cannot rewrite settled evidence");
    assert!(
        matches!(
            rewrite_error,
            RepositoryError::Conflict {
                subject: "storage",
                rule: "a uniqueness, check or immutability constraint refused the write",
            }
        ),
        "the settled-evidence guard returned an unexpected refusal: {rewrite_error}"
    );

    let (replayed, replayed_receipt, replayed_applied) = f
        .store
        .correct_legacy_consultation_topic_with_intent(
            &correction,
            AggregateRevision::INITIAL,
            &envelope,
        )
        .expect("the exact command replays");
    assert_eq!(replayed.id, run.id);
    assert_eq!(replayed_receipt.id, receipt.id);
    assert_eq!(replayed_applied, kontor_store::Applied::Unchanged);

    // Schema v94 added the durable consultation subject and had to recreate
    // this trigger to freeze it. Recreating it from any body older than v92
    // would silently withdraw the settled-correction exception above, so the
    // correction is asserted to leave the subject exactly as it was rather
    // than merely to succeed.
    assert_eq!(corrected.subject, run.subject);
    assert_eq!(replayed.subject, run.subject);
}

/// The v94 subject is frozen by the same trigger that admits the v92 settled
/// topic correction, and neither rule weakens the other.
#[test]
fn the_settled_topic_correction_may_not_also_move_the_subject() {
    let f = fixture();
    let run = consultation_with_topic(&f, Some(name("ASMA-8111 operational completion")), None);

    // The correction path is the one write allowed to touch a settled run.
    // It may move the topic and the server-derived identity beside it; it may
    // not smuggle a new subject through on the same statement, and neither may
    // any other write.
    let connection =
        rusqlite::Connection::open(f.home.path().join("kontor.db")).expect("the database reopens");

    // The topic alone still moves, so the added predicates do not over-block
    // the correction the v92 rule exists to allow.
    connection
        .execute(
            "UPDATE consultation_runs SET topic = 'operational completion' WHERE run_id = ?1",
            rusqlite::params![run.id.as_text()],
        )
        .expect("a topic-only correction is still admitted");

    // Carrying a changed subject on the same statement is refused. Writing the
    // subject it already holds is not a change and is deliberately not tested
    // as one.
    let moved = connection.execute(
        "UPDATE consultation_runs
            SET topic = 'operational completion', subject_kind = NULL, subject_task_id = NULL
          WHERE run_id = ?1",
        rusqlite::params![run.id.as_text()],
    );
    assert!(
        moved.is_err(),
        "a correction must not withdraw the run's recorded subject",
    );

    // And the run still holds the subject it was invoked with.
    assert_eq!(
        f.store
            .get_consultation_run(f.project_id, run.id)
            .expect("the run reads")
            .expect("the run exists")
            .subject,
        run.subject,
    );
}

#[test]
fn a_legacy_consultation_without_a_topic_stays_readable_and_renders_nothing() {
    let f = fixture();
    let run = consultation_with_topic(&f, None, None);

    let read = f
        .store
        .get_consultation_run(f.project_id, run.id)
        .expect("the read succeeds")
        .expect("the legacy row is still readable");
    assert!(
        read.topic.is_none(),
        "a consultation recorded before topics has none, and none is inferred \
         from its question"
    );

    // Fail-closed: the ASW template cannot be rendered for this consultation.
    // Nothing substitutes the question, profile id or node UUID for the topic.
    let asw = f
        .definition
        .container(&TopologyKindKey::parse("ASW").expect("the advisor kind"))
        .expect("the definition configures ASW");
    assert!(
        asw.name_template
            .render(
                &f.definition.separator,
                &NativeNameValues::new()
                    .with_prefix("ASW")
                    .with_scope_item_code("KBI-8049"),
            )
            .is_err(),
        "an unmapped legacy consultation refuses to render before any mutation"
    );
}

// ---------------------------------------------------------------------------
// A node is not one native object
// ---------------------------------------------------------------------------

#[test]
fn several_seats_on_one_node_are_distinct_targets_that_survive_preview_and_confirmation() {
    let m = migration_fixture();
    // One ECP node carrying its own container and two control seats. Keying a
    // migration by the node would have collapsed all three into one row and
    // silently dropped two of them from the migration.
    let ecp = m.fixture.ecp;
    let container = TeamDefinitionMigrationSubject::Container {
        topology_node_id: ecp,
    };
    let lsa_seat = SeatBindingId::generate();
    let lsa = TeamDefinitionMigrationSubject::Seat {
        topology_node_id: ecp,
        seat_binding_id: lsa_seat,
    };
    let tpm_seat = SeatBindingId::generate();
    let tpm = TeamDefinitionMigrationSubject::Seat {
        topology_node_id: ecp,
        seat_binding_id: tpm_seat,
    };
    let subjects = [container, lsa, tpm];
    let identities = [
        identity("wks_ecp_container"),
        identity("agent_ecp_lsa"),
        identity("agent_ecp_tpm"),
    ];
    let desired = [
        placement("ECP • KBI-8049"),
        seat_placement("LSA", "wks_ecp_container"),
        seat_placement("TPM", "wks_ecp_container"),
    ];
    bind_container(
        &m.fixture,
        ecp,
        &identities[0],
        ObservedContainerKind::Workspace,
    );
    bind_hosted_seats(
        &m.fixture,
        ecp,
        &[
            (lsa_seat, "lsa", "LSA", identities[1].clone()),
            (tpm_seat, "tpm", "TPM", identities[2].clone()),
        ],
    );

    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&NewTeamDefinitionMigration {
            id: TeamDefinitionMigrationId::generate(),
            project_id: m.fixture.project_id,
            mini_project_id: m.fixture.mini_project_id,
            idempotency_key: IdempotencyKey::parse("migrate-ecp-and-its-seats").expect("a key"),
            from: Some(snapshot(&m.fixture.definition)),
            to: snapshot(&m.second),
            targets: subjects
                .iter()
                .zip(identities.iter())
                .zip(desired.iter())
                .map(
                    |((subject, identity), placement)| NewTeamDefinitionMigrationTarget {
                        subject: *subject,
                        identity: identity.clone(),
                        desired: placement.clone(),
                    },
                )
                .collect(),
            command_intent_hash: ContentHash::of(b"command-intent"),
            recorded_at: at("2026-09-01T14:00:00Z"),
        })
        .expect("all three targets are recorded");
    assert_eq!(
        recorded.targets.len(),
        3,
        "the container and both seats each persist as their own target"
    );
    for (subject, identity) in subjects.iter().zip(identities.iter()) {
        let target = recorded
            .targets
            .iter()
            .find(|target| &target.subject == subject)
            .expect("the subject persisted");
        assert_eq!(&target.identity, identity);
    }

    // Confirming needs every one of them, each under its own unchanged identity.
    m.fixture
        .store
        .observe_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            &[TeamDefinitionMigrationObservation {
                subject: container,
                identity: identities[0].clone(),
                observed: Some(desired[0].clone()),
                state: TeamDefinitionMigrationTargetState::Renamed,
                observed_at: at("2026-09-01T15:00:00Z"),
            }],
            at("2026-09-01T15:00:00Z"),
        )
        .expect("the container reads back");
    assert!(
        m.fixture
            .store
            .confirm_team_definition_migration(
                m.fixture.project_id,
                recorded.id,
                at("2026-09-01T15:01:00Z")
            )
            .is_err(),
        "the seats are still pending, so the pin does not move"
    );

    for index in 1..3 {
        m.fixture
            .store
            .observe_team_definition_migration(
                m.fixture.project_id,
                recorded.id,
                &[TeamDefinitionMigrationObservation {
                    subject: subjects[index],
                    identity: identities[index].clone(),
                    observed: Some(desired[index].clone()),
                    state: TeamDefinitionMigrationTargetState::Renamed,
                    observed_at: at("2026-09-01T15:02:00Z"),
                }],
                at("2026-09-01T15:02:00Z"),
            )
            .expect("each seat reads back on its own");
    }
    let confirmed = m
        .fixture
        .store
        .confirm_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            at("2026-09-01T15:03:00Z"),
        )
        .expect("every container and seat read back, so the pin moves");
    assert_eq!(confirmed.state, TeamDefinitionMigrationState::Confirmed);
    for (subject, identity) in subjects.iter().zip(identities.iter()) {
        let target = confirmed
            .targets
            .iter()
            .find(|target| &target.subject == subject)
            .expect("the subject survived confirmation");
        assert_eq!(
            target.state,
            TeamDefinitionMigrationTargetState::Renamed,
            "each seat is confirmed in its own right"
        );
        assert_eq!(
            &target.identity, identity,
            "identity is unchanged from preview through confirmation"
        );
    }
    assert_eq!(
        m.fixture
            .store
            .get_mini_project_team_definition(m.fixture.project_id, m.fixture.mini_project_id)
            .expect("the read succeeds")
            .expect("the epic is pinned")
            .definition
            .version,
        m.second.version
    );
}

#[test]
fn a_seat_target_and_its_container_do_not_share_a_key() {
    let node = TopologyNodeId::generate();
    let seat = SeatBindingId::generate();
    let container = TeamDefinitionMigrationSubject::Container {
        topology_node_id: node,
    };
    let seated = TeamDefinitionMigrationSubject::Seat {
        topology_node_id: node,
        seat_binding_id: seat,
    };
    assert_ne!(container.target_key(), seated.target_key());
    assert_eq!(container.topology_node_id(), seated.topology_node_id());
    assert_eq!(container.seat_binding_id(), None);
    assert_eq!(seated.seat_binding_id(), Some(seat));
}

#[test]
fn all_three_target_kinds_persist_and_confirm_under_their_own_identities() {
    let m = migration_fixture();
    // A native root, a workspace container and a seat. A seat is not a
    // workspace: recording it as one would put a false statement into the
    // evidence the retitle is supposed to prove.
    let root = TeamDefinitionMigrationSubject::Container {
        topology_node_id: m.node,
    };
    let workspace = TeamDefinitionMigrationSubject::Container {
        topology_node_id: m.fixture.ecp,
    };
    let seat_binding = SeatBindingId::generate();
    let seat = TeamDefinitionMigrationSubject::Seat {
        topology_node_id: m.fixture.ecp,
        seat_binding_id: seat_binding,
    };
    let subjects = [root, workspace, seat];
    let identities = [
        identity("wks_root"),
        identity("wks_ecp_container"),
        identity("agent_ecp_lsa"),
    ];
    let desired = [
        root_placement("ESW • KBI-8049"),
        placement("ECP • KBI-8049"),
        seat_placement("LSA", "wks_ecp_container"),
    ];
    bind_container(
        &m.fixture,
        m.node,
        &identities[0],
        ObservedContainerKind::Project,
    );
    bind_container(
        &m.fixture,
        m.fixture.ecp,
        &identities[1],
        ObservedContainerKind::Workspace,
    );
    bind_hosted_seats(
        &m.fixture,
        m.fixture.ecp,
        &[(seat_binding, "lsa", "LSA", identities[2].clone())],
    );

    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&NewTeamDefinitionMigration {
            id: TeamDefinitionMigrationId::generate(),
            project_id: m.fixture.project_id,
            mini_project_id: m.fixture.mini_project_id,
            idempotency_key: IdempotencyKey::parse("migrate-every-kind").expect("a key"),
            from: Some(snapshot(&m.fixture.definition)),
            to: snapshot(&m.second),
            targets: subjects
                .iter()
                .zip(identities.iter())
                .zip(desired.iter())
                .map(
                    |((subject, identity), placement)| NewTeamDefinitionMigrationTarget {
                        subject: *subject,
                        identity: identity.clone(),
                        desired: placement.clone(),
                    },
                )
                .collect(),
            command_intent_hash: ContentHash::of(b"command-intent"),
            recorded_at: at("2026-09-01T14:00:00Z"),
        })
        .expect("a root, a workspace and a seat are all recordable targets");

    for (index, subject) in subjects.iter().enumerate() {
        let target = recorded
            .targets
            .iter()
            .find(|target| &target.subject == subject)
            .expect("the subject persisted");
        assert_eq!(
            target.desired.kind, desired[index].kind,
            "each target keeps the kind it actually is"
        );
    }
    let seat_target = recorded
        .targets
        .iter()
        .find(|target| target.subject == seat)
        .expect("the seat persisted");
    assert_eq!(
        seat_target.desired.kind,
        MigrationObjectKind::Seat,
        "a seat is a seat, not a workspace"
    );
    assert_eq!(
        seat_target.desired.parent_native_id,
        Some(ExternalId::parse("wks_ecp_container").expect("a native id")),
        "a seat readback proves the container it sits in"
    );
    assert!(
        seat_target.desired.canonical_cwd.is_none(),
        "a seat need not own a working directory"
    );

    for (index, subject) in subjects.iter().enumerate() {
        m.fixture
            .store
            .observe_team_definition_migration(
                m.fixture.project_id,
                recorded.id,
                &[TeamDefinitionMigrationObservation {
                    subject: *subject,
                    identity: identities[index].clone(),
                    observed: Some(desired[index].clone()),
                    state: TeamDefinitionMigrationTargetState::Renamed,
                    observed_at: at("2026-09-01T15:00:00Z"),
                }],
                at("2026-09-01T15:00:00Z"),
            )
            .expect("each kind reads back under its own identity");
    }
    let confirmed = m
        .fixture
        .store
        .confirm_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            at("2026-09-01T15:03:00Z"),
        )
        .expect("all three kinds confirmed, so the pin moves");
    assert_eq!(confirmed.state, TeamDefinitionMigrationState::Confirmed);
}

#[test]
fn a_placement_must_describe_the_subject_it_is_recorded_against() {
    let m = migration_fixture();
    // A seat recorded as a container, and a container recorded as a seat, both
    // make the readback prove something other than what was asked.
    let mismatched = [
        (
            TeamDefinitionMigrationSubject::Seat {
                topology_node_id: m.fixture.ecp,
                seat_binding_id: SeatBindingId::generate(),
            },
            placement("LSA"),
        ),
        (
            TeamDefinitionMigrationSubject::Container {
                topology_node_id: m.fixture.ecp,
            },
            seat_placement("ECP • KBI-8049", "wks_root"),
        ),
    ];
    for (index, (subject, desired)) in mismatched.into_iter().enumerate() {
        assert!(
            m.fixture
                .store
                .record_team_definition_migration(&NewTeamDefinitionMigration {
                    id: TeamDefinitionMigrationId::generate(),
                    project_id: m.fixture.project_id,
                    mini_project_id: m.fixture.mini_project_id,
                    idempotency_key: IdempotencyKey::parse(&format!("mismatch-{index}"))
                        .expect("a key"),
                    from: Some(snapshot(&m.fixture.definition)),
                    to: snapshot(&m.second),
                    targets: vec![NewTeamDefinitionMigrationTarget {
                        subject,
                        identity: identity("wks_mismatch"),
                        desired,
                    }],
                    command_intent_hash: ContentHash::of(b"command-intent"),
                    recorded_at: at("2026-09-01T14:00:00Z"),
                })
                .is_err(),
            "the object kind must describe the subject it is about"
        );
    }
}

// ---------------------------------------------------------------------------
// Operator-supplied legacy topics
// ---------------------------------------------------------------------------

/// A fixture with one topicless consultation and one in-flight migration.
fn legacy_topic_fixture() -> (Migration, TopologyNodeId, TeamDefinitionMigrationId) {
    let m = migration_fixture();
    let run = consultation_with_topic(&m.fixture, None, None);
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-legacy-topics"))
        .expect("the intent is recorded");
    (m, run.topology_node_id, recorded.id)
}

#[test]
fn an_operator_supplied_topic_is_written_once_with_its_migration_provenance() {
    let (m, node, intent) = legacy_topic_fixture();
    let updated = m
        .fixture
        .store
        .supply_legacy_consultation_topic(
            m.fixture.project_id,
            node,
            intent,
            &name("Jira recovery"),
            at("2026-09-01T14:30:00Z"),
        )
        .expect("the operator's topic is accepted for a consultation that had none");
    assert_eq!(
        updated.topic.as_ref().map(ExternalName::as_str),
        Some("Jira recovery")
    );

    // Same value again is the replay of a migration step, not a new decision.
    let replayed = m
        .fixture
        .store
        .supply_legacy_consultation_topic(
            m.fixture.project_id,
            node,
            intent,
            &name("Jira recovery"),
            at("2026-09-01T14:31:00Z"),
        )
        .expect("supplying the same topic again is idempotent");
    assert_eq!(replayed.topic, updated.topic);

    // A different value is a conflict: the first has already been rendered
    // into a native title and treated as authoritative.
    assert!(
        m.fixture
            .store
            .supply_legacy_consultation_topic(
                m.fixture.project_id,
                node,
                intent,
                &name("Naming contract"),
                at("2026-09-01T14:32:00Z"),
            )
            .is_err(),
        "a consultation does not quietly change the topic its name was built from"
    );
}

#[test]
fn a_topic_cannot_be_supplied_across_a_project_boundary() {
    let (m, node, _) = legacy_topic_fixture();
    let other = fixture();
    other
        .store
        .publish_team_definition(other.project_id, &other.definition, other.created_at)
        .expect("the other project publishes its own definition");
    let second = next_revision(&other.definition, 2);
    other
        .store
        .publish_team_definition(other.project_id, &second, other.created_at)
        .expect("v2 publishes");
    other
        .store
        .pin_mini_project_team_definition(&MiniProjectTeamDefinitionSnapshot {
            operational_domain_bundle_hash: None,
            project_id: other.project_id,
            mini_project_id: other.mini_project_id,
            definition: snapshot(&other.definition),
            pinned_at: other.created_at,
        })
        .expect("the other epic freezes v1");
    let foreign_native = identity("wks_other_root");
    bind_container(
        &other,
        other.esw,
        &foreign_native,
        ObservedContainerKind::Workspace,
    );
    let foreign_intent = other
        .store
        .record_team_definition_migration(&NewTeamDefinitionMigration {
            id: TeamDefinitionMigrationId::generate(),
            project_id: other.project_id,
            mini_project_id: other.mini_project_id,
            idempotency_key: IdempotencyKey::parse("foreign-migration").expect("a key"),
            from: Some(snapshot(&other.definition)),
            to: snapshot(&second),
            targets: vec![NewTeamDefinitionMigrationTarget {
                subject: TeamDefinitionMigrationSubject::Container {
                    topology_node_id: other.esw,
                },
                identity: foreign_native,
                desired: placement("ESW • KBI-9001"),
            }],
            command_intent_hash: ContentHash::of(b"command-intent"),
            recorded_at: other.created_at,
        })
        .expect("the other project records its own intent");

    // The other project's store cannot reach this project's consultation, even
    // knowing its node id.
    assert!(
        other
            .store
            .supply_legacy_consultation_topic(
                other.project_id,
                node,
                foreign_intent.id,
                &name("Jira recovery"),
                at("2026-09-01T14:30:00Z"),
            )
            .is_err(),
        "a node id from another project must not resolve a consultation"
    );

    // And this project's consultation cannot cite another project's migration.
    assert!(
        m.fixture
            .store
            .supply_legacy_consultation_topic(
                m.fixture.project_id,
                node,
                foreign_intent.id,
                &name("Jira recovery"),
                at("2026-09-01T14:30:00Z"),
            )
            .is_err(),
        "provenance must name a migration of this project"
    );
}

#[test]
fn a_settled_migration_can_no_longer_supply_a_topic() {
    let (m, node, intent) = legacy_topic_fixture();
    m.fixture
        .store
        .fail_team_definition_migration(m.fixture.project_id, intent, at("2026-09-01T14:40:00Z"))
        .expect("an untouched migration may still be abandoned");
    assert!(
        m.fixture
            .store
            .supply_legacy_consultation_topic(
                m.fixture.project_id,
                node,
                intent,
                &name("Jira recovery"),
                at("2026-09-01T14:41:00Z"),
            )
            .is_err(),
        "a topic is supplied before the new pin becomes current, not after the \
         migration has settled"
    );
}

// ---------------------------------------------------------------------------
// The audited negatives
// ---------------------------------------------------------------------------

#[test]
fn publication_composes_against_the_exact_topology_bytes_and_rules() {
    let f = fixture();
    // A forged topology hash: locally valid, but not these bytes.
    let mut forged = f.definition.clone();
    forged.topology.canonical_hash = ContentHash::of(b"not the published topology");
    assert!(
        f.store
            .publish_team_definition(f.project_id, &forged, f.created_at)
            .is_err(),
        "a definition may not cite topology bytes that were never published"
    );

    // A capability policy the topology validator does not permit.
    let mut escalated = f.definition.clone();
    escalated.containers[0].read_only = !escalated.containers[0].read_only;
    assert!(
        f.store
            .publish_team_definition(f.project_id, &escalated, f.created_at)
            .is_err(),
        "publication must refuse a policy the topology does not legalize"
    );

    // The unmodified definition still publishes, so the refusals above are
    // about the mutations rather than about the fixture.
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("the bundled definition composes against its validator");
}

#[test]
fn a_success_state_cannot_be_claimed_without_the_exact_desired_placement() {
    let m = migration_fixture();
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-readback-proof"))
        .expect("the intent is recorded");
    let subject = TeamDefinitionMigrationSubject::Container {
        topology_node_id: m.node,
    };
    let mut wrong_title = placement("ESW • KBI-8049");
    wrong_title.title = name("ESW • WRONG");

    for (observed, why) in [
        (None, "a success state with no readback at all"),
        (
            Some(wrong_title),
            "a success state carrying a different title",
        ),
    ] {
        assert!(
            m.fixture
                .store
                .observe_team_definition_migration(
                    m.fixture.project_id,
                    recorded.id,
                    &[TeamDefinitionMigrationObservation {
                        subject,
                        identity: m.native.clone(),
                        observed,
                        state: TeamDefinitionMigrationTargetState::Renamed,
                        observed_at: at("2026-09-01T15:00:00Z"),
                    }],
                    at("2026-09-01T15:00:00Z"),
                )
                .is_err(),
            "{why} must not be recorded as success"
        );
    }
}

#[test]
fn a_migration_cannot_enumerate_a_node_of_another_project_or_epic() {
    let m = migration_fixture();
    let other = fixture();
    assert!(
        m.fixture
            .store
            .record_team_definition_migration(&NewTeamDefinitionMigration {
                id: TeamDefinitionMigrationId::generate(),
                project_id: m.fixture.project_id,
                mini_project_id: m.fixture.mini_project_id,
                idempotency_key: IdempotencyKey::parse("migrate-foreign-node").expect("a key"),
                from: Some(snapshot(&m.fixture.definition)),
                to: snapshot(&m.second),
                targets: vec![NewTeamDefinitionMigrationTarget {
                    // A node that exists, but belongs to another project.
                    subject: TeamDefinitionMigrationSubject::Container {
                        topology_node_id: other.esw,
                    },
                    identity: identity("wks_foreign"),
                    desired: placement("ESW • KBI-8049"),
                }],
                command_intent_hash: ContentHash::of(b"command-intent"),
                recorded_at: at("2026-09-01T14:00:00Z"),
            })
            .is_err(),
        "a migration must not retitle another project's natives"
    );
}

#[test]
fn a_migration_with_runtime_effects_stays_resumable_instead_of_going_terminal() {
    let m = migration_fixture();
    let recorded = m
        .fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-no-terminal-failure"))
        .expect("the intent is recorded");
    m.fixture
        .store
        .observe_team_definition_migration(
            m.fixture.project_id,
            recorded.id,
            &[TeamDefinitionMigrationObservation {
                subject: TeamDefinitionMigrationSubject::Container {
                    topology_node_id: m.node,
                },
                identity: m.native.clone(),
                observed: None,
                state: TeamDefinitionMigrationTargetState::RenamePending,
                observed_at: at("2026-09-01T15:00:00Z"),
            }],
            at("2026-09-01T15:00:00Z"),
        )
        .expect("one target has been asked to rename");
    assert!(
        m.fixture
            .store
            .fail_team_definition_migration(
                m.fixture.project_id,
                recorded.id,
                at("2026-09-01T15:01:00Z")
            )
            .is_err(),
        "abandoning after a runtime effect would drop the fence while part of \
         the runtime already renders the new titles"
    );
    assert!(
        m.fixture
            .store
            .get_in_flight_team_definition_migration(
                m.fixture.project_id,
                m.fixture.mini_project_id
            )
            .expect("the read succeeds")
            .is_some(),
        "the epic stays fenced until the migration is resolved coherently"
    );
}

#[test]
fn one_key_cannot_stand_for_two_different_migrations() {
    let m = migration_fixture();
    m.fixture
        .store
        .record_team_definition_migration(&new_migration(&m, "migrate-fingerprint"))
        .expect("the intent is recorded");
    let mut different = new_migration(&m, "migrate-fingerprint");
    different.id = TeamDefinitionMigrationId::generate();
    different.targets[0].desired.title = name("ESW • SOMETHING ELSE");
    assert!(
        m.fixture
            .store
            .record_team_definition_migration(&different)
            .is_err(),
        "a key reused for a different request is a conflict, not a replay"
    );
}

#[test]
fn a_stale_selection_preview_cannot_overwrite_a_newer_choice() {
    let f = fixture();
    f.store
        .publish_team_definition(f.project_id, &f.definition, f.created_at)
        .expect("v1 publishes");
    let second = next_revision(&f.definition, 2);
    f.store
        .publish_team_definition(f.project_id, &second, f.created_at)
        .expect("v2 publishes");

    // Someone previews "there is no default yet", then an explicit selection
    // lands before they apply.
    f.store
        .set_project_team_definition_default(
            &ProjectTeamDefinitionDefault {
                operational_domain_bundle_hash: None,
                project_id: f.project_id,
                expected: None,
                definition: snapshot(&second),
                selected_at: at("2026-09-01T13:00:00Z"),
            },
            None,
        )
        .expect("the explicit selection lands first");
    assert!(
        f.store
            .set_project_team_definition_default(
                &ProjectTeamDefinitionDefault {
                    operational_domain_bundle_hash: None,
                    project_id: f.project_id,
                    expected: None,
                    definition: snapshot(&f.definition),
                    selected_at: at("2026-09-01T13:01:00Z"),
                },
                None
            )
            .is_err(),
        "a bootstrap that observed no default must not overwrite the choice \
         made after it looked"
    );
    assert_eq!(
        f.store
            .get_project_team_definition_default(f.project_id)
            .expect("the read succeeds")
            .expect("a default is selected")
            .definition
            .version,
        second.version
    );
}

#[path = "team_definition_persistence/launch_routes.rs"]
mod launch_routes;
