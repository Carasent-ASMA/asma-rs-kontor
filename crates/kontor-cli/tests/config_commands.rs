//! Offline `kontor config show/status/validate/diff/bind/apply/rollback` contracts.

#[path = "config_selection_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

use kontor_config::settings::{digest_snapshot_files, snapshot_files};
use serde_json::Value;
use support::*;

const FLEET: &str = "schema_version: 2\ndomains:\n  delivery: {}\nmodels:\n  m: {}\nchains:\n  c: {}\nbindings:\n  role/a: {}\n";

fn json_output(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "status {:?}: stdout={} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn write_executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

struct Fakes {
    bin: PathBuf,
    log: PathBuf,
    node: PathBuf,
    script: PathBuf,
}

fn fakes(ctx: &Ctx) -> Fakes {
    let bin = ctx.base.join("fake-bin");
    fs::create_dir_all(&bin).unwrap();
    let log = ctx.base.join("calls.log");
    let fleet = bin.join("kontor-fleet");
    write_executable(
        &fleet,
        r#"#!/bin/sh
printf 'fleet %s\n' "$*" >> "$KONTOR_TEST_LOG"
case "$*" in
  *" apply --yes "*) printf '{"status":"applied"}\n'; exit 0;;
  *" apply"*) printf '{"status":"approval_required","approval":"approval123"}\n'; exit 0;;
  *" show --sync"*) printf '{"status":"synced"}\n'; exit 0;;
  *" bind"*) printf '{"status":"bound"}\n'; exit 0;;
  *) printf '{"status":"ok"}\n'; exit 0;;
esac
"#,
    );
    let node = bin.join("fake-node");
    write_executable(
        &node,
        r#"#!/bin/sh
shift
command="$1"
printf 'prompt %s\n' "$*" >> "$KONTOR_TEST_LOG"
revision=""
paseo=""
config=""
expect_active=""
while [ $# -gt 0 ]; do
  case "$1" in
    --revision) revision="$2"; shift 2;;
    --expected-active) expect_active="$2"; shift 2;;
    --paseo-home) paseo="$2"; shift 2;;
    --config-dir) config="$2"; shift 2;;
    *) shift;;
  esac
done
builtin="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
if [ "$command" = "status" ]; then
  printf '{"command":"status","ok":true,"result":{"builtin_revision":"%s"}}\n' "$builtin"; exit 0
fi
if [ "$command" = "activate" ] && [ "$KONTOR_TEST_PROMPT_FAIL" = "1" ]; then
  printf '{"command":"activate","ok":false,"problem":"injected prompt refusal"}\n'; exit 1
fi
if [ "$command" = "rollback" ]; then
  returned="$revision"
  [ "$returned" = "builtin" ] && returned="$builtin"
  if [ "$KONTOR_TEST_ROLLBACK_MISMATCH" = "1" ]; then returned="ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"; fi
  if [ -n "$paseo" ]; then
    dir="$paseo/plugin-state/kontor/session-prompts-v1/projects/EXM"
    mkdir -p "$dir"
    printf '{"schema_version":1,"project_key":"EXM","revision":"%s","config_dir":"%s","source":"packs/session-prompts.yml","previous_revision":"oldrev","activated_at":"2026-01-01T00:00:00.000Z"}\n' "$returned" "$config" > "$dir/active.json"
  fi
  printf '{"command":"rollback","ok":true,"result":{"active":{"revision":"%s","previous_revision":"oldrev"}}}\n' "$returned"; exit 0
fi
printf '{"command":"activate","ok":true,"result":{"active":{"revision":"%s","previous_revision":null},"paseo_projects":[]}}\n' "$revision"
"#,
    );
    let script = ctx.base.join("fake-session-prompts.mjs");
    fs::write(&script, "// fake plugin script\n").unwrap();
    Fakes {
        bin,
        log,
        node,
        script,
    }
}

fn with_fakes<'a>(ctx: &Ctx, fakes: &Fakes, cwd: &Path, args: &[&'a str]) -> std::process::Command {
    let mut command = ctx.command(cwd, args);
    let path = std::env::var("PATH").unwrap_or_default();
    command
        .env("PATH", format!("{}:{path}", fakes.bin.display()))
        .env("KONTOR_TEST_LOG", &fakes.log)
        .env("KONTOR_PLUGIN_SCRIPT", &fakes.script)
        .env("KONTOR_NODE_COMMAND", &fakes.node);
    command
}

