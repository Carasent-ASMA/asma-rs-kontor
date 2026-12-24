//! Bounded Git process execution for checkout, with interrupt observation.
//!
//! Read-only probes keep optional locks disabled so even a dry run cannot
//! refresh the index. Cleanup commands deliberately ignore an interrupt so a
//! safe-carry restore runs to completion before the process exits.

use std::io::{Read, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::super::gitcmd;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static INSTALL: Once = Once::new();

const NOISE_PREFIXES: &[&str] = &[
    "** WARNING: connection is not using a post-quantum key exchange algorithm.",
    "** This session may be vulnerable to \"store now, decrypt later\" attacks.",
    "** The server may need to be upgraded. See https://openssh.com/pq.html",
    "From ",
    "* branch",
    "hint:",
];

pub(super) fn install_interrupt_handler() {
    INSTALL.call_once(|| {
        let (ready_sender, ready_receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                let _ = ready_sender.send(());
                return;
            };
            runtime.block_on(async move {
                #[cfg(unix)]
                {
                    use tokio::signal::unix::{SignalKind, signal};
                    match signal(SignalKind::interrupt()) {
                        Ok(mut stream) => {
                            let _ = ready_sender.send(());
                            while stream.recv().await.is_some() {
                                INTERRUPTED.store(true, Ordering::SeqCst);
                            }
                        }
                        Err(_) => {
                            let _ = ready_sender.send(());
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = ready_sender.send(());
                    while tokio::signal::ctrl_c().await.is_ok() {
                        INTERRUPTED.store(true, Ordering::SeqCst);
                    }
                }
            });
        });
        let _ = ready_receiver.recv();
    });
}

pub(super) fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

#[derive(Debug)]
pub(super) struct RunResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub interrupted: bool,
}

impl RunResult {
    pub(super) fn success(&self) -> bool {
        self.code == 0 && !self.interrupted
    }

    /// The one-line git diagnosis the present command reports.
    pub(super) fn detail(&self) -> String {
        let stderr_lines: Vec<String> = self
            .stderr
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        let stdout_lines: Vec<String> = self
            .stdout
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        let combined: Vec<&String> = stderr_lines.iter().chain(stdout_lines.iter()).collect();
        let meaningful: Vec<&String> = combined
            .iter()
            .copied()
            .filter(|line| !is_noise(line))
            .collect();
        for line in &meaningful {
            let lowered = line.to_lowercase();
            if lowered.starts_with("fatal:") || lowered.starts_with("error:") {
                return (*line).clone();
            }
        }
        if let Some(line) = meaningful.first() {
            return (*line).clone();
        }
        if let Some(line) = combined.first() {
            return (*line).clone();
        }
        String::new()
    }
}

fn is_noise(line: &str) -> bool {
    NOISE_PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

pub(super) fn say(text: impl std::fmt::Display) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

pub(super) fn error(text: impl std::fmt::Display) {
    crate::output::note(text);
}

pub(super) fn shell_quote(value: &str) -> String {
    let safe = !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-/:@,=+".contains(&byte));
    if safe {
        return value.to_owned();
    }
    let mut quoted = String::from("'");
    for character in value.chars() {
        if character == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(character);
        }
    }
    quoted.push('\'');
    quoted
}

pub(super) fn display_command(cwd: &Path, args: &[&str]) -> String {
    let mut parts = vec![
        "git".to_owned(),
        "-C".to_owned(),
        shell_quote(&cwd.to_string_lossy()),
    ];
    for arg in args {
        parts.push(shell_quote(arg));
    }
    parts.join(" ")
}

fn execute(command: Command, display: String, verbose: bool, interruptible: bool) -> RunResult {
    if verbose {
        say(&display);
    }
    let mut command = command;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return RunResult {
                code: 127,
                stdout: String::new(),
                stderr: format!("could not start git: {error}"),
                interrupted: false,
            };
        }
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = std::thread::spawn(move || read_all(stdout_pipe));
    let stderr_thread = std::thread::spawn(move || read_all(stderr_pipe));
    let mut interrupted_run = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if let Some(signal) = exit_signal(&status) {
                    break 128 + signal;
                }
                break status.code().unwrap_or(1);
            }
            Ok(None) => {
                if interruptible && interrupted() {
                    let _ = child.kill();
                    let _ = child.wait();
                    interrupted_run = true;
                    break 130;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break 1;
            }
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    if verbose {
        for line in stderr.lines().chain(stdout.lines()) {
            if !line.trim().is_empty() {
                say(format!("git: {}", line.trim_end()));
            }
        }
    }
    let interrupted = interrupted_run || (interruptible && interrupted());
    RunResult {
        code: if interrupted { 130 } else { code },
        stdout,
        stderr,
        interrupted,
    }
}

fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

fn read_all(pipe: Option<impl Read>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(super) fn read_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::read_only(cwd);
    command.args(args);
    execute(command, display_command(cwd, args), verbose, true)
}

pub(super) fn write_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::write(cwd);
    command.args(args);
    execute(command, display_command(cwd, args), verbose, true)
}

/// A read used while recovering, which must finish even after Ctrl+C arrived.
pub(super) fn cleanup_read_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::read_only(cwd);
    command.args(args);
    execute(command, display_command(cwd, args), verbose, false)
}

/// A cleanup command that must finish even after Ctrl+C arrived.
pub(super) fn cleanup_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::write(cwd);
    command.args(args);
    execute(command, display_command(cwd, args), verbose, false)
}

/// A collision-resistant token for one safe-carry stash message.
pub(super) fn unique_token() -> String {
    let mut bytes = [0_u8; 16];
    let random = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    let mut token = String::new();
    if random {
        use std::fmt::Write as _;
        for byte in bytes {
            let _ = write!(token, "{byte:02x}");
        }
    } else {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        token = format!("{:x}{:x}{:x}", std::process::id(), nanos, counter);
    }
    token.push_str(&format!("-{}", std::process::id()));
    token
}
