//! Local image resolution and attachment rendering for Markdown conversion.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::markdown::MarkdownError;

use super::MAX_IMAGE_BYTES;
use super::convert::escape_attr;

#[derive(Default)]
pub(super) struct Images {
    pub(super) paths: Vec<PathBuf>,
    pub(super) missing: Vec<String>,
    by_name: BTreeMap<String, PathBuf>,
}

impl Images {
    fn record(&mut self, line: usize, resolved: PathBuf) -> Result<String, MarkdownError> {
        let name = resolved
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(other) = self.by_name.get(&name)
            && other != &resolved
        {
            return Err(MarkdownError {
                line,
                message: format!(
                    "Images '{}' and '{}' share the filename '{}', which cannot be distinguished as Confluence attachments. Rename one of them.",
                    other.display(),
                    resolved.display(),
                    name
                ),
            });
        }
        self.by_name.insert(name.clone(), resolved.clone());
        if !self.paths.contains(&resolved) {
            self.paths.push(resolved);
        }
        Ok(name)
    }
}

pub(super) struct ImageState {
    pub(super) src: String,
    pub(super) title: String,
    pub(super) alt: String,
    pub(super) line: usize,
}

/// Convert Markdown to storage format and return the local images it needs.
///
/// # Errors
/// Refuses malformed raw HTML (with its line), an image outside the Markdown
/// folder or oversized, and duplicate attachment filenames.
pub(super) fn render_image(
    state: &ImageState,
    base_dir: Option<&Path>,
    images: &mut Images,
    markdown_image: bool,
) -> Result<String, MarkdownError> {
    if let Some(base_dir) = base_dir
        && let Some(name) = local_image(&state.src, base_dir, state.line, images)?
    {
        let alt = if state.alt.is_empty() {
            String::new()
        } else {
            format!(" ac:alt=\"{}\"", escape_attr(&state.alt))
        };
        return Ok(format!(
            "<ac:image{alt}><ri:attachment ri:filename=\"{}\"/></ac:image>",
            escape_attr(&name)
        ));
    }
    if !markdown_image {
        return Ok(String::new());
    }
    let title = if state.title.is_empty() {
        String::new()
    } else {
        format!(" title=\"{}\"", escape_attr(&state.title))
    };
    Ok(format!(
        "<img alt=\"{}\" src=\"{}\"{title} />",
        escape_attr(&state.alt),
        escape_attr(&state.src)
    ))
}

pub(super) fn local_image(
    src: &str,
    base_dir: &Path,
    line: usize,
    images: &mut Images,
) -> Result<Option<String>, MarkdownError> {
    let lower = src.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("//")
    {
        return Ok(None);
    }
    let cleaned = percent_decode(src.split(['#', '?']).next().unwrap_or("").trim());
    if cleaned.is_empty() {
        return Ok(None);
    }
    let candidate = base_dir.join(&cleaned);
    if !candidate.is_file() {
        if !images.missing.iter().any(|seen| seen == src) {
            images.missing.push(src.to_owned());
        }
        return Ok(None);
    }
    if !is_picture(&candidate) {
        return Err(MarkdownError {
            line,
            message: format!(
                "image '{src}' is not a supported picture file (png, jpg, jpeg, gif, svg, webp)"
            ),
        });
    }
    let canonical_base = base_dir.canonicalize().map_err(|_| MarkdownError {
        line,
        message: format!("image '{src}' cannot be resolved from the Markdown folder"),
    })?;
    let resolved = candidate.canonicalize().map_err(|_| MarkdownError {
        line,
        message: format!("image '{src}' cannot be resolved"),
    })?;
    if !is_picture(&resolved) {
        return Err(MarkdownError {
            line,
            message: format!(
                "image '{src}' is not a supported picture file (png, jpg, jpeg, gif, svg, webp)"
            ),
        });
    }
    let allowed_root = checkout_root(&canonical_base);
    if !resolved.starts_with(&allowed_root) {
        return Err(MarkdownError {
            line,
            message: format!("image '{src}' is outside the Markdown file's checkout or folder"),
        });
    }
    let length = std::fs::metadata(&resolved)
        .map_err(|_| MarkdownError {
            line,
            message: format!("image '{src}' cannot be read"),
        })?
        .len();
    if length > MAX_IMAGE_BYTES {
        return Err(MarkdownError {
            line,
            message: format!(
                "image '{src}' is {length} bytes, over the {MAX_IMAGE_BYTES}-byte limit"
            ),
        });
    }
    Ok(Some(images.record(line, resolved)?))
}

fn is_picture(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "svg" | "webp")
    )
}

fn checkout_root(base: &Path) -> PathBuf {
    for ancestor in base.ancestors() {
        if ancestor.join(".git").exists() {
            return ancestor.to_path_buf();
        }
    }
    base.to_path_buf()
}

pub(super) fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = hex(bytes[index + 1]);
            let low = hex(bytes[index + 2]);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