fn write_project_prompt_state(
    ctx: &Ctx,
    config: &Path,
    active: Option<&str>,
    binding: Option<&str>,
) {
    let identity = kontor_config::verify_project(config).unwrap();
    let state = ctx
        .state
        .join("kontor/projects")
        .join(identity.identity)
        .join("selected");
    let _ = state;
    let root = ctx
        .base
        .join("paseo")
        .join("plugin-state/kontor/session-prompts-v1");
    fs::create_dir_all(root.join("projects/EXM")).unwrap();
    if let Some(revision) = active {
        fs::write(
            root.join("projects/EXM/active.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "project_key": "EXM",
                "revision": revision,
                "config_dir": config.canonicalize().unwrap(),
                "source": "packs/session-prompts.yml",
                "previous_revision": null,
                "activated_at": "2026-01-01T00:00:00.000Z",
            }))
            .unwrap(),
        )
        .unwrap();
    }
    if let Some(paseo_project) = binding {
        fs::create_dir_all(root.join("bindings")).unwrap();
        fs::write(
            root.join("bindings/binding.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "paseo_project": paseo_project,
                "project_key": "EXM",
                "bound_at": "2026-01-01T00:00:00.000Z",
            }))
            .unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn show_status_diff_and_validate_report_hashes_drift_and_never_secret_values() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "ws", "shared/ws", None);
    fs::write(config.join("orchestration/fleet.yml"), FLEET).unwrap();
    fs::write(config.join("orchestration/goals.yml"), "goal: live\n").unwrap();
    fs::write(
        config.join("host.yml"),
        "launchd:\n  labels:\n    daemon: com.example.kontor.daemon\nsecret_token: super-secret-value\n",
    )
    .unwrap();
    let config = config.canonicalize().unwrap();
    ctx.register("ws", &config);
    let paseo_home = ctx.base.join("paseo");

    let shown = json_output(&ctx.run(&ctx.base, &["config", "show"]));
    assert_eq!(shown["schema_version"], 1);
    assert_eq!(shown["selection"]["origin"], "registered");
    assert_eq!(shown["selection"]["config_dir"], config.to_str().unwrap());
    assert_eq!(
        shown["files"]["orchestration/fleet.yml"]["sha256"],
        kontor_config::settings::sha256_hex(FLEET.as_bytes())
    );
    let rendered = shown.to_string();
    assert!(!rendered.contains("super-secret-value"));
    assert!(shown["settings_hash"].as_str().unwrap().len() == 64);

    // Save a selector pointing at the current snapshot digest, then edit one file.
    let identity = kontor_config::verify_project(&config).unwrap().identity;
    let snapshot = kontor_config::settings::snapshot_digest(&config).unwrap();
    let project_state = ctx.state.join("kontor/projects").join(&identity);
    fs::create_dir_all(project_state.join("history").join(&snapshot)).unwrap();
    fs::write(
        project_state.join("selected"),
        format!(
            "{}\n",
            project_state.join("history").join(&snapshot).display()
        ),
    )
    .unwrap();
    let mut status = json_output(
        &ctx.command(&ctx.base, &["config", "status"])
            .args(["--paseo-home", paseo_home.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    assert_eq!(status["components"]["snapshot"]["in_sync"], true);
    assert_eq!(status["ok"], true);
    assert_eq!(status["drift"].as_array().unwrap().len(), 0);

    fs::write(
        config.join("orchestration/fleet.yml"),
        "schema_version: 2\n",
    )
    .unwrap();
    status = json_output(
        &ctx.command(&ctx.base, &["config", "status"])
            .args(["--paseo-home", paseo_home.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    assert_eq!(status["components"]["snapshot"]["in_sync"], false);
    assert_eq!(status["ok"], false);
    assert!(
        status["drift"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["component"] == "snapshot")
    );

    // Diff against another folder reports only hashes.
    let other = ctx.base.join("other-config");
    fs::create_dir_all(&other).unwrap();
    let other_files = snapshot_files(&config).unwrap();
    for (name, bytes) in &other_files {
        let path = other.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    fs::write(other.join("orchestration/fleet.yml"), FLEET).unwrap();
    fs::write(other.join("extra.yml"), "added: true\n").unwrap();
    let diff = json_output(
        &ctx.command(
            &ctx.base,
            &["config", "diff", "--against", other.to_str().unwrap()],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(diff["drift"], true);
    assert!(diff["settings"]["changed"]["orchestration/fleet.yml"].is_object());
    assert!(diff["settings"]["added"]["extra.yml"].is_string());
    let text = diff.to_string();
    assert!(!text.contains("added: true"));
    assert!(!text.contains("domains:"));

    // Validation fails after breaking YAML and passes for the original fixture.
    let invalid = ctx
        .command(&ctx.base, &["config", "validate"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(1));
    let invalid_json: Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(invalid_json["ok"], false);
    fs::write(config.join("orchestration/fleet.yml"), FLEET).unwrap();
    fs::write(
        config.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject:\n  key: EXM\n  name: Example\n  fleet: orchestration/fleet.yml\n  resource_roots:\n    modules: example-org/ws\n  tracker:\n    kind: jira\n    project_key: EXM\n    site: https://example.atlassian.net\n  forge:\n    kind: github\n    organization: example-org\n",
    )
    .unwrap();
    let valid = json_output(
        &ctx.command(&ctx.base, &["config", "validate"])
            .output()
            .unwrap(),
    );
    assert_eq!(valid["ok"], true);
}

#[test]
fn status_reads_launch_setting_and_reports_stale_or_conflicting_config_dirs() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "ws", "shared/ws", None);
    fs::write(config.join("orchestration/fleet.yml"), FLEET).unwrap();
    fs::write(
        config.join("host.yml"),
        "launchd:\n  labels:\n    daemon: com.example.kontor.daemon\n",
    )
    .unwrap();
    let config = config.canonicalize().unwrap();
    ctx.register("ws", &config);
    let agents = ctx.home.join("Library/LaunchAgents");
    fs::create_dir_all(&agents).unwrap();
    let plist = agents.join("com.example.kontor.daemon.plist");
    fs::write(
        &plist,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>com.example.kontor.daemon</string>
<key>ProgramArguments</key><array>
<string>/Users/operator/bin/kontor-daemon</string>
<string>--state-root</string><string>{}</string>
<string>--port</string><string>7717</string>
<string>--config-dir</string><string>{}</string>
</array>
<key>EnvironmentVariables</key><dict>
<key>KONTOR_CONFIG_DIR</key><string>{}</string>
</dict>
</dict></plist>
"#,
            ctx.state.display(),
            config.display(),
            config.display()
        ),
    )
    .unwrap();
    let paseo_home = ctx.base.join("paseo");
    let status = json_output(
        &ctx.command(&ctx.base, &["config", "status"])
            .args(["--paseo-home", paseo_home.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    let service = &status["components"]["service"];
    assert_eq!(service["installed"], true);
    assert_eq!(service["matches_registered"], true);
    assert_eq!(
        service["configured_state_root"],
        ctx.state.to_str().unwrap()
    );
    assert_eq!(service["configured_port"], 7717);

    // A launch setting naming an older copy is reported as stale drift.
    fs::write(
        &plist,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>ProgramArguments</key><array>
<string>/Users/operator/bin/kontor-daemon</string>
<string>--state-root</string><string>{}</string>
<string>--port</string><string>7717</string>
<string>--config-dir</string><string>/Users/operator/.local/share/kontor/old-copy</string>
</array>
</dict></plist>
"#,
            ctx.state.display()
        ),
    )
    .unwrap();
    let stale = json_output(
        &ctx.command(&ctx.base, &["config", "status"])
            .args(["--paseo-home", paseo_home.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    assert_eq!(stale["components"]["service"]["matches_registered"], false);
    assert!(
        stale["components"]["service"]["stale"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry.as_str().unwrap().contains("old-copy"))
    );
    assert!(
        stale["drift"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["component"] == "service")
    );
}

#[test]
fn absent_launch_config_folder_uses_the_registered_default_without_drift() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "ws", "shared/ws", None);
    fs::write(config.join("orchestration/fleet.yml"), FLEET).unwrap();
    fs::write(
        config.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject:\n  key: EXM\n  name: Example\n  fleet: orchestration/fleet.yml\n  resource_roots:\n    modules: example-org/ws\n  tracker:\n    kind: jira\n    project_key: EXM\n    site: https://example.atlassian.net\n  forge:\n    kind: github\n    organization: example-org\n",
    )
    .unwrap();
    fs::write(
        config.join("host.yml"),
        "launchd:\n  labels:\n    daemon: com.example.kontor.daemon\n",
    )
    .unwrap();
    let config = config.canonicalize().unwrap();
    ctx.register("ws", &config);
    let agents = ctx.home.join("Library/LaunchAgents");
    fs::create_dir_all(&agents).unwrap();
    let plist = agents.join("com.example.kontor.daemon.plist");
    fs::write(
        &plist,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>com.example.kontor.daemon</string>
<key>ProgramArguments</key><array>
<string>/Users/operator/bin/kontor-daemon</string>
<string>--state-root</string><string>{}</string>
<string>--port</string><string>7717</string>
</array>
</dict></plist>
"#,
            ctx.state.display()
        ),
    )
    .unwrap();
    let paseo_home = ctx.base.join("paseo");
    let status = json_output(
        &ctx.command(&ctx.base, &["config", "status"])
            .args(["--paseo-home", paseo_home.to_str().unwrap()])
            .output()
            .unwrap(),
    );
    let service = &status["components"]["service"];
    assert_eq!(service["installed"], true);
    assert_eq!(service["configured_config_dir"], Value::Null);
    assert_eq!(service["matches_registered"], true);
    assert_eq!(service["stale"].as_array().unwrap().len(), 0);
    assert_eq!(service["problems"].as_array().unwrap().len(), 0);
    let validate = json_output(&ctx.run(&ctx.base, &["config", "validate"]));
    assert_eq!(validate["ok"], true);
    assert_eq!(
        validate["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == "launch_setting")
            .unwrap()["ok"],
        true
    );
}

#[test]
fn bind_forwards_to_existing_workflow_program() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "ws", "shared/ws", None);
    let config = config.canonicalize().unwrap();
    let fakes = fakes(&ctx);
    let output = with_fakes(
        &ctx,
        &fakes,
        &ctx.base,
        &[
            "config",
            "bind",
            "--config-dir",
            config.to_str().unwrap(),
            "--rebind",
            "--branch",
            "release",
            "--repository",
            ctx.base.to_str().unwrap(),
        ],
    )
    .output()
    .unwrap();
    assert!(output.status.success());
    let calls = fs::read_to_string(&fakes.log).unwrap();
    assert!(calls.contains("fleet --config-dir="));
    assert!(calls.contains(" bind --repository="));
    assert!(calls.contains("--branch=release"));
    assert!(calls.contains("--rebind"));
}

#[test]
fn apply_requires_the_exact_plan_digest_and_reports_partial_failure() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "ws", "shared/ws", None);
    fs::write(config.join("orchestration/fleet.yml"), FLEET).unwrap();
    fs::write(
        config.join("host.yml"),
        "launchd:\n  labels:\n    daemon: com.example.kontor.daemon\n",
    )
    .unwrap();
    fs::create_dir_all(config.join("packs")).unwrap();
    fs::write(
        config.join("packs/session-prompts.yml"),
        "schema_version: 1\n",
    )
    .unwrap();
    let config = config.canonicalize().unwrap();
    ctx.register("ws", &config);
    let paseo_home = ctx.base.join("paseo");
    write_project_prompt_state(&ctx, &config, None, Some("paseo-project-1"));
    let fakes = fakes(&ctx);

    let plan = json_output(
        &with_fakes(
            &ctx,
            &fakes,
            &ctx.base,
            &[
                "config",
                "apply",
                "--paseo-home",
                paseo_home.to_str().unwrap(),
            ],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(plan["status"], "approval_required");
    let digest = plan["digest"].as_str().unwrap().to_owned();
    assert!(
        !fs::read_to_string(&fakes.log)
            .unwrap_or_default()
            .contains("--yes")
    );

    // A wrong digest refuses before any existing operation is run with approval.
    let wrong = with_fakes(
        &ctx,
        &fakes,
        &ctx.base,
        &[
            "config",
            "apply",
            "--paseo-home",
            paseo_home.to_str().unwrap(),
            "--yes",
            "wrong",
        ],
    )
    .output()
    .unwrap();
    assert_eq!(wrong.status.code(), Some(2));
    assert!(!fs::read_to_string(&fakes.log).unwrap().contains("--yes"));

    let applied = json_output(
        &with_fakes(
            &ctx,
            &fakes,
            &ctx.base,
            &[
                "config",
                "apply",
                "--paseo-home",
                paseo_home.to_str().unwrap(),
                "--yes",
                &digest,
            ],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(applied["status"], "applied");
    assert_eq!(applied["components"]["fleet"]["ok"], true);
    assert_eq!(applied["components"]["prompts"]["ok"], true);
    let calls = fs::read_to_string(&fakes.log).unwrap();
    assert!(calls.contains("fleet --config-dir="));
    assert!(calls.contains(" apply --yes approval123"));
    assert!(calls.contains("prompt "));
    assert!(calls.contains("activate --config-dir"));
    assert!(calls.contains("--expected-active none"));
    let source = kontor_config::settings::sha256_hex(b"schema_version: 1\n");
    assert!(calls.contains(&format!("--revision {source}")));

    // Prompt failure after fleet success is a truthful partial result and exit 1.
    fs::write(
        config.join("packs/session-prompts.yml"),
        "schema_version: 1\n# edited\n",
    )
    .unwrap();
    let plan = json_output(
        &with_fakes(
            &ctx,
            &fakes,
            &ctx.base,
            &[
                "config",
                "apply",
                "--paseo-home",
                paseo_home.to_str().unwrap(),
            ],
        )
        .output()
        .unwrap(),
    );
    let digest = plan["digest"].as_str().unwrap().to_owned();
    let failed = with_fakes(
        &ctx,
        &fakes,
        &ctx.base,
        &[
            "config",
            "apply",
            "--paseo-home",
            paseo_home.to_str().unwrap(),
            "--yes",
            &digest,
        ],
    )
    .env("KONTOR_TEST_PROMPT_FAIL", "1")
    .output()
    .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let failure: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failure["status"], "partial");
    assert_eq!(failure["components"]["fleet"]["ok"], true);
    assert_eq!(failure["components"]["prompts"]["ok"], false);
    assert!(
        failure["components"]["prompts"]["problem"]
            .as_str()
            .unwrap()
            .contains("injected")
    );
}

#[test]
fn rollback_restores_a_retained_snapshot_and_rolls_prompts_back_with_a_fenced_plan() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "ws", "shared/ws", None);
    fs::write(config.join("orchestration/fleet.yml"), FLEET).unwrap();
    fs::write(config.join("orchestration/goals.yml"), "goal: keep-live\n").unwrap();
    fs::write(
        config.join("host.yml"),
        "launchd:\n  labels:\n    daemon: com.example.kontor.daemon\nsecret_token: keep-secret\n",
    )
    .unwrap();
    fs::create_dir_all(config.join("packs")).unwrap();
    fs::write(
        config.join("packs/session-prompts.yml"),
        "schema_version: 1\n",
    )
    .unwrap();
    let config = config.canonicalize().unwrap();
    ctx.register("ws", &config);
    let paseo_home = ctx.base.join("paseo");
    let current_prompt = kontor_config::settings::sha256_hex(b"schema_version: 1\n");
    write_project_prompt_state(
        &ctx,
        &config,
        Some(&current_prompt),
        Some("paseo-project-1"),
    );
    let fakes = fakes(&ctx);

    // Create a retained snapshot folder with older fleet bytes and a digest name.
    let identity = kontor_config::verify_project(&config).unwrap().identity;
    let project_state = ctx.state.join("kontor/projects").join(&identity);
    let snapshot_root = ctx.base.join("old-snapshot");
    fs::create_dir_all(snapshot_root.join("orchestration")).unwrap();
    fs::write(
        snapshot_root.join("orchestration/orchestration.yml"),
        fs::read(config.join("orchestration/orchestration.yml")).unwrap(),
    )
    .unwrap();
    fs::write(
        snapshot_root.join("orchestration/fleet.yml"),
        "schema_version: 2\nold: true\n",
    )
    .unwrap();
    let digest = digest_snapshot_files(&snapshot_files(&snapshot_root).unwrap());
    let retained = project_state.join("history").join(&digest);
    fs::create_dir_all(&retained).unwrap();
    for (name, bytes) in snapshot_files(&snapshot_root).unwrap() {
        let path = retained.join(&name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    // Current differs from the retained snapshot and has an extra editable file.
    fs::write(config.join("orchestration/extra.yml"), "added: true\n").unwrap();

    let plan = json_output(
        &with_fakes(
            &ctx,
            &fakes,
            &ctx.base,
            &[
                "config",
                "rollback",
                "--paseo-home",
                paseo_home.to_str().unwrap(),
                "--snapshot",
                &digest,
                "--prompt-revision",
                "builtin",
                "--expected-prompt-active",
                &current_prompt,
            ],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(plan["status"], "approval_required");
    let plan_digest = plan["digest"].as_str().unwrap().to_owned();
    // Nothing changed by the plan.
    assert!(config.join("orchestration/extra.yml").exists());
    assert!(
        !fs::read_to_string(&fakes.log)
            .unwrap_or_default()
            .contains("show --sync")
    );

    let rolled = json_output(
        &with_fakes(
            &ctx,
            &fakes,
            &ctx.base,
            &[
                "config",
                "rollback",
                "--paseo-home",
                paseo_home.to_str().unwrap(),
                "--snapshot",
                &digest,
                "--prompt-revision",
                "builtin",
                "--expected-prompt-active",
                &current_prompt,
                "--yes",
                &plan_digest,
            ],
        )
        .output()
        .unwrap(),
    );
    assert_eq!(rolled["status"], "rolled_back");
    assert_eq!(rolled["components"]["snapshot"]["restored"], digest);
    assert_eq!(rolled["components"]["prompts"]["ok"], true);
    assert_eq!(
        fs::read_to_string(config.join("orchestration/fleet.yml")).unwrap(),
        "schema_version: 2\nold: true\n"
    );
    assert!(!config.join("orchestration/extra.yml").exists());
    // Host mapping and live goal preference stay outside the snapshot.
    assert!(
        fs::read_to_string(config.join("host.yml"))
            .unwrap()
            .contains("keep-secret")
    );
    assert_eq!(
        fs::read_to_string(config.join("orchestration/goals.yml")).unwrap(),
        "goal: keep-live\n"
    );
    let calls = fs::read_to_string(&fakes.log).unwrap();
    assert_eq!(calls.matches(" show --sync").count(), 2);
    assert!(calls.contains("rollback --config-dir"));
    assert!(calls.contains("--revision builtin"));
    assert!(calls.contains("--expected-active "));
    assert!(
        rolled["pending_restarts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry == "daemon")
    );

    // A stale expected-active fence refuses before applying anything.
    let fenced = with_fakes(
        &ctx,
        &fakes,
        &ctx.base,
        &[
            "config",
            "rollback",
            "--paseo-home",
            paseo_home.to_str().unwrap(),
            "--prompt-revision",
            "builtin",
            "--expected-prompt-active",
            "0000000000000000000000000000000000000000000000000000000000000000",
        ],
    )
    .output()
    .unwrap();
    assert_eq!(fenced.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&fenced.stderr).contains("does not match"),
        "stderr was: {}",
        String::from_utf8_lossy(&fenced.stderr)
    );

    // A rollback whose persisted prompt pointer does not read back as the target refuses success.
    let retry_plan = json_output(
        &with_fakes(
            &ctx,
            &fakes,
            &ctx.base,
            &[
                "config",
                "rollback",
                "--paseo-home",
                paseo_home.to_str().unwrap(),
                "--snapshot",
                &digest,
                "--prompt-revision",
                "builtin",
            ],
        )
        .output()
        .unwrap(),
    );
    let retry_digest = retry_plan["digest"].as_str().unwrap().to_owned();
    let mismatch = with_fakes(
        &ctx,
        &fakes,
        &ctx.base,
        &[
            "config",
            "rollback",
            "--paseo-home",
            paseo_home.to_str().unwrap(),
            "--snapshot",
            &digest,
            "--prompt-revision",
            "builtin",
            "--yes",
            &retry_digest,
        ],
    )
    .env("KONTOR_TEST_ROLLBACK_MISMATCH", "1")
    .output()
    .unwrap();
    assert_eq!(mismatch.status.code(), Some(1));
    let mismatch_json: Value = serde_json::from_slice(&mismatch.stdout).unwrap();
    assert_eq!(mismatch_json["components"]["prompts"]["ok"], false);
    assert!(
        mismatch_json["components"]["prompts"]["problem"]
            .as_str()
            .unwrap()
            .contains("readback")
    );
}
