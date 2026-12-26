//! Selected Confluence site, space and environment login.

use serde_yaml_ng::Value as Yaml;
use url::Url;

use crate::jira::config::selected_root;

fn read_services(config_dir: Option<&str>) -> Result<serde_yaml_ng::Mapping, String> {
    let root = selected_root(config_dir)?;
    let entry = root
        .join("orchestration/tooling.yml")
        .canonicalize()
        .map_err(|_| {
            "selected config folder has no readable orchestration/tooling.yml".to_owned()
        })?;
    if !entry.starts_with(&root) || !entry.is_file() {
        return Err(
            "orchestration/tooling.yml must be a file inside the selected config folder".to_owned(),
        );
    }
    let text = std::fs::read_to_string(&entry)
        .map_err(|_| "orchestration/tooling.yml cannot be read".to_owned())?;
    let value: Yaml = serde_yaml_ng::from_str(&text)
        .map_err(|_| "invalid orchestration/tooling.yml YAML".to_owned())?;
    value
        .get("services")
        .and_then(Yaml::as_mapping)
        .cloned()
        .ok_or_else(|| "tooling.services is missing".to_owned())
}

fn service(services: &serde_yaml_ng::Mapping, name: &str) -> Option<String> {
    services
        .get(name)
        .and_then(Yaml::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Validate one Confluence address; the error names the source label once.
pub(crate) fn validate_address(raw: &str, label: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(format!("{label} is missing"));
    }
    if raw
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(format!("{label} is not a valid address"));
    }
    let url = Url::parse(raw).map_err(|_| format!("{label} is not a valid address"))?;
    let scheme = url.scheme();
    if scheme != "https" && scheme != "http" {
        return Err(format!(
            "{label} must use HTTPS (only 127.0.0.1 and localhost may use HTTP)"
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{label} must not contain a login or credentials"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(format!("{label} must not contain a query or fragment"));
    }
    let Some(host) = url.host_str() else {
        return Err(format!("{label} is not a valid address"));
    };
    let loopback = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1";
    if scheme == "http" && !loopback {
        return Err(format!(
            "{label} must use HTTPS (only 127.0.0.1 and localhost may use HTTP)"
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// The configured Confluence base URL; `CONFLUENCE_BASE_URL` wins when set.
pub(crate) fn load_base_url(config_dir: Option<&str>) -> Result<String, String> {
    if let Some(value) = env_nonempty("CONFLUENCE_BASE_URL") {
        return validate_address(&value, "CONFLUENCE_BASE_URL");
    }
    let services = read_services(config_dir)?;
    let value = service(&services, "confluence_base_url")
        .ok_or_else(|| "tooling.services.confluence_base_url is missing".to_owned())?;
    validate_address(&value, "tooling.services.confluence_base_url")
}

/// The configured default Confluence space key.
pub(crate) fn load_space(config_dir: Option<&str>) -> Result<String, String> {
    let services = read_services(config_dir)?;
    let value = service(&services, "confluence_space")
        .ok_or_else(|| "tooling.services.confluence_space is missing".to_owned())?;
    if value.len() < 2
        || value.len() > 10
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    {
        return Err(
            "tooling.services.confluence_space must be 2-10 uppercase ASCII letters or digits"
                .to_owned(),
        );
    }
    Ok(value)
}

/// Resolve the Atlassian login from the environment, Confluence pair first.
pub(crate) fn load_credentials() -> Result<(String, String), String> {
    if let (Some(email), Some(token)) = (
        env_nonempty("CONFLUENCE_API_EMAIL"),
        env_nonempty("CONFLUENCE_API_TOKEN"),
    ) {
        return Ok((email, token));
    }
    if let (Some(email), Some(token)) = (env_nonempty("JIRA_EMAIL"), env_nonempty("JIRA_API_TOKEN"))
    {
        return Ok((email, token));
    }
    Err(
        "Confluence credentials not configured. Set CONFLUENCE_API_EMAIL and CONFLUENCE_API_TOKEN, or JIRA_EMAIL and JIRA_API_TOKEN"
            .to_owned(),
    )
}
