//! `kontor confluence sync`: plan first, dry-run safety and conflicts.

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
fn dry_run_creates_no_parent_pages_and_writes_no_conflict_files() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent_id = server.add_page("SPACE", "Sync Root", None, "<p>root</p>");
    let remote_id = server.add_page_versioned(
        "SPACE",
        "Conflict Doc",
        Some(&parent_id),
        "<p>remote changed</p>",
        2,
    );
    let source = temp.path().join("sync");
    let conflict_file = source.join("conflict-doc.md");
    write(
        &conflict_file,
        &format!(
            "---\ntitle: \"Conflict Doc\"\nconfluence_version: 1\nconfluence_content_hash: \"{}\"\n---\n\nlocal changed\n",
            md5_hex("original local")
        ),
    );
    let before = fs::read_to_string(&conflict_file).unwrap();
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Sync Root",
            "--dry-run",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("DRY RUN"), "{}", stdout(&output));
    assert!(stdout(&output).contains("conflict"), "{}", stdout(&output));
    assert_eq!(fs::read_to_string(&conflict_file).unwrap(), before);
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "dry-run sent no write"
    );
    let page = server.page(&remote_id).unwrap();
    assert_eq!(page.version, 2);
    assert_eq!(page.body, "<p>remote changed</p>");

    let missing_source = temp.path().join("new-folder");
    write(&missing_source.join("new.md"), "# New Page\n\nbody\n");
    let output = run(
        &config,
        &[
            "sync",
            missing_source.to_str().unwrap(),
            "--to",
            "SPACE/Missing Parent",
            "--dry-run",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("Would create the parent page 'Missing Parent'"),
        "{}",
        stdout(&output)
    );
    assert!(
        stdout(&output).contains("Would create page 'new.md'"),
        "{}",
        stdout(&output)
    );
    assert!(server.page_by_title("SPACE", "Missing Parent").is_none());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "dry-run must not create parent pages"
    );
}

#[test]
fn sync_dry_run_preview_shows_replace_and_created_parent() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent_id = server.add_page("SPACE", "Preview Root", None, "<p>root</p>");
    server.add_page_versioned("SPACE", "Doc", Some(&parent_id), "<p>base</p>", 1);
    let source = temp.path().join("preview");
    write(
        &source.join("doc.md"),
        &format!(
            "---\ntitle: \"Doc\"\nconfluence_version: 1\nconfluence_content_hash: \"{}\"\n---\n\nchanged local\n",
            md5_hex("old local")
        ),
    );
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Preview Root",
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
    assert!(text.contains("Would replace page 'doc.md'"), "{text}");
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "dry-run may read but must not write"
    );
    assert_eq!(server.page_by_title("SPACE", "Doc").unwrap().version, 1);
}

#[test]
fn sync_with_folder_parent_finds_pages_and_settles_on_second_run() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let folder_id = server.add_folder("SPACE", "Sync Folder", None);
    server.add_page(
        "SPACE",
        "Remote Inside",
        Some(&folder_id),
        "<p>remote inside body</p>",
    );
    let source = temp.path().join("folder-sync");
    let file = source.join("local.md");
    write(&file, "# Local Inside\n\nlocal body\n");
    server.set_list_page_size(1);
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Sync Folder",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page_by_title("SPACE", "Local Inside").unwrap();
    assert_eq!(page.parent_id.as_deref(), Some(folder_id.as_str()));
    assert!(source.join("remote-inside.md").is_file());
    assert!(
        server.requests().iter().any(|request| {
            request.path == format!("/api/v2/folders/{folder_id}/direct-children")
        }),
        "folder direct children endpoint used"
    );
    let stamped = fs::read_to_string(&file).unwrap();
    assert!(stamped.contains("confluence_version: 1"), "{stamped}");

    server.clear_requests();
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Sync Folder",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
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
    assert_eq!(server.page(&page.id).unwrap().version, 1);
}

#[test]
fn sync_creates_parents_and_new_pages_and_reports_conflicts_locally() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let source = temp.path().join("new-folder");
    write(&source.join("new.md"), "# New Page\n\nbody\n");
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Missing Parent",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let parent = server.page_by_title("SPACE", "Missing Parent").unwrap();
    let child = server.page_by_title("SPACE", "New Page").unwrap();
    assert_eq!(child.parent_id.as_deref(), Some(parent.id.as_str()));

    let conflict_source = temp.path().join("conflict");
    let parent_id = server.add_page("SPACE", "Conflict Root", None, "<p>root</p>");
    let remote_id = server.add_page_versioned(
        "SPACE",
        "Conflict Doc",
        Some(&parent_id),
        "<p>remote changed</p>",
        2,
    );
    let file = conflict_source.join("conflict-doc.md");
    write(
        &file,
        &format!(
            "---\ntitle: \"Conflict Doc\"\nconfluence_version: 1\nconfluence_content_hash: \"{}\"\n---\n\nlocal changed\n",
            md5_hex("original local")
        ),
    );
    let output = run(
        &config,
        &[
            "sync",
            conflict_source.to_str().unwrap(),
            "--to",
            "SPACE/Conflict Root",
        ],
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page(&remote_id).unwrap();
    assert_eq!(page.version, 2, "a conflict does not change the page");
    assert_eq!(page.body, "<p>remote changed</p>");
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method != "PUT"),
        "conflict must not update the remote page"
    );
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("(CONFLICT)"), "{text}");
    assert!(text.contains("<<<<<<< LOCAL (your changes)"), "{text}");
    assert!(text.contains("======="), "{text}");
    assert!(text.contains(">>>>>>> CONFLUENCE (version 2)"), "{text}");
    assert!(text.contains("local changed"), "{text}");
    assert!(text.contains("remote changed"), "{text}");
    assert!(text.contains("kontor confluence sync"), "{text}");
}

