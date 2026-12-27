//! Site values for the Jira write commands, read only from the selected config
//! folder (`tracker/jira.yml` and the files it names).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde_yaml_ng::Value as Yaml;

use super::client::casefold;

#[derive(Debug, Clone)]
pub(crate) struct SiteField {
    pub field_id: String,
    pub options: BTreeMap<String, String>,
    pub names: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SiteIssueType {
    pub name: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SiteConfig {
    pub fields: BTreeMap<String, SiteField>,
    pub issue_types: BTreeMap<String, SiteIssueType>,
    pub defaults: BTreeMap<String, String>,
}

/// Select the config folder and load its Jira site values.
pub(crate) fn load_site(config_dir: Option<&str>) -> Result<SiteConfig, String> {
    let root = super::config::selected_root(config_dir)?;
    load_site_from(&root)
}

pub(crate) fn load_site_from(root: &Path) -> Result<SiteConfig, String> {
    let catalog = read_config_yaml(root, "tracker/jira.yml")?;
    let specs = catalog
        .get("specs")
        .and_then(Yaml::as_sequence)
        .ok_or_else(|| "tracker/jira.yml specs must be a list".to_owned())?;
    let mut field_path: Option<String> = None;
    let mut workflow_path: Option<String> = None;
    let mut workflow_paths: Vec<String> = Vec::new();
    for spec in specs {
        let mapping = spec
            .as_mapping()
            .ok_or_else(|| "tracker/jira.yml spec entries must be mappings".to_owned())?;
        let kind = mapping.get("kind").and_then(Yaml::as_str);
        if kind == Some("ticket_fields") && field_path.is_none() {
            field_path = mapping
                .get("path")
                .and_then(Yaml::as_str)
                .map(str::to_owned);
        }
        if kind == Some("external_workflow") {
            let path = mapping
                .get("path")
                .and_then(Yaml::as_str)
                .ok_or_else(|| "tracker/jira.yml external_workflow spec needs a path".to_owned())?
                .to_owned();
            if workflow_path.is_none() {
                workflow_path = Some(path.clone());
            }
            workflow_paths.push(path);
        }
    }
    let (Some(field_path), Some(workflow_path)) = (field_path, workflow_path) else {
        return Err("tracker/jira.yml needs ticket_fields and external_workflow specs".to_owned());
    };

    let field_source = read_config_yaml(root, &field_path)?;
    let mappings = field_source
        .get("mappings")
        .and_then(Yaml::as_sequence)
        .ok_or_else(|| format!("{field_path} mappings must be a list"))?;
    let mut fields = BTreeMap::new();
    for mapping in mappings {
        let mapping = mapping
            .as_mapping()
            .ok_or_else(|| format!("{field_path} mapping is invalid"))?;
        let key = mapping
            .get("key")
            .and_then(Yaml::as_str)
            .ok_or_else(|| format!("{field_path} mapping is invalid"))?
            .to_owned();
        let external = mapping
            .get("external")
            .and_then(Yaml::as_mapping)
            .ok_or_else(|| format!("{field_path} external mapping is invalid"))?;
        let field_id = external
            .get("field_id")
            .and_then(Yaml::as_str)
            .ok_or_else(|| format!("{field_path} field id/type is invalid"))?
            .to_owned();
        let _field_type = external
            .get("field_type")
            .and_then(Yaml::as_str)
            .ok_or_else(|| format!("{field_path} field id/type is invalid"))?;
        let mut options = BTreeMap::new();
        let mut names = BTreeMap::new();
        let raw_options = match external.get("options") {
            None => &[][..],
            Some(value) => value
                .as_sequence()
                .map(Vec::as_slice)
                .ok_or_else(|| format!("{field_path} field options must be a list"))?,
        };
        for option in raw_options {
            let option = option
                .as_mapping()
                .ok_or_else(|| format!("{field_path} field option is invalid"))?;
            let option_id = option
                .get("id")
                .and_then(Yaml::as_str)
                .ok_or_else(|| format!("{field_path} field option id/name is invalid"))?;
            let name = option
                .get("name")
                .and_then(Yaml::as_str)
                .ok_or_else(|| format!("{field_path} field option id/name is invalid"))?;
            options.insert(casefold(name), option_id.to_owned());
            names.insert(casefold(name), name.to_owned());
        }
        if fields.contains_key(&key) {
            return Err(format!("duplicate Jira field key '{key}'"));
        }
        fields.insert(
            key,
            SiteField {
                field_id,
                options,
                names,
            },
        );
    }

    let mut terminal_actions = BTreeMap::new();
    for path in &workflow_paths {
        let source = if path == &workflow_path {
            read_config_yaml(root, &workflow_path)?
        } else {
            read_config_yaml(root, path)?
        };
        let action = source
            .get("ownership")
            .and_then(Yaml::as_mapping)
            .and_then(|ownership| ownership.get("terminal_action"))
            .and_then(Yaml::as_str);
        if action != Some("preserve") {
            return Err(format!(
                "{path} ownership.terminal_action must be one of ['preserve']"
            ));
        }
        terminal_actions.insert(path.clone(), action.unwrap_or_default().to_owned());
    }
    if terminal_actions
        .values()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != 1
    {
        return Err("tracker external workflows disagree on ownership.terminal_action".to_owned());
    }
    let workflow = read_config_yaml(root, &workflow_path)?;
    let milestones = workflow
        .get("milestones")
        .and_then(Yaml::as_sequence)
        .ok_or_else(|| format!("{workflow_path} milestones must be a list"))?;
    let mut target_by_milestone = BTreeMap::new();
    for item in milestones {
        let item = item
            .as_mapping()
            .ok_or_else(|| format!("{workflow_path} milestone is invalid"))?;
        let milestone = item
            .get("milestone")
            .and_then(Yaml::as_str)
            .ok_or_else(|| format!("{workflow_path} milestone is invalid"))?
            .to_owned();
        let name = item
            .get("target")
            .and_then(Yaml::as_mapping)
            .and_then(|target| target.get("status_name"))
            .and_then(Yaml::as_str)
            .ok_or_else(|| format!("{workflow_path} milestone target is invalid"))?
            .to_owned();
        target_by_milestone.insert(milestone, name);
    }
    let reopen_name = workflow
        .get("reopen")
        .and_then(Yaml::as_mapping)
        .and_then(|reopen| reopen.get("status_name"))
        .and_then(Yaml::as_str)
        .ok_or_else(|| format!("{workflow_path} reopen status is invalid"))?
        .to_owned();
    target_by_milestone.insert("reopen".to_owned(), reopen_name);

    let issue_types_raw = catalog
        .get("issue_types")
        .and_then(Yaml::as_mapping)
        .ok_or_else(|| "tracker/jira.yml issue_types must be a mapping".to_owned())?;
    let mut issue_types = BTreeMap::new();
    for (key, value) in issue_types_raw {
        let key = key
            .as_str()
            .ok_or_else(|| "tracker/jira.yml issue type is invalid".to_owned())?
            .to_owned();
        let value = value
            .as_mapping()
            .ok_or_else(|| "tracker/jira.yml issue type is invalid".to_owned())?;
        let name = value
            .get("name")
            .and_then(Yaml::as_str)
            .ok_or_else(|| format!("tracker/jira.yml issue type '{key}' is invalid"))?
            .to_owned();
        let labels = match value.get("labels") {
            None => Vec::new(),
            Some(labels) => labels
                .as_sequence()
                .ok_or_else(|| format!("tracker/jira.yml issue type '{key}' is invalid"))?
                .iter()
                .map(|label| {
                    label
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("tracker/jira.yml issue type '{key}' is invalid"))
                })
                .collect::<Result<Vec<_>, _>>()?,
        };
        issue_types.insert(key, SiteIssueType { name, labels });
    }

    let target_keys = string_map(&catalog, "sync_status_targets", "sync_status_targets")?;
    for value in target_keys.values() {
        if !target_by_milestone.contains_key(value) {
            return Err(format!("unknown Jira workflow milestone '{value}'"));
        }
    }
    let terminal = catalog
        .get("terminal_status_categories")
        .and_then(Yaml::as_sequence)
        .ok_or_else(|| "terminal_status_categories must be a string list".to_owned())?;
    if terminal.iter().any(|item| item.as_str().is_none()) {
        return Err("terminal_status_categories must be a string list".to_owned());
    }
    let defaults = match catalog.get("defaults") {
        None => BTreeMap::new(),
        Some(defaults) => defaults
            .as_mapping()
            .ok_or_else(|| "tracker defaults must be a string mapping".to_owned())?
            .iter()
            .map(|(key, value)| {
                let key = key
                    .as_str()
                    .ok_or_else(|| "tracker defaults must be a string mapping".to_owned())?;
                let value = value
                    .as_str()
                    .ok_or_else(|| "tracker defaults must be a string mapping".to_owned())?;
                Ok((key.to_owned(), value.to_owned()))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?,
    };
    Ok(SiteConfig {
        fields,
        issue_types,
        defaults,
    })
}

fn string_map(
    source: &Yaml,
    name: &str,
    where_name: &str,
) -> Result<BTreeMap<String, String>, String> {
    let mapping = source
        .get(name)
        .and_then(Yaml::as_mapping)
        .ok_or_else(|| format!("{where_name} must be a string mapping"))?;
    mapping
        .iter()
        .map(|(key, value)| {
            let key = key
                .as_str()
                .ok_or_else(|| format!("{where_name} must be a string mapping"))?;
            let value = value
                .as_str()
                .ok_or_else(|| format!("{where_name} must be a string mapping"))?;
            Ok((key.to_owned(), value.to_owned()))
        })
        .collect()
}

fn read_config_yaml(root: &Path, relative: &str) -> Result<Yaml, String> {
    let path = config_path(root, relative)?;
    if !path.is_file() {
        return Err(format!("project config file is missing: {relative}"));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|_| format!("cannot read project config {relative}"))?;
    let value: Yaml = serde_yaml_ng::from_str(&text)
        .map_err(|_| format!("malformed YAML in project config {relative}"))?;
    if !value.is_mapping() {
        return Err(format!("project config must be a mapping: {relative}"));
    }
    Ok(value)
}

fn config_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let requested = Path::new(relative);
    if requested.is_absolute() {
        return Err(format!(
            "project config reference must be relative: {relative}"
        ));
    }
    if requested
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(format!(
            "project config reference contains '..': {relative}"
        ));
    }
    let root = root
        .canonicalize()
        .map_err(|_| "selected config folder does not exist or cannot be read".to_owned())?;
    let path = root
        .join(requested)
        .canonicalize()
        .map_err(|_| format!("project config file is missing: {relative}"))?;
    if !path.starts_with(&root) {
        return Err(format!(
            "project config reference escapes selected folder: {relative}"
        ));
    }
    Ok(path)
}

impl SiteConfig {
    pub(crate) fn field_id(&self, key: &str) -> Result<&str, String> {
        self.fields
            .get(key)
            .map(|field| field.field_id.as_str())
            .ok_or_else(|| format!("Jira field '{key}' is not configured in tracker/jira.yml"))
    }

    pub(crate) fn option_id(&self, field: &str, label: &str) -> Option<&str> {
        self.fields
            .get(field)?
            .options
            .get(&casefold(label.trim()))
            .map(String::as_str)
    }

    pub(crate) fn valid_labels(&self, field: &str) -> Vec<String> {
        self.fields
            .get(field)
            .map(|field| field.options.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn option_names(&self, field: &str) -> Vec<String> {
        self.fields
            .get(field)
            .map(|field| field.names.values().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn default_product_option_id(&self) -> Result<&str, String> {
        let default = self
            .defaults
            .get("product")
            .ok_or_else(|| "tracker/jira.yml defaults.product is missing".to_owned())?;
        self.option_id("product", default)
            .ok_or_else(|| format!("unknown default Product '{default}' in tracker/jira.yml"))
    }
}
