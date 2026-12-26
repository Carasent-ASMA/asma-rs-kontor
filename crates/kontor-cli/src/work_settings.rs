//! Project settings for workspace shortcuts and work-start prompts.
//!
//! Every value comes from the selected config folder's
//! `orchestration/orchestration.yml`. Missing optional blocks keep the
//! documented defaults (`project.workspaces` is `workspaces` and
//! `project.work_prompt.field_title` is `Start text`).

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_yaml_ng::Value as Yaml;

use crate::git::{CommitMessageSettings, commit_message_settings, valid_relative_path};
use crate::jira::config::{TrackerSettings, read_project, selected_root, tracker_settings};

pub(crate) const DEFAULT_WORKSPACES_FOLDER: &str = "workspaces";
pub(crate) const DEFAULT_FIELD_TITLE: &str = "Start text";

#[derive(Debug, Clone)]
pub(crate) struct WorkPromptSettings {
    pub service: Option<String>,
    pub prompt_file: Option<String>,
    /// Effective service user variable after falling back to commit_message.
    pub user_env: Option<String>,
    /// Effective service token variable after falling back to commit_message.
    pub token_env: Option<String>,
    pub field: Option<String>,
    pub field_title: String,
    pub design_note: Option<String>,
    pub leave_out: BTreeSet<String>,
}

impl Default for WorkPromptSettings {
    fn default() -> Self {
        Self {
            service: None,
            prompt_file: None,
            user_env: None,
            token_env: None,
            field: None,
            field_title: DEFAULT_FIELD_TITLE.to_owned(),
            design_note: None,
            leave_out: BTreeSet::new(),
        }
    }
}

impl WorkPromptSettings {
    /// Reuse the shared commit-message service settings and client.
    pub(crate) fn service_settings(&self) -> CommitMessageSettings {
        CommitMessageSettings {
            service: self.service.clone(),
            prompt_file: self.prompt_file.clone(),
            user_env: self.user_env.clone(),
            token_env: self.token_env.clone(),
        }
    }
}

pub(crate) struct PromptProject {
    pub root: PathBuf,
    pub project: serde_yaml_ng::Mapping,
    pub tracker: TrackerSettings,
    pub settings: WorkPromptSettings,
}

pub(crate) fn load_prompt_project(config_dir: Option<&str>) -> Result<PromptProject, String> {
    let project = read_project(config_dir)?;
    let root = selected_root(config_dir)?;
    let tracker = tracker_settings(&project)?;
    let settings = parse_work_prompt(&project)?;
    Ok(PromptProject {
        root,
        project,
        tracker,
        settings,
    })
}

pub(crate) fn workspaces_folder(project: &serde_yaml_ng::Mapping) -> Result<String, String> {
    match project.get("workspaces") {
        None | Some(Yaml::Null) => Ok(DEFAULT_WORKSPACES_FOLDER.to_owned()),
        Some(value) => {
            let folder = value
                .as_str()
                .map(str::trim)
                .filter(|value| valid_relative_path(value))
                .ok_or_else(|| "invalid project.workspaces".to_owned())?;
            Ok(folder.to_owned())
        }
    }
}

pub(crate) fn parse_work_prompt(
    project: &serde_yaml_ng::Mapping,
) -> Result<WorkPromptSettings, String> {
    let Some(value) = project.get("work_prompt").filter(|value| !value.is_null()) else {
        let mut settings = WorkPromptSettings::default();
        apply_env_fallback(project, &mut settings)?;
        return Ok(settings);
    };
    let mapping = value
        .as_mapping()
        .ok_or_else(|| "invalid project.work_prompt".to_owned())?;
    let read_text = |name: &str| -> Result<Option<String>, String> {
        match mapping.get(name) {
            None | Some(Yaml::Null) => Ok(None),
            Some(value) => {
                let text = value
                    .as_str()
                    .ok_or_else(|| format!("invalid project.work_prompt.{name}"))?;
                if text.chars().any(char::is_control) {
                    return Err(format!("invalid project.work_prompt.{name}"));
                }
                let trimmed = text.trim();
                Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
            }
        }
    };
    let service = read_text("service")?;
    let prompt_file = read_text("prompt_file")?;
    let user_env = read_text("user_env")?;
    let token_env = read_text("token_env")?;
    let field = read_text("field")?;
    let field_title = read_text("field_title")?.unwrap_or_else(|| DEFAULT_FIELD_TITLE.to_owned());
    let design_note = match mapping.get("design_note") {
        None | Some(Yaml::Null) => None,
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| "invalid project.work_prompt.design_note".to_owned())?;
            if text
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
            {
                return Err("invalid project.work_prompt.design_note".to_owned());
            }
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
    };
    let leave_out = match mapping.get("leave_out") {
        None | Some(Yaml::Null) => BTreeSet::new(),
        Some(value) => {
            let rows = value
                .as_sequence()
                .ok_or_else(|| "invalid project.work_prompt.leave_out".to_owned())?;
            let mut keys = BTreeSet::new();
            for row in rows {
                let key = row
                    .as_str()
                    .map(str::trim)
                    .filter(|key| {
                        !key.is_empty()
                            && !key.chars().any(char::is_control)
                            && !key.chars().any(char::is_whitespace)
                    })
                    .ok_or_else(|| "invalid project.work_prompt.leave_out".to_owned())?;
                keys.insert(key.to_owned());
            }
            keys
        }
    };
    let mut settings = WorkPromptSettings {
        service,
        prompt_file,
        user_env,
        token_env,
        field,
        field_title,
        design_note,
        leave_out,
    };
    apply_env_fallback(project, &mut settings)?;
    Ok(settings)
}

fn apply_env_fallback(
    project: &serde_yaml_ng::Mapping,
    settings: &mut WorkPromptSettings,
) -> Result<(), String> {
    if settings.user_env.is_some() && settings.token_env.is_some() {
        return Ok(());
    }
    let fallback = commit_message_settings(project)?;
    if settings.user_env.is_none() {
        settings.user_env = fallback.user_env.filter(|value| !value.trim().is_empty());
    }
    if settings.token_env.is_none() {
        settings.token_env = fallback.token_env.filter(|value| !value.trim().is_empty());
    }
    Ok(())
}

/// Environment variable names holding Jira, Confluence or service logins, read
/// leniently so unrelated config mistakes never stop a child process from being
/// scrubbed.
pub(crate) fn secret_env_names(project: &serde_yaml_ng::Mapping) -> Vec<String> {
    let mut names: Vec<String> = [
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        "JIRA_TOKEN",
        "CONFLUENCE_API_EMAIL",
        "CONFLUENCE_API_TOKEN",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    for block in ["work_prompt", "commit_message"] {
        let Some(mapping) = project.get(block).and_then(Yaml::as_mapping) else {
            continue;
        };
        for key in ["user_env", "token_env"] {
            if let Some(name) = mapping
                .get(key)
                .and_then(Yaml::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                && !names.iter().any(|existing| existing == name)
            {
                names.push(name.to_owned());
            }
        }
    }
    names
}
