//! Hotpatch version normalization, tag availability and completion.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, Instant};

use super::super::checkout::process::{self, display_command, say};
use super::super::gitcmd;
use super::DEFAULT_REMOTE;

const COMPLETION_LIMIT: usize = 30;
const REMOTE_TAG_TIMEOUT: Duration = Duration::from_millis(1500);

pub(crate) enum Error {
    Interrupted,
    Message(String),
}

/// Strip an optional `refs/tags/` prefix and leading `v`, then require x.y.z.
pub(crate) fn normalize_hotpatch_version(value: &str) -> Result<String, String> {
    let stripped = value.trim();
    let stripped = stripped
        .strip_prefix("refs/tags/")
        .unwrap_or(stripped)
        .trim();
    let normalized = stripped.strip_prefix('v').unwrap_or(stripped);
    if normalized.is_empty() {
        return Err("Hotpatch version cannot be empty".to_owned());
    }
    if stable_parts(normalized).is_none() {
        return Err(
            "Hotpatch version must be a stable semantic version in x.x.x format".to_owned(),
        );
    }
    Ok(normalized.to_owned())
}

pub(crate) fn build_hotpatch_branch_name(version: &str) -> String {
    match normalize_hotpatch_version(version) {
        Ok(version) => format!("releases/v{version}"),
        Err(_) => format!("releases/v{}", version.trim()),
    }
}

fn hotpatch_tag_candidates(version: &str) -> [String; 2] {
    let normalized =
        normalize_hotpatch_version(version).unwrap_or_else(|_| version.trim().to_owned());
    [format!("v{normalized}"), normalized]
}

