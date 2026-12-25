//! Publication attestation for a push through the Kontor control plane.
//!
//! The decision itself belongs to the `kontor_publication_attest` tool in
//! `kontor-mcp`; this module only supplies the exact publication facts, finds
//! the selected project and applies the surface rule: where Kontor governs the
//! work a refusal or an outage stops the push, on the default surface it warns.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kontor_core::id::ContentHash;
use kontor_mcp::{CallerTier, Envelope};
use serde_json::{Value, json};

use super::super::checkout::process::{display_command, read_git};
use super::{say, warn};

const ATTEST_TIMEOUT: Duration = Duration::from_secs(60);
const NEUTRAL_SURFACE_ENV: &str = "KONTOR_ORCHESTRATION_SURFACE";
const NEUTRAL_STATE_ROOT_ENV: &str = "KONTOR_STATE_ROOT";
const NEUTRAL_PROJECT_ID_ENV: &str = "KONTOR_PROJECT_ID";
const LEGACY_SURFACE_ENV: &str = "ASMA_ORCHESTRATION_SURFACE";
const LEGACY_PROJECT_ID_ENV: &str = "ASMA_KONTOR_PROJECT_ID";

#[derive(Debug)]
enum Decision {
    Accepted {
        attestation_id: Option<String>,
        replayed: bool,
    },
    Refused {
        reasons: Vec<String>,
        attestation_id: Option<String>,
    },
}

#[derive(Debug)]
enum AttestError {
    Unavailable(String),
    Surface(String),
}

