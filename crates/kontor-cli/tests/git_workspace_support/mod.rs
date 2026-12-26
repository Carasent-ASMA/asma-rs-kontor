//! Shared real-Git fixture for workspace maintenance CLI tests.

#![allow(dead_code, unreachable_pub)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

pub fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

pub fn clean_environment(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        let bytes = name.as_bytes();
        if bytes.starts_with(b"GIT_")
            || bytes.starts_with(b"JIRA_")
            || matches!(
                name.as_ref(),
                "KONTOR_CONFIG_DIR"
                    | "KONTOR_COMPLETE"
                    | "COMPLETE"
                    | "GH_TOKEN"
                    | "GITHUB_TOKEN"
                    | "COPILOT_GITHUB_TOKEN"
                    | "KONTOR_AUTH"
            )
            || name.ends_with("_TOKEN")
            || name.ends_with("_SECRET")
            || name.ends_with("_PASSWORD")
            || name.ends_with("_API_KEY")
        {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00 +0000")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00 +0000")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
}

pub fn git_output(cwd: &Path, args: &[&str]) -> Output {
    let mut command = Command::new("git");
    clean_environment(&mut command);
    command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .expect("git runs")
}

pub fn git(cwd: &Path, args: &[&str]) -> String {
    let output = git_output(cwd, args);
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub fn git_ok(cwd: &Path, args: &[&str]) -> bool {
    git_output(cwd, args).status.success()
}

pub fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

pub fn commit_file(repo: &Path, relative: &str, text: &str, message: &str) {
    let path = repo.join(relative);
    write_file(&path, text);
    git(repo, &["add", relative]);
    git(repo, &["commit", "-qm", message]);
}

pub fn install_repo(path: &Path, bare: bool, branch: &str) {
    fs::create_dir_all(path).unwrap();
    let mut args = vec!["init", "-q", "-b", branch];
    if bare {
        args.push("--bare");
    }
    args.push(path.to_str().unwrap());
    let output = Command::new("git")
        .args(&args)
        .output()
        .expect("git init runs");
    assert!(
        output.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    if !bare {
        git(path, &["config", "user.name", "Test"]);
        git(path, &["config", "user.email", "test@example.com"]);
    }
}

pub fn make_bare_origin(path: &Path, branch: &str) -> PathBuf {
    install_repo(path, true, branch);
    path.to_path_buf()
}

pub fn add_seed_commit(repo: &Path) {
    write_file(&repo.join("tracked.txt"), "base\n");
    git(repo, &["add", "tracked.txt"]);
    git(repo, &["commit", "-qm", "base"]);
}

pub struct ModuleOrigin {
    pub path: String,
    pub origin: PathBuf,
    pub branch: String,
}

pub struct Fixture {
    pub temp: TempDir,
    pub config: PathBuf,
    pub root: PathBuf,
    pub origins: BTreeMap<String, PathBuf>,
    pub home: PathBuf,
    pub xdg: PathBuf,
}

pub const SCOPES_FILE: &str = ".scopes.json";

impl Fixture {
    pub fn new(paths: &[&str]) -> Self {
        Self::with_registry(paths, None)
    }

    pub fn with_registry(paths: &[&str], registry: Option<&str>) -> Self {
        Self::with_registry_config(paths, registry, true)
    }

    pub fn with_registry_without_setting(paths: &[&str], registry: &str) -> Self {
        Self::with_registry_config(paths, Some(registry), false)
    }

    fn with_registry_config(paths: &[&str], registry: Option<&str>, scopes_setting: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("example-work");
        let bare_root = make_bare_origin(&temp.path().join("origins/root.git"), "master");
        install_repo(&root, false, "master");
        git(
            &root,
            &["remote", "add", "origin", bare_root.to_str().unwrap()],
        );
        let mut catalog = String::from("version: 1\ndefaults:\n  branch: master\nmodules:\n");
        let mut origins = BTreeMap::new();
        let mut ignore = vec![
            "/shared/".to_owned(),
            "/_tools/".to_owned(),
            "/.worktrees/".to_owned(),
        ];
        for path in paths {
            let name = path.rsplit('/').next().unwrap();
            let origin =
                make_bare_origin(&temp.path().join(format!("origins/{name}.git")), "master");
            let seed = temp.path().join(format!("seeds/{name}"));
            install_repo(&seed, false, "master");
            add_seed_commit(&seed);
            git(
                &seed,
                &["remote", "add", "origin", origin.to_str().unwrap()],
            );
            git(&seed, &["push", "-q", "-u", "origin", "master"]);
            catalog.push_str(&format!(
                "  - path: {path}\n    url: {}\n",
                origin.display()
            ));
            let module = root.join(path);
            fs::create_dir_all(module.parent().unwrap()).unwrap();
            let output = Command::new("git")
                .args([
                    "clone",
                    "-q",
                    origin.to_str().unwrap(),
                    module.to_str().unwrap(),
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "clone failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            git(&module, &["config", "user.name", "Test"]);
            git(&module, &["config", "user.email", "test@example.com"]);
            ignore.push(format!("/{path}/"));
            origins.insert(path.to_string(), origin);
        }
        write_file(&root.join("modules.yml"), &catalog);
        write_file(&root.join(".gitignore"), &(ignore.join("\n") + "\n"));
        if let Some(registry) = registry {
            write_file(&root.join(SCOPES_FILE), registry);
        }
        git(&root, &["add", ".gitignore", "modules.yml"]);
        if registry.is_some() {
            git(&root, &["add", SCOPES_FILE]);
        }
        git(&root, &["commit", "-qm", "workspace"]);
        git(&root, &["push", "-q", "origin", "master"]);

        let config = temp.path().join("config");
        fs::create_dir_all(config.join("orchestration")).unwrap();
        let scopes_line = if registry.is_some() && scopes_setting {
            format!("  repository_scopes: {SCOPES_FILE}\n")
        } else {
            String::new()
        };
        write_file(
            &config.join("orchestration/orchestration.yml"),
            &format!(
                "schema_version: 1\nproject:\n  key: EXM\n  repository_catalog: modules.yml\n{scopes_line}  resource_roots:\n    modules: 'example-org/example-work'\n  worktree_layout: '.worktrees/<key-slug>/<module>'\n  forge:\n    base_branch: 'master'\n"
            ),
        );
        let home = temp.path().join("home");
        let xdg = temp.path().join("xdg");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&xdg).unwrap();
        Fixture {
            temp,
            config,
            root,
            origins,
            home,
            xdg,
        }
    }

    pub fn module(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    pub fn origin(&self, path: &str) -> PathBuf {
        self.origins.get(path).expect("origin").clone()
    }

    pub fn isolated(&self, command: &mut Command) {
        clean_environment(command);
        command
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.xdg)
            .env("XDG_STATE_HOME", self.temp.path().join("state"))
            .env("KONTOR_CONFIG_DIR", &self.config);
    }

    pub fn run_top(&self, args: &[&str]) -> Output {
        let mut command = Command::new(binary());
        self.isolated(&mut command);
        command
            .current_dir(&self.root)
            .arg("sync")
            .arg("--config-dir")
            .arg(&self.config)
            .arg("--project-root")
            .arg(&self.root)
            .args(args);
        command.output().expect("kontor runs")
    }

    pub fn run_top_in(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(binary());
        self.isolated(&mut command);
        command
            .current_dir(cwd)
            .arg("sync")
            .arg("--config-dir")
            .arg(&self.config)
            .arg("--project-root")
            .arg(&self.root)
            .args(args);
        command.output().expect("kontor runs")
    }

    pub fn git(&self, args: &[&str]) -> Output {
        self.git_in(&self.root, args)
    }

    pub fn git_in(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(binary());
        self.isolated(&mut command);
        command
            .current_dir(cwd)
            .arg("git")
            .args(args)
            .arg("--config-dir")
            .arg(&self.config)
            .arg("--project-root")
            .arg(&self.root);
        command.output().expect("kontor runs")
    }

    pub fn advance_origin(&self, path: &str, text: &str) -> String {
        let origin = self.origin(path);
        let scratch = self
            .temp
            .path()
            .join(format!("advance-{}", path.replace('/', "-")));
        if !scratch.exists() {
            let output = Command::new("git")
                .args([
                    "clone",
                    "-q",
                    origin.to_str().unwrap(),
                    scratch.to_str().unwrap(),
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
            git(&scratch, &["config", "user.name", "Test"]);
            git(&scratch, &["config", "user.email", "test@example.com"]);
        }
        commit_file(&scratch, "tracked.txt", text, "advance");
        git(&scratch, &["push", "-q", "origin", "master"]);
        git(&scratch, &["rev-parse", "HEAD"])
    }

    pub fn make_fake_git(&self, script_body: &str) -> PathBuf {
        let bin = self.temp.path().join("fake-bin");
        fs::create_dir_all(&bin).unwrap();
        let real = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .expect("which git");
        let real_git = String::from_utf8_lossy(&real.stdout).trim().to_owned();
        let script = script_body.replace("@REAL_GIT@", &real_git);
        let path = bin.join("git");
        fs::write(&path, script).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
        bin
    }

    pub fn with_path(&self, command: &mut Command, bin: &Path) {
        let current = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![bin.to_path_buf()];
        paths.extend(std::env::split_paths(&current));
        command.env("PATH", std::env::join_paths(paths).unwrap());
    }
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn combined(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}