#[test]
fn sync_pulls_new_and_newer_remote_pages_without_touching_them() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent_id = server.add_page("SPACE", "Pull Root", None, "<p>root</p>");
    server.add_page(
        "SPACE",
        "Remote New",
        Some(&parent_id),
        "<p>fresh remote</p>",
    );
    let id = server.add_page_versioned("SPACE", "Doc", Some(&parent_id), "<p>base</p>", 1);
    let source = temp.path().join("pulled");
    let out = temp.path().join("out");
    let pulled = run(
        &config,
        &["pull", "SPACE/Pull Root/Doc", "--to", out.to_str().unwrap()],
    );
    assert!(pulled.status.success(), "{}", stderr(&pulled));
    fs::create_dir_all(&source).unwrap();
    fs::copy(out.join("doc.md"), source.join("doc.md")).unwrap();
    server.clear_requests();
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/Pull Root"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(source.join("remote-new.md").is_file());
    assert!(server.page(&id).unwrap().body.contains("base"));
    server.bump_page(&id, "<p>remote two</p>");
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/Pull Root"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = fs::read_to_string(source.join("doc.md")).unwrap();
    assert!(text.contains("remote two"), "{text}");
    assert!(text.contains("confluence_version: 2"), "{text}");
    assert!(server.page(&id).unwrap().body.contains("remote two"));
}

#[test]
fn sync_pushes_local_edits_with_the_guarded_update() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent_id = server.add_page("SPACE", "Push Root", None, "<p>root</p>");
    let id = server.add_page_versioned("SPACE", "Doc", Some(&parent_id), "<p>base</p>", 1);
    let source = temp.path().join("pushed");
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Push Root/Doc",
            "--to",
            source.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let file = source.join("doc.md");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace("base", "edited local");
    fs::write(&file, &text).unwrap();
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/Push Root"],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page(&id).unwrap();
    assert_eq!(page.version, 2);
    assert!(page.body.contains("edited local"), "{}", page.body);
}

#[test]
fn force_directions_override_normal_sync_decisions() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent_id = server.add_page("SPACE", "Force Root", None, "<p>root</p>");
    let id = server.add_page_versioned("SPACE", "Doc", Some(&parent_id), "<p>base</p>", 1);
    let source = temp.path().join("force");
    let output = run(
        &config,
        &[
            "pull",
            "SPACE/Force Root/Doc",
            "--to",
            source.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let file = source.join("doc.md");
    let edited = fs::read_to_string(&file)
        .unwrap()
        .replace("base", "local edit");
    fs::write(&file, &edited).unwrap();
    server.bump_page(&id, "<p>remote edit</p>");
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Force Root",
            "--force",
            "confluence",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let pulled = fs::read_to_string(&file).unwrap();
    assert!(pulled.contains("remote edit"), "{pulled}");
    assert_eq!(server.page(&id).unwrap().version, 2);
    let edited_again = pulled.replace("remote edit", "local force");
    fs::write(&file, &edited_again).unwrap();
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Force Root",
            "--force",
            "local",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let page = server.page(&id).unwrap();
    assert_eq!(page.version, 3);
    assert!(page.body.contains("local force"), "{}", page.body);
}

#[test]
fn no_recursive_skips_subdirectories() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let source = temp.path().join("flat");
    write(&source.join("top.md"), "# Top Page\n\nbody\n");
    write(&source.join("sub/nested.md"), "# Nested Page\n\nbody\n");
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Flat Root",
            "--no-recursive",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(server.page_by_title("SPACE", "Top Page").is_some());
    assert!(server.page_by_title("SPACE", "Nested Page").is_none());
}

#[test]
fn sync_conflict_exits_one_after_processing_remaining_actions() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let root = server.add_page("SPACE", "Sync Exit Root", None, "<p>root</p>");
    let conflict_id = server.add_page_versioned(
        "SPACE",
        "Conflict First",
        Some(&root),
        "<p>remote changed</p>",
        2,
    );
    let source = temp.path().join("sync-exit");
    let conflict_file = source.join("a-conflict.md");
    write(
        &conflict_file,
        &format!(
            "---\ntitle: \"Conflict First\"\nconfluence_version: 1\nconfluence_content_hash: \"{}\"\n---\n\nlocal changed\n",
            md5_hex("original local")
        ),
    );
    write(
        &source.join("b-new.md"),
        "# New After Conflict\n\nnew body\n",
    );
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Sync Exit Root",
        ],
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let text = fs::read_to_string(&conflict_file).unwrap();
    assert!(text.contains("<<<<<<< LOCAL"), "{text}");
    assert!(text.contains("local changed"), "{text}");
    assert!(text.contains("remote changed"), "{text}");
    assert_eq!(server.page(&conflict_id).unwrap().version, 2);
    let created = server
        .page_by_title("SPACE", "New After Conflict")
        .expect("remaining action done despite conflict");
    assert_eq!(created.parent_id.as_deref(), Some(root.as_str()));
    assert!(stderr(&output).contains("conflict"), "{}", stderr(&output));
}