fn stable_parts(value: &str) -> Option<(u64, u64, u64)> {
    let value = value.trim();
    let rest = value.strip_prefix('v').unwrap_or(value);
    let mut parts = rest.split('.');
    let parse = |part: Option<&str>| -> Option<u64> {
        let part = part?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse::<u64>().ok()
    };
    let major = parse(parts.next())?;
    let minor = parse(parts.next())?;
    let patch = parse(parts.next())?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Normalized versions from tag names, prefix matches first, then substring
/// matches, newest semantic version first and capped at 30.
pub(crate) fn matching_versions_from_tags(tags: &[String], incomplete: &str) -> Vec<String> {
    let mut versions = BTreeSet::new();
    for tag in tags {
        let trimmed = tag.trim();
        let value = trimmed.strip_prefix("refs/tags/").unwrap_or(trimmed).trim();
        if let Some((major, minor, patch)) = stable_parts(value) {
            versions.insert(format!("{major}.{minor}.{patch}"));
        }
    }
    let mut sorted: Vec<(u64, u64, u64, String)> = versions
        .into_iter()
        .filter_map(|version| {
            stable_parts(&version).map(|(major, minor, patch)| (major, minor, patch, version))
        })
        .collect();
    sorted.sort_by_key(|right| std::cmp::Reverse((right.0, right.1, right.2)));
    let versions: Vec<String> = sorted
        .into_iter()
        .map(|(_, _, _, version)| version)
        .collect();

    let stripped = incomplete.trim();
    let stripped = stripped
        .strip_prefix("refs/tags/")
        .unwrap_or(stripped)
        .trim_start_matches('v');
    let query = stripped.to_lowercase();
    if query.is_empty() {
        return versions.into_iter().take(COMPLETION_LIMIT).collect();
    }
    let prefix: Vec<String> = versions
        .iter()
        .filter(|version| version.to_lowercase().starts_with(&query))
        .cloned()
        .collect();
    let prefix_set: BTreeSet<&str> = prefix.iter().map(String::as_str).collect();
    let contains: Vec<String> = versions
        .iter()
        .filter(|version| {
            let lowered = version.to_lowercase();
            lowered.contains(&query) && !prefix_set.contains(version.as_str())
        })
        .cloned()
        .collect();
    prefix
        .into_iter()
        .chain(contains)
        .take(COMPLETION_LIMIT)
        .collect()
}

fn has_local_tag(repo_path: &Path, tag_name: &str, verbose: bool) -> bool {
    let reference = format!("refs/tags/{tag_name}");
    process::read_git(
        repo_path,
        &["rev-parse", "--verify", "--quiet", reference.as_str()],
        verbose,
    )
    .success()
}

fn find_remote_tag(
    repo_path: &Path,
    version: &str,
    verbose: bool,
) -> Result<Option<String>, Error> {
    let candidates = hotpatch_tag_candidates(version);
    let first = format!("refs/tags/{}", candidates[0]);
    let second = format!("refs/tags/{}", candidates[1]);
    let result = process::read_git(
        repo_path,
        &[
            "ls-remote",
            "--tags",
            "--refs",
            DEFAULT_REMOTE,
            first.as_str(),
            second.as_str(),
        ],
        verbose,
    );
    if result.interrupted || process::interrupted() {
        return Err(Error::Interrupted);
    }
    if !result.success() {
        let detail = result.detail();
        let suffix = if detail.is_empty() {
            "git ls-remote failed".to_owned()
        } else {
            detail
        };
        let normalized =
            normalize_hotpatch_version(version).unwrap_or_else(|_| version.trim().to_owned());
        return Err(Error::Message(format!(
            "Could not read origin for hotpatch tag v{normalized}: {suffix}"
        )));
    }
    for line in result.stdout.lines() {
        let Some((_, reference)) = line.split_once('\t') else {
            continue;
        };
        let name = reference
            .trim()
            .strip_prefix("refs/tags/")
            .unwrap_or(reference.trim());
        if !name.is_empty() {
            return Ok(Some(name.to_owned()));
        }
    }
    Ok(None)
}

/// Return a local tag name (`vX.Y.Z` or `X.Y.Z`), fetching it once from origin
/// when only the remote has it. A dry run reads and prints the fetch command
/// without changing any ref.
pub(crate) fn ensure_hotpatch_tag_available(
    repo_path: &Path,
    version: &str,
    dry_run: bool,
    verbose: bool,
) -> Result<String, Error> {
    if process::interrupted() {
        return Err(Error::Interrupted);
    }
    for candidate in hotpatch_tag_candidates(version) {
        if has_local_tag(repo_path, &candidate, verbose) {
            return Ok(format!("refs/tags/{candidate}"));
        }
        if process::interrupted() {
            return Err(Error::Interrupted);
        }
    }
    let remote_candidate = match find_remote_tag(repo_path, version, verbose)? {
        Some(candidate) => candidate,
        None => {
            let normalized =
                normalize_hotpatch_version(version).unwrap_or_else(|_| version.to_owned());
            return Err(Error::Message(format!(
                "Hotpatch tag not found: v{normalized} (or {normalized})"
            )));
        }
    };
    let fetch_args = ["fetch", DEFAULT_REMOTE, "tag", remote_candidate.as_str()];
    let full_ref = format!("refs/tags/{remote_candidate}");
    if dry_run {
        say(display_command(repo_path, &fetch_args));
        return Ok(full_ref);
    }
    let result = process::network_git(repo_path, &fetch_args, verbose);
    if result.interrupted || process::interrupted() {
        return Err(Error::Interrupted);
    }
    if !result.success() {
        let detail = result.detail();
        if !detail.is_empty() {
            say(detail);
        }
        return Err(Error::Message(format!(
            "Failed to fetch hotpatch tag: {remote_candidate}"
        )));
    }
    if !has_local_tag(repo_path, &remote_candidate, false) {
        return Err(Error::Message(format!(
            "Fetched hotpatch tag is still unavailable: {remote_candidate}"
        )));
    }
    Ok(full_ref)
}

/// Completion candidates for `--from-hotpatch`: local tags plus one bounded
/// `ls-remote` attempt, with no cache file and silence on failure.
pub(crate) fn completion_versions(repo_path: &Path, incomplete: &str) -> Vec<String> {
    let mut tags = local_tag_names(repo_path);
    if let Some(remote) = remote_tag_names_once(repo_path, incomplete) {
        tags.extend(remote);
    }
    matching_versions_from_tags(&tags, incomplete)
}

fn local_tag_names(repo_path: &Path) -> Vec<String> {
    let result = process::read_git(repo_path, &["tag", "--list"], false);
    if !result.success() {
        return Vec::new();
    }
    result
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn remote_tag_patterns(incomplete: &str) -> Vec<String> {
    let trimmed = incomplete.trim();
    let trimmed = trimmed.strip_prefix("refs/tags/").unwrap_or(trimmed);
    let query = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if query.is_empty() {
        return Vec::new();
    }
    vec![
        format!("refs/tags/v{query}*"),
        format!("refs/tags/{query}*"),
    ]
}

fn remote_tag_names_once(repo_path: &Path, incomplete: &str) -> Option<Vec<String>> {
    let patterns = remote_tag_patterns(incomplete);
    let mut args = vec!["ls-remote", "--tags", "--refs", DEFAULT_REMOTE];
    for pattern in &patterns {
        args.push(pattern.as_str());
    }
    let output = bounded_read_git(repo_path, &args, REMOTE_TAG_TIMEOUT)?;
    let mut tags = Vec::new();
    for line in output.lines() {
        let Some((_, reference)) = line.split_once('\t') else {
            continue;
        };
        let name = reference
            .trim()
            .strip_prefix("refs/tags/")
            .unwrap_or(reference.trim());
        if !name.is_empty() {
            tags.push(name.to_owned());
        }
    }
    Some(tags)
}

fn bounded_read_git(repo_path: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut command = gitcmd::read_only(repo_path);
    command.args(args);
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    let mut child = command.spawn().ok()?;
    let stdout_pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut reader = stdout_pipe;
        let mut bytes = Vec::new();
        let _ = reader.read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + timeout;
    let exited = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                kill_process_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    if !exited {
        drop(reader);
        return None;
    }
    let bytes = reader.join().unwrap_or_default();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}
