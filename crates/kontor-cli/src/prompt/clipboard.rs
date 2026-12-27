//! Copy generated prompt text with the first supported system clipboard tool.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::screen::SecretSet;

pub(crate) fn copy(text: &str, secrets: &SecretSet) -> Result<(), String> {
    let Some((program, args)) = resolve_command() else {
        return Err(
            "No supported clipboard command was found. Install pbcopy, wl-copy, xclip, xsel, or clip.exe."
                .to_owned(),
        );
    };
    let mut command = Command::new(&program);
    command
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    secrets.scrub_command(&mut command);
    let mut child = command
        .spawn()
        .map_err(|_| format!("Failed to copy prompt to clipboard: {}", program.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let status = child
        .wait()
        .map_err(|_| "Failed to copy prompt to clipboard: clipboard command failed".to_owned())?;
    if status.success() {
        return Ok(());
    }
    Err("Failed to copy prompt to clipboard: clipboard command failed".to_owned())
}

fn resolve_command() -> Option<(PathBuf, Vec<String>)> {
    let candidates: Vec<(&str, Vec<&str>)> = if cfg!(target_os = "macos") {
        vec![("pbcopy", Vec::new())]
    } else if cfg!(target_os = "windows") {
        vec![("clip.exe", Vec::new())]
    } else {
        vec![
            ("wl-copy", Vec::new()),
            ("xclip", vec!["-selection", "clipboard"]),
            ("xsel", vec!["--clipboard", "--input"]),
        ]
    };
    for (name, args) in candidates {
        if let Some(path) = find_in_path(name) {
            return Some((path, args.into_iter().map(str::to_owned).collect()));
        }
    }
    None
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let variable = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&variable) {
        let candidate = directory.join(name);
        if executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
