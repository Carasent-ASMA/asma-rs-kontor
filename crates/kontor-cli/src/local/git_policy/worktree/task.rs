//! Prepare one pending base merge under the selected project's local Git writer.
//! The owning workflow supplies the assigned task and freshly verified forge pins.
//! Never infer a grant, publish, replay an uncertain write or discard a resolution.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use kontor_core::publication::CommitSha;
use kontor_mcp::{Envelope, ToolSpec};
use serde_json::{Value, json};

use super::{Plan, Result, git, inspect, read, unconfirmed, verify_root};
use crate::output::{self, ExitClass};

mod lfs;

#[derive(PartialEq)]
struct Task {
    plan: Plan,
    base: String,
    policy: Value,
    config: PathBuf,
    git_dir: PathBuf,
    identity: (u64, u64),
    front_door: String,
    filters: Option<lfs::Proof>,
}

fn boundary(plan: &Plan, base: &str) -> Result<Option<lfs::Proof>> {
    // Only the exact dormant pair may reach the combined proof.
    let root = &plan.target;
    let mut filtered = false;
    let mut ours = false;
    let settings = read(root, &["config", "--null", "--name-only", "--list"])?;
    for key in settings.split_terminator('\0') {
        let k = key.to_ascii_lowercase();
        filtered |= k.starts_with("filter.");
        ours |= key == "merge.ours.driver";
        if (k == "merge.ff"
            && read(root, &["config", "--get-all", "merge.ff"])?
                .lines()
                .any(|v| v.eq_ignore_ascii_case("only")))
            || (k.starts_with("merge.") && k.ends_with(".driver") && key != "merge.ours.driver")
            || (k.starts_with("branch.") && k.ends_with(".mergeoptions"))
            || k.starts_with("hook.")
            || k.starts_with("rerere.")
            || matches!(
                k.as_str(),
                "merge.default"
                    | "merge.autostash"
                    | "core.fsmonitor"
                    | "core.sparsecheckout"
                    | "merge.verifysignatures"
                    | "submodule.recurse"
                    | "attr.tree"
            )
        {
            return Err("unsupported_git_execution_settings");
        }
    }
    let hooks = read(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    )?;
    for name in ["post-index-change", "reference-transaction"] {
        match fs::metadata(Path::new(&hooks).join(name)) {
            Ok(meta) if meta.is_file() && meta.permissions().mode() & 0o111 == 0 => (),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => return Err("unsupported_git_hook"),
        }
    }
    (filtered || ours)
        .then(|| lfs::Proof::capture(plan, base, ours))
        .transpose()
}

// A selected adapter holds the worktree Git directory lock across admission,
// execution and readback. Only that same open file description can renew the
// existing exclusive lock. A path, marker or claimed caller name cannot.
fn delegated_checkout(root: &Path, git_dir: &Path) -> Result<()> {
    const DENIED: &str = "project_cli_admission_required";
    let inherited = File::from(
        std::io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| DENIED)?,
    );
    let observed = inherited.metadata().map_err(|_| DENIED)?;
    let directory = File::open(git_dir).map_err(|_| DENIED)?;
    let expected = directory.metadata().map_err(|_| DENIED)?;
    let uid = rustix::process::geteuid().as_raw();
    if !observed.is_dir()
        || observed.uid() != uid
        || fs::metadata(root).map_err(|_| DENIED)?.uid() != uid
        || (observed.dev(), observed.ino()) != (expected.dev(), expected.ino())
        || std::env::current_dir().map_err(|_| DENIED)? != root
        || !matches!(directory.try_lock(), Err(std::fs::TryLockError::WouldBlock))
        || inherited.try_lock().is_err()
    {
        return Err(DENIED);
    }
    Ok(())
}

