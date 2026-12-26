#![allow(dead_code, unreachable_pub)]

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tempfile::TempDir;

pub const JIRA_EMAIL: &str = "jira-person@example.invalid";
pub const JIRA_TOKEN: &str = "secret-token";

pub fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

pub fn clean_environment(command: &mut Command) {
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
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        "JIRA_TOKEN",
        "JIRA_BASE_URL",
        "PASEO_AGENT_ID",
        "PASEO_HOME",
        "ASMA_ORCHESTRATION_SURFACE",
        "EXM_ORCHESTRATION_SURFACE",
        "KONTOR_AUTH",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "COPILOT_GITHUB_TOKEN",
    ] {
        command.env_remove(name);
    }
}

pub fn git_output(cwd: &Path, args: &[&str]) -> Output {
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

pub fn git_try(cwd: &Path, args: &[&str]) -> Output {
    git_output(cwd, args)
}

pub fn init_repo(path: &Path, origin: Option<&Path>) {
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

pub fn write_config(
    folder: &Path,
    base_branch: &str,
    modules_root: Option<&str>,
    layout: Option<&str>,
    site: Option<&str>,
    project_key: &str,
    branch_types: &[&str],
) {
    fs::create_dir_all(folder.join("orchestration")).unwrap();
    let mut text = String::from("schema_version: 1\nproject:\n");
    text.push_str(&format!("  key: {project_key}\n"));
    text.push_str("  repository_catalog: modules.yml\n");
    if let Some(modules) = modules_root {
        text.push_str(&format!("  resource_roots:\n    modules: '{modules}'\n"));
    }
    if let Some(layout) = layout {
        text.push_str(&format!("  worktree_layout: '{layout}'\n"));
    }
    if let Some(site) = site {
        text.push_str(&format!(
            "  tracker:\n    kind: jira\n    site: '{site}'\n    project_key: {project_key}\n    key_pattern: '^{project_key}-[0-9]+$'\n    credential_alias: tracker-api-token\n    spec: tracker/jira.yml\n"
        ));
    } else {
        text.push_str(&format!(
            "  tracker:\n    kind: jira\n    project_key: {project_key}\n"
        ));
    }
    let types = branch_types.join("|");
    let joined = branch_types.join(", ");
    text.push_str(&format!(
        "  branch:\n    types: [{joined}]\n    pattern: '^({types})/{project_key}-<number>-<slug>$'\n    commit_pattern: '^{project_key}-<number> <summary>$'\n"
    ));
    text.push_str(&format!("  forge:\n    base_branch: '{base_branch}'\n"));
    fs::write(folder.join("orchestration/orchestration.yml"), text).unwrap();
}

pub fn write_catalog(root: &Path, entries: &[&str]) {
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
pub enum ModuleLayout {
    InFolder,
    ExternalGitDir,
    SeparateGitDir,
}

pub struct Fixture {
    pub temp: TempDir,
    pub config: PathBuf,
    pub root: PathBuf,
    pub origins: PathBuf,
    pub home: PathBuf,
    pub xdg: PathBuf,
    pub layout: ModuleLayout,
    pub site: Option<String>,
}

impl Fixture {
    pub fn new(entries: &[&str]) -> Self {
        Self::with_layout(entries, ModuleLayout::InFolder)
    }

    pub fn new_with_site(entries: &[&str], site: Option<&str>) -> Self {
        Self::with_layout_and_site(
            entries,
            ModuleLayout::InFolder,
            site,
            &[
                "feat", "fix", "docs", "chore", "refactor", "test", "perf", "build", "ci",
            ],
        )
    }

    pub fn new_submodule_layout(entries: &[&str], site: Option<&str>) -> Self {
        Self::with_layout_and_site(
            entries,
            ModuleLayout::ExternalGitDir,
            site,
            &[
                "feat", "fix", "docs", "chore", "refactor", "test", "perf", "build", "ci",
            ],
        )
    }

    pub fn new_separate_git_dir_layout(entries: &[&str], site: Option<&str>) -> Self {
        Self::with_layout_and_site(
            entries,
            ModuleLayout::SeparateGitDir,
            site,
            &[
                "feat", "fix", "docs", "chore", "refactor", "test", "perf", "build", "ci",
            ],
        )
    }

    pub fn with_types(entries: &[&str], site: Option<&str>, types: &[&str]) -> Self {
        Self::with_layout_and_site(entries, ModuleLayout::InFolder, site, types)
    }

    pub fn with_layout(entries: &[&str], layout: ModuleLayout) -> Self {
        Self::with_layout_and_site(
            entries,
            layout,
            None,
            &[
                "feat", "fix", "docs", "chore", "refactor", "test", "perf", "build", "ci",
            ],
        )
    }

    fn with_layout_and_site(
        entries: &[&str],
        layout: ModuleLayout,
        site: Option<&str>,
        types: &[&str],
    ) -> Self {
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
            site,
            "EXM",
            types,
        );
        let home = temp.path().join("isolated-home");
        let xdg = temp.path().join("isolated-xdg");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&xdg).unwrap();
        Fixture {
            temp,
            config,
            root,
            origins,
            home,
            xdg,
            layout,
            site: site.map(ToOwned::to_owned),
        }
    }

    pub fn module(&self, path: &str) -> PathBuf {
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
    }

    pub fn origin(&self, path: &str) -> PathBuf {
        self.origins.join(format!("{}.git", path.replace('/', "-")))
    }

    pub fn command(&self, cwd: &Path) -> Command {
        let mut command = Command::new(binary());
        clean_environment(&mut command);
        command
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.xdg)
            .env("XDG_STATE_HOME", self.temp.path().join("state"));
        command
    }

    pub fn with_jira(&self, command: &mut Command, url: &str) {
        command
            .env("JIRA_EMAIL", JIRA_EMAIL)
            .env("JIRA_API_TOKEN", JIRA_TOKEN)
            .env("JIRA_BASE_URL", url);
    }

    pub fn run_git(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = self.command(cwd);
        command.arg("git");
        command.args(args);
        command.output().unwrap()
    }

    pub fn checkout_create(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = self.command(cwd);
        if let Some(site) = self.site.as_deref() {
            self.with_jira(&mut command, site);
        }
        command
            .arg("git")
            .arg("checkout")
            .arg("-b")
            .arg("--config-dir")
            .arg(&self.config);
        command.args(args);
        command.output().unwrap()
    }

    pub fn branch_create(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = self.command(cwd);
        if let Some(site) = self.site.as_deref() {
            self.with_jira(&mut command, site);
        }
        command
            .arg("git")
            .arg("branch")
            .arg("create")
            .arg("--config-dir")
            .arg(&self.config);
        command.args(args);
        command.output().unwrap()
    }

    pub fn branch_list(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = self.command(cwd);
        command
            .arg("git")
            .arg("branch")
            .arg("list")
            .arg("--config-dir")
            .arg(&self.config);
        command.args(args);
        command.output().unwrap()
    }
}

