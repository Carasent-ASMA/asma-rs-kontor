//! `kontor git commit` on real Git repositories and local bare remotes.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn write_tooling(fixture: &Fixture, body: &str) {
    fs::create_dir_all(fixture.config.join("orchestration")).unwrap();
    fs::write(fixture.config.join("orchestration/tooling.yml"), body).unwrap();
}

fn staged_change(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

fn assert_unchanged(repo: &Path, head_before: &str, index_before: &Option<Vec<u8>>, label: &str) {
    assert_eq!(head(repo), head_before, "{label}: HEAD moved");
    assert_eq!(index_bytes(repo), *index_before, "{label}: index changed");
}

#[test]
fn smoke_commits_and_pushes_in_all_three_git_layouts() {
    for (name, layout) in [
        ("in-folder", ModuleLayout::InFolder),
        ("external-git-dir", ModuleLayout::ExternalGitDir),
        ("separate-git-dir", ModuleLayout::SeparateGitDir),
    ] {
        let fixture = Fixture::with_layout(&["shared/one"], layout);
        let module = fixture.module("shared/one");
        feature(&module, "feat/EXM-1-smoke");
        write_file(&module, "tracked.txt", "changed\n");
        git(&module, &["add", "tracked.txt"]);
        let output = commit(&fixture, &module, &["-m", "feat: Add smoke", "--push"]);
        let text = combined(&output);
        assert_eq!(output.status.code(), Some(0), "{name}: {text}");
        assert!(text.contains("Repository: shared/one"), "{name}: {text}");
        assert!(text.contains("Branch: feat/EXM-1-smoke"), "{name}: {text}");
        assert!(
            text.contains(&format!("Commit: {} feat: Add smoke", head(&module))),
            "{name}: {text}"
        );
        assert!(
            text.contains("Push target: origin -> refs/heads/feat/EXM-1-smoke"),
            "{name}: {text}"
        );
        assert!(
            text.contains("Pushed: origin -> refs/heads/feat/EXM-1-smoke"),
            "{name}: {text}"
        );
        assert_eq!(branch(&module), "feat/EXM-1-smoke", "{name}");
        assert_eq!(
            git(
                &fixture.origin("shared/one"),
                &["rev-parse", "refs/heads/feat/EXM-1-smoke"]
            ),
            head(&module),
            "{name}"
        );
        assert_eq!(
            git(
                &module,
                &["config", "--get", "branch.feat/EXM-1-smoke.remote"]
            ),
            "origin",
            "{name}"
        );
        assert_eq!(
            git(
                &module,
                &["config", "--get", "branch.feat/EXM-1-smoke.merge"]
            ),
            "refs/heads/feat/EXM-1-smoke",
            "{name}"
        );
        assert_eq!(
            git(&module, &["log", "-1", "--format=%B"]),
            "feat: Add smoke",
            "{name}"
        );
        assert_clean(&module, name);
    }
}

#[test]
fn default_mode_commits_exactly_staged_files_and_moves_only_head() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-1-staged");
    write_file(&module, "tracked.txt", "staged change\n");
    git(&module, &["add", "tracked.txt"]);
    write_file(&module, "unstaged.txt", "unstaged change\n");
    write_file(&module, "new file.txt", "untracked\n");
    let before_refs = refs_snapshot(&module);
    let old_head = head(&module);

    let output = commit(&fixture, &module, &["-m", "feat: Commit staged only"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Selected files (1):"), "{text}");
    assert!(text.contains("  tracked.txt"), "{text}");
    assert_eq!(commit_name_strings(&module), ["tracked.txt"]);
    assert_eq!(commit_message(&module), "feat: Commit staged only");
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged change\n"
    );
    assert_eq!(
        fs::read_to_string(module.join("new file.txt")).unwrap(),
        "untracked\n"
    );
    assert!(git(&module, &["diff", "--cached", "--name-only"]).is_empty());
    let after_refs = refs_snapshot(&module);
    for (name, oid) in &before_refs {
        if name == "refs/heads/feat/EXM-1-staged" {
            assert_eq!(oid, &old_head);
        } else {
            assert_eq!(after_refs.get(name), Some(oid), "ref {name} moved");
        }
    }
    assert_eq!(
        after_refs.len(),
        before_refs.len(),
        "no new refs were created"
    );
    assert_ne!(head(&module), old_head);
}

#[test]
fn include_unstaged_and_untracked_handle_awkward_names_and_ignored_files() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    let tracked = [
        "norsk-æøå.txt",
        "with space and 'quote'.txt",
        "line\nbreak.txt",
        "-leading-dash.txt",
    ];
    for name in tracked {
        write_file(&module, name, "base\n");
    }
    write_file(&module, ".gitignore", "*.ignored\n");
    git(
        &module,
        &[
            "add",
            "--",
            "norsk-æøå.txt",
            "with space and 'quote'.txt",
            "line\nbreak.txt",
            "-leading-dash.txt",
            ".gitignore",
        ],
    );
    git(&module, &["commit", "-qm", "awkward names base"]);
    feature(&module, "feat/EXM-2-awkward");

    write_file(&module, "tracked.txt", "changed tracked\n");
    git(&module, &["add", "tracked.txt"]);
    write_file(&module, "unstaged.txt", "changed unstaged\n");
    write_file(&module, "norsk-æøå.txt", "endret\n");
    write_file(&module, "line\nbreak.txt", "changed\n");
    fs::remove_file(module.join("with space and 'quote'.txt")).unwrap();
    let untracked = [
        "untracked æøå with space.txt",
        "line\nbreak-new.txt",
        "-new-dash.txt",
        "--double-dash.txt",
    ];
    for name in untracked {
        write_file(&module, name, "new\n");
    }
    write_file(&module, "secret.ignored", "ignored\n");

    let output = commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Include awkward files",
            "--include-unstaged",
            "--include-untracked",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Selected files (9):"), "{text}");
    assert!(text.contains("norsk-æøå.txt"), "{text}");
    assert!(text.contains("line\\nbreak-new.txt"), "{text}");
    assert!(text.contains("line\\nbreak.txt"), "{text}");
    let mut expected: Vec<Vec<u8>> = vec![
        b"tracked.txt".to_vec(),
        b"unstaged.txt".to_vec(),
        "norsk-æøå.txt".as_bytes().to_vec(),
        "with space and 'quote'.txt".as_bytes().to_vec(),
        b"line\nbreak.txt".to_vec(),
        "untracked æøå with space.txt".as_bytes().to_vec(),
        b"line\nbreak-new.txt".to_vec(),
        b"-new-dash.txt".to_vec(),
        b"--double-dash.txt".to_vec(),
    ];
    expected.sort();
    let mut actual = commit_names(&module);
    actual.sort();
    assert_eq!(actual, expected);
    assert_eq!(
        fs::read_to_string(module.join("secret.ignored")).unwrap(),
        "ignored\n"
    );
    assert!(
        !commit_name_strings(&module)
            .iter()
            .any(|name| name.contains("ignored"))
    );
    assert_clean(&module, "after all selected files are committed");
}

