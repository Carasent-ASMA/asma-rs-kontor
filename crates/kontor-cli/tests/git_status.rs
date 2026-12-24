//! `kontor git status` parity, refusals and exit codes on real small Git workspaces.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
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

fn git(cwd: &Path, args: &[&str]) -> String {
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
    let output = command.output().expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn init_repo(path: &Path, origin: Option<&Path>) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q", "-b", "master"]);
    git(path, &["config", "user.name", "Test"]);
    git(path, &["config", "user.email", "test@example.com"]);
    fs::write(path.join("tracked.txt"), "base\n").unwrap();
    git(path, &["add", "tracked.txt"]);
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

struct Config {
    repository_catalog: Option<String>,
    modules_root: Option<String>,
    worktree_layout: Option<String>,
}

impl Config {
    fn valid() -> Self {
        Self {
            repository_catalog: Some("modules.yml".to_owned()),
            modules_root: Some("example-org/example-root".to_owned()),
            worktree_layout: Some(".worktrees/<key-slug>/<module>".to_owned()),
        }
    }
}

fn write_config(folder: &Path, config: &Config) {
    fs::create_dir_all(folder.join("orchestration")).unwrap();
    let mut text = String::from("schema_version: 1\nproject:\n  key: EXM\n");
    if let Some(catalog) = &config.repository_catalog {
        text.push_str(&format!("  repository_catalog: '{catalog}'\n"));
    }
    if let Some(modules) = &config.modules_root {
        text.push_str(&format!("  resource_roots:\n    modules: '{modules}'\n"));
    }
    if let Some(layout) = &config.worktree_layout {
        text.push_str(&format!("  worktree_layout: '{layout}'\n"));
    }
    fs::write(folder.join("orchestration/orchestration.yml"), text).unwrap();
}

struct Fixture {
    temp: TempDir,
    config: PathBuf,
    root: PathBuf,
    origins: PathBuf,
}

fn fixture(entries: &[&str]) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("example-work");
    let origins = temp.path().join("origins");
    init_repo(&root, Some(&temp.path().join("root-origin.git")));
    fs::create_dir_all(root.join("_tools/tool")).unwrap();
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
    write_config(&config, &Config::valid());
    Fixture {
        temp,
        config,
        root,
        origins,
    }
}

impl Fixture {
    fn module(&self, path: &str) -> PathBuf {
        let module = self.root.join(path);
        let origin = self.origins.join(format!("{}.git", path.replace('/', "-")));
        init_repo(&module, Some(&origin));
        module
    }

    fn command(&self, cwd: &Path) -> Command {
        let mut command = Command::new(binary());
        clean_environment(&mut command);
        command.current_dir(cwd);
        command
    }

    fn status_with_config(&self, cwd: &Path, arguments: &[&str]) -> Output {
        let mut command = self.command(cwd);
        command
            .arg("git")
            .arg("status")
            .arg("--config-dir")
            .arg(&self.config)
            .args(arguments);
        command.output().unwrap()
    }
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout is JSON: {error}: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn module<'a>(value: &'a Value, path: &str) -> &'a Value {
    value["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|module| module["path"].as_str() == Some(path))
        .unwrap_or_else(|| panic!("missing module {path}: {value}"))
}

#[test]
fn clean_workspace_has_exact_tree_json_and_exit_zero() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");

    let tree = fixture.status_with_config(&fixture.root, &[]);
    assert_eq!(tree.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(tree.stdout).unwrap(),
        "example-work  master\n"
    );

    let all = fixture.status_with_config(&fixture.root, &["--all"]);
    assert_eq!(all.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(all.stdout).unwrap(),
        "example-work  master\n├── root/\n│   └── example-root  master  clean\n└── shared/\n    └── one  master  clean\n"
    );

    let output = fixture.status_with_config(&fixture.root, &["--json", "--all"]);
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout.clone()).unwrap();
    assert!(text.starts_with("{\"modules\": ["));
    assert!(text.ends_with("], \"schemaVersion\": 1}\n"));
    let payload = json(&output);
    let modules = payload["modules"].as_array().unwrap();
    assert_eq!(modules.len(), 2);
    assert_eq!(modules[0]["path"], "shared/one");
    assert_eq!(modules[1]["path"], ".");
    for item in modules {
        assert_eq!(item["branch"], "master");
        assert_eq!(item["dirty"], false);
        assert_eq!(item["missing"], false);
        assert_eq!(item["ahead"], 0);
        assert_eq!(item["behind"], 0);
        assert_eq!(item["unpushed"], 0);
        assert_eq!(item["dangling"], 0);
        assert_eq!(item["counts"]["M"], 0);
        assert_eq!(item["counts"]["?"], 0);
        assert_eq!(item["counts"]["D"], 0);
        assert_eq!(item["files"].as_array().unwrap().len(), 0);
    }
}

