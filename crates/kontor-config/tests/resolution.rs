//! Contract tests for registration schema, identity and resolution precedence.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use kontor_config::{
    Origin, REGISTRATION_SCHEMA_VERSION, UNREGISTERED, project_identity, project_identity_digest,
    read_registration, resolve_with,
};
use serde_json::json;
use tempfile::TempDir;

struct World {
    _temp: TempDir,
    base: PathBuf,
    state: PathBuf,
    home: PathBuf,
}

struct Project {
    root: PathBuf,
    config: PathBuf,
    identity: String,
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        let home = base.join("home");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&home).unwrap();
        Self {
            _temp: temp,
            base,
            state,
            home,
        }
    }

    fn lookup(&self) -> impl Fn(&str) -> Option<OsString> {
        let state = self.state.clone();
        let home = self.home.clone();
        move |name| match name {
            "XDG_STATE_HOME" => Some(state.as_os_str().to_os_string()),
            "HOME" => Some(home.as_os_str().to_os_string()),
            _ => None,
        }
    }

    fn project(&self, name: &str, key: &str, roots: &[(&str, &str)], workspace: bool) -> Project {
        let base = if workspace {
            self.base.join(format!("workspace-{name}"))
        } else {
            self.base.join(format!("folder-{name}"))
        };
        fs::create_dir_all(&base).unwrap();
        if workspace {
            fs::write(base.join("modules.yml"), "version: 1\nmodules: []\n").unwrap();
        }
        let config = base.join("config");
        fs::create_dir_all(config.join("orchestration")).unwrap();
        let roots_yaml = roots
            .iter()
            .map(|(name, value)| format!("    {name}: '{value}'\n"))
            .collect::<String>();
        let catalog = if workspace {
            "  repository_catalog: modules.yml\n"
        } else {
            ""
        };
        fs::write(
            config.join("orchestration/orchestration.yml"),
            format!(
                "schema_version: 1\nproject:\n  key: {key}\n  name: '{name}'\n{catalog}  resource_roots:\n{roots_yaml}  tracker:\n    kind: jira\n    project_key: {key}\n"
            ),
        )
        .unwrap();
        let roots_map: BTreeMap<String, String> = roots
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let identity = project_identity_digest(key, &roots_map);
        Project {
            root: base,
            config: config.canonicalize().unwrap(),
            identity,
        }
    }

    fn record_named(&self, name: &str, value: serde_json::Value) -> PathBuf {
        let directory = self.state.join("kontor/projects").join(name);
        fs::create_dir_all(&directory).unwrap();
        let record = directory.join("source.json");
        fs::write(&record, serde_json::to_string(&value).unwrap()).unwrap();
        fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
        record
    }

    fn record(&self, _name: &str, value: serde_json::Value) -> PathBuf {
        let project = value
            .get("project")
            .and_then(serde_json::Value::as_str)
            .expect("record project identity")
            .to_owned();
        self.record_named(&project, value)
    }

    fn register(&self, _name: &str, project: &Project) -> PathBuf {
        self.record(
            project.identity.as_str(),
            json!({
                "schema_version": REGISTRATION_SCHEMA_VERSION,
                "config_dir": project.config,
                "project": project.identity,
                "source": "local",
            }),
        )
    }

    fn resolve(
        &self,
        flag: Option<&Path>,
        cwd: Option<&Path>,
    ) -> Result<kontor_config::Selection, String> {
        resolve_with(self.lookup(), flag, cwd)
    }
}

#[test]
fn project_identity_matches_the_python_contract_vectors() {
    let roots = BTreeMap::from([(
        "project".to_owned(),
        "example-org/example-project".to_owned(),
    )]);
    assert_eq!(
        project_identity_digest("EXM", &roots),
        "348714e6db19c2f1e8338099cce5544b6b15728dee9a33f2e01023cd558a5f25"
    );
    let roots = BTreeMap::from([
        (
            "modules".to_owned(),
            "Carasent-ASMA/asma-modules".to_owned(),
        ),
        (
            "kontor".to_owned(),
            "Carasent-ASMA/asma-rs-kontor".to_owned(),
        ),
    ]);
    assert_eq!(
        project_identity_digest("ASMA", &roots),
        "15e9f8bc07e7009a1281e47238d844539815895d7bd1edba555817f501b11f4e"
    );
    let roots = BTreeMap::from([("project".to_owned(), "org/ONE".to_owned())]);
    assert_eq!(
        project_identity_digest("ONE", &roots),
        "e70c7a70554f037b407ffd11c74d0335d9da06ec18414ce7a9125830ed0a5af5"
    );
}

