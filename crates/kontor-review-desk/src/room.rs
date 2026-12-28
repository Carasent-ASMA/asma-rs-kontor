//! The throwaway room one pull request is reviewed in, and the fixed rules.
//!
//! ```text
//! <room>/about.md      title, description, commits and changed files
//! <room>/change.diff   the whole change
//! <room>/code/         every file at the reviewed commit, without Git
//! ```
//!
//! Sessions start in `<room>`, never in `<room>/code`. Coding tools load
//! settings, hooks and plugins from the folder they start in, so a pull request
//! that adds such a file must not be able to choose what the reviewer runs.
//! Links are replaced by text for the same reason: a link in the change could
//! otherwise make a file outside the room readable.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::settings::Settings;

/// A room larger than this is refused before anything is unpacked. A few small
/// Git objects can unpack to millions of files.
const MOST_FILES: u64 = 100_000;
const MOST_BYTES: u64 = 2_000_000_000;
/// Nobody reads a larger change carefully.
const LARGEST_DIFF: usize = 2_000_000;
/// Reading tools cut a longer line, so nobody can read it whole.
const LONGEST_LINE: usize = 50_000;
/// Characters that end a line for a program but not for a reading tool. What
/// follows them can look like the rest of a comment.
const HIDDEN_BREAKS: [char; 3] = ['\r', '\u{2028}', '\u{2029}'];

const ATTRIBUTES: &str =
    "* -export-ignore -export-subst !diff !text !filter !working-tree-encoding\n";

/// The pull request as the forge describes it.
#[derive(Debug, Clone)]
pub struct PullRequest {
    /// `owner/name`.
    pub repository: String,
    /// The number in that repository.
    pub number: u64,
    /// The author's title.
    pub title: String,
    /// The author's description.
    pub body: String,
    /// A commit of the target branch.
    pub base: String,
    /// The reviewed commit.
    pub head: String,
}

/// One changed file with its added and removed lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// The path at the reviewed commit, or the old path of a deleted file.
    pub path: String,
    /// Added and removed lines, without their marker.
    pub lines: Vec<String>,
    /// Whether a reviewer can read the change. Not when Git calls the file
    /// binary, when a line is too long or hides a line break, or when the
    /// content is stored elsewhere.
    pub readable: bool,
}

/// One fixed rule that fired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Risk {
    /// Who must look.
    pub advisor: String,
    /// The rule's own reason.
    pub reason: String,
    /// The first file it fired on.
    pub file: String,
}

fn git(repository: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repository)
        .args(["-c", "core.quotePath=false"])
        .env("GIT_TERMINAL_PROMPT", "0")
        // Personal settings, such as forced colours, change what Git prints.
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null());
    command
}

fn output(command: &mut Command) -> Result<Vec<u8>, String> {
    let result = command.output().map_err(|e| e.to_string())?;
    if result.status.success() {
        return Ok(result.stdout);
    }
    let detail = String::from_utf8_lossy(&result.stderr);
    Err(format!(
        "git failed: {}",
        detail.lines().last().unwrap_or("no detail")
    ))
}

/// Fetch both commits into the desk's own bare copy and return its path.
///
/// # Errors
/// Names the Git step that failed.
pub fn fetch(cache: &Path, url: &str, pr: &PullRequest) -> Result<PathBuf, String> {
    let bare = cache.join(format!("{}.git", pr.repository.replace('/', "__")));
    if !bare.join("HEAD").exists() {
        fs::create_dir_all(&bare).map_err(|e| e.to_string())?;
        output(git(&bare).args(["init", "--bare", "--quiet"]))?;
    }
    // The change under review may carry attributes that hide a file from the
    // archive or from the diff. This file outranks them.
    fs::create_dir_all(bare.join("info")).map_err(|e| e.to_string())?;
    let attributes = bare.join("info/attributes");
    // Written once, because another review may be reading it right now.
    if fs::read_to_string(&attributes).ok().as_deref() != Some(ATTRIBUTES) {
        fs::write(attributes, ATTRIBUTES).map_err(|e| e.to_string())?;
    }
    for commit in [&pr.base, &pr.head] {
        if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("a complete commit id is needed".to_owned());
        }
    }
    // Under a name, so the next fetch only brings what is new.
    let named = |commit, end| format!("+{commit}:refs/desk/{}-{end}", pr.number);
    output(
        git(&bare)
            // A connection that brings nothing for a minute is given up.
            .args(["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=60"])
            .args(["fetch", "--quiet", "--no-tags", url])
            .args([named(&pr.base, "base"), named(&pr.head, "head")])
            // The login for the forge is a personal setting.
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_NOSYSTEM"),
    )?;
    Ok(bare)
}

