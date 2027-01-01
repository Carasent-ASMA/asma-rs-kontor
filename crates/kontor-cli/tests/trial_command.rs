//! `kontor config trial run`: isolated homes, config copy, ports, cleanup and refusals.

#[path = "config_selection_support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use serde_json::Value;
use support::*;

fn private_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    fn walk(root: &Path, folder: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let mut paths: Vec<PathBuf> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    walk(root, root, &mut out);
    out
}

fn source_config(ctx: &Ctx) -> PathBuf {
    let source = ctx.base.join("source-config");
    fs::create_dir_all(source.join("orchestration")).unwrap();
    fs::write(
        source.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject:\n  key: EXM\n  resource_roots:\n    modules: example-org/ws\n",
    )
    .unwrap();
    fs::write(source.join("settings.yml"), "value: original\n").unwrap();
    source
}

#[test]
fn trial_run_isolates_environment_and_config_copy_and_cleans_up_on_failure() {
    let ctx = Ctx::new();
    let source = source_config(&ctx);
    let before = tree(&source);
    let root = ctx.base.join("trial-root");
    private_dir(&root);
    let args = [
        "config",
        "trial",
        "run",
        "--root",
        root.to_str().unwrap(),
        "--config-dir",
        source.to_str().unwrap(),
        "--keep",
        "--",
        "/bin/sh",
        "-c",
        r#"printf '%s\n' "$HOME" "$XDG_STATE_HOME" "$XDG_CONFIG_HOME" "$PASEO_HOME" "$TMPDIR" "$KONTOR_CONFIG_DIR" "$KONTOR_TRIAL_PORT" "$KONTOR_TRIAL_ROOT"; if [ -n "${KONTOR_AUTH:-}" ] || [ -n "${KONTOR_PLUGIN_STATE_ROOT:-}" ]; then printf 'LEAK\n'; fi; cat "$KONTOR_CONFIG_DIR/settings.yml""#,
    ];
    let output = ctx
        .command(&ctx.base, &args)
        .env("KONTOR_AUTH", "live-credential-that-must-not-leak")
        .env(
            "KONTOR_PLUGIN_STATE_ROOT",
            ctx.state.join("live-plugin-state"),
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 9);
    let canonical_root = root.canonicalize().unwrap();
    for line in &lines[0..6] {
        assert!(
            Path::new(line).starts_with(&canonical_root),
            "{line} should be inside {}",
            canonical_root.display()
        );
    }
    assert_eq!(lines[7], canonical_root.to_str().unwrap());
    assert_eq!(lines[8], "value: original");
    assert!(!stdout.contains("LEAK"));
    assert_eq!(lines[0], canonical_root.join("home").to_str().unwrap());
    assert!(root.join("home").is_dir());
    assert!(root.join("paseo").is_dir());
    assert_ne!(lines[6], "7717");
    // The source folder is untouched while the private copy is editable.
    assert_eq!(tree(&source), before);
    fs::write(root.join("config/settings.yml"), "value: edited\n").unwrap();
    assert_eq!(tree(&source), before);

    // Failed command exit code is preserved and the root is removed without --keep.
    let failure_root = ctx.base.join("failure-root");
    private_dir(&failure_root);
    let failed = ctx
        .command(
            &ctx.base,
            &[
                "config",
                "trial",
                "run",
                "--root",
                failure_root.to_str().unwrap(),
                "--",
                "/bin/sh",
                "-c",
                "exit 7",
            ],
        )
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(7));
    assert!(!failure_root.exists());

    // Without --root a fresh private temporary root is selected and removed.
    let ephemeral = ctx
        .command(
            &ctx.base,
            &[
                "config",
                "trial",
                "run",
                "--",
                "/bin/sh",
                "-c",
                r#"printf '%s\n%s\n' "$HOME" "$KONTOR_TRIAL_PORT""#,
            ],
        )
        .output()
        .unwrap();
    assert!(ephemeral.status.success());
    let lines: Vec<&str> = std::str::from_utf8(&ephemeral.stdout)
        .unwrap()
        .lines()
        .collect();
    let home = PathBuf::from(lines[0]);
    assert!(!home.exists());
    assert_ne!(lines[1], "7717");
}

