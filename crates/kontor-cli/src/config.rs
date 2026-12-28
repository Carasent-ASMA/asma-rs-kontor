//! Offline, read-only configuration contract commands.
//!
//! `kontor config resolve` is the shared JSON interface for non-Rust
//! consumers such as the ASMA compatibility entry point and service
//! bootstrap. It resolves the same flag, environment and verified registration
//! as every local command, then reports the canonical folder and project
//! identity. It reads no settings beyond identity, writes nothing, loads no
//! project login environment file and never calls a project program.

use std::path::Path;

use clap::{Arg, ArgAction, ArgMatches, Command as ClapCommand, ValueHint};
use serde_json::{Value, json};

use crate::output::{self, ExitClass};

pub(crate) fn group() -> ClapCommand {
    ClapCommand::new("config")
        .about("Resolve the selected project configuration without changing it.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            ClapCommand::new("resolve")
                .about("Resolve the selected configuration folder as JSON.")
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .value_hint(ValueHint::DirPath)
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                ),
        )
}

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some(("resolve", command)) = matches.subcommand() else {
        output::note("config needs a command, such as resolve");
        return ExitClass::Local;
    };
    let flag = command.get_one::<String>("config_dir").map(Path::new);
    match resolve(flag) {
        Ok(document) => match serde_json::to_string_pretty(&document) {
            Ok(text) => output::emit_plain(&format!("{text}\n")),
            Err(_) => {
                output::note("the selected configuration could not be rendered as JSON");
                ExitClass::Local
            }
        },
        Err(problem) => {
            output::note(problem);
            ExitClass::Local
        }
    }
}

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