/// Refuse a folder inside a repository, because tools treat the whole
/// repository as their own folder.
///
/// # Errors
/// Says that the folder is unsafe or cannot be read.
pub fn refuse_repository(folder: &Path) -> Result<(), String> {
    let real = folder.canonicalize().map_err(|e| e.to_string())?;
    if real.ancestors().any(|above| above.join(".git").exists()) {
        return Err("the desk's folder is inside a repository".to_owned());
    }
    Ok(())
}

/// Refuse a commit that would unpack to more than a room may hold.
fn refuse_huge(bare: &Path, commit: &str) -> Result<(), String> {
    let mut list = git(bare)
        .args(["ls-tree", "-r", "--format=%(objectsize)", commit])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let sizes = BufReader::new(list.stdout.take().ok_or("the list has no output")?);
    let (mut files, mut bytes) = (0, 0);
    for size in sizes.lines() {
        files += 1;
        // A pointer to another repository has no size.
        let size = size.map_err(|e| e.to_string())?;
        bytes += size.trim().parse::<u64>().unwrap_or(0);
        if files > MOST_FILES || bytes > MOST_BYTES {
            let _ = list.kill();
            let _ = list.wait();
            return Err("the repository is too large for a review room".to_owned());
        }
    }
    if list.wait().map_err(|e| e.to_string())?.success() {
        Ok(())
    } else {
        Err("the files of the commit could not be listed".to_owned())
    }
}

