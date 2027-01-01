//! Project login environment file loading for local commands and helpers.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::process::{Command, Output};

use tempfile::TempDir;

const DUMP_ENV: &str = "#!/bin/sh\nprintf 'A=[%s]\\nB=[%s]\\nC=[%s]\\nD=[%s]\\nE=[%s]\\nF=[%s]\\n' \"$CLI_ENV_A\" \"$CLI_ENV_B\" \"$CLI_ENV_C\" \"$CLI_ENV_D\" \"$CLI_ENV_EMPTY\" \"$CLI_ENV_EXPORT\"\n";

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

struct Trial {
    temp: TempDir,
    root: PathBuf,
    config: PathBuf,
    bin: PathBuf,
    home: PathBuf,
    state: PathBuf,
}

impl Trial {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("project");
        let config = root.join("deep/nested/config");
        let bin = base.join("bin");
        let home = base.join("home");
        let state = base.join("state");
        for path in [
            config.join("orchestration"),
            bin.clone(),
            home.join("xdg-config"),
            state.clone(),
        ] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(
            root.join("modules.yml"),
            "version: 1\ndefaults:\n  branch: master\nmodules: []\n",
        )
        .unwrap();
        for name in ["kontor-fleet", "kontor-dump"] {
            let path = bin.join(name);
            fs::write(&path, DUMP_ENV).unwrap();
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).unwrap();
        }
        let trial = Self {
            temp,
            root,
            config,
            bin,
            home,
            state,
        };
        trial.write_config(None);
        trial
    }

    fn write_config(&self, env_file: Option<&str>) {
        self.write_config_with_site(env_file, "https://example.atlassian.invalid");
    }

    fn write_config_with_site(&self, env_file: Option<&str>, site: &str) {
        let env_line = env_file.map_or_else(String::new, |path| {
            format!("    env_file: {}\n", serde_json::to_string(path).unwrap())
        });
        let text = format!(
            "schema_version: 1\nproject:\n  key: EXM\n  name: Example Project\n  repository_catalog: modules.yml\n  resource_roots:\n    project: example-org/example-project\n  worktree_layout: '.worktrees/<key-slug>/<module>'\n  tracker:\n    kind: jira\n    site: '{}'\n    project_key: EXM\n    key_pattern: '^EXM-[0-9]+$'\n  branch:\n    types: [feat, fix, docs, chore, refactor, test, perf, build, ci, releases]\n    pattern: '^(feat|fix)/EXM-<number>-<slug>$'\n    commit_pattern: '^EXM-<number> <summary>$'\n  forge:\n    base_branch: master\n  cli:\n    command: kontor\n    verbs: [git]\n    alias: demo\n{}",
            site.replace('\'', "''"),
            env_line
        );
        fs::write(self.config.join("orchestration/orchestration.yml"), text).unwrap();
    }

    fn write_env_file(&self, relative: &str, content: &[u8]) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn write_program(&self, body: &str) {
        let path = self.bin.join("kontor-fleet");
        fs::write(&path, body).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
    }

    fn project_state(&self) -> PathBuf {
        self.state.join("kontor/projects").join("1".repeat(64))
    }

    fn snapshot(&self, digest: &str) -> PathBuf {
        let snapshot = self.project_state().join("history").join(digest);
        fs::create_dir_all(snapshot.join("orchestration")).unwrap();
        fs::copy(
            self.config.join("orchestration/orchestration.yml"),
            snapshot.join("orchestration/orchestration.yml"),
        )
        .unwrap();
        snapshot
    }

    fn neutral(&self) -> PathBuf {
        let neutral = self.root.parent().unwrap().join("neutral");
        fs::create_dir_all(&neutral).unwrap();
        neutral
    }

    fn run_in(&self, cwd: &std::path::Path, args: &[&str]) -> Output {
        self.command().current_dir(cwd).args(args).output().unwrap()
    }

    fn command(&self) -> Command {
        let mut command = Command::new(binary());
        for (key, _) in std::env::vars_os() {
            let bytes = key.as_encoded_bytes();
            if bytes.starts_with(b"KONTOR_")
                || bytes.starts_with(b"JIRA_")
                || bytes.starts_with(b"CLI_ENV_")
                || bytes == b"COMPLETE"
            {
                command.env_remove(&key);
            }
        }
        command
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join("xdg-config"))
            .env("XDG_STATE_HOME", &self.state)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    fn register(&self) {
        let identity = kontor_config::verify_project(&self.config)
            .unwrap()
            .identity;
        let directory = self.state.join("kontor/projects").join(&identity);
        fs::create_dir_all(&directory).unwrap();
        let record = directory.join("source.json");
        fs::write(
            &record,
            serde_json::json!({
                "schema_version": 1,
                "config_dir": self.config.canonicalize().unwrap().to_str().unwrap(),
                "project": identity,
                "source": "local",
            })
            .to_string(),
        )
        .unwrap();
        let mut permissions = fs::metadata(&record).unwrap().permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(&record, permissions).unwrap();
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn assert_refused(output: &Output, expected: &[&str], forbidden: &[&str]) {
    assert_eq!(
        output.status.code(),
        Some(2),
        "stdout={:?} stderr={:?}",
        text(&output.stdout),
        text(&output.stderr)
    );
    assert!(output.stdout.is_empty(), "{:?}", text(&output.stdout));
    let error = text(&output.stderr);
    assert_eq!(error.lines().count(), 1, "{error:?}");
    assert!(error.contains("project.cli.env_file"), "{error}");
    for term in expected {
        assert!(error.contains(term), "missing {term:?} in {error:?}");
    }
    for term in forbidden {
        assert!(!error.contains(term), "leaked {term:?} in {error:?}");
    }
}

#[test]
fn local_command_loads_comments_export_quotes_spaces_empty_and_crlf() {
    let trial = Trial::new();
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file(
        "tools/cli.env",
        b"# comment\r\n\r\nCLI_ENV_A=plain\r\nexport CLI_ENV_EXPORT=exported\r\nCLI_ENV_B='one two'\r\nCLI_ENV_C=\" spaced value \"\r\nCLI_ENV_D=  padded  \r\nCLI_ENV_EMPTY=\r\n",
    );
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "A=[plain]\nB=[one two]\nC=[ spaced value ]\nD=[padded]\nE=[]\nF=[exported]\n"
    );
}

