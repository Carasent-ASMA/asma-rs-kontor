//! `kontor git checkout -b` / `kontor git branch create|list` on real Git
//! workspaces with a local Jira stand-in.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;
use support::*;

fn jira_path(repo: &Path, name: &str) -> PathBuf {
    let value = git(repo, &["rev-parse", "--git-path", name]);
    let path = Path::new(&value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        repo.join(path)
    }
}

fn no_upstream(repo: &Path, branch: &str) -> bool {
    let check = git_try(
        repo,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            &format!("{branch}@{{u}}"),
        ],
    );
    if check.status.success() {
        return false;
    }
    let config = git(repo, &["config", "--local", "--list"]);
    !config.contains(&format!("branch.{branch}.remote="))
        && !config.contains(&format!("branch.{branch}.merge="))
}

#[test]
fn creates_from_issue_with_both_spellings_and_all_git_layouts() {
    let server = JiraServer::start(vec![
        jira_issue(
            101,
            "EXM-101",
            "Bug",
            "Fix the login crash",
            "2026-01-03T10:00:00.000Z",
            &["backend"],
        ),
        jira_issue(
            102,
            "EXM-102",
            "Task",
            "Add login tests",
            "2026-01-04T10:00:00.000Z",
            &[],
        ),
    ]);
    let layouts = ["in-folder", "external-git-dir", "separate-git-dir"];
    for layout in layouts {
        let fixture = match layout {
            "in-folder" => Fixture::new_with_site(&["shared/one"], Some(&server.url)),
            "external-git-dir" => Fixture::new_submodule_layout(&["shared/one"], Some(&server.url)),
            _ => Fixture::new_separate_git_dir_layout(&["shared/one"], Some(&server.url)),
        };
        let module = fixture.module("shared/one");

        // A remote commit that local master does not have yet.
        git(&module, &["checkout", "-q", "master"]);
        fs::write(module.join("remote-new.txt"), "from remote\n").unwrap();
        git(&module, &["add", "remote-new.txt"]);
        git(&module, &["commit", "-qm", "remote new"]);
        let new_commit = head(&module);
        git(&module, &["push", "-q", "origin", "master"]);
        git(&module, &["reset", "--hard", "-q", "HEAD~1"]);
        git(&module, &["update-ref", "-d", "refs/remotes/origin/master"]);
        let base_commit = head(&module);

        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        command
            .arg("git")
            .arg("checkout")
            .arg("-b")
            .arg("--config-dir")
            .arg(&fixture.config)
            .args(["--from", "EXM-101"]);
        let output = command.output().unwrap();
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout}: {text}");
        assert!(
            text.contains("Branch name: fix/EXM-101-fix-the-login-crash"),
            "{layout}: {text}"
        );
        assert_eq!(
            branch(&module),
            "fix/EXM-101-fix-the-login-crash",
            "{layout}"
        );
        assert_eq!(head(&module), new_commit, "{layout}");
        assert_eq!(
            fs::read_to_string(module.join("remote-new.txt")).unwrap(),
            "from remote\n",
            "{layout}"
        );
        assert!(
            no_upstream(&module, "fix/EXM-101-fix-the-login-crash"),
            "{layout}: new branch must have no upstream"
        );
        let refs = refs_snapshot(&module);
        assert_eq!(
            refs.get("refs/remotes/origin/master").map(String::as_str),
            Some(new_commit.as_str()),
            "{layout}"
        );
        let index = index_state(&module);
        assert!(index.contains("remote-new.txt"), "{layout}: {index}");
        assert_eq!(
            git(&module, &["rev-parse", "master"]),
            base_commit,
            "{layout}: local base branch is not moved"
        );

        // The other spelling reaches the same implementation.
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        command
            .arg("git")
            .arg("branch")
            .arg("create")
            .arg("--config-dir")
            .arg(&fixture.config)
            .args(["--from", "EXM-102"]);
        let output = command.output().unwrap();
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{layout}: {text}");
        assert_eq!(branch(&module), "chore/EXM-102-add-login-tests", "{layout}");
        assert_eq!(head(&module), new_commit, "{layout}");
        assert!(
            no_upstream(&module, "chore/EXM-102-add-login-tests"),
            "{layout}"
        );
    }
}

#[test]
fn manual_needs_type_title_and_reads_no_jira_and_accepts_lowercase_key() {
    let server = JiraServer::start(Vec::new());
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let before_refs = refs_snapshot(&module);

    let output = fixture.checkout_create(
        &module,
        &[
            "--manual",
            "--from",
            "exm-77",
            "--type",
            "docs",
            "--title",
            "Write documentation guide",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "docs/EXM-77-write-documentation-guide");
    assert!(server.requests().is_empty(), "manual must not read Jira");

    git(&module, &["checkout", "-q", "master"]);
    let missing_type =
        fixture.checkout_create(&module, &["--manual", "--from", "EXM-78", "--title", "x"]);
    assert_eq!(
        missing_type.status.code(),
        Some(1),
        "{}",
        combined(&missing_type)
    );
    assert!(combined(&missing_type).contains("--manual requires explicit --type"));
    let missing_title =
        fixture.checkout_create(&module, &["--manual", "--from", "EXM-78", "--type", "docs"]);
    assert_eq!(missing_title.status.code(), Some(1));
    assert!(combined(&missing_title).contains("--manual requires --title"));

    // A config without a tracker site still works for manual creation.
    let no_site = Fixture::new(&["shared/one"]);
    let module_no_site = no_site.module("shared/one");
    let output = no_site.branch_create(
        &module_no_site,
        &[
            "--manual",
            "--from",
            "EXM-79",
            "--type",
            "feat",
            "--title",
            "No tracker needed",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module_no_site), "feat/EXM-79-no-tracker-needed");
    let _ = before_refs;
}

#[test]
fn missing_named_jira_configuration_and_environment_fail_without_changes() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);

    // Missing JIRA_EMAIL.
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        refs_snapshot(&module),
        files_snapshot(&module),
    );
    let mut command = fixture.command(&module);
    command
        .env("JIRA_API_TOKEN", JIRA_TOKEN)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(
        combined(&output).contains("JIRA_EMAIL"),
        "{}",
        combined(&output)
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            refs_snapshot(&module),
            files_snapshot(&module)
        ),
        before
    );

    // Missing JIRA_API_TOKEN.
    let mut command = fixture.command(&module);
    command
        .env("JIRA_EMAIL", JIRA_EMAIL)
        .arg("git")
        .arg("branch")
        .arg("create")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(combined(&output).contains("JIRA_API_TOKEN"));
    assert_eq!(branch(&module), "master");

    // Missing project.tracker.site.
    let no_site = Fixture::new(&["shared/one"]);
    let module_no_site = no_site.module("shared/one");
    let mut command = no_site.command(&module_no_site);
    no_site.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("branch")
        .arg("create")
        .arg("--config-dir")
        .arg(&no_site.config)
        .args(["--from", "EXM-1"]);
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(
        combined(&output).contains("project.tracker.site"),
        "{}",
        combined(&output)
    );
    assert_eq!(branch(&module_no_site), "master");

    // Missing project.tracker.project_key.
    let config_file = no_site.config.join("orchestration/orchestration.yml");
    let text = fs::read_to_string(&config_file).unwrap();
    let text = text.replace("    project_key: EXM\n", "");
    fs::write(&config_file, text).unwrap();
    let output = no_site.branch_create(&module_no_site, &["--from", "EXM-1"]);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    assert!(
        combined(&output).contains("project.tracker.project_key"),
        "{}",
        combined(&output)
    );
    assert_eq!(branch(&module_no_site), "master");
}

