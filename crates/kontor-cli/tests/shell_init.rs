//! Local shell setup, completion parity and real shell completion checks.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kontor_mcp::{ArgType, CallerTier, REGISTRY};
use tempfile::TempDir;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

fn command() -> Command {
    let mut cmd = Command::new(binary());
    cmd.env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .env(
            "XDG_STATE_HOME",
            std::env::temp_dir().join(format!(
                "kontor-cli-shell-init-state-{}",
                std::process::id()
            )),
        );
    cmd
}

fn tier_values() -> Vec<String> {
    CallerTier::ALL
        .iter()
        .map(|tier| tier.as_str().to_owned())
        .collect()
}

fn first_bool_option() -> (String, String) {
    for tool in REGISTRY {
        for argument in tool.args {
            if matches!(argument.ty, ArgType::Bool) {
                return (tool_command(tool.name), flag_name(argument.name));
            }
        }
    }
    panic!("the registry declares a boolean argument")
}

fn write_executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn path_with_first(directory: &Path) -> OsString {
    let mut paths = vec![directory.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    paths.push(PathBuf::from("/usr/bin"));
    paths.push(PathBuf::from("/bin"));
    std::env::join_paths(paths).unwrap()
}

fn assert_zsh_checks_use_braces(code: &str) {
    for unbraced in [
        "$+functions[",
        "$+aliases[",
        "$+galiases[",
        "$+builtins[",
        "$+reswords[",
        "$compstate[",
        "$functions[",
        "$aliases[",
        "$galiases[",
        "$builtins[",
        "$words[",
    ] {
        assert!(
            !code.contains(unbraced),
            "unbraced zsh parameter {unbraced} in generated code: {code}"
        );
    }
}

fn config_with_cli(cli: &str) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("orchestration");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("orchestration.yml"),
        format!("schema_version: 1\nproject:\n  key: EXM\n  cli:\n{cli}"),
    )
    .unwrap();
    root
}

fn config_yaml(alias: Option<&str>, extra: Option<(&str, &str)>) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("orchestration");
    fs::create_dir_all(&folder).unwrap();
    let mut cli = serde_json::Map::new();
    cli.insert("command".into(), "example".into());
    cli.insert("verbs".into(), serde_json::json!(["git"]));
    if let Some(alias) = alias {
        cli.insert("alias".into(), alias.into());
    }
    if let Some((key, value)) = extra {
        cli.insert(key.into(), value.into());
    }
    let mut project = serde_json::Map::new();
    project.insert("key".into(), "EXM".into());
    project.insert("cli".into(), serde_json::Value::Object(cli));
    let document = serde_json::json!({
        "schema_version": 1,
        "project": serde_json::Value::Object(project),
    });
    fs::write(
        folder.join("orchestration.yml"),
        serde_yaml_ng::to_string(&document).unwrap(),
    )
    .unwrap();
    root
}

fn shell_init(shell: &str, flag: Option<&Path>, env: Option<&Path>) -> Output {
    let mut cmd = command();
    cmd.args(["shell-init", "--shell", shell]);
    if let Some(path) = flag {
        cmd.arg("--config-dir").arg(path);
    }
    if let Some(path) = env {
        cmd.env("KONTOR_CONFIG_DIR", path);
    }
    cmd.output().unwrap()
}

fn run_completion(mut cmd: Command, shell: &str, words: &[&str]) -> Vec<String> {
    cmd.env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        cmd.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
        cmd.env("_CLAP_IFS", "\n");
    }
    cmd.arg("--").args(words);
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{shell} completion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            if shell == "zsh" {
                line.split_once(':')
                    .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
            } else {
                line.split_once('\t')
                    .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
            }
        })
        .collect()
}

fn complete(shell: &str, words: &[&str]) -> Vec<String> {
    run_completion(command(), shell, words)
}

fn tool_command(name: &str) -> String {
    name.strip_prefix("kontor_")
        .unwrap_or(name)
        .replace('_', "-")
}

fn flag_name(name: &str) -> String {
    name.replace('_', "-")
}

#[test]
fn shell_init_prints_plain_code_and_refuses_bad_setup_without_stdout() {
    for shell in ["zsh", "fish"] {
        let output = shell_init(shell, None, None);
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let code = String::from_utf8(output.stdout).unwrap();
        assert!(!code.contains("\"tool\""));
        assert!(!code.contains("already defined"));
        if shell == "zsh" {
            assert!(code.starts_with("if ! (( ${+functions[compdef]} )); then\n"));
            assert!(code.contains("autoload -Uz compinit && compinit -i"));
            assert!(code.contains("KONTOR_COMPLETE=\"zsh\""));
            assert!(code.contains("_clap_dynamic_completer_kontor"));
            assert!(code.contains("compdef _kontor_complete kontor"));
            assert!(code.contains("if (( ! ${compstate[nmatches]} )); then"));
            assert!(code.contains("if [[ ${words[CURRENT]} == --*=* ]]; then"));
            assert!(code.contains("compset -P 1 '*='"));
            assert_zsh_checks_use_braces(&code);
        } else {
            assert!(code.contains("KONTOR_COMPLETE=fish"));
            assert!(code.contains("__kontor_complete"));
            assert!(code.contains("__fish_complete_path"));
            assert!(code.contains(
                "complete --keep-order --exclusive --command kontor --arguments \"(__kontor_complete)\""
            ));
        }
        assert!(code.contains(binary()));
    }

    // No alias key: no alias code, still valid completion.
    let plain = config_yaml(None, None);
    for shell in ["zsh", "fish"] {
        let output = shell_init(shell, Some(plain.path()), None);
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("already defined"));
    }

    // A valid alias emits the guarded function and completion in both shells.
    let valid = config_yaml(Some("example-cli"), None);
    for shell in ["zsh", "fish"] {
        let output = shell_init(shell, Some(valid.path()), None);
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let code = String::from_utf8(output.stdout).unwrap();
        assert!(code.contains("example-cli"));
        assert!(code.contains("already defined"));
        assert!(code.contains(": kontor-shell-init-alias"));
        if shell == "zsh" {
            assert!(code.contains("if [[ -o interactive ]]; then"));
            assert!(code.contains("${+aliases[example-cli]}"));
            assert!(code.contains("${+galiases[example-cli]}"));
            assert!(code.contains("${+builtins[example-cli]}"));
            assert!(code.contains("${+reswords[(r)example-cli]}"));
            assert!(code.contains("${+functions[example-cli]}"));
            assert!(code.contains("${functions[example-cli]}"));
            assert!(code.contains("compdef _kontor_complete example-cli"));
            assert!(code.contains("command kontor \"$@\""));
            assert_zsh_checks_use_braces(&code);
        } else {
            assert!(code.contains("if status is-interactive"));
            assert!(code.contains("builtin --query example-cli"));
            assert!(code.contains(
                "complete --keep-order --exclusive --command example-cli --arguments \"(__kontor_complete)\""
            ));
            assert!(code.contains("command kontor $argv"));
        }
    }

    // Flag selection wins over an unusable environment selection.
    let flag = config_yaml(Some("flag-alias"), None);
    let output = shell_init(
        "zsh",
        Some(flag.path()),
        Some(Path::new("/definitely/not/a/config/folder")),
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("flag-alias"));

    // Environment selection works without the flag, including relative paths.
    let relative = config_yaml(Some("env-alias"), None);
    let mut cmd = command();
    cmd.current_dir(relative.path()).args([
        "shell-init",
        "--shell",
        "fish",
        "--config-dir",
        "orchestration/..",
    ]);
    let output = cmd.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("env-alias"));

    let mut cmd = command();
    cmd.env("KONTOR_CONFIG_DIR", relative.path())
        .args(["shell-init", "--shell", "fish"]);
    let output = cmd.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).contains("env-alias"));

    // Refused aliases and malformed selections emit no shell code.
    let refused_aliases = [
        "kontor",
        "Kontor",
        "1example",
        "example_cli",
        "example cli",
        "a;rm",
        &"a".repeat(33),
        "",
    ];
    for alias in refused_aliases {
        let folder = config_yaml(Some(alias), None);
        for shell in ["zsh", "fish"] {
            let output = shell_init(shell, Some(folder.path()), None);
            assert_ne!(output.status.code(), Some(0), "{alias:?}");
            assert!(output.stdout.is_empty(), "{alias:?} printed shell code");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("project.cli.alias"),
                "{alias:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    for (shell, missing, expected) in [
        (
            "zsh",
            config_with_cli("    command: example\n    verbs: [git]\n    alias: bad;name\n"),
            "project.cli.alias",
        ),
        (
            "fish",
            config_with_cli("    command: example\n    verbs: [git]\n    alias: kontor\n"),
            "project.cli.alias",
        ),
    ] {
        let output = shell_init(shell, Some(missing.path()), None);
        assert_ne!(output.status.code(), Some(0));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    }

    let missing_folder = Path::new("/definitely/not/a/config/folder");
    for shell in ["zsh", "fish"] {
        let output = shell_init(shell, Some(missing_folder), None);
        assert_ne!(output.status.code(), Some(0));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("config folder"));
    }

    let no_entry = tempfile::tempdir().unwrap();
    let output = shell_init("zsh", Some(no_entry.path()), None);
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("orchestration/orchestration.yml"));

    // Invalid shell and --base-url also stay off stdout.
    for arguments in [
        vec!["shell-init", "--shell", "bash"],
        vec!["shell-init"],
        vec![
            "shell-init",
            "--shell",
            "zsh",
            "--base-url",
            "http://example.invalid",
        ],
    ] {
        let output = command().args(&arguments).output().unwrap();
        assert_ne!(output.status.code(), Some(0), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
        assert!(!output.stderr.is_empty(), "{arguments:?}");
    }
}

