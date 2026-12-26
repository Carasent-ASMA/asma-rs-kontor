//! Bounded Git process execution for checkout, with interrupt observation.
//!
//! Read-only probes keep optional locks disabled so even a dry run cannot
//! refresh the index. Local file-changing commands run in their own process
//! group and are always allowed to finish, even after Ctrl+C, SIGTERM or
//! SIGHUP; the flag is observed between steps. Only the network fetch may be
//! stopped: it receives SIGINT, has two seconds to end by itself, and is then
//! killed with its process group.

use std::io::{Read, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::super::gitcmd;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static INSTALL: Once = Once::new();

const NETWORK_GRACE: Duration = Duration::from_secs(2);
pub(crate) const NETWORK_TIMEOUT: Duration = Duration::from_secs(600);

const NOISE_PREFIXES: &[&str] = &[
    "** WARNING: connection is not using a post-quantum key exchange algorithm.",
    "** This session may be vulnerable to \"store now, decrypt later\" attacks.",
    "** The server may need to be upgraded. See https://openssh.com/pq.html",
    "From ",
    "* branch",
    "hint:",
];

pub(crate) fn install_interrupt_handler() {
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
                    let mut streams = Vec::new();
                    if let Ok(stream) = signal(SignalKind::interrupt()) {
                        streams.push(stream);
                    }
                    if let Ok(stream) = signal(SignalKind::terminate()) {
                        streams.push(stream);
                    }
                    if let Ok(stream) = signal(SignalKind::hangup()) {
                        streams.push(stream);
                    }
                    let _ = ready_sender.send(());
                    loop {
                        let fired = match streams.as_mut_slice() {
                            [one] => one.recv().await.is_some(),
                            [one, two] => tokio::select! {
                                result = one.recv() => result.is_some(),
                                result = two.recv() => result.is_some(),
                            },
                            [one, two, three] => tokio::select! {
                                result = one.recv() => result.is_some(),
                                result = two.recv() => result.is_some(),
                                result = three.recv() => result.is_some(),
                            },
                            _ => return,
                        };
                        if !fired {
                            return;
                        }
                        INTERRUPTED.store(true, Ordering::SeqCst);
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

pub(crate) fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

#[derive(Debug)]
pub(crate) struct RunResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub interrupted: bool,
    pub timed_out: bool,
}

impl RunResult {
    pub(crate) fn success(&self) -> bool {
        self.code == 0 && !self.interrupted
    }

    /// The one-line git diagnosis the present command reports.
    pub(crate) fn detail(&self) -> String {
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

pub(crate) fn say(text: impl std::fmt::Display) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

pub(crate) fn error(text: impl std::fmt::Display) {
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

pub(crate) fn display_command(cwd: &Path, args: &[&str]) -> String {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InterruptPolicy {
    /// Read-only probe: stop promptly when an interrupt arrives.
    Read,
    /// File-changing local step: never killed, allowed to finish; the flag is
    /// observed between steps.
    Local,
    /// Network step: stop on interrupt, allowing up to two seconds to exit,
    /// then kill the process group.
    Network,
}

#[cfg(unix)]
fn interrupt_group(pid: u32) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid as i32) else {
        return false;
    };
    rustix::process::kill_process_group(pid, rustix::process::Signal::INT).is_ok()
}

#[cfg(not(unix))]
fn interrupt_group(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn interrupt_process(pid: u32) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid as i32) else {
        return false;
    };
    rustix::process::kill_process(pid, rustix::process::Signal::INT).is_ok()
}

#[cfg(not(unix))]
fn interrupt_process(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
}

#[cfg(not(unix))]
fn kill_group(_pid: u32) {}

/// Wait for a child in its own process group while observing an interrupt.
/// On interrupt, send SIGINT to the group first so Git can end normally and
/// remove its lock files, allow a short grace, then kill the group hard. The
/// group is cleaned once more after the child exits so helpers such as hooks
/// cannot outlive it.
pub(crate) fn wait_child_interruptible(
    child: &mut std::process::Child,
) -> std::io::Result<std::process::ExitStatus> {
    let mut interrupted_run = false;
    let mut kill_deadline: Option<Instant> = None;
    loop {
        match child.try_wait()? {
            Some(status) => {
                if interrupted_run {
                    kill_group(child.id());
                }
                return Ok(status);
            }
            None => {
                if kill_deadline.is_none() && interrupted() {
                    interrupted_run = true;
                    if !interrupt_group(child.id()) {
                        let _ = child.kill();
                    }
                    kill_deadline = Some(Instant::now() + NETWORK_GRACE);
                }
                if let Some(deadline) = kill_deadline
                    && Instant::now() >= deadline
                {
                    kill_group(child.id());
                    let _ = child.kill();
                    let status = child.wait()?;
                    kill_group(child.id());
                    return Ok(status);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn execute(command: Command, display: String, verbose: bool, policy: InterruptPolicy) -> RunResult {
    execute_full(command, display, verbose, policy, None, false, None)
}

fn execute_with_input(
    command: Command,
    display: String,
    verbose: bool,
    policy: InterruptPolicy,
    input: Option<&[u8]>,
) -> RunResult {
    execute_full(command, display, verbose, policy, input, false, None)
}

fn execute_full(
    mut command: Command,
    display: String,
    verbose: bool,
    policy: InterruptPolicy,
    input: Option<&[u8]>,
    terminal: bool,
    timeout: Option<Duration>,
) -> RunResult {
    if verbose && !display.is_empty() {
        say(&display);
    }
    if terminal {
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
    } else {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        if input.is_some() {
            command.stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }
    }
    #[cfg(unix)]
    if !terminal && matches!(policy, InterruptPolicy::Local | InterruptPolicy::Network) {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return RunResult {
                code: 127,
                stdout: String::new(),
                stderr: format!("could not start git: {error}"),
                interrupted: false,
                timed_out: false,
            };
        }
    };
    let stdin_thread = input.map(|bytes| {
        let mut pipe = child.stdin.take().expect("piped stdin");
        let bytes = bytes.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        })
    });
    let stdout_thread = (!terminal).then(|| {
        let pipe = child.stdout.take();
        std::thread::spawn(move || read_all(pipe))
    });
    let stderr_thread = (!terminal).then(|| {
        let pipe = child.stderr.take();
        std::thread::spawn(move || read_all(pipe))
    });
    let started = Instant::now();
    let deadline = timeout.map(|limit| started + limit);
    let mut interrupted_run = false;
    let mut timed_out = false;
    let mut kill_deadline: Option<Instant> = None;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if let Some(signal) = exit_signal(&status) {
                    break 128 + signal;
                }
                break status.code().unwrap_or(1);
            }
            Ok(None) => {
                let expired = deadline.is_some_and(|deadline| Instant::now() >= deadline);
                match policy {
                    InterruptPolicy::Local => {
                        if expired {
                            timed_out = true;
                            if !terminal {
                                kill_group(child.id());
                            }
                            let _ = child.kill();
                            let _ = child.wait();
                            break 124;
                        }
                    }
                    InterruptPolicy::Read => {
                        if interrupted() {
                            let _ = child.kill();
                            let _ = child.wait();
                            interrupted_run = true;
                            break 130;
                        }
                        if expired {
                            timed_out = true;
                            let _ = child.kill();
                            let _ = child.wait();
                            break 124;
                        }
                    }
                    InterruptPolicy::Network => {
                        if kill_deadline.is_none() && interrupted() {
                            interrupted_run = true;
                            let sent = if terminal {
                                interrupt_process(child.id())
                            } else {
                                interrupt_group(child.id())
                            };
                            if !sent {
                                let _ = child.kill();
                            }
                            kill_deadline = Some(Instant::now() + NETWORK_GRACE);
                        }
                        if kill_deadline.is_none() && expired {
                            timed_out = true;
                            let sent = if terminal {
                                interrupt_process(child.id())
                            } else {
                                interrupt_group(child.id())
                            };
                            if !sent {
                                let _ = child.kill();
                            }
                            kill_deadline = Some(Instant::now() + NETWORK_GRACE);
                        }
                        if let Some(deadline) = kill_deadline
                            && Instant::now() >= deadline
                        {
                            if !terminal {
                                kill_group(child.id());
                            }
                            let _ = child.kill();
                            let _ = child.wait();
                            break if interrupted_run { 130 } else { 124 };
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                if !terminal {
                    kill_group(child.id());
                }
                let _ = child.kill();
                let _ = child.wait();
                break 1;
            }
        }
    };
    if !terminal && interrupted_run && matches!(policy, InterruptPolicy::Network) {
        // Make sure no network helper still holds the output pipes open.
        kill_group(child.id());
    }
    let stdout = stdout_thread
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    let stderr = stderr_thread
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    if let Some(thread) = stdin_thread {
        let _ = thread.join();
    }
    if verbose && !terminal {
        for line in stderr.lines() {
            if !line.trim().is_empty() {
                say(format!("git: {}", line.trim_end()));
            }
        }
        // Machine lists such as `ls-tree -z` and `check-ignore -z` are NUL
        // separated. The command itself is still shown above, but raw NUL
        // output is kept out of the terminal.
        if !stdout.contains('\0') {
            for line in stdout.lines() {
                if !line.trim().is_empty() {
                    say(format!("git: {}", line.trim_end()));
                }
            }
        }
    }
    let interrupted = match policy {
        InterruptPolicy::Local => false,
        InterruptPolicy::Read => interrupted_run || interrupted(),
        InterruptPolicy::Network => interrupted_run || (terminal && interrupted() && code != 0),
    };
    let stderr = if timed_out {
        let mut text = stderr;
        if !text.trim().is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "network command timed out after {}",
            describe_duration(timeout.unwrap_or(NETWORK_TIMEOUT))
        ));
        text
    } else {
        stderr
    };
    RunResult {
        code: if interrupted {
            130
        } else if timed_out {
            124
        } else {
            code
        },
        stdout,
        stderr,
        interrupted,
        timed_out,
    }
}

fn describe_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis >= 60_000 && millis.is_multiple_of(60_000) {
        let minutes = millis / 60_000;
        format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
    } else if millis >= 1_000 && millis.is_multiple_of(1_000) {
        let seconds = millis / 1_000;
        format!("{seconds} second{}", if seconds == 1 { "" } else { "s" })
    } else if millis >= 1_000 {
        format!("{:.1} seconds", duration.as_secs_f64())
    } else {
        format!("{millis} ms")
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

pub(crate) fn read_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::read_only(cwd);
    command.args(args);
    execute(
        command,
        display_command(cwd, args),
        verbose,
        InterruptPolicy::Read,
    )
}

/// A read-only Git probe with input on stdin, such as `check-ignore --stdin`.
pub(super) fn read_git_with_input(
    cwd: &Path,
    args: &[&str],
    input: &[u8],
    verbose: bool,
) -> RunResult {
    let mut command = gitcmd::read_only(cwd);
    command.args(args);
    execute_with_input(
        command,
        display_command(cwd, args),
        verbose,
        InterruptPolicy::Read,
        Some(input),
    )
}

/// A local file-changing command that is always allowed to finish.
pub(crate) fn write_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::write(cwd);
    command.args(args);
    execute(
        command,
        display_command(cwd, args),
        verbose,
        InterruptPolicy::Local,
    )
}

/// A network command: the only step that may be stopped on interrupt.
pub(crate) fn network_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    network_git_with_timeout(cwd, args, &[], verbose, NETWORK_TIMEOUT)
}

/// A network command with an explicit time limit; tests pass a short limit.
pub(crate) fn network_git_with_timeout(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    verbose: bool,
    timeout: Duration,
) -> RunResult {
    let mut command = gitcmd::write(cwd);
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    execute_full(
        command,
        display_command(cwd, args),
        verbose,
        InterruptPolicy::Network,
        None,
        false,
        Some(timeout),
    )
}

/// A read used while recovering, which must finish even after Ctrl+C arrived.
pub(super) fn cleanup_read_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::read_only(cwd);
    command.args(args);
    execute(
        command,
        display_command(cwd, args),
        verbose,
        InterruptPolicy::Local,
    )
}

