//! `kontor git checkout` parity and safety on real small Git workspaces.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

fn clean_environment(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    for name in [
        "KONTOR_CONFIG_DIR",
        "KONTOR_COMPLETE",
        "COMPLETE",
        "COLUMNS",
        "LINES",
    ] {
        command.env_remove(name);
    }
}

fn git_output(cwd: &Path, args: &[&str]) -> Output {
    let mut command = Command::new("git");
    clean_environment(&mut command);
    command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command.output().expect("git runs")
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = git_output(cwd, args);
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn git_try(cwd: &Path, args: &[&str]) -> Output {
    git_output(cwd, args)
}

fn init_repo(path: &Path, origin: Option<&Path>) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q", "-b", "master"]);
    git(path, &["config", "user.name", "Test"]);
    git(path, &["config", "user.email", "test@example.com"]);
    fs::write(path.join("tracked.txt"), "base\n").unwrap();
    fs::write(path.join("unstaged.txt"), "base unstaged\n").unwrap();
    git(path, &["add", "tracked.txt", "unstaged.txt"]);
    git(path, &["commit", "-qm", "base"]);
    if let Some(origin) = origin {
        fs::create_dir_all(origin).unwrap();
        git(origin, &["init", "-q", "--bare", "-b", "master"]);
        git(
            path,
            &[
                "remote",
                "add",
                "origin",
                origin.to_str().expect("utf-8 origin"),
            ],
        );
        git(path, &["push", "-q", "-u", "origin", "master"]);
    }
}

fn write_config(
    folder: &Path,
    base_branch: &str,
    modules_root: Option<&str>,
    layout: Option<&str>,
) {
    fs::create_dir_all(folder.join("orchestration")).unwrap();
    let mut text = String::from("schema_version: 1\nproject:\n  key: EXM\n");
    text.push_str("  repository_catalog: modules.yml\n");
    if let Some(modules) = modules_root {
        text.push_str(&format!("  resource_roots:\n    modules: '{modules}'\n"));
    }
    if let Some(layout) = layout {
        text.push_str(&format!("  worktree_layout: '{layout}'\n"));
    }
    text.push_str(&format!("  forge:\n    base_branch: '{base_branch}'\n"));
    fs::write(folder.join("orchestration/orchestration.yml"), text).unwrap();
}

fn write_catalog(root: &Path, entries: &[&str]) {
    let mut text = String::from("version: 1\ndefaults:\n  branch: master\nmodules:\n");
    for path in entries {
        text.push_str(&format!(
            "  - path: {path}\n    url: git@example.invalid:example/{}.git\n",
            path.rsplit('/').next().unwrap()
        ));
    }
    fs::write(root.join("modules.yml"), text).unwrap();
}

#[derive(Clone, Copy, Debug)]
enum ModuleLayout {
    InFolder,
    ExternalGitDir,
    SeparateGitDir,
}

struct Fixture {
    temp: TempDir,
    config: PathBuf,
    root: PathBuf,
    origins: PathBuf,
    layout: ModuleLayout,
}

impl Fixture {
    fn new(entries: &[&str]) -> Self {
        Self::with_layout(entries, ModuleLayout::InFolder)
    }

    fn new_submodule_layout(entries: &[&str]) -> Self {
        Self::with_layout(entries, ModuleLayout::ExternalGitDir)
    }

    fn new_separate_git_dir_layout(entries: &[&str]) -> Self {
        Self::with_layout(entries, ModuleLayout::SeparateGitDir)
    }

    fn with_layout(entries: &[&str], layout: ModuleLayout) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("example-work");
        let origins = temp.path().join("origins");
        init_repo(&root, Some(&temp.path().join("root-origin.git")));
        write_catalog(&root, entries);
        let mut ignore = vec![".worktrees/".to_owned(), "_tools/".to_owned()];
        for path in entries {
            ignore.push(format!("/{path}/"));
        }
        fs::write(root.join(".gitignore"), format!("{}\n", ignore.join("\n"))).unwrap();
        git(&root, &["add", ".gitignore", "modules.yml"]);
        git(&root, &["commit", "-qm", "workspace"]);
        git(&root, &["push", "-q", "origin", "master"]);
        let config = temp.path().join("config");
        write_config(
            &config,
            "master",
            Some("example-org/example-root"),
            Some(".worktrees/<key-slug>/<module>"),
        );
        Fixture {
            temp,
            config,
            root,
            origins,
            layout,
        }
    }

    fn module(&self, path: &str) -> PathBuf {
        if matches!(self.layout, ModuleLayout::SeparateGitDir) {
            return self.clone_separate_git_dir_module(path);
        }
        let module = self.root.join(path);
        let origin = self.origin(path);
        init_repo(&module, Some(&origin));
        if matches!(self.layout, ModuleLayout::ExternalGitDir) {
            self.externalize_module_git_dir(path, &module);
        }
        module
    }

    fn clone_separate_git_dir_module(&self, path: &str) -> PathBuf {
        let origin = self.origin(path);
        let seed = self
            .temp
            .path()
            .join(format!("seed-separate-{}", path.replace('/', "-")));
        init_repo(&seed, Some(&origin));
        let git_dir = self.root.join(".git/modules").join(path);
        let module = self.root.join(path);
        fs::create_dir_all(git_dir.parent().unwrap()).unwrap();
        fs::create_dir_all(module.parent().unwrap()).unwrap();
        git(
            self.temp.path(),
            &[
                "clone",
                "-q",
                "--separate-git-dir",
                git_dir.to_str().unwrap(),
                origin.to_str().unwrap(),
                module.to_str().unwrap(),
            ],
        );
        git(&module, &["config", "user.name", "Test"]);
        git(&module, &["config", "user.email", "test@example.com"]);
        fs::remove_dir_all(seed).unwrap();
        assert!(module.join(".git").is_file());
        let worktree = git_try(&module, &["config", "--get", "core.worktree"]);
        assert!(
            !worktree.status.success()
                || String::from_utf8_lossy(&worktree.stdout).trim().is_empty(),
            "separate-git-dir clone must have empty core.worktree"
        );
        let listed = git(&module, &["worktree", "list", "--porcelain"]);
        let first = listed
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("worktree "))
            .unwrap_or_else(|| panic!("missing first worktree entry: {listed}"));
        assert_eq!(
            Path::new(first).canonicalize().unwrap(),
            git_dir.canonicalize().unwrap(),
            "test layout must make git worktree list name the separate Git folder"
        );
        module
    }

    fn externalize_module_git_dir(&self, path: &str, module: &Path) {
        let git_dir = self.root.join(".git/modules").join(path);
        fs::create_dir_all(git_dir.parent().unwrap()).unwrap();
        fs::rename(module.join(".git"), &git_dir).unwrap();
        let depth = path.split('/').count();
        let git_dir_reference = format!("{}.git/modules/{path}", "../".repeat(depth));
        fs::write(
            module.join(".git"),
            format!("gitdir: {git_dir_reference}\n"),
        )
        .unwrap();
        let worktree_reference = format!("{}{path}", "../".repeat(depth + 2));
        git(module, &["config", "core.worktree", &worktree_reference]);
        assert!(module.join(".git").is_file());
        let listed = git(module, &["worktree", "list", "--porcelain"]);
        let first = listed
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("worktree "))
            .unwrap_or_else(|| panic!("missing first worktree entry: {listed}"));
        assert_eq!(
            Path::new(first).canonicalize().unwrap(),
            git_dir.canonicalize().unwrap(),
            "test layout must make git worktree list name the external Git folder"
        );
        assert_ne!(
            Path::new(first).canonicalize().unwrap(),
            module.canonicalize().unwrap()
        );
        assert_eq!(
            git_dir
                .join(git(module, &["config", "--get", "core.worktree"]))
                .canonicalize()
                .unwrap(),
            module.canonicalize().unwrap()
        );
    }

    fn absolute_git_dir(&self, path: &str) -> PathBuf {
        match self.layout {
            ModuleLayout::InFolder => self.root.join(path).join(".git"),
            ModuleLayout::ExternalGitDir | ModuleLayout::SeparateGitDir => {
                self.root.join(".git/modules").join(path)
            }
        }
    }

    fn origin(&self, path: &str) -> PathBuf {
        self.origins.join(format!("{}.git", path.replace('/', "-")))
    }

    fn command(&self, cwd: &Path) -> Command {
        let mut command = Command::new(binary());
        clean_environment(&mut command);
        command.current_dir(cwd);
        command
    }

    fn checkout(&self, cwd: &Path, arguments: &[&str]) -> Output {
        let mut command = self.command(cwd);
        command
            .arg("git")
            .arg("checkout")
            .arg("--config-dir")
            .arg(&self.config);
        command.args(arguments);
        command.output().unwrap()
    }
}

fn branch(path: &Path) -> String {
    git(path, &["rev-parse", "--abbrev-ref", "HEAD"])
}

fn head(path: &Path) -> String {
    git(path, &["rev-parse", "HEAD"])
}

fn status(path: &Path) -> String {
    git(path, &["status", "--porcelain=v1"])
}

fn index_state(path: &Path) -> String {
    git(path, &["ls-files", "-s"])
}

fn stash_entries(path: &Path) -> Vec<(String, String)> {
    let output = git(path, &["stash", "list", "--format=%H%x00%gs"]);
    output
        .split('\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.split_once('\0'))
        .map(|(oid, subject)| (oid.to_owned(), subject.to_owned()))
        .collect()
}

fn add_branch(repo: &Path, name: &str) {
    git(repo, &["branch", name]);
}

fn add_branch_with_file(repo: &Path, name: &str, file: &str, content: &str) {
    git(repo, &["checkout", "-q", "-b", name]);
    fs::write(repo.join(file), content).unwrap();
    git(repo, &["add", file]);
    git(repo, &["commit", "-qm", format!("{name} change").as_str()]);
    git(repo, &["checkout", "-q", "master"]);
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn clean_switch_reports_repo_before_and_after_and_keeps_worktree_clean() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch_with_file(&module, "develop", "develop.txt", "feature\n");
    let develop_head = git(&module, &["rev-parse", "develop"]);

    // Inferred scope from inside the module.
    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), develop_head);
    assert!(status(&module).is_empty());
    assert!(stash_entries(&module).is_empty());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Checkout complete for 1 repo(s)"));

    // --repo before the command word.
    let mut before = fixture.command(&fixture.root);
    before
        .args([
            "git",
            "--repo",
            "shared/one",
            "checkout",
            "master",
            "--config-dir",
        ])
        .arg(&fixture.config);
    let output = before.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), git(&module, &["rev-parse", "master"]));
}

#[test]
fn remote_only_branch_is_tracked_from_origin() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "-b", "feature/remote"]);
    fs::write(module.join("remote.txt"), "remote\n").unwrap();
    git(&module, &["add", "remote.txt"]);
    git(&module, &["commit", "-qm", "remote branch commit"]);
    let remote_head = git(&module, &["rev-parse", "HEAD"]);
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["push", "-q", "origin", "feature/remote"]);
    git(&module, &["branch", "-D", "feature/remote"]);
    assert_eq!(
        git(
            &module,
            &["rev-parse", "refs/remotes/origin/feature/remote"]
        ),
        remote_head
    );

    let output = fixture.checkout(&module, &["feature/remote"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "feature/remote");
    assert_eq!(head(&module), remote_head);
    assert_eq!(
        git(
            &module,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]
        ),
        "origin/feature/remote"
    );
    assert_eq!(git(&module, &["status", "--porcelain=v1"]), "");
}

#[test]
fn missing_target_falls_back_and_both_missing_change_nothing() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");

    // Default fallback is project.forge.base_branch (master).
    let output = fixture.checkout(&module, &["missing-target"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");

    fs::write(module.join("tracked.txt"), "dirty with missing target\n").unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
    );
    let output = fixture.checkout(
        &module,
        &[
            "missing-target",
            "--fallback-branch",
            "missing-fallback",
            "--safe-carry",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(
        combined(&output)
            .contains("neither 'missing-target' nor fallback 'missing-fallback' exists")
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module)
        ),
        before
    );
    assert!(
        stash_entries(&module).is_empty(),
        "a known blocker must not create a stash"
    );
    fs::write(module.join("tracked.txt"), "base\n").unwrap();
}

#[test]
fn dirty_repository_blocks_without_any_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked\n").unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        stash_entries(&module),
    );

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(combined(&output).contains("Checkout blocked"));
    assert!(combined(&output).contains("Uncommitted changes detected in: shared/one"));
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            stash_entries(&module)
        ),
        before
    );

    // A dry run without safe-carry still reports the block and changes nothing.
    let output = fixture.checkout(&module, &["develop", "--dry-run"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            stash_entries(&module)
        ),
        before
    );
}

#[test]
fn unpushed_commits_block_without_any_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("ahead.txt"), "ahead\n").unwrap();
    git(&module, &["add", "ahead.txt"]);
    git(&module, &["commit", "-qm", "unpushed"]);
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        stash_entries(&module),
    );

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(combined(&output).contains("Unpushed commits detected in: shared/one (+1 ahead)"));
    assert!(
        combined(&output).contains("Push current branch in all listed repos before checkout"),
        "{}",
        combined(&output)
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            stash_entries(&module)
        ),
        before
    );
}

#[test]
fn linked_dependencies_from_package_json_switch_with_the_named_repository() {
    let fixture = Fixture::new(&["shared/lib", "apps/app", "other/extra"]);
    let lib = fixture.module("shared/lib");
    let app = fixture.module("apps/app");
    let extra = fixture.module("other/extra");
    for repo in [&lib, &app, &extra] {
        add_branch(repo, "develop");
    }
    fs::write(
        app.join("package.json"),
        r#"{"dependencies":{"types":"link:../../shared/lib","ignored":"^1.0.0"}}"#,
    )
    .unwrap();
    git(&app, &["add", "package.json"]);
    git(&app, &["commit", "-qm", "link dependency"]);
    git(&app, &["push", "-q", "origin", "master"]);

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "apps/app"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&app), "develop");
    assert_eq!(branch(&lib), "develop");
    assert_eq!(branch(&extra), "master");
}

#[test]
fn no_package_json_switches_only_the_named_repository() {
    let fixture = Fixture::new(&["shared/lib", "apps/solo"]);
    let lib = fixture.module("shared/lib");
    let solo = fixture.module("apps/solo");
    add_branch(&lib, "develop");
    add_branch(&solo, "develop");

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "apps/solo"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&solo), "develop");
    assert_eq!(branch(&lib), "master");
}

#[test]
fn all_scope_switches_clean_repos_and_names_skipped_ones() {
    let fixture = Fixture::new(&["a/one", "b/two", "c/three"]);
    let one = fixture.module("a/one");
    let two = fixture.module("b/two");
    let three = fixture.module("c/three");
    for repo in [&one, &two, &three] {
        add_branch(repo, "develop");
    }
    fs::write(two.join("tracked.txt"), "dirty\n").unwrap();
    fs::write(three.join("ahead.txt"), "ahead\n").unwrap();
    git(&three, &["add", "ahead.txt"]);
    git(&three, &["commit", "-qm", "unpushed"]);
    let two_before = (
        branch(&two),
        head(&two),
        status(&two),
        index_state(&two),
        stash_entries(&two),
    );
    let three_before = (
        branch(&three),
        head(&three),
        status(&three),
        index_state(&three),
        stash_entries(&three),
    );

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&one), "develop");
    assert_eq!(branch(&fixture.root), "master");
    assert_eq!(
        (
            branch(&two),
            head(&two),
            status(&two),
            index_state(&two),
            stash_entries(&two)
        ),
        two_before
    );
    assert_eq!(
        (
            branch(&three),
            head(&three),
            status(&three),
            index_state(&three),
            stash_entries(&three)
        ),
        three_before
    );
    let text = combined(&output);
    assert!(text.contains("skipping repos"), "{text}");
    assert!(text.contains("b/two"), "{text}");
    assert!(text.contains("c/three"), "{text}");
}

#[test]
fn latest_that_cannot_fast_forward_reports_failure_after_switching() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "-b", "develop"]);
    fs::write(module.join("tracked.txt"), "local side\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "local side"]);
    let local_head = head(&module);
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["checkout", "-q", "-b", "origin-side"]);
    fs::write(module.join("tracked.txt"), "remote side\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "remote side"]);
    git(
        &module,
        &["push", "-q", "origin", "origin-side:refs/heads/develop"],
    );
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["branch", "-D", "origin-side"]);
    git(&module, &["fetch", "-q", "origin"]);

    let output = fixture.checkout(&module, &["develop", "--latest"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    assert!(combined(&output).contains("failed to fast-forward to origin/develop"));
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), local_head);
    assert!(
        fs::read_to_string(module.join("tracked.txt"))
            .unwrap()
            .contains("local side")
    );
    assert!(stash_entries(&module).is_empty());
}

#[test]
fn safe_carry_restores_staged_unstaged_and_untracked_files_and_retains_the_stash() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch_with_file(&module, "develop", "from-develop.txt", "develop\n");
    fs::write(module.join("tracked.txt"), "staged change\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("unstaged.txt"), "unstaged change\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked change\n").unwrap();
    let before_status = status(&module);
    assert_eq!(stash_entries(&module).len(), 0);

    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status, "{}", combined(&output));
    assert_eq!(
        git(&module, &["diff", "--cached", "--name-only"]),
        "tracked.txt"
    );
    assert_eq!(git(&module, &["diff", "--name-only"]), "unstaged.txt");
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "staged change\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged change\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked change\n"
    );
    assert!(module.join("from-develop.txt").exists());

    let stashes = stash_entries(&module);
    assert_eq!(stashes.len(), 1, "{stashes:?}");
    assert!(
        stashes[0].1.contains("kontor-safe-carry-checkout-"),
        "{stashes:?}"
    );
    assert!(!git(&module, &["stash", "show", "-p", stashes[0].0.as_str()]).is_empty());
    let parents = git(
        &module,
        &["rev-list", "--parents", "-n", "1", stashes[0].0.as_str()],
    );
    assert_eq!(parents.split_whitespace().count(), 4, "{parents}");
    let untracked_tree = git(
        &module,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            &format!("{}^3", stashes[0].0),
        ],
    );
    assert!(
        untracked_tree.lines().any(|line| line == "untracked.txt"),
        "the stash must actually carry untracked files: {untracked_tree}"
    );
    assert!(combined(&output).contains(&stashes[0].0));
    assert!(combined(&output).contains("recovery copy retained"));
}

#[test]
fn safe_carry_conflict_on_restore_keeps_stash_and_says_resolve_conflicts() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch_with_file(&module, "develop", "tracked.txt", "develop content\n");
    fs::write(module.join("tracked.txt"), "local master content\n").unwrap();

    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    let stashes = stash_entries(&module);
    assert_eq!(stashes.len(), 1, "{stashes:?}");
    let oid = &stashes[0].0;
    let text = combined(&output);
    assert!(text.contains("The complete copy is stash"), "{text}");
    assert!(text.contains(oid), "{text}");
    assert!(text.contains("conflicts are marked in the files"), "{text}");
    assert!(text.contains("must be resolved there"), "{text}");
    assert!(!text.contains("Restore with:"), "{text}");
    assert!(!text.contains("stash apply --index"), "{text}");
    assert!(text.contains("Recovery copy retained"), "{text}");
    assert!(git(&module, &["diff", "--name-only", "--diff-filter=U"]).contains("tracked.txt"));
    assert_eq!(stash_entries(&module).len(), 1);
}

