//! Prompt template loading and placeholder rendering for generated commit
//! messages.

use std::path::Path;

use super::super::checks;
use super::super::message::Rules;
use super::Settings;
use super::diff;
use crate::local::git_policy::commit::Initial;

pub(super) const DEFAULT_PROMPT: &str = "Generate a conventional commit message.
Follow format: <type>(<scope>): <Description> when scope adds value, otherwise <type>: <Description>
Allowed types: {{ALLOWED_TYPES}}
Optional breaking marker: ! after type
Scope guidance: {{SCOPE_INSTRUCTION}}
Description must start with Capital letter, no period at end, <= {{AI_SUBJECT_MAX_LEN}} chars total.

Build-worthy type guidance:
- Use feat, fix, perf, style, refactor ONLY when changed files include source code
  (.ts, .tsx, .js, .jsx, .py, .go, .rs, .java, .kt) or package.json.
- Use docs for documentation-only changes (.md, .adoc, .rst, docs/ paths).
- Use ci for CI/CD pipeline changes (.github/workflows/, .github/actions/, Makefile, Dockerfile).
- Use build for build-system changes (tsconfig, vite config, pnpm-lock.yaml alone).
- Use test for test-only changes (when only test/spec files are affected).
- Use chore only for truly miscellaneous changes that affect the build output.

Message structure:
1) Subject (required): <type>(<scope>): <Description>
2) Body (optional): short bullet list for multi-area changes
3) Footer (optional): BREAKING CHANGE: ... or Closes #123
If changes are broad (multiple areas/files), include a body with short bullet points.
If relevant, include a footer (for example: BREAKING CHANGE: ... or Closes #123).
Return plain commit message text only (no markdown fences, no commentary).
Repository: {{REPO_NAME}}
Changed files:
{{CHANGED_FILES}}
Diff:
{{DIFF}}
";

const STOCK_TYPES: &[&str] = &[
    "feat", "fix", "docs", "style", "refactor", "test", "chore", "perf", "ci", "build",
];
const LOCKFILES: &[&str] = &[
    "package-lock.json",
    "package.lock",
    "pnpm-lock.yaml",
    "pnpm.lock",
];
const SCOPE_INSTRUCTION: &str = "Use a short lowercase scope from the changed area, or none.";

/// Resolve a configured prompt file inside the selected config folder.
pub(super) fn load_template(settings: &Settings, config_root: &Path) -> Result<String, String> {
    let Some(relative) = settings.prompt_file.as_deref() else {
        return Ok(DEFAULT_PROMPT.to_owned());
    };
    load_prompt_file(relative, config_root, "commit message")
}

/// Shared contained prompt-file loader for commit messages and work prompts.
pub(crate) fn load_prompt_file(
    relative: &str,
    config_root: &Path,
    label: &str,
) -> Result<String, String> {
    if relative.is_empty()
        || Path::new(relative).is_absolute()
        || relative.contains('\\')
        || relative.chars().any(char::is_control)
        || relative
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(format!(
            "{label} prompt_file must be a relative path inside the config folder"
        ));
    }
    let root = config_root
        .canonicalize()
        .map_err(|_| "config folder cannot be read".to_owned())?;
    let resolved = root
        .join(relative)
        .canonicalize()
        .map_err(|_| format!("{label} prompt_file is missing: {relative}"))?;
    if !resolved.starts_with(&root) || !resolved.is_file() {
        return Err(format!(
            "{label} prompt_file must be inside the config folder"
        ));
    }
    let metadata =
        std::fs::metadata(&resolved).map_err(|_| format!("{label} prompt_file cannot be read"))?;
    if !metadata.is_file() {
        return Err(format!(
            "{label} prompt_file must be inside the config folder"
        ));
    }
    let text = std::fs::read_to_string(&resolved)
        .map_err(|_| format!("{label} prompt_file cannot be read"))?;
    if text.trim().is_empty() {
        return Err(format!("{label} prompt_file is empty"));
    }
    Ok(text)
}

fn prepare_template(mut template: String, rules: &Rules) -> String {
    let stock = rules.commit_types.len() == STOCK_TYPES.len()
        && rules
            .commit_types
            .iter()
            .zip(STOCK_TYPES)
            .all(|(kind, stock)| kind == stock);
    if !stock
        && let Some(start) = template.find("Build-worthy type guidance:")
        && let Some(end) = template[start..].find("Message structure:")
    {
        template.replace_range(start..start + end, "");
    }
    if rules.summary_initial == Initial::Any {
        template = template.replace(
            "Description must start with Capital letter",
            "Description required",
        );
    }
    template
}

pub(super) fn display_name(bytes: &[u8]) -> String {
    checks::display_path(bytes)
}

pub(super) fn lockfile(path: &[u8]) -> bool {
    let text = String::from_utf8_lossy(path);
    let name = text.rsplit('/').next().unwrap_or(&text);
    LOCKFILES.contains(&name)
}