#[test]
fn invalid_lines_keys_and_duplicates_are_refused_with_line_and_key_only() {
    let trial = Trial::new();
    trial.write_config(Some("tools/cli.env"));
    for (content, expected, secret) in [
        (
            "CLI_ENV_A=ok\nMALFORMED LINE secret-value-123\n",
            vec!["line 2", "malformed line"],
            "secret-value-123",
        ),
        (
            "CLI_ENV_A=ok\n1BAD=key-secret-456\n",
            vec!["line 2", "1BAD"],
            "key-secret-456",
        ),
        (
            "CLI_ENV_A=first\nCLI_ENV_A=second-secret-789\n",
            vec!["line 2", "CLI_ENV_A", "duplicate"],
            "second-secret-789",
        ),
    ] {
        trial.write_env_file("tools/cli.env", content.as_bytes());
        let output = trial.run(&[
            "fleet",
            "show",
            "--config-dir",
            trial.config.to_str().unwrap(),
        ]);
        assert_refused(&output, &expected, &[secret, "A=["]);
    }
}

#[test]
fn path_validation_refuses_absolute_parent_backslash_control_and_wrong_shape() {
    let trial = Trial::new();
    let absolute = trial.root.join("outside.env").to_str().unwrap().to_owned();
    trial.write_env_file("outside.env", b"CLI_ENV_A=outside\n");
    fs::write(
        trial.root.parent().unwrap().join("outside.env"),
        b"CLI_ENV_A=parent-secret\n",
    )
    .unwrap();
    for (value, expected) in [
        (absolute.as_str(), "must be relative, not absolute"),
        ("../outside.env", "must not contain `..`"),
        ("tools\\cli.env", "must not contain a backslash"),
        ("tools/\u{1}cli.env", "must not contain control characters"),
        ("tools/./cli.env", "must not contain `.`"),
        ("tools//cli.env", "must contain only normal path components"),
    ] {
        trial.write_config(Some(value));
        let output = trial.run(&[
            "fleet",
            "show",
            "--config-dir",
            trial.config.to_str().unwrap(),
        ]);
        assert_refused(&output, &[expected], &["A=["]);
    }
    // A non-string setting is refused by name too.
    trial.write_config(None);
    let path = trial.config.join("orchestration/orchestration.yml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{text}    env_file: [tools/cli.env]\n")).unwrap();
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_refused(&output, &["relative path string"], &[]);
}

