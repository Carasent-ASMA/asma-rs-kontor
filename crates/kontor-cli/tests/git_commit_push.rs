//! Push behavior for `kontor git commit`: remote selection, explicit refspecs,
//! upstream repair, protected and branch policy, failures and output hygiene.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::Path;
use std::process::Command;

use support::*;

fn feature(module: &Path) {
    git(module, &["switch", "-q", "-c", "feat/EXM-20-push"]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn wrapper_logging_args() -> &'static str {
    r#"
if cmd == "push":
    with open(os.environ["KONTOR_TEST_ARGS_LOG"], "a") as f:
        f.write(cmd + " " + " ".join(args) + "\n")
"#
}

fn push_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.starts_with("push "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn push_uses_explicit_refspec_sets_upstream_and_ignores_same_name_tag() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    let base = head(&module);
    git(&module, &["tag", "feat/EXM-20-push", &base]);
    staged(&module, "push me\n");
    let wrapper = install_wrapper(&fixture, wrapper_logging_args());
    let log = fixture.temp.path().join("git-args.log");
    let mut command = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &["-m", "feat: Push now", "--push"],
    );
    command.env("KONTOR_TEST_ARGS_LOG", &log);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Push target: origin -> refs/heads/feat/EXM-20-push"),
        "{text}"
    );
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-20-push"),
        "{text}"
    );
    let lines = push_lines(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("push --set-upstream origin HEAD:refs/heads/feat/EXM-20-push"),
        "{}",
        lines[0]
    );
    assert!(!lines[0].contains("--force"), "{}", lines[0]);
    assert!(!lines[0].contains("--no-verify"), "{}", lines[0]);
    assert!(!lines[0].contains("--mirror"), "{}", lines[0]);
    let origin = fixture.origin("shared/one");
    assert_eq!(
        git(&origin, &["rev-parse", "refs/heads/feat/EXM-20-push"]),
        head(&module)
    );
    assert!(
        git_try(
            &origin,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/tags/feat/EXM-20-push"
            ]
        )
        .status
        .code()
            != Some(0),
        "the local tag was not pushed"
    );
    assert_eq!(
        git(&module, &["rev-parse", "refs/tags/feat/EXM-20-push"]),
        base
    );
    assert_eq!(
        git(
            &module,
            &["config", "--get", "branch.feat/EXM-20-push.remote"]
        ),
        "origin"
    );
    assert_eq!(
        git(
            &module,
            &["config", "--get", "branch.feat/EXM-20-push.merge"]
        ),
        "refs/heads/feat/EXM-20-push"
    );
}

#[test]
fn readable_upstream_does_not_add_set_upstream_again() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "first\n");
    let output = commit(&fixture, &module, &["-m", "feat: First", "--push"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));

    staged(&module, "second\n");
    let wrapper = install_wrapper(&fixture, wrapper_logging_args());
    let log = fixture.temp.path().join("git-args.log");
    let mut command = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &["-m", "feat: Second", "--push"],
    );
    command.env("KONTOR_TEST_ARGS_LOG", &log);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let lines = push_lines(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("push origin HEAD:refs/heads/feat/EXM-20-push"),
        "{}",
        lines[0]
    );
    assert!(!lines[0].contains("--set-upstream"), "{}", lines[0]);
}

#[test]
fn push_only_publishes_unpublished_commit_and_clean_pending_nothing_exits_zero() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "committed locally\n");
    git(&module, &["commit", "-qm", "feat: Local commit"]);
    let local = head(&module);
    let output = commit(&fixture, &module, &["--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("Commit: {local} feat: Local commit")),
        "{text}"
    );
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-20-push"),
        "{text}"
    );
    assert_eq!(head(&module), local);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-20-push"]
        ),
        local
    );
    assert_eq!(
        git(
            &module,
            &["config", "--get", "branch.feat/EXM-20-push.remote"]
        ),
        "origin"
    );

    let refs_before = refs_snapshot(&module);
    let remote_before = git(
        &fixture.origin("shared/one"),
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    let output = commit(&fixture, &module, &["--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("No new changes to commit and nothing pending push"),
        "{text}"
    );
    assert!(!text.contains("Pushed:"), "{text}");
    assert_eq!(refs_snapshot(&module), refs_before);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["for-each-ref", "--format=%(refname) %(objectname)"]
        ),
        remote_before
    );
}

