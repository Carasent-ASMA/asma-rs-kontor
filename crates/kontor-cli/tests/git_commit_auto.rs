//! Automatic commit messages: fixed-state prompt, answer handling, service
//! failures, security boundaries, interruption and `--pull` interactions.

#[path = "git_commit_support/mod.rs"]
mod support;

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use support::*;

fn feature(module: &Path, name: &str) {
    git(module, &["switch", "-q", "-c", name]);
}

fn staged(module: &Path, content: &str) {
    write_file(module, "tracked.txt", content);
    git(module, &["add", "tracked.txt"]);
}

#[test]
fn ai_request_uses_one_fixed_state_and_normalizes_the_answer() {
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
    let other = fixture.module("shared/two");
    feature(&module, "feat/EXM-50-auto");
    staged(&module, "staged line\n");
    write_file(&module, "tracked.txt", "worktree only\n");
    write_file(&module, "unstaged.txt", "unstaged tracked\n");
    write_file(&module, "new-untracked.txt", "untracked\n");
    write_file(&other, "tracked.txt", "other repo change\n");
    let long_line = format!("Body {}", "word ".repeat(30));
    service.set_content(&format!(
        "```text\nunknown(ui): add widget.\n\n{long_line}\nCo-Authored-By: Bot <bot@example.invalid>\n\x1b[31mKeep\x1b[0m\n```\n"
    ));

    let output = run_auto_commit(&fixture, &module, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("Commit message:"), "{text}");
    assert!(text.contains("chore: EXM-50 Add widget"), "{text}");

    let requests = service.requests();
    assert_eq!(requests.len(), 1, "one service request");
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/generate-commit");
    assert_eq!(request.content_type.as_deref(), Some("application/json"));
    assert_eq!(request.authorization.as_deref(), Some(AI_HEADER));
    let body = request.json_body();
    let object = body.as_object().expect("JSON object");
    assert_eq!(object.keys().collect::<Vec<_>>(), vec!["prompt"]);
    let prompt = object["prompt"].as_str().expect("prompt string");
    assert!(
        prompt.contains(
            "Allowed types: feat, fix, docs, style, refactor, test, chore, perf, ci, build"
        )
    );
    assert!(prompt.contains("<= 72 chars total"));
    assert!(
        prompt.contains(
            "Scope guidance: Use a short lowercase scope from the changed area, or none."
        )
    );
    assert!(!prompt.contains("Dynamic scope"));
    assert!(prompt.contains("Repository: one\n"));
    assert!(prompt.contains("- tracked.txt"));
    assert!(prompt.contains("+staged line"));
    assert!(!prompt.contains("worktree only"), "{prompt}");
    assert!(!prompt.contains("unstaged tracked"), "{prompt}");
    assert!(!prompt.contains("new-untracked.txt"), "{prompt}");
    assert!(!prompt.contains("other repo change"), "{prompt}");
    assert!(!prompt.contains("shared/two"), "{prompt}");

    let message = commit_message(&module);
    assert!(
        message.starts_with("chore: EXM-50 Add widget\n"),
        "{message}"
    );
    assert!(message.contains("Body word"), "{message}");
    assert!(message.contains("Keep"), "{message}");
    assert!(!message.contains('\u{1b}'), "{message}");
    assert!(!message.contains("Co-Authored-By"), "{message}");
    assert!(!message.contains("```"), "{message}");
    assert!(
        message
            .lines()
            .skip(1)
            .all(|line| line.chars().count() <= 100),
        "{message}"
    );
    assert_eq!(commit_name_strings(&module), ["tracked.txt"]);
    assert_eq!(git(&module, &["show", "HEAD:tracked.txt"]), "staged line");
    let status = status(&module);
    assert!(status.contains("M tracked.txt"), "{status}");
    assert!(status.contains("M unstaged.txt"), "{status}");
    assert!(status.contains("?? new-untracked.txt"), "{status}");
}

#[test]
fn concurrent_worktree_change_during_service_stays_out_of_prompt_and_commit() {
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
    feature(&module, "feat/EXM-51-concurrent");
    staged(&module, "index value\n");
    let old_head = head(&module);
    service.set_content_held("feat: Slow enough");
    let mut command = auto_commit_command(&fixture, &module, &["--auto"], &auto_envs());
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while service.requests().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!service.requests().is_empty(), "service was not called");
    write_file(&module, "tracked.txt", "concurrent worktree\n");
    write_file(&module, "concurrent-new.txt", "concurrent new\n");
    service.release_held();
    let output = child.wait_with_output().unwrap();
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");

    let requests = service.requests();
    let body = requests[0].json_body();
    let prompt = body["prompt"].as_str().unwrap();
    assert!(prompt.contains("+index value"), "{prompt}");
    assert!(!prompt.contains("concurrent worktree"), "{prompt}");
    assert!(!prompt.contains("concurrent-new.txt"), "{prompt}");
    assert_eq!(commit_message(&module), "feat: EXM-51 Slow enough");
    assert_eq!(git(&module, &["show", "HEAD:tracked.txt"]), "index value");
    assert_eq!(commit_name_strings(&module), ["tracked.txt"]);
    assert_ne!(head(&module), old_head);
    let status = status(&module);
    assert!(status.contains("tracked.txt"), "{status}");
    assert!(status.contains("?? concurrent-new.txt"), "{status}");
}