#[test]
fn file_validation_refuses_missing_directory_escape_oversized_non_utf8_and_unreadable() {
    let trial = Trial::new();
    trial.write_config(Some("tools/missing.env"));
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_refused(&output, &["does not exist or cannot be read"], &[]);

    trial.write_config(Some("tools/dir.env"));
    fs::create_dir_all(trial.root.join("tools/dir.env")).unwrap();
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_refused(&output, &["not a regular file"], &[]);

    trial.write_config(Some("tools/escape.env"));
    let outside = trial.temp.path().join("outside.env");
    fs::write(&outside, b"CLI_ENV_A=outside-secret-value\n").unwrap();
    symlink(&outside, trial.root.join("tools/escape.env")).unwrap();
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_refused(
        &output,
        &["escapes the project root"],
        &["outside-secret-value"],
    );

    trial.write_config(Some("tools/big.env"));
    let mut big = b"CLI_ENV_A=".to_vec();
    big.extend(std::iter::repeat_n(b'x', 1024 * 1024));
    trial.write_env_file("tools/big.env", &big);
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    let error = text(&output.stderr);
    assert_refused(&output, &["larger than", "1048576"], &[]);
    assert!(error.len() < 500, "{error}");

    trial.write_config(Some("tools/utf8.env"));
    trial.write_env_file("tools/utf8.env", b"\xff\xfe\n");
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_refused(&output, &["not valid UTF-8"], &[]);

    trial.write_config(Some("tools/unreadable.env"));
    let unreadable = trial.root.join("tools/unreadable.env");
    fs::write(&unreadable, b"CLI_ENV_A=hidden\n").unwrap();
    let mut permissions = fs::metadata(&unreadable).unwrap().permissions();
    permissions.set_mode(0o000);
    fs::set_permissions(&unreadable, permissions.clone()).unwrap();
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    permissions.set_mode(0o600);
    fs::set_permissions(&unreadable, permissions).unwrap();
    assert_refused(&output, &["cannot be read"], &["hidden"]);
}

