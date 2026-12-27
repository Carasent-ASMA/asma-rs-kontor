//! Simple filename-based commit message used directly with
//! `--auto-provider heuristic` and whenever AI generation falls back.

use std::path::Path;

use super::super::checks;
use super::super::message::Rules;
use super::answer::build_subject_with_limit;
use super::diff;

fn normalize_token(token: &str) -> Option<String> {
    let stem = Path::new(token)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(token)
        .trim();
    if stem.is_empty() || stem == "index" || stem == "__init__" {
        return None;
    }
    let mut normalized = String::new();
    let mut previous_lower_or_digit = false;
    for character in stem.chars() {
        if character == '_' || character == ' ' {
            if !normalized.ends_with('-') && !normalized.is_empty() {
                normalized.push('-');
            }
            previous_lower_or_digit = false;
            continue;
        }
        if character.is_ascii_uppercase() && previous_lower_or_digit {
            normalized.push('-');
        }
        if character.is_ascii_alphanumeric() {
            normalized.push(character.to_ascii_lowercase());
            previous_lower_or_digit = character.is_ascii_lowercase() || character.is_ascii_digit();
        } else if !normalized.ends_with('-') && !normalized.is_empty() {
            normalized.push('-');
            previous_lower_or_digit = false;
        }
    }
    let normalized = normalized.trim_matches('-').to_owned();
    if normalized.is_empty() {
        return None;
    }
    let normalized = normalized
        .strip_prefix("use-")
        .filter(|rest| !rest.is_empty())
        .unwrap_or(&normalized)
        .to_owned();
    Some(normalized)
}

fn safe_text(value: &str) -> String {
    super::answer::sanitize_control(value)
        .replace('\n', " ")
        .trim()
        .to_owned()
}

pub(super) fn repo_label(repo_name: &str, root_alias: &str) -> String {
    if matches!(repo_name, "." | "") || repo_name == root_alias {
        return safe_text(root_alias);
    }
    safe_text(repo_name)
}

fn is_docs_path(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    lowered.ends_with(".md")
        || lowered.starts_with("docs/")
        || lowered.contains("/docs/")
        || lowered.ends_with(".adoc")
        || lowered.ends_with(".rst")
}

fn is_config_path(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    matches!(
        name.as_str(),
        ".editorconfig" | ".gitignore" | ".gitattributes" | ".npmrc" | ".nvmrc"
    ) || lowered.ends_with(".yml")
        || lowered.ends_with(".yaml")
        || lowered.ends_with(".json")
        || lowered.ends_with(".toml")
        || lowered.ends_with(".ini")
        || lowered.ends_with(".cfg")
        || lowered.ends_with(".env")
        || lowered.ends_with(".env.example")
        || lowered.ends_with("dockerfile")
        || lowered.contains(".github/")
}

fn is_ci_path(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    lowered.contains("/.github/workflows/")
        || lowered.contains("/.github/actions/")
        || lowered.ends_with("makefile")
        || lowered.contains("jenkinsfile")
        || lowered.contains(".drone")
}

fn is_test_path(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    lowered.contains("test") || lowered.contains("spec") || lowered.ends_with(".snap")
}

fn is_source_path(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    [
        ".ts", ".tsx", ".js", ".jsx", ".py", ".java", ".kt", ".go", ".rs",
    ]
    .iter()
    .any(|suffix| lowered.ends_with(suffix))
}

fn infer_commit_type(paths: &[String], statuses: &[String]) -> &'static str {
    if paths.is_empty() {
        return "chore";
    }
    let docs_only = paths.iter().all(|path| is_docs_path(path));
    let config_or_ci_only = paths
        .iter()
        .all(|path| is_docs_path(path) || is_config_path(path) || is_ci_path(path));
    let has_source = paths.iter().any(|path| is_source_path(path));
    let has_fix_hint = paths.iter().any(|path| {
        let lowered = path.to_ascii_lowercase();
        [
            "fix",
            "bug",
            "hotfix",
            "patch",
            "regression",
            "error",
            "issue",
            "crash",
        ]
        .iter()
        .any(|hint| lowered.contains(hint))
    });
    let has_added_source = paths
        .iter()
        .zip(statuses)
        .any(|(path, status)| status.contains('A') && is_source_path(path) && !is_test_path(path));
    if docs_only {
        return "docs";
    }
    if config_or_ci_only && !has_source {
        return "ci";
    }
    if has_fix_hint {
        return "fix";
    }
    if has_added_source {
        return "feat";
    }
    if !has_source {
        return "chore";
    }
    "chore"
}