/// A cleanup command that must finish even after Ctrl+C arrived.
pub(super) fn cleanup_git(cwd: &Path, args: &[&str], verbose: bool) -> RunResult {
    let mut command = gitcmd::write(cwd);
    command.args(args);
    execute(
        command,
        display_command(cwd, args),
        verbose,
        InterruptPolicy::Local,
    )
}

/// Run a foreground Git command for commit or push. With a terminal the
/// child inherits the person's stdin, stdout and stderr; without one its
/// output is captured and its stdin is closed. Ctrl+C reaches Git either way.
pub(crate) fn interactive_git(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    terminal: bool,
) -> RunResult {
    let mut command = gitcmd::interactive(cwd, terminal);
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    execute_full(
        command,
        String::new(),
        false,
        InterruptPolicy::Network,
        None,
        terminal,
        None,
    )
}

/// Run one program without a terminal, capturing its output with a timeout.
/// An interrupt stops it like a network Git step: SIGINT to its process group,
/// two seconds to end by itself, then kill. A recovery read ignores an earlier
/// interrupt and still ends at the timeout.
pub(crate) fn run_program(command: Command, timeout: Duration, recover: bool) -> RunResult {
    execute_full(
        command,
        String::new(),
        false,
        if recover {
            InterruptPolicy::Local
        } else {
            InterruptPolicy::Network
        },
        None,
        false,
        Some(timeout),
    )
}

