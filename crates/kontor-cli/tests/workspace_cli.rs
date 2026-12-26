#![allow(unreachable_pub)]

//! Workspace shortcuts: config folder, list/open/doctor, JSONC preservation,
//! completion, child environment and symlink refusals.

mod work_start_support;

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::process::Command;

use tempfile::TempDir;
use work_start_support::*;

struct WorkspaceFixture {
    _temp: TempDir,
    root: PathBuf,
    config: PathBuf,
    bin: PathBuf,
}

impl WorkspaceFixture {
    fn new(extra: &str) -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("project");
        let config = temp.path().join("config");
        let bin = temp.path().join("bin");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&bin).unwrap();
        write_config(
            &config,
            &workspace_config("EXM", "https://jira.example.invalid", extra),
        );
        Self {
            _temp: temp,
            root,
            config,
            bin,
        }
    }

    fn workspaces(&self) -> PathBuf {
        self.root.join("workspaces")
    }

    fn add_workspace(&self, name: &str) -> PathBuf {
        let dir = self.workspaces();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.code-workspace"));
        fs::write(&path, "{}").unwrap();
        path
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = clean_command();
        command
            .arg("workspace")
            .arg(args[0])
            .arg("--config-dir")
            .arg(&self.config)
            .arg("--project-root")
            .arg(&self.root)
            .args(&args[1..])
            .current_dir(&self.root);
        command
    }
}

fn output(command: &mut Command) -> std::process::Output {
    command.output().unwrap()
}

#[test]
fn list_reads_configured_folder_sorted_and_reports_missing_inputs() {
    let fixture = WorkspaceFixture::new("  workspaces: custom/ws\n");
    fs::create_dir_all(fixture.root.join("custom/ws")).unwrap();
    for name in ["zeta", "alpha", "middle"] {
        fs::write(
            fixture
                .root
                .join(format!("custom/ws/{name}.code-workspace")),
            "{}",
        )
        .unwrap();
    }
    let result = output(&mut fixture.command(&["list"]));
    assert!(result.status.success(), "{result:?}");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let names: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("📄 "))
        .collect();
    assert_eq!(names, ["alpha", "middle", "zeta"]);

    fs::remove_dir_all(fixture.root.join("custom/ws")).unwrap();
    let missing_dir = output(&mut fixture.command(&["list"]));
    assert_eq!(missing_dir.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing_dir.stdout).contains("No workspaces directory found"));

    fs::create_dir_all(fixture.root.join("custom/ws")).unwrap();
    let empty = output(&mut fixture.command(&["list"]));
    assert_eq!(empty.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&empty.stdout).contains("No .code-workspace files found"));
}

#[test]
fn default_workspaces_folder_is_used_when_not_configured() {
    let fixture = WorkspaceFixture::new("");
    fixture.add_workspace("team");
    let result = output(&mut fixture.command(&["list"]));
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("📄 team"));
}

#[test]
fn completion_offers_sorted_workspace_names() {
    let fixture = WorkspaceFixture::new("");
    fixture.add_workspace("zeta");
    fixture.add_workspace("alpha");
    fixture.add_workspace("alpine");
    for shell in ["zsh", "fish"] {
        let root_arg = format!("--project-root={}", fixture.root.display());
        let words = [
            "kontor",
            "workspace",
            "open",
            "--config-dir",
            fixture.config.to_str().unwrap(),
            root_arg.as_str(),
            "al",
        ];
        let mut command = clean_command();
        command.env("KONTOR_COMPLETE", shell);
        if shell == "zsh" {
            command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
            command.env("_CLAP_IFS", "\n");
        }
        command.arg("--").args(words);
        let result = output(&mut command);
        assert!(result.status.success(), "{result:?}");
        let stdout = String::from_utf8_lossy(&result.stdout);
        let mut values: Vec<&str> = stdout
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                if shell == "zsh" {
                    line.split(':').next().unwrap_or(line)
                } else {
                    line.split('\t').next().unwrap_or(line)
                }
            })
            .collect();
        values.sort_unstable();
        assert_eq!(values, ["alpha", "alpine"], "{shell}: {stdout}");
    }
}

