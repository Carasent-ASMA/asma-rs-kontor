//! Offline configuration inspection, validation, comparison and activation
//! commands.
//!
//! `kontor config resolve` is the shared JSON interface for non-Rust
//! consumers such as the ASMA compatibility entry point and service
//! bootstrap. The remaining commands build on the same resolver and the
//! existing workflow and plugin operations:
//!
//! * `show` and `status` report effective hashes, private references and
//!   component drift without exposing settings content or secrets.
//! * `validate` parses the editable YAML and checks required files and launch
//!   setting consistency.
//! * `diff` compares editable files or component references by hash only.
//! * `bind` hands enrollment to `kontor-fleet bind`.
//! * `apply` and `rollback` prepare an explicit digest-qualified plan and then
//!   run the existing `kontor-fleet` and session-prompt operations.
//!
//! Every read is offline: no credential file is opened, no project login
//! environment file is loaded and no daemon or network connection is made.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::{Arg, ArgAction, ArgMatches, Command as ClapCommand, ValueHint};
use kontor_config::settings::{
    self, MAX_SETTINGS_BYTES, SettingsFile, all_settings, fleet_reference, sha256_hex,
    snapshot_digest, snapshot_files,
};
use serde_json::{Value, json};

use crate::output::{self, ExitClass};

const PROMPTS_STATE: &str = "plugin-state/kontor/session-prompts-v1";
const SESSION_PROMPTS: &str = "packs/session-prompts.yml";
const LIVE_PORT: u16 = 7717;

pub(crate) fn group() -> ClapCommand {
    ClapCommand::new("config")
        .about("Inspect, validate, compare and activate the selected project configuration.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(resolve_command())
        .subcommand(
            ClapCommand::new("show")
                .about("Show the selected configuration, effective hashes and private references.")
                .arg(config_dir_arg()),
        )
        .subcommand(
            ClapCommand::new("status")
                .about("Report component status, drift and pending restarts offline.")
                .arg(config_dir_arg())
                .arg(paseo_home_arg()),
        )
        .subcommand(
            ClapCommand::new("validate")
                .about("Validate the selected configuration and launch settings without changes.")
                .arg(config_dir_arg()),
        )
        .subcommand(
            ClapCommand::new("diff")
                .about("Compare editable settings or component references by hash.")
                .arg(config_dir_arg())
                .arg(
                    Arg::new("against")
                        .long("against")
                        .value_name("PATH")
                        .value_hint(ValueHint::DirPath)
                        .action(ArgAction::Set)
                        .help("Another configuration folder to compare by file hash"),
                ),
        )
        .subcommand(bind_command())
        .subcommand(apply_command())
        .subcommand(rollback_command())
        .subcommand(crate::trial::command())
}

fn config_dir_arg() -> Arg {
    Arg::new("config_dir")
        .long("config-dir")
        .value_name("PATH")
        .value_hint(ValueHint::DirPath)
        .action(ArgAction::Set)
        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR")
}

fn paseo_home_arg() -> Arg {
    Arg::new("paseo_home")
        .long("paseo-home")
        .value_name("DIR")
        .value_hint(ValueHint::DirPath)
        .action(ArgAction::Set)
        .help("Paseo home used for prompt activation records; defaults to $PASEO_HOME or ~/.paseo")
}

fn resolve_command() -> ClapCommand {
    ClapCommand::new("resolve")
        .about("Resolve the selected configuration folder as JSON.")
        .arg(config_dir_arg())
}

fn bind_command() -> ClapCommand {
    ClapCommand::new("bind")
        .about("Register a project config folder using `kontor-fleet bind`.")
        .arg(config_dir_arg())
        .arg(
            Arg::new("repository")
                .long("repository")
                .value_name("PATH")
                .value_hint(ValueHint::DirPath)
                .action(ArgAction::Set)
                .help("Approved Git repository holding the config folder"),
        )
        .arg(
            Arg::new("shared_fleet")
                .long("shared-fleet")
                .value_name("PATH")
                .value_hint(ValueHint::FilePath)
                .action(ArgAction::Set)
                .help("Shared local fleet file"),
        )
        .arg(
            Arg::new("branch")
                .long("branch")
                .value_name("BRANCH")
                .action(ArgAction::Set)
                .help("Approved branch for a repository binding"),
        )
        .arg(
            Arg::new("rebind")
                .long("rebind")
                .action(ArgAction::SetTrue)
                .help("Explicitly replace an existing binding for the same project"),
        )
}

fn apply_command() -> ClapCommand {
    ClapCommand::new("apply")
        .about(
            "Plan and apply the edited configuration through existing fleet and prompt operations.",
        )
        .arg(config_dir_arg())
        .arg(paseo_home_arg())
        .arg(
            Arg::new("yes")
                .long("yes")
                .value_name("DIGEST")
                .action(ArgAction::Set)
                .help("Apply exactly the plan digest an earlier run printed"),
        )
        .arg(
            Arg::new("paseo_project")
                .long("paseo-project")
                .value_name("ID")
                .action(ArgAction::Append)
                .help("Also bind this Paseo project to the selected project's prompts"),
        )
        .arg(
            Arg::new("prompt_revision")
                .long("prompt-revision")
                .value_name("SHA256")
                .action(ArgAction::Set)
                .help("Require this exact session prompt revision in the plan"),
        )
        .arg(
            Arg::new("expected_prompt_active")
                .long("expected-prompt-active")
                .value_name("SHA256|none")
                .action(ArgAction::Set)
                .help("Require the active prompt revision to still be this value"),
        )
}

fn rollback_command() -> ClapCommand {
    ClapCommand::new("rollback")
        .about("Restore a retained configuration snapshot or prompt revision with a verified plan.")
        .arg(config_dir_arg())
        .arg(paseo_home_arg())
        .arg(
            Arg::new("yes")
                .long("yes")
                .value_name("DIGEST")
                .action(ArgAction::Set)
                .help("Apply exactly the rollback plan digest an earlier run printed"),
        )
        .arg(
            Arg::new("snapshot")
                .long("snapshot")
                .value_name("SHA256")
                .action(ArgAction::Set)
                .help("Retained local configuration snapshot digest to restore"),
        )
        .arg(
            Arg::new("prompt_revision")
                .long("prompt-revision")
                .value_name("SHA256|builtin")
                .action(ArgAction::Set)
                .help("Retained session prompt revision, or builtin, to point back to"),
        )
        .arg(
            Arg::new("expected_prompt_active")
                .long("expected-prompt-active")
                .value_name("SHA256|none")
                .action(ArgAction::Set)
                .help("Require the active prompt revision to still be this value"),
        )
}

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some((name, command)) = matches.subcommand() else {
        output::note("config needs a command, such as show or resolve");
        return ExitClass::Local;
    };
    let flag = command
        .try_get_one::<String>("config_dir")
        .ok()
        .flatten()
        .map(Path::new);
    let result = match name {
        "resolve" => resolve(flag).and_then(|document| emit_json(&document)),
        "show" => show(flag),
        "status" => {
            let paseo = command
                .try_get_one::<String>("paseo_home")
                .ok()
                .flatten()
                .map(PathBuf::from);
            status(flag, paseo)
        }
        "validate" => validate(flag),
        "diff" => {
            let against = command
                .try_get_one::<String>("against")
                .ok()
                .flatten()
                .map(PathBuf::from);
            diff(flag, against)
        }
        "bind" => return bind(command, flag),
        "apply" => {
            let paseo = command
                .try_get_one::<String>("paseo_home")
                .ok()
                .flatten()
                .map(PathBuf::from);
            let projects: Vec<String> = command
                .get_many::<String>("paseo_project")
                .map(|values| values.cloned().collect())
                .unwrap_or_default();
            let options = ApplyOptions {
                yes: command.get_one::<String>("yes").cloned(),
                paseo_home: paseo,
                paseo_projects: projects,
                prompt_revision: command.get_one::<String>("prompt_revision").cloned(),
                expected_prompt_active: command
                    .get_one::<String>("expected_prompt_active")
                    .cloned(),
            };
            apply(flag, &options)
        }
        "rollback" => {
            let paseo = command
                .try_get_one::<String>("paseo_home")
                .ok()
                .flatten()
                .map(PathBuf::from);
            let options = RollbackOptions {
                yes: command.get_one::<String>("yes").cloned(),
                paseo_home: paseo,
                snapshot: command.get_one::<String>("snapshot").cloned(),
                prompt_revision: command.get_one::<String>("prompt_revision").cloned(),
                expected_prompt_active: command
                    .get_one::<String>("expected_prompt_active")
                    .cloned(),
            };
            rollback(flag, &options)
        }
        "trial" => return crate::trial::run(command),
        _ => {
            output::note("config needs a command, such as show or resolve");
            return ExitClass::Local;
        }
    };
    match result {
        Ok(code) => code,
        Err(problem) => {
            output::note(problem);
            ExitClass::Local
        }
    }
}

