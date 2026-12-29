//! Registered config folder in real zsh and fish, shell-init safety and bind.

#[path = "config_selection_support/mod.rs"]
mod support;

use std::fs;
use std::process::{Command, Stdio};

use serde_json::json;
use support::*;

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
error = None
timed_out = False
status = None
deadline = time.time() + spec.get("timeout", 10)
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
result = {"code": code, "output": buf.decode("utf-8", "replace"), "timed_out": timed_out}
with open(spec["result"], "w") as handle:
    json.dump(result, handle)
"#;

#[test]
fn shell_init_and_completion_use_the_registered_folder_in_real_zsh_and_fish() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "one", "shared/one", Some("demo"));
    ctx.register("one", &config);
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let init_root = ctx.base.join("init");
    fs::create_dir_all(&init_root).unwrap();
    for shell in ["zsh", "fish"] {
        let generated = ctx.run(&outside, &["shell-init", "--shell", shell]);
        assert_eq!(
            generated.status.code(),
            Some(0),
            "{}",
            text(&generated.stderr)
        );
        assert!(generated.stderr.is_empty(), "{}", text(&generated.stderr));
        let code = text(&generated.stdout);
        assert!(code.contains("demo"), "{shell}: {code}");
        let init = init_root.join(format!("init.{shell}"));
        fs::write(&init, code).unwrap();
        let Some(executable) = shell_path(shell) else {
            eprintln!("SKIPPED: {shell} is not installed");
            continue;
        };
        let mut command = Command::new(&executable);
        if shell == "zsh" {
            command.args(["-f", "-i", "-c"]);
        } else {
            command.args(["--no-config", "-i", "-c"]);
        }
        let script = if shell == "zsh" {
            let dump = init_root.join("zcompdump");
            format!(
                "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\ntypeset -A compstate\n\
                 _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
                 _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
                 print -r -- '===REPO==='; _complete kontor git --repo ''\n\
                 print -r -- '===ALIAS==='; _complete demo shell-\n\
                 print -r -- '===DEF==='; whence -w demo",
                dump.display(),
                init.display()
            )
        } else {
            format!(
                "source '{}'; echo ===REPO===; complete -C 'kontor git --repo '; echo ===ALIAS===; complete -C 'demo shell-'; echo ===DEF===; functions -q demo; and echo demo",
                init.display()
            )
        };
        let output = command
            .current_dir(&outside)
            .env("TERM", "dumb")
            .env("HOME", &ctx.home)
            .env("XDG_CONFIG_HOME", &ctx.xdg)
            .env("XDG_STATE_HOME", &ctx.state)
            .env_remove("KONTOR_CONFIG_DIR")
            .env_remove("KONTOR_COMPLETE")
            .env_remove("COMPLETE")
            .arg(script)
            .output()
            .unwrap();
        assert!(output.status.success(), "{shell}: {output:?}");
        assert!(
            output.stderr.is_empty(),
            "{shell}: {}",
            text(&output.stderr)
        );
        let stdout = text(&output.stdout);
        let section = |name: &str| -> String {
            stdout
                .split(name)
                .nth(1)
                .unwrap_or_else(|| panic!("{shell}: missing {name} in {stdout}"))
                .split("===")
                .next()
                .unwrap()
                .to_owned()
        };
        assert!(
            section("===REPO===").contains("shared/one"),
            "{shell}: {stdout}"
        );
        assert!(
            section("===ALIAS===").contains("shell-init"),
            "{shell}: {stdout}"
        );
        assert!(section("===DEF===").contains("demo"), "{shell}: {stdout}");
    }
}