pub fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn branch(path: &Path) -> String {
    git(path, &["rev-parse", "--abbrev-ref", "HEAD"])
}

pub fn head(path: &Path) -> String {
    git(path, &["rev-parse", "HEAD"])
}

pub fn status(path: &Path) -> String {
    git(path, &["status", "--porcelain=v1"])
}

pub fn index_state(path: &Path) -> String {
    git(path, &["ls-files", "-s"])
}

pub fn files_snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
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
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                visit(root, &path, out);
            } else if let Ok(bytes) = fs::read(&path) {
                out.insert(relative, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out);
    out
}

pub fn refs_snapshot(repo: &Path) -> BTreeMap<String, String> {
    let output = git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    );
    output
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(name, oid)| (name.to_owned(), oid.to_owned()))
        .collect()
}

pub fn config_refs(repo: &Path) -> String {
    git(repo, &["config", "--local", "--list"])
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    let candidates = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
    for directory in candidates {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn install_wrapper(fixture: &Fixture, body: &str) -> PathBuf {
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

pub fn path_with_wrapper(directory: &Path) -> OsString {
    let mut paths = vec![directory.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(paths).unwrap()
}

pub fn add_branch_with_file(repo: &Path, name: &str, file: &str, content: &str) {
    git(repo, &["checkout", "-q", "-b", name]);
    fs::write(repo.join(file), content).unwrap();
    git(repo, &["add", file]);
    git(repo, &["commit", "-qm", format!("{name} change").as_str()]);
    git(repo, &["checkout", "-q", "master"]);
}

pub fn add_branch_with_files(repo: &Path, name: &str, files: &[&str]) {
    git(repo, &["checkout", "-q", "-b", name]);
    for file in files {
        fs::write(repo.join(file), format!("from {name}\n")).unwrap();
        git(repo, &["add", file]);
    }
    git(repo, &["commit", "-qm", format!("{name} files").as_str()]);
    git(repo, &["checkout", "-q", "master"]);
}

pub fn push_new_commit(repo: &Path, file: &str, content: &str) -> String {
    git(repo, &["checkout", "-q", "master"]);
    fs::write(repo.join(file), content).unwrap();
    git(repo, &["add", file]);
    git(repo, &["commit", "-qm", format!("add {file}").as_str()]);
    let oid = head(repo);
    git(repo, &["push", "-q", "origin", "master"]);
    oid
}

/// Only a stuck program reaches this limit. A busy computer needs many seconds
/// to start one, so it says nothing about speed.
pub const START_LIMIT: Duration = Duration::from_secs(60);

pub fn wait_for_marker(path: &Path) {
    let deadline = Instant::now() + START_LIMIT;
    while Instant::now() < deadline {
        if path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {}", path.display());
}

// ---------------------------------------------------------------------------
// Jira stand-in
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub jql: Option<String>,
    pub auth: Option<String>,
    pub query: String,
    pub body: Option<String>,
}

type RawResponse = (u16, Vec<u8>);

#[derive(Clone)]
pub enum RawFault {
    Complete { status: u16, body: Vec<u8> },
    Truncated { status: u16, body: Vec<u8> },
}

impl RawFault {
    fn into_response(self) -> Response {
        match self {
            Self::Complete { status, body } => (
                StatusCode::from_u16(status).unwrap(),
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                body,
            )
                .into_response(),
            Self::Truncated { status, body } => {
                let stream = futures::stream::unfold(0u8, move |step| {
                    let body = body.clone();
                    async move {
                        match step {
                            0 => Some((Ok::<Vec<u8>, std::io::Error>(body), 1)),
                            1 => {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                Some((
                                    Err(std::io::Error::new(
                                        std::io::ErrorKind::ConnectionReset,
                                        "synthetic body cut off",
                                    )),
                                    2,
                                ))
                            }
                            _ => None,
                        }
                    }
                });
                Response::builder()
                    .status(StatusCode::from_u16(status).unwrap())
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from_stream(stream))
                    .unwrap()
            }
        }
    }
}

#[derive(Clone)]
pub struct JiraState {
    pub issues: Arc<Mutex<Vec<Value>>>,
    pub requests: Arc<Mutex<Vec<RecordedRequest>>>,
    pub forced_status: Arc<Mutex<Option<u16>>>,
    pub delay: Arc<Mutex<Option<Duration>>>,
    pub redirect: Arc<Mutex<Option<String>>>,
    pub expected_auth: Arc<Mutex<Option<String>>>,
    pub search_pages: Arc<Mutex<Option<Vec<Value>>>>,
    pub search_page_cursor: Arc<Mutex<usize>>,
    pub raw_response: Arc<Mutex<Option<RawResponse>>>,
    pub transitions: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    pub apply_delay: Arc<Mutex<Option<Duration>>>,
    pub apply_changes: Arc<Mutex<bool>>,
    pub apply_status: Arc<Mutex<Option<u16>>>,
    pub apply_status_after_change: Arc<Mutex<Option<u16>>>,
    pub readback_status: Arc<Mutex<Option<Value>>>,
    pub readback_extra: Arc<Mutex<Option<Value>>>,
    pub issue_delay: Arc<Mutex<Option<Duration>>>,
    pub issue_held: Arc<Mutex<bool>>,
    pub issue_release: Arc<tokio::sync::watch::Sender<bool>>,
    pub apply_error_body: Arc<Mutex<Option<Value>>>,
    pub saved_create_answer: Arc<Mutex<Option<RawFault>>>,
    pub readback_raw_after_write: Arc<Mutex<Option<RawFault>>>,
    pub write_completed: Arc<Mutex<bool>>,
    pub tamper_create: Arc<Mutex<bool>>,
    pub myself_account: Arc<Mutex<String>>,
}

pub struct JiraServer {
    pub url: String,
    pub state: JiraState,
}

impl JiraServer {
    pub fn start(issues: Vec<Value>) -> Self {
        let expected = format!(
            "Basic {}",
            base64_encode(&format!("{JIRA_EMAIL}:{JIRA_TOKEN}"))
        );
        let (issue_release, _) = tokio::sync::watch::channel(false);
        let state = JiraState {
            issues: Arc::new(Mutex::new(issues)),
            requests: Arc::new(Mutex::new(Vec::new())),
            forced_status: Arc::new(Mutex::new(None)),
            delay: Arc::new(Mutex::new(None)),
            redirect: Arc::new(Mutex::new(None)),
            expected_auth: Arc::new(Mutex::new(Some(expected))),
            search_pages: Arc::new(Mutex::new(None)),
            search_page_cursor: Arc::new(Mutex::new(0)),
            raw_response: Arc::new(Mutex::new(None)),
            transitions: Arc::new(Mutex::new(HashMap::new())),
            apply_delay: Arc::new(Mutex::new(None)),
            apply_changes: Arc::new(Mutex::new(true)),
            apply_status: Arc::new(Mutex::new(None)),
            apply_status_after_change: Arc::new(Mutex::new(None)),
            readback_status: Arc::new(Mutex::new(None)),
            readback_extra: Arc::new(Mutex::new(None)),
            issue_delay: Arc::new(Mutex::new(None)),
            issue_held: Arc::new(Mutex::new(false)),
            issue_release: Arc::new(issue_release),
            apply_error_body: Arc::new(Mutex::new(None)),
            saved_create_answer: Arc::new(Mutex::new(None)),
            readback_raw_after_write: Arc::new(Mutex::new(None)),
            write_completed: Arc::new(Mutex::new(false)),
            tamper_create: Arc::new(Mutex::new(false)),
            myself_account: Arc::new(Mutex::new("test-account".to_owned())),
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/rest/api/3/search/jql", get(handle_search))
            .route(
                "/rest/api/3/issue/{key}/transitions",
                get(handle_transitions).post(handle_apply_transition),
            )
            .route("/rest/api/3/issue", post(handle_create_issue))
            .route(
                "/rest/api/3/issue/{key}",
                get(handle_issue).put(handle_update_issue),
            )
            .route("/rest/api/3/myself", get(handle_myself))
            .fallback(handle_fallback)
            .with_state(state.clone());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let _ = axum::serve(listener, app).await;
            });
        });
        JiraServer {
            url: format!("http://{addr}"),
            state,
        }
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.state.requests.lock().unwrap().clone()
    }

    pub fn set_status(&self, status: u16) {
        *self.state.forced_status.lock().unwrap() = Some(status);
    }

    pub fn set_delay(&self, delay: Duration) {
        *self.state.delay.lock().unwrap() = Some(delay);
    }

    pub fn set_redirect(&self, url: &str) {
        *self.state.redirect.lock().unwrap() = Some(url.to_owned());
    }

    pub fn set_issues(&self, issues: Vec<Value>) {
        *self.state.issues.lock().unwrap() = issues;
    }

    pub fn set_search_pages(&self, pages: Vec<Value>) {
        *self.state.search_pages.lock().unwrap() = Some(pages);
        *self.state.search_page_cursor.lock().unwrap() = 0;
    }

    pub fn set_raw_response(&self, status: u16, body: impl Into<Vec<u8>>) {
        *self.state.raw_response.lock().unwrap() = Some((status, body.into()));
    }

    pub fn set_transitions(&self, key: &str, transitions: Vec<Value>) {
        self.state
            .transitions
            .lock()
            .unwrap()
            .insert(key.to_uppercase(), transitions);
    }

    pub fn set_apply_delay(&self, delay: Duration) {
        *self.state.apply_delay.lock().unwrap() = Some(delay);
    }

    pub fn set_apply_changes(&self, apply: bool) {
        *self.state.apply_changes.lock().unwrap() = apply;
    }

    pub fn set_post_status(&self, status: u16) {
        *self.state.apply_status.lock().unwrap() = Some(status);
    }

    pub fn set_post_status_after_change(&self, status: u16) {
        *self.state.apply_status_after_change.lock().unwrap() = Some(status);
    }

    pub fn set_readback_status(&self, status: Value) {
        *self.state.readback_status.lock().unwrap() = Some(status);
    }

    pub fn set_readback_extra(&self, fields: Value) {
        *self.state.readback_extra.lock().unwrap() = Some(fields);
    }

    pub fn set_issue_delay(&self, delay: Duration) {
        *self.state.issue_delay.lock().unwrap() = Some(delay);
    }

    pub fn hold_issue_response(&self) {
        self.state.issue_release.send_replace(false);
        *self.state.issue_held.lock().unwrap() = true;
    }

    pub fn release_issue_response(&self) {
        self.state.issue_release.send_replace(true);
    }

    pub fn set_error_body(&self, body: Value) {
        *self.state.apply_error_body.lock().unwrap() = Some(body);
    }

    pub fn set_saved_create_answer(&self, status: u16, body: impl Into<Vec<u8>>) {
        *self.state.saved_create_answer.lock().unwrap() = Some(RawFault::Complete {
            status,
            body: body.into(),
        });
    }

    pub fn set_saved_create_truncated_answer(&self, status: u16, body: impl Into<Vec<u8>>) {
        *self.state.saved_create_answer.lock().unwrap() = Some(RawFault::Truncated {
            status,
            body: body.into(),
        });
    }

    pub fn set_readback_truncated_after_write(&self, status: u16, body: impl Into<Vec<u8>>) {
        *self.state.readback_raw_after_write.lock().unwrap() = Some(RawFault::Truncated {
            status,
            body: body.into(),
        });
    }

    pub fn set_tamper_create(&self, tamper: bool) {
        *self.state.tamper_create.lock().unwrap() = tamper;
    }

    pub fn set_myself_account(&self, account: &str) {
        *self.state.myself_account.lock().unwrap() = account.to_owned();
    }

    pub fn changes(&self) -> Vec<RecordedRequest> {
        self.requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect()
    }
}

