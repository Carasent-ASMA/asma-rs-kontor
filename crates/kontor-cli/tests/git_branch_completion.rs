//! Dynamic completion for `kontor git checkout -b` and `kontor git branch
//! create` through the completion protocol and real zsh/fish functions.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use support::*;

fn run_completion(mut command: Command, shell: &str, words: &[&str]) -> Output {
    command.env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
        command.env("_CLAP_IFS", "\n");
    }
    command.arg("--").args(words);
    command.output().unwrap()
}

fn parse_candidates(output: &Output, shell: &str) -> Vec<(String, String)> {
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
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            if shell == "zsh" {
                match line.split_once(':') {
                    Some((value, help)) => (value.to_owned(), help.to_owned()),
                    None => (line.to_owned(), String::new()),
                }
            } else {
                match line.split_once('\t') {
                    Some((value, help)) => (value.to_owned(), help.to_owned()),
                    None => (line.to_owned(), String::new()),
                }
            }
        })
        .collect()
}

fn values(candidates: &[(String, String)]) -> Vec<&str> {
    candidates.iter().map(|(value, _)| value.as_str()).collect()
}

fn assert_no_cache_files(fixture: &Fixture) {
    fn count(root: &Path) -> usize {
        let mut total = 0;
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries {
                let entry = entry.unwrap();
                if entry.path().is_dir() {
                    total += count(&entry.path());
                } else {
                    total += 1;
                }
            }
        }
        total
    }
    assert_eq!(count(&fixture.home), 0, "completion wrote under HOME");
    assert_eq!(
        count(&fixture.xdg),
        0,
        "completion wrote under XDG_CONFIG_HOME"
    );
}

#[test]
fn completion_protocol_offers_jira_issues_with_help_and_exact_searches() {
    let server = JiraServer::start(vec![
        jira_issue(
            101,
            "EXM-101",
            "Bug",
            "Billing bug",
            "2026-01-01T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            201,
            "EXM-201",
            "Bug",
            "Login crash\nwith \u{1b}[31mcolour\tnow",
            "2026-01-03T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            202,
            "EXM-202",
            "Task",
            "Other work",
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
    ]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let config = fixture.config.to_string_lossy().into_owned();

    for shell in ["zsh", "fish"] {
        // Newest issues for an empty term.
        let before = server.requests().len();
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "branch",
                "create",
                "--config-dir",
                &config,
                "--from",
                "",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        let found = values(&candidates);
        assert_eq!(
            found,
            vec!["EXM-201", "EXM-202", "EXM-101"],
            "{shell}: {candidates:?}"
        );
        let help = &candidates[0].1;
        assert!(help.contains("Bug:"), "{shell}: {help:?}");
        assert!(help.contains("Login crash"), "{shell}: {help:?}");
        assert!(
            !help.contains('\u{1b}'),
            "{shell}: control char in {help:?}"
        );
        let raw = String::from_utf8_lossy(&output.stdout);
        assert!(!raw.contains('\u{1b}'), "{shell}: raw ESC in {raw:?}");
        let requests = server.requests();
        assert_eq!(requests.len(), before + 1, "{shell}: one attempt expected");
        assert_eq!(
            requests[before].jql.as_deref(),
            Some("project = EXM ORDER BY created DESC"),
            "{shell}"
        );
        assert!(
            requests[before]
                .auth
                .as_deref()
                .is_some_and(|auth| auth.starts_with("Basic "))
        );

        // Key-prefix search.
        let before = server.requests().len();
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "checkout",
                "-b",
                "--config-dir",
                &config,
                "--from",
                "EXM-1",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["EXM-101"],
            "{shell}: {candidates:?}"
        );
        let requests = server.requests();
        assert_eq!(
            requests[before].jql.as_deref(),
            Some("project = EXM AND key ~ \"EXM-1*\" ORDER BY created DESC"),
            "{shell}"
        );
        assert_eq!(requests.len(), before + 1);

        // Word search preserves the typed case and ANDs the tokens.
        let before = server.requests().len();
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "branch",
                "create",
                "--config-dir",
                &config,
                "--from",
                "login crash",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["EXM-201"],
            "{shell}: {candidates:?}"
        );
        let requests = server.requests();
        assert_eq!(
            requests[before].jql.as_deref(),
            Some(
                "project = EXM AND summary ~ \"login*\" AND summary ~ \"crash*\" ORDER BY created DESC"
            ),
            "{shell}"
        );
        assert_eq!(requests.len(), before + 1);
    }
    assert_no_cache_files(&fixture);
}

