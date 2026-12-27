//! `kontor workspace doctor`: validate `.code-workspace` files and optionally
//! remove duplicate folder entries without reformatting the file.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use crate::output::ExitClass;
use crate::screen::SecretSet;

use super::jsonc::{self, Span};
use super::{absolute_path, workspace_files};

struct Totals {
    blocking: u32,
    warnings: u32,
    fixed: u32,
}

pub(crate) fn run(workspace_dir: &Path, secrets: &SecretSet, fix: bool) -> ExitClass {
    let files = workspace_files(workspace_dir);
    if files.is_empty() {
        println!("⚠ {}", secrets.line("No .code-workspace files found"));
        return ExitClass::Attention;
    }
    let mut totals = Totals {
        blocking: 0,
        warnings: 0,
        fixed: 0,
    };
    for file in files {
        println!();
        println!(
            "🧪 {}",
            secrets.line(&file.file_name().unwrap_or_default().to_string_lossy())
        );
        validate_file(&file, secrets, fix, &mut totals);
    }
    if totals.blocking == 0 && totals.warnings == 0 {
        if totals.fixed > 0 {
            println!(
                "✅ {}",
                secrets.line(&format!("Workspace doctor passed: fixed={}", totals.fixed))
            );
        } else {
            println!(
                "✅ {}",
                secrets.line("Workspace doctor passed: no issues found")
            );
        }
        return ExitClass::Success;
    }
    println!(
        "ℹ {}",
        secrets.line(&format!(
            "Workspace doctor summary: blocking={}, warnings={}, fixed={}",
            totals.blocking, totals.warnings, totals.fixed
        ))
    );
    if totals.blocking > 0 {
        ExitClass::Code(2)
    } else {
        ExitClass::Code(1)
    }
}

fn info(secrets: &SecretSet, message: &str) {
    println!("ℹ {}", secrets.line(message));
}

fn success(secrets: &SecretSet, message: &str) {
    println!("✅ {}", secrets.line(message));
}

fn warn(secrets: &SecretSet, message: &str) {
    println!("⚠ {}", secrets.line(message));
}

fn error(secrets: &SecretSet, message: &str) {
    let _ = writeln!(std::io::stderr(), "❌ {}", secrets.line(message));
}

fn validate_file(file: &Path, secrets: &SecretSet, fix: bool, totals: &mut Totals) {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(_) => {
            totals.blocking += 1;
            error(secrets, "Invalid JSON: workspace file cannot be read");
            return;
        }
    };
    let Ok(text) = String::from_utf8(bytes) else {
        totals.blocking += 1;
        error(secrets, "Invalid JSON: workspace file is not UTF-8");
        return;
    };
    let root = match jsonc::parse(&text) {
        Ok(root) => root,
        Err(problem) => {
            totals.blocking += 1;
            let (line, column) = problem.line_column(&text);
            error(
                secrets,
                &format!(
                    "Invalid JSON: {} (line {line} column {column})",
                    problem.message
                ),
            );
            return;
        }
    };
    let Some(_root_object) = root.value.as_object() else {
        totals.blocking += 1;
        error(secrets, "Invalid workspace schema: expected object");
        return;
    };
    let Some(folders) = root.member("folders") else {
        totals.blocking += 1;
        error(secrets, "Invalid schema: 'folders' must be a list");
        return;
    };
    let Some(folders_array) = folders.value.as_array() else {
        totals.blocking += 1;
        error(secrets, "Invalid schema: 'folders' must be a list");
        return;
    };
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut duplicate_indices: Vec<usize> = Vec::new();
    let mut duplicate_paths: Vec<String> = Vec::new();
    let base = file
        .parent()
        .map(|parent| {
            parent
                .canonicalize()
                .unwrap_or_else(|_| absolute_path(parent))
        })
        .unwrap_or_default();
    for (index, folder) in folders_array.iter().enumerate() {
        let number = index + 1;
        let Some(folder) = folder.as_object() else {
            totals.warnings += 1;
            warn(secrets, &format!("Folder #{number}: expected object"));
            continue;
        };
        let rel_path = match folder.get("path").and_then(serde_json::Value::as_str) {
            Some(path) if !path.trim().is_empty() => path.trim(),
            _ => {
                totals.warnings += 1;
                warn(secrets, &format!("Folder #{number}: missing path"));
                continue;
            }
        };
        let resolved = resolve_path(&base, rel_path);
        if seen.contains(&resolved) {
            if fix {
                duplicate_paths.push(rel_path.to_owned());
                duplicate_indices.push(index);
            } else {
                totals.warnings += 1;
                warn(secrets, &format!("Duplicate folder target: {rel_path}"));
                report_path(secrets, rel_path, &resolved, totals);
            }
            continue;
        }
        seen.insert(resolved.clone());
        report_path(secrets, rel_path, &resolved, totals);
    }
    if fix && !duplicate_indices.is_empty() {
        let updated = match remove_array_elements(&text, &duplicate_indices) {
            Ok(updated) => updated,
            Err(problem) => {
                totals.blocking += 1;
                error(
                    secrets,
                    &format!("Failed to update workspace file: {problem}"),
                );
                return;
            }
        };
        if let Err(problem) = write_atomically(file, updated.as_bytes()) {
            totals.blocking += 1;
            error(
                secrets,
                &format!("Failed to update workspace file: {problem}"),
            );
            return;
        }
        totals.fixed += duplicate_paths.len() as u32;
        for rel_path in &duplicate_paths {
            info(
                secrets,
                &format!("Removed duplicate folder target: {rel_path}"),
            );
        }
        success(
            secrets,
            &format!(
                "Updated workspace file: {}",
                file.file_name().unwrap_or_default().to_string_lossy()
            ),
        );
    }
}