#[test]
fn push_only_with_tracking_ref_missing_adds_set_upstream() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "committed locally\n");
    git(&module, &["commit", "-qm", "feat: Local commit"]);
    git(
        &module,
        &["config", "branch.feat/EXM-20-push.remote", "origin"],
    );
    git(
        &module,
        &[
            "config",
            "branch.feat/EXM-20-push.merge",
            "refs/heads/feat/EXM-20-push",
        ],
    );
    let wrapper = install_wrapper(&fixture, wrapper_logging_args());
    let log = fixture.temp.path().join("git-args.log");
    let mut command = commit_command_with_path(&fixture, &module, &wrapper, &["--push"]);
    command.env("KONTOR_TEST_ARGS_LOG", &log);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let lines = push_lines(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("--set-upstream"), "{}", lines[0]);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-20-push"]
        ),
        head(&module)
    );
}

#[test]
fn no_remote_refuses_push_before_any_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "no remote\n");
    git(&module, &["remote", "remove", "origin"]);
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: No remote", "--push"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("no named git remote"), "{text}");
    assert!(!text.contains("Commit: "), "{text}");
    assert_eq!(head(&module), head_before);
    assert_eq!(index_bytes(&module), index_before);
}

#[test]
fn protected_branch_is_refused_until_allowed_and_notice_is_in_message() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    staged(&module, "protected\n");
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: On master", "--push"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("protected"), "{text}");
    assert!(text.contains("--allow-protected-push"), "{text}");
    assert_eq!(head(&module), head_before);
    assert_eq!(index_bytes(&module), index_before);

    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: On master", "--push", "--allow-protected-push"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/master"]
        ),
        head(&module)
    );
    assert!(commit_message(&module).contains("[ASMA-POLICY] --allow-protected-push"));
}

#[test]
fn invalid_branch_names_refuse_push_before_commit_and_release_branch_is_allowed() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    for (name, expected) in [
        ("feature/no-key", "branch_"),
        ("feat/EXM-1-Bad_Slug", "branch_slug_invalid"),
        ("feat/OTH-2-wrong-project", "branch_binding_mismatch"),
    ] {
        git(&module, &["switch", "-q", "-c", name]);
        staged(&module, "invalid branch\n");
        let head_before = head(&module);
        let index_before = index_bytes(&module);
        let output = commit(&fixture, &module, &["-m", "feat: Invalid branch", "--push"]);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{name}: {text}");
        assert!(text.contains("Push blocked by policy"), "{name}: {text}");
        assert!(text.contains(expected), "{name}: {text}");
        assert!(!text.contains("Commit: "), "{name}: {text}");
        assert_eq!(head(&module), head_before, "{name}");
        assert_eq!(index_bytes(&module), index_before, "{name}");
        git(&module, &["reset", "-q", "--hard", "master"]);
        git(&module, &["clean", "-qfd"]);
    }

    git(&module, &["switch", "-q", "-c", "releases/v1.2.3"]);
    staged(&module, "release\n");
    let output = commit(&fixture, &module, &["-m", "feat: Release branch", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/releases/v1.2.3"]
        ),
        head(&module)
    );
}

#[test]
fn unreadable_upstream_refuses_before_commit() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "unreadable\n");
    git(
        &module,
        &["config", "branch.feat/EXM-20-push.remote", "origin"],
    );
    git(
        &module,
        &[
            "config",
            "branch.feat/EXM-20-push.merge",
            "refs/heads/feat/EXM-20-push",
        ],
    );
    let ref_path = git_path(&module, "refs/remotes/origin/feat/EXM-20-push");
    fs::create_dir_all(ref_path.parent().unwrap()).unwrap();
    fs::write(&ref_path, "not-a-sha\n").unwrap();
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: Unreadable", "--push"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Cannot establish the push state"), "{text}");
    assert!(text.contains("unreadable upstream"), "{text}");
    assert_eq!(head(&module), head_before);
    assert_eq!(index_bytes(&module), index_before);
}

#[test]
fn remote_moved_on_keeps_local_commit_and_gives_continue_instructions() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "first\n");
    let output = commit(&fixture, &module, &["-m", "feat: First", "--push"]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));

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
    git(&other, &["config", "user.name", "Other"]);
    git(&other, &["config", "user.email", "other@example.com"]);
    git(&other, &["switch", "-q", "feat/EXM-20-push"]);
    write_file(&other, "tracked.txt", "remote change\n");
    git(&other, &["add", "tracked.txt"]);
    git(&other, &["commit", "-qm", "remote change"]);
    git(&other, &["push", "-q", "origin", "feat/EXM-20-push"]);
    let remote_head = head(&other);

    staged(&module, "local change\n");
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Local after remote moved", "--push"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("moved on"), "{text}");
    assert!(text.contains("is kept locally"), "{text}");
    assert!(text.contains("fetch"), "{text}");
    assert!(text.contains("rebase"), "{text}");
    assert!(text.contains("then push again"), "{text}");
    assert!(text.contains(&remote_head), "{text}");
    assert_eq!(commit_message(&module), "feat: Local after remote moved");
    assert_eq!(
        git(&origin, &["rev-parse", "refs/heads/feat/EXM-20-push"]),
        remote_head
    );
}

