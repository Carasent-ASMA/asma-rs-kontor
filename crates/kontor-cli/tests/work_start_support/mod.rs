#![allow(dead_code, unreachable_pub)]

mod png;
mod server;

#[allow(unused_imports)]
pub use png::text_png;
#[allow(unused_imports)]
pub use server::{ForeignServer, JiraStandIn, Recorded};

use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const JIRA_EMAIL: &str = "jira-person@example.invalid";
pub const JIRA_TOKEN: &str = "secret-token";
pub const CONFLUENCE_EMAIL: &str = "confluence-person@example.invalid";
pub const CONFLUENCE_TOKEN: &str = "confluence-secret-token";
pub const SERVICE_USER: &str = "service-person@example.invalid";
pub const SERVICE_TOKEN: &str = "service-token";

pub fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

pub fn clean_command() -> Command {
    let mut command = Command::new(binary());
    remove_secret_environment(&mut command);
    for name in [
        "KONTOR_CONFIG_DIR",
        "KONTOR_COMPLETE",
        "COMPLETE",
        "COLUMNS",
        "LINES",
        "PASEO_AGENT_ID",
        "PASEO_HOME",
        "ASMA_ORCHESTRATION_SURFACE",
        "EXM_ORCHESTRATION_SURFACE",
    ] {
        command.env_remove(name);
    }
    command
}

pub fn remove_secret_environment(command: &mut Command) {
    for name in [
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        "JIRA_TOKEN",
        "JIRA_BASE_URL",
        "CONFLUENCE_API_EMAIL",
        "CONFLUENCE_API_TOKEN",
        "KONTOR_AUTH",
        "ASMA_AI_API_TOKEN",
        "ASMA_SYSTEM_USER",
        "SERVICE_USER",
        "SERVICE_TOKEN",
    ] {
        command.env_remove(name);
    }
}

pub fn write_config(folder: &Path, project: &str) {
    fs::create_dir_all(folder.join("orchestration")).unwrap();
    fs::write(
        folder.join("orchestration/orchestration.yml"),
        format!("schema_version: 1\nproject:\n{project}"),
    )
    .unwrap();
}

pub fn workspace_config(project_key: &str, site: &str, extra: &str) -> String {
    format!(
        "  key: {project_key}\n  resource_roots:\n    project: example-org/example-project\n  tracker:\n    kind: jira\n    site: '{site}'\n    project_key: {project_key}\n{extra}"
    )
}

pub fn make_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

pub fn path_with(directory: &Path) -> std::ffi::OsString {
    let mut paths = vec![directory.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(paths).unwrap()
}

pub fn wait_until(mut condition: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    condition()
}

pub fn spawn_with_files(command: &mut Command, stdout_path: &Path, stderr_path: &Path) -> Child {
    let stdout = fs::File::create(stdout_path).unwrap();
    let stderr = fs::File::create(stderr_path).unwrap();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .unwrap()
}

pub fn wait_for_child(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

pub fn send_int(pid: u32) {
    let status = Command::new("kill")
        .arg("-INT")
        .arg(pid.to_string())
        .status()
        .expect("kill runs");
    assert!(status.success(), "kill -INT {pid} failed");
}