#[test]
fn two_linked_worktrees_keep_their_own_stashes_in_a_shared_stash_list() {
    let fixture = Fixture::new(&["trees/first", "trees/second"]);
    let common = fixture.temp.path().join("common");
    init_repo(&common, None);
    let first = fixture.root.join("trees/first");
    let second = fixture.root.join("trees/second");
    if let Some(parent) = first.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    git(
        &common,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "first",
            first.to_str().unwrap(),
            "master",
        ],
    );
    git(
        &common,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "second",
            second.to_str().unwrap(),
            "master",
        ],
    );
    for branch_name in ["first-target", "second-target"] {
        git(&common, &["branch", branch_name, "master"]);
    }
    // An operator's unrelated stash sits in the shared list.
    fs::write(common.join("operator.txt"), "operator\n").unwrap();
    git(&common, &["stash", "push", "-u", "-m", "operator-entry"]);
    let operator_stash = stash_entries(&common)[0].0.clone();

    for (repo, value) in [(&first, "first"), (&second, "second")] {
        fs::write(repo.join("tracked.txt"), format!("{value} staged\n")).unwrap();
        git(repo, &["add", "tracked.txt"]);
        fs::write(repo.join("unstaged.txt"), format!("{value} unstaged\n")).unwrap();
        fs::write(repo.join("untracked.txt"), format!("{value} untracked\n")).unwrap();
    }
    let second_before = status(&second);

    let output = fixture.checkout(
        &fixture.root,
        &["first-target", "--repo", "trees/first", "--safe-carry"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&first), "first-target");
    assert_eq!(
        status(&first),
        "M  tracked.txt\n M unstaged.txt\n?? untracked.txt"
    );
    assert_eq!(
        fs::read_to_string(first.join("tracked.txt")).unwrap(),
        "first staged\n"
    );
    assert_eq!(
        fs::read_to_string(first.join("unstaged.txt")).unwrap(),
        "first unstaged\n"
    );
    assert_eq!(
        fs::read_to_string(first.join("untracked.txt")).unwrap(),
        "first untracked\n"
    );
    assert_eq!(branch(&second), "second");
    assert_eq!(status(&second), second_before);
    assert_eq!(stash_entries(&common).len(), 2);
    assert!(
        stash_entries(&common)
            .iter()
            .any(|(oid, _)| oid == &operator_stash)
    );

    let output = fixture.checkout(
        &fixture.root,
        &["second-target", "--repo", "trees/second", "--safe-carry"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&second), "second-target");
    assert_eq!(
        status(&second),
        "M  tracked.txt\n M unstaged.txt\n?? untracked.txt"
    );
    assert_eq!(
        fs::read_to_string(second.join("tracked.txt")).unwrap(),
        "second staged\n"
    );
    assert_eq!(
        fs::read_to_string(second.join("unstaged.txt")).unwrap(),
        "second unstaged\n"
    );
    assert_eq!(
        fs::read_to_string(second.join("untracked.txt")).unwrap(),
        "second untracked\n"
    );
    assert_eq!(branch(&first), "first-target");
    assert_eq!(
        fs::read_to_string(first.join("tracked.txt")).unwrap(),
        "first staged\n"
    );
    let stashes = stash_entries(&common);
    assert_eq!(stashes.len(), 3, "{stashes:?}");
    assert!(stashes.iter().any(|(oid, _)| oid == &operator_stash));
    assert_eq!(
        stashes
            .iter()
            .filter(|(_, subject)| subject.contains("kontor-safe-carry-checkout-"))
            .count(),
        2
    );
}

#[test]
fn branch_checked_out_in_another_worktree_blocks_before_stashing() {
    let fixture = Fixture::new(&["shared/one"]);
    let root = &fixture.root;
    add_branch(root, "taken");
    let other = fixture.temp.path().join("other-worktree");
    git(
        root,
        &["worktree", "add", "-q", other.to_str().unwrap(), "taken"],
    );
    fs::write(root.join("tracked.txt"), "root dirty\n").unwrap();
    let before = (
        branch(root),
        head(root),
        status(root),
        index_state(root),
        stash_entries(root),
    );

    let output = fixture.checkout(root, &["taken", "--repo", "example-root", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(combined(&output).contains("already checked out in another worktree"));
    assert_eq!(
        (
            branch(root),
            head(root),
            status(root),
            index_state(root),
            stash_entries(root)
        ),
        before
    );
    assert_eq!(branch(&other), "taken");
}

#[test]
fn force_drop_with_merge_in_progress_prints_both_commit_ids_and_only_touches_chosen_repo() {
    let fixture = Fixture::new(&["shared/one", "other/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("other/two");
    let base = head(&one);
    git(&one, &["branch", "feature", &base]);
    git(&one, &["checkout", "-q", "feature"]);
    fs::write(one.join("tracked.txt"), "feature\n").unwrap();
    git(&one, &["add", "tracked.txt"]);
    git(&one, &["commit", "-qm", "feature"]);
    let feature = head(&one);
    git(&one, &["checkout", "-q", "master"]);
    fs::write(one.join("tracked.txt"), "master\n").unwrap();
    git(&one, &["add", "tracked.txt"]);
    git(&one, &["commit", "-qm", "master change"]);
    let stays = head(&one);
    git(&one, &["push", "-q", "origin", "master"]);
    git(&one, &["branch", "develop", &stays]);
    assert!(!git_try(&one, &["merge", "feature"]).status.success());
    assert_eq!(git(&one, &["rev-parse", "MERGE_HEAD"]), feature);

    fs::write(two.join("tracked.txt"), "other dirty\n").unwrap();
    let two_before = (
        branch(&two),
        head(&two),
        status(&two),
        index_state(&two),
        stash_entries(&two),
    );

    let output = fixture.checkout(&one, &["develop", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&one), "develop");
    assert_eq!(head(&one), stays);
    assert_eq!(status(&one), "");
    assert!(
        git_try(&one, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])
            .status
            .code()
            != Some(0)
    );
    let text = combined(&output);
    assert!(text.contains(&format!("stays on commit {stays}")), "{text}");
    assert!(
        text.contains(&format!("will drop merge commit {feature}")),
        "{text}"
    );
    assert!(stash_entries(&one).is_empty());
    assert_eq!(
        (
            branch(&two),
            head(&two),
            status(&two),
            index_state(&two),
            stash_entries(&two)
        ),
        two_before
    );
}

#[test]
fn force_drop_resets_ahead_commit_to_upstream_and_prints_both_ids() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let upstream = head(&module);
    git(&module, &["branch", "develop", &upstream]);
    fs::write(module.join("ahead.txt"), "ahead\n").unwrap();
    git(&module, &["add", "ahead.txt"]);
    git(&module, &["commit", "-qm", "ahead"]);
    let dropped = head(&module);

    let output = fixture.checkout(&module, &["develop", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), upstream);
    assert_eq!(git(&module, &["rev-parse", "master"]), upstream);
    let text = combined(&output);
    assert!(
        text.contains(&format!("stays on commit {upstream}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("will drop commit {dropped}")),
        "{text}"
    );
}

#[test]
fn dry_run_changes_nothing_even_with_safe_carry_and_latest() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty dry\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked dry\n").unwrap();
    let before_status = status(&module);
    let before_refs = git(
        &module,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    let before_branch = branch(&module);
    let before_head = head(&module);
    let before_index = index_state(&module);
    let before_stashes = stash_entries(&module);
    let git_dir = PathBuf::from(git(&module, &["rev-parse", "--absolute-git-dir"]));
    let index_path = git_dir.join("index");
    let index_mtime = fs::metadata(&index_path).unwrap().modified().unwrap();
    // Break origin so any fetch would fail; a dry run must not fetch.
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "/definitely/missing/origin.git",
        ],
    );
    std::thread::sleep(std::time::Duration::from_millis(30));

    let output = fixture.checkout(
        &module,
        &["develop", "--dry-run", "--safe-carry", "--latest"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("Safe-carry dry-run"), "{text}");
    assert!(text.contains("switching to develop"), "{text}");
    assert_eq!(
        fs::metadata(&index_path).unwrap().modified().unwrap(),
        index_mtime,
        "dry run refreshed the index"
    );
    assert_eq!(branch(&module), before_branch);
    assert_eq!(head(&module), before_head);
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(stash_entries(&module), before_stashes);
    assert_eq!(
        git(
            &module,
            &["for-each-ref", "--format=%(refname) %(objectname)"]
        ),
        before_refs
    );
    let index_mtime = fs::metadata(&index_path).unwrap().modified().unwrap();

    let output = fixture.checkout(
        &module,
        &["develop", "--dry-run", "--force-drop", "--latest"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("Force-drop enabled"), "{text}");
    assert_eq!(
        fs::metadata(&index_path).unwrap().modified().unwrap(),
        index_mtime,
        "force-drop dry run refreshed the index"
    );
    assert_eq!(branch(&module), before_branch);
    assert_eq!(head(&module), before_head);
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(stash_entries(&module), before_stashes);
    assert_eq!(
        git(
            &module,
            &["for-each-ref", "--format=%(refname) %(objectname)"]
        ),
        before_refs
    );
}

#[test]
fn latest_fetch_failure_with_no_usable_network_is_reported() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "/definitely/missing/origin.git",
        ],
    );
    let output = fixture.checkout(&module, &["develop", "--latest"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    assert!(combined(&output).contains("failed to fetch origin"));
    assert_eq!(branch(&module), "develop");
    assert!(stash_entries(&module).is_empty());
}

#[test]
fn index_lock_left_behind_blocks_before_any_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty with lock\n").unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        stash_entries(&module),
    );
    let git_dir = PathBuf::from(git(&module, &["rev-parse", "--absolute-git-dir"]));
    let lock = git_dir.join("index.lock");
    fs::write(&lock, b"locked").unwrap();

    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(combined(&output).contains("index.lock"));
    assert!(lock.exists(), "the lock must not be removed");
    assert_eq!(branch(&module), before.0);
    assert_eq!(head(&module), before.1);
    assert_eq!(stash_entries(&module), before.4);
    fs::remove_file(&lock).unwrap();
    assert_eq!(status(&module), before.2);
    assert_eq!(index_state(&module), before.3);
}

#[test]
fn hyphen_and_space_paths_and_branches_are_data_not_options() {
    let fixture = Fixture::new(&["-dash/repo", "space dir/one"]);
    let dash = fixture.module("-dash/repo");
    let spaced = fixture.module("space dir/one");
    add_branch(&dash, "develop");
    add_branch(&spaced, "develop");

    let output = fixture.checkout(&fixture.root, &["develop", "--repo=-dash/repo"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&dash), "develop");

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "space dir/one"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&spaced), "develop");

    // A local branch whose name starts with '-' is data only after `--`.
    let base = head(&spaced);
    git(&spaced, &["update-ref", "refs/heads/-weird-branch", &base]);
    let output = fixture.checkout(&spaced, &["--", "-weird-branch"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&spaced), "-weird-branch");
    assert_eq!(head(&spaced), base);

    let output = fixture.checkout(&spaced, &["develop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));

    let before = (
        branch(&spaced),
        head(&spaced),
        status(&spaced),
        index_state(&spaced),
        stash_entries(&spaced),
    );
    for (branch_name, fallback) in [
        ("-missing-target", Some("missing-fallback")),
        ("branch with space", Some("missing-fallback")),
        ("none", Some("-also-missing")),
    ] {
        let mut args: Vec<String> = Vec::new();
        if let Some(fallback) = fallback {
            if fallback.starts_with('-') {
                args.push(format!("--fallback-branch={fallback}"));
            } else {
                args.push("--fallback-branch".to_owned());
                args.push(fallback.to_owned());
            }
        }
        if branch_name.starts_with('-') {
            args.push("--".to_owned());
        }
        args.push(branch_name.to_owned());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = fixture.checkout(&spaced, &arg_refs);
        assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
        let text = combined(&output);
        assert!(text.contains(branch_name), "{text}");
        if let Some(fallback) = fallback {
            assert!(text.contains(fallback), "{text}");
        }
        assert!(!text.contains("unexpected argument"), "{text}");
        assert_eq!(
            (
                branch(&spaced),
                head(&spaced),
                status(&spaced),
                index_state(&spaced),
                stash_entries(&spaced)
            ),
            before
        );
    }

    // Branch creation is documented here, without the PR and release options.
    let help = fixture
        .command(&fixture.root)
        .args(["git", "checkout", "--help"])
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(0));
    let help_text = String::from_utf8_lossy(&help.stdout);
    let has_option = |name: &str| {
        help_text.lines().any(|line| {
            let option = line.trim_start();
            option == name
                || option.starts_with(&format!("{name} "))
                || option.starts_with(&format!("{name}="))
                || option.starts_with(&format!("{name},"))
        })
    };
    for allowed in [
        "-b",
        "--from",
        "--from-hotpatch",
        "--type",
        "--title",
        "--manual",
    ] {
        assert!(has_option(allowed), "{help_text}");
    }
    for forbidden in [
        "--pr",
        "--transition",
        "--list-transitions",
        "--from-release",
        "--with-dependents",
        "--changed-only",
    ] {
        assert!(!has_option(forbidden), "{help_text}");
    }
    let branches_before = git(
        &dash,
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    );
    let output = fixture.checkout(&dash, &["-b", "example"]);
    assert_eq!(output.status.code(), Some(2), "{}", combined(&output));
    assert!(
        combined(&output).contains("Do not pass a checkout target branch when using checkout -b"),
        "{}",
        combined(&output)
    );
    assert_eq!(
        git(
            &dash,
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        branches_before
    );
    let output = fixture.checkout(&dash, &["--from", "EXM-1"]);
    assert_eq!(output.status.code(), Some(2), "{}", combined(&output));
    assert!(
        combined(&output).contains("Branch-create options on checkout require -b"),
        "{}",
        combined(&output)
    );
    assert_eq!(
        git(
            &dash,
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        branches_before
    );
}

#[test]
fn conflicting_options_are_refused_before_any_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        stash_entries(&module),
    );

    let output = fixture.checkout(&module, &["develop", "--latest", "--no-latest"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let output = fixture.checkout(&module, &["develop", "--force-drop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            stash_entries(&module)
        ),
        before
    );
}

#[test]
fn base_branch_auto_syncs_unless_no_latest_disables_it() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let origin = fixture.origin("shared/one");
    let other = fixture.temp.path().join("other-clone");
    git(
        fixture.temp.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.name", "Test"]);
    git(&other, &["config", "user.email", "test@example.com"]);
    fs::write(other.join("remote.txt"), "remote one\n").unwrap();
    git(&other, &["add", "remote.txt"]);
    git(&other, &["commit", "-qm", "remote one"]);
    let remote_one = head(&other);
    git(&other, &["push", "-q", "origin", "master"]);

    git(&module, &["checkout", "-q", "develop"]);
    let output = fixture.checkout(&module, &["master"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), remote_one);

    // Advance origin again; --no-latest must not fetch or pull.
    git(&module, &["checkout", "-q", "develop"]);
    fs::write(other.join("remote2.txt"), "remote two\n").unwrap();
    git(&other, &["add", "remote2.txt"]);
    git(&other, &["commit", "-qm", "remote two"]);
    git(&other, &["push", "-q", "origin", "master"]);
    let origin_master_before = git(&module, &["rev-parse", "refs/remotes/origin/master"]);
    assert_eq!(origin_master_before, remote_one);
    let output = fixture.checkout(&module, &["master", "--no-latest"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), remote_one);
    assert_eq!(
        git(&module, &["rev-parse", "refs/remotes/origin/master"]),
        origin_master_before
    );
    assert!(stash_entries(&module).is_empty());

    // --latest syncs a non-base branch too.
    git(&other, &["checkout", "-q", "-b", "develop"]);
    fs::write(other.join("develop.txt"), "develop remote\n").unwrap();
    git(&other, &["add", "develop.txt"]);
    git(&other, &["commit", "-qm", "develop remote"]);
    let develop_remote = head(&other);
    git(&other, &["push", "-q", "origin", "develop"]);
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["checkout", "-q", "develop"]);
    git(&module, &["checkout", "-q", "master"]);
    let output = fixture.checkout(&module, &["develop", "--latest"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), develop_remote);
}

#[test]
fn star_scope_switches_all_declared_modules() {
    let fixture = Fixture::new(&["a/one", "b/two"]);
    let one = fixture.module("a/one");
    let two = fixture.module("b/two");
    add_branch(&one, "develop");
    add_branch(&two, "develop");
    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "*"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&one), "develop");
    assert_eq!(branch(&two), "develop");
    assert_eq!(branch(&fixture.root), "master");
}

#[test]
fn legacy_registry_and_unmatched_package_links_do_not_add_repositories() {
    let fixture = Fixture::new(&["shared/lib", "apps/solo"]);
    let lib = fixture.module("shared/lib");
    let solo = fixture.module("apps/solo");
    add_branch(&lib, "develop");
    add_branch(&solo, "develop");
    fs::write(
        fixture.root.join(".asma.json"),
        r#"{"domains":{"group":{"apps":["apps/solo"],"sharedDeps":["shared/lib"]}}}"#,
    )
    .unwrap();
    fs::write(
        solo.join("package.json"),
        r#"{"dependencies":{"not-in-catalog":"link:../../shared/unknown"}}"#,
    )
    .unwrap();
    git(&solo, &["add", "package.json"]);
    git(&solo, &["commit", "-qm", "unmatched link"]);
    git(&solo, &["push", "-q", "origin", "master"]);

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "apps/solo"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&solo), "develop");
    assert_eq!(branch(&lib), "master");
}

#[test]
fn options_work_before_and_after_the_branch_word() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");

    // Every option after the branch word, including config and project root.
    let mut command = fixture.command(fixture.temp.path());
    command
        .arg("git")
        .arg("checkout")
        .arg("develop")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .arg("--repo")
        .arg("shared/one")
        .args(["--jobs", "2", "--no-latest", "--verbose"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    let text = combined(&output);
    assert!(text.contains("switch --no-recurse-submodules"), "{text}");
    assert!(text.contains("--no-overwrite-ignore"), "{text}");

    // Options before the branch word; a fallback branch that is not used.
    let mut command = fixture.command(fixture.temp.path());
    command
        .arg("git")
        .arg("--repo")
        .arg("shared/one")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args([
            "--no-latest",
            "--fallback-branch",
            "missing-fallback",
            "master",
        ]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
}

#[test]
fn missing_base_branch_setting_is_refused_by_name_before_any_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let entry = fixture.config.join("orchestration/orchestration.yml");
    let text = fs::read_to_string(&entry).unwrap();
    let without_base = text.replace("  forge:\n    base_branch: 'master'\n", "");
    assert_ne!(without_base, text);
    fs::write(&entry, without_base).unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        stash_entries(&module),
    );
    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(2), "{}", combined(&output));
    assert!(
        combined(&output).contains("project.forge.base_branch"),
        "{}",
        combined(&output)
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            stash_entries(&module)
        ),
        before
    );
}

fn install_wrapper(fixture: &Fixture, body: &str) -> PathBuf {
    let real_git = find_program("git").expect("git on PATH");
    let directory = fixture.temp.path().join("wrapper-bin");
    fs::create_dir_all(&directory).unwrap();
    let script = format!(
        r#"#!/usr/bin/env python3
import os, subprocess, sys, time
REAL = {real:?}
args = sys.argv[1:]
def subcommand(args):
    i = 0
    while i < len(args):
        a = args[i]
        if a in ("-C", "-c", "--git-dir", "--work-tree"):
            i += 2
            continue
        if a.startswith("-"):
            i += 1
            continue
        return a
    return ""
cmd = subcommand(args)
{body}
os.execv(REAL, [REAL, *args])
"#,
        real = real_git.to_string_lossy(),
        body = body,
    );
    let wrapper = directory.join("git");
    fs::write(&wrapper, script).unwrap();
    let mut permissions = fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&wrapper, permissions).unwrap();
    directory
}

