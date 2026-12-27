//! `kontor acp` and `kontor acpupr`: thin auto-commit wrappers over the same
//! commit flow, their options, markers, help and completion.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};
use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn transition(id: &str, name: &str, to_status: &str) -> Value {
    json!({"id": id, "name": name, "to": {"name": to_status}})
}

fn run_completion(mut command: std::process::Command, shell: &str, words: &[&str]) -> Vec<String> {
    command.env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
        command.env("_CLAP_IFS", "\n");
    }
    command.arg("--").args(words);
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{shell} completion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{shell} completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let separator = if shell == "zsh" { ':' } else { '\t' };
            line.split_once(separator)
                .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
        })
        .collect()
}

#[test]
fn acp_auto_commits_pushes_and_selects_repo_from_workspace_root() {
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    let _other = fixture.module("shared/two");
    feature(&module, "feat/EXM-80-acp");
    staged(&module, "acp staged\n");
    write_file(&module, "untracked.txt", "untracked\n");
    service.set_content("feat: ACP generated");
    let output = run_auto_top(
        &fixture,
        &fixture.root,
        "acp",
        &["--repo", "shared/one"],
        &auto_envs(),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Commit message:"), "{text}");
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-80-acp"),
        "{text}"
    );
    assert_eq!(commit_message(&module), "feat: EXM-80 ACP generated");
    assert_eq!(commit_name_strings(&module), ["tracked.txt"]);
    assert_eq!(
        remote_ref(&fixture.origin("shared/one"), "refs/heads/feat/EXM-80-acp"),
        Some(head(&module))
    );
    let status = status(&module);
    assert!(status.contains("?? untracked.txt"), "{text}");
    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    let body = requests[0].json_body();
    let prompt = body["prompt"].as_str().unwrap();
    assert!(prompt.contains("- tracked.txt"), "{prompt}");
    assert!(!prompt.contains("untracked.txt"), "{prompt}");
}

#[test]
fn acpupr_always_includes_untracked_and_creates_pull_request() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    feature(&module, "feat/EXM-81-pr");
    staged(&module, "pr tracked\n");
    write_file(&module, "new-file.txt", "pr untracked\n");
    service.set_content("feat: PR generated");
    let mut command = gh.command(&fixture, &module);
    for (key, value) in auto_envs() {
        command.env(key, value);
    }
    command
        .arg("acpupr")
        .arg("--repo")
        .arg("shared/one")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "feat: EXM-81 PR generated");
    let mut names = commit_name_strings(&module);
    names.sort();
    assert_eq!(names, ["new-file.txt", "tracked.txt"]);
    assert_eq!(service.requests().len(), 1);
    assert_eq!(
        remote_ref(&fixture.origin("shared/one"), "refs/heads/feat/EXM-81-pr"),
        Some(head(&module))
    );
    let create = gh
        .invocations()
        .into_iter()
        .find(|call| {
            call.argv
                .starts_with(&["pr".to_owned(), "create".to_owned()])
        })
        .expect("acpupr created a PR");
    assert!(
        create
            .argv
            .windows(2)
            .any(|pair| pair == ["--head", "feat/EXM-81-pr"]),
        "{:?}",
        create.argv
    );
}