#[test]
fn from_resolves_words_key_prefix_and_direct_lowercase_key() {
    let server = JiraServer::start(vec![
        jira_issue(
            201,
            "EXM-201",
            "Bug",
            "Login crash",
            "2026-01-03T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            202,
            "EXM-202",
            "Bug",
            "Login timeout",
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            203,
            "EXM-203",
            "Story",
            "Other work",
            "2026-01-01T00:00:00.000Z",
            &[],
        ),
    ]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");

    // Lowercase key resolves directly through the issue endpoint.
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "exm-201"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "fix/EXM-201-login-crash");
    assert!(
        server
            .requests()
            .iter()
            .any(|request| request.path == "/rest/api/3/issue/EXM-201"),
        "{:?}",
        server.requests()
    );

    git(&module, &["checkout", "-q", "master"]);

    let multiple = fixture.checkout_create(&module, &["--from", "login"]);
    let text = combined(&multiple);
    assert_eq!(multiple.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Multiple Jira issues matched --from 'LOGIN'"),
        "{text}"
    );
    assert!(text.contains("EXM-201"), "{text}");
    assert!(text.contains("EXM-202"), "{text}");
    assert_eq!(branch(&module), "master");

    let none = fixture.checkout_create(&module, &["--from", "nothingmatches"]);
    let text = combined(&none);
    assert_eq!(none.status.code(), Some(1), "{text}");
    assert!(
        text.contains("No Jira issues matched --from 'NOTHINGMATCHES'"),
        "{text}"
    );
    assert_eq!(branch(&module), "master");

    // Prepare detailed multi-page search before single-word success.
    let single = fixture.checkout_create(&module, &["--from", "crash"]);
    let text = combined(&single);
    assert_eq!(single.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Resolved --from 'CRASH' -> EXM-201"),
        "{text}"
    );
    assert_eq!(branch(&module), "fix/EXM-201-login-crash");
    let searches: Vec<String> = server
        .requests()
        .into_iter()
        .filter_map(|request| request.jql)
        .collect();
    assert!(
        searches
            .iter()
            .any(|jql| jql == "project = EXM AND summary ~ \"CRASH*\" ORDER BY created DESC"),
        "{searches:?}"
    );
    assert!(
        searches
            .iter()
            .any(|jql| jql == "project = EXM AND summary ~ \"LOGIN*\" ORDER BY created DESC"),
        "{searches:?}"
    );
}

