//! `kontor` — the Kontor control plane command-line interface.
//!
//! One command is one tool is one registered operation — almost always one `/v1`
//! route. The command surface is generated from the MCP tool registry, so a shell
//! and a Paseo session reach the same operations at the same authorities under the
//! same argument names — and the CLI cannot grow a route the tool vocabulary does
//! not have. A row the registry declares *local* has no route: it is run here, by
//! the one in-process handler it names, before any connection exists.
//!
//! Hand-written command groups live beside the generated commands in the same
//! clap tree when a human-facing command has no tool, route, realm or credential.
//! `confluence`, `fleet`, `git`, `jira`, `plan`, `prompt`, `session`, `worktree`
//! and `workspace` are declared and dispatched locally without a second command
//! or completion list.
//!
//! The process holds exactly one credential tier, defaulting to `observer`: a
//! command that mutates has to be asked for with `--tier operator` or
//! `--tier admin`, so a careless invocation reads rather than writes.

mod async_run;
mod cli_env;
mod commands;
mod config;
mod confluence;
mod fleet;
mod git;
mod helper;
mod jira;
mod local;
mod output;
mod prompt;
mod screen;
mod selection;
mod session;
mod surface;
mod trial;
mod work_settings;
mod workspace;

pub(crate) const KONTOR_COMPLETE: &str = "KONTOR_COMPLETE";

use clap_complete::CompleteEnv;
use kontor_mcp::{CallerTier, LocalOperation, connect};
use output::ExitClass;

fn main() -> std::process::ExitCode {
    // A completion request is the shell asking the installed command list.
    // Handle it before building a runtime, parsing arguments or touching any
    // local or realm state. Only Kontor's own variable selects completion, so
    // another program's COMPLETE variable cannot replace a normal command.
    if std::env::var_os(KONTOR_COMPLETE).is_some() {
        git::capture_completion_context();
        jira::capture_completion_context();
    }
    CompleteEnv::with_factory(commands::completion_build)
        .var(KONTOR_COMPLETE)
        .complete();

    if let Some(code) = helper::dispatch_request() {
        return code;
    }

    if let Some(code) = help_request() {
        return code;
    }

    let matches = commands::build().get_matches();
    if let Err(problem) = crate::trial::guard_matches(&matches) {
        output::note(problem);
        return std::process::ExitCode::from(ExitClass::Local.code());
    }
    if let Err(problem) = cli_env::load_for_matches(&matches) {
        output::note(problem);
        return std::process::ExitCode::from(ExitClass::Local.code());
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            output::note("the async runtime could not be created");
            return std::process::ExitCode::from(ExitClass::Unexpected.code());
        }
    };
    std::process::ExitCode::from(runtime.block_on(run(matches)).code())
}

fn help_request() -> Option<std::process::ExitCode> {
    let arguments: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut index = 0;
    while index < arguments.len() {
        let argument = arguments[index].to_str()?;
        match argument {
            "--tier" | "--state-root" | "--base-url" => index += 2,
            _ if ["--tier=", "--state-root=", "--base-url="]
                .iter()
                .any(|prefix| argument.starts_with(prefix)) =>
            {
                index += 1;
            }
            "help" => {
                let rest = arguments[index + 1..]
                    .iter()
                    .map(|value| value.to_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()?;
                return Some(run_help(&rest));
            }
            _ => return None,
        }
    }
    None
}

fn run_help(arguments: &[String]) -> std::process::ExitCode {
    if arguments.len() == 1 && arguments[0] == "--all" {
        return std::process::ExitCode::from(output::emit_plain(&commands::all_help()).code());
    }
    let Some(error) = commands::help(arguments) else {
        output::note("help could not be rendered");
        return std::process::ExitCode::from(ExitClass::Unexpected.code());
    };
    let code = error.exit_code();
    let _ = error.print();
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(2))
}