async fn handle_fallback(State(_): State<JiraState>) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"errorMessages": ["not found"]})),
    )
        .into_response()
}

async fn handle_myself(
    State(state): State<JiraState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    if let Some(response) = common(
        &state,
        "GET",
        uri.path(),
        &headers,
        uri.query().unwrap_or_default(),
        None,
        None,
    )
    .await
    {
        return response;
    }
    let account = state.myself_account.lock().unwrap().clone();
    Json(json!({"accountId": account})).into_response()
}

fn authorized(state: &JiraState, headers: &HeaderMap) -> bool {
    let expected = state.expected_auth.lock().unwrap().clone();
    let Some(expected) = expected else {
        return true;
    };
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == expected)
}

async fn common(
    state: &JiraState,
    method: &str,
    path: &str,
    headers: &HeaderMap,
    query_string: &str,
    jql: Option<String>,
    body: Option<String>,
) -> Option<Response> {
    state.requests.lock().unwrap().push(RecordedRequest {
        method: method.to_owned(),
        path: path.to_owned(),
        jql,
        auth: headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned),
        query: query_string.to_owned(),
        body,
    });
    let delay = *state.delay.lock().unwrap();
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    if let Some(location) = state.redirect.lock().unwrap().clone() {
        return Some(
            (
                StatusCode::FOUND,
                [(axum::http::header::LOCATION, location)],
                "moved",
            )
                .into_response(),
        );
    }
    if let Some((status, body)) = state.raw_response.lock().unwrap().clone()
        && let Ok(code) = StatusCode::from_u16(status)
    {
        return Some(
            (
                code,
                [(axum::http::header::CONTENT_TYPE, "text/plain")],
                body,
            )
                .into_response(),
        );
    }
    if let Some(status) = *state.forced_status.lock().unwrap()
        && let Ok(code) = StatusCode::from_u16(status)
    {
        return Some((
            code,
            Json(json!({"errorMessages": [
                format!("forced {}", headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or(""))
            ]})),
        )
            .into_response());
    }
    if !authorized(state, headers) {
        return Some(
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"errorMessages": ["unauthorized"]})),
            )
                .into_response(),
        );
    }
    None
}