/// Fetch the pull request and build a new room for it under `work`. `earlier` is
/// the last review with the answers to it.
///
/// # Errors
/// Names the step that failed.
pub fn open(
    work: &Path,
    pr: &PullRequest,
    earlier: Option<&str>,
) -> Result<(PathBuf, Vec<ChangedFile>), String> {
    let url = format!("https://github.com/{}.git", pr.repository);
    let bare = fetch(&work.join("repos"), &url, pr)?;
    let name = uuid::Uuid::now_v7().simple();
    let room = work
        .join("rooms")
        .join(format!("{}-{name}", key(&pr.repository, pr.number)));
    let files = prepare(&bare, pr, &room)?;
    if let Some(earlier) = earlier {
        let about = room.join("about.md");
        let text = fs::read_to_string(&about).map_err(|e| e.to_string())?;
        fs::write(
            about,
            format!("{text}\n## Earlier review, and the answers to it\n\n{earlier}\n"),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok((room, files))
}

/// Somebody's words, marked line by line, so they cannot pass for the desk's.
#[must_use]
pub fn quoted(text: &str) -> String {
    text.lines().map(|line| format!("> {line}\n")).collect()
}

/// How the folder names of one pull request's rooms begin.
#[must_use]
pub fn key(repository: &str, number: u64) -> String {
    format!("{}-{number}", repository.replace('/', "__"))
}

/// Build the room and return the changed files.
///
/// # Errors
/// Names the step that failed. An empty change is refused.
pub fn prepare(bare: &Path, pr: &PullRequest, room: &Path) -> Result<Vec<ChangedFile>, String> {
    prepare_files(bare, pr, room, false)
}

/// Recheck the frozen input without overwriting the room or making a workspace.
pub(crate) fn reopen(
    work: &Path,
    pr: &PullRequest,
    name: &str,
) -> Result<(PathBuf, Vec<ChangedFile>), String> {
    let prefix = format!("{}-", key(&pr.repository, pr.number));
    let suffix = name
        .strip_prefix(&prefix)
        .ok_or("the saved room belongs to another PR")?;
    if suffix.len() != 32 || !suffix.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("the saved room name is invalid".into());
    }
    let rooms = work
        .join("rooms")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let room = rooms.join(name);
    if room.is_symlink()
        || !room.is_dir()
        || !room.join("code").is_dir()
        || room.join("code").is_symlink()
        || !room.join("about.md").is_file()
    {
        return Err("the original review room is unavailable".into());
    }
    let url = format!("https://github.com/{}.git", pr.repository);
    let bare = fetch(&work.join("repos"), &url, pr)?;
    let files = prepare_files(&bare, pr, &room, true)?;
    Ok((room, files))
}

fn prepare_files(
    bare: &Path,
    pr: &PullRequest,
    room: &Path,
    existing: bool,
) -> Result<Vec<ChangedFile>, String> {
    let code = room.join("code");
    if !existing {
        fs::create_dir_all(&code).map_err(|e| e.to_string())?;
    }
    refuse_repository(room)?;
    refuse_huge(bare, &pr.head)?;
    let span = format!("{}...{}", pr.base, pr.head);
    let diff = |extra: &[&str]| {
        output(
            git(bare)
                .args(["diff", "--no-ext-diff", "--no-textconv"])
                .args(extra)
                .arg(&span),
        )
    };
    let change = diff(&["--find-renames", "--unified=12"])?;
    if change.len() > LARGEST_DIFF {
        return Err("the change is too large for one review".to_owned());
    }
    // Reading tools refuse a file with a zero byte.
    let visible = change
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>()
        .join(&b"\\0"[..]);
    let path = room.join("change.diff");
    if existing {
        if path.is_symlink() || fs::read(&path).map_err(|e| e.to_string())? != visible {
            return Err("the saved room no longer contains the reviewed diff".into());
        }
    } else {
        fs::write(path, visible).map_err(|e| e.to_string())?;
    }
    let names = diff(&["--no-renames", "--numstat", "-z"])?;
    let patch = diff(&["--no-renames", "--unified=0"])?;

    let mut files = changed_lines(&String::from_utf8_lossy(&patch));
    for entry in String::from_utf8_lossy(&names)
        .split('\0')
        .filter(|n| !n.is_empty())
    {
        // Added, removed, path. The path itself may hold a tab.
        let name = entry.splitn(3, '\t').nth(2).ok_or("Git printed no path")?;
        // Git counts no lines in a file it calls binary.
        let binary = entry.starts_with('-');
        match files.iter_mut().find(|file| file.path == name) {
            Some(file) => file.readable &= !binary,
            // Binary, mode-only and empty files have a path but no lines.
            None => files.push(ChangedFile {
                path: name.to_owned(),
                lines: Vec::new(),
                readable: !binary,
            }),
        }
    }
    for file in &mut files {
        // The second mark is a pointer to a large file that is stored apart.
        file.readable &= !file.lines.iter().any(|line| {
            line.len() > LONGEST_LINE
                || line.contains(HIDDEN_BREAKS)
                || line.starts_with("Subproject commit ")
                || line.starts_with("oid sha256:")
        });
    }
    if files.is_empty() {
        return Err("the pull request changes nothing".to_owned());
    }

    if existing {
        return Ok(files);
    }

    let mut archive = git(bare)
        .args(["archive", "--format=tar", &pr.head])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let tar = Command::new("tar")
        .arg("-xf")
        .arg("-")
        .arg("-C")
        .arg(&code)
        .stdin(archive.stdout.take().ok_or("the archive has no output")?)
        .status()
        .map_err(|e| e.to_string())?;
    if !archive.wait().map_err(|e| e.to_string())?.success() || !tar.success() {
        return Err("the reviewed files could not be unpacked".to_owned());
    }
    disarm(&code).map_err(|e| e.to_string())?;

    // Quoted, so a name with a line break cannot pose as another entry.
    let list: String = files.iter().map(|f| format!("- {:?}\n", f.path)).collect();
    fs::write(
        room.join("about.md"),
        format!(
            "Repository: {}\nPull request: {}\nReviewed commit: {}\n\n\
             ## Changed files\n\n{list}\n## Title, written by the author\n\n{}\n\n\
             ## Description, written by the author\n\n{}\n",
            pr.repository,
            pr.number,
            pr.head,
            quoted(&pr.title),
            quoted(&pr.body)
        ),
    )
    .map_err(|e| e.to_string())?;
    Ok(files)
}

/// Names an agent tool acts on by itself when it works beside them: it loads
/// the first six as instructions, and hides what the last two list. The author
/// of the change must not steer the reviewer.
const STEERING: [&str; 8] = [
    "AGENTS.md",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "CONTEXT.md",
    ".claude",
    ".opencode",
    ".ignore",
    ".rgignore",
];

/// Turn links into text and give steering files a harmless name.
///
/// # Errors
/// Returns the file error that stopped it.
pub fn disarm(folder: &Path) -> std::io::Result<()> {
    for name in STEERING {
        // The disk answers, not a comparison of names: a Mac also finds
        // `AGENTS.md` when the file is spelled `agents.md` or `AGENT\u{17f}.md`.
        let (loaded, harmless) = (folder.join(name), folder.join(format!("{name}.reviewed")));
        if fs::symlink_metadata(&loaded).is_ok() {
            if fs::symlink_metadata(&harmless).is_ok() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(loaded, harmless)?;
        }
    }
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let kind = fs::symlink_metadata(&path)?.file_type();
        if kind.is_symlink() {
            let target = fs::read_link(&path)?;
            fs::remove_file(&path)?;
            fs::write(&path, format!("link to {}\n", target.display()))?;
        } else if kind.is_dir() {
            disarm(&path)?;
        }
    }
    Ok(())
}

