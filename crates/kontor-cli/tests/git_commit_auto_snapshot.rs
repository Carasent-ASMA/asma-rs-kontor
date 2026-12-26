//! Generated messages stop when files, the index or HEAD change before commit.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use support::*;

const CHANGED: &str = "The files changed while the message was written; nothing was committed. Run the same command again.";

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn wait_for_service(service: &MessageService) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while service.requests().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!service.requests().is_empty(), "service was not called");
}

fn run_with_mutation<T>(
    fixture: &Fixture,
    module: &Path,
    service: &MessageService,
    args: &[&str],
    label: &str,
    mutate: impl FnOnce() -> T,
) -> (ExitStatus, String, String, T) {
    service.set_content_held("feat: Service answer");
    let stdout_path = fixture.temp.path().join(format!("{label}.out"));
    let stderr_path = fixture.temp.path().join(format!("{label}.err"));
    let command = auto_commit_command(fixture, module, args, &auto_envs());
    let mut child = spawn_with_files(command, &stdout_path, &stderr_path);
    wait_for_service(service);
    let mutation = mutate();
    service.release_held();
    let status = wait_for_child(&mut child, Duration::from_secs(60));
    if status.is_none() {
        let _ = child.kill();
    }
    let status = status.expect("commit command exited");
    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
    (status, stdout, stderr, mutation)
}

fn assert_changed_stop(status: &ExitStatus, stdout: &str, stderr: &str) {
    assert_eq!(status.code(), Some(1), "stdout={stdout}\nstderr={stderr}");
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 1, "stderr={stderr}\nstdout={stdout}");
    assert_eq!(
        lines[0].strip_prefix("kontor: "),
        Some(CHANGED),
        "stderr={stderr}"
    );
    assert!(!stdout.contains(CHANGED), "{stdout}");
    assert!(!stdout.contains("Commit: "), "{stdout}");
}

fn fixture_with_service() -> (Fixture, MessageService) {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    (fixture, service)
}

struct HeldRead {
    wrapper: PathBuf,
    started: PathBuf,
    release: PathBuf,
}

fn hold_head_read(fixture: &Fixture) -> HeldRead {
    let started = fixture.temp.path().join("head-read-started");
    let release = fixture.temp.path().join("head-read-release");
    let passed = fixture.temp.path().join("head-read-passed");
    let body = format!(
        r#"PASSED = {passed:?}
STARTED = {started:?}
RELEASE = {release:?}
def has_sequence(*items):
    count = len(items)
    return any(args[index:index + count] == list(items) for index in range(len(args) - count + 1))
if not os.path.exists(PASSED) and has_sequence("rev-parse", "--verify", "--quiet", "HEAD"):
    open(PASSED, "w").close()
    open(STARTED, "w").close()
    while not os.path.exists(RELEASE):
        time.sleep(0.01)
"#,
        passed = passed.to_string_lossy(),
        started = started.to_string_lossy(),
        release = release.to_string_lossy(),
    );
    let wrapper = install_wrapper(fixture, &body);
    HeldRead {
        wrapper,
        started,
        release,
    }
}

fn run_holding_head_read<T>(
    fixture: &Fixture,
    module: &Path,
    held: &HeldRead,
    args: &[&str],
    mutate: impl FnOnce() -> T,
) -> (ExitStatus, String, String, T) {
    let mut command = auto_commit_command(fixture, module, args, &auto_envs());
    command.env("PATH", path_with_wrapper(&held.wrapper));
    let stdout_path = fixture.temp.path().join("held-read.out");
    let stderr_path = fixture.temp.path().join("held-read.err");
    let mut child = spawn_with_files(command, &stdout_path, &stderr_path);
    wait_for_marker(&held.started);
    let mutation = mutate();
    fs::write(&held.release, "go\n").unwrap();
    let status = wait_for_child(&mut child, Duration::from_secs(60));
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = status.expect("commit command exited");
    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
    (status, stdout, stderr, mutation)
}

