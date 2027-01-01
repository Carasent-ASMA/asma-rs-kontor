//! Process-scoped trial isolation and the `kontor config trial run` launcher.
//!
//! A trial receives separate HOME, XDG homes, Paseo home, temporary directory,
//! registration state, configuration copy and loopback port. Every path is
//! validated inside one private KONTOR_TRIAL_ROOT; the root is removed after
//! the child exits unless `--keep` was given.

use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use clap::{Arg, ArgAction, ArgMatches, Command as ClapCommand, ValueHint};
use kontor_config::trial::{TRIAL_PORT_ENV, Trial};

use crate::output::{self, ExitClass};

const LIVE_PORT: u16 = 7717;

pub(crate) fn command() -> ClapCommand {
    ClapCommand::new("trial")
        .about("Run one command in an isolated configuration and version trial.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            ClapCommand::new("run")
                .about("Run a program with isolated homes, storage, configuration and port.")
                .arg(
                    Arg::new("root")
                        .long("root")
                        .value_name("DIR")
                        .value_hint(ValueHint::DirPath)
                        .action(ArgAction::Set)
                        .help("Private empty trial directory; defaults to a fresh temporary directory"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .value_hint(ValueHint::DirPath)
                        .action(ArgAction::Set)
                        .help("Configuration folder copied into the trial; defaults to a copy of KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("port")
                        .long("port")
                        .value_name("PORT")
                        .value_parser(clap::value_parser!(u16))
                        .action(ArgAction::Set)
                        .help("Separate loopback port for the trial; defaults to a free port"),
                )
                .arg(
                    Arg::new("keep")
                        .long("keep")
                        .action(ArgAction::SetTrue)
                        .help("Keep the trial directory after the program exits"),
                )
                .arg(
                    Arg::new("program")
                        .value_name("PROGRAM")
                        .required(true)
                        .num_args(1..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true)
                        .help("Program and arguments to run inside the trial"),
                ),
        )
}

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some(("run", command)) = matches.subcommand() else {
        output::note("config trial needs run");
        return ExitClass::Local;
    };
    let root_arg = command.get_one::<String>("root").map(PathBuf::from);
    let source = command
        .get_one::<String>("config_dir")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("KONTOR_CONFIG_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
    let requested_port = command.get_one::<u16>("port").copied();
    let keep = command.get_flag("keep");
    let program: Vec<&String> = command
        .get_many::<String>("program")
        .map(|values| values.collect())
        .unwrap_or_default();
    let Some((executable, arguments)) = program.split_first() else {
        output::note("config trial run needs a program");
        return ExitClass::Local;
    };

    match launch(
        root_arg.as_deref(),
        source.as_deref(),
        requested_port,
        executable,
        arguments,
        keep,
    ) {
        Ok(code) => ExitClass::Code(code),
        Err(problem) => {
            output::note(problem);
            ExitClass::Local
        }
    }
}

fn prepare_root(root_arg: Option<&Path>) -> Result<(PathBuf, bool), String> {
    if let Some(path) = root_arg {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err("--root must be an absolute path without parent traversal".to_owned());
        }
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(
                        "--root must name a real directory, not a symlink or file".to_owned()
                    );
                }
                let trial = Trial::at(path)?;
                if fs::read_dir(trial.root())
                    .map_err(|_| "trial root cannot be read".to_owned())?
                    .next()
                    .is_some()
                {
                    return Err("--root must be an empty directory".to_owned());
                }
                return Ok((trial.root().to_path_buf(), true));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let parent = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .ok_or_else(|| "--root needs an existing parent directory".to_owned())?;
                let parent_meta = fs::symlink_metadata(parent)
                    .map_err(|_| "--root needs an existing parent directory".to_owned())?;
                if parent_meta.file_type().is_symlink() && parent == Path::new("/") {
                    return Err("--root parent cannot be verified".to_owned());
                }
                let physical_parent = fs::canonicalize(parent)
                    .map_err(|_| "--root needs an existing parent directory".to_owned())?;
                if parent_meta.file_type().is_symlink() {
                    return Err("--root parent must be a real directory, not a symlink".to_owned());
                }
                let name = path
                    .file_name()
                    .ok_or_else(|| "--root needs a folder name".to_owned())?;
                let root = physical_parent.join(name);
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&root)
                    .map_err(|_| "--root could not be created".to_owned())?;
                fs::set_permissions(&root, fs::Permissions::from_mode(0o700))
                    .map_err(|_| "trial root permissions could not be set".to_owned())?;
                match Trial::at(&root) {
                    Ok(trial) => Ok((trial.root().to_path_buf(), false)),
                    Err(problem) => {
                        let _ = fs::remove_dir(&root);
                        Err(problem)
                    }
                }
            }
            Err(_) => Err("--root cannot be read".to_owned()),
        }
    } else {
        let temp = tempfile::Builder::new()
            .prefix("kontor-trial-")
            .tempdir_in(std::env::temp_dir())
            .map_err(|_| "trial root could not be created".to_owned())?;
        let path = temp.path().to_path_buf();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
            .map_err(|_| "trial root permissions could not be set".to_owned())?;
        let trial = Trial::at(&path)?;
        let kept = trial.root().to_path_buf();
        let path = temp.keep();
        if path != kept {
            // Canonicalize through the same physical spelling used by Trial.
            return Ok((kept, false));
        }
        Ok((kept, false))
    }
}