#[test]
fn heuristic_provider_skips_the_configured_service() {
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
    feature(&module, "feat/EXM-52-heuristic");
    write_file(&module, "docs/guide.md", "guide\n");
    git(&module, &["add", "docs/guide.md"]);
    let output = run_auto_commit(
        &fixture,
        &module,
        &["--auto-provider", "heuristic"],
        &auto_envs(),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        service.requests().is_empty(),
        "heuristic must not call the service"
    );
    assert_eq!(commit_message(&module), "docs: EXM-52 Update one docs");
    assert_eq!(commit_name_strings(&module), ["docs/guide.md"]);
}

#[test]
fn prompt_file_inside_config_renders_every_placeholder() {
    let fixture = Fixture::new(&["shared/one"]);
    let service = MessageService::start();
    write_prompt_file(
        &fixture,
        "prompts/commit.txt",
        "CUSTOM_MARKER\nRepo={{REPO_NAME}}\nTypes={{ALLOWED_TYPES}}\nLen={{AI_SUBJECT_MAX_LEN}}\nScope={{SCOPE_INSTRUCTION}}\nFiles:\n{{CHANGED_FILES}}\nDiff:\n{{DIFF}}\n",
    );
    configure_commit_message(
        &fixture,
        Some(&service.url),
        Some("prompts/commit.txt"),
        AI_USER_ENV,
        AI_TOKEN_ENV,
    );
    let module = fixture.module("shared/one");
    feature(&module, "feat/EXM-53-prompt");
    staged(&module, "custom staged\n");
    service.set_content("feat: Custom prompt");
    let output = run_auto_commit(
        &fixture,
        &module,
        &["--auto", "--print-prompt"],
        &auto_envs(),
    );
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("AI prompt preview:"), "{text}");
    assert!(text.contains("CUSTOM_MARKER"), "{text}");
    assert!(!text.contains(AI_TOKEN), "{text}");
    assert!(!text.contains(AI_BASIC), "{text}");
    assert!(!text.contains(AI_HEADER), "{text}");
    let requests = service.requests();
    let body = requests[0].json_body();
    let prompt = body["prompt"].as_str().unwrap();
    assert!(prompt.contains("CUSTOM_MARKER"), "{prompt}");
    assert!(prompt.contains("Repo=one"), "{prompt}");
    assert!(
        prompt.contains("Types=feat, fix, docs, style, refactor, test, chore, perf, ci, build")
    );
    assert!(prompt.contains("Len=72"));
    assert!(prompt.contains("Scope=Use a short lowercase scope from the changed area, or none."));
    assert!(prompt.contains("- tracked.txt"));
    assert!(prompt.contains("+custom staged"));
    assert!(!prompt.contains("{{"), "{prompt}");
    assert_eq!(commit_message(&module), "feat: EXM-53 Custom prompt");
}

#[test]
fn lockfiles_are_excluded_by_name_and_large_diff_notes_are_kept() {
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
    feature(&module, "feat/EXM-54-budget");
    write_file(&module, "tracked.txt", "small visible change\n");
    write_file(
        &module,
        "package-lock.json",
        &"LOCK_SECRET_MARKER\n".repeat(100),
    );
    write_file(&module, "pnpm-lock.yaml", "PNPM_SECRET_MARKER\n");
    write_file(&module, "docs/pnpm.lock", "PNPM_NESTED_MARKER\n");
    write_file(&module, "package-lock.json.bak", "BAK_VISIBLE_MARKER\n");
    write_file(
        &module,
        "large.txt",
        &format!("{}\nLARGE_UNIQUE_MARKER\n", "large line\n".repeat(15000)),
    );
    git(
        &module,
        &[
            "add",
            "tracked.txt",
            "package-lock.json",
            "pnpm-lock.yaml",
            "docs/pnpm.lock",
            "package-lock.json.bak",
            "large.txt",
        ],
    );
    service.set_content("feat: Handle big files");
    let output = run_auto_commit(&fixture, &module, &["--auto"], &auto_envs());
    let text = combined(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    let body = service.requests()[0].json_body();
    let prompt = body["prompt"].as_str().unwrap();
    assert!(prompt.contains("Excluded lockfile diff content (file names retained above):"));
    assert!(prompt.contains("- package-lock.json"));
    assert!(prompt.contains("- pnpm-lock.yaml"));
    assert!(prompt.contains("- docs/pnpm.lock"));
    assert!(
        prompt.contains("Excluded large diff content (file names and changed symbols retained):")
    );
    assert!(prompt.contains("- large.txt (large diff omitted)"));
    assert!(prompt.contains("+small visible change"), "{prompt}");
    assert!(prompt.contains("BAK_VISIBLE_MARKER"), "{prompt}");
    assert!(!prompt.contains("LOCK_SECRET_MARKER"), "lock diff leaked");
    assert!(!prompt.contains("PNPM_SECRET_MARKER"), "lock diff leaked");
    assert!(
        !prompt.contains("PNPM_NESTED_MARKER"),
        "nested lock diff leaked"
    );
    assert!(!prompt.contains("LARGE_UNIQUE_MARKER"), "large diff leaked");
    assert!(
        prompt.len() < 100_000,
        "prompt stayed bounded: {}",
        prompt.len()
    );
    assert_eq!(commit_message(&module), "feat: EXM-54 Handle big files");
}
