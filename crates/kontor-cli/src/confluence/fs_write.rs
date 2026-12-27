//! Atomic writes through a temporary file beside the destination.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|_| format!("Cannot create output directory: {}", parent.display()))?;
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    for attempt in 0..64u32 {
        let serial = COUNTER.fetch_add(1, Ordering::SeqCst);
        let temporary = parent.join(format!(
            ".{name}.kontor-{}-{serial}-{attempt}.tmp",
            std::process::id()
        ));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                return Err(format!("Cannot write Markdown file: {}", path.display()));
            }
        };
        let written = file
            .write_all(content.as_bytes())
            .and_then(|()| file.flush());
        drop(file);
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("Cannot write Markdown file: {}", path.display()));
        }
        if std::fs::rename(&temporary, path).is_err() {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("Cannot write Markdown file: {}", path.display()));
        }
        return Ok(());
    }
    Err(format!("Cannot write Markdown file: {}", path.display()))
}
