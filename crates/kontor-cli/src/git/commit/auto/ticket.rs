//! Keep the branch ticket key and Jira issue type in generated subjects.

use kontor_jira::{JiraReadError, JiraReadFailure};

use crate::async_run::{Interrupted, run_future, run_future_interruptible};
use crate::git::checkout::process::interrupted;
use crate::jira::client::{ClientSettings, build_client, safe_text};
use crate::jira::config::TrackerSettings;

use super::super::message::{self, Rules};
use super::super::report;
use super::answer::build_subject_with_limit;
use super::{Generated, GeneratedMessage};

const KEY_FIT_REFUSAL: &str = "Commit subject limit cannot fit the complete tracker key";

struct ParsedSubject {
    generated_type: Option<String>,
    breaking: bool,
    description: String,
}

enum LookupOutcome {
    Type(Option<&'static str>),
    Unavailable(String),
    Interrupted,
}

/// Map a Jira issue type name to a commit type; `None` when it names none.
pub(super) fn commit_type_for_issue_type(issue_type: &str) -> Option<&'static str> {
    let normalized = issue_type.trim().to_lowercase();
    if normalized.contains("bug") {
        Some("fix")
    } else if normalized.contains("story") || normalized.contains("feature") {
        Some("feat")
    } else if normalized.contains("task") || normalized.contains("chore") {
        Some("chore")
    } else {
        None
    }
}

fn parse_conventional(subject: &str) -> Option<ParsedSubject> {
    let bytes = subject.as_bytes();
    let type_len = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_lowercase())
        .count();
    if type_len == 0 {
        return None;
    }
    let mut index = type_len;
    let breaking = bytes.get(index) == Some(&b'!');
    if breaking {
        index += 1;
    }
    if bytes.get(index) == Some(&b'(') {
        let start = index + 1;
        if !bytes.get(start).is_some_and(u8::is_ascii_lowercase) {
            return None;
        }
        let mut end = start + 1;
        while end < bytes.len()
            && (bytes[end].is_ascii_lowercase()
                || bytes[end].is_ascii_digit()
                || bytes[end] == b'-')
        {
            end += 1;
        }
        if bytes.get(end) != Some(&b')') {
            return None;
        }
        index = end + 1;
    }
    if bytes.get(index) != Some(&b':') {
        return None;
    }
    let after_colon = &subject[index + 1..];
    let description = after_colon.trim_start_matches(char::is_whitespace);
    if description.len() == after_colon.len() || description.is_empty() {
        return None;
    }
    Some(ParsedSubject {
        generated_type: Some(subject[..type_len].to_owned()),
        breaking,
        description: description.to_owned(),
    })
}

fn parse_tracker_only(subject: &str, project_key: &str) -> Option<ParsedSubject> {
    let prefix = format!("{project_key}-");
    let rest = subject.strip_prefix(&prefix)?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let description = rest[digits..].strip_prefix(' ')?;
    if description.is_empty() {
        return None;
    }
    Some(ParsedSubject {
        generated_type: None,
        breaking: false,
        description: description.to_owned(),
    })
}

fn parse_subject(subject: &str, project_key: &str) -> Option<ParsedSubject> {
    parse_conventional(subject).or_else(|| parse_tracker_only(subject, project_key))
}

fn strip_leading_key(description: &str, issue_key: &str) -> String {
    let Some(rest) = description.strip_prefix(issue_key) else {
        return description.trim().to_owned();
    };
    if rest.is_empty() {
        return String::new();
    }
    let mut cut = 0;
    for (index, character) in rest.char_indices() {
        if character.is_whitespace() || matches!(character, ':' | '.' | ',' | ';' | '!' | '?') {
            cut = index + character.len_utf8();
        } else {
            break;
        }
    }
    if cut == 0 {
        return description.trim().to_owned();
    }
    rest[cut..].trim().to_owned()
}

fn keyed_subject(
    kind: &str,
    breaking: bool,
    description: &str,
    issue_key: &str,
    max_len: usize,
) -> Result<String, String> {
    let bang = if breaking { "!" } else { "" };
    let prefix = format!("{kind}{bang}: ");
    let required = prefix
        .chars()
        .count()
        .saturating_add(issue_key.chars().count());
    if required > max_len {
        return Err(KEY_FIT_REFUSAL.to_owned());
    }
    let combined = format!("{issue_key} {description}");
    let subject = build_subject_with_limit(kind, None, breaking, &combined, max_len);
    Ok(subject.trim_end_matches(['.', ' ']).to_owned())
}