#[test]
fn open_invokes_code_directly_with_full_path_and_child_env_scrubbed() {
    let fixture = WorkspaceFixture::new(
        "  work_prompt:\n    token_env: CUSTOM_TOKEN\n    user_env: CUSTOM_USER\n",
    );
    let workspace = fixture.add_workspace("team");
    let log = fixture.root.join("code-args.log");
    let env_log = fixture.root.join("code-env.log");
    let code = fixture.bin.join("code");
    make_executable(
        &code,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\nprintf 'JIRA_EMAIL=%s\\nJIRA_API_TOKEN=%s\\nJIRA_TOKEN=%s\\nCUSTOM_TOKEN=%s\\nCUSTOM_USER=%s\\n' \"$JIRA_EMAIL\" \"$JIRA_API_TOKEN\" \"$JIRA_TOKEN\" \"$CUSTOM_TOKEN\" \"$CUSTOM_USER\" > '{}'\n",
            log.display(),
            env_log.display()
        ),
    );
    let mut command = fixture.command(&["open", "--", "team"]);
    command
        .env("PATH", path_with(&fixture.bin))
        .env("JIRA_EMAIL", JIRA_EMAIL)
        .env("JIRA_API_TOKEN", JIRA_TOKEN)
        .env("JIRA_TOKEN", "bearer-secret")
        .env("CUSTOM_TOKEN", "custom-secret")
        .env("CUSTOM_USER", "custom-user");
    let result = output(&mut command);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read_to_string(&log).unwrap().trim(),
        workspace.display().to_string()
    );
    let env_text = fs::read_to_string(&env_log).unwrap();
    for forbidden in [
        "secret-token",
        "bearer-secret",
        "custom-secret",
        "custom-user",
        JIRA_EMAIL,
    ] {
        assert!(
            !env_text.contains(forbidden),
            "child env leaked {forbidden}: {env_text}"
        );
    }
}

#[test]
fn open_rejects_invalid_names_and_escaping_symlinks_without_running_code() {
    let fixture = WorkspaceFixture::new("");
    fixture.add_workspace("team");
    let marker = fixture.root.join("code-was-run");
    make_executable(
        &fixture.bin.join("code"),
        &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    );
    for name in ["../team", "a/b", "a\\b", "bad\u{07}name", "foo..bar", "."] {
        let mut command = fixture.command(&["open", "--", name]);
        command.env("PATH", path_with(&fixture.bin));
        let result = output(&mut command);
        assert!(!result.status.success(), "name {name:?} was accepted");
        assert!(!marker.exists(), "code ran for invalid name {name:?}");
    }
    let outside = fixture.root.join("outside.code-workspace");
    fs::write(&outside, "{}").unwrap();
    fs::create_dir_all(fixture.workspaces()).unwrap();
    symlink(&outside, fixture.workspaces().join("escape.code-workspace")).unwrap();
    let mut command = fixture.command(&["open", "--", "escape"]);
    command.env("PATH", path_with(&fixture.bin));
    let result = output(&mut command);
    assert_eq!(result.status.code(), Some(1));
    assert!(!marker.exists(), "code ran for escaping symlink");
}

#[test]
fn open_reports_missing_code_and_returns_code_exit_status() {
    let fixture = WorkspaceFixture::new("");
    fixture.add_workspace("team");
    let empty_bin = fixture.root.join("empty-bin");
    fs::create_dir_all(&empty_bin).unwrap();
    let mut missing = fixture.command(&["open", "--", "team"]);
    missing.env("PATH", &empty_bin);
    let result = output(&mut missing);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("code"));
    assert!(String::from_utf8_lossy(&result.stderr).contains("not available in PATH"));

    make_executable(&fixture.bin.join("code"), "#!/bin/sh\nexit 7\n");
    let mut failing = fixture.command(&["open", "--", "team.code-workspace"]);
    failing.env("PATH", path_with(&fixture.bin));
    let result = output(&mut failing);
    assert_eq!(result.status.code(), Some(7));
}