#[test]
fn policy_refuses_forbidden_type_other_project_and_bad_keys() {
    let server = JiraServer::start(vec![
        jira_issue(
            301,
            "EXM-301",
            "Bug",
            "Crash",
            "2026-01-03T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            302,
            "OTHER-302",
            "Bug",
            "Foreign issue",
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
    ]);
    let fixture = Fixture::with_types(&["shared/one"], Some(&server.url), &["feat", "docs"]);
    let module = fixture.module("shared/one");

    // Auto derives fix from a bug, but fix is not allowed -> first allowed type.
    let output = fixture.checkout_create(&module, &["--from", "EXM-301"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "feat/EXM-301-crash");

    // A type outside the configured invocation choices is a usage error.
    git(&module, &["checkout", "-q", "master"]);
    let output = fixture.checkout_create(&module, &["--from", "EXM-301", "--type", "fix"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(
        text.contains(
            "Invalid value for '--type': 'fix' is not one of 'feat', 'docs', 'releases', 'auto'."
        ),
        "{text}"
    );
    assert_eq!(branch(&module), "master");

    // `releases` is an invocation choice for hotpatch lines, but not an issue branch type.
    let output = fixture.checkout_create(&module, &["--from", "EXM-301", "--type", "releases"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("branch_type_unknown"), "{text}");
    assert_eq!(branch(&module), "master");

    // Another project's key is refused.
    let output = fixture.checkout_create(&module, &["--from", "OTHER-302"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("branch_binding_mismatch"), "{text}");
    assert_eq!(branch(&module), "master");

    // Manual keys are policy checked without reading Jira.
    let output = fixture.checkout_create(
        &module,
        &[
            "--manual", "--from", "EXM-01", "--type", "feat", "--title", "Zero",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("branch_key_not_canonical"), "{text}");
    let output = fixture.checkout_create(
        &module,
        &[
            "--manual", "--from", "123", "--type", "feat", "--title", "Missing",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("branch_key_missing"), "{text}");
    let output = fixture.checkout_create(
        &module,
        &[
            "--manual", "--from", "EXM-1", "--type", "bogus", "--title", "Bad type",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(
        text.contains(
            "Invalid value for '--type': 'bogus' is not one of 'feat', 'docs', 'releases', 'auto'."
        ),
        "{text}"
    );
    assert!(!text.contains("branch_type_unknown"), "{text}");

    // Explicit allowed type overrides auto and title overrides the summary.
    let output = fixture.checkout_create(
        &module,
        &[
            "--from",
            "EXM-301",
            "--type",
            "docs",
            "--title",
            "Custom title",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "docs/EXM-301-custom-title");
}

#[test]
fn jira_failures_are_plain_text_and_redirects_are_refused() {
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
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
    );

    for (http_status, expected) in [(401, "http 401"), (403, "http 403"), (404, "http 404")] {
        server.set_status(http_status);
        let output = fixture.checkout_create(&module, &["--from", "EXM-1"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{text}");
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains(JIRA_TOKEN), "{text}");
        assert_eq!(
            (
                branch(&module),
                head(&module),
                status(&module),
                index_state(&module)
            ),
            before
        );
    }

    // Redirect target is never contacted.
    let target = JiraServer::start(Vec::new());
    server.set_status(0);
    // A forced status of 0 is ignored by the stand-in; clear via a fresh server.
    let redirect_server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    redirect_server.set_redirect(&format!("{}/redirected", target.url));
    let redirect_fixture = Fixture::new_with_site(&["shared/one"], Some(&redirect_server.url));
    let redirect_module = redirect_fixture.module("shared/one");
    let output = redirect_fixture.checkout_create(&redirect_module, &["--from", "EXM-1"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("http 302"), "{text}");
    assert!(
        target.requests().is_empty(),
        "redirect target was contacted"
    );

    // Network error (closed loopback port).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let closed_fixture = Fixture::new_with_site(&["shared/one"], Some(&format!("http://{addr}")));
    let closed_module = closed_fixture.module("shared/one");
    let output = closed_fixture.checkout_create(&closed_module, &["--from", "EXM-1"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("network error"), "{text}");
    assert_eq!(branch(&closed_module), "master");
}

#[test]
fn jira_credentials_never_reach_output_arguments_or_files() {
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
    let log = fixture.temp.path().join("git-wrapper.log");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd:
    with open(os.environ["KONTOR_TEST_GIT_LOG"], "a") as handle:
        handle.write(repr(args) + "\n")
        jira = {k: v for k, v in os.environ.items() if k in ("JIRA_EMAIL", "JIRA_API_TOKEN", "JIRA_TOKEN")}
        handle.write("JIRA_ENV=" + repr(jira) + "\n")
"#,
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_GIT_LOG", &log)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1", "--verbose"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains(JIRA_TOKEN), "token leaked to output: {text}");
    assert!(!text.contains(JIRA_EMAIL), "email leaked to output: {text}");

    let log_text = fs::read_to_string(&log).unwrap();
    assert!(
        !log_text.contains(JIRA_TOKEN),
        "token leaked to git: {log_text}"
    );
    assert!(
        !log_text.contains(JIRA_EMAIL),
        "email leaked to git: {log_text}"
    );
    assert!(log_text.contains("JIRA_ENV={}"), "{log_text}");

    fn scan(root: &Path) {
        for entry in fs::read_dir(root).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().and_then(|name| name.to_str()) != Some("origins") {
                    scan(&path);
                }
            } else if let Ok(bytes) = fs::read(&path) {
                let text = String::from_utf8_lossy(&bytes);
                assert!(!text.contains(JIRA_TOKEN), "token in {}", path.display());
                assert!(!text.contains(JIRA_EMAIL), "email in {}", path.display());
            }
        }
    }
    scan(fixture.temp.path());
}

fn assert_verbose_controls_are_clean(text: &str, context: &str) {
    for (index, character) in text.chars().enumerate() {
        assert!(
            !character.is_control() || matches!(character, '\t' | '\n'),
            "{context}: control character U+{:04X} at {index}: {text:?}",
            u32::from(character)
        );
    }
}

#[test]
fn verbose_prints_commands_without_nul_or_other_control_characters() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");

    let output = fixture.branch_create(
        &module,
        &[
            "--manual",
            "--from",
            "EXM-1",
            "--type",
            "feat",
            "--title",
            "Verbose output",
            "--verbose",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text:?}");
    assert_verbose_controls_are_clean(&text, "git branch create --verbose");
    assert!(
        text.contains("ls-tree -r -z --name-only --full-tree"),
        "{text:?}"
    );
    assert!(text.contains("ls-files -s -z"), "{text:?}");
    assert!(text.contains("switch --no-recurse-submodules"), "{text:?}");

    let output = fixture.run_git(
        &module,
        &[
            "checkout",
            "--config-dir",
            fixture.config.to_str().unwrap(),
            "master",
            "--no-latest",
            "--verbose",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text:?}");
    assert_verbose_controls_are_clean(&text, "git checkout --verbose");
    assert!(
        text.contains("ls-tree -r -z --name-only --full-tree"),
        "{text:?}"
    );
    assert!(text.contains("ls-files -s -z"), "{text:?}");
    assert!(text.contains("switch --no-recurse-submodules"), "{text:?}");
}

#[test]
fn fetch_uses_only_the_configured_base_and_creates_from_the_fetched_commit() {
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

    // Remote master gains a file; origin also has another branch and a tag.
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("fresh.txt"), "fresh\n").unwrap();
    git(&module, &["add", "fresh.txt"]);
    git(&module, &["commit", "-qm", "fresh remote"]);
    let fresh_commit = head(&module);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["tag", "v9.9.9"]);
    git(&module, &["push", "-q", "origin", "v9.9.9"]);
    git(&module, &["tag", "-d", "v9.9.9"]);
    git(&module, &["checkout", "-q", "-b", "other"]);
    fs::write(module.join("other.txt"), "other\n").unwrap();
    git(&module, &["add", "other.txt"]);
    git(&module, &["commit", "-qm", "other"]);
    git(&module, &["push", "-q", "origin", "other"]);
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["branch", "-D", "other"]);
    git(&module, &["update-ref", "-d", "refs/remotes/origin/other"]);
    git(&module, &["reset", "--hard", "-q", "HEAD~1"]);
    git(&module, &["update-ref", "-d", "refs/remotes/origin/master"]);
    let base_commit = head(&module);

    let log = fixture.temp.path().join("fetch-wrapper.log");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd:
    with open(os.environ["KONTOR_TEST_GIT_LOG"], "a") as handle:
        handle.write(repr(args) + "\n")
"#,
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_GIT_LOG", &log)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "fix/EXM-1-crash");
    assert_eq!(head(&module), fresh_commit);
    assert_eq!(
        fs::read_to_string(module.join("fresh.txt")).unwrap(),
        "fresh\n"
    );
    assert_eq!(git(&module, &["rev-parse", "master"]), base_commit);
    assert_eq!(
        git(&module, &["rev-parse", "refs/remotes/origin/master"]),
        fresh_commit
    );
    assert!(
        git_try(
            &module,
            &["rev-parse", "--verify", "refs/remotes/origin/other"]
        )
        .status
        .code()
            != Some(0)
    );
    assert!(git(&module, &["tag", "--list"]).is_empty());
    let git_log = fs::read_to_string(&log).unwrap();
    assert!(
        git_log.contains("'fetch'")
            && git_log.contains("refs/heads/master:refs/remotes/origin/master"),
        "{git_log}"
    );
    assert!(!git_log.contains("'--all'"), "{git_log}");
}

#[test]
fn failed_fetch_creates_nothing_and_ref_lock_is_retried() {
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
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        refs_snapshot(&module),
        files_snapshot(&module),
    );
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch":
    sys.stderr.write("fatal: simulated fetch failure\n")
    sys.exit(128)
"#,
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Cannot create task branch:"), "{text}");
    assert!(text.contains("failed to refresh origin/master"), "{text}");
    assert!(text.contains("simulated fetch failure"), "{text}");
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            refs_snapshot(&module),
            files_snapshot(&module)
        ),
        before
    );

    // Shared tracking-ref lock race succeeds after a bounded retry.
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let count_file = fixture.temp.path().join("fetch-count");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch":
    path = os.environ["KONTOR_TEST_COUNT"]
    count = int(open(path).read()) if os.path.exists(path) else 0
    if count < 2:
        open(path, "w").write(str(count + 1))
        sys.stderr.write("fatal: cannot lock ref 'refs/remotes/origin/master': Unable to create 'refs/remotes/origin/master.lock': File exists.\n")
        sys.exit(1)
"#,
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_COUNT", &count_file)
        .arg("git")
        .arg("branch")
        .arg("create")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(fs::read_to_string(&count_file).unwrap(), "2");
    assert_eq!(branch(&module), "fix/EXM-1-crash");
}

#[test]
fn existing_local_branch_switches_without_fetch_and_worktree_owner_is_checked_first() {
    let server = JiraServer::start(vec![
        jira_issue(1, "EXM-1", "Bug", "One", "2026-01-02T00:00:00.000Z", &[]),
        jira_issue(2, "EXM-2", "Bug", "Two", "2026-01-01T00:00:00.000Z", &[]),
    ]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    git(&module, &["branch", "fix/EXM-1-one"]);
    let local_head = head(&module);
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch":
    open(os.environ["KONTOR_TEST_FETCH_MARK"], "w").write("called")
    sys.exit(42)
"#,
    );
    let marker = fixture.temp.path().join("fetch-called");
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_FETCH_MARK", &marker)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "fix/EXM-1-one");
    assert_eq!(head(&module), local_head);
    assert!(!marker.exists(), "existing branch triggered fetch");

    // A branch held by another worktree is refused before any fetch/switch.
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["branch", "fix/EXM-2-two"]);
    let linked = fixture.temp.path().join("held-worktree");
    git(
        &module,
        &[
            "worktree",
            "add",
            "-q",
            linked.to_str().unwrap(),
            "fix/EXM-2-two",
        ],
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_FETCH_MARK", &marker)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-2"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("already checked out in another worktree"),
        "{text}"
    );
    assert!(text.contains("held-worktree"), "{text}");
    assert_eq!(branch(&module), "master");
    assert!(!marker.exists(), "worktree refusal triggered fetch");
}

#[test]
fn uncommitted_work_is_carried_or_left_unchanged_when_git_would_overwrite() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);

    // A compatible local modification is carried onto the new branch.
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    fs::write(module.join("tracked.txt"), "carried local change\n").unwrap();
    let before_index = index_state(&module);
    let output = fixture.checkout_create(&module, &["--from", "EXM-1"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "fix/EXM-1-crash");
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "carried local change\n"
    );
    assert!(
        status(&module).contains("M tracked.txt"),
        "{}",
        status(&module)
    );
    assert_eq!(index_state(&module), before_index);

    // A conflicting local modification leaves the worktree untouched.
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join("tracked.txt"), "remote change\n").unwrap();
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "remote tracked change"]);
    let remote_commit = head(&module);
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["reset", "--hard", "-q", "HEAD~1"]);
    let base_commit = head(&module);
    fs::write(module.join("tracked.txt"), "local change must stay\n").unwrap();
    let before_index = index_state(&module);
    let output = fixture.checkout_create(&module, &["--from", "EXM-1"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "master");
    assert_eq!(head(&module), base_commit);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "local change must stay\n"
    );
    assert_eq!(index_state(&module), before_index);
    assert!(
        git_try(
            &module,
            &["rev-parse", "--verify", "refs/heads/fix/EXM-1-crash"]
        )
        .status
        .code()
            != Some(0)
    );
    let _ = remote_commit;
}