#[test]
fn modified_untracked_and_deleted_files_are_counted_and_exit_one() {
    let fixture = fixture(&["shared/one"]);
    let module_path = fixture.module("shared/one");
    fs::write(module_path.join("tracked.txt"), "changed\n").unwrap();
    fs::write(module_path.join("new file.txt"), "new\n").unwrap();
    fs::write(module_path.join("deleted.txt"), "delete\n").unwrap();
    git(&module_path, &["add", "deleted.txt"]);
    git(&module_path, &["commit", "-qm", "add deleted"]);
    git(&module_path, &["push", "-q", "origin", "master"]);
    fs::remove_file(module_path.join("deleted.txt")).unwrap();

    let output = fixture.status_with_config(&fixture.root, &["--json", "--all"]);
    assert_eq!(output.status.code(), Some(0));
    let payload = json(&output);
    let one = module(&payload, "shared/one");
    assert_eq!(one["dirty"], true);
    assert_eq!(one["counts"]["M"], 1);
    assert_eq!(one["counts"]["?"], 1);
    assert_eq!(one["counts"]["D"], 1);
    let files: Vec<_> = one["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(files.contains(&" M tracked.txt"));
    assert!(files.contains(&"?? \"new file.txt\""));
    assert!(files.contains(&" D deleted.txt"));

    let tree = fixture.status_with_config(&fixture.root, &[]);
    assert_eq!(tree.status.code(), Some(1));
    let text = String::from_utf8(tree.stdout).unwrap();
    assert!(text.contains("one  master  M1 ?1 D1"), "{text}");
    assert!(text.contains("?? \"new file.txt\""), "{text}");
}

#[test]
fn more_than_twenty_files_follow_full_while_json_keeps_every_file() {
    let fixture = fixture(&["shared/one"]);
    let module_path = fixture.module("shared/one");
    for index in 0..22 {
        fs::write(module_path.join(format!("file-{index:02}.txt")), "x\n").unwrap();
    }
    let default = fixture.status_with_config(&fixture.root, &[]);
    assert_eq!(default.status.code(), Some(1));
    let default_lines = String::from_utf8(default.stdout).unwrap();
    assert_eq!(
        default_lines
            .lines()
            .filter(|line| line.contains("?? file-"))
            .count(),
        20
    );
    let full = fixture.status_with_config(&fixture.root, &["--full"]);
    assert_eq!(full.status.code(), Some(1));
    let full_lines = String::from_utf8(full.stdout).unwrap();
    assert_eq!(
        full_lines
            .lines()
            .filter(|line| line.contains("?? file-"))
            .count(),
        22
    );
    let output = fixture.status_with_config(&fixture.root, &["--json"]);
    assert_eq!(output.status.code(), Some(0));
    let payload = json(&output);
    assert_eq!(
        module(&payload, "shared/one")["files"]
            .as_array()
            .unwrap()
            .len(),
        22
    );
}

#[test]
fn ahead_and_behind_are_parsed_from_the_branch_header() {
    let fixture = fixture(&["shared/one"]);
    let module_path = fixture.module("shared/one");

    let behind_clone = fixture.temp.path().join("behind-clone");
    git(
        fixture.temp.path(),
        &[
            "clone",
            "-q",
            fixture.origins.join("shared-one.git").to_str().unwrap(),
            behind_clone.to_str().unwrap(),
        ],
    );
    git(&behind_clone, &["config", "user.name", "Test"]);
    git(&behind_clone, &["config", "user.email", "test@example.com"]);
    fs::write(behind_clone.join("remote.txt"), "remote\n").unwrap();
    git(&behind_clone, &["add", "remote.txt"]);
    git(&behind_clone, &["commit", "-qm", "remote ahead"]);
    git(&behind_clone, &["push", "-q", "origin", "master"]);
    git(&module_path, &["fetch", "-q", "origin"]);

    // A clean local branch behind its remote is reported but is not actionable.
    let behind_output = fixture.status_with_config(&fixture.root, &["--json", "--all"]);
    assert_eq!(behind_output.status.code(), Some(0));
    let behind_payload = json(&behind_output);
    let behind = module(&behind_payload, "shared/one");
    assert_eq!(behind["ahead"], 0);
    assert_eq!(behind["behind"], 1);
    assert_eq!(behind["dirty"], false);
    assert_eq!(behind["unpushed"], 0);
    let behind_tree = fixture.status_with_config(&fixture.root, &["--all"]);
    assert_eq!(behind_tree.status.code(), Some(0));
    assert!(
        String::from_utf8(behind_tree.stdout)
            .unwrap()
            .contains("one  master  ↓1")
    );

    // A local commit is both ahead and unpublished.
    fs::write(module_path.join("local.txt"), "local\n").unwrap();
    git(&module_path, &["add", "local.txt"]);
    git(&module_path, &["commit", "-qm", "local ahead"]);
    let output = fixture.status_with_config(&fixture.root, &["--json", "--all"]);
    assert_eq!(output.status.code(), Some(0));
    let payload = json(&output);
    let ahead = module(&payload, "shared/one");
    assert_eq!(ahead["ahead"], 1);
    assert_eq!(ahead["behind"], 1);
    assert_eq!(ahead["unpushed"], 1);
    let tree = fixture.status_with_config(&fixture.root, &[]);
    assert_eq!(tree.status.code(), Some(1));
    let text = String::from_utf8(tree.stdout).unwrap();
    assert!(text.contains("one  master  ↑1 ↓1 ↑1 unpushed"), "{text}");
}

#[test]
fn missing_detached_and_branch_without_upstream_are_reported() {
    let missing_fixture = fixture(&["shared/one", "shared/gone"]);
    missing_fixture.module("shared/one");

    let missing = missing_fixture.status_with_config(&missing_fixture.root, &["--json", "--all"]);
    assert_eq!(missing.status.code(), Some(0));
    let payload = json(&missing);
    let gone = module(&payload, "shared/gone");
    assert_eq!(gone["missing"], true);
    assert_eq!(gone["dirty"], true);
    assert_eq!(gone["branch"], "HEAD");
    let missing_tree = missing_fixture.status_with_config(&missing_fixture.root, &["--all"]);
    assert_eq!(missing_tree.status.code(), Some(1));
    let text = String::from_utf8(missing_tree.stdout).unwrap();
    assert!(text.contains("gone  missing"), "{text}");

    let detached_fixture = fixture(&["shared/one"]);
    let module_path = detached_fixture.module("shared/one");
    git(&module_path, &["checkout", "-q", "--detach", "HEAD"]);
    let detached = detached_fixture.status_with_config(&detached_fixture.root, &["--json"]);
    assert_eq!(detached.status.code(), Some(0));
    let payload = json(&detached);
    let one = module(&payload, "shared/one");
    assert_eq!(one["branch"], "HEAD");
    assert_eq!(one["dirty"], false);
    let detached_tree = detached_fixture.status_with_config(&detached_fixture.root, &["--all"]);
    assert_eq!(detached_tree.status.code(), Some(0));
    assert!(
        String::from_utf8(detached_tree.stdout)
            .unwrap()
            .contains("one  HEAD  clean")
    );

    let no_upstream_fixture = fixture(&["shared/one"]);
    let module_path = no_upstream_fixture.module("shared/one");
    git(&module_path, &["checkout", "-q", "-b", "feature/local"]);
    let no_upstream =
        no_upstream_fixture.status_with_config(&no_upstream_fixture.root, &["--json"]);
    assert_eq!(no_upstream.status.code(), Some(0));
    let payload = json(&no_upstream);
    let one = module(&payload, "shared/one");
    assert_eq!(one["branch"], "feature/local");
    assert_eq!(one["dirty"], false);
    assert_eq!(one["unpushed"], 0);
    let no_upstream_tree =
        no_upstream_fixture.status_with_config(&no_upstream_fixture.root, &["--all"]);
    assert_eq!(no_upstream_tree.status.code(), Some(0));
    assert!(
        String::from_utf8(no_upstream_tree.stdout)
            .unwrap()
            .contains("one  feature/local  clean")
    );
}

#[test]
fn unpushed_other_branch_and_deep_dangling_need_attention() {
    let fixture = fixture(&["shared/one"]);
    let module_path = fixture.module("shared/one");
    git(&module_path, &["switch", "-q", "-c", "other"]);
    fs::write(module_path.join("other.txt"), "other\n").unwrap();
    git(&module_path, &["add", "other.txt"]);
    git(&module_path, &["commit", "-qm", "other unpushed"]);
    git(&module_path, &["switch", "-q", "master"]);

    let output = fixture.status_with_config(&fixture.root, &["--json", "--all"]);
    assert_eq!(output.status.code(), Some(0));
    let payload = json(&output);
    let one = module(&payload, "shared/one");
    assert_eq!(one["dirty"], false);
    assert_eq!(one["unpushed"], 1);
    assert_eq!(one["dangling"], 0);
    let tree = fixture.status_with_config(&fixture.root, &[]);
    assert_eq!(tree.status.code(), Some(1));
    assert!(
        String::from_utf8(tree.stdout)
            .unwrap()
            .contains("one  master  ↑1 unpushed")
    );

    fs::write(module_path.join("dangling.txt"), "dangling\n").unwrap();
    git(&module_path, &["add", "dangling.txt"]);
    git(&module_path, &["commit", "-qm", "dangling"]);
    git(&module_path, &["reset", "-q", "--hard", "HEAD~1"]);

    let without_deep = fixture.status_with_config(&fixture.root, &["--json", "--all"]);
    assert_eq!(without_deep.status.code(), Some(0));
    let payload = json(&without_deep);
    assert_eq!(module(&payload, "shared/one")["dangling"], 0);
    let with_deep = fixture.status_with_config(&fixture.root, &["--json", "--all", "--deep"]);
    assert_eq!(with_deep.status.code(), Some(0));
    let payload = json(&with_deep);
    let one = module(&payload, "shared/one");
    assert_eq!(one["dangling"], 1);
    assert_eq!(one["unpushed"], 1);
    let deep_tree = fixture.status_with_config(&fixture.root, &["--deep"]);
    assert_eq!(deep_tree.status.code(), Some(1));
    let text = String::from_utf8(deep_tree.stdout).unwrap();
    assert!(text.contains("⚠1 dangling"), "{text}");
}

#[test]
fn linked_worktree_is_inferred_from_cwd_and_scoped_to_the_worktree() {
    let fixture = fixture(&["shared/one"]);
    let module_path = fixture.module("shared/one");
    let worktree = fixture.root.join(".worktrees/exm-55/one");
    fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    git(
        &module_path,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "chore/EXM-55-worktree",
            worktree.to_str().unwrap(),
        ],
    );

    let clean = fixture.status_with_config(&worktree, &["--json"]);
    assert_eq!(clean.status.code(), Some(0));
    let payload = json(&clean);
    let modules = payload["modules"].as_array().unwrap();
    assert_eq!(modules.len(), 1);
    assert_eq!(modules[0]["path"], ".worktrees/exm-55/one");
    assert_eq!(modules[0]["branch"], "chore/EXM-55-worktree");
    assert_eq!(modules[0]["dirty"], false);
    assert_eq!(modules[0]["unpushed"], 0);

    let nested = worktree.join("nested/dir");
    fs::create_dir_all(&nested).unwrap();
    let tree = fixture.status_with_config(&nested, &["--all"]);
    assert_eq!(tree.status.code(), Some(0));
    assert!(
        String::from_utf8(tree.stdout)
            .unwrap()
            .contains("one  chore/EXM-55-worktree  clean")
    );

    // An unpublished commit on a sibling branch does not dirty this worktree.
    git(&module_path, &["switch", "-q", "-c", "feat/sibling"]);
    fs::write(module_path.join("sibling.txt"), "sibling\n").unwrap();
    git(&module_path, &["add", "sibling.txt"]);
    git(&module_path, &["commit", "-qm", "sibling unpushed"]);
    let sibling = fixture.status_with_config(&worktree, &["--json"]);
    assert_eq!(sibling.status.code(), Some(0));
    let payload = json(&sibling);
    let worktree_status = module(&payload, ".worktrees/exm-55/one");
    assert_eq!(worktree_status["dirty"], false);
    assert_eq!(worktree_status["unpushed"], 0);
    assert_eq!(worktree_status["dangling"], 0);

    fs::write(worktree.join("di rty.txt"), "dirty\n").unwrap();
    let dirty = fixture.status_with_config(&worktree, &["--json"]);
    assert_eq!(dirty.status.code(), Some(0));
    let payload = json(&dirty);
    let worktree_status = module(&payload, ".worktrees/exm-55/one");
    assert_eq!(worktree_status["dirty"], true);
    assert_eq!(worktree_status["counts"]["?"], 1);
    assert_eq!(worktree_status["files"][0], "?? \"di rty.txt\"");
    let dirty_tree = fixture.status_with_config(&worktree, &[]);
    assert_eq!(dirty_tree.status.code(), Some(1));
    let text = String::from_utf8(dirty_tree.stdout).unwrap();
    assert!(text.contains("one  chore/EXM-55-worktree  ?1"), "{text}");

    let by_repo = fixture.status_with_config(
        &fixture.root,
        &["--repo", ".worktrees/exm-55/one", "--json"],
    );
    assert_eq!(by_repo.status.code(), Some(0));
    assert_eq!(
        json(&by_repo)["modules"][0]["path"],
        ".worktrees/exm-55/one"
    );
}

