//! Shallow-history merged-PR guard for `kontor git commit --create-pr`.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::json;
use support::*;

const BRANCH: &str = "feat/EXM-70-shallow-history";
const MERGED_URL: &str = "https://github.com/example/one/pull/1";

struct Shallow {
    fixture: Fixture,
    gh: FakeGh,
    module: PathBuf,
    origin_full: PathBuf,
    origin_shallow: PathBuf,
    merged_head: String,
    old_head: String,
}

fn shallow_fixture() -> Shallow {
    let fixture = Fixture::new(&["shared/one"]);
    let gh = FakeGh::install(&fixture);
    let temp = fixture.temp.path().to_path_buf();
    let origin_full = temp.join("origin-full.git");
    git(
        &temp,
        &[
            "init",
            "--bare",
            "-q",
            "-b",
            "master",
            origin_full.to_str().unwrap(),
        ],
    );
    let seed = temp.join("seed");
    git(
        &temp,
        &[
            "clone",
            "-q",
            origin_full.to_str().unwrap(),
            seed.to_str().unwrap(),
        ],
    );
    git(&seed, &["config", "user.name", "Test"]);
    git(&seed, &["config", "user.email", "test@example.com"]);
    git(&seed, &["commit", "--allow-empty", "-qm", "base"]);
    git(&seed, &["push", "-q", "-u", "origin", "master"]);
    git(&seed, &["switch", "-q", "-c", BRANCH]);
    git(&seed, &["commit", "--allow-empty", "-qm", "old head"]);
    let old_head = head(&seed);
    git(&seed, &["push", "-q", "-u", "origin", BRANCH]);
    let module = fixture.root.join("shared/one");
    if module.exists() {
        fs::remove_dir_all(&module).unwrap();
    }
    fs::create_dir_all(module.parent().unwrap()).unwrap();
    git(
        &temp,
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            "--branch",
            BRANCH,
            &format!("file://{}", origin_full.display()),
            module.to_str().unwrap(),
        ],
    );
    git(&module, &["config", "user.name", "Test"]);
    git(&module, &["config", "user.email", "test@example.com"]);
    git(&seed, &["commit", "--allow-empty", "-qm", "connecting"]);
    git(&seed, &["commit", "--allow-empty", "-qm", "merged head"]);
    let merged_head = head(&seed);
    git(&seed, &["push", "-q", "origin", BRANCH]);
    let origin_shallow = temp.join("origin-shallow");
    git(
        &temp,
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            "--branch",
            BRANCH,
            &format!("file://{}", origin_full.display()),
            origin_shallow.to_str().unwrap(),
        ],
    );
    git(&origin_shallow, &["config", "user.name", "Test"]);
    git(
        &origin_shallow,
        &["config", "user.email", "test@example.com"],
    );
    for origin in [&origin_full, &origin_shallow] {
        git(origin, &["update-ref", "refs/pull/1/head", &merged_head]);
    }
    git(
        &origin_full,
        &["update-ref", "-d", &format!("refs/heads/{BRANCH}")],
    );
    git(
        &module,
        &[
            "fetch",
            "-q",
            "--depth",
            "1",
            &format!("file://{}", origin_shallow.display()),
            "refs/pull/1/head",
        ],
    );
    assert_eq!(
        git(&module, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    assert!(
        git_try(
            &module,
            &["cat-file", "-e", &format!("{merged_head}^{{commit}}")]
        )
        .status
        .success()
    );
    git(
        &module,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/example/one.git",
        ],
    );
    git(
        &module,
        &[
            "config",
            "remote.origin.pushurl",
            origin_full.to_str().unwrap(),
        ],
    );
    gh.set_command(
        "pr list merged",
        json!([{
            "exit": 0,
            "stdout": format!(
                "[{{\"url\":\"{MERGED_URL}\",\"number\":1,\"headRefOid\":\"{merged_head}\"}}]\n"
            )
        }]),
    );
    Shallow {
        fixture,
        gh,
        module,
        origin_full,
        origin_shallow,
        merged_head,
        old_head,
    }
}

fn fetch_wrapper(shallow: &Shallow, target: &Path, log: &Path) -> PathBuf {
    let target = serde_json::to_string(target.to_str().unwrap()).unwrap();
    let log = serde_json::to_string(log.to_str().unwrap()).unwrap();
    let body = format!(
        r#"
if cmd == "fetch":
    with open({log}, "a", encoding="utf-8") as handle:
        handle.write(" ".join(args) + "\n")
    args = ["-c", "url.{target}.insteadOf=https://github.com/example/one.git", *args]
"#,
        target = target.trim_matches('"'),
    );
    install_wrapper(&shallow.fixture, &body)
}

fn path_with_dirs(dirs: &[PathBuf]) -> OsString {
    let mut all: Vec<PathBuf> = dirs.to_vec();
    all.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(all).unwrap()
}

