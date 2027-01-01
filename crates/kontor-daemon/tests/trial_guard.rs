//! Daemon trial mode refuses live state, config and port before any effect.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use tempfile::TempDir;

struct Trial {
    _temp: TempDir,
    base: PathBuf,
    root: PathBuf,
    home: PathBuf,
    live_state: PathBuf,
    live_config: PathBuf,
}

impl Trial {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("trial");
        let home = root.join("home");
        let live_state = base.join("live-state");
        let live_config = base.join("live-config");
        let tmp = root.join("tmp");
        for path in [&root, &home, &live_state, &live_config, &tmp] {
            fs::create_dir_all(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            _temp: temp,
            base,
            root,
            home,
            live_state,
            live_config,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kontor-daemon"));
        command
            .env("KONTOR_TRIAL_ROOT", &self.root)
            .env("HOME", &self.home)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("KONTOR_TRIAL_PORT", "8123")
            .env("TMPDIR", self.root.join("tmp"))
            .args(args);
        command
    }
}

fn output_text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn daemon_refuses_live_state_config_and_environment_in_trial_mode() {
    let trial = Trial::new();
    let args = [
        "--state-root",
        trial.live_state.to_str().unwrap(),
        "--config-dir",
        trial.live_config.to_str().unwrap(),
        "check-review-desk",
    ];
    let output = trial.command(&args).output().unwrap();
    assert!(!output.status.success());
    let text = output_text(&output);
    assert!(text.contains("trial"), "{text}");
    assert!(
        text.contains("KONTOR_TRIAL_ROOT") || text.contains("trial mode"),
        "{text}"
    );

    // A live HOME outside the trial root is refused even with an in-root state.
    let state = trial.root.join("realm");
    let mut command = Command::new(env!("CARGO_BIN_EXE_kontor-daemon"));
    command
        .env("KONTOR_TRIAL_ROOT", &trial.root)
        .env("HOME", &trial.base)
        .env("KONTOR_TRIAL_PORT", "8123")
        .env("TMPDIR", trial.root.join("tmp"))
        .args(["--state-root", state.to_str().unwrap(), "check-review-desk"]);
    let output = command.output().unwrap();
    assert!(!output.status.success());
    assert!(output_text(&output).contains("trial"));
}

#[test]
fn daemon_refuses_the_live_port_and_mismatched_trial_port_before_creating_state() {
    let trial = Trial::new();
    let state = trial.root.join("realm");
    let output = trial
        .command(&["--state-root", state.to_str().unwrap(), "--port", "7717"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let text = output_text(&output);
    assert!(text.contains("7717"), "{text}");
    assert!(!state.exists());

    let output = trial
        .command(&["--state-root", state.to_str().unwrap(), "--port", "8124"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let text = output_text(&output);
    assert!(text.contains("KONTOR_TRIAL_PORT"), "{text}");
    assert!(!state.exists());
}

#[test]
fn daemon_refuses_an_absolute_config_outside_the_trial_root() {
    let trial = Trial::new();
    let state = trial.root.join("realm");
    let output = trial
        .command(&[
            "--state-root",
            state.to_str().unwrap(),
            "--config-dir",
            trial.live_config.to_str().unwrap(),
            "check-review-desk",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let text = output_text(&output);
    assert!(text.contains("KONTOR_TRIAL_ROOT"), "{text}");
}