#[test]
fn staged_second_file_between_selection_and_snapshot_stops_without_service_request() {
    for heuristic in [false, true] {
        let (fixture, service) = fixture_with_service();
        let module = fixture.module("shared/one");
        staged(&module, "selected staged\n");
        write_file(&module, "second.txt", "second staged\n");
        let held = hold_head_read(&fixture);
        let old_head = head(&module);
        let args: &[&str] = if heuristic {
            &["--auto-provider", "heuristic"]
        } else {
            &["--auto"]
        };
        let (status, stdout, stderr, index_after) =
            run_holding_head_read(&fixture, &module, &held, args, || {
                git(&module, &["add", "second.txt"]);
                index_bytes(&module)
            });
        assert_changed_stop(&status, &stdout, &stderr);
        assert_eq!(head(&module), old_head, "heuristic={heuristic}");
        assert_eq!(
            index_bytes(&module),
            index_after,
            "heuristic={heuristic}: index changed"
        );
        assert!(
            service.requests().is_empty(),
            "heuristic={heuristic}: service was called"
        );
        let status_path = status_path(&module);
        assert!(status_path.contains("M  tracked.txt"), "{status_path}");
        assert!(status_path.contains("A  second.txt"), "{status_path}");
    }
}

#[test]
fn clean_tracked_file_change_between_selection_and_snapshot_stops_include_unstaged() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "tracked.txt", "selected worktree\n");
    let held = hold_head_read(&fixture);
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_holding_head_read(
        &fixture,
        &module,
        &held,
        &["--auto", "--include-unstaged"],
        || {
            write_file(&module, "unstaged.txt", "changed in window\n");
            files_snapshot(&module)
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert!(service.requests().is_empty(), "service was called");
    let status = status_path(&module);
    assert!(status.contains("M tracked.txt"), "{status}");
    assert!(status.contains("M unstaged.txt"), "{status}");
}

#[test]
fn selected_file_with_line_break_in_name_commits_normally() {
    let name = "line\nbreak.txt";
    for include_unstaged in [false, true] {
        let (fixture, service) = fixture_with_service();
        let module = fixture.module("shared/one");
        write_file(&module, name, "base\n");
        git(&module, &["add", "--", name]);
        git(&module, &["commit", "-qm", "base line break file"]);
        let content = if include_unstaged {
            "worktree value\n"
        } else {
            "staged value\n"
        };
        write_file(&module, name, content);
        if !include_unstaged {
            git(&module, &["add", "--", name]);
        }
        service.set_content("feat: Line break name");
        let old_head = head(&module);
        let args: &[&str] = if include_unstaged {
            &["--auto", "--include-unstaged"]
        } else {
            &["--auto"]
        };
        let output = run_auto_commit(&fixture, &module, args, &auto_envs());
        let text = combined(&output);
        assert_eq!(
            output.status.code(),
            Some(0),
            "include_unstaged={include_unstaged}: {text}"
        );
        assert_ne!(
            head(&module),
            old_head,
            "include_unstaged={include_unstaged}"
        );
        assert_eq!(
            commit_message(&module),
            "feat: Line break name",
            "include_unstaged={include_unstaged}"
        );
        assert_eq!(
            git(&module, &["show", &format!("HEAD:{name}")]),
            content.trim_end(),
            "include_unstaged={include_unstaged}"
        );
        assert_eq!(
            commit_name_strings(&module),
            [name],
            "include_unstaged={include_unstaged}"
        );
        assert_eq!(status(&module), "", "include_unstaged={include_unstaged}");
        assert_eq!(service.requests().len(), 1);
    }
}

#[test]
fn staged_rename_still_commits() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    git(&module, &["mv", "tracked.txt", "renamed.txt"]);
    service.set_content("feat: Rename answer");
    let held = hold_head_read(&fixture);
    let old_head = head(&module);
    let (exit_status, stdout, stderr, ()) =
        run_holding_head_read(&fixture, &module, &held, &["--auto"], || {});
    assert_eq!(
        exit_status.code(),
        Some(0),
        "stdout={stdout}\nstderr={stderr}"
    );
    assert_ne!(head(&module), old_head);
    assert_eq!(commit_message(&module), "feat: Rename answer");
    assert_eq!(git(&module, &["show", "HEAD:renamed.txt"]), "base");
    assert!(
        !git_try(&module, &["cat-file", "-e", "HEAD:tracked.txt"])
            .status
            .success()
    );
    let mut names: Vec<String> = git(
        &module,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            "--no-renames",
            "HEAD",
        ],
    )
    .lines()
    .map(str::to_owned)
    .collect();
    names.sort();
    assert_eq!(names, ["renamed.txt", "tracked.txt"]);
    assert_eq!(service.requests().len(), 1);
    assert_eq!(status(&module), "");
}

