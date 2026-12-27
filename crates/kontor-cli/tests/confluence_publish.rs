//! `kontor confluence publish`: writes, guards, loss fixes and conversion.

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
fn publish_creates_updates_and_reads_back_without_changing_the_file() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("doc.md");
    write(&file, "# Test Doc\n\nHello world\n");
    let original = fs::read_to_string(&file).unwrap();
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
    assert!(stdout(&output).contains("Created:"), "{}", stdout(&output));
    let page = server
        .page_by_title("SPACE", "Test Doc")
        .expect("page created");
    assert!(page.body.contains("<p>Hello world</p>"), "{}", page.body);
    assert_eq!(page.version, 1);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    let requests = server.requests();
    assert!(requests.iter().all(|request| request.has_auth));
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );
    assert!(
        requests.iter().any(|request| request.method == "GET"
            && request.path == format!("/api/v2/pages/{}", page.id)),
        "read-back GET was sent"
    );

    let update_file = temp.path().join("update.md");
    write(&update_file, "# Test Doc\n\nNew body\n");
    let output = run(
        &config,
        &["publish", update_file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("Updated:"), "{text}");
    assert!(text.contains("replaced version 1"), "{text}");
    assert!(text.contains("history:"), "{text}");
    assert!(
        text.contains("viewpreviousversions.action?pageId="),
        "{text}"
    );
    let page = server.page_by_title("SPACE", "Test Doc").unwrap();
    assert!(page.body.contains("New body"));
    assert_eq!(page.version, 2);
}

#[test]
fn publish_honors_confluence_version_guard_and_refuses_stale_files() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page_versioned("SPACE", "Guarded", None, "<p>old</p>", 3);
    let file = temp.path().join("guarded.md");
    write(
        &file,
        "---\ntitle: Guarded\nconfluence_version: 2\n---\n\nNew text\n",
    );
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("version"), "{}", stderr(&output));
    assert_eq!(server.page(&id).unwrap().version, 3);
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method != "PUT"),
        "stale guarded publish must send no PUT"
    );
    write(
        &file,
        "---\ntitle: Guarded\nconfluence_version: 3\n---\n\nNew text\n",
    );
    server.clear_requests();
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let page = server.page(&id).unwrap();
    assert_eq!(page.version, 4);
    assert!(page.body.contains("New text"));
}

#[test]
fn parent_page_with_different_title_case_is_used_never_rewritten() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent_id = server.add_page("SPACE", "guide", None, "<p>Real content</p>");
    let file = temp.path().join("child.md");
    write(&file, "# Child Page\n\nChild body\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/Guide"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("uses the existing page \"guide\" for \"Guide\""),
        "{}",
        stdout(&output)
    );
    let parent = server.page(&parent_id).unwrap();
    assert_eq!(parent.title, "guide");
    assert_eq!(parent.body, "<p>Real content</p>");
    assert_eq!(
        parent.version, 1,
        "parent page title or content must not be rewritten"
    );
    let child = server.page_by_title("SPACE", "Child Page").unwrap();
    assert_eq!(child.parent_id.as_deref(), Some(parent_id.as_str()));
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method != "PUT"),
        "no parent rename PUT"
    );
}

#[test]
fn lost_create_answer_says_may_exist_and_is_never_resent() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.push_failure("POST", "/api/v2/pages", Failure::CreateThen500);
    let file = temp.path().join("new.md");
    write(&file, "# New Page\n\nBody\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(text.contains("may exist"), "{text}");
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1,
        "lost create must not be sent again"
    );
}

#[test]
fn failed_readback_never_claims_created_or_updated() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.push_failure(
        "GET",
        "/api/v2/pages/100",
        Failure::Status(503, "read back unavailable".to_owned()),
    );
    let file = temp.path().join("shadow.md");
    write(&file, "# Shadow\n\nBody\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        !stdout(&output).contains("Created:"),
        "must not claim creation: {}",
        stdout(&output)
    );
    assert!(stderr(&output).contains("confirm") || stderr(&output).contains("verified"));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );
}

