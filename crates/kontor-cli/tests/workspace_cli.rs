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

fn completion_values(fixture: &WorkspaceFixture, shell: &str, typed: &str) -> Vec<String> {
    let root_arg = format!("--project-root={}", fixture.root.display());
    let words = [
        "kontor",
        "workspace",
        "open",
        "--config-dir",
        fixture.config.to_str().unwrap(),
        root_arg.as_str(),
        typed,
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
    let mut values: Vec<String> = stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            if shell == "zsh" {
                line.split(':').next().unwrap_or(line).to_owned()
            } else {
                line.split('\t').next().unwrap_or(line).to_owned()
            }
        })
        .collect();
    values.sort_unstable();
    values
}

#[test]
fn completion_is_case_insensitive_for_non_ascii_prefixes() {
    let fixture = WorkspaceFixture::new("");
    fixture.add_workspace("Äpfel");
    fixture.add_workspace("Apfel");
    fixture.add_workspace("Ärger");
    for shell in ["zsh", "fish"] {
        assert_eq!(
            completion_values(&fixture, shell, "ä"),
            ["Äpfel", "Ärger"],
            "{shell}"
        );
        assert_eq!(
            completion_values(&fixture, shell, "ÄP"),
            ["Äpfel"],
            "{shell}"
        );
    }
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
fn list_and_open_completion_use_a_registered_config_folder_without_flag() {
    let fixture = WorkspaceFixture::new("");
    fixture.add_workspace("alpha");
    fixture.add_workspace("alpine");
    let state = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let identity = kontor_config::verify_project(&fixture.config)
        .unwrap()
        .identity;
    let record_dir = state.path().join("kontor/projects").join(&identity);
    fs::create_dir_all(&record_dir).unwrap();
    let record = record_dir.join("source.json");
    fs::write(
        &record,
        serde_json::json!({
            "schema_version": 1,
            "config_dir": fixture.config.canonicalize().unwrap(),
            "project": identity,
            "source": "local",
        })
        .to_string(),
    )
    .unwrap();
    let mut permissions = fs::metadata(&record).unwrap().permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(&record, permissions).unwrap();

    let mut list = clean_command();
    list.arg("workspace")
        .arg("list")
        .arg("--project-root")
        .arg(&fixture.root)
        .env("HOME", home.path())
        .env("XDG_STATE_HOME", state.path())
        .current_dir(&fixture.root);
    let listed = output(&mut list);
    assert!(
        listed.status.success(),
        "{listed:?} {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let stdout = String::from_utf8_lossy(&listed.stdout);
    assert!(
        stdout.contains("alpha") && stdout.contains("alpine"),
        "{stdout}"
    );

    for shell in ["zsh", "fish"] {
        let root_arg = fixture.root.display().to_string();
        let words = [
            "kontor",
            "workspace",
            "open",
            "--project-root",
            root_arg.as_str(),
            "al",
        ];
        let mut command = clean_command();
        command
            .env("KONTOR_COMPLETE", shell)
            .env("HOME", home.path())
            .env("XDG_STATE_HOME", state.path())
            .current_dir(&fixture.root)
            .arg("--")
            .args(words);
        if shell == "zsh" {
            command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
            command.env("_CLAP_IFS", "\n");
        }
        let result = output(&mut command);
        assert!(result.status.success(), "{shell}: {result:?}");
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
            "#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\nenv > '{}'\n",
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
        .env("CUSTOM_USER", "custom-user")
        .env("MYCOPY", "prefix-custom-secret-suffix")
        .env("JOINED_COPY", "prefix-custom-user:custom-secret-suffix")
        .env(
            "ENCODED_COPY",
            "prefix-Y3VzdG9tLXVzZXI6Y3VzdG9tLXNlY3JldA==-suffix",
        )
        .env("JIRACOPY", format!("prefix-{JIRA_TOKEN}-suffix"));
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
        "Y3VzdG9tLXVzZXI6Y3VzdG9tLXNlY3JldA==",
        JIRA_EMAIL,
    ] {
        assert!(
            !env_text.contains(forbidden),
            "child env leaked {forbidden}: {env_text}"
        );
    }
    for name in ["MYCOPY", "JOINED_COPY", "ENCODED_COPY", "JIRACOPY"] {
        assert!(
            !env_text
                .lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name} reached child: {env_text}"
        );
    }
}

#[test]
fn open_scrubs_confluence_and_ai_logins_from_child_environment() {
    let fixture = WorkspaceFixture::new(
        "  work_prompt:\n    user_env: ASMA_SYSTEM_USER\n    token_env: ASMA_AI_API_TOKEN\n",
    );
    fixture.add_workspace("team");
    let env_log = fixture.root.join("code-env.log");
    make_executable(
        &fixture.bin.join("code"),
        &format!("#!/bin/sh\nenv > '{}'\n", env_log.display()),
    );
    let ai_user = "ai-person@example.invalid";
    let ai_token = "ai-secret-token";
    let conf_joined = format!("confluence-person:{CONFLUENCE_TOKEN}");
    let conf_full_joined = format!("{CONFLUENCE_EMAIL}:{CONFLUENCE_TOKEN}");
    let conf_encoded = "Y29uZmx1ZW5jZS1wZXJzb246Y29uZmx1ZW5jZS1zZWNyZXQtdG9rZW4=";
    let conf_full_encoded =
        "Y29uZmx1ZW5jZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOmNvbmZsdWVuY2Utc2VjcmV0LXRva2Vu";
    let ai_joined = format!("ai-person:{ai_token}");
    let ai_full_joined = format!("{ai_user}:{ai_token}");
    let ai_encoded = "YWktcGVyc29uOmFpLXNlY3JldC10b2tlbg==";
    let ai_full_encoded = "YWktcGVyc29uQGV4YW1wbGUuaW52YWxpZDphaS1zZWNyZXQtdG9rZW4=";
    let jira_joined = format!("jira-person:{JIRA_TOKEN}");
    let jira_full_joined = format!("{JIRA_EMAIL}:{JIRA_TOKEN}");
    let jira_encoded = "amlyYS1wZXJzb246c2VjcmV0LXRva2Vu";
    let jira_full_encoded = "amlyYS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlY3JldC10b2tlbg==";
    let mut command = fixture.command(&["open", "--", "team"]);
    command
        .env("PATH", path_with(&fixture.bin))
        .env("JIRA_EMAIL", JIRA_EMAIL)
        .env("JIRA_API_TOKEN", JIRA_TOKEN)
        .env("JIRA_TOKEN", "bearer-secret")
        .env("ASMA_SYSTEM_USER", ai_user)
        .env("ASMA_AI_API_TOKEN", ai_token)
        .env("CONFLUENCE_API_EMAIL", CONFLUENCE_EMAIL)
        .env("CONFLUENCE_API_TOKEN", CONFLUENCE_TOKEN)
        .env("C_CONF_EXACT", CONFLUENCE_TOKEN)
        .env("C_CONF_MID", format!("pre{CONFLUENCE_TOKEN}post"))
        .env("C_CONF_PREFIX", format!("{CONFLUENCE_TOKEN}suffix"))
        .env("C_CONF_SUFFIX", format!("prefix{CONFLUENCE_TOKEN}"))
        .env("C_CONF_JOINED", format!("prefix-{conf_joined}-suffix"))
        .env(
            "C_CONF_FULL_JOINED",
            format!("prefix-{conf_full_joined}-suffix"),
        )
        .env("C_CONF_ENCODED", format!("prefix-{conf_encoded}-suffix"))
        .env(
            "C_CONF_FULL_ENCODED",
            format!("prefix-{conf_full_encoded}-suffix"),
        )
        .env(
            "C_CONF_BEARER",
            format!("prefix-Bearer {conf_encoded}-suffix"),
        )
        .env(
            "C_CONF_FULL_BEARER",
            format!("prefix-Bearer {conf_full_encoded}-suffix"),
        )
        .env(
            "C_CONF_BASIC",
            format!("prefix-Basic {conf_encoded}-suffix"),
        )
        .env(
            "C_CONF_FULL_BASIC",
            format!("prefix-Basic {conf_full_encoded}-suffix"),
        )
        .env("AI_MID", format!("pre{ai_token}post"))
        .env("AI_PREFIX", format!("{ai_token}suffix"))
        .env("AI_SUFFIX", format!("prefix{ai_token}"))
        .env("AI_JOINED", format!("prefix-{ai_joined}-suffix"))
        .env("AI_FULL_JOINED", format!("prefix-{ai_full_joined}-suffix"))
        .env("AI_ENCODED", format!("prefix-{ai_encoded}-suffix"))
        .env(
            "AI_FULL_ENCODED",
            format!("prefix-{ai_full_encoded}-suffix"),
        )
        .env("AI_BEARER", format!("prefix-Bearer {ai_encoded}-suffix"))
        .env("AI_BASIC", format!("prefix-Basic {ai_full_encoded}-suffix"))
        .env("JIRA_API_COPY", format!("pre{JIRA_TOKEN}post"))
        .env("JIRA_TOKEN_COPY", "prefix-bearer-secret-suffix")
        .env("JIRA_JOINED", format!("prefix-{jira_joined}-suffix"))
        .env(
            "JIRA_FULL_JOINED",
            format!("prefix-{jira_full_joined}-suffix"),
        )
        .env("JIRA_ENCODED", format!("prefix-{jira_encoded}-suffix"))
        .env(
            "JIRA_FULL_ENCODED",
            format!("prefix-{jira_full_encoded}-suffix"),
        )
        .env(
            "JIRA_BEARER",
            format!("prefix-Bearer {jira_encoded}-suffix"),
        )
        .env(
            "JIRA_BASIC",
            format!("prefix-Basic {jira_full_encoded}-suffix"),
        );
    let result = output(&mut command);
    assert!(result.status.success(), "{result:?}");
    let env_text = fs::read_to_string(&env_log).unwrap();
    for forbidden in [
        CONFLUENCE_TOKEN,
        CONFLUENCE_EMAIL,
        conf_joined.as_str(),
        conf_full_joined.as_str(),
        conf_encoded,
        conf_full_encoded,
        "Bearer Y29uZmx1ZW5jZS1wZXJzb246Y29uZmx1ZW5jZS1zZWNyZXQtdG9rZW4=",
        "Basic Y29uZmx1ZW5jZS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOmNvbmZsdWVuY2Utc2VjcmV0LXRva2Vu",
        ai_user,
        ai_token,
        ai_joined.as_str(),
        ai_full_joined.as_str(),
        ai_encoded,
        ai_full_encoded,
        "Bearer YWktcGVyc29uOmFpLXNlY3JldC10b2tlbg==",
        "Basic YWktcGVyc29uQGV4YW1wbGUuaW52YWxpZDphaS1zZWNyZXQtdG9rZW4=",
        JIRA_EMAIL,
        JIRA_TOKEN,
        "bearer-secret",
        jira_joined.as_str(),
        jira_full_joined.as_str(),
        jira_encoded,
        jira_full_encoded,
        "Bearer amlyYS1wZXJzb246c2VjcmV0LXRva2Vu",
        "Basic amlyYS1wZXJzb25AZXhhbXBsZS5pbnZhbGlkOnNlY3JldC10b2tlbg==",
    ] {
        assert!(
            !env_text.contains(forbidden),
            "child env leaked {forbidden}: {env_text}"
        );
    }
    for name in [
        "CONFLUENCE_API_EMAIL",
        "CONFLUENCE_API_TOKEN",
        "ASMA_SYSTEM_USER",
        "ASMA_AI_API_TOKEN",
        "JIRA_EMAIL",
        "JIRA_API_TOKEN",
        "JIRA_TOKEN",
        "C_CONF_EXACT",
        "C_CONF_MID",
        "C_CONF_PREFIX",
        "C_CONF_SUFFIX",
        "C_CONF_JOINED",
        "C_CONF_FULL_JOINED",
        "C_CONF_ENCODED",
        "C_CONF_FULL_ENCODED",
        "C_CONF_BEARER",
        "C_CONF_FULL_BEARER",
        "C_CONF_BASIC",
        "C_CONF_FULL_BASIC",
        "AI_MID",
        "AI_PREFIX",
        "AI_SUFFIX",
        "AI_JOINED",
        "AI_FULL_JOINED",
        "AI_ENCODED",
        "AI_FULL_ENCODED",
        "AI_BEARER",
        "AI_BASIC",
        "JIRA_API_COPY",
        "JIRA_TOKEN_COPY",
        "JIRA_JOINED",
        "JIRA_FULL_JOINED",
        "JIRA_ENCODED",
        "JIRA_FULL_ENCODED",
        "JIRA_BEARER",
        "JIRA_BASIC",
    ] {
        assert!(
            !env_text
                .lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name} reached child: {env_text}"
        );
    }

    let missing = format!("no{CONFLUENCE_EMAIL}such");
    let mut message_command = fixture.command(&["open", "--", &missing]);
    message_command
        .env("CONFLUENCE_API_EMAIL", CONFLUENCE_EMAIL)
        .env("CONFLUENCE_API_TOKEN", CONFLUENCE_TOKEN)
        .env("ASMA_SYSTEM_USER", ai_user)
        .env("ASMA_AI_API_TOKEN", ai_token);
    let message = output(&mut message_command);
    assert_eq!(message.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&message.stderr);
    assert!(
        stderr.contains(&format!("Workspace not found: {missing}")),
        "Confluence e-mail must stay readable: {stderr}"
    );
    assert!(!stderr.contains(CONFLUENCE_TOKEN), "{stderr}");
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
fn workspace_errors_and_messages_redact_configured_login_forms() {
    let fixture = WorkspaceFixture::new(
        "  work_prompt:\n    user_env: SERVICE_USER\n    token_env: SERVICE_TOKEN\n",
    );
    fixture.add_workspace("team");
    let joined = format!("service-person:{SERVICE_TOKEN}");
    let encoded = "c2VydmljZS1wZXJzb246c2VydmljZS10b2tlbg==";
    let run = |args: &[&str]| {
        let mut command = fixture.command(args);
        command
            .env("SERVICE_USER", SERVICE_USER)
            .env("SERVICE_TOKEN", SERVICE_TOKEN);
        output(&mut command)
    };
    let name = format!("no{SERVICE_TOKEN}such");
    let missing = run(&["open", "--", &name]);
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(
        stderr.contains("Workspace not found: no[redacted]such"),
        "{stderr}"
    );
    for secret in [SERVICE_TOKEN, joined.as_str(), encoded] {
        assert!(!stderr.contains(secret), "{stderr}");
    }

    fixture.add_workspace(&name);
    let listed = run(&["list"]);
    assert!(listed.status.success(), "{listed:?}");
    let stdout = String::from_utf8_lossy(&listed.stdout);
    assert!(stdout.contains("📄 no[redacted]such"), "{stdout}");
    for secret in [SERVICE_TOKEN, joined.as_str(), encoded] {
        assert!(!stdout.contains(secret), "{stdout}");
    }

    let token_name = format!("no{SERVICE_TOKEN}such");
    fixture.add_workspace(&token_name);
    for shell in ["zsh", "fish"] {
        let root_arg = format!("--project-root={}", fixture.root.display());
        let words = [
            "kontor",
            "workspace",
            "open",
            "--config-dir",
            fixture.config.to_str().unwrap(),
            root_arg.as_str(),
            "no",
        ];
        let mut command = clean_command();
        command
            .env("KONTOR_COMPLETE", shell)
            .env("SERVICE_USER", SERVICE_USER)
            .env("SERVICE_TOKEN", SERVICE_TOKEN);
        if shell == "zsh" {
            command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
            command.env("_CLAP_IFS", "\n");
        }
        command.arg("--").args(words);
        let completion = output(&mut command);
        assert!(completion.status.success(), "{shell}: {completion:?}");
        let stdout = String::from_utf8_lossy(&completion.stdout);
        assert!(stdout.contains("redacted"), "{shell}: {stdout}");
        for secret in [SERVICE_TOKEN, joined.as_str(), encoded] {
            assert!(!stdout.contains(secret), "{shell}: {stdout}");
        }
    }

    let doctor_fixture = WorkspaceFixture::new(
        "  work_prompt:\n    user_env: SERVICE_USER\n    token_env: SERVICE_TOKEN\n",
    );
    let doctor_dir = doctor_fixture.workspaces();
    fs::create_dir_all(&doctor_dir).unwrap();
    let doctor_file = doctor_dir.join("paths.code-workspace");
    fs::write(
        &doctor_file,
        format!("{{\"folders\":[{{\"path\":\"no{SERVICE_TOKEN}such\"}}]}}\n"),
    )
    .unwrap();
    let mut doctor_command = doctor_fixture.command(&["doctor"]);
    doctor_command
        .env("SERVICE_USER", SERVICE_USER)
        .env("SERVICE_TOKEN", SERVICE_TOKEN);
    let doctor = output(&mut doctor_command);
    assert_eq!(doctor.status.code(), Some(1), "{doctor:?}");
    let stdout = String::from_utf8_lossy(&doctor.stdout);
    assert!(
        stdout.contains("Missing path: no[redacted]such"),
        "{stdout}"
    );
    for secret in [SERVICE_TOKEN, joined.as_str(), encoded] {
        assert!(!stdout.contains(secret), "{stdout}");
    }
}

#[test]
fn doctor_blocks_deeply_nested_json_cleanly_without_touching_file() {
    let fixture = WorkspaceFixture::new("");
    let dir = fixture.workspaces();
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("deep.code-workspace");
    for depth in [3000usize, 60_000] {
        let text = format!(
            "{{\"folders\":[],\"x\":{}{}}}",
            "[".repeat(depth),
            "]".repeat(depth)
        );
        fs::write(&file, &text).unwrap();
        let result = output(&mut fixture.command(&["doctor"]));
        assert_eq!(result.status.code(), Some(2), "depth {depth}: {result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains("Invalid JSON"), "depth {depth}: {stderr}");
        assert!(stderr.contains("too deep"), "depth {depth}: {stderr}");
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
}

#[test]
fn doctor_accepts_big_integer_json_numbers() {
    let fixture = WorkspaceFixture::new("");
    let dir = fixture.workspaces();
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("numbers.code-workspace");
    let text = "{\"folders\":[],\"unknown\":12345678901234567890123456,\"negative\":-12345678901234567890123456,\"exponent\":1e400}\n";
    fs::write(&file, text).unwrap();
    let result = output(&mut fixture.command(&["doctor"]));
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("no issues found"),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn doctor_fix_counts_and_prints_only_after_a_successful_write() {
    let fixture = WorkspaceFixture::new("");
    let dir = fixture.workspaces();
    fs::create_dir_all(dir.join("one")).unwrap();
    let file = dir.join("team.code-workspace");
    let original = "{\"folders\":[{\"path\":\"one\"},{\"path\":\"one\"}]}\n";
    fs::write(&file, original).unwrap();
    let before: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let result = output(&mut fixture.command(&["doctor", "--fix"]));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("Failed to update workspace file"),
        "{stderr}"
    );
    assert!(
        !stdout.contains("Removed duplicate folder target"),
        "{stdout}"
    );
    assert!(!stdout.contains("fixed=1"), "{stdout}");
    assert!(stdout.contains("blocking=1"), "{stdout}");
    assert!(stdout.contains("fixed=0"), "{stdout}");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    let after: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(before.len(), after.len());
}

#[test]
fn workspace_commands_refuse_a_symlinked_workspaces_folder() {
    for nested in [false, true] {
        let fixture = if nested {
            WorkspaceFixture::new("  workspaces: custom/ws\n")
        } else {
            WorkspaceFixture::new("")
        };
        let outside = fixture._temp.path().join("outside");
        let outside_ws = if nested {
            outside.join("ws")
        } else {
            outside.clone()
        };
        fs::create_dir_all(outside_ws.join("one")).unwrap();
        let outside_file = outside_ws.join("team.code-workspace");
        let original = "{\"folders\":[{\"path\":\"one\"},{\"path\":\"one\"}]}\n";
        fs::write(&outside_file, original).unwrap();
        if nested {
            symlink(&outside, fixture.root.join("custom")).unwrap();
        } else {
            symlink(&outside, fixture.workspaces()).unwrap();
        }
        let marker = fixture.root.join("code-was-run");
        make_executable(
            &fixture.bin.join("code"),
            &format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        );
        for args in [
            vec!["list"],
            vec!["open", "--", "team"],
            vec!["doctor"],
            vec!["doctor", "--fix"],
        ] {
            let mut command = fixture.command(&args);
            command.env("PATH", path_with(&fixture.bin));
            let result = output(&mut command);
            assert_eq!(
                result.status.code(),
                Some(2),
                "nested={nested} {args:?}: {result:?}"
            );
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(
                stderr.contains("symbolic link"),
                "nested={nested} {args:?}: {stderr}"
            );
            assert!(
                !String::from_utf8_lossy(&result.stdout).contains("team"),
                "nested={nested} {args:?}: {result:?}"
            );
            assert!(!marker.exists(), "code ran for symlinked folder");
            assert_eq!(fs::read_to_string(&outside_file).unwrap(), original);
            assert_eq!(fs::read_dir(&outside_ws).unwrap().count(), 2);
        }
    }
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
