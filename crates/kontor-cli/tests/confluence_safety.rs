//! Safety refusals, progress reporting, duplicate titles and address checks.

#[path = "confluence_support/mod.rs"]
mod support;

use std::fs;
use support::*;

fn write(path: &std::path::Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

#[test]
fn pull_refuses_another_pages_file_and_uses_page_id_for_empty_names() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let first = server.add_page("SPACE", "Same Name", None, "<p>first</p>");
    let out = temp.path().join("out");
    let output = run(&config, &["pull", &first, "--to", out.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let file = out.join("same-name.md");
    let before = fs::read_to_string(&file).unwrap();
    let second = server.add_page("SPACE", "Same-Name", None, "<p>second</p>");
    let output = run(&config, &["pull", &second, "--to", out.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains(&format!("belongs to Confluence page {first}")),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), before);

    let third = server.add_page("SPACE", "***", None, "<p>third</p>");
    let out_empty = temp.path().join("out-empty");
    let output = run(
        &config,
        &["pull", &third, "--to", out_empty.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(out_empty.join(format!("{third}.md")).is_file());
    for directory in [&out, &out_empty] {
        for entry in fs::read_dir(directory).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".kontor-"), "temporary file left: {name}");
        }
    }
}

#[test]
fn sync_refuses_another_pages_file_and_colliding_remote_filenames() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let real = server.add_page("SPACE", "Doc", None, "<p>remote</p>");
    let source = temp.path().join("doc.md");
    write(
        &source,
        "---\nconfluence_id: \"999\"\nconfluence_version: 0\n---\n\nlocal\n",
    );
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains(&format!("belongs to Confluence page 999, not page {real}")),
        "{}",
        stderr(&output)
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );

    let other = Server::start();
    let (temp2, config2) = fixture(&other);
    other.add_page("SPACE", "A-B", None, "<p>one</p>");
    other.add_page("SPACE", "A B", None, "<p>two</p>");
    let folder = temp2.path().join("empty");
    fs::create_dir_all(&folder).unwrap();
    let output = run(
        &config2,
        &["sync", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("A-B") && text.contains("A B"), "{text}");
    assert!(text.contains("same local file"), "{text}");
    assert!(fs::read_dir(&folder).unwrap().next().is_none());
    assert!(
        other
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn sync_refuses_two_local_files_with_the_same_title_before_writing() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let source = temp.path().join("source");
    let first = source.join("one/same.md");
    let second = source.join("two/same.md");
    write(&first, "# Same\n\none\n");
    write(&second, "# Same\n\ntwo\n");
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("same.md"), "{text}");
    assert!(
        text.contains("one/same.md") && text.contains("two/same.md"),
        "{text}"
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "no write before duplicate refusal"
    );
    assert!(server.page_by_title("SPACE", "Same").is_none());
}

#[test]
fn publish_and_sync_refuse_unresolved_conflict_markers() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("conflict.md");
    write(
        &file,
        "---\ntitle: Conflict\n---\n\n<<<<<<< LOCAL\nmine\n=======\ntheirs\n>>>>>>> CONFLUENCE\n",
    );
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("conflict markers"),
        "{}",
        stderr(&output)
    );
    assert!(server.requests().is_empty());

    let output = run(&config, &["sync", file.to_str().unwrap(), "--to", "SPACE/"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("conflict markers"),
        "{}",
        stderr(&output)
    );
    assert!(server.requests().is_empty());
}

#[test]
fn publish_folder_prints_each_result_and_counts_on_stop() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let folder = temp.path().join("Folder");
    write(&folder.join("a.md"), "# A\n\nbody a\n");
    write(&folder.join("b.md"), "# B\n\nbody b\n");
    write(
        &folder.join("c.md"),
        "# C\n\n<<<<<<< LOCAL\nmine\n=======\ntheirs\n>>>>>>> CONFLUENCE\n",
    );
    let output = run(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output).matches("Created:").count(),
        2,
        "{}",
        stdout(&output)
    );
    let text = stderr(&output);
    assert!(text.contains("2 file(s) done"), "{text}");
    assert!(text.contains("1 not done"), "{text}");
    assert!(server.page_by_title("SPACE", "A").is_some());
    assert!(server.page_by_title("SPACE", "B").is_some());
    assert!(server.page_by_title("SPACE", "C").is_none());
}

