//! Confluence v2 addresses, payloads, pagination, read-back and lookup rules.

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

fn decode_query(query: &str) -> std::collections::BTreeMap<String, String> {
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

#[test]
fn stand_in_answers_410_to_old_addresses_and_serves_new_ones() {
    let server = Server::start();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let client = reqwest::Client::new();
        for path in [
            "/rest/api/space",
            "/rest/api/space/SPACE",
            "/rest/api/content",
            "/rest/api/content/100",
            "/rest/api/content/100/child/page",
        ] {
            let response = client
                .get(format!("{}{path}", server.url))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), 410, "{path}");
            assert!(response.text().await.unwrap().contains("deprecated"));
        }
        let response = client
            .get(format!(
                "{}/api/v2/spaces?limit=250&type=global&status=current",
                server.url
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
    });
}

#[test]
fn spaces_follow_next_links_and_error_after_twenty_pages() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.add_space("ALPHA", "Alpha Space");
    server.add_space("BETA", "Beta Space");
    server.set_list_page_size(1);
    let output = run(&config, &["spaces"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    for expected in ["SPACE", "ALPHA", "BETA", "Example Space"] {
        assert!(text.contains(expected), "{text}");
    }
    let requests = server.requests();
    assert!(
        requests.len() >= 3,
        "pagination followed: {}",
        requests.len()
    );
    assert!(
        requests
            .iter()
            .all(|request| request.path == "/api/v2/spaces")
    );
    let first = decode_query(&requests[0].query);
    assert_eq!(first.get("limit").map(String::as_str), Some("250"));
    assert_eq!(first.get("type").map(String::as_str), Some("global"));
    assert_eq!(first.get("status").map(String::as_str), Some("current"));
    assert!(
        requests
            .iter()
            .skip(1)
            .all(|request| request.query.contains("cursor="))
    );

    for index in 0..18 {
        server.add_space(&format!("S{index:02}"), &format!("Space {index}"));
    }
    server.clear_requests();
    let output = run(&config, &["spaces"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("more than 20"),
        "{}",
        stderr(&output)
    );
    assert_eq!(server.requests().len(), 20);

    let _ = temp;
}

#[test]
fn missing_results_and_missing_body_are_errors_not_empty_pages() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.push_failure("GET", "/api/v2/spaces", Failure::Raw(200, "{}".to_owned()));
    let output = run(&config, &["spaces"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("results list"),
        "{}",
        stderr(&output)
    );

    let id = server.add_page("SPACE", "Broken", None, "<p>body</p>");
    server.push_failure(
        "GET",
        &format!("/api/v2/pages/{id}"),
        Failure::Raw(
            200,
            format!(r#"{{"id":"{id}","title":"Broken","spaceId":"1"}}"#),
        ),
    );
    let out = temp.path().join("out");
    let output = run(&config, &["pull", &id, "--to", out.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("storage body"),
        "{}",
        stderr(&output)
    );
    assert!(!out.exists());

    let source = temp.path().join("sync-src");
    write(&source.join("a.md"), "# A\n\nbody\n");
    server.clear_requests();
    server.push_failure(
        "GET",
        "/direct-children",
        Failure::Raw(200, "{}".to_owned()),
    );
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("results list"),
        "{}",
        stderr(&output)
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn publish_uses_v2_payloads_and_one_put_upload_without_attachment_search() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let docs = temp.path().join("docs");
    fs::create_dir_all(&docs).unwrap();
    write(&docs.join("pic.png"), "png-bytes");
    let file = docs.join("doc.md");
    write(&file, "# Test Doc\n\nHello world\n\n![Pic](pic.png)\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let page = server.page_by_title("SPACE", "Test Doc").unwrap();
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .all(|request| request.path.starts_with("/api/v2/")
                || request.path == "/rest/api/content/search"
                || (request.method == "PUT" && request.path.ends_with("/child/attachment"))),
        "no deprecated address used: {:#?}",
        requests
            .iter()
            .map(|request| (&request.method, &request.path))
            .collect::<Vec<_>>()
    );
    assert!(requests.iter().all(|request| request.has_auth));
    let post = requests
        .iter()
        .find(|request| request.method == "POST")
        .expect("create");
    assert_eq!(post.path, "/api/v2/pages");
    let payload: serde_json::Value = serde_json::from_str(&post.body).unwrap();
    assert_eq!(payload["spaceId"], "1");
    assert_eq!(payload["status"], "current");
    assert_eq!(payload["title"], "Test Doc");
    assert_eq!(payload["body"]["representation"], "storage");
    assert!(
        payload["body"]["value"]
            .as_str()
            .unwrap()
            .contains("<p>Hello world</p>")
    );
    let uploads: Vec<_> = requests
        .iter()
        .filter(|request| request.path.ends_with("/child/attachment"))
        .collect();
    assert_eq!(uploads.len(), 1, "one PUT per image: {:#?}", uploads);
    assert_eq!(uploads[0].method, "PUT");
    assert!(uploads[0].has_atlassian_token);
    assert!(uploads[0].body.contains("name=\"minorEdit\""));
    assert!(uploads[0].body.contains("true"));
    assert!(
        requests
            .iter()
            .all(|request| !request.path.ends_with("/attachments")),
        "no attachment search"
    );

    write(&file, "# Test Doc\n\nUpdated body\n");
    server.clear_requests();
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let requests = server.requests();
    let read_back = requests
        .iter()
        .find(|request| {
            request.method == "GET" && request.path == format!("/api/v2/pages/{}", page.id)
        })
        .expect("read back");
    assert_eq!(
        decode_query(&read_back.query)
            .get("body-format")
            .map(String::as_str),
        Some("storage")
    );
    let put = requests
        .into_iter()
        .find(|request| request.method == "PUT" && request.path.starts_with("/api/v2/pages/"))
        .expect("update PUT");
    assert_eq!(put.path, format!("/api/v2/pages/{}", page.id));
    let payload: serde_json::Value = serde_json::from_str(&put.body).unwrap();
    assert_eq!(payload["id"], page.id);
    assert_eq!(payload["status"], "current");
    assert_eq!(payload["title"], "Test Doc");
    assert_eq!(payload["body"]["representation"], "storage");
    assert_eq!(payload["version"]["number"], 2);
}

#[test]
fn direct_children_uses_homepage_and_takes_only_pages() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    server.add_page("SPACE", "Root Page", None, "<p>root body</p>");
    let source = temp.path().join("empty");
    fs::create_dir_all(&source).unwrap();
    let output = run(
        &config,
        &["sync", source.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let requests = server.requests();
    let space_lookup = requests
        .iter()
        .find(|request| {
            request.path == "/api/v2/spaces"
                && decode_query(&request.query).get("keys").map(String::as_str) == Some("SPACE")
        })
        .expect("space looked up by key for its homepage");
    assert!(space_lookup.query.contains("keys=SPACE"));
    let direct = requests
        .iter()
        .find(|request| request.path == "/api/v2/pages/1/direct-children")
        .expect("direct-children below the space homepage");
    let query = decode_query(&direct.query);
    assert_eq!(query.get("limit").map(String::as_str), Some("250"));
    assert!(source.join("root-page.md").is_file());
    assert!(!source.join("whiteboard.md").exists());
}

#[test]
fn page_by_title_uses_exact_match_then_refuses_ambiguous_similar_titles() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let first = server.add_page("SPACE", "A-B", None, "<p>one</p>");
    let second = server.add_page("SPACE", "a b", None, "<p>two</p>");
    let file = temp.path().join("ambiguous.md");
    write(&file, "# A B\n\nchanged\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.contains("A-B") && text.contains("a b"), "{text}");
    assert_eq!(server.page(&first).unwrap().version, 1);
    assert_eq!(server.page(&second).unwrap().version, 1);
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET" || request.method == "POST")
    );

    write(&file, "# A-B\n\nchanged\n");
    server.clear_requests();
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(server.page(&first).unwrap().version, 2);
    assert_eq!(server.page(&second).unwrap().version, 1);
    let exact = server
        .requests()
        .into_iter()
        .find(|request| request.method == "GET" && request.path == "/api/v2/pages")
        .expect("v2 page lookup");
    let query = decode_query(&exact.query);
    assert_eq!(query.get("space-id").map(String::as_str), Some("1"));
    assert_eq!(query.get("title").map(String::as_str), Some("A-B"));
    assert_eq!(query.get("status").map(String::as_str), Some("current"));
}

#[test]
fn next_links_leaving_the_configured_site_are_refused() {
    let server = Server::start();
    let (_temp, config) = fixture(&server);
    server.push_failure(
        "GET",
        "/api/v2/spaces",
        Failure::Raw(
            200,
            r#"{"results":[],"_links":{"next":"https://other.invalid/api/v2/spaces"}}"#.to_owned(),
        ),
    );
    let output = run(&config, &["spaces"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("leaves the configured site"),
        "{}",
        stderr(&output)
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn cql_search_escapes_backslashes() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("slash.md");
    write(&file, "# A\\B\n\nbody\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let search = server
        .requests()
        .into_iter()
        .find(|request| request.path == "/rest/api/content/search")
        .expect("cql fallback search");
    let query = decode_query(&search.query);
    let cql = query.get("cql").expect("cql");
    assert!(cql.contains("title~\"A\\\\B\""), "{cql}");
    assert!(
        query
            .get("expand")
            .is_some_and(|value| value.contains("version"))
    );
}

#[test]
fn real_site_normalization_uses_visible_text_and_round_trips_entities() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let file = temp.path().join("unicode.md");
    write(&file, "# Unicode Page\n\nHello ø — ’ § · → …\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("Created:"));
    let out = temp.path().join("out");
    let output = run(
        &config,
        &["pull", "SPACE/Unicode Page", "--to", out.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let pulled = fs::read_to_string(out.join("unicode-page.md")).unwrap();
    for expected in ["ø", "—", "’", "§", "·", "→", "…"] {
        assert!(pulled.contains(expected), "{pulled}");
    }
}

#[test]
fn clear_answer_text_mismatch_says_written_but_differs_and_exits_one() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page("SPACE", "Changed", None, "<p>old</p>");
    server.push_failure("PUT", "/api/v2/pages/", Failure::Mismatch);
    let file = temp.path().join("changed.md");
    write(&file, "# Changed\n\nnew body\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("written, but the text read back differs"),
        "{}",
        stderr(&output)
    );
    assert_eq!(server.page(&id).unwrap().version, 2);
}

#[test]
fn stand_in_serves_folder_search_direct_children_and_folder_by_id() {
    let server = Server::start();
    let outer = server.add_folder("SPACE", "Outer Folder", None);
    let inner = server.add_folder("SPACE", "Inner Folder", Some(&outer));
    let page = server.add_page("SPACE", "Inside Page", Some(&outer), "<p>inside</p>");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let client = reqwest::Client::new();
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair(
                "cql",
                "type=folder AND space=\"SPACE\" AND title=\"outer folder\"",
            )
            .append_pair("limit", "50")
            .finish();
        let search = client
            .get(format!("{}/rest/api/content/search?{query}", server.url))
            .send()
            .await
            .unwrap();
        assert_eq!(search.status().as_u16(), 200);
        let value: serde_json::Value = search.json().await.unwrap();
        let results = value["results"].as_array().unwrap();
        assert_eq!(results.len(), 1, "{value}");
        assert_eq!(results[0]["type"], "folder");
        assert_eq!(results[0]["id"], outer);
        assert_eq!(results[0]["title"], "Outer Folder");

        let folder = client
            .get(format!("{}/api/v2/folders/{inner}", server.url))
            .send()
            .await
            .unwrap();
        assert_eq!(folder.status().as_u16(), 200);
        let value: serde_json::Value = folder.json().await.unwrap();
        assert_eq!(value["type"], "folder");
        assert_eq!(value["title"], "Inner Folder");
        assert_eq!(value["parentId"], outer);

        let children = client
            .get(format!(
                "{}/api/v2/folders/{outer}/direct-children?limit=250",
                server.url
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(children.status().as_u16(), 200);
        let value: serde_json::Value = children.json().await.unwrap();
        let items = value["results"].as_array().unwrap();
        assert!(
            items
                .iter()
                .any(|item| item["id"] == page && item["type"] == "page")
        );
        assert!(
            items
                .iter()
                .any(|item| item["id"] == inner && item["type"] == "folder")
        );
        assert!(items.iter().any(|item| item["type"] == "whiteboard"));
    });
}

#[test]
fn unclear_update_reads_back_before_uploading_pictures() {
    let server = Server::start();
    let (temp, config) = fixture(&server);
    let id = server.add_page("SPACE", "Pictures", None, "<p>old</p>");
    server.push_failure("PUT", "/api/v2/pages/", Failure::UpdateThen500);
    let docs = temp.path().join("docs");
    fs::create_dir_all(&docs).unwrap();
    write(&docs.join("pic.png"), "png-bytes");
    let file = docs.join("pictures.md");
    write(&file, "# Pictures\n\nnew body\n\n![Pic](pic.png)\n");
    let output = run(
        &config,
        &["publish", file.to_str().unwrap(), "--to", "SPACE/"],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("write answer was unclear; read back confirmed"),
        "{}",
        stdout(&output)
    );
    let requests = server.requests();
    let put_index = requests
        .iter()
        .position(|request| {
            request.method == "PUT" && request.path == format!("/api/v2/pages/{id}")
        })
        .expect("page PUT");
    let read_index = requests
        .iter()
        .enumerate()
        .skip(put_index + 1)
        .find(|(_, request)| {
            request.method == "GET" && request.path == format!("/api/v2/pages/{id}")
        })
        .map(|(index, _)| index)
        .expect("read back after unclear answer");
    let upload_index = requests
        .iter()
        .position(|request| request.method == "PUT" && request.path.ends_with("/child/attachment"))
        .expect("attachment PUT");
    assert!(
        put_index < read_index && read_index < upload_index,
        "read back must come before pictures: {:#?}",
        requests
            .iter()
            .map(|request| (&request.method, &request.path))
            .collect::<Vec<_>>()
    );
    assert_eq!(server.page(&id).unwrap().version, 2);
}
