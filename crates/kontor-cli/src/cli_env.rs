//! The optional project login environment file for local commands and helpers.
//!
//! `project.cli.env_file` names one relative file under the project root found
//! by walking up from the selected config folder to the folder holding
//! `project.repository_catalog`. The file is loaded into the process
//! environment before the multi-threaded runtime starts, so local commands
//! (including helper programs) inherit its variables without the person
//! exporting them. Existing process variables always win and values never
//! appear in diagnostics. Fleet `recover`, `show` and `result` invoked from the
//! exact selected saved history snapshot skip this discovery so `kontor-fleet`
//! can decide the snapshot's validity and authority.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use clap::ArgMatches;
use kontor_mcp::LocalOperation;
use serde_yaml_ng::Mapping;

/// The configuration key naming the file.
pub(crate) const SETTING: &str = "project.cli.env_file";
/// The largest login file read, in bytes.
pub(crate) const MAX_BYTES: u64 = 1024 * 1024;

/// Load the selected project's login file for helper dispatch.
///
/// No selected config folder or unreadable project entry skips loading
/// silently; a configured but invalid file is a refused local error.
///
/// # Errors
/// Returns one value-free diagnostic line when the setting or file is invalid.
pub(crate) fn load_for_helper() -> Result<(), String> {
    load_selected(None)
}

/// Load the selected project's login file for one parsed local invocation.
///
/// `help`, completion, `shell-init`, `project-init`, fleet actions on their exact
/// selected saved history snapshot and commands that need no selected config
/// folder never reach the file. A failed selection or unreadable project entry
/// leaves the command to report its own error.
///
/// # Errors
/// Returns one value-free diagnostic line when the setting or file is invalid.
pub(crate) fn load_for_matches(matches: &ArgMatches) -> Result<(), String> {
    let Some((name, sub)) = matches.subcommand() else {
        return Ok(());
    };
    if matches!(name, "shell-init" | "project-init" | "config") {
        return Ok(());
    }
    if crate::commands::EXPLICIT_GROUPS.contains(&name) {
        let flag = config_dir_flag(sub);
        if name == "fleet" && fleet_uses_selected_snapshot(sub, flag.as_deref()) {
            return Ok(());
        }
        return load_selected(flag.as_deref());
    }
    let Some((tool, local)) = crate::commands::resolve(matches) else {
        return Ok(());
    };
    let Some(operation) = tool.local() else {
        return Ok(());
    };
    match operation {
        LocalOperation::ShellInit
        | LocalOperation::ProjectInit
        | LocalOperation::Guidance
        | LocalOperation::FleetPolicyResolve => Ok(()),
        LocalOperation::GitPolicy
        | LocalOperation::GitWorktreeAdd
        | LocalOperation::GitTaskIntegrate => {
            let flag = local.get_one::<String>("config_dir").map(PathBuf::from);
            load_selected(flag.as_deref())
        }
    }
}

/// Whether this fleet action was given the exact selected saved history
/// snapshot and so skip login discovery.
fn fleet_uses_selected_snapshot(matches: &ArgMatches, flag: Option<&Path>) -> bool {
    matches!(
        matches.subcommand(),
        Some((action, _)) if crate::fleet::uses_saved_history_snapshot(action)
    ) && crate::selection::selected_config(flag)
        .is_ok_and(|selected| crate::selection::is_selected_history_snapshot(&selected.root))
}

/// The `--config-dir` value on this command or any nested subcommand.
fn config_dir_flag(matches: &ArgMatches) -> Option<PathBuf> {
    if let Ok(Some(value)) = matches.try_get_one::<String>("config_dir") {
        return Some(PathBuf::from(value));
    }
    let (_, sub) = matches.subcommand()?;
    config_dir_flag(sub)
}