#[test]
fn include_unstaged_only_leaves_untracked_and_include_untracked_only_leaves_unstaged() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-3-modes");
    write_file(&module, "unstaged.txt", "unstaged change\n");
    write_file(&module, "new.txt", "untracked\n");

    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Untracked only", "--include-untracked"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_name_strings(&module), ["new.txt"]);
    assert_eq!(
        fs::read_to_string(module.join("unstaged.txt")).unwrap(),
        "unstaged change\n"
    );
    assert!(index_state(&module).contains("unstaged.txt"));
    assert_eq!(status(&module), "M unstaged.txt");

    write_file(&module, "another.txt", "untracked again\n");
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Unstaged only", "--include-unstaged"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_name_strings(&module), ["unstaged.txt"]);
    assert_eq!(status(&module), "?? another.txt");
}

#[test]
fn selected_file_list_stops_at_twenty_and_reports_the_rest() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-4-many");
    for index in 0..23 {
        write_file(&module, &format!("file-{index:02}.txt"), "x\n");
    }
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Many files", "--include-untracked", "--dry-run"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Selected files (23):"), "{text}");
    assert!(text.contains("... and 3 more"), "{text}");
    let listed = text
        .lines()
        .filter(|line| line.starts_with("  file-"))
        .count();
    assert_eq!(listed, 20, "{text}");
    assert_eq!(head(&module), git(&module, &["rev-parse", "master"]));
    assert_eq!(status(&module).lines().count(), 23);
}

