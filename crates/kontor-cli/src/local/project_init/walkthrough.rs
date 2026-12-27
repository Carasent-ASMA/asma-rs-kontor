//! Gather non-secret project settings before publishing the new folder.
use std::collections::BTreeMap;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component, Path};

use kontor_core::branch::{TrackerKey, valid_base_branch};
use serde_json::{Value, json};

pub(super) type Edits = BTreeMap<&'static str, Vec<u8>>;

pub(super) fn terminal() -> io::Result<Edits> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(io::ErrorKind::NotConnected.into());
    }
    collect(io::stdin().lock(), io::stderr().lock())
}

fn identifier(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        && !s.contains("..")
}

fn absolute(s: &str) -> bool {
    let p = Path::new(s);
    p.is_absolute() && p.file_name().is_some() && !p.components().any(|c| c == Component::ParentDir)
}

fn template(path: &str) -> io::Result<Value> {
    let (_, bytes) = super::FILES
        .iter()
        .find(|(p, _)| *p == path)
        .ok_or(io::ErrorKind::InvalidData)?;
    serde_yaml_ng::from_slice(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn collect(mut input: impl BufRead, mut output: impl Write) -> io::Result<Edits> {
    writeln!(
        output,
        "New project setup. Never enter passwords, tokens or keys here. Type :quit to cancel."
    )?;
    writeln!(
        output,
        "Use separate sign-in tools for GitHub, Jira and OpenCode. Only the folder will be created."
    )?;
    let mut ask = |prompt: &str, valid: fn(&str) -> bool| -> io::Result<String> {
        loop {
            write!(output, "{prompt} > ")?;
            output.flush()?;
            let mut line = String::new();
            if input.read_line(&mut line)? == 0 || line.trim() == ":quit" {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let value = line.trim();
            if value.len() <= 512 && !value.chars().any(char::is_control) && valid(value) {
                return Ok(value.to_owned());
            }
            writeln!(output, "Invalid format. Try again or type :quit.")?;
        }
    };
    let key = ask(
        "Project key (2–10 uppercase letters or digits, starting with a letter)",
        |v| (2..=10).contains(&v.len()) && TrackerKey::parse(&format!("{v}-1")).is_ok(),
    )?;
    let repo = ask("GitHub repository (owner/repo)", |v| {
        v.split_once('/')
            .is_some_and(|(org, name)| identifier(org) && identifier(name))
    })?;
    let (org, name) = repo.split_once('/').ok_or(io::ErrorKind::InvalidData)?;
    let branch = ask("Base branch", valid_base_branch)?;
    let site = ask("Jira hostname only (example.atlassian.net)", |v| {
        v.contains('.')
            && v.split('.')
                .all(|part| identifier(part) && !part.contains('_') && !part.ends_with('-'))
    })?;
    let checkout = ask("Local checkout (absolute path)", absolute)?;
    let cli = ask("Project CLI executable (absolute path)", |v| {
        absolute(v) && v.rsplit('/').next().is_some_and(identifier)
    })?;
    let command = cli.rsplit('/').next().ok_or(io::ErrorKind::InvalidData)?;
    let home = ask(
        "Private directory for local data and logs (absolute path)",
        absolute,
    )?;
    const ENTRY: &str = "orchestration/orchestration.yml";
    const TRACKER: &str = "tracker/jira.yml";
    const HOST: &str = "host.yml";
    let mut entry = template(ENTRY)?;
    let project = &mut entry["project"];
    project["key"] = json!(key);
    project["name"] = json!(name);
    project["resource_roots"]["project"] = json!(repo);
    project["forge"]["organization"] = json!(org);
    project["forge"]["repositories"] = json!([repo]);
    project["forge"]["base_branch"] = json!(branch);
    project["cli"]["command"] = json!(command);
    // An example realm identity must never become the new project's publisher.
    let settings = project.as_object_mut().ok_or(io::ErrorKind::InvalidData)?;
    settings.remove("publication");
    settings.remove("project_id");
    let mut tracker = template(TRACKER)?;
    for config in [&mut project["tracker"], &mut tracker] {
        config["site"] = json!(format!("https://{site}"));
        config["project_key"] = json!(key);
    }
    let mut host = template(HOST)?;
    host["checkouts"]["root"] = json!({
        "path": checkout, "repository": repo, "base_ref": format!("refs/heads/{branch}")
    });
    host["project_cli"] = json!({(command): cli});
    for (field, dir) in [
        ("state_root", "realm"),
        ("data_root", "data"),
        ("pr_desk", "desk"),
        ("worktrees_root", "worktrees"),
        ("paseo_home", "paseo"),
        ("logs", "logs"),
    ] {
        host["paths"][field] = json!(Path::new(&home).join(dir));
    }
    // No inference from a catalog or a default login. Omit unconfirmed slots.
    map_accounts(&mut host, &mut ask)?;
    if !ask(
        "Review the README after creation. Save these settings? [y/N]",
        |v| matches!(v, "" | "y" | "Y" | "n" | "N"),
    )?
    .eq_ignore_ascii_case("y")
    {
        return Err(io::ErrorKind::Interrupted.into());
    }
    [(ENTRY, entry), (HOST, host), (TRACKER, tracker)]
        .into_iter()
        .map(|(file, doc)| {
            let text = serde_yaml_ng::to_string(&doc).map_err(|_| io::ErrorKind::InvalidData)?;
            Ok((file, text.into_bytes()))
        })
        .collect()
}

fn map_accounts(
    host: &mut Value,
    ask: &mut impl FnMut(&str, fn(&str) -> bool) -> io::Result<String>,
) -> io::Result<()> {
    let routes = host["routes"]
        .as_object()
        .ok_or(io::ErrorKind::InvalidData)?
        .clone();
    for (domain, slots) in routes {
        let [only] = slots
            .as_array()
            .ok_or(io::ErrorKind::InvalidData)?
            .as_slice()
        else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let slot = only.as_str().ok_or(io::ErrorKind::InvalidData)?;
        let alias = ask(
            &format!("Verified local alias for {slot} (Enter to skip)"),
            |v| v.is_empty() || identifier(v),
        )?;
        if alias.is_empty() {
            host["routes"]
                .as_object_mut()
                .ok_or(io::ErrorKind::InvalidData)?
                .remove(&domain);
            host["provider_accounts"]
                .as_object_mut()
                .ok_or(io::ErrorKind::InvalidData)?
                .remove(slot);
            continue;
        }
        let reference = ask(
            "Credential reference only (keychain:name or env:NAME)",
            |v| {
                v.split_once(':').is_some_and(|(kind, label)| match kind {
                    "keychain" => label.split('/').all(identifier),
                    "env" => {
                        label
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphabetic)
                            && label
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    }
                    _ => false,
                })
            },
        )?;
        host["provider_accounts"][slot]["native_alias"] = json!(alias);
        host["provider_accounts"][slot]["credential"] = json!(reference);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str =
        "ABC\nteam/demo\nmain\nissues.example.org\n/srv/work tree\n/bin/demo\n/var/lib/demo\n";
    #[test]
    fn prompts_join_settings_and_omit_unconfirmed_accounts() {
        let mut messages = Vec::new();
        let input = format!("bad\n{BASE}opencode\nenv:DEEPSEEK_REF\n\ny\n");
        let edits = collect(input.as_bytes(), &mut messages).unwrap();
        let doc = |p: &str| -> Value { serde_yaml_ng::from_slice(&edits[p]).unwrap() };
        let host = doc("host.yml");
        let entry = doc("orchestration/orchestration.yml");
        let project = &entry["project"];
        let tracker = doc("tracker/jira.yml");
        assert_eq!(project["key"], "ABC");
        assert_eq!(project["tracker"]["site"], "https://issues.example.org");
        assert_eq!(project["tracker"]["site"], tracker["site"]);
        assert_eq!(tracker["project_key"], "ABC");
        assert_eq!(
            project["forge"]["repositories"][0],
            host["checkouts"]["root"]["repository"]
        );
        assert_eq!(host["project_cli"]["demo"], "/bin/demo");
        assert_eq!(host["paths"]["logs"], "/var/lib/demo/logs");
        assert_eq!(host["checkouts"]["root"]["path"], "/srv/work tree");
        assert!(project.get("publication").is_none());
        assert!(host["routes"].get("meta").is_none());
        assert!(host["provider_accounts"].get("opencode-meta").is_none());
        assert_eq!(
            host["provider_accounts"]["opencode-deepseek"]["credential"],
            "env:DEEPSEEK_REF"
        );
        assert!(
            !String::from_utf8(messages)
                .unwrap()
                .contains("DEEPSEEK_REF")
        );
    }

    #[test]
    fn invalid_reference_is_neither_echoed_nor_saved() {
        let mut messages = Vec::new();
        let input = format!(
            "{BASE}opencode\nprivate-canary\nkeychain:team/demo\nopencode\nenv:META_REF\ny\n"
        );
        let edits = collect(input.as_bytes(), &mut messages).unwrap();
        let messages = String::from_utf8(messages).unwrap();
        assert!(messages.contains("Invalid format"));
        assert!(!messages.contains("private-canary"));
        assert_eq!(edits.len(), 3);
        for text in edits.values() {
            assert!(!String::from_utf8_lossy(text).contains("private-canary"));
        }
    }

    #[test]
    fn incomplete_or_declined_setup_never_produces_edits() {
        for rest in ["", ":quit\n", "\n\nn\n", "\n\n\n"] {
            let input = format!("{BASE}{rest}");
            assert_eq!(
                collect(input.as_bytes(), io::sink()).unwrap_err().kind(),
                io::ErrorKind::Interrupted
            );
        }
    }
}