#[test]
fn private_and_ignored_files_are_never_overwritten_or_removed() {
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
    git(&module, &["checkout", "-q", "master"]);
    fs::write(module.join(".gitignore"), "ignored.txt\n").unwrap();
    git(&module, &["add", ".gitignore"]);
    git(&module, &["commit", "-qm", "ignore private file"]);
    git(&module, &["push", "-q", "origin", "master"]);

    fs::write(module.join("newfile.txt"), "remote tracked\n").unwrap();
    fs::write(module.join("ignored.txt"), "remote ignored\n").unwrap();
    git(&module, &["add", "newfile.txt"]);
    git(&module, &["add", "-f", "ignored.txt"]);
    git(
        &module,
        &["commit", "-qm", "add files that collide locally"],
    );
    git(&module, &["push", "-q", "origin", "master"]);
    git(&module, &["reset", "--hard", "-q", "HEAD~1"]);

    fs::write(module.join("newfile.txt"), "private untracked\n").unwrap();
    fs::write(module.join("ignored.txt"), "private ignored\n").unwrap();

    let output = fixture.checkout_create(&module, &["--from", "EXM-1"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("not in Git here and would be overwritten"),
        "{text}"
    );
    assert!(text.contains("newfile.txt"), "{text}");
    assert!(text.contains("ignored.txt"), "{text}");
    assert_eq!(
        fs::read_to_string(module.join("newfile.txt")).unwrap(),
        "private untracked\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("ignored.txt")).unwrap(),
        "private ignored\n"
    );
    assert_eq!(branch(&module), "master");
    assert!(
        git_try(
            &module,
            &["rev-parse", "--verify", "refs/heads/fix/EXM-1-crash"]
        )
        .status
        .code()
            != Some(0)
    );
}

#[test]
fn unfinished_operations_and_index_lock_block_before_fetch_or_switch() {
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
    let marker = fixture.temp.path().join("fetch-marker");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch":
    open(os.environ["KONTOR_TEST_FETCH_MARK"], "w").write("called")
    sys.exit(42)
"#,
    );
    let head_oid = head(&module);
    let cases = ["merge", "rebase", "cherry-pick", "revert", "index.lock"];
    for case in cases {
        let cleanup: Box<dyn FnOnce()> = match case {
            "merge" => {
                let path = jira_path(&module, "MERGE_HEAD");
                fs::write(&path, format!("{head_oid}\n")).unwrap();
                let path2 = path.clone();
                Box::new(move || {
                    let _ = fs::remove_file(path2);
                })
            }
            "rebase" => {
                let path = jira_path(&module, "rebase-merge");
                fs::create_dir_all(&path).unwrap();
                let path2 = path.clone();
                Box::new(move || {
                    let _ = fs::remove_dir_all(path2);
                })
            }
            "cherry-pick" => {
                let path = jira_path(&module, "CHERRY_PICK_HEAD");
                fs::write(&path, format!("{head_oid}\n")).unwrap();
                let path2 = path.clone();
                Box::new(move || {
                    let _ = fs::remove_file(path2);
                })
            }
            "revert" => {
                let path = jira_path(&module, "REVERT_HEAD");
                fs::write(&path, format!("{head_oid}\n")).unwrap();
                let path2 = path.clone();
                Box::new(move || {
                    let _ = fs::remove_file(path2);
                })
            }
            _ => {
                let path = jira_path(&module, "index.lock");
                fs::write(&path, "locked").unwrap();
                let path2 = path.clone();
                Box::new(move || {
                    let _ = fs::remove_file(path2);
                })
            }
        };
        let before_files = files_snapshot(&module);
        let before_index = index_state(&module);
        let before_refs = refs_snapshot(&module);
        let mut command = fixture.command(&module);
        fixture.with_jira(&mut command, &server.url);
        command
            .env("PATH", path_with_wrapper(&wrapper))
            .env("KONTOR_TEST_FETCH_MARK", &marker)
            .arg("git")
            .arg("checkout")
            .arg("-b")
            .arg("--config-dir")
            .arg(&fixture.config)
            .args(["--from", "EXM-1"]);
        let output = command.output().unwrap();
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(1), "{case}: {text}");
        if case == "index.lock" {
            assert!(text.contains("index.lock"), "{case}: {text}");
        } else {
            assert!(
                text.contains("Git operation in progress detected"),
                "{case}: {text}"
            );
            assert!(text.contains(case), "{case}: {text}");
        }
        assert_eq!(branch(&module), "master", "{case}");
        assert!(!marker.exists(), "{case}: preflight failure reached fetch");
        assert_eq!(files_snapshot(&module), before_files, "{case}");
        assert_eq!(index_state(&module), before_index, "{case}");
        assert_eq!(refs_snapshot(&module), before_refs, "{case}");
        cleanup();
    }
}

