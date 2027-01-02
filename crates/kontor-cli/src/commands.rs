//! The command surface: registry-generated commands and explicit command groups.
//!
//! # Why there is no second command table here
//!
//! The CLI and the MCP server expose the same operations at the same authorities
//! with the same arguments. Writing that down twice would mean two lists that agree
//! until someone edits one, and the one that drifts is always the one with fewer
//! tests. So every registry-backed subcommand below is generated from
//! [`kontor_mcp::REGISTRY`]: adding a tool adds a command, and a command that named
//! a route the registry does not have cannot be written at all.
//!
//! Human-facing command groups with no MCP tool, route, realm or credential are
//! declared beside those generated commands in the same clap tree. They live in
//! [`explicit_command`], completion is derived from this one tree, and a test
//! refuses a group name that collides with a generated command.
//!
//! The only thing this module decides for registry commands is *spelling*.
//! `kontor_epic_apply` is a fine tool name and a poor command name, so the prefix
//! is dropped and the underscores become hyphens — mechanically, in
//! [`command_name`], which is a pure function over the registry rather than a
//! second naming decision per command.

use clap::{Arg, ArgAction, ArgMatches, Command};
use clap_complete::engine::{ArgValueCandidates, ArgValueCompleter, CompletionCandidate};
use kontor_mcp::{ArgType, CallerTier, REGISTRY, ToolSpec};

/// Command groups declared directly in the CLI beside the registry commands.
pub(crate) const EXPLICIT_GROUPS: &[&str] = &[
    "config",
    "confluence",
    "fleet",
    "git",
    "jira",
    "plan",
    "prompt",
    "session",
    "sync",
    "worktree",
    "workspace",
    "acp",
    "acpupr",
];

/// Registry-backed local commands a person types by name.
const HUMAN_LOCAL_COMMANDS: &[&str] = &["project-init", "shell-init"];

/// The only spellings `str::parse::<bool>` accepts.
const BOOL_VALUES: &[&str] = &["true", "false"];

fn visible_command(name: &str) -> bool {
    EXPLICIT_GROUPS.contains(&name) || HUMAN_LOCAL_COMMANDS.contains(&name)
}

fn closed_values(values: &'static [&'static str]) -> ArgValueCandidates {
    ArgValueCandidates::new(move || {
        values
            .iter()
            .map(|value| CompletionCandidate::new(*value))
            .collect()
    })
}

/// Give one generated name the `'static` lifetime clap's builder requires.
///
/// The command tree is built once per process from a fixed-size registry, so the
/// leak is bounded by the tool count and lasts exactly as long as the process that
/// needs it. Interning into a `OnceLock` would return the same memory with more
/// code and no benefit at this size.
fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

/// The command spelling of one tool name.
///
/// `kontor_epic_apply` becomes `epic-apply`, which is what a caller types after
/// `kontor`. Repeating the binary's own name in every subcommand would be noise.
#[must_use]
pub(crate) fn command_name(tool: &str) -> String {
    tool.strip_prefix("kontor_")
        .unwrap_or(tool)
        .replace('_', "-")
}

/// The flag spelling of one argument name.
#[must_use]
fn flag_name(argument: &str) -> String {
    argument.replace('_', "-")
}

/// The whole command tree with the human-facing commands in the short help.
#[must_use]
pub(crate) fn build() -> Command {
    build_tree(true)
}

/// The whole command tree with every command visible, for `kontor help --all`.
#[must_use]
pub(crate) fn all_help() -> String {
    let mut command = build_tree(false);
    command.build();
    let mut text = command.render_long_help().to_string();
    let helpers: Vec<String> = crate::helper::names_on_path()
        .into_iter()
        .filter(|name| name != "help" && !command_has_name(&command, name))
        .collect();
    if !helpers.is_empty() {
        text.push_str("\nHelper programs found on PATH:\n");
        for name in helpers {
            text.push_str(&format!("  {name}  (kontor-{name})\n"));
        }
    }
    text
}

/// Whether the built command tree already has a command or group called `name`.
pub(crate) fn has_command(name: &str) -> bool {
    command_has_name(&build(), name)
}

fn command_has_name(command: &clap::Command, name: &str) -> bool {
    command
        .get_subcommands()
        .any(|subcommand| subcommand.get_name() == name)
}

/// The completion command tree: the real tree plus the helper names found on
/// `PATH`. A real command keeps its own candidate.
pub(crate) fn completion_build() -> Command {
    let root = build();
    let helpers: Vec<String> = crate::helper::names_on_path()
        .into_iter()
        .filter(|name| name != "help" && !command_has_name(&root, name))
        .collect();
    helpers
        .into_iter()
        .fold(root, |root, name| root.subcommand(Command::new(leak(name))))
}

/// Render the help that `kontor help [TOPIC...]` asks for, as clap would
/// render `--help` on the root or on the named command path.
pub(crate) fn help(arguments: &[String]) -> Option<clap::Error> {
    let mut argv = vec!["kontor".to_owned()];
    let short = arguments.is_empty();
    argv.extend(arguments.iter().cloned());
    argv.push("--help".to_owned());
    let mut command = build_tree(short);
    command.try_get_matches_from_mut(argv).err()
}

fn build_tree(short: bool) -> Command {
    let mut root = Command::new("kontor")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Set up a Kontor project or operate one realm.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .disable_help_subcommand(true)
        .arg(
            Arg::new("state_root")
                .long("state-root")
                .value_name("PATH")
                // Global rather than required: clap refuses to make a global
                // argument required, and a per-subcommand copy would be 29 copies.
                // Only operations on a realm require this path.
                .global(true)
                .help("The realm's state root: the directory holding its credential file."),
        )
        .arg(
            Arg::new("tier")
                .long("tier")
                .value_name("TIER")
                .global(true)
                .default_value("observer")
                .add(ArgValueCandidates::new(|| {
                    CallerTier::ALL
                        .iter()
                        .map(|tier| CompletionCandidate::new(tier.as_str()))
                        .collect()
                }))
                .help(
                    "Which of the realm's secrets to act with. Defaults to observer, so a \
                     command that mutates has to say so.",
                ),
        )
        .arg(
            Arg::new("base_url")
                .long("base-url")
                .value_name("URL")
                .global(true)
                .help("Where the realm listens, when it is not on its default loopback port."),
        );
    if short {
        root = root.after_help("Run `kontor help --all` to list every command.");
    }

    let root = REGISTRY.iter().fold(root, |root, tool| {
        let name = command_name(tool.name);
        let mut command = subcommand(tool);
        if short && !visible_command(&name) {
            command = command.hide(true);
        }
        root.subcommand(command)
    });
    EXPLICIT_GROUPS.iter().fold(root, |root, name| {
        let mut command = explicit_command(name);
        if short && !visible_command(name) {
            command = command.hide(true);
        }
        root.subcommand(command)
    })
}

/// One hand-written command group with no tool, route, realm or credential.
///
/// A panic here is a build-time contract failure: [`EXPLICIT_GROUPS`] and this
/// match are the one list the collision test checks against the registry.
fn explicit_command(name: &str) -> Command {
    match name {
        "config" => crate::config::group(),
        "confluence" => confluence_group(),
        "fleet" => fleet_group(),
        "git" => git_group(),
        "jira" => jira_group(),
        "plan" => crate::fleet::plan_group(),
        "prompt" => prompt_command(),
        "session" => session_group(),
        "sync" => sync_command(),
        "worktree" => worktree_group(),
        "workspace" => workspace_group(),
        "acp" => acp_command(false),
        "acpupr" => acp_command(true),
        other => panic!("explicit command group {other} is not declared"),
    }
}

