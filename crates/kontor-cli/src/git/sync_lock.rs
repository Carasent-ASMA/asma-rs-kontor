//! Git lock transaction and checkout-state checks for `--force-drop`.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Duration;

use super::checkout::process;
use super::gitcmd;

/// Checkout facts compared before and while HEAD is locked.
pub(crate) struct CheckoutLayout {
    pub linked: bool,
    pub operation: Option<&'static str>,
}

fn absolute_git_dir(path: &Path) -> Result<PathBuf, String> {
    let probe = process::read_git(path, &["rev-parse", "--absolute-git-dir"], false);
    if !probe.success() {
        return Err("cannot resolve Git folder".to_owned());
    }
    let raw = probe.stdout.trim();
    if raw.is_empty() {
        return Err("cannot resolve Git folder".to_owned());
    }
    let path = Path::new(raw);
    Ok(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

pub(crate) fn common_git_dir(path: &Path) -> Result<PathBuf, String> {
    let probe = process::read_git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        false,
    );
    if !probe.success() {
        return Err("cannot resolve Git common folder".to_owned());
    }
    let raw = probe.stdout.trim();
    if raw.is_empty() {
        return Err("cannot resolve Git common folder".to_owned());
    }
    let path = Path::new(raw);
    Ok(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

pub(crate) fn head_oid(path: &Path) -> Option<String> {
    let probe = process::read_git(path, &["rev-parse", "--verify", "HEAD"], false);
    if !probe.success() {
        return None;
    }
    let oid = probe.stdout.trim();
    if oid.is_empty() {
        return None;
    }
    Some(oid.to_owned())
}

pub(crate) fn is_linked_worktree(path: &Path) -> Result<bool, String> {
    Ok(worktree_layout(path)?.linked)
}

/// Read linked-worktree state and any running merge, rebase, cherry-pick or revert.
pub(crate) fn worktree_layout(path: &Path) -> Result<CheckoutLayout, String> {
    let git_dir = absolute_git_dir(path)?;
    let common_dir = common_git_dir(path)?;
    let linked = git_dir != common_dir;
    let operation = if git_dir.join("MERGE_HEAD").exists() {
        Some("merge")
    } else if git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir() {
        Some("rebase")
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        Some("cherry-pick")
    } else if git_dir.join("REVERT_HEAD").exists() {
        Some("revert")
    } else {
        None
    };
    Ok(CheckoutLayout { linked, operation })
}

pub(crate) enum LockError {
    /// This Git does not understand the lock transaction; no unlocked fallback.
    Unsupported(String),
    /// The repository state refused the lock (for example a changed HEAD).
    Refused(String),
    /// Ctrl+C arrived while the lock transaction was opening or closing.
    Interrupted,
}

enum StepError {
    Interrupted,
    Message(String),
}

/// One live `git update-ref --stdin` transaction holding HEAD and its branch lock.
pub(crate) struct UpdateRefLock {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    lines: Option<Receiver<Result<String, String>>>,
    reader_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<String>>,
    stderr: String,
    finished: bool,
}

impl UpdateRefLock {
    pub(crate) fn acquire(path: &Path, oid: &str) -> Result<Self, LockError> {
        let mut lock = Self::spawn(path).map_err(LockError::Refused)?;
        if let Err(error) = lock.begin(oid) {
            lock.finish();
            return Err(match error {
                LockError::Interrupted => LockError::Interrupted,
                LockError::Unsupported(reason) => {
                    LockError::Unsupported(lock_reason(reason, &lock.stderr))
                }
                LockError::Refused(reason) => LockError::Refused(lock_reason(reason, &lock.stderr)),
            });
        }
        Ok(lock)
    }

    fn spawn(path: &Path) -> Result<Self, String> {
        let mut command = gitcmd::write(path);
        command.args(["update-ref", "--stdin"]);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("cannot start git update-ref: {error}"))?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cannot start git update-ref: input pipe missing".to_owned());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cannot start git update-ref: output pipe missing".to_owned());
        };
        let (line_tx, line_rx) = mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if line_tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = line_tx.send(Err(error.to_string()));
                        break;
                    }
                }
            }
        });
        let stderr_thread = child.stderr.take().map(|mut stderr| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = stderr.read_to_string(&mut text);
                text
            })
        });
        Ok(Self {
            child: Some(child),
            stdin: Some(stdin),
            lines: Some(line_rx),
            reader_thread: Some(reader_thread),
            stderr_thread,
            stderr: String::new(),
            finished: false,
        })
    }

    fn begin(&mut self, oid: &str) -> Result<(), LockError> {
        self.send("start\n").map_err(LockError::Unsupported)?;
        self.expect_ok("start").map_err(|error| match error {
            StepError::Interrupted => LockError::Interrupted,
            StepError::Message(reason) => LockError::Unsupported(reason),
        })?;
        self.send(&format!("verify HEAD {oid}\nprepare\n"))
            .map_err(LockError::Refused)?;
        self.expect_ok("prepare").map_err(|error| match error {
            StepError::Interrupted => LockError::Interrupted,
            StepError::Message(reason) => LockError::Refused(reason),
        })
    }

    fn send(&mut self, text: &str) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("git update-ref input is closed".to_owned());
        };
        stdin
            .write_all(text.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|error| format!("cannot write to git update-ref: {error}"))
    }

    fn expect_ok(&mut self, command: &str) -> Result<(), StepError> {
        let Some(receiver) = self.lines.as_ref() else {
            return Err(StepError::Message(
                "git update-ref output is closed".to_owned(),
            ));
        };
        let line = loop {
            if process::interrupted() {
                return Err(StepError::Interrupted);
            }
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(line)) => break line,
                Ok(Err(error)) => {
                    return Err(StepError::Message(format!(
                        "cannot read from git update-ref: {error}"
                    )));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(StepError::Message(format!(
                        "Git did not answer '{command}: ok'"
                    )));
                }
            }
        };
        let answer = line.trim_end();
        if answer == format!("{command}: ok") {
            Ok(())
        } else {
            Err(StepError::Message(format!(
                "Git answered '{answer}' instead of '{command}: ok'"
            )))
        }
    }

    /// Abort the transaction, close its input and wait for Git to release the locks.
    pub(crate) fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.write_all(b"abort\n");
            let _ = stdin.flush();
        }
        if let Some(mut child) = self.child.take()
            && process::wait_child_interruptible(&mut child).is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(thread) = self.reader_thread.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.stderr_thread.take() {
            self.stderr = thread.join().unwrap_or_default();
        }
    }
}

impl Drop for UpdateRefLock {
    fn drop(&mut self) {
        self.finish();
    }
}

fn lock_reason(step: String, stderr: &str) -> String {
    let detail = first_line(stderr);
    if detail.is_empty() {
        format!("cannot lock HEAD: {step}")
    } else {
        format!("cannot lock HEAD: {step}: {detail}")
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned()
}
