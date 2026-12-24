//! Print dynamic completion registration and the optional configured alias.
//!
//! The generated registration calls the installed `kontor` binary on every
//! completion, so the command list is the registry and never a second list.
//! The selected project configuration contributes at most one guarded alias,
//! and only in an interactive shell; scripts keep any program of that name.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use clap_complete::env::{EnvCompleter, Zsh};
use kontor_mcp::ToolSpec;
use serde_json::Value;
use serde_yaml_ng::Value as Yaml;

use crate::KONTOR_COMPLETE;
use crate::output::{self, ExitClass};

const ENTRY: &str = "orchestration/orchestration.yml";
const ALIAS_MARKER: &str = "kontor-shell-init-alias";
const ZSH_FALLBACK_FUNCTION: &str = "_kontor_complete";
const FISH_FALLBACK_FUNCTION: &str = "__kontor_complete";
const ZSH_COMPINIT_GUARD: &str = "\
if ! (( ${+functions[compdef]} )); then
    autoload -Uz compinit && compinit -i
fi
";

/// Render the requested shell setup, or write one diagnostic and no shell code.
pub(super) fn run(_tool: &'static ToolSpec, arguments: &Value) -> ExitClass {
    match render(arguments) {
        Ok(code) => output::emit_plain(&code),
        Err(problem) => {
            output::note(problem);
            ExitClass::Local
        }
    }
}

fn render(arguments: &Value) -> Result<String, &'static str> {
    let shell = arguments["shell"]
        .as_str()
        .ok_or("shell setup needs --shell zsh or fish")?;
    let alias = match selected_config(arguments)? {
        Some(root) => read_alias(&root)?,
        None => None,
    };
    let completer = std::env::current_exe()
        .map_err(|_| "the installed kontor path could not be determined")?
        .into_os_string()
        .into_string()
        .map_err(|_| "the installed kontor path could not be determined")?;
    if completer.is_empty() {
        return Err("the installed kontor path could not be determined");
    }

    let mut code = Vec::new();
    match shell {
        "zsh" => {
            let mut registration = Vec::new();
            Zsh.write_registration(
                KONTOR_COMPLETE,
                "kontor",
                "kontor",
                &completer,
                &mut registration,
            )
            .map_err(|_| "shell completion registration could not be rendered")?;
            code.extend_from_slice(ZSH_COMPINIT_GUARD.as_bytes());
            code.extend_from_slice(&registration);
            append_zsh_path_fallback(&mut code)?;
            if let Some(alias) = alias {
                append_zsh_alias(&mut code, &alias)?;
            }
        }
        "fish" => {
            append_fish_path_fallback(&mut code, &completer)?;
            if let Some(alias) = alias {
                append_fish_alias(&mut code, &alias)?;
            }
        }
        _ => return Err("shell setup supports only zsh and fish"),
    }
    String::from_utf8(code).map_err(|_| "shell completion registration could not be rendered")
}

fn append_zsh_path_fallback(code: &mut Vec<u8>) -> Result<(), &'static str> {
    let rendered = std::str::from_utf8(code)
        .map_err(|_| "shell completion registration could not be rendered")?;
    let function = rendered
        .lines()
        .find_map(|line| {
            line.strip_prefix("function ")
                .and_then(|rest| rest.split_once('('))
                .map(|(name, _)| name.to_owned())
        })
        .ok_or("shell completion registration could not be rendered")?;
    write!(
        code,
        "\nfunction {ZSH_FALLBACK_FUNCTION}() {{\n    {function} \"$@\"\n    if (( ! ${{compstate[nmatches]}} )); then\n        if [[ ${{words[CURRENT]}} == --*=* ]]; then\n            compset -P 1 '*='\n        fi\n        _files\n    fi\n}}\ncompdef {ZSH_FALLBACK_FUNCTION} kontor\n"
    )
    .map_err(|_| "shell completion registration could not be rendered")?;
    Ok(())
}

fn append_zsh_alias(code: &mut Vec<u8>, alias: &str) -> Result<(), &'static str> {
    write!(
        code,
        "\nif [[ -o interactive ]]; then\n    if (( ${{+aliases[{alias}]}} || ${{+galiases[{alias}]}} || ${{+builtins[{alias}]}} || ${{+reswords[(r){alias}]}} )); then\n        print -ru2 -- 'kontor: alias {alias} is already defined; left unchanged'\n    elif (( ${{+functions[{alias}]}} )) && [[ ${{functions[{alias}]}} != *{ALIAS_MARKER}* ]]; then\n        print -ru2 -- 'kontor: alias {alias} is already defined; left unchanged'\n    else\n        function {alias} {{\n            : {ALIAS_MARKER}\n            command kontor \"$@\"\n        }}\n        compdef {ZSH_FALLBACK_FUNCTION} {alias}\n    fi\nfi\n"
    )
    .map_err(|_| "shell completion registration could not be rendered")?;
    Ok(())
}