fn path_with_wrapper(directory: &Path) -> OsString {
    let mut paths = vec![directory.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(paths).unwrap()
}

fn wait_for_marker(path: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {}", path.display());
}

#[test]
fn safe_carry_latest_failure_restores_changes_and_reports_switched() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty through fetch failure\n").unwrap();
    fs::write(
        module.join("untracked.txt"),
        "untracked through fetch failure\n",
    )
    .unwrap();
    let before_status = status(&module);
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "/definitely/missing/origin.git",
        ],
    );

    let output = fixture.checkout(&module, &["develop", "--latest", "--safe-carry"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    let stashes = stash_entries(&module);
    assert_eq!(stashes.len(), 1, "{stashes:?}");
    let text = combined(&output);
    assert!(text.contains("failed to fetch origin"), "{text}");
    assert!(text.contains("shared/one: switched"), "{text}");
    assert!(text.contains("restored; recovery copy retained"), "{text}");
    assert!(text.contains(&stashes[0].0), "{text}");
}

#[test]
fn safe_carry_failure_after_stash_restores_changes_and_reports_not_switched() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "staged change\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("unstaged.txt"), "unstaged change\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked change\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let before_head = head(&module);
    let marker = fixture.temp.path().join("switch-failed");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "switch" and not os.path.exists(os.environ["KONTOR_TEST_MARKER"]):
    open(os.environ["KONTOR_TEST_MARKER"], "w").close()
    sys.stderr.write("fatal: simulated switch failure\n")
    sys.exit(42)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_MARKER", &marker)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(42), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), before_head);
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(
        git(&module, &["diff", "--cached", "--name-only"]),
        "tracked.txt"
    );
    assert_eq!(git(&module, &["diff", "--name-only"]), "unstaged.txt");
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "staged change\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged change\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked change\n"
    );
    let stashes = stash_entries(&module);
    assert_eq!(stashes.len(), 1, "{stashes:?}");
    let text = combined(&output);
    assert!(text.contains("shared/one: not switched"), "{text}");
    assert!(text.contains("failed to switch branch"), "{text}");
    assert!(text.contains("restored; recovery copy retained"), "{text}");
    assert!(text.contains(&stashes[0].0), "{text}");
}

#[test]
fn multi_repo_partial_failure_restores_all_stashes_and_reports_each_repo() {
    let fixture = Fixture::new(&["a/one", "b/two"]);
    let one = fixture.module("a/one");
    let two = fixture.module("b/two");
    add_branch(&one, "develop");
    add_branch(&two, "develop");
    fs::write(one.join("tracked.txt"), "one dirty\n").unwrap();
    fs::write(two.join("tracked.txt"), "two dirty\n").unwrap();
    let one_before = status(&one);
    let two_before = status(&two);
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "switch" and "b/two" in " ".join(args):
    sys.stderr.write("fatal: simulated second switch failure\n")
    sys.exit(7)
"#,
    );
    let mut command = fixture.command(&fixture.root);
    command
        .env("PATH", path_with_wrapper(&directory))
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--repo", "all", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert_eq!(branch(&one), "develop");
    assert_eq!(branch(&two), "master");
    assert_eq!(status(&one), one_before);
    assert_eq!(status(&two), two_before);
    assert_eq!(stash_entries(&one).len(), 1);
    assert_eq!(stash_entries(&two).len(), 1);
    let text = combined(&output);
    assert!(text.contains("a/one: switched"), "{text}");
    assert!(text.contains("b/two: not switched"), "{text}");
    assert!(text.contains("b/two: failed to switch branch"), "{text}");
    assert!(text.contains("Safe-carry: restored 2 repo(s)"), "{text}");
}

#[test]
fn multi_repo_restore_conflicts_name_each_complete_stash_without_apply_command() {
    let fixture = Fixture::new(&["a/one", "b/two"]);
    let one = fixture.module("a/one");
    let two = fixture.module("b/two");
    for (repo, content) in [(&one, "one develop\n"), (&two, "two develop\n")] {
        add_branch_with_file(repo, "develop", "tracked.txt", content);
    }
    fs::write(one.join("tracked.txt"), "one local\n").unwrap();
    fs::write(two.join("tracked.txt"), "two local\n").unwrap();

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(!text.contains("Restore with:"), "{text}");
    assert!(!text.contains("stash apply --index"), "{text}");
    for repo in [&one, &two] {
        assert_eq!(branch(repo), "develop");
        assert!(git(repo, &["diff", "--name-only", "--diff-filter=U"]).contains("tracked.txt"));
        let stashes = stash_entries(repo);
        assert_eq!(stashes.len(), 1, "{stashes:?}");
        let oid = &stashes[0].0;
        assert!(
            text.contains(&format!("The complete copy is stash {oid}")),
            "{text}"
        );
        assert!(text.contains("conflicts are marked in the files"), "{text}");
    }
    assert!(
        text.contains("Safe-carry: restored 0 of 2 repo(s)"),
        "{text}"
    );
    assert_eq!(stash_entries(&one).len(), 1);
    assert_eq!(stash_entries(&two).len(), 1);
}

#[test]
fn safe_carry_restores_and_exits_130_on_ctrl_c_even_if_interrupted_again() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty through interrupt\n").unwrap();
    fs::write(
        module.join("untracked.txt"),
        "untracked through interrupt\n",
    )
    .unwrap();
    let before_status = status(&module);
    let switch_marker = fixture.temp.path().join("switch-started");
    let apply_marker = fixture.temp.path().join("apply-started");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "switch" and not os.path.exists(os.environ["KONTOR_TEST_SWITCH_MARKER"]):
    open(os.environ["KONTOR_TEST_SWITCH_MARKER"], "w").close()
    time.sleep(3)
    sys.exit(99)
if cmd == "stash" and "apply" in args and not os.path.exists(os.environ["KONTOR_TEST_APPLY_MARKER"]):
    open(os.environ["KONTOR_TEST_APPLY_MARKER"], "w").close()
    time.sleep(0.5)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_SWITCH_MARKER", &switch_marker)
        .env("KONTOR_TEST_APPLY_MARKER", &apply_marker)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = command.spawn().unwrap();
    wait_for_marker(&switch_marker, Duration::from_secs(10));
    let pid = child.id().to_string();
    let first = Command::new("/bin/kill")
        .args(["-INT", &pid])
        .status()
        .unwrap();
    assert!(first.success(), "could not send first SIGINT");
    wait_for_marker(&apply_marker, Duration::from_secs(5));
    let second = Command::new("/bin/kill")
        .args(["-INT", &pid])
        .status()
        .unwrap();
    assert!(second.success(), "could not send second SIGINT");
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(status(&module), before_status);
    let stashes = stash_entries(&module);
    assert_eq!(stashes.len(), 1, "{stashes:?}");
    let text = combined(&output);
    assert!(text.contains("interrupted"), "{text}");
    assert!(text.contains("shared/one: not switched"), "{text}");
    assert!(text.contains("restored; recovery copy retained"), "{text}");
    assert!(text.contains(&stashes[0].0), "{text}");
}

#[test]
fn switching_parent_never_changes_submodule_or_nested_repository() {
    let fixture = Fixture::new(&["apps/parent"]);
    let parent = fixture.module("apps/parent");
    fs::write(parent.join(".gitignore"), "/nested/\n").unwrap();
    git(&parent, &["add", ".gitignore"]);
    git(&parent, &["commit", "-qm", "ignore nested"]);
    git(&parent, &["push", "-q", "origin", "master"]);

    let sub_source = fixture.temp.path().join("sub-source");
    init_repo(&sub_source, None);
    git(
        &parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub_source.to_str().unwrap(),
            "sub",
        ],
    );
    git(&parent, &["commit", "-qm", "add submodule"]);
    git(&parent, &["push", "-q", "origin", "master"]);
    let sub_work = parent.join("sub");
    let old_sub = head(&sub_work);
    assert_eq!(
        fs::read_to_string(sub_work.join("tracked.txt")).unwrap(),
        "base\n"
    );

    fs::write(sub_source.join("tracked.txt"), "new submodule content\n").unwrap();
    git(&sub_source, &["add", "tracked.txt"]);
    git(&sub_source, &["commit", "-qm", "new submodule commit"]);
    let new_sub = head(&sub_source);

    git(&parent, &["checkout", "-q", "-b", "other"]);
    git(
        &parent,
        &[
            "update-index",
            "--cacheinfo",
            &format!("160000,{new_sub},sub"),
        ],
    );
    git(&parent, &["commit", "-qm", "bump submodule pointer"]);
    git(&parent, &["checkout", "-q", "master"]);
    assert_eq!(head(&sub_work), old_sub);
    assert_eq!(status(&parent), "");

    let nested = parent.join("nested");
    init_repo(&nested, None);
    add_branch(&nested, "develop");
    fs::write(nested.join("tracked.txt"), "nested dirty\n").unwrap();
    fs::write(nested.join("untracked.txt"), "nested untracked\n").unwrap();
    let nested_before = (
        branch(&nested),
        head(&nested),
        status(&nested),
        index_state(&nested),
    );

    let output = fixture.checkout(&parent, &["other"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&parent), "other");
    assert_eq!(head(&sub_work), old_sub);
    assert_eq!(
        fs::read_to_string(sub_work.join("tracked.txt")).unwrap(),
        "base\n"
    );
    assert_eq!(
        (
            branch(&nested),
            head(&nested),
            status(&nested),
            index_state(&nested),
        ),
        nested_before
    );
    assert!(stash_entries(&parent).is_empty());

    let output = fixture.checkout(&parent, &["master", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&parent), "master");
    assert_eq!(head(&sub_work), old_sub);
    assert_eq!(
        fs::read_to_string(sub_work.join("tracked.txt")).unwrap(),
        "base\n"
    );
    assert_eq!(
        (
            branch(&nested),
            head(&nested),
            status(&nested),
            index_state(&nested),
        ),
        nested_before
    );
}

fn find_program(name: &str) -> Option<PathBuf> {
    let candidates = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ]);
    candidates
        .into_iter()
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

#[test]
fn jobs_above_eight_never_run_more_than_eight_git_writers_at_once() {
    let entries: Vec<String> = (0..12).map(|index| format!("m/{index:02}")).collect();
    let entry_refs: Vec<&str> = entries.iter().map(String::as_str).collect();
    let fixture = Fixture::new(&entry_refs);
    let mut modules = BTreeMap::new();
    for path in &entry_refs {
        let module = fixture.module(path);
        add_branch(&module, "develop");
        modules.insert(path.to_string(), module);
    }
    let real_git = find_program("git").expect("git on PATH");
    let wrapper_dir = fixture.temp.path().join("bin");
    fs::create_dir_all(&wrapper_dir).unwrap();
    let state = fixture.temp.path().join("state.json");
    let script = format!(
        r#"#!/usr/bin/env python3
import fcntl, json, os, subprocess, sys, time
REAL = {real:?}
WRITE = {{"switch","stash","fetch","pull","reset","clean","merge","rebase","cherry-pick","revert"}}
args = sys.argv[1:]
def subcommand(args):
    i = 0
    while i < len(args):
        a = args[i]
        if a in ("-C", "-c", "--git-dir", "--work-tree"):
            i += 2
            continue
        if a.startswith("-"):
            i += 1
            continue
        return a
    return ""
state = os.environ.get("KONTOR_TEST_GIT_STATE")
cmd = subcommand(args)
if state and cmd in WRITE:
    lock = state + ".lock"
    def update(delta):
        with open(lock, "a+") as handle:
            fcntl.flock(handle, fcntl.LOCK_EX)
            data = {{"current": 0, "max": 0, "calls": 0}}
            if os.path.exists(state):
                try:
                    with open(state) as source:
                        data = json.load(source)
                except Exception:
                    pass
            data["current"] = data.get("current", 0) + delta
            if delta > 0:
                data["calls"] = data.get("calls", 0) + 1
                data["max"] = max(data.get("max", 0), data["current"])
            with open(state, "w") as target:
                json.dump(data, target)
            fcntl.flock(handle, fcntl.LOCK_UN)
    update(1)
    time.sleep(0.05)
    proc = subprocess.run([REAL, *args])
    update(-1)
    sys.exit(proc.returncode)
os.execv(REAL, [REAL, *args])
"#,
        real = real_git.to_string_lossy()
    );
    let wrapper = wrapper_dir.join("git");
    fs::write(&wrapper, script).unwrap();
    let mut permissions = fs::metadata(&wrapper).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&wrapper, permissions).unwrap();
    let mut path = vec![wrapper_dir];
    path.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(path).unwrap();

    let mut command = fixture.command(&fixture.root);
    command
        .env("PATH", path)
        .env("KONTOR_TEST_GIT_STATE", &state)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--repo", "all", "--jobs", "20"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    for module in modules.values() {
        assert_eq!(branch(module), "develop");
    }
    let data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&state).unwrap()).unwrap();
    let max = data["max"].as_u64().unwrap();
    assert!(max <= 8, "more than eight Git writers ran at once: {data}");
    assert!(max >= 2, "the batch did not run in parallel: {data}");
}

#[test]
fn unknown_options_are_refused_with_exit_two_and_nothing_changes() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        stash_entries(&module),
    );
    for arguments in [
        vec!["--latst"],
        vec!["--safe-cary"],
        vec!["develop", "--latst"],
    ] {
        let output = fixture.checkout(&module, &arguments);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{arguments:?}: {}",
            combined(&output)
        );
        let text = combined(&output);
        assert!(
            text.contains("unexpected argument"),
            "{arguments:?}: {text}"
        );
        assert_eq!(
            (
                branch(&module),
                head(&module),
                status(&module),
                index_state(&module),
                stash_entries(&module)
            ),
            before,
            "{arguments:?} changed repository state"
        );
    }
    for (arguments, expected) in [
        (
            vec!["-b", "created-by-mistake"],
            "Do not pass a checkout target branch when using checkout -b",
        ),
        (
            vec!["--from", "EXM-1"],
            "Branch-create options on checkout require -b",
        ),
    ] {
        let output = fixture.checkout(&module, &arguments);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{arguments:?}: {}",
            combined(&output)
        );
        let text = combined(&output);
        assert!(text.contains(expected), "{arguments:?}: {text}");
        assert_eq!(
            (
                branch(&module),
                head(&module),
                status(&module),
                index_state(&module),
                stash_entries(&module)
            ),
            before,
            "{arguments:?} changed repository state"
        );
    }
    assert_eq!(
        git(
            &module,
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        "refs/heads/develop\nrefs/heads/master"
    );
}

#[test]
fn detached_head_with_own_commit_is_unpushed_work() {
    let fixture = Fixture::new(&["shared/one", "clean/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("clean/two");
    add_branch(&one, "develop");
    add_branch(&two, "develop");
    git(&one, &["checkout", "-q", "--detach", "master"]);
    fs::write(one.join("detached.txt"), "detached work\n").unwrap();
    git(&one, &["add", "detached.txt"]);
    git(&one, &["commit", "-qm", "detached own commit"]);
    let detached_oid = head(&one);
    let status_before = status(&one);
    assert_eq!(branch(&one), "HEAD");
    assert!(stash_entries(&one).is_empty());

    let output = fixture.checkout(&one, &["develop"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains(&detached_oid), "{text}");
    assert!(
        text.contains(&format!("git branch <name> {detached_oid}")),
        "{text}"
    );
    assert!(
        !text.contains("Push current branch in all listed repos before checkout"),
        "{text}"
    );
    assert_eq!(branch(&one), "HEAD");
    assert_eq!(head(&one), detached_oid);
    assert_eq!(status(&one), status_before);
    assert!(stash_entries(&one).is_empty());

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains(&detached_oid), "{text}");
    assert!(text.contains("skipping repos"), "{text}");
    assert_eq!(branch(&one), "HEAD");
    assert_eq!(head(&one), detached_oid);
    assert_eq!(branch(&two), "develop");

    let output = fixture.checkout(&one, &["develop", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("will drop detached commit"), "{text}");
    assert!(text.contains(&detached_oid), "{text}");
    assert_eq!(branch(&one), "develop");

    // A detached commit contained in a tag is not unpushed work.
    git(&two, &["checkout", "-q", "--detach", "develop"]);
    fs::write(two.join("tagged.txt"), "tagged work\n").unwrap();
    git(&two, &["add", "tagged.txt"]);
    git(&two, &["commit", "-qm", "tagged detached commit"]);
    let tagged_oid = head(&two);
    git(&two, &["tag", "keep-me", &tagged_oid]);
    let output = fixture.checkout(&two, &["master"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&two), "master");
}

fn setup_feature_master_conflict(module: &Path, feature: &str, master: &str) -> (String, String) {
    git(module, &["checkout", "-q", "-b", "feature"]);
    fs::write(module.join("tracked.txt"), feature).unwrap();
    git(module, &["add", "tracked.txt"]);
    git(module, &["commit", "-qm", "feature change"]);
    let feature_oid = head(module);
    git(module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), master).unwrap();
    git(module, &["add", "tracked.txt"]);
    git(module, &["commit", "-qm", "master change"]);
    let master_oid = head(module);
    git(module, &["push", "-q", "origin", "master"]);
    git(module, &["checkout", "-q", "feature"]);
    (feature_oid, master_oid)
}

#[test]
fn unfinished_merge_rebase_cherry_pick_and_revert_block_before_stashing() {
    let fixture = Fixture::new(&["op/merge", "op/rebase", "op/cherry", "op/revert"]);
    let merge_repo = fixture.module("op/merge");
    let rebase_repo = fixture.module("op/rebase");
    let cherry_repo = fixture.module("op/cherry");
    let revert_repo = fixture.module("op/revert");
    for repo in [&merge_repo, &rebase_repo, &cherry_repo, &revert_repo] {
        add_branch(repo, "develop");
    }

    // A merge conflict resolved and staged, but not committed yet.
    setup_feature_master_conflict(&merge_repo, "feature\n", "master\n");
    assert!(!git_try(&merge_repo, &["merge", "master"]).status.success());
    fs::write(merge_repo.join("tracked.txt"), "resolved merge\n").unwrap();
    git(&merge_repo, &["add", "tracked.txt"]);
    assert_eq!(
        git(&merge_repo, &["rev-parse", "--verify", "MERGE_HEAD"]),
        git(&merge_repo, &["rev-parse", "master"])
    );

    // A paused rebase is found by its rebase-merge folder even without REBASE_HEAD.
    setup_feature_master_conflict(&rebase_repo, "feature\n", "master\n");
    assert!(
        !git_try(&rebase_repo, &["rebase", "master"])
            .status
            .success()
    );
    assert!(rebase_repo.join(".git/rebase-merge").is_dir());
    fs::remove_file(rebase_repo.join(".git/REBASE_HEAD")).unwrap();

    // Cherry-pick conflict.
    setup_feature_master_conflict(&cherry_repo, "feature\n", "master\n");
    git(&cherry_repo, &["checkout", "-q", "master"]);
    let cherry_feature = git(&cherry_repo, &["rev-parse", "feature"]);
    assert!(
        !git_try(&cherry_repo, &["cherry-pick", &cherry_feature])
            .status
            .success()
    );
    assert!(cherry_repo.join(".git/CHERRY_PICK_HEAD").exists());

    // Revert conflict.
    fs::write(revert_repo.join("tracked.txt"), "first\n").unwrap();
    git(&revert_repo, &["add", "tracked.txt"]);
    git(&revert_repo, &["commit", "-qm", "first change"]);
    let first = head(&revert_repo);
    fs::write(revert_repo.join("tracked.txt"), "second\n").unwrap();
    git(&revert_repo, &["add", "tracked.txt"]);
    git(&revert_repo, &["commit", "-qm", "second change"]);
    git(&revert_repo, &["push", "-q", "origin", "master"]);
    assert!(
        !git_try(&revert_repo, &["revert", "--no-edit", &first])
            .status
            .success()
    );
    assert!(revert_repo.join(".git/REVERT_HEAD").exists());

    let cases = [
        (&merge_repo, "op/merge", "merge"),
        (&rebase_repo, "op/rebase", "rebase"),
        (&cherry_repo, "op/cherry", "cherry-pick"),
        (&revert_repo, "op/revert", "revert"),
    ];
    let mut before = Vec::new();
    for (repo, label, keyword) in &cases {
        let state = (
            branch(repo),
            head(repo),
            status(repo),
            index_state(repo),
            stash_entries(repo),
        );
        before.push(state.clone());
        let output = fixture.checkout(repo, &["develop", "--safe-carry"]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{label}: {}",
            combined(&output)
        );
        let text = combined(&output);
        assert!(text.contains("Checkout blocked"), "{label}: {text}");
        assert!(text.contains(label), "{label}: {text}");
        assert!(text.contains(keyword), "{label}: {text}");
        assert_eq!(
            (
                branch(repo),
                head(repo),
                status(repo),
                index_state(repo),
                stash_entries(repo)
            ),
            state,
            "{label} changed before refusing"
        );
    }

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("skipping repos"), "{text}");
    for ((repo, label, keyword), state) in cases.iter().zip(before.iter()) {
        assert!(text.contains(label), "{text}");
        assert!(text.contains(keyword), "{text}");
        assert_eq!(
            (
                branch(repo),
                head(repo),
                status(repo),
                index_state(repo),
                stash_entries(repo)
            ),
            *state,
            "{label} changed during all-scope skip"
        );
    }
}

#[test]
fn force_drop_during_rebase_reports_drops_before_the_real_after_commit() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let base = head(&module);
    git(&module, &["checkout", "-q", "-b", "feature"]);
    fs::write(module.join("tracked.txt"), "feature\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "feature"]);
    let feature_tip = head(&module);
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), "master\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "master"]);
    let master_tip = head(&module);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["branch", "develop", &master_tip]);
    git(&module, &["checkout", "-q", "feature"]);
    assert!(!git_try(&module, &["rebase", "master"]).status.success());
    let mid_rebase_head = head(&module);
    assert_ne!(mid_rebase_head, feature_tip);
    assert_ne!(feature_tip, base);
    assert!(module.join(".git/rebase-merge").is_dir());

    let output = fixture.checkout(&module, &["develop", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), master_tip);
    assert_eq!(status(&module), "");
    assert!(!module.join(".git/rebase-merge").exists());
    let text = combined(&output);
    let stays_line = text
        .lines()
        .find(|line| line.starts_with("shared/one: stays on commit "))
        .unwrap_or_else(|| panic!("missing stays line in {text}"));
    assert_eq!(
        stays_line.trim(),
        format!("shared/one: stays on commit {feature_tip}")
    );
    assert!(
        !text.contains(&format!("stays on commit {mid_rebase_head}")),
        "{text}"
    );
    let drops_at = text
        .find("will drop rebase")
        .unwrap_or_else(|| panic!("{text}"));
    let stays_at = text.find("stays on commit").unwrap();
    assert!(drops_at < stays_at, "{text}");
}