#[test]
fn shell_init_skips_a_missing_drive_silently_and_keeps_wrong_flag_an_error() {
    let ctx = Ctx::new();
    let (ws, config, _module) = workspace(&ctx, "one", "shared/one", Some("demo"));
    ctx.register("one", &config);
    let missing = Ctx::new();
    let (missing_cwd, missing_config, _missing_module) =
        workspace(&missing, "one", "shared/one", None);
    let gone = missing.base.join("missing-drive");
    let identity = kontor_config::verify_project(&missing_config)
        .unwrap()
        .identity;
    let record_dir = missing.state.join("kontor/projects").join(&identity);
    fs::create_dir_all(&record_dir).unwrap();
    let record = record_dir.join("source.json");
    fs::write(
        &record,
        serde_json::json!({
            "schema_version": 1,
            "config_dir": gone,
            "project": identity,
            "source": "local",
        })
        .to_string(),
    )
    .unwrap();
    set_mode(&record, 0o600);
    for shell in ["zsh", "fish"] {
        let output = missing.run(&missing_cwd, &["shell-init", "--shell", shell]);
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
        let code = text(&output.stdout);
        assert!(code.contains("KONTOR_COMPLETE"));
        assert!(!code.contains("kontor-shell-init-alias"));
        let init = missing.base.join(format!("missing-init.{shell}"));
        fs::write(&init, code).unwrap();
        if let Some(executable) = shell_path(shell) {
            let script = format!("source '{}'; echo OK", init.display());
            let mut command = Command::new(executable);
            if shell == "zsh" {
                command.args(["-f", "-c"]);
            } else {
                command.args(["--no-config", "-c"]);
            }
            let output = command
                .env("HOME", &missing.home)
                .env("XDG_STATE_HOME", &missing.state)
                .env_remove("KONTOR_CONFIG_DIR")
                .arg(script)
                .output()
                .unwrap();
            assert!(output.status.success(), "{shell}: {output:?}");
            assert!(
                output.stderr.is_empty(),
                "{shell}: {}",
                text(&output.stderr)
            );
            assert!(text(&output.stdout).contains("OK"));
        }
    }
    let wrong = ctx.run(
        &ws,
        &[
            "shell-init",
            "--shell",
            "zsh",
            "--config-dir",
            "/absent/config",
        ],
    );
    assert_ne!(wrong.status.code(), Some(0));
    assert!(wrong.stdout.is_empty());
    assert!(text(&wrong.stderr).contains("config folder"));
}

#[test]
fn fleet_bind_starts_the_workflow_program_with_the_explicit_folder() {
    let ctx = Ctx::new();
    let (_ws, config, module) = workspace(&ctx, "one", "shared/one", None);
    let bin = ctx.base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("kontor-fleet");
    fs::write(
        &program,
        "#!/bin/sh\nfor part in \"$@\"; do echo \"[$part]\"; done\nexit 7\n",
    )
    .unwrap();
    set_mode(&program, 0o700);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let output = ctx
        .command(
            &ctx.base,
            &[
                "fleet",
                "bind",
                "--config-dir",
                config.to_str().unwrap(),
                "--repository",
                module.parent().unwrap().to_str().unwrap(),
                "--branch",
                "master",
                "--rebind",
            ],
        )
        .env("PATH", path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7), "{}", text(&output.stdout));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("[bind]"), "{stdout}");
    assert!(stdout.contains("[--config-dir="), "{stdout}");
    assert!(stdout.contains("[--repository="), "{stdout}");
    assert!(stdout.contains("[--branch=master]"), "{stdout}");
    assert!(stdout.contains("[--rebind]"), "{stdout}");
    let _ = &ctx.temp;
}

#[test]
fn fleet_bind_without_a_selected_folder_names_bind_config_dir() {
    let ctx = Ctx::new();
    let output = ctx.run(&ctx.base, &["fleet", "bind"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = text(&output.stderr);
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(
        error.contains("kontor fleet bind --config-dir <path>"),
        "{error}"
    );
    assert!(!error.contains("register one with"), "{error}");
}

#[test]
fn fleet_bind_in_a_terminal_hands_the_initial_prompt_to_the_workflow_program() {
    let ctx = Ctx::new();
    let bin = ctx.base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("kontor-fleet");
    fs::write(
        &program,
        "#!/bin/sh\nfor part in \"$@\"; do echo \"[$part]\"; done\nexit 7\n",
    )
    .unwrap();
    set_mode(&program, 0o700);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let driver = ctx.base.join("pty-driver.py");
    fs::write(&driver, PTY_DRIVER).unwrap();
    let result = ctx.base.join("pty-result.json");
    let spec = json!({
        "program": binary(),
        "cwd": ctx.base.to_string_lossy(),
        "args": ["fleet", "bind"],
        "result": result.to_string_lossy(),
        "timeout": 10,
    });
    let python = shell_path("python3").expect("python3 is needed for the pty driver");
    let output = Command::new(python)
        .current_dir(&ctx.base)
        .env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .env("HOME", &ctx.home)
        .env("XDG_CONFIG_HOME", &ctx.xdg)
        .env("XDG_STATE_HOME", &ctx.state)
        .env("PATH", path)
        .env("KONTOR_PTY_SPEC", spec.to_string())
        .arg(&driver)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "pty driver failed: {}",
        text(&output.stderr)
    );
    let data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&result).unwrap()).unwrap();
    assert!(!data["timed_out"].as_bool().unwrap_or(false), "{data}");
    assert_eq!(data["code"], 7, "{data}");
    let stdout = data["output"].as_str().unwrap_or_default();
    assert!(stdout.contains("[bind]"), "{stdout}");
    assert!(
        !stdout.contains("--config-dir"),
        "terminal bind must let the workflow program prompt without an injected folder: {stdout}"
    );
}