/// The `session` group: local chat identity changes with no route or credential.
fn session_group() -> Command {
    Command::new("session")
        .about("Change how this chat identifies its work.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("key")
                .about("Set this ad hoc lead chat's visible Jira key and jira.issue label.")
                .arg(
                    Arg::new("key")
                        .value_name("KEY")
                        .required(true)
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .help("Jira issue key whose epic or own key names the chat"),
                )
                .arg(
                    Arg::new("correct")
                        .long("correct")
                        .action(ArgAction::SetTrue)
                        .help("Replace an already set Jira key on this lead chat"),
                )
                .arg(
                    Arg::new("as_given")
                        .long("as-given")
                        .action(ArgAction::SetTrue)
                        .help("Use KEY as the chat key without reading Jira or configuration"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                ),
        )
}

/// The `fleet` group: it starts the workflow pack's own program.
fn fleet_group() -> Command {
    crate::fleet::group()
}

/// The `jira` group: search and change an issue status with no daemon.
fn jira_group() -> Command {
    Command::new("jira")
        .about("Search Jira issues and change an issue status.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("search")
                .about("Search selected-project issues and print one JSON object.")
                .arg(
                    Arg::new("query")
                        .short('q')
                        .long("query")
                        .value_name("QUERY")
                        .action(ArgAction::Set)
                        .default_value("")
                        .allow_hyphen_values(true)
                        .help("Text or a selected-project tracker key; empty lists the newest eligible issues"),
                )
                .arg(
                    Arg::new("class")
                        .long("class")
                        .value_name("CLASS")
                        .action(ArgAction::Set)
                        .value_parser(["epic", "non-epic", "eligible"])
                        .help("Restrict the issue-type class"),
                )
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .help("Include issues whose status category is Done"),
                )
                .arg(
                    Arg::new("limit")
                        .long("limit")
                        .value_name("N")
                        .action(ArgAction::Set)
                        .default_value("50")
                        .value_parser(clap::value_parser!(u32).range(1..=50))
                        .help("Maximum issues to return (1 to 50)"),
                )
                .arg(jira_config_dir_arg())
                .arg(jira_project_root_arg()),
        )
        .subcommand(
            Command::new("transition")
                .about("Change one Jira issue status.")
                .arg(
                    Arg::new("key")
                        .value_name("KEY")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::issue_candidates(current)
                        }))
                        .help("Jira issue key or bare numeric id"),
                )
                .arg(
                    Arg::new("to")
                        .long("to")
                        .value_name("STATUS")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::transition_candidates(current)
                        }))
                        .help("Target transition or status, by name or id"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Resolve the transition and print it without applying"),
                )
                .arg(jira_config_dir_arg())
                .arg(jira_project_root_arg()),
        )
        .subcommand(
            Command::new("create")
                .about("Create one Jira issue in the selected project.")
                .arg(
                    Arg::new("summary")
                        .long("summary")
                        .value_name("TEXT")
                        .required(true)
                        .action(ArgAction::Set)
                        .help("Issue summary (title)."),
                )
                .arg(
                    Arg::new("type")
                        .long("type")
                        .value_name("TYPE")
                        .action(ArgAction::Set)
                        .value_parser(clap::builder::PossibleValuesParser::new(
                            crate::jira::create_ticket_types().iter().copied(),
                        ))
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::create_type_candidates(current)
                        }))
                        .help("Work type, mapped to the Jira issue type from the selected config."),
                )
                .arg(
                    Arg::new("issue_type")
                        .long("issue-type")
                        .value_name("NAME")
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::create_issue_type_candidates(current)
                        }))
                        .help("Exact Jira issue type name instead of --type."),
                )
                .arg(
                    Arg::new("description")
                        .long("description")
                        .value_name("TEXT")
                        .action(ArgAction::Set)
                        .help("Markdown description."),
                )
                .arg(
                    Arg::new("description_file")
                        .long("description-file")
                        .value_name("FILE")
                        .action(ArgAction::Set)
                        .help("Markdown description from a file."),
                )
                .arg(
                    Arg::new("parent")
                        .long("parent")
                        .value_name("KEY")
                        .action(ArgAction::Set)
                        .help("Parent issue key."),
                )
                .arg(
                    Arg::new("labels")
                        .long("label")
                        .value_name("LABEL")
                        .action(ArgAction::Append)
                        .help("Label to set (repeatable)."),
                )
                .arg(
                    Arg::new("acceptance_criteria_file")
                        .long("acceptance-criteria-file")
                        .value_name("FILE")
                        .action(ArgAction::Set)
                        .help("Markdown; required for a User Story."),
                )
                .arg(
                    Arg::new("repro_steps_file")
                        .long("repro-steps-file")
                        .value_name("FILE")
                        .action(ArgAction::Set)
                        .help("Markdown; required for a Bug."),
                )
                .arg(
                    Arg::new("product")
                        .long("product")
                        .value_name("TEXT")
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::create_option_candidates("product", current)
                        }))
                        .help("Product select label (default from the selected config)."),
                )
                .arg(
                    Arg::new("service")
                        .long("service")
                        .value_name("TEXT")
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::create_option_candidates("service_name", current)
                        }))
                        .help("Service name select label."),
                )
                .arg(
                    Arg::new("severity")
                        .long("severity")
                        .value_name("TEXT")
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::create_option_candidates("severity", current)
                        }))
                        .help("Severity select label."),
                )
                .arg(
                    Arg::new("assignee")
                        .long("assignee")
                        .value_name("ACCOUNT_ID|self")
                        .action(ArgAction::Set)
                        .default_value("self")
                        .help("Assignee account id, or self for the authenticated account."),
                )
                .arg(
                    Arg::new("no_assignee")
                        .long("no-assignee")
                        .action(ArgAction::SetTrue)
                        .help("Create the issue unassigned instead of the default self-assignment."),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Validate and print the resolved fields as JSON without creating."),
                )
                .arg(jira_config_dir_arg()),
        )
        .subcommand(
            Command::new("describe")
                .about("Set or repair one Jira issue description with a reviewed hash.")
                .arg(
                    Arg::new("description_file")
                        .long("description-file")
                        .value_name("FILE")
                        .required(true)
                        .action(ArgAction::Set)
                        .help("Markdown body that replaces the description (whole-body)."),
                )
                .arg(
                    Arg::new("expect_hash")
                        .long("expect-hash")
                        .value_name("HASH")
                        .action(ArgAction::Set)
                        .help("The current description hash this body was reviewed against."),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Print the current and new ADF with hashes; writes nothing."),
                )
                .arg(jira_config_dir_arg())
                .arg(
                    Arg::new("key")
                        .value_name("KEY")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::issue_candidates(current)
                        }))
                        .help("Jira issue key or bare numeric id"),
                ),
        )
        .subcommand(
            Command::new("assign")
                .about("Set, re-point or clear one Jira issue assignee.")
                .arg(
                    Arg::new("to")
                        .long("to")
                        .value_name("ACCOUNT_ID|self")
                        .action(ArgAction::Set)
                        .default_value("self")
                        .help("Assignee account id, or self for the authenticated account."),
                )
                .arg(
                    Arg::new("unassign")
                        .long("unassign")
                        .action(ArgAction::SetTrue)
                        .help("Clear the assignee instead of setting one."),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Resolve and print the write without applying it."),
                )
                .arg(jira_config_dir_arg())
                .arg(
                    Arg::new("key")
                        .value_name("KEY")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::jira::issue_candidates(current)
                        }))
                        .help("Jira issue key or bare numeric id"),
                ),
        )
}

/// The `workspace` group: VS Code workspace shortcuts driven by selected config.
fn workspace_group() -> Command {
    Command::new("workspace")
        .about("List, open and check VS Code workspaces for the selected project.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list")
                .about("List .code-workspace names in the configured workspace folder.")
                .arg(jira_config_dir_arg())
                .arg(jira_project_root_arg()),
        )
        .subcommand(
            Command::new("open")
                .about("Open one workspace in VS Code with the code command.")
                .arg(
                    Arg::new("name")
                        .value_name("NAME")
                        .required(true)
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::workspace::open_candidates(current)
                        }))
                        .help("Workspace name, with or without .code-workspace"),
                )
                .arg(jira_config_dir_arg())
                .arg(jira_project_root_arg()),
        )
        .subcommand(
            Command::new("doctor")
                .about("Check .code-workspace files and optionally remove duplicate folders.")
                .arg(
                    Arg::new("fix")
                        .long("fix")
                        .action(ArgAction::SetTrue)
                        .help("Remove duplicate folder entries byte-preservingly"),
                )
                .arg(jira_config_dir_arg())
                .arg(jira_project_root_arg()),
        )
}

