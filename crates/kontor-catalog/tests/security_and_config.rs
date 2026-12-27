//! TEST-006: configured-root confinement, bounded reads, credential redaction
//! and zero upstream effects.
//!
//! "Zero upstream effects" is not a network mock here: the collector has no
//! network client at all. The test still proves the local half — the fixture
//! repository's index, HEAD and worktree are byte-identical after a sweep.

mod support;

use std::path::PathBuf;

use kontor_catalog::config::{
    Environment, RETIRED_REGISTRY_RELATIVE_PATH, RegistryPathMigration,
    YAML_REGISTRY_RELATIVE_PATH, migrate_retired_registry_path, resolve,
    rollback_registry_path_migration, sha256,
};
use kontor_catalog::{
    Catalog, CatalogSettings, ConfigOrigin, EntryFilter, OperatorSource, RepositoryConfig,
    SourceKind, SourceRevisionKind,
};
use support::{Fixture, Repo, plan, sweep};

#[tokio::test]
async fn a_symlink_out_of_the_root_is_refused_and_its_target_never_appears() {
    let repo = Repo::new();
    let outside = tempfile::TempDir::new().expect("an outside directory");
    let target = outside.path().join("secret.md");
    let secret = plan(
        "SECRET_TARGET_TITLE",
        Some("ASMA-9960"),
        Some("kontor"),
        "token: SECRET_TARGET_CONTENT\n",
    );
    std::fs::write(&target, &secret).expect("the outside file");
    let link = repo.root().join("_docs/plans/link.md");
    std::fs::create_dir_all(link.parent().expect("parent")).expect("parent directory");
    std::os::unix::fs::symlink(&target, &link).expect("the symlink");
    repo.commit("a symlink is tracked");
    let fixture = Fixture::open(&[(repo.root().to_path_buf(), false)], None, 30);
    sweep(&fixture.catalog).await;
    let entries = fixture.catalog.entries(&EntryFilter::default()).unwrap();
    assert!(
        entries.entries.is_empty(),
        "no entry may be created from a symlink"
    );
    let rendered = serde_json::to_string(&entries).unwrap();
    assert!(!rendered.contains("SECRET_TARGET_TITLE"));
    assert!(!rendered.contains("SECRET_TARGET_CONTENT"));
    let status = fixture.catalog.status().unwrap();
    assert!(
        status
            .collection
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("symlink"))
    );
}

#[tokio::test]
async fn an_oversized_plan_is_bounded_and_visible_as_a_diagnostic() {
    let repo = Repo::new();
    let mut content = plan("Huge plan", Some("ASMA-9961"), Some("kontor"), "");
    content.push_str(&"x".repeat(3 * 1024 * 1024));
    repo.write("plans/huge.md", &content);
    repo.commit("huge");
    let fixture = Fixture::open(&[(repo.root().to_path_buf(), false)], None, 30);
    sweep(&fixture.catalog).await;
    let entries = fixture.catalog.entries(&EntryFilter::default()).unwrap();
    assert!(entries.entries.is_empty());
    let status = fixture.catalog.status().unwrap();
    assert!(
        status
            .collection
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("2 MiB"))
    );
}

#[tokio::test]
async fn source_bytes_and_secret_shaped_values_never_reach_a_diagnostic() {
    let repo = Repo::new();
    repo.write(
        "plans/malformed.md",
        "---\nepic: [unterminated\npassword: SECRET_SENTINEL_VALUE\n---\n# Visible\n",
    );
    repo.commit("malformed");
    let fixture = Fixture::open(&[(repo.root().to_path_buf(), false)], None, 30);
    sweep(&fixture.catalog).await;
    let entries = fixture.catalog.entries(&EntryFilter::default()).unwrap();
    let status = fixture.catalog.status().unwrap();
    let rendered = format!(
        "{}{}",
        serde_json::to_string(&entries).unwrap(),
        serde_json::to_string(&status).unwrap()
    );
    assert!(
        !rendered.contains("SECRET_SENTINEL_VALUE"),
        "diagnostics are structural; source bytes never enter them"
    );
    assert!(
        entries.entries[0]
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "frontmatter_invalid")
    );
}