#[test]
fn acpupr_dry_run_previews_pull_and_include_untracked_without_changes() {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let module = fixture.module("shared/one");
    use_github_origin(&module, &fixture, "example/one");
    feature(&module, "feat/EXM-82-pr-dry");
    staged(&module, "dry tracked\n");
    write_file(&module, "dry-untracked.txt", "dry untracked\n");
    let before = head(&module);
    let status_before = status(&module);
    let mut command = gh.command(&fixture, &module);
    command
        .arg("acpupr")
        .arg("--repo")
        .arg("shared/one")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args(["--pull", "--dry-run", "--auto-provider", "heuristic"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains(" pull"), "{text}");
    assert!(text.contains("Selected files (2):"), "{text}");
    assert!(text.contains("dry-untracked.txt"), "{text}");
    assert!(text.contains("Dry run complete"), "{text}");
    assert!(text.contains("PR target: example/one"), "{text}");
    assert_eq!(head(&module), before);
    assert_eq!(status(&module), status_before);
    let invocations = gh.invocations();
    assert!(
        invocations.iter().all(|call| {
            call.argv.first().map(String::as_str) != Some("pr")
                || call.argv.get(1).map(String::as_str) == Some("list")
        }),
        "dry run only reads existing PR state: {invocations:?}"
    );
    assert!(
        !invocations.iter().any(|call| call
            .argv
            .starts_with(&["pr".to_owned(), "create".to_owned()])),
        "dry run created a PR"
    );
}

#[test]
fn acp_flags_build_markers_and_protected_notice() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-83-markers");
    staged(&module, "markers\n");
    let dry = run_auto_top(
        &fixture,
        &module,
        "acp",
        &[
            "--repo",
            "shared/one",
            "--auto-provider",
            "heuristic",
            "--keep-branch",
            "--dry-run",
        ],
        &[],
    );
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(text.contains("Dry run complete"), "{text}");

    let output = run_auto_top(
        &fixture,
        &module,
        "acp",
        &[
            "--repo",
            "shared/one",
            "--auto-provider",
            "heuristic",
            "--allow-protected-push",
            "--skip-jira-key",
            "--force-release",
            "--skip-build",
            "--close-source-branch",
        ],
        &[],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let message = commit_message(&module);
    assert!(message.contains("--skip-jira-key"), "{message}");
    assert!(message.contains("--force-release"), "{message}");
    assert!(message.contains("[skip build]"), "{message}");
    assert!(
        message.contains("[EXM-POLICY] --allow-protected-push was used"),
        "{message}"
    );
}

#[test]
fn acp_and_acpupr_help_expose_the_required_options_only() {
    let fixture = Fixture::new(&["shared/one"]);
    let acp = fixture
        .command(&fixture.root)
        .args(["acp", "--help"])
        .output()
        .unwrap();
    assert!(acp.status.success());
    let acp_text = combined(&acp);
    for option in [
        "--repo",
        "--auto-provider",
        "--allow-protected-push",
        "--include-unstaged",
        "--include-untracked",
        "--pull",
        "--print-prompt",
        "--skip-jira-key",
        "--force-release",
        "--create-pr",
        "--close-source-branch",
        "--keep-branch",
        "--force",
        "--transition",
        "--dry-run",
        "--skip-build",
        "--config-dir",
        "--project-root",
    ] {
        assert!(
            acp_text.contains(option),
            "acp help missing {option}: {acp_text}"
        );
    }
    let acpupr = fixture
        .command(&fixture.root)
        .args(["acpupr", "--help"])
        .output()
        .unwrap();
    assert!(acpupr.status.success());
    let acpupr_text = combined(&acpupr);
    for option in [
        "--repo",
        "--auto-provider",
        "--allow-protected-push",
        "--include-unstaged",
        "--print-prompt",
        "--force-release",
        "--transition",
        "--pull",
        "--dry-run",
        "--skip-build",
        "--config-dir",
        "--project-root",
    ] {
        assert!(
            acpupr_text.contains(option),
            "acpupr help missing {option}: {acpupr_text}"
        );
    }
    for forbidden in ["--print-curl", "--print-json-body"] {
        assert!(!acp_text.contains(forbidden), "{forbidden} in acp");
        assert!(!acpupr_text.contains(forbidden), "{forbidden} in acpupr");
    }
}

#[test]
fn completion_offers_repo_and_transition_for_acp_acpupr_and_git_commit() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-84",
        "Bug",
        "Completion issue",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_transitions(
        "EXM-84",
        vec![transition("31", "Start Development", "In Progress")],
    );
    let fixture = Fixture::new_with_site(&["shared/one", "shared/two"], Some(&server.url));
    let module = fixture.module("shared/one");
    let _other = fixture.module("shared/two");
    feature(&module, "feat/EXM-84-completion");
    let config = fixture.config.to_string_lossy().into_owned();
    let root = fixture.root.to_string_lossy().into_owned();
    for shell in ["fish", "zsh"] {
        for command in ["acp", "acpupr"] {
            let values = run_completion(
                fixture.command(&module),
                shell,
                &[
                    "kontor",
                    command,
                    "--config-dir",
                    &config,
                    "--project-root",
                    &root,
                    "--repo",
                    "",
                ],
            );
            for expected in [
                "shared/one",
                "shared/two",
                "one",
                "two",
                "example-root",
                "root",
            ] {
                assert!(
                    values.iter().any(|value| value == expected),
                    "{shell} {command} --repo missing {expected}: {values:?}"
                );
            }
            let mut transition_command = fixture.command(&module);
            fixture.with_jira(&mut transition_command, &server.url);
            let transitions = run_completion(
                transition_command,
                shell,
                &[
                    "kontor",
                    command,
                    "--config-dir",
                    &config,
                    "--project-root",
                    &root,
                    "--repo",
                    "shared/one",
                    "--transition",
                    "",
                ],
            );
            assert!(
                transitions
                    .iter()
                    .any(|value| value.contains("Start Development"))
                    || transitions.iter().any(|value| value == "31"),
                "{shell} {command} --transition completion: {transitions:?}"
            );
        }
        let git_repos = run_completion(
            fixture.command(&fixture.root),
            shell,
            &[
                "kontor",
                "git",
                "commit",
                "--config-dir",
                &config,
                "--project-root",
                &root,
                "--repo",
                "",
            ],
        );
        for expected in ["shared/one", "shared/two", "example-root"] {
            assert!(
                git_repos.iter().any(|value| value == expected),
                "{shell} git commit --repo missing {expected}: {git_repos:?}"
            );
        }
    }
}

#[test]
fn acp_option_errors_refuse_before_any_change() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-85-errors");
    staged(&module, "errors\n");
    let old_head = head(&module);
    for (args, expected) in [
        (
            vec!["--repo", "shared/one", "--transition", "Done"],
            "--transition requires --create-pr",
        ),
        (
            vec!["--repo", "shared/one", "--force"],
            "--force requires --create-pr",
        ),
        (
            vec!["--repo", "shared/one", "--unknown-flag"],
            "unexpected argument",
        ),
    ] {
        let output: Output = fixture
            .command(&module)
            .arg("acp")
            .args(&args)
            .output()
            .unwrap();
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{args:?}: {text}");
        assert!(text.contains(expected), "{args:?}: {text}");
        assert_eq!(head(&module), old_head, "{args:?}");
        assert_eq!(status(&module), "M  tracked.txt", "{args:?}");
    }
}