fn load_selected(flag: Option<&Path>) -> Result<(), String> {
    let Ok(selected) = crate::selection::selected_config(flag) else {
        return Ok(());
    };
    let Ok(project) = crate::jira::config::read_project_at(&selected.root) else {
        return Ok(());
    };
    let Some(relative) = env_file_setting(&project)? else {
        return Ok(());
    };
    let root = crate::selection::project_root_at(&selected.root, &project).ok_or_else(|| {
        format!(
            "{SETTING} `{}` cannot be resolved: project.repository_catalog is missing or no project root was found",
            shown(&relative)
        )
    })?;
    let root = root.canonicalize().map_err(|_| {
        format!(
            "{SETTING} `{}` cannot be resolved: project root cannot be read",
            shown(&relative)
        )
    })?;
    let candidate = root.join(&relative);
    let resolved = candidate.canonicalize().map_err(|_| {
        format!(
            "{SETTING} `{}` does not exist or cannot be read",
            shown(&relative)
        )
    })?;
    if !resolved.starts_with(&root) {
        return Err(format!(
            "{SETTING} `{}` escapes the project root",
            shown(&relative)
        ));
    }
    let metadata = fs::metadata(&resolved).map_err(|_| {
        format!(
            "{SETTING} `{}` does not exist or cannot be read",
            shown(&relative)
        )
    })?;
    if !metadata.is_file() {
        return Err(format!(
            "{SETTING} `{}` is not a regular file",
            shown(&relative)
        ));
    }
    if metadata.len() > MAX_BYTES {
        return Err(format!(
            "{SETTING} `{}` is larger than {MAX_BYTES} bytes",
            shown(&relative)
        ));
    }
    let file = File::open(&resolved)
        .map_err(|_| format!("{SETTING} `{}` cannot be read", shown(&relative)))?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| format!("{SETTING} `{}` cannot be read", shown(&relative)))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!(
            "{SETTING} `{}` is larger than {MAX_BYTES} bytes",
            shown(&relative)
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{SETTING} `{}` is not valid UTF-8", shown(&relative)))?;
    let entries =
        parse(&text).map_err(|problem| format!("{SETTING} `{}`: {problem}", shown(&relative)))?;
    apply_entries(&entries);
    Ok(())
}

/// Read the optional `project.cli.env_file` value and validate its path shape.
fn env_file_setting(project: &Mapping) -> Result<Option<String>, String> {
    let Some(cli) = project
        .get("cli")
        .and_then(serde_yaml_ng::Value::as_mapping)
    else {
        return Ok(None);
    };
    let Some(value) = cli.get("env_file") else {
        return Ok(None);
    };
    let Some(value) = value.as_str() else {
        return Err(format!("{SETTING} must be one relative path string"));
    };
    validate_path(value).map_err(|reason| format!("{SETTING} `{}` {reason}", shown(value)))?;
    Ok(Some(value.to_owned()))
}

/// One relative path with normal components only.
fn validate_path(value: &str) -> Result<(), &'static str> {
    if value.is_empty() {
        return Err("must not be empty");
    }
    if value.chars().any(char::is_control) {
        return Err("must not contain control characters");
    }
    if value.starts_with('/') {
        return Err("must be relative, not absolute");
    }
    if value.contains('\\') {
        return Err("must not contain a backslash");
    }
    for part in value.split('/') {
        match part {
            "" => return Err("must contain only normal path components"),
            "." => return Err("must not contain `.`"),
            ".." => return Err("must not contain `..`"),
            _ => {}
        }
    }
    if !Path::new(value)
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("must contain only normal path components");
    }
    Ok(())
}

/// Parse the file into ordered key/value entries and refuse every defect.
fn parse(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, raw) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = match line.strip_prefix("export") {
            Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
            _ => line,
        };
        let Some((key, raw_value)) = line.split_once('=') else {
            return Err(format!(
                "line {line_number}: malformed line (expected KEY=VALUE)"
            ));
        };
        if !valid_key(key) {
            return Err(format!(
                "line {line_number}: invalid key `{}`",
                shown_key(key)
            ));
        }
        if !seen.insert(key.to_owned()) {
            return Err(format!(
                "line {line_number}: duplicate key `{}`",
                shown_key(key)
            ));
        }
        let value = raw_value.trim();
        let value = strip_quotes(value);
        if value.contains('\0') {
            return Err(format!(
                "line {line_number}: key `{}` has a NUL byte in its value",
                shown_key(key)
            ));
        }
        entries.push((key.to_owned(), value.to_owned()));
    }
    Ok(entries)
}

fn valid_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn strip_quotes(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'\'' && last == b'\'') || (first == b'"' && last == b'"') {
            return &value[1..value.len() - 1];
        }
    }
    value
}

/// Escape and bound a path for one diagnostic line.
fn shown(value: &str) -> String {
    let escaped: String = value.chars().flat_map(char::escape_default).collect();
    if escaped.chars().count() > 160 {
        format!("{}...", escaped.chars().take(157).collect::<String>())
    } else {
        escaped
    }
}