#[tokio::test]
async fn a_sweep_makes_no_change_to_the_discovered_repository() {
    let repo = Repo::new();
    repo.write(
        "plans/observable.md",
        &plan("Observable", Some("ASMA-9962"), Some("kontor"), ""),
    );
    repo.commit("observable");
    let head = repo.head();
    let status_before = repo.status();
    let fixture = Fixture::open(&[(repo.root().to_path_buf(), false)], None, 30);
    sweep(&fixture.catalog).await;
    assert_eq!(repo.head(), head, "the collector never moves HEAD");
    assert_eq!(
        repo.status(),
        status_before,
        "the collector writes no worktree or index state"
    );
    assert!(!repo.root().join("catalog.db").exists());
}

struct FakeEnvironment {
    values: Vec<(String, String)>,
    home: Option<PathBuf>,
}

impl Environment for FakeEnvironment {
    fn var(&self, key: &str) -> Option<String> {
        self.values
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    }

    fn home(&self) -> Option<String> {
        self.home.as_ref().map(|home| home.display().to_string())
    }
}

#[test]
fn effective_configuration_prefers_the_plugin_environment_then_the_plugin_file() {
    let paseo = tempfile::TempDir::new().expect("paseo home");
    let plugin = paseo.path().join("plugin-config/kontor");
    std::fs::create_dir_all(&plugin).expect("plugin config directory");
    std::fs::write(
        plugin.join("read-sources.json"),
        serde_json::json!([{
            "id": "file-source",
            "kind": "plan",
            "path": paseo.path().join("plan.md"),
            "workstream": null,
            "epic": null,
            "projectId": null,
            "revisionKind": "working copy"
        }])
        .to_string(),
    )
    .expect("the plugin source catalog");
    std::fs::write(
        plugin.join("registry.json"),
        serde_json::json!({"workspaceRoot": paseo.path()}).to_string(),
    )
    .expect("the plugin registry config");
    let env_source = serde_json::json!([{
        "id": "env-source",
        "kind": "plan",
        "path": paseo.path().join("env-plan.md"),
        "workstream": null,
        "epic": null,
        "projectId": null,
        "revisionKind": "working copy"
    }])
    .to_string();
    let environment = FakeEnvironment {
        values: vec![
            ("PASEO_HOME".to_owned(), paseo.path().display().to_string()),
            ("KONTOR_PLUGIN_READ_SOURCES".to_owned(), env_source),
        ],
        home: None,
    };
    let state = tempfile::TempDir::new().expect("state root");
    let resolved = resolve(state.path(), &environment, "2026-10-25T00:00:00Z");
    assert_eq!(
        resolved.origin,
        kontor_catalog::ConfigOrigin::MigratedPluginEnv
    );
    assert_eq!(resolved.settings.sources.len(), 1);
    assert_eq!(resolved.settings.sources[0].id, "env-source");
    assert_eq!(
        resolved.settings.registry_path,
        Some(paseo.path().join("config/orchestration/workstreams.yml"))
    );
    assert!(resolved.materialize);

    // Without the environment variable, the plugin file is the effective source.
    let environment = FakeEnvironment {
        values: vec![("PASEO_HOME".to_owned(), paseo.path().display().to_string())],
        home: None,
    };
    let resolved = resolve(state.path(), &environment, "2026-10-25T00:00:00Z");
    assert_eq!(
        resolved.origin,
        kontor_catalog::ConfigOrigin::MigratedPluginFile
    );
    assert_eq!(resolved.settings.sources[0].id, "file-source");
    assert_eq!(
        resolved.settings.registry_path,
        Some(paseo.path().join("config/orchestration/workstreams.yml"))
    );

    // Once the catalog-owned document exists, it wins over both.
    std::fs::write(
        Catalog::settings_path(state.path()),
        serde_json::to_vec_pretty(&CatalogSettings {
            schema_version: 1,
            sources: Vec::new(),
            ..CatalogSettings::default()
        })
        .expect("settings"),
    )
    .expect("catalog settings");
    let environment = FakeEnvironment {
        values: vec![
            ("PASEO_HOME".to_owned(), paseo.path().display().to_string()),
            (
                "KONTOR_PLUGIN_READ_SOURCES".to_owned(),
                "not json".to_owned(),
            ),
        ],
        home: None,
    };
    let resolved = resolve(state.path(), &environment, "2026-10-25T00:00:00Z");
    assert_eq!(
        resolved.origin,
        kontor_catalog::ConfigOrigin::CatalogFile,
        "the durable migrated document is the one operator answer"
    );
    assert!(!resolved.materialize);
}

