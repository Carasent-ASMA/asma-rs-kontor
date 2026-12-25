//! Terminal prompts, non-terminal EOF, and Ctrl+C behavior for
//! `kontor git commit`.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::*;

fn feature(module: &Path) {
    git(module, &["switch", "-q", "-c", "feat/EXM-40-signal"]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

const PTY_DRIVER: &str = r#"
import json, os, pty, select, signal, sys, time
spec = json.loads(os.environ["KONTOR_PTY_SPEC"])
pid, fd = pty.fork()
if pid == 0:
    os.chdir(spec["cwd"])
    os.execv(spec["program"], [spec["program"], *spec["args"]])
start = time.time()
buf = bytearray()
def drain():
    while True:
        try:
            ready, _, _ = select.select([fd], [], [], 0)
        except Exception:
            return
        if not ready:
            return
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            return
        if not chunk:
            return
        buf.extend(chunk)
def wait_text(text, timeout):
    wanted = text.encode()
    end = time.time() + timeout
    while time.time() < end:
        drain()
        if wanted in bytes(buf):
            return True
        try:
            wpid, _ = os.waitpid(pid, os.WNOHANG)
            if wpid == pid:
                drain()
                return wanted in bytes(buf)
        except ChildProcessError:
            return wanted in bytes(buf)
        time.sleep(0.01)
    return False
error = None
try:
    for step in spec["steps"]:
        if step["kind"] == "wait_text":
            if not wait_text(step["text"], step.get("timeout", 10)):
                error = "timed out waiting for text " + step["text"]
                break
        elif step["kind"] == "send":
            os.write(fd, step["text"].encode())
            time.sleep(0.02)
        else:
            error = "unknown step " + step["kind"]
            break
except Exception as exc:
    error = "driver exception: %r" % (exc,)
timed_out = False
status = None
deadline = time.time() + spec.get("timeout", 30)
if error is None:
    while time.time() < deadline:
        drain()
        try:
            wpid, wstatus = os.waitpid(pid, os.WNOHANG)
        except ChildProcessError:
            wpid, wstatus = pid, None
        if wpid == pid:
            status = wstatus
            break
        time.sleep(0.01)
    if status is None:
        timed_out = True
        try:
            os.kill(pid, signal.SIGKILL)
        except OSError:
            pass
        try:
            _, status = os.waitpid(pid, 0)
        except OSError:
            status = None
else:
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass
    try:
        _, status = os.waitpid(pid, 0)
    except OSError:
        status = None
end = time.time() + 0.3
while time.time() < end:
    drain()
    time.sleep(0.01)
try:
    os.close(fd)
except OSError:
    pass
if status is not None and os.WIFEXITED(status):
    code = os.WEXITSTATUS(status)
elif status is not None and os.WIFSIGNALED(status):
    code = -os.WTERMSIG(status)
else:
    code = None
result = {
    "code": code,
    "output": buf.decode("utf-8", "replace"),
    "error": error,
    "timed_out": timed_out,
}
with open(spec["result"], "w") as handle:
    json.dump(result, handle)
"#;

struct PtyOutcome {
    code: Option<i32>,
    output: String,
}

fn remove_commit_envs(command: &mut Command) {
    for name in [
        "KONTOR_AUTH",
        "KONTOR_STATE_ROOT",
        "KONTOR_ORCHESTRATION_SURFACE",
        "KONTOR_PROJECT_ID",
        "KONTOR_CONFIG_DIR",
        "GIT_SSH_COMMAND",
        "GIT_SSH",
        "ASMA_ORCHESTRATION_SURFACE",
        "ASMA_KONTOR_PROJECT_ID",
        "EXM_ORCHESTRATION_SURFACE",
        "EXM_KONTOR_PROJECT_ID",
        "EXM_PROJECT_ID",
        "EXM_STATE_ROOT",
    ] {
        command.env_remove(name);
    }
}

fn run_pty_commit(
    fixture: &Fixture,
    cwd: &Path,
    extra_args: &[&str],
    steps: Vec<Value>,
    timeout: Duration,
) -> PtyOutcome {
    static PTY_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let python = find_program("python3").expect("python3 is needed for the pty driver");
    let id = PTY_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let script_path = fixture
        .temp
        .path()
        .join(format!("commit-pty-driver-{id}.py"));
    fs::write(&script_path, PTY_DRIVER).unwrap();
    let result_path = fixture
        .temp
        .path()
        .join(format!("commit-pty-result-{id}.json"));
    let mut args = vec![
        "git".to_owned(),
        "commit".to_owned(),
        "--config-dir".to_owned(),
        fixture.config.to_string_lossy().into_owned(),
        "--project-root".to_owned(),
        fixture.root.to_string_lossy().into_owned(),
    ];
    args.extend(extra_args.iter().map(|value| (*value).to_owned()));
    let spec = json!({
        "program": binary(),
        "cwd": cwd.to_string_lossy(),
        "args": args,
        "steps": steps,
        "result": result_path.to_string_lossy(),
        "timeout": timeout.as_secs_f64(),
    });
    let mut command = Command::new(&python);
    clean_environment(&mut command);
    remove_commit_envs(&mut command);
    command
        .current_dir(fixture.temp.path())
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .env("KONTOR_PTY_SPEC", spec.to_string())
        .arg(&script_path)
        .stdin(Stdio::null());
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "pty driver failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let data: Value = serde_json::from_str(&fs::read_to_string(&result_path).unwrap()).unwrap();
    let output_text = data["output"].as_str().unwrap_or_default().to_owned();
    let error = data["error"].as_str().map(str::to_owned);
    assert!(
        error.is_none(),
        "pty driver error: {error:?}\npty output:\n{output_text}"
    );
    assert!(
        !data["timed_out"].as_bool().unwrap_or(false),
        "pty child timed out\npty output:\n{output_text}"
    );
    PtyOutcome {
        code: data["code"].as_i64().map(|value| value as i32),
        output: output_text,
    }
}

fn run_on_files(
    command: &mut Command,
    stdout_path: &Path,
    stderr_path: &Path,
    timeout: Duration,
) -> (Option<i32>, String, bool) {
    let stdout = fs::File::create(stdout_path).unwrap();
    let stderr = fs::File::create(stderr_path).unwrap();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .unwrap();
    let status = wait_for_child(&mut child, timeout);
    let timed_out = status.is_none();
    if timed_out {
        let _ = child.kill();
        let _ = child.wait();
    }
    let code = status.and_then(|status| status.code());
    let text = format!(
        "{}{}",
        fs::read_to_string(stdout_path).unwrap_or_default(),
        fs::read_to_string(stderr_path).unwrap_or_default()
    );
    (code, text, timed_out)
}

#[test]
fn pty_terminal_prompt_in_hook_gets_the_typed_answer_and_commits() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "pty prompt\n");
    install_hook(
        &module,
        "pre-commit",
        "printf 'Confirm commit? ' >&2\nread -r answer < /dev/tty\nif [ \"$answer\" != yes ]; then echo \"refused: $answer\" >&2; exit 1; fi\n",
    );
    let outcome = run_pty_commit(
        &fixture,
        &module,
        &["-m", "feat: PTY prompt"],
        vec![
            json!({"kind": "wait_text", "text": "Confirm commit?", "timeout": 15}),
            json!({"kind": "send", "text": "yes\n"}),
        ],
        Duration::from_secs(20),
    );
    assert_eq!(outcome.code, Some(0), "pty output:\n{}", outcome.output);
    assert!(
        outcome.output.contains("Confirm commit?"),
        "{}",
        outcome.output
    );
    assert!(outcome.output.contains("Commit:"), "{}", outcome.output);
    assert_eq!(commit_message(&module), "feat: PTY prompt");
    assert_eq!(status(&module), "");
}