fn prepare_layout(trial: &Trial) -> Result<(), String> {
    for directory in [
        trial.root().to_path_buf(),
        trial.home(),
        trial.root().join("xdg"),
        trial.xdg_config_home(),
        trial.xdg_state_home(),
        trial.xdg_data_home(),
        trial.xdg_cache_home(),
        trial.paseo_home(),
        trial.temp_dir(),
    ] {
        if directory == trial.root() {
            continue;
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .map_err(|_| "trial layout could not be created".to_owned())?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .map_err(|_| "trial layout permissions could not be set".to_owned())?;
    }
    Ok(())
}

fn copy_config(source: &Path, target: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|_| "trial config folder does not exist or cannot be read".to_owned())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("trial config folder must be a real directory, not a link".to_owned());
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(target)
        .map_err(|_| "trial config copy could not be created".to_owned())?;
    copy_tree(source, target)?;
    Ok(())
}

fn copy_tree(source: &Path, target: &Path) -> Result<(), String> {
    for entry in
        fs::read_dir(source).map_err(|_| "trial config folder could not be read".to_owned())?
    {
        let entry = entry.map_err(|_| "trial config folder could not be read".to_owned())?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        let metadata = fs::symlink_metadata(&from)
            .map_err(|_| "trial config entry could not be read".to_owned())?;
        if metadata.file_type().is_symlink() {
            return Err("trial config copy refuses symlinks".to_owned());
        }
        if metadata.is_dir() {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&to)
                .map_err(|_| "trial config copy could not be created".to_owned())?;
            copy_tree(&from, &to)?;
        } else if metadata.is_file() {
            fs::copy(&from, &to)
                .map_err(|_| "trial config copy could not be written".to_owned())?;
            let mode = metadata.permissions().mode() & 0o600 | 0o400;
            fs::set_permissions(&to, fs::Permissions::from_mode(mode))
                .map_err(|_| "trial config copy permissions could not be set".to_owned())?;
        } else {
            return Err("trial config copy refuses special files".to_owned());
        }
    }
    Ok(())
}

fn select_port(requested: Option<u16>) -> Result<u16, String> {
    let port = if let Some(port) = requested {
        if port == 0 || port == LIVE_PORT {
            return Err("trial port must be a non-zero port other than the live 7717".to_owned());
        }
        port
    } else {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|_| "a free trial port could not be selected".to_owned())?;
        let port = listener
            .local_addr()
            .map_err(|_| "a free trial port could not be selected".to_owned())?
            .port();
        if port == LIVE_PORT {
            return Err("a free trial port could not be selected".to_owned());
        }
        port
    };
    TcpListener::bind(("127.0.0.1", port))
        .map_err(|_| "trial port is already in use".to_owned())?;
    Ok(port)
}