#[test]
fn publish_converts_markup_attachments_and_refuses_bad_input_before_requests() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let docs = temp.path().join("docs");
    write(&docs.join("diagram.png"), "png-bytes");
    let file = docs.join("marked.md");
    write(
        &file,
        "---\ntitle: Marked\nconfluence_version: 1\n---\n\n```rust\nlet s = \"]]>\";\n```\n\n![Diagram](diagram.png)\n",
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
    let page = server.page_by_title("SPACE", "Marked").unwrap();
    assert!(page.body.contains("]]]]><![CDATA[>"));
    assert!(
        page.body
            .contains("<ri:attachment ri:filename=\"diagram.png\"/>")
    );
    assert!(!page.body.contains("confluence_version"));
    assert_eq!(server.attachments().len(), 1);
    assert!(stdout(&output).contains("image"));

    server.clear_requests();
    let bad_html = temp.path().join("bad.md");
    write(&bad_html, "first line\n\n<div>\n</span>\n");
    let output = run(
        &config,
        &["publish", bad_html.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("line"), "{}", stderr(&output));
    assert!(server.requests().is_empty(), "refusal before any request");

    let outside = temp.path().join("outside.png");
    write(&outside, "outside-bytes");
    let outside_md = docs.join("outside.md");
    write(&outside_md, "![Out](../outside.png)\n");
    let output = run(
        &config,
        &["publish", outside_md.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("outside.png"),
        "{}",
        stderr(&output)
    );
    assert!(server.requests().is_empty());
}

#[test]
fn publish_folder_dry_run_and_creation() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let folder = temp.path().join("My Docs");
    write(&folder.join("a.md"), "# A Page\n\nA body\n");
    write(&folder.join("sub/b.md"), "# B Page\n\nB body\n");
    let output = run(
        &config,
        &[
            "publish",
            folder.to_str().unwrap(),
            "--to",
            "SPACE/",
            "--dry-run",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("DRY RUN"));
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "file dry-run may read but must send no write"
    );
    assert!(server.page_by_title("SPACE", "My Docs").is_none());
    let output = run(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("Published 2 file(s)"));
    let parent = server.page_by_title("SPACE", "My Docs").unwrap();
    assert!(parent.body.contains("Placeholder page"));
    let a = server.page_by_title("SPACE", "A Page").unwrap();
    let b = server.page_by_title("SPACE", "B Page").unwrap();
    assert_eq!(a.parent_id.as_deref(), Some(parent.id.as_str()));
    assert_eq!(b.parent_id.as_deref(), Some(parent.id.as_str()));
}

#[test]
fn publish_uses_folder_and_nested_folder_as_parent() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let outer = server.add_folder("SPACE", "Outer Folder", None);
    let inner = server.add_folder("SPACE", "Inner Folder", Some(&outer));
    let file = temp.path().join("nested.md");
    write(&file, "# Nested Page\n\nNested body\n");
    let output = run(
        &config,
        &[
            "publish",
            file.to_str().unwrap(),
            "--to",
            "SPACE/Outer Folder/Inner Folder",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page_by_title("SPACE", "Nested Page").unwrap();
    assert_eq!(page.parent_id.as_deref(), Some(inner.as_str()));
    assert!(server.page_by_title("SPACE", "Outer Folder").is_none());
    assert!(server.page_by_title("SPACE", "Inner Folder").is_none());
    let requests = server.requests();
    let search = requests
        .iter()
        .find(|request| {
            request.path == "/rest/api/content/search" && request.query.contains("type%3Dfolder")
        })
        .expect("folder search");
    assert!(
        search.query.contains("space%3D%22SPACE%22"),
        "{}",
        search.query
    );
    let create = requests
        .iter()
        .find(|request| request.method == "POST" && request.path == "/api/v2/pages")
        .expect("page create");
    let payload: serde_json::Value = serde_json::from_str(&create.body).unwrap();
    assert_eq!(payload["parentId"], inner);
}

#[test]
fn publish_duplicate_folder_titles_are_decided_by_path_or_refused() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let one = server.add_folder("SPACE", "One", None);
    let two = server.add_folder("SPACE", "Two", None);
    let shared_one = server.add_folder("SPACE", "Shared", Some(&one));
    let _shared_two = server.add_folder("SPACE", "Shared", Some(&two));
    let file = temp.path().join("decided.md");
    write(&file, "# Decided Page\n\nbody\n");
    let output = run(
        &config,
        &[
            "publish",
            file.to_str().unwrap(),
            "--to",
            "SPACE/One/Shared",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page_by_title("SPACE", "Decided Page").unwrap();
    assert_eq!(page.parent_id.as_deref(), Some(shared_one.as_str()));
    let requests = server.requests();
    assert!(
        requests.iter().any(
            |request| request.path == format!("/api/v2/folders/{shared_one}")
                || request.path.starts_with("/api/v2/folders/")
        ),
        "duplicate folders are inspected by id: {requests:#?}"
    );

    let first = server.add_folder("SPACE", "Dup Folder", None);
    let second = server.add_folder("SPACE", "Dup Folder", None);
    let refused = temp.path().join("refused.md");
    write(&refused, "# Refused Page\n\nbody\n");
    server.clear_requests();
    let output = run(
        &config,
        &[
            "publish",
            refused.to_str().unwrap(),
            "--to",
            "SPACE/Dup Folder",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("several folders"), "{text}");
    assert!(text.contains("Dup Folder"), "{text}");
    assert!(text.contains(&first) || text.contains(&second), "{text}");
    assert!(server.page_by_title("SPACE", "Refused Page").is_none());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "ambiguous folders must never create a page"
    );
}

#[test]
fn publish_prefers_a_page_over_a_folder_with_the_same_title() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let page_parent = server.add_page("SPACE", "Shared Title", None, "<p>page parent</p>");
    let folder_parent = server.add_folder("SPACE", "Shared Title", None);
    let file = temp.path().join("child.md");
    write(&file, "# Child Of Page\n\nbody\n");
    let output = run(
        &config,
        &[
            "publish",
            file.to_str().unwrap(),
            "--to",
            "SPACE/Shared Title",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let child = server.page_by_title("SPACE", "Child Of Page").unwrap();
    assert_eq!(child.parent_id.as_deref(), Some(page_parent.as_str()));
    assert_ne!(child.parent_id.as_deref(), Some(folder_parent.as_str()));
    assert!(server.page_by_title("SPACE", "Shared Title").is_some());
    assert!(
        !server
            .requests()
            .iter()
            .any(|request| request.path == format!("/api/v2/folders/{folder_parent}")),
        "the folder must not be chosen when a page has the title"
    );
}

#[test]
fn publish_dry_run_preview_names_missing_parent_and_create_or_replace() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.add_page("SPACE", "Existing Page", None, "<p>old</p>");
    let existing_file = temp.path().join("existing.md");
    write(&existing_file, "# Existing Page\n\nchanged\n");
    let output = run(
        &config,
        &[
            "publish",
            existing_file.to_str().unwrap(),
            "--to",
            "SPACE/",
            "--dry-run",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let text = stdout(&output);
    assert!(text.contains("Would replace page 'existing.md'"), "{text}");
    let folder = temp.path().join("Preview Docs");
    write(&folder.join("fresh.md"), "# Fresh Page\n\nnew\n");
    server.clear_requests();
    let output = run(
        &config,
        &[
            "publish",
            folder.to_str().unwrap(),
            "--to",
            "SPACE/Missing Parent",
            "--dry-run",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let text = stdout(&output);
    assert!(
        text.contains("Would create the parent page 'Missing Parent'"),
        "{text}"
    );
    assert!(
        text.contains("Would create the parent page 'Preview Docs'"),
        "{text}"
    );
    assert!(text.contains("Would create page 'fresh.md'"), "{text}");
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "preview may read but must not write"
    );
    assert!(server.page_by_title("SPACE", "Missing Parent").is_none());
    assert!(server.page_by_title("SPACE", "Preview Docs").is_none());
    assert!(server.page_by_title("SPACE", "Fresh Page").is_none());
    assert_eq!(
        server
            .page_by_title("SPACE", "Existing Page")
            .unwrap()
            .version,
        1
    );
}

#[test]
fn publish_conflict_and_bad_answer_are_reported_without_retry() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page_versioned("SPACE", "Existing", None, "<p>old</p>", 2);
    server.push_failure(
        "PUT",
        "/api/v2/pages/",
        Failure::Status(409, "Version conflict".to_owned()),
    );
    let file = temp.path().join("existing.md");
    write(&file, "# Existing\n\nChanged\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("somebody changed the page in the meantime"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "PUT")
            .count(),
        1
    );
    assert_eq!(server.page(&id).unwrap().body, "<p>old</p>");
}

#[cfg(unix)]
#[test]
fn folder_scan_skips_linked_files_and_refuses_named_file_outside_checkout() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let outside_dir = tempfile::tempdir().unwrap();
    let outside = outside_dir.path().join("secret.md");
    write(&outside, "# Secret Title\n\nsecret body\n");
    let folder = temp.path().join("Docs");
    write(&folder.join("visible.md"), "# Visible Page\n\nbody\n");
    std::os::unix::fs::symlink(&outside, folder.join("link.md")).unwrap();
    let output = run(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(server.page_by_title("SPACE", "Visible Page").is_some());
    assert!(server.page_by_title("SPACE", "Secret Title").is_none());
    let err = stderr(&output);
    assert!(err.contains("link.md") && err.contains("Skipped"), "{err}");

    let named = temp.path().join("named.md");
    std::os::unix::fs::symlink(&outside, &named).unwrap();
    server.clear_requests();
    let output = run(
        &config,
        &["publish", named.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("named.md"), "{err}");
    assert!(err.contains("never read"), "{err}");
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "named link outside must never be read or written"
    );
    assert!(server.page_by_title("SPACE", "Secret Title").is_none());
}

#[test]
fn publish_warns_about_missing_picture_on_stderr_and_still_publishes() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let docs = temp.path().join("docs");
    let file = docs.join("missing-pic.md");
    write(&file, "# Missing Pic\n\n![Gone](nope.png)\n");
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
    let page = server.page_by_title("SPACE", "Missing Pic").unwrap();
    assert!(page.body.contains("nope.png"), "{}", page.body);
    let err = stderr(&output);
    assert!(err.contains("missing-pic.md"), "{err}");
    assert!(err.contains("nope.png"), "{err}");
    assert!(err.contains("Missing picture"), "{err}");
    assert!(server.attachments().is_empty());
}

#[test]
fn empty_or_blank_titles_are_refused_before_any_request() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("good.md");
    write(&file, "# Good\n\nbody\n");
    for bad in ["", "   "] {
        let output = run(
            &config,
            &[
                "publish",
                file.to_str().unwrap(),
                "--to",
                "SPACE/",
                "--title",
                bad,
            ],
        );
        assert_eq!(output.status.code(), Some(1), "{:?}", bad);
        assert!(stderr(&output).contains("empty"), "{}", stderr(&output));
        assert!(server.requests().is_empty(), "no request for title {bad:?}");
    }
    for (name, value) in [("blank.md", "   "), ("blank-empty.md", "")] {
        let blank = temp.path().join(name);
        write(&blank, &format!("---\ntitle: \"{value}\"\n---\n\nBody\n"));
        let output = run(
            &config,
            &["publish", blank.to_str().unwrap(), "--to", "SPACE/"],
        );
        assert_eq!(output.status.code(), Some(1), "{value:?}");
        assert!(stderr(&output).contains("empty"), "{}", stderr(&output));
        assert!(server.requests().is_empty());
    }
    let folder = temp.path().join("Title Folder");
    write(&folder.join("a.md"), "# A Page\n\nbody\n");
    let output = run(
        &config,
        &[
            "publish",
            folder.to_str().unwrap(),
            "--to",
            "SPACE/",
            "--title",
            "  ",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("empty"), "{}", stderr(&output));
    assert!(server.requests().is_empty());
}

#[test]
fn publish_folder_refuses_two_files_with_the_same_page_title_before_writing() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let folder = temp.path().join("Dup Folder");
    write(&folder.join("a.md"), "# Dup Title\n\nA body\n");
    write(&folder.join("b.md"), "# dup_title\n\nB body\n");
    let output = run(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("a.md") && err.contains("b.md"), "{err}");
    assert!(err.contains("same title"), "{err}");
    assert!(server.page_by_title("SPACE", "Dup Title").is_none());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "duplicate refusal happens before any write"
    );
}

#[test]
fn target_page_matches_title_rule_and_reports_the_new_title() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page_versioned("SPACE", "My Page", None, "<p>ORIGINAL</p>", 3);
    let file = temp.path().join("my-page.md");
    write(&file, "---\ntitle: \"my page\"\n---\n\nNew body\n");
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
    let text = stdout(&output);
    assert!(
        text.contains("\"My Page\" gets the title \"my page\""),
        "{text}"
    );
    assert!(text.contains("SPACE/My Page"), "{text}");
    let page = server.page(&id).unwrap();
    assert_eq!(page.title, "my page");
    assert_eq!(page.version, 4);
    assert!(page.body.contains("New body"), "{}", page.body);
    assert!(server.page_by_title("SPACE", "My Page").is_none());
}

#[test]
fn target_page_elsewhere_stops_before_parent_create_or_write() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent = server.add_page("SPACE", "WrongParent", None, "<p>parent</p>");
    let id = server.add_page("SPACE", "My Page", Some(&parent), "<p>ORIGINAL</p>");
    let file = temp.path().join("my-page.md");
    write(&file, "# My Page\n\nchanged\n");
    let output = run(
        &config,
        &[
            "publish",
            file.to_str().unwrap(),
            "--to",
            "SPACE/SomeOtherParent",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("SPACE/WrongParent/My Page"), "{err}");
    assert!(err.contains("--to SPACE/WrongParent"), "{err}");
    assert_eq!(server.page(&id).unwrap().version, 1);
    assert!(server.page_by_title("SPACE", "SomeOtherParent").is_none());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "refusal before parent create and page write"
    );

    let other_parent = server.add_page("SPACE", "SomeOtherParent", None, "<p>other parent</p>");
    server.clear_requests();
    let output = run(
        &config,
        &[
            "publish",
            file.to_str().unwrap(),
            "--to",
            "SPACE/SomeOtherParent",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("SPACE/WrongParent/My Page"), "{err}");
    assert!(err.contains("--to SPACE/WrongParent"), "{err}");
    assert_eq!(server.page(&id).unwrap().version, 1);
    assert_eq!(server.page(&other_parent).unwrap().version, 1);
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "named existing parent elsewhere refuses without a write"
    );
}

