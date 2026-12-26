//! Treat a service answer as data: strip terminal controls, extract the first
//! valid subject, normalize it and bound commit body lines.

use super::super::message::{self, Rules};
use crate::local::git_policy::commit::Initial;

const BODY_LINE_LIMIT: usize = 100;

/// Normalize line endings, strip all terminal control characters and replace
/// tabs with spaces. Newlines survive; everything else non-printable is
/// removed before the answer can reach a terminal or a commit message.
pub(super) fn sanitize_control(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut output = String::with_capacity(normalized.len());
    for character in normalized.chars() {
        match character {
            '\n' => output.push('\n'),
            '\t' => output.push(' '),
            other if other.is_control() => {}
            other => output.push(other),
        }
    }
    output
}

fn strip_code_fences(text: &str) -> String {
    let stripped = text.trim();
    if !stripped.starts_with("```") {
        return stripped.to_owned();
    }
    let lines: Vec<&str> = stripped.lines().collect();
    if lines.len() >= 3 && lines.last().is_some_and(|line| line.trim() == "```") {
        return lines[1..lines.len() - 1].join("\n").trim().to_owned();
    }
    stripped.to_owned()
}

fn strip_line_quotes(line: &str) -> &str {
    line.trim()
        .trim_matches(|character| matches!(character, '`' | '"' | '\''))
        .trim()
}

/// Build a conventional subject bounded by `max_len` characters, truncating
/// the description after the type/scope prefix.
pub(super) fn build_subject_with_limit(
    commit_type: &str,
    scope: Option<&str>,
    breaking: bool,
    description: &str,
    max_len: usize,
) -> String {
    let bang = if breaking { "!" } else { "" };
    let prefix = match scope {
        Some(scope) if !scope.is_empty() => {
            format!("{commit_type}{bang}({scope}): ")
        }
        _ => format!("{commit_type}{bang}: "),
    };
    let prefix_len = prefix.chars().count();
    let Some(allowed) = max_len.checked_sub(prefix_len) else {
        return format!("{prefix}Update");
    };
    if allowed == 0 {
        return format!("{prefix}Update");
    }
    let final_description: String = description.chars().take(allowed).collect();
    let final_description = final_description.trim_end();
    if final_description.is_empty() {
        format!("{prefix}Update")
    } else {
        format!("{prefix}{final_description}")
    }
}

fn parse_lower_word(value: &str) -> Option<usize> {
    let count = value.bytes().take_while(u8::is_ascii_lowercase).count();
    (count > 0).then_some(count)
}

/// Mirror the present command's subject normalization: accept a conventional
/// line, replace an unknown type with the configured fallback, strip trailing
/// periods, apply the initial policy and truncate to the generated subject
/// limit.
pub(super) fn normalize_ai_subject(subject: &str, rules: &Rules) -> Option<String> {
    let trimmed = subject.trim();
    let bytes = trimmed.as_bytes();
    let mut index = parse_lower_word(trimmed)?;
    let kind = &trimmed[..index];
    let mut breaking = false;
    if index < bytes.len() && bytes[index] == b'!' {
        breaking = true;
        index += 1;
    }
    let mut scope: Option<&str> = None;
    if index < bytes.len() && bytes[index] == b'(' {
        let start = index + 1;
        if start >= bytes.len() || !bytes[start].is_ascii_lowercase() {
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
        if end >= bytes.len() || bytes[end] != b')' {
            return None;
        }
        scope = Some(&trimmed[start..end]);
        index = end + 1;
    }
    if index >= bytes.len() || bytes[index] != b':' {
        return None;
    }
    index += 1;
    let whitespace_start = index;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    if index == whitespace_start || index >= bytes.len() {
        return None;
    }
    let description = trimmed[index..].trim();
    if description.is_empty() {
        return None;
    }
    let mut description = description.trim_end_matches('.').trim().to_owned();
    if description.is_empty() {
        description = "Update module".to_owned();
    }
    if rules.summary_initial == Initial::UppercaseAscii {
        let mut characters = description.chars();
        if let Some(first) = characters.next() {
            let upper: String = first.to_uppercase().collect();
            description = format!("{upper}{}", characters.as_str());
        }
    }
    let commit_type = rules.generated_type(kind);
    Some(build_subject_with_limit(
        &commit_type,
        scope,
        breaking,
        &description,
        rules.generated_subject_limit(),
    ))
}

fn strip_disallowed_commit_trailers(message: &str) -> String {
    let filtered: Vec<&str> = message
        .split('\n')
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.to_ascii_lowercase().starts_with("co-authored-by:")
                && !trimmed.starts_with("```")
        })
        .collect();
    let joined = filtered.join("\n");
    let mut cleaned = String::with_capacity(joined.len());
    let mut newline_run = 0usize;
    for character in joined.trim().chars() {
        if character == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                cleaned.push(character);
            }
        } else {
            newline_run = 0;
            cleaned.push(character);
        }
    }
    cleaned
}