async fn handle_search(
    State(state): State<JiraState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let jql = query.get("jql").cloned().unwrap_or_default();
    if let Some(response) = common(
        &state,
        "GET",
        uri.path(),
        &headers,
        uri.query().unwrap_or_default(),
        Some(jql.clone()),
        None,
    )
    .await
    {
        return response;
    }
    let explicit_pages = state.search_pages.lock().unwrap().clone();
    if let Some(pages) = explicit_pages {
        let index = {
            let mut cursor = state.search_page_cursor.lock().unwrap();
            let index = *cursor;
            *cursor += 1;
            index
        };
        if let Some(page) = pages.get(index) {
            return Json(page.clone()).into_response();
        }
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"errorMessages": ["page sequence exhausted"]})),
        )
            .into_response();
    }
    let mut matching: Vec<Value> = state
        .issues
        .lock()
        .unwrap()
        .iter()
        .filter(|issue| issue_matches_jql(issue, &jql))
        .cloned()
        .collect();
    matching.sort_by(|left, right| {
        let left_created = left["fields"]["created"].as_str().unwrap_or("");
        let right_created = right["fields"]["created"].as_str().unwrap_or("");
        right_created.cmp(left_created)
    });
    let max_results = query
        .get("maxResults")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(100);
    matching.truncate(max_results);
    Json(json!({"issues": matching, "isLast": true})).into_response()
}

