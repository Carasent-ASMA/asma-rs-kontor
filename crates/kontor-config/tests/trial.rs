//! Trial root isolation validation and live-alias refusal.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use kontor_config::trial::{TRIAL_PORT_ENV, TRIAL_ROOT_ENV, Trial};

struct World {
    _temp: tempfile::TempDir,
    base: PathBuf,
    home: PathBuf,
    state: PathBuf,
    config: PathBuf,
    root: PathBuf,
}

impl World {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let home = base.join("live-home");
        let state = home.join(".local/state");
        let config = base.join("live-config");
        let root = base.join("trial-root");
        for path in [&home, &state, &config] {
            fs::create_dir_all(path).unwrap();
        }
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            _temp: temp,
            base,
            home,
            state,
            config,
            root,
        }
    }

    fn lookup(&self, root: Option<&Path>) -> impl Fn(&str) -> Option<OsString> {
        let home = self.home.clone();
        let state = self.state.clone();
        let config = self.config.clone();
        let root = root.map(Path::to_path_buf);
        move |name| match name {
            TRIAL_ROOT_ENV => root.as_ref().map(|path| path.as_os_str().to_os_string()),
            "HOME" => Some(home.as_os_str().to_os_string()),
            "XDG_STATE_HOME" => Some(state.as_os_str().to_os_string()),
            "KONTOR_CONFIG_DIR" => Some(config.as_os_str().to_os_string()),
            _ => None,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

#[test]
fn trial_root_is_optional_absolute_private_and_never_a_live_alias() {
    let world = World::new();
    assert!(Trial::from_lookup(world.lookup(None)).unwrap().is_none());
    let trial = Trial::from_lookup(world.lookup(Some(&world.root)))
        .unwrap()
        .expect("valid trial root");
    assert_eq!(trial.root(), world.root.canonicalize().unwrap());
    assert_eq!(trial.home(), trial.root().join("home"));

    // Relative, missing, file and symlinked roots refuse.
    let relative = Path::new("relative-trial");
    assert!(Trial::from_lookup(world.lookup(Some(relative))).is_err());
    let missing = world.base.join("missing-root");
    assert!(Trial::from_lookup(world.lookup(Some(&missing))).is_err());
    let file = world.base.join("a-file");
    fs::write(&file, "x").unwrap();
    assert!(Trial::from_lookup(world.lookup(Some(&file))).is_err());
    let link = world.base.join("trial-link");
    symlink(&world.root, &link).unwrap();
    assert!(Trial::from_lookup(world.lookup(Some(&link))).is_err());

    // Group/other-writable roots refuse.
    fs::set_permissions(&world.root, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(Trial::from_lookup(world.lookup(Some(&world.root))).is_err());
    fs::set_permissions(&world.root, fs::Permissions::from_mode(0o700)).unwrap();

    // A root equal to live HOME, state or config, inside live state, or an
    // ancestor of live home refuses, including through an alias spelling.
    let alias_lookup = world.lookup(Some(&world.home));
    let trial = Trial::from_lookup(|name| {
        if name == TRIAL_ROOT_ENV {
            Some(world.home.as_os_str().to_os_string())
        } else {
            alias_lookup(name)
        }
    });
    assert!(trial.is_err());
    let inside_state = world.state.join("trial");
    fs::create_dir_all(&inside_state).unwrap();
    fs::set_permissions(&inside_state, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(Trial::from_lookup(world.lookup(Some(&inside_state))).is_err());
    let ancestor = world.base.as_path();
    assert!(Trial::from_lookup(world.lookup(Some(ancestor))).is_err());
}

#[test]
fn trial_paths_and_environment_stay_inside_the_root_and_refuse_escapes() {
    let world = World::new();
    let trial = Trial::from_lookup(world.lookup(Some(&world.root)))
        .unwrap()
        .unwrap();
    let home = trial.home();
    fs::create_dir(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();

    let state_root = world.path("realm");
    assert_eq!(
        trial.path_under(&state_root, "--state-root").unwrap(),
        world.root.canonicalize().unwrap().join("realm")
    );
    let live_state = world.state.join("realm");
    assert!(trial.path_under(&live_state, "--state-root").is_err());
    assert!(trial.path_under(&world.config, "config").is_err());
    assert!(trial.path_under(Path::new("relative"), "config").is_err());
    assert!(trial.path_under(&world.path("a/../b"), "config").is_err());
    let escape = world.path("escape");
    symlink(&world.base, &escape).unwrap();
    assert!(trial.path_under(&escape, "config").is_err());
    let escaping_child = world.path("escape/child");
    assert!(trial.path_under(&escaping_child, "config").is_err());

    let outside_home = trial.ensure_environment_isolated(|name| match name {
        "HOME" => Some(world.home.clone().into_os_string()),
        _ => None,
    });
    assert!(outside_home.is_err());
    let isolated = trial.ensure_environment_isolated(|name| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "XDG_STATE_HOME" => Some(trial.xdg_state_home().into_os_string()),
        "KONTOR_CONFIG_DIR" => Some(trial.config_dir().into_os_string()),
        "TMPDIR" => Some(trial.temp_dir().into_os_string()),
        _ => None,
    });
    assert!(isolated.is_ok());
    let missing_tmp = trial.ensure_environment_isolated(|name| match name {
        "HOME" => Some(home.clone().into_os_string()),
        _ => None,
    });
    assert!(missing_tmp.is_err());
    assert!(!trial.child_environment(8123).is_empty());
    assert_eq!(TRIAL_PORT_ENV, "KONTOR_TRIAL_PORT");
}