#[test]
fn message_rules_markers_and_protected_notice() {
    let fixture = Fixture::new(&["shared/one"]);
    write_tooling(
        &fixture,
        "schema_version: 1\ngit:\n  commit_types: [feat, docs]\n  subject_max_length: 40\n  ai_subject_max_length: 40\n  hook_subject_max_length: 40\n  summary_initial: uppercase_ascii\n",
    );
    let module = fixture.module("shared/one");
    staged_change(&module, "one\n");
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let invalid = [
        "fix: Not an allowed type",
        "feat: lowercase description",
        "feat: Ends with period.",
        "feat: This subject is much too long for forty characters",
        "not a valid subject",
        "-leading dash is data",
    ];
    for message in invalid {
        let output = commit(&fixture, &module, &["-m", message]);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{message}: {text}");
        assert!(
            text.contains("Invalid commit message") || text.contains("invalid subject line"),
            "{message}: {text}"
        );
        assert!(!text.contains("unexpected argument"), "{message}: {text}");
        assert!(!text.contains("Commit: "), "{message}: {text}");
        assert_unchanged(&module, &head_before, &index_before, message);
    }

    let output = commit(
        &fixture,
        &module,
        &[
            "-m",
            "docs!(api): Short change\n\nBody line\n- bullet item",
            "--skip-jira-key",
            "--force-release",
            "--skip-build",
            "--allow-protected-push",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let message = commit_message(&module);
    let expected = "docs!(api): Short change\n\nBody line\n- bullet item\n\n--skip-jira-key\n\n--force-release\n\n[skip build]\n\n[EXM-POLICY] --allow-protected-push was used for this commit flow by Test.\nPushing to protected branches may fail or violate team policy if you are not authorized.";
    assert_eq!(message, expected);
}

#[test]
fn tracker_only_subject_warns_and_markers_are_not_duplicated() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-5-tracker");
    write_file(&module, "tracked.txt", "one\n");
    git(&module, &["add", "tracked.txt"]);
    let output = commit(&fixture, &module, &["-m", "EXM-12 Do the thing"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("has no conventional type"), "{text}");
    assert!(text.contains("--force-release"), "{text}");
    assert_eq!(commit_message(&module), "EXM-12 Do the thing");

    write_file(&module, "tracked.txt", "two\n");
    git(&module, &["add", "tracked.txt"]);
    let output = commit(
        &fixture,
        &module,
        &[
            "-m",
            "EXM-13 Ship it",
            "--skip-jira-key",
            "--force-release",
            "--skip-build",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("has no conventional type"), "{text}");
    let message = commit_message(&module);
    assert_eq!(
        message,
        "EXM-13 Ship it\n\n--skip-jira-key\n\n--force-release\n\n[skip build]"
    );

    write_file(&module, "tracked.txt", "three\n");
    git(&module, &["add", "tracked.txt"]);
    let output = commit(
        &fixture,
        &module,
        &["-m", "EXM-14 Again\n\n[skip build]", "--skip-build"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let message = commit_message(&module);
    assert_eq!(message, "EXM-14 Again\n\n[skip build]");
    assert_eq!(message.matches("[skip build]").count(), 1);
}

#[test]
fn summary_initial_any_accepts_lowercase_and_any_initial() {
    let fixture = Fixture::new(&["shared/one"]);
    write_tooling(
        &fixture,
        "schema_version: 1\ngit:\n  commit_types: [feat, chore]\n  subject_max_length: 72\n  ai_subject_max_length: 72\n  hook_subject_max_length: 72\n  summary_initial: any\n",
    );
    let module = fixture.module("shared/one");
    staged_change(&module, "one\n");
    let output = commit(&fixture, &module, &["-m", "feat: lowercase works"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "feat: lowercase works");
}

#[test]
fn missing_message_and_empty_tree_refuse_without_changes() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    staged_change(&module, "one\n");
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &[]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("-m"), "{text}");
    assert!(!text.contains("Commit: "), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "missing message");

    git(&module, &["reset", "-q", "HEAD", "--", "tracked.txt"]);
    write_file(&module, "tracked.txt", "base\n");
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: Nothing to commit"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        text.to_lowercase().contains("no changes to commit"),
        "{text}"
    );
    assert!(!text.contains("Commit: "), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "nothing to commit");
}

#[test]
fn leading_dash_paths_are_staged_as_data() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    write_file(&module, "-tracked-dash.txt", "base\n");
    git(&module, &["add", "--", "-tracked-dash.txt"]);
    git(&module, &["commit", "-qm", "dash base"]);
    feature(&module, "feat/EXM-6-dash");
    write_file(&module, "-tracked-dash.txt", "changed\n");
    write_file(&module, "--new-dash.txt", "new\n");
    let output = commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Handle leading dash paths",
            "--include-unstaged",
            "--include-untracked",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        commit_name_strings(&module),
        ["--new-dash.txt", "-tracked-dash.txt"]
    );
    assert_clean(&module, "dash paths");
}

#[test]
fn dry_run_plans_without_touching_index_refs_hooks_or_remote() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-7-dry");
    write_file(&module, "tracked.txt", "changed\n");
    git(&module, &["add", "tracked.txt"]);
    write_file(&module, "unstaged.txt", "changed too\n");
    let marker = fixture.temp.path().join("pre-commit-ran");
    install_hook(
        &module,
        "pre-commit",
        &format!("touch '{}'\n", marker.display()),
    );
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let refs_before = refs_snapshot(&module);
    let remote_before = git(
        &fixture.origin("shared/one"),
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    );
    let output = commit(
        &fixture,
        &module,
        &[
            "-m",
            "feat: Plan only",
            "--include-unstaged",
            "--push",
            "--dry-run",
            "--show-commands",
            "--verbose",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Selected files (2):"), "{text}");
    assert!(text.contains("Commit message:"), "{text}");
    assert!(text.contains("commit -a -m 'feat: Plan only'"), "{text}");
    assert!(!text.contains("add --update"), "{text}");
    assert!(
        text.contains("push --set-upstream origin HEAD:refs/heads/feat/EXM-7-dry"),
        "{text}"
    );
    assert!(
        text.contains("Push target: origin -> refs/heads/feat/EXM-7-dry"),
        "{text}"
    );
    assert!(text.contains("Dry run complete"), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "dry run");
    assert_eq!(refs_snapshot(&module), refs_before);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["for-each-ref", "--format=%(refname) %(objectname)"]
        ),
        remote_before
    );
    assert!(!marker.exists(), "dry run must not run hooks");
}