/// The `prompt` command: generate a Jira work-start prompt with no daemon.
fn prompt_command() -> Command {
    Command::new("prompt")
        .about("Generate a work-start prompt from a Jira issue.")
        .arg(
            Arg::new("from")
                .long("from")
                .value_name("KEY_OR_SEARCH")
                .required(true)
                .action(ArgAction::Set)
                .allow_hyphen_values(true)
                .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                    crate::jira::issue_candidates(current)
                }))
                .help("Jira issue key or search query"),
        )
        .arg(
            Arg::new("append")
                .long("append")
                .value_name("TEXT")
                .action(ArgAction::Append)
                .allow_hyphen_values(true)
                .help("Append custom steering text to the rendered prompt input (repeatable)"),
        )
        .arg(
            Arg::new("print_prompt")
                .long("print-prompt")
                .alias("print-input")
                .action(ArgAction::SetTrue)
                .help("Print the rendered model input to stderr before generating"),
        )
        .arg(
            Arg::new("write_field")
                .long("write-field")
                .alias("write-ai-interpretation")
                .action(ArgAction::SetTrue)
                .help("Write the generated prompt into the configured Jira field"),
        )
        .arg(
            Arg::new("force")
                .long("force")
                .action(ArgAction::SetTrue)
                .help("Replace existing field content without a matching top heading"),
        )
        .arg(
            Arg::new("copy")
                .long("copy")
                .action(ArgAction::SetTrue)
                .help("Copy the generated prompt to the system clipboard"),
        )
        .arg(
            Arg::new("stdout")
                .long("stdout")
                .action(ArgAction::SetTrue)
                .help("Print the generated prompt to stdout even when --copy is used"),
        )
        .arg(jira_config_dir_arg())
}

/// The `confluence` group: publish, pull, sync and spaces with no daemon.
fn confluence_group() -> Command {
    Command::new("confluence")
        .about("Publish, pull and sync Confluence pages.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("publish")
                .about("Publish a Markdown file or folder to Confluence.")
                .arg(
                    Arg::new("source")
                        .value_name("PATH")
                        .required(true)
                        .action(ArgAction::Set)
                        .help("Markdown file or folder to publish"),
                )
                .arg(
                    Arg::new("to")
                        .long("to")
                        .value_name("PATH")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::confluence::space_candidates(current)
                        }))
                        .help("Confluence parent page path, optionally starting with SPACEKEY/"),
                )
                .arg(
                    Arg::new("title")
                        .long("title")
                        .value_name("TEXT")
                        .action(ArgAction::Set)
                        .help("Override the page title"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Preview without creating, updating or attaching"),
                )
                .arg(jira_config_dir_arg()),
        )
        .subcommand(
            Command::new("pull")
                .about("Download a Confluence page as a Markdown file.")
                .arg(
                    Arg::new("page")
                        .value_name("PAGE")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::confluence::space_candidates(current)
                        }))
                        .help("Page path, content number or browser address"),
                )
                .arg(
                    Arg::new("to")
                        .long("to")
                        .value_name("DIR")
                        .action(ArgAction::Set)
                        .default_value(".")
                        .help("Local directory to save the Markdown file"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Preview without writing the local file"),
                )
                .arg(jira_config_dir_arg()),
        )
        .subcommand(
            Command::new("sync")
                .about("Sync a Markdown file or folder with Confluence.")
                .arg(
                    Arg::new("source")
                        .value_name("PATH")
                        .required(true)
                        .action(ArgAction::Set)
                        .help("Markdown file or folder to sync"),
                )
                .arg(
                    Arg::new("to")
                        .long("to")
                        .value_name("PATH")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::confluence::space_candidates(current)
                        }))
                        .help("Confluence parent page path"),
                )
                .arg(
                    Arg::new("recursive")
                        .long("recursive")
                        .action(ArgAction::SetTrue)
                        .help("Scan subdirectories for .md files (default)"),
                )
                .arg(
                    Arg::new("no_recursive")
                        .long("no-recursive")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("recursive")
                        .help("Only scan the top-level folder"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Print the plan without making any change"),
                )
                .arg(
                    Arg::new("force")
                        .long("force")
                        .value_name("DIRECTION")
                        .action(ArgAction::Set)
                        .value_parser(["local", "confluence"])
                        .help("Force sync direction: local push or confluence pull"),
                )
                .arg(jira_config_dir_arg()),
        )
        .subcommand(
            Command::new("spaces")
                .about("List available Confluence spaces.")
                .arg(jira_config_dir_arg()),
        )
}

fn jira_config_dir_arg() -> Arg {
    Arg::new("config_dir")
        .long("config-dir")
        .value_name("PATH")
        .action(ArgAction::Set)
        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR")
}

fn jira_project_root_arg() -> Arg {
    Arg::new("project_root")
        .long("project-root")
        .value_name("PATH")
        .action(ArgAction::Set)
        .help("Workspace root used to find the branch name for completion")
}

fn auto_provider_arg() -> Arg {
    Arg::new("auto_provider")
        .long("auto-provider")
        .value_name("PROVIDER")
        .action(ArgAction::Set)
        .value_parser(["ai", "heuristic"])
        .default_value("ai")
        .add(ArgValueCandidates::new(|| {
            vec![
                CompletionCandidate::new("ai"),
                CompletionCandidate::new("heuristic"),
            ]
        }))
        .help("Provider used with --auto (default: ai)")
}

fn acp_repo_arg() -> Arg {
    Arg::new("repo")
        .long("repo")
        .value_name("NAME")
        .action(ArgAction::Set)
        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
            crate::git::repo_completion(current)
        }))
        .help("Target repository, path or workspace root alias")
}

fn acp_transition_arg() -> Arg {
    Arg::new("transition")
        .long("transition")
        .value_name("TRANSITION")
        .action(ArgAction::Set)
        .allow_hyphen_values(true)
        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
            crate::git::commit_transition_completion(current)
        }))
        .help("With --create-pr, transition the branch issue after the PR is open")
}

fn acp_flag(name: &'static str, long: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(long)
        .action(ArgAction::SetTrue)
        .help(help)
}

fn acp_command(upr: bool) -> Command {
    let (name, about) = if upr {
        (
            "acpupr",
            "Auto-commit with a generated message, push, open a pull request and include untracked files.",
        )
    } else {
        (
            "acp",
            "Auto-commit with a generated message and push the branch.",
        )
    };
    let mut command = Command::new(name)
        .about(about)
        .arg(acp_repo_arg())
        .arg(auto_provider_arg())
        .arg(acp_flag(
            "allow_protected_push",
            "allow-protected-push",
            "Allow pushing a protected branch and append the policy notice",
        ))
        .arg(acp_flag(
            "include_unstaged",
            "include-unstaged",
            "Also include changed tracked files that are not staged",
        ))
        .arg(acp_flag(
            "print_prompt",
            "print-prompt",
            "Print the rendered prompt before requesting a generated commit message",
        ))
        .arg(acp_flag(
            "force_release",
            "force-release",
            "Append --force-release to the commit message body",
        ))
        .arg(acp_transition_arg())
        .arg(acp_flag(
            "pull",
            "pull",
            "Pull latest changes before the commit flow",
        ))
        .arg(acp_flag(
            "dry_run",
            "dry-run",
            "Run every preflight and show planned commands without changing anything",
        ))
        .arg(acp_flag(
            "skip_build",
            "skip-build",
            "Append [skip build] to the commit message body",
        ))
        .arg(
            Arg::new("config_dir")
                .long("config-dir")
                .value_name("PATH")
                .action(ArgAction::Set)
                .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
        )
        .arg(
            Arg::new("project_root")
                .long("project-root")
                .value_name("PATH")
                .action(ArgAction::Set)
                .help("Workspace root; defaults to walking up to the repository catalog"),
        );
    if !upr {
        command = command
            .arg(acp_flag(
                "include_untracked",
                "include-untracked",
                "Also include non-ignored untracked files",
            ))
            .arg(acp_flag(
                "skip_jira_key",
                "skip-jira-key",
                "Append --skip-jira-key to the commit message body",
            ))
            .arg(acp_flag(
                "create_pr",
                "create-pr",
                "After a successful push, create or reuse the GitHub pull request",
            ))
            .arg(acp_flag(
                "close_source_branch",
                "close-source-branch",
                "Preserve compatibility with commit flow settings; branch deletion is controlled by repository merge settings",
            ))
            .arg(acp_flag(
                "keep_branch",
                "keep-branch",
                "Preserve compatibility with commit flow settings; branch deletion is controlled by repository merge settings",
            ))
            .arg(acp_flag(
                "force",
                "force",
                "With --create-pr, push the branch and open the PR without creating a commit",
            ));
    }
    command
}

fn workspace_config_dir_arg() -> Arg {
    Arg::new("config_dir")
        .long("config-dir")
        .value_name("PATH")
        .action(ArgAction::Set)
        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR")
}