pub(super) struct BuiltPrompt {
    pub text: String,
    pub tree: String,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_prompt(
    repo: &Path,
    repo_name: &str,
    rules: &Rules,
    selection: &checks::Selection,
    include_unstaged: bool,
    old_head: Option<&str>,
    settings: &Settings,
    config_root: &Path,
) -> Result<BuiltPrompt, String> {
    let template = prepare_template(load_template(settings, config_root)?, rules);
    let changed_files = selection
        .chosen
        .iter()
        .take(100)
        .map(|path| format!("- {}", display_name(path)))
        .collect::<Vec<_>>()
        .join("\n");
    let mut diff_paths = Vec::new();
    let mut excluded_lockfiles = Vec::new();
    for path in &selection.chosen {
        if lockfile(path) {
            excluded_lockfiles.push(display_name(path));
        } else {
            diff_paths.push(path.clone());
        }
    }
    let snapshot = diff::snapshot(repo, selection, include_unstaged, &diff_paths, old_head)?;
    let budget = diff::apply_budget(&snapshot.diff);
    let mut sections = Vec::new();
    let retained = budget.retained.trim();
    if !retained.is_empty() {
        sections.push(retained.to_owned());
    }
    if !excluded_lockfiles.is_empty() {
        let mut note =
            vec!["Excluded lockfile diff content (file names retained above):".to_owned()];
        note.extend(excluded_lockfiles.iter().map(|path| format!("- {path}")));
        sections.push(note.join("\n"));
    }
    let summary = diff::compact_summary(&budget.omitted);
    if !summary.is_empty() {
        sections.push(summary);
    }
    let diff_payload = sections.join("\n\n");
    let allowed = rules.commit_types.join(", ");
    let text = template
        .replace("{{SCOPE_INSTRUCTION}}", SCOPE_INSTRUCTION)
        .replace("{{REPO_NAME}}", repo_name)
        .replace("{{ALLOWED_TYPES}}", &allowed)
        .replace(
            "{{AI_SUBJECT_MAX_LEN}}",
            &rules.generated_subject_limit().to_string(),
        )
        .replace("{{CHANGED_FILES}}", &changed_files)
        .replace("{{DIFF}}", &diff_payload);
    Ok(BuiltPrompt {
        text,
        tree: snapshot.tree,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_prompt_has_all_placeholders_and_one_scope_sentence() {
        for placeholder in [
            "{{REPO_NAME}}",
            "{{ALLOWED_TYPES}}",
            "{{AI_SUBJECT_MAX_LEN}}",
            "{{CHANGED_FILES}}",
            "{{DIFF}}",
            "{{SCOPE_INSTRUCTION}}",
        ] {
            assert!(DEFAULT_PROMPT.contains(placeholder), "{placeholder}");
        }
        assert!(!DEFAULT_PROMPT.contains("Dynamic scope candidates"));
        assert!(DEFAULT_PROMPT.ends_with('\n'));
    }

    #[test]
    fn custom_type_list_removes_stock_guidance() {
        let rules = Rules {
            commit_types: vec!["fix".to_owned(), "feat".to_owned()],
            ..Rules::default()
        };
        let rendered = prepare_template(DEFAULT_PROMPT.to_owned(), &rules);
        assert!(!rendered.contains("Build-worthy type guidance:"));
        assert!(rendered.contains("Message structure:"));
    }

    #[test]
    fn lockfiles_are_matched_by_exact_file_name_only() {
        assert!(lockfile(b"package-lock.json"));
        assert!(lockfile(b"shared/app/package-lock.json"));
        assert!(lockfile(b"pnpm-lock.yaml"));
        assert!(lockfile(b"docs/pnpm.lock"));
        assert!(!lockfile(b"package-lock.json.bak"));
        assert!(!lockfile(b"my-package-lock.json"));
        assert!(!lockfile(b"pnpm-lock.yaml.old"));
    }

    #[test]
    fn prompt_file_outside_config_folder_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(temp.path().join("outside.txt"), "secret prompt").unwrap();
        std::fs::write(config.join("inside.txt"), "inside prompt").unwrap();
        let settings = Settings {
            prompt_file: Some("../outside.txt".to_owned()),
            ..Settings::default()
        };
        let error = load_template(&settings, &config).unwrap_err();
        assert!(error.contains("inside the config folder"));
        let settings = Settings {
            prompt_file: Some(
                temp.path()
                    .join("outside.txt")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..Settings::default()
        };
        assert!(load_template(&settings, &config).is_err());
        let settings = Settings {
            prompt_file: Some("inside.txt".to_owned()),
            ..Settings::default()
        };
        assert_eq!(load_template(&settings, &config).unwrap(), "inside prompt");
    }
}
