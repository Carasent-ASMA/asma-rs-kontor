//! Commit subject rules and body markers.
//!
//! The subject rules come from the selected project's `tooling.yml`
//! (`git.commit_types`, `subject_max_length`, `summary_initial`) when
//! present, with the platform defaults otherwise. Markers and the
//! protected-push notice are appended as their own last paragraphs in the
//! same order the present command uses.

use std::path::Path;

use crate::local::git_policy::commit::{Initial, Settings};

use super::super::checkout::process::read_git;

const DEFAULT_COMMIT_TYPES: &[&str] = &[
    "feat", "fix", "docs", "style", "refactor", "test", "chore", "perf", "ci", "build",
];
const DEFAULT_SUBJECT_MAX_LENGTH: usize = 72;
const DEFAULT_AI_SUBJECT_MAX_LENGTH: usize = 72;

const SKIP_JIRA_KEY_MARKER: &str = "--skip-jira-key";
const FORCE_RELEASE_MARKER: &str = "--force-release";
const SKIP_BUILD_MARKER: &str = "[skip build]";

#[derive(Debug, Clone)]
pub(super) struct Rules {
    pub commit_types: Vec<String>,
    pub subject_max_length: usize,
    pub ai_subject_max_length: usize,
    pub hook_subject_max_length: Option<usize>,
    pub summary_initial: Initial,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            commit_types: DEFAULT_COMMIT_TYPES
                .iter()
                .map(|kind| (*kind).to_owned())
                .collect(),
            subject_max_length: DEFAULT_SUBJECT_MAX_LENGTH,
            ai_subject_max_length: DEFAULT_AI_SUBJECT_MAX_LENGTH,
            hook_subject_max_length: None,
            summary_initial: Initial::UppercaseAscii,
        }
    }
}

impl Rules {
    fn from_settings(settings: Settings) -> Self {
        Self {
            commit_types: settings.commit_types,
            subject_max_length: usize::try_from(settings.subject_max_length.get())
                .unwrap_or(usize::MAX),
            ai_subject_max_length: usize::try_from(settings.ai_subject_max_length.get())
                .unwrap_or(usize::MAX),
            hook_subject_max_length: Some(
                usize::try_from(settings.hook_subject_max_length.get()).unwrap_or(usize::MAX),
            ),
            summary_initial: settings.summary_initial,
        }
    }

    /// Effective length bound for service and heuristic generated subjects.
    pub(super) fn generated_subject_limit(&self) -> usize {
        let mut limit = self.ai_subject_max_length.min(self.subject_max_length);
        if let Some(hook) = self.hook_subject_max_length {
            limit = limit.min(hook);
        }
        limit
    }

    /// The requested type when allowed, otherwise `chore` or the first
    /// configured type.
    pub(super) fn generated_type(&self, candidate: &str) -> String {
        if self.commit_types.iter().any(|kind| kind == candidate) {
            return candidate.to_owned();
        }
        if self.commit_types.iter().any(|kind| kind == "chore") {
            return "chore".to_owned();
        }
        self.commit_types
            .first()
            .cloned()
            .unwrap_or_else(|| "chore".to_owned())
    }

    fn initial_matches(&self, value: &str) -> bool {
        let Some(first) = value.chars().next() else {
            return false;
        };
        match self.summary_initial {
            Initial::UppercaseAscii => first.is_ascii_uppercase(),
            Initial::Any => !first.is_whitespace() && !first.is_control(),
        }
    }
}