fn wrap_line(line: &str, width: usize) -> Vec<String> {
    let mut wrapped = Vec::new();
    let mut current = String::new();
    for word in line.split_whitespace() {
        let word_len = word.chars().count();
        if word_len > width {
            if !current.is_empty() {
                wrapped.push(std::mem::take(&mut current));
            }
            let characters: Vec<char> = word.chars().collect();
            let chunks: Vec<String> = characters
                .chunks(width)
                .map(|chunk| chunk.iter().collect())
                .collect();
            for (index, chunk) in chunks.iter().enumerate() {
                if index + 1 == chunks.len() {
                    current = chunk.clone();
                } else {
                    wrapped.push(chunk.clone());
                }
            }
            continue;
        }
        let current_len = current.chars().count();
        if current_len == 0 {
            current = word.to_owned();
        } else if current_len + 1 + word_len <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            wrapped.push(std::mem::take(&mut current));
            current = word.to_owned();
        }
    }
    if !current.is_empty() {
        wrapped.push(current);
    }
    if wrapped.is_empty() && !line.is_empty() {
        wrapped.push(line.chars().take(width).collect());
    }
    wrapped
}

/// Hard-wrap body lines so no line exceeds the commitlint body limit.
pub(super) fn wrap_commit_body(message: &str) -> String {
    let Some((subject, body)) = message.split_once('\n') else {
        return message.to_owned();
    };
    if body.is_empty() {
        return message.to_owned();
    }
    let mut wrapped_lines = Vec::new();
    for line in body.split('\n') {
        if line.chars().count() <= BODY_LINE_LIMIT {
            wrapped_lines.push(line.to_owned());
        } else {
            wrapped_lines.extend(wrap_line(line, BODY_LINE_LIMIT));
        }
    }
    format!("{subject}\n{}", wrapped_lines.join("\n"))
}

/// Extract the first valid subject line from a service answer, keep the
/// following lines as body, remove disallowed trailers and wrap the body.
pub(super) fn extract_commit_message(
    output: &str,
    rules: &Rules,
    project_key: Option<&str>,
) -> Option<String> {
    let cleaned = sanitize_control(output);
    let fenced = strip_code_fences(&cleaned);
    let lines: Vec<String> = fenced
        .lines()
        .map(|line| line.trim_end().to_owned())
        .collect();
    for index in 0..lines.len() {
        let candidate = strip_line_quotes(&lines[index]);
        if candidate.is_empty() {
            continue;
        }
        let normalized =
            normalize_ai_subject(candidate, rules).unwrap_or_else(|| candidate.to_owned());
        if message::validate_subject_at(
            &normalized,
            rules,
            project_key,
            rules.generated_subject_limit(),
        )
        .is_err()
        {
            continue;
        }
        let mut selected = lines.clone();
        selected[index] = normalized;
        let message = selected[index..].join("\n").trim().to_owned();
        let message = strip_disallowed_commit_trailers(&message);
        if message.is_empty() {
            continue;
        }
        let wrapped = wrap_commit_body(&message);
        if message::validate_subject(&wrapped, rules, project_key).is_ok() {
            return Some(wrapped);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::commit::message::Rules;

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
    fn normalization_replaces_type_strips_period_and_truncates() {
        let rules = rules();
        assert_eq!(
            normalize_ai_subject("unknown(api): update thing.", &rules).as_deref(),
            Some("chore(api): Update thing")
        );
        let mut short = rules.clone();
        short.ai_subject_max_length = 18;
        assert_eq!(
            normalize_ai_subject("feat: A very long description", &short).as_deref(),
            Some("feat: A very long")
        );
    }

    #[test]
    fn extraction_strips_controls_fences_quotes_and_trailers() {
        let rules = rules();
        let answer = "Here is the message:\n```text\n\"feat(ui): add button\"\n\n\x1b[31mBody\x1b[0m line\nCo-Authored-By: Bot <bot@example.invalid>\n```\n";
        let message = extract_commit_message(answer, &rules, Some("EXM")).unwrap();
        assert!(message.starts_with("feat(ui): Add button\n"));
        assert!(message.contains("Body"));
        assert!(!message.contains('\u{1b}'));
        assert!(!message.contains("```"));
        assert!(!message.to_ascii_lowercase().contains("co-authored-by"));
    }

    #[test]
    fn body_lines_wrap_to_one_hundred_characters() {
        let long = "word ".repeat(60);
        let message = wrap_commit_body(&format!("feat: Add body\n\n{long}"));
        for line in message.lines().skip(1) {
            assert!(line.chars().count() <= 100, "{line}");
        }
        let no_space = "x".repeat(250);
        let message = wrap_commit_body(&format!("feat: Add body\n{no_space}"));
        let lines: Vec<&str> = message.lines().skip(1).collect();
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|line| line.chars().count() <= 100));
    }

    #[test]
    fn invalid_tracker_subject_is_rejected_when_no_valid_line_exists() {
        let rules = rules();
        assert!(extract_commit_message("not a commit message", &rules, Some("EXM")).is_none());
        assert_eq!(
            extract_commit_message("EXM-12 Do the thing", &rules, Some("EXM")).as_deref(),
            Some("EXM-12 Do the thing")
        );
    }
}
