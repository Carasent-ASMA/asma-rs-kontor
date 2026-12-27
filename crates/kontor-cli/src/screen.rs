//! Terminal safety for text that came from Jira, a service or configuration.
//!
//! Screen text has terminal escape sequences and control bytes removed, and
//! logins are redacted before anything reaches a terminal. Child programs get
//! the configured login variables and copies of their values removed from the
//! environment.

use std::process::Command;

use serde_yaml_ng::Value as Yaml;

use crate::jira::client::base64;
use crate::work_settings::secret_env_names;

/// Remove ANSI/terminal escape sequences and control characters while keeping
/// line breaks and tabs so rendered prompt text stays readable.
pub(crate) fn strip_terminal_controls(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut chars = normalized.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') | Some('P') | Some('^') | Some('_') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{07}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        match character {
            '\n' | '\t' => out.push(character),
            other if other.is_control() => {}
            other => out.push(other),
        }
    }
    out
}

/// One safe terminal line: controls become spaces and newlines do not split
/// the diagnostic.
pub(crate) fn safe_line(text: &str) -> String {
    strip_terminal_controls(text)
        .chars()
        .map(|character| match character {
            '\n' | '\t' => ' ',
            other if other.is_control() => ' ',
            other => other,
        })
        .collect()
}

#[derive(Clone, Default)]
pub(crate) struct SecretSet {
    names: Vec<String>,
    values: Vec<String>,
    redactions: Vec<String>,
}

impl SecretSet {
    pub(crate) fn for_project(project: &serde_yaml_ng::Mapping) -> Self {
        let mut names = secret_env_names(project);
        if !names.iter().any(|name| name == "KONTOR_AUTH") {
            names.push("KONTOR_AUTH".to_owned());
        }
        let mut token_names = vec![
            "JIRA_API_TOKEN".to_owned(),
            "JIRA_TOKEN".to_owned(),
            "KONTOR_AUTH".to_owned(),
            "CONFLUENCE_API_TOKEN".to_owned(),
        ];
        for block in ["work_prompt", "commit_message"] {
            if let Some(token_env) = project
                .get(block)
                .and_then(Yaml::as_mapping)
                .and_then(|mapping| mapping.get("token_env"))
                .and_then(Yaml::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                && !token_names
                    .iter()
                    .any(|existing| existing.as_str() == token_env)
            {
                token_names.push(token_env.to_owned());
            }
        }
        let mut set = Self {
            names,
            ..Self::default()
        };
        for name in set.names.clone() {
            if let Ok(value) = std::env::var(&name) {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if token_names
                    .iter()
                    .any(|token| token.as_str() == name.as_str())
                {
                    set.add_secret(trimmed);
                    set.add_secret(value.as_str());
                } else {
                    set.add_child_value(trimmed);
                    set.add_child_value(value.as_str());
                }
            }
        }
        // Default basic Jira and Confluence login forms.
        set.add_pair("JIRA_EMAIL", "JIRA_API_TOKEN");
        set.add_pair("CONFLUENCE_API_EMAIL", "CONFLUENCE_API_TOKEN");
        let commit_user = block_env(project, "commit_message", "user_env");
        let commit_token = block_env(project, "commit_message", "token_env");
        let prompt_user = block_env(project, "work_prompt", "user_env").or(commit_user);
        let prompt_token = block_env(project, "work_prompt", "token_env").or(commit_token);
        let pairs: Vec<(Option<&str>, Option<&str>)> =
            vec![(commit_user, commit_token), (prompt_user, prompt_token)];
        for (user, token) in pairs {
            if let Some(token) = token {
                set.add_pair(user.unwrap_or("JIRA_EMAIL"), token);
            }
        }
        set.finish();
        set
    }

    fn add_pair(&mut self, user_name: &str, token_name: &str) {
        if user_name.is_empty() || token_name.is_empty() {
            return;
        }
        let raw_user = std::env::var(user_name).unwrap_or_default();
        let raw_user = raw_user.trim().to_owned();
        let token = std::env::var(token_name).unwrap_or_default();
        let token = token.trim().to_owned();
        let normalized = raw_user
            .split_once('@')
            .map(|(before, _)| before.trim())
            .unwrap_or(raw_user.as_str())
            .to_owned();
        if !raw_user.is_empty() {
            self.add_child_value(&raw_user);
            self.add_child_value(&normalized);
        }
        if token.is_empty() {
            return;
        }
        self.add_secret(&token);
        if raw_user.is_empty() || normalized.is_empty() {
            return;
        }
        let mut joined = vec![format!("{normalized}:{token}")];
        if raw_user != normalized {
            joined.push(format!("{raw_user}:{token}"));
        }
        for credentials in joined {
            self.add_secret(&credentials);
            let encoded = base64(credentials.as_bytes());
            self.add_secret(&encoded);
            self.add_secret(&format!("Bearer {encoded}"));
            self.add_secret(&format!("Basic {encoded}"));
        }
    }

    fn add_child_value(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        if !self.values.iter().any(|existing| existing == value) {
            self.values.push(value.to_owned());
        }
    }

    fn add_secret(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        self.add_child_value(value);
        if !self.redactions.iter().any(|existing| existing == value) {
            self.redactions.push(value.to_owned());
        }
    }

    fn finish(&mut self) {
        self.redactions
            .sort_by_key(|value| std::cmp::Reverse(value.chars().count()));
    }

    pub(crate) fn redact(&self, text: &str) -> String {
        let mut result = text.to_owned();
        for secret in &self.redactions {
            result = result.replace(secret.as_str(), "[redacted]");
        }
        result
    }

    /// Make screen-safe text with logins removed.
    pub(crate) fn screen(&self, text: &str) -> String {
        self.redact(&strip_terminal_controls(text))
    }

    /// Make one screen-safe line with logins removed.
    pub(crate) fn line(&self, text: &str) -> String {
        self.redact(&safe_line(text))
    }

    /// Remove every configured login variable, every Jira/Confluence/AI login
    /// family and any variable whose value is or contains a configured login
    /// value or credential form from one child process.
    pub(crate) fn scrub_command(&self, command: &mut Command) {
        for (key, value) in std::env::vars_os() {
            let Some(name) = key.to_str() else {
                continue;
            };
            let secret_name = self.names.iter().any(|candidate| candidate == name)
                || name.starts_with("JIRA_")
                || name.starts_with("ASMA_AI_");
            let value_text = value.to_str();
            let secret_value = value_text.is_some_and(|value| {
                !value.is_empty()
                    && (self.values.iter().any(|secret| secret == value)
                        || self
                            .redactions
                            .iter()
                            .any(|secret| value.contains(secret.as_str())))
            });
            if secret_name || secret_value {
                command.env_remove(key);
            }
        }
    }
}

fn block_env<'a>(project: &'a serde_yaml_ng::Mapping, block: &str, key: &str) -> Option<&'a str> {
    project
        .get(block)
        .and_then(Yaml::as_mapping)
        .and_then(|mapping| mapping.get(key))
        .and_then(Yaml::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
}