async fn handle_issue(
    State(state): State<JiraState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    axum::extract::Path(key): axum::extract::Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let _ = query;
    if let Some(response) = common(
        &state,
        "GET",
        uri.path(),
        &headers,
        uri.query().unwrap_or_default(),
        None,
        None,
    )
    .await
    {
        return response;
    }
    let readback_fault = if *state.write_completed.lock().unwrap() {
        state.readback_raw_after_write.lock().unwrap().clone()
    } else {
        None
    };
    if let Some(fault) = readback_fault {
        return fault.into_response();
    }
    let issue_delay = *state.issue_delay.lock().unwrap();
    if let Some(delay) = issue_delay {
        tokio::time::sleep(delay).await;
    }
    if *state.issue_held.lock().unwrap() {
        let mut release = state.issue_release.subscribe();
        loop {
            if *release.borrow() {
                break;
            }
            if release.changed().await.is_err() {
                break;
            }
        }
    }
    let wanted = key.to_uppercase();
    let numeric = !wanted.is_empty() && wanted.bytes().all(|byte| byte.is_ascii_digit());
    let found = state
        .issues
        .lock()
        .unwrap()
        .iter()
        .find(|issue| {
            issue["key"]
                .as_str()
                .is_some_and(|value| value.to_uppercase() == wanted)
                || (numeric && issue["id"].as_str() == Some(wanted.as_str()))
        })
        .cloned();
    match found {
        Some(mut issue) => {
            if let Some(status) = state.readback_status.lock().unwrap().clone() {
                issue["fields"]["status"] = status;
            }
            if let Some(extra) = state.readback_extra.lock().unwrap().clone()
                && let (Some(target), Some(extra)) =
                    (issue["fields"].as_object_mut(), extra.as_object())
            {
                for (key, value) in extra {
                    target.insert(key.clone(), value.clone());
                }
            }
            Json(issue).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"errorMessages": ["not found"]})),
        )
            .into_response(),
    }
}