fn append_fish_path_fallback(code: &mut Vec<u8>, completer: &str) -> Result<(), &'static str> {
    let quoted = fish_quote(completer);
    write!(
        code,
        "function {FISH_FALLBACK_FUNCTION}\n    set -l found ({KONTOR_COMPLETE}=fish {quoted} -- (commandline --current-process --tokenize --cut-at-cursor) (commandline --current-token))\n    if set -q found[1]\n        string join \\n -- $found\n    else\n        __fish_complete_path (commandline --current-token)\n    end\nend\ncomplete --keep-order --exclusive --command kontor --arguments \"({FISH_FALLBACK_FUNCTION})\"\n"
    )
    .map_err(|_| "shell completion registration could not be rendered")?;
    Ok(())
}

fn append_fish_alias(code: &mut Vec<u8>, alias: &str) -> Result<(), &'static str> {
    write!(
        code,
        "\nif status is-interactive\n    if builtin --query {alias}\n        echo 'kontor: alias {alias} is already defined; left unchanged' >&2\n    else if functions -q {alias}\n        if functions {alias} | string match -q -- '*{ALIAS_MARKER}*'\n            function {alias}\n                : {ALIAS_MARKER}\n                command kontor $argv\n            end\n            complete --keep-order --exclusive --command {alias} --arguments \"({FISH_FALLBACK_FUNCTION})\"\n        else\n            echo 'kontor: alias {alias} is already defined; left unchanged' >&2\n        end\n    else\n        function {alias}\n            : {ALIAS_MARKER}\n            command kontor $argv\n        end\n        complete --keep-order --exclusive --command {alias} --arguments \"({FISH_FALLBACK_FUNCTION})\"\n    end\nend\n"
    )
    .map_err(|_| "shell completion registration could not be rendered")?;
    Ok(())
}

fn fish_quote(value: &str) -> String {
    let mut quoted = String::from("'");
    for character in value.chars() {
        if character == '\\' || character == '\'' {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('\'');
    quoted
}

/// Apply the same flag-over-environment selection as the shared config readers.
fn selected_config(arguments: &Value) -> Result<Option<PathBuf>, &'static str> {
    let flag = arguments
        .get("config_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let environment = std::env::var_os("KONTOR_CONFIG_DIR").map(PathBuf::from);
    let Some(selected) = flag
        .or(environment)
        .filter(|path| !path.as_os_str().is_empty())
    else {
        return Ok(None);
    };
    let root = selected
        .canonicalize()
        .map_err(|_| "selected config folder does not exist or cannot be read")?;
    if !root.is_dir() {
        return Err("selected config folder is not a directory");
    }
    Ok(Some(root))
}

fn read_alias(root: &Path) -> Result<Option<String>, &'static str> {
    let entry = root
        .join(ENTRY)
        .canonicalize()
        .map_err(|_| "selected config folder has no readable orchestration/orchestration.yml")?;
    if !entry.starts_with(root) || !entry.is_file() {
        return Err(
            "orchestration/orchestration.yml must be a file inside the selected config folder",
        );
    }
    let text = std::fs::read_to_string(&entry)
        .map_err(|_| "orchestration/orchestration.yml cannot be read")?;
    let value: Yaml =
        serde_yaml_ng::from_str(&text).map_err(|_| "invalid orchestration configuration YAML")?;
    if value["schema_version"].as_u64() != Some(1) {
        return Err("unsupported orchestration schema_version");
    }
    let project = match value.get("project") {
        None | Some(Yaml::Null) => return Ok(None),
        Some(project) => project
            .as_mapping()
            .ok_or("invalid project configuration")?,
    };
    let Some(cli) = project.get("cli").and_then(Yaml::as_mapping) else {
        return Ok(None);
    };
    let Some(alias) = cli.get("alias") else {
        return Ok(None);
    };
    let alias = alias
        .as_str()
        .ok_or("project.cli.alias must match ^[a-z][a-z0-9-]{0,31}$ and must not be kontor")?;
    if !valid_alias(alias) {
        return Err("project.cli.alias must match ^[a-z][a-z0-9-]{0,31}$ and must not be kontor");
    }
    Ok(Some(alias.to_owned()))
}

/// One lowercase, shell-safe alias name; `kontor` is the binary itself.
fn valid_alias(alias: &str) -> bool {
    let bytes = alias.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && alias != "kontor"
}

#[cfg(test)]
mod tests {
    use super::valid_alias;

    #[test]
    fn alias_names_follow_the_closed_lowercase_rule() {
        for accepted in ["a", "example", "example-cli", "a0-z9", &"a".repeat(32)] {
            assert!(valid_alias(accepted), "{accepted}");
        }
        for refused in [
            "",
            "kontor",
            "Kontor",
            "Example",
            "1example",
            "-example",
            "example_cli",
            "example.cli",
            "example cli",
            "example\n",
            "example/command",
            "a;rm",
            &"a".repeat(33),
        ] {
            assert!(!valid_alias(refused), "{refused:?}");
        }
    }
}