#[test]
fn mirror_remote_gets_mirror_override_for_its_branch_push() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "mirror\n");
    git(&module, &["config", "remote.origin.mirror", "true"]);
    let wrapper = install_wrapper(&fixture, wrapper_logging_args());
    let log = fixture.temp.path().join("git-args.log");
    let mut command = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &["-m", "feat: Mirror", "--push"],
    );
    command.env("KONTOR_TEST_ARGS_LOG", &log);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let lines = push_lines(&log);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("-c remote.origin.mirror=false push"),
        "{}",
        lines[0]
    );
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-20-push"]
        ),
        head(&module)
    );
}

fn env_logging_wrapper() -> &'static str {
    r#"
if cmd == "push":
    with open(os.environ["KONTOR_TEST_ENV_LOG"], "w") as f:
        f.write("SSH=" + os.environ.get("GIT_SSH_COMMAND", "<unset>") + "\n")
        f.write("SSH_ENV=" + os.environ.get("GIT_SSH", "<unset>") + "\n")
        f.write("PROMPT=" + os.environ.get("GIT_TERMINAL_PROMPT", "<unset>") + "\n")
        f.write("JIRA=" + ",".join(sorted(k for k in os.environ if k.startswith("JIRA_"))) + "\n")
"#
}

fn run_push_with_env_log(
    fixture: &Fixture,
    module: &Path,
    wrapper: &Path,
    log: &Path,
    extra_env: &[(&str, &str)],
) -> std::process::Output {
    let mut command = commit_command_with_path(
        fixture,
        module,
        wrapper,
        &["-m", "feat: Keepalive", "--push"],
    );
    command.env("KONTOR_TEST_ENV_LOG", log);
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command.output().unwrap()
}

#[test]
fn ssh_keepalive_defaults_and_respects_user_ssh_choice() {
    let keepalive = "ssh -o ServerAliveInterval=20 -o ServerAliveCountMax=30 -o TCPKeepAlive=yes";

    // Default: no user SSH setting, no terminal -> keepalive and prompt disabled.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "default ssh\n");
    let wrapper = install_wrapper(&fixture, env_logging_wrapper());
    let log = fixture.temp.path().join("push-env.log");
    let output = run_push_with_env_log(&fixture, &module, &wrapper, &log, &[]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let env = fs::read_to_string(&log).unwrap();
    assert!(env.contains(&format!("SSH={keepalive}")), "{env}");
    assert!(env.contains("PROMPT=0"), "{env}");
    assert!(env.contains("JIRA=\n"), "{env}");

    // User GIT_SSH_COMMAND is never overridden.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "custom ssh command\n");
    let wrapper = install_wrapper(&fixture, env_logging_wrapper());
    let log = fixture.temp.path().join("push-env.log");
    let output = run_push_with_env_log(
        &fixture,
        &module,
        &wrapper,
        &log,
        &[("GIT_SSH_COMMAND", "ssh -i custom-key")],
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let env = fs::read_to_string(&log).unwrap();
    assert!(env.contains("SSH=ssh -i custom-key"), "{env}");

    // User GIT_SSH is never overridden.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "custom git ssh\n");
    let wrapper = install_wrapper(&fixture, env_logging_wrapper());
    let log = fixture.temp.path().join("push-env.log");
    let output = run_push_with_env_log(
        &fixture,
        &module,
        &wrapper,
        &log,
        &[("GIT_SSH", "/usr/bin/ssh")],
    );
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let env = fs::read_to_string(&log).unwrap();
    assert!(env.contains("SSH=<unset>"), "{env}");
    assert!(env.contains("SSH_ENV=/usr/bin/ssh"), "{env}");

    // A repository core.sshCommand is never overridden.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "configured ssh\n");
    git(&module, &["config", "core.sshCommand", "ssh -i repo-key"]);
    let wrapper = install_wrapper(&fixture, env_logging_wrapper());
    let log = fixture.temp.path().join("push-env.log");
    let output = run_push_with_env_log(&fixture, &module, &wrapper, &log, &[]);
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    let env = fs::read_to_string(&log).unwrap();
    assert!(env.contains("SSH=<unset>"), "{env}");
}

#[test]
fn remote_hook_rejection_keeps_commit_and_prints_retry_command() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "rejected by remote\n");
    let origin = fixture.origin("shared/one");
    install_hook(
        &origin,
        "pre-receive",
        "echo 'policy declined' >&2\nexit 1\n",
    );
    let output = commit(&fixture, &module, &["-m", "feat: Remote rejects", "--push"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Push failed for origin -> refs/heads/feat/EXM-20-push"),
        "{text}"
    );
    assert!(text.contains("is kept locally"), "{text}");
    assert!(text.contains("Next: fix the push failure"), "{text}");
    assert!(text.contains("HEAD:refs/heads/feat/EXM-20-push"), "{text}");
    assert!(!text.contains("moved on"), "{text}");
    assert_eq!(commit_message(&module), "feat: Remote rejects");
    assert!(
        git_try(
            &origin,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/feat/EXM-20-push"
            ]
        )
        .status
        .code()
            != Some(0)
    );
}