fn emit_json(document: &Value) -> Result<ExitClass, String> {
    let text = serde_json::to_string_pretty(document)
        .map_err(|_| "the document could not be rendered as JSON".to_owned())?;
    Ok(output::emit_plain(&format!("{text}\n")))
}

// ---------------------------------------------------------------------------
// Selection and effective settings
// ---------------------------------------------------------------------------

struct Context {
    root: PathBuf,
    project: kontor_config::ProjectIdentity,
    selection_json: Value,
    state_root: PathBuf,
    settings: Vec<SettingsFile>,
    settings_hash: String,
}

fn context(flag: Option<&Path>) -> Result<Context, String> {
    let selection = crate::selection::selected_resolution(flag)?;
    let project = selection
        .project
        .clone()
        .map_or_else(|| kontor_config::verify_project(&selection.root), Ok)?;
    let registration = selection.registration.as_ref().map(|registration| {
        json!({
            "record": registration.record_path.to_string_lossy(),
            "schema_version": registration.schema_version,
            "source": registration.source,
        })
    });
    let selection_json = json!({
        "schema_version": kontor_config::RESOLVER_INTERFACE_VERSION,
        "origin": selection.origin.as_str(),
        "config_dir": selection.root.to_string_lossy(),
        "project": {
            "key": project.key,
            "name": project.name,
            "identity": project.identity,
        },
        "registration": registration,
    });
    let state_root = selection
        .registration
        .as_ref()
        .and_then(|registration| {
            registration
                .record_path
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })
        .or_else(|| kontor_config::default_state_root().ok().flatten())
        .ok_or_else(|| "the project state root cannot be determined".to_owned())?;
    if let Some(trial) = kontor_config::trial::Trial::from_env()? {
        trial.ensure_environment_isolated(|name| std::env::var_os(name))?;
        trial.path_under(&selection.root, "selected config folder")?;
        trial.path_under(&state_root, "project state root")?;
    }
    let files = all_settings(&selection.root)?;
    let settings_hash = settings::settings_effective_hash(&files);
    Ok(Context {
        root: selection.root,
        project,
        selection_json,
        state_root,
        settings: files,
        settings_hash,
    })
}

fn settings_json(files: &[SettingsFile]) -> Value {
    let mut map = serde_json::Map::new();
    for file in files {
        map.insert(
            file.path.clone(),
            json!({"sha256": file.hash, "bytes": file.bytes}),
        );
    }
    Value::Object(map)
}

fn settings_plain(files: &[SettingsFile]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|file| (file.path.clone(), file.hash.clone()))
        .collect()
}

fn compare_settings(left: &[SettingsFile], right: &[SettingsFile]) -> Value {
    let left = settings_plain(left);
    let right = settings_plain(right);
    let mut added = serde_json::Map::new();
    let mut removed = serde_json::Map::new();
    let mut changed = serde_json::Map::new();
    for (path, hash) in &right {
        match left.get(path) {
            None => {
                added.insert(path.clone(), json!(hash));
            }
            Some(old) if old != hash => {
                changed.insert(path.clone(), json!({"before": old, "after": hash}));
            }
            Some(_) => {}
        }
    }
    for (path, hash) in &left {
        if !right.contains_key(path) {
            removed.insert(path.clone(), json!(hash));
        }
    }
    json!({
        "added": added,
        "removed": removed,
        "changed": changed,
        "identical": added.is_empty() && removed.is_empty() && changed.is_empty(),
    })
}

// ---------------------------------------------------------------------------
// Private references: snapshot selector, prompt activation, service launchd
// ---------------------------------------------------------------------------

fn project_dir(ctx: &Context) -> PathBuf {
    ctx.state_root
        .join("kontor")
        .join("projects")
        .join(&ctx.project.identity)
}

fn snapshot_status(ctx: &Context) -> Value {
    let current = match snapshot_digest(&ctx.root) {
        Ok(digest) => Some(digest),
        Err(problem) => {
            return json!({
                "selector": project_dir(ctx).join("selected").to_string_lossy(),
                "selected": null,
                "current_digest": null,
                "in_sync": false,
                "problem": problem,
            });
        }
    };
    let selector_path = project_dir(ctx).join("selected");
    let selector = read_selector(&selector_path);
    let selected_path = selector.as_ref().ok().and_then(Option::as_ref);
    let selected_digest = selected_path
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str())
        .map(str::to_owned);
    let selected_folder = selected_path.map(|path| path.to_string_lossy().into_owned());
    let in_sync = selected_digest.is_some() && selected_digest == current;
    let problem = selector.err();
    json!({
        "selector": selector_path.to_string_lossy(),
        "selected_folder": selected_folder,
        "selected": selected_digest,
        "current_digest": current,
        "in_sync": in_sync,
        "pending_sync": !in_sync && problem.is_none(),
        "problem": problem,
    })
}

fn read_selector(path: &Path) -> Result<Option<PathBuf>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("saved selection cannot be read".to_owned()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("saved selection must be a regular file".to_owned());
    }
    let text = fs::read_to_string(path).map_err(|_| "saved selection cannot be read".to_owned())?;
    let value = text.trim_end_matches('\n');
    if value.is_empty() || value.contains('\n') || value.contains('\r') {
        return Err("saved selection is not one path".to_owned());
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err("saved selection is not an absolute path".to_owned());
    }
    Ok(Some(path))
}

fn resolve_paseo_home(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(home) = explicit {
        if !home.is_absolute() {
            return Err("--paseo-home must be an absolute path".to_owned());
        }
        return Ok(home.to_path_buf());
    }
    if let Some(value) = std::env::var_os("PASEO_HOME").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err("PASEO_HOME must be an absolute path".to_owned());
        }
        return Ok(path);
    }
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| "HOME must be an absolute path".to_owned())?;
    Ok(home.join(".paseo"))
}

fn prompts_root(paseo_home: &Path) -> PathBuf {
    paseo_home.join(PROMPTS_STATE)
}

fn prompt_source_revision(ctx: &Context) -> Result<Option<String>, String> {
    let path = ctx.root.join(SESSION_PROMPTS);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("packs/session-prompts.yml cannot be read".to_owned()),
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err("packs/session-prompts.yml must be a regular file".to_owned());
            }
            if metadata.len() > MAX_SETTINGS_BYTES {
                return Err("packs/session-prompts.yml is too large to read".to_owned());
            }
            let bytes = fs::read(&path)
                .map_err(|_| "packs/session-prompts.yml cannot be read".to_owned())?;
            Ok(Some(sha256_hex(&bytes)))
        }
    }
}

fn read_json_file(path: &Path) -> Result<Option<Value>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("record cannot be read".to_owned()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("record must be a regular file".to_owned());
    }
    if metadata.len() > 256 * 1024 {
        return Err("record is too large".to_owned());
    }
    let bytes = fs::read(path).map_err(|_| "record cannot be read".to_owned())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| "record is not valid JSON".to_owned())
}