#[test]
fn stash_list_failure_keeps_the_entry_and_a_truthful_message() {
    // The list fails once after the successful push, then succeeds at restore.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "staged list\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("unstaged.txt"), "unstaged list\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked list\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let counter = fixture.temp.path().join("list-count");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "stash" and "list" in args:
    count_file = os.environ["KONTOR_TEST_LIST_COUNT"]
    count = 0
    if os.path.exists(count_file):
        try:
            count = int(open(count_file).read().strip() or "0")
        except Exception:
            count = 0
    with open(count_file, "w") as handle:
        handle.write(str(count + 1))
    if count == 0:
        sys.stderr.write("fatal: simulated stash list failure\n")
        sys.exit(1)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_LIST_COUNT", &counter)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("safe-carry stash was created but its object id could not be read"),
        "{text}"
    );
    assert!(
        text.contains("look for this stash message in git stash list: kontor-safe-carry-checkout-"),
        "{text}"
    );
    assert!(!text.contains("no stash entry was created"), "{text}");
    assert!(text.contains("restored; recovery copy retained"), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(stash_entries(&module).len(), 1);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "staged list\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged list\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked list\n"
    );

    // The list keeps failing: the entry stays with the message to look for.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "kept in stash\n").unwrap();
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "stash" and "list" in args:
    sys.stderr.write("fatal: simulated permanent stash list failure\n")
    sys.exit(1)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("look for this stash message in git stash list: kontor-safe-carry-checkout-"),
        "{text}"
    );
    assert!(
        text.contains(
            "Look for this safe-carry stash message in git stash list: kontor-safe-carry-checkout-"
        ),
        "{text}"
    );
    assert!(!text.contains("no stash entry was created"), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(stash_entries(&module).len(), 1);

    // A failed push with a still-dirty folder is the only case claiming no entry.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "still dirty\n").unwrap();
    let before_status = status(&module);
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "stash" and "push" in args:
    sys.stderr.write("fatal: simulated stash push failure\n")
    sys.exit(1)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("failed to stash changes"), "{text}");
    assert!(
        text.contains("no stash entry was created; your changes are still in the folder"),
        "{text}"
    );
    assert!(!text.contains("look for this stash message"), "{text}");
    assert!(!text.contains("kontor-safe-carry-checkout-"), "{text}");
    assert_eq!(status(&module), before_status);
    assert!(stash_entries(&module).is_empty());
}

#[test]
fn hook_failure_after_switch_reports_switched_and_restores_safe_carry() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty hook\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked hook\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let hook = module.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        "#!/bin/sh\necho 'post-checkout failed loudly' >&2\nexit 7\n",
    )
    .unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();

    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one: switched"), "{text}");
    assert!(text.contains("hook failed"), "{text}");
    assert!(!text.contains("shared/one: not switched"), "{text}");
    assert!(text.contains("restored; recovery copy retained"), "{text}");
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(stash_entries(&module).len(), 1);
}

#[test]
fn dirty_and_unpushed_repository_is_named_for_both_blockers() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("ahead.txt"), "ahead\n").unwrap();
    git(&module, &["add", "ahead.txt"]);
    git(&module, &["commit", "-qm", "unpushed"]);
    fs::write(module.join("tracked.txt"), "dirty too\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked too\n").unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        stash_entries(&module),
    );

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("Uncommitted changes detected in: shared/one"),
        "{text}"
    );
    assert!(
        text.contains("Unpushed commits detected in: shared/one (+1 ahead)"),
        "{text}"
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            stash_entries(&module)
        ),
        before
    );

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("Uncommitted changes detected in: shared/one"),
        "{text}"
    );
    assert!(
        text.contains("Unpushed commits detected in: shared/one (+1 ahead)"),
        "{text}"
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            stash_entries(&module)
        ),
        before
    );
}

#[test]
fn rev_list_failure_is_refused_and_names_the_repository() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        stash_entries(&module),
    );
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "rev-list" and "--left-right" in args:
    sys.stderr.write("fatal: simulated rev-list failure\n")
    sys.exit(128)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains("rev-list failed"), "{text}");
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            stash_entries(&module)
        ),
        before
    );
}

#[test]
fn writing_and_network_commands_keep_git_settings_and_reading_disables_lazy_fetch() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    git(&module, &["push", "-q", "origin", "develop"]);
    fs::write(module.join("tracked.txt"), "dirty settings\n").unwrap();
    let log = fixture.temp.path().join("git-env-log");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd in ("status", "stash", "switch", "fetch", "merge"):
    with open(os.environ["KONTOR_TEST_ENV_LOG"], "a") as handle:
        handle.write("%s ssh=%s gitdir=%s nolazy=%s\n" % (" ".join(args), os.environ.get("GIT_SSH_COMMAND"), os.environ.get("GIT_DIR"), os.environ.get("GIT_NO_LAZY_FETCH")))
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_ENV_LOG", &log)
        .env("GIT_SSH_COMMAND", "ssh -i /custom/key -o Custom=yes")
        .env("GIT_DIR", "/definitely/foreign/repository.git")
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry", "--latest"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let writer_line = |needle: &str| -> &str {
        lines
            .iter()
            .copied()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("missing {needle} in {text}"))
    };
    for needle in [
        "stash push",
        "switch --no-recurse-submodules",
        " fetch --prune origin",
        " merge --ff-only",
    ] {
        let line = writer_line(needle);
        assert!(
            line.contains("ssh=ssh -i /custom/key -o Custom=yes"),
            "{needle}: {line}"
        );
        assert!(line.contains("gitdir=None"), "{needle}: {line}");
        assert!(line.contains("nolazy=None"), "{needle}: {line}");
    }
    let read_line = writer_line("status --porcelain=v1");
    assert!(read_line.contains("gitdir=None"), "{read_line}");
    assert!(read_line.contains("nolazy=1"), "{read_line}");
}

#[test]
fn switch_works_in_a_partial_clone_without_no_lazy_fetch() {
    let fixture = Fixture::new(&["shared/one"]);
    let source = fixture.temp.path().join("partial-source");
    fs::create_dir_all(&source).unwrap();
    git(&source, &["init", "-q", "-b", "master"]);
    git(&source, &["config", "user.name", "Test"]);
    git(&source, &["config", "user.email", "test@example.com"]);
    fs::write(source.join("tracked.txt"), "master content\n").unwrap();
    git(&source, &["add", "tracked.txt"]);
    git(&source, &["commit", "-qm", "master"]);
    git(&source, &["checkout", "-q", "-b", "develop"]);
    fs::write(source.join("tracked.txt"), "develop content\n").unwrap();
    git(&source, &["add", "tracked.txt"]);
    git(&source, &["commit", "-qm", "develop"]);
    git(&source, &["checkout", "-q", "master"]);

    let origin = fixture.origin("shared/one");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "master"]);
    git(&origin, &["config", "uploadpack.allowFilter", "true"]);
    git(
        &source,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&source, &["push", "-q", "origin", "master", "develop"]);

    let module = fixture.root.join("shared/one");
    git(
        fixture.temp.path(),
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "--branch",
            "master",
            &format!("file://{}", origin.display()),
            module.to_str().unwrap(),
        ],
    );
    assert_eq!(
        git(&module, &["config", "--bool", "remote.origin.promisor"]),
        "true"
    );
    assert_eq!(branch(&module), "master");

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "develop content\n"
    );
    assert_eq!(status(&module), "");
}

const PTY_DRIVER: &str = r#"
import json, os, pty, select, signal, sys, time
spec = json.loads(os.environ["KONTOR_PTY_SPEC"])
pid, fd = pty.fork()
if pid == 0:
    os.chdir(spec["cwd"])
    os.execv(spec["program"], [spec["program"], *spec["args"]])
start = time.time()
buf = bytearray()
def drain():
    while True:
        try:
            ready, _, _ = select.select([fd], [], [], 0)
        except Exception:
            return
        if not ready:
            return
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            return
        if not chunk:
            return
        buf.extend(chunk)
def wait_file(path, lines, timeout):
    end = time.time() + timeout
    while time.time() < end:
        drain()
        if lines is None:
            if os.path.exists(path):
                return True
        else:
            try:
                with open(path, "r", errors="replace") as handle:
                    if handle.read().count("\n") >= lines:
                        return True
            except OSError:
                pass
        time.sleep(0.01)
    return False
def wait_text(text, timeout):
    wanted = text.encode()
    end = time.time() + timeout
    while time.time() < end:
        drain()
        if wanted in bytes(buf):
            return True
        try:
            wpid, _ = os.waitpid(pid, os.WNOHANG)
            if wpid == pid:
                drain()
                return wanted in bytes(buf)
        except ChildProcessError:
            return wanted in bytes(buf)
        time.sleep(0.01)
    return False
error = None
try:
    for step in spec["steps"]:
        kind = step["kind"]
        if kind == "wait_file":
            if not wait_file(step["path"], None, step.get("timeout", 10)):
                error = "timed out waiting for file " + step["path"]
                break
        elif kind == "wait_lines":
            if not wait_file(step["path"], step["count"], step.get("timeout", 10)):
                error = "timed out waiting for lines in " + step["path"]
                break
        elif kind == "wait_text":
            if not wait_text(step["text"], step.get("timeout", 10)):
                error = "timed out waiting for text " + step["text"]
                break
        elif kind == "sleep":
            end = time.time() + step["seconds"]
            while time.time() < end:
                drain()
                time.sleep(0.01)
        elif kind == "ctrl_c":
            os.write(fd, b"\x03")
            time.sleep(0.02)
        else:
            error = "unknown step " + kind
            break
except Exception as exc:
    error = "driver exception: %r" % (exc,)
timed_out = False
status = None
deadline = time.time() + spec.get("timeout", 30)
if error is None:
    while time.time() < deadline:
        drain()
        try:
            wpid, wstatus = os.waitpid(pid, os.WNOHANG)
        except ChildProcessError:
            wpid, wstatus = pid, None
        if wpid == pid:
            status = wstatus
            break
        time.sleep(0.01)
    if status is None and not (wpid == pid):
        timed_out = True
        try:
            os.kill(pid, signal.SIGKILL)
        except OSError:
            pass
        try:
            _, status = os.waitpid(pid, 0)
        except OSError:
            status = None
else:
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass
    try:
        _, status = os.waitpid(pid, 0)
    except OSError:
        status = None
end = time.time() + 0.3
while time.time() < end:
    drain()
    time.sleep(0.01)
try:
    os.close(fd)
except OSError:
    pass
if status is not None and os.WIFEXITED(status):
    code = os.WEXITSTATUS(status)
elif status is not None and os.WIFSIGNALED(status):
    code = -os.WTERMSIG(status)
else:
    code = None
result = {
    "code": code,
    "output": buf.decode("utf-8", "replace"),
    "error": error,
    "timed_out": timed_out,
    "elapsed": time.time() - start,
}
with open(spec["result"], "w") as handle:
    json.dump(result, handle)
"#;

struct PtyOutcome {
    code: Option<i32>,
    output: String,
    elapsed: Duration,
}

fn run_pty_checkout(
    fixture: &Fixture,
    cwd: &Path,
    extra_args: &[&str],
    envs: &[(&str, String)],
    steps: Vec<serde_json::Value>,
    timeout: Duration,
) -> PtyOutcome {
    static PTY_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let python = find_program("python3").expect("python3 is needed for the pty driver");
    let id = PTY_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let script_path = fixture.temp.path().join(format!("pty-driver-{id}.py"));
    fs::write(&script_path, PTY_DRIVER).unwrap();
    let result_path = fixture.temp.path().join(format!("pty-result-{id}.json"));
    let config_dir = fixture.config.to_string_lossy().into_owned();
    let mut args = vec![
        "git".to_owned(),
        "checkout".to_owned(),
        "--config-dir".to_owned(),
        config_dir,
    ];
    args.extend(extra_args.iter().map(|value| (*value).to_owned()));
    let spec = serde_json::json!({
        "program": binary(),
        "cwd": cwd.to_string_lossy(),
        "args": args,
        "steps": steps,
        "result": result_path.to_string_lossy(),
        "timeout": timeout.as_secs_f64(),
    });
    let mut command = Command::new(&python);
    clean_environment(&mut command);
    command
        .current_dir(fixture.temp.path())
        .env("KONTOR_PTY_SPEC", spec.to_string())
        .arg(&script_path)
        .stdin(Stdio::null());
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "pty driver failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&result_path).unwrap()).unwrap();
    let pty_output = data["output"].as_str().unwrap_or_default().to_owned();
    let error = data["error"].as_str().map(str::to_owned);
    assert!(
        error.is_none(),
        "pty driver error: {error:?}\npty output:\n{pty_output}"
    );
    assert!(
        !data["timed_out"].as_bool().unwrap_or(false),
        "pty child timed out\npty output:\n{pty_output}"
    );
    PtyOutcome {
        code: data["code"].as_i64().map(|value| value as i32),
        output: pty_output,
        elapsed: Duration::from_secs_f64(data["elapsed"].as_f64().unwrap_or(0.0)),
    }
}

fn install_slow_clean_filter(fixture: &Fixture, module: &Path, sleep_seconds: &str) -> PathBuf {
    fs::write(module.join(".gitattributes"), "tracked.txt filter=slow\n").unwrap();
    git(module, &["add", ".gitattributes"]);
    git(module, &["commit", "-qm", "slow filter attributes"]);
    git(module, &["push", "-q", "origin", "master"]);
    let script = fixture.temp.path().join("slow-filter.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho call >> \"$KONTOR_TEST_FILTER_LOG\"\nsleep {sleep_seconds}\ncat\n"
        ),
    )
    .unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).unwrap();
    git(
        module,
        &["config", "filter.slow.clean", script.to_str().unwrap()],
    );
    fixture.temp.path().join("filter-log")
}

fn install_slow_post_checkout_hook(module: &Path, sleep_seconds: &str) {
    let hook = module.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        format!("#!/bin/sh\ntouch \"$KONTOR_TEST_HOOK_MARKER\"\nsleep {sleep_seconds}\n"),
    )
    .unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();
}

#[test]
fn pty_ctrl_c_during_stash_restores_changes_without_half_writes() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let log = install_slow_clean_filter(&fixture, &module, "1.0");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty stash pty\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked stash pty\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let envs = [("KONTOR_TEST_FILTER_LOG", log.to_string_lossy().into_owned())];
    let outcome = run_pty_checkout(
        &fixture,
        &module,
        &["develop", "--safe-carry"],
        &envs,
        vec![
            serde_json::json!({"kind": "wait_lines", "path": log.to_string_lossy(), "count": 1}),
            serde_json::json!({"kind": "ctrl_c"}),
        ],
        Duration::from_secs(15),
    );
    assert_eq!(outcome.code, Some(130), "pty output:\n{}", outcome.output);
    assert_eq!(branch(&module), "master");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "dirty stash pty\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked stash pty\n"
    );
    assert_eq!(stash_entries(&module).len(), 1);
    assert!(
        outcome.output.contains("Checkout interrupted"),
        "{}",
        outcome.output
    );
    assert!(
        !outcome.output.contains("Checkout complete"),
        "{}",
        outcome.output
    );
}

#[test]
fn pty_ctrl_c_during_switch_hook_reports_switched_and_restores() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    install_slow_post_checkout_hook(&module, "1.0");
    let marker = fixture.temp.path().join("hook-started");
    fs::write(module.join("tracked.txt"), "dirty switch pty\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked switch pty\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let envs = [(
        "KONTOR_TEST_HOOK_MARKER",
        marker.to_string_lossy().into_owned(),
    )];
    let outcome = run_pty_checkout(
        &fixture,
        &module,
        &["develop", "--safe-carry"],
        &envs,
        vec![
            serde_json::json!({"kind": "wait_file", "path": marker.to_string_lossy()}),
            serde_json::json!({"kind": "ctrl_c"}),
        ],
        Duration::from_secs(15),
    );
    assert_eq!(outcome.code, Some(130), "pty output:\n{}", outcome.output);
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "dirty switch pty\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked switch pty\n"
    );
    assert_eq!(stash_entries(&module).len(), 1);
    assert!(
        outcome.output.contains("shared/one: switched"),
        "{}",
        outcome.output
    );
    assert!(outcome.output.contains("interrupted"), "{}", outcome.output);
    assert!(
        !outcome.output.contains("shared/one: not switched"),
        "{}",
        outcome.output
    );
    assert!(
        outcome.output.contains("restored; recovery copy retained"),
        "{}",
        outcome.output
    );
}

