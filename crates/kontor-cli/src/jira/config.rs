//! Selected project values shared by the Jira commands and branch creation.
//!
//! The tracker site and project key come only from the selected folder's
//! `orchestration/orchestration.yml`; nothing is inferred from the environment
//! or the invocation folder.

use std::path::Path;

use serde_yaml_ng::Value as Yaml;

const ENTRY: &str = "orchestration/orchestration.yml";

/// The selected `project.tracker` values; credentials never live here.
#[derive(Debug, Clone, Default)]
pub(crate) struct TrackerSettings {
    pub site: Option<String>,
    pub project_key: Option<String>,
}

pub(crate) fn load_tracker(config_dir: Option<&str>) -> Result<TrackerSettings, String> {
    let project = read_project(config_dir)?;
    tracker_settings(&project)
}

pub(crate) fn selected_root(config_dir: Option<&str>) -> Result<std::path::PathBuf, String> {
    crate::selection::selected_config_dir(config_dir.map(Path::new))
        .map_err(str::to_owned)?
        .ok_or_else(|| {
            "config folder selection missing: pass --config-dir or set KONTOR_CONFIG_DIR".to_owned()
        })
}

pub(crate) fn read_project(config_dir: Option<&str>) -> Result<serde_yaml_ng::Mapping, String> {
    let root = selected_root(config_dir)?;
    let entry = root.join(ENTRY).canonicalize().map_err(|_| {
        "selected config folder has no readable orchestration/orchestration.yml".to_owned()
    })?;
    if !entry.starts_with(&root) || !entry.is_file() {
        return Err(
            "orchestration/orchestration.yml must be a file inside the selected config folder"
                .to_owned(),
        );
    }
    let text = std::fs::read_to_string(&entry)
        .map_err(|_| "orchestration/orchestration.yml cannot be read".to_owned())?;
    let value: Yaml = serde_yaml_ng::from_str(&text)
        .map_err(|_| "invalid orchestration configuration YAML".to_owned())?;
    if value["schema_version"].as_u64() != Some(1) {
        return Err("unsupported orchestration schema_version".to_owned());
    }
    value
        .get("project")
        .and_then(Yaml::as_mapping)
        .cloned()
        .ok_or_else(|| "orchestration.yml project must be a mapping".to_owned())
}

pub(crate) fn tracker_settings(
    project: &serde_yaml_ng::Mapping,
) -> Result<TrackerSettings, String> {
    let Some(tracker) = project.get("tracker").filter(|value| !value.is_null()) else {
        return Ok(TrackerSettings::default());
    };
    let tracker = tracker
        .as_mapping()
        .ok_or_else(|| "invalid project.tracker".to_owned())?;
    let read = |name: &str| {
        tracker
            .get(name)
            .and_then(Yaml::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    Ok(TrackerSettings {
        site: read("site"),
        project_key: read("project_key"),
    })
}