#[test]
fn concurrent_trials_use_separate_roots_and_ports() {
    let ctx = Ctx::new();
    let source = source_config(&ctx);
    let ctx = std::sync::Arc::new(ctx);
    let source = std::sync::Arc::new(source);
    let mut handles = Vec::new();
    for index in 0..2 {
        let ctx = ctx.clone();
        let source = source.clone();
        handles.push(std::thread::spawn(move || {
            let root = ctx.base.join(format!("concurrent-{index}"));
            private_dir(&root);
            let output = ctx
                .command(
                    &ctx.base,
                    &[
                        "config",
                        "trial",
                        "run",
                        "--root",
                        root.to_str().unwrap(),
                        "--config-dir",
                        source.to_str().unwrap(),
                        "--keep",
                        "--",
                        "/bin/sh",
                        "-c",
                        r#"printf '%s\n%s\n' "$HOME" "$KONTOR_TRIAL_PORT""#,
                    ],
                )
                .output()
                .unwrap();
            assert!(output.status.success());
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            let lines: Vec<&str> = text.lines().collect();
            (lines[0].to_owned(), lines[1].to_owned())
        }));
    }
    let results: Vec<(String, String)> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_ne!(results[0].0, results[1].0);
    assert_ne!(results[0].1, results[1].1);
    assert_ne!(results[0].1, "7717");
    assert_ne!(results[1].1, "7717");
    // Each trial saw its own private config copy.
    for index in 0..2 {
        let root = ctx.base.join(format!("concurrent-{index}"));
        assert!(root.join("config/settings.yml").is_file());
    }
}