#[test]
fn flag_beats_environment_and_both_leave_registration_untouched() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let two = world.project("two", "TWO", &[("project", "org/two")], false);
    let _record = world.register("one", &one);
    let record_before = fs::read(&_record).unwrap();
    let state_before = fs::read_dir(world.state.join("kontor/projects"))
        .unwrap()
        .count();

    let flag = world
        .resolve(Some(&two.config), Some(&world.base))
        .expect("flag selection");
    assert_eq!(flag.root, two.config);
    assert_eq!(flag.origin, Origin::Flag);
    assert!(flag.registration.is_none());

    let env = resolve_with(
        |name| match name {
            "KONTOR_CONFIG_DIR" => Some(two.config.as_os_str().to_os_string()),
            "XDG_STATE_HOME" => Some(world.state.as_os_str().to_os_string()),
            "HOME" => Some(world.home.as_os_str().to_os_string()),
            _ => None,
        },
        Some(&one.config),
        Some(&world.base),
    )
    .expect("flag wins over environment");
    assert_eq!(env.root, one.config);
    assert_eq!(env.origin, Origin::Flag);

    let registered = world
        .resolve(None, Some(&world.base))
        .expect("registered selection");
    assert_eq!(registered.root, one.config);
    assert_eq!(registered.origin, Origin::Registered);
    assert_eq!(registered.registration.as_ref().unwrap().schema_version, 1);
    assert_eq!(registered.project.as_ref().unwrap().identity, one.identity);
    assert_eq!(fs::read(&_record).unwrap(), record_before);
    assert_eq!(
        fs::read_dir(world.state.join("kontor/projects"))
            .unwrap()
            .count(),
        state_before
    );
}

#[test]
fn relative_explicit_selection_resolves_once_from_the_invocation_folder() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let cwd = world.base.join("invocation");
    fs::create_dir_all(&cwd).unwrap();
    let relative = Path::new("../folder-one/config");
    let selection = world
        .resolve(Some(relative), Some(&cwd))
        .expect("relative flag");
    assert_eq!(selection.root, one.config);
    assert_eq!(selection.origin, Origin::Flag);

    let env = resolve_with(
        |name| match name {
            "KONTOR_CONFIG_DIR" => Some(OsString::from("../folder-one/config")),
            "XDG_STATE_HOME" => Some(world.state.as_os_str().to_os_string()),
            "HOME" => Some(world.home.as_os_str().to_os_string()),
            _ => None,
        },
        None,
        Some(&cwd),
    )
    .expect("relative environment");
    assert_eq!(env.root, one.config);
    assert_eq!(env.origin, Origin::Environment);
}

#[test]
fn legacy_unversioned_records_remain_readable_and_unsupported_versions_refuse() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let legacy = world.record(
        "legacy",
        json!({
            "config_dir": one.config,
            "project": one.identity,
            "source": "local",
        }),
    );
    let registration = read_registration(&legacy).expect("legacy record");
    assert_eq!(registration.schema_version, 0);
    assert!(registration.is_legacy());
    let selection = world
        .resolve(None, Some(&world.base))
        .expect("legacy resolve");
    assert_eq!(selection.root, one.config);

    let frozen = world.record(
        "future",
        json!({
            "schema_version": 2,
            "config_dir": one.config,
            "project": one.identity,
            "source": "local",
        }),
    );
    let error = read_registration(&frozen).unwrap_err();
    assert!(error.contains("unsupported schema_version"), "{error}");
    assert!(!error.contains("org/one"), "{error}");

    for (name, body) in [
        (
            "bool-version",
            json!({"schema_version": true, "config_dir": one.config, "project": one.identity, "source": "local"}),
        ),
        (
            "string-version",
            json!({"schema_version": "1", "config_dir": one.config, "project": one.identity, "source": "local"}),
        ),
        (
            "bad-project",
            json!({"schema_version": 1, "config_dir": one.config, "project": "not-a-digest", "source": "local"}),
        ),
        (
            "relative",
            json!({"schema_version": 1, "config_dir": "relative/path", "project": one.identity, "source": "local"}),
        ),
    ] {
        let record = world.record(name, body);
        let error = read_registration(&record).unwrap_err();
        assert!(!error.contains("org/one"), "{name}: {error}");
    }
}