fn launch(
    root_arg: Option<&Path>,
    source: Option<&Path>,
    requested_port: Option<u16>,
    executable: &str,
    arguments: &[&String],
    keep: bool,
) -> Result<u8, String> {
    // Validate all inputs before creating the root, so a refused launch leaves nothing.
    let source = source.filter(|path| !path.as_os_str().is_empty());
    if let Some(source) = source {
        if !source.is_absolute() {
            return Err("--config-dir must be an absolute path in trial mode".to_owned());
        }
    }
    let port = select_port(requested_port)?;
    let (root, _existed) = prepare_root(root_arg)?;
    let trial = Trial::at(&root)?;
    let result = (|| -> Result<u8, String> {
        prepare_layout(&trial)?;
        let config_target = trial.config_dir();
        let selected_config = if let Some(source) = source {
            copy_config(source, &config_target)?;
            Some(config_target)
        } else {
            None
        };
        let mut command = Command::new(executable);
        command.args(arguments);
        for key in [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "PASEO_HOME",
            "TMPDIR",
            "KONTOR_CONFIG_DIR",
            "KONTOR_TRIAL_ROOT",
            "KONTOR_TRIAL_PORT",
            "KONTOR_PLUGIN_STATE_ROOT",
            "KONTOR_PLUGIN_PASEO_HOME",
            "KONTOR_PLUGIN_PASEO_HOST",
            "KONTOR_PLUGIN_READ_SOURCES",
            "KONTOR_PLUGIN_ASMA_WORKSPACE",
            "KONTOR_ATTENTION_TEAMS_URL",
            "KONTOR_ATTENTION_MENTIONS",
            "PASEO_AGENT_ID",
            "KONTOR_AUTH",
            "KONTOR_TOKEN",
            "KONTOR_API_TOKEN",
            "KONTOR_ADMIN_TOKEN",
            "KONTOR_OPERATOR_TOKEN",
            "KONTOR_BASE_URL",
            "KONTOR_STATE_ROOT",
            "KONTOR_PLUGIN_TOKENOMICS_ROOT",
        ] {
            command.env_remove(key);
        }
        for (key, value) in trial.child_environment(port) {
            command.env(key, value);
        }
        if let Some(selected) = &selected_config {
            command.env("KONTOR_CONFIG_DIR", selected);
        }
        let status = command.status().map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                "trial program could not be found".to_owned()
            } else {
                "trial program could not be started".to_owned()
            }
        })?;
        code(status)
    })();
    if !keep {
        if let Err(_problem) = fs::remove_dir_all(&root) {
            output::note("the trial directory could not be removed");
            return Err("the trial directory could not be removed".to_owned());
        }
    }
    result
}

fn code(status: std::process::ExitStatus) -> Result<u8, String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(code) = status.code() {
            return u8::try_from(code)
                .map_err(|_| "trial program returned an invalid exit code".to_owned());
        }
        if status.signal().is_some() {
            return Ok(1);
        }
        return Err("trial program ended without an exit code".to_owned());
    }
    #[cfg(not(unix))]
    {
        status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .ok_or_else(|| "trial program returned an invalid exit code".to_owned())
    }
}

fn guard_path_arguments(
    trial: &Trial,
    matches: &ArgMatches,
    path: &mut Vec<String>,
) -> Result<(), String> {
    if path.len() == 3 && path[0] == "config" && path[1] == "trial" && path[2] == "run" {
        return Err("nested `kontor config trial run` is not allowed inside a trial".to_owned());
    }
    for name in [
        "config_dir",
        "paseo_home",
        "against",
        "repository",
        "shared_fleet",
        "root",
    ] {
        let mut values: Vec<String> = Vec::new();
        if let Ok(Some(value)) = matches.try_get_one::<String>(name) {
            values.push(value.clone());
        }
        if let Ok(Some(items)) = matches.try_get_many::<String>(name) {
            for item in items {
                let value = item.to_string();
                if !values.contains(&value) {
                    values.push(value);
                }
            }
        }
        for value in values {
            trial.path_under(Path::new(&value), &format!("--{}", name.replace('_', "-")))?;
        }
    }
    if let Some((name, sub)) = matches.subcommand() {
        path.push(name.to_owned());
        let result = guard_path_arguments(trial, sub, path);
        path.pop();
        result?;
    }
    Ok(())
}

/// Refuse trial processes that point state or base URLs at live locations.
pub(crate) fn guard_matches(matches: &ArgMatches) -> Result<(), String> {
    let Some(trial) = Trial::from_env()? else {
        return Ok(());
    };
    trial.ensure_environment_isolated(|name| std::env::var_os(name))?;
    if let Some(state_root) = matches.get_one::<String>("state_root") {
        trial.path_under(Path::new(state_root), "--state-root")?;
    }
    if let Some(base_url) = matches.get_one::<String>("base_url") {
        let parsed = url::Url::parse(base_url)
            .map_err(|_| "--base-url is invalid in trial mode".to_owned())?;
        if parsed.scheme() != "http"
            || !matches!(
                parsed.host_str(),
                Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
            )
        {
            return Err("trial --base-url must name a loopback HTTP endpoint".to_owned());
        }
        let port = parsed.port().unwrap_or(80);
        if port == LIVE_PORT {
            return Err("trial --base-url must not use the live 7717 port".to_owned());
        }
        if let Some(expected) = std::env::var_os(TRIAL_PORT_ENV) {
            let expected = expected
                .to_string_lossy()
                .parse::<u16>()
                .map_err(|_| "KONTOR_TRIAL_PORT must be a port".to_owned())?;
            if port != expected {
                return Err("trial --base-url must use KONTOR_TRIAL_PORT".to_owned());
            }
        }
    }
    guard_path_arguments(&trial, matches, &mut Vec::new())
}
