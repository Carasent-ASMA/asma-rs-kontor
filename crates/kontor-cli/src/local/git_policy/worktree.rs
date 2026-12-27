//! Create one fresh local worktree from a selected, pinned Git preview.
//! A failed hook or interrupted write is not permission to adopt or reset it.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use kontor_core::id::ContentHash;
use kontor_core::publication::CommitSha;
use kontor_mcp::{Envelope, ToolSpec};
use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, openat, statat};
use rustix::io::Errno;
use serde_json::{Value, json};

use super::{Selection, inspect};
use crate::output::{self, ExitClass};

pub(in crate::local) mod task;

type Result<T> = std::result::Result<T, &'static str>;

fn git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    // Hooks and Git subprocesses may have exported the caller's repository,
    // index, config overrides or object stores. Honour the selected repo's own
    // settings and hooks, never the caller's transient Git context.
    for (k, _) in std::env::vars_os() {
        if k.as_encoded_bytes().starts_with(b"GIT_") {
            cmd.env_remove(k);
        }
    }
    cmd.current_dir(root)
        .stdin(Stdio::null())
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("--no-replace-objects");
    cmd
}

fn read(root: &Path, args: &[&str]) -> Result<String> {
    let output = git(root)
        .args(args)
        .output()
        .map_err(|_| "git_unavailable")?;
    if !output.status.success() {
        return Err("git_read_refused");
    }
    String::from_utf8(output.stdout)
        .map(|s| s.trim_end_matches('\n').to_owned())
        .map_err(|_| "invalid_git_readback")
}

fn repository(url: &str) -> Result<&str> {
    let path = [
        "git@github.com:",
        "https://github.com/",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))
    .ok_or("unsupported_git_origin")?;
    Ok(path.strip_suffix(".git").unwrap_or(path))
}

fn verify_root(root: &Path, alias: &str, selection: &Selection) -> Result<String> {
    if Path::new(&read(root, &["rev-parse", "--show-toplevel"])?) != root
        || !root.canonicalize().is_ok_and(|p| p == root)
    {
        return Err("checkout_root_mismatch");
    }
    if selection.project["forge"]["kind"].as_str() != Some("github") {
        return Err("unsupported_forge");
    }
    let repos = selection.project["forge"]["repositories"]
        .as_sequence()
        .ok_or("missing_repositories")?;
    let mut allowed = repos
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.strip_suffix(".git").unwrap_or(s))
        .filter(|name| name.split_once('/').is_some_and(|(_, tail)| tail == alias));
    let expected = allowed.next().ok_or("unlisted_repository")?;
    let origin = read(root, &["remote", "get-url", "--all", "origin"])?;
    if allowed.next().is_some()
        || repository(&origin)? != expected
        || (alias == selection.body["preview"]["module"]
            && selection
                .module_url
                .as_deref()
                .is_some_and(|url| repository(url) != Ok(expected)))
    {
        return Err("repository_origin_mismatch");
    }
    read(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
}

#[derive(PartialEq)]
struct Plan {
    project: PathBuf,
    source: PathBuf,
    common: String,
    target: PathBuf,
    branch: String,
    base: String,
    pin: String,
}

impl Plan {
    fn load(args: &Value) -> Result<Self> {
        Self::from_selection(args, &inspect(args)?)
    }

    fn from_selection(args: &Value, selected: &Selection) -> Result<Self> {
        let policy = &selected.body;
        let preview = &policy["preview"];
        let pin = args["base_commit"].as_str().ok_or("missing_base_commit")?;
        CommitSha::parse(pin).map_err(|_| "invalid_base_commit")?;
        let project = Path::new(
            args["project_root"]
                .as_str()
                .ok_or("missing_project_root")?,
        )
        .canonicalize()
        .map_err(|_| "invalid_project_root")?;
        let root = policy["repository_root_alias"]
            .as_str()
            .ok_or("missing_root_alias")?;
        let module = preview["module"].as_str().ok_or("missing_module")?;
        let common = verify_root(&project, root, selected)?;
        let relative = preview["worktree"].as_str().ok_or("missing_worktree")?;
        if relative.split('/').any(|p| p.eq_ignore_ascii_case(".git")) {
            return Err("protected_git_directory");
        }
        let target = project.join(relative);
        if !target.starts_with(&project) || target.starts_with(&common) {
            return Err("protected_worktree_target");
        }
        let (source, common) = if module == root {
            (project.clone(), common)
        } else {
            let source = project.join(
                policy["modules"][module]["path"]
                    .as_str()
                    .ok_or("unknown_module")?,
            );
            let module_common = verify_root(&source, module, selected)?;
            if module_common == common {
                return Err("module_is_project_checkout");
            }
            (source, module_common)
        };
        if target.starts_with(&common) || (source != project && target.starts_with(&source)) {
            return Err("protected_worktree_target");
        }
        Ok(Self {
            project,
            source,
            common,
            target,
            branch: preview["branch"]
                .as_str()
                .ok_or("missing_branch")?
                .to_owned(),
            base: format!(
                "refs/remotes/origin/{}",
                preview["base_branch"].as_str().ok_or("missing_base")?
            ),
            pin: pin.to_owned(),
        })
    }