#[test]
fn parent_parts_are_searched_below_the_previous_part_and_use_existing() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let docs = server.add_page("SPACE", "docs", None, "<p>Real content</p>");
    let file = temp.path().join("child.md");
    write(&file, "# Child Page\n\nbody\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/Docs"],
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
    let child = server.page_by_title("SPACE", "Child Page").unwrap();
    assert_eq!(child.parent_id.as_deref(), Some(docs.as_str()));
    let parent = server.page(&docs).unwrap();
    assert_eq!(parent.title, "docs");
    assert_eq!(parent.body, "<p>Real content</p>");
    assert_eq!(parent.version, 1);

    let other = server.add_page("SPACE", "Other", None, "<p>other</p>");
    let guide = server.add_page("SPACE", "Guide", Some(&other), "<p>elsewhere</p>");
    let nested = temp.path().join("nested.md");
    write(&nested, "# Nested Child\n\nbody\n");
    server.clear_requests();
    let output = run(
        &config,
        &["publish", nested.to_str().unwrap(), "--to", "SPACE/Guide"],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("SPACE/Other/Guide"), "{err}");
    assert!(err.contains("--to SPACE/Other/Guide"), "{err}");
    assert_eq!(server.page(&guide).unwrap().version, 1);
    assert!(server.page_by_title("SPACE", "Nested Child").is_none());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn target_without_named_parent_updates_where_it_is_and_says_where() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let home = server.add_page("SPACE", "Home", None, "<p>home</p>");
    let id = server.add_page_versioned("SPACE", "Placed Page", Some(&home), "<p>old</p>", 1);
    let file = temp.path().join("placed.md");
    write(&file, "# Placed Page\n\nnew\n");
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
    assert!(
        stdout(&output).contains("SPACE/Home/Placed Page"),
        "{}",
        stdout(&output)
    );
    let page = server.page(&id).unwrap();
    assert_eq!(page.version, 2);
    assert_eq!(page.parent_id.as_deref(), Some(home.as_str()));
}

