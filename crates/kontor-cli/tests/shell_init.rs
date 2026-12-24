//! Local shell setup, completion parity and real shell completion checks.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kontor_mcp::{ArgType, REGISTRY};
use tempfile::TempDir;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

fn command() -> Command {
    let mut cmd = Command::new(binary());
    cmd.env_remove("KONTOR_CONFIG_DIR").env_remove("COMPLETE");
    cmd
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

fn complete(shell: &str, words: &[&str]) -> Vec<String> {
    let mut cmd = command();
    cmd.env("COMPLETE", shell);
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
            assert!(code.starts_with("if ! (( $+functions[compdef] )); then\n"));
            assert!(code.contains("autoload -Uz compinit && compinit -i"));
            assert!(code.contains("_clap_dynamic_completer_kontor"));
            assert!(code.contains("compdef _clap_dynamic_completer_kontor kontor"));
        } else {
            assert!(code.contains("complete --keep-order --exclusive --command kontor"));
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
            assert!(code.contains("compdef _clap_dynamic_completer_kontor example-cli"));
            assert!(code.contains("command kontor \"$@\""));
        } else {
            assert!(code.contains("complete --keep-order --exclusive --command example-cli"));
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
fn completion_walks_every_registry_command_option_and_enum_in_both_shells() {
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
        let commands = complete(shell, &["kontor", ""]);
        for tool in REGISTRY {
            let command = tool_command(tool.name);
            assert!(
                commands.iter().any(|candidate| candidate == &command),
                "{shell}: missing command {command}"
            );
            let options = complete(shell, &["kontor", &command, "--"]);
            for argument in tool.args {
                let flag = format!("--{}", flag_name(argument.name));
                assert!(
                    options.iter().any(|candidate| candidate == &flag),
                    "{shell}: {command} missing option {flag}"
                );
                if let ArgType::Enum(values) = argument.ty {
                    let values_found = complete(shell, &["kontor", &command, &flag, ""]);
                    for value in values {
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

fn run_script(shell: &Path, script: &str) -> Output {
    if shell.file_name().and_then(|name| name.to_str()) == Some("zsh") {
        Command::new(shell)
            .args(["-f", "-c", script])
            .output()
            .unwrap()
    } else {
        Command::new(shell)
            .args(["--no-config", "-c", script])
            .output()
            .unwrap()
    }
}

fn run_zsh_with_home(zsh: &Path, script: &str, home: &Path) -> Output {
    Command::new(zsh)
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
    let script = format!(
        "source '{}'; echo ===COMMAND===; complete -C 'kontor shell-'; echo ===OPTION===; complete -C 'kontor shell-init --'; echo ===ALIAS===; complete -C 'demo shell-'; echo ===VALUE===; complete -C 'kontor shell-init --shell '",
        init.display()
    );
    let output = run_script(&fish, &script);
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
    let script = format!(
        "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\n\
         _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); print -rl -- \"${{_a[@]}}\"; }}\n\
         _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
         print -r -- '===COMMAND==='; _complete kontor shell-\n\
         print -r -- '===OPTION==='; _complete kontor shell-init --\n\
         print -r -- '===ALIAS==='; _complete demo shell-\n\
         print -r -- '===VALUE==='; _complete kontor shell-init --shell ''\n\
         print -r -- '===MAP==='; print -r -- \"$_comps[demo]|$_comps[kontor]\"",
        dump.display(),
        init.display()
    );
    let output = run_script(&zsh, &script);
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
    let map = section("===MAP===").trim().to_owned();
    let (demo, kontor) = map.split_once('|').unwrap();
    assert_eq!(demo, kontor, "{map}");
    assert_eq!(kontor, "_clap_dynamic_completer_kontor");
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
        let output = run_script(&zsh, &script);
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
        assert!(
            stdout.contains("===COMP===\n_clap_dynamic_completer_kontor"),
            "{stdout}"
        );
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
        let output = run_script(&fish, &script);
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
        "source '{}'\n\
         print -r -- \"===COMPDEF===${{+functions[compdef]}}\"\n\
         _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); print -rl -- \"${{_a[@]}}\"; }}\n\
         _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
         print -r -- '===COMMAND==='; _complete kontor shell-\n\
         print -r -- '===ALIAS==='; _complete demo shell-\n",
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
    let alias = stdout
        .split("===ALIAS===")
        .nth(1)
        .unwrap()
        .split("===")
        .next()
        .unwrap();
    assert!(alias.contains("shell-init"), "{alias}");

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
        ] {
            let script = format!(
                "autoload -Uz compinit\ncompinit -u -d '{}'\n{}\nsource '{}'\n\
                 print -r -- '===DEF==='; typeset -f demo 2>/dev/null || alias demo\n\
                 print -r -- '===COMP==='; print -r -- \"${{_comps[demo]:-none}}\"",
                dump.display(),
                setup,
                init.display()
            );
            let output = run_script(&zsh, &script);
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("already defined"), "{stderr}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(stdout.contains(expected), "{setup}: {stdout}");
            assert!(!stdout.contains("command kontor"), "{setup}: {stdout}");
            assert!(stdout.contains("===COMP===\nnone"), "{setup}: {stdout}");
        }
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
            let output = run_script(&fish, &script);
            assert!(output.status.success(), "{output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("already defined"), "{stderr}");
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(stdout.contains("echo mine"), "{setup}: {stdout}");
            assert!(!stdout.contains("command kontor"), "{setup}: {stdout}");
            let after = stdout.split("===COMP===").nth(1).unwrap();
            assert!(!after.contains("shell-init"), "{setup}: {after}");
        }
    } else {
        eprintln!("SKIPPED: fish is not installed; real fish alias guard was not run");
    }
}