#[test]
fn legacy_watch_migration_note_is_validated_and_never_selects_folder() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let valid = world.record(
        "one",
        json!({
            "schema_version": REGISTRATION_SCHEMA_VERSION,
            "config_dir": one.config,
            "project": one.identity,
            "source": "local",
            "legacy_watch_config_dir": "/other/spelling",
        }),
    );
    let registration = read_registration(&valid).expect("valid migration note");
    assert_eq!(registration.config_dir, one.config);
    assert_eq!(
        world.resolve(None, Some(&world.base)).unwrap().root,
        one.config
    );
    for (name, value) in [
        (
            "relative",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": "relative"}),
        ),
        (
            "parent",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": "/tmp/../etc"}),
        ),
        (
            "tracked",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "tracked", "legacy_watch_config_dir": one.config}),
        ),
        (
            "wrong-type",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": []}),
        ),
        (
            "nul",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": "/tmp/a\u{0000}b"}),
        ),
        (
            "double-slash",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": "//tmp/config"}),
        ),
        (
            "trailing-slash",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": "/tmp/config/"}),
        ),
        (
            "trailing-dot",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": "/tmp/config/."}),
        ),
        (
            "inner-double",
            json!({"schema_version": 1, "config_dir": one.config, "project": one.identity, "source": "local", "legacy_watch_config_dir": "/tmp//config"}),
        ),
    ] {
        let record = world.record(name, value);
        assert!(read_registration(&record).is_err(), "{name}");
    }
}

#[test]
fn nul_config_dir_is_rejected_and_holds_selection() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], true);
    let two = world.project("two", "TWO", &[("project", "org/two")], true);
    world.register("two", &two);
    let record = world.record(
        "one",
        json!({
            "schema_version": REGISTRATION_SCHEMA_VERSION,
            "config_dir": format!("{}\u{0000}", one.config.display()),
            "project": one.identity,
            "source": "local",
        }),
    );
    let error = read_registration(&record).unwrap_err();
    assert!(error.contains("absolute folder"), "{error}");
    assert!(world.resolve(None, Some(&two.root)).is_err());
}

#[cfg(unix)]
#[test]
fn lone_surrogate_escape_is_unreadable_like_python() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let directory = world.state.join("kontor/projects").join(&one.identity);
    fs::create_dir_all(&directory).unwrap();
    let record = directory.join("source.json");
    let body = format!(
        r#"{{"schema_version":1,"config_dir":"{}","project":"{}","source":"local","legacy_watch_config_dir":"/tmp/\ud800"}}"#,
        one.config.display(),
        one.identity
    );
    fs::write(&record, body).unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    let error = read_registration(&record).unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
    assert!(!error.contains("ud800"), "{error}");
}

#[test]
fn project_mismatch_and_symlink_path_changes_refuse_by_name() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let two = world.project("two", "TWO", &[("project", "org/two")], false);
    let record = world.record(
        "mismatch",
        json!({
            "schema_version": 1,
            "config_dir": one.config,
            "project": two.identity,
            "source": "local",
        }),
    );
    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert!(error.contains("does not match"), "{error}");
    assert!(!error.contains("org/two"), "{error}");
    fs::remove_file(record).unwrap();

    let alias = world.base.join("volume-alias");
    symlink(world.base.as_path(), &alias).unwrap();
    let alias_config = alias.join("folder-one/config");
    world.record(
        "alias",
        json!({
            "schema_version": 1,
            "config_dir": alias_config,
            "project": one.identity,
            "source": "local",
        }),
    );
    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert!(
        error.contains("does not match its recorded path") || error.contains("is a link"),
        "{error}"
    );
}