#[test]
fn sync_folder_refuses_equal_title_rule_titles_before_writing() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let source = temp.path().join("equal-sync");
    write(&source.join("a.md"), "# My_Page\n\none\n");
    write(&source.join("b.md"), "# my page\n\ntwo\n");
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("a.md") && err.contains("b.md"), "{err}");
    assert!(err.contains("same title"), "{err}");
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "duplicate refusal writes nothing"
    );
    assert!(server.page_by_title("SPACE", "My Page").is_none());
}

#[test]
fn sync_single_file_with_title_elsewhere_stops_before_writing() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let parent = server.add_page("SPACE", "Wrong Sync Parent", None, "<p>parent</p>");
    let id = server.add_page("SPACE", "Placed Sync", Some(&parent), "<p>old</p>");
    let file = temp.path().join("placed-sync.md");
    write(&file, "# Placed Sync\n\nchanged\n");
    let output = run(
        &config,
        &[
            "sync",
            file.to_str().unwrap(),
            "--to",
            "SPACE/Other Sync Parent",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("SPACE/Wrong Sync Parent/Placed Sync"), "{err}");
    assert_eq!(server.page(&id).unwrap().version, 1);
    assert!(server.page_by_title("SPACE", "Other Sync Parent").is_none());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn sync_folder_new_file_with_title_elsewhere_stops_before_parent_create() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let other = server.add_page("SPACE", "Elsewhere Parent", None, "<p>other</p>");
    let id = server.add_page("SPACE", "Remote Placed", Some(&other), "<p>old</p>");
    let source = temp.path().join("placed-folder");
    write(&source.join("placed.md"), "# Remote Placed\n\nchanged\n");
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Missing Sync Parent",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(
        err.contains("SPACE/Elsewhere Parent/Remote Placed"),
        "{err}"
    );
    assert_eq!(server.page(&id).unwrap().version, 1);
    assert!(
        server
            .page_by_title("SPACE", "Missing Sync Parent")
            .is_none()
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET"),
        "no parent created and no page written"
    );
}

#[test]
fn sync_uses_homepage_and_null_top_level_parents() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let home_title = server.homepage_title("SPACE").unwrap();
    let home_parent = server.add_page("SPACE", "Sync Home Root", None, "<p>root</p>");
    let file = temp.path().join("home-child.md");
    write(&file, "# Sync Home Child\n\nbody\n");
    let output = run(
        &config,
        &[
            "sync",
            file.to_str().unwrap(),
            "--to",
            "SPACE/Sync Home Root",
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
            .page_by_title("SPACE", "Sync Home Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(home_parent.as_str())
    );

    let null_parent = server.add_page_null_parent("SPACE", "Sync Null Root", "<p>root</p>");
    let source = temp.path().join("null-sync");
    write(&source.join("null-child.md"), "# Sync Null Child\n\nbody\n");
    let output = run(
        &config,
        &[
            "sync",
            source.to_str().unwrap(),
            "--to",
            "SPACE/Sync Null Root",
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
            .page_by_title("SPACE", "Sync Null Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(null_parent.as_str())
    );

    let to_home = format!("SPACE/{home_title}/Sync Home Root");
    let home_named = temp.path().join("home-named.md");
    write(&home_named, "# Sync Named Home Child\n\nbody\n");
    let output = run(
        &config,
        &["sync", home_named.to_str().unwrap(), "--to", &to_home],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert_eq!(
        server
            .page_by_title("SPACE", "Sync Named Home Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(home_parent.as_str())
    );

    let to_named_null = format!("SPACE/{home_title}/Sync Null Root");
    let named_null = temp.path().join("named-null-sync.md");
    write(&named_null, "# Sync Named Null Child\n\nbody\n");
    let output = run(
        &config,
        &["sync", named_null.to_str().unwrap(), "--to", &to_named_null],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert_eq!(
        server
            .page_by_title("SPACE", "Sync Named Null Child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some(null_parent.as_str())
    );
}

#[test]
fn sync_root_folder_includes_both_homepage_children_and_null_parent_pages() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let _home = server.add_page("SPACE", "Home Root Sync", None, "<p>home</p>");
    let _null = server.add_page_null_parent("SPACE", "Null Root Sync", "<p>null</p>");
    let source = temp.path().join("root-sync-source");
    write(&source.join("keep.txt"), "not markdown\n");
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(source.join("home-root-sync.md").is_file());
    assert!(source.join("null-root-sync.md").is_file());
}