#[test]
fn dry_run_reads_only_and_changes_no_ref_file_or_index() {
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
    let marker = fixture.temp.path().join("dry-run-fetch");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch":
    open(os.environ["KONTOR_TEST_MARK"], "w").write("fetch")
    sys.exit(42)
"#,
    );
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        refs_snapshot(&module),
        files_snapshot(&module),
        config_refs(&module),
    );
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_MARK", &marker)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1", "--dry-run"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("fetch"), "{text}");
    assert!(text.contains("switch"), "{text}");
    assert!(text.contains("fix/EXM-1-crash"), "{text}");
    assert!(!marker.exists(), "dry run fetched");
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            refs_snapshot(&module),
            files_snapshot(&module),
            config_refs(&module)
        ),
        before
    );
}

#[test]
fn hook_failure_reports_the_true_end_state() {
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
    let hook = jira_path(&module, "hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();

    let output = fixture.checkout_create(&module, &["--from", "EXM-1"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "fix/EXM-1-crash");
    assert!(
        text.contains("created and switched to 'fix/EXM-1-crash'"),
        "{text}"
    );
    assert!(text.contains("but a hook failed"), "{text}");
}

#[test]
fn branch_list_shows_local_and_all_remotes() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["branch", "develop"]);
    git(
        &module,
        &["push", "-q", "origin", "HEAD:refs/heads/remote-only"],
    );
    let list = fixture.branch_list(&module, &[]);
    let text = combined(&list);
    assert_eq!(list.status.code(), Some(0), "{text}");
    assert!(text.contains("master"), "{text}");
    assert!(text.contains("develop"), "{text}");
    assert!(!text.contains("remote-only"), "{text}");
    let all = fixture.branch_list(&module, &["--all"]);
    let text = combined(&all);
    assert_eq!(all.status.code(), Some(0), "{text}");
    assert!(text.contains("remotes/origin/remote-only"), "{text}");

    // Checkout keeps its normal behaviour and refuses ambiguous spellings.
    let output = fixture.run_git(
        &module,
        &[
            "checkout",
            "--config-dir",
            fixture.config.to_str().unwrap(),
            "master",
            "--from",
            "EXM-1",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(
        text.contains("Branch-create options on checkout require -b"),
        "{text}"
    );
    assert!(
        text.contains("kontor git checkout -b --from EXM-3432"),
        "{text}"
    );

    let output = fixture.run_git(
        &module,
        &[
            "checkout",
            "-b",
            "--config-dir",
            fixture.config.to_str().unwrap(),
            "master",
            "--from",
            "EXM-1",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(
        text.contains("Do not pass a checkout target branch"),
        "{text}"
    );
    assert!(text.contains("--from EXM-3432"), "{text}");
}

#[test]
fn repository_choice_root_alias_path_short_name_and_linked_worktree() {
    let server = JiraServer::start(vec![
        jira_issue(
            10,
            "EXM-10",
            "Story",
            "Path choice",
            "2026-01-04T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            11,
            "EXM-11",
            "Story",
            "Short choice",
            "2026-01-03T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            12,
            "EXM-12",
            "Story",
            "Root choice",
            "2026-01-02T00:00:00.000Z",
            &[],
        ),
        jira_issue(
            13,
            "EXM-13",
            "Story",
            "Linked work",
            "2026-01-01T00:00:00.000Z",
            &[],
        ),
    ]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let outside = fixture.temp.path();

    for (scope, key, expected) in [
        ("shared/one", "EXM-10", "feat/EXM-10-path-choice"),
        ("one", "EXM-11", "feat/EXM-11-short-choice"),
    ] {
        let mut command = fixture.command(outside);
        fixture.with_jira(&mut command, &server.url);
        command
            .arg("git")
            .arg("--repo")
            .arg(scope)
            .arg("branch")
            .arg("create")
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root)
            .args(["--from", key]);
        let output = command.output().unwrap();
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{scope}: {text}");
        assert_eq!(branch(&module), expected, "{scope}");
    }

    // Root alias works from outside the workspace through --project-root.
    let mut command = fixture.command(outside);
    fixture.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("--repo")
        .arg("example-root")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root)
        .args(["--from", "EXM-12"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&fixture.root), "feat/EXM-12-root-choice");
    assert_eq!(branch(&module), "feat/EXM-11-short-choice");

    // A linked worktree of the chosen repository is the worktree that changes.
    let linked = fixture.root.join(".worktrees/linked-worktree");
    git(
        &module,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "master"],
    );
    let module_branch_before = branch(&module);
    let mut command = fixture.command(&linked);
    fixture.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("--repo")
        .arg("shared/one")
        .arg("branch")
        .arg("create")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-13"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&linked), "feat/EXM-13-linked-work");
    assert_eq!(branch(&module), module_branch_before);
    assert_eq!(
        git(
            &module,
            &["rev-parse", "refs/heads/feat/EXM-13-linked-work"]
        ),
        head(&linked)
    );
}

#[test]
fn hotpatch_uses_local_and_remote_tags_and_switches_existing_without_fetch() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let tag_commit = head(&module);
    git(&module, &["tag", "v1.2.3"]);
    let output = fixture.checkout_create(&module, &["--from-hotpatch", "v1.2.3"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Hotpatch tag: v1.2.3"), "{text}");
    assert!(text.contains("Branch name: releases/v1.2.3"), "{text}");
    assert_eq!(branch(&module), "releases/v1.2.3");
    assert_eq!(head(&module), tag_commit);
    assert!(no_upstream(&module, "releases/v1.2.3"));

    // Existing hotpatch branch switches without tag lookup or fetch.
    git(&module, &["checkout", "-q", "master"]);
    git(&module, &["tag", "2.0.0", "v1.2.3"]);
    let marker = fixture.temp.path().join("hotpatch-fetch");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd in ("fetch", "ls-remote"):
    open(os.environ["KONTOR_TEST_MARK"], "w").write(cmd)
    sys.exit(42)
"#,
    );
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_MARK", &marker)
        .arg("git")
        .arg("branch")
        .arg("create")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from-hotpatch", "2.0.0"]);
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "releases/v2.0.0");
    assert!(
        !marker.exists(),
        "existing hotpatch branch fetched or listed remotes"
    );

    // Remote-only tag is found and fetched.
    let remote_fixture = Fixture::new(&["shared/one"]);
    let remote_module = remote_fixture.module("shared/one");
    let remote_commit = head(&remote_module);
    git(&remote_module, &["tag", "v3.0.0"]);
    git(&remote_module, &["push", "-q", "origin", "v3.0.0"]);
    git(&remote_module, &["tag", "-d", "v3.0.0"]);
    let output = remote_fixture.checkout_create(&remote_module, &["--from-hotpatch", "3.0.0"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&remote_module), "releases/v3.0.0");
    assert_eq!(head(&remote_module), remote_commit);
    assert_eq!(
        git(&remote_module, &["rev-parse", "refs/tags/v3.0.0"]),
        remote_commit
    );

    // Invalid versions, unsupported options and missing tags are refused.
    let invalid = fixture.checkout_create(&module, &["--from-hotpatch", "1.2"]);
    assert_eq!(invalid.status.code(), Some(2), "{}", combined(&invalid));
    assert!(combined(&invalid).contains("stable semantic version in x.x.x format"));
    let unsupported =
        fixture.checkout_create(&module, &["--from-hotpatch", "1.2.3", "--title", "x"]);
    assert_eq!(unsupported.status.code(), Some(2));
    assert!(combined(&unsupported).contains("only supports --dry-run and --verbose"));
    let missing = fixture.checkout_create(&module, &["--from-hotpatch", "9.9.9"]);
    let text = combined(&missing);
    assert_eq!(missing.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Hotpatch tag not found: v9.9.9 (or 9.9.9)"),
        "{text}"
    );

    // Dry run finds a remote tag and prints the fetch/switch plan without fetching.
    let dry_fixture = Fixture::new(&["shared/one"]);
    let dry_module = dry_fixture.module("shared/one");
    git(&dry_module, &["tag", "v4.0.0"]);
    git(&dry_module, &["push", "-q", "origin", "v4.0.0"]);
    git(&dry_module, &["tag", "-d", "v4.0.0"]);
    let before = (
        branch(&dry_module),
        head(&dry_module),
        status(&dry_module),
        index_state(&dry_module),
        refs_snapshot(&dry_module),
        files_snapshot(&dry_module),
    );
    let dry = dry_fixture.checkout_create(&dry_module, &["--from-hotpatch", "4.0.0", "--dry-run"]);
    let text = combined(&dry);
    assert_eq!(dry.status.code(), Some(0), "{text}");
    assert!(text.contains("releases/v4.0.0"), "{text}");
    assert_eq!(
        (
            branch(&dry_module),
            head(&dry_module),
            status(&dry_module),
            index_state(&dry_module),
            refs_snapshot(&dry_module),
            files_snapshot(&dry_module)
        ),
        before
    );
}

#[test]
fn thirty_made_up_titles_derive_the_same_names_and_values_are_data() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let mut titles: Vec<(String, String)> = vec![
        ("Fix login crash".to_owned(), "fix-login-crash".to_owned()),
        (
            "  Leading and trailing  ".to_owned(),
            "leading-and-trailing".to_owned(),
        ),
        ("UPPER Case 123".to_owned(), "upper-case-123".to_owned()),
        ("hello_world.test".to_owned(), "hello-world-test".to_owned()),
        ("---".to_owned(), "work-item".to_owned()),
        (
            "feat: add API v2 (beta)".to_owned(),
            "feat-add-api-v2-beta".to_owned(),
        ),
        ("ÆØÅ unicode title".to_owned(), "unicode-title".to_owned()),
        ("a".to_owned(), "a".to_owned()),
        ("A/B\\C:D*E?F".to_owned(), "a-b-c-d-e-f".to_owned()),
        (
            "one   two\tthree\nfour".to_owned(),
            "one-two-three-four".to_owned(),
        ),
        ("100% done!".to_owned(), "100-done".to_owned()),
        (
            "snake_case_and-dash".to_owned(),
            "snake-case-and-dash".to_owned(),
        ),
        ("CamelCaseWords".to_owned(), "camelcasewords".to_owned()),
        ("emoji 🚀 rocket".to_owned(), "emoji-rocket".to_owned()),
        ("multiple...dots".to_owned(), "multiple-dots".to_owned()),
        (
            "already-kebab-case".to_owned(),
            "already-kebab-case".to_owned(),
        ),
        (
            "trailing---dashes---".to_owned(),
            "trailing-dashes".to_owned(),
        ),
        ("42".to_owned(), "42".to_owned()),
        ("v1.2.3 release".to_owned(), "v1-2-3-release".to_owned()),
        (
            "Quote 'single' and \"double\"".to_owned(),
            "quote-single-and-double".to_owned(),
        ),
        (
            "Semi;colon, comma".to_owned(),
            "semi-colon-comma".to_owned(),
        ),
        (
            "parens (and) brackets [x]".to_owned(),
            "parens-and-brackets-x".to_owned(),
        ),
        (
            "<script>alert(1)</script>".to_owned(),
            "script-alert-1-script".to_owned(),
        ),
        ("a+b=c".to_owned(), "a-b-c".to_owned()),
        ("Ångström".to_owned(), "ngstr-m".to_owned()),
        ("!!!".to_owned(), "work-item".to_owned()),
        ("a---b".to_owned(), "a-b".to_owned()),
        ("A1 B2 C3".to_owned(), "a1-b2-c3".to_owned()),
        ("no.way/out".to_owned(), "no-way-out".to_owned()),
        ("x".repeat(120), "x".repeat(100)),
    ];
    titles.push((
        "-dash 'quoted' \"double\"".to_owned(),
        "dash-quoted-double".to_owned(),
    ));
    for (index, (title, slug)) in titles.iter().enumerate() {
        let output = fixture.checkout_create(
            &module,
            &[
                "--manual",
                "--dry-run",
                "--from",
                "EXM-900",
                "--type",
                "feat",
                "--title",
                title,
            ],
        );
        let text = combined(&output);
        assert_eq!(
            output.status.code(),
            Some(0),
            "title {index} ({title}): {text}"
        );
        assert!(
            text.contains(&format!("Branch name: feat/EXM-900-{slug}")),
            "title {index} ({title}): expected slug {slug}: {text}"
        );
    }

    // Leading-hyphen option values are data, not unknown flags.
    let output = fixture.checkout_create(
        &module,
        &[
            "--manual",
            "--from",
            "-not-a-key",
            "--type",
            "feat",
            "--title",
            "x",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("branch_key_missing"), "{text}");
}

#[test]
fn jira_text_control_characters_are_stripped_from_output_and_names() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Fix\ncrash\u{1b}[31m now",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let output = fixture.checkout_create(&module, &["--from", "EXM-1"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text:?}");
    assert!(!text.contains('\u{1b}'), "ESC leaked: {text:?}");
    assert_eq!(branch(&module), "fix/EXM-1-fix-crash-31m-now");
    assert!(
        text.contains("Jira: EXM-1 · Bug · Fix crash [31m now"),
        "{text:?}"
    );
}

