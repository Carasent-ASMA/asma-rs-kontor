//! Regression tests for the review corrections: shared index safety, literal
//! names, full hook output, always-push, rollback and extra committed files.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn waiting_hook(module: &Path, started: &Path, release: &Path, end: &str) {
    let body = format!(
        "touch '{}'\ni=0\nwhile [ ! -e '{}' ] && [ \"$i\" -lt 600 ]; do sleep 0.05; i=$((i+1)); done\n{end}",
        started.display(),
        release.display()
    );
    install_hook(module, "pre-commit", &body);
}

struct Running {
    child: Child,
    stdout: PathBuf,
    stderr: PathBuf,
}

fn start(mut command: Command, dir: &Path, tag: &str) -> Running {
    let stdout = dir.join(format!("{tag}-out"));
    let stderr = dir.join(format!("{tag}-err"));
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(fs::File::create(&stdout).unwrap()))
        .stderr(Stdio::from(fs::File::create(&stderr).unwrap()))
        .spawn()
        .unwrap();
    Running {
        child,
        stdout,
        stderr,
    }
}

impl Running {
    fn finish(mut self, timeout: Duration) -> (Option<i32>, String) {
        let status = wait_for_child(&mut self.child, timeout);
        if status.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let code = status.and_then(|status| status.code());
        let text = format!(
            "{}{}",
            fs::read_to_string(&self.stdout).unwrap_or_default(),
            fs::read_to_string(&self.stderr).unwrap_or_default()
        );
        assert!(status.is_some(), "commit timed out:\n{text}");
        (code, text)
    }
}

#[test]
fn another_session_stages_during_a_failing_hook_and_keeps_it() {
    // Default mode: Git reads and writes the shared index normally.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-50-default");
    staged(&module, "staged before hook\n");
    let started = fixture.temp.path().join("default-started");
    let release = fixture.temp.path().join("default-release");
    waiting_hook(&module, &started, &release, "exit 1");
    let running = start(
        commit_command(&fixture, &module, &["-m", "feat: Hook refuses"]),
        fixture.temp.path(),
        "default",
    );
    wait_for_marker(&started);
    write_file(&module, "other.txt", "other session\n");
    let added = git_try(&module, &["add", "other.txt"]);
    assert!(
        added.status.success(),
        "default commit should allow another session to stage: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    fs::write(&release, "go\n").unwrap();
    let (code, text) = running.finish(Duration::from_secs(20));
    assert_ne!(code, Some(0), "{text}");
    assert!(
        index_state(&module)
            .lines()
            .any(|line| line.contains("other.txt")),
        "other.txt must stay staged:\n{}",
        status(&module)
    );

    // Untracked mode: rollback removes only the files this command staged.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-50-untracked");
    write_file(&module, "mine.txt", "mine\n");
    let started = fixture.temp.path().join("untracked-started");
    let release = fixture.temp.path().join("untracked-release");
    waiting_hook(&module, &started, &release, "exit 1");
    let running = start(
        commit_command(
            &fixture,
            &module,
            &["-m", "feat: Hook refuses", "--include-untracked"],
        ),
        fixture.temp.path(),
        "untracked",
    );
    wait_for_marker(&started);
    write_file(&module, "other.txt", "other session\n");
    let added = git_try(&module, &["add", "other.txt"]);
    assert!(
        added.status.success(),
        "untracked commit should allow another session to stage: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    fs::write(&release, "go\n").unwrap();
    let (code, text) = running.finish(Duration::from_secs(20));
    assert_ne!(code, Some(0), "{text}");
    assert!(
        status(&module).contains("A  other.txt"),
        "{}",
        status(&module)
    );
    assert!(
        status(&module).contains("?? mine.txt"),
        "{}",
        status(&module)
    );

    // Unstaged mode: commit -a holds index.lock, so the other add is refused
    // (or if accepted, it stays staged).
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-50-unstaged");
    staged(&module, "staged before hook\n");
    write_file(&module, "unstaged.txt", "unstaged before hook\n");
    let started = fixture.temp.path().join("unstaged-started");
    let release = fixture.temp.path().join("unstaged-release");
    waiting_hook(&module, &started, &release, "exit 1");
    let running = start(
        commit_command(
            &fixture,
            &module,
            &["-m", "feat: Hook refuses", "--include-unstaged"],
        ),
        fixture.temp.path(),
        "unstaged",
    );
    wait_for_marker(&started);
    write_file(&module, "other.txt", "other session\n");
    let added = git_try(&module, &["add", "other.txt"]);
    fs::write(&release, "go\n").unwrap();
    let (code, text) = running.finish(Duration::from_secs(20));
    assert_ne!(code, Some(0), "{text}");
    let after_status = status(&module);
    if added.status.success() {
        assert!(
            after_status.contains("A  other.txt"),
            "other add succeeded but did not stay staged:\n{after_status}"
        );
    } else {
        let stderr = String::from_utf8_lossy(&added.stderr);
        assert!(stderr.contains("index.lock"), "{stderr}");
    }
    assert!(after_status.contains("M  tracked.txt"), "{after_status}");
    assert!(after_status.contains(" M unstaged.txt"), "{after_status}");
}

#[test]
fn glob_characters_in_names_commit_only_the_chosen_files() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-51-glob");
    write_file(&module, "i.txt", "base\n");
    git(&module, &["add", "i.txt"]);
    git(&module, &["commit", "-qm", "i base"]);
    write_file(&module, "i.txt", "not chosen\n");
    write_file(&module, "[id].txt", "id\n");
    write_file(&module, "a*", "star\n");
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Literal names", "--include-untracked"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_name_strings(&module), ["[id].txt", "a*"]);
    assert_eq!(
        fs::read_to_string(module.join("i.txt")).unwrap(),
        "not chosen\n"
    );
    assert!(status(&module).contains("M i.txt"), "{}", status(&module));
}

#[test]
fn failing_hook_prints_every_line_and_the_real_error() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-52-lines");
    staged(&module, "hook output\n");
    install_hook(
        &module,
        "pre-commit",
        "for i in $(seq 1 30); do echo \"hook line $i\"; done\necho \"THE REAL ERROR\"\nexit 1",
    );
    let output = commit(&fixture, &module, &["-m", "feat: Show output"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("hook line 1"), "{text}");
    assert!(text.contains("hook line 30"), "{text}");
    assert!(text.contains("THE REAL ERROR"), "{text}");
    assert!(!text.contains("Commit: "), "{text}");
}

#[test]
fn push_with_nothing_new_always_runs_the_push() {
    // Branch follows the base: the remote branch is still created.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-53-follows");
    git(&module, &["branch", "--set-upstream-to=origin/master"]);
    let local = head(&module);
    let output = commit(&fixture, &module, &["-m", "feat: Nothing", "--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-53-follows"),
        "{text}"
    );
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-53-follows"]
        ),
        local
    );

    // Remote branch deleted: the same push recreates it.
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-54-gone");
    staged(&module, "committed locally\n");
    git(&module, &["commit", "-qm", "feat: Local commit"]);
    let local = head(&module);
    git(&module, &["push", "-q", "-u", "origin", "HEAD"]);
    git(
        &fixture.origin("shared/one"),
        &["update-ref", "-d", "refs/heads/feat/EXM-54-gone"],
    );
    let output = commit(&fixture, &module, &["--push"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("Pushed: origin -> refs/heads/feat/EXM-54-gone"),
        "{text}"
    );
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-54-gone"]
        ),
        local
    );
}