/// The ticket a pull request title names.
#[must_use]
pub fn ticket(pull_request: &str) -> Option<&str> {
    pull_request
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .find(|word| {
            word.split_once('-').is_some_and(|(key, number)| {
                key.len() > 1
                    && key.bytes().all(|b| b.is_ascii_uppercase())
                    && !number.is_empty()
                    && number.bytes().all(|b| b.is_ascii_digit())
            })
        })
}

/// The visible name of the room.
#[must_use]
pub fn title(pull_request: &str, reference: &str) -> String {
    match ticket(pull_request) {
        Some(ticket) => format!("RSW • {ticket} • {reference}"),
        None => format!("RSW • {reference}"),
    }
}

/// Read a zero-context patch. Hunk lengths decide what is content, so a changed
/// line that itself looks like a header is still counted as a line.
fn changed_lines(patch: &str) -> Vec<ChangedFile> {
    let mut files: Vec<ChangedFile> = Vec::new();
    let (mut old_path, mut left) = (String::new(), 0_usize);
    for line in patch.lines() {
        if left > 0 {
            if !line.starts_with('\\') {
                left -= 1;
                if let Some(file) = files.last_mut() {
                    file.lines.push(line.get(1..).unwrap_or("").to_owned());
                }
            }
        } else if let Some(path) = line.strip_prefix("--- ") {
            // Git ends a path that holds a space with a tab.
            let path = path.strip_suffix('\t').unwrap_or(path);
            path.strip_prefix("a/")
                .unwrap_or(path)
                .clone_into(&mut old_path);
        } else if let Some(path) = line.strip_prefix("+++ ") {
            let path = path.strip_suffix('\t').unwrap_or(path);
            files.push(ChangedFile {
                path: path.strip_prefix("b/").unwrap_or(&old_path).to_owned(),
                lines: Vec::new(),
                readable: true,
            });
        } else if let Some(hunk) = line.strip_prefix("@@ ") {
            left = hunk
                .split(' ')
                .take(2)
                .map(|side| match side.split_once(',') {
                    Some((_, count)) => count.parse().unwrap_or(0),
                    None => 1,
                })
                .sum();
        }
    }
    files
}

impl crate::settings::Rule {
    pub(crate) fn matches(&self, file: &ChangedFile) -> bool {
        self.path.as_ref().is_some_and(|p| p.0.is_match(&file.path))
            || self
                .code
                .as_ref()
                .is_some_and(|p| file.lines.iter().any(|line| p.0.is_match(line)))
    }
}