#[test]
fn file_name_with_spaces_is_plain_text_and_json() {
    let fixture = fixture(&["shared/one"]);
    let module_path = fixture.module("shared/one");
    fs::write(module_path.join("notes with spaces.txt"), "x\n").unwrap();

    let output = fixture.status_with_config(&fixture.root, &["--json"]);
    assert_eq!(output.status.code(), Some(0));
    let payload = json(&output);
    assert_eq!(
        module(&payload, "shared/one")["files"][0],
        "?? \"notes with spaces.txt\""
    );
    let tree = fixture.status_with_config(&fixture.root, &[]);
    assert_eq!(tree.status.code(), Some(1));
    let text = String::from_utf8(tree.stdout).unwrap();
    assert!(text.contains("?? \"notes with spaces.txt\""), "{text}");
    assert!(text.contains("?1"), "{text}");
}

#[test]
fn unknown_scope_exits_one_without_json_even_with_json_flag() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    for arguments in [vec!["--repo", "nope"], vec!["--repo", "nope", "--json"]] {
        let output = fixture.status_with_config(&fixture.root, &arguments);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Scope not found: nope"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn broken_catalog_is_refused_by_name_and_exit_two() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    fs::write(fixture.root.join("modules.yml"), "version: [broken\n").unwrap();
    let output = fixture.status_with_config(&fixture.root, &["--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Invalid YAML in"), "{stderr}");
    assert!(stderr.contains("modules.yml"), "{stderr}");

    fs::remove_file(fixture.root.join("modules.yml")).unwrap();
    let missing = fixture.status_with_config(
        &fixture.root,
        &["--project-root", fixture.root.to_str().unwrap(), "--json"],
    );
    assert_eq!(missing.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("Catalog file not found"), "{stderr}");

    fs::write(
        fixture.root.join("modules.yml"),
        "version: 2\nmodules: []\n",
    )
    .unwrap();
    let version = fixture.status_with_config(&fixture.root, &["--json"]);
    assert_eq!(version.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&version.stderr).contains("expected version: 1"),
        "{}",
        String::from_utf8_lossy(&version.stderr)
    );

    fs::write(
        fixture.root.join("modules.yml"),
        "version: 1\nmodules:\n  - path: shared/one\n    url: git@example.invalid:example/one.git\n  - path: shared/one\n    url: git@example.invalid:example/other.git\n",
    )
    .unwrap();
    let duplicate = fixture.status_with_config(&fixture.root, &["--json"]);
    assert_eq!(duplicate.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&duplicate.stderr).contains("duplicate module path: shared/one"),
        "{}",
        String::from_utf8_lossy(&duplicate.stderr)
    );

    fs::write(
        fixture.root.join("modules.yml"),
        "version: 1\nmodules:\n  - path: shared/one\n    url: git@example.invalid:example/one.git\n    branch: bad..branch\n",
    )
    .unwrap();
    let branch = fixture.status_with_config(&fixture.root, &["--json"]);
    assert_eq!(branch.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&branch.stderr)
            .contains("module 1.branch must be a valid Git branch name"),
        "{}",
        String::from_utf8_lossy(&branch.stderr)
    );
}

