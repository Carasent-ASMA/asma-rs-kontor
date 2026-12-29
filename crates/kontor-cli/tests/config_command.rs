//! `kontor config resolve`: the read-only JSON projection of the one resolver.

#[path = "config_selection_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use serde_json::Value;
use support::*;

fn json_output(output: &std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn record(ctx: &Ctx, value: serde_json::Value) -> std::path::PathBuf {
    let identity = value["project"]
        .as_str()
        .expect("record project identity")
        .to_owned();
    record_named(ctx, &identity, value)
}

fn record_named(ctx: &Ctx, name: &str, value: serde_json::Value) -> std::path::PathBuf {
    let dir = ctx.state.join("kontor/projects").join(name);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("source.json");
    fs::write(&path, value.to_string()).unwrap();
    set_mode(&path, 0o600);
    path
}

fn identity(folder: &Path) -> String {
    kontor_config::verify_project(folder).unwrap().identity
}

#[test]
fn resolve_reports_versioned_provenance_and_obeys_precedence() {
    let ctx = Ctx::new();
    let (_one_ws, one, _one_module) = workspace(&ctx, "one", "shared/one", None);
    let (_two_ws, two, _two_module) = workspace(&ctx, "two", "other/two", None);
    let one = one.canonicalize().unwrap();
    let two = two.canonicalize().unwrap();
    let registered = ctx.register("one", &one);
    let before = fs::read(&registered).unwrap();
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();

    let registered_json = json_output(&ctx.run(&outside, &["config", "resolve"]));
    assert_eq!(registered_json["schema_version"], 1);
    assert_eq!(registered_json["origin"], "registered");
    assert_eq!(registered_json["config_dir"], one.to_str().unwrap());
    assert_eq!(registered_json["project"]["key"], "EXM");
    assert_eq!(registered_json["project"]["identity"], identity(&one));
    assert_eq!(registered_json["registration"]["schema_version"], 1);
    assert_eq!(registered_json["registration"]["source"], "local");
    assert_eq!(
        registered_json["registration"]["record"],
        registered.to_str().unwrap()
    );

    let mut command = ctx.command(&outside, &["config", "resolve"]);
    command.env("KONTOR_CONFIG_DIR", "../two/config");
    let environment = json_output(&command.output().unwrap());
    assert_eq!(environment["origin"], "environment");
    assert_eq!(environment["config_dir"], two.to_str().unwrap());
    assert_eq!(environment["project"]["key"], "EXM");
    assert!(environment["registration"].is_null());
    assert_eq!(environment["project"]["identity"], identity(&two));

    let mut command = ctx.command(&outside, &["config", "resolve", "--config-dir"]);
    command.arg(&one).env("KONTOR_CONFIG_DIR", &two);
    let flag = json_output(&command.output().unwrap());
    assert_eq!(flag["origin"], "flag");
    assert_eq!(flag["config_dir"], one.to_str().unwrap());
    assert!(flag["registration"].is_null());
    assert_eq!(fs::read(&registered).unwrap(), before);
}

#[test]
fn resolve_refuses_bad_records_links_and_missing_folders_by_name() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "one", "shared/one", None);
    let config = config.canonicalize().unwrap();
    let identity = identity(&config);
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let valid = serde_json::json!({
        "schema_version": 1,
        "config_dir": config,
        "project": identity,
        "source": "local",
    });

    let cases = [
        (
            "future",
            serde_json::json!({
                "schema_version": 99,
                "config_dir": config,
                "project": identity,
                "source": "local",
            }),
            "unsupported schema_version",
        ),
        (
            "wrong-project",
            serde_json::json!({
                "schema_version": 1,
                "config_dir": config,
                "project": "0".repeat(64),
                "source": "local",
            }),
            "does not match the selected project",
        ),
        (
            "relative",
            serde_json::json!({
                "schema_version": 1,
                "config_dir": "relative/path",
                "project": identity,
                "source": "local",
            }),
            "absolute folder",
        ),
    ];
    for (name, body, expected) in cases {
        let path = record(&ctx, body);
        let output = ctx.run(&outside, &["config", "resolve"]);
        assert_eq!(output.status.code(), Some(2), "{name}");
        assert!(output.stdout.is_empty(), "{name}");
        let error = text(&output.stderr);
        assert_eq!(error.lines().count(), 1, "{name}: {error}");
        assert!(error.contains(expected), "{name}: {error}");
        assert!(!error.contains("example-org"), "{name}: {error}");
        fs::remove_file(path).unwrap();
    }

    let alias = ctx.base.join("alias");
    symlink(&config, &alias).unwrap();
    let path = record(
        &ctx,
        serde_json::json!({
            "schema_version": 1,
            "config_dir": alias,
            "project": identity,
            "source": "local",
        }),
    );
    let output = ctx.run(&outside, &["config", "resolve"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("is a link"));
    fs::remove_file(path).unwrap();

    let intermediate = ctx.base.join("parent/one/config");
    fs::create_dir_all(ctx.base.join("parent")).unwrap();
    symlink(config.parent().unwrap(), ctx.base.join("parent/one")).unwrap();
    let path = record(
        &ctx,
        serde_json::json!({
            "schema_version": 1,
            "config_dir": intermediate,
            "project": identity,
            "source": "local",
        }),
    );
    let output = ctx.run(&outside, &["config", "resolve"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("does not match its recorded path"));
    fs::remove_file(path).unwrap();

    let gone = ctx.base.join("missing-volume/config");
    let path = record(
        &ctx,
        serde_json::json!({
            "schema_version": 1,
            "config_dir": gone,
            "project": identity,
            "source": "local",
        }),
    );
    let output = ctx.run(&outside, &["config", "resolve"]);
    assert_eq!(output.status.code(), Some(2));
    let error = text(&output.stderr);
    assert!(
        error.contains("registered project config folder is missing"),
        "{error}"
    );
    assert!(error.contains(gone.to_str().unwrap()), "{error}");
    fs::remove_file(path).unwrap();

    let path = record(
        &ctx,
        serde_json::json!({
            "schema_version": 1,
            "config_dir": config,
            "project": identity,
            "source": "local",
        }),
    );
    fs::write(&path, "SECRET_BODY {").unwrap();
    set_mode(&path, 0o600);
    let output = ctx.run(&outside, &["config", "resolve"]);
    assert_eq!(output.status.code(), Some(2));
    let error = text(&output.stderr);
    assert!(error.contains("unreadable"), "{error}");
    assert!(!error.contains("SECRET_BODY"), "{error}");
    fs::write(&path, valid.to_string()).unwrap();
    set_mode(&path, 0o600);
    assert!(ctx.run(&outside, &["config", "resolve"]).status.success());

    let misplaced = record_named(
        &ctx,
        &"f".repeat(64),
        serde_json::json!({
            "schema_version": 1,
            "config_dir": config,
            "project": identity,
            "source": "local",
        }),
    );
    let output = ctx.run(&outside, &["config", "resolve"]);
    assert_eq!(output.status.code(), Some(2));
    let error = text(&output.stderr);
    assert!(error.contains("project identity"), "{error}");
    fs::remove_file(misplaced).unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn resolve_never_uses_cwd_or_the_old_asma_pointer_and_skips_the_login_file() {
    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "one", "shared/one", None);
    let config = config.canonicalize().unwrap();
    let local = ctx.base.join("local-config");
    fs::create_dir_all(local.join("orchestration")).unwrap();
    fs::write(
        local.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject:\n  key: EXM\n  resource_roots:\n    project: example-org/example\n",
    )
    .unwrap();
    let pointer = ctx.home.join(".config/asma/kontor-config-dir");
    fs::create_dir_all(pointer.parent().unwrap()).unwrap();
    fs::write(&pointer, format!("{}\n", local.display())).unwrap();
    let output = ctx.run(&local, &["config", "resolve"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("kontor fleet bind"));

    let entry = config.join("orchestration/orchestration.yml");
    let mut text = fs::read_to_string(&entry).unwrap();
    text.push_str("  cli:\n    env_file: tools/missing.env\n");
    fs::write(&entry, text).unwrap();
    ctx.register("one", &config);
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let output = ctx.run(&outside, &["config", "resolve"]);
    let document = json_output(&output);
    assert_eq!(document["config_dir"], config.to_str().unwrap());
    assert_eq!(document["origin"], "registered");
}

#[test]
fn resolve_refuses_an_explicit_folder_without_verified_identity() {
    let ctx = Ctx::new();
    let folder = ctx.base.join("bad-config");
    fs::create_dir_all(folder.join("orchestration")).unwrap();
    fs::write(
        folder.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject: SECRET_VALUE\n",
    )
    .unwrap();
    let output = ctx.run(
        &ctx.base,
        &[
            "config",
            "resolve",
            "--config-dir",
            folder.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = text(&output.stderr);
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(error.contains("orchestration.yml"), "{error}");
    assert!(!error.contains("SECRET_VALUE"), "{error}");

    let mut command = ctx.command(&folder, &["config", "resolve"]);
    command.arg("--config-dir").arg(".");
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("orchestration.yml"));
}
