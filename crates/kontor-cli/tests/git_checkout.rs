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

struct Fixture {
    temp: TempDir,
    config: PathBuf,
    root: PathBuf,
    origins: PathBuf,
}

impl Fixture {
    fn new(entries: &[&str]) -> Self {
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
        }
    }

    fn module(&self, path: &str) -> PathBuf {
        let module = self.root.join(path);
        let origin = self.origin(path);
        init_repo(&module, Some(&origin));
        module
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
fn safe_carry_conflict_on_restore_keeps_stash_and_prints_exact_recovery_command() {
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
    assert!(text.contains(oid), "{text}");
    let canonical = module.canonicalize().unwrap();
    let expected = format!("git -C {} stash apply --index {oid}", canonical.display());
    assert!(text.contains(&expected), "{text}");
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
        text.contains(&format!("drops merge commit {feature}")),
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
    assert!(text.contains(&format!("drops commit {dropped}")), "{text}");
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

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "-dash/repo"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&dash), "develop");

    let output = fixture.checkout(&fixture.root, &["develop", "--repo", "space dir/one"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(branch(&spaced), "develop");

    // A local branch whose name starts with '-' is valid data, not an option.
    let base = head(&spaced);
    git(&spaced, &["update-ref", "refs/heads/-weird-branch", &base]);
    let output = fixture.checkout(&spaced, &["-weird-branch"]);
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
        let mut args = vec![branch_name];
        if let Some(fallback) = fallback {
            args.push("--fallback-branch");
            args.push(fallback);
        }
        let output = fixture.checkout(&spaced, &args);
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

    // The branch-create spellings are not options here and never create a branch.
    let help = fixture
        .command(&fixture.root)
        .args(["git", "checkout", "--help"])
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(0));
    let help_text = String::from_utf8_lossy(&help.stdout);
    for forbidden in ["-b", "--from", "--from-hotpatch", "--pr", "--type"] {
        assert!(
            !help_text.lines().any(|line| {
                let option = line.trim_start();
                option == forbidden
                    || option.starts_with(&format!("{forbidden} "))
                    || option.starts_with(&format!("{forbidden}="))
                    || option.starts_with(&format!("{forbidden},"))
            }),
            "{help_text}"
        );
    }
    let branches_before = git(
        &dash,
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    );
    let output = fixture.checkout(&dash, &["-b"]);
    let _ = output;
    assert_eq!(
        git(
            &dash,
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        branches_before
    );
    let output = fixture.checkout(&dash, &["--from", "EXM-1"]);
    assert_ne!(output.status.code(), Some(0));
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
fn multi_repo_restore_failures_all_print_oid_and_exact_command() {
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
    for repo in [&one, &two] {
        assert_eq!(branch(repo), "develop");
        assert!(git(repo, &["diff", "--name-only", "--diff-filter=U"]).contains("tracked.txt"));
        let stashes = stash_entries(repo);
        assert_eq!(stashes.len(), 1, "{stashes:?}");
        let oid = &stashes[0].0;
        let canonical = repo.canonicalize().unwrap();
        let command = format!("git -C {} stash apply --index {oid}", canonical.display());
        assert!(text.contains(&command), "{text}");
        assert!(text.contains(oid), "{text}");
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