#[test]
fn explicit_environment_wins_and_project_without_setting_is_unchanged() {
    let trial = Trial::new();
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file("tools/cli.env", b"CLI_ENV_A=file-a\nCLI_ENV_B=file-b\n");
    let mut command = trial.command();
    command.env("CLI_ENV_A", "explicit-a").args([
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "A=[explicit-a]\nB=[file-b]\nC=[]\nD=[]\nE=[]\nF=[]\n"
    );

    let mut empty = trial.command();
    empty.env("CLI_ENV_A", "").args([
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    let output = empty.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(
        text(&output.stdout).starts_with("A=[]\n"),
        "{}",
        text(&output.stdout)
    );

    let plain = Trial::new();
    plain.write_config(None);
    plain.write_env_file(".env", b"CLI_ENV_A=untracked-default\n");
    plain.write_env_file("tools/cli.env", b"CLI_ENV_A=untracked-tool\n");
    let output = plain.run(&[
        "fleet",
        "show",
        "--config-dir",
        plain.config.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "A=[]\nB=[]\nC=[]\nD=[]\nE=[]\nF=[]\n");
}

#[test]
fn jira_search_sees_env_file_and_explicit_email_wins() {
    let server = support::JiraServer::start(Vec::new());
    *server.state.expected_auth.lock().unwrap() = None;
    let trial = Trial::new();
    trial.write_config_with_site(Some("tools/cli.env"), &server.url);
    trial.write_env_file("tools/cli.env", b"JIRA_EMAIL=file-user@example.invalid\n");

    let output = trial.run(&[
        "jira",
        "search",
        "-q",
        "EXM-1",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    let error = text(&output.stderr);
    assert!(error.contains("JIRA_API_TOKEN is not set"), "{error}");
    assert!(!error.contains("JIRA_EMAIL is not set"), "{error}");
    assert!(server.requests().is_empty());

    let token = "file-token-secret-value";
    trial.write_env_file(
        "tools/cli.env",
        format!("JIRA_EMAIL=file-user@example.invalid\nJIRA_API_TOKEN={token}\n").as_bytes(),
    );
    let mut command = trial.command();
    command
        .env("JIRA_EMAIL", "explicit-user@example.invalid")
        .args([
            "jira",
            "search",
            "-q",
            "EXM-1",
            "--config-dir",
            trial.config.to_str().unwrap(),
        ]);
    let output = command.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        text(&output.stdout),
        text(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert!(!text(&output.stdout).contains(token));
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let expected = format!(
        "Basic {}",
        base64(&format!("explicit-user@example.invalid:{token}"))
    );
    assert_eq!(requests[0].auth.as_deref(), Some(expected.as_str()));
}

#[test]
fn help_completion_shell_init_and_project_init_never_load_a_broken_file() {
    let trial = Trial::new();
    trial.write_config(Some("tools/missing.env"));
    let config = trial.config.to_str().unwrap();

    let mut help = trial.command();
    help.env("KONTOR_CONFIG_DIR", config).args(["help", "jira"]);
    let output = help.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("kontor jira"));

    let mut completion = trial.command();
    completion
        .env("KONTOR_CONFIG_DIR", config)
        .env("KONTOR_COMPLETE", "fish")
        .arg("--")
        .args(["kontor", "jira", ""]);
    let output = completion.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));

    let mut shell_init = trial.command();
    shell_init.env("KONTOR_CONFIG_DIR", config).args([
        "shell-init",
        "--shell",
        "zsh",
        "--config-dir",
        config,
    ]);
    let output = shell_init.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("KONTOR_COMPLETE"));
    assert!(text(&output.stdout).contains("demo"));

    let destination = trial.root.parent().unwrap().join("fresh-config");
    let mut project_init = trial.command();
    project_init.env("KONTOR_CONFIG_DIR", config).args([
        "--tier",
        "operator",
        "project-init",
        "--config-dir",
        destination.to_str().unwrap(),
        "--preview",
        "true",
    ]);
    let output = project_init.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert!(!destination.exists());

    // A local operation with a selected folder does load the configured file.
    let output = trial.run(&["git-policy", "--config-dir", config]);
    assert_refused(&output, &["does not exist or cannot be read"], &[]);
}

#[test]
fn helper_receives_env_file_and_refuses_invalid_file_but_skips_without_selection() {
    let trial = Trial::new();
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file(
        "tools/cli.env",
        b"CLI_ENV_A=helper-value\nCLI_ENV_B=helper-b\n",
    );
    let mut command = trial.command();
    command
        .env("KONTOR_CONFIG_DIR", trial.config.to_str().unwrap())
        .arg("dump");
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("A=[helper-value]"));
    assert!(text(&output.stdout).contains("B=[helper-b]"));

    let mut explicit = trial.command();
    explicit
        .env("KONTOR_CONFIG_DIR", trial.config.to_str().unwrap())
        .env("CLI_ENV_A", "explicit-helper")
        .arg("dump");
    let output = explicit.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("A=[explicit-helper]"));

    let unselected = Trial::new();
    let output = unselected.run(&["dump"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "A=[]\nB=[]\nC=[]\nD=[]\nE=[]\nF=[]\n");

    trial.write_env_file(
        "tools/cli.env",
        b"CLI_ENV_A=ok\nCLI_ENV_A=helper-secret-999\n",
    );
    let mut broken = trial.command();
    broken
        .env("KONTOR_CONFIG_DIR", trial.config.to_str().unwrap())
        .arg("dump");
    let output = broken.output().unwrap();
    assert_refused(
        &output,
        &["line 2", "CLI_ENV_A", "duplicate"],
        &["helper-secret-999", "A=["],
    );
}

#[test]
fn config_selection_by_flag_environment_and_registered_folder_loads_the_file() {
    let trial = Trial::new();
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file("tools/cli.env", b"CLI_ENV_A=selected\n");
    let config = trial.config.to_str().unwrap();

    let flag = trial.run(&["fleet", "show", "--config-dir", config]);
    assert_eq!(flag.status.code(), Some(0), "{}", text(&flag.stderr));
    assert!(text(&flag.stdout).contains("A=[selected]"));

    let mut env = trial.command();
    env.env("KONTOR_CONFIG_DIR", config).args(["fleet", "show"]);
    let output = env.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("A=[selected]"));

    trial.register();
    let registered = trial.run(&["fleet", "show"]);
    assert_eq!(
        registered.status.code(),
        Some(0),
        "{}",
        text(&registered.stderr)
    );
    assert!(text(&registered.stdout).contains("A=[selected]"));
}

#[test]
fn project_root_is_found_by_walking_up_to_repository_catalog() {
    let trial = Trial::new();
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file("tools/cli.env", b"CLI_ENV_A=from-project-root\n");
    trial.write_env_file(
        "deep/nested/config/tools/cli.env",
        b"CLI_ENV_A=from-config-folder\n",
    );
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(
        text(&output.stdout).contains("A=[from-project-root]"),
        "{}",
        text(&output.stdout)
    );

    // Without project.repository_catalog no project root can be resolved.
    let path = trial.config.join("orchestration/orchestration.yml");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace("  repository_catalog: modules.yml\n", "");
    fs::write(&path, text).unwrap();
    let output = trial.run(&[
        "fleet",
        "show",
        "--config-dir",
        trial.config.to_str().unwrap(),
    ]);
    assert_refused(&output, &["repository_catalog"], &[]);
}

const DUMP_ENV_AND_ARGS: &str = "#!/bin/sh\nprintf 'A=[%s]\\n' \"$CLI_ENV_A\"\nfor part in \"$@\"; do printf '[%s]\\n' \"$part\"; done\n";

#[test]
fn saved_history_snapshot_skips_login_but_ordinary_config_keeps_it() {
    let trial = Trial::new();
    trial.write_program(DUMP_ENV_AND_ARGS);
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file("tools/cli.env", b"CLI_ENV_A=login-value\n");
    let snapshot = trial.snapshot(&"a".repeat(64));
    assert!(trial.root.join("modules.yml").is_file());
    assert!(!snapshot.starts_with(&trial.root));

    let selected = trial.project_state().join("selected");
    fs::write(&selected, format!("{}\n", snapshot.display())).unwrap();
    let selected_before = fs::read(&selected).unwrap();
    let neutral = trial.neutral();
    let private = trial.config.canonicalize().unwrap();
    let snapshot = snapshot.canonicalize().unwrap();
    let digest = "b".repeat(64);

    let cases: [(&str, Vec<&str>, String); 3] = [
        ("show", vec![], String::new()),
        (
            "result",
            vec!["--result", "result.json"],
            "[--result=result.json]\n".to_owned(),
        ),
        (
            "recover",
            vec!["--digest", digest.as_str(), "--label", "example.watcher"],
            format!("[--digest={digest}]\n[--label=example.watcher]\n"),
        ),
    ];
    for (action, tail, tail_output) in &cases {
        for (folder, expected_env, kind) in [
            (&private, "A=[login-value]", "private"),
            (&snapshot, "A=[]", "snapshot"),
        ] {
            let mut args = vec!["fleet", *action, "--config-dir", folder.to_str().unwrap()];
            args.extend(tail.iter().copied());
            let output = trial.run_in(&neutral, &args);
            assert_eq!(
                output.status.code(),
                Some(0),
                "{action} {kind}: {}",
                text(&output.stderr)
            );
            assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
            assert_eq!(
                text(&output.stdout),
                format!(
                    "{expected_env}\n[--config-dir={}]\n[{action}]\n{tail_output}",
                    folder.display()
                ),
                "{action} {kind}"
            );
        }
    }

    let mut env = trial.command();
    env.current_dir(&neutral)
        .env("KONTOR_CONFIG_DIR", &snapshot)
        .args(["fleet", "show"]);
    let output = env.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty());
    assert_eq!(
        text(&output.stdout),
        format!("A=[]\n[--config-dir={}]\n[show]\n", snapshot.display())
    );
    assert_eq!(fs::read(&selected).unwrap(), selected_before);
}

