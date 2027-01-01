//! `kontor fleet` and `kontor plan`: hand commands to the workflow pack's program.
//!
//! The rules live in `kontor-fleet`. These groups declare one shared table per
//! group for their commands and options, give them help and completion, choose
//! the folder and hand the terminal over. There is no second implementation.

use std::ffi::OsStr;
use std::io::{ErrorKind, IsTerminal as _};
use std::path::Path;
use std::process::Command;

use clap::{Arg, ArgAction, ArgMatches, Command as ClapCommand, ValueHint};
use clap_complete::engine::{ArgValueCompleter, CompletionCandidate, PathCompleter};
use serde_yaml_ng::Value as Yaml;

use crate::output::{self, ExitClass};

/// The workflow pack's program. The project's Python package installs it.
const PROGRAM: &str = "kontor-fleet";

#[derive(Clone, Copy)]
enum ValueKind {
    Flag,
    Value,
    Multiple,
}

#[derive(Clone, Copy)]
enum Completion {
    None,
    BindingKey,
    MarkdownFile,
}

struct OptionSpec {
    id: &'static str,
    long: &'static str,
    value_name: &'static str,
    kind: ValueKind,
    required: bool,
    hint: Option<ValueHint>,
    completion: Completion,
    help: &'static str,
}

const fn flag(id: &'static str, long: &'static str, help: &'static str) -> OptionSpec {
    OptionSpec {
        id,
        long,
        value_name: "",
        kind: ValueKind::Flag,
        required: false,
        hint: None,
        completion: Completion::None,
        help,
    }
}

const fn value(
    id: &'static str,
    long: &'static str,
    value_name: &'static str,
    help: &'static str,
) -> OptionSpec {
    OptionSpec {
        id,
        long,
        value_name,
        kind: ValueKind::Value,
        required: false,
        hint: None,
        completion: Completion::None,
        help,
    }
}

const fn required(mut option: OptionSpec) -> OptionSpec {
    option.required = true;
    option
}

const fn hint(mut option: OptionSpec, hint: ValueHint) -> OptionSpec {
    option.hint = Some(hint);
    option
}

const fn bindings(mut option: OptionSpec) -> OptionSpec {
    option.completion = Completion::BindingKey;
    option
}

const fn repeat(mut option: OptionSpec) -> OptionSpec {
    option.kind = ValueKind::Multiple;
    option
}

const fn dir(id: &'static str, long: &'static str, help: &'static str) -> OptionSpec {
    hint(value(id, long, "PATH", help), ValueHint::DirPath)
}

const CONFIG_DIR: OptionSpec = dir(
    "config_dir",
    "config-dir",
    "Private config folder; overrides KONTOR_CONFIG_DIR",
);

const PROJECT_KEY: OptionSpec = value(
    "project_key",
    "project-key",
    "KEY",
    "Tracker project key; overrides the selected config folder's key",
);

struct CommandSpec {
    name: &'static str,
    about: &'static str,
    options: &'static [OptionSpec],
}

/// Whether a fleet action may run from an exact selected saved history snapshot
/// without discovering the project login file at startup.
///
/// A history snapshot outside the checkout has no `project.repository_catalog`
/// ancestor for `project.cli.env_file`. This only suppresses login discovery;
/// `kontor-fleet` still verifies the selection, snapshot and any authority.
pub(crate) fn uses_saved_history_snapshot(action: &str) -> bool {
    matches!(action, "recover" | "show" | "result")
}