#[test]
fn jira_timeout_is_plain_text_and_attempts_are_bounded() {
    let server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    server.set_delay(Duration::from_secs(9));
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let started = std::time::Instant::now();
    let output = fixture.checkout_create(&module, &["--from", "EXM-1"]);
    let elapsed = started.elapsed();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("timeout"), "{text}");
    assert!(text.contains("Jira request timed out"), "{text}");
    assert!(
        elapsed >= Duration::from_secs(8),
        "timeout was shorter than 8s: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(25),
        "timeout attempts were not bounded: {elapsed:?}"
    );
    assert_eq!(branch(&module), "master");
}

#[test]
fn ctrl_c_during_jira_and_fetch_exits_130_and_leaves_everything_unchanged() {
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
    let before = (
        branch(&module),
        head(&module),
        status(&module),
        index_state(&module),
        refs_snapshot(&module),
        files_snapshot(&module),
    );

    // Ctrl+C while the Jira request is waiting.
    server.set_delay(Duration::from_secs(5));
    let stdout = fixture.temp.path().join("jira-ctrl-c.out");
    let stderr = fixture.temp.path().join("jira-ctrl-c.err");
    let mut command = fixture.command(&module);
    fixture.with_jira(&mut command, &server.url);
    command
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from", "EXM-1"]);
    let mut child = spawn_with_files(command, &stdout, &stderr);
    let deadline = std::time::Instant::now() + START_LIMIT;
    while server.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!server.requests().is_empty(), "Jira request never arrived");
    send_int(child.id());
    let started = std::time::Instant::now();
    let status_code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "process did not stop"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        status_code,
        Some(130),
        "{}",
        fs::read_to_string(&stderr).unwrap()
    );
    assert_eq!(
        (
            branch(&module),
            head(&module),
            status(&module),
            index_state(&module),
            refs_snapshot(&module),
            files_snapshot(&module)
        ),
        before
    );

    // Ctrl+C while git fetch is running.
    let jira_server = JiraServer::start(vec![jira_issue(
        1,
        "EXM-1",
        "Bug",
        "Crash",
        "2026-01-01T00:00:00.000Z",
        &[],
    )]);
    let fetch_fixture = Fixture::new_with_site(&["shared/one"], Some(&jira_server.url));
    let fetch_module = fetch_fixture.module("shared/one");
    let before_fetch = (
        branch(&fetch_module),
        head(&fetch_module),
        status(&fetch_module),
        index_state(&fetch_module),
        refs_snapshot(&fetch_module),
        files_snapshot(&fetch_module),
    );
    let marker = fetch_fixture.temp.path().join("fetch-started");
    let wrapper = install_wrapper(
        &fetch_fixture,
        r#"
if cmd == "fetch":
    open(os.environ["KONTOR_TEST_MARK"], "w").write("started")
    time.sleep(5)
"#,
    );
    let stdout = fetch_fixture.temp.path().join("fetch-ctrl-c.out");
    let stderr = fetch_fixture.temp.path().join("fetch-ctrl-c.err");
    let mut command = fetch_fixture.command(&fetch_module);
    fetch_fixture.with_jira(&mut command, &jira_server.url);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_MARK", &marker)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fetch_fixture.config)
        .args(["--from", "EXM-1"]);
    let mut child = spawn_with_files(command, &stdout, &stderr);
    wait_for_marker(&marker);
    send_int(child.id());
    let started = std::time::Instant::now();
    let status_code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "process did not stop"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        status_code,
        Some(130),
        "{}",
        fs::read_to_string(&stderr).unwrap()
    );
    assert_eq!(
        (
            branch(&fetch_module),
            head(&fetch_module),
            status(&fetch_module),
            index_state(&fetch_module),
            refs_snapshot(&fetch_module),
            files_snapshot(&fetch_module)
        ),
        before_fetch
    );
    let _ = Command::new("true").status();
    let _: Value = serde_json::json!({});
}

