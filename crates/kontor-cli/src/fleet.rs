//! `kontor fleet`: apply an edited private fleet with one command.
//!
//! The rules live in the workflow pack's `kontor_fleet` program, which the
//! dispatcher and the watcher use too. This group only selects the folder and
//! hands the terminal over, so there is no second implementation of them.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use clap::ArgMatches;

use crate::output::{self, ExitClass};

/// The workflow pack's program. The project's Python package installs it.
const PROGRAM: &str = "kontor-fleet";

pub(crate) fn run(matches: &ArgMatches) -> ExitClass {
    let Some(("apply", apply)) = matches.subcommand() else {
        output::note("fleet needs a command, such as apply");
        return ExitClass::Local;
    };
    let flag = apply.get_one::<String>("config_dir").map(Path::new);
    let folder = match crate::selection::selected_config_dir(flag) {
        Ok(folder) => folder,
        Err(problem) => {
            output::note(problem);
            return ExitClass::Local;
        }
    };
    let mut program = Command::new(PROGRAM);
    // Without a named folder the program uses the one it has registered.
    if let Some(folder) = folder {
        program.arg("--config-dir").arg(folder);
    }
    program.arg("apply");
    if let Some(digest) = apply.get_one::<String>("yes") {
        program.arg("--yes").arg(digest);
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
