//! `kontor confluence pull`: paths, numbers, addresses, guards and macros.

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
fn pull_accepts_path_number_and_browser_address() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page_versioned(
        "SPACE",
        "My Page",
        None,
        "<p>Hello <strong>world</strong></p>",
        2,
    );
    let out = temp.path().join("out");
    let output = run(
        &config,
        &["pull", "SPACE/My Page", "--to", out.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let file = out.join("my-page.md");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("title: \"My Page\""), "{text}");
    assert!(text.contains(&format!("confluence_id: \"{id}\"")));
    assert!(text.contains("confluence_space: \"SPACE\""));
    assert!(text.contains("confluence_version: 2"));
    assert!(text.contains("confluence_content_hash: \""), "{text}");
    assert!(text.contains("Hello **world**"), "{text}");
    assert!(server.requests().iter().all(|request| request.has_auth));

    let out_id = temp.path().join("by-id");
    let output = run(&config, &["pull", &id, "--to", out_id.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(out_id.join("my-page.md").is_file());

    let out_address = temp.path().join("by-address");
    let address = format!("{}/spaces/SPACE/pages/{id}/My-Page", server.url);
    let output = run(
        &config,
        &["pull", &address, "--to", out_address.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(out_address.join("my-page.md").is_file());

    let out_query = temp.path().join("by-query");
    let query_address = format!("{}/pages/viewpage.action?pageId={id}", server.url);
    let output = run(
        &config,
        &["pull", &query_address, "--to", out_query.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(out_query.join("my-page.md").is_file());
}

#[test]
fn pull_refuses_to_overwrite_a_file_changed_since_the_last_pull() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page_versioned("SPACE", "Guarded Pull", None, "<p>one</p>", 1);
    let out = temp.path().join("out");
    let output = run(
        &config,
        &["pull", "SPACE/Guarded Pull", "--to", out.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let file = out.join("guarded-pull.md");
    let first = fs::read_to_string(&file).unwrap();
    let edited = format!("{first}\nlocal edit\n");
    fs::write(&file, &edited).unwrap();
    server.bump_page(&id, "<p>two</p>");
    let output = run(
        &config,
        &["pull", "SPACE/Guarded Pull", "--to", out.to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("changed since the last pull"),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Guarded Pull",
            "--to",
            out.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
}

#[test]
fn pull_overwrites_unchanged_file_and_writes_nothing_on_dry_run() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page_versioned("SPACE", "Fresh", None, "<p>one</p>", 1);
    let out = temp.path().join("out");
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Fresh",
            "--to",
            out.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("DRY RUN"));
    assert!(!out.exists());
    let output = run(
        &config,
        &["pull", "SPACE/Fresh", "--to", out.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let file = out.join("fresh.md");
    assert!(fs::read_to_string(&file).unwrap().contains("one"));
    server.bump_page(&id, "<p>two</p>");
    let output = run(
        &config,
        &["pull", "SPACE/Fresh", "--to", out.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("two"), "{text}");
    assert!(text.contains("confluence_version: 2"), "{text}");
}

#[test]
fn pull_keeps_unknown_macros_visible_and_counts_them_at_the_end() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.add_page(
        "SPACE",
        "Macros",
        None,
        "<p>Intro</p><ac:structured-macro ac:name=\"toc\"></ac:structured-macro><ac:structured-macro ac:name=\"roadmap\"></ac:structured-macro><p>End</p>",
    );
    let out = temp.path().join("out");
    let output = run(
        &config,
        &["pull", "SPACE/Macros", "--to", out.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(out.join("macros.md")).unwrap();
    assert!(text.contains("toc"), "{text}");
    assert!(text.contains("roadmap"), "{text}");
    let last = stdout(&output).lines().last().unwrap_or("").to_owned();
    assert!(last.contains('2'), "final line must count macros: {last}");
    assert!(last.contains("macro"), "{last}");
}

#[test]
fn pull_reports_missing_pages_as_errors() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let out = temp.path().join("out");
    let output = run(
        &config,
        &["pull", "SPACE/Missing Page", "--to", out.to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("not found"), "{}", stderr(&output));
    assert!(!out.exists());
}

#[test]
fn pulled_title_with_quotes_publishes_back_to_the_same_page() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page("SPACE", "He said \"Hi\"", None, "<p>quoted</p>");
    let out = temp.path().join("out");
    let output = run(&config, &["pull", &id, "--to", out.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let file = out.join("he-said-hi.md");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("title: \"He said \\\"Hi\\\"\""), "{text}");
    let updated = text.replace("quoted", "updated");
    fs::write(&file, updated).unwrap();
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let page = server.page(&id).unwrap();
    assert_eq!(page.title, "He said \"Hi\"");
    assert_eq!(page.version, 2);
}

#[test]
fn pull_path_requires_every_part_and_names_the_real_place() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent = server.add_page("SPACE", "WrongParent", None, "<p>parent</p>");
    let _id = server.add_page("SPACE", "Child Page", Some(&parent), "<p>child body</p>");
    let out = temp.path().join("out");
    let output = run(
        &config,
        &["pull", "SPACE/Child Page", "--to", out.to_str().unwrap()],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("SPACE/WrongParent/Child Page"), "{err}");
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|r| r.method != "GET")
            .count(),
        0
    );
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Missing Parent/Child Page",
            "--to",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("Missing Parent"),
        "{}",
        stderr(&output)
    );
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/WrongParent/Child Page",
            "--to",
            out.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(out.join("child-page.md").is_file());

    let docs = server.add_page("SPACE", "docs", None, "<p>docs</p>");
    server.add_page("SPACE", "Deep Page", Some(&docs), "<p>deep</p>");
    server.clear_requests();
    let out_same = temp.path().join("out-same");
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Docs/Deep Page",
            "--to",
            out_same.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(
        stdout(&output).contains("uses the existing page \"docs\" for \"Docs\""),
        "{}",
        stdout(&output)
    );
    assert!(out_same.join("deep-page.md").is_file());
}

#[test]
fn pull_path_parent_part_mismatch_names_the_real_path() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let other = server.add_page("SPACE", "Other Root", None, "<p>other</p>");
    let guide = server.add_page("SPACE", "Guide", Some(&other), "<p>guide</p>");
    server.add_page("SPACE", "Leaf Page", Some(&guide), "<p>leaf</p>");
    let out = temp.path().join("out");
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Guide/Leaf Page",
            "--to",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("SPACE/Other Root/Guide"), "{err}");
    assert!(err.contains("SPACE/Other Root/Guide/Leaf Page"), "{err}");
    assert!(!out.exists());
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Other Root/Guide/Leaf Page",
            "--to",
            out.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(out.join("leaf-page.md").is_file());
}

#[test]
fn publish_pull_publish_sends_the_same_storage_text() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let source = temp.path().join("round-trip");
    std::fs::create_dir_all(&source).unwrap();
    let file = source.join("formatting.md");
    write(
        &file,
        "# Formatting\n\nIntro with **bold** and *italic*.\n\n- one\n  - one a\n  - one b\n- two\n\n1. first\n2. second\n   1. sub first\n   2. sub second\n\n| A | B |\n|---|---|\n| x<br>y | z |\n\n---\n\nAfter rule\n",
    );
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page_by_title("SPACE", "Formatting").unwrap();
    let first_storage = server
        .requests()
        .iter()
        .find(|request| request.method == "POST" && request.path == "/api/v2/pages")
        .map(|request| {
            let payload: serde_json::Value = serde_json::from_str(&request.body).unwrap();
            payload["body"]["value"].as_str().unwrap().to_owned()
        })
        .expect("first publish stored text");
    let pulled = temp.path().join("pulled");
    let output = run(
        &config,
        &["pull", &page.id, "--to", pulled.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let pulled_file = pulled.join("formatting.md");
    let text = std::fs::read_to_string(&pulled_file).unwrap();
    assert!(
        text.contains("- one\n  - one a\n  - one b\n- two"),
        "{text}"
    );
    assert!(
        text.contains("1. first\n2. second\n   1. sub first\n   2. sub second"),
        "{text}"
    );
    assert!(text.contains("| x<br>y | z |"), "{text}");
    assert!(text.lines().any(|line| line == "---"), "{text}");
    server.clear_requests();
    let output = run(
        &config,
        &["publish", pulled_file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let second_storage = server
        .requests()
        .iter()
        .find(|request| request.method == "PUT")
        .map(|request| {
            let payload: serde_json::Value = serde_json::from_str(&request.body).unwrap();
            payload["body"]["value"].as_str().unwrap().to_owned()
        })
        .expect("second publish sent text");
    assert_eq!(second_storage, first_storage);
}

#[test]
fn pull_accepts_homepage_and_null_top_level_parents() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let home_title = server.homepage_title("SPACE").unwrap();
    let home_guide = server.add_page("SPACE", "Home Guide", None, "<p>guide</p>");
    server.add_page(
        "SPACE",
        "Home Target",
        Some(&home_guide),
        "<p>home target</p>",
    );
    let null_guide = server.add_page_null_parent("SPACE", "Null Guide", "<p>guide</p>");
    server.add_page(
        "SPACE",
        "Null Target",
        Some(&null_guide),
        "<p>null target</p>",
    );

    let out_home = temp.path().join("out-home");
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Home Guide/Home Target",
            "--to",
            out_home.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(out_home.join("home-target.md").is_file());

    let out_named_home = temp.path().join("out-named-home");
    let destination = format!("SPACE/{home_title}/Home Guide/Home Target");
    let output = run(
        &config,
        &[
            "pull",
            &destination,
            "--to",
            out_named_home.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(out_named_home.join("home-target.md").is_file());

    let out_null_named_home = temp.path().join("out-null-named-home");
    let destination = format!("SPACE/{home_title}/Null Guide/Null Target");
    let output = run(
        &config,
        &[
            "pull",
            &destination,
            "--to",
            out_null_named_home.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(out_null_named_home.join("null-target.md").is_file());

    let out_null = temp.path().join("out-null");
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Null Guide/Null Target",
            "--to",
            out_null.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(out_null.join("null-target.md").is_file());
}
