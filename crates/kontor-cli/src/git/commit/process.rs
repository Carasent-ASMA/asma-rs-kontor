//! Foreground Git processes for commit and push.
//!
//! With a terminal the child stays in the caller's process group and inherits
//! the person's stdin so signature pinentry, SSH passphrase prompts and hooks
//! can ask for input. Without a terminal stdin is closed and a child that
//! might prompt is put in its own process group so an interrupt can stop it
//! without stopping this process. Output is streamed only when wanted and is
//! always redacted for URL credentials before it reaches the terminal.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write as _};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::gitcmd;

pub(super) const KEEPALIVE_COMMAND: &str =
    "ssh -o ServerAliveInterval=20 -o ServerAliveCountMax=30 -o TCPKeepAlive=yes";

#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub interrupted: bool,
    pub timed_out: bool,
}

impl Outcome {
    pub(super) fn success(&self) -> bool {
        self.code == 0 && !self.interrupted && !self.timed_out
    }

    pub(super) fn combined(&self) -> String {
        format!("{}\n{}", self.stderr, self.stdout)
    }

    /// Sanitized non-empty output lines, bounded for short failure text.
    pub(super) fn detail_lines(&self, limit: usize) -> Vec<String> {
        let combined = format!("{}\n{}", self.stderr, self.stdout);
        let redacted = redact_url_credentials(&combined);
        redacted
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(limit)
            .map(str::to_owned)
            .collect()
    }
}

/// Redact userinfo from every URL in `text`, including `https://user:pass@`.
pub(super) fn redact_url_credentials(text: &str) -> String {
    let mut redactor = StreamRedactor::default();
    let mut output = String::with_capacity(text.len());
    redactor.push(text, &mut output);
    redactor.finish(&mut output);
    output
}

#[derive(Default)]
struct StreamRedactor {
    pending: String,
    in_authority: bool,
}

impl StreamRedactor {
    fn push(&mut self, text: &str, out: &mut String) {
        self.pending.push_str(text);
        self.drain(out, false);
    }

    fn finish(&mut self, out: &mut String) {
        self.drain(out, true);
    }

    fn drain(&mut self, out: &mut String, final_flush: bool) {
        loop {
            if self.in_authority {
                let delimiter = self.pending.char_indices().find(|(_, character)| {
                    matches!(
                        character,
                        '@' | '/' | '?' | '#' | '\'' | '"' | '`' | ')' | ']' | ',' | ';'
                    ) || character.is_whitespace()
                });
                match delimiter {
                    Some((index, '@')) => {
                        out.push_str("***@");
                        self.pending.drain(..=index);
                        self.in_authority = false;
                    }
                    Some((index, _)) => {
                        out.push_str(&self.pending[..=index]);
                        self.pending.drain(..=index);
                        self.in_authority = false;
                    }
                    None if final_flush => {
                        if !self.pending.is_empty() {
                            out.push_str("***");
                            self.pending.clear();
                        }
                        self.in_authority = false;
                        break;
                    }
                    None => break,
                }
                continue;
            }
            if let Some(index) = self.pending.find("://") {
                out.push_str(&self.pending[..index + 3]);
                self.pending.drain(..index + 3);
                self.in_authority = true;
                continue;
            }
            if final_flush {
                out.push_str(&self.pending);
                self.pending.clear();
                break;
            }
            // Hold a possible partial "://" at the end of a read chunk.
            let keep = if self.pending.ends_with(":/") {
                2
            } else if self.pending.ends_with(':') {
                1
            } else {
                0
            };
            let emit = self.pending.len() - keep;
            out.push_str(&self.pending[..emit]);
            self.pending.drain(..emit);
            break;
        }
    }
}

pub(super) fn is_terminal() -> bool {
    use std::io::IsTerminal as _;
    std::io::stdin().is_terminal()
}