/// The one command and option table for the `fleet` group.
const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "bind",
        about: "Register a project config folder on this computer.",
        options: &[
            hint(
                value(
                    "repository",
                    "repository",
                    "PATH",
                    "Approved Git repository holding the config folder",
                ),
                ValueHint::DirPath,
            ),
            hint(
                value(
                    "shared_fleet",
                    "shared-fleet",
                    "PATH",
                    "Shared local fleet file",
                ),
                ValueHint::FilePath,
            ),
            value(
                "branch",
                "branch",
                "BRANCH",
                "Approved branch for a repository binding",
            ),
            flag(
                "rebind",
                "rebind",
                "Explicitly replace an existing binding for the same project",
            ),
            CONFIG_DIR,
        ],
    },
    CommandSpec {
        name: "apply",
        about: "Apply your edited private fleet: check, show, ask, then switch or undo.",
        options: &[
            value("yes", "yes", "DIGEST", "Approve the shown change"),
            value("label", "label", "LABEL", "Count covered watcher roles"),
            CONFIG_DIR,
        ],
    },
    CommandSpec {
        name: "show",
        about: "Report the effective project configuration and policy hash.",
        options: &[
            flag("sync", "sync", "Fetch and reconcile replicas"),
            flag(
                "teams",
                "teams",
                "Inspect the selected team bindings and model order",
            ),
            value("pin", "pin", "DIGEST", "Inspect a historical snapshot"),
            hint(
                value("worktree", "worktree", "PATH", "Check a config override"),
                ValueHint::DirPath,
            ),
            CONFIG_DIR,
        ],
    },
    CommandSpec {
        name: "resolve",
        about: "Resolve a new Paseo-direct assignment without sending work.",
        options: &[
            required(bindings(value(
                "binding_key",
                "binding-key",
                "KEY",
                "Binding key from the fleet",
            ))),
            hint(
                value("host_file", "host-file", "PATH", "Private host file"),
                ValueHint::FilePath,
            ),
            repeat(value(
                "unavailable_account",
                "unavailable-account",
                "ACCOUNT",
                "Unavailable account slot",
            )),
            repeat(value(
                "excluded_vendor",
                "excluded-vendor",
                "VENDOR",
                "Excluded vendor",
            )),
            hint(
                value(
                    "assignment",
                    "assignment",
                    "PATH",
                    "Inspect with --preflight or request assignment guidance",
                ),
                ValueHint::FilePath,
            ),
            flag(
                "preflight",
                "preflight",
                "Inspect the saved route without refreshing or issuing guidance",
            ),
            hint(
                value(
                    "placement",
                    "placement",
                    "PATH",
                    "Inspect an existing placement",
                ),
                ValueHint::FilePath,
            ),
            hint(
                value(
                    "workflow_pair",
                    "workflow-pair",
                    "PATH",
                    "Check two workflow revisions",
                ),
                ValueHint::FilePath,
            ),
            flag(
                "issue_guidance",
                "issue-guidance",
                "Pin a manual assignment after placement verification",
            ),
            CONFIG_DIR,
        ],
    },
    CommandSpec {
        name: "dispatch",
        about: "Dispatch or observe one supervised direct task.",
        options: &[
            required(bindings(value(
                "binding_key",
                "binding-key",
                "KEY",
                "Binding key from the fleet",
            ))),
            hint(
                value("host_file", "host-file", "PATH", "Private host file"),
                ValueHint::FilePath,
            ),
            required(hint(
                value("assignment", "assignment", "PATH", "Immutable assignment"),
                ValueHint::FilePath,
            )),
            required(hint(
                value(
                    "placement",
                    "placement",
                    "PATH",
                    "Named workspace placement",
                ),
                ValueHint::FilePath,
            )),
            repeat(value(
                "unavailable_account",
                "unavailable-account",
                "ACCOUNT",
                "Unavailable account slot",
            )),
            repeat(value(
                "excluded_vendor",
                "excluded-vendor",
                "VENDOR",
                "Excluded vendor",
            )),
            flag("observe", "observe", "Read back without starting work"),
            flag(
                "side_work",
                "side-work",
                "Small side work: do not set this chat's Jira key",
            ),
            flag("supervise", "supervise", "Supervise with the named watcher"),
            flag(
                "no_supervise",
                "no-supervise",
                "Do not supervise this assignment",
            ),
            flag(
                "guard_dispatch",
                "guard-dispatch",
                "Protect a new local dispatch",
            ),
            value(
                "record_acceptance",
                "record-acceptance",
                "MESSAGE_ID",
                "Record a guarded reply",
            ),
            value("pin", "pin", "DIGEST", "Read an earlier admission"),
            value("label", "label", "LABEL", "Require this authorized watcher"),
            CONFIG_DIR,
        ],
    },
    CommandSpec {
        name: "result",
        about: "Record verified independent guidance evidence.",
        options: &[
            required(hint(
                value("result", "result", "PATH", "Verified evidence file"),
                ValueHint::FilePath,
            )),
            value("pin", "pin", "DIGEST", "Verify the original snapshot"),
            CONFIG_DIR,
        ],
    },
    CommandSpec {
        name: "recover",
        about: "Reconcile the installed watcher's enrolled work.",
        options: &[
            required(value(
                "digest",
                "digest",
                "DIGEST",
                "Exact watcher grant digest",
            )),
            value("label", "label", "LABEL", "Name the authorized watcher job"),
            CONFIG_DIR,
        ],
    },
    CommandSpec {
        name: "authorize-recovery",
        about: "Amend an existing stopped watcher.",
        options: &[
            required(value(
                "standing_sha256",
                "standing-sha256",
                "SHA256",
                "Digest of standing delegation",
            )),
            required(repeat(bindings(value(
                "binding_key",
                "binding-key",
                "KEY",
                "Binding key from the fleet",
            )))),
            value("label", "label", "LABEL", "Name the authorized watcher job"),
            CONFIG_DIR,
        ],
    },
];