#[test]
fn the_workspace_environment_selects_the_yaml_registry() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    let state = tempfile::TempDir::new().expect("state root");
    let environment = FakeEnvironment {
        values: vec![(
            "KONTOR_PLUGIN_ASMA_WORKSPACE".to_owned(),
            workspace.path().display().to_string(),
        )],
        home: None,
    };
    let resolved = resolve(state.path(), &environment, "2026-10-25T00:00:00Z");
    assert_eq!(
        resolved.origin,
        kontor_catalog::ConfigOrigin::MigratedPluginEnv
    );
    assert_eq!(
        resolved.settings.registry_path,
        Some(
            workspace
                .path()
                .join("config/orchestration/workstreams.yml")
        )
    );
    assert!(resolved.materialize);
}

#[test]
fn an_absent_plugin_configuration_is_a_valid_empty_catalog() {
    let home = tempfile::TempDir::new().expect("home");
    let state = tempfile::TempDir::new().expect("state root");
    let environment = FakeEnvironment {
        values: Vec::new(),
        home: Some(home.path().to_path_buf()),
    };
    let resolved = resolve(state.path(), &environment, "2026-10-25T00:00:00Z");
    assert_eq!(resolved.origin, kontor_catalog::ConfigOrigin::None);
    assert!(resolved.settings.repositories.is_empty());
    assert!(resolved.settings.sources.is_empty());
    assert!(!resolved.materialize);
}

fn retired_settings(workspace: &std::path::Path, sources: usize) -> CatalogSettings {
    let sources = (0..sources)
        .map(|index| OperatorSource {
            id: format!("source-{index}"),
            title: Some(format!("Source {index}")),
            kind: SourceKind::Plan,
            path: workspace.join(format!("plans/{index}.md")),
            workstream: Some("kontor".to_owned()),
            epic: None,
            project_id: None,
            revision_kind: SourceRevisionKind::WorkingCopy,
            expected_sha256: None,
            logical_plan_id: Some(format!("plan-{index}")),
        })
        .collect();
    CatalogSettings {
        schema_version: 1,
        repositories: vec![RepositoryConfig {
            root: workspace.to_path_buf(),
            include_github_plans: false,
        }],
        sources,
        registry_path: Some(workspace.join(RETIRED_REGISTRY_RELATIVE_PATH)),
        cadence_seconds: 60,
        scan_budget_seconds: 30,
        migrated_from: Some(ConfigOrigin::MigratedPluginFile),
        imported_at: Some("2026-11-15T14:39:37.9683Z".to_owned()),
        jira: None,
    }
}

fn write_retired_catalog(settings: &CatalogSettings) -> (tempfile::TempDir, Vec<u8>, String) {
    let state = tempfile::TempDir::new().expect("state root");
    let bytes = serde_json::to_vec_pretty(settings).expect("settings");
    std::fs::write(Catalog::settings_path(state.path()), &bytes).expect("catalog document");
    let revision = sha256(&bytes);
    (state, bytes, revision)
}

fn create_yaml_target(workspace: &std::path::Path) {
    let target = workspace.join(YAML_REGISTRY_RELATIVE_PATH);
    std::fs::create_dir_all(target.parent().expect("target parent")).expect("registry directory");
    std::fs::write(
        &target,
        "schema_version: 1\nworkstreams:\n  alpha:\n    name: Alpha\n  beta:\n    name: Beta\n",
    )
    .expect("registry target");
}