fn infer_description(commit_type: &str, label: &str) -> String {
    match commit_type {
        "docs" => format!("Update {label} docs"),
        "ci" => format!("Update {label} CI config"),
        "fix" => format!("Fix {label} behavior"),
        "feat" => format!("Add {label} capability"),
        "build" => format!("Update {label} build config"),
        _ => format!("Update {label} module"),
    }
}

fn valid_scope(scope: &str) -> bool {
    let mut bytes = scope.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn generic_scope(scope: &str) -> bool {
    matches!(
        scope,
        "src" | "lib" | "app" | "server" | "client" | "internal" | "packages" | "pkg"
    )
}

fn simple_scope(paths: &[String]) -> Option<String> {
    let mut candidates = Vec::new();
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() < 2 {
            continue;
        }
        let mut found = None;
        for segment in parts[..parts.len() - 1].iter().rev() {
            let Some(normalized) = normalize_token(segment) else {
                continue;
            };
            if generic_scope(&normalized) || normalized.len() > 24 || !valid_scope(&normalized) {
                continue;
            }
            found = Some(normalized);
            break;
        }
        let found = found?;
        candidates.push(found);
    }
    let first = candidates.first()?.clone();
    candidates
        .iter()
        .all(|candidate| candidate == &first)
        .then_some(first)
}

pub(super) fn generate(
    repo: &Path,
    repo_name: &str,
    root_alias: &str,
    rules: &Rules,
    selection: &checks::Selection,
    include_unstaged: bool,
    old_head: Option<&str>,
) -> Result<(String, String), String> {
    let paths: Vec<String> = selection
        .chosen
        .iter()
        .map(|path| checks::display_path(path))
        .collect();
    let diff_paths: Vec<Vec<u8>> = selection
        .chosen
        .iter()
        .filter(|path| !super::prompt::lockfile(path))
        .cloned()
        .collect();
    let snapshot = diff::snapshot(repo, selection, include_unstaged, &diff_paths, old_head)?;
    let commit_type = rules.generated_type(infer_commit_type(&paths, &selection.chosen_status));
    let label = repo_label(repo_name, root_alias);
    let scope = simple_scope(&paths).filter(|scope| scope != &commit_type);
    let breaking = paths
        .iter()
        .any(|path| path.to_ascii_lowercase().contains("breaking"))
        || snapshot.diff.contains("BREAKING CHANGE")
        || snapshot.diff.contains("BREAKING:");
    let description = infer_description(&commit_type, &label);
    let message = safe_text(&build_subject_with_limit(
        &commit_type,
        scope.as_deref(),
        breaking,
        &description,
        rules.generated_subject_limit(),
    ));
    Ok((message, snapshot.tree))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_use_the_repository_folder_name_as_it_is() {
        assert_eq!(repo_label("one", "root-alias"), "one");
        assert_eq!(repo_label("shared-ui-core", "root-alias"), "shared-ui-core");
        assert_eq!(
            repo_label("sample-app-chat", "root-alias"),
            "sample-app-chat"
        );
        assert_eq!(repo_label("root-alias", "root-alias"), "root-alias");
    }

    #[test]
    fn types_and_descriptions_match_filename_rules() {
        assert_eq!(
            infer_commit_type(&["docs/a.md".to_owned()], &[" M".to_owned()]),
            "docs"
        );
        assert_eq!(
            infer_commit_type(&["src/lib.rs".to_owned()], &["A ".to_owned()]),
            "feat"
        );
        assert_eq!(
            infer_commit_type(&["fix-crash.rs".to_owned()], &[" M".to_owned()]),
            "fix"
        );
        assert_eq!(infer_description("docs", "one"), "Update one docs");
    }

    #[test]
    fn a_shared_non_generic_directory_becomes_the_scope() {
        let paths = vec![
            "src/widgets/a.tsx".to_owned(),
            "src/widgets/b.tsx".to_owned(),
        ];
        assert_eq!(simple_scope(&paths).as_deref(), Some("widgets"));
        let mixed = vec!["src/one/a.tsx".to_owned(), "src/two/b.tsx".to_owned()];
        assert_eq!(simple_scope(&mixed), None);
        let generic = vec!["src/index.ts".to_owned()];
        assert_eq!(simple_scope(&generic), None);
    }
}