#[test]
fn record_integrity_and_missing_folders_are_refused() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let record = world.register("one", &one);
    fs::set_permissions(&record, fs::Permissions::from_mode(0o666)).unwrap();
    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert!(error.contains("writable"), "{error}");
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();

    let target = world.base.join("outside.json");
    fs::rename(&record, &target).unwrap();
    symlink(&target, &record).unwrap();
    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert!(error.contains("not a regular file"), "{error}");
    fs::remove_file(&record).unwrap();
    fs::rename(&target, &record).unwrap();

    let gone = world.base.join("missing-volume/config");
    fs::write(
        &record,
        json!({
            "schema_version": 1,
            "config_dir": gone,
            "project": one.identity,
            "source": "local",
        })
        .to_string(),
    )
    .unwrap();
    // Without workspace evidence a missing registration makes implicit selection unsafe.
    assert!(world.resolve(None, Some(&world.base)).is_err());
    assert_eq!(
        world
            .resolve(Some(&one.config), Some(&world.base))
            .unwrap()
            .root,
        one.config
    );
    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert!(
        error.contains("registered project config folder is missing"),
        "{error}"
    );
    assert!(error.contains(gone.to_str().unwrap()), "{error}");
    assert!(!error.contains("kontor fleet bind"), "{error}");

    fs::write(
        &record,
        json!({
            "schema_version": 1,
            "config_dir": one.config,
            "project": one.identity,
            "source": "tracked",
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        world.resolve(None, Some(&world.base)).unwrap_err(),
        UNREGISTERED
    );
    fs::write(&record, "SECRET_BODY {").unwrap();
    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert!(error.contains("unreadable"), "{error}");
    assert!(!error.contains("SECRET_BODY"), "{error}");
}

#[test]
fn several_projects_choose_the_deepest_workspace_or_refuse_with_choices() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], true);
    let two = world.project("two", "TWO", &[("project", "org/two")], true);
    world.register("one", &one);
    world.register("two", &two);
    let outside = world.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let error = world.resolve(None, Some(&outside)).unwrap_err();
    assert!(
        error.contains("no registered project config folder contains"),
        "{error}"
    );
    assert!(error.contains(one.config.to_str().unwrap()), "{error}");
    assert!(error.contains(two.config.to_str().unwrap()), "{error}");

    let first = world.resolve(None, Some(&one.root)).expect("inside one");
    assert_eq!(first.root, one.config);
    let second = world.resolve(None, Some(&two.root)).expect("inside two");
    assert_eq!(second.root, two.config);

    let nested = one.root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("other.yml"), "version: 1\nmodules: []\n").unwrap();
    let deeply = nested.join("config");
    fs::create_dir_all(deeply.join("orchestration")).unwrap();
    fs::write(
        deeply.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject:\n  key: THREE\n  repository_catalog: other.yml\n  resource_roots:\n    project: org/three\n",
    )
    .unwrap();
    let roots = BTreeMap::from([("project".to_owned(), "org/three".to_owned())]);
    let identity = project_identity_digest("THREE", &roots);
    world.record(
        "three",
        json!({
            "schema_version": 1,
            "config_dir": deeply.canonicalize().unwrap(),
            "project": identity,
            "source": "local",
        }),
    );
    let deep = world
        .resolve(None, Some(&nested))
        .expect("deepest workspace");
    assert_eq!(deep.root, deeply.canonicalize().unwrap());
    assert_eq!(deep.project.unwrap().key, "THREE");
}

#[test]
fn old_asma_pointer_is_never_read_as_a_selection() {
    let world = World::new();
    let one = world.project("one", "ONE", &[("project", "org/one")], false);
    let legacy = world.base.join("legacy-config");
    fs::create_dir_all(legacy.join("orchestration")).unwrap();
    let pointer = world.home.join(".config/asma/kontor-config-dir");
    fs::create_dir_all(pointer.parent().unwrap()).unwrap();
    fs::write(&pointer, format!("{}\n", legacy.display())).unwrap();

    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert_eq!(error, UNREGISTERED);

    world.register("one", &one);
    let selected = world.resolve(None, Some(&world.base)).expect("registered");
    assert_eq!(selected.root, one.config);
    let identity = project_identity(&selected.root).unwrap();
    assert_eq!(identity.identity, one.identity);
    assert_eq!(identity.key, "ONE");
    assert_eq!(identity.name.as_deref(), Some("one"));
    assert_eq!(selected.project.unwrap().identity, one.identity);
}