#[test]
fn retired_registry_path_migration_changes_only_the_proven_default() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    create_yaml_target(workspace.path());
    let settings = retired_settings(workspace.path(), 147);
    let (state, before_bytes, before_sha) = write_retired_catalog(&settings);

    let dry = migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, false)
        .expect("a dry run");
    let after_sha = match dry {
        RegistryPathMigration::WouldApply { after, .. } => after,
        other => panic!("expected WouldApply, got {other:?}"),
    };
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("unchanged"),
        before_bytes,
        "the dry run wrote the catalog document"
    );
    let before_resolved = resolve(
        state.path(),
        &FakeEnvironment {
            values: Vec::new(),
            home: None,
        },
        "2026-12-06T00:00:00Z",
    );
    assert_eq!(
        before_resolved.settings.registry_path,
        Some(workspace.path().join(RETIRED_REGISTRY_RELATIVE_PATH)),
        "a read rewrote the retired path"
    );

    let applied = migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true)
        .expect("the migration");
    let (applied_after, backup) = match applied {
        RegistryPathMigration::Applied { after, backup, .. } => (after, backup),
        other => panic!("expected Applied, got {other:?}"),
    };
    assert_eq!(applied_after, after_sha);
    let after_bytes =
        std::fs::read(Catalog::settings_path(state.path())).expect("the migrated document");
    assert_eq!(sha256(&after_bytes), after_sha);
    assert_eq!(
        std::fs::read(&backup).expect("the backup"),
        before_bytes,
        "the backup is not the exact preimage"
    );
    assert_eq!(
        sha256(&std::fs::read(&backup).expect("the backup")),
        before_sha
    );

    let target = workspace.path().join(YAML_REGISTRY_RELATIVE_PATH);
    let after_settings: CatalogSettings =
        serde_json::from_slice(&after_bytes).expect("the migrated settings");
    assert_eq!(after_settings.sources.len(), 147);
    assert_eq!(after_settings.registry_path, Some(target.clone()));
    let mut expected = settings.clone();
    expected.registry_path = Some(target.clone());
    assert_eq!(
        after_settings, expected,
        "a field other than the registry path changed"
    );

    let old_token = serde_json::to_string(
        workspace
            .path()
            .join(RETIRED_REGISTRY_RELATIVE_PATH)
            .to_string_lossy()
            .as_ref(),
    )
    .expect("the retired token");
    let new_token =
        serde_json::to_string(target.to_string_lossy().as_ref()).expect("the target token");
    let index = before_bytes
        .windows(old_token.len())
        .position(|window| window == old_token.as_bytes())
        .expect("the retired token occurs");
    let mut exact = Vec::new();
    exact.extend_from_slice(&before_bytes[..index]);
    exact.extend_from_slice(new_token.as_bytes());
    exact.extend_from_slice(&before_bytes[index + old_token.len()..]);
    assert_eq!(after_bytes, exact, "more than the path token changed");

    let resolved = resolve(
        state.path(),
        &FakeEnvironment {
            values: Vec::new(),
            home: None,
        },
        "2026-12-06T00:00:00Z",
    );
    assert_eq!(resolved.origin, ConfigOrigin::CatalogFile);
    assert_eq!(resolved.settings.registry_path, Some(target));

    let rollback = rollback_registry_path_migration(
        state.path(),
        workspace.path(),
        &before_sha,
        &after_sha,
        &backup,
    )
    .expect("the rollback");
    assert!(matches!(rollback, RegistryPathMigration::RolledBack { .. }));
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("the restored document"),
        before_bytes,
        "rollback is not byte-identical"
    );
    assert_eq!(
        sha256(
            &std::fs::read(Catalog::settings_path(state.path())).expect("the restored document")
        ),
        before_sha
    );
}