#[test]
fn pty_ctrl_c_twice_during_restore_keeps_every_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let log = install_slow_clean_filter(&fixture, &module, "1.0");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "staged restore pty\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("unstaged.txt"), "unstaged restore pty\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked restore pty\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let envs = [("KONTOR_TEST_FILTER_LOG", log.to_string_lossy().into_owned())];
    let outcome = run_pty_checkout(
        &fixture,
        &module,
        &["develop", "--safe-carry"],
        &envs,
        vec![
            serde_json::json!({"kind": "wait_text", "text": "shared/one: safe-carry restore"}),
            serde_json::json!({"kind": "sleep", "seconds": 0.4}),
            serde_json::json!({"kind": "ctrl_c"}),
            serde_json::json!({"kind": "sleep", "seconds": 0.25}),
            serde_json::json!({"kind": "ctrl_c"}),
        ],
        Duration::from_secs(20),
    );
    assert_eq!(outcome.code, Some(130), "pty output:\n{}", outcome.output);
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "staged restore pty\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged restore pty\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked restore pty\n"
    );
    assert_eq!(stash_entries(&module).len(), 1);
    assert!(
        outcome.output.contains("restored; recovery copy retained"),
        "{}",
        outcome.output
    );
    assert!(
        outcome
            .output
            .contains("Interrupted during safe-carry restore; changes were restored"),
        "{}",
        outcome.output
    );
    assert!(
        !outcome.output.contains("Checkout complete"),
        "{}",
        outcome.output
    );
}

#[test]
fn pty_ctrl_c_during_fetch_restores_changes_and_kills_after_grace() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty fetch pty\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked fetch pty\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let marker = fixture.temp.path().join("fetch-started");
    let signaled = fixture.temp.path().join("fetch-signaled");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "fetch":
    with open(os.environ["KONTOR_TEST_FETCH_MARKER"], "w") as handle:
        handle.write(str(os.getpid()))
    import signal
    def on_sigint(*_):
        with open(os.environ["KONTOR_TEST_FETCH_SIGNALED"], "w") as handle:
            handle.write(str(os.getpid()))
    signal.signal(signal.SIGINT, on_sigint)
    time.sleep(30)
"#,
    );
    let envs = [
        (
            "PATH",
            path_with_wrapper(&directory).to_string_lossy().into_owned(),
        ),
        (
            "KONTOR_TEST_FETCH_MARKER",
            marker.to_string_lossy().into_owned(),
        ),
        (
            "KONTOR_TEST_FETCH_SIGNALED",
            signaled.to_string_lossy().into_owned(),
        ),
    ];
    let outcome = run_pty_checkout(
        &fixture,
        &module,
        &["develop", "--latest", "--safe-carry"],
        &envs,
        vec![
            serde_json::json!({"kind": "wait_file", "path": marker.to_string_lossy()}),
            serde_json::json!({"kind": "ctrl_c"}),
        ],
        Duration::from_secs(10),
    );
    assert_eq!(outcome.code, Some(130), "pty output:\n{}", outcome.output);
    assert!(
        outcome.elapsed >= Duration::from_millis(1500),
        "fetch was not given its grace period: {:?}\n{}",
        outcome.elapsed,
        outcome.output
    );
    assert!(
        outcome.elapsed < Duration::from_secs(8),
        "fetch was not killed after the grace period: {:?}\n{}",
        outcome.elapsed,
        outcome.output
    );
    assert!(
        signaled.exists(),
        "fetch never received SIGINT: {}",
        outcome.output
    );
    let fetch_pid = fs::read_to_string(&marker).unwrap();
    let alive = Command::new("/bin/kill")
        .args(["-0", fetch_pid.trim()])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success(), "fetch process {fetch_pid} survived");
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "dirty fetch pty\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked fetch pty\n"
    );
    assert_eq!(stash_entries(&module).len(), 1);
    assert!(
        outcome.output.contains("shared/one: switched"),
        "{}",
        outcome.output
    );
    assert!(outcome.output.contains("interrupted"), "{}", outcome.output);
    assert!(
        outcome.output.contains("restored; recovery copy retained"),
        "{}",
        outcome.output
    );
}

#[test]
fn sigterm_and_sighup_finish_local_switch_and_restore() {
    for signal_name in ["TERM", "HUP"] {
        let fixture = Fixture::new(&["shared/one"]);
        let module = fixture.module("shared/one");
        add_branch(&module, "develop");
        install_slow_post_checkout_hook(&module, "0.8");
        let marker = fixture.temp.path().join(format!("hook-{signal_name}"));
        fs::write(module.join("tracked.txt"), "dirty signal\n").unwrap();
        fs::write(module.join("untracked.txt"), "untracked signal\n").unwrap();
        let before_status = status(&module);
        let before_index = index_state(&module);
        let mut command = fixture.command(&module);
        command
            .env("KONTOR_TEST_HOOK_MARKER", &marker)
            .arg("git")
            .arg("checkout")
            .arg("--config-dir")
            .arg(&fixture.config)
            .args(["develop", "--safe-carry"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = command.spawn().unwrap();
        wait_for_marker(&marker, Duration::from_secs(10));
        let pid = child.id().to_string();
        let sent = Command::new("/bin/kill")
            .args([&format!("-{signal_name}"), &pid])
            .status()
            .unwrap();
        assert!(sent.success(), "could not send SIG{signal_name}");
        let output = child.wait_with_output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(130),
            "SIG{signal_name}: {}",
            combined(&output)
        );
        let text = combined(&output);
        assert!(text.contains("shared/one: switched"), "{text}");
        assert!(text.contains("interrupted"), "{text}");
        assert!(text.contains("restored; recovery copy retained"), "{text}");
        assert!(!text.contains("shared/one: not switched"), "{text}");
        assert_eq!(branch(&module), "develop");
        assert_eq!(status(&module), before_status);
        assert_eq!(index_state(&module), before_index);
        assert_eq!(stash_entries(&module).len(), 1);
    }
}

#[test]
fn real_rebase_quit_leaves_rebase_head_without_blocking_checkout() {
    // Clean working tree after a real `git rebase --quit` still has REBASE_HEAD.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "-b", "feature"]);
    fs::write(module.join("tracked.txt"), "feature\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "feature"]);
    let feature_tip = head(&module);
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), "master\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "master"]);
    let master_tip = head(&module);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["branch", "develop", &master_tip]);
    git(&module, &["checkout", "-q", "feature"]);
    assert!(!git_try(&module, &["rebase", "master"]).status.success());
    git(&module, &["rebase", "--quit"]);
    assert!(!module.join(".git/rebase-merge").exists());
    assert!(!module.join(".git/rebase-apply").exists());
    assert!(module.join(".git/REBASE_HEAD").exists());
    assert_eq!(
        git(&module, &["rev-parse", "--verify", "REBASE_HEAD"]),
        feature_tip
    );
    git(&module, &["reset", "--hard", "HEAD"]);
    assert_eq!(status(&module), "");
    assert_eq!(branch(&module), "HEAD");

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(!text.contains("rebase in progress"), "{text}");
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), master_tip);
    assert_eq!(status(&module), "");

    // Dirty leftovers from `rebase --quit` are handled by --force-drop without
    // attempting a rebase --abort when no rebase folder exists.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "-b", "feature"]);
    fs::write(module.join("tracked.txt"), "feature\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "feature"]);
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), "master\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "master"]);
    let master_tip = head(&module);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["branch", "develop", &master_tip]);
    git(&module, &["checkout", "-q", "feature"]);
    assert!(!git_try(&module, &["rebase", "master"]).status.success());
    git(&module, &["rebase", "--quit"]);
    assert!(!module.join(".git/rebase-merge").exists());
    assert!(!module.join(".git/rebase-apply").exists());
    assert!(module.join(".git/REBASE_HEAD").exists());
    assert!(!status(&module).is_empty());

    let output = fixture.checkout(&module, &["develop", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(!text.contains("will drop rebase"), "{text}");
    assert!(!text.contains("rebase --abort"), "{text}");
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), master_tip);
    assert_eq!(status(&module), "");
}

fn install_failing_slow_post_checkout_hook(module: &Path, sleep_seconds: &str) {
    let hook = module.join(".git/hooks/post-checkout");
    fs::write(
        &hook,
        format!("#!/bin/sh\ntouch \"$KONTOR_TEST_HOOK_MARKER\"\nsleep {sleep_seconds}\nexit 1\n"),
    )
    .unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();
}

#[test]
fn pty_ctrl_c_during_failing_hook_still_reports_switched_and_exits_130() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    install_failing_slow_post_checkout_hook(&module, "1.0");
    let marker = fixture.temp.path().join("failing-hook-started");
    fs::write(module.join("tracked.txt"), "dirty failing hook\n").unwrap();
    fs::write(module.join("untracked.txt"), "untracked failing hook\n").unwrap();
    let before_status = status(&module);
    let before_index = index_state(&module);
    let envs = [(
        "KONTOR_TEST_HOOK_MARKER",
        marker.to_string_lossy().into_owned(),
    )];
    let outcome = run_pty_checkout(
        &fixture,
        &module,
        &["develop", "--safe-carry"],
        &envs,
        vec![
            serde_json::json!({"kind": "wait_file", "path": marker.to_string_lossy()}),
            serde_json::json!({"kind": "ctrl_c"}),
        ],
        Duration::from_secs(15),
    );
    assert_eq!(outcome.code, Some(130), "pty output:\n{}", outcome.output);
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "dirty failing hook\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked failing hook\n"
    );
    assert_eq!(stash_entries(&module).len(), 1);
    assert!(
        outcome.output.contains("shared/one: switched"),
        "{}",
        outcome.output
    );
    assert!(
        !outcome.output.contains("shared/one: not switched"),
        "{}",
        outcome.output
    );
    assert!(outcome.output.contains("interrupted"), "{}", outcome.output);
    assert!(
        outcome.output.contains("restored; recovery copy retained"),
        "{}",
        outcome.output
    );
}

#[test]
fn submodule_only_changes_with_safe_carry_stay_in_place_and_dry_run_does_not_count_them() {
    let fixture = Fixture::new(&["apps/parent"]);
    let parent = fixture.module("apps/parent");
    let sub_source = fixture.temp.path().join("sub-source");
    init_repo(&sub_source, None);
    git(
        &parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub_source.to_str().unwrap(),
            "sub",
        ],
    );
    git(&parent, &["commit", "-qm", "add submodule"]);
    git(&parent, &["push", "-q", "origin", "master"]);
    add_branch(&parent, "other");
    let sub_work = parent.join("sub");
    fs::write(sub_work.join("tracked.txt"), "inside submodule dirty\n").unwrap();
    assert_eq!(
        git(
            &parent,
            &["status", "--porcelain=v1", "--ignore-submodules=dirty"]
        ),
        ""
    );
    assert!(
        !status(&parent).is_empty(),
        "plain status sees submodule dirt"
    );
    let before_status = status(&parent);
    let before_index = index_state(&parent);

    let output = fixture.checkout(&parent, &["other", "--dry-run", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("changes only inside submodules; they stay in place"),
        "{text}"
    );
    assert!(!text.contains("apps/parent: safe-carry stash"), "{text}");
    assert!(!text.contains("would stash 1"), "{text}");
    assert!(!text.contains("would restore 1"), "{text}");
    assert_eq!(branch(&parent), "master");
    assert_eq!(status(&parent), before_status);
    assert_eq!(index_state(&parent), before_index);
    assert_eq!(
        fs::read_to_string(sub_work.join("tracked.txt")).unwrap(),
        "inside submodule dirty\n"
    );
    assert!(stash_entries(&parent).is_empty());

    let output = fixture.checkout(&parent, &["other", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("changes only inside submodules; they stay in place"),
        "{text}"
    );
    assert_eq!(branch(&parent), "other");
    assert_eq!(
        fs::read_to_string(sub_work.join("tracked.txt")).unwrap(),
        "inside submodule dirty\n"
    );
    assert_eq!(status(&parent), before_status);
    assert!(stash_entries(&parent).is_empty());
    assert!(!text.contains("safe-carry stash was created"), "{text}");
    assert!(!text.contains("look for this stash message"), "{text}");
}

#[test]
fn failed_push_with_clean_folder_names_other_program_stash() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "moved by another program\n").unwrap();
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "stash" and "push" in args:
    new_args = []
    index = 0
    while index < len(args):
        if args[index] == "-m" and index + 1 < len(args):
            new_args.extend(["-m", "another-program-stash"])
            index += 2
            continue
        new_args.append(args[index])
        index += 1
    subprocess.run([REAL, *new_args], check=True)
    sys.stderr.write("fatal: simulated push failure after another program stashed\n")
    sys.exit(1)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("no stash entry was created"), "{text}");
    assert!(
        text.contains(
            "the folder has no local changes now; another program may have stashed them, see git stash list"
        ),
        "{text}"
    );
    assert!(!text.contains("look for this stash message"), "{text}");
    assert!(!text.contains("kontor-safe-carry-checkout-"), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(status(&module), "");
    let stashes = stash_entries(&module);
    assert_eq!(stashes.len(), 1, "{stashes:?}");
    assert!(
        stashes[0].1.contains("another-program-stash"),
        "{stashes:?}"
    );
}

fn add_branch_with_files(module: &Path, branch: &str, files: &[&str]) {
    git(module, &["checkout", "-q", "-b", branch]);
    for file in files {
        let path = module.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, format!("target {file}\n")).unwrap();
    }
    git(module, &["add", "-A"]);
    git(
        module,
        &["commit", "-qm", format!("{branch} files").as_str()],
    );
    git(module, &["checkout", "-q", "master"]);
}

#[test]
fn untracked_file_collisions_refuse_safe_carry_before_first_change() {
    // Exact match and both file-vs-folder directions.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch_with_files(
        &module,
        "develop",
        &["exact.txt", "dir/inside.txt", "folderfile"],
    );
    fs::write(module.join("exact.txt"), "untracked exact\n").unwrap();
    fs::write(module.join("dir"), "file against folder\n").unwrap();
    fs::create_dir_all(module.join("folderfile")).unwrap();
    fs::write(module.join("folderfile/inner.txt"), "folder against file\n").unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        stash_entries(&module),
    );
    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains("branch 'develop'"), "{text}");
    for file in ["dir", "exact.txt", "folderfile/inner.txt"] {
        assert!(text.contains(file), "{text}");
    }
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert!(text.contains("move or commit them"), "{text}");
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            stash_entries(&module)
        ),
        before
    );

    // At most five colliding files are named.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let files = [
        "a1.txt", "a2.txt", "a3.txt", "a4.txt", "a5.txt", "a6.txt", "a7.txt",
    ];
    add_branch_with_files(&module, "develop", &files);
    for file in files {
        fs::write(module.join(file), format!("untracked {file}\n")).unwrap();
    }
    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    for file in &files[..5] {
        assert!(text.contains(file), "{text}");
    }
    assert!(!text.contains("a6.txt"), "{text}");
    assert!(!text.contains("a7.txt"), "{text}");
    assert!(text.contains("and 2 more"), "{text}");
    assert!(text.contains("move or commit them"), "{text}");
    assert!(stash_entries(&module).is_empty());

    // The chosen ref for a remote-only branch is origin/<branch>.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch_with_files(&module, "develop", &["remote.txt"]);
    git(&module, &["push", "-q", "origin", "develop"]);
    git(&module, &["branch", "-D", "develop"]);
    git(&module, &["fetch", "-q", "origin"]);
    fs::write(module.join("remote.txt"), "untracked remote collision\n").unwrap();
    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains("branch 'develop'"), "{text}");
    assert!(text.contains("remote.txt"), "{text}");
    assert!(text.contains("move or commit them"), "{text}");
    assert_eq!(branch(&module), "master");
    assert!(stash_entries(&module).is_empty());
}

fn files_snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn visit(root: &Path, directory: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let mut entries: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let path = entry.path();
            let file_type = entry.file_type().unwrap();
            if file_type.is_dir() {
                visit(root, &path, out);
            } else if file_type.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(relative, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out);
    out
}

fn run_printed_command(cwd: &Path, command: &str) {
    let mut shell = Command::new("/bin/sh");
    clean_environment(&mut shell);
    shell.arg("-c").arg(command).current_dir(cwd);
    let output = shell.output().unwrap();
    assert!(
        output.status.success(),
        "printed command failed: {command}\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn failing_apply_wrapper(fixture: &Fixture) -> PathBuf {
    install_wrapper(
        fixture,
        r#"if cmd == "stash" and "apply" in args and not os.path.exists(os.environ["KONTOR_TEST_APPLY_FAILED"]):
    open(os.environ["KONTOR_TEST_APPLY_FAILED"], "w").close()
    sys.stderr.write("fatal: simulated apply failure\n")
    sys.exit(1)
"#,
    )
}

#[test]
fn restore_failure_prints_branch_or_commit_switch_back_then_apply_commands_that_restore_every_file()
{
    // Stash made on a branch.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    fs::write(module.join("tracked.txt"), "develop branch\n").unwrap();
    fs::write(module.join("develop.txt"), "develop only\n").unwrap();
    git(&module, &["checkout", "-q", "-b", "develop"]);
    git(&module, &["add", "-A"]);
    git(&module, &["commit", "-qm", "develop change"]);
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), "branch staged\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("unstaged.txt"), "branch unstaged\n").unwrap();
    fs::write(module.join("untracked.txt"), "branch untracked\n").unwrap();
    let before_files = files_snapshot(&module);
    let before_status = status(&module);
    let before_index = index_state(&module);
    let before_branch = branch(&module);
    let before_head = head(&module);
    let apply_failed = fixture.temp.path().join("branch-apply-failed");
    let directory = failing_apply_wrapper(&fixture);
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_APPLY_FAILED", &apply_failed)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    let text = combined(&output);
    assert!(!text.contains("conflicts are marked"), "{text}");
    let switch_command = text
        .lines()
        .find_map(|line| line.strip_prefix("Switch back with: "))
        .unwrap_or_else(|| panic!("missing switch-back command in {text}"))
        .to_owned();
    let restore_command = text
        .lines()
        .find_map(|line| line.strip_prefix("Restore with: "))
        .unwrap_or_else(|| panic!("missing restore command in {text}"))
        .to_owned();
    assert!(switch_command.contains("switch"), "{switch_command}");
    assert!(
        switch_command.contains("--no-overwrite-ignore"),
        "{switch_command}"
    );
    assert!(switch_command.contains("master"), "{switch_command}");
    assert!(
        restore_command.contains("stash apply --index"),
        "{restore_command}"
    );
    run_printed_command(fixture.temp.path(), &switch_command);
    run_printed_command(fixture.temp.path(), &restore_command);
    assert_eq!(branch(&module), before_branch);
    assert_eq!(head(&module), before_head);
    assert_eq!(files_snapshot(&module), before_files);
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(stash_entries(&module).len(), 1);

    // Stash made on a detached commit.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    fs::write(module.join("tracked.txt"), "develop branch\n").unwrap();
    git(&module, &["checkout", "-q", "-b", "develop"]);
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "develop change"]);
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["checkout", "-q", "--detach", "master"]);
    let detached_head = head(&module);
    fs::write(module.join("tracked.txt"), "detached staged\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("unstaged.txt"), "detached unstaged\n").unwrap();
    fs::write(module.join("untracked.txt"), "detached untracked\n").unwrap();
    let before_files = files_snapshot(&module);
    let before_status = status(&module);
    let before_index = index_state(&module);
    let apply_failed = fixture.temp.path().join("detached-apply-failed");
    let directory = failing_apply_wrapper(&fixture);
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_APPLY_FAILED", &apply_failed)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    let text = combined(&output);
    assert!(!text.contains("conflicts are marked"), "{text}");
    let switch_command = text
        .lines()
        .find_map(|line| line.strip_prefix("Switch back with: "))
        .unwrap_or_else(|| panic!("missing detached switch-back command in {text}"))
        .to_owned();
    let restore_command = text
        .lines()
        .find_map(|line| line.strip_prefix("Restore with: "))
        .unwrap_or_else(|| panic!("missing detached restore command in {text}"))
        .to_owned();
    assert!(switch_command.contains("--detach"), "{switch_command}");
    assert!(
        switch_command.contains("--no-overwrite-ignore"),
        "{switch_command}"
    );
    assert!(switch_command.contains(&detached_head), "{switch_command}");
    run_printed_command(fixture.temp.path(), &switch_command);
    run_printed_command(fixture.temp.path(), &restore_command);
    assert_eq!(branch(&module), "HEAD");
    assert_eq!(head(&module), detached_head);
    assert_eq!(files_snapshot(&module), before_files);
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(stash_entries(&module).len(), 1);
}