#[test]
fn include_untracked_with_a_failing_hook_unadds_exactly_its_files() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-55-rollback");
    staged(&module, "existing staged\n");
    let chosen = ["[id].txt", "a*", "-dash.txt", "plain.txt"];
    for name in chosen {
        write_file(&module, name, "new\n");
    }
    install_hook(
        &module,
        "pre-commit",
        "printf 'side\\n' > side.txt\ngit add side.txt\nexit 1",
    );
    let head_before = head(&module);
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Rollback", "--include-untracked"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert_eq!(head(&module), head_before);
    let index = index_state(&module);
    assert!(
        index.lines().any(|line| line.contains("tracked.txt")),
        "{index}"
    );
    assert!(
        index.lines().any(|line| line.contains("side.txt")),
        "{index}"
    );
    for name in chosen {
        assert!(
            !index.lines().any(|line| line.contains(name)),
            "{name} was not un-added:\n{index}"
        );
    }
    let after = status(&module);
    assert!(after.contains("A  side.txt"), "{after}");
    for name in chosen {
        assert!(after.contains(&format!("?? {name}")), "{after}");
    }
    assert!(
        text.contains("Un-added 4 file(s) staged by this command"),
        "{text}"
    );
}

#[test]
fn another_session_stages_during_a_succeeding_hook_is_named() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-56-extra");
    staged(&module, "chosen\n");
    let started = fixture.temp.path().join("extra-started");
    let release = fixture.temp.path().join("extra-release");
    waiting_hook(&module, &started, &release, "exit 0");
    let running = start(
        commit_command(&fixture, &module, &["-m", "feat: Hook succeeds"]),
        fixture.temp.path(),
        "extra",
    );
    wait_for_marker(&started);
    write_file(&module, "extra.txt", "other session\n");
    let added = git_try(&module, &["add", "extra.txt"]);
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    fs::write(&release, "go\n").unwrap();
    let (code, text) = running.finish(Duration::from_secs(20));
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(commit_name_strings(&module), ["extra.txt", "tracked.txt"]);
    assert!(
        text.contains("Also committed (not selected): extra.txt"),
        "{text}"
    );
    assert!(
        text.contains("Uncommitted files remaining in shared/one: 0"),
        "{text}"
    );
}

#[test]
fn nested_repository_is_not_reported_as_an_extra_file() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-57-nested");
    let inner = module.join("inner");
    fs::create_dir_all(&inner).unwrap();
    git(&inner, &["init", "-q", "-b", "master"]);
    git(&inner, &["config", "user.name", "Inner"]);
    git(&inner, &["config", "user.email", "inner@example.com"]);
    write_file(&inner, "child.txt", "inside\n");
    git(&inner, &["add", "child.txt"]);
    git(&inner, &["commit", "-qm", "inner base"]);
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Nested repository", "--include-untracked"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_name_strings(&module), ["inner"]);
    assert!(text.contains("Selected files (1):"), "{text}");
    assert!(text.contains("  inner/"), "{text}");
    assert!(!text.contains("Also committed (not selected)"), "{text}");
}

#[test]
fn dry_run_refuses_a_held_index_lock_before_git_runs() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-58-lock-dry");
    staged(&module, "locked dry run\n");
    let lock = git_path(&module, "index.lock");
    fs::write(&lock, "held\n").unwrap();
    let head_before = head(&module);
    let index_before = index_state(&module);
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Locked dry run", "--dry-run"],
    );
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("index.lock exists"), "{text}");
    assert!(!text.contains("Dry run complete"), "{text}");
    assert_eq!(head(&module), head_before);
    assert_eq!(index_state(&module), index_before);
    fs::remove_file(lock).unwrap();
}