#[test]
fn missing_workspace_does_not_redirect_to_another_project() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    let b = world.project("two", "TWO", &[("project", "org/two")], true);
    world.register("one", &a);
    world.register("two", &b);
    fs::rename(&a.config, a.root.join("offline")).unwrap();
    for cwd in [&a.root, &world.base] {
        let error = world.resolve(None, Some(cwd)).unwrap_err();
        assert!(error.contains(&a.config.display().to_string()), "{error}");
    }
    assert_eq!(world.resolve(None, Some(&b.root)).unwrap().root, b.config);
}

#[test]
fn ambiguous_record_or_linked_registration_is_rejected() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    let record = world.register("one", &a);
    let raw = fs::read_to_string(&record).unwrap();
    fs::write(&record, raw.replacen('{', r#"{"source":"tracked","#, 1)).unwrap();
    assert!(read_registration(&record).is_err());
    fs::write(&record, raw).unwrap();
    let alias = world.base.join("alias");
    symlink(&a.config, &alias).unwrap();
    assert!(world.resolve(Some(&alias), Some(&a.root)).is_err());
    let outside = world.base.join("outside");
    let dir = record.parent().unwrap();
    fs::rename(dir, &outside).unwrap();
    std::os::unix::fs::symlink(outside, dir).unwrap();
    assert!(read_registration(&record).is_err());
}

#[test]
fn missing_nested_or_tracked_project_never_inherits_another_default() {
    let world = World::new();
    let outer = world.project("outer", "OUTER", &[("project", "org/outer")], true);
    let inner = outer.root.join("inner");
    fs::create_dir_all(&inner).unwrap();
    world.register("outer", &outer);
    let other = world.project("other", "OTHER", &[("project", "org/other")], true);
    world.record(
        "other",
        json!({"source":"local","project":other.identity,"config_dir":inner.join("ops/kontor")}),
    );
    assert!(world.resolve(None, Some(&inner)).is_err());
    let alias = outer.root.with_file_name("WORKSPACE-OUTER");
    if alias.canonicalize().ok().as_ref() == Some(&outer.root) {
        for source in ["local", "tracked"] {
            world.record(
                "other",
                json!({"source":source,"project":other.identity,
                "config_dir":alias.join("inner/ops/kontor")}),
            );
            assert!(world.resolve(None, Some(&inner)).is_err());
        }
    }
    world.record(
        "other",
        json!({"source":"tracked","project":other.identity,"config_dir":other.config}),
    );
    assert!(world.resolve(None, Some(&other.root)).is_err());
    assert_eq!(
        world.resolve(None, Some(&outer.root)).unwrap().root,
        outer.config
    );
}

#[test]
fn reject_ambiguous_record_extensions_and_invalid_publication() {
    let world = World::new();
    let p = world.project("one", "ONE", &[("project", "org/one")], true);
    let record = world.register("one", &p);
    let raw = fs::read_to_string(&record).unwrap();
    for extension in [
        r#""extra":[{"x":1,"x":2}]"#,
        r#""pending_snapshot":"unknown""#,
        r#""extra":1e400"#,
    ] {
        fs::write(&record, format!("{{{extension},{}", &raw[1..])).unwrap();
        assert!(read_registration(&record).is_err(), "{extension}");
    }
    fs::write(&record, raw.replace("/", "//")).unwrap();
    assert!(read_registration(&record).is_err());
}

#[test]
fn explicit_inputs_share_physical_path_and_home_semantics() {
    let world = World::new();
    let p = world.project("one", "ONE", &[("project", "org/one")], true);
    let alias = world.home.join("link");
    symlink(&p.config, &alias).unwrap();
    for name in ["link/", "link/.", ""] {
        assert!(
            world
                .resolve(Some(Path::new(name)), Some(&world.home))
                .is_err()
        );
    }
    assert_eq!(
        world
            .resolve(Some(Path::new("link/../config")), Some(&world.home))
            .unwrap()
            .root,
        p.config
    );
    fs::create_dir(world.home.join("config")).unwrap();
    let lookup = world.lookup();
    let selected = resolve_with(
        |name| {
            if name == "KONTOR_CONFIG_DIR" {
                Some(" ~/config ".into())
            } else {
                lookup(name)
            }
        },
        None,
        Some(&p.root),
    )
    .unwrap();
    assert_eq!(selected.root, world.home.join("config"));
}

#[test]
fn stale_identity_only_blocks_the_affected_workspace() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    let b = world.project("two", "TWO", &[("project", "org/two")], true);
    world.register("one", &a);
    world.register("two", &b);
    let changed = world.project("one", "ONE", &[("project", "org/moved")], true);
    for duplicate in [false, true] {
        if duplicate {
            world.register("changed", &changed);
        }
        assert!(world.resolve(None, Some(&a.root)).is_err());
        assert!(world.resolve(None, Some(&world.base)).is_err());
        assert_eq!(world.resolve(None, Some(&b.root)).unwrap().root, b.config);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn physical_alias_of_an_existing_registration_keeps_its_owner() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    let b = world.project("two", "TWO", &[("project", "org/two")], true);
    let alias = a.config.with_file_name("CONFIG");
    if alias.canonicalize().ok().as_ref() != Some(&a.config) {
        return;
    }
    world.record(
        "one",
        json!({
            "schema_version": REGISTRATION_SCHEMA_VERSION,
            "config_dir": alias,
            "project": a.identity,
            "source": "local",
        }),
    );
    world.register("two", &b);
    assert_eq!(world.resolve(None, Some(&a.root)).unwrap().root, a.config);
    let changed = world.project("one", "ONE", &[("project", "org/new")], true);
    world.register("changed", &changed);
    assert!(world.resolve(None, Some(&a.root)).is_err());
    assert_eq!(world.resolve(None, Some(&b.root)).unwrap().root, b.config);
}

#[cfg(unix)]
#[test]
fn linked_tracked_path_does_not_hide_an_unrelated_workspace() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    let b = world.project("two", "TWO", &[("project", "org/two")], true);
    world.register("two", &b);
    world.record(
        "one",
        json!({"source":"tracked","project":a.identity,"config_dir":a.config}),
    );
    let moved = world.base.join("moved");
    fs::rename(&a.config, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &a.config).unwrap();
    assert!(world.resolve(None, Some(&a.root)).is_err());
    assert_eq!(world.resolve(None, Some(&b.root)).unwrap().root, b.config);
}