#[test]
fn force_drop_failed_step_still_prints_actual_commit_with_will_drop() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let upstream = head(&module);
    git(&module, &["branch", "develop", &upstream]);
    fs::write(module.join("ahead.txt"), "ahead\n").unwrap();
    git(&module, &["add", "ahead.txt"]);
    git(&module, &["commit", "-qm", "ahead"]);
    let dropped = head(&module);
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "reset":
    sys.stderr.write("fatal: simulated reset failure\n")
    sys.exit(9)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--force-drop"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(9), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), dropped);
    let text = combined(&output);
    assert!(
        text.contains(&format!("will drop commit {dropped}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("stays on commit {dropped}")),
        "{text}"
    );
    assert!(
        !text.contains(&format!("stays on commit {upstream}")),
        "{text}"
    );
    let will_drop_at = text.find("will drop commit").unwrap();
    let stays_at = text.find("stays on commit").unwrap();
    assert!(will_drop_at < stays_at, "{text}");
}

#[test]
fn latest_suffix_is_omitted_when_any_repository_skips_latest_sync() {
    let fixture = Fixture::new(&["a/one", "b/two"]);
    let one = fixture.module("a/one");
    let two = fixture.module("b/two");
    add_branch(&one, "develop");
    add_branch(&two, "develop");
    git(&two, &["push", "-q", "origin", "develop"]);

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all", "--latest"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("a/one: origin/develop not found; skipping latest sync"),
        "{text}"
    );
    assert!(text.contains("Checkout complete for 2 repo(s)"), "{text}");
    assert!(!text.contains("+ latest sync"), "{text}");
    assert_eq!(branch(&one), "develop");
    assert_eq!(branch(&two), "develop");

    git(&one, &["push", "-q", "origin", "develop"]);
    git(&one, &["checkout", "-q", "master"]);
    git(&two, &["checkout", "-q", "master"]);
    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all", "--latest"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("Checkout complete for 2 repo(s) + latest sync"),
        "{text}"
    );
    assert!(!text.contains("skipping latest sync"), "{text}");
}

#[test]
fn fallback_branch_checked_out_in_another_worktree_blocks_before_stashing() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "-b", "feature"]);
    let other = fixture.temp.path().join("fallback-worktree");
    git(
        &module,
        &["worktree", "add", "-q", other.to_str().unwrap(), "master"],
    );
    fs::write(module.join("tracked.txt"), "dirty before fallback block\n").unwrap();
    fs::write(
        module.join("untracked.txt"),
        "untracked before fallback block\n",
    )
    .unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        stash_entries(&module),
    );

    let output = fixture.checkout(&module, &["missing-target", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains("master"), "{text}");
    assert!(
        text.contains("already checked out in another worktree"),
        "{text}"
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            stash_entries(&module)
        ),
        before
    );
    assert_eq!(branch(&other), "master");
}

fn commit_gitignore_patterns(module: &Path, patterns: &[&str]) {
    fs::write(
        module.join(".gitignore"),
        format!("{}\n", patterns.join("\n")),
    )
    .unwrap();
    git(module, &["add", ".gitignore"]);
    git(module, &["commit", "-qm", "ignore private paths"]);
    git(module, &["push", "-q", "origin", "master"]);
}

fn add_branch_with_forced_files(module: &Path, branch: &str, files: &[(&str, &str)]) {
    git(module, &["checkout", "-q", "-b", branch]);
    for (file, content) in files {
        let path = module.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        git(module, &["add", "-f", "--", file]);
    }
    git(
        module,
        &["commit", "-qm", format!("{branch} tracked files").as_str()],
    );
    git(module, &["checkout", "-q", "master"]);
}

#[test]
fn ignored_file_and_ignored_folder_collisions_refuse_local_branch_with_safe_carry_and_force_drop() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    commit_gitignore_patterns(&module, &["/secret.txt", "/config/", "/reverse/"]);
    add_branch_with_forced_files(
        &module,
        "secret-branch",
        &[("secret.txt", "tracked secret\n")],
    );
    add_branch_with_forced_files(
        &module,
        "folder-branch",
        &[("config/private.txt", "tracked private\n")],
    );
    add_branch_with_forced_files(
        &module,
        "reverse-branch",
        &[("reverse", "tracked reverse\n")],
    );

    fs::write(module.join("secret.txt"), "private secret now\n").unwrap();
    fs::create_dir_all(module.join("config")).unwrap();
    fs::write(module.join("config/private.txt"), "private config now\n").unwrap();
    fs::create_dir_all(module.join("reverse")).unwrap();
    fs::write(
        module.join("reverse/private.txt"),
        "private reverse folder now\n",
    )
    .unwrap();
    assert_eq!(status(&module), "");

    let output = fixture.checkout(&module, &["folder-branch"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains("branch 'folder-branch'"), "{text}");
    assert!(text.contains("config/private.txt"), "{text}");
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert!(text.contains("move or commit them"), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(
        fs::read_to_string(module.join("config/private.txt")).unwrap(),
        "private config now\n"
    );
    assert_eq!(status(&module), "");
    assert!(stash_entries(&module).is_empty());

    let output = fixture.checkout(&module, &["reverse-branch"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("reverse/private.txt"), "{text}");
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert_eq!(branch(&module), "master");
    assert_eq!(
        fs::read_to_string(module.join("reverse/private.txt")).unwrap(),
        "private reverse folder now\n"
    );

    fs::write(
        module.join("tracked.txt"),
        "dirty tracked before safe carry\n",
    )
    .unwrap();
    let dirty_status = status(&module);
    let output = fixture.checkout(&module, &["folder-branch", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("config/private.txt"), "{text}");
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert_eq!(branch(&module), "master");
    assert_eq!(status(&module), dirty_status);
    assert_eq!(
        fs::read_to_string(module.join("config/private.txt")).unwrap(),
        "private config now\n"
    );
    assert!(stash_entries(&module).is_empty());

    git(&module, &["checkout", "--", "tracked.txt"]);
    assert_eq!(status(&module), "");
    let output = fixture.checkout(&module, &["secret-branch", "--force-drop"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("secret.txt"), "{text}");
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert!(!text.contains("will drop"), "{text}");
    assert!(!text.contains("Uncommitted changes detected"), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(status(&module), "");
    assert_eq!(
        fs::read_to_string(module.join("secret.txt")).unwrap(),
        "private secret now\n"
    );
    assert!(
        fs::read_to_string(module.join("config/private.txt"))
            .unwrap()
            .contains("private config now")
    );
}

#[test]
fn ignored_collision_blocks_remote_only_branch_before_switch() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    commit_gitignore_patterns(&module, &["/config/"]);
    add_branch_with_forced_files(
        &module,
        "remote-folder",
        &[("config/private.txt", "tracked remote private\n")],
    );
    git(&module, &["push", "-q", "origin", "remote-folder"]);
    git(&module, &["branch", "-D", "remote-folder"]);
    git(&module, &["fetch", "-q", "origin"]);
    fs::create_dir_all(module.join("config")).unwrap();
    fs::write(module.join("config/private.txt"), "private remote local\n").unwrap();
    assert_eq!(status(&module), "");

    let output = fixture.checkout(&module, &["remote-folder"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one"), "{text}");
    assert!(text.contains("branch 'remote-folder'"), "{text}");
    assert!(text.contains("config/private.txt"), "{text}");
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert_eq!(branch(&module), "master");
    assert_eq!(
        fs::read_to_string(module.join("config/private.txt")).unwrap(),
        "private remote local\n"
    );
    assert!(stash_entries(&module).is_empty());
}

#[test]
fn ignored_collision_in_one_repository_makes_all_switch_nothing() {
    let fixture = Fixture::new(&["a/one", "b/two"]);
    let one = fixture.module("a/one");
    let two = fixture.module("b/two");
    for module in [&one, &two] {
        commit_gitignore_patterns(module, &["/config/"]);
        add_branch(module, "develop");
    }
    add_branch_with_forced_files(
        &one,
        "ignored-files",
        &[("config/private.txt", "tracked private\n")],
    );
    git(&one, &["branch", "-f", "develop", "ignored-files"]);
    git(&one, &["branch", "-D", "ignored-files"]);
    fs::create_dir_all(one.join("config")).unwrap();
    fs::write(one.join("config/private.txt"), "private one stays\n").unwrap();
    let one_head = head(&one);
    let two_head = head(&two);
    assert_eq!(status(&one), "");

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("a/one"), "{text}");
    assert!(text.contains("develop"), "{text}");
    assert!(text.contains("config/private.txt"), "{text}");
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert_eq!(branch(&one), "master");
    assert_eq!(branch(&two), "master");
    assert_eq!(head(&one), one_head);
    assert_eq!(head(&two), two_head);
    assert_eq!(
        fs::read_to_string(one.join("config/private.txt")).unwrap(),
        "private one stays\n"
    );
    assert!(stash_entries(&one).is_empty());
    assert!(stash_entries(&two).is_empty());
}

#[test]
fn latest_fast_forward_keeps_ignored_file_and_stops() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    commit_gitignore_patterns(&module, &["/config/"]);
    add_branch(&module, "develop");
    git(&module, &["push", "-q", "origin", "develop"]);
    let develop_base = head(&module);
    fs::create_dir_all(module.join("config")).unwrap();
    fs::write(
        module.join("config/private.txt"),
        "private kept through merge\n",
    )
    .unwrap();
    assert_eq!(status(&module), "");

    let origin = fixture.origin("shared/one");
    let other = fixture.temp.path().join("merge-remote-clone");
    git(
        fixture.temp.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.name", "Test"]);
    git(&other, &["config", "user.email", "test@example.com"]);
    git(&other, &["checkout", "-q", "develop"]);
    fs::create_dir_all(other.join("config")).unwrap();
    fs::write(other.join("config/private.txt"), "tracked remote content\n").unwrap();
    git(&other, &["add", "-f", "config/private.txt"]);
    git(&other, &["commit", "-qm", "track ignored private path"]);
    git(&other, &["push", "-q", "origin", "develop"]);

    let output = fixture.checkout(&module, &["develop", "--latest"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("failed to fast-forward"), "{text}");
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), develop_base);
    assert_eq!(
        fs::read_to_string(module.join("config/private.txt")).unwrap(),
        "private kept through merge\n"
    );
    assert_eq!(status(&module), "");
    assert!(stash_entries(&module).is_empty());
}

#[test]
fn switch_option_preserves_ignored_file_created_after_preflight() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    commit_gitignore_patterns(&module, &["/config/"]);
    add_branch_with_forced_files(
        &module,
        "develop",
        &[("config/private.txt", "tracked config content\n")],
    );
    let ignored_path = module.join("config/private.txt");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "switch":
    target = os.environ["KONTOR_TEST_IGNORED_FILE"]
    os.makedirs(os.path.dirname(target), exist_ok=True)
    with open(target, "w") as handle:
        handle.write("created after preflight\n")
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_IGNORED_FILE", &ignored_path)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--no-latest"]);
    let output = command.output().unwrap();
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(
        fs::read_to_string(&ignored_path).unwrap(),
        "created after preflight\n"
    );
}

#[test]
fn dry_run_prints_no_overwrite_ignore_for_local_and_remote_only_switches() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    git(&module, &["checkout", "-q", "-b", "remote-only"]);
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["push", "-q", "origin", "remote-only"]);
    git(&module, &["branch", "-D", "remote-only"]);
    git(&module, &["fetch", "-q", "origin"]);

    let local = fixture.checkout(&module, &["develop", "--dry-run"]);
    assert_eq!(local.status.code(), Some(0), "{}", combined(&local));
    let local_text = combined(&local);
    assert!(local_text.contains("--no-overwrite-ignore"), "{local_text}");
    assert!(
        local_text.contains("switch --no-recurse-submodules --no-overwrite-ignore"),
        "{local_text}"
    );

    let remote = fixture.checkout(&module, &["remote-only", "--dry-run"]);
    assert_eq!(remote.status.code(), Some(0), "{}", combined(&remote));
    let remote_text = combined(&remote);
    assert!(
        remote_text.contains("--no-overwrite-ignore"),
        "{remote_text}"
    );
    assert!(remote_text.contains("--track"), "{remote_text}");
}

#[test]
fn inspect_runs_submodule_status_only_when_first_status_has_changes() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let log = fixture.temp.path().join("status-log");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "status":
    with open(os.environ["KONTOR_TEST_STATUS_LOG"], "a") as handle:
        handle.write(" ".join(args) + "\n")
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_STATUS_LOG", &log)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--no-latest"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let clean_log = fs::read_to_string(&log).unwrap();
    let clean_statuses: Vec<&str> = clean_log
        .lines()
        .filter(|line| line.contains("status --porcelain=v1"))
        .collect();
    assert_eq!(clean_statuses.len(), 1, "{clean_log}");
    assert!(
        !clean_statuses[0].contains("--ignore-submodules=dirty"),
        "{clean_log}"
    );

    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty status\n").unwrap();
    let log = fixture.temp.path().join("dirty-status-log");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "status":
    with open(os.environ["KONTOR_TEST_STATUS_LOG"], "a") as handle:
        handle.write(" ".join(args) + "\n")
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .env("KONTOR_TEST_STATUS_LOG", &log)
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--no-latest", "--safe-carry"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let dirty_log = fs::read_to_string(&log).unwrap();
    let dirty_statuses: Vec<&str> = dirty_log
        .lines()
        .filter(|line| line.contains("status --porcelain=v1"))
        .collect();
    assert!(
        dirty_statuses
            .iter()
            .any(|line| line.contains("--ignore-submodules=dirty")),
        "{dirty_log}"
    );
}

#[derive(Debug, PartialEq, Eq)]
enum TreeEntry {
    Dir,
    File(Vec<u8>),
    Symlink(PathBuf),
}

fn tree_snapshot(root: &Path) -> BTreeMap<String, TreeEntry> {
    fn visit(root: &Path, directory: &Path, out: &mut BTreeMap<String, TreeEntry>) {
        let mut entries: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let file_type = entry.file_type().unwrap();
            if file_type.is_symlink() {
                out.insert(relative, TreeEntry::Symlink(fs::read_link(&path).unwrap()));
            } else if file_type.is_dir() {
                out.insert(relative, TreeEntry::Dir);
                visit(root, &path, out);
            } else {
                out.insert(relative, TreeEntry::File(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        visit(root, root, &mut out);
    }
    out
}

fn copy_directory_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        let dst = destination.join(entry.file_name());
        let file_type = entry.file_type().unwrap();
        if file_type.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&src).unwrap(), dst).unwrap();
        } else if file_type.is_dir() {
            copy_directory_tree(&src, &dst);
        } else {
            fs::copy(&src, &dst).unwrap();
            let permissions = fs::metadata(&src).unwrap().permissions();
            fs::set_permissions(&dst, permissions).unwrap();
        }
    }
}

fn remove_any_path(path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => fs::remove_dir_all(path).unwrap(),
        Ok(_) => fs::remove_file(path).unwrap(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("could not remove {}: {error}", path.display()),
    }
}