fn workspace_project_root_arg() -> Arg {
    Arg::new("project_root")
        .long("project-root")
        .value_name("PATH")
        .action(ArgAction::Set)
        .help("Workspace root; defaults to walking up to the repository catalog")
}

fn jobs_arg(default: &'static str, help: &'static str) -> Arg {
    Arg::new("jobs")
        .long("jobs")
        .value_name("N")
        .default_value(default)
        .value_parser(clap::value_parser!(u64).range(1..))
        .action(ArgAction::Set)
        .help(help)
}

fn scoped_scope_arg(required: bool) -> Arg {
    Arg::new("scope")
        .value_name("SCOPE")
        .required(required)
        .action(ArgAction::Set)
        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
            crate::git::scope_completion(current)
        }))
        .help("Repository, module name, domain, alias or workspace root")
}

fn remote_arg() -> Arg {
    Arg::new("remote")
        .long("remote")
        .value_name("REMOTE")
        .default_value("origin")
        .action(ArgAction::Set)
        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
            crate::git::remote_completion(current)
        }))
        .help("Git remote name")
}

fn pull_command() -> Command {
    Command::new("pull")
        .about("Pull selected repositories with fast-forward only.")
        .arg(
            Arg::new("with_dependents")
                .long("with-dependents")
                .action(ArgAction::SetTrue)
                .help("Refused: name repositories with --repo instead"),
        )
        .arg(
            Arg::new("target_only")
                .long("target-only")
                .action(ArgAction::SetTrue)
                .help("Accepted compatibility flag; no dependents are expanded"),
        )
        .arg(jobs_arg("40", "Repositories to pull in parallel"))
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("Show planned pull commands without executing"),
        )
        .arg(workspace_config_dir_arg())
        .arg(workspace_project_root_arg())
}

fn prune_branches_command() -> Command {
    Command::new("prune-branches")
        .about("Delete local branches whose remote branch is gone.")
        .arg(remote_arg())
        .arg(
            Arg::new("force")
                .long("force")
                .action(ArgAction::SetTrue)
                .help("Force-delete local branches (uses git branch -D)"),
        )
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("Show branches that would be deleted without changing refs"),
        )
        .arg(workspace_config_dir_arg())
        .arg(workspace_project_root_arg())
}

fn verify_pointers_command(name: &'static str) -> Command {
    Command::new(name)
        .about("Verify module checkouts against their catalog branch.")
        .arg(remote_arg())
        .arg(
            Arg::new("branch")
                .long("branch")
                .value_name("BRANCH")
                .action(ArgAction::Set)
                .help("Branch to verify against (default: configured base branch)"),
        )
        .arg(
            Arg::new("no_fetch")
                .long("no-fetch")
                .action(ArgAction::SetTrue)
                .help("Skip fetching module remotes before verification"),
        )
        .arg(
            Arg::new("fix")
                .long("fix")
                .action(ArgAction::SetTrue)
                .help("Fast-forward eligible clean, on-branch checkouts"),
        )
        .arg(
            Arg::new("strict")
                .long("strict")
                .action(ArgAction::SetTrue)
                .help("Fail verification on a dirty checkout instead of skipping it"),
        )
        .arg(
            Arg::new("registry_fallback")
                .long("registry-fallback")
                .action(ArgAction::SetTrue)
                .help("Include registry-linked dependencies when package.json has no link: deps"),
        )
        .arg(jobs_arg("40", "Repositories to verify in parallel"))
        .arg(
            Arg::new("verbose_results")
                .long("verbose-results")
                .action(ArgAction::SetTrue)
                .help("Show per-repo verification results during execution"),
        )
        .arg(workspace_config_dir_arg())
        .arg(workspace_project_root_arg())
}

fn sync_check_command() -> Command {
    Command::new("sync-check")
        .about("Check ahead/behind sync state across selected repositories.")
        .arg(remote_arg())
        .arg(
            Arg::new("branch")
                .long("branch")
                .value_name("BRANCH")
                .action(ArgAction::Set)
                .help("Remote branch to compare against (default: configured base branch)"),
        )
        .arg(
            Arg::new("fetch")
                .long("fetch")
                .action(ArgAction::SetTrue)
                .help("Fetch remote refs before checking ahead/behind (default)"),
        )
        .arg(
            Arg::new("no_fetch")
                .long("no-fetch")
                .action(ArgAction::SetTrue)
                .help("Do not fetch remote refs before checking ahead/behind"),
        )
        .arg(jobs_arg("40", "Repositories to check in parallel"))
        .arg(
            Arg::new("verbose")
                .long("verbose")
                .action(ArgAction::SetTrue)
                .help("Show underlying Git commands and detailed errors"),
        )
        .arg(workspace_config_dir_arg())
        .arg(workspace_project_root_arg())
}

fn git_init_command() -> Command {
    Command::new("init")
        .about("Sync catalog modules; compatibility alias of kontor sync.")
        .arg(scoped_scope_arg(false))
        .arg(
            Arg::new("remote")
                .long("remote")
                .action(ArgAction::SetTrue)
                .help("Legacy compatibility flag; sync behavior is unchanged"),
        )
        .arg(
            Arg::new("recursive")
                .long("recursive")
                .action(ArgAction::SetTrue)
                .help("Legacy compatibility flag; sync behavior is unchanged"),
        )
        .arg(
            Arg::new("no_recursive")
                .long("no-recursive")
                .action(ArgAction::SetTrue)
                .help("Legacy compatibility flag; catalog has no nested modules"),
        )
        .arg(jobs_arg("4", "Catalog modules to sync in parallel"))
        .arg(
            Arg::new("interactive")
                .long("interactive")
                .action(ArgAction::SetTrue)
                .help("Legacy compatibility flag; sync behavior is unchanged"),
        )
        .arg(
            Arg::new("no_interactive")
                .long("no-interactive")
                .action(ArgAction::SetTrue)
                .help("Legacy compatibility flag; sync behavior is unchanged"),
        )
        .arg(
            Arg::new("force_drop")
                .long("force-drop")
                .action(ArgAction::SetTrue)
                .help("Discard local blockers in scoped modules before sync"),
        )
        .arg(
            Arg::new("verbose")
                .long("verbose")
                .action(ArgAction::SetTrue)
                .help("Legacy compatibility flag; sync behavior is unchanged"),
        )
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("Show planned catalog sync without executing"),
        )
        .arg(workspace_config_dir_arg())
        .arg(workspace_project_root_arg())
}

fn sync_command() -> Command {
    Command::new("sync")
        .about("Clone missing workspace modules and fast-forward clean ones.")
        .arg(scoped_scope_arg(false))
        .arg(jobs_arg("4", "Modules to sync in parallel"))
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("Show planned clone/fast-forward actions without running them"),
        )
        .arg(
            Arg::new("force_drop")
                .long("force-drop")
                .action(ArgAction::SetTrue)
                .help("Discard local blockers in scoped modules before sync"),
        )
        .arg(workspace_config_dir_arg())
        .arg(workspace_project_root_arg())
}