fn prompt_status(ctx: &Context, paseo_home: &Path) -> Value {
    let root = prompts_root(paseo_home);
    let key = &ctx.project.key;
    let active_path = root.join("projects").join(key).join("active.json");
    let source_result = prompt_source_revision(ctx);
    let source_problem = source_result.as_ref().err().cloned();
    let source_revision = source_result.ok().flatten();
    let active = match read_json_file(&active_path) {
        Ok(Some(value)) => {
            let revision = value
                .get("revision")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let previous = value
                .get("previous_revision")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let valid = value.get("schema_version").and_then(Value::as_u64) == Some(1)
                && value.get("project_key").and_then(Value::as_str) == Some(key.as_str())
                && revision.as_deref().is_some_and(is_sha256);
            if valid {
                json!({
                    "revision": revision,
                    "previous_revision": previous,
                    "config_dir": value.get("config_dir").cloned().unwrap_or(Value::Null),
                    "activated_at": value.get("activated_at").cloned().unwrap_or(Value::Null),
                    "matches_source": revision == source_revision,
                    "config_dir_current": value.get("config_dir").and_then(Value::as_str)
                        .map(Path::new) == Some(ctx.root.as_path()),
                })
            } else {
                json!({"problem": "activation record is not a schema_version 1 record for this project"})
            }
        }
        Ok(None) => Value::Null,
        Err(problem) => json!({"problem": problem}),
    };
    let mut bindings = Vec::new();
    let mut binding_problems = Vec::new();
    let bindings_dir = root.join("bindings");
    if let Ok(entries) = fs::read_dir(&bindings_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            match read_json_file(&path) {
                Ok(Some(value)) => {
                    if value.get("project_key").and_then(Value::as_str) == Some(key.as_str())
                        && value.get("schema_version").and_then(Value::as_u64) == Some(1)
                    {
                        if let Some(id) = value.get("paseo_project").and_then(Value::as_str) {
                            bindings.push(id.to_owned());
                        }
                    }
                }
                Ok(None) => {}
                Err(_) => binding_problems.push(
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("binding")
                        .to_owned(),
                ),
            }
        }
    }
    bindings.sort();
    let active_revision = active
        .get("revision")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let pending_activation =
        source_revision.is_some() && active_revision.is_none() && source_problem.is_none();
    json!({
        "state_dir": root.to_string_lossy(),
        "active": active,
        "active_revision": active_revision,
        "source_revision": source_revision,
        "pending_activation": pending_activation || (source_revision.is_some()
            && active_revision.is_some() && source_revision != active_revision),
        "paseo_projects": bindings,
        "binding_problems": binding_problems,
        "source_problem": source_problem,
    })
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn host_daemon_label(ctx: &Context) -> Result<Option<String>, String> {
    let path = ctx.root.join("host.yml");
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("host.yml cannot be read".to_owned()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("host.yml must be a regular file".to_owned());
    }
    if metadata.len() > MAX_SETTINGS_BYTES {
        return Err("host.yml is too large to read".to_owned());
    }
    let text = fs::read_to_string(&path).map_err(|_| "host.yml cannot be read".to_owned())?;
    let document: serde_yaml_ng::Value = match serde_yaml_ng::from_str(&text) {
        Ok(document) => document,
        Err(_) => return Ok(None),
    };
    Ok(document
        .get("launchd")
        .and_then(serde_yaml_ng::Value::as_mapping)
        .and_then(|launchd| launchd.get(serde_yaml_ng::Value::String("labels".to_owned())))
        .and_then(serde_yaml_ng::Value::as_mapping)
        .and_then(|labels| labels.get(serde_yaml_ng::Value::String("daemon".to_owned())))
        .and_then(serde_yaml_ng::Value::as_str)
        .filter(|label| !label.trim().is_empty())
        .map(str::to_owned))
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn plist_program_arguments(text: &str) -> Option<Vec<String>> {
    let key = text.find("<key>ProgramArguments</key>")?;
    let rest = &text[key..];
    let array = rest.find("<array>")? + "<array>".len();
    let end = rest[array..].find("</array>")? + array;
    let body = &rest[array..end];
    let mut values = Vec::new();
    let mut cursor = 0;
    while let Some(start) = body[cursor..].find("<string>") {
        let start = cursor + start + "<string>".len();
        let end = body[start..].find("</string>")? + start;
        values.push(xml_unescape(body[start..end].trim()));
        cursor = end + "</string>".len();
    }
    Some(values)
}

fn plist_environment(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(key) = text.find("<key>EnvironmentVariables</key>") else {
        return map;
    };
    let rest = &text[key..];
    let Some(dict_start) = rest.find("<dict>") else {
        return map;
    };
    let rest = &rest[dict_start + "<dict>".len()..];
    let Some(dict_end) = rest.find("</dict>") else {
        return map;
    };
    let body = &rest[..dict_end];
    let mut cursor = 0;
    while let Some(start) = body[cursor..].find("<key>") {
        let start = cursor + start + "<key>".len();
        let Some(end) = body[start..].find("</key>") else {
            break;
        };
        let name = xml_unescape(body[start..start + end].trim());
        let after = start + end + "</key>".len();
        if let Some(value_start) = body[after..].find("<string>") {
            let value_start = after + value_start + "<string>".len();
            if let Some(value_end) = body[value_start..].find("</string>") {
                let value = xml_unescape(body[value_start..value_start + value_end].trim());
                map.insert(name, value);
                cursor = value_start + value_end + "</string>".len();
                continue;
            }
        }
        cursor = after;
    }
    map
}

fn option_values(args: &[String], name: &str) -> Vec<String> {
    let mut values = Vec::new();
    for (index, argument) in args.iter().enumerate() {
        if argument == name {
            if let Some(value) = args.get(index + 1) {
                values.push(value.clone());
            }
        } else if let Some(rest) = argument.strip_prefix(&format!("{name}=")) {
            values.push(rest.to_owned());
        }
    }
    values
}

fn service_status(ctx: &Context) -> Value {
    let label = match host_daemon_label(ctx) {
        Ok(Some(label)) => label,
        Ok(None) => {
            return json!({
                "configured": false,
                "problem": "host.yml declares no launchd.labels.daemon",
            });
        }
        Err(problem) => {
            return json!({
                "configured": false,
                "problem": problem,
            });
        }
    };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let plist_path = home.as_ref().map(|home| {
        home.join("Library/LaunchAgents")
            .join(format!("{label}.plist"))
    });
    let Some(plist_path) = plist_path else {
        return json!({"configured": true, "label": label, "installed": false,
            "problem": "HOME must be absolute to locate the launchd plist"});
    };
    let text = match fs::read_to_string(&plist_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return json!({
                "configured": true,
                "label": label,
                "plist": plist_path.to_string_lossy(),
                "installed": false,
                "problem": "launchd plist not found",
            });
        }
        Err(_) => {
            return json!({
                "configured": true,
                "label": label,
                "plist": plist_path.to_string_lossy(),
                "installed": false,
                "problem": "launchd plist cannot be read",
            });
        }
    };
    let args = plist_program_arguments(&text).unwrap_or_default();
    let environment = plist_environment(&text);
    let config_flags = option_values(&args, "--config-dir");
    let env_config = environment
        .get("KONTOR_CONFIG_DIR")
        .filter(|value| !value.trim().is_empty())
        .cloned();
    let state_roots = option_values(&args, "--state-root");
    let ports = option_values(&args, "--port");
    let configured_state_root = state_roots.last().cloned().map(PathBuf::from);
    let configured_port = ports
        .last()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(LIVE_PORT);
    let mut problems = Vec::new();
    if config_flags.len() > 1 {
        problems.push("launch setting has conflicting --config-dir entries".to_owned());
    }
    if state_roots.len() > 1 {
        problems.push("launch setting has conflicting --state-root entries".to_owned());
    }
    if ports.len() > 1 {
        problems.push("launch setting has conflicting --port entries".to_owned());
    }
    let configured = config_flags.last().cloned().or_else(|| env_config.clone());
    let configured_from = if config_flags.last().is_some() {
        Some("flag")
    } else if env_config.is_some() {
        Some("environment")
    } else {
        None
    };
    let configured_folder = configured.as_ref().map(PathBuf::from);
    let configured_folder_resolved = configured_folder
        .as_ref()
        .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()));
    let matches_registered = configured_folder_resolved.is_none()
        || configured_folder_resolved.as_ref() == Some(&ctx.root);
    let mut stale = Vec::new();
    if configured.is_some() && !matches_registered {
        stale.push(format!(
            "launch setting names config folder {} instead of the selected folder {}",
            configured.as_deref().unwrap_or(""),
            ctx.root.display()
        ));
    }
    if let (Some(flag), Some(env)) = (config_flags.last(), env_config.as_ref())
        && Path::new(flag) != Path::new(env)
    {
        problems.push(
            "launch setting has both --config-dir and KONTOR_CONFIG_DIR with different values"
                .to_owned(),
        );
    }
    if configured_port == 0 {
        problems.push("launch setting has an invalid --port".to_owned());
    }
    // Active fleet activation in the service state root, when available.
    let mut active_policy_hash = None;
    let mut active_since = None;
    let mut last_error = None;
    if let Some(state_root) = configured_state_root.as_ref() {
        for name in ["fleet-activation.json", "fleet-status.json"] {
            if let Ok(Some(value)) = read_json_file(&state_root.join(name)) {
                let hash = value
                    .get("policy_hash")
                    .or_else(|| value.get("active_hash"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if hash.is_some() && active_policy_hash.is_none() {
                    active_policy_hash = hash;
                }
                if active_since.is_none() {
                    active_since = value
                        .get("activated_at")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
                if last_error.is_none() {
                    last_error = value
                        .get("last_error")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
            }
        }
    }
    let fleet_hash = current_fleet_hash(ctx);
    let mut service_copy_compare = Value::Null;
    let mut service_copy_drift = false;
    if let Some(folder) = configured_folder_resolved
        .as_ref()
        .filter(|folder| folder.is_dir())
    {
        if folder != &ctx.root {
            if let Ok(copy_files) = all_settings(folder) {
                let comparison = compare_settings(&ctx.settings, &copy_files);
                service_copy_drift = !comparison["identical"].as_bool().unwrap_or(false);
                service_copy_compare = comparison;
            }
        }
    }
    let fleet_pending = match (&active_policy_hash, &fleet_hash) {
        (Some(active), Some(current)) => active != current,
        (None, Some(_)) => true,
        _ => false,
    };
    json!({
        "configured": true,
        "label": label,
        "plist": plist_path.to_string_lossy(),
        "installed": true,
        "configured_state_root": configured_state_root.map(|path| path.to_string_lossy().into_owned()),
        "configured_port": configured_port,
        "configured_config_dir": configured,
        "configured_from": configured_from,
        "matches_registered": matches_registered,
        "stale": stale,
        "problems": problems,
        "active_policy_hash": active_policy_hash,
        "current_policy_hash": fleet_hash,
        "active_since": active_since,
        "last_error": last_error,
        "fleet_pending_restart": fleet_pending,
        "service_copy_drift": service_copy_drift,
        "service_copy_diff": service_copy_compare,
    })
}

fn current_fleet_hash(ctx: &Context) -> Option<String> {
    let reference = fleet_reference(&ctx.root).ok()?;
    let bytes = fs::read(ctx.root.join(reference)).ok()?;
    Some(sha256_hex(&bytes))
}

fn status_document(ctx: &Context, paseo_home: &Path) -> Value {
    let snapshot = snapshot_status(ctx);
    let prompts = prompt_status(ctx, paseo_home);
    let service = service_status(ctx);
    let mut drift = Vec::new();
    if snapshot.get("in_sync").and_then(Value::as_bool) == Some(false)
        && !snapshot.get("selected").is_some_and(Value::is_null)
    {
        drift.push(json!({"component": "snapshot", "detail": "editable settings differ from the selected saved snapshot"}));
    }
    if snapshot.get("pending_sync").and_then(Value::as_bool) == Some(true) {
        drift.push(json!({"component": "snapshot", "detail": "editable settings have changes not yet saved as a snapshot"}));
    }
    if snapshot.get("problem").and_then(Value::as_str).is_some() {
        drift.push(json!({"component": "snapshot", "detail": snapshot["problem"]}));
    }
    if prompts.get("pending_activation").and_then(Value::as_bool) == Some(true) {
        drift.push(json!({"component": "prompts", "detail": "session prompts source differs from the active revision"}));
    }
    if let Some(active) = prompts.get("active").and_then(Value::as_object) {
        if active.get("config_dir_current").and_then(Value::as_bool) == Some(false) {
            drift.push(json!({"component": "prompts", "detail": "active prompt record names another config folder"}));
        }
        if let Some(problem) = active.get("problem").and_then(Value::as_str) {
            drift.push(json!({"component": "prompts", "detail": problem}));
        }
    }
    if let Some(problem) = prompts.get("source_problem").and_then(Value::as_str) {
        drift.push(json!({"component": "prompts", "detail": problem}));
    }
    if let Some(stale) = service.get("stale").and_then(Value::as_array) {
        for detail in stale {
            if let Some(detail) = detail.as_str() {
                drift.push(json!({"component": "service", "detail": detail}));
            }
        }
    }
    for name in ["problems", "stale"] {
        if let Some(items) = service.get(name).and_then(Value::as_array) {
            for item in items {
                if let Some(detail) = item.as_str() {
                    if !drift.iter().any(|entry| entry["detail"] == detail) {
                        drift.push(json!({"component": "service", "detail": detail}));
                    }
                }
            }
        }
    }
    if service.get("service_copy_drift").and_then(Value::as_bool) == Some(true) {
        drift.push(json!({"component": "service-copy", "detail": "service copy differs from the selected config folder"}));
    }
    if service
        .get("fleet_pending_restart")
        .and_then(Value::as_bool)
        == Some(true)
    {
        drift.push(json!({"component": "daemon-fleet", "detail": "edited fleet policy is not the active daemon policy"}));
    }
    let mut pending_restarts = Vec::new();
    if service
        .get("fleet_pending_restart")
        .and_then(Value::as_bool)
        == Some(true)
    {
        pending_restarts.push("daemon");
    }
    if service.get("service_copy_drift").and_then(Value::as_bool) == Some(true) {
        pending_restarts.push("daemon config copy");
    }
    let fleet_hash = current_fleet_hash(ctx);
    let entry_hash = fs::read(ctx.root.join(kontor_config::ENTRY))
        .ok()
        .map(|bytes| sha256_hex(&bytes));
    json!({
        "schema_version": 1,
        "selection": ctx.selection_json,
        "settings_hash": ctx.settings_hash,
        "effective_hashes": {
            "settings": ctx.settings_hash,
            "fleet": fleet_hash,
            "orchestration": entry_hash,
            "session_prompts": prompt_source_revision(ctx).ok().flatten(),
        },
        "components": {
            "snapshot": snapshot,
            "prompts": prompts,
            "service": service,
        },
        "drift": drift,
        "pending_restarts": pending_restarts,
        "ok": drift.is_empty() && pending_restarts.is_empty(),
    })
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

fn resolve(flag: Option<&Path>) -> Result<Value, String> {
    let selection = crate::selection::selected_resolution(flag)?;
    let project = selection
        .project
        .clone()
        .map_or_else(|| kontor_config::verify_project(&selection.root), Ok)?;
    let registration = selection.registration.as_ref().map(|registration| {
        json!({
            "record": registration.record_path.to_string_lossy(),
            "schema_version": registration.schema_version,
            "source": registration.source,
        })
    });
    Ok(json!({
        "schema_version": kontor_config::RESOLVER_INTERFACE_VERSION,
        "origin": selection.origin.as_str(),
        "config_dir": selection.root.to_string_lossy(),
        "project": {
            "key": project.key,
            "name": project.name,
            "identity": project.identity,
        },
        "registration": registration,
    }))
}

fn show(flag: Option<&Path>) -> Result<ExitClass, String> {
    let ctx = context(flag)?;
    let document = json!({
        "schema_version": 1,
        "selection": ctx.selection_json,
        "settings_hash": ctx.settings_hash,
        "files": settings_json(&ctx.settings),
        "references": {
            "snapshot": snapshot_status(&ctx),
        },
    });
    emit_json(&document)
}

fn status(flag: Option<&Path>, paseo: Option<PathBuf>) -> Result<ExitClass, String> {
    let ctx = context(flag)?;
    let paseo_home = resolve_paseo_home(paseo.as_deref())?;
    let document = status_document(&ctx, &paseo_home);
    emit_json(&document)
}

fn validate(flag: Option<&Path>) -> Result<ExitClass, String> {
    let ctx = context(flag)?;
    let mut checks = Vec::new();
    checks
        .push(json!({"name": "selection", "ok": true, "detail": ctx.selection_json["config_dir"]}));
    checks.push(json!({"name": "project_identity", "ok": true,
        "detail": {"key": ctx.project.key, "identity": ctx.project.identity}}));
    // Every editable YAML document must parse and contain a mapping.
    let mut parsed: BTreeMap<String, serde_yaml_ng::Value> = BTreeMap::new();
    let mut parse_errors = Vec::new();
    for file in &ctx.settings {
        let path = ctx.root.join(&file.path);
        match fs::read_to_string(&path)
            .map_err(|_| "cannot be read".to_owned())
            .and_then(|text| {
                serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&text)
                    .map_err(|_| "invalid YAML".to_owned())
            }) {
            Ok(value) => {
                if !value.is_mapping() {
                    parse_errors.push(format!("{}: top level must be a mapping", file.path));
                } else {
                    parsed.insert(file.path.clone(), value);
                }
            }
            Err(problem) => parse_errors.push(format!("{}: {problem}", file.path)),
        }
    }
    checks.push(json!({
        "name": "editable_yaml",
        "ok": parse_errors.is_empty(),
        "detail": if parse_errors.is_empty() { json!(format!("{} documents parsed", parsed.len())) } else { json!(parse_errors) },
    }));
    let required = ["host.yml", "orchestration/orchestration.yml"];
    let fleet = fleet_reference(&ctx.root);
    let mut missing = required
        .iter()
        .filter(|name| !ctx.settings.iter().any(|file| file.path == **name))
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    if fleet.is_err() {
        missing.push("fleet reference".to_owned());
    }
    checks.push(json!({
        "name": "required_files",
        "ok": missing.is_empty(),
        "detail": if missing.is_empty() { json!("present") } else { json!(missing) },
    }));
    // Fleet policy shape used by the existing apply path.
    let fleet_shape = match current_fleet_hash(&ctx) {
        Some(_) => {
            let reference = fleet_reference(&ctx.root).unwrap_or_default();
            match parsed.get(&reference) {
                Some(value) => {
                    let mapping = value.as_mapping();
                    let ok = value
                        .get("schema_version")
                        .and_then(serde_yaml_ng::Value::as_u64)
                        == Some(2)
                        && ["domains", "models", "chains", "bindings"]
                            .iter()
                            .all(|key| {
                                mapping
                                    .and_then(|map| {
                                        map.get(serde_yaml_ng::Value::String((*key).to_owned()))
                                    })
                                    .and_then(serde_yaml_ng::Value::as_mapping)
                                    .is_some_and(|section| !section.is_empty())
                            });
                    (
                        ok,
                        if ok {
                            "schema_version 2 with domains, models, chains and bindings".to_owned()
                        } else {
                            "fleet policy needs schema_version 2 and non-empty domains, models, chains and bindings".to_owned()
                        },
                    )
                }
                None => (false, "fleet policy is not a parsed mapping".to_owned()),
            }
        }
        None => (false, "fleet policy cannot be read".to_owned()),
    };
    checks.push(json!({"name": "fleet_policy", "ok": fleet_shape.0, "detail": fleet_shape.1}));

    let service = service_status(&ctx);
    let service_ok = service.get("installed").and_then(Value::as_bool) != Some(true)
        || (service
            .get("problems")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
            && service
                .get("stale")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty));
    checks.push(json!({
        "name": "launch_setting",
        "ok": service_ok,
        "detail": {
            "installed": service.get("installed"),
            "stale": service.get("stale"),
            "problems": service.get("problems"),
        },
    }));
    let ok = checks
        .iter()
        .all(|check| check.get("ok").and_then(Value::as_bool) == Some(true));
    let errors: Vec<Value> = checks
        .iter()
        .filter(|check| check.get("ok").and_then(Value::as_bool) != Some(true))
        .map(|check| json!({"check": check["name"], "detail": check["detail"]}))
        .collect();
    let document = json!({
        "schema_version": 1,
        "ok": ok,
        "selection": ctx.selection_json,
        "settings_hash": ctx.settings_hash,
        "checks": checks,
        "errors": errors,
    });
    let class = emit_json(&document)?;
    if ok {
        Ok(class)
    } else {
        Ok(ExitClass::Code(1))
    }
}

fn diff(flag: Option<&Path>, against: Option<PathBuf>) -> Result<ExitClass, String> {
    let ctx = context(flag)?;
    if let Some(against) = against {
        let other = if against.is_absolute() {
            against
        } else {
            std::env::current_dir()
                .map_err(|_| "the invocation folder cannot be read".to_owned())?
                .join(against)
        };
        let other = other
            .canonicalize()
            .map_err(|_| "the comparison folder does not exist or cannot be read".to_owned())?;
        if other.is_symlink() || !other.is_dir() {
            return Err("the comparison folder must be a real directory".to_owned());
        }
        let other_files = all_settings(&other)?;
        let comparison = compare_settings(&ctx.settings, &other_files);
        let document = json!({
            "schema_version": 1,
            "config_dir": ctx.root.to_string_lossy(),
            "against": other.to_string_lossy(),
            "drift": !comparison["identical"].as_bool().unwrap_or(false),
            "settings_hash": {
                "selected": ctx.settings_hash,
                "against": settings::settings_effective_hash(&other_files),
            },
            "settings": comparison,
        });
        return emit_json(&document);
    }

    let snapshot = snapshot_status(&ctx);
    let prompts = prompt_status(&ctx, &resolve_paseo_home(None)?);
    let service = service_status(&ctx);
    let daemon_pending = service
        .get("fleet_pending_restart")
        .and_then(Value::as_bool)
        == Some(true);
    let mut components = serde_json::Map::new();
    components.insert("snapshot".to_owned(), snapshot.clone());
    components.insert("prompts".to_owned(), prompts.clone());
    components.insert("service".to_owned(), service.clone());
    let mut entries = Vec::new();
    if snapshot.get("in_sync").and_then(Value::as_bool) == Some(false)
        && !snapshot.get("selected").is_some_and(Value::is_null)
    {
        entries.push(json!({"component": "snapshot", "detail": "editable settings differ from the selected saved snapshot"}));
    }
    if prompts.get("pending_activation").and_then(Value::as_bool) == Some(true) {
        entries.push(json!({"component": "prompts", "detail": "session prompt source has an unactivated revision"}));
    }
    if service.get("service_copy_drift").and_then(Value::as_bool) == Some(true) {
        entries.push(json!({"component": "service-copy", "detail": "service copy differs from the selected config folder"}));
    }
    if daemon_pending {
        entries.push(json!({"component": "daemon-fleet", "detail": "active daemon fleet policy differs from the edited policy"}));
    }
    if let Some(stale) = service.get("stale").and_then(Value::as_array) {
        for item in stale {
            if let Some(detail) = item.as_str() {
                entries.push(json!({"component": "service", "detail": detail}));
            }
        }
    }
    let document = json!({
        "schema_version": 1,
        "config_dir": ctx.root.to_string_lossy(),
        "settings_hash": ctx.settings_hash,
        "drift": !entries.is_empty(),
        "changes": entries,
        "components": components,
    });
    emit_json(&document)
}

fn bind(command: &ArgMatches, flag: Option<&Path>) -> ExitClass {
    let folder = match crate::selection::selected_resolution(flag) {
        Ok(selection) => selection.root,
        Err(problem) => {
            if problem == kontor_config::UNREGISTERED
                || problem.contains("no registered project config folder")
            {
                output::note(
                    "no project config folder to bind: run `kontor config bind --config-dir <path>`",
                );
            } else {
                output::note(problem);
            }
            return ExitClass::Local;
        }
    };
    let mut program = Command::new("kontor-fleet");
    program.arg(format!("--config-dir={}", folder.display()));
    program.arg("bind");
    for (id, name) in [
        ("repository", "repository"),
        ("shared_fleet", "shared-fleet"),
        ("branch", "branch"),
    ] {
        if let Some(value) = command.get_one::<String>(id) {
            program.arg(format!("--{name}={value}"));
        }
    }
    if command.get_flag("rebind") {
        program.arg("--rebind");
    }
    match program.status() {
        Ok(status) => ExitClass::Code(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        ),
        Err(error) => {
            output::note(if error.kind() == std::io::ErrorKind::NotFound {
                "kontor-fleet is not installed; install the project's workflow program and run it again"
            } else {
                "kontor-fleet cannot be started"
            });
            ExitClass::Local
        }
    }
}

struct ApplyOptions {
    yes: Option<String>,
    paseo_home: Option<PathBuf>,
    paseo_projects: Vec<String>,
    prompt_revision: Option<String>,
    expected_prompt_active: Option<String>,
}

struct Captured {
    status: i32,
    stdout: String,
    stderr: String,
}

fn capture(program: &str, args: &[String]) -> Result<Captured, String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("{program} is not installed")
            } else {
                format!("{program} could not be started")
            }
        })?;
    Ok(Captured {
        status: output.status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn parse_child_json(captured: &Captured, what: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(captured.stdout.trim()).map_err(|_| {
        let detail = captured
            .stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("no diagnostic was printed");
        format!("{what} returned no JSON document: {}", detail.trim())
    })?;
    Ok(value)
}

fn fleet_program() -> String {
    "kontor-fleet".to_owned()
}

fn fleet_apply_prepare(folder: &Path) -> Result<Value, String> {
    let captured = capture(
        &fleet_program(),
        &[
            format!("--config-dir={}", folder.display()),
            "apply".to_owned(),
        ],
    )?;
    if captured.status != 0 {
        let detail = parse_child_json(&captured, "kontor-fleet apply")
            .ok()
            .and_then(|value| {
                value
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| {
                captured
                    .stderr
                    .lines()
                    .rev()
                    .find(|line| !line.trim().is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "kontor-fleet apply refused".to_owned());
        return Err(format!("fleet plan refused: {}", detail.trim()));
    }
    parse_child_json(&captured, "kontor-fleet apply")
}

fn plugin_commands() -> Option<(String, PathBuf)> {
    let node = std::env::var("KONTOR_NODE_COMMAND")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "node".to_owned());
    if let Some(script) = std::env::var_os("KONTOR_PLUGIN_SCRIPT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        return Some((node, script));
    }
    let paseo = std::env::var("KONTOR_PLUGIN_PASEO_COMMAND")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "paseo".to_owned());
    let paseo_home = resolve_paseo_home(None).ok()?;
    let captured = capture(
        &paseo,
        &[
            "plugin".to_owned(),
            "ls".to_owned(),
            "--json".to_owned(),
            "--home".to_owned(),
            paseo_home.to_string_lossy().into_owned(),
        ],
    )
    .ok()?;
    if captured.status != 0 {
        return None;
    }
    let list: Value = serde_json::from_str(captured.stdout.trim()).ok()?;
    let path = list.as_array()?.iter().find_map(|plugin| {
        (plugin.get("id").and_then(Value::as_str) == Some("kontor"))
            .then(|| plugin.get("path").and_then(Value::as_str))
            .flatten()
    })?;
    let script = Path::new(path).join("scripts/session-prompts.mjs");
    script.is_file().then_some((node, script))
}

struct PromptPlan {
    needed: bool,
    revision: Option<String>,
    active: Option<String>,
    expected_active: String,
    bindings: Vec<String>,
    paseo_projects: Vec<String>,
    script: Option<(String, PathBuf)>,
}

fn prompt_plan(
    ctx: &Context,
    paseo_home: &Path,
    options_projects: &[String],
    expected_override: Option<&str>,
) -> Result<PromptPlan, String> {
    let source = prompt_source_revision(ctx)?;
    let Some(source_revision) = source else {
        return Ok(PromptPlan {
            needed: false,
            revision: None,
            active: None,
            expected_active: "none".to_owned(),
            bindings: Vec::new(),
            paseo_projects: Vec::new(),
            script: None,
        });
    };
    let status = prompt_status(ctx, paseo_home);
    let active = status
        .get("active_revision")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let expected = expected_override
        .map(str::to_owned)
        .unwrap_or_else(|| active.clone().unwrap_or_else(|| "none".to_owned()));
    if expected != active.clone().unwrap_or_else(|| "none".to_owned()) {
        return Err(format!(
            "expected active prompt revision {expected} does not match the current active revision {}",
            active.as_deref().unwrap_or("none")
        ));
    }
    let bindings: Vec<String> = status
        .get("paseo_projects")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let paseo_projects: Vec<String> = options_projects.to_vec();
    let needed = active.as_deref() != Some(source_revision.as_str())
        || paseo_projects
            .iter()
            .any(|project| !bindings.contains(project));
    if needed && bindings.is_empty() && paseo_projects.is_empty() {
        return Err(
            "no Paseo project is bound to this project's prompts; pass --paseo-project ID"
                .to_owned(),
        );
    }
    let script = plugin_commands();
    if needed && script.is_none() {
        return Err(
            "the Kontor Paseo plugin session-prompts script could not be located; set KONTOR_PLUGIN_SCRIPT"
                .to_owned(),
        );
    }
    Ok(PromptPlan {
        needed,
        revision: Some(source_revision),
        active,
        expected_active: expected,
        bindings,
        paseo_projects,
        script,
    })
}

fn run_plugin(
    script: &(String, PathBuf),
    paseo_home: &Path,
    command: &str,
    extra: &[String],
) -> Result<Value, String> {
    let mut args = vec![script.1.to_string_lossy().into_owned(), command.to_owned()];
    args.extend(extra.iter().cloned());
    args.push("--paseo-home".to_owned());
    args.push(paseo_home.to_string_lossy().into_owned());
    let captured = capture(&script.0, &args)?;
    let value = parse_child_json(&captured, "session-prompts").map_err(|error| {
        if captured.status != 0 {
            format!("session-prompts {command} failed: {error}")
        } else {
            error
        }
    })?;
    if captured.status != 0 || value.get("ok").and_then(Value::as_bool) != Some(true) {
        let problem = value
            .get("problem")
            .and_then(Value::as_str)
            .unwrap_or("session-prompts refused");
        return Err(format!("session-prompts {command} failed: {problem}"));
    }
    Ok(value)
}

fn plan_digest(value: &Value) -> String {
    sha256_hex(value.to_string().as_bytes())
}

fn apply(flag: Option<&Path>, options: &ApplyOptions) -> Result<ExitClass, String> {
    let ctx = context(flag)?;
    let paseo_home = resolve_paseo_home(options.paseo_home.as_deref())?;
    let fleet = fleet_apply_prepare(&ctx.root)?;
    let mut prompts = prompt_plan(
        &ctx,
        &paseo_home,
        &options.paseo_projects,
        options.expected_prompt_active.as_deref(),
    )?;
    if let Some(requested) = options.prompt_revision.as_deref() {
        if prompts.revision.as_deref() != Some(requested) {
            return Err(format!(
                "the session prompts source revision is {}, not the requested {requested}",
                prompts.revision.as_deref().unwrap_or("absent")
            ));
        }
    }
    let fleet_status = fleet
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let fleet_needed = fleet_status != "unchanged";
    if fleet_needed && fleet_status != "approval_required" {
        return Err(format!(
            "fleet apply returned an unexpected status {fleet_status}"
        ));
    }
    let fleet_approval = fleet
        .get("approval")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if fleet_needed && fleet_approval.is_none() {
        return Err("fleet apply returned no approval digest".to_owned());
    }
    if !fleet_needed && !prompts.needed {
        return emit_json(&json!({
            "schema_version": 1,
            "status": "unchanged",
            "selection": ctx.selection_json,
            "components": {
                "fleet": fleet,
                "prompts": {"needed": false, "revision": prompts.revision, "active": prompts.active},
            },
        }));
    }
    let plan_core = json!({
        "schema_version": 1,
        "config_dir": ctx.root.to_string_lossy(),
        "fleet": {
            "needed": fleet_needed,
            "approval": fleet_approval,
        },
        "prompts": {
            "needed": prompts.needed,
            "revision": prompts.revision,
            "active": prompts.active,
            "expected_active": prompts.expected_active,
            "paseo_projects": prompts.paseo_projects,
        },
    });
    let digest = plan_digest(&plan_core);
    let Some(yes) = options.yes.as_deref() else {
        return emit_json(&json!({
            "schema_version": 1,
            "status": "approval_required",
            "digest": digest,
            "plan": plan_core,
            "components": {
                "fleet": fleet,
                "prompts": {
                    "needed": prompts.needed,
                    "revision": prompts.revision,
                    "active": prompts.active,
                    "expected_active": prompts.expected_active,
                    "bindings": prompts.bindings,
                    "state_dir": prompts_root(&paseo_home).to_string_lossy(),
                },
            },
            "note": "Nothing was changed. Re-run with --yes <digest> to apply exactly this plan.",
        }));
    };
    if yes != digest {
        return Err(
            "the approval digest does not match this plan; read the plan again before applying"
                .to_owned(),
        );
    }

    let mut fleet_result = json!({"needed": false, "status": "unchanged"});
    if fleet_needed {
        let approval = fleet_approval.clone().unwrap_or_default();
        let captured = capture(
            &fleet_program(),
            &[
                format!("--config-dir={}", ctx.root.display()),
                "apply".to_owned(),
                "--yes".to_owned(),
                approval,
            ],
        )?;
        if captured.status != 0 {
            let child = serde_json::from_str::<Value>(captured.stdout.trim()).ok();
            let detail = child
                .as_ref()
                .and_then(|value| {
                    value
                        .get("reason")
                        .or_else(|| value.get("problem"))
                        .and_then(Value::as_str)
                })
                .map(str::to_owned)
                .or_else(|| {
                    captured
                        .stderr
                        .lines()
                        .rev()
                        .find(|line| !line.trim().is_empty())
                        .map(|line| line.trim().to_owned())
                })
                .unwrap_or_else(|| "kontor-fleet apply failed".to_owned());
            let unrecovered = detail.contains("could NOT be restored");
            let failure = json!({
                "schema_version": 1,
                "status": if unrecovered { "partial" } else { "failed" },
                "digest": digest,
                "components": {
                    "fleet": {"ok": false, "problem": detail, "effect_may_remain": unrecovered},
                    "prompts": {"ok": false, "problem": "not attempted because the fleet step failed"},
                },
                "note": if unrecovered {
                    "The fleet step reported an effect that could not be restored; the prompt step was not attempted. Inspect the active fleet before retrying."
                } else {
                    "The fleet step failed and the prompt step was not attempted. Inspect both components before retrying."
                },
            });
            let _ = emit_json(&failure);
            return Ok(ExitClass::Code(1));
        }
        fleet_result = json!({
            "needed": true,
            "ok": true,
            "result": parse_child_json(&captured, "kontor-fleet apply").unwrap_or(Value::Null),
        });
    }

    let mut prompt_result = json!({"needed": false, "status": "unchanged"});
    if prompts.needed {
        let Some(script) = prompts.script.clone() else {
            return Err("the session-prompts script is unavailable".to_owned());
        };
        let revision = prompts.revision.clone().unwrap_or_default();
        let mut args = vec![
            "activate".to_owned(),
            "--config-dir".to_owned(),
            ctx.root.to_string_lossy().into_owned(),
            "--revision".to_owned(),
            revision.clone(),
            "--expected-active".to_owned(),
            prompts.expected_active.clone(),
        ];
        for project in &prompts.paseo_projects {
            args.push("--paseo-project".to_owned());
            args.push(project.clone());
        }
        match run_plugin(&script, &paseo_home, "activate", &args) {
            Ok(result) => {
                let active = result
                    .pointer("/result/active/revision")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if active.as_deref() != Some(revision.as_str()) {
                    let failure = json!({
                        "schema_version": 1,
                        "status": "partial",
                        "digest": digest,
                        "components": {
                            "fleet": fleet_result,
                            "prompts": {"ok": false, "problem": "activation readback did not name the planned revision"},
                        },
                        "note": "The fleet step is applied; verify the prompt activation before retrying.",
                    });
                    let _ = emit_json(&failure);
                    return Ok(ExitClass::Code(1));
                }
                prompt_result = json!({
                    "needed": true,
                    "ok": true,
                    "revision": active,
                    "result": result,
                });
            }
            Err(problem) => {
                let failure = json!({
                    "schema_version": 1,
                    "status": "partial",
                    "digest": digest,
                    "components": {
                        "fleet": fleet_result,
                        "prompts": {"ok": false, "problem": problem},
                    },
                    "note": "The fleet step finished before the prompt step failed. Verify both components before retrying.",
                });
                let _ = emit_json(&failure);
                return Ok(ExitClass::Code(1));
            }
        }
    }
    prompts
        .bindings
        .extend(prompts.paseo_projects.iter().cloned());
    prompts.bindings.sort();
    prompts.bindings.dedup();
    let updated = context(flag)?;
    let readback = status_document(&updated, &paseo_home);
    emit_json(&json!({
        "schema_version": 1,
        "status": "applied",
        "digest": digest,
        "components": {
            "fleet": fleet_result,
            "prompts": prompt_result,
        },
        "readback": readback,
    }))
}

struct RollbackOptions {
    yes: Option<String>,
    paseo_home: Option<PathBuf>,
    snapshot: Option<String>,
    prompt_revision: Option<String>,
    expected_prompt_active: Option<String>,
}

fn rollback(flag: Option<&Path>, options: &RollbackOptions) -> Result<ExitClass, String> {
    let ctx = context(flag)?;
    let paseo_home = resolve_paseo_home(options.paseo_home.as_deref())?;
    if options.snapshot.is_none() && options.prompt_revision.is_none() {
        return Err(
            "rollback needs --snapshot SHA256, --prompt-revision SHA256|builtin, or both"
                .to_owned(),
        );
    }
    let mut snapshot_target: Option<(String, BTreeMap<String, Vec<u8>>, String)> = None;
    if let Some(digest) = options.snapshot.as_deref() {
        if !is_sha256(digest) {
            return Err("--snapshot must be a 64-character SHA-256 snapshot digest".to_owned());
        }
        let folder = project_dir(&ctx).join("history").join(digest);
        let metadata = fs::symlink_metadata(&folder)
            .map_err(|_| format!("retained snapshot {digest} does not exist"))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(format!(
                "retained snapshot {digest} must be a real directory"
            ));
        }
        let identity = kontor_config::verify_project(&folder).map_err(|_| {
            format!("retained snapshot {digest} is not a valid project configuration")
        })?;
        if identity.identity != ctx.project.identity {
            return Err(format!(
                "retained snapshot {digest} belongs to another project"
            ));
        }
        let files = snapshot_files(&folder)?;
        let actual = settings::digest_snapshot_files(&files);
        if actual != digest {
            return Err(format!(
                "retained snapshot {digest} does not hash to its name"
            ));
        }
        snapshot_target = Some((
            digest.to_owned(),
            files,
            folder.to_string_lossy().into_owned(),
        ));
    }
    let mut prompt_target: Option<(String, PromptPlan)> = None;
    if let Some(revision) = options.prompt_revision.as_deref() {
        if revision != "builtin" && !is_sha256(revision) {
            return Err("--prompt-revision must be a 64-character SHA-256 or builtin".to_owned());
        }
        let status = prompt_status(&ctx, &paseo_home);
        let active = status
            .get("active_revision")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let expected = options
            .expected_prompt_active
            .clone()
            .unwrap_or_else(|| active.clone().unwrap_or_else(|| "none".to_owned()));
        if expected != active.clone().unwrap_or_else(|| "none".to_owned()) {
            return Err(format!(
                "expected active prompt revision {expected} does not match the current active revision {}",
                active.as_deref().unwrap_or("none")
            ));
        }
        let script = plugin_commands().ok_or_else(|| {
            "the Kontor Paseo plugin session-prompts script could not be located; set KONTOR_PLUGIN_SCRIPT"
                .to_owned()
        })?;
        prompt_target = Some((
            revision.to_owned(),
            PromptPlan {
                needed: true,
                revision: None,
                active,
                expected_active: expected,
                bindings: Vec::new(),
                paseo_projects: Vec::new(),
                script: Some(script),
            },
        ));
    }
    let current_snapshot = snapshot_digest(&ctx.root)?;
    let plan_core = json!({
        "schema_version": 1,
        "config_dir": ctx.root.to_string_lossy(),
        "snapshot": snapshot_target.as_ref().map(|(digest, files, folder)| json!({
            "to": digest,
            "from": current_snapshot,
            "folder": folder,
            "files": files.keys().collect::<Vec<_>>(),
        })),
        "prompts": prompt_target.as_ref().map(|(revision, plan)| json!({
            "to": revision,
            "from": plan.active,
            "expected_active": plan.expected_active,
        })),
    });
    let digest = plan_digest(&plan_core);
    let Some(yes) = options.yes.as_deref() else {
        return emit_json(&json!({
            "schema_version": 1,
            "status": "approval_required",
            "digest": digest,
            "plan": plan_core,
            "note": "Nothing was changed. Re-run with --yes <digest> to roll back exactly this plan.",
        }));
    };
    if yes != digest {
        return Err(
            "the rollback digest does not match this plan; read the plan again before applying"
                .to_owned(),
        );
    }

    let mut snapshot_result = json!({"needed": false});
    if let Some((target_digest, target_files, _)) = snapshot_target {
        // Retain the current editable bytes through the existing workflow operation.
        let captured = capture(
            &fleet_program(),
            &[
                format!("--config-dir={}", ctx.root.display()),
                "show".to_owned(),
                "--sync".to_owned(),
            ],
        )?;
        if captured.status != 0 {
            return Err(
                "the current configuration could not be snapshotted before rollback".to_owned(),
            );
        }
        let before_snapshot = snapshot_files(&ctx.root)?;
        let restore = restore_snapshot(&ctx.root, &before_snapshot, &target_files);
        if let Err(problem) = restore {
            let after = snapshot_files(&ctx.root).ok();
            let changed = after.as_ref().is_none_or(|files| files != &before_snapshot);
            let failure = json!({
                "schema_version": 1,
                "status": if changed { "partial" } else { "failed" },
                "digest": digest,
                "components": {
                    "snapshot": {"ok": false, "problem": problem, "effect_may_remain": changed},
                    "prompts": {"ok": false, "problem": "not attempted because the snapshot restore failed"},
                },
                "note": if changed {
                    "The prior configuration was snapshotted first; some configuration files changed before the error. Inspect the reported path and configuration before retrying."
                } else {
                    "The prior configuration was snapshotted first; inspect the reported path before retrying."
                },
            });
            let _ = emit_json(&failure);
            return Ok(ExitClass::Code(1));
        }
        let restored_digest = snapshot_digest(&ctx.root)?;
        if restored_digest != target_digest {
            let failure = json!({
                "schema_version": 1,
                "status": "partial",
                "digest": digest,
                "components": {
                    "snapshot": {"ok": false, "problem": "restored files did not hash to the target snapshot", "effect_may_remain": true},
                    "prompts": {"ok": false, "problem": "not attempted because the snapshot readback failed"},
                },
                "note": "The configuration changed but did not read back as the target snapshot. Inspect the configuration before retrying.",
            });
            let _ = emit_json(&failure);
            return Ok(ExitClass::Code(1));
        }
        let synced = capture(
            &fleet_program(),
            &[
                format!("--config-dir={}", ctx.root.display()),
                "show".to_owned(),
                "--sync".to_owned(),
            ],
        )?;
        if synced.status != 0 {
            let failure = json!({
                "schema_version": 1,
                "status": "partial",
                "digest": digest,
                "components": {
                    "snapshot": {"ok": true, "restored": target_digest, "problem": "selection could not be refreshed"},
                    "prompts": {"ok": false, "problem": "not attempted"},
                },
            });
            let _ = emit_json(&failure);
            return Ok(ExitClass::Code(1));
        }
        snapshot_result = json!({
            "needed": true,
            "ok": true,
            "from": settings::digest_snapshot_files(&before_snapshot),
            "restored": target_digest,
        });
    }

    let mut prompt_result = json!({"needed": false});
    if let Some((revision, plan)) = prompt_target {
        let Some(script) = plan.script.clone() else {
            return Err("the session-prompts script is unavailable".to_owned());
        };
        let args = vec![
            "rollback".to_owned(),
            "--config-dir".to_owned(),
            ctx.root.to_string_lossy().into_owned(),
            "--revision".to_owned(),
            revision.clone(),
            "--expected-active".to_owned(),
            plan.expected_active.clone(),
        ];
        match run_plugin(&script, &paseo_home, "rollback", &args) {
            Ok(result) => {
                let active = result
                    .pointer("/result/active/revision")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let previous = result
                    .pointer("/result/active/previous_revision")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let expected_active = if revision == "builtin" {
                    run_plugin(
                        &script,
                        &paseo_home,
                        "status",
                        &[
                            "--config-dir".to_owned(),
                            ctx.root.to_string_lossy().into_owned(),
                        ],
                    )
                    .ok()
                    .and_then(|document| {
                        document
                            .pointer("/result/builtin_revision")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                } else {
                    Some(revision.clone())
                };
                let stored = prompt_status(&ctx, &paseo_home);
                let stored_active = stored
                    .get("active_revision")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if active.is_none() || active != expected_active || stored_active != active {
                    let failure = json!({
                        "schema_version": 1,
                        "status": if snapshot_result["needed"].as_bool() == Some(true) { "partial" } else { "failed" },
                        "digest": digest,
                        "components": {
                            "snapshot": snapshot_result,
                            "prompts": {
                                "ok": false,
                                "requested": revision,
                                "active": active,
                                "expected_active": expected_active,
                                "stored_active": stored_active,
                                "problem": "rollback readback did not name the requested prompt revision",
                            },
                        },
                        "note": "The snapshot step is kept; inspect the active prompt revision before retrying.",
                    });
                    let _ = emit_json(&failure);
                    return Ok(ExitClass::Code(1));
                }
                prompt_result = json!({
                    "needed": true,
                    "ok": true,
                    "requested": revision,
                    "active": active,
                    "previous": previous,
                    "result": result,
                });
            }
            Err(problem) => {
                let failure = json!({
                    "schema_version": 1,
                    "status": if snapshot_result["needed"].as_bool() == Some(true) { "partial" } else { "failed" },
                    "digest": digest,
                    "components": {
                        "snapshot": snapshot_result,
                        "prompts": {"ok": false, "problem": problem},
                    },
                    "note": "The snapshot step did not change the prompt pointer; the active prompt revision is fenced and still current.",
                });
                let _ = emit_json(&failure);
                return Ok(ExitClass::Code(1));
            }
        }
    }
    let updated = context(flag)?;
    let readback = status_document(&updated, &paseo_home);
    let mut pending = readback
        .get("pending_restarts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if snapshot_result["needed"].as_bool() == Some(true)
        && !pending.iter().any(|item| item.as_str() == Some("daemon"))
    {
        pending.push(json!("daemon"));
    }
    emit_json(&json!({
        "schema_version": 1,
        "status": "rolled_back",
        "digest": digest,
        "components": {
            "snapshot": snapshot_result,
            "prompts": prompt_result,
        },
        "pending_restarts": pending,
        "readback": readback,
    }))
}

fn restore_snapshot(
    root: &Path,
    current: &BTreeMap<String, Vec<u8>>,
    target: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    let root = root
        .canonicalize()
        .map_err(|_| "selected config folder cannot be read".to_owned())?;
    // Remove editable files that did not exist in the target snapshot.
    for name in current.keys() {
        if target.contains_key(name) {
            continue;
        }
        let path = root.join(name);
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| format!("configuration entry cannot be read: {name}"))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!(
                "configuration entry must be a regular file: {name}"
            ));
        }
        fs::remove_file(&path)
            .map_err(|_| format!("configuration entry could not be removed: {name}"))?;
        prune_empty_parents(&root, path.parent());
    }
    for (name, bytes) in target {
        let path = root.join(name);
        let parent = path
            .parent()
            .ok_or_else(|| format!("configuration entry has no parent: {name}"))?;
        ensure_real_directory(&root, parent)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(format!(
                        "configuration entry must be a regular file: {name}"
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(format!("configuration entry cannot be read: {name}")),
        }
        let temporary = parent.join(format!(
            ".{}.kontor-rollback-{}.tmp",
            path.file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("entry"),
            std::process::id()
        ));
        let _ = fs::remove_file(&temporary);
        {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)
                .map_err(|_| format!("configuration entry could not be written: {name}"))?;
            file.write_all(bytes)
                .map_err(|_| format!("configuration entry could not be written: {name}"))?;
            file.sync_all()
                .map_err(|_| format!("configuration entry could not be flushed: {name}"))?;
        }
        fs::rename(&temporary, &path).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            format!("configuration entry could not be published: {name}: {error}")
        })?;
    }
    Ok(())
}

fn ensure_real_directory(root: &Path, directory: &Path) -> Result<(), String> {
    let relative = directory
        .strip_prefix(root)
        .map_err(|_| "configuration entry escapes the selected folder".to_owned())?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            return Err("configuration entry has an unsupported component".to_owned());
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err("configuration directory must be a real directory".to_owned());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                use std::os::unix::fs::DirBuilderExt as _;
                fs::DirBuilder::new()
                    .mode(0o755)
                    .create(&current)
                    .map_err(|_| "configuration directory could not be created".to_owned())?;
            }
            Err(_) => return Err("configuration directory cannot be read".to_owned()),
        }
    }
    Ok(())
}

fn prune_empty_parents(root: &Path, mut directory: Option<&Path>) {
    while let Some(current) = directory {
        if current == root || !current.starts_with(root) {
            break;
        }
        if fs::remove_dir(current).is_err() {
            break;
        }
        directory = current.parent();
    }
}