#[test]
fn saved_history_snapshot_preserves_helper_refusal_and_exit_status() {
    let trial = Trial::new();
    trial.write_program(
        "#!/bin/sh\nprintf 'A=[%s]\\n' \"$CLI_ENV_A\"\nprintf 'kontor-fleet refused.\\n' >&2\nexit 7\n",
    );
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file("tools/cli.env", b"CLI_ENV_A=login-value\n");
    let snapshot = trial.snapshot(&"d".repeat(64));
    let selected = trial.project_state().join("selected");
    fs::write(&selected, format!("{}\n", snapshot.display())).unwrap();
    let snapshot = snapshot.canonicalize().unwrap();
    let neutral = trial.neutral();
    let digest = "e".repeat(64);
    let cases: [(&str, Vec<&str>); 3] = [
        ("show", vec![]),
        ("result", vec!["--result", "result.json"]),
        ("recover", vec!["--digest", digest.as_str()]),
    ];
    for (action, tail) in cases {
        let mut args = vec!["fleet", action, "--config-dir", snapshot.to_str().unwrap()];
        args.extend(tail);
        let output = trial.run_in(&neutral, &args);
        assert_eq!(output.status.code(), Some(7), "{action}");
        assert_eq!(text(&output.stdout), "A=[]\n", "{action}");
        assert_eq!(text(&output.stderr), "kontor-fleet refused.\n", "{action}");
    }
}