struct PositionalSpec {
    id: &'static str,
    value_name: &'static str,
    required: bool,
    multiple: bool,
    completion: Completion,
    help: &'static str,
}

struct PlanCommandSpec {
    name: &'static str,
    about: &'static str,
    options: &'static [OptionSpec],
    positionals: &'static [PositionalSpec],
}

const fn plan_positional(
    id: &'static str,
    value_name: &'static str,
    required: bool,
    multiple: bool,
    completion: Completion,
    help: &'static str,
) -> PositionalSpec {
    PositionalSpec {
        id,
        value_name,
        required,
        multiple,
        completion,
        help,
    }
}

const PLAN_ONE: &[PositionalSpec] = &[plan_positional(
    "plan",
    "PLAN",
    true,
    false,
    Completion::MarkdownFile,
    "Plan file to read or update.",
)];

const PLANS: &[PositionalSpec] = &[plan_positional(
    "plans",
    "PLANS",
    true,
    true,
    Completion::MarkdownFile,
    "Plan files to validate.",
)];

/// The one command and option table for the `plan` group.
const PLAN_COMMANDS: &[PlanCommandSpec] = &[
    PlanCommandSpec {
        name: "validate",
        about: "Check saved PLANS without edits; report PASS and source SHA-256.",
        options: &[
            flag(
                "for_launch",
                "for-launch",
                "Also require Jira bindings (and Kontor IDs on governed plans). Checks structure; does not authorize launch or verify remote bindings.",
            ),
            value(
                "tasks",
                "tasks",
                "IDS",
                "With --for-launch on a milestone plan: require bindings only on the epic, these comma-separated tasks and their depends_on closure.",
            ),
            PROJECT_KEY,
            CONFIG_DIR,
        ],
        positionals: PLANS,
    },
    PlanCommandSpec {
        name: "sync",
        about: "Update PLAN's derived view; never invent dependencies or bindings.",
        options: &[PROJECT_KEY, CONFIG_DIR],
        positionals: PLAN_ONE,
    },
    PlanCommandSpec {
        name: "export",
        about: "Validate PLAN and print its graph as JSON without editing it.",
        options: &[PROJECT_KEY, CONFIG_DIR],
        positionals: PLAN_ONE,
    },
    PlanCommandSpec {
        name: "render",
        about: "Print PLAN's derived view without editing it.",
        options: &[PROJECT_KEY, CONFIG_DIR],
        positionals: PLAN_ONE,
    },
    PlanCommandSpec {
        name: "check-changes",
        about: "Validate changed current plans from Git blobs, preserving closed history.",
        options: &[
            flag("staged", "staged", "Check staged changes"),
            value("head", "head", "REV", "Check the plan at this revision"),
            value("base", "base", "REV", "Compare against this base revision"),
            PROJECT_KEY,
            CONFIG_DIR,
        ],
        positionals: &[],
    },
];

pub(crate) fn group() -> ClapCommand {
    let mut group = ClapCommand::new("fleet")
        .about("Start, check and record Paseo-direct agent work.")
        .subcommand_required(true)
        .arg_required_else_help(true);
    for command in COMMANDS {
        let mut sub = ClapCommand::new(command.name).about(command.about);
        for option in command.options {
            sub = sub.arg(build_arg(option));
        }
        if command.name == "resolve" {
            sub = sub
                .mut_arg("preflight", |arg| arg.conflicts_with("issue_guidance"))
                .mut_arg("placement", |arg| {
                    arg.requires_all(["preflight", "assignment"])
                })
                .mut_arg("workflow_pair", |arg| arg.requires("preflight"));
        }
        group = group.subcommand(sub);
    }
    group
}