#[test]
fn staged_deletion_still_commits() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    git(&module, &["rm", "-q", "unstaged.txt"]);
    service.set_content("feat: Delete answer");
    let held = hold_head_read(&fixture);
    let old_head = head(&module);
    let (exit_status, stdout, stderr, ()) =
        run_holding_head_read(&fixture, &module, &held, &["--auto"], || {});
    assert_eq!(
        exit_status.code(),
        Some(0),
        "stdout={stdout}\nstderr={stderr}"
    );
    assert_ne!(head(&module), old_head);
    assert_eq!(commit_message(&module), "feat: Delete answer");
    assert_eq!(commit_name_strings(&module), ["unstaged.txt"]);
    assert!(
        !git_try(&module, &["cat-file", "-e", "HEAD:unstaged.txt"])
            .status
            .success()
    );
    assert_eq!(service.requests().len(), 1);
    assert_eq!(status(&module), "");
}

#[test]
fn first_commit_still_commits() {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let repo = fixture.temp.path().join("first-repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "master"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    write_file(&repo, "first.txt", "first\n");
    git(&repo, &["add", "first.txt"]);
    service.set_content("feat: First answer");
    let held = hold_head_read(&fixture);
    let (exit_status, stdout, stderr, ()) =
        run_holding_head_read(&fixture, &repo, &held, &["--auto"], || {});
    assert_eq!(
        exit_status.code(),
        Some(0),
        "stdout={stdout}\nstderr={stderr}"
    );
    assert_eq!(commit_message(&repo), "feat: First answer");
    assert_eq!(git(&repo, &["show", "HEAD:first.txt"]), "first");
    assert_eq!(git(&repo, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(status(&repo), "");
    assert_eq!(service.requests().len(), 1);
}

#[test]
fn merge_waiting_for_commit_still_commits() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    git(&module, &["switch", "-q", "-c", "other"]);
    write_file(&module, "tracked.txt", "other side\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "other change"]);
    git(&module, &["switch", "-q", "master"]);
    write_file(&module, "tracked.txt", "master side\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "master change"]);
    let merge = git_try(&module, &["merge", "other"]);
    assert!(!merge.status.success(), "merge should conflict");
    write_file(&module, "tracked.txt", "resolved\n");
    git(&module, &["add", "tracked.txt"]);
    service.set_content("feat: Merge answer");
    let held = hold_head_read(&fixture);
    let old_head = head(&module);
    let (exit_status, stdout, stderr, ()) =
        run_holding_head_read(&fixture, &module, &held, &["--auto"], || {});
    assert_eq!(
        exit_status.code(),
        Some(0),
        "stdout={stdout}\nstderr={stderr}"
    );
    assert_ne!(head(&module), old_head);
    let parents = git(&module, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 3, "{parents}");
    assert_eq!(commit_message(&module), "feat: Merge answer");
    assert_eq!(service.requests().len(), 1);
    assert_eq!(status(&module), "");
}

#[test]
fn branch_switch_during_service_stops_before_commit() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    git(&module, &["switch", "-q", "-c", "feat/EXM-12-first"]);
    staged(&module, "branch switch test\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto"],
        "branch-switch",
        || {
            git(&module, &["switch", "-q", "-c", "feat/EXM-12-other"]);
            files_snapshot(&module)
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(branch(&module), "feat/EXM-12-other");
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert_eq!(status_path(&module), "M  tracked.txt");
    assert_eq!(service.requests().len(), 1);
}

#[test]
fn include_unstaged_change_during_service_stops_before_commit() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "tracked.txt", "first worktree\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-unstaged"],
        "unstaged-change",
        || {
            write_file(&module, "tracked.txt", "second worktree\n");
            files_snapshot(&module)
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "second worktree\n"
    );
    assert_eq!(status_path(&module), "M tracked.txt");
}

#[test]
fn unselected_tracked_file_change_during_service_stops_include_unstaged() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "tracked.txt", "selected worktree\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-unstaged"],
        "unselected-tracked-change",
        || {
            write_file(&module, "unstaged.txt", "late tracked\n");
            files_snapshot(&module)
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "selected worktree\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "late tracked\n"
    );
    let status = status_path(&module);
    assert!(status.contains("M tracked.txt"), "{status}");
    assert!(status.contains("M unstaged.txt"), "{status}");
}

