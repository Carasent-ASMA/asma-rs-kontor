//! Process-scoped trial isolation for configuration and version tests.
//!
//! `KONTOR_TRIAL_ROOT` names one private directory that owns every writable
//! home, state, registration, activation and temporary location for a trial
//! process and its children. Explicit paths outside that root are refused, as
//! are symlink aliases, live home/state/config locations and a shared port.
//! Trial mode never writes a persistent switch or removes live state.

use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Environment variable naming the absolute trial root directory.
pub const TRIAL_ROOT_ENV: &str = "KONTOR_TRIAL_ROOT";
/// Environment variable carrying the separate loopback port selected for a trial daemon.
pub const TRIAL_PORT_ENV: &str = "KONTOR_TRIAL_PORT";

/// One validated trial root and its derived isolation layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    root: PathBuf,
}

impl Trial {
    /// Validate the current process trial root, if trial mode is enabled.
    ///
    /// # Errors
    /// Refuses a relative, missing, linked, writable-by-others or live-aliasing root.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    /// Validate one explicit root path against the current process live locations.
    ///
    /// # Errors
    /// Refuses a relative, missing, linked, writable-by-others or live-aliasing root.
    pub fn at(path: &Path) -> Result<Self, String> {
        let path = path.to_path_buf();
        let lookup = move |name: &str| -> Option<OsString> {
            if name == TRIAL_ROOT_ENV {
                Some(path.clone().into_os_string())
            } else {
                std::env::var_os(name)
            }
        };
        Self::from_lookup(lookup)?
            .ok_or_else(|| "KONTOR_TRIAL_ROOT must name an existing directory".to_owned())
    }