fn client_failure_reason(problem: &str) -> String {
    if problem.contains("JIRA_EMAIL") || problem.contains("JIRA_API_TOKEN") {
        "missing authentication".to_owned()
    } else {
        "missing configuration".to_owned()
    }
}

fn issue_failure_reason(error: &JiraReadError) -> String {
    match error.failure {
        JiraReadFailure::Malformed | JiraReadFailure::Oversized => "invalid response".to_owned(),
        JiraReadFailure::Timeout => "timeout".to_owned(),
        JiraReadFailure::Transport => "network error".to_owned(),
        JiraReadFailure::Credential => "missing authentication".to_owned(),
        JiraReadFailure::Configuration => "missing configuration".to_owned(),
        _ => match error.status {
            Some(status) => format!("http {status}"),
            None => match error.failure {
                JiraReadFailure::NotFound => "http 404".to_owned(),
                _ => error.detail().to_owned(),
            },
        },
    }
}

fn lookup_issue_type(issue_key: &str, tracker: &TrackerSettings) -> LookupOutcome {
    let client = match build_client(tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => return LookupOutcome::Unavailable(client_failure_reason(&problem)),
    };
    match run_future(run_future_interruptible(client.issue(issue_key))) {
        Err(Interrupted) => LookupOutcome::Interrupted,
        Ok(Ok(answer)) => match answer.issue {
            Some(issue) => LookupOutcome::Type(commit_type_for_issue_type(&issue.issue_type)),
            None => LookupOutcome::Unavailable("http 404".to_owned()),
        },
        Ok(Err(error)) => LookupOutcome::Unavailable(issue_failure_reason(&error)),
    }
}

