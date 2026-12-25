//! Pull-request title and body from a branch's real commits.

use std::path::Path;

use super::super::checkout::process;

fn resolve_base_ref(repo_path: &Path, base_branch: &str) -> Option<String> {
    let candidates = [
        format!("origin/{base_branch}"),
        base_branch.to_owned(),
        format!("refs/remotes/origin/{base_branch}"),
    ];
    for candidate in candidates {
        let spec = format!("{candidate}^{{commit}}");
        let result = process::read_git(
            repo_path,
            &["rev-parse", "--verify", "--quiet", &spec],
            false,
        );
        if result.success() && !result.stdout.trim().is_empty() {
            return Some(candidate);
        }
    }
    None
}

/// Subjects of the branch's commits from the base branch, oldest first.
pub(super) fn branch_commit_subjects(repo_path: &Path, base_branch: &str) -> Vec<String> {
    let Some(base_ref) = resolve_base_ref(repo_path, base_branch) else {
        return Vec::new();
    };
    let range = format!("{base_ref}..HEAD");
    let result = process::read_git(
        repo_path,
        &["log", "--reverse", "--format=%s", &range],
        false,
    );
    if !result.success() {
        return Vec::new();
    }
    result
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn strip_conventional_prefix(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while bytes.get(index).is_some_and(u8::is_ascii_lowercase) {
        index += 1;
    }
    if index == 0 {
        return None;
    }
    if bytes.get(index) == Some(&b'!') {
        index += 1;
    }
    if bytes.get(index) == Some(&b'(') {
        let close = text[index + 1..].find(')')? + index + 1;
        let scope = &text[index + 1..close];
        let mut characters = scope.chars();
        let first = characters.next()?;
        if !first.is_ascii_lowercase()
            || !characters.all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
            })
        {
            return None;
        }
        index = close + 1;
    }
    if bytes.get(index) == Some(&b'!') {
        index += 1;
    }
    if bytes.get(index) != Some(&b':') {
        return None;
    }
    let rest = &text[index + 1..];
    let whitespace: usize = rest
        .chars()
        .take_while(|character| character.is_whitespace())
        .map(char::len_utf8)
        .sum();
    if whitespace == 0 {
        return None;
    }
    Some(&rest[whitespace..])
}

fn strip_tracker_prefix(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let &first = bytes.first()?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    let mut index = 1;
    while bytes
        .get(index)
        .is_some_and(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    {
        index += 1;
    }
    if bytes.get(index) != Some(&b'-') {
        return None;
    }
    index += 1;
    let start = index;
    if bytes.get(index) == Some(&b'0') || !bytes.get(index).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == start {
        return None;
    }
    match text[index..].chars().next() {
        None => Some(&text[index..]),
        Some(character) if character.is_whitespace() || ":.,;!?".contains(character) => {
            Some(&text[index..])
        }
        _ => None,
    }
}

pub(super) fn readable_subject_description(subject: Option<&str>) -> String {
    let Some(subject) = subject else {
        return String::new();
    };
    let mut text = subject.trim();
    if let Some(rest) = strip_conventional_prefix(text) {
        text = rest.trim();
    }
    if let Some(rest) = strip_tracker_prefix(text) {
        text = rest.trim();
    }
    text.to_owned()
}

pub(super) fn build_pr_body(subjects: &[String]) -> String {
    let mut lines = vec!["PR created by `kontor git commit --push --create-pr`.".to_owned()];
    if !subjects.is_empty() {
        lines.push(String::new());
        lines.push("Commits:".to_owned());
        for subject in subjects {
            lines.push(format!("- {subject}"));
        }
    }
    lines.join("\n")
}
