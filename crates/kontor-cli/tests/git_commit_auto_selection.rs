//! The prompt diff snapshot must match exactly what the commit records in
//! default, `--include-unstaged` and `--include-untracked` modes.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::Path;

use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn setup(name: &str) -> (Fixture, MessageService, std::path::PathBuf) {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    configure_commit_message(
        &fixture,
        Some(&service.url),
        None,
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, name);
    service.set_content("feat: Selection matches content");
    (fixture, service, module)
}

fn prompt_for(service: &MessageService) -> String {
    let requests = service.requests();
    let body = requests.last().unwrap().json_body();
    body["prompt"].as_str().unwrap().to_owned()
}

#[test]
fn default_mode_prompt_sends_only_the_staged_index() {
    let (fixture, service, module) = setup("feat/EXM-90-staged");
    write_file(&module, "tracked.txt", "staged A\n");
    git(&module, &["add", "tracked.txt"]);
    write_file(&module, "tracked.txt", "unstaged A\n");
    write_file(&module, "untracked-a.txt", "untracked A\n");
    let output = run_auto_commit(&fixture, &module, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let prompt = prompt_for(&service);
    assert!(prompt.contains("+staged A"), "{prompt}");
    assert!(!prompt.contains("+unstaged A"), "{prompt}");
    assert!(!prompt.contains("untracked-a.txt"), "{prompt}");
    assert_eq!(git(&module, &["show", "HEAD:tracked.txt"]), "staged A");
    assert_eq!(commit_name_strings(&module), ["tracked.txt"]);
}

#[test]
fn include_unstaged_prompt_and_commit_use_the_worktree_content() {
    let (fixture, service, module) = setup("feat/EXM-91-unstaged");
    write_file(&module, "tracked.txt", "staged B\n");
    git(&module, &["add", "tracked.txt"]);
    write_file(&module, "tracked.txt", "unstaged B\n");
    write_file(&module, "untracked-b.txt", "untracked B\n");
    let output = run_auto_commit(
        &fixture,
        &module,
        &["--auto", "--include-unstaged"],
        &auto_envs(),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let prompt = prompt_for(&service);
    assert!(prompt.contains("+unstaged B"), "{prompt}");
    assert!(!prompt.contains("+staged B"), "{prompt}");
    assert!(!prompt.contains("untracked-b.txt"), "{prompt}");
    assert_eq!(git(&module, &["show", "HEAD:tracked.txt"]), "unstaged B");
    assert_eq!(commit_name_strings(&module), ["tracked.txt"]);
    assert!(status(&module).contains("?? untracked-b.txt"));
}

#[test]
fn include_untracked_prompt_and_commit_use_the_staged_and_new_files() {
    let (fixture, service, module) = setup("feat/EXM-92-untracked");
    write_file(&module, "tracked.txt", "staged C\n");
    git(&module, &["add", "tracked.txt"]);
    write_file(&module, "tracked.txt", "unstaged C\n");
    write_file(&module, "untracked-c.txt", "untracked C\n");
    let output = run_auto_commit(
        &fixture,
        &module,
        &["--auto", "--include-untracked"],
        &auto_envs(),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let prompt = prompt_for(&service);
    assert!(prompt.contains("+staged C"), "{prompt}");
    assert!(prompt.contains("+untracked C"), "{prompt}");
    assert!(!prompt.contains("unstaged C"), "{prompt}");
    assert_eq!(git(&module, &["show", "HEAD:tracked.txt"]), "staged C");
    assert_eq!(
        git(&module, &["show", "HEAD:untracked-c.txt"]),
        "untracked C"
    );
    let mut names = commit_name_strings(&module);
    names.sort();
    assert_eq!(names, ["tracked.txt", "untracked-c.txt"]);
}