    fn untracked_target(&self, include_head: bool) -> Result<()> {
        // A missing tracked file may be an intentional deletion. Never turn
        // it (or one of its ancestors) into a new directory.
        let relative = self
            .target
            .strip_prefix(&self.project)
            .map_err(|_| "invalid_worktree_target")?;
        let first = relative
            .iter()
            .next()
            .and_then(|p| p.to_str())
            .ok_or("invalid_worktree_target")?;
        let tracked = read(
            &self.project,
            &["--literal-pathspecs", "ls-files", "-z", "--", first],
        )?;
        let committed = if include_head {
            read(
                &self.project,
                &[
                    "--literal-pathspecs",
                    "ls-tree",
                    "-rz",
                    "--name-only",
                    "HEAD",
                    "--",
                    first,
                ],
            )?
        } else {
            String::new()
        };
        if tracked
            .split_terminator('\0')
            .chain(committed.split_terminator('\0'))
            .any(|p| relative.starts_with(p) || Path::new(p).starts_with(relative))
        {
            return Err("tracked_worktree_target");
        }
        Ok(())
    }

    fn fresh(&self) -> Result<()> {
        self.untracked_target(false)?;
        if read(
            &self.source,
            &["show-ref", "--verify", "--hash", &self.base],
        )? != self.pin
            || read(&self.source, &["cat-file", "-t", &self.pin])? != "commit"
        {
            return Err("base_commit_mismatch");
        }
        let refs = read(
            &self.source,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes",
            ],
        )?;
        let local = format!("refs/heads/{}", self.branch);
        let suffix = format!("/{}", self.branch);
        if refs
            .lines()
            .any(|r| r == local || (r.starts_with("refs/remotes/") && r.ends_with(&suffix)))
        {
            return Err("branch_already_exists");
        }
        if self.registered()? {
            return Err("worktree_already_registered");
        }
        Ok(())
    }

    fn registered(&self) -> Result<bool> {
        let entries = read(&self.source, &["worktree", "list", "--porcelain", "-z"])?;
        Ok(entries.split('\0').any(|entry| {
            entry
                .strip_prefix("worktree ")
                .is_some_and(|p| Path::new(p) == self.target)
        }))
    }

    fn verify(&self) -> Result<()> {
        if !self.registered()?
            || !self.target.canonicalize().is_ok_and(|p| p == self.target)
            || Path::new(&read(&self.target, &["rev-parse", "--show-toplevel"])?) != self.target
            || read(
                &self.target,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )? != self.common
            || read(&self.target, &["symbolic-ref", "HEAD"])?
                != format!("refs/heads/{}", self.branch)
            || read(&self.target, &["rev-parse", "--verify", "HEAD"])? != self.pin
        {
            return Err("worktree_readback_mismatch");
        }
        Ok(())
    }
}

// Anchor every component to its open parent. Never traverse a link, another
// checkout or a Git administrative directory while reserving a destination.
fn parent_dir(plan: &Plan, create: bool) -> Result<File> {
    let path = plan.target.parent().ok_or("invalid_worktree_parent")?;
    let mut parent = File::open(&plan.project).map_err(|_| "missing_project_root")?;
    for part in path
        .strip_prefix(&plan.project)
        .map_err(|_| "invalid_worktree_parent")?
    {
        if create {
            match mkdirat(&parent, part, Mode::RWXU) {
                Ok(()) | Err(Errno::EXIST) => (),
                Err(_) => return Err("worktree_parent_unwritable"),
            }
        }
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        parent = openat(&parent, part, flags, Mode::empty())
            .map(File::from)
            .map_err(|_| "unsafe_worktree_parent")?;
        if !matches!(
            statat(&parent, ".git", AtFlags::SYMLINK_NOFOLLOW),
            Err(Errno::NOENT)
        ) {
            return Err("nested_worktree_parent");
        }
    }
    Ok(parent)
}