fn build_positional(spec: &PositionalSpec) -> Arg {
    let mut arg = Arg::new(spec.id)
        .value_name(spec.value_name)
        .help(spec.help)
        .required(spec.required)
        .value_hint(ValueHint::FilePath);
    arg = if spec.multiple {
        arg.num_args(1..).action(ArgAction::Set)
    } else {
        arg.action(ArgAction::Set)
    };
    if let Completion::MarkdownFile = spec.completion {
        // Folders are offered too, so a plan further down can be reached.
        arg = arg.add(ArgValueCompleter::new(PathCompleter::any().filter(
            |path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|end| end.eq_ignore_ascii_case("md"))
            },
        )));
    }
    arg
}

pub(crate) fn plan_group() -> ClapCommand {
    let mut group = ClapCommand::new("plan")
        .about("Validate plan dependencies and maintain their derived views.")
        .subcommand_required(true)
        .arg_required_else_help(true);
    for command in PLAN_COMMANDS {
        let mut sub = ClapCommand::new(command.name).about(command.about);
        for option in command.options {
            sub = sub.arg(build_arg(option));
        }
        for positional in command.positionals {
            sub = sub.arg(build_positional(positional));
        }
        group = group.subcommand(sub);
    }
    group
}

fn build_arg(spec: &OptionSpec) -> Arg {
    let mut arg = Arg::new(spec.id).long(spec.long).help(spec.help);
    arg = match spec.kind {
        ValueKind::Flag => arg.action(ArgAction::SetTrue),
        ValueKind::Value => arg
            .value_name(spec.value_name)
            .action(ArgAction::Set)
            .required(spec.required),
        ValueKind::Multiple => arg
            .value_name(spec.value_name)
            .action(ArgAction::Append)
            .required(spec.required),
    };
    if spec.id == "supervise" {
        arg = arg.overrides_with("no_supervise");
    } else if spec.id == "no_supervise" {
        arg = arg.overrides_with("supervise");
    }
    if let Some(hint) = spec.hint {
        arg = arg.value_hint(hint);
    }
    if let Completion::BindingKey = spec.completion {
        arg = arg.add(ArgValueCompleter::new(|current: &OsStr| {
            binding_completion(current)
        }));
    }
    arg
}

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some((name, command)) = matches.subcommand() else {
        output::note("fleet needs a command, such as apply");
        return ExitClass::Local;
    };
    let Some(spec) = COMMANDS.iter().find(|entry| entry.name == name) else {
        output::note("fleet needs a command, such as apply");
        return ExitClass::Local;
    };
    let flag = command.get_one::<String>("config_dir").map(Path::new);
    let folder = if spec.name == "bind" {
        match crate::selection::selected_config_dir(flag) {
            Ok(folder) => Some(folder),
            Err(problem)
                if problem == crate::selection::UNREGISTERED
                    && std::io::stdin().is_terminal()
                    && std::io::stderr().is_terminal() =>
            {
                // Let the workflow program prompt once for the initial folder.
                None
            }
            Err(problem) => {
                let problem = if problem == crate::selection::UNREGISTERED {
                    "no project config folder to bind: run `kontor fleet bind --config-dir <path>`"
                        .to_owned()
                } else {
                    problem
                };
                output::note(problem);
                return ExitClass::Local;
            }
        }
    } else {
        match crate::selection::selected_config_dir(flag) {
            Ok(folder) => Some(folder),
            Err(problem) => {
                output::note(problem);
                return ExitClass::Local;
            }
        }
    };
    let mut program = Command::new(PROGRAM);
    if let Some(folder) = folder {
        program.arg(format!("--config-dir={}", folder.display()));
    }
    program.arg(spec.name);
    for option in spec.options {
        if option.id == "config_dir" {
            continue;
        }
        match option.kind {
            ValueKind::Flag => {
                if command.get_flag(option.id) {
                    program.arg(format!("--{}", option.long));
                }
            }
            ValueKind::Value | ValueKind::Multiple => {
                if let Some(values) = command.get_many::<String>(option.id) {
                    for value in values {
                        program.arg(format!("--{}={value}", option.long));
                    }
                }
            }
        }
    }
    hand_over(program)
}