/// Connect, dispatch one tool and print exactly one document.
async fn run(matches: clap::ArgMatches) -> ExitClass {
    if let Some((
        group @ ("config" | "confluence" | "fleet" | "git" | "jira" | "plan" | "prompt" | "session"
        | "sync" | "worktree" | "workspace" | "acp" | "acpupr"),
        group_matches,
    )) = matches.subcommand()
    {
        if matches.get_one::<String>("base_url").is_some() {
            output::note("a local command calls no daemon, so it takes no --base-url");
            return ExitClass::Local;
        }
        return match group {
            "config" if matches.get_one::<String>("state_root").is_some() => {
                output::note("config is a local command, so it takes no --state-root");
                ExitClass::Local
            }
            "fleet" if matches.get_one::<String>("state_root").is_some() => {
                output::note(
                    "fleet uses the service that host.yml names, so it takes no --state-root",
                );
                ExitClass::Local
            }
            "plan" if matches.get_one::<String>("state_root").is_some() => {
                output::note("plan is a local command, so it takes no --state-root");
                ExitClass::Local
            }
            "session" if matches.get_one::<String>("state_root").is_some() => {
                output::note("session is a local command, so it takes no --state-root");
                ExitClass::Local
            }
            "config" => config::run(group_matches),
            "confluence" => confluence::run(group_matches),
            "fleet" => fleet::run(group_matches),
            "plan" => fleet::run_plan(group_matches),
            "jira" => jira::run(group_matches),
            "prompt" => prompt::run(group_matches),
            "session" => session::run(group_matches),
            "workspace" => workspace::run(group_matches),
            "worktree" => git::run_worktree(group_matches),
            "acp" => git::run_acp(group_matches, false),
            "acpupr" => git::run_acp(group_matches, true),
            "sync" => git::run_sync(group_matches),
            _ => git::run(group_matches),
        };
    }
    let Some((tool, sub)) = commands::resolve(&matches) else {
        output::note("no command was named");
        return ExitClass::Local;
    };

    let state_root = matches
        .get_one::<String>("state_root")
        .map(std::path::Path::new);
    let tier = match matches
        .get_one::<String>("tier")
        .map_or(Ok(CallerTier::Observer), |text| CallerTier::parse(text))
    {
        Ok(tier) => tier,
        Err(error) => {
            output::note(error);
            return ExitClass::Local;
        }
    };
    let base_url = matches.get_one::<String>("base_url").map(String::as_str);

    let arguments = match commands::arguments(tool, sub) {
        Ok(arguments) => arguments,
        Err(rule) => {
            if tool.local() == Some(LocalOperation::ShellInit) {
                output::note(rule);
                return ExitClass::Local;
            }
            return output::emit_local(
                tool.name,
                "invalid_request",
                &rule,
                "correct the arguments and send them again",
            );
        }
    };

    // A local operation branches here, on its declared class, before anything
    // connects: it has no route, so no daemon, base URL or credential is used.
    if let Some(operation) = tool.local() {
        if base_url.is_some() {
            if operation == LocalOperation::ShellInit {
                output::note("a local operation calls no daemon, so it takes no --base-url");
                return ExitClass::Local;
            }
            return output::emit_local(
                tool.name,
                "invalid_request",
                "a local operation calls no daemon, so it takes no --base-url",
                "drop --base-url and run it again",
            );
        }
        return local::run(tool, operation, tier, state_root, &arguments);
    }
    let Some(state_root) = state_root else {
        return local::missing_state_root();
    };

    // Everything local resolves before a request exists: a missing credential file
    // or a non-loopback address is this machine's problem, reported as such rather
    // than as a refusal the Realm never issued.
    let dispatcher = match connect(state_root, base_url, tier) {
        Ok(dispatcher) => dispatcher,
        Err(error) => {
            output::note(&error);
            return output::emit_local(
                tool.name,
                "invalid_request",
                &error.to_string(),
                "fix the local credential or base URL, then retry",
            );
        }
    };

    match dispatcher.call(tool.name, &arguments).await {
        Ok(envelope) => output::emit(&envelope),
        Err(failure) => output::emit_local(
            tool.name,
            failure.code(),
            &failure.to_string(),
            failure.action(),
        ),
    }
}