// Require a single registered checkout and three direct, unambiguous refs.
// A symbolic alias at the same commit must not stand in for the named base.
fn verify_assignment(plan: &Plan, base: &str) -> Result<()> {
    let root = &plan.target;
    let target = &plan.branch;
    let head = &plan.pin;
    let owners = read(root, &["worktree", "list", "--porcelain", "-z"])?;
    let local = format!("refs/heads/{target}");
    let remote = format!("refs/remotes/origin/{target}");
    let assigned = format!("branch {local}");
    let mut matches = owners
        .split("\0\0")
        .filter(|entry| entry.split('\0').any(|v| v == assigned));
    let owner = matches.next().ok_or("unowned_checkout")?;
    if matches.next().is_some()
        || !owner.starts_with(&format!("worktree {}\0", root.display()))
        || owner
            .split('\0')
            .any(|v| v.starts_with("locked") || v.starts_with("prunable"))
    {
        return Err("ambiguous_checkout_owner");
    }
    if read(
        root,
        &["config", "--get-all", &format!("branch.{target}.remote")],
    )? != "origin"
        || read(
            root,
            &["config", "--get-all", &format!("branch.{target}.merge")],
        )? != local
    {
        return Err("ambiguous_task_upstream");
    }
    let refs = read(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(symref)%00%(upstream)%00%(upstream:remotename)%00%(upstream:remoteref)",
            &local,
            &remote,
            &plan.base,
        ],
    )?;
    let actual: Vec<_> = refs.lines().collect();
    if actual.len() != 3
        || !actual.contains(&format!("{local}\0{head}\0\0{remote}\0origin\0{local}").as_str())
        || !actual.contains(&format!("{remote}\0{head}\0\0\0\0").as_str())
        || !actual.contains(&format!("{}\0{base}\0\0\0\0", plan.base).as_str())
        || read(root, &["cat-file", "-t", base])? != "commit"
    {
        return Err("pinned_refs_mismatch");
    }
    Ok(())
}