#[test]
fn push_remotes_follow_remote_configuration_and_dedupe_push_urls() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "two remotes\n");
    let backup = fixture.temp.path().join("backup.git");
    fs::create_dir_all(&backup).unwrap();
    git(&backup, &["init", "-q", "--bare", "-b", "master"]);
    git(
        &module,
        &["remote", "add", "backup", backup.to_str().unwrap()],
    );
    let output = commit(&fixture, &module, &["-m", "feat: Two remotes", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Push target: origin -> refs/heads/feat/EXM-20-push"),
        "{text}"
    );
    assert!(
        text.contains("Push target: backup -> refs/heads/feat/EXM-20-push"),
        "{text}"
    );
    assert_eq!(
        git(&backup, &["rev-parse", "refs/heads/feat/EXM-20-push"]),
        head(&module)
    );

    // A backup remote with the same push URL as origin is not pushed twice.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "duplicate url\n");
    let origin = fixture.origin("shared/one");
    git(
        &module,
        &["remote", "add", "mirror-copy", origin.to_str().unwrap()],
    );
    let wrapper = install_wrapper(&fixture, wrapper_logging_args());
    let log = fixture.temp.path().join("git-args.log");
    let mut command = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &["-m", "feat: Dedupe", "--push"],
    );
    command.env("KONTOR_TEST_ARGS_LOG", &log);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", combined(&output));
    assert_eq!(push_lines(&log).len(), 1, "{:?}", push_lines(&log));
}

#[test]
fn credentials_in_remote_url_and_git_output_are_redacted() {
    // Dry run with verbose must not print the remote URL password from config.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "dry redact\n");
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "https://user:supersecret@example.invalid/org/one.git",
        ],
    );
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Redact dry", "--push", "--dry-run", "--verbose"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("supersecret"), "{text}");
    assert!(!text.contains("user:supersecret"), "{text}");

    // Captured push error (non-terminal, non-verbose) is redacted.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "error redact\n");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "push":
    sys.stderr.write("fatal: unable to access 'https://user:supersecret@example.invalid/org/one.git': rejected\n")
    sys.exit(128)
"#,
    );
    let mut command = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &["-m", "feat: Redact error", "--push"],
    );
    command.env("PATH", path_with_wrapper(&wrapper));
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("supersecret"), "{text}");
    assert!(
        text.contains("https://***@example.invalid/org/one.git"),
        "{text}"
    );
    assert!(text.contains("Commit:"), "{text}");

    // Streamed verbose push output is also redacted incrementally.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module);
    staged(&module, "-stream redact\n");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "push":
    sys.stderr.write("fatal: unable to access 'https://user:anothersecret@example.invalid/org/one.git': rejected\n")
    sys.exit(128)
"#,
    );
    let output = commit_command_with_path(
        &fixture,
        &module,
        &wrapper,
        &["-m", "feat: Redact stream", "--push", "--verbose"],
    )
    .output()
    .unwrap();
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("anothersecret"), "{text}");
    assert!(
        text.contains("https://***@example.invalid/org/one.git"),
        "{text}"
    );
}

#[test]
fn command_usage_omits_multi_repo_and_auto_options() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let mut command = Command::new(binary());
    command
        .current_dir(&module)
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .args(["git", "commit", "--help"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert!(output.status.success(), "{text}");
    for option in [
        "--message",
        "--include-unstaged",
        "--include-untracked",
        "--push",
        "--allow-protected-push",
        "--without-attestation",
        "--skip-jira-key",
        "--force-release",
        "--skip-build",
        "--dry-run",
        "--verbose",
        "--show-commands",
        "--repo",
    ] {
        assert!(text.contains(option), "missing {option} in help:\n{text}");
    }
    for option in [
        "--auto",
        "--pull",
        "--create-pr",
        "--transition",
        "--with-dependents",
    ] {
        assert!(
            !text.contains(option),
            "unexpected {option} in help:\n{text}"
        );
    }
}