pub(crate) fn run_plan(matches: &ArgMatches) -> ExitClass {
    let Some((name, command)) = matches.subcommand() else {
        output::note("plan needs a command, such as validate");
        return ExitClass::Local;
    };
    let Some(spec) = PLAN_COMMANDS.iter().find(|entry| entry.name == name) else {
        output::note("plan needs a command, such as validate");
        return ExitClass::Local;
    };
    let flag = command.get_one::<String>("config_dir").map(Path::new);
    let folder = match crate::selection::selected_config_dir(flag) {
        Ok(folder) => folder,
        Err(problem) => {
            output::note(problem);
            return ExitClass::Local;
        }
    };
    let mut program = Command::new(PROGRAM);
    program.arg(format!("--config-dir={}", folder.display()));
    if let Some(key) = command.get_one::<String>("project_key") {
        program.arg(format!("--project-key={key}"));
    }
    program.arg("plan");
    program.arg(spec.name);
    for option in spec.options {
        if option.id == "config_dir" || option.id == "project_key" {
            continue;
        }
        match option.kind {
            ValueKind::Flag => {
                if command.get_flag(option.id) {
                    if option.id == "for_launch" && name == "validate" {
                        program.arg("--require-bindings");
                    } else {
                        program.arg(format!("--{}", option.long));
                    }
                }
            }
            ValueKind::Value | ValueKind::Multiple => {
                if let Some(values) = command.get_many::<String>(option.id) {
                    for value in values {
                        program.arg(format!("--{}={value}", option.long));
                    }
                }
            }
        }
    }
    for positional in spec.positionals {
        if let Some(values) = command.get_many::<String>(positional.id) {
            let values: Vec<&String> = values.collect();
            if values.is_empty() {
                continue;
            }
            program.arg("--");
            for value in values {
                program.arg(value);
            }
        }
    }
    hand_over(program)
}

/// Replace this process, so Ctrl+C reaches only the program that can undo.
#[cfg(unix)]
fn hand_over(mut program: Command) -> ExitClass {
    use std::os::unix::process::CommandExt as _;

    refused(&program.exec())
}

#[cfg(not(unix))]
fn hand_over(mut program: Command) -> ExitClass {
    match program.status() {
        Ok(status) => ExitClass::Code(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        ),
        Err(error) => refused(&error),
    }
}

fn refused(error: &std::io::Error) -> ExitClass {
    output::note(if error.kind() == ErrorKind::NotFound {
        "kontor-fleet is not installed; install the project's workflow program and run it again"
    } else {
        "kontor-fleet cannot be started"
    });
    ExitClass::Local
}

/// Read binding keys from the selected fleet, without state writes or network.
fn binding_completion(current: &OsStr) -> Vec<CompletionCandidate> {
    let flag = crate::git::completion_config_dir();
    let Ok(selected) = crate::selection::selected_config(flag.as_deref().map(Path::new)) else {
        return Vec::new();
    };
    let Some(keys) = binding_keys(&selected.root) else {
        return Vec::new();
    };
    let prefix = current.to_string_lossy();
    keys.into_iter()
        .filter(|key| key.starts_with(prefix.as_ref()))
        .map(CompletionCandidate::new)
        .collect()
}

fn binding_keys(folder: &Path) -> Option<Vec<String>> {
    let entry = folder.join("orchestration/orchestration.yml");
    let entry = entry.canonicalize().ok()?;
    if !entry.starts_with(folder) || !entry.is_file() {
        return None;
    }
    let document = read_yaml(&entry)?;
    let reference = document.get("fleet")?.as_str()?;
    let relative = Path::new(reference);
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        || !matches!(
            relative.extension().and_then(OsStr::to_str),
            Some("yml" | "yaml")
        )
    {
        return None;
    }
    let fleet = folder.join(relative).canonicalize().ok()?;
    if !fleet.starts_with(folder) || !fleet.is_file() {
        return None;
    }
    let document = read_yaml(&fleet)?;
    let mut keys: Vec<String> = document
        .get("bindings")?
        .as_mapping()?
        .keys()
        .filter_map(Yaml::as_str)
        .map(str::to_owned)
        .collect();
    keys.sort();
    keys.dedup();
    Some(keys)
}

fn read_yaml(path: &Path) -> Option<Yaml> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_yaml_ng::from_str(&text).ok()
}