fn unconfirmed(rule: &str) -> Value {
    json!({"code":"delivery_unconfirmed", "rule":rule,
        "action":"inspect the recorded checkout and Git hooks before any further write"})
}

fn worktree(plan: &Plan) -> Result<Value> {
    let key = json!([
        plan.common,
        plan.source,
        plan.target,
        plan.branch,
        plan.base,
        plan.pin
    ]);
    let digest = ContentHash::of(key.to_string().as_bytes());
    let intent = format!(".kontor-{}", digest.as_str());
    let leaf = plan.target.file_name().ok_or("missing_worktree_leaf")?;
    let present = match fs::symlink_metadata(&plan.target) {
        Ok(meta) if meta.is_dir() => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        _ => return Err("unsafe_worktree_target"),
    };
    if !present {
        plan.fresh()?;
    }
    let parent = parent_dir(plan, !present)?;
    let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let state = |meta: &fs::Metadata| format!("pending\nverified {} {}\n", meta.dev(), meta.ino());
    if present {
        let file = openat(
            &parent,
            intent.as_str(),
            flags | OFlags::RDONLY,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|_| "worktree_already_exists")?;
        let meta = file.metadata().map_err(|_| "invalid_worktree_receipt")?;
        if !meta.is_file() || meta.nlink() != 1 || meta.len() > 128 {
            return Err("invalid_worktree_receipt");
        }
        let mut receipt = String::new();
        file.take(129)
            .read_to_string(&mut receipt)
            .map_err(|_| "invalid_worktree_receipt")?;
        let dir = fs::symlink_metadata(&plan.target).map_err(|_| "worktree_changed")?;
        if receipt != state(&dir) || plan.verify().is_err() {
            return Ok(unconfirmed("worktree_changed_or_incomplete"));
        }
    } else {
        let mut file = openat(
            &parent,
            intent.as_str(),
            flags | OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
            Mode::RUSR | Mode::WUSR,
        )
        .map(File::from)
        .map_err(|_| "worktree_intent_not_fresh")?;
        file.write_all(b"pending\n")
            .and_then(|_| file.sync_all())
            .and_then(|_| parent.sync_all())
            .map_err(|_| "worktree_intent_not_saved")?;
        mkdirat(&parent, leaf, Mode::RWXU).map_err(|_| "worktree_target_not_fresh")?;
        let claimed = openat(
            &parent,
            leaf,
            flags | OFlags::DIRECTORY | OFlags::RDONLY,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(|_| "worktree_changed")?;
        let dir = claimed.metadata().map_err(|_| "worktree_changed")?;
        if !fs::symlink_metadata(&plan.target).is_ok_and(|now| state(&dir) == state(&now))
            || !plan
                .target
                .canonicalize()
                .is_ok_and(|path| path == plan.target)
        {
            return Err("worktree_changed");
        }
        let created = git(&plan.source)
            .args([
                "worktree",
                "add",
                "--no-track",
                "--no-guess-remote",
                "-b",
                &plan.branch,
            ])
            .arg(&plan.target)
            .arg(&plan.pin)
            .output()
            .is_ok_and(|out| out.status.success());
        let verified = plan.verify().is_ok()
            && fs::symlink_metadata(&plan.target).is_ok_and(|now| state(&dir) == state(&now));
        if !created || !verified {
            return Ok(unconfirmed("git_worktree_add_unconfirmed"));
        }
        if file
            .write_all(format!("verified {} {}\n", dir.dev(), dir.ino()).as_bytes())
            .and_then(|_| file.sync_all())
            .is_err()
        {
            return Ok(unconfirmed("worktree_receipt_not_saved"));
        }
    }
    Ok(
        json!({"result":if present {"existing"} else {"created"}, "branch":plan.branch,
        "destination":plan.target, "base_ref":plan.base, "head_commit":plan.pin, "intent":digest,
        "tracker_verified":false, "publication_authority":false}),
    )
}

pub(in crate::local) fn worktree_add(tool: &'static ToolSpec, arguments: &Value) -> ExitClass {
    match Plan::load(arguments).and_then(|plan| worktree(&plan)) {
        Ok(body) => output::emit(&Envelope {
            tool: tool.name.to_owned(),
            status: if body["code"].is_null() { 200 } else { 409 },
            body,
        }),
        Err(rule) => output::emit_local(
            tool.name,
            "invalid_request",
            rule,
            "check the selected Git policy, project root, pinned origin base and existing worktrees",
        ),
    }
}