/// The `git` group: local Git inspection with no route or credential.
fn git_group() -> Command {
    Command::new("git")
        .about("Inspect the selected workspace's Git state.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .arg(
            Arg::new("repo")
                .long("repo")
                .value_name("NAME")
                .global(true)
                .action(ArgAction::Set)
                .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                    crate::git::scope_completion(current)
                }))
                .help("Target repository, path or workspace root alias"),
        )
        .subcommand(
            branch_source_options(
            Command::new("checkout")
                .about("Switch branches in the selected workspace's repositories.")
                .arg(
                    Arg::new("create_branch")
                        .short('b')
                        .action(ArgAction::SetTrue)
                        .help("Create a branch from a Jira issue or hotpatch tag"),
                )
                .arg(
                    Arg::new("branch")
                        .value_name("BRANCH")
                        .required(false)
                        .add(ArgValueCandidates::new(crate::git::checkout_completion_candidates)),
                )
                .arg(
                    Arg::new("fallback_branch")
                        .long("fallback-branch")
                        .value_name("BRANCH")
                        .action(ArgAction::Set)
                        .help("Fallback branch when the target does not exist (default: configured base branch)"),
                )
                .arg(
                    Arg::new("jobs")
                        .long("jobs")
                        .value_name("N")
                        .value_parser(clap::value_parser!(u64).range(1..))
                        .action(ArgAction::Set)
                        .help("Repositories to switch in parallel (at most 8 run at once)"),
                )
                .arg(
                    Arg::new("latest")
                        .long("latest")
                        .action(ArgAction::SetTrue)
                        .help("After switching, fetch origin and fast-forward each repository"),
                )
                .arg(
                    Arg::new("no_latest")
                        .long("no-latest")
                        .action(ArgAction::SetTrue)
                        .help("Disable automatic latest sync on the configured base branch"),
                )
                .arg(
                    Arg::new("force_drop")
                        .long("force-drop")
                        .action(ArgAction::SetTrue)
                        .help("Discard local blockers in the chosen repositories only"),
                )
                .arg(
                    Arg::new("safe_carry")
                        .long("safe-carry")
                        .action(ArgAction::SetTrue)
                        .help("Safely carry uncommitted changes across the switch"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Show the branch switch plan without changing anything"),
                )
                .arg(
                    Arg::new("verbose")
                        .long("verbose")
                        .action(ArgAction::SetTrue)
                        .help("Show the underlying Git commands and output"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("project_root")
                        .long("project-root")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Workspace root; defaults to walking up to the repository catalog"),
                ),
            ),
        )
        .subcommand(
            Command::new("branch")
                .about("Create or list branches in the selected repository.")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(
                    branch_source_options(
                        Command::new("create")
                            .about("Create a branch from a Jira issue or hotpatch tag.")
                            .arg(
                                Arg::new("dry_run")
                                    .long("dry-run")
                                    .action(ArgAction::SetTrue)
                                    .help("Show planned branch commands"),
                            )
                            .arg(
                                Arg::new("verbose")
                                    .long("verbose")
                                    .action(ArgAction::SetTrue)
                                    .help("Show the underlying Git commands and output"),
                            )
                            .arg(
                                Arg::new("config_dir")
                                    .long("config-dir")
                                    .value_name("PATH")
                                    .action(ArgAction::Set)
                                    .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                            )
                            .arg(
                                Arg::new("project_root")
                                    .long("project-root")
                                    .value_name("PATH")
                                    .action(ArgAction::Set)
                                    .help("Workspace root; defaults to walking up to the repository catalog"),
                            ),
                    ),
                )
                .subcommand(
                    Command::new("list")
                        .about("List branches in the selected repository.")
                        .arg(
                            Arg::new("all")
                                .long("all")
                                .action(ArgAction::SetTrue)
                                .help("Show local and remote branches"),
                        )
                        .arg(
                            Arg::new("config_dir")
                                .long("config-dir")
                                .value_name("PATH")
                                .action(ArgAction::Set)
                                .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                        )
                        .arg(
                            Arg::new("project_root")
                                .long("project-root")
                                .value_name("PATH")
                                .action(ArgAction::Set)
                                .help("Workspace root; defaults to walking up to the repository catalog"),
                        ),
                ),
        )
        .subcommand(
            Command::new("commit")
                .about("Commit chosen files in one repository and optionally push the branch.")
                .arg(
                    Arg::new("message")
                        .short('m')
                        .long("message")
                        .value_name("MESSAGE")
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .help("Commit message for the selected changes"),
                )
                .arg(
                    Arg::new("auto")
                        .long("auto")
                        .action(ArgAction::SetTrue)
                        .help("Generate the commit message from the selected changes"),
                )
                .arg(auto_provider_arg())
                .arg(
                    Arg::new("print_prompt")
                        .long("print-prompt")
                        .action(ArgAction::SetTrue)
                        .help("Print the rendered prompt before requesting a generated commit message"),
                )
                .arg(
                    Arg::new("pull")
                        .long("pull")
                        .action(ArgAction::SetTrue)
                        .help("Pull the branch before the commit flow"),
                )
                .arg(
                    Arg::new("include_unstaged")
                        .long("include-unstaged")
                        .action(ArgAction::SetTrue)
                        .help("Also include changed tracked files that are not staged"),
                )
                .arg(
                    Arg::new("include_untracked")
                        .long("include-untracked")
                        .action(ArgAction::SetTrue)
                        .help("Also include non-ignored untracked files"),
                )
                .arg(
                    Arg::new("push")
                        .long("push")
                        .action(ArgAction::SetTrue)
                        .help("Publish the branch to its remote branch after committing"),
                )
                .arg(
                    Arg::new("create_pr")
                        .long("create-pr")
                        .action(ArgAction::SetTrue)
                        .help("After a successful push, create or reuse the GitHub pull request"),
                )
                .arg(
                    Arg::new("draft")
                        .long("draft")
                        .action(ArgAction::SetTrue)
                        .help("With --create-pr, open a new pull request as a draft"),
                )
                .arg(
                    Arg::new("pr_title")
                        .long("pr-title")
                        .value_name("TITLE")
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .help("With --create-pr, override the pull request title"),
                )
                .arg(
                    Arg::new("pr_body")
                        .long("pr-body")
                        .value_name("BODY")
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .help("With --create-pr, override the pull request body"),
                )
                .arg(
                    Arg::new("force")
                        .long("force")
                        .action(ArgAction::SetTrue)
                        .help("With --create-pr, push the branch and open the PR without creating a commit"),
                )
                .arg(
                    Arg::new("transition")
                        .long("transition")
                        .value_name("TRANSITION")
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::git::commit_transition_completion(current)
                        }))
                        .help("With --create-pr, transition the branch issue after the PR is open"),
                )
                .arg(
                    Arg::new("allow_protected_push")
                        .long("allow-protected-push")
                        .action(ArgAction::SetTrue)
                        .help("Allow pushing a protected branch and append the policy notice"),
                )
                .arg(
                    Arg::new("without_attestation")
                        .long("without-attestation")
                        .action(ArgAction::SetTrue)
                        .help("Publish without a Kontor publication attestation"),
                )
                .arg(
                    Arg::new("skip_jira_key")
                        .long("skip-jira-key")
                        .action(ArgAction::SetTrue)
                        .help("Append --skip-jira-key to the commit message body"),
                )
                .arg(
                    Arg::new("force_release")
                        .long("force-release")
                        .action(ArgAction::SetTrue)
                        .help("Append --force-release to the commit message body"),
                )
                .arg(
                    Arg::new("skip_build")
                        .long("skip-build")
                        .action(ArgAction::SetTrue)
                        .help("Append [skip build] to the commit message body"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Run every preflight and show planned commands without changing anything"),
                )
                .arg(
                    Arg::new("verbose")
                        .long("verbose")
                        .action(ArgAction::SetTrue)
                        .help("Show the underlying Git commands and output"),
                )
                .arg(
                    Arg::new("show_commands")
                        .long("show-commands")
                        .action(ArgAction::SetTrue)
                        .help("Show planned Git commands without full Git output"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("project_root")
                        .long("project-root")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Workspace root; defaults to walking up to the repository catalog"),
                ),
        )
        .subcommand(
            Command::new("merge-pr")
                .about("Squash-merge the attested pull request, bound to its judged head.")
                .arg(
                    Arg::new("pr")
                        .long("pr")
                        .value_name("NUMBER")
                        .action(ArgAction::Set)
                        .value_parser(clap::value_parser!(i64))
                        .allow_hyphen_values(true)
                        .help("Pull request number; defaults to the open PR of the current branch"),
                )
                .arg(
                    Arg::new("match_head")
                        .long("match-head")
                        .value_name("SHA")
                        .action(ArgAction::Set)
                        .allow_hyphen_values(true)
                        .help("Refuse unless the pull request is still at this head commit"),
                )
                .arg(
                    Arg::new("delete_branch")
                        .long("delete-branch")
                        .action(ArgAction::SetTrue)
                        .help("Delete the branch after merging"),
                )
                .arg(
                    Arg::new("without_attestation")
                        .long("without-attestation")
                        .action(ArgAction::SetTrue)
                        .help("Merge without a Kontor publication attestation (explicit exception)"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Show the merge that would run without changing anything"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("project_root")
                        .long("project-root")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Workspace root; defaults to walking up to the repository catalog"),
                ),
        )
        .subcommand(
            Command::new("status")
                .about("Show the workspace status.")
                .arg(
                    Arg::new("full")
                        .long("full")
                        .action(ArgAction::SetTrue)
                        .help("List every changed file"),
                )
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .help("Include clean modules"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Emit schema-v1 JSON"),
                )
                .arg(
                    Arg::new("deep")
                        .long("deep")
                        .action(ArgAction::SetTrue)
                        .help("Also scan for dangling commits"),
                )
                .arg(
                    Arg::new("watch")
                        .long("watch")
                        .action(ArgAction::SetTrue)
                        .help("Re-render status until interrupted (Ctrl+C)"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("project_root")
                        .long("project-root")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Workspace root; defaults to walking up to the repository catalog"),
                ),
        )
        .subcommand(git_init_command())
        .subcommand(pull_command())
        .subcommand(prune_branches_command())
        .subcommand(verify_pointers_command("verify-pointers"))
        .subcommand(verify_pointers_command("verify-pointer"))
        .subcommand(sync_check_command())
}

/// The `worktree` group: child-repo worktrees below `.worktrees`.
fn worktree_group() -> Command {
    let module_arg = |required: bool| {
        let arg = Arg::new("mod")
            .long("mod")
            .value_name("MODULE")
            .action(ArgAction::Set)
            .add(ArgValueCandidates::new(
                crate::git::worktree_module_completion,
            ))
            .help("Catalog path of the module (e.g. shared/one)");
        if required { arg.required(true) } else { arg }
    };
    Command::new("worktree")
        .about("Create, list and remove child-repository worktrees.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("add")
                .about("Create a child worktree for one catalog module.")
                .arg(
                    Arg::new("issue")
                        .value_name("ISSUE")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::git::worktree_issue_completion(current)
                        }))
                        .help("Jira issue key, e.g. KEY-123"),
                )
                .arg(module_arg(true))
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Show what would happen without changing anything"),
                )
                .arg(
                    Arg::new("verbose")
                        .long("verbose")
                        .action(ArgAction::SetTrue)
                        .help("Show underlying Git commands and output"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("project_root")
                        .long("project-root")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Workspace root; defaults to walking up to the repository catalog"),
                ),
        )
        .subcommand(
            Command::new("list")
                .about("List child worktrees below .worktrees.")
                .arg(module_arg(false))
                .arg(
                    Arg::new("verbose")
                        .long("verbose")
                        .action(ArgAction::SetTrue)
                        .help("Show underlying Git commands and output"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("project_root")
                        .long("project-root")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Workspace root; defaults to walking up to the repository catalog"),
                ),
        )
        .subcommand(
            Command::new("remove")
                .about("Remove a child worktree, never the canonical clone.")
                .arg(
                    Arg::new("issue")
                        .value_name("ISSUE")
                        .required(true)
                        .action(ArgAction::Set)
                        .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                            crate::git::worktree_remove_completion(current)
                        }))
                        .help("Jira issue key or worktree slug"),
                )
                .arg(module_arg(true))
                .arg(
                    Arg::new("force")
                        .long("force")
                        .action(ArgAction::SetTrue)
                        .help("Remove despite commits absent from remotes or dangling commits"),
                )
                .arg(
                    Arg::new("dry_run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Show what would happen without changing anything"),
                )
                .arg(
                    Arg::new("verbose")
                        .long("verbose")
                        .action(ArgAction::SetTrue)
                        .help("Show underlying Git commands and output"),
                )
                .arg(
                    Arg::new("config_dir")
                        .long("config-dir")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Selected project config folder; overrides KONTOR_CONFIG_DIR"),
                )
                .arg(
                    Arg::new("project_root")
                        .long("project-root")
                        .value_name("PATH")
                        .action(ArgAction::Set)
                        .help("Workspace root; defaults to walking up to the repository catalog"),
                ),
        )
}