#[cfg(unix)]
fn signal_child(pid: u32, signal: rustix::process::Signal) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid as i32) else {
        return false;
    };
    rustix::process::kill_process(pid, signal).is_ok()
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: rustix::process::Signal) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid as i32) else {
        return false;
    };
    rustix::process::kill_process_group(pid, signal).is_ok()
}

#[cfg(not(unix))]
fn signal_child(_pid: u32, _signal: ()) -> bool {
    false
}

#[cfg(not(unix))]
fn signal_group(_pid: u32, _signal: ()) -> bool {
    false
}

fn exit_code(status: &std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    status.code().unwrap_or(1)
}

fn pump(
    mut pipe: impl Read + Send + 'static,
    destination: &'static str,
    stream: bool,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut captured = Vec::new();
        let mut redactor = StreamRedactor::default();
        let mut buffer = [0_u8; 8192];
        loop {
            let count = match pipe.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            captured.extend_from_slice(&buffer[..count]);
            if !stream {
                continue;
            }
            let text = String::from_utf8_lossy(&buffer[..count]);
            let mut safe = String::with_capacity(text.len());
            redactor.push(&text, &mut safe);
            if !safe.is_empty() {
                match destination {
                    "stdout" => {
                        let mut out = std::io::stdout();
                        let _ = out.write_all(safe.as_bytes());
                        let _ = out.flush();
                    }
                    _ => {
                        let mut err = std::io::stderr();
                        let _ = err.write_all(safe.as_bytes());
                        let _ = err.flush();
                    }
                }
            }
        }
        if stream {
            let mut tail = String::new();
            redactor.finish(&mut tail);
            if !tail.is_empty() {
                match destination {
                    "stdout" => {
                        let mut out = std::io::stdout();
                        let _ = out.write_all(tail.as_bytes());
                        let _ = out.flush();
                    }
                    _ => {
                        let mut err = std::io::stderr();
                        let _ = err.write_all(tail.as_bytes());
                        let _ = err.flush();
                    }
                }
            }
        }
        String::from_utf8_lossy(&captured).into_owned()
    })
}