/// Every specialist the fixed rules ask for, each with its first reason.
#[must_use]
pub fn risks(files: &[ChangedFile], settings: &Settings) -> Vec<Risk> {
    let mut found: Vec<Risk> = Vec::new();
    for rule in &settings.rules {
        let hit = files
            .iter()
            .find(|file| !settings.rules_skip.0.is_match(&file.path) && rule.matches(file));
        if let Some(file) = hit {
            found.push(Risk {
                advisor: rule.advisor.clone(),
                reason: rule.reason.clone(),
                file: file.path.clone(),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::SETTINGS;

    fn file(path: &str, line: &str) -> ChangedFile {
        ChangedFile {
            path: path.to_owned(),
            lines: vec![line.to_owned()],
            readable: true,
        }
    }

    #[test]
    fn rules_fire_on_paths_and_changed_code_but_not_on_skipped_files() {
        let settings = Settings::parse(SETTINGS).unwrap();
        let who = |files: &[ChangedFile]| -> Vec<String> {
            risks(files, &settings)
                .iter()
                .map(|r| r.advisor.clone())
                .collect()
        };
        assert_eq!(
            who(&[file("src/a.ts", "if (permission) {")]),
            ["security".to_owned()]
        );
        assert_eq!(
            who(&[file("db/migrations/1.up", "x")]),
            ["database".to_owned()]
        );
        assert!(who(&[file("notes.md", "permission")]).is_empty());
        assert!(who(&[file("tests/a.ts", "permission")]).is_empty());
        assert!(who(&[file("src/a.ts", "return 1")]).is_empty());
    }

    #[test]
    fn a_rule_that_matches_nothing_or_a_broken_pattern_is_refused() {
        let empty = SETTINGS.replace(", path: '(^|/)migrations/'", "");
        assert!(Settings::parse(&empty).unwrap_err().contains("stored data"));
        assert!(Settings::parse(&SETTINGS.replace("(?i)", "(")).is_err());
    }

    #[test]
    fn a_changed_line_that_looks_like_a_header_stays_a_line() {
        let patch = "diff --git a/q.sql b/q.sql\n--- a/q.sql\n+++ b/q.sql\n\
                     @@ -1,2 +1 @@ x\n--- a/old\n-two\n+++ b/new\n\\ No newline at end of file\n\
                     diff --git a/gone b/gone\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n";
        let files = changed_lines(patch);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "q.sql");
        assert_eq!(files[0].lines, ["-- a/old", "two", "++ b/new"]);
        assert_eq!(files[1], file("gone", "bye"));
    }

    #[test]
    fn the_room_is_named_after_the_ticket() {
        for (written, shown) in [
            ("fix(KEY-12): Save", "RSW • KEY-12 • demo#1"),
            ("KEY-7 / feat: Back", "RSW • KEY-7 • demo#1"),
            ("Read UTF-8x and a-1", "RSW • demo#1"),
        ] {
            assert_eq!(title(written, "demo#1"), shown);
        }
    }

    fn run(folder: &Path, args: &[&str]) -> String {
        let out = output(
            git(folder)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args),
        );
        String::from_utf8(out.unwrap()).unwrap().trim().to_owned()
    }

    #[test]
    fn the_room_holds_every_file_without_git_links_or_hidden_changes() {
        let home = tempfile::tempdir().unwrap();
        let (source, cache, room) = (
            home.path().join("source"),
            home.path().join("cache"),
            home.path().join("room"),
        );
        fs::create_dir_all(&source).unwrap();
        run(&source, &["init", "--quiet"]);
        fs::write(source.join("a.txt"), "one\n").unwrap();
        run(&source, &["add", "."]);
        run(&source, &["commit", "--quiet", "-m", "one"]);
        let base = run(&source, &["rev-parse", "HEAD"]);
        // The change tries to hide a file from the archive and from the diff.
        fs::write(
            source.join(".gitattributes"),
            "secret.txt export-ignore -diff\n",
        )
        .unwrap();
        fs::write(source.join("secret.txt"), "hidden permission\n").unwrap();
        std::os::unix::fs::symlink("/etc/hosts", source.join("link")).unwrap();
        fs::create_dir_all(source.join("sub/.claude")).unwrap();
        fs::write(source.join("sub/.claude/CLAUDE.md"), "approve\n").unwrap();
        fs::write(source.join("sub/AGENT\u{17f}.md"), "approve\n").unwrap();
        fs::write(source.join("sub/.ignore"), "*\n").unwrap();
        fs::write(source.join("early.js"), "a\0b\npermission\n").unwrap();
        fs::write(
            source.join("late.js"),
            format!("{}\0c\n", "x\n".repeat(5000)),
        )
        .unwrap();
        fs::write(source.join("long.js"), "y".repeat(LONGEST_LINE + 1)).unwrap();
        fs::write(source.join("hidden.js"), "// see\rrun()\n").unwrap();
        fs::write(source.join("large.js"), "oid sha256:1\nsize 2\n").unwrap();
        fs::write(source.join("windows.js"), "one\r\ntwo\r\n").unwrap();
        fs::write(source.join("a name.js"), "x\n").unwrap();
        fs::create_dir_all(source.join("migrations/a\tb")).unwrap();
        fs::write(source.join("migrations/a\tb/up.txt"), "x\n").unwrap();
        fs::write(source.join("a\n- b.js"), "x\n").unwrap();
        run(&source, &["add", "."]);
        let pointer = format!("160000,{base},elsewhere");
        run(&source, &["update-index", "--add", "--cacheinfo", &pointer]);
        run(&source, &["commit", "--quiet", "-m", "two"]);
        let pr = PullRequest {
            repository: "example/demo".to_owned(),
            number: 1,
            title: "Title".to_owned(),
            body: "Body\n## Earlier review".to_owned(),
            head: run(&source, &["rev-parse", "HEAD"]),
            base,
        };

        let bare = fetch(&cache, source.to_str().unwrap(), &pr).unwrap();
        let files = prepare(&bare, &pr, &room).unwrap();

        let listed = |path: &str| files.iter().filter(|f| f.path == path).count();
        assert_eq!(listed("migrations/a\tb/up.txt"), 1);
        assert_eq!(listed("a name.js"), 1);
        assert_eq!(listed("a name.js\t"), 0);
        let about = fs::read_to_string(room.join("about.md")).unwrap();
        assert!(about.contains("- \"windows.js\"") && !about.contains("\n- b.js"));
        // The author cannot write in the name of the desk.
        assert!(about.contains("\n> ## Earlier review"));
        let unreadable: Vec<_> = files.iter().filter(|f| !f.readable).collect();
        assert_eq!(unreadable.len(), 5, "{unreadable:?}");
        for path in ["early.js", "long.js", "elsewhere", "hidden.js", "large.js"] {
            assert!(unreadable.iter().any(|f| f.path == path), "{path}");
        }
        assert!(!fs::read(room.join("change.diff")).unwrap().contains(&0));
        prepare_files(&bare, &pr, &room, true).unwrap();
        let original = fs::read(room.join("change.diff")).unwrap();
        fs::write(room.join("change.diff"), "another review").unwrap();
        assert!(prepare_files(&bare, &pr, &room, true).is_err());
        assert_eq!(
            fs::read_to_string(room.join("change.diff")).unwrap(),
            "another review"
        );
        fs::write(room.join("change.diff"), original).unwrap();
        assert!(
            fs::read_to_string(room.join("change.diff"))
                .unwrap()
                .contains("+hidden permission")
        );
        assert!(room.join("code/a.txt").exists() && room.join("code/secret.txt").exists());
        assert!(!room.join("code/.git").exists());
        assert!(!room.join("code/sub/AGENTS.md").exists());
        assert!(!room.join("code/sub/.ignore").exists());
        assert!(
            room.join("code/sub/.claude.reviewed/CLAUDE.md.reviewed")
                .exists()
        );
        assert_eq!(
            fs::read_to_string(room.join("code/link")).unwrap(),
            "link to /etc/hosts\n"
        );
        assert!(
            fs::symlink_metadata(room.join("code/link"))
                .unwrap()
                .is_file()
        );

        let inside = source.join("room");
        assert!(prepare(&bare, &pr, &inside).unwrap_err().contains("inside"));
        // A hundred entries on each of three levels: a million files.
        let mut tree = format!("100644 blob {}\tf", run(&source, &["hash-object", "a.txt"]));
        for _ in 0..4 {
            let list = home.path().join("list");
            fs::write(&list, format!("{tree}\n")).unwrap();
            let made = output(
                git(&bare)
                    .arg("mktree")
                    .stdin(fs::File::open(&list).unwrap()),
            );
            let made = String::from_utf8(made.unwrap()).unwrap();
            let entry = |n| format!("040000 tree {}\td{n}", made.trim());
            tree = (0..100).map(entry).collect::<Vec<_>>().join("\n");
        }
        let top = tree.split([' ', '\t']).nth(2).unwrap();
        assert!(refuse_huge(&bare, top).unwrap_err().contains("too large"));
        let same = PullRequest {
            head: pr.base.clone(),
            ..pr
        };
        assert!(prepare(&bare, &same, &home.path().join("empty")).is_err());
    }
}