#[test]
fn sync_prints_each_result_and_counts_on_stop() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let source = temp.path().join("source");
    write(&source.join("a.md"), "# A\n\nbody a\n");
    write(&source.join("b.md"), "# B\n\nbody b\n");
    write(&source.join("c.md"), "# C\n\n<div>\nunclosed\n");
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output).matches("Created:").count(),
        2,
        "{}",
        stdout(&output)
    );
    let text = stderr(&output);
    assert!(text.contains("2 action(s) done"), "{text}");
    assert!(text.contains("1 not done"), "{text}");
    assert!(server.page_by_title("SPACE", "A").is_some());
    assert!(server.page_by_title("SPACE", "B").is_some());
    assert!(server.page_by_title("SPACE", "C").is_none());
}

#[test]
fn pull_refuses_other_sites_and_survives_malformed_percent_escapes() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let out = temp.path().join("out");
    let wrong = "https://other.example.invalid/wiki/pages/100";
    let output = run(&config, &["pull", wrong, "--to", out.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("not on the configured Confluence site"),
        "{}",
        stderr(&output)
    );
    assert!(server.requests().is_empty(), "refused before any request");
    let weird = format!("{}/display/SPACE/Bad%aé", server.url);
    let output = run(&config, &["pull", &weird, "--to", out.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "no panic on bad escape");
    assert!(!out.exists());
}

#[cfg(unix)]
#[test]
fn folder_search_does_not_follow_symlinked_folders() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let outside = temp.path().join("outside");
    write(&outside.join("hidden.md"), "# Hidden\n\nbody\n");
    let folder = temp.path().join("Docs");
    write(&folder.join("visible.md"), "# Visible\n\nbody\n");
    std::os::unix::fs::symlink(&outside, folder.join("linked")).unwrap();
    let output = run(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stderr(&output).contains("linked"), "{}", stderr(&output));
    assert!(server.page_by_title("SPACE", "Visible").is_some());
    assert!(server.page_by_title("SPACE", "Hidden").is_none());

    let source = temp.path().join("sync-source");
    write(&source.join("visible.md"), "# Sync Visible\n\nbody\n");
    std::os::unix::fs::symlink(&outside, source.join("linked")).unwrap();
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(server.page_by_title("SPACE", "Sync Visible").is_some());
    assert!(server.page_by_title("SPACE", "Hidden").is_none());
}