#[test]
fn without_a_terminal_a_hook_reading_stdin_gets_eof_and_does_not_hang() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "nonterminal prompt\n");
    install_hook(
        &module,
        "pre-commit",
        "if read -r answer; then echo \"answer:$answer\" >&2; else echo 'no terminal input' >&2; exit 1; fi\n",
    );
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let stdout_path = fixture.temp.path().join("no-terminal-out");
    let stderr_path = fixture.temp.path().join("no-terminal-err");
    let mut command = commit_command(&fixture, &module, &["-m", "feat: No terminal"]);
    let started = Instant::now();
    let (code, text, timed_out) = run_on_files(
        &mut command,
        &stdout_path,
        &stderr_path,
        Duration::from_secs(10),
    );
    let elapsed = started.elapsed();
    assert!(!timed_out, "command waited for a terminal:\n{text}");
    assert!(elapsed < Duration::from_secs(8), "took {elapsed:?}");
    assert_ne!(code, Some(0), "{text}");
    assert!(text.contains("no terminal input"), "{text}");
    assert!(text.contains("Index restored"), "{text}");
    assert!(!text.contains("Commit: "), "{text}");
    assert_eq!(head(&module), head_before);
    assert_eq!(index_bytes(&module), index_before);
}

#[test]
fn ctrl_c_before_the_commit_stages_changes_restores_index_and_creates_nothing() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    write_file(&module, "tracked.txt", "staged before interrupt\n");
    git(&module, &["add", "tracked.txt"]);
    write_file(&module, "unstaged.txt", "unstaged before interrupt\n");
    let marker = fixture.temp.path().join("commit-blocker-ready");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "commit":
    with open(os.environ["KONTOR_TEST_MARKER"], "w") as f:
        f.write("ready\n")
    time.sleep(30)
    sys.exit(130)