#[test]
fn completion_is_silent_and_bounded_when_inputs_are_missing_or_jira_slows() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let config = fixture.config.to_string_lossy().into_owned();

    for shell in ["zsh", "fish"] {
        // Missing config.
        let command = fixture.command(fixture.temp.path());
        let started = Instant::now();
        let output = run_completion(
            command,
            shell,
            &["kontor", "git", "branch", "create", "--from", "EX"],
        );
        assert_eq!(output.status.code(), Some(0), "{shell}");
        assert!(output.stdout.is_empty(), "{shell}: {:?}", output.stdout);
        assert!(output.stderr.is_empty(), "{shell}: {:?}", output.stderr);
        assert!(started.elapsed() < Duration::from_secs(3));

        // Missing Jira credentials: silent and no request.
        let before = server.requests().len();
        let command = fixture.command(&module);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "branch",
                "create",
                "--config-dir",
                &config,
                "--from",
                "EX",
            ],
        );
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stdout.is_empty(), "{shell}: {:?}", output.stdout);
        assert!(output.stderr.is_empty());
        assert_eq!(server.requests().len(), before);

        // Unauthorized response: silent.
        server.set_status(401);
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "branch",
                "create",
                "--config-dir",
                &config,
                "--from",
                "EXM",
            ],
        );
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stdout.is_empty(), "{shell}: {:?}", output.stdout);
        assert!(output.stderr.is_empty());
        server.set_status(0);
    }

    // A stalled Jira gets one attempt and returns within the completion budget.
    let slow = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    slow.set_delay(Duration::from_millis(2600));
    let slow_fixture = Fixture::new_with_site(&["shared/one"], Some(&slow.url));
    let slow_module = slow_fixture.module("shared/one");
    let slow_config = slow_fixture.config.to_string_lossy().into_owned();
    let mut command = slow_fixture.command(&slow_module);
    slow_fixture.with_jira(&mut command, &slow.url);
    let started = Instant::now();
    let output = run_completion(
        command,
        "fish",
        &[
            "kontor",
            "git",
            "branch",
            "create",
            "--config-dir",
            &slow_config,
            "--from",
            "",
        ],
    );
    let elapsed = started.elapsed();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert!(output.stderr.is_empty());
    assert!(
        elapsed < Duration::from_secs(3),
        "completion took {elapsed:?}"
    );
    assert_eq!(slow.requests().len(), 1, "completion must make one attempt");
}

#[test]
fn completion_offers_branch_types_and_hotpatch_versions_without_cache() {
    let server = JiraServer::start(Vec::new());
    let fixture = Fixture::with_types(&["shared/one"], Some(&server.url), &["docs", "feat", "fix"]);
    let module = fixture.module("shared/one");
    let config = fixture.config.to_string_lossy().into_owned();
    for shell in ["zsh", "fish"] {
        let command = fixture.command(&module);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "branch",
                "create",
                "--config-dir",
                &config,
                "--type",
                "",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["docs", "feat", "fix", "releases", "auto"],
            "{shell}: {candidates:?}"
        );

        let command = fixture.command(&module);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "checkout",
                "-b",
                "--config-dir",
                &config,
                "--type",
                "f",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["feat", "fix"],
            "{shell}: {candidates:?}"
        );
    }

    git(&module, &["tag", "v1.2.3"]);
    git(&module, &["tag", "2.0.0"]);
    git(&module, &["tag", "v1.10.0"]);
    git(&module, &["tag", "v3.0.0"]);
    git(&module, &["push", "-q", "origin", "v3.0.0"]);
    git(&module, &["tag", "-d", "v3.0.0"]);
    for shell in ["zsh", "fish"] {
        let command = fixture.command(&module);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "branch",
                "create",
                "--config-dir",
                &config,
                "--from-hotpatch",
                "",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["3.0.0", "2.0.0", "1.10.0", "1.2.3"],
            "{shell}: {candidates:?}"
        );

        let command = fixture.command(&module);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "checkout",
                "-b",
                "--config-dir",
                &config,
                "--from-hotpatch",
                "1.",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["1.10.0", "1.2.3"],
            "{shell}: {candidates:?}"
        );

        let command = fixture.command(&module);
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "branch",
                "create",
                "--config-dir",
                &config,
                "--from-hotpatch",
                "2",
            ],
        );
        let candidates = parse_candidates(&output, shell);
        assert_eq!(
            values(&candidates),
            vec!["2.0.0", "1.2.3"],
            "{shell}: {candidates:?}"
        );
    }
    assert_no_cache_files(&fixture);
}

fn shell_path(name: &str) -> Option<PathBuf> {
    find_program(name)
}

