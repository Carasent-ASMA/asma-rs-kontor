//! One-state diff snapshot and prompt diff budget.
//!
//! The snapshot copies the repository index into a private temporary index
//! and object directory. Only selected worktree paths are added to that copy,
//! so the diff describes exactly what this commit will record and never picks
//! up unrelated changes in the folder.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::super::checks;
use super::FILES_CHANGED;

pub(super) const DIFF_MAX_TOTAL_BYTES: usize = 500_000;
pub(super) const DIFF_MAX_FILE_BYTES: usize = 100_000;
pub(super) const DIFF_SUMMARY_MAX_BYTES: usize = 40_000;
pub(super) const DIFF_MAX_HUNKS_PER_FILE: usize = 5;

#[derive(Debug, Clone)]
pub(super) struct Section {
    pub path: String,
    pub text: String,
}

#[derive(Debug)]
pub(super) struct Budget {
    pub retained: String,
    pub omitted: Vec<Section>,
}

fn section_path(header: &str) -> String {
    if let Some(index) = header.rfind("\"b/") {
        let rest = &header[index + 3..];
        if let Some(end) = rest.rfind('"') {
            return rest[..end].to_owned();
        }
    }
    if let Some(index) = header.rfind(" b/") {
        return header[index + 3..].trim().to_owned();
    }
    header
        .strip_prefix("diff --git ")
        .unwrap_or(header)
        .trim()
        .to_owned()
}

fn split_sections(diff: &str) -> Vec<Section> {
    let mut sections = Vec::new();
    let mut current_lines = String::new();
    let mut current_path = String::new();
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            if !current_lines.is_empty() {
                sections.push(Section {
                    path: current_path,
                    text: std::mem::take(&mut current_lines),
                });
            }
            current_path = section_path(line.trim_end());
        }
        current_lines.push_str(line);
    }
    if !current_lines.is_empty() {
        sections.push(Section {
            path: current_path,
            text: current_lines,
        });
    }
    sections
}

pub(super) fn apply_budget(diff: &str) -> Budget {
    let mut retained = String::new();
    let mut retained_bytes = 0usize;
    let mut omitted = Vec::new();
    for section in split_sections(diff) {
        let size = section.text.len();
        if size > DIFF_MAX_FILE_BYTES || retained_bytes + size > DIFF_MAX_TOTAL_BYTES {
            omitted.push(section);
            continue;
        }
        retained.push_str(&section.text);
        retained_bytes += size;
    }
    Budget { retained, omitted }
}

fn hunk_contexts(section: &str) -> Vec<String> {
    let mut contexts = Vec::new();
    for line in section.lines() {
        if !line.starts_with("@@ ") {
            continue;
        }
        let Some(end) = line[3..].find(" @@") else {
            continue;
        };
        let mut context = line[3 + end + 3..].trim();
        if let Some(rest) = context.strip_prefix(' ') {
            context = rest.trim();
        }
        if !context.is_empty() && !contexts.iter().any(|known| known == context) {
            contexts.push(context.chars().take(120).collect());
        }
    }
    contexts
}

pub(super) fn compact_summary(omitted: &[Section]) -> String {
    if omitted.is_empty() {
        return String::new();
    }
    let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
    for section in omitted {
        let path = if section.path.is_empty() {
            "unknown file".to_owned()
        } else {
            section.path.clone()
        };
        let entry = match grouped.iter_mut().find(|(known, _)| known == &path) {
            Some((_, contexts)) => contexts,
            None => {
                grouped.push((path, Vec::new()));
                &mut grouped.last_mut().expect("just pushed").1
            }
        };
        for context in hunk_contexts(&section.text) {
            if !entry.contains(&context) {
                entry.push(context);
            }
        }
    }
    let mut lines =
        vec!["Excluded large diff content (file names and changed symbols retained):".to_owned()];
    for (path, contexts) in grouped {
        let mut candidate = vec![format!("- {path} (large diff omitted)")];
        for context in contexts.iter().take(DIFF_MAX_HUNKS_PER_FILE) {
            candidate.push(format!("  - {context}"));
        }
        let mut combined = lines.clone();
        combined.extend(candidate.iter().cloned());
        if combined.join("\n").len() > DIFF_SUMMARY_MAX_BYTES {
            lines.push("- ... (summary truncated)".to_owned());
            break;
        }
        lines.extend(candidate);
    }
    lines.join("\n")
}