#[test]
fn missing_and_invalid_project_values_are_refused_by_key_name() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    let config_root = fixture.temp.path();
    let cases: Vec<(Config, &str)> = vec![
        (
            Config {
                repository_catalog: None,
                ..Config::valid()
            },
            "project.repository_catalog",
        ),
        (
            Config {
                modules_root: None,
                ..Config::valid()
            },
            "project.resource_roots.modules",
        ),
        (
            Config {
                worktree_layout: None,
                ..Config::valid()
            },
            "project.worktree_layout",
        ),
        (
            Config {
                repository_catalog: Some("../modules.yml".to_owned()),
                ..Config::valid()
            },
            "project.repository_catalog",
        ),
    ];
    for (index, (config, key)) in cases.iter().enumerate() {
        let folder = config_root.join(format!("bad-config-{index}"));
        write_config(&folder, config);
        let mut command = fixture.command(&fixture.root);
        command
            .arg("git")
            .arg("status")
            .arg("--json")
            .arg("--config-dir")
            .arg(&folder);
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{key}");
        assert!(output.stdout.is_empty(), "{key}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(key), "{key}: {stderr}");
    }
}

#[test]
fn config_selection_prefers_flag_and_reads_the_environment() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    let bad = fixture.temp.path().join("bad-config");
    write_config(
        &bad,
        &Config {
            repository_catalog: None,
            ..Config::valid()
        },
    );

    let mut environment = fixture.command(&fixture.root);
    environment
        .env("KONTOR_CONFIG_DIR", &fixture.config)
        .args(["git", "status", "--json", "--all"]);
    let output = environment.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json(&output)["modules"].as_array().unwrap().len(), 2);

    let mut flag_wins = fixture.command(&fixture.root);
    flag_wins
        .env("KONTOR_CONFIG_DIR", &bad)
        .args(["git", "status", "--json", "--all", "--config-dir"])
        .arg(&fixture.config);
    let output = flag_wins.output().unwrap();
    assert_eq!(output.status.code(), Some(0));

    let mut invalid_flag_wins = fixture.command(&fixture.root);
    invalid_flag_wins
        .env("KONTOR_CONFIG_DIR", &fixture.config)
        .args(["git", "status", "--json", "--config-dir"])
        .arg(&bad);
    let output = invalid_flag_wins.output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("project.repository_catalog"));

    let output = fixture
        .command(&fixture.root)
        .args(["git", "status", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn repo_path_name_domain_root_and_project_root_select_the_same_scope() {
    let fixture = fixture(&["shared/one", "apps/two"]);
    fixture.module("shared/one");
    fixture.module("apps/two");

    let mut by_repo_before = fixture.command(&fixture.root);
    let output_before = by_repo_before
        .args(["git", "--repo", "one", "status", "--json", "--config-dir"])
        .arg(&fixture.config)
        .output()
        .unwrap();
    assert_eq!(output_before.status.code(), Some(0));
    let payload_before = json(&output_before);
    assert_eq!(payload_before["modules"].as_array().unwrap().len(), 1);
    assert_eq!(payload_before["modules"][0]["path"], "shared/one");

    let output_after = fixture.status_with_config(&fixture.root, &["--repo", "one", "--json"]);
    assert_eq!(output_after.stdout, output_before.stdout);

    let by_path = fixture.status_with_config(&fixture.root, &["--repo", "shared/one", "--json"]);
    assert_eq!(json(&by_path)["modules"][0]["path"], "shared/one");
    let by_domain = fixture.status_with_config(&fixture.root, &["--repo", "shared", "--json"]);
    assert_eq!(json(&by_domain)["modules"].as_array().unwrap().len(), 1);
    assert_eq!(json(&by_domain)["modules"][0]["path"], "shared/one");

    for root_scope in ["example-root", "root", "."] {
        let whole = fixture.status_with_config(&fixture.root, &["--repo", root_scope, "--json"]);
        assert_eq!(whole.status.code(), Some(0));
        let payload = json(&whole);
        let modules = payload["modules"].as_array().unwrap();
        assert_eq!(modules.len(), 3, "{root_scope}");
        assert_eq!(modules.last().unwrap()["path"], ".");
    }

    // Without --repo, a module folder selects that module, a subfolder still
    // selects it, and the workspace root selects the whole workspace.
    let nested = fixture.root.join("shared/one/deep/dir");
    fs::create_dir_all(&nested).unwrap();
    let inferred = fixture.status_with_config(&nested, &["--json"]);
    assert_eq!(inferred.status.code(), Some(0));
    assert_eq!(json(&inferred)["modules"].as_array().unwrap().len(), 1);
    assert_eq!(json(&inferred)["modules"][0]["path"], "shared/one");
    let whole = fixture.status_with_config(&fixture.root, &["--json"]);
    assert_eq!(json(&whole)["modules"].as_array().unwrap().len(), 3);

    // --project-root works from outside the workspace and without a catalog in
    // the current folder; without it the same folder is refused.
    let outside = fixture.temp.path();
    let outside_refused = fixture
        .command(outside)
        .args(["git", "status", "--json", "--config-dir"])
        .arg(&fixture.config)
        .output()
        .unwrap();
    assert_eq!(outside_refused.status.code(), Some(2));
    let mut with_root = fixture.command(outside);
    with_root
        .args(["git", "status", "--project-root"])
        .arg(&fixture.root)
        .args(["--repo", "one", "--json", "--config-dir"])
        .arg(&fixture.config);
    let output = with_root.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json(&output)["modules"][0]["path"], "shared/one");
}

#[test]
fn dirty_root_uses_configured_alias_and_ignores_untracked_module_checkouts() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    fs::write(fixture.root.join("root-note.txt"), "note\n").unwrap();
    let output = fixture.status_with_config(&fixture.root, &["--json", "--all"]);
    assert_eq!(output.status.code(), Some(0));
    let payload = json(&output);
    let root = module(&payload, ".");
    assert_eq!(root["dirty"], true);
    assert_eq!(root["counts"]["?"], 1);
    assert_eq!(root["files"][0], "?? root-note.txt");
    assert_eq!(module(&payload, "shared/one")["dirty"], false);

    let tree = fixture.status_with_config(&fixture.root, &[]);
    assert_eq!(tree.status.code(), Some(1));
    let text = String::from_utf8(tree.stdout).unwrap();
    assert!(text.contains("example-root  master  ?1"), "{text}");
    assert!(text.contains("?? root-note.txt"), "{text}");
}

