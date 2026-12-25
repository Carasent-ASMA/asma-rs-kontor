//! Pull-request facts and the merge publication contract.

use serde_json::Value;

use crate::output::ExitClass;

use super::commit;
use super::config::BranchSettings;
use super::gh;

pub(super) struct PullRequestFacts {
    pub number: i64,
    pub url: String,
    pub title: String,
    pub head_ref: String,
    pub head_sha: String,
    pub base_ref: String,
    pub state: String,
    pub is_draft: bool,
    pub body: String,
}

pub(super) struct PolicyContext<'a> {
    pub base_branch: &'a str,
    pub branch_settings: &'a BranchSettings,
    pub project_key: Option<&'a str>,
}

pub(super) fn short_sha(sha: &str) -> String {
    let short: String = sha.chars().take(12).collect();
    gh::safe_text(&short)
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn matches_word(chars: &[(usize, char)], word: &str, ignore_case: bool) -> bool {
    if chars.len() < word.len() {
        return false;
    }
    word.chars().enumerate().all(|(index, expected)| {
        let actual = chars[index].1;
        if ignore_case {
            actual.eq_ignore_ascii_case(&expected)
        } else {
            actual == expected
        }
    })
}

fn matches_separator(character: char) -> bool {
    matches!(character, ' ' | '-')
}

fn match_hold_at(chars: &[(usize, char)], words: &[&str], ignore_case: bool) -> Option<usize> {
    let mut index = 0;
    for (position, word) in words.iter().enumerate() {
        if position > 0 {
            let separator = chars.get(index)?.1;
            if !matches_separator(separator) {
                return None;
            }
            index += 1;
        }
        if !matches_word(&chars[index..], word, ignore_case) {
            return None;
        }
        index += word.len();
    }
    match chars.get(index) {
        None => Some(index),
        Some((_, character)) if !is_word(*character) => Some(index),
        Some(_) => None,
    }
}

fn find_hold(text: &str, ignore_case: bool) -> Option<String> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (index, (byte, _)) in chars.iter().enumerate() {
        if index > 0 && is_word(chars[index - 1].1) {
            continue;
        }
        let patterns: [&[&str]; 2] = [&["DO", "NOT", "MERGE"], &["REVIEW", "ONLY"]];
        for words in patterns {
            if let Some(length) = match_hold_at(&chars[index..], words, ignore_case) {
                let end = chars[index + length - 1].0 + chars[index + length - 1].1.len_utf8();
                return Some(text[*byte..end].to_owned());
            }
        }
    }
    None
}

fn wip_title(title: &str) -> bool {
    let Some((index, _)) = title
        .char_indices()
        .find(|(_, character)| is_word(*character))
    else {
        return false;
    };
    let mut chars = title[index..].chars();
    for expected in ['w', 'i', 'p'] {
        match chars.next() {
            Some(character) if character.eq_ignore_ascii_case(&expected) => {}
            _ => return false,
        }
    }
    match chars.next() {
        None => true,
        Some(character) => !is_word(character),
    }
}

fn hold_marker(facts: &PullRequestFacts) -> Option<String> {
    if wip_title(&facts.title) {
        return Some("title starts with WIP".to_owned());
    }
    if let Some(found) = find_hold(&facts.title, true) {
        return Some(format!("'{found}' in the title"));
    }
    if let Some(found) = find_hold(&facts.body, false) {
        return Some(format!("'{found}' in the body"));
    }
    None
}

pub(super) fn require_mergeable_facts(
    facts: &PullRequestFacts,
    policy: &PolicyContext<'_>,
) -> Option<ExitClass> {
    if facts.state != "OPEN" || facts.is_draft {
        let state = if facts.state.is_empty() {
            "unknown".to_owned()
        } else {
            gh::safe_text(&facts.state).to_lowercase()
        };
        commit::error(format!(
            "Merge blocked by policy: PR #{} is {}{}",
            facts.number,
            state,
            if facts.is_draft { " and a draft" } else { "" }
        ));
        return Some(ExitClass::Unexpected);
    }
    if let Some(marker) = hold_marker(facts) {
        commit::error(format!(
            "Merge blocked by policy: PR #{} carries a hold ({}); resolve the hold and edit the PR first",
            facts.number,
            gh::safe_text(&marker)
        ));
        return Some(ExitClass::Unexpected);
    }
    if facts.base_ref != policy.base_branch {
        commit::error(format!(
            "Merge blocked by policy: PR #{} targets '{}', not '{}' (base_branch_not_default)",
            facts.number,
            gh::safe_text(&facts.base_ref),
            gh::safe_text(policy.base_branch)
        ));
        return Some(ExitClass::Unexpected);
    }
    if let Err(problem) =
        commit::policy_branch(&facts.head_ref, policy.branch_settings, policy.project_key)
    {
        commit::error(format!(
            "Merge blocked by policy: branch '{}' refused ({problem})",
            gh::safe_text(&facts.head_ref)
        ));
        for line in commit::policy_hints(policy.branch_settings, policy.project_key) {
            commit::say(line);
        }
        return Some(ExitClass::Unexpected);
    }
    if let Err(problem) = commit::policy_title(
        &facts.head_ref,
        &facts.title,
        policy.branch_settings,
        policy.project_key,
    ) {
        commit::error(format!(
            "Merge blocked by policy: title '{}' refused ({problem})",
            gh::safe_text(&facts.title)
        ));
        let expected = commit::policy_release_title(&facts.head_ref).unwrap_or_else(|| {
            format!(
                "{}-<number> <description>",
                policy.project_key.unwrap_or("KEY")
            )
        });
        commit::say(format!(
            "Fix it first: gh pr edit {} --title '{expected}'",
            gh::safe_text(&facts.url)
        ));
        for line in commit::policy_hints(policy.branch_settings, policy.project_key) {
            commit::say(line);
        }
        return Some(ExitClass::Unexpected);
    }
    if facts.head_sha.chars().count() != 40 {
        commit::error(format!(
            "Merge blocked by policy: PR #{} reports no head commit",
            facts.number
        ));
        return Some(ExitClass::Unexpected);
    }
    None
}

pub(super) fn parse_facts(stdout: &str) -> Option<PullRequestFacts> {
    let payload: Value = serde_json::from_str(stdout).ok()?;
    let object = payload.as_object()?;
    let text = |name: &str| {
        object
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    Some(PullRequestFacts {
        number: object.get("number").and_then(Value::as_i64).unwrap_or(0),
        url: text("url"),
        title: text("title"),
        head_ref: text("headRefName"),
        head_sha: text("headRefOid"),
        base_ref: text("baseRefName"),
        state: text("state"),
        is_draft: object
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        body: text("body"),
    })
}
