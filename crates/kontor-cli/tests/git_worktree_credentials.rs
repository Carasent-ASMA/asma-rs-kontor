//! Jira credentials stay out of output, files and Git children for `worktree add`.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use support::*;

fn server_with_101() -> JiraServer {
    JiraServer::start(vec![jira_issue(
        101,
        "EXM-101",
        "Bug",
        "Fix the login crash",
        "2026-01-03T10:00:00.000Z",
        &["backend"],
    )])
}

#[test]
fn add_keeps_jira_credentials_out_of_output_args_files_and_git() {
    let server = server_with_101();
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let marker = fixture.temp.path().join("credential-leak");
    let wrapper = install_wrapper(
        &fixture,
        r#"
import json
payload = {"args": args, "env": {k: v for k, v in os.environ.items() if k.startswith("JIRA_") or v in ("jira-person@example.invalid", "secret-token")}}
if payload["env"]:
    open(os.environ["KONTOR_TEST_MARK"], "w").write(json.dumps(payload))
"#,
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    let output = command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_MARK", &marker)
        .arg("worktree")
        .args(["add", "EXM-101", "--mod", "shared/one", "--verbose"])
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .output()
        .unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!marker.exists(), "Jira credentials reached a Git process");
    for secret in [JIRA_EMAIL, JIRA_TOKEN] {
        assert!(!text.contains(secret), "secret appeared in output: {text}");
    }
    for entry in walk_files(&fixture.root)
        .iter()
        .chain(walk_files(&fixture.temp.path().join("config")).iter())
    {
        if entry.ends_with(".git") || entry.to_string_lossy().contains("/objects/") {
            continue;
        }
        if let Ok(bytes) = fs::read(entry) {
            let contents = String::from_utf8_lossy(&bytes);
            assert!(
                !contents.contains(JIRA_EMAIL),
                "secret file {}",
                entry.display()
            );
            assert!(
                !contents.contains(JIRA_TOKEN),
                "secret file {}",
                entry.display()
            );
        }
    }
}

fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && !path.file_name().is_some_and(|name| name == ".git") {
            files.extend(walk_files(&path));
        } else if path.is_file() {
            files.push(path);
        }
    }
    files
}