/// Read the optional `git` block from `orchestration/tooling.yml`.
pub(super) fn load_rules(config_root: &Path) -> Result<Rules, String> {
    let settings = crate::local::git_policy::commit::load(config_root)
        .map_err(|problem| format!("invalid tooling.yml: {problem}"))?;
    Ok(match settings {
        Some(settings) => Rules::from_settings(settings),
        None => Rules::default(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SubjectKind {
    Conventional,
    TrackerOnly,
}

pub(super) fn first_line(message: &str) -> &str {
    message.split(['\n', '\r']).next().unwrap_or("")
}

fn valid_scope(scope: &str) -> bool {
    let mut bytes = scope.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn tracker_summary<'a>(subject: &'a str, project_key: &str) -> Option<&'a str> {
    let rest = subject.strip_prefix(project_key)?;
    let rest = rest.strip_prefix('-')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = rest[digits..].strip_prefix(' ')?;
    if rest.contains('\r') || rest.contains('\n') {
        return None;
    }
    Some(rest)
}

fn conventional_summary<'a>(subject: &'a str, rules: &Rules) -> Option<&'a str> {
    let type_len = subject
        .bytes()
        .take_while(|byte| byte.is_ascii_lowercase())
        .count();
    if type_len == 0 {
        return None;
    }
    let kind = &subject[..type_len];
    if !rules.commit_types.iter().any(|allowed| allowed == kind) {
        return None;
    }
    let mut rest = &subject[type_len..];
    if let Some(after) = rest.strip_prefix('!') {
        rest = after;
    }
    if let Some(after_paren) = rest.strip_prefix('(') {
        let end = after_paren.find(')')?;
        let scope = &after_paren[..end];
        if !valid_scope(scope) {
            return None;
        }
        rest = &after_paren[end + 1..];
    }
    let summary = rest.strip_prefix(": ")?;
    if summary.is_empty() || summary.starts_with(char::is_whitespace) {
        return None;
    }
    if summary.contains('\r') || summary.contains('\n') {
        return None;
    }
    Some(summary)
}

/// Validate a commit message subject against the selected project rules.
pub(super) fn validate_subject(
    message: &str,
    rules: &Rules,
    project_key: Option<&str>,
) -> Result<SubjectKind, String> {
    validate_subject_at(message, rules, project_key, rules.subject_max_length)
}

/// Validate a subject against a caller's length bound, such as the AI subject
/// limit during answer extraction.
pub(super) fn validate_subject_at(
    message: &str,
    rules: &Rules,
    project_key: Option<&str>,
    max_length: usize,
) -> Result<SubjectKind, String> {
    let subject = first_line(message);
    if subject.is_empty() {
        return Err("Resolved commit message has invalid subject line".to_owned());
    }
    if subject.ends_with('.') {
        return Err("commit subject must not end with a period".to_owned());
    }
    if subject.chars().count() > max_length {
        return Err(format!(
            "commit subject exceeds tooling.git.subject_max_length ({max_length})"
        ));
    }
    let initial_error = if rules.summary_initial == Initial::UppercaseAscii {
        "commit description must start with an uppercase ASCII letter"
    } else {
        "commit description is required"
    };
    if let Some(key) = project_key
        && let Some(summary) = tracker_summary(subject, key)
    {
        if summary.is_empty() || !rules.initial_matches(summary) {
            return Err(initial_error.to_owned());
        }
        return Ok(SubjectKind::TrackerOnly);
    }
    if let Some(summary) = conventional_summary(subject, rules) {
        if !rules.initial_matches(summary) {
            return Err(initial_error.to_owned());
        }
        return Ok(SubjectKind::Conventional);
    }
    Err(format!(
        "Resolved commit message has invalid subject line: expected '<type>(<scope>): <Description>' with a type from [{}] and an uppercase description, or '<KEY>-<number> <Description>'",
        rules.commit_types.join(", ")
    ))
}

fn append_body_marker(message: &str, enabled: bool, marker: &str) -> String {
    if !enabled {
        return message.to_owned();
    }
    if message.lines().any(|line| line.trim() == marker) {
        return message.to_owned();
    }
    let stripped = message.trim_end();
    if stripped.is_empty() {
        return marker.to_owned();
    }
    format!("{stripped}\n\n{marker}")
}

fn git_config_value(repo_path: &Path, key: &str) -> String {
    let result = read_git(repo_path, &["config", "--get", key], false);
    if !result.success() {
        return String::new();
    }
    result.stdout.trim().to_owned()
}

fn git_user_label(repo_path: &Path) -> String {
    let name = git_config_value(repo_path, "user.name");
    if !name.is_empty() {
        return name;
    }
    let email = git_config_value(repo_path, "user.email");
    if !email.is_empty() {
        return email;
    }
    "unknown-user".to_owned()
}

fn protected_push_marker(project_key: Option<&str>) -> String {
    let key = project_key
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .unwrap_or("KONTOR")
        .to_ascii_uppercase();
    format!("[{key}-POLICY]")
}

fn protected_push_notice(message: &str, repo_path: &Path, project_key: Option<&str>) -> String {
    let marker = protected_push_marker(project_key);
    if message.contains(&marker) {
        return message.to_owned();
    }
    let label = git_user_label(repo_path);
    format!(
        "{message}\n\n{marker} --allow-protected-push was used for this commit flow by {label}.\nPushing to protected branches may fail or violate team policy if you are not authorized."
    )
}

pub(super) struct Markers {
    pub skip_jira_key: bool,
    pub force_release: bool,
    pub skip_build: bool,
    pub allow_protected_push: bool,
}

pub(super) fn build_message(
    message: &str,
    markers: &Markers,
    repo_path: &Path,
    project_key: Option<&str>,
) -> String {
    let mut built = append_body_marker(message, markers.skip_jira_key, SKIP_JIRA_KEY_MARKER);
    built = append_body_marker(&built, markers.force_release, FORCE_RELEASE_MARKER);
    built = append_body_marker(&built, markers.skip_build, SKIP_BUILD_MARKER);
    if markers.allow_protected_push {
        built = protected_push_notice(&built, repo_path, project_key);
    }
    built
}

pub(super) fn tracker_warning(subject: &str, project_key: Option<&str>) -> (String, String) {
    let warning = format!(
        "Subject '{subject}' has no conventional type; the shared release gate will not release it"
    );
    let key = project_key.unwrap_or("KEY");
    let hint = format!("Write 'fix: {key}-1234 …' (or feat:/chore:), or add --force-release");
    (warning, hint)
}