fn command(shallow: &Shallow, wrapper: &Path, args: &[&str]) -> Command {
    let mut command = shallow.gh.command(&shallow.fixture, &shallow.module);
    command.env(
        "PATH",
        path_with_dirs(&[wrapper.to_path_buf(), shallow.gh.bin.clone()]),
    );
    command
        .arg("git")
        .arg("commit")
        .arg("--config-dir")
        .arg(&shallow.fixture.config)
        .arg("--project-root")
        .arg(&shallow.fixture.root);
    command.args(args);
    command
}

fn run(shallow: &Shallow, wrapper: &Path, args: &[&str]) -> Output {
    command(shallow, wrapper, args).output().unwrap()
}

#[test]
fn shallow_ancestor_deepens_with_unshallow_fetch_and_preserves_fetch_head() {
    let shallow = shallow_fixture();
    let fetch_log = shallow.fixture.temp.path().join("fetch.log");
    let wrapper = fetch_wrapper(&shallow, &shallow.origin_full, &fetch_log);
    let fetch_head = shallow.module.join(".git/FETCH_HEAD");
    fs::write(&fetch_head, "sentinel\n").unwrap();
    let output = run(
        &shallow,
        &wrapper,
        &[
            "--push",
            "--create-pr",
            "--pr-title",
            "EXM-70 Shallow history",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Shallow clone: deepening history for branch"),
        "{text}"
    );
    assert!(
        text.contains(&format!("merged head {}", shallow.merged_head)),
        "{text}"
    );
    assert!(
        text.contains(&format!("Warning: GitHub PR already merged: {MERGED_URL}")),
        "{text}"
    );
    assert!(
        text.contains("The push re-created the remote branch"),
        "{text}"
    );
    assert_eq!(
        git(&shallow.module, &["rev-parse", "--is-shallow-repository"]),
        "false"
    );
    assert_eq!(fs::read_to_string(&fetch_head).unwrap(), "sentinel\n");
    let log = fs::read_to_string(&fetch_log).unwrap_or_default();
    assert!(
        log.contains(
            "fetch --quiet --unshallow --no-tags --no-write-fetch-head origin refs/pull/1/head"
        ),
        "{log}"
    );
    let creates = shallow
        .gh
        .invocations()
        .into_iter()
        .filter(|call| {
            call.argv
                .starts_with(&["pr".to_owned(), "create".to_owned()])
        })
        .count();
    assert_eq!(creates, 0);
    assert_eq!(
        remote_ref(&shallow.origin_full, &format!("refs/heads/{BRANCH}")),
        Some(shallow.old_head.clone())
    );
}

#[test]
fn shallow_dry_run_refuses_without_fetching_or_deepening() {
    let shallow = shallow_fixture();
    let fetch_log = shallow.fixture.temp.path().join("fetch.log");
    let wrapper = fetch_wrapper(&shallow, &shallow.origin_full, &fetch_log);
    let shallow_file = shallow.module.join(".git/shallow");
    let before = fs::read_to_string(&shallow_file).unwrap();
    let output = run(
        &shallow,
        &wrapper,
        &[
            "--push",
            "--create-pr",
            "--dry-run",
            "--pr-title",
            "EXM-70 Shallow history",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Cannot tell whether this branch is already merged; refusing to continue"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "the repository history is shallow, so the merged-PR decision for merged head {} of {MERGED_URL} needs a non-dry run, which will deepen the history for branch '{BRANCH}'",
            shallow.merged_head
        )),
        "{text}"
    );
    assert!(
        text.contains("No pull request was created and no Jira transition was applied"),
        "{text}"
    );
    assert_eq!(
        git(&shallow.module, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    assert_eq!(fs::read_to_string(&shallow_file).unwrap(), before);
    assert!(!fetch_log.exists(), "dry run must not call git fetch");
    assert!(remote_ref(&shallow.origin_full, &format!("refs/heads/{BRANCH}")).is_none());
    let creates = shallow
        .gh
        .invocations()
        .into_iter()
        .filter(|call| {
            call.argv
                .starts_with(&["pr".to_owned(), "create".to_owned()])
        })
        .count();
    assert_eq!(creates, 0);
}

#[test]
fn shallow_history_still_incomplete_after_deepen_fails_closed() {
    let shallow = shallow_fixture();
    let fetch_log = shallow.fixture.temp.path().join("fetch.log");
    let wrapper = fetch_wrapper(&shallow, &shallow.origin_shallow, &fetch_log);
    let output = run(
        &shallow,
        &wrapper,
        &[
            "--push",
            "--create-pr",
            "--pr-title",
            "EXM-70 Shallow history",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(
        text.contains("Cannot tell whether this branch is already merged; refusing to continue"),
        "{text}"
    );
    assert!(
        text.contains("cannot complete the shallow history for merged head"),
        "{text}"
    );
    assert!(text.contains(MERGED_URL), "{text}");
    assert_eq!(
        git(&shallow.module, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    let creates = shallow
        .gh
        .invocations()
        .into_iter()
        .filter(|call| {
            call.argv
                .starts_with(&["pr".to_owned(), "create".to_owned()])
        })
        .count();
    assert_eq!(creates, 0);
}