impl Task {
    fn load(args: &Value) -> Result<Self> {
        let string = |key: &str| args[key].as_str().ok_or("missing_integration_input");
        let target = string("target_branch")?;
        let head = string("expected_head")?;
        CommitSha::parse(head).map_err(|_| "invalid_expected_head")?;
        let selected = inspect(args)?;
        let cli = &selected.project["cli"];
        let front_door = cli["command"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("project_writer_not_selected")?;
        let delegated = front_door != "kontor";
        let verb = if delegated {
            "git"
        } else {
            "git-task-integrate"
        };
        if !cli["verbs"]
            .as_sequence()
            .is_some_and(|verbs| verbs.iter().any(|v| v.as_str() == Some(verb)))
            || (delegated && cli["operations"]["git-task-integrate"].as_str() != Some("kontor"))
        {
            return Err("project_writer_not_selected");
        }
        if selected.body["preview"]["base_branch"] != string("base_branch")? {
            return Err("task_base_branch_mismatch");
        }
        let mut plan = Plan::from_selection(args, &selected)?;
        let base = std::mem::replace(&mut plan.pin, head.to_owned());
        if plan.branch != target {
            return Err("task_branch_mismatch");
        }
        let root = &plan.target;
        super::parent_dir(&plan, false)?;
        plan.untracked_target(true)?;
        plan.verify()?;
        let alias = selected.body["preview"]["module"]
            .as_str()
            .ok_or("missing_module")?;
        if verify_root(root, alias, &selected)? != plan.common {
            return Err("checkout_root_mismatch");
        }
        verify_assignment(&plan, &base)?;
        let git_dir = PathBuf::from(read(root, &["rev-parse", "--absolute-git-dir"])?);
        if !git_dir.starts_with(Path::new(&plan.common).join("worktrees"))
            || git_dir.canonicalize().ok().as_ref() != Some(&git_dir)
        {
            return Err("invalid_task_git_directory");
        }
        if delegated {
            delegated_checkout(root, &git_dir)?;
        }
        let meta = fs::metadata(root).map_err(|_| "worktree_changed")?;
        let config = Path::new(string("config_dir")?)
            .canonicalize()
            .map_err(|_| "invalid_config_dir")?;
        if config.starts_with(root)
            || !config
                .join("orchestration/orchestration.yml")
                .canonicalize()
                .is_ok_and(|entry| !entry.starts_with(root))
            || ["catalog", "publication_policy"]
                .iter()
                .filter_map(|name| args[name].as_str())
                .any(|file| {
                    !Path::new(file)
                        .canonicalize()
                        .is_ok_and(|path| !path.starts_with(root))
                })
        {
            return Err("settings_inside_task");
        }
        let filters = boundary(&plan, &base)?;
        Ok(Self {
            filters,
            plan,
            base,
            policy: selected.body,
            config,
            git_dir,
            identity: (meta.dev(), meta.ino()),
            front_door: front_door.to_owned(),
        })
    }

    fn recheck_boundary(&self) -> Result<()> {
        if boundary(&self.plan, &self.base)? != self.filters {
            return Err("integration_inputs_changed");
        }
        Ok(())
    }

    fn check(&self) -> Result<bool> {
        let root = &self.plan.target;
        self.recheck_boundary()?;
        for name in [
            "MERGE_HEAD",
            "MERGE_MODE",
            "AUTO_MERGE",
            "MERGE_MSG",
            "SQUASH_MSG",
            "MERGE_RR",
            "HEAD.lock",
            "MERGE_AUTOSTASH",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "REBASE_HEAD",
            "BISECT_LOG",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
            "index.lock",
        ] {
            if !fs::symlink_metadata(self.git_dir.join(name))
                .is_err_and(|e| e.kind() == ErrorKind::NotFound)
            {
                return Err("existing_git_operation");
            }
        }
        if read(root, &["rev-parse", "--is-shallow-repository"])? != "false"
            || !read(
                root,
                &["for-each-ref", "--format=%(refname)", "refs/replace"],
            )?
            .is_empty()
            || Path::new(&self.plan.common)
                .join("info/grafts")
                .try_exists()
                .map_err(|_| "unknown_history")?
        {
            return Err("unsupported_git_history");
        }
        if Path::new(&self.plan.common)
            .join("rr-cache")
            .try_exists()
            .map_err(|_| "unknown_rerere_state")?
        {
            return Err("unsupported_rerere_state");
        }
        if read(root, &["ls-files", "-v", "-z"])?
            .split_terminator('\0')
            .any(|row| !row.starts_with("H "))
            || read(root, &["ls-files", "--stage", "-z"])?
                .split_terminator('\0')
                .any(|row| row.starts_with("160000 "))
            || read(root, &["ls-tree", "-r", "-z", &self.base])?
                .split_terminator('\0')
                .any(|row| row.starts_with("160000 "))
        {
            return Err("unsupported_index_or_gitlink");
        }
        self.recheck_boundary()?;
        if !read(
            root,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignored=matching",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty()
        {
            return Err("task_checkout_dirty");
        }
        let ancestor = read(root, &["merge-base", "--all", &self.plan.pin, &self.base])?;
        CommitSha::parse(&ancestor).map_err(|_| "ambiguous_merge_base")?;
        Ok(ancestor == self.base)
    }

    fn outcome(&self, result: &str) -> Value {
        json!({
            "result":result, "project":self.policy["project_key"],
            "repository_alias":self.policy["preview"]["module"],
            "branch":self.plan.branch, "head_commit":self.plan.pin,
            "base_ref":self.plan.base, "base_commit":self.base,
            "destination":self.plan.target, "config_dir":self.config,
            "tracker_verified":false, "publication_authority":false
        })
    }

    // Compute the expected ort result independently of the checkout's index.
    // This can write Git objects. Run it only after durable preparation intent.
    fn projection(&self) -> Result<Option<String>> {
        self.recheck_boundary()?;
        let out = git(&self.plan.target)
            .args([
                "merge-tree",
                "--write-tree",
                "--no-messages",
                &self.plan.pin,
                &self.base,
            ])
            .output()
            .map_err(|_| "projection_unavailable")?;
        let tree = std::str::from_utf8(&out.stdout)
            .ok()
            .and_then(|s| s.lines().next())
            .ok_or("projection_unavailable")?;
        CommitSha::parse(tree).map_err(|_| "projection_unavailable")?;
        if let Some(proof) = &self.filters {
            proof.verify_projection(&self.plan.target, tree)?;
        }
        match out.status.code() {
            Some(0) => Ok(Some(tree.to_owned())),
            Some(1) => Ok(None),
            _ => Err("projection_unavailable"),
        }
    }

    fn readback(
        &self,
        args: &Value,
        status: Option<i32>,
        projection: Option<String>,
    ) -> Result<Value> {
        if Self::load(args)? != *self
            || fs::read_to_string(self.git_dir.join("MERGE_HEAD")).ok()
                != Some(format!("{}\n", self.base))
            || read(&self.plan.target, &["rev-parse", "--verify", "ORIG_HEAD"])? != self.plan.pin
        {
            return Err("integration_readback_mismatch");
        }
        self.recheck_boundary()?;
        let conflicts = read(
            &self.plan.target,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--name-only",
                "--diff-filter=U",
                "-z",
            ],
        )?;
        match (status, conflicts.is_empty(), projection) {
            (Some(0), true, Some(tree)) => {
                self.recheck_boundary()?;
                if read(&self.plan.target, &["write-tree"])? != tree {
                    return Err("unexpected_pending_index");
                }
                self.recheck_boundary()?;
                if !read(
                    &self.plan.target,
                    &[
                        "diff",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--name-only",
                        "-z",
                    ],
                )?
                .is_empty()
                {
                    return Err("unexpected_worktree_edits");
                }
                Ok(self.outcome("prepared"))
            }
            (Some(1), false, None) => {
                let mut body = self.outcome("conflicts");
                body["code"] = "revision_conflict".into();
                body["paths"] = json!(conflicts.split_terminator('\0').collect::<Vec<_>>());
                Ok(body)
            }
            _ => Err("integration_result_unconfirmed"),
        }
    }
}

fn prepare(args: &Value) -> Result<Value> {
    if std::env::vars_os().any(|(k, _)| {
        k.as_encoded_bytes().starts_with(b"GIT_CONFIG")
            || k.as_encoded_bytes().starts_with(b"GIT_ATTR_")
    }) {
        return Err("transient_git_configuration");
    }
    let task = Task::load(args)?;
    let current = task.check()?;
    // One attempt per assigned checkout and task head. A different base does
    // not clear an earlier uncertain write. An owner reconciles that first.
    let path = task
        .git_dir
        .join(format!("kontor-integrate-{}", task.plan.pin));
    if !fs::symlink_metadata(&path).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Err("inspect_existing_integration_intent");
    }
    if current {
        return Ok(task.outcome("current"));
    }
    if args["mode"] == "check" {
        return Ok(task.outcome("eligible"));
    }
    if args["mode"] != "prepare" {
        return Err("invalid_integration_mode");
    }
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|_| "inspect_existing_integration_intent")?;
    writeln!(file, "{}", task.outcome("pending"))
        .and_then(|_| file.sync_all())
        .and_then(|_| File::open(&task.git_dir)?.sync_all())
        .map_err(|_| "integration_intent_not_saved")?;
    let still_owned = |file: &File| {
        file.metadata()
            .and_then(|initial| {
                fs::symlink_metadata(&path).map(|live| {
                    live.is_file()
                        && live.nlink() == 1
                        && (initial.dev(), initial.ino()) == (live.dev(), live.ino())
                })
            })
            .unwrap_or(false)
    };
    let projection = task.projection()?;
    if task.check() != Ok(false) || Task::load(args).as_ref() != Ok(&task) || !still_owned(&file) {
        return Err("integration_inputs_changed");
    }
    let status = git(&task.plan.target)
        .args([
            "merge",
            "--no-ff",
            "--no-commit",
            "--no-edit",
            "--no-autostash",
            "--no-overwrite-ignore",
            "--strategy=ort",
            &task.base,
        ])
        .output()
        .ok()
        .and_then(|o| o.status.code());
    let Ok(outcome) = task.readback(args, status, projection) else {
        return Ok(unconfirmed("integration_unconfirmed"));
    };
    if task.recheck_boundary().is_err()
        || !still_owned(&file)
        || writeln!(file, "{}", outcome)
            .and_then(|_| file.sync_all())
            .is_err()
    {
        return Ok(unconfirmed("integration_receipt_not_saved"));
    }
    Ok(outcome)
}

pub(in crate::local) fn integrate(tool: &'static ToolSpec, args: &Value) -> ExitClass {
    match prepare(args) {
        Ok(body) => output::emit(&Envelope {
            tool: tool.name.to_owned(),
            status: if body["code"].is_null() { 200 } else { 409 },
            body,
        }),
        Err(rule) => output::emit_local(
            tool.name,
            "invalid_request",
            rule,
            "verify project writer, assignment, clean checkout, exact pins and any outstanding merge before proceeding",
        ),
    }
}