fn write_shell_init(fixture: &Fixture, shell: &str) -> PathBuf {
    let mut command = fixture.command(fixture.temp.path());
    let output = command
        .args(["shell-init", "--shell", shell])
        .arg("--config-dir")
        .arg(&fixture.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{shell} shell-init failed: {output:?}"
    );
    assert!(output.stderr.is_empty(), "{shell} shell-init wrote stderr");
    let path = fixture.temp.path().join(format!("init.{shell}"));
    fs::write(&path, output.stdout).unwrap();
    path
}

fn run_interactive(
    shell: &Path,
    script: &str,
    cwd: &Path,
    fixture: &Fixture,
    jira_url: &str,
) -> Output {
    let mut command = Command::new(shell);
    let is_zsh = shell.file_name().and_then(|name| name.to_str()) == Some("zsh");
    if is_zsh {
        command.args(["-f", "-i", "-c", script]);
    } else {
        command.args(["--no-config", "-i", "-c", script]);
    }
    command
        .current_dir(cwd)
        .env("TERM", "dumb")
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .env("JIRA_EMAIL", JIRA_EMAIL)
        .env("JIRA_API_TOKEN", JIRA_TOKEN)
        .env("JIRA_BASE_URL", jira_url)
        .env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .output()
        .unwrap()
}

fn section<'a>(stdout: &'a str, name: &str) -> &'a str {
    stdout
        .split(name)
        .nth(1)
        .unwrap_or_else(|| panic!("missing section {name} in {stdout}"))
        .split("===")
        .next()
        .unwrap()
}

#[test]
fn real_fish_completion_offers_issues_types_and_hotpatch_versions() {
    let Some(fish) = shell_path("fish") else {
        eprintln!("SKIPPED: fish is not installed; real fish branch completion was not run");
        return;
    };
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Login crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    git(&module, &["tag", "v1.2.3"]);
    git(&module, &["tag", "2.0.0"]);
    let init = write_shell_init(&fixture, "fish");
    let config = fixture.config.to_string_lossy().into_owned();
    let script = format!(
        "source '{}'\necho ===FROM===; complete -C 'kontor git branch create --config-dir {} --from '\necho ===TYPE===; complete -C 'kontor git branch create --config-dir {} --type '\necho ===HOT===; complete -C 'kontor git branch create --config-dir {} --from-hotpatch '",
        init.display(),
        config,
        config,
        config
    );
    let output = run_interactive(&fish, &script, &module, &fixture, &server.url);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "fish completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let from = section(&stdout, "===FROM===");
    assert!(from.contains("EXM-1"), "fish: {stdout}");
    assert!(from.contains("Bug:"), "fish help missing: {stdout}");
    let types = section(&stdout, "===TYPE===");
    for expected in ["feat", "fix", "docs", "releases", "auto"] {
        assert!(
            types.contains(expected),
            "fish type missing {expected}: {stdout}"
        );
    }
    let hot = section(&stdout, "===HOT===");
    assert!(hot.contains("2.0.0"), "fish: {stdout}");
    assert!(hot.contains("1.2.3"), "fish: {stdout}");
}

#[test]
fn real_zsh_completion_offers_issues_types_and_hotpatch_versions() {
    let Some(zsh) = shell_path("zsh") else {
        eprintln!("SKIPPED: zsh is not installed; real zsh branch completion was not run");
        return;
    };
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Login crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    git(&module, &["tag", "v1.2.3"]);
    git(&module, &["tag", "2.0.0"]);
    let init = write_shell_init(&fixture, "zsh");
    let dump = fixture.temp.path().join("zcompdump");
    let config = fixture.config.to_string_lossy().into_owned();
    let script = format!(
        "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\ntypeset -A compstate\n\
         _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
         _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
         print -r -- '===FROM==='; _complete kontor git branch create --config-dir '{}' --from ''\n\
         print -r -- '===TYPE==='; _complete kontor git branch create --config-dir '{}' --type ''\n\
         print -r -- '===HOT==='; _complete kontor git branch create --config-dir '{}' --from-hotpatch ''",
        dump.display(),
        init.display(),
        config,
        config,
        config
    );
    let output = run_interactive(&zsh, &script, &module, &fixture, &server.url);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "zsh completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let from = section(&stdout, "===FROM===");
    assert!(from.contains("EXM-1"), "zsh: {stdout}");
    let types = section(&stdout, "===TYPE===");
    for expected in ["feat", "fix", "docs", "releases", "auto"] {
        assert!(
            types.contains(expected),
            "zsh type missing {expected}: {stdout}"
        );
    }
    let hot = section(&stdout, "===HOT===");
    assert!(hot.contains("2.0.0"), "zsh: {stdout}");
    assert!(hot.contains("1.2.3"), "zsh: {stdout}");
}