#[test]
fn doctor_accepts_jsonc_and_checks_exit_classes_without_writing() {
    let fixture = WorkspaceFixture::new("");
    let dir = fixture.workspaces();
    fs::create_dir_all(&dir).unwrap();
    let good = dir.join("good.code-workspace");
    let good_text =
        "{\n  // jsonc comment\n  \"folders\": [\n    { \"path\": \"here\" },\n  ],\n}\n";
    fs::create_dir_all(dir.join("here")).unwrap();
    fs::write(&good, good_text).unwrap();
    let clean = output(&mut fixture.command(&["doctor"]));
    assert_eq!(clean.status.code(), Some(0), "{clean:?}");
    assert_eq!(fs::read_to_string(&good).unwrap(), good_text);

    fs::write(
        dir.join("warn.code-workspace"),
        "{\"folders\": [{\"path\": \"here\"}, {\"path\": \"here\"}, {\"path\": \"gone\"}]}\n",
    )
    .unwrap();
    let warned = output(&mut fixture.command(&["doctor"]));
    assert_eq!(warned.status.code(), Some(1), "{warned:?}");
    let stdout = String::from_utf8_lossy(&warned.stdout);
    assert!(stdout.contains("Duplicate folder target: here"));
    assert!(stdout.contains("Missing path: gone"));
    assert!(
        stdout.contains("workspace doctor summary: blocking=0, warnings=2, fixed=0")
            || stdout.contains("Workspace doctor summary: blocking=0, warnings=2, fixed=0"),
        "{stdout}"
    );
    assert_eq!(
        fs::read_to_string(dir.join("warn.code-workspace")).unwrap(),
        "{\"folders\": [{\"path\": \"here\"}, {\"path\": \"here\"}, {\"path\": \"gone\"}]}\n"
    );

    fs::remove_file(dir.join("warn.code-workspace")).unwrap();
    fs::write(dir.join("bad.code-workspace"), "{ not json").unwrap();
    let blocked = output(&mut fixture.command(&["doctor"]));
    assert_eq!(blocked.status.code(), Some(2), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("Invalid JSON"));

    fs::write(
        dir.join("bad.code-workspace"),
        "{\"folders\": \"not a list\"}\n",
    )
    .unwrap();
    let blocked = output(&mut fixture.command(&["doctor"]));
    assert_eq!(blocked.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("'folders' must be a list"));
}

#[test]
fn doctor_fix_writes_to_symlink_target_and_keeps_the_link() {
    let fixture = WorkspaceFixture::new("");
    let dir = fixture.workspaces();
    fs::create_dir_all(dir.join("one")).unwrap();
    let target_dir = fixture.root.join("targets");
    fs::create_dir_all(&target_dir).unwrap();
    let target = target_dir.join("team-target.json");
    let duplicate = r#"{"path":"one"}"#;
    let original = format!("{{\"folders\":[{duplicate},{duplicate}]}}\n");
    let expected = format!("{{\"folders\":[{duplicate}]}}\n");
    fs::write(&target, &original).unwrap();
    let link = dir.join("team.code-workspace");
    symlink(&target, &link).unwrap();

    let result = output(&mut fixture.command(&["doctor", "--fix"]));
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    let metadata = fs::symlink_metadata(&link).unwrap();
    assert!(
        metadata.file_type().is_symlink(),
        "doctor --fix replaced the symbolic link with a file"
    );
    assert_eq!(fs::read_link(&link).unwrap(), target);
    assert_eq!(fs::read_to_string(&target).unwrap(), expected);
    assert_eq!(fs::read_dir(&target_dir).unwrap().count(), 1);
}

#[test]
fn doctor_fix_removes_only_duplicates_byte_preservingly_through_a_temp_file() {
    let fixture = WorkspaceFixture::new("");
    let dir = fixture.workspaces();
    fs::create_dir_all(dir.join("one")).unwrap();
    fs::create_dir_all(dir.join("two")).unwrap();
    let duplicate = r#"{ "path": "one", "name": "Duplicate" }"#;
    let original = format!(
        "{{\n  // keep this header\n  \"folders\": [\n    {{ \"path\": \"one\", \"name\": \"First\" }},\n    {duplicate}, // duplicate comment\n    {{\n      \"path\": \"two\",\n      \"custom\": \"unknown\"\n    }},\n  ],\n  \"settings\": {{ \"keep\": true }},\n  \"unknownTop\": [1, 2, 3],\n}}\n"
    );
    let expected = original.replacen(&format!("{duplicate},"), "", 1);
    let target = dir.join("team.code-workspace");
    fs::write(&target, &original).unwrap();
    let clean_path = dir.join("clean.code-workspace");
    let clean_bytes = b"{ \"folders\": [ { \"path\": \"one\" } ] }\n";
    fs::write(&clean_path, clean_bytes).unwrap();
    let before: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();

    let result = output(&mut fixture.command(&["doctor", "--fix"]));
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(stdout.contains("Removed duplicate folder target: one"));
    assert!(stdout.contains("Updated workspace file: team.code-workspace"));
    assert!(stdout.contains("Workspace doctor passed: fixed=1"));
    assert_eq!(fs::read_to_string(&target).unwrap(), expected);
    assert_eq!(fs::read(&clean_path).unwrap(), clean_bytes);
    let after: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(before.len(), after.len());
    let _ = fs::metadata(&target).unwrap().permissions().mode();
}