#[test]
fn unknown_project_cli_keys_do_not_change_shell_init_output() {
    for shell in ["zsh", "fish"] {
        let plain = config_yaml(None, None);
        let plain_extra = config_yaml(None, Some(("future-key", "{enabled: true}")));
        let plain_out = shell_init(shell, Some(plain.path()), None);
        let extra_out = shell_init(shell, Some(plain_extra.path()), None);
        assert_eq!(plain_out.status.code(), Some(0));
        assert_eq!(extra_out.status.code(), Some(0));
        assert!(extra_out.stderr.is_empty());
        assert_eq!(plain_out.stdout, extra_out.stdout, "{shell}: no alias");

        let aliased = config_yaml(Some("demo"), None);
        let aliased_extra = config_yaml(Some("demo"), Some(("future-key", "{enabled: true}")));
        let aliased_out = shell_init(shell, Some(aliased.path()), None);
        let aliased_extra_out = shell_init(shell, Some(aliased_extra.path()), None);
        assert_eq!(aliased_out.status.code(), Some(0));
        assert_eq!(aliased_extra_out.status.code(), Some(0));
        assert!(aliased_extra_out.stderr.is_empty());
        assert_eq!(
            aliased_out.stdout, aliased_extra_out.stdout,
            "{shell}: alias"
        );
        assert!(String::from_utf8_lossy(&aliased_out.stdout).contains("demo"));
    }
}

#[test]
fn orchestration_entry_outside_the_config_folder_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    fs::create_dir_all(config.join("orchestration")).unwrap();
    let outside = root.path().join("outside.yml");
    fs::write(
        &outside,
        "schema_version: 1\nproject:\n  key: EXM\n  cli:\n    command: example\n    verbs: [git]\n    alias: demo\n",
    )
    .unwrap();
    symlink(&outside, config.join("orchestration/orchestration.yml")).unwrap();
    for shell in ["zsh", "fish"] {
        let output = shell_init(shell, Some(&config), None);
        assert_ne!(output.status.code(), Some(0), "{shell}: {output:?}");
        assert!(output.stdout.is_empty(), "{shell} printed shell code");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("must be a file inside the selected config folder"),
            "{shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn unsupported_orchestration_schema_version_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("orchestration");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("orchestration.yml"),
        "schema_version: 2\nproject:\n  key: EXM\n  cli:\n    command: example\n    verbs: [git]\n    alias: demo\n",
    )
    .unwrap();
    for shell in ["zsh", "fish"] {
        let output = shell_init(shell, Some(root.path()), None);
        assert_ne!(output.status.code(), Some(0), "{shell}: {output:?}");
        assert!(output.stdout.is_empty(), "{shell} printed shell code");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("schema_version"),
            "{shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn leftover_complete_variable_does_not_replace_a_normal_command() {
    let baseline = command().arg("--version").output().unwrap();
    assert!(baseline.status.success(), "{baseline:?}");
    assert!(!baseline.stdout.is_empty());

    for value in ["zsh", "bash", "1"] {
        let output = command()
            .env("COMPLETE", value)
            .arg("--version")
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            baseline.status.code(),
            "COMPLETE={value} changed the exit code"
        );
        assert_eq!(
            output.stdout, baseline.stdout,
            "COMPLETE={value} changed stdout"
        );
        assert_eq!(
            output.stderr, baseline.stderr,
            "COMPLETE={value} changed stderr"
        );
    }
}

