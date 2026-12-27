//! Optional checkpoint rules from the selected project's tooling settings.

use std::{fs, io::ErrorKind, num::NonZeroU64, path::Path};

use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) commit_types: Vec<String>,
    pub(crate) subject_max_length: NonZeroU64,
    pub(crate) ai_subject_max_length: NonZeroU64,
    pub(crate) hook_subject_max_length: NonZeroU64,
    pub(crate) summary_initial: Initial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Initial {
    UppercaseAscii,
    Any,
}

pub(crate) fn load(root: &Path) -> Result<Option<Settings>, &'static str> {
    let path = root.join("orchestration/tooling.yml");
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("unreadable tooling.yml"),
        Ok(_) => {}
    }
    let path = path
        .canonicalize()
        .map_err(|_| "invalid tooling.yml path")?;
    if !path.starts_with(root) || !path.is_file() {
        return Err("tooling.yml must be a file inside config_dir");
    }
    let bytes = fs::read(path).map_err(|_| "unreadable tooling.yml")?;
    let value: Value = serde_yaml_ng::from_slice(&bytes).map_err(|_| "invalid tooling.yml")?;
    let mapping = value.as_mapping().ok_or("invalid tooling.yml")?;
    let Some(git) = mapping.get("git") else {
        return Ok(None);
    };
    if !git.is_mapping() {
        return Err("invalid tooling.git");
    }
    let settings: Settings =
        serde_yaml_ng::from_value(git.clone()).map_err(|_| "invalid tooling.git")?;
    if settings.commit_types.is_empty()
        || settings.commit_types.iter().enumerate().any(|(i, kind)| {
            kind.is_empty()
                || !kind.bytes().all(|byte| byte.is_ascii_lowercase())
                || settings.commit_types[..i].contains(kind)
        })
    {
        return Err("invalid tooling.git.commit_types");
    }
    Ok(Some(settings))
}

impl Settings {
    /// Conventional checkpoints use type, optional !, then optional (scope).
    pub(crate) fn conventional(&self, prefix: &str) -> Result<(), &'static str> {
        let kind = if let Some((kind, tail)) = prefix.split_once('(') {
            let scope = tail.strip_suffix(')').ok_or("invalid commit scope")?;
            if !scope.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                || !scope
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err("invalid commit scope");
            }
            kind
        } else {
            prefix
        };
        let kind = kind.strip_suffix('!').unwrap_or(kind);
        if !self.commit_types.iter().any(|allowed| allowed == kind) {
            return Err("commit type outside tooling.git.commit_types");
        }
        Ok(())
    }

    pub(crate) fn check(&self, subject: &str, summary: &str) -> Result<(), &'static str> {
        if subject.ends_with('.') {
            return Err("commit subject must not end with a period");
        }
        if subject.chars().count() as u64 > self.subject_max_length.get() {
            return Err("commit subject exceeds tooling.git.subject_max_length");
        }
        if matches!(self.summary_initial, Initial::UppercaseAscii)
            && !summary
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
        {
            return Err("invalid tooling.git.summary_initial");
        }
        Ok(())
    }
}