#[test]
fn retired_registry_path_migration_preserves_custom_and_refuses_mismatch() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    let other = tempfile::TempDir::new().expect("other workspace");
    create_yaml_target(workspace.path());

    // The same default shape under another workspace is not owned.
    let mut settings = retired_settings(workspace.path(), 147);
    settings.registry_path = Some(other.path().join(RETIRED_REGISTRY_RELATIVE_PATH));
    let (state, bytes, revision) = write_retired_catalog(&settings);
    let outcome = migrate_retired_registry_path(state.path(), workspace.path(), &revision, true)
        .expect("a structural answer");
    assert!(
        matches!(outcome, RegistryPathMigration::WorkspaceMismatch { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("unchanged"),
        bytes
    );

    // An arbitrary custom path is preserved.
    settings.registry_path = Some(other.path().join("custom/registry.json"));
    let (state, bytes, revision) = write_retired_catalog(&settings);
    let outcome = migrate_retired_registry_path(state.path(), workspace.path(), &revision, true)
        .expect("a structural answer");
    assert!(
        matches!(outcome, RegistryPathMigration::CustomPath { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("unchanged"),
        bytes
    );

    // An already migrated path is preserved.
    settings.registry_path = Some(workspace.path().join(YAML_REGISTRY_RELATIVE_PATH));
    let (state, bytes, revision) = write_retired_catalog(&settings);
    let outcome = migrate_retired_registry_path(state.path(), workspace.path(), &revision, true)
        .expect("a structural answer");
    assert!(
        matches!(outcome, RegistryPathMigration::AlreadyMigrated { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("unchanged"),
        bytes
    );

    // The exact retired path with the wrong whole-file preimage is refused.
    settings.registry_path = Some(workspace.path().join(RETIRED_REGISTRY_RELATIVE_PATH));
    let (state, bytes, revision) = write_retired_catalog(&settings);
    let outcome =
        migrate_retired_registry_path(state.path(), workspace.path(), &"0".repeat(64), true)
            .expect("a structural answer");
    assert!(
        matches!(outcome, RegistryPathMigration::PreimageMismatch { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("unchanged"),
        bytes
    );
    let unresolved = resolve(
        state.path(),
        &FakeEnvironment {
            values: Vec::new(),
            home: None,
        },
        "2026-12-06T00:00:00Z",
    );
    assert_eq!(
        unresolved.settings.registry_path,
        Some(workspace.path().join(RETIRED_REGISTRY_RELATIVE_PATH)),
        "a read rewrote the refused retired path"
    );

    // A missing YAML target is refused.
    std::fs::remove_file(workspace.path().join(YAML_REGISTRY_RELATIVE_PATH))
        .expect("remove target");
    let outcome = migrate_retired_registry_path(state.path(), workspace.path(), &revision, true)
        .expect("a structural answer");
    assert!(
        matches!(outcome, RegistryPathMigration::TargetAbsent { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("unchanged"),
        bytes
    );

    // An absent catalog document is not created by this migration.
    let empty = tempfile::TempDir::new().expect("empty state");
    let outcome = migrate_retired_registry_path(empty.path(), workspace.path(), &revision, true)
        .expect("a structural answer");
    assert!(matches!(outcome, RegistryPathMigration::Absent));

    // Malformed JSON is refused without a write.
    let malformed = tempfile::TempDir::new().expect("malformed state");
    let malformed_path = Catalog::settings_path(malformed.path());
    std::fs::write(&malformed_path, b"{not json").expect("malformed document");
    let outcome =
        migrate_retired_registry_path(malformed.path(), workspace.path(), &revision, true)
            .expect("a structural answer");
    assert!(
        matches!(outcome, RegistryPathMigration::Invalid { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(&malformed_path).expect("unchanged"),
        b"{not json"
    );
}

#[test]
#[ignore = "explicit copied-state control; set ASMA_8656_MAIN_CATALOG_COPY"]
fn main_catalog_copy_migrates_and_rolls_back() {
    let Some(source) = std::env::var_os("ASMA_8656_MAIN_CATALOG_COPY") else {
        return;
    };
    let bytes = std::fs::read(&source).expect("the copied catalog");
    let settings: CatalogSettings = serde_json::from_slice(&bytes).expect("the copied settings");
    assert_eq!(settings.sources.len(), 147);
    assert_eq!(settings.repositories.len(), 1);
    let workspace = settings.repositories[0].root.clone();
    let target = workspace.join(YAML_REGISTRY_RELATIVE_PATH);
    assert!(target.is_file(), "the YAML target is absent");
    let preimage = sha256(&bytes);
    let state = tempfile::TempDir::new().expect("state root");
    let document = Catalog::settings_path(state.path());
    std::fs::write(&document, &bytes).expect("the copied state document");

    let applied = migrate_retired_registry_path(state.path(), &workspace, &preimage, true)
        .expect("the copied-state migration");
    let (after, backup) = match applied {
        RegistryPathMigration::Applied { after, backup, .. } => (after, backup),
        other => panic!("expected Applied, got {other:?}"),
    };
    let after_bytes = std::fs::read(&document).expect("the migrated copy");
    let after_settings: CatalogSettings =
        serde_json::from_slice(&after_bytes).expect("the migrated settings");
    assert_eq!(after_settings.sources.len(), 147);
    let mut expected = settings.clone();
    expected.registry_path = Some(target.clone());
    assert_eq!(after_settings, expected);
    assert_eq!(sha256(&after_bytes), after);

    let rollback =
        rollback_registry_path_migration(state.path(), &workspace, &preimage, &after, &backup)
            .expect("the copied-state rollback");
    assert!(matches!(rollback, RegistryPathMigration::RolledBack { .. }));
    assert_eq!(std::fs::read(&document).expect("the restored copy"), bytes);
    assert_eq!(
        sha256(&std::fs::read(&document).expect("the restored copy")),
        preimage
    );
}

#[test]
fn retired_registry_path_migration_rollback_refuses_stale_current_and_missing_backup() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    create_yaml_target(workspace.path());
    let settings = retired_settings(workspace.path(), 3);
    let (state, _before_bytes, before_sha) = write_retired_catalog(&settings);
    let applied = migrate_retired_registry_path(state.path(), workspace.path(), &before_sha, true)
        .expect("the migration");
    let (after_sha, backup) = match applied {
        RegistryPathMigration::Applied { after, backup, .. } => (after, backup),
        other => panic!("expected Applied, got {other:?}"),
    };
    let document = Catalog::settings_path(state.path());
    let after_bytes = std::fs::read(&document).expect("the postimage");

    let mut stale = after_bytes.clone();
    stale.push(b'\n');
    std::fs::write(&document, &stale).expect("a competing edit");
    let outcome = rollback_registry_path_migration(
        state.path(),
        workspace.path(),
        &before_sha,
        &after_sha,
        &backup,
    )
    .expect("a structural refusal");
    assert!(
        matches!(outcome, RegistryPathMigration::PostimageMismatch { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(&document).expect("the stale document"),
        stale,
        "rollback overwrote a stale current document"
    );

    std::fs::write(&document, &after_bytes).expect("restore the postimage");
    std::fs::remove_file(&backup).expect("remove the backup");
    let outcome = rollback_registry_path_migration(
        state.path(),
        workspace.path(),
        &before_sha,
        &after_sha,
        &backup,
    )
    .expect("a structural refusal");
    assert!(
        matches!(outcome, RegistryPathMigration::BackupAbsent { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(&document).expect("the postimage"),
        after_bytes,
        "rollback wrote without a preimage backup"
    );
}

#[test]
fn retired_registry_path_migration_refuses_a_symlinked_yaml_target() {
    let workspace = tempfile::TempDir::new().expect("workspace");
    let target = workspace.path().join(YAML_REGISTRY_RELATIVE_PATH);
    std::fs::create_dir_all(target.parent().expect("target parent")).expect("registry directory");
    let real = workspace.path().join("real-workstreams.yml");
    std::fs::write(&real, "schema_version: 1\nworkstreams: {}\n").expect("the real target");
    std::os::unix::fs::symlink(&real, &target).expect("the symlinked target");
    let settings = retired_settings(workspace.path(), 2);
    let (state, bytes, revision) = write_retired_catalog(&settings);

    let outcome = migrate_retired_registry_path(state.path(), workspace.path(), &revision, true)
        .expect("a structural refusal");
    assert!(
        matches!(outcome, RegistryPathMigration::TargetAbsent { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read(Catalog::settings_path(state.path())).expect("unchanged"),
        bytes,
        "a symlinked YAML target changed the catalog document"
    );
}