#[cfg(unix)]
fn os_arg(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt as _;
    OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn os_arg(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

fn run_git(
    repo: &Path,
    args: &[OsString],
    envs: &[(&'static str, OsString)],
    input: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let mut command = crate::git::gitcmd::write(repo);
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not run git: {error}"))?;
    let stdin = input.map(|bytes| {
        let mut pipe = child.stdin.take().expect("piped stdin");
        let bytes = bytes.to_vec();
        std::thread::spawn(move || {
            use std::io::Write as _;
            let _ = pipe.write_all(&bytes);
        })
    });
    let output = child
        .wait_with_output()
        .map_err(|error| format!("git failed: {error}"))?;
    if let Some(thread) = stdin {
        let _ = thread.join();
    }
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if detail.is_empty() {
            "git command failed".to_owned()
        } else {
            detail
        });
    }
    Ok(output.stdout)
}

struct PrivateIndex {
    _directory: tempfile::TempDir,
    index: PathBuf,
    objects: PathBuf,
    alternate: PathBuf,
}

impl PrivateIndex {
    fn envs(&self) -> Vec<(&'static str, OsString)> {
        vec![
            ("GIT_INDEX_FILE", self.index.clone().into_os_string()),
            (
                "GIT_OBJECT_DIRECTORY",
                self.objects.clone().into_os_string(),
            ),
            (
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                self.alternate.clone().into_os_string(),
            ),
        ]
    }
}

pub(super) struct DiffSnapshot {
    pub tree: String,
    pub diff: String,
}

fn paths_to_add(
    repo: &Path,
    envs: &[(&'static str, OsString)],
    paths: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, String> {
    let mut present = Vec::new();
    let mut missing = Vec::new();
    for path in paths {
        let full = repo.join(PathBuf::from(os_arg(path)));
        match std::fs::symlink_metadata(&full) {
            Ok(_) => present.push(path.clone()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(path.clone());
            }
            Err(_) => present.push(path.clone()),
        }
    }
    if missing.is_empty() {
        return Ok(present);
    }
    let mut args = vec![
        OsString::from("--literal-pathspecs"),
        OsString::from("ls-files"),
        OsString::from("-z"),
        OsString::from("--cached"),
        OsString::from("--"),
    ];
    args.extend(missing.iter().map(|path| os_arg(path)));
    let indexed = run_git(repo, &args, envs, None)?;
    let indexed: Vec<&[u8]> = indexed
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect();
    for path in missing {
        if indexed.contains(&path.as_slice()) {
            present.push(path);
        }
    }
    Ok(present)
}

fn snapshot_with_paths(
    repo: &Path,
    selection: &checks::Selection,
    include_unstaged: bool,
    include_paths: &[Vec<u8>],
    old_head: Option<&str>,
) -> Result<DiffSnapshot, String> {
    let directory =
        tempfile::tempdir().map_err(|_| "cannot create a snapshot folder".to_owned())?;
    let index = directory.path().join("index");
    let objects = directory.path().join("objects");
    std::fs::create_dir_all(&objects).map_err(|_| "cannot create snapshot objects".to_owned())?;
    let source_index = checks::git_path(repo, "index", false)?;
    if source_index.is_file() {
        std::fs::copy(&source_index, &index)
            .map_err(|_| "cannot copy the index for the snapshot".to_owned())?;
    }
    let alternate = checks::git_path(repo, "objects", false)?;
    let private = PrivateIndex {
        _directory: directory,
        index,
        objects,
        alternate,
    };
    let envs = private.envs();
    if !source_index.is_file() && old_head.is_some() {
        run_git(
            repo,
            &[OsString::from("read-tree"), OsString::from("HEAD")],
            &envs,
            None,
        )?;
    }
    if !selection.stage_worktree.is_empty() {
        let add_paths = paths_to_add(repo, &envs, &selection.stage_worktree)?;
        if !add_paths.is_empty() {
            run_git(
                repo,
                &[
                    OsString::from("--literal-pathspecs"),
                    OsString::from("add"),
                    OsString::from("-A"),
                    OsString::from("--pathspec-from-file=-"),
                    OsString::from("--pathspec-file-nul"),
                ],
                &envs,
                Some(&checks::nul_paths(&add_paths)),
            )?;
        }
    }
    if include_unstaged {
        run_git(
            repo,
            &[OsString::from("add"), OsString::from("-u")],
            &envs,
            None,
        )?;
    }
    let tree_bytes = run_git(repo, &[OsString::from("write-tree")], &envs, None)?;
    let tree = String::from_utf8_lossy(&tree_bytes).trim().to_owned();
    if tree.is_empty() {
        return Err("cannot write the snapshot tree".to_owned());
    }
    let base = match old_head {
        Some(head) => head.to_owned(),
        None => {
            let bytes = run_git(repo, &[OsString::from("mktree")], &envs, Some(b""))?;
            let tree = String::from_utf8_lossy(&bytes).trim().to_owned();
            if tree.is_empty() {
                return Err("cannot resolve the empty tree".to_owned());
            }
            tree
        }
    };
    let changed_bytes = run_git(
        repo,
        &[
            OsString::from("diff"),
            OsString::from("--cached"),
            OsString::from("--name-only"),
            OsString::from("--no-renames"),
            OsString::from("-z"),
            OsString::from(&base),
        ],
        &envs,
        None,
    )?;
    let selected: BTreeSet<Vec<u8>> = selection
        .chosen
        .iter()
        .map(|path| path.strip_suffix(b"/").unwrap_or(path).to_vec())
        .collect();
    for path in changed_bytes
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
    {
        if !selected.contains(path.strip_suffix(b"/").unwrap_or(path)) {
            return Err(FILES_CHANGED.to_owned());
        }
    }
    if include_paths.is_empty() {
        return Ok(DiffSnapshot {
            tree,
            diff: String::new(),
        });
    }
    let mut args = vec![
        OsString::from("diff"),
        OsString::from("--cached"),
        OsString::from("--no-ext-diff"),
        OsString::from("--no-color"),
        OsString::from(base),
        OsString::from("--"),
    ];
    args.extend(include_paths.iter().map(|path| os_arg(path)));
    let bytes = run_git(repo, &args, &envs, None)?;
    Ok(DiffSnapshot {
        tree,
        diff: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

pub(super) fn snapshot(
    repo: &Path,
    selection: &checks::Selection,
    include_unstaged: bool,
    paths: &[Vec<u8>],
    old_head: Option<&str>,
) -> Result<DiffSnapshot, String> {
    snapshot_with_paths(repo, selection, include_unstaged, paths, old_head)
}

pub(super) fn snapshot_tree(
    repo: &Path,
    selection: &checks::Selection,
    include_unstaged: bool,
    old_head: Option<&str>,
) -> Result<String, String> {
    snapshot_with_paths(repo, selection, include_unstaged, &[], old_head)
        .map(|snapshot| snapshot.tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_keeps_large_file_names_and_symbols() {
        let big = "big line\n".repeat(12_000);
        let diff = format!(
            "diff --git a/big.json b/big.json\n@@ -1,1 +1,1 @@ def handle():\n+{big}\ndiff --git a/small.py b/small.py\n+small\n"
        );
        let budget = apply_budget(&diff);
        assert!(budget.retained.contains("small.py"));
        assert!(!budget.retained.contains("+big line"));
        let summary = compact_summary(&budget.omitted);
        assert!(summary.contains("- big.json (large diff omitted)"));
        assert!(summary.contains("def handle():"));
    }

    #[test]
    fn summary_keeps_at_most_five_hunk_contexts_per_file() {
        let mut section = String::from("diff --git a/big.rs b/big.rs\n");
        for index in 0..8 {
            section.push_str(&format!(
                "@@ -{index},1 +{index},1 @@ fn symbol{index}()\n+x\n"
            ));
        }
        section.push_str(&"y".repeat(100_001));
        let budget = apply_budget(&section);
        // The oversized section is omitted and its contexts are bounded.
        let omitted = apply_budget(&format!(
            "diff --git a/big.rs b/big.rs\n@@ -1,1 +1,1 @@ fn one()\n+{}\n",
            "x".repeat(100_001)
        ));
        let summary = compact_summary(&omitted.omitted);
        assert!(summary.contains("- big.rs (large diff omitted)"));
        assert!(summary.contains("- fn one()"));
        assert!(!budget.retained.contains("big.rs"));
        let summary = compact_summary(&budget.omitted);
        assert!(summary.contains("- fn symbol0()"));
        assert!(!summary.contains("- fn symbol5()"));
    }

    #[test]
    fn budget_limits_total_and_file_size() {
        let mut diff = String::new();
        for index in 0..7 {
            diff.push_str(&format!(
                "diff --git a/file{index}.txt b/file{index}.txt\n+{}\n",
                "x".repeat(90_000)
            ));
        }
        let budget = apply_budget(&diff);
        assert!(budget.retained.len() <= DIFF_MAX_TOTAL_BYTES);
        assert!(!budget.omitted.is_empty());
        let summary = compact_summary(&budget.omitted);
        assert!(summary.len() <= DIFF_SUMMARY_MAX_BYTES + 100);
    }
}