#[cfg(target_os = "macos")]
#[test]
fn legacy_data_volume_records_preserve_physical_ownership() {
    for source in ["local", "tracked"] {
        let world = World::new();
        let a = world.project("one", "ONE", &[("project", "org/one")], true);
        let b = world.project("two", "TWO", &[("project", "org/two")], true);
        let alias = Path::new("/System/Volumes/Data").join(a.config.strip_prefix("/").unwrap());
        if !alias.is_dir() {
            return;
        }
        world.record(
            "one",
            json!({"source":source,"project":a.identity,"config_dir":alias}),
        );
        world.register("two", &b);
        if source == "local" {
            assert_eq!(world.resolve(None, Some(&a.root)).unwrap().root, a.config);
            assert_eq!(
                world.resolve(Some(&alias), Some(&b.root)).unwrap().root,
                a.config
            );
        }
        let changed = world.project("one", "ONE", &[("project", "org/new")], true);
        world.register("changed", &changed);
        assert!(world.resolve(None, Some(&a.root)).is_err());
        assert_eq!(world.resolve(None, Some(&b.root)).unwrap().root, b.config);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn traversal_only_working_directory_keeps_workspace_selection() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    let b = world.project("two", "TWO", &[("project", "org/two")], true);
    world.register("one", &a);
    world.register("two", &b);
    let cwd = a.root.join("traverse");
    fs::create_dir(&cwd).unwrap();
    fs::set_permissions(&cwd, fs::Permissions::from_mode(0o111)).unwrap();
    let selected = world.resolve(None, Some(&cwd));
    fs::set_permissions(&cwd, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(selected.unwrap().root, a.config);
}

#[test]
fn wrong_identity_directory_record_is_refused_without_hiding_another_project() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    let moved = world.project("one-moved", "ONE", &[("project", "org/one")], true);
    let b = world.project("two", "TWO", &[("project", "org/two")], true);
    assert_eq!(a.identity, moved.identity);
    let moved_record = world.register("one", &moved);
    let b_record = world.register("two", &b);
    let stale = world.record_named(
        "stale-copy",
        json!({
            "schema_version": REGISTRATION_SCHEMA_VERSION,
            "config_dir": a.config,
            "project": a.identity,
            "source": "local",
        }),
    );
    assert!(world.resolve(None, Some(&a.root)).is_err());
    assert!(world.resolve(None, Some(&world.base)).is_err());
    assert_eq!(
        world.resolve(None, Some(&moved.root)).unwrap().root,
        moved.config
    );
    assert_eq!(world.resolve(None, Some(&b.root)).unwrap().root, b.config);
    fs::remove_file(moved_record).unwrap();
    fs::remove_file(b_record).unwrap();
    let error = world.resolve(None, Some(&world.base)).unwrap_err();
    assert!(
        error.contains("project record folder does not match the selected project identity"),
        "{error}"
    );
    assert!(error.contains(stale.to_str().unwrap()), "{error}");
}

#[test]
fn home_expansion_and_default_state_root_require_absolute_home_and_supported_tilde() {
    let world = World::new();
    for home in [
        None,
        Some(OsString::new()),
        Some(OsString::from("relative-home")),
    ] {
        let lookup = |name: &str| match name {
            "HOME" => home.clone(),
            _ => None,
        };
        let error =
            resolve_with(lookup, Some(Path::new("~/config")), Some(&world.base)).unwrap_err();
        assert_eq!(error, "HOME must be an absolute path", "{error}");
        let error = resolve_with(lookup, None, Some(&world.base)).unwrap_err();
        assert!(error.contains("HOME must be an absolute path"), "{error}");
    }
    let literal = world.base.join("~user/config");
    fs::create_dir_all(&literal).unwrap();
    for refused in ["~user/config", "./~user/config"] {
        let error =
            resolve_with(world.lookup(), Some(Path::new(refused)), Some(&world.base)).unwrap_err();
        assert!(error.contains("home expansion"), "{refused}: {error}");
    }
    fs::create_dir_all(world.home.join("config")).unwrap();
    for expanded in ["~/config", "./~/config"] {
        let selected =
            resolve_with(world.lookup(), Some(Path::new(expanded)), Some(&world.base)).unwrap();
        assert_eq!(selected.root, world.home.join("config"), "{expanded}");
    }
    let bare = resolve_with(world.lookup(), Some(Path::new("~")), Some(&world.base)).unwrap();
    assert_eq!(bare.root, world.home);
    let error = resolve_with(
        |name| match name {
            "XDG_STATE_HOME" => Some(OsString::from("relative-state")),
            "HOME" => Some(world.home.as_os_str().to_os_string()),
            _ => None,
        },
        None,
        Some(&world.base),
    )
    .unwrap_err();
    assert!(
        error.contains("XDG_STATE_HOME must be an absolute path"),
        "{error}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn traversal_only_config_is_refused_for_explicit_and_registered_selection() {
    let world = World::new();
    let a = world.project("one", "ONE", &[("project", "org/one")], true);
    world.register("one", &a);
    let original = fs::metadata(&a.config).unwrap().permissions();
    fs::set_permissions(&a.config, fs::Permissions::from_mode(0o111)).unwrap();
    let access = fs::File::open(&a.config);
    let explicit = world.resolve(Some(&a.config), Some(&a.root));
    let registered = world.resolve(None, Some(&a.root));
    fs::set_permissions(&a.config, original).unwrap();

    // Privileged users and volumes that ignore mode bits can still open it.
    if access.is_ok() {
        return;
    }
    assert_eq!(
        access.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(explicit.is_err(), "an explicit config must be readable");
    assert!(registered.is_err(), "a registered config must be readable");
    assert_eq!(world.resolve(None, Some(&a.root)).unwrap().root, a.config);
}