    /// Validate a trial root against an injected environment lookup.
    ///
    /// # Errors
    /// Refuses a relative, missing, linked, writable-by-others or live-aliasing root.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<OsString>) -> Result<Option<Self>, String> {
        let Some(raw) = lookup(TRIAL_ROOT_ENV).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let path = PathBuf::from(&raw);
        if !path.is_absolute() {
            return Err("KONTOR_TRIAL_ROOT must be an absolute path".to_owned());
        }
        if path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        {
            return Err("KONTOR_TRIAL_ROOT must not contain parent traversal".to_owned());
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| "KONTOR_TRIAL_ROOT must name an existing directory".to_owned())?;
        if metadata.file_type().is_symlink() {
            return Err("KONTOR_TRIAL_ROOT must not be a symlink".to_owned());
        }
        if !metadata.is_dir() {
            return Err("KONTOR_TRIAL_ROOT must name an existing directory".to_owned());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if metadata.mode() & 0o022 != 0 {
                return Err("KONTOR_TRIAL_ROOT must not be writable by group or others".to_owned());
            }
        }
        let root = physical(&path)
            .ok_or_else(|| "KONTOR_TRIAL_ROOT cannot be verified as a real directory".to_owned())?;
        if !root.is_dir() {
            return Err("KONTOR_TRIAL_ROOT must name an existing directory".to_owned());
        }
        refuse_live_alias(&root, &lookup)?;
        Ok(Some(Self { root }))
    }

    /// The canonical physical trial root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The private trial home directory.
    #[must_use]
    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// The private trial XDG config directory.
    #[must_use]
    pub fn xdg_config_home(&self) -> PathBuf {
        self.root.join("xdg/config")
    }

    /// The private trial XDG state directory.
    #[must_use]
    pub fn xdg_state_home(&self) -> PathBuf {
        self.root.join("xdg/state")
    }

    /// The private trial XDG data directory.
    #[must_use]
    pub fn xdg_data_home(&self) -> PathBuf {
        self.root.join("xdg/data")
    }

    /// The private trial XDG cache directory.
    #[must_use]
    pub fn xdg_cache_home(&self) -> PathBuf {
        self.root.join("xdg/cache")
    }

    /// The private trial Paseo home and plugin activation directory.
    #[must_use]
    pub fn paseo_home(&self) -> PathBuf {
        self.root.join("paseo")
    }

    /// The private trial temporary directory.
    #[must_use]
    pub fn temp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// The private trial copy of editable configuration, when supplied.
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    /// Require one path to resolve inside the trial root.
    ///
    /// Missing paths are checked through their nearest existing ancestor, so a
    /// not-yet-created state root is accepted only below the real trial root.
    /// Existing final symlinks and aliases escaping the root are refused.
    ///
    /// # Errors
    /// Returns one short diagnostic naming the setting and the trial root rule.
    pub fn path_under(&self, path: &Path, setting: &str) -> Result<PathBuf, String> {
        if !path.is_absolute() {
            return Err(format!(
                "{setting} must be an absolute path inside the trial root"
            ));
        }
        if path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(format!(
                "{setting} must not contain parent traversal in trial mode"
            ));
        }
        let candidate = resolve_physical(path)
            .ok_or_else(|| format!("{setting} cannot be resolved inside the trial root"))?;
        if !candidate.starts_with(&self.root) {
            return Err(format!(
                "{setting} must stay inside KONTOR_TRIAL_ROOT in trial mode"
            ));
        }
        Ok(candidate)
    }

    /// Require the process environment homes and storage to sit inside this trial root.
    ///
    /// # Errors
    /// Refuses missing or live-aliasing HOME/XDG/PASEO/plugin locations.
    pub fn ensure_environment_isolated(
        &self,
        lookup: impl Fn(&str) -> Option<OsString>,
    ) -> Result<(), String> {
        let home = lookup("HOME")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "trial mode requires HOME inside KONTOR_TRIAL_ROOT".to_owned())?;
        let home = PathBuf::from(home);
        let resolved = self.path_under(&home, "HOME")?;
        if resolved == self.root {
            return Err("HOME must name a separate folder inside KONTOR_TRIAL_ROOT".to_owned());
        }
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "PASEO_HOME",
            "KONTOR_PLUGIN_STATE_ROOT",
            "KONTOR_PLUGIN_PASEO_HOME",
        ] {
            if let Some(value) = lookup(name).filter(|value| !value.is_empty()) {
                let path = PathBuf::from(value);
                let resolved = self.path_under(&path, name)?;
                if resolved == self.root {
                    return Err(format!(
                        "{name} must name a separate folder inside KONTOR_TRIAL_ROOT"
                    ));
                }
            }
        }
        if let Some(value) = lookup("KONTOR_CONFIG_DIR").filter(|value| !value.is_empty()) {
            let _ = self.path_under(Path::new(&value), "KONTOR_CONFIG_DIR")?;
        }
        let temp = lookup("TMPDIR")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "trial mode requires TMPDIR inside KONTOR_TRIAL_ROOT".to_owned())?;
        let resolved = self.path_under(Path::new(&temp), "TMPDIR")?;
        if resolved == self.root {
            return Err("TMPDIR must name a separate folder inside KONTOR_TRIAL_ROOT".to_owned());
        }
        Ok(())
    }

    /// Environment pairs exported to a trial child process.
    #[must_use]
    pub fn child_environment(&self, port: u16) -> Vec<(&'static str, OsString)> {
        vec![
            ("HOME", self.home().into_os_string()),
            ("XDG_CONFIG_HOME", self.xdg_config_home().into_os_string()),
            ("XDG_STATE_HOME", self.xdg_state_home().into_os_string()),
            ("XDG_DATA_HOME", self.xdg_data_home().into_os_string()),
            ("XDG_CACHE_HOME", self.xdg_cache_home().into_os_string()),
            ("PASEO_HOME", self.paseo_home().into_os_string()),
            ("TMPDIR", self.temp_dir().into_os_string()),
            (TRIAL_ROOT_ENV, self.root.clone().into_os_string()),
            (TRIAL_PORT_ENV, OsString::from(port.to_string())),
        ]
    }
}