fn env_nonempty(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn project_env_name(project_key: Option<&str>, suffix: &str) -> Option<String> {
    project_key
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(|key| format!("{}_{suffix}", key.to_ascii_uppercase()))
}

fn first_env(candidates: Vec<String>) -> Option<(String, String)> {
    let mut seen = Vec::new();
    for name in candidates {
        if seen.contains(&name) {
            continue;
        }
        if let Some(value) = env_nonempty(&name) {
            return Some((name, value));
        }
        seen.push(name);
    }
    None
}

fn surface_env_value(project_key: Option<&str>) -> Option<(String, String)> {
    let mut candidates = vec![NEUTRAL_SURFACE_ENV.to_owned()];
    if let Some(name) = project_env_name(project_key, "ORCHESTRATION_SURFACE") {
        candidates.push(name);
    }
    candidates.push(LEGACY_SURFACE_ENV.to_owned());
    first_env(candidates)
}

fn kontor_governed(project_key: Option<&str>) -> Result<(bool, String), AttestError> {
    if let Some((name, value)) = surface_env_value(project_key) {
        let normalized = value.trim().to_ascii_lowercase();
        return match normalized.as_str() {
            "kontor" | "kontor-governed" => Ok((true, name)),
            "paseo" | "paseo-direct" => Ok((false, name)),
            other => Err(AttestError::Surface(format!(
                "{name}={other}; expected paseo or kontor"
            ))),
        };
    }
    let seated = std::env::var_os("KONTOR_AUTH").is_some_and(|value| !value.is_empty());
    Ok((seated, NEUTRAL_SURFACE_ENV.to_owned()))
}

fn state_root(project_key: Option<&str>) -> PathBuf {
    let mut candidates = vec![NEUTRAL_STATE_ROOT_ENV.to_owned()];
    if let Some(name) = project_env_name(project_key, "STATE_ROOT") {
        candidates.push(name);
    }
    if let Some((_, value)) = first_env(candidates) {
        return PathBuf::from(value);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    match project_key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => home
            .join(".local/state/kontor")
            .join(key.to_ascii_lowercase()),
        None => home.join(".local/state/kontor"),
    }
}

fn realm_configured(root: &Path) -> bool {
    root.join("credentials.json").is_file()
}

fn project_id_env(project_key: Option<&str>) -> Option<String> {
    let mut candidates = vec![NEUTRAL_PROJECT_ID_ENV.to_owned()];
    if let Some(name) = project_env_name(project_key, "KONTOR_PROJECT_ID") {
        candidates.push(name);
    }
    if let Some(name) = project_env_name(project_key, "PROJECT_ID") {
        candidates.push(name);
    }
    candidates.push(LEGACY_PROJECT_ID_ENV.to_owned());
    first_env(candidates).map(|(_, value)| value)
}

fn parse_remote_url(url: &str) -> Option<(String, String)> {
    let value = url.trim();
    if let Some(scheme) = value.find("://") {
        let rest = &value[scheme + 3..];
        let (authority, path) = rest.split_once('/')?;
        let host_port = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        let host = if host_port.starts_with('[') {
            host_port
                .split_once(']')
                .map(|(host, _)| format!("{host}]"))
                .unwrap_or_else(|| host_port.to_owned())
        } else {
            host_port
                .split_once(':')
                .map_or(host_port, |(host, _)| host)
                .to_owned()
        };
        if host.is_empty() || path.is_empty() {
            return None;
        }
        return Some((host, path.to_owned()));
    }
    if let Some((left, path)) = value.split_once(':')
        && let Some((_, host)) = left.rsplit_once('@')
        && !host.is_empty()
        && !host.contains('/')
        && !path.is_empty()
    {
        return Some((host.to_owned(), path.to_owned()));
    }
    None
}

fn github_repo(repo_path: &Path, remote: Option<&str>, verbose: bool) -> Option<String> {
    let mut candidates: Vec<&str> = remote.into_iter().collect();
    for fallback in ["origin", "github"] {
        if !candidates.contains(&fallback) {
            candidates.push(fallback);
        }
    }
    for remote in candidates {
        if remote.is_empty() {
            continue;
        }
        let args = ["remote", "get-url", remote];
        if verbose {
            say(display_command(repo_path, &args));
        }
        // Read the URL without verbose output: a remote URL may carry a
        // password, and even a safe URL is not needed in the transcript.
        let result = read_git(repo_path, &args, false);
        if !result.success() {
            continue;
        }
        let url = result.stdout.trim();
        if !url.is_empty() {
            return parse_github_slug(url);
        }
    }
    None
}

fn parse_github_slug(url: &str) -> Option<String> {
    let (host, path) = parse_remote_url(url)?;
    let host = host.to_ascii_lowercase();
    if host != "github.com" && host != "www.github.com" {
        return None;
    }
    let trimmed = path.trim_matches('/');
    let slug = trimmed
        .strip_suffix(".git")
        .unwrap_or(trimmed)
        .trim_matches('/');
    if slug.is_empty() || !slug.contains('/') {
        return None;
    }
    Some(slug.to_owned())
}

fn idempotency_key(repository: &str, branch: &str, sha: &str) -> String {
    let material = format!("{repository}\n{branch}\n{sha}\n0\n");
    let digest = ContentHash::of(material.as_bytes());
    let short: String = digest.as_str().chars().take(32).collect();
    format!("kontor-cli-publication-{short}")
}

fn envelope_error(envelope: &Envelope) -> String {
    let code = envelope.body.get("code").and_then(Value::as_str);
    let text = envelope
        .body
        .get("message")
        .or_else(|| envelope.body.get("rule"))
        .and_then(Value::as_str);
    let detail = match (code, text) {
        (Some(code), Some(text)) => format!("{code}: {text}"),
        (Some(code), None) => code.to_owned(),
        (None, Some(text)) => text.to_owned(),
        (None, None) => "no answer".to_owned(),
    };
    format!("kontor answered {}: {detail}", envelope.status)
}

fn canonical_text(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

async fn realm_attest(
    state_root: PathBuf,
    workspace_root: Option<PathBuf>,
    project_key: Option<String>,
    repository: String,
    base_branch: String,
    branch: String,
    sha: String,
) -> Result<Decision, AttestError> {
    let dispatcher = kontor_mcp::connect(&state_root, None, CallerTier::Operator)
        .map_err(|error| AttestError::Unavailable(error.to_string()))?;
    let project_id = match project_id_env(project_key.as_deref()) {
        Some(value) => value,
        None => {
            let envelope = dispatcher
                .call("kontor_projects_list", &json!({}))
                .await
                .map_err(|failure| AttestError::Unavailable(failure.to_string()))?;
            if !envelope.is_success() {
                return Err(AttestError::Unavailable(envelope_error(&envelope)));
            }
            let Some(entries) = envelope.body.as_array() else {
                return Err(AttestError::Unavailable(
                    "kontor returned an unexpected project list".to_owned(),
                ));
            };
            let projects: Vec<&serde_json::Map<String, Value>> =
                entries.iter().filter_map(Value::as_object).collect();
            if projects.is_empty() {
                return Err(AttestError::Unavailable(
                    "the Kontor realm has no project".to_owned(),
                ));
            }
            let wanted_root = workspace_root.as_deref().map(canonical_text);
            let matched = wanted_root.as_deref().and_then(|wanted| {
                projects.iter().find_map(|entry| {
                    let root = entry.get("root_path").and_then(Value::as_str)?;
                    if canonical_text(Path::new(root)) != wanted {
                        return None;
                    }
                    entry
                        .get("project_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
            });
            if let Some(id) = matched {
                id
            } else if projects.len() == 1
                && let Some(id) = projects[0].get("project_id").and_then(Value::as_str)
            {
                id.to_owned()
            } else {
                let name = project_env_name(project_key.as_deref(), "PROJECT_ID")
                    .unwrap_or_else(|| NEUTRAL_PROJECT_ID_ENV.to_owned());
                return Err(AttestError::Unavailable(format!(
                    "several Kontor projects exist; set {NEUTRAL_PROJECT_ID_ENV} or {name} to the governing one"
                )));
            }
        }
    };
    let key = idempotency_key(&repository, &branch, &sha);
    let arguments = json!({
        "project_id": project_id,
        "idempotency_key": key,
        "repository": repository,
        "base_branch": base_branch,
        "head_branch": branch,
        "head_sha": sha,
    });
    let envelope = dispatcher
        .call("kontor_publication_attest", &arguments)
        .await
        .map_err(|failure| AttestError::Unavailable(failure.to_string()))?;
    if !envelope.is_success() {
        return Err(AttestError::Unavailable(envelope_error(&envelope)));
    }
    let body = envelope.body.as_object().ok_or_else(|| {
        AttestError::Unavailable("kontor returned no publication decision".to_owned())
    })?;
    let accepted = body
        .get("accepted")
        .and_then(Value::as_bool)
        .ok_or_else(|| {
            AttestError::Unavailable("kontor returned no publication decision".to_owned())
        })?;
    let reasons = body
        .get("reasons")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let attestation_id = body
        .get("attestation_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if accepted {
        Ok(Decision::Accepted {
            attestation_id,
            replayed: body
                .get("replayed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    } else {
        Ok(Decision::Refused {
            reasons,
            attestation_id,
        })
    }
}

fn run_realm_attestation(
    state_root: PathBuf,
    workspace_root: Option<PathBuf>,
    project_key: Option<String>,
    repository: String,
    base_branch: String,
    branch: String,
    sha: String,
) -> Result<Decision, AttestError> {
    let future = realm_attest(
        state_root,
        workspace_root,
        project_key,
        repository,
        base_branch,
        branch,
        sha,
    );
    super::super::branch::run_future(async move {
        match tokio::time::timeout(ATTEST_TIMEOUT, future).await {
            Ok(result) => result,
            Err(_) => Err(AttestError::Unavailable(
                "kontor did not answer in time".to_owned(),
            )),
        }
    })
}

/// Ask Kontor to judge and record one push, or stop it where Kontor governs.
#[allow(clippy::too_many_arguments)]
pub(super) fn require_publication_attestation(
    repo_path: &Path,
    remote: &str,
    label: &str,
    branch: &str,
    sha: &str,
    base_branch: Option<&str>,
    project_key: Option<&str>,
    workspace_root: Option<&Path>,
    without_attestation: bool,
    blocked: &str,
    verbose: bool,
) -> Result<(), String> {
    let Some(repository) = github_repo(repo_path, Some(remote), verbose) else {
        say(format!(
            "Remote of {label} is not GitHub; no Kontor attestation"
        ));
        return Ok(());
    };
    if without_attestation {
        warn(format!(
            "Publishing '{branch}' without a Kontor attestation (--without-attestation); record why in the pull request"
        ));
        return Ok(());
    }
    let state_root = state_root(project_key);
    if !realm_configured(&state_root) {
        say(
            "No Kontor realm is configured on this machine; publication is checked against the local branch grammar only",
        );
        return Ok(());
    }
    let (fail_closed, surface_env) = match kontor_governed(project_key) {
        Ok(value) => value,
        Err(AttestError::Surface(detail)) => {
            return Err(format!(
                "{blocked}: unsupported orchestration surface ({detail})"
            ));
        }
        Err(AttestError::Unavailable(detail)) => {
            return Err(format!("{blocked}: {detail}"));
        }
    };
    let Some(base_branch) = base_branch else {
        return Err(format!("{blocked}: project.forge.base_branch is missing"));
    };
    match run_realm_attestation(
        state_root,
        workspace_root.map(Path::to_path_buf),
        project_key.map(str::to_owned),
        repository,
        base_branch.to_owned(),
        branch.to_owned(),
        sha.to_owned(),
    ) {
        Ok(Decision::Accepted {
            attestation_id,
            replayed,
        }) => {
            let label = if replayed { "replayed" } else { "recorded" };
            say(format!(
                "Kontor attested '{branch}' ({label} {})",
                attestation_id.as_deref().unwrap_or("?")
            ));
            Ok(())
        }
        Ok(Decision::Refused {
            reasons,
            attestation_id,
        }) => {
            let reasons = if reasons.is_empty() {
                "no reason".to_owned()
            } else {
                reasons.join(", ")
            };
            if !fail_closed {
                warn(format!(
                    "Kontor would refuse '{branch}' ({reasons}); publishing anyway (paseo surface; {surface_env}=kontor fails closed)"
                ));
                if let Some(id) = attestation_id {
                    say(format!("Refusal recorded as attestation {id}"));
                }
                return Ok(());
            }
            let mut message = format!("{blocked}: Kontor refused '{branch}' ({reasons})");
            if let Some(id) = attestation_id {
                message.push_str(&format!("\nRefusal recorded as attestation {id}"));
            }
            Err(message)
        }
        Err(AttestError::Unavailable(detail)) => {
            if !fail_closed {
                warn(format!(
                    "Kontor could not attest '{branch}' ({detail}); publishing on the local branch grammar ({surface_env}=kontor fails closed)"
                ));
                return Ok(());
            }
            Err(format!(
                "{blocked}: Kontor could not attest the publication ({detail})"
            ))
        }
        Err(AttestError::Surface(detail)) => Err(format!(
            "{blocked}: unsupported orchestration surface ({detail})"
        )),
    }
}