fn conflict_fixture() -> (Fixture, std::path::PathBuf) {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["switch", "-q", "-c", "other"]);
    write_file(&module, "tracked.txt", "other side\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "other change"]);
    git(&module, &["switch", "-q", "master"]);
    write_file(&module, "tracked.txt", "master side\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "master change"]);
    (fixture, module)
}

#[test]
fn refuses_unfinished_merge_with_conflicts_and_commits_resolved_merge() {
    let (fixture, module) = conflict_fixture();
    let merge = git_try(&module, &["merge", "other"]);
    assert!(!merge.status.success());
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let files_before = files_snapshot(&module);
    let output = commit(&fixture, &module, &["-m", "feat: Resolve merge"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("conflicted files"), "{text}");
    assert!(text.contains("tracked.txt"), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "unresolved merge");
    assert_eq!(files_snapshot(&module), files_before);

    write_file(&module, "tracked.txt", "resolved\n");
    git(&module, &["add", "tracked.txt"]);
    let output = commit(&fixture, &module, &["-m", "feat: Resolve merge"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let parents = git(&module, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 3, "{parents}");
    assert_eq!(commit_message(&module), "feat: Resolve merge");
    assert_clean(&module, "resolved merge");
}

#[test]
fn refuses_unfinished_rebase_even_after_conflicts_are_resolved() {
    let (fixture, module) = conflict_fixture();
    let rebase = git_try(&module, &["rebase", "other"]);
    assert!(!rebase.status.success());
    write_file(&module, "tracked.txt", "resolved\n");
    git(&module, &["add", "tracked.txt"]);
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: During rebase"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("unfinished rebase"), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "rebase");
    assert!(!text.contains("Commit: "), "{text}");
}

#[test]
fn refuses_unfinished_cherry_pick_and_revert() {
    let (fixture, module) = conflict_fixture();
    let other = git(&module, &["rev-parse", "other"]);
    let picked = git_try(&module, &["cherry-pick", &other]);
    assert!(!picked.status.success());
    write_file(&module, "tracked.txt", "resolved\n");
    git(&module, &["add", "tracked.txt"]);
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: During cherry-pick"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("cherry-pick"), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "cherry-pick");

    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    write_file(&module, "tracked.txt", "original\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "base editable"]);
    write_file(&module, "tracked.txt", "edit one\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "edit one"]);
    let edit = head(&module);
    write_file(&module, "tracked.txt", "edit two\n");
    git(&module, &["add", "tracked.txt"]);
    git(&module, &["commit", "-qm", "edit two"]);
    let reverted = git_try(&module, &["revert", "--no-edit", &edit]);
    assert!(!reverted.status.success());
    write_file(&module, "tracked.txt", "resolved\n");
    git(&module, &["add", "tracked.txt"]);
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: During revert"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("revert"), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "revert");
}

#[test]
fn refuses_detached_head_and_index_lock() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    git(&module, &["switch", "-q", "--detach"]);
    staged_change(&module, "detached\n");
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: Detached"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("detached HEAD"), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "detached");

    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    staged_change(&module, "locked\n");
    let lock = git_path(&module, "index.lock");
    fs::write(&lock, "lock").unwrap();
    let head_before = head(&module);
    let index_before = index_bytes(&module);
    let output = commit(&fixture, &module, &["-m", "feat: Locked"]);
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("index.lock"), "{text}");
    assert_unchanged(&module, &head_before, &index_before, "index.lock");
    fs::remove_file(lock).unwrap();
}

#[test]
fn hook_failure_keeps_index_without_restore_in_all_layouts() {
    for (name, layout) in [
        ("in-folder", ModuleLayout::InFolder),
        ("external-git-dir", ModuleLayout::ExternalGitDir),
        ("separate-git-dir", ModuleLayout::SeparateGitDir),
    ] {
        let fixture = Fixture::with_layout(&["shared/one"], layout);
        let module = fixture.module("shared/one");
        feature(&module, "feat/EXM-8-restore");
        write_file(&module, "tracked.txt", "staged\n");
        git(&module, &["add", "tracked.txt"]);
        write_file(&module, "unstaged.txt", "unstaged\n");
        install_hook(
            &module,
            "pre-commit",
            "printf 'hook touch\\n' > hook-left.txt\nexit 1\n",
        );
        let head_before = head(&module);
        let index_before = index_bytes(&module);
        let output = commit(
            &fixture,
            &module,
            &["-m", "feat: Hook refuses", "--include-unstaged"],
        );
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{name}: {text}");
        assert_unchanged(&module, &head_before, &index_before, name);
        let after_status = status(&module);
        assert!(
            after_status.contains("unstaged.txt"),
            "{name}: {after_status}"
        );
        assert!(
            after_status.contains("hook-left.txt"),
            "{name}: {after_status}"
        );
        assert!(!text.contains("Index restored"), "{name}: {text}");
        assert!(!text.contains("unchanged"), "{name}: {text}");
        assert!(
            text.contains("Uncommitted files remaining in shared/one: 3"),
            "{name}: {text}"
        );
        assert!(!text.contains("hook-left.txt"), "{name}: {text}");
        assert!(
            text.contains("Commit failed in shared/one"),
            "{name}: {text}"
        );
        assert!(!text.contains("Commit: "), "{name}: {text}");
        assert_eq!(
            fs::read_to_string(module.join("hook-left.txt")).unwrap(),
            "hook touch\n",
            "{name}"
        );
        assert_eq!(
            fs::read_to_string(module.join("unstaged.txt")).unwrap(),
            "unstaged\n",
            "{name}"
        );
    }
}

#[test]
fn hooks_run_once_in_plain_git_env_without_jira_and_leave_changes_reported() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-9-hooks");
    staged_change(&module, "hook commit\n");
    let log = fixture.temp.path().join("hook-log");
    let env_log = fixture.temp.path().join("hook-env");
    let body = format!(
        "echo pre-commit >> '{}'\nenv > '{}'\n",
        log.display(),
        env_log.display()
    );
    install_hook(&module, "pre-commit", &body);
    install_hook(
        &module,
        "commit-msg",
        &format!("echo commit-msg >> '{}'\n", log.display()),
    );
    install_hook(
        &module,
        "post-commit",
        &format!(
            "echo post-commit >> '{}'\nprintf 'after hook\\n' > after-hook.txt\n",
            log.display()
        ),
    );
    let mut command = commit_command(&fixture, &module, &["-m", "feat: Hooks once"]);
    command
        .env("JIRA_EMAIL", "person@example.invalid")
        .env("JIRA_API_TOKEN", "secret-token")
        .env("JIRA_CUSTOM_LOGIN", "secret-other")
        .env("KONTOR_TEST_HOOK_ENV", "kept");
    let output = command.output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "pre-commit\ncommit-msg\npost-commit\n"
    );
    let env = fs::read_to_string(&env_log).unwrap();
    assert!(
        !env.lines().any(|line| line.starts_with("JIRA_")),
        "JIRA variables leaked into hook env:\n{env}"
    );
    assert!(
        env.lines().any(|line| line == "GIT_TERMINAL_PROMPT=0"),
        "without a terminal Git must disable terminal prompts:\n{env}"
    );
    assert!(env.contains("KONTOR_TEST_HOOK_ENV=kept"), "{env}");
    assert!(
        text.contains("Uncommitted files remaining in shared/one: 1"),
        "{text}"
    );
    assert!(!text.contains("after-hook.txt"), "{text}");
    assert_eq!(
        fs::read_to_string(module.join("after-hook.txt")).unwrap(),
        "after hook\n"
    );
}

#[test]
fn repository_choice_paths_short_name_root_linked_worktree_and_external() {
    // Root alias.
    let fixture = Fixture::new(&["shared/one", "shared/two"]);
    let root = fixture.root.clone();
    feature(&root, "feat/EXM-10-root");
    write_file(&root, "root-change.txt", "root\n");
    git(&root, &["add", "root-change.txt"]);
    let output = commit(
        &fixture,
        &root,
        &[
            "--repo",
            "example-root",
            "-m",
            "feat: Root change",
            "--push",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Repository: example-root"), "{text}");
    assert_eq!(
        git(
            &fixture.temp.path().join("root-origin.git"),
            &["rev-parse", "refs/heads/feat/EXM-10-root"]
        ),
        head(&root)
    );

    // Catalog path and short name.
    let module = fixture.module("shared/one");
    let module_again = fixture.module("shared/two");
    feature(&module, "feat/EXM-11-path");
    staged_change(&module, "path\n");
    let output = commit(
        &fixture,
        &root,
        &["--repo", "shared/one", "-m", "feat: By path"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Repository: shared/one"), "{text}");

    feature(&module_again, "feat/EXM-12-name");
    write_file(&module_again, "tracked.txt", "name\n");
    git(&module_again, &["add", "tracked.txt"]);
    let output = commit(&fixture, &root, &["--repo", "two", "-m", "feat: By name"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Repository: shared/two"), "{text}");

    // Linked worktree of a catalog repository.
    let worktree = fixture.temp.path().join("linked-one");
    git(
        &module,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/EXM-13-linked",
            worktree.to_str().unwrap(),
            "master",
        ],
    );
    write_file(&worktree, "tracked.txt", "linked\n");
    git(&worktree, &["add", "tracked.txt"]);
    let canonical_branch = branch(&module);
    let canonical_head = head(&module);
    let output = commit(
        &fixture,
        &worktree,
        &["-m", "feat: Linked change", "--push"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Repository: shared/one"), "{text}");
    assert!(text.contains("Branch: feat/EXM-13-linked"), "{text}");
    assert_eq!(branch(&worktree), "feat/EXM-13-linked");
    assert_eq!(branch(&module), canonical_branch);
    assert_eq!(head(&module), canonical_head);
    assert_eq!(
        git(
            &fixture.origin("shared/one"),
            &["rev-parse", "refs/heads/feat/EXM-13-linked"]
        ),
        head(&worktree)
    );

    // A repository outside the catalog, selected by the current folder.
    let external = fixture.temp.path().join("external-repo");
    let external_origin = fixture.temp.path().join("external-origin.git");
    init_repo(&external, Some(&external_origin));
    feature(&external, "feat/EXM-14-external");
    write_file(&external, "tracked.txt", "external\n");
    git(&external, &["add", "tracked.txt"]);
    let output = commit(
        &fixture,
        &external,
        &["-m", "feat: External change", "--push"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Repository: external-repo"), "{text}");
    assert_eq!(
        git(
            &external_origin,
            &["rev-parse", "refs/heads/feat/EXM-14-external"]
        ),
        head(&external)
    );

    // `all` and `*` are not multi-repo scopes for this command.
    for scope in ["all", "*"] {
        let output = commit(&fixture, &root, &["--repo", scope, "-m", "feat: Nope"]);
        let text = combined(&output);
        assert_ne!(output.status.code(), Some(0), "{scope}: {text}");
        assert!(text.contains("one repository"), "{scope}: {text}");
    }

    // An absolute path to an uncatalogued repository.
    write_file(&external, "tracked.txt", "external two\n");
    git(&external, &["add", "tracked.txt"]);
    let output = commit(
        &fixture,
        &root,
        &[
            "--repo",
            external.to_str().unwrap(),
            "-m",
            "feat: External by path",
        ],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Repository: external-repo"), "{text}");
}

#[test]
fn tooling_rules_ignore_unknown_commit_types_and_missing_file_uses_defaults() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    staged_change(&module, "defaults\n");
    let output = commit(&fixture, &module, &["-m", "perf: Improve work"]);
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert_eq!(commit_message(&module), "perf: Improve work");
}

#[test]
fn selected_names_are_not_reordered_by_commit() {
    let fixture = Fixture::new(&["shared/one"]);
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-15-order");
    let names = ["zeta.txt", "alpha.txt", "middle.txt"];
    for name in names {
        write_file(&module, name, "x\n");
    }
    let output = commit(
        &fixture,
        &module,
        &["-m", "feat: Order files", "--include-untracked"],
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let committed: BTreeSet<String> = commit_name_strings(&module).into_iter().collect();
    let expected: BTreeSet<String> = names.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(committed, expected);
}