#[test]
fn wrong_cwd_lookalike_and_outdated_snapshot_do_not_load_another_login() {
    let trial = Trial::new();
    trial.write_program(DUMP_ENV_AND_ARGS);
    trial.write_config(Some("tools/cli.env"));
    trial.write_env_file("tools/cli.env", b"CLI_ENV_A=private-login\n");
    let digest = "a".repeat(64);
    let snapshot = trial.snapshot(&digest);
    let selected = trial.project_state().join("selected");
    fs::write(&selected, format!("{}\n", snapshot.display())).unwrap();
    let base = trial.root.parent().unwrap();

    let absent = base.join("absent");
    let output = trial.run_in(
        base,
        &[
            "fleet",
            "recover",
            "--config-dir",
            absent.to_str().unwrap(),
            "--digest",
            digest.as_str(),
        ],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = text(&output.stderr);
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(
        error.contains("selected config folder does not exist or cannot be read"),
        "{error}"
    );
    assert!(!error.contains("project.cli.env_file"), "{error}");

    let output = trial.run_in(
        &trial.config,
        &["fleet", "recover", "--digest", digest.as_str()],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let error = text(&output.stderr);
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(
        error.contains("no registered project config folder"),
        "{error}"
    );
    assert!(!error.contains("private-login"), "{error}");

    let standing = "f".repeat(64);
    let output = trial.run_in(
        base,
        &[
            "fleet",
            "authorize-recovery",
            "--config-dir",
            snapshot.to_str().unwrap(),
            "--standing-sha256",
            standing.as_str(),
            "--binding-key",
            "team/example/make",
        ],
    );
    assert_refused(&output, &[], &["private-login"]);

    let newer = trial.snapshot(&"b".repeat(64));
    fs::write(&selected, format!("{}\n", newer.display())).unwrap();
    let lookalike_state = base.join("lookalike/kontor/projects").join("1".repeat(64));
    let lookalike = lookalike_state.join("history").join(&digest);
    fs::create_dir_all(lookalike.join("orchestration")).unwrap();
    fs::copy(
        trial.config.join("orchestration/orchestration.yml"),
        lookalike.join("orchestration/orchestration.yml"),
    )
    .unwrap();
    fs::write(
        lookalike_state.join("selected"),
        format!("{}\n", lookalike.display()),
    )
    .unwrap();
    for folder in [&snapshot, &lookalike] {
        let output = trial.run_in(
            base,
            &[
                "fleet",
                "recover",
                "--config-dir",
                folder.to_str().unwrap(),
                "--digest",
                digest.as_str(),
            ],
        );
        assert_refused(&output, &[], &["private-login"]);
    }
}

fn base64(input: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = input.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = chunk.get(1).copied().map(u32::from).unwrap_or(0);
        let third = chunk.get(2).copied().map(u32::from).unwrap_or(0);
        let triple = (first << 16) | (second << 8) | third;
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