#[test]
fn unselected_tracked_file_change_with_include_untracked_is_not_committed() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "new.txt", "selected new\n");
    let old_head = head(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-untracked"],
        "unselected-tracked-untracked-mode",
        || {
            write_file(&module, "unstaged.txt", "late tracked\n");
            files_snapshot(&module)
        },
    );
    assert_eq!(status.code(), Some(0), "stdout={stdout}\nstderr={stderr}");
    assert_ne!(head(&module), old_head);
    assert_eq!(commit_message(&module), "feat: Service answer");
    assert_eq!(commit_name_strings(&module), ["new.txt"]);
    assert_eq!(
        git(&module, &["show", "HEAD:unstaged.txt"]),
        "base unstaged"
    );
    assert_eq!(git(&module, &["show", ":unstaged.txt"]), "base unstaged");
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "late tracked\n"
    );
    assert_eq!(files_snapshot(&module), files_after);
    assert_eq!(status_path(&module), "M unstaged.txt");
}

#[test]
fn deleted_tracked_file_during_service_stops_include_unstaged() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "tracked.txt", "selected worktree\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-unstaged"],
        "deleted-tracked-change",
        || {
            fs::remove_file(module.join("unstaged.txt")).unwrap();
            files_snapshot(&module)
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert!(!module.join("unstaged.txt").exists());
    let status = status_path(&module);
    assert!(status.contains("M tracked.txt"), "{status}");
    assert!(status.contains("D unstaged.txt"), "{status}");
}

#[test]
fn include_untracked_change_during_service_stops_before_commit() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "new.txt", "first new\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-untracked"],
        "untracked-change",
        || {
            write_file(&module, "new.txt", "second new\n");
            files_snapshot(&module)
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert_eq!(
        fs::read_to_string(module.join("new.txt")).unwrap(),
        "second new\n"
    );
    assert_eq!(status_path(&module), "?? new.txt");
}

#[test]
fn external_index_change_during_service_stops_before_commit() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    staged(&module, "staged value\n");
    let old_head = head(&module);
    let (status, stdout, stderr, (index_after, files_after)) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto"],
        "index-change",
        || {
            write_file(&module, "extra.txt", "added later\n");
            git(&module, &["add", "extra.txt"]);
            (index_bytes(&module), files_snapshot(&module))
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_after);
    assert_eq!(files_snapshot(&module), files_after);
    let status = status_path(&module);
    assert!(status.contains("M  tracked.txt"), "{status}");
    assert!(status.contains("A  extra.txt"), "{status}");
}

#[test]
fn moved_head_during_service_stops_before_commit() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "tracked.txt", "worktree value\n");
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, (moved, files_after)) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-unstaged"],
        "head-move",
        || {
            let tree = git(&module, &["rev-parse", "HEAD^{tree}"]);
            let moved = git(
                &module,
                &["commit-tree", &tree, "-p", "HEAD", "-m", "moved head"],
            );
            git(&module, &["update-ref", "HEAD", &moved]);
            (moved, files_snapshot(&module))
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), moved);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert_eq!(status_path(&module), "M tracked.txt");
}