#[test]
fn target_page_ambiguity_stops_and_names_both_pages() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let first = server.add_page("SPACE", "Dup-Page", None, "<p>one</p>");
    let second = server.add_page("SPACE", "Dup Page", None, "<p>two</p>");
    let file = temp.path().join("dup.md");
    write(&file, "# Dup_Page\n\nnew body\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("Dup-Page"), "{err}");
    assert!(err.contains("Dup Page"), "{err}");
    assert!(err.contains("several"), "{err}");
    assert_eq!(server.page(&first).unwrap().version, 1);
    assert_eq!(server.page(&second).unwrap().version, 1);
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "ambiguous target writes nothing"
    );
}

#[test]
fn exact_title_wins_over_a_title_that_is_only_equal_by_rule() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let exact = server.add_page("SPACE", "my page", None, "<p>exact</p>");
    let other = server.add_page("SPACE", "My-Page", None, "<p>other</p>");
    let file = temp.path().join("exact.md");
    write(&file, "# my page\n\nnew body\n");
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
    assert_eq!(server.page(&exact).unwrap().version, 2);
    assert!(server.page(&exact).unwrap().body.contains("new body"));
    assert_eq!(server.page(&other).unwrap().version, 1);
    assert!(server.page(&other).unwrap().body.contains("other"));
}