#[test]
fn watch_with_json_and_unknown_usage_are_exit_two() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    let output = fixture.status_with_config(&fixture.root, &["--watch", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--watch and --json cannot be combined")
    );

    let unknown = fixture
        .command(&fixture.root)
        .args(["git", "nope"])
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(2));
}

#[test]
fn legacy_registry_aliases_and_domains_are_omitted_from_scope_resolution() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    fs::write(
        fixture.root.join(".asma.json"),
        "{\"aliases\": {\"legacy\": \"shared/one\"}, \"domains\": {\"custom\": {\"sharedDeps\": [\"shared/one\"]}}}\n",
    )
    .unwrap();
    git(&fixture.root, &["add", ".asma.json"]);
    git(&fixture.root, &["commit", "-qm", "registry aliases"]);
    git(&fixture.root, &["push", "-q", "origin", "master"]);

    for unknown in ["legacy", "custom"] {
        let output = fixture.status_with_config(&fixture.root, &["--repo", unknown, "--json"]);
        assert_eq!(output.status.code(), Some(1), "{unknown}");
        assert!(output.stdout.is_empty(), "{unknown}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains(&format!("Scope not found: {unknown}")),
            "{unknown}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let direct = fixture.status_with_config(&fixture.root, &["--repo", "shared", "--json"]);
    assert_eq!(direct.status.code(), Some(0));
    assert_eq!(json(&direct)["modules"].as_array().unwrap().len(), 1);
    let path = fixture.status_with_config(&fixture.root, &["--repo", "shared/one", "--json"]);
    assert_eq!(path.status.code(), Some(0));
    assert_eq!(json(&path)["modules"][0]["path"], "shared/one");
}

#[test]
fn worktree_below_configured_managed_root_is_accepted() {
    let fixture = fixture(&["shared/one"]);
    let custom_config = fixture.temp.path().join("custom-config");
    write_config(
        &custom_config,
        &Config {
            worktree_layout: Some("trees/<key-slug>/<module>".to_owned()),
            ..Config::valid()
        },
    );
    let module_path = fixture.module("shared/one");
    let worktree = fixture.root.join("trees/exm-7/one");
    fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    git(
        &module_path,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "chore/EXM-7-tree",
            worktree.to_str().unwrap(),
        ],
    );

    let mut command = fixture.command(&fixture.root);
    command
        .args([
            "git",
            "--repo",
            "trees/exm-7/one",
            "status",
            "--json",
            "--config-dir",
        ])
        .arg(&custom_config);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let payload = json(&output);
    assert_eq!(payload["modules"].as_array().unwrap().len(), 1);
    assert_eq!(payload["modules"][0]["path"], "trees/exm-7/one");
    assert_eq!(payload["modules"][0]["branch"], "chore/EXM-7-tree");

    fs::create_dir_all(worktree.join("sub/dir")).unwrap();
    let mut nested = fixture.command(&worktree.join("sub/dir"));
    nested
        .args(["git", "status", "--json", "--config-dir"])
        .arg(&custom_config);
    let inferred = nested.output().unwrap();
    assert_eq!(inferred.status.code(), Some(0));
    assert_eq!(json(&inferred)["modules"][0]["path"], "trees/exm-7/one");

    let outside = fixture.root.join(".worktrees/exm-7/one");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    git(
        &module_path,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "chore/EXM-7-outside",
            outside.to_str().unwrap(),
        ],
    );
    let mut refused = fixture.command(&fixture.root);
    refused
        .args([
            "git",
            "--repo",
            ".worktrees/exm-7/one",
            "status",
            "--json",
            "--config-dir",
        ])
        .arg(&custom_config);
    let output = refused.output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Scope not found: .worktrees/exm-7/one"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn git_status_refuses_daemon_url_without_contacting_anything() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    let mut command = fixture.command(&fixture.root);
    command
        .args([
            "git",
            "status",
            "--base-url",
            "http://127.0.0.1:1",
            "--config-dir",
        ])
        .arg(&fixture.config);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("local command calls no daemon"));
}

#[test]
fn explicit_git_group_is_listed_once_with_status_options() {
    let fixture = fixture(&["shared/one"]);
    fixture.module("shared/one");
    let help = fixture
        .command(&fixture.root)
        .args(["git", "status", "--help"])
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(0));
    let text = String::from_utf8(help.stdout).unwrap();
    for flag in [
        "--repo",
        "--full",
        "--all",
        "--json",
        "--deep",
        "--watch",
        "--config-dir",
        "--project-root",
    ] {
        assert!(text.contains(flag), "missing {flag}: {text}");
    }
}