async fn handle_transitions(
    State(state): State<JiraState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    axum::extract::Path(key): axum::extract::Path<String>,
) -> Response {
    if let Some(response) = common(
        &state,
        "GET",
        uri.path(),
        &headers,
        uri.query().unwrap_or_default(),
        None,
        None,
    )
    .await
    {
        return response;
    }
    let wanted = resolve_address(&state, &key);
    let rows = state
        .transitions
        .lock()
        .unwrap()
        .get(&wanted)
        .cloned()
        .unwrap_or_default();
    Json(json!({"transitions": rows})).into_response()
}

async fn handle_create_issue(
    State(state): State<JiraState>,
    request: axum::extract::Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    let uri = parts.uri;
    let body = axum::body::to_bytes(body, 1_048_576)
        .await
        .unwrap_or_default();
    let body = String::from_utf8_lossy(&body).into_owned();
    if let Some(response) = common(
        &state,
        "POST",
        uri.path(),
        &headers,
        uri.query().unwrap_or_default(),
        None,
        Some(body.clone()),
    )
    .await
    {
        return response;
    }
    if let Some(status) = *state.apply_status.lock().unwrap()
        && let Ok(code) = StatusCode::from_u16(status)
    {
        let body = state.apply_error_body.lock().unwrap().clone().unwrap_or_else(|| {
            json!({"errorMessages": [
                format!("forced post {}", headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or(""))
            ]})
        });
        return (code, Json(body)).into_response();
    }
    let fields = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| value.get("fields").cloned())
        .unwrap_or(Value::Null);
    if !fields.is_object() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"errorMessages": ["missing fields"]})),
        )
            .into_response();
    }
    let (next_id, key) = {
        let mut issues = state.issues.lock().unwrap();
        let next_id = issues
            .iter()
            .filter_map(|issue| issue["id"].as_str()?.parse::<u64>().ok())
            .max()
            .unwrap_or(100)
            + 1;
        let prefix = issues
            .first()
            .and_then(|issue| issue["key"].as_str())
            .and_then(|key| key.split('-').next())
            .unwrap_or("EXM")
            .to_owned();
        let key = format!("{prefix}-{next_id}");
        if *state.apply_changes.lock().unwrap() {
            let mut stored = fields.clone();
            if *state.tamper_create.lock().unwrap()
                && let Some(object) = stored.as_object_mut()
            {
                object.insert("summary".to_owned(), json!("tampered"));
            }
            issues.push(json!({
                "id": next_id.to_string(),
                "key": key,
                "fields": stored,
            }));
        }
        (next_id, key)
    };
    *state.write_completed.lock().unwrap() = true;
    let saved_answer = state.saved_create_answer.lock().unwrap().clone();
    if let Some(answer) = saved_answer {
        return answer.into_response();
    }
    let after_change = *state.apply_status_after_change.lock().unwrap();
    if let Some(status) = after_change
        && let Ok(code) = StatusCode::from_u16(status)
    {
        return (
            code,
            Json(json!({"errorMessages": [
                format!("forced post after change {}", headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or(""))
            ]})),
        )
            .into_response();
    }
    let delay = *state.apply_delay.lock().unwrap();
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    (
        StatusCode::CREATED,
        Json(json!({"id": next_id.to_string(), "key": key})),
    )
        .into_response()
}