#[test]
fn completion_walks_every_closed_value_option_including_bools_and_global_tier_in_both_shells() {
    let tiers = tier_values();
    for shell in ["zsh", "fish"] {
        let root_options = complete(shell, &["kontor", "--"]);
        for option in [
            "--state-root",
            "--tier",
            "--base-url",
            "--help",
            "--version",
        ] {
            assert!(
                root_options.iter().any(|candidate| candidate == option),
                "{shell}: missing root option {option}"
            );
        }
        let root_tiers = complete(shell, &["kontor", "--tier", ""]);
        for value in &tiers {
            assert!(
                root_tiers.iter().any(|candidate| candidate == value),
                "{shell}: --tier missing value {value}"
            );
        }
        let commands = complete(shell, &["kontor", ""]);
        assert!(
            commands.iter().any(|candidate| candidate == "git"),
            "{shell}: missing explicit git group"
        );
        let git_options = complete(shell, &["kontor", "git", "--"]);
        for option in ["--repo", "--help"] {
            assert!(
                git_options.iter().any(|candidate| candidate == option),
                "{shell}: kontor git missing option {option}"
            );
        }
        let git_commands = complete(shell, &["kontor", "git", ""]);
        assert!(
            git_commands.iter().any(|candidate| candidate == "status"),
            "{shell}: kontor git missing status command"
        );
        let fleet_commands = complete(shell, &["kontor", "fleet", ""]);
        for command in [
            "apply",
            "show",
            "resolve",
            "dispatch",
            "result",
            "recover",
            "authorize-recovery",
        ] {
            assert!(
                fleet_commands.iter().any(|candidate| candidate == command),
                "{shell}: kontor fleet missing command {command}"
            );
        }
        let dispatch_options = complete(shell, &["kontor", "fleet", "dispatch", "--"]);
        for option in [
            "--binding-key",
            "--host-file",
            "--assignment",
            "--placement",
            "--unavailable-account",
            "--excluded-vendor",
            "--observe",
            "--side-work",
            "--supervise",
            "--no-supervise",
            "--label",
            "--pin",
            "--config-dir",
        ] {
            assert!(
                dispatch_options.iter().any(|candidate| candidate == option),
                "{shell}: kontor fleet dispatch missing option {option}"
            );
        }
        let resolve_options = complete(shell, &["kontor", "fleet", "resolve", "--"]);
        for option in [
            "--binding-key",
            "--host-file",
            "--assignment",
            "--config-dir",
        ] {
            assert!(
                resolve_options.iter().any(|candidate| candidate == option),
                "{shell}: kontor fleet resolve missing option {option}"
            );
        }
        let status_options = complete(shell, &["kontor", "git", "status", "--"]);
        for option in [
            "--repo",
            "--full",
            "--all",
            "--json",
            "--deep",
            "--watch",
            "--config-dir",
            "--project-root",
            "--state-root",
            "--tier",
            "--base-url",
        ] {
            assert!(
                status_options.iter().any(|candidate| candidate == option),
                "{shell}: kontor git status missing option {option}"
            );
        }
        for tool in REGISTRY {
            let command = tool_command(tool.name);
            let matched = complete(shell, &["kontor", &command]);
            assert!(
                matched.iter().any(|candidate| candidate == &command),
                "{shell}: missing command {command}"
            );
            let options = complete(shell, &["kontor", &command, "--"]);
            for argument in tool.args {
                let flag = format!("--{}", flag_name(argument.name));
                assert!(
                    options.iter().any(|candidate| candidate == &flag),
                    "{shell}: {command} missing option {flag}"
                );
                let expected: Vec<&str> = match argument.ty {
                    ArgType::Enum(values) => values.to_vec(),
                    ArgType::Bool => vec!["true", "false"],
                    _ => Vec::new(),
                };
                if !expected.is_empty() {
                    let values_found = complete(shell, &["kontor", &command, &flag, ""]);
                    for value in expected {
                        assert!(
                            values_found.iter().any(|candidate| candidate == value),
                            "{shell}: {command} {flag} missing value {value}"
                        );
                    }
                }
            }
            for global in ["--state-root", "--tier", "--base-url"] {
                assert!(
                    options.iter().any(|candidate| candidate == global),
                    "{shell}: {command} missing global option {global}"
                );
            }
            let command_tiers = complete(shell, &["kontor", &command, "--tier", ""]);
            for value in &tiers {
                assert!(
                    command_tiers.iter().any(|candidate| candidate == value),
                    "{shell}: {command} --tier missing value {value}"
                );
            }
        }
    }
}