#[test]
fn root_parents_below_homepage_and_null_work_for_publish_and_messages() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let homepage_id = server.homepage_id("SPACE").unwrap();
    let homepage_title = server.homepage_title("SPACE").unwrap();
    let root_parent = server.add_page("SPACE", "Root Parent", None, "<p>root</p>");
    assert_eq!(
        server.page(&root_parent).unwrap().parent_id.as_deref(),
        Some(homepage_id.as_str())
    );
    let null_parent = server.add_page_null_parent("SPACE", "Null Parent", "<p>null root</p>");
    let root_folder = server.add_folder("SPACE", "Root Folder", None);
    assert_eq!(
        server.folder(&root_folder).unwrap().parent_id.as_deref(),
        Some(homepage_id.as_str())
    );
    let null_folder = server.add_folder_null_parent("SPACE", "Null Folder");

    let child = server.add_page(
        "SPACE",
        "Existing Root Child",
        Some(&root_parent),
        "<p>old</p>",
    );
    let file = temp.path().join("existing.md");
    write(&file, "# Existing Root Child\n\nnew body\n");
    let output = run(
        &config,
        &[
            "publish",
            file.to_str().unwrap(),
            "--to",
            "SPACE/Root Parent",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page(&child).unwrap();
    assert_eq!(page.version, 2);
    assert!(page.body.contains("new body"), "{}", page.body);

    let named = temp.path().join("named.md");
    write(&named, "# Named Home Child\n\nbody\n");
    let to_home = format!("SPACE/{homepage_title}/Root Parent");
    let output = run(
        &config,
        &["publish", named.to_str().unwrap(), "--to", &to_home],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let named_child = server.page_by_title("SPACE", "Named Home Child").unwrap();
    assert_eq!(named_child.parent_id.as_deref(), Some(root_parent.as_str()));

    let null_child_file = temp.path().join("null.md");
    write(&null_child_file, "# Null Child\n\nbody\n");
    let output = run(
        &config,
        &[
            "publish",
            null_child_file.to_str().unwrap(),
            "--to",
            "SPACE/Null Parent",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert_eq!(
        server
            .page_by_title("SPACE", "Null Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(null_parent.as_str())
    );

    let folder = temp.path().join("Root Folder");
    write(&folder.join("a.md"), "# Folder Child\n\nbody\n");
    let output = run(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert_eq!(
        server
            .page_by_title("SPACE", "Folder Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(root_folder.as_str())
    );
    assert!(server.page_by_title("SPACE", "Root Folder").is_none());

    let null_folder_file = temp.path().join("null-folder.md");
    write(&null_folder_file, "# Null Folder Child\n\nbody\n");
    let output = run(
        &config,
        &[
            "publish",
            null_folder_file.to_str().unwrap(),
            "--to",
            "SPACE/Null Folder",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert_eq!(
        server
            .page_by_title("SPACE", "Null Folder Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(null_folder.as_str())
    );

    let rooted = server.add_page("SPACE", "At Home Root", None, "<p>old</p>");
    let no_parent = temp.path().join("no-parent.md");
    write(&no_parent, "# At Home Root\n\nchanged\n");
    let output = run(
        &config,
        &["publish", no_parent.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("SPACE/At Home Root"),
        "{}",
        stdout(&output)
    );
    assert!(
        !stdout(&output).contains(&homepage_title),
        "{}",
        stdout(&output)
    );
    assert_eq!(server.page(&rooted).unwrap().version, 2);

    let null_rooted = server.add_page_null_parent("SPACE", "At Null Root", "<p>old</p>");
    let no_parent_null = temp.path().join("no-parent-null.md");
    write(&no_parent_null, "# At Null Root\n\nchanged\n");
    let output = run(
        &config,
        &[
            "publish",
            no_parent_null.to_str().unwrap(),
            "--to",
            "SPACE/",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("SPACE/At Null Root"),
        "{}",
        stdout(&output)
    );
    assert!(
        !stdout(&output).contains(&homepage_title),
        "{}",
        stdout(&output)
    );
    assert_eq!(server.page(&null_rooted).unwrap().version, 2);

    let home_only_root = server.add_page_null_parent("SPACE", "Home Only Root", "<p>old</p>");
    let home_only = format!("SPACE/{homepage_title}");
    let home_only_file = temp.path().join("home-only.md");
    write(&home_only_file, "# Home Only Root\n\nchanged\n");
    let output = run(
        &config,
        &[
            "publish",
            home_only_file.to_str().unwrap(),
            "--to",
            &home_only,
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(server.page(&home_only_root).unwrap().version, 2);

    let new_via_home = temp.path().join("new-via-home.md");
    write(&new_via_home, "# New Via Home\n\nbody\n");
    let output = run(
        &config,
        &[
            "publish",
            new_via_home.to_str().unwrap(),
            "--to",
            &home_only,
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        server
            .page_by_title("SPACE", "New Via Home")
            .unwrap()
            .parent_id,
        None
    );

    let named_null_parent = format!("SPACE/{homepage_title}/Null Parent");
    let named_null = temp.path().join("named-null.md");
    write(&named_null, "# Named Null Child\n\nbody\n");
    let output = run(
        &config,
        &[
            "publish",
            named_null.to_str().unwrap(),
            "--to",
            &named_null_parent,
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert_eq!(
        server
            .page_by_title("SPACE", "Named Null Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(null_parent.as_str())
    );

    let wrong_parent = server.add_page("SPACE", "Wrong Home Parent", None, "<p>wrong</p>");
    let output = run(
        &config,
        &[
            "publish",
            file.to_str().unwrap(),
            "--to",
            "SPACE/Wrong Home Parent",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(
        err.contains("SPACE/Root Parent/Existing Root Child"),
        "{err}"
    );
    assert!(err.contains("--to SPACE/Root Parent"), "{err}");
    assert!(!err.contains(&homepage_title), "{err}");
    assert_eq!(server.page(&wrong_parent).unwrap().version, 1);
    assert_eq!(server.page(&child).unwrap().version, 2);
}

#[test]
fn folder_parent_elsewhere_stops_and_names_the_real_place() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let other = server.add_page("SPACE", "Folder Owner", None, "<p>owner</p>");
    let fold = server.add_folder("SPACE", "Fold", Some(&other));
    let file = temp.path().join("fold-child.md");
    write(&file, "# Fold Child\n\nbody\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/Fold"],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("folder 'Fold'"), "{err}");
    assert!(err.contains("SPACE/Folder Owner/Fold"), "{err}");
    assert!(err.contains("--to SPACE/Folder Owner/Fold"), "{err}");
    assert!(server.page_by_title("SPACE", "Fold").is_none());
    assert!(server.page_by_title("SPACE", "Fold Child").is_none());
    assert_eq!(
        server.folder(&fold).unwrap().parent_id.as_deref(),
        Some(other.as_str())
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "folder elsewhere stops before any write"
    );
}

#[test]
fn filename_derived_empty_title_and_empty_folder_title_are_refused() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("---.md");
    write(&file, "Body only, no heading.\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("empty"), "{}", stderr(&output));
    assert!(server.requests().is_empty());

    let folder = temp.path().join("___");
    write(&folder.join("a.md"), "# AT Page\n\nbody\n");
    let output = run(
        &config,
        &["publish", folder.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("empty"), "{}", stderr(&output));
    assert!(server.requests().is_empty());

    let output = run(&config, &["sync", file.to_str().unwrap(), "--to", "SPACE/"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("empty"), "{}", stderr(&output));
    assert!(server.requests().is_empty());
}