/// Branch-create source options shared by both spellings.
fn branch_source_options(command: Command) -> Command {
    command
        .arg(
            Arg::new("from")
                .long("from")
                .value_name("KEY")
                .action(ArgAction::Set)
                .allow_hyphen_values(true)
                .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                    crate::git::branch_issue_completion(current)
                }))
                .help("Jira issue key or search term for the selected project"),
        )
        .arg(
            Arg::new("from_hotpatch")
                .long("from-hotpatch")
                .value_name("VERSION")
                .action(ArgAction::Set)
                .allow_hyphen_values(true)
                .add(ArgValueCompleter::new(|current: &std::ffi::OsStr| {
                    crate::git::branch_hotpatch_completion(current)
                }))
                .help("Create or switch releases/v{version} from a matching git tag"),
        )
        .arg(
            Arg::new("branch_type")
                .long("type")
                .value_name("TYPE")
                .action(ArgAction::Set)
                .default_value("auto")
                .allow_hyphen_values(true)
                .add(ArgValueCandidates::new(crate::git::branch_type_completion))
                .help("Branch type from the selected project policy; auto derives it from the Jira issue type"),
        )
        .arg(
            Arg::new("title")
                .long("title")
                .value_name("TITLE")
                .action(ArgAction::Set)
                .allow_hyphen_values(true)
                .help("Optional branch description override"),
        )
        .arg(
            Arg::new("manual")
                .long("manual")
                .action(ArgAction::SetTrue)
                .help("Skip the Jira API and use explicit --type and --title"),
        )
        .arg(
            Arg::new("side_work")
                .long("side-work")
                .action(ArgAction::SetTrue)
                .help("Create a branch for small side work without setting this chat's Jira key"),
        )
}

/// One tool's subcommand, with one flag per declared argument.
fn subcommand(tool: &'static ToolSpec) -> Command {
    let command = Command::new(leak(command_name(tool.name))).about(tool.about);
    tool.args.iter().fold(command, |command, argument| {
        let arg = Arg::new(argument.name)
            .long(leak(flag_name(argument.name)))
            .value_name(value_name(argument.ty))
            .required(argument.required)
            .action(ArgAction::Set)
            .help(argument.about);
        // Complete a closed set's values without changing the parser: the
        // dispatcher still validates the declared type and reports one envelope.
        let arg = match argument.ty {
            ArgType::Enum(values) => arg.add(closed_values(values)),
            ArgType::Bool => arg.add(closed_values(BOOL_VALUES)),
            _ => arg,
        };
        command.arg(arg)
    })
}

/// What one argument's value looks like in `--help`.
const fn value_name(ty: ArgType) -> &'static str {
    match ty {
        ArgType::Revision | ArgType::SpecVersion | ArgType::U32 | ArgType::U64 | ArgType::I64 => {
            "N"
        }
        ArgType::Bool => "true|false",
        ArgType::EpicSelector => "EPIC_UUID_OR_JIRA_KEY",
        ArgType::TaskSelector => "TASK_UUID_OR_JIRA_KEY",
        ArgType::TextArray | ArgType::ObjectArray(_) => "JSON_ARRAY",
        ArgType::Json => "JSON",
        ArgType::Timestamp => "RFC3339",
        _ => "VALUE",
    }
}

/// The tool one set of matches names, if any.
#[must_use]
pub(crate) fn resolve(matches: &ArgMatches) -> Option<(&'static ToolSpec, &ArgMatches)> {
    let (name, sub) = matches.subcommand()?;
    let tool = REGISTRY
        .iter()
        .find(|tool| command_name(tool.name) == name)?;
    Some((tool, sub))
}

/// Turn one subcommand's matches into the argument object the dispatcher takes.
///
/// The conversion is by declared type, so `--expected-revision 7` becomes the
/// number `7` rather than the string `"7"` — the dispatcher validates against the
/// same declaration, and a CLI that sent everything as text would be refused by it.
///
/// # Errors
/// Returns the flag and the rule when a value is not the shape its type declares.
/// Nothing is dispatched in that case.
pub(crate) fn arguments(
    tool: &ToolSpec,
    matches: &ArgMatches,
) -> Result<serde_json::Value, String> {
    let mut object = serde_json::Map::new();
    for argument in tool.args {
        let Some(raw) = matches.get_one::<String>(argument.name) else {
            continue;
        };
        let message;
        let raw = if tool.name == "kontor_msteams_send" && argument.name == "message" {
            if raw != "-" {
                return Err("Use --message - and provide the Teams text on standard input".into());
            }
            message = read_message(std::io::stdin().lock())?;
            &message
        } else {
            raw
        };
        let value = convert(argument.ty, raw)
            .map_err(|rule| format!("--{} is not valid: {rule}", flag_name(argument.name)))?;
        object.insert(argument.name.to_owned(), value);
    }
    Ok(serde_json::Value::Object(object))
}