fn shell_path(name: &str) -> Option<PathBuf> {
    let candidates = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
    for directory in candidates {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn write_init(shell: &str, folder: &Path, root: &Path) -> PathBuf {
    let output = shell_init(shell, Some(folder), None);
    assert!(output.status.success());
    let path = root.join(format!("init.{shell}"));
    fs::write(&path, output.stdout).unwrap();
    path
}

fn shell_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env("TERM", "dumb");
    cmd
}

fn run_shell(shell: &Path, script: &str, interactive: bool) -> Output {
    let mut command = shell_command(shell);
    let is_zsh = shell.file_name().and_then(|name| name.to_str()) == Some("zsh");
    match (is_zsh, interactive) {
        (true, false) => command.args(["-f", "-c", script]),
        (true, true) => command.args(["-f", "-i", "-c", script]),
        (false, false) => command.args(["--no-config", "-c", script]),
        (false, true) => command.args(["--no-config", "-i", "-c", script]),
    };
    command.output().unwrap()
}

fn run_script(shell: &Path, script: &str) -> Output {
    run_shell(shell, script, false)
}

fn run_interactive(shell: &Path, script: &str) -> Output {
    run_shell(shell, script, true)
}

fn run_zsh_with_home(zsh: &Path, script: &str, home: &Path) -> Output {
    shell_command(zsh)
        .args(["-f", "-c", script])
        .env("HOME", home)
        .env_remove("ZDOTDIR")
        .output()
        .unwrap()
}

#[test]
fn real_fish_process_completes_command_option_alias_and_values() {
    let Some(fish) = shell_path("fish") else {
        eprintln!("SKIPPED: fish is not installed; real fish completion was not run");
        return;
    };
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();
    let init = write_init("fish", folder.path(), temp.path());
    let (bool_command, bool_flag) = first_bool_option();
    let script = format!(
        "source '{}'; echo ===COMMAND===; complete -C 'kontor shell-'; echo ===OPTION===; complete -C 'kontor shell-init --'; echo ===ALIAS===; complete -C 'demo shell-'; echo ===VALUE===; complete -C 'kontor shell-init --shell '; echo ===TIER===; complete -C 'kontor --tier '; echo ===BOOL===; complete -C 'kontor {bool_command} --{bool_flag} '",
        init.display()
    );
    let output = run_interactive(&fish, &script);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let section = |name: &str| -> String {
        text.split(name)
            .nth(1)
            .unwrap_or_else(|| panic!("missing section {name} in {text}"))
            .split("===")
            .next()
            .unwrap()
            .to_owned()
    };
    let commands = section("===COMMAND===");
    assert!(commands.contains("shell-init"), "{commands}");
    let options = section("===OPTION===");
    assert!(options.contains("--shell"), "{options}");
    assert!(options.contains("--config-dir"), "{options}");
    let alias = section("===ALIAS===");
    assert!(alias.contains("shell-init"), "{alias}");
    let values = section("===VALUE===");
    assert!(values.contains("zsh"), "{values}");
    assert!(values.contains("fish"), "{values}");
    let tiers = section("===TIER===");
    for tier in tier_values() {
        assert!(tiers.contains(&tier), "{tiers} missing {tier}");
    }
    let bools = section("===BOOL===");
    assert!(bools.contains("true"), "{bools}");
    assert!(bools.contains("false"), "{bools}");
}

#[test]
fn real_zsh_process_completes_command_option_alias_and_values() {
    let Some(zsh) = shell_path("zsh") else {
        eprintln!("SKIPPED: zsh is not installed; real zsh completion was not run");
        return;
    };
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();
    let init = write_init("zsh", folder.path(), temp.path());
    let dump = temp.path().join("zcompdump");
    let (bool_command, bool_flag) = first_bool_option();
    let script = format!(
        "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\ntypeset -A compstate\n\
         _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
         _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
         print -r -- '===COMMAND==='; _complete kontor shell-\n\
         print -r -- '===OPTION==='; _complete kontor shell-init --\n\
         print -r -- '===ALIAS==='; _complete demo shell-\n\
         print -r -- '===VALUE==='; _complete kontor shell-init --shell ''\n\
         print -r -- '===TIER==='; _complete kontor --tier ''\n\
         print -r -- '===BOOL==='; _complete kontor '{bool_command}' --'{bool_flag}' ''\n\
         print -r -- '===MAP==='; print -r -- \"$_comps[demo]|$_comps[kontor]\"",
        dump.display(),
        init.display()
    );
    let output = run_interactive(&zsh, &script);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let section = |name: &str| -> String {
        text.split(name)
            .nth(1)
            .unwrap_or_else(|| panic!("missing section {name} in {text}"))
            .split("===")
            .next()
            .unwrap()
            .to_owned()
    };
    let commands = section("===COMMAND===");
    assert!(commands.contains("shell-init"), "{commands}");
    let options = section("===OPTION===");
    assert!(options.contains("--shell"), "{options}");
    assert!(options.contains("--config-dir"), "{options}");
    let alias = section("===ALIAS===");
    assert!(alias.contains("shell-init"), "{alias}");
    let values = section("===VALUE===");
    assert!(values.contains("zsh"), "{values}");
    assert!(values.contains("fish"), "{values}");
    let tiers = section("===TIER===");
    for tier in tier_values() {
        assert!(tiers.contains(&tier), "{tiers} missing {tier}");
    }
    let bools = section("===BOOL===");
    assert!(bools.contains("true"), "{bools}");
    assert!(bools.contains("false"), "{bools}");
    let map = section("===MAP===").trim().to_owned();
    let (demo, kontor) = map.split_once('|').unwrap();
    assert_eq!(demo, kontor, "{map}");
    assert_eq!(kontor, "_kontor_complete");
}

#[test]
fn second_load_is_silent_and_refreshes_own_alias_in_real_shells() {
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();

    if let Some(zsh) = shell_path("zsh") {
        let init = write_init("zsh", folder.path(), temp.path());
        let dump = temp.path().join("zcompdump-reload");
        let script = format!(
            "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\n\
             function demo {{\n    : kontor-shell-init-alias\n    print STALE\n}}\n\
             source '{}'\n\
             print -r -- '===DEF==='; typeset -f demo\n\
             print -r -- '===COMP==='; print -r -- \"${{_comps[demo]:-none}}\"",
            dump.display(),
            init.display(),
            init.display()
        );
        let output = run_interactive(&zsh, &script);
        assert!(output.status.success(), "{output:?}");
        assert!(
            output.stderr.is_empty(),
            "zsh second load wrote stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let definition = stdout.split("===DEF===").nth(1).unwrap();
        assert!(definition.contains("command kontor \"$@\""), "{stdout}");
        assert!(!definition.contains("STALE"), "{definition}");
        assert!(stdout.contains("===COMP===\n_kontor_complete"), "{stdout}");
    } else {
        eprintln!("SKIPPED: zsh is not installed; real zsh reload test was not run");
    }

    if let Some(fish) = shell_path("fish") {
        let init = write_init("fish", folder.path(), temp.path());
        let script = format!(
            "source '{}'\nfunction demo\n    : kontor-shell-init-alias\n    echo STALE\nend\n\
             source '{}'\n\
             echo ===DEF===; functions demo\n\
             echo ===COMP===; complete -C 'demo shell-'",
            init.display(),
            init.display()
        );
        let output = run_interactive(&fish, &script);
        assert!(output.status.success(), "{output:?}");
        assert!(
            output.stderr.is_empty(),
            "fish second load wrote stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let definition = stdout
            .split("===DEF===")
            .nth(1)
            .unwrap()
            .split("===COMP===")
            .next()
            .unwrap();
        assert!(definition.contains("command kontor $argv"), "{stdout}");
        assert!(!definition.contains("STALE"), "{definition}");
        let completion = stdout.split("===COMP===").nth(1).unwrap();
        assert!(completion.contains("shell-init"), "{completion}");
    } else {
        eprintln!("SKIPPED: fish is not installed; real fish reload test was not run");
    }
}

#[test]
fn real_zsh_process_without_compinit_starts_completion_and_stays_quiet() {
    let Some(zsh) = shell_path("zsh") else {
        eprintln!("SKIPPED: zsh is not installed; real zsh no-compinit test was not run");
        return;
    };
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();
    let init = write_init("zsh", folder.path(), temp.path());
    let home = temp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let script = format!(
        "source '{}'\ntypeset -A compstate\n\
         print -r -- \"===COMPDEF===${{+functions[compdef]}}\"\n\
         _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
         _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
         print -r -- '===COMMAND==='; _complete kontor shell-\n",
        init.display()
    );
    let output = run_zsh_with_home(&zsh, &script, &home);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "zsh without compinit wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("===COMPDEF===1"), "{stdout}");
    let command = stdout
        .split("===COMMAND===")
        .nth(1)
        .unwrap()
        .split("===")
        .next()
        .unwrap();
    assert!(command.contains("shell-init"), "{command}");

    let existing = format!(
        "function compdef {{ :; }}\nfunction compinit {{ print -r -- COMPINIT_CALLED }}\n\
         source '{}'\nprint -r -- '===OK==='\n",
        init.display()
    );
    let output = run_script(&zsh, &existing);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "zsh with existing compdef wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("COMPINIT_CALLED"), "{stdout}");
    assert!(stdout.contains("===OK==="), "{stdout}");
}

#[test]
fn existing_user_functions_and_aliases_are_left_unchanged() {
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();

    if let Some(zsh) = shell_path("zsh") {
        let init = write_init("zsh", folder.path(), temp.path());
        let dump = temp.path().join("zcompdump-existing");
        for (setup, expected) in [
            ("function demo { print mine }", "print mine"),
            ("alias demo='print mine'", "demo='print mine'"),
            ("alias -g demo='print mine'", "demo='print mine'"),
        ] {
            let script = format!(
                "autoload -Uz compinit\ncompinit -u -d '{}'\n{}\nsource '{}'\n\
                 print -r -- '===DEF==='; typeset -f demo 2>/dev/null || alias demo\n\
                 print -r -- '===COMP==='; print -r -- \"${{_comps[demo]:-none}}\"",
                dump.display(),
                setup,
                init.display()
            );
            let output = run_interactive(&zsh, &script);
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("already defined"), "{stderr}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(stdout.contains(expected), "{setup}: {stdout}");
            assert!(!stdout.contains("command kontor"), "{setup}: {stdout}");
            assert!(stdout.contains("===COMP===\nnone"), "{setup}: {stdout}");
        }
        let script = format!(
            "autoload -Uz compinit\ncompinit -u -d '{}'\nfunction demo {{ print USER_DEMO }}\nsource '{}'\n\
             print -r -- '===RUN==='; demo",
            dump.display(),
            init.display()
        );
        let output = run_script(&zsh, &script);
        assert!(output.status.success(), "{output:?}");
        assert!(
            output.stderr.is_empty(),
            "non-interactive zsh warned about a user function: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("===RUN===\nUSER_DEMO"), "{stdout}");
        assert!(!stdout.contains("command kontor"), "{stdout}");
    } else {
        eprintln!("SKIPPED: zsh is not installed; real zsh alias guard was not run");
    }

    if let Some(fish) = shell_path("fish") {
        let init = write_init("fish", folder.path(), temp.path());
        for setup in ["function demo; echo mine; end", "alias demo 'echo mine'"] {
            let script = format!(
                "{setup}; source '{}'; echo ===DEF===; functions demo; echo ===COMP===; complete -C 'demo shell-'",
                init.display()
            );
            let output = run_interactive(&fish, &script);
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("already defined"), "{stderr}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(stdout.contains("echo mine"), "{setup}: {stdout}");
            assert!(!stdout.contains("command kontor"), "{setup}: {stdout}");
            let after = stdout.split("===COMP===").nth(1).unwrap();
            assert!(!after.contains("shell-init"), "{setup}: {after}");
        }
        let script = format!(
            "function demo; echo USER_DEMO; end; source '{}'; echo ===RUN===; demo",
            init.display()
        );
        let output = run_script(&fish, &script);
        assert!(output.status.success(), "{output:?}");
        assert!(
            output.stderr.is_empty(),
            "non-interactive fish warned about a user function: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("===RUN===\nUSER_DEMO"), "{stdout}");
        assert!(!stdout.contains("command kontor"), "{stdout}");
    } else {
        eprintln!("SKIPPED: fish is not installed; real fish alias guard was not run");
    }
}

#[test]
fn ksharrays_keeps_user_function_and_builtin_unchanged_in_zsh() {
    let Some(zsh) = shell_path("zsh") else {
        eprintln!("SKIPPED: zsh is not installed; ksharrays guard test was not run");
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let dump = temp.path().join("zcompdump-ksharrays");
    let section = |stdout: &str, name: &str| -> String {
        stdout
            .split(name)
            .nth(1)
            .unwrap_or_else(|| panic!("missing {name} in {stdout}"))
            .split("===")
            .next()
            .unwrap()
            .trim()
            .to_owned()
    };

    let demo_folder = config_yaml(Some("demo"), None);
    let demo_init = write_init("zsh", demo_folder.path(), temp.path());
    let script = format!(
        "setopt ksharrays\nautoload -Uz compinit\ncompinit -u -d '{}'\n\
         function demo {{ print USER_KSHDEMO }}\n\
         print -r -- '===BEFORE==='; whence -w demo; typeset -f demo\n\
         source '{}'\n\
         print -r -- '===AFTER==='; whence -w demo; typeset -f demo\n\
         print -r -- '===RUN==='; demo\n\
         print -r -- '===COMP==='; print -r -- \"${{_comps[demo]:-none}}|${{_comps[kontor]:-none}}\"",
        dump.display(),
        demo_init.display()
    );
    let output = run_interactive(&zsh, &script);
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.matches("already defined").count(), 1, "{stderr}");
    assert!(!stderr.contains("bad output format"), "{stderr}");
    assert!(!stderr.contains("syntax error"), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let before = section(&stdout, "===BEFORE===");
    assert_eq!(before, section(&stdout, "===AFTER==="), "{stdout}");
    assert!(before.contains("demo: function"), "{stdout}");
    assert!(before.contains("USER_KSHDEMO"), "{stdout}");
    assert_eq!(section(&stdout, "===RUN==="), "USER_KSHDEMO", "{stdout}");
    assert_eq!(
        section(&stdout, "===COMP==="),
        "none|_kontor_complete",
        "{stdout}"
    );

    let cd_folder = config_yaml(Some("cd"), None);
    let cd_init = write_init("zsh", cd_folder.path(), temp.path());
    let script = format!(
        "setopt ksharrays\nautoload -Uz compinit\ncompinit -u -d '{}'\n\
         print -r -- '===BEFORE==='; whence -w cd\n\
         source '{}'\n\
         print -r -- '===AFTER==='; whence -w cd\n\
         print -r -- \"===FUNC===${{+functions[cd]}}\"\n\
         print -r -- '===COMP==='; print -r -- \"${{_comps[cd]:-none}}\"\n\
         print -r -- '===RUN==='; cd '{}' && print CD_OK",
        dump.display(),
        cd_init.display(),
        temp.path().display()
    );
    let output = run_interactive(&zsh, &script);
    assert!(output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.matches("already defined").count(), 1, "{stderr}");
    assert!(!stderr.contains("bad output format"), "{stderr}");
    assert!(!stderr.contains("syntax error"), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let before = section(&stdout, "===BEFORE===");
    assert_eq!(before, "cd: builtin", "{stdout}");
    assert_eq!(before, section(&stdout, "===AFTER==="), "{stdout}");
    assert_eq!(section(&stdout, "===FUNC==="), "0", "{stdout}");
    assert_ne!(
        section(&stdout, "===COMP==="),
        "_kontor_complete",
        "{stdout}"
    );
    assert_eq!(section(&stdout, "===RUN==="), "CD_OK", "{stdout}");
}

#[test]
fn fish_quotes_program_path_with_space_quote_and_backslash_in_real_fish() {
    let Some(fish) = shell_path("fish") else {
        eprintln!("SKIPPED: fish is not installed; fish program path quoting was not run");
        return;
    };
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin dir");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("kon'tor\\");
    fs::copy(binary(), &program).unwrap();
    let mut permissions = fs::metadata(&program).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&program, permissions).unwrap();
    let generated = Command::new(&program)
        .args(["shell-init", "--shell", "fish"])
        .arg("--config-dir")
        .arg(folder.path())
        .env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .output()
        .unwrap();
    assert!(generated.status.success(), "{generated:?}");
    assert!(
        generated.stderr.is_empty(),
        "shell-init wrote stderr: {}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let code = String::from_utf8(generated.stdout).unwrap();
    assert!(code.contains("bin dir"), "{code}");
    let init = temp.path().join("init.fish");
    fs::write(&init, code).unwrap();
    let script = format!(
        "source '{}'\necho ===KONTOR===; complete -C 'kontor shell-'\n\
         echo ===ALIAS===; complete -C 'demo shell-'\n\
         echo ===VALUE===; complete -C 'kontor shell-init --shell '",
        init.display()
    );
    let output = run_interactive(&fish, &script);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "quoted fish setup wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let section = |name: &str| -> String {
        stdout
            .split(name)
            .nth(1)
            .unwrap_or_else(|| panic!("missing {name} in {stdout}"))
            .split("===")
            .next()
            .unwrap()
            .to_owned()
    };
    assert!(section("===KONTOR===").contains("shell-init"), "{stdout}");
    assert!(section("===ALIAS===").contains("shell-init"), "{stdout}");
    let values = section("===VALUE===");
    assert!(values.contains("zsh"), "{stdout}");
    assert!(values.contains("fish"), "{stdout}");
}

#[test]
fn real_shells_keep_real_program_named_like_alias_in_scripts_and_c() {
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    write_executable(&bin.join("demo"), "#!/bin/sh\necho REAL_DEMO \"$@\"\n");
    symlink(binary(), bin.join("kontor")).unwrap();
    let expected_kontor = format!("kontor {}", env!("CARGO_PKG_VERSION"));
    let home = temp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let path = path_with_first(&bin);

    if let Some(zsh) = shell_path("zsh") {
        let init = write_init("zsh", folder.path(), temp.path());
        let zdot = temp.path().join("zdot");
        fs::create_dir_all(&zdot).unwrap();
        fs::write(
            zdot.join(".zshenv"),
            format!("source '{}'\n", init.display()),
        )
        .unwrap();
        let script_path = temp.path().join("probe.zsh");
        fs::write(&script_path, "demo --version\n").unwrap();
        let zsh_command = |interactive: bool| {
            let mut cmd = shell_command(&zsh);
            cmd.arg("-d");
            if interactive {
                cmd.arg("-i");
            }
            cmd.env("HOME", &home)
                .env("ZDOTDIR", &zdot)
                .env("PATH", &path)
                .env_remove("KONTOR_CONFIG_DIR");
            cmd
        };

        let script_out = zsh_command(false).arg(&script_path).output().unwrap();
        assert!(script_out.status.success(), "{script_out:?}");
        assert!(
            script_out.stderr.is_empty(),
            "zsh script wrote stderr: {}",
            String::from_utf8_lossy(&script_out.stderr)
        );
        let script_stdout = String::from_utf8(script_out.stdout).unwrap();
        assert!(
            script_stdout.contains("REAL_DEMO --version"),
            "{script_stdout}"
        );
        assert!(!script_stdout.contains(&expected_kontor), "{script_stdout}");

        let c_out = zsh_command(false)
            .args(["-c", "demo --version"])
            .output()
            .unwrap();
        assert!(c_out.status.success(), "{c_out:?}");
        assert!(
            c_out.stderr.is_empty(),
            "zsh -c wrote stderr: {}",
            String::from_utf8_lossy(&c_out.stderr)
        );
        let c_stdout = String::from_utf8(c_out.stdout).unwrap();
        assert!(c_stdout.contains("REAL_DEMO --version"), "{c_stdout}");
        assert!(!c_stdout.contains(&expected_kontor), "{c_stdout}");

        let interactive_out = zsh_command(true)
            .args(["-c", "demo --version"])
            .output()
            .unwrap();
        assert!(interactive_out.status.success(), "{interactive_out:?}");
        assert!(
            interactive_out.stderr.is_empty(),
            "interactive zsh wrote stderr: {}",
            String::from_utf8_lossy(&interactive_out.stderr)
        );
        let interactive_stdout = String::from_utf8(interactive_out.stdout).unwrap();
        assert!(
            interactive_stdout.contains(&expected_kontor),
            "{interactive_stdout}"
        );
        assert!(
            !interactive_stdout.contains("REAL_DEMO"),
            "{interactive_stdout}"
        );
    } else {
        eprintln!("SKIPPED: zsh is not installed; real zsh script/alias test was not run");
    }

    if let Some(fish) = shell_path("fish") {
        let init = write_init("fish", folder.path(), temp.path());
        let xdg = temp.path().join("xdg");
        fs::create_dir_all(xdg.join("fish")).unwrap();
        fs::write(
            xdg.join("fish/config.fish"),
            format!("source '{}'\n", init.display()),
        )
        .unwrap();
        let script_path = temp.path().join("probe.fish");
        fs::write(&script_path, "demo --version\n").unwrap();
        let fish_command = || {
            let mut cmd = shell_command(&fish);
            cmd.env("HOME", &home)
                .env("XDG_CONFIG_HOME", &xdg)
                .env("PATH", &path)
                .env_remove("KONTOR_CONFIG_DIR");
            cmd
        };

        let script_out = fish_command().arg(&script_path).output().unwrap();
        assert!(script_out.status.success(), "{script_out:?}");
        assert!(
            script_out.stderr.is_empty(),
            "fish script wrote stderr: {}",
            String::from_utf8_lossy(&script_out.stderr)
        );
        let script_stdout = String::from_utf8(script_out.stdout).unwrap();
        assert!(
            script_stdout.contains("REAL_DEMO --version"),
            "{script_stdout}"
        );
        assert!(!script_stdout.contains(&expected_kontor), "{script_stdout}");

        let c_out = fish_command()
            .args(["-c", "demo --version"])
            .output()
            .unwrap();
        assert!(c_out.status.success(), "{c_out:?}");
        assert!(
            c_out.stderr.is_empty(),
            "fish -c wrote stderr: {}",
            String::from_utf8_lossy(&c_out.stderr)
        );
        let c_stdout = String::from_utf8(c_out.stdout).unwrap();
        assert!(c_stdout.contains("REAL_DEMO --version"), "{c_stdout}");
        assert!(!c_stdout.contains(&expected_kontor), "{c_stdout}");

        let interactive_out = fish_command()
            .args(["-i", "-c", "demo --version"])
            .output()
            .unwrap();
        assert!(interactive_out.status.success(), "{interactive_out:?}");
        assert!(
            interactive_out.stderr.is_empty(),
            "interactive fish wrote stderr: {}",
            String::from_utf8_lossy(&interactive_out.stderr)
        );
        let interactive_stdout = String::from_utf8(interactive_out.stdout).unwrap();
        assert!(
            interactive_stdout.contains(&expected_kontor),
            "{interactive_stdout}"
        );
        assert!(
            !interactive_stdout.contains("REAL_DEMO"),
            "{interactive_stdout}"
        );
    } else {
        eprintln!("SKIPPED: fish is not installed; real fish script/alias test was not run");
    }
}

struct PtyTabCase {
    key: &'static str,
    expected: &'static [&'static str],
}

const PTY_TAB_CASES: &[PtyTabCase] = &[
    PtyTabCase {
        key: "kontor shell-init --config-dir ~/til\t",
        expected: &["~/tildedir/"],
    },
    PtyTabCase {
        key: "kontor shell-init --config-dir $HOME/til\t",
        expected: &["$HOME/tildedir/"],
    },
    PtyTabCase {
        key: "kontor git-policy --catalog cat\t",
        expected: &["catalog.yml"],
    },
    PtyTabCase {
        key: "demo project-ensure --root-path til\t",
        expected: &["demo project-ensure --root-path tildedir/"],
    },
    PtyTabCase {
        key: "kontor shell-init --config-dir sp\t",
        expected: &["sp\\ ace/"],
    },
    PtyTabCase {
        key: "kontor shell-i\t",
        expected: &["kontor shell-init "],
    },
    PtyTabCase {
        key: "demo shell-init --shell \t",
        expected: &["zsh", "fish"],
    },
    PtyTabCase {
        key: "kontor shell-init --config-dir=til\t",
        expected: &["--config-dir=tildedir/"],
    },
    PtyTabCase {
        key: "kontor shell-init --config-dir eq=fi\t",
        expected: &["eq=file.txt"],
    },
    PtyTabCase {
        key: "kontor shell-init --shell=zs\t",
        expected: &["--shell=zsh"],
    },
];

const PTY_TABS_SCRIPT: &str = r#"import fcntl
import json
import os
import pty
import re
import select
import struct
import sys
import termios
import time

shell, root = sys.argv[1], sys.argv[2]
specs = json.loads(sys.argv[3])
env = os.environ.copy()
env.update(
    {
        "HOME": root,
        "ZDOTDIR": root,
        "XDG_CONFIG_HOME": os.path.join(root, "xdg"),
        "XDG_DATA_HOME": os.path.join(root, "data"),
        "TERM": "xterm",
        "LANG": "en_US.UTF-8",
    }
)
for name in ("KONTOR_CONFIG_DIR", "KONTOR_COMPLETE", "COMPLETE"):
    env.pop(name, None)


def clean(data):
    text = data.decode("utf8", "replace")
    text = re.sub(
        r"\x1b(\[[0-9;?>=]*[A-Za-z]|\][^\x07\x1b]*(\x07|\x1b\\)|[()][A-Z0-9]|[=>])|[\x07\x08]",
        "",
        text,
    )
    return text.replace("\r", "")


def finish(pid, fd):
    try:
        os.kill(pid, 9)
    except ProcessLookupError:
        pass
    try:
        os.close(fd)
    except OSError:
        pass
    try:
        os.waitpid(pid, 0)
    except ChildProcessError:
        pass


def read_until_text(fd, parts, timeout):
    deadline = time.time() + timeout
    out = b""
    while True:
        text = clean(out)
        if all(part in text for part in parts):
            return text, True
        remaining = deadline - time.time()
        if remaining <= 0:
            return text, False
        if select.select([fd], [], [], min(0.1, remaining))[0]:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                return text, False
            if not chunk:
                return text, False
            out += chunk


for index, spec in enumerate(specs):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(root)
        os.execvpe(shell, [shell, "-i"], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 60, 200, 0, 0))
    banner, ready = read_until_text(fd, ["R> "], 20)
    if not ready:
        sys.stdout.write(f"__STARTUP_TIMEOUT__ case {index}\n{banner}\n")
        sys.stdout.flush()
        finish(pid, fd)
        sys.exit(1)
    os.write(fd, spec["key"].encode())
    output, ready = read_until_text(fd, spec["expected"], 20)
    sys.stdout.write(f"__CASE_{index}_START__\n{output}\n__CASE_{index}_END__\n")
    if not ready:
        sys.stdout.write(
            f"__TIMEOUT__ case {index}: expected {json.dumps(spec['expected'])}\n{output}\n"
        )
        sys.stdout.flush()
        finish(pid, fd)
        sys.exit(1)
    sys.stdout.flush()
    finish(pid, fd)
"#;

fn run_pty_tabs(shell: &str, executable: &Path, root: &Path) -> Vec<String> {
    let python = shell_path("python3").expect("python3 is required for the real-Tab test");
    let script = root.join("pty_tabs.py");
    fs::write(&script, PTY_TABS_SCRIPT).unwrap();
    let specs = PTY_TAB_CASES
        .iter()
        .map(|case| {
            serde_json::json!({
                "key": case.key,
                "expected": case.expected,
            })
        })
        .collect::<Vec<_>>();
    let specs = serde_json::to_string(&specs).unwrap();
    let bin = root.join("bin");
    let output = Command::new(python)
        .arg(&script)
        .arg(executable)
        .arg(root)
        .arg(&specs)
        .env("PATH", path_with_first(&bin))
        .env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .output()
        .unwrap();
    assert!(output.status.success(), "{shell}: {output:?}");
    assert!(
        output.stderr.is_empty(),
        "{shell} pty helper wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    (0..PTY_TAB_CASES.len())
        .map(|index| {
            let start = format!("__CASE_{index}_START__\n");
            let end = format!("\n__CASE_{index}_END__");
            text.split(&start)
                .nth(1)
                .unwrap_or_else(|| panic!("{shell}: missing case {index} in {text}"))
                .split(&end)
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn real_shells_complete_paths_commands_and_values_with_tab() {
    let folder = config_yaml(Some("demo"), None);
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(binary(), bin.join("kontor")).unwrap();
    fs::create_dir_all(root.join("tildedir")).unwrap();
    fs::create_dir_all(root.join("sp ace")).unwrap();
    fs::create_dir_all(root.join("xdg/fish")).unwrap();
    fs::write(root.join("catalog.yml"), "x").unwrap();
    fs::write(root.join("eq=file.txt"), "x").unwrap();
    let init_zsh = write_init("zsh", folder.path(), root);
    let init_fish = write_init("fish", folder.path(), root);
    fs::write(
        root.join(".zshrc"),
        format!("PROMPT='R> '\nsource '{}'\n", init_zsh.display()),
    )
    .unwrap();
    fs::write(
        root.join("xdg/fish/config.fish"),
        format!(
            "function fish_prompt; echo -n 'R> '; end\nfunction fish_greeting; end\nsource '{}'\n",
            init_fish.display()
        ),
    )
    .unwrap();

    for (name, executable) in [("zsh", shell_path("zsh")), ("fish", shell_path("fish"))] {
        let Some(executable) = executable else {
            eprintln!("SKIPPED: {name} is not installed; real-Tab completion was not run");
            continue;
        };
        let cases = run_pty_tabs(name, &executable, root);
        assert!(
            cases[0].contains("~/tildedir/") && !cases[0].contains("\\~/"),
            "{name}: ~/ detail failed: {:?}",
            cases[0]
        );
        assert!(
            cases[1].contains("$HOME/tildedir/"),
            "{name}: $HOME detail failed: {:?}",
            cases[1]
        );
        assert!(
            cases[2].contains("catalog.yml"),
            "{name}: file option failed: {:?}",
            cases[2]
        );
        assert!(
            cases[3].contains("demo project-ensure --root-path tildedir/"),
            "{name}: alias path failed: {:?}",
            cases[3]
        );
        assert!(
            cases[4].contains("sp\\ ace/"),
            "{name}: spaced name failed: {:?}",
            cases[4]
        );
        assert!(
            cases[5].contains("shell-init"),
            "{name}: command failed: {:?}",
            cases[5]
        );
        assert!(
            cases[6].contains("zsh") && cases[6].contains("fish"),
            "{name}: fixed values failed: {:?}",
            cases[6]
        );
        assert!(
            cases[7].contains("--config-dir=tildedir/"),
            "{name}: --option= path failed: {:?}",
            cases[7]
        );
        assert!(
            cases[8].contains("eq=file.txt"),
            "{name}: file name with = failed: {:?}",
            cases[8]
        );
        assert!(
            cases[9].contains("--shell=zsh"),
            "{name}: fixed value after = failed: {:?}",
            cases[9]
        );
    }
}

#[test]
fn shell_words_are_left_unchanged_with_warning_in_real_shells() {
    let temp = tempfile::tempdir().unwrap();
    let words = ["cd", "test", "time", "if", "source"];

    if let Some(zsh) = shell_path("zsh") {
        let dump = temp.path().join("zcompdump-words");
        for word in words {
            let folder = config_yaml(Some(word), None);
            let init = write_init("zsh", folder.path(), temp.path());
            let script = format!(
                "autoload -Uz compinit\ncompinit -u -d '{}'\ntypeset -A compstate\n\
                 _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
                 _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
                 print -r -- '===BEFORE==='; whence -w {word}; typeset -f {word} 2>/dev/null\n\
                 source '{}'\n\
                 print -r -- '===AFTER1==='; whence -w {word}; typeset -f {word} 2>/dev/null\n\
                 print -r -- '===COMP1==='; print -r -- \"$_comps[kontor]\"; _complete kontor shell-\n\
                 source '{}'\n\
                 print -r -- '===AFTER2==='; whence -w {word}; typeset -f {word} 2>/dev/null\n\
                 print -r -- '===COMP2==='; print -r -- \"$_comps[kontor]\"; _complete kontor shell-\n",
                dump.display(),
                init.display(),
                init.display()
            );
            let output = run_interactive(&zsh, &script);
            assert!(output.status.success(), "{word}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                stderr.matches("already defined").count(),
                2,
                "{word}: {stderr}"
            );
            assert!(!stderr.contains("syntax error"), "{word}: {stderr}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            let section = |name: &str| -> String {
                stdout
                    .split(name)
                    .nth(1)
                    .unwrap_or_else(|| panic!("{word}: missing {name} in {stdout}"))
                    .split("===")
                    .next()
                    .unwrap()
                    .trim()
                    .to_owned()
            };
            let before = section("===BEFORE===");
            assert_eq!(before, section("===AFTER1==="), "{word}: {stdout}");
            assert_eq!(before, section("===AFTER2==="), "{word}: {stdout}");
            assert!(!before.is_empty(), "{word}: {stdout}");
            for marker in ["===COMP1===", "===COMP2==="] {
                let completion = section(marker);
                assert!(completion.contains("_kontor_complete"), "{word}: {stdout}");
                assert!(completion.contains("shell-init"), "{word}: {stdout}");
            }
        }
    } else {
        eprintln!("SKIPPED: zsh is not installed; shell-word alias guard was not run");
    }

    if let Some(fish) = shell_path("fish") {
        for word in words {
            let folder = config_yaml(Some(word), None);
            let init = write_init("fish", folder.path(), temp.path());
            let script = format!(
                "echo ===BEFORE===; type -t {word}; if functions -q {word}; functions {word}; end\n\
                 source '{}'\n\
                 echo ===AFTER1===; type -t {word}; if functions -q {word}; functions {word}; end\n\
                 echo ===COMP1===; complete -C 'kontor shell-'\n\
                 source '{}'\n\
                 echo ===AFTER2===; type -t {word}; if functions -q {word}; functions {word}; end\n\
                 echo ===COMP2===; complete -C 'kontor shell-'\n",
                init.display(),
                init.display()
            );
            let output = run_interactive(&fish, &script);
            assert!(output.status.success(), "{word}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                stderr.matches("already defined").count(),
                2,
                "{word}: {stderr}"
            );
            assert!(!stderr.contains("syntax error"), "{word}: {stderr}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            let section = |name: &str| -> String {
                stdout
                    .split(name)
                    .nth(1)
                    .unwrap_or_else(|| panic!("{word}: missing {name} in {stdout}"))
                    .split("===")
                    .next()
                    .unwrap()
                    .trim()
                    .to_owned()
            };
            let before = section("===BEFORE===");
            assert_eq!(before, section("===AFTER1==="), "{word}: {stdout}");
            assert_eq!(before, section("===AFTER2==="), "{word}: {stdout}");
            assert!(!before.is_empty(), "{word}: {stdout}");
            for marker in ["===COMP1===", "===COMP2==="] {
                let completion = section(marker);
                assert!(completion.contains("shell-init"), "{word}: {stdout}");
            }
        }
    } else {
        eprintln!("SKIPPED: fish is not installed; shell-word alias guard was not run");
    }
}

#[test]
fn alias_forwards_arguments_and_returns_program_exit_code_in_real_shells() {
    let folder = config_yaml(Some("demo"), None);
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("kontor"),
        "#!/bin/sh\nfor arg in \"$@\"; do\n    printf 'ARG<%s>\\n' \"$arg\"\ndone\nexit 7\n",
    );
    let path = path_with_first(&bin);
    let home = temp.path().join("home");
    fs::create_dir_all(&home).unwrap();

    for shell in ["zsh", "fish"] {
        let Some(executable) = shell_path(shell) else {
            eprintln!("SKIPPED: {shell} is not installed; alias forwarding was not run");
            continue;
        };
        let init = write_init(shell, folder.path(), temp.path());
        let script = if shell == "zsh" {
            format!(
                "source '{}'\ndemo 'two words' '' '*'\nrc=$?\nprint -r -- \"EXIT=$rc\"\n",
                init.display()
            )
        } else {
            format!(
                "source '{}'\ndemo 'two words' '' '*'\nset rc $status\necho \"EXIT=$rc\"\n",
                init.display()
            )
        };
        let mut cmd = shell_command(&executable);
        if shell == "zsh" {
            cmd.args(["-f", "-i", "-c", &script]);
        } else {
            cmd.args(["--no-config", "-i", "-c", &script]);
        }
        let output = cmd
            .env("HOME", &home)
            .env("PATH", &path)
            .env_remove("KONTOR_CONFIG_DIR")
            .output()
            .unwrap();
        assert!(output.status.success(), "{shell}: {output:?}");
        assert!(
            output.stderr.is_empty(),
            "{shell} wrote stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            ["ARG<two words>", "ARG<>", "ARG<*>", "EXIT=7"],
            "{shell}: {stdout}"
        );
    }
}

#[test]
fn fleet_binding_key_completion_reads_the_selected_fleet_without_state_writes() {
    let config = tempfile::tempdir().unwrap();
    fs::create_dir_all(config.path().join("orchestration")).unwrap();
    fs::write(
        config.path().join("orchestration/orchestration.yml"),
        "schema_version: 1\nfleet: orchestration/fleet.yml\nproject:\n  key: EXA\n",
    )
    .unwrap();
    fs::write(
        config.path().join("orchestration/fleet.yml"),
        "schema_version: 2\nbindings:\n  team/example/verify: review\n  team/example/make: build\n  advisor/example/check: review\n",
    )
    .unwrap();
    let home = tempfile::tempdir().unwrap();
    for shell in ["zsh", "fish"] {
        let mut cmd = command();
        cmd.env_clear()
            .env("HOME", home.path())
            .env("KONTOR_CONFIG_DIR", config.path());
        let mut keys = run_completion(
            cmd,
            shell,
            &[
                "kontor",
                "fleet",
                "dispatch",
                "--binding-key",
                "team/example/",
            ],
        );
        keys.sort();
        assert_eq!(
            keys,
            vec!["team/example/make", "team/example/verify"],
            "{shell}: binding completion candidates"
        );
        let mut cmd = command();
        cmd.env_clear()
            .env("HOME", home.path())
            .env("KONTOR_CONFIG_DIR", config.path());
        let keys = run_completion(
            cmd,
            shell,
            &[
                "kontor",
                "fleet",
                "authorize-recovery",
                "--binding-key",
                "advisor/",
            ],
        );
        assert_eq!(
            keys,
            vec!["advisor/example/check"],
            "{shell}: repeated option"
        );
    }
    assert_eq!(
        fs::read_dir(home.path()).unwrap().count(),
        0,
        "completion wrote under HOME"
    );
    assert!(
        !home.path().join(".local").exists(),
        "completion wrote local state"
    );
}