/// Resolve one path to its physical spelling, including an absent final path
/// whose nearest existing ancestor is real.
fn physical(path: &Path) -> Option<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut tail: Vec<OsString> = Vec::new();
    loop {
        match fs::symlink_metadata(&existing) {
            Ok(metadata) if tail.is_empty() => {
                if metadata.file_type().is_symlink() {
                    return None;
                }
                return fs::canonicalize(&existing).ok();
            }
            Ok(_) => {
                let mut resolved = fs::canonicalize(&existing).ok()?;
                for part in tail.iter().rev() {
                    resolved.push(part);
                }
                return Some(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = existing.file_name()?.to_os_string();
                if !existing.pop() {
                    return None;
                }
                tail.push(name);
            }
            Err(_) => return None,
        }
    }
}

fn resolve_physical(path: &Path) -> Option<PathBuf> {
    physical(path)
}

fn account_home() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        let uid = rustix::process::geteuid().as_raw();
        let text = fs::read_to_string("/etc/passwd").ok()?;
        for line in text.lines() {
            let fields: Vec<&str> = line.split(':').collect();
            if fields.len() >= 6 && fields[2].parse::<u32>().ok() == Some(uid) {
                let home = PathBuf::from(fields[5]);
                if home.is_absolute() {
                    return Some(home);
                }
            }
        }
    }
    None
}

fn env_path(lookup: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    lookup(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .and_then(|path| physical(&path).or(Some(path)))
}

fn refuse_live_alias(
    root: &Path,
    lookup: &impl Fn(&str) -> Option<OsString>,
) -> Result<(), String> {
    let env_home = env_path(lookup, "HOME");
    if env_home.as_deref() == Some(root) {
        return Err("KONTOR_TRIAL_ROOT must not equal the live home".to_owned());
    }
    // A child of an already isolated trial has HOME at <root>/home, the
    // exact layout the launcher and `Trial::child_environment` produce. Any
    // other path inside the root (including an ancestor containing the live
    // home) is refused.
    let isolated = env_home.as_deref() == Some(root.join("home").as_path());
    if !isolated
        && env_home
            .as_deref()
            .is_some_and(|home| home.starts_with(root))
    {
        return Err("KONTOR_TRIAL_ROOT must not equal or contain the live home".to_owned());
    }
    if let Some(real_home) = account_home().and_then(|path| physical(&path).or(Some(path))) {
        if root == real_home || root.starts_with(&real_home) || real_home.starts_with(root) {
            return Err("KONTOR_TRIAL_ROOT must not alias or overlap the live home".to_owned());
        }
    }
    if !isolated {
        let home = env_home;
        let state = env_path(lookup, "XDG_STATE_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".local/state")));
        let config = env_path(lookup, "XDG_CONFIG_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".config")));
        let data = env_path(lookup, "XDG_DATA_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".local/share")));
        let cache = env_path(lookup, "XDG_CACHE_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".cache")));
        let paseo = env_path(lookup, "PASEO_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".paseo")));
        let selected_config = env_path(lookup, "KONTOR_CONFIG_DIR");
        if let Some(home) = home {
            if root == home || home.starts_with(root) {
                return Err("KONTOR_TRIAL_ROOT must not equal or contain the live home".to_owned());
            }
        }
        for (name, live) in [
            ("state", state),
            ("config", config),
            ("data", data),
            ("cache", cache),
            ("paseo", paseo),
            ("config folder", selected_config),
        ] {
            if let Some(live) = live
                && (root == live || root.starts_with(&live) || live.starts_with(root))
            {
                return Err(format!(
                    "KONTOR_TRIAL_ROOT must not alias or overlap the live {name} location"
                ));
            }
        }
        return Ok(());
    }
    // Already isolated child: every explicit location must stay inside the root.
    for name in [
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "PASEO_HOME",
        "KONTOR_CONFIG_DIR",
        "TMPDIR",
    ] {
        if let Some(value) = lookup(name).filter(|value| !value.is_empty()) {
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err(format!(
                    "{name} must be an absolute path inside KONTOR_TRIAL_ROOT"
                ));
            }
            let Some(real) = physical(&path) else {
                return Err(format!(
                    "{name} cannot be resolved inside KONTOR_TRIAL_ROOT"
                ));
            };
            if real != *root && !real.starts_with(root) {
                return Err(format!("{name} must stay inside KONTOR_TRIAL_ROOT"));
            }
        }
    }
    Ok(())
}