/// A recovery read that ignores an earlier interrupt and still ends at the
/// timeout, used after a network answer was lost.
pub(crate) fn recover_read_git(cwd: &Path, args: &[&str], timeout: Duration) -> RunResult {
    let mut command = gitcmd::read_only(cwd);
    command.args(args);
    execute_full(
        command,
        String::new(),
        false,
        InterruptPolicy::Local,
        None,
        false,
        Some(timeout),
    )
}

/// Run a network check such as `ls-remote`, even after an interrupt, with a
/// timeout and no terminal prompt.
pub(crate) fn remote_git(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout: Duration,
) -> RunResult {
    let mut command = gitcmd::interactive(cwd, false);
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    execute_full(
        command,
        String::new(),
        false,
        InterruptPolicy::Local,
        None,
        false,
        Some(timeout),
    )
}

/// Run a write command with bytes on stdin, such as literal pathspec staging.
pub(crate) fn write_git_with_input(cwd: &Path, args: &[&str], input: &[u8]) -> RunResult {
    let mut command = gitcmd::write(cwd);
    command.args(args);
    execute_full(
        command,
        String::new(),
        false,
        InterruptPolicy::Local,
        Some(input),
        false,
        None,
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_timeout_uses_parameter_and_reports_duration() {
        assert_eq!(NETWORK_TIMEOUT, Duration::from_secs(600));
        let mut command = Command::new("sleep");
        command.arg("120");
        let started = Instant::now();
        let result = execute_full(
            command,
            String::new(),
            false,
            InterruptPolicy::Network,
            None,
            false,
            Some(Duration::from_millis(100)),
        );
        assert_eq!(result.code, 124);
        assert!(result.timed_out);
        assert!(
            result
                .stderr
                .contains("network command timed out after 100 ms"),
            "{}",
            result.stderr
        );
        assert!(started.elapsed() < Duration::from_secs(60));
        assert_eq!(describe_duration(Duration::from_secs(600)), "10 minutes");
        assert_eq!(describe_duration(Duration::from_secs(15)), "15 seconds");
    }
}