#[test]
fn trial_refuses_unsafe_aliases_ports_and_live_paths_before_effects() {
    let ctx = Ctx::new();
    let source = source_config(&ctx);
    let live_before = tree(&source);
    let live_state_before = tree(&ctx.state);

    // Symlinked root, non-empty root, group-writable root.
    let real = ctx.base.join("real-root");
    private_dir(&real);
    let link = ctx.base.join("linked-root");
    symlink(&real, &link).unwrap();
    for root in [&link] {
        let output = ctx
            .command(
                &ctx.base,
                &[
                    "config",
                    "trial",
                    "run",
                    "--root",
                    root.to_str().unwrap(),
                    "--",
                    "/bin/true",
                ],
            )
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("--root")
                || error.contains("symlink")
                || error.contains("real directory")
        );
    }
    let non_empty = ctx.base.join("non-empty");
    private_dir(&non_empty);
    fs::write(non_empty.join("file"), "x").unwrap();
    let output = ctx
        .command(
            &ctx.base,
            &[
                "config",
                "trial",
                "run",
                "--root",
                non_empty.to_str().unwrap(),
                "--",
                "/bin/true",
            ],
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("empty"));

    let writable = ctx.base.join("writable-root");
    private_dir(&writable);
    fs::set_permissions(&writable, fs::Permissions::from_mode(0o777)).unwrap();
    let refused_root = ctx.base.join("refused-root");
    private_dir(&refused_root);
    for port in ["0", "7717"] {
        let output = ctx
            .command(
                &ctx.base,
                &[
                    "config",
                    "trial",
                    "run",
                    "--root",
                    refused_root.to_str().unwrap(),
                    "--port",
                    port,
                    "--",
                    "/bin/true",
                ],
            )
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("port"));
        // Refusal happened before creating the trial layout.
        assert_eq!(fs::read_dir(&refused_root).unwrap().count(), 0);
    }
    let output = ctx
        .command(
            &ctx.base,
            &[
                "config",
                "trial",
                "run",
                "--root",
                writable.to_str().unwrap(),
                "--",
                "/bin/true",
            ],
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));

    // Child guard refuses a live --state-root and a live config folder.
    let child_root = ctx.base.join("child-root");
    private_dir(&child_root);
    private_dir(&child_root.join("home"));
    let live_state = ctx.state.join("realm");
    private_dir(&live_state);
    let mut child = ctx.command(
        &ctx.base,
        &["--state-root", live_state.to_str().unwrap(), "realm-get"],
    );
    child
        .env("KONTOR_TRIAL_ROOT", &child_root)
        .env("HOME", child_root.join("home"))
        .env("TMPDIR", child_root.join("tmp"))
        .env("XDG_CONFIG_HOME", child_root.join("xdg/config"))
        .env("XDG_STATE_HOME", child_root.join("xdg/state"))
        .env("XDG_DATA_HOME", child_root.join("xdg/data"))
        .env("XDG_CACHE_HOME", child_root.join("xdg/cache"))
        .env("PASEO_HOME", child_root.join("paseo"))
        .env("KONTOR_TRIAL_PORT", "8123");
    let output = child.output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("KONTOR_TRIAL_ROOT"));

    let mut resolve = ctx.command(
        &ctx.base,
        &[
            "config",
            "resolve",
            "--config-dir",
            source.to_str().unwrap(),
        ],
    );
    resolve
        .env("KONTOR_TRIAL_ROOT", &child_root)
        .env("HOME", child_root.join("home"))
        .env("TMPDIR", child_root.join("tmp"))
        .env("XDG_CONFIG_HOME", child_root.join("xdg/config"))
        .env("XDG_STATE_HOME", child_root.join("xdg/state"))
        .env("XDG_DATA_HOME", child_root.join("xdg/data"))
        .env("XDG_CACHE_HOME", child_root.join("xdg/cache"))
        .env("PASEO_HOME", child_root.join("paseo"))
        .env("KONTOR_TRIAL_PORT", "8123");
    let output = resolve.output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("KONTOR_TRIAL_ROOT"));

    // Nested config paths (Paseo home, diff target) and nested trials are refused.
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let child_config = child_root.join("config");
    fs::create_dir_all(&child_config).unwrap();
    for (args, expected) in [
        (
            vec![
                "config".to_owned(),
                "status".to_owned(),
                "--paseo-home".to_owned(),
                outside.to_string_lossy().into_owned(),
            ],
            "--paseo-home",
        ),
        (
            vec![
                "config".to_owned(),
                "diff".to_owned(),
                "--config-dir".to_owned(),
                child_config.to_string_lossy().into_owned(),
                "--against".to_owned(),
                outside.to_string_lossy().into_owned(),
            ],
            "--against",
        ),
        (
            vec![
                "config".to_owned(),
                "trial".to_owned(),
                "run".to_owned(),
                "--root".to_owned(),
                child_root.join("nested").to_string_lossy().into_owned(),
                "--".to_owned(),
                "/bin/true".to_owned(),
            ],
            "nested",
        ),
    ] {
        let references: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut command = ctx.command(&ctx.base, &references);
        command
            .env("KONTOR_TRIAL_ROOT", &child_root)
            .env("HOME", child_root.join("home"))
            .env("TMPDIR", child_root.join("tmp"))
            .env("XDG_CONFIG_HOME", child_root.join("xdg/config"))
            .env("XDG_STATE_HOME", child_root.join("xdg/state"))
            .env("XDG_DATA_HOME", child_root.join("xdg/data"))
            .env("XDG_CACHE_HOME", child_root.join("xdg/cache"))
            .env("PASEO_HOME", child_root.join("paseo"))
            .env("KONTOR_TRIAL_PORT", "8123");
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{expected}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{expected}: {error}");
    }

    // A state root that aliases the live state location is refused.
    fs::set_permissions(&ctx.state, fs::Permissions::from_mode(0o700)).unwrap();
    let mut alias = ctx.command(&ctx.base, &["config", "resolve"]);
    alias
        .env("KONTOR_TRIAL_ROOT", &ctx.state)
        .env("KONTOR_TRIAL_PORT", "8123");
    let output = alias.output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("live") || error.contains("alias"));

    // Nothing in the live configuration or state changed.
    assert_eq!(tree(&source), live_before);
    assert_eq!(tree(&ctx.state), live_state_before);
}

#[test]
fn trial_child_resolves_the_private_config_copy() {
    let ctx = Ctx::new();
    let source = source_config(&ctx);
    let root = ctx.base.join("resolve-root");
    private_dir(&root);
    let args = [
        "config",
        "trial",
        "run",
        "--config-dir",
        source.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--keep",
        "--",
        binary(),
        "config",
        "resolve",
    ];
    let output = ctx.command(&ctx.base, &args).output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["origin"], "environment");
    let resolved = PathBuf::from(value["config_dir"].as_str().unwrap());
    assert!(resolved.starts_with(root.canonicalize().unwrap()));
    assert!(resolved.join("settings.yml").is_file());
    // The source keeps its exact bytes.
    assert_eq!(
        fs::read_to_string(source.join("settings.yml")).unwrap(),
        "value: original\n"
    );
}