#[test]
fn invalid_branch_policy_does_not_break_status_or_checkout_but_blocks_branch_create() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["branch", "other"]);
    let config_file = fixture.config.join("orchestration/orchestration.yml");
    let text = fs::read_to_string(&config_file).unwrap();
    let broken = text.replace("    pattern: '^", "    pattern: 'not-");
    assert_ne!(text, broken);
    fs::write(&config_file, broken).unwrap();
    let config = fixture.config.to_string_lossy().into_owned();

    let status = fixture
        .command(&fixture.root)
        .args(["git", "status", "--config-dir", &config])
        .output()
        .unwrap();
    let text = combined(&status);
    assert_eq!(status.status.code(), Some(0), "{text}");
    assert!(!text.contains("project.branch"), "{text}");

    let checkout = fixture
        .command(&module)
        .args(["git", "checkout", "--config-dir", &config, "other"])
        .output()
        .unwrap();
    let text = combined(&checkout);
    assert_eq!(checkout.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "other");

    let output = fixture.branch_create(
        &module,
        &[
            "--manual",
            "--from",
            "EXM-1",
            "--type",
            "feat",
            "--title",
            "Broken policy",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(text.contains("project.branch.pattern"), "{text}");
    assert_eq!(branch(&module), "other");
}

#[test]
fn hotpatch_uses_full_tag_ref_when_local_branch_shares_tag_name() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let tag_commit = head(&module);
    git(&module, &["tag", "v1.2.3"]);
    fs::write(module.join("later.txt"), "later\n").unwrap();
    git(&module, &["add", "later.txt"]);
    git(&module, &["commit", "-qm", "later"]);
    let branch_commit = head(&module);
    assert_ne!(branch_commit, tag_commit);
    git(&module, &["branch", "v1.2.3"]);

    let output = fixture.checkout_create(&module, &["--from-hotpatch", "1.2.3"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(branch(&module), "releases/v1.2.3");
    assert_eq!(head(&module), tag_commit);
    assert_eq!(
        git(&module, &["rev-parse", "refs/heads/v1.2.3"]),
        branch_commit
    );
}

#[test]
fn hotpatch_reports_origin_read_failure_instead_of_not_found() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let missing = fixture.temp.path().join("absent-origin.git");
    git(
        &module,
        &["remote", "set-url", "origin", missing.to_str().unwrap()],
    );
    let before = (branch(&module), head(&module), refs_snapshot(&module));
    let output = fixture.checkout_create(&module, &["--from-hotpatch", "1.2.3"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Could not read origin"), "{text}");
    assert!(text.contains("fatal:"), "{text}");
    assert!(!text.contains("Hotpatch tag not found"), "{text}");
    assert_eq!(
        (branch(&module), head(&module), refs_snapshot(&module)),
        before
    );
}

#[test]
fn hotpatch_interrupt_keeps_the_fetched_tag() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let remote_commit = head(&module);
    git(&module, &["tag", "v5.0.0"]);
    git(&module, &["push", "-q", "origin", "v5.0.0"]);
    git(&module, &["tag", "-d", "v5.0.0"]);
    let marker = fixture.temp.path().join("hotpatch-tag-fetched");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "fetch" and "v5.0.0" in args:
    subprocess.run([REAL, *args], check=True)
    open(os.environ["KONTOR_TEST_MARK"], "w").write("fetched")
    time.sleep(6)
"#,
    );
    let stdout = fixture.temp.path().join("hotpatch-ctrl-c.out");
    let stderr = fixture.temp.path().join("hotpatch-ctrl-c.err");
    let mut command = fixture.command(&module);
    command
        .env("PATH", path_with_wrapper(&wrapper))
        .env("KONTOR_TEST_MARK", &marker)
        .arg("git")
        .arg("checkout")
        .arg("-b")
        .arg("--config-dir")
        .arg(&fixture.config)
        .args(["--from-hotpatch", "5.0.0"]);
    let mut child = spawn_with_files(command, &stdout, &stderr);
    wait_for_marker(&marker);
    send_int(child.id());
    let started = std::time::Instant::now();
    let status_code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "process did not stop"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        status_code,
        Some(130),
        "{}",
        fs::read_to_string(&stderr).unwrap()
    );
    assert_eq!(
        git(&module, &["rev-parse", "refs/tags/v5.0.0"]),
        remote_commit
    );
    assert_eq!(branch(&module), "master");
}