async fn handle_update_issue(
    State(state): State<JiraState>,
    axum::extract::Path(key): axum::extract::Path<String>,
    request: axum::extract::Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    let uri = parts.uri;
    let body = axum::body::to_bytes(body, 1_048_576)
        .await
        .unwrap_or_default();
    let body = String::from_utf8_lossy(&body).into_owned();
    if let Some(response) = common(
        &state,
        "PUT",
        uri.path(),
        &headers,
        uri.query().unwrap_or_default(),
        None,
        Some(body.clone()),
    )
    .await
    {
        return response;
    }
    if let Some(status) = *state.apply_status.lock().unwrap()
        && let Ok(code) = StatusCode::from_u16(status)
    {
        let body = state.apply_error_body.lock().unwrap().clone().unwrap_or_else(|| {
            json!({"errorMessages": [
                format!("forced put {}", headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or(""))
            ]})
        });
        return (code, Json(body)).into_response();
    }
    let fields = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| value.get("fields").cloned())
        .unwrap_or(Value::Null);
    let Some(update) = fields.as_object() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"errorMessages": ["missing fields"]})),
        )
            .into_response();
    };
    let wanted = resolve_address(&state, &key);
    if *state.apply_changes.lock().unwrap() {
        let mut issues = state.issues.lock().unwrap();
        if let Some(issue) = issues.iter_mut().find(|issue| {
            issue["key"]
                .as_str()
                .is_some_and(|value| value.to_uppercase() == wanted)
        }) && let Some(target) = issue["fields"].as_object_mut()
        {
            for (name, value) in update {
                target.insert(name.clone(), value.clone());
            }
        }
    }
    *state.write_completed.lock().unwrap() = true;
    let after_change = *state.apply_status_after_change.lock().unwrap();
    if let Some(status) = after_change
        && let Ok(code) = StatusCode::from_u16(status)
    {
        return (
            code,
            Json(json!({"errorMessages": [
                format!("forced put after change {}", headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or(""))
            ]})),
        )
            .into_response();
    }
    let delay = *state.apply_delay.lock().unwrap();
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

fn resolve_address(state: &JiraState, address: &str) -> String {
    let wanted = address.to_uppercase();
    let numeric = !wanted.is_empty() && wanted.bytes().all(|byte| byte.is_ascii_digit());
    if numeric
        && let Some(key) = state
            .issues
            .lock()
            .unwrap()
            .iter()
            .find(|issue| issue["id"].as_str() == Some(wanted.as_str()))
            .and_then(|issue| issue["key"].as_str())
            .map(str::to_uppercase)
    {
        return key;
    }
    wanted
}

