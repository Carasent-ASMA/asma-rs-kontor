//! The one config-folder rule, workspace selection and record security.

#[path = "config_selection_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use support::*;

#[test]
fn no_registered_folder_is_one_line_naming_bind_and_shell_init_stays_safe() {
    let ctx = Ctx::new();
    let (ws, _config, _module) = workspace(&ctx, "one", "shared/one", None);
    let output = ctx.run(&ws, &["git", "status", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = text(&output.stderr);
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(error.contains("kontor fleet bind"), "{error}");
    for shell in ["zsh", "fish"] {
        let output = ctx.run(&ws, &["shell-init", "--shell", shell]);
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let code = text(&output.stdout);
        assert!(code.contains("KONTOR_COMPLETE"));
        assert!(!code.contains("kontor-shell-init-alias"));
    }
}

#[test]
fn one_registered_folder_serves_inside_and_outside_the_workspace() {
    let ctx = Ctx::new();
    let (ws, config, module) = workspace(&ctx, "one", "shared/one", None);
    ctx.register("project-one", &config);
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    for cwd in [&ws, &module, &outside] {
        let output = ctx.run(cwd, &["git", "status", "--json", "--all"]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}: {}",
            cwd.display(),
            text(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        assert!(
            text(&output.stdout).contains("shared/one"),
            "{}",
            text(&output.stdout)
        );
    }
    let output = ctx.run(&outside, &["jira", "search", "-q", "EXM-1"]);
    assert!(!text(&output.stderr).contains("no registered project config folder"));
}

#[test]
fn several_registered_folders_use_the_deepest_workspace_or_refuse_with_choices() {
    let ctx = Ctx::new();
    let (ws_one, config_one, _module_one) = workspace(&ctx, "one", "shared/one", None);
    let (ws_two, config_two, _module_two) = workspace(&ctx, "two", "other/two", None);
    ctx.register("one", &config_one);
    ctx.register("two", &config_two);
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();

    let refused = ctx.run(&outside, &["git", "status", "--json"]);
    assert_eq!(refused.status.code(), Some(2));
    let error = text(&refused.stderr);
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(
        error.contains(&config_one.canonicalize().unwrap().display().to_string()),
        "{error}"
    );
    assert!(
        error.contains(&config_two.canonicalize().unwrap().display().to_string()),
        "{error}"
    );

    let first = ctx.run(&ws_one, &["git", "status", "--json", "--all"]);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first.stderr));
    let first_text = text(&first.stdout);
    assert!(
        first_text.contains("shared/one") && !first_text.contains("other/two"),
        "{first_text}"
    );

    let second = ctx.run(&ws_two, &["git", "status", "--json", "--all"]);
    assert_eq!(second.status.code(), Some(0), "{}", text(&second.stderr));
    let second_text = text(&second.stdout);
    assert!(
        second_text.contains("other/two") && !second_text.contains("shared/one"),
        "{second_text}"
    );

    let nested = ws_one.join("nested-other");
    fs::create_dir_all(&nested).unwrap();
    init_repo(&nested, Some("/config/\n"));
    fs::write(
        nested.join("other.yml"),
        "version: 1\ndefaults:\n  branch: master\nmodules:\n  - path: deep/three\n    url: git@example.invalid:example/three.git\n",
    )
    .unwrap();
    git(&nested, &["add", "other.yml"]);
    git(&nested, &["commit", "-qm", "nested catalog"]);
    let nested_config = nested.join("config");
    write_workspace_config_with_catalog(&nested_config, None, "other.yml");
    ctx.register("nested", &nested_config);
    let deep_output = ctx.run(&nested, &["git", "status", "--json", "--all"]);
    assert_eq!(
        deep_output.status.code(),
        Some(0),
        "{}",
        text(&deep_output.stderr)
    );
    let deep = text(&deep_output.stdout);
    assert!(
        deep.contains("deep/three") && !deep.contains("shared/one"),
        "{deep}"
    );
}

#[test]
fn record_integrity_problems_are_refused_without_leaking_settings() {
    let cases = [
        "unreadable",
        "writable",
        "linked",
        "broken",
        "broken-link",
        "no-folder",
        "missing-folder",
        "tracked",
    ];
    for case in cases {
        let ctx = Ctx::new();
        let (ws, config, _module) = workspace(&ctx, "one", "shared/one", None);
        let record = ctx.register("project-one", &config);
        match case {
            "unreadable" => set_mode(&record, 0o000),
            "writable" => set_mode(&record, 0o666),
            "linked" => {
                let target = ctx.base.join("outside-record.json");
                fs::rename(&record, &target).unwrap();
                symlink(&target, &record).unwrap();
            }
            "broken" => fs::write(&record, "SECRET_RECORD_BODY {").unwrap(),
            "broken-link" => {
                fs::remove_file(&record).unwrap();
                symlink(ctx.base.join("gone-record.json"), &record).unwrap();
            }
            "no-folder" => fs::write(
                &record,
                serde_json::json!({
                    "schema_version": 1,
                    "config_dir": "relative/path",
                    "project": kontor_config::verify_project(&config).unwrap().identity,
                    "source": "local",
                })
                .to_string(),
            )
            .unwrap(),
            "missing-folder" => fs::write(
                &record,
                serde_json::json!({
                    "schema_version": 1,
                    "config_dir": ctx.base.join("gone").to_str().unwrap(),
                    "project": kontor_config::verify_project(&config).unwrap().identity,
                    "source": "local",
                })
                .to_string(),
            )
            .unwrap(),
            "tracked" => fs::write(
                &record,
                serde_json::json!({
                    "schema_version": 1,
                    "config_dir": config.canonicalize().unwrap().to_str().unwrap(),
                    "project": kontor_config::verify_project(&config).unwrap().identity,
                    "source": "tracked",
                })
                .to_string(),
            )
            .unwrap(),
            _ => unreachable!(),
        }
        let output = ctx.run(&ws, &["git", "status", "--json"]);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{case}: {}",
            text(&output.stderr)
        );
        assert!(output.stdout.is_empty(), "{case}");
        let error = text(&output.stderr);
        assert_eq!(error.lines().count(), 1, "{case}: {error}");
        assert!(!error.contains("SECRET_RECORD_BODY"), "{case}: {error}");
        match case {
            "unreadable" => assert!(error.contains("cannot be read"), "{error}"),
            "writable" => assert!(error.contains("writable"), "{error}"),
            "linked" | "broken-link" => {
                assert!(error.contains("not a regular file"), "{error}");
            }
            "broken" => assert!(error.contains("unreadable"), "{error}"),
            "no-folder" => assert!(error.contains("absolute"), "{error}"),
            "missing-folder" => assert!(
                error.contains("registered project config folder is missing"),
                "{error}"
            ),
            "tracked" => assert!(error.contains("kontor fleet bind"), "{error}"),
            _ => unreachable!(),
        }
        if case == "unreadable" || case == "writable" {
            set_mode(&record, 0o600);
        }
    }
    let ctx = Ctx::new();
    let (ws, config, _module) = workspace(&ctx, "one", "shared/one", None);
    let bad = ctx.base.join("bad-config");
    fs::create_dir_all(bad.join("orchestration")).unwrap();
    fs::write(
        bad.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject: SECRET_YAML_VALUE\n",
    )
    .unwrap();
    ctx.register("good", &config);
    let output = ctx.run(
        &ws,
        &[
            "git",
            "status",
            "--json",
            "--config-dir",
            bad.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    let error = text(&output.stderr);
    assert!(error.contains("orchestration.yml"), "{error}");
    assert!(!error.contains("SECRET_YAML_VALUE"), "{error}");
}

#[test]
fn flag_and_variable_win_over_the_registered_folder() {
    let ctx = Ctx::new();
    let (ws_one, config_one, _module_one) = workspace(&ctx, "one", "shared/one", None);
    let (_ws_two, config_two, _module_two) = workspace(&ctx, "two", "other/two", None);
    ctx.register("one", &config_one);
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();

    let mut command = ctx.command(&ws_one, &["git", "status", "--json", "--all"]);
    command.arg("--config-dir").arg(&config_two);
    let order = command.output().unwrap();
    assert_eq!(order.status.code(), Some(0), "{}", text(&order.stderr));
    assert!(
        text(&order.stdout).contains("shared/one"),
        "current-folder workspace must win: {}",
        text(&order.stdout)
    );

    let mut command = ctx.command(&outside, &["git", "status", "--json", "--all"]);
    command.arg("--config-dir").arg(&config_two);
    let flag = command.output().unwrap();
    assert_eq!(flag.status.code(), Some(0), "{}", text(&flag.stderr));
    assert!(
        text(&flag.stdout).contains("other/two"),
        "{}",
        text(&flag.stdout)
    );

    let mut command = ctx.command(&outside, &["git", "status", "--json", "--all"]);
    command.env("KONTOR_CONFIG_DIR", &config_two);
    let env = command.output().unwrap();
    assert_eq!(env.status.code(), Some(0), "{}", text(&env.stderr));
    assert!(
        text(&env.stdout).contains("other/two"),
        "{}",
        text(&env.stdout)
    );

    let mut command = ctx.command(&outside, &["git", "status", "--json", "--all"]);
    command
        .env("KONTOR_CONFIG_DIR", &config_two)
        .arg("--config-dir")
        .arg(&config_one);
    let both = command.output().unwrap();
    assert_eq!(both.status.code(), Some(0), "{}", text(&both.stderr));
    assert!(
        text(&both.stdout).contains("shared/one"),
        "{}",
        text(&both.stdout)
    );
}

#[test]
fn reading_works_from_settings_fallback_but_changing_needs_repo_or_workspace_command() {
    let ctx = Ctx::new();
    let (_ws, config, module) = workspace(&ctx, "one", "shared/one", None);
    ctx.register("one", &config);
    let foreign = ctx.base.join("foreign");
    init_repo(&foreign, None);

    let read = ctx.run(&foreign, &["git", "status", "--json", "--all"]);
    assert_eq!(read.status.code(), Some(0), "{}", text(&read.stderr));
    assert!(
        text(&read.stdout).contains("shared/one"),
        "{}",
        text(&read.stdout)
    );

    fs::write(module.join("tracked.txt"), "changed\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    let before = git_stdout(&module, &["rev-parse", "HEAD"]);
    let refused = ctx.run(&foreign, &["git", "commit", "-m", "EXM-1 Test commit"]);
    assert_eq!(refused.status.code(), Some(2), "{}", text(&refused.stderr));
    let error = text(&refused.stderr);
    assert!(error.contains("--repo or a scope"), "{error}");
    assert_eq!(before, git_stdout(&module, &["rev-parse", "HEAD"]));

    let allowed = ctx.run(
        &foreign,
        &[
            "git",
            "--repo",
            "shared/one",
            "commit",
            "-m",
            "EXM-1 Test commit",
        ],
    );
    assert_eq!(
        allowed.status.code(),
        Some(0),
        "{}{}",
        text(&allowed.stdout),
        text(&allowed.stderr)
    );
    assert_ne!(before, git_stdout(&module, &["rev-parse", "HEAD"]));

    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let sync = ctx.run(&outside, &["sync", "--dry-run"]);
    assert_eq!(
        sync.status.code(),
        Some(0),
        "{}{}",
        text(&sync.stdout),
        text(&sync.stderr)
    );
    assert!(!text(&sync.stderr).contains("--repo or a scope"));
}

fn completion_candidates(ctx: &Ctx, cwd: &Path, shell: &str, words: &[&str]) -> String {
    let mut command = ctx.command(cwd, &[]);
    command.env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
        command.env("_CLAP_IFS", "\n");
    }
    command.arg("--").args(words);
    let output = command.output().unwrap();
    assert!(output.status.success(), "{shell}: {}", text(&output.stderr));
    assert!(
        output.stderr.is_empty(),
        "{shell}: {}",
        text(&output.stderr)
    );
    text(&output.stdout)
}

#[test]
fn completion_uses_the_rule_and_is_silent_when_nothing_is_chosen() {
    let empty = Ctx::new();
    let (ws, _config, _module) = workspace(&empty, "one", "shared/one", None);
    for shell in ["zsh", "fish"] {
        let output = completion_candidates(&empty, &ws, shell, &["kontor", "git", "--repo", ""]);
        assert!(output.is_empty(), "{shell}: {output}");
    }

    let ctx = Ctx::new();
    let (_ws, config, _module) = workspace(&ctx, "one", "shared/one", Some("demo"));
    ctx.register("one", &config);
    let outside = ctx.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    for shell in ["zsh", "fish"] {
        let output = completion_candidates(&ctx, &outside, shell, &["kontor", "git", "--repo", ""]);
        assert!(output.contains("shared/one"), "{shell}: {output}");
    }

    let several = Ctx::new();
    let (_a, config_a, _ma) = workspace(&several, "a", "shared/one", None);
    let (_b, config_b, _mb) = workspace(&several, "b", "other/two", None);
    several.register("a", &config_a);
    several.register("b", &config_b);
    let outside = several.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    for shell in ["zsh", "fish"] {
        let output =
            completion_candidates(&several, &outside, shell, &["kontor", "git", "--repo", ""]);
        assert!(output.is_empty(), "{shell}: {output}");
    }
}
