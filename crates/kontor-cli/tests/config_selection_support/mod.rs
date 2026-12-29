#![allow(dead_code, unreachable_pub)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

pub fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

pub struct Ctx {
    pub temp: TempDir,
    pub base: PathBuf,
    pub state: PathBuf,
    pub home: PathBuf,
    pub xdg: PathBuf,
}

impl Ctx {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        let home = base.join("home");
        let xdg = home.join("xdg");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&xdg).unwrap();
        Self {
            temp,
            base,
            state,
            home,
            xdg,
        }
    }

    pub fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(binary());
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(key);
            }
        }
        command
            .env_remove("KONTOR_CONFIG_DIR")
            .env_remove("KONTOR_COMPLETE")
            .env_remove("COMPLETE")
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.xdg)
            .env("XDG_STATE_HOME", &self.state)
            .current_dir(cwd)
            .args(args);
        command
    }

    pub fn run(&self, cwd: &Path, args: &[&str]) -> Output {
        self.command(cwd, args).output().unwrap()
    }

    pub fn register(&self, _label: &str, folder: &Path) -> PathBuf {
        let identity = kontor_config::verify_project(folder).unwrap().identity;
        let dir = self.state.join("kontor/projects").join(&identity);
        fs::create_dir_all(&dir).unwrap();
        let record = dir.join("source.json");
        let document = serde_json::json!({
            "schema_version": 1,
            "config_dir": folder.canonicalize().unwrap().to_str().unwrap(),
            "project": identity,
            "source": "local",
        });
        fs::write(&record, serde_json::to_string(&document).unwrap()).unwrap();
        set_mode(&record, 0o600);
        record
    }
}

pub fn set_mode(path: &Path, mode: u32) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions).unwrap();
}

pub fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} in {}: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub fn init_repo(path: &Path, ignore: Option<&str>) -> String {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q", "-b", "master"]);
    git(path, &["config", "user.name", "Test"]);
    git(path, &["config", "user.email", "test@example.com"]);
    if let Some(body) = ignore {
        fs::write(path.join(".gitignore"), body).unwrap();
        git(path, &["add", ".gitignore"]);
    }
    fs::write(path.join("tracked.txt"), "base\n").unwrap();
    git(path, &["add", "tracked.txt"]);
    git(path, &["commit", "-qm", "base"]);
    git_stdout(path, &["rev-parse", "HEAD"])
}

pub fn git_stdout(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub fn write_workspace_config(folder: &Path, alias: Option<&str>) {
    write_workspace_config_with_catalog(folder, alias, "modules.yml");
}

pub fn write_workspace_config_with_catalog(folder: &Path, alias: Option<&str>, catalog: &str) {
    fs::create_dir_all(folder.join("orchestration")).unwrap();
    let cli = alias.map_or_else(String::new, |name| {
        format!("  cli:\n    command: example\n    verbs: [git]\n    alias: {name}\n")
    });
    let workspace_name = folder
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or("example-root");
    fs::write(
        folder.join("orchestration/orchestration.yml"),
        format!(
            "schema_version: 1\nproject:\n  key: EXM\n  repository_catalog: {catalog}\n  resource_roots:\n    modules: 'example-org/{workspace_name}'\n  worktree_layout: '.worktrees/<key-slug>/<module>'\n  tracker:\n    kind: jira\n    project_key: EXM\n  branch:\n    types: [feat, fix, docs, chore, refactor, test, perf, build, ci, releases]\n    pattern: '^(feat|fix|docs|chore|refactor|test|perf|build|ci|releases)/EXM-<number>-<slug>$'\n    commit_pattern: '^EXM-<number> <summary>$'\n  forge:\n    base_branch: 'master'\n{cli}"
        ),
    )
    .unwrap();
}

/// Create one workspace root with its config folder inside and one module repo.
pub fn workspace(
    ctx: &Ctx,
    name: &str,
    module: &str,
    alias: Option<&str>,
) -> (PathBuf, PathBuf, PathBuf) {
    let ws = ctx.base.join(name);
    fs::create_dir_all(&ws).unwrap();
    init_repo(&ws, Some("/config/\n"));
    fs::write(
        ws.join("modules.yml"),
        format!(
            "version: 1\ndefaults:\n  branch: master\nmodules:\n  - path: {module}\n    url: git@example.invalid:example/{}.git\n",
            module.rsplit('/').next().unwrap()
        ),
    )
    .unwrap();
    git(&ws, &["add", "modules.yml"]);
    git(&ws, &["commit", "-qm", "catalog"]);
    let config = ws.join("config");
    write_workspace_config(&config, alias);
    let module_path = ws.join(module);
    init_repo(&module_path, None);
    git(&module_path, &["checkout", "-qb", "feat/EXM-1-test"]);
    (ws, config, module_path)
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn shell_path(name: &str) -> Option<PathBuf> {
    let candidates = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
    candidates
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}
