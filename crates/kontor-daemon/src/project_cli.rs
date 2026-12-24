//! Validate the selected `project.cli` block without reading any consumer's state.

use serde_yaml_ng::Value;

/// Accept the documented `project.cli` keys and refuse every other key.
///
/// The block is optional on older published bundles. When it is present its
/// keys are closed: `command`, `verbs`, `operations` and the optional shell
/// `alias`. No configured value enters a refusal.
pub(crate) fn validate(text: &str) -> Result<(), &'static str> {
    let value: Value = serde_yaml_ng::from_str(text).map_err(|_| "invalid project.cli YAML")?;
    let Some(project) = value.get("project") else {
        return Ok(());
    };
    let Some(project) = project.as_mapping() else {
        return Ok(());
    };
    let Some(cli) = project.get("cli") else {
        return Ok(());
    };
    let cli = cli.as_mapping().ok_or("invalid project.cli")?;
    if cli.keys().any(|key| {
        !matches!(
            key.as_str(),
            Some("command" | "verbs" | "operations" | "alias")
        )
    }) {
        return Err("unknown project.cli field");
    }
    if let Some(command) = cli.get("command")
        && !command
            .as_str()
            .is_some_and(|command| !command.trim().is_empty())
    {
        return Err("invalid project.cli.command");
    }
    if let Some(verbs) = cli.get("verbs")
        && !verbs.as_sequence().is_some_and(|verbs| {
            !verbs.is_empty()
                && verbs
                    .iter()
                    .all(|verb| verb.as_str().is_some_and(|verb| !verb.trim().is_empty()))
        })
    {
        return Err("invalid project.cli.verbs");
    }
    if let Some(operations) = cli.get("operations") {
        let operations = operations
            .as_mapping()
            .ok_or("invalid project.cli.operations")?;
        if operations.len() > 1
            || operations.iter().any(|(key, value)| {
                key.as_str() != Some("git-task-integrate") || value.as_str() != Some("kontor")
            })
        {
            return Err("invalid project.cli.operations");
        }
    }
    if let Some(alias) = cli.get("alias") {
        let alias = alias.as_str().ok_or("invalid project.cli.alias")?;
        if !valid_alias(alias) {
            return Err("invalid project.cli.alias");
        }
    }
    Ok(())
}

/// One lowercase, shell-safe alias name; `kontor` names the binary itself.
pub(crate) fn valid_alias(alias: &str) -> bool {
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
    use super::validate;

    fn source(cli: &str) -> String {
        format!("project:\n  key: EXM\n  cli:\n{cli}")
    }

    #[test]
    fn documented_cli_keys_and_the_optional_alias_are_accepted() {
        validate("schema_version: 1\n").unwrap();
        validate(&source("    command: example\n    verbs: [git]\n")).expect("command and verbs");
        validate(&source(
            "    command: example\n    verbs: [git]\n    operations: {git-task-integrate: kontor}\n    alias: example-cli\n",
        ))
        .expect("operations and alias");
        for valid in ["a", "example", "example-cli", "a0-z9", &"a".repeat(32)] {
            validate(&source(&format!(
                "    command: example\n    verbs: [git]\n    alias: {valid}\n"
            )))
            .unwrap_or_else(|error| panic!("{valid}: {error}"));
        }
    }

    #[test]
    fn unknown_cli_keys_and_unsafe_aliases_refuse_without_echoing_values() {
        assert_eq!(
            validate(&source(
                "    command: example\n    verbs: [git]\n    extra-grant-canary: true\n"
            )),
            Err("unknown project.cli field")
        );
        for refused in [
            "kontor",
            "Kontor",
            "1example",
            "-example",
            "example_cli",
            "example cli",
            "a;rm",
            &"a".repeat(33),
        ] {
            let error = validate(&source(&format!(
                "    command: example\n    verbs: [git]\n    alias: '{refused}'\n"
            )))
            .unwrap_err();
            assert_eq!(error, "invalid project.cli.alias", "{refused:?}");
        }
        assert_eq!(
            validate(&source(
                "    command: example\n    verbs: [git]\n    operations: {other: kontor}\n"
            )),
            Err("invalid project.cli.operations")
        );
    }
}
