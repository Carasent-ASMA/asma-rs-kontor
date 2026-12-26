//! Sync settles after a verified push and creates parents only for new pages.

#[path = "confluence_support/mod.rs"]
mod support;

use std::fs;
use support::*;

use kontor_jira::confluence::frontmatter::md5_hex;

fn write(path: &std::path::Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

#[test]
fn sync_new_folder_twice_then_change_one_file_then_in_sync_again() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let source = temp.path().join("source");
    let file = source.join("new.md");
    let original_body = "# New Page\n\nBody bytes stay\n";
    write(
        &file,
        &format!("---\ntitle: \"New Page\"\ncustom: keep me\n---\n\n{original_body}"),
    );
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let page = server.page_by_title("SPACE", "New Page").unwrap();
    assert_eq!(page.version, 1);
    let stamped = fs::read_to_string(&file).unwrap();
    assert!(stamped.contains("custom: keep me"), "{stamped}");
    assert!(stamped.contains("title: \"New Page\""), "{stamped}");
    assert!(
        stamped.contains(&format!("confluence_id: \"{}\"", page.id)),
        "{stamped}"
    );
    assert!(stamped.contains("confluence_space: \"SPACE\""), "{stamped}");
    assert!(stamped.contains("confluence_version: 1"), "{stamped}");
    assert!(stamped.contains("confluence_content_hash: \""), "{stamped}");
    assert!(
        stamped.ends_with("---\n\n# New Page\n\nBody bytes stay\n"),
        "{stamped}"
    );
    assert!(
        stamped.contains("title: \"New Page\"\ncustom: keep me\n"),
        "{stamped}"
    );
    for entry in fs::read_dir(&source).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.contains(".kontor-"), "temporary file left: {name}");
    }

    server.clear_requests();
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("Already in sync"),
        "{}",
        stdout(&output)
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "second run must write nothing"
    );

    let edited = stamped.replace("Body bytes stay", "Body edited");
    fs::write(&file, &edited).unwrap();
    server.clear_requests();
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "PUT")
            .count(),
        1,
        "one push for one changed file"
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        0,
        "no new page created"
    );
    let page = server.page_by_title("SPACE", "New Page").unwrap();
    assert_eq!(page.version, 2);
    assert!(page.body.contains("Body edited"), "{}", page.body);
    let stamped = fs::read_to_string(&file).unwrap();
    assert!(stamped.contains("confluence_version: 2"), "{stamped}");
    assert!(stamped.contains("custom: keep me"), "{stamped}");

    server.clear_requests();
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("Already in sync"),
        "{}",
        stdout(&output)
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "third run must write nothing"
    );
}

#[test]
fn missing_parents_are_created_only_when_a_new_page_needs_them() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page("SPACE", "Existing", None, "<p>old</p>");
    let source = temp.path().join("existing.md");
    write(
        &source,
        &format!(
            "---\ntitle: \"Existing\"\nconfluence_id: \"{id}\"\nconfluence_space: \"SPACE\"\nconfluence_version: 1\nconfluence_content_hash: \"{}\"\ncustom: keep\n---\n\n# Existing\n\nchanged body\n",
            md5_hex("old body")
        ),
    );
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Missing Parent",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        server.page_by_title("SPACE", "Missing Parent").is_none(),
        "a change must not create missing parents"
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        0
    );
    let page = server.page(&id).unwrap();
    assert_eq!(page.version, 2);
    assert!(page.body.contains("changed body"), "{}", page.body);
    let stamped = fs::read_to_string(&source).unwrap();
    assert!(stamped.contains("custom: keep"), "{stamped}");
    assert!(stamped.contains("confluence_version: 2"), "{stamped}");

    let fresh = temp.path().join("fresh.md");
    write(&fresh, "# Fresh Page\n\nnew body\n");
    let output = run(
        &config,
        &[
            "sync",
            fresh.to_str().unwrap(),
            "--to",
            "SPACE/Missing Parent",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(server.page_by_title("SPACE", "Missing Parent").is_some());
    assert!(server.page_by_title("SPACE", "Fresh Page").is_some());
}