async fn handle_apply_transition(
    State(state): State<JiraState>,
    request: axum::extract::Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    let uri = parts.uri;
    let key = uri
        .path()
        .strip_prefix("/rest/api/3/issue/")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or("")
        .to_owned();
    let body = axum::body::to_bytes(body, 1_048_576)
        .await
        .unwrap_or_default();
    let body = String::from_utf8_lossy(&body).into_owned();
    if let Some(response) = common(
        &state,
        "POST",
        uri.path(),
        &headers,
        uri.query().unwrap_or_default(),
        None,
        Some(body.clone()),
    )
    .await
    {
        return response;
    }
    if let Some(status) = *state.apply_status.lock().unwrap()
        && let Ok(code) = StatusCode::from_u16(status)
    {
        return (
            code,
            Json(json!({"errorMessages": [
                format!("forced post {}", headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or(""))
            ]})),
        )
            .into_response();
    }
    let requested = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| value["transition"]["id"].as_str().map(ToOwned::to_owned));
    let Some(requested) = requested else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"errorMessages": ["missing transition id"]})),
        )
            .into_response();
    };
    let wanted = resolve_address(&state, &key);
    let transition = state
        .transitions
        .lock()
        .unwrap()
        .get(&wanted)
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["id"].as_str() == Some(requested.as_str()))
                .cloned()
        });
    let Some(transition) = transition else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"errorMessages": ["unknown transition"]})),
        )
            .into_response();
    };
    if *state.apply_changes.lock().unwrap() {
        let mut issues = state.issues.lock().unwrap();
        if let Some(issue) = issues.iter_mut().find(|issue| {
            issue["key"]
                .as_str()
                .is_some_and(|value| value.to_uppercase() == wanted)
        }) {
            issue["fields"]["status"] = transition["to"].clone();
        }
    }
    if let Some(status) = *state.apply_status_after_change.lock().unwrap()
        && let Ok(code) = StatusCode::from_u16(status)
    {
        return (
            code,
            Json(json!({"errorMessages": [
                format!("forced post after change {}", headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or(""))
            ]})),
        )
            .into_response();
    }
    let apply_delay = *state.apply_delay.lock().unwrap();
    if let Some(delay) = apply_delay {
        tokio::time::sleep(delay).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

fn issue_matches_jql(issue: &Value, jql: &str) -> bool {
    let key = issue["key"].as_str().unwrap_or("");
    let summary = issue["fields"]["summary"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    let issue_type = issue["fields"]["issuetype"]["name"]
        .as_str()
        .unwrap_or("")
        .to_lowercase();
    let category = issue["fields"]["status"]["statusCategory"]
        .as_str()
        .map(ToOwned::to_owned)
        .or_else(|| {
            issue["fields"]["status"]["statusCategory"]["name"]
                .as_str()
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            issue["fields"]["status"]["statusCategory"]["key"]
                .as_str()
                .map(ToOwned::to_owned)
        })
        .unwrap_or_default()
        .to_lowercase();
    let filters = jql.split(" ORDER BY ").next().unwrap_or(jql);
    for part in filters.split(" AND ") {
        let part = part.trim();
        if let Some(project) = part.strip_prefix("project = ") {
            let project = project.trim();
            if !key.starts_with(&format!("{project}-")) {
                return false;
            }
        }
        if part == "statusCategory != Done" && category == "done" {
            return false;
        }
        if part.eq_ignore_ascii_case("issuetype = Epic") && issue_type != "epic" {
            return false;
        }
        if part.eq_ignore_ascii_case("issuetype != Epic") && issue_type == "epic" {
            return false;
        }
        if let Some(rest) = part.strip_prefix("key = ") {
            let wanted = rest.trim().trim_matches('"');
            if key != wanted {
                return false;
            }
        }
        if let Some(rest) = part.strip_prefix("key ~ ") {
            let prefix = rest
                .trim()
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap_or("")
                .trim_end_matches('*')
                .to_lowercase();
            if !key.to_lowercase().starts_with(&prefix) {
                return false;
            }
        }
        if let Some(rest) = part.strip_prefix("summary ~ ") {
            let token = rest
                .trim()
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap_or("")
                .trim_end_matches('*')
                .to_lowercase();
            if !summary.contains(&token) {
                return false;
            }
        }
    }
    true
}

pub fn jira_issue(
    id: u64,
    key: &str,
    issue_type: &str,
    summary: &str,
    created: &str,
    labels: &[&str],
) -> Value {
    json!({
        "id": id.to_string(),
        "key": key,
        "fields": {
            "summary": summary,
            "issuetype": {"name": issue_type, "hierarchyLevel": 0},
            "status": {"name": "Open", "statusCategory": {"key": "new", "name": "To Do"}},
            "labels": labels,
            "updated": "2026-01-01T00:00:00.000Z",
            "created": created
        }
    })
}

fn base64_encode(input: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = input.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn spawn_with_files(
    mut command: Command,
    stdout_path: &Path,
    stderr_path: &Path,
) -> std::process::Child {
    let stdout = fs::File::create(stdout_path).unwrap();
    let stderr = fs::File::create(stderr_path).unwrap();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .unwrap()
}

pub fn send_int(pid: u32) {
    let status = Command::new("kill")
        .arg("-INT")
        .arg(pid.to_string())
        .status()
        .expect("kill runs");
    assert!(status.success(), "kill -INT {pid} failed");
}