"#,
    );
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let status_before = status(&module);
    let stdout_path = fixture.temp.path().join("interrupt-before-out");
    let stderr_path = fixture.temp.path().join("interrupt-before-err");
    let mut command = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &[
            "-m",
            "feat: Interrupted before commit",
            "--include-unstaged",
        ],
    );
    command.env("KONTOR_TEST_MARKER", &marker);
    let stdout = fs::File::create(&stdout_path).unwrap();
    let stderr = fs::File::create(&stderr_path).unwrap();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .unwrap();
    wait_for_marker(&marker, Duration::from_secs(15));
    send_int(child.id());
    let waited = wait_for_child(&mut child, Duration::from_secs(15));
    if waited.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let exit_status = waited.expect("commit did not exit after Ctrl+C");
    let text = format!(
        "{}{}",
        fs::read_to_string(&stdout_path).unwrap_or_default(),
        fs::read_to_string(&stderr_path).unwrap_or_default()
    );
    assert_eq!(exit_status.code(), Some(130), "{text}");
    assert!(text.contains("Index restored"), "{text}");
    assert!(text.contains("no commit was created"), "{text}");
    assert!(!text.contains("Commit: "), "{text}");
    assert_eq!(head(&module), head_before);
    assert_eq!(
        index_bytes(&module),
        index_before,
        "staged file must be unstaged again"
    );
    assert_eq!(status(&module), status_before);
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged before interrupt\n"
    );
}

fn run_interrupted_push(before_remote: bool) -> (Option<i32>, String, String, String) {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "push interrupt\n");
    let marker = fixture.temp.path().join("push-blocker-ready");
    let body = if before_remote {
        r#"
if cmd == "push":
    with open(os.environ["KONTOR_TEST_MARKER"], "w") as f:
        f.write("ready\n")
    time.sleep(30)
    sys.exit(130)
"#
    } else {
        r#"
if cmd == "push":
    result = subprocess.run([REAL, *args])
    with open(os.environ["KONTOR_TEST_MARKER"], "w") as f:
        f.write("pushed\n")
    time.sleep(30)
    sys.exit(result.returncode)
"#
    };
    let wrapper = install_wrapper(&fixture, body);
    let stdout_path = fixture.temp.path().join("interrupt-push-out");
    let stderr_path = fixture.temp.path().join("interrupt-push-err");
    let mut command = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &["-m", "feat: Interrupted push", "--push"],
    );
    command.env("KONTOR_TEST_MARKER", &marker);
    let stdout = fs::File::create(&stdout_path).unwrap();
    let stderr = fs::File::create(&stderr_path).unwrap();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .unwrap();
    wait_for_marker(&marker, Duration::from_secs(15));
    send_int(child.id());
    let status = wait_for_child(&mut child, Duration::from_secs(15));
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = status.expect("push did not exit after Ctrl+C");
    let text = format!(
        "{}{}",
        fs::read_to_string(&stdout_path).unwrap_or_default(),
        fs::read_to_string(&stderr_path).unwrap_or_default()
    );
    let local_head = head(&module);
    let remote_ref = remote_ref(
        &fixture.origin("shared/one"),
        "refs/heads/feat/EXM-40-signal",
    )
    .unwrap_or_else(|| "<absent>".to_owned());
    (status.code(), text, local_head, remote_ref)
}

#[test]
fn ctrl_c_during_push_keeps_commit_and_reports_remote_does_not_have_it() {
    let (code, text, local_head, remote_ref) = run_interrupted_push(true);
    assert_eq!(code, Some(130), "{text}");
    assert!(
        text.contains("Remote origin does not have refs/heads/feat/EXM-40-signal"),
        "{text}"
    );
    assert!(
        text.contains(&format!("Commit {local_head} is kept locally")),
        "{text}"
    );
    assert!(text.contains("Next: retry the push when ready"), "{text}");
    assert!(!text.contains("Pushed:"), "{text}");
    assert_eq!(remote_ref, "<absent>");
}

#[test]
fn ctrl_c_during_push_checks_and_reports_remote_already_has_the_commit() {
    let (code, text, local_head, remote_ref) = run_interrupted_push(false);
    assert_eq!(code, Some(130), "{text}");
    assert!(
        text.contains(&format!(
            "Remote origin has commit {local_head} on refs/heads/feat/EXM-40-signal"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("Commit {local_head} is kept locally")),
        "{text}"
    );
    assert!(
        text.contains("Next: the commit is published; nothing more is required"),
        "{text}"
    );
    assert!(!text.contains("Pushed:"), "{text}");
    assert_eq!(remote_ref, local_head);
}