#[test]
fn selected_file_disappearing_during_service_is_a_change_not_snapshot_error() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "new.txt", "selected new\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-untracked"],
        "disappear",
        || {
            fs::remove_file(module.join("new.txt")).unwrap();
            files_snapshot(&module)
        },
    );
    assert_changed_stop(&status, &stdout, &stderr);
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
    assert!(!module.join("new.txt").exists());
    assert_eq!(status_path(&module), "");
}

#[test]
fn unselected_new_file_during_service_does_not_stop_the_commit() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "selected.txt", "selected\n");
    let old_head = head(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--include-untracked"],
        "unselected",
        || {
            write_file(&module, "later.txt", "not selected\n");
            files_snapshot(&module)
        },
    );
    assert_eq!(status.code(), Some(0), "stdout={stdout}\nstderr={stderr}");
    assert_ne!(head(&module), old_head);
    assert_eq!(commit_message(&module), "feat: Service answer");
    assert_eq!(commit_name_strings(&module), ["selected.txt"]);
    assert_eq!(git(&module, &["show", "HEAD:selected.txt"]), "selected");
    assert_eq!(files_snapshot(&module), files_after);
    assert_eq!(status_path(&module), "?? later.txt");
    assert!(
        !git(&module, &["ls-files"])
            .lines()
            .any(|line| line == "later.txt")
    );
}

#[test]
fn staging_during_commit_hook_after_snapshot_is_still_committed() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    staged(&module, "staged before hook\n");
    write_file(&module, "extra.txt", "staged by hook\n");
    install_hook(&module, "pre-commit", "git add extra.txt");
    service.set_content("feat: Hooked answer");
    let output = run_auto_commit(&fixture, &module, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "feat: Hooked answer");
    assert_eq!(commit_name_strings(&module), ["extra.txt", "tracked.txt"]);
    assert!(
        text.contains("Also committed (not selected): extra.txt"),
        "{text}"
    );
    assert_eq!(status(&module), "");
}

#[test]
fn hook_change_during_commit_is_allowed() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    staged(&module, "staged value\n");
    let old_head = head(&module);
    install_hook(
        &module,
        "pre-commit",
        &format!(
            "printf 'hook line\\n' >> '{}'",
            module.join("tracked.txt").display()
        ),
    );
    service.set_content("feat: Hooked answer");
    let output = run_auto_commit(&fixture, &module, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_ne!(head(&module), old_head);
    assert_eq!(commit_message(&module), "feat: Hooked answer");
    assert_eq!(git(&module, &["show", "HEAD:tracked.txt"]), "staged value");
    assert_eq!(
        fs::read_to_string(module.join("tracked.txt")).unwrap(),
        "staged value\nhook line\n"
    );
    assert_eq!(status_path(&module), "M tracked.txt");
    assert!(
        git_try(&module, &["diff", "--cached", "--quiet"])
            .status
            .success()
    );
}

#[test]
fn dry_run_does_not_compare_the_snapshot() {
    let (fixture, service) = fixture_with_service();
    let module = fixture.module("shared/one");
    write_file(&module, "tracked.txt", "first worktree\n");
    let old_head = head(&module);
    let index_before = index_bytes(&module);
    let (status, stdout, stderr, files_after) = run_with_mutation(
        &fixture,
        &module,
        &service,
        &["--auto", "--dry-run", "--include-unstaged"],
        "dry-run",
        || {
            write_file(&module, "tracked.txt", "second worktree\n");
            files_snapshot(&module)
        },
    );
    assert_eq!(status.code(), Some(0), "stdout={stdout}\nstderr={stderr}");
    assert!(stdout.contains("Dry run complete"), "{stdout}");
    assert!(!stderr.contains(CHANGED), "{stderr}");
    assert_eq!(head(&module), old_head);
    assert_eq!(index_bytes(&module), index_before);
    assert_eq!(files_snapshot(&module), files_after);
}

fn status_path(repo: &Path) -> String {
    git(repo, &["status", "--porcelain=v1"])
}