fn read_message(input: impl std::io::Read) -> Result<String, String> {
    use std::io::Read;
    let mut text = String::new();
    input
        .take(601)
        .read_to_string(&mut text)
        .map_err(|_| "Expected UTF-8 Teams text on standard input".to_owned())?;
    if text.len() > 600 || text.trim().is_empty() {
        return Err("Expected 1 to 600 bytes of Teams text".into());
    }
    Ok(text)
}

#[test]
fn msteams_stdin_is_bounded_and_preserves_text() {
    assert_eq!(read_message("hello\n".as_bytes()).unwrap(), "hello\n");
    assert!(read_message(" ".as_bytes()).is_err());
    assert!(read_message("x".repeat(601).as_bytes()).is_err());
}

/// Convert one text value into the JSON shape its declared type calls for.
fn convert(ty: ArgType, raw: &str) -> Result<serde_json::Value, String> {
    match ty {
        ArgType::Revision | ArgType::SpecVersion | ArgType::U32 | ArgType::U64 => raw
            .parse::<u64>()
            .map(serde_json::Value::from)
            .map_err(|_| "a non-negative integer".to_owned()),
        ArgType::I64 => raw
            .parse::<i64>()
            .map(serde_json::Value::from)
            .map_err(|_| "an integer".to_owned()),
        ArgType::Bool => raw
            .parse::<bool>()
            .map(serde_json::Value::from)
            .map_err(|_| "true or false".to_owned()),
        // A nested document is given as JSON, because there is no shell spelling of
        // a task graph that is not just JSON with more steps.
        ArgType::TextArray | ArgType::Json | ArgType::Object(_) | ArgType::ObjectArray(_) => {
            serde_json::from_str(raw).map_err(|_| "a JSON document".to_owned())
        }
        // Everything else is text the dispatcher validates against the domain.
        _ => Ok(serde_json::Value::String(raw.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_exactly_one_subcommand_and_no_command_is_invented() {
        let command = build();
        let subcommands: Vec<_> = command
            .get_subcommands()
            .map(clap::Command::get_name)
            .collect();
        assert_eq!(
            subcommands.len(),
            REGISTRY.len() + EXPLICIT_GROUPS.len(),
            "the command surface is the tool registry plus the declared explicit groups"
        );
        for tool in REGISTRY {
            assert!(
                subcommands.contains(&command_name(tool.name).as_str()),
                "{} has no command",
                tool.name
            );
        }
        for group in EXPLICIT_GROUPS {
            assert!(
                subcommands.contains(group),
                "explicit command group {group} has no command"
            );
        }
    }

    #[test]
    fn an_explicit_command_group_never_takes_a_generated_command_name() {
        let generated: std::collections::BTreeSet<_> = REGISTRY
            .iter()
            .map(|tool| command_name(tool.name))
            .collect();
        let explicit: std::collections::BTreeSet<_> = EXPLICIT_GROUPS
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        assert_eq!(
            explicit.len(),
            EXPLICIT_GROUPS.len(),
            "an explicit group is declared twice"
        );
        assert!(
            explicit.is_disjoint(&generated),
            "an explicit command group collides with a generated command: {:?}",
            explicit.intersection(&generated).collect::<Vec<_>>()
        );
        let built: std::collections::BTreeSet<_> = build()
            .get_subcommands()
            .map(|command| command.get_name().to_owned())
            .collect();
        let expected: std::collections::BTreeSet<_> = generated.union(&explicit).cloned().collect();
        assert_eq!(
            built, expected,
            "the clap tree is exactly the generated commands plus the declared explicit groups"
        );
    }

    /// ASMA-8280 B-1: a local operation is generated like every other row —
    /// one command, spelled mechanically — and no two operations share a
    /// command, whatever their execution class.
    #[test]
    fn every_command_is_declared_exactly_once_whatever_its_execution_class() {
        let command = build();
        let names: std::collections::BTreeSet<_> = command
            .get_subcommands()
            .map(clap::Command::get_name)
            .collect();
        assert_eq!(
            names.len(),
            REGISTRY.len() + EXPLICIT_GROUPS.len(),
            "two operations share a command"
        );
        let local: Vec<_> = REGISTRY
            .iter()
            .filter(|tool| tool.local().is_some())
            .map(|tool| command_name(tool.name))
            .collect();
        assert_eq!(
            local,
            [
                "git-policy",
                "git-worktree-add",
                "git-task-integrate",
                "guidance",
                "project-init",
                "shell-init",
                "fleet-policy-resolve"
            ]
        );
        assert!(names.contains("fleet-policy-resolve"));
    }

    #[test]
    fn every_explicit_group_is_in_the_short_help_without_a_second_list() {
        let command = build();
        for group in EXPLICIT_GROUPS {
            assert!(visible_command(group), "{group} is not visible");
            let subcommand = command
                .find_subcommand(group)
                .unwrap_or_else(|| panic!("{group} has no command"));
            assert!(!subcommand.is_hide_set(), "{group} is hidden");
        }
        for group in HUMAN_LOCAL_COMMANDS {
            assert!(visible_command(group), "{group} is not visible");
            assert!(!command.find_subcommand(group).unwrap().is_hide_set());
        }
        assert!(!visible_command("realm-get"));
        assert!(!visible_command("epic-apply"));
    }

    #[test]
    fn the_command_spelling_is_mechanical() {
        assert_eq!(command_name("kontor_epic_apply"), "epic-apply");
        assert_eq!(command_name("kontor_realm_get"), "realm-get");
        assert_eq!(
            command_name("kontor_session_permission_respond"),
            "session-permission-respond"
        );
    }

    #[test]
    fn the_tree_is_valid_and_every_flag_matches_its_declared_argument() {
        let mut command = build();
        command.build();
        for tool in REGISTRY {
            let sub = command
                .find_subcommand(command_name(tool.name))
                .unwrap_or_else(|| panic!("{} has a subcommand", tool.name));
            for argument in tool.args {
                let found = sub
                    .get_arguments()
                    .find(|declared| declared.get_id() == argument.name)
                    .unwrap_or_else(|| {
                        panic!("{} is missing --{}", tool.name, flag_name(argument.name))
                    });
                assert_eq!(
                    found.is_required_set(),
                    argument.required,
                    "{}'s --{} disagrees with the registry about being required",
                    tool.name,
                    flag_name(argument.name)
                );
            }
        }
    }

    /// The exact invocation ASMA-8110's qualification runs against a live realm.
    ///
    /// The command is generated, so nothing stops a later rename of the tool
    /// from silently respelling it. This pins the spelling and every flag that
    /// recovery run depends on, so a rename fails here rather than in front of
    /// an operator holding a one-shot recovery.
    #[test]
    fn the_gate_rejection_recovery_spelling_is_the_one_operators_are_given() {
        assert_eq!(
            command_name("kontor_gate_rejection_recover"),
            "gate-rejection-recover"
        );
        let matches = build()
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "admin",
                "gate-rejection-recover",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--task-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--gate-id",
                "technical-review-gate",
                "--rejection-receipt-id",
                "01a07373-0b66-7b93-905f-c2a21bee494f",
                "--sequence",
                "1",
                "--expected-task-revision",
                "2",
                "--expected-workflow-revision",
                "2",
                "--expected-current-phase",
                "technical-review",
                "--expected-rejection-target",
                "authoring",
                "--idempotency-key",
                "asma-8100-technical-review-rejection-1-recovery",
            ])
            .expect("the documented recovery invocation parses");
        let sub = matches
            .subcommand_matches("gate-rejection-recover")
            .expect("the recovery subcommand is selected");
        assert_eq!(
            sub.get_one::<String>("expected_rejection_target")
                .map(String::as_str),
            Some("authoring")
        );
        assert_eq!(
            sub.get_one::<String>("rejection_receipt_id")
                .map(String::as_str),
            Some("01a07373-0b66-7b93-905f-c2a21bee494f")
        );
    }

    #[test]
    fn a_declared_number_reaches_the_dispatcher_as_a_number() {
        let command = build();
        let matches = command
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "operator",
                "lifecycle-transition",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--epic-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--idempotency-key",
                "close-1",
                "--action",
                "close_epic",
                "--expected-revision",
                "7",
                "--reason",
                "the work is done",
            ])
            .expect("a well-formed command line");
        let (tool, sub) = resolve(&matches).expect("the lifecycle tool");
        assert_eq!(tool.name, "kontor_lifecycle_transition");
        let arguments = arguments(tool, sub).expect("well-formed arguments");
        assert_eq!(arguments["expected_revision"], serde_json::json!(7));
        assert_eq!(arguments["action"], serde_json::json!("close_epic"));
        assert!(
            arguments.get("task_id").is_none(),
            "an omitted optional flag is absent rather than null"
        );
    }

    #[test]
    fn committee_re_review_is_exposed_by_the_generated_cli_command() {
        let command = build();
        let matches = command
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "operator",
                "committee-run-invoke",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--epic-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--idempotency-key",
                "committee-re-review-1",
                "--profile",
                r#"{"id":"independent_review","version":1}"#,
                "--question",
                "Verify the governed remediation.",
                "--caller-seat-binding-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b72",
                "--expected-revision",
                "7",
                "--re-review",
                r#"{"completion_round":1,"completion_revision":9,"failed_committee_run_id":"01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b73","failed_result_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","remediation_hash":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","remediation_integration_receipt":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}"#,
            ])
            .expect("the generated CLI accepts the re-review route");
        let (tool, sub) = resolve(&matches).expect("the Committee invoke tool");
        let arguments = arguments(tool, sub).expect("the re-review payload is JSON");
        assert_eq!(
            arguments["re_review"]["completion_round"],
            serde_json::json!(1)
        );
    }

    #[test]
    fn committee_initial_recovery_profiles_are_exposed_by_the_admin_cli_command() {
        let command = build();
        let matches = command
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "admin",
                "committee-run-invoke",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--epic-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--idempotency-key",
                "committee-initial-recovery-1",
                "--profile",
                r#"{"id":"independent_review","version":1}"#,
                "--question",
                "Verify the governed remediation.",
                "--caller-seat-binding-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b72",
                "--expected-revision",
                "7",
                "--initial-recovery-profiles",
                r#"[{"role_slot_id":"reviewer-b","ordered_routes":[{"provider":"opencode","model":"deepseek/deepseek-v4-flash","effort":"max"}]}]"#,
            ])
            .expect("the generated Admin CLI accepts initial recovery profiles");
        let (tool, sub) = resolve(&matches).expect("the Committee invoke tool");
        let arguments = arguments(tool, sub).expect("the recovery profiles are JSON");
        assert_eq!(
            arguments["initial_recovery_profiles"][0]["role_slot_id"],
            "reviewer-b"
        );
        assert_eq!(
            arguments["initial_recovery_profiles"][0]["ordered_routes"][0]["provider"],
            "opencode"
        );
    }

    #[test]
    fn native_less_committee_reroute_is_exposed_by_the_admin_cli_command() {
        let matches = build()
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "admin",
                "committee-seat-reroute-unmaterialized",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--committee-run-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--seat-binding-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b72",
                "--idempotency-key",
                "native-less-reroute-1",
                "--expected-revision",
                "1",
                "--expected-occupancy-generation",
                "1",
                "--expected-model-route",
                r#"{"provider":"opencode","model":"deepseek/deepseek-v4-flash","effort":"max"}"#,
                "--reason",
                "permission_mode_unsupported",
                "--recovery-profile",
                r#"[{"provider":"claude-b","model":"claude-opus-5","effort":"xhigh"}]"#,
            ])
            .expect("the generated Admin CLI accepts a native-less reroute");
        let (tool, sub) = resolve(&matches).expect("the reroute tool");
        let arguments = arguments(tool, sub).expect("the reroute payload is JSON");
        assert_eq!(arguments["expected_occupancy_generation"], 1);
        assert_eq!(arguments["recovery_profile"][0]["provider"], "claude-b");
    }

    #[test]
    fn a_value_of_the_wrong_shape_is_refused_before_anything_is_dispatched() {
        let command = build();
        let matches = command
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "epic-get",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--epic-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
            ])
            .expect("a well-formed command line");
        let (tool, sub) = resolve(&matches).expect("the epic tool");
        assert!(arguments(tool, sub).is_ok());

        // A JSON-shaped argument that is not JSON is a local failure.
        assert!(convert(ArgType::Json, "not json").is_err());
        assert!(convert(ArgType::Revision, "seven").is_err());
        assert!(convert(ArgType::Bool, "yes").is_err());
    }

    #[test]
    fn a_declared_object_reaches_the_dispatcher_as_an_object() {
        let command = build();
        let matches = command
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "admin",
                "seat-replace",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--agent-run-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--role-slot",
                "builder",
                "--expected-predecessor-revision",
                "18446744073709551615",
                "--expected-task-revision",
                "2",
                "--binding-generation",
                "1",
                "--model-route",
                r#"{"provider":"codex","model":"gpt-5.6-sol","effort":"xhigh"}"#,
                "--unavailable-provider",
                r#"{"runtime_binding_id":"01890000-0000-7000-8000-0000000000b1","native_id":"native-claude-1","provider":"claude"}"#,
                "--idempotency-key",
                "replace-1",
            ])
            .expect("a well-formed command line");
        let (tool, sub) = resolve(&matches).expect("the seat replacement tool");
        let arguments = arguments(tool, sub).expect("well-formed arguments");
        assert_eq!(
            arguments["expected_predecessor_revision"],
            serde_json::json!(u64::MAX),
            "the generated CLI must preserve the full unsigned revision domain"
        );
        assert_eq!(
            arguments["model_route"],
            serde_json::json!({
                "provider": "codex",
                "model": "gpt-5.6-sol",
                "effort": "xhigh"
            })
        );
        assert_eq!(
            arguments["unavailable_provider"],
            serde_json::json!({
                "runtime_binding_id": "01890000-0000-7000-8000-0000000000b1",
                "native_id": "native-claude-1",
                "provider": "claude"
            })
        );
    }

    #[test]
    fn delivery_seat_recovery_and_quota_projection_are_generated_from_the_registry() {
        let recovery = build()
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "admin",
                "seat-recover",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--agent-run-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--idempotency-key",
                "recover-1",
            ])
            .expect("the generated Admin CLI accepts delivery-seat recovery");
        let (tool, sub) = resolve(&recovery).expect("the delivery-seat recovery tool");
        let arguments = arguments(tool, sub).expect("the recovery payload is typed JSON");
        assert_eq!(tool.name, "kontor_seat_recover");
        assert!(
            tool.args_in(kontor_mcp::Place::Body).next().is_none(),
            "recovery derives every mutable fact from fresh server observations"
        );
        assert_eq!(arguments["idempotency_key"], "recover-1");

        let quota = build()
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "seat-quota-states-list",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
            ])
            .expect("the generated Observer CLI accepts live-seat quota reads");
        let (tool, _) = resolve(&quota).expect("the live-seat quota projection tool");
        assert_eq!(tool.name, "kontor_seat_quota_states_list");
        assert_eq!(tool.tier, kontor_mcp::CallerTier::Observer);
    }

    #[test]
    fn a_declared_object_array_reaches_the_dispatcher_as_an_array() {
        let command = build();
        let matches = command
            .try_get_matches_from([
                "kontor",
                "--state-root",
                "/tmp/realm",
                "--tier",
                "admin",
                "consultation-seat-recover",
                "--project-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b70",
                "--committee-run-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b71",
                "--seat-binding-id",
                "01936b3e-7c2a-7bd0-9f4a-2c8e1d5a6b72",
                "--idempotency-key",
                "recover-1",
                "--expected-revision",
                "9",
                "--expected-native-id",
                "native-claude-1",
                "--reason",
                "provider_unavailable",
                "--recovery-profile",
                r#"[{"provider":"codex-b","model":"gpt-5.6-sol","effort":"xhigh"},{"provider":"codex-a","model":"gpt-5.6-sol","effort":"xhigh"}]"#,
            ])
            .expect("a well-formed command line");
        let (tool, sub) = resolve(&matches).expect("the consultation recovery tool");
        let arguments = arguments(tool, sub).expect("well-formed arguments");
        assert_eq!(
            arguments["recovery_profile"],
            serde_json::json!([
                {
                    "provider": "codex-b",
                    "model": "gpt-5.6-sol",
                    "effort": "xhigh"
                },
                {
                    "provider": "codex-a",
                    "model": "gpt-5.6-sol",
                    "effort": "xhigh"
                }
            ])
        );
    }

    #[test]
    fn a_missing_required_flag_is_refused_by_the_parser() {
        let command = build();
        assert!(
            command
                .try_get_matches_from(["kontor", "--state-root", "/tmp/realm", "run-get"])
                .is_err(),
            "the run id is required and the parser says so"
        );
    }
}