/// Rewrite a generated message with the branch ticket key and Jira issue type.
pub(super) fn apply(
    message: String,
    tree: String,
    branch: &str,
    rules: &Rules,
    project_key: Option<&str>,
    tracker: &TrackerSettings,
) -> Generated {
    let Some(project_key) = project_key else {
        return Generated::Message(GeneratedMessage { message, tree });
    };
    let Some(issue_key) = crate::jira::issue_key_in_branch(branch, project_key) else {
        return Generated::Message(GeneratedMessage { message, tree });
    };
    let parsed = match message.split_once('\n') {
        Some((subject, _)) => parse_subject(subject, project_key),
        None => parse_subject(&message, project_key),
    };
    let Some(parsed) = parsed else {
        return Generated::Message(GeneratedMessage { message, tree });
    };
    if interrupted() {
        return Generated::Interrupted;
    }
    let jira_type = match lookup_issue_type(&issue_key, tracker) {
        LookupOutcome::Type(kind) => kind,
        LookupOutcome::Unavailable(reason) => {
            report::warn(safe_text(&format!(
                "Jira issue type for {issue_key} unavailable ({reason}); keeping the generated commit type"
            )));
            None
        }
        LookupOutcome::Interrupted => return Generated::Interrupted,
    };
    if interrupted() {
        return Generated::Interrupted;
    }
    let description = strip_leading_key(&parsed.description, &issue_key);
    let selected = jira_type.unwrap_or_else(|| parsed.generated_type.as_deref().unwrap_or("chore"));
    let kind = rules.generated_type(selected);
    let keyed = match keyed_subject(
        &kind,
        parsed.breaking,
        &description,
        &issue_key,
        rules.generated_subject_limit(),
    ) {
        Ok(keyed) => keyed,
        Err(problem) => return Generated::Refused(problem),
    };
    let full = match message.split_once('\n') {
        Some((_, body)) => format!("{keyed}\n{body}"),
        None => keyed,
    };
    if let Err(problem) = message::validate_subject(&full, rules, Some(project_key)) {
        return Generated::Refused(format!("Invalid commit message: {problem}"));
    }
    Generated::Message(GeneratedMessage {
        message: full,
        tree,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules {
            commit_types: vec![
                "feat".to_owned(),
                "fix".to_owned(),
                "docs".to_owned(),
                "chore".to_owned(),
            ],
            ..Rules::default()
        }
    }

    #[test]
    fn issue_types_map_to_release_types() {
        let cases = [
            ("Bug", Some("fix")),
            ("bug", Some("fix")),
            ("User Story", Some("feat")),
            ("Story", Some("feat")),
            ("Feature", Some("feat")),
            ("Task", Some("chore")),
            ("Tech tasks", Some("chore")),
            ("Sub-task", Some("chore")),
            ("Chore", Some("chore")),
            ("Epic", None),
            ("", None),
        ];
        for (issue_type, expected) in cases {
            assert_eq!(
                commit_type_for_issue_type(issue_type),
                expected,
                "{issue_type}"
            );
        }
    }

    #[test]
    fn keyed_subject_drops_scope_keeps_bang_and_never_cuts_the_key() {
        let rules = rules();
        assert_eq!(
            keyed_subject("fix", false, "Update module", "EXM-9174", 72).unwrap(),
            "fix: EXM-9174 Update module"
        );
        assert_eq!(
            keyed_subject("fix", true, "X", "EXM-1", 72).unwrap(),
            "fix!: EXM-1 X"
        );
        let limit = "fix: EXM-12 Fix a.".chars().count();
        assert_eq!(
            keyed_subject("fix", false, "Fix a. Then b", "EXM-12", limit).unwrap(),
            "fix: EXM-12 Fix a"
        );
        let exact = "fix: EXM-12".chars().count();
        assert_eq!(
            keyed_subject("fix", false, "Update", "EXM-12", exact).unwrap(),
            "fix: EXM-12"
        );
        assert_eq!(
            keyed_subject("fix", false, "Update", "EXM-12", exact - 1).unwrap_err(),
            KEY_FIT_REFUSAL
        );
        let short = keyed_subject("fix", false, "Update module", "EXM-12", exact + 5).unwrap();
        assert!(short.chars().count() <= exact + 5);
        assert!(short.starts_with("fix: EXM-12 "));
        assert!(message::validate_subject(&short, &rules, Some("EXM")).is_ok());
    }

    #[test]
    fn leading_key_is_removed_only_when_it_is_not_a_longer_key() {
        for (subject, expected) in [
            ("fix: EXM-12", "fix: EXM-12"),
            ("fix: EXM-12.", "fix: EXM-12"),
            ("fix: EXM-12!", "fix: EXM-12"),
            ("fix(cli): EXM-12", "fix: EXM-12"),
            ("fix: EXM-12, Fix x", "fix: EXM-12 Fix x"),
            ("fix: EXM-12: Fix x", "fix: EXM-12 Fix x"),
            ("fix: EXM-12; Fix x", "fix: EXM-12 Fix x"),
            ("fix: EXM-12? Fix x", "fix: EXM-12 Fix x"),
            ("fix: EXM-12 Fix x", "fix: EXM-12 Fix x"),
            ("fix: EXM-123 Fix x", "fix: EXM-12 EXM-123 Fix x"),
        ] {
            let parsed = parse_conventional(subject).unwrap();
            let description = strip_leading_key(&parsed.description, "EXM-12");
            let keyed = keyed_subject("fix", false, &description, "EXM-12", 72).unwrap();
            assert_eq!(keyed, expected, "{subject}");
        }
    }

    #[test]
    fn generated_type_is_kept_without_jira_and_tracker_only_gets_a_type() {
        let rules = rules();
        assert_eq!(
            keyed_subject("docs", false, "Update guide", "EXM-1", 72).unwrap(),
            "docs: EXM-1 Update guide"
        );
        let tracker = parse_subject("EXM-9174 Update x", "EXM").unwrap();
        assert_eq!(tracker.generated_type, None);
        assert_eq!(tracker.description, "Update x");
        let tracker_other = parse_subject("EXM-1 Update x", "EXM").unwrap();
        assert_eq!(
            keyed_subject(
                &rules.generated_type("feat"),
                false,
                &tracker_other.description,
                "EXM-9174",
                72
            )
            .unwrap(),
            "feat: EXM-9174 Update x"
        );
        assert_eq!(
            keyed_subject(
                &rules.generated_type("fix"),
                false,
                "Update guide",
                "EXM-1",
                72
            )
            .unwrap(),
            "fix: EXM-1 Update guide"
        );
        let limited = Rules {
            commit_types: vec!["docs".to_owned(), "chore".to_owned()],
            ..rules
        };
        assert_eq!(limited.generated_type("fix"), "chore");
    }

    #[test]
    fn other_subjects_are_unchanged() {
        for subject in ["Update things", "Fix: Capital type", "fix:Missing space"] {
            assert!(parse_subject(subject, "EXM").is_none(), "{subject}");
        }
    }
}