/// Run one foreground Git command, capturing output and optionally streaming
/// it with URL credentials redacted.
pub(super) fn run(
    repo: &Path,
    args: &[&OsStr],
    envs: &[(&str, &str)],
    network: bool,
    stream: bool,
    timeout: Option<Duration>,
) -> Outcome {
    let terminal = is_terminal();
    let mut command = gitcmd::interactive(repo, terminal, network);
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    if terminal {
        command.stdin(Stdio::inherit());
    } else {
        command.stdin(Stdio::null());
    }
    // A child that might be stopped on interrupt can be killed as a group
    // when it has no terminal to read.
    let isolate = cfg!(unix) && !terminal;
    #[cfg(unix)]
    if isolate {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Outcome {
                code: 127,
                stdout: String::new(),
                stderr: format!("could not start git: {error}"),
                interrupted: false,
                timed_out: false,
            };
        }
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = stdout_pipe.map(|pipe| pump(pipe, "stdout", stream));
    let stderr_thread = stderr_pipe.map(|pipe| pump(pipe, "stderr", stream));
    let started = Instant::now();
    let mut interrupted_run = false;
    let mut interrupt_sent = false;
    let mut kill_deadline: Option<Instant> = None;
    let mut timed_out_run = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break exit_code(&status),
            Ok(None) => {
                if timeout.is_some_and(|limit| started.elapsed() >= limit) {
                    timed_out_run = true;
                    #[cfg(unix)]
                    if isolate {
                        let _ = signal_group(child.id(), rustix::process::Signal::KILL);
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break 124;
                }
                if !interrupt_sent && super::super::checkout::process::interrupted() {
                    interrupted_run = true;
                    interrupt_sent = true;
                    kill_deadline = Some(Instant::now() + Duration::from_secs(2));
                    #[cfg(unix)]
                    {
                        if isolate {
                            let _ = signal_group(child.id(), rustix::process::Signal::INT);
                        } else {
                            let _ = signal_child(child.id(), rustix::process::Signal::INT);
                        }
                    }
                }
                if let Some(deadline) = kill_deadline
                    && Instant::now() >= deadline
                {
                    #[cfg(unix)]
                    {
                        if isolate {
                            let _ = signal_group(child.id(), rustix::process::Signal::KILL);
                        } else {
                            let _ = signal_child(child.id(), rustix::process::Signal::KILL);
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break 130;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                #[cfg(unix)]
                if isolate {
                    let _ = signal_group(child.id(), rustix::process::Signal::KILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                break 1;
            }
        }
    };
    let stdout = stdout_thread
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    let stderr = stderr_thread
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    Outcome {
        code: if interrupted_run { 130 } else { code },
        stdout,
        stderr,
        interrupted: interrupted_run,
        timed_out: timed_out_run,
    }
}

pub(super) fn run_str(
    repo: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    network: bool,
    stream: bool,
    timeout: Option<Duration>,
) -> Outcome {
    let args: Vec<&OsStr> = args.iter().map(|arg| OsStr::new(*arg)).collect();
    run(repo, &args, envs, network, stream, timeout)
}

/// Run a non-interactive read-only Git probe without the interrupt flag
/// stopping it, for verifying a remote after Ctrl+C. Bounded by a timeout.
pub(super) fn verify_remote(repo: &Path, args: &[&str], timeout: Duration) -> Outcome {
    let mut command = gitcmd::read_only(repo);
    command.args(args).stdin(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Outcome {
                code: 127,
                stdout: String::new(),
                stderr: format!("could not start git: {error}"),
                interrupted: false,
                timed_out: false,
            };
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out = Arc::new(Mutex::new(Vec::new()));
    let err = Arc::new(Mutex::new(Vec::new()));
    let stdout_thread = stdout.map(|mut pipe| {
        let out = Arc::clone(&out);
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            while let Ok(count) = pipe.read(&mut buffer) {
                if count == 0 {
                    break;
                }
                if let Ok(mut guard) = out.lock() {
                    guard.extend_from_slice(&buffer[..count]);
                }
            }
        })
    });
    let stderr_thread = stderr.map(|mut pipe| {
        let err = Arc::clone(&err);
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            while let Ok(count) = pipe.read(&mut buffer) {
                if count == 0 {
                    break;
                }
                if let Ok(mut guard) = err.lock() {
                    guard.extend_from_slice(&buffer[..count]);
                }
            }
        })
    });
    let started = Instant::now();
    let mut timed_out = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break exit_code(&status),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    #[cfg(unix)]
                    {
                        let _ = signal_group(child.id(), rustix::process::Signal::KILL);
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break 124;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                #[cfg(unix)]
                {
                    let _ = signal_group(child.id(), rustix::process::Signal::KILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                break 1;
            }
        }
    };
    if let Some(thread) = stdout_thread {
        let _ = thread.join();
    }
    if let Some(thread) = stderr_thread {
        let _ = thread.join();
    }
    let stdout = out
        .lock()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let stderr = err
        .lock()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    Outcome {
        code,
        stdout,
        stderr,
        interrupted: false,
        timed_out,
    }
}

pub(super) fn push_ssh_env(repo: &Path) -> Option<(&'static str, &'static str)> {
    if std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some() {
        return None;
    }
    let configured = super::super::checkout::process::read_git(
        repo,
        &["config", "--get", "core.sshCommand"],
        false,
    );
    if configured.success() && !configured.stdout.trim().is_empty() {
        return None;
    }
    Some(("GIT_SSH_COMMAND", KEEPALIVE_COMMAND))
}

pub(super) fn os_string(bytes: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt as _;
        OsString::from_vec(bytes.to_vec())
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(bytes).into_owned())
    }
}