#[cfg(unix)]
fn spawn_kontor(config: &std::path::Path, args: &[&str]) -> std::process::Child {
    use std::process::{Command, Stdio};
    let mut command = Command::new(env!("CARGO_BIN_EXE_kontor"));
    support::clean_env(&mut command);
    command
        .current_dir(config.parent().unwrap_or(config))
        .env("HOME", config.parent().unwrap_or(config))
        .env("CONFLUENCE_API_EMAIL", support::EMAIL)
        .env("CONFLUENCE_API_TOKEN", support::TOKEN);
    command.arg("confluence");
    command.args(args);
    command.arg("--config-dir").arg(config);
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[cfg(unix)]
fn send_sigint(pid: u32) {
    let status = std::process::Command::new("kill")
        .arg("-INT")
        .arg(pid.to_string())
        .status()
        .unwrap();
    assert!(status.success(), "kill -INT failed");
}

#[cfg(unix)]
fn wait_for_interrupt_target(
    mut child: std::process::Child,
    ready: impl Fn() -> bool,
) -> std::process::Output {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if ready() {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("child exited before interrupt target: {status}");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "interrupt target was never reached"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    send_sigint(child.id());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("child did not exit after SIGINT");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[cfg(unix)]
#[test]
fn publish_interrupted_during_get_exits_130_with_one_progress_message() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("slow.md");
    write(&file, "# Slow Page\n\nbody\n");
    server.push_failure(
        "GET",
        "/api/v2/spaces",
        Failure::Slow(std::time::Duration::from_secs(2)),
    );
    let child = spawn_kontor(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    let output = wait_for_interrupt_target(child, || {
        server
            .requests()
            .iter()
            .any(|request| request.path == "/api/v2/spaces")
    });
    assert_eq!(output.status.code(), Some(130));
    let err = stderr(&output);
    assert_eq!(err.lines().count(), 1, "{err:?}");
    assert!(err.contains("Confluence publish interrupted"), "{err}");
    assert!(err.contains("slow.md"), "{err}");
    assert!(err.contains("nothing was created or changed yet"), "{err}");
    assert!(err.contains("no write was in flight"), "{err}");
}

#[cfg(unix)]
#[test]
fn publish_folder_interrupt_reports_done_page_current_file_and_unclear_write() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let _parent = server.add_folder("SPACE", "Slow Folder", None);
    let folder = temp.path().join("Slow Folder");
    write(&folder.join("a.md"), "# First Page\n\nbody a\n");
    write(&folder.join("b.md"), "# Second Page\n\nbody b\n");
    server.push_failure(
        "GET",
        "/api/v2/pages/101",
        Failure::Slow(std::time::Duration::from_secs(2)),
    );
    let child = spawn_kontor(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    let output = wait_for_interrupt_target(child, || {
        server
            .requests()
            .iter()
            .any(|request| request.method == "GET" && request.path == "/api/v2/pages/101")
    });
    assert_eq!(output.status.code(), Some(130));
    let err = stderr(&output);
    assert_eq!(err.lines().count(), 1, "{err:?}");
    assert!(err.contains("already done"), "{err}");
    assert!(err.contains("created page 'First Page'"), "{err}");
    assert!(err.contains("in work"), "{err}");
    assert!(err.contains("b.md"), "{err}");
    assert!(err.contains("in-flight write is unclear"), "{err}");
}

#[cfg(unix)]
#[test]
fn publish_folder_skips_file_that_becomes_a_link_after_scan() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let outside_dir = tempfile::tempdir().unwrap();
    let secret = outside_dir.path().join("secret.md");
    write(&secret, "# Secret Swap\n\nTOPSECRET\n");
    let folder = temp.path().join("Race Folder");
    write(&folder.join("a.md"), "# First Race\n\nA\n");
    write(&folder.join("b.md"), "# Second Race\n\nB\n");
    server.push_failure(
        "GET",
        "/api/v2/spaces",
        Failure::Slow(std::time::Duration::from_secs(2)),
    );
    let mut child = spawn_kontor(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if server
            .requests()
            .iter()
            .any(|request| request.path == "/api/v2/spaces")
        {
            break;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("child exited before the slow request: {status}");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "slow request was never reached"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::fs::remove_file(folder.join("b.md")).unwrap();
    std::os::unix::fs::symlink(&secret, folder.join("b.md")).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("child did not exit after the link swap");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let err = stderr(&output);
    assert!(err.contains("Skipped linked file or folder"), "{err}");
    assert!(err.contains("b.md"), "{err}");
    assert!(server.page_by_title("SPACE", "First Race").is_some());
    assert!(server.page_by_title("SPACE", "Second Race").is_none());
    assert!(server.page_by_title("SPACE", "Secret Swap").is_none());
    assert!(
        stdout(&output).contains("Published 1 file(s)"),
        "{}",
        stdout(&output)
    );
}

#[cfg(unix)]
#[test]
fn publish_interrupt_during_write_does_not_claim_nothing_was_done() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("write-slow.md");
    write(&file, "# Write Slow\n\nbody\n");
    server.push_failure(
        "POST",
        "/api/v2/pages",
        Failure::Slow(std::time::Duration::from_secs(2)),
    );
    let child = spawn_kontor(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    let output = wait_for_interrupt_target(child, || {
        server
            .requests()
            .iter()
            .any(|request| request.method == "POST" && request.path == "/api/v2/pages")
    });
    assert_eq!(output.status.code(), Some(130));
    let err = stderr(&output);
    assert_eq!(err.lines().count(), 1, "{err:?}");
    assert!(err.contains("write-slow.md"), "{err}");
    assert!(err.contains("in-flight write is unclear"), "{err}");
    assert!(
        !err.contains("nothing was created or changed yet"),
        "an in-flight write must not be reported as nothing: {err}"
    );
}