/// Escape and bound a key for one diagnostic line.
fn shown_key(key: &str) -> String {
    let escaped: String = key.chars().flat_map(char::escape_default).collect();
    if escaped.chars().count() > 64 {
        format!("{}...", escaped.chars().take(61).collect::<String>())
    } else {
        escaped
    }
}

fn absent_entries(
    entries: &[(String, String)],
    present: impl Fn(&str) -> bool,
) -> Vec<&(String, String)> {
    entries.iter().filter(|(key, _)| !present(key)).collect()
}

/// Add only variables the process environment does not already hold.
///
/// # Safety
/// `main` calls this synchronously before the multi-threaded Tokio runtime is
/// built, so no other thread reads or writes the process environment.
#[allow(unsafe_code)]
fn apply_entries(entries: &[(String, String)]) {
    let missing = absent_entries(entries, |key| std::env::var_os(key).is_some());
    for (key, value) in missing {
        // SAFETY: no worker thread or async task exists yet; see the function contract.
        unsafe {
            std::env::set_var(key, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_export_quotes_spaces_empty_and_crlf() {
        let entries = parse(
            "# comment\r\n\r\nPLAIN=value\r\nexport EXPORTED=works\r\nSINGLE='one two'\r\nDOUBLE=\" spaced value \"\r\nTRIMMED=  padded  \r\nEMPTY=\r\nQUOTED_EMPTY=\"\"\r\nMISMATCHED='value\"\r\n",
        )
        .expect("a valid file");
        assert_eq!(
            entries,
            vec![
                ("PLAIN".to_owned(), "value".to_owned()),
                ("EXPORTED".to_owned(), "works".to_owned()),
                ("SINGLE".to_owned(), "one two".to_owned()),
                ("DOUBLE".to_owned(), " spaced value ".to_owned()),
                ("TRIMMED".to_owned(), "padded".to_owned()),
                ("EMPTY".to_owned(), String::new()),
                ("QUOTED_EMPTY".to_owned(), String::new()),
                ("MISMATCHED".to_owned(), "'value\"".to_owned()),
            ]
        );
    }

    #[test]
    fn rejects_malformed_key_duplicate_and_nul_without_leaking_values() {
        let cases = [
            (
                "JUST_A_SECRET_VALUE\n",
                "line 1: malformed line",
                "JUST_A_SECRET_VALUE",
            ),
            (
                "GOOD=ok\n1BAD=secret-one\n",
                "line 2: invalid key `1BAD`",
                "secret-one",
            ),
            (
                "DUP=first\nDUP=second-secret\n",
                "line 2: duplicate key `DUP`",
                "second-secret",
            ),
            (
                "NUL=\"secret\0value\"\n",
                "line 1: key `NUL` has a NUL byte",
                "secret",
            ),
        ];
        for (text, expected, secret) in cases {
            let error = parse(text).expect_err("a refused file");
            assert!(error.contains(expected), "{error:?}");
            assert!(!error.contains(secret), "{error:?}");
        }
    }

    #[test]
    fn path_rule_accepts_normal_relative_and_refuses_bad_shapes() {
        for accepted in ["tools/cli/.env", "a", "tools/a-b_c.env", "dir/sub/file"] {
            assert!(validate_path(accepted).is_ok(), "{accepted:?}");
        }
        for refused in [
            "",
            "/absolute/file",
            "../parent",
            "a/../b",
            "./local",
            "a/./b",
            ".",
            "..",
            "a\\b",
            "a\nb",
            "a\tb",
            "a/b/",
            "a//b",
        ] {
            assert!(validate_path(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn explicit_environment_entries_are_not_replaced() {
        let entries = parse("KEEP=file\nNEW=loaded\n").expect("a valid file");
        let missing = absent_entries(&entries, |key| key == "KEEP");
        assert_eq!(missing, vec![&("NEW".to_owned(), "loaded".to_owned())]);
    }

    #[test]
    fn only_scoped_fleet_actions_may_skip_login_for_a_selected_snapshot() {
        for action in ["recover", "show", "result"] {
            assert!(
                crate::fleet::uses_saved_history_snapshot(action),
                "{action}"
            );
        }
        for action in ["bind", "apply", "resolve", "dispatch", "authorize-recovery"] {
            assert!(
                !crate::fleet::uses_saved_history_snapshot(action),
                "{action}"
            );
        }
    }
}