fn report_path(secrets: &SecretSet, rel_path: &str, resolved: &Path, totals: &mut Totals) {
    if !resolved.exists() {
        totals.warnings += 1;
        warn(secrets, &format!("Missing path: {rel_path}"));
    } else {
        success(secrets, &format!("OK: {rel_path}"));
    }
}

fn resolve_path(base: &Path, relative: &str) -> PathBuf {
    let joined = base.join(relative);
    if let Ok(resolved) = joined.canonicalize() {
        return resolved;
    }
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn write_atomically(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let write_target = match std::fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() => std::fs::canonicalize(target)
            .map_err(|_| "workspace file link target cannot be resolved".to_owned())?,
        _ => target.to_path_buf(),
    };
    let parent = write_target
        .parent()
        .ok_or_else(|| "workspace file has no parent folder".to_owned())?;
    let permissions = std::fs::metadata(&write_target)
        .map_err(|_| "workspace file cannot be read".to_owned())?
        .permissions();
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| "temporary workspace file cannot be created".to_owned())?;
    temp.as_file_mut()
        .write_all(bytes)
        .and_then(|()| temp.as_file_mut().flush())
        .map_err(|_| "temporary workspace file cannot be written".to_owned())?;
    std::fs::set_permissions(temp.path(), permissions)
        .map_err(|_| "temporary workspace file permissions cannot be preserved".to_owned())?;
    temp.persist(&write_target)
        .map_err(|_| "workspace file cannot be replaced".to_owned())?;
    Ok(())
}

/// Remove selected elements and only the commas needed to keep the array valid,
/// returning bytes-preserved JSONC.
pub(crate) fn remove_array_elements(
    text: &str,
    element_indices: &[usize],
) -> Result<String, String> {
    let root = jsonc::parse(text).map_err(|error| error.message)?;
    let folders = root
        .member("folders")
        .and_then(|node| node.array.as_ref())
        .ok_or_else(|| "folders array was not found".to_owned())?;
    let element_count = folders.elements.len();
    let mut removed = vec![false; element_count];
    for &index in element_indices {
        if index >= element_count {
            return Err("duplicate folder index was out of range".to_owned());
        }
        removed[index] = true;
    }
    let mut ranges: Vec<Span> = Vec::new();
    let mut index = 0;
    while index < element_count {
        if !removed[index] {
            index += 1;
            continue;
        }
        let run_start = index;
        while index + 1 < element_count && removed[index + 1] {
            index += 1;
        }
        let run_end = index;
        for element in run_start..=run_end {
            ranges.push(folders.elements[element].clone());
        }
        if run_end + 1 < element_count {
            for comma_index in run_start..=run_end {
                if let Some(comma) = folders.commas.get(comma_index) {
                    ranges.push(comma.clone());
                }
            }
        } else {
            let comma_start = run_start.saturating_sub(1);
            for comma_index in comma_start..folders.commas.len() {
                ranges.push(folders.commas[comma_index].clone());
            }
        }
        index += 1;
    }
    ranges.sort_by_key(|span| span.start);
    let mut merged: Vec<Span> = Vec::new();
    for span in ranges {
        if let Some(last) = merged.last_mut()
            && span.start <= last.end
        {
            last.end = last.end.max(span.end);
            continue;
        }
        merged.push(span);
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut cursor = 0;
    for span in merged {
        if span.start > cursor {
            out.extend_from_slice(&bytes[cursor..span.start]);
        }
        cursor = cursor.max(span.end);
    }
    if cursor < bytes.len() {
        out.extend_from_slice(&bytes[cursor..]);
    }
    String::from_utf8(out).map_err(|_| "workspace file was not valid UTF-8".to_owned())
}