fn write_file_at(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn commit_all_forced(repo: &Path, message: &str) {
    git(repo, &["add", "-A", "-f"]);
    git(repo, &["commit", "-qm", message]);
}

fn commit_base(repo: &Path, message: &str) {
    commit_all_forced(repo, message);
    git(repo, &["push", "-q", "origin", "master"]);
}

fn setup_case_only_change(module: &Path, _outside: &Path) {
    write_file_at(module, "f.txt", "master lower\n");
    commit_base(module, "master f");
    git(module, &["checkout", "-q", "-b", "develop"]);
    git(module, &["mv", "f.txt", "F.txt"]);
    write_file_at(module, "F.txt", "target upper\n");
    commit_all_forced(module, "target F");
    git(module, &["checkout", "-q", "master"]);
}

fn setup_tracked_file_to_folder(module: &Path, _outside: &Path) {
    write_file_at(module, "d", "master file d\n");
    commit_base(module, "master file d");
    git(module, &["checkout", "-q", "-b", "develop"]);
    remove_any_path(&module.join("d"));
    write_file_at(module, "d/x", "target d/x\n");
    commit_all_forced(module, "target folder d/x");
    git(module, &["checkout", "-q", "master"]);
}

fn setup_tracked_folder_to_file(module: &Path, _outside: &Path) {
    write_file_at(module, "d/x", "master d/x\n");
    commit_base(module, "master folder d/x");
    git(module, &["checkout", "-q", "-b", "develop"]);
    remove_any_path(&module.join("d"));
    write_file_at(module, "d", "target file d\n");
    commit_all_forced(module, "target file d");
    git(module, &["checkout", "-q", "master"]);
}

fn setup_tracked_link_to_folder(module: &Path, outside: &Path) {
    fs::create_dir_all(outside).unwrap();
    write_file_at(outside, "keep.txt", "outside keep\n");
    std::os::unix::fs::symlink(outside, module.join("d")).unwrap();
    commit_base(module, "master link d");
    git(module, &["checkout", "-q", "-b", "develop"]);
    remove_any_path(&module.join("d"));
    write_file_at(module, "d/x", "target d/x\n");
    commit_all_forced(module, "target folder d/x");
    git(module, &["checkout", "-q", "master"]);
}

fn setup_force_drop_untracked_file(module: &Path, _outside: &Path) {
    git(module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(module, "blocker.txt", "target blocker\n");
    commit_all_forced(module, "target blocker");
    git(module, &["checkout", "-q", "master"]);
    write_file_at(module, "blocker.txt", "local untracked blocker\n");
}

fn setup_tracked_folder_with_ignored_file(module: &Path, _outside: &Path) {
    write_file_at(module, ".gitignore", "/d/private.txt\n");
    write_file_at(module, "d/current.txt", "current\n");
    commit_base(module, "master folder d");
    git(module, &["checkout", "-q", "-b", "develop"]);
    remove_any_path(&module.join("d"));
    write_file_at(module, "d", "target file d\n");
    commit_all_forced(module, "target file d");
    git(module, &["checkout", "-q", "master"]);
    write_file_at(module, "d/private.txt", "ignored private\n");
}

fn setup_ignored_file(module: &Path, _outside: &Path) {
    write_file_at(module, ".gitignore", "/ignored.txt\n");
    commit_base(module, "ignore file");
    git(module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(module, "ignored.txt", "target ignored\n");
    commit_all_forced(module, "target ignored file");
    git(module, &["checkout", "-q", "master"]);
    write_file_at(module, "ignored.txt", "local ignored\n");
}

fn setup_ignored_folder(module: &Path, _outside: &Path) {
    write_file_at(module, ".gitignore", "/ignored-folder/\n");
    commit_base(module, "ignore folder");
    git(module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(module, "ignored-folder", "target file at ignored folder\n");
    commit_all_forced(module, "target file at folder path");
    git(module, &["checkout", "-q", "master"]);
    write_file_at(
        module,
        "ignored-folder/private.txt",
        "local ignored folder\n",
    );
}

fn setup_untracked_file(module: &Path, _outside: &Path) {
    git(module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(module, "untracked.txt", "target tracked\n");
    commit_all_forced(module, "target untracked path");
    git(module, &["checkout", "-q", "master"]);
    write_file_at(module, "untracked.txt", "local untracked\n");
}

fn setup_ignored_link_outside(module: &Path, outside: &Path) {
    write_file_at(module, ".gitignore", "/linkignored\n");
    commit_base(module, "ignore link path");
    fs::create_dir_all(outside).unwrap();
    write_file_at(outside, "keep.txt", "outside keep\n");
    git(module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(module, "linkignored", "target file at ignored link\n");
    commit_all_forced(module, "target link path");
    git(module, &["checkout", "-q", "master"]);
    std::os::unix::fs::symlink(outside, module.join("linkignored")).unwrap();
}

fn setup_named_ignored_file(module: &Path, name: &str) {
    write_file_at(module, ".gitignore", &format!("/{name}\n"));
    commit_base(module, "ignore named file");
    git(module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(module, name, "target named file\n");
    commit_all_forced(module, "target named file");
    git(module, &["checkout", "-q", "master"]);
    write_file_at(module, name, "local named file\n");
}

fn setup_spaces_and_unicode_name(module: &Path, _outside: &Path) {
    setup_named_ignored_file(module, "file with space ø.txt");
}

fn setup_colon_name(module: &Path, _outside: &Path) {
    setup_named_ignored_file(module, ":colon.txt");
}

fn setup_dash_name(module: &Path, _outside: &Path) {
    setup_named_ignored_file(module, "-dash.txt");
}

fn setup_colon_folder(module: &Path, _outside: &Path) {
    write_file_at(module, ".gitignore", "/:folder/\n");
    commit_base(module, "ignore colon folder");
    git(module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(module, ":folder", "target file at colon folder\n");
    commit_all_forced(module, "target colon folder path");
    git(module, &["checkout", "-q", "master"]);
    write_file_at(module, ":folder/private.txt", "local colon folder\n");
}

fn verify_force_drop_untracked_after(module: &Path, _outside: &Path) {
    assert_eq!(branch(module), "develop");
    assert_eq!(
        fs::read_to_string(module.join("blocker.txt")).unwrap(),
        "target blocker\n"
    );
    assert_eq!(status(module), "");
}

struct CollisionCase {
    name: &'static str,
    setup: fn(&Path, &Path),
    args: &'static [&'static str],
    plain_switches: bool,
    kontor_switches: bool,
    why_difference: Option<&'static str>,
    must_name: &'static [&'static str],
    verify_after: Option<fn(&Path, &Path)>,
}

#[test]
fn collision_table_matches_plain_git_switch_and_preserves_files() {
    let cases = [
        CollisionCase {
            name: "only name case changes f.txt -> F.txt",
            setup: setup_case_only_change,
            args: &["develop"],
            plain_switches: true,
            kontor_switches: true,
            why_difference: None,
            must_name: &[],
            verify_after: None,
        },
        CollisionCase {
            name: "tracked file d here, tracked d/x there",
            setup: setup_tracked_file_to_folder,
            args: &["develop"],
            plain_switches: true,
            kontor_switches: true,
            why_difference: None,
            must_name: &[],
            verify_after: None,
        },
        CollisionCase {
            name: "tracked d/x here, tracked file d there",
            setup: setup_tracked_folder_to_file,
            args: &["develop"],
            plain_switches: true,
            kontor_switches: true,
            why_difference: None,
            must_name: &[],
            verify_after: None,
        },
        CollisionCase {
            name: "tracked link d here, tracked d/x there",
            setup: setup_tracked_link_to_folder,
            args: &["develop"],
            plain_switches: true,
            kontor_switches: true,
            why_difference: None,
            must_name: &[],
            verify_after: None,
        },
        CollisionCase {
            name: "--force-drop untracked file tracked there",
            setup: setup_force_drop_untracked_file,
            args: &["develop", "--force-drop"],
            plain_switches: false,
            kontor_switches: true,
            why_difference: Some(
                "--force-drop removes the untracked, non-ignored blocker that plain git switch keeps",
            ),
            must_name: &["blocker.txt"],
            verify_after: Some(verify_force_drop_untracked_after),
        },
        CollisionCase {
            name: "tracked folder with ignored file here, file there",
            setup: setup_tracked_folder_with_ignored_file,
            args: &["develop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &["d/private.txt"],
            verify_after: None,
        },
        CollisionCase {
            name: "ignored file",
            setup: setup_ignored_file,
            args: &["develop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &["ignored.txt"],
            verify_after: None,
        },
        CollisionCase {
            name: "ignored folder",
            setup: setup_ignored_folder,
            args: &["develop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &["ignored-folder/private.txt"],
            verify_after: None,
        },
        CollisionCase {
            name: "untracked file",
            setup: setup_untracked_file,
            args: &["develop", "--safe-carry"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &["untracked.txt"],
            verify_after: None,
        },
        CollisionCase {
            name: "ignored link to folder outside",
            setup: setup_ignored_link_outside,
            args: &["develop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &["linkignored"],
            verify_after: None,
        },
        CollisionCase {
            name: "name with spaces and ø, --force-drop",
            setup: setup_spaces_and_unicode_name,
            args: &["develop", "--force-drop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &["file with space ø.txt"],
            verify_after: None,
        },
        CollisionCase {
            name: "name starting with :, --force-drop",
            setup: setup_colon_name,
            args: &["develop", "--force-drop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &[":colon.txt"],
            verify_after: None,
        },
        CollisionCase {
            name: "name starting with -, --force-drop",
            setup: setup_dash_name,
            args: &["develop", "--force-drop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &["-dash.txt"],
            verify_after: None,
        },
        CollisionCase {
            name: "folder name starting with :",
            setup: setup_colon_folder,
            args: &["develop"],
            plain_switches: false,
            kontor_switches: false,
            why_difference: None,
            must_name: &[":folder/private.txt"],
            verify_after: None,
        },
    ];

    for case in cases {
        let fixture = Fixture::new(&["shared/one"]);
        let module = fixture.module("shared/one");
        let outside = fixture.temp.path().join("outside");
        (case.setup)(&module, &outside);
        let before = tree_snapshot(&module);
        let outside_before = tree_snapshot(&outside);
        let plain_repo = fixture.temp.path().join("plain-copy");
        copy_directory_tree(&module, &plain_repo);

        let plain = git_try(&plain_repo, &["switch", "--no-overwrite-ignore", "develop"]);
        let plain_switched = plain.status.success();
        assert_eq!(
            plain_switched,
            case.plain_switches,
            "row '{}': plain git switch --no-overwrite-ignore\nstdout={}\nstderr={}",
            case.name,
            String::from_utf8_lossy(&plain.stdout),
            String::from_utf8_lossy(&plain.stderr)
        );

        let output = fixture.checkout(&module, case.args);
        let kontor_switched = output.status.success();
        assert_eq!(
            kontor_switched,
            case.kontor_switches,
            "row '{}': kontor git checkout {:?}\n{}",
            case.name,
            case.args,
            combined(&output)
        );
        if plain_switched != kontor_switched {
            assert!(
                case.why_difference.is_some(),
                "row '{}': kontor switched={kontor_switched} but plain switched={plain_switched} with no explanation",
                case.name
            );
        }
        assert_eq!(
            branch(&module),
            if kontor_switched { "develop" } else { "master" },
            "row '{}': controller branch after checkout\n{}",
            case.name,
            combined(&output)
        );
        assert_eq!(
            branch(&plain_repo),
            if plain_switched { "develop" } else { "master" },
            "row '{}': plain branch after switch",
            case.name
        );
        let plain_after = tree_snapshot(&plain_repo);
        let kontor_after = tree_snapshot(&module);
        if plain_switched == kontor_switched {
            assert_eq!(
                kontor_after, plain_after,
                "row '{}': files after kontor checkout differ from files after plain git switch",
                case.name
            );
        }
        if !plain_switched {
            assert_eq!(
                plain_after, before,
                "row '{}': plain git refusal changed files",
                case.name
            );
        }
        if !kontor_switched {
            assert_eq!(
                kontor_after, before,
                "row '{}': kontor refusal changed files",
                case.name
            );
            let text = combined(&output);
            assert!(
                text.contains("not in Git here and would be overwritten"),
                "row '{}': expected our collision text, got:\n{text}",
                case.name
            );
            for expected in case.must_name {
                assert!(
                    text.contains(expected),
                    "row '{}': expected collision text to name {expected:?}, got:\n{text}",
                    case.name
                );
            }
            assert!(
                stash_entries(&module).is_empty(),
                "row '{}': refused collision must not create a stash",
                case.name
            );
        } else {
            assert!(
                status(&module).is_empty(),
                "row '{}': switched repository should be clean, status:\n{}",
                case.name,
                status(&module)
            );
        }
        if let Some(verify) = case.verify_after {
            verify(&module, &outside);
        }
        if case.name == "--force-drop untracked file tracked there" {
            let text = combined(&output);
            assert!(text.contains("Force-drop enabled"), "{text}");
            assert!(text.contains("will drop uncommitted changes"), "{text}");
        }
        assert_eq!(
            tree_snapshot(&outside),
            outside_before,
            "row '{}': files outside the repository changed",
            case.name
        );
    }
}

#[test]
fn force_drop_check_ignore_failure_blocks_instead_of_dropping_untracked_file() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "-b", "develop"]);
    write_file_at(&module, "blocker.txt", "target blocker\n");
    commit_all_forced(&module, "target blocker");
    git(&module, &["checkout", "-q", "master"]);
    write_file_at(&module, "blocker.txt", "local untracked blocker\n");
    let directory = install_wrapper(
        &fixture,
        r#"if cmd == "check-ignore":
    sys.stderr.write("fatal: simulated check-ignore failure\n")
    sys.exit(2)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&directory))
        .arg("git")
        .arg("checkout")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["develop", "--force-drop"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("failed to check existing local files against 'develop'"),
        "{text}"
    );
    assert!(text.contains("git check-ignore failed (exit 2)"), "{text}");
    assert!(text.contains("simulated check-ignore failure"), "{text}");
    assert!(!text.contains("will drop"), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(status(&module), "?? blocker.txt");
    assert_eq!(
        fs::read_to_string(module.join("blocker.txt")).unwrap(),
        "local untracked blocker\n"
    );
    assert!(stash_entries(&module).is_empty());
}

fn push_remote_update(
    fixture: &Fixture,
    label: &str,
    clone_name: &str,
    edit: impl FnOnce(&Path),
) -> String {
    let origin = fixture.origin(label);
    let other = fixture.temp.path().join(clone_name);
    git(
        fixture.temp.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.name", "Test"]);
    git(&other, &["config", "user.email", "test@example.com"]);
    git(&other, &["checkout", "-q", "master"]);
    edit(&other);
    git(&other, &["add", "-A", "-f"]);
    git(&other, &["commit", "-qm", "remote update"]);
    let oid = head(&other);
    git(&other, &["push", "-q", "origin", "master"]);
    oid
}

struct StashUpdateCollisionCase {
    name: &'static str,
    local_setup: fn(&Path),
    remote_edit: fn(&Path),
    expected_names: &'static [&'static str],
    absent_names: &'static [&'static str],
}

fn local_untracked_exact(root: &Path) {
    write_file_at(root, "untracked.txt", "local untracked\n");
}

fn remote_tracked_plus_exact(root: &Path) {
    write_file_at(root, "tracked.txt", "remote tracked\n");
    write_file_at(root, "untracked.txt", "remote tracked at untracked path\n");
}

fn local_untracked_other_case(root: &Path) {
    write_file_at(root, "case.txt", "local case\n");
}

fn remote_tracked_plus_other_case(root: &Path) {
    write_file_at(root, "tracked.txt", "remote tracked\n");
    write_file_at(root, "CASE.TXT", "remote tracked other case\n");
}

fn local_untracked_file_against_folder(root: &Path) {
    write_file_at(root, "d", "local untracked file d\n");
}

fn remote_tracked_plus_folder(root: &Path) {
    write_file_at(root, "tracked.txt", "remote tracked\n");
    write_file_at(root, "d/x.txt", "remote d/x\n");
}

fn local_untracked_folder_against_file(root: &Path) {
    write_file_at(root, "d/x.txt", "local untracked d/x\n");
}

fn remote_tracked_plus_file(root: &Path) {
    write_file_at(root, "tracked.txt", "remote tracked\n");
    write_file_at(root, "d", "remote file d\n");
}

fn local_untracked_seven(root: &Path) {
    for index in 1..=7 {
        write_file_at(root, &format!("collision-{index}.txt"), "local collision\n");
    }
}

fn remote_tracked_plus_seven(root: &Path) {
    write_file_at(root, "tracked.txt", "remote tracked\n");
    for index in 1..=7 {
        write_file_at(
            root,
            &format!("collision-{index}.txt"),
            "remote collision\n",
        );
    }
}

#[test]
fn safe_carry_update_skips_when_stashed_untracked_files_collide() {
    let cases = [
        StashUpdateCollisionCase {
            name: "exact name",
            local_setup: local_untracked_exact,
            remote_edit: remote_tracked_plus_exact,
            expected_names: &["untracked.txt"],
            absent_names: &[],
        },
        StashUpdateCollisionCase {
            name: "other case",
            local_setup: local_untracked_other_case,
            remote_edit: remote_tracked_plus_other_case,
            expected_names: &["case.txt"],
            absent_names: &["CASE.TXT"],
        },
        StashUpdateCollisionCase {
            name: "untracked file against update folder",
            local_setup: local_untracked_file_against_folder,
            remote_edit: remote_tracked_plus_folder,
            expected_names: &["d"],
            absent_names: &["d/x.txt"],
        },
        StashUpdateCollisionCase {
            name: "untracked folder file against update file",
            local_setup: local_untracked_folder_against_file,
            remote_edit: remote_tracked_plus_file,
            expected_names: &["d/x.txt"],
            absent_names: &[],
        },
        StashUpdateCollisionCase {
            name: "more than five collisions",
            local_setup: local_untracked_seven,
            remote_edit: remote_tracked_plus_seven,
            expected_names: &[
                "collision-1.txt",
                "collision-2.txt",
                "collision-3.txt",
                "collision-4.txt",
                "collision-5.txt",
            ],
            absent_names: &["collision-6.txt", "collision-7.txt"],
        },
    ];

    for case in cases {
        let fixture = Fixture::new(&["shared/one"]);
        let module = fixture.module("shared/one");
        let remote_commit =
            push_remote_update(&fixture, "shared/one", "remote-clone", case.remote_edit);
        fs::write(module.join("tracked.txt"), "local tracked change\n").unwrap();
        git(&module, &["add", "tracked.txt"]);
        (case.local_setup)(&module);
        let local_head = head(&module);
        let before_files = files_snapshot(&module);
        let before_index = index_state(&module);
        let before_status = status(&module);

        let output = fixture.checkout(&module, &["master", "--safe-carry"]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "case '{}': {}",
            case.name,
            combined(&output)
        );
        let text = combined(&output);
        assert!(
            text.contains(
                "shared/one: not updated: these files are not in Git here and would be overwritten by origin/master: "
            ),
            "case '{}':\n{text}",
            case.name
        );
        assert!(
            text.contains("move or commit them and run the command again"),
            "case '{}':\n{text}",
            case.name
        );
        for name in case.expected_names {
            assert!(
                text.contains(name),
                "case '{}': expected {name:?} in:\n{text}",
                case.name
            );
        }
        for name in case.absent_names {
            assert!(
                !text.contains(name),
                "case '{}': did not expect {name:?} in:\n{text}",
                case.name
            );
        }
        if case.name == "more than five collisions" {
            assert!(
                text.contains("(and 2 more)"),
                "case '{}':\n{text}",
                case.name
            );
        }
        assert!(
            text.contains("shared/one: switched"),
            "case '{}':\n{text}",
            case.name
        );
        assert!(
            !text.contains("+ latest sync"),
            "case '{}':\n{text}",
            case.name
        );
        assert_eq!(branch(&module), "master", "case '{}'", case.name);
        assert_eq!(head(&module), local_head, "case '{}'", case.name);
        assert_eq!(
            git(&module, &["rev-parse", "refs/remotes/origin/master"]),
            remote_commit,
            "case '{}'",
            case.name
        );
        assert_eq!(
            files_snapshot(&module),
            before_files,
            "case '{}': files after restore",
            case.name
        );
        assert_eq!(
            index_state(&module),
            before_index,
            "case '{}': index after restore",
            case.name
        );
        assert_eq!(
            status(&module),
            before_status,
            "case '{}': status after restore",
            case.name
        );
        assert_eq!(
            stash_entries(&module).len(),
            1,
            "case '{}': recovery copy retained",
            case.name
        );
    }
}

#[test]
fn safe_carry_update_adds_other_files_and_still_restores() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let remote_commit = push_remote_update(&fixture, "shared/one", "remote-clone", |root| {
        write_file_at(root, "tracked.txt", "remote tracked update\n");
        write_file_at(root, "other.txt", "remote other file\n");
    });
    fs::write(module.join("unstaged.txt"), "local staged change\n").unwrap();
    git(&module, &["add", "unstaged.txt"]);
    write_file_at(&module, "local-untracked.txt", "local untracked file\n");

    let output = fixture.checkout(&module, &["master", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("Checkout complete for 1 repo(s) + latest sync"),
        "{text}"
    );
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), remote_commit);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "remote tracked update\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("other.txt")).unwrap(),
        "remote other file\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "local staged change\n"
    );
    assert_eq!(
        git(&module, &["diff", "--cached", "--name-only"]),
        "unstaged.txt"
    );
    assert_eq!(
        fs::read_to_string(module.join("local-untracked.txt")).unwrap(),
        "local untracked file\n"
    );
    assert_eq!(stash_entries(&module).len(), 1);
}

fn remote_master_update_for(root: &Path, added: &str, local_label: &str) {
    write_file_at(root, "tracked.txt", &format!("remote {local_label}\n"));
    write_file_at(root, added, &format!("remote {local_label} added\n"));
}

#[test]
fn safe_carry_linked_dependencies_only_colliding_repository_skips_update() {
    let fixture = Fixture::new(&["shared/lib", "apps/app", "other/extra"]);
    let lib = fixture.module("shared/lib");
    let app = fixture.module("apps/app");
    let extra = fixture.module("other/extra");
    fs::write(
        app.join("package.json"),
        r#"{"dependencies":{"lib":"link:../../shared/lib","extra":"link:../../other/extra"}}"#,
    )
    .unwrap();
    commit_base(&app, "link dependencies");
    let lib_remote = push_remote_update(&fixture, "shared/lib", "lib-remote", |root| {
        remote_master_update_for(root, "collision.txt", "lib");
    });
    let app_remote = push_remote_update(&fixture, "apps/app", "app-remote", |root| {
        remote_master_update_for(root, "app-remote.txt", "app");
    });
    let extra_remote = push_remote_update(&fixture, "other/extra", "extra-remote", |root| {
        remote_master_update_for(root, "extra-remote.txt", "extra");
    });

    write_file_at(&lib, "collision.txt", "local lib collision\n");
    write_file_at(&lib, "tracked.txt", "local lib tracked change\n");
    git(&lib, &["add", "tracked.txt"]);
    let lib_head = head(&lib);
    let lib_before_files = files_snapshot(&lib);
    let lib_before_index = index_state(&lib);
    let lib_before_status = status(&lib);

    write_file_at(&app, "app-local.txt", "local app\n");
    write_file_at(&app, "unstaged.txt", "local app tracked change\n");
    write_file_at(&extra, "extra-local.txt", "local extra\n");
    write_file_at(&extra, "unstaged.txt", "local extra tracked change\n");

    let output = fixture.checkout(
        &fixture.root,
        &["master", "--repo", "apps/app", "--safe-carry"],
    );
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("shared/lib: not updated: these files are not in Git here and would be overwritten by origin/master: collision.txt"),
        "{text}"
    );
    assert!(text.contains("shared/lib: switched"), "{text}");
    assert!(text.contains("apps/app: switched"), "{text}");
    assert!(text.contains("other/extra: switched"), "{text}");
    assert!(!text.contains("+ latest sync"), "{text}");

    assert_eq!(branch(&lib), "master");
    assert_eq!(head(&lib), lib_head);
    assert_ne!(head(&lib), lib_remote);
    assert_eq!(files_snapshot(&lib), lib_before_files);
    assert_eq!(index_state(&lib), lib_before_index);
    assert_eq!(status(&lib), lib_before_status);
    assert_eq!(
        fs::read_to_string(lib.join("collision.txt")).unwrap(),
        "local lib collision\n"
    );
    assert_eq!(stash_entries(&lib).len(), 1);

    assert_eq!(branch(&app), "master");
    assert_eq!(head(&app), app_remote);
    assert_eq!(
        fs::read_to_string(app.join("tracked.txt")).unwrap(),
        "remote app\n"
    );
    assert_eq!(
        fs::read_to_string(app.join("app-remote.txt")).unwrap(),
        "remote app added\n"
    );
    assert_eq!(
        fs::read_to_string(app.join("app-local.txt")).unwrap(),
        "local app\n"
    );
    assert_eq!(
        fs::read_to_string(app.join("unstaged.txt")).unwrap(),
        "local app tracked change\n"
    );
    assert_eq!(stash_entries(&app).len(), 1);

    assert_eq!(branch(&extra), "master");
    assert_eq!(head(&extra), extra_remote);
    assert_eq!(
        fs::read_to_string(extra.join("tracked.txt")).unwrap(),
        "remote extra\n"
    );
    assert_eq!(
        fs::read_to_string(extra.join("extra-remote.txt")).unwrap(),
        "remote extra added\n"
    );
    assert_eq!(
        fs::read_to_string(extra.join("extra-local.txt")).unwrap(),
        "local extra\n"
    );
    assert_eq!(
        fs::read_to_string(extra.join("unstaged.txt")).unwrap(),
        "local extra tracked change\n"
    );
    assert_eq!(stash_entries(&extra).len(), 1);
}

#[test]
fn restore_failure_after_update_detaches_saved_commit_when_branch_moved() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let remote_commit = push_remote_update(&fixture, "shared/one", "remote-clone", |root| {
        write_file_at(root, "tracked.txt", "remote update\n");
    });
    let saved_commit = head(&module);
    fs::write(module.join("tracked.txt"), "local staged change\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("staged-new.txt"), "staged new\n").unwrap();
    git(&module, &["add", "staged-new.txt"]);
    fs::write(module.join("unstaged.txt"), "local unstaged change\n").unwrap();
    write_file_at(&module, "untracked.txt", "local untracked\n");
    let before_files = files_snapshot(&module);
    let before_index = index_state(&module);
    let before_status = status(&module);

    let output = fixture.checkout(&module, &["master", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), remote_commit);
    assert_eq!(
        git(&module, &["rev-parse", "refs/heads/master"]),
        remote_commit
    );
    assert_eq!(stash_entries(&module).len(), 1);
    assert!(!text.contains("not updated"), "{text}");
    let switch_command = text
        .lines()
        .find_map(|line| line.strip_prefix("Switch back with: "))
        .unwrap_or_else(|| panic!("missing switch-back command in {text}"))
        .to_owned();
    let restore_command = text
        .lines()
        .find_map(|line| line.strip_prefix("Restore with: "))
        .unwrap_or_else(|| panic!("missing restore command in {text}"))
        .to_owned();
    assert!(
        switch_command.contains("switch --no-overwrite-ignore --detach"),
        "{switch_command}"
    );
    assert!(switch_command.contains(&saved_commit), "{switch_command}");
    assert!(!switch_command.contains(" -- master"), "{switch_command}");
    assert!(
        restore_command.contains("stash apply --index"),
        "{restore_command}"
    );

    run_printed_command(fixture.temp.path(), &switch_command);
    run_printed_command(fixture.temp.path(), &restore_command);
    assert_eq!(branch(&module), "HEAD");
    assert_eq!(head(&module), saved_commit);
    assert_eq!(
        git(&module, &["rev-parse", "refs/heads/master"]),
        remote_commit
    );
    assert_eq!(files_snapshot(&module), before_files);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(status(&module), before_status);
    assert_eq!(stash_entries(&module).len(), 1);
}

#[test]
fn external_git_layout_switches_and_stays_on_branch_with_update() {
    let fixture = Fixture::new_submodule_layout(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), "");

    let output = fixture.checkout(&module, &["master", "--no-latest"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");

    let remote_commit = push_remote_update(&fixture, "shared/one", "remote-clone", |root| {
        write_file_at(root, "remote.txt", "remote update\n");
    });
    let output = fixture.checkout(&module, &["master"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("Checkout complete for 1 repo(s) + latest sync"),
        "{text}"
    );
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), remote_commit);
    assert_eq!(
        fs::read_to_string(module.join("remote.txt")).unwrap(),
        "remote update\n"
    );
}

#[test]
fn external_git_layout_safe_carry_restores_staged_unstaged_and_untracked() {
    let fixture = Fixture::new_submodule_layout(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch_with_file(&module, "develop", "develop.txt", "develop content\n");
    fs::write(module.join("tracked.txt"), "staged carry\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    fs::write(module.join("unstaged.txt"), "unstaged carry\n").unwrap();
    write_file_at(&module, "untracked.txt", "untracked carry\n");
    let before_status = status(&module);

    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    assert_eq!(
        git(&module, &["diff", "--cached", "--name-only"]),
        "tracked.txt"
    );
    assert_eq!(git(&module, &["show", ":tracked.txt"]), "staged carry");
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "staged carry\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged carry\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("untracked.txt")).unwrap(),
        "untracked carry\n"
    );
    assert_eq!(stash_entries(&module).len(), 1);
}

#[test]
fn external_git_layout_force_drop_aborts_merge_in_progress() {
    let fixture = Fixture::new_submodule_layout(&["shared/one"]);
    let module = fixture.module("shared/one");
    let base = head(&module);
    git(&module, &["branch", "feature", &base]);
    git(&module, &["checkout", "-q", "feature"]);
    fs::write(module.join("tracked.txt"), "feature\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "feature"]);
    let feature = head(&module);
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), "master\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "master change"]);
    let stays = head(&module);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["branch", "develop", &stays]);
    assert!(!git_try(&module, &["merge", "feature"]).status.success());
    assert_eq!(git(&module, &["rev-parse", "MERGE_HEAD"]), feature);
    let git_dir = fixture.absolute_git_dir("shared/one");
    assert!(git_dir.join("MERGE_HEAD").is_file());

    let output = fixture.checkout(&module, &["develop", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains(&format!("stays on commit {stays}")), "{text}");
    assert!(
        text.contains(&format!("will drop merge commit {feature}")),
        "{text}"
    );
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), stays);
    assert_eq!(status(&module), "");
    assert!(!git_dir.join("MERGE_HEAD").exists());
}

#[test]
fn external_git_layout_index_lock_blocks_before_any_change() {
    let fixture = Fixture::new_submodule_layout(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty with lock\n").unwrap();
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        stash_entries(&module),
    );
    let lock = fixture.absolute_git_dir("shared/one").join("index.lock");
    fs::write(&lock, b"locked").unwrap();

    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("index.lock"), "{text}");
    assert!(
        text.contains(&lock.canonicalize().unwrap().display().to_string()),
        "{text}"
    );
    assert!(lock.exists());
    assert_eq!(branch(&module), before.0);
    assert_eq!(head(&module), before.1);
    assert_eq!(status(&module), before.2);
    assert_eq!(index_state(&module), before.3);
    assert_eq!(stash_entries(&module), before.4);
    fs::remove_file(lock).unwrap();
}

#[test]
fn external_git_layout_unfinished_rebase_blocks_and_force_drop_aborts() {
    let fixture = Fixture::new_submodule_layout(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "-b", "feature"]);
    fs::write(module.join("tracked.txt"), "feature\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "feature"]);
    let feature_tip = head(&module);
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), "master\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "master"]);
    let master_tip = head(&module);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["branch", "develop", &master_tip]);
    git(&module, &["checkout", "-q", "feature"]);
    assert!(!git_try(&module, &["rebase", "master"]).status.success());
    let rebase_head = head(&module);
    let git_dir = fixture.absolute_git_dir("shared/one");
    let rebase_dir = git_dir.join("rebase-merge");
    assert!(rebase_dir.is_dir() || git_dir.join("rebase-apply").is_dir());

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("rebase in progress"), "{text}");
    assert_eq!(head(&module), rebase_head);
    assert_eq!(git(&module, &["rev-parse", "feature"]), feature_tip);
    assert!(rebase_dir.is_dir() || git_dir.join("rebase-apply").is_dir());

    let output = fixture.checkout(&module, &["develop", "--force-drop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("will drop rebase"), "{text}");
    assert_eq!(branch(&module), "develop");
    assert_eq!(head(&module), master_tip);
    assert_eq!(status(&module), "");
    assert!(!git_dir.join("rebase-merge").exists());
    assert!(!git_dir.join("rebase-apply").exists());
}

#[test]
fn external_git_layout_failing_hook_reports_switched_and_restores() {
    let fixture = Fixture::new_submodule_layout(&["shared/one"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    fs::write(module.join("tracked.txt"), "dirty hook\n").unwrap();
    write_file_at(&module, "untracked.txt", "untracked hook\n");
    let before_status = status(&module);
    let before_index = index_state(&module);
    let hook = fixture
        .absolute_git_dir("shared/one")
        .join("hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\necho 'post-checkout failed loudly' >&2\nexit 7\n",
    )
    .unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();

    let output = fixture.checkout(&module, &["develop", "--safe-carry"]);
    assert_ne!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(text.contains("shared/one: switched"), "{text}");
    assert!(text.contains("hook failed"), "{text}");
    assert!(text.contains("restored; recovery copy retained"), "{text}");
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), before_status);
    assert_eq!(index_state(&module), before_index);
    assert_eq!(stash_entries(&module).len(), 1);
}

#[test]
fn external_git_layout_ignored_file_collision_blocks_and_keeps_file() {
    let fixture = Fixture::new_submodule_layout(&["shared/one"]);
    let module = fixture.module("shared/one");
    commit_gitignore_patterns(&module, &["/config/"]);
    add_branch_with_forced_files(
        &module,
        "develop",
        &[("config/private.txt", "tracked private\n")],
    );
    write_file_at(&module, "config/private.txt", "local ignored private\n");
    assert_eq!(status(&module), "");

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert!(text.contains("config/private.txt"), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(
        fs::read_to_string(module.join("config/private.txt")).unwrap(),
        "local ignored private\n"
    );
    assert!(stash_entries(&module).is_empty());
}

#[test]
fn external_git_layout_all_switches_and_updates_every_module() {
    let fixture = Fixture::new_submodule_layout(&["a/one", "b/two"]);
    let one = fixture.module("a/one");
    let two = fixture.module("b/two");
    add_branch(&one, "develop");
    add_branch(&two, "develop");

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "all"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&one), "develop");
    assert_eq!(branch(&two), "develop");
    assert_eq!(branch(&fixture.root), "master");

    let output = fixture.checkout(&fixture.root, &["master", "--repo", "all", "--no-latest"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&one), "master");
    assert_eq!(branch(&two), "master");

    let remote_one = push_remote_update(&fixture, "a/one", "remote-one", |root| {
        write_file_at(root, "remote.txt", "remote one\n");
    });
    let remote_two = push_remote_update(&fixture, "b/two", "remote-two", |root| {
        write_file_at(root, "remote.txt", "remote two\n");
    });
    write_file_at(&one, "local.txt", "local one\n");
    write_file_at(&two, "local.txt", "local two\n");

    let output = fixture.checkout(&fixture.root, &["master", "--repo", "all", "--safe-carry"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("Checkout complete for 2 repo(s) + latest sync"),
        "{text}"
    );
    for (module, remote_commit, remote_text, local_text) in [
        (&one, remote_one, "remote one\n", "local one\n"),
        (&two, remote_two, "remote two\n", "local two\n"),
    ] {
        assert_eq!(branch(module), "master");
        assert_eq!(head(module), remote_commit);
        assert_eq!(
            fs::read_to_string(module.join("remote.txt")).unwrap(),
            remote_text
        );
        assert_eq!(
            fs::read_to_string(module.join("local.txt")).unwrap(),
            local_text
        );
        assert_eq!(stash_entries(module).len(), 1);
    }
}

#[test]
fn external_git_layout_linked_worktree_owner_both_directions() {
    let fixture = Fixture::new_submodule_layout(&["shared/one", "linked/two"]);
    let main = fixture.module("shared/one");
    let linked = fixture.root.join("linked/two");
    fs::create_dir_all(linked.parent().unwrap()).unwrap();
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            linked.to_str().unwrap(),
            "master",
        ],
    );
    assert_eq!(branch(&main), "master");
    assert_eq!(branch(&linked), "feature");
    let git_dir = fixture.absolute_git_dir("shared/one");
    let main_path = main.canonicalize().unwrap();
    let linked_path = linked.canonicalize().unwrap();
    let git_dir_path = git_dir.canonicalize().unwrap();
    let listed = git(&linked, &["worktree", "list", "--porcelain"]);
    let first = listed
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("worktree "))
        .unwrap();
    assert_eq!(
        Path::new(first).canonicalize().unwrap(),
        git_dir_path,
        "linked worktree list must still name the main Git folder"
    );
    let main_before = (branch(&main), head(&main), status(&main));
    let linked_before = (branch(&linked), head(&linked), status(&linked));

    // Linked worktree asks for the branch the main folder holds.
    let output = fixture.checkout(&fixture.root, &["master", "--repo", "linked/two"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("already checked out in another worktree"),
        "{text}"
    );
    assert!(
        text.contains(&main_path.display().to_string()),
        "expected real main working folder {main_path:?} in:\n{text}"
    );
    assert!(
        !text.contains(&git_dir_path.display().to_string()),
        "must not name the Git folder {git_dir_path:?} in:\n{text}"
    );
    assert_eq!((branch(&main), head(&main), status(&main)), main_before);
    assert_eq!(
        (branch(&linked), head(&linked), status(&linked)),
        linked_before
    );

    // Main folder asks for the branch the linked worktree holds.
    let output = fixture.checkout(&fixture.root, &["feature", "--repo", "shared/one"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("already checked out in another worktree"),
        "{text}"
    );
    assert!(
        text.contains(&linked_path.display().to_string()),
        "expected linked working folder {linked_path:?} in:\n{text}"
    );
    assert!(
        !text.contains(&git_dir_path.display().to_string()),
        "must not name the Git folder {git_dir_path:?} in:\n{text}"
    );
    assert_eq!((branch(&main), head(&main), status(&main)), main_before);
    assert_eq!(
        (branch(&linked), head(&linked), status(&linked)),
        linked_before
    );

    // Staying on the branch in the linked worktree is allowed.
    let output = fixture.checkout(&fixture.root, &["feature", "--repo", "linked/two"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&linked), "feature");
    assert_eq!(linked_before.1, head(&linked));
}

#[test]
fn separate_git_dir_layout_stays_switches_and_blocks_linked_worktree() {
    let fixture = Fixture::new_separate_git_dir_layout(&["shared/one", "linked/two"]);
    let module = fixture.module("shared/one");
    add_branch(&module, "develop");
    let remote_commit = push_remote_update(&fixture, "shared/one", "remote-clone", |root| {
        write_file_at(root, "remote.txt", "remote update\n");
    });

    let output = fixture.checkout(&module, &["master"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("Checkout complete for 1 repo(s) + latest sync"),
        "{text}"
    );
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), remote_commit);
    assert_eq!(
        fs::read_to_string(module.join("remote.txt")).unwrap(),
        "remote update\n"
    );

    let output = fixture.checkout(&module, &["develop"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "develop");
    assert_eq!(status(&module), "");
    let output = fixture.checkout(&module, &["master", "--no-latest"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), remote_commit);

    let linked = fixture.root.join("linked/two");
    fs::create_dir_all(linked.parent().unwrap()).unwrap();
    git(
        &module,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            linked.to_str().unwrap(),
            "master",
        ],
    );
    assert_eq!(branch(&linked), "feature");
    let main_before = (branch(&module), head(&module), status(&module));
    let linked_before = (branch(&linked), head(&linked), status(&linked));
    let output = fixture.checkout(&fixture.root, &["master", "--repo", "linked/two"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let text = combined(&output);
    assert!(
        text.contains("already checked out in another worktree"),
        "{text}"
    );
    assert_eq!(
        (branch(&module), head(&module), status(&module)),
        main_before
    );
    assert_eq!(
        (branch(&linked), head(&linked), status(&linked)),
        linked_before
    );
}

#[test]
fn tag_and_branch_same_name_updates_and_switches_in_both_layouts() {
    for layout in [ModuleLayout::InFolder, ModuleLayout::ExternalGitDir] {
        let fixture = Fixture::with_layout(&["shared/one"], layout);
        let module = fixture.module("shared/one");
        add_branch(&module, "develop");
        git(&module, &["tag", "master"]);
        assert_eq!(
            git(&module, &["symbolic-ref", "--short", "HEAD"]),
            "heads/master",
            "layout {layout:?}: tag same as branch must make --short ambiguous"
        );

        let remote_commit = push_remote_update(&fixture, "shared/one", "remote-clone", |root| {
            write_file_at(root, "remote.txt", "remote update\n");
        });
        let output = fixture.checkout(&module, &["master"]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "layout {layout:?}: {}",
            combined(&output)
        );
        let text = combined(&output);
        assert!(
            text.contains("Checkout complete for 1 repo(s) + latest sync"),
            "layout {layout:?}:\n{text}"
        );
        assert_eq!(
            git(&module, &["symbolic-ref", "HEAD"]),
            "refs/heads/master",
            "layout {layout:?}"
        );
        assert_eq!(head(&module), remote_commit, "layout {layout:?}");
        assert_eq!(
            fs::read_to_string(module.join("remote.txt")).unwrap(),
            "remote update\n",
            "layout {layout:?}"
        );

        let output = fixture.checkout(&module, &["develop", "--no-latest"]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "layout {layout:?}: {}",
            combined(&output)
        );
        assert_eq!(
            git(&module, &["symbolic-ref", "HEAD"]),
            "refs/heads/develop",
            "layout {layout:?}"
        );
        let output = fixture.checkout(&module, &["master", "--no-latest"]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "layout {layout:?}: {}",
            combined(&output)
        );
        assert_eq!(
            git(&module, &["symbolic-ref", "HEAD"]),
            "refs/heads/master",
            "layout {layout:?}"
        );
        assert_eq!(head(&module), remote_commit, "layout {layout:?}");

        let output = fixture.checkout(&module, &["develop", "--no-latest"]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "layout {layout:?}: {}",
            combined(&output)
        );
        let hook = fixture
            .absolute_git_dir("shared/one")
            .join("hooks/post-checkout");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(
            &hook,
            "#!/bin/sh\necho 'post-checkout failed loudly' >&2\nexit 7\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&hook).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).unwrap();
        let output = fixture.checkout(&module, &["master", "--no-latest"]);
        assert_ne!(
            output.status.code(),
            Some(0),
            "layout {layout:?}: {}",
            combined(&output)
        );
        let text = combined(&output);
        assert!(
            text.contains("switched to 'master' but a hook failed"),
            "layout {layout:?}:\n{text}"
        );
        assert!(
            text.contains("shared/one: switched"),
            "layout {layout:?}:\n{text}"
        );
        assert!(
            !text.contains("shared/one: not switched"),
            "layout {layout:?}:\n{text}"
        );
        assert_eq!(
            git(&module, &["symbolic-ref", "HEAD"]),
            "refs/heads/master",
            "layout {layout:?}"
        );
    }
}
