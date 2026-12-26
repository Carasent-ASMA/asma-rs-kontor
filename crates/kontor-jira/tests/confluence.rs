//! Confluence conversion, front matter, images and bounded client behavior.

use std::path::Path;

use kontor_jira::confluence::frontmatter::{
    body_after_front_matter, extract_title, filename_to_title, md5_hex, normalize_title,
    split_front_matter, stamp_head, title_to_filename,
};
use kontor_jira::confluence::reverse::storage_to_markdown;
use kontor_jira::confluence::{
    ConfluenceClient, MAX_IMAGE_BYTES, convert::markdown_to_storage, visible_text,
};
use kontor_jira::{JiraReadFailure, JiraReadLimits};

fn converted(markdown: &str) -> String {
    markdown_to_storage(markdown, None).unwrap().storage
}

#[test]
fn markdown_features_become_storage_and_front_matter_is_dropped() {
    let markdown = "---\ntitle: Front Only\nconfluence_version: 3\n---\n\n# Main Title\n\nHello & 1 < 2\n\n```python\nprint('hello')\n```\n\n> **INFO:** Important\n\n> **WARNING:** Careful\n\n> **TIP:** Shortcut\n\n- One\n- Two\n\n1. First\n2. Second\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n[Click](https://example.invalid/x?a=1&b=2)\n\nline one\nline two\n\n---\n";
    let storage = converted(markdown);
    assert!(storage.starts_with("<?xml version=\"1.0\""));
    assert!(storage.contains("<ac:confluence>"));
    assert!(storage.contains("<h1>Main Title</h1>"));
    assert!(storage.contains("Hello &amp; 1 &lt; 2"));
    assert!(storage.contains("<ac:structured-macro ac:name=\"code\""));
    assert!(storage.contains("<ac:parameter ac:name=\"language\">python</ac:parameter>"));
    assert!(storage.contains("<![CDATA[print('hello')]]>"));
    assert!(storage.contains("ac:name=\"info\""));
    assert!(storage.contains("ac:name=\"warning\""));
    assert!(storage.contains("ac:name=\"tip\""));
    assert!(storage.contains("<ul><li>One</li><li>Two</li></ul>"));
    assert!(storage.contains("<ol><li>First</li><li>Second</li></ol>"));
    assert!(storage.contains("<table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>"));
    assert!(storage.contains("<a href=\"https://example.invalid/x?a=1&amp;b=2\">Click</a>"));
    assert!(storage.contains("<br />"));
    assert!(storage.contains("<hr />"));
    assert!(!storage.contains("Front Only"));
    assert!(!storage.contains("confluence_version"));
}

#[test]
fn table_column_alignment_is_kept() {
    let storage = converted("| A | B | C |\n|:---|---:|:---:|\n| 1 | 2 | 3 |\n");
    assert!(storage.contains(
        "<th style=\"text-align: left;\">A</th><th style=\"text-align: right;\">B</th><th style=\"text-align: center;\">C</th>"
    ));
    assert!(storage.contains(
        "<td style=\"text-align: left;\">1</td><td style=\"text-align: right;\">2</td><td style=\"text-align: center;\">3</td>"
    ));
}

#[test]
fn code_and_text_cannot_close_cdata_or_add_macros() {
    let markdown = "```js\nconst x = ']]>';\nconst y = '</ac:plain-text-body>';\n```\n\nInline `a < b` text.\n";
    let storage = converted(markdown);
    assert!(storage.contains("]]]]><![CDATA[>"));
    assert_eq!(storage.matches("<ac:structured-macro").count(), 1);
    assert!(storage.contains("<code>a &lt; b</code>"));
    let fence = "```python\"><ac:structured-macro ac:name=\"evil\">\ncode\n```\n";
    let storage = converted(fence);
    assert!(!storage.contains("ac:name=\"evil\""));
    assert!(!storage.contains("<ac:parameter"));
    let escaped = converted("<ac:structured-macro ac:name=\"evil\"></ac:structured-macro>\n");
    assert!(!escaped.contains("<ac:structured-macro"));
    assert!(escaped.contains("&lt;ac:structured-macro"));
    let raw =
        "Before\n\n<div>\n<ac:structured-macro ac:name=\"evil\"></ac:structured-macro>\n</div>\n";
    let error = markdown_to_storage(raw, None).unwrap_err();
    assert!(error.message.contains("macro"));
    assert_eq!(error.line, 4);
}

#[test]
fn raw_html_is_kept_when_well_formed_and_refused_with_its_line_otherwise() {
    let storage = converted("Before\n\n<div class=\"note\">kept</div>\n\nAfter\n");
    assert!(storage.contains("<div class=\"note\">kept</div>"));
    let error = markdown_to_storage("line one\n\n<div>\n<span>bad</div>\n", None).unwrap_err();
    assert_eq!(error.line, 4);
    assert!(error.message.contains("raw HTML"));
    let error = markdown_to_storage("<div>\nunclosed", None).unwrap_err();
    assert_eq!(error.line, 1);
}

#[test]
fn local_images_are_attachments_and_outside_or_oversized_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let docs = root.path().join("docs");
    std::fs::create_dir_all(docs.join("sub")).unwrap();
    std::fs::write(docs.join("diagram.svg"), "<svg/>").unwrap();
    std::fs::write(docs.join("sub/diagram.svg"), "<svg/>").unwrap();
    std::fs::write(root.path().join("outside.png"), "png").unwrap();
    std::fs::write(docs.join("big.png"), "png").unwrap();
    {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(docs.join("big.png"))
            .unwrap();
        file.set_len(MAX_IMAGE_BYTES + 1).unwrap();
    }
    let result = markdown_to_storage(
        "![Diagram](diagram.svg)\n\n![Again](diagram.svg)\n",
        Some(&docs),
    )
    .unwrap();
    assert!(result.storage.contains(
        "<ac:image ac:alt=\"Diagram\"><ri:attachment ri:filename=\"diagram.svg\"/></ac:image>"
    ));
    assert_eq!(result.images.len(), 1);
    let error = markdown_to_storage("![Out](../outside.png)", Some(&docs)).unwrap_err();
    assert!(error.message.contains("outside.png"));
    assert!(error.message.contains("outside"));
    let error = markdown_to_storage("![Big](big.png)", Some(&docs)).unwrap_err();
    assert!(error.message.contains("big.png"));
    assert!(error.message.contains("limit"));
    let error = markdown_to_storage(
        "![One](diagram.svg)\n\n![Copy](sub/diagram.svg)",
        Some(&docs),
    )
    .unwrap_err();
    assert!(error.message.contains("diagram.svg"));
    let missing = markdown_to_storage("![Missing](nope.png)", Some(&docs)).unwrap();
    assert!(missing.storage.contains("<img"));
    assert!(!missing.storage.contains("ri:attachment"));
    assert_eq!(missing.missing_images, vec!["nope.png".to_owned()]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.path().join("outside.png"), docs.join("link.png")).unwrap();
        let error = markdown_to_storage("![Link](link.png)", Some(&docs)).unwrap_err();
        assert!(error.message.contains("link.png"));
    }
}

#[test]
fn reverse_conversion_keeps_unknown_macros_visible_and_counts_them() {
    let storage = "<ac:confluence><h1>Title</h1><p><strong>Bold</strong> and <em>it</em></p><ul><li>One</li></ul><a href=\"https://example.invalid\">Link</a><ac:image><ri:attachment ri:filename=\"pic.png\"/></ac:image><ac:structured-macro ac:name=\"code\"><ac:parameter ac:name=\"language\">rust</ac:parameter><ac:plain-text-body><![CDATA[fn main() {}]]></ac:plain-text-body></ac:structured-macro><ac:structured-macro ac:name=\"info\"><ac:rich-text-body><p>Note</p></ac:rich-text-body></ac:structured-macro><ac:structured-macro ac:name=\"toc\"></ac:structured-macro><ac:structured-macro ac:name=\"roadmap\"></ac:structured-macro></ac:confluence>";
    let reversed = storage_to_markdown(storage);
    assert!(reversed.markdown.contains("# Title"));
    assert!(reversed.markdown.contains("**Bold**"));
    assert!(reversed.markdown.contains("*it*"));
    assert!(reversed.markdown.contains("- One"));
    assert!(
        reversed
            .markdown
            .contains("[Link](https://example.invalid)")
    );
    assert!(reversed.markdown.contains("![](pic.png)"));
    assert!(reversed.markdown.contains("```rust"));
    assert!(reversed.markdown.contains("**INFO:**"));
    assert!(reversed.markdown.contains("toc"));
    assert!(reversed.markdown.contains("roadmap"));
    assert_eq!(reversed.unknown_macros, vec!["toc", "roadmap"]);
    let table = storage_to_markdown(
        "<table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>",
    );
    assert!(table.markdown.contains("| A | B |"));
    assert!(table.markdown.contains("| 1 | 2 |"));
    let entities = storage_to_markdown("<p>Fish &amp; chips &lt; great</p>");
    assert!(entities.markdown.contains("Fish & chips < great"));
    let escaped = storage_to_markdown(
        "<ac:structured-macro ac:name=\"code\"><ac:plain-text-body><![CDATA[a]]]]><![CDATA[>b]]></ac:plain-text-body></ac:structured-macro>",
    );
    assert!(escaped.markdown.contains("a]]>b"));
    let angle = storage_to_markdown(
        "<ac:structured-macro ac:name=\"code\"><ac:plain-text-body><![CDATA[cmp <(git show HEAD) -- PASS\nnext line]]></ac:plain-text-body></ac:structured-macro><p>tail</p>",
    );
    assert!(angle.markdown.contains("cmp <(git show HEAD) -- PASS"));
    assert!(angle.markdown.contains("next line"));
    assert!(angle.markdown.contains("tail"));
}

#[test]
fn front_matter_titles_and_md5_helpers_match_the_present_commands() {
    assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    let text = "---\ntitle: \"My Page\"\nconfluence_version: 4\nconfluence_content_hash: \"abc\"\n---\n\n# Other\n\nBody";
    let parsed = split_front_matter(text);
    assert_eq!(parsed.front.title.as_deref(), Some("My Page"));
    assert_eq!(parsed.front.confluence_version, Some(4));
    assert_eq!(parsed.front.confluence_content_hash.as_deref(), Some("abc"));
    assert_eq!(parsed.body, "# Other\n\nBody");
    assert_eq!(body_after_front_matter("plain\n"), "plain\n");
    assert_eq!(extract_title("# Heading\nbody").as_deref(), Some("Heading"));
    assert_eq!(extract_title("no heading").as_deref(), None);
    assert_eq!(
        filename_to_title(Path::new("getting_started.md")),
        "Getting Started"
    );
    assert_eq!(filename_to_title(Path::new("my-docs")), "My Docs");
    assert_eq!(title_to_filename("My Page!", "99"), "my-page");
    assert_eq!(title_to_filename("***", "99"), "99");
    assert_eq!(normalize_title("My_Page  Name"), "my-page-name");
}

#[test]
fn client_refuses_bad_addresses_and_times_out_slow_answers() {
    let limits = JiraReadLimits {
        connect_timeout: std::time::Duration::from_millis(150),
        request_timeout: std::time::Duration::from_millis(150),
        ..JiraReadLimits::default()
    };
    let error = ConfluenceClient::with_credentials(
        "http://example.invalid/wiki",
        "user@example.invalid",
        "token",
        limits,
    )
    .unwrap_err();
    assert_eq!(error.failure, JiraReadFailure::Configuration);
    let error = ConfluenceClient::with_credentials(
        "https://user:pass@example.invalid/wiki",
        "user@example.invalid",
        "token",
        limits,
    )
    .unwrap_err();
    assert_eq!(error.failure, JiraReadFailure::Configuration);
    assert!(
        ConfluenceClient::with_credentials(
            "http://localhost:1/wiki",
            "user@example.invalid",
            "token",
            limits,
        )
        .is_ok()
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let listener =
        runtime.block_on(async { tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap() });
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            drop(stream);
        });
    });
    let client = ConfluenceClient::with_credentials(
        format!("http://{address}/wiki"),
        "user@example.invalid",
        "token",
        limits,
    )
    .unwrap();
    let start = std::time::Instant::now();
    let failure = runtime.block_on(client.spaces(10)).unwrap_err();
    assert_eq!(failure.failure, JiraReadFailure::Timeout);
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    drop(runtime);
    drop(server);
}

#[test]
fn front_matter_keeps_first_text_line_and_rules_are_not_heads() {
    assert_eq!(
        body_after_front_matter("---\ntitle: X\n---\n# Heading\nBody\n"),
        "# Heading\nBody\n"
    );
    let rule = "---\ntext\n---\nend\n";
    assert_eq!(body_after_front_matter(rule), rule);
    let parsed = split_front_matter("---\ntitle: \"A \\\"B\\\"\"\n# comment\n---\n# Heading\n");
    assert_eq!(parsed.front.title.as_deref(), Some("A \"B\""));
    assert_eq!(
        extract_title("---\nconfluence_version: 1\n# comment\n---\n# Real\n"),
        Some("Real".to_owned())
    );
    let original = "---\ntitle: \"A \\\"B\\\"\"\ncustom: keep\nconfluence_version: 2\n---\n\n# Body\nbytes stay\n";
    let stamped = stamp_head(original, "42", "SPACE", 3, "hash");
    assert!(stamped.contains("custom: keep"));
    assert!(stamped.contains("title: \"A \\\"B\\\"\""));
    assert!(stamped.contains("confluence_id: \"42\""));
    assert!(stamped.contains("confluence_version: 3"));
    assert!(stamped.ends_with("---\n\n# Body\nbytes stay\n"));
}

#[test]
fn visible_text_folds_tags_entities_and_spaces() {
    let expected = "<p>Hello &amp; world</p><ac:structured-macro ac:name=\"x\"/>";
    let observed = "<p local-id=\"p1\">Hello &amp; world</p><ac:structured-macro ac:name=\"x\" ac:macro-id=\"m\"/>";
    assert_eq!(visible_text(expected), "Hello & world");
    assert_eq!(visible_text(expected), visible_text(observed));
    let entities = storage_to_markdown(
        "<p>&oslash; &aring; &Aring; &mdash; &ndash; &sect; &middot; &rarr; &larr; &times; &hellip; &rsquo; &laquo; &dagger;</p>",
    );
    for expected in [
        "ø", "å", "Å", "—", "–", "§", "·", "→", "←", "×", "…", "’", "«", "†",
    ] {
        assert!(entities.markdown.contains(expected), "{entities:?}");
    }
}

#[test]
fn reverse_adf_panels_use_content_before_fallback_and_never_attributes() {
    let attributes = "<ac:adf-attribute key=\"panel-type\">note</ac:adf-attribute><ac:adf-attribute key=\"local-id\">0b75-local-id</ac:adf-attribute>";
    let with_content = format!(
        "<ac:adf-extension><ac:adf-node type=\"panel\">{attributes}<ac:adf-content><p>Content words</p></ac:adf-content></ac:adf-node><ac:adf-fallback><div class=\"panel\"><div class=\"panelContent\"><p>Fallback words</p></div></div></ac:adf-fallback></ac:adf-extension>"
    );
    let reversed = storage_to_markdown(&with_content);
    let md = &reversed.markdown;
    assert!(md.contains("> **NOTE:** Content words"), "{md}");
    assert_eq!(md.matches("Content words").count(), 1, "{md}");
    assert!(!md.contains("Fallback words"), "{md}");
    assert!(!md.contains("0b75-local-id"), "{md}");
    assert!(!md.contains("note0b75"), "{md}");
    assert!(
        reversed.unknown_macros.is_empty(),
        "{:?}",
        reversed.unknown_macros
    );

    let fallback_only = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">info</ac:adf-attribute><ac:adf-attribute key=\"local-id\">0b75-second</ac:adf-attribute></ac:adf-node><ac:adf-fallback><div class=\"panel\"><div class=\"panelContent\"><p>Only fallback</p></div></div></ac:adf-fallback></ac:adf-extension>";
    let reversed = storage_to_markdown(fallback_only);
    assert!(
        reversed.markdown.contains("> **INFO:** Only fallback"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("0b75-second"),
        "{}",
        reversed.markdown
    );
    assert_eq!(reversed.markdown.matches("Only fallback").count(), 1);

    let content_only = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">warning</ac:adf-attribute><ac:adf-content><p>Only content</p></ac:adf-content></ac:adf-node></ac:adf-extension>";
    let reversed = storage_to_markdown(content_only);
    assert!(
        reversed.markdown.contains("> **WARNING:** Only content"),
        "{}",
        reversed.markdown
    );

    for (kind, label) in [
        ("note", "NOTE"),
        ("info", "INFO"),
        ("warning", "WARNING"),
        ("success", "TIP"),
        ("tip", "TIP"),
        ("error", "ERROR"),
    ] {
        let storage = format!(
            "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">{kind}</ac:adf-attribute><ac:adf-attribute key=\"local-id\">hidden-{kind}</ac:adf-attribute><ac:adf-content><p>Box {kind}</p></ac:adf-content></ac:adf-node></ac:adf-extension>"
        );
        let reversed = storage_to_markdown(&storage);
        assert!(
            reversed
                .markdown
                .contains(&format!("> **{label}:** Box {kind}")),
            "{kind}: {}",
            reversed.markdown
        );
        assert!(!reversed.markdown.contains(&format!("hidden-{kind}")));
    }

    let unusual = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">custom-box</ac:adf-attribute><ac:adf-content><p>Custom words</p></ac:adf-content></ac:adf-node></ac:adf-extension>";
    let reversed = storage_to_markdown(unusual);
    assert!(
        reversed.markdown.contains("> **CUSTOM-BOX:** Custom words"),
        "{}",
        reversed.markdown
    );
}

#[test]
fn reverse_non_panel_adf_extensions_stay_visible_with_text() {
    let with_fallback = "<ac:adf-extension><ac:adf-node type=\"layout\"><ac:adf-content><p>Content layout</p></ac:adf-content></ac:adf-node><ac:adf-fallback><div><p>Fallback layout</p></div></ac:adf-fallback></ac:adf-extension>";
    let reversed = storage_to_markdown(with_fallback);
    assert!(
        reversed
            .markdown
            .contains("> _[Confluence macro not converted: layout]_"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed.markdown.contains("Fallback layout"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("Content layout"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("<ac:adf"),
        "{}",
        reversed.markdown
    );
    assert_eq!(reversed.unknown_macros, vec!["layout"]);

    let content_only = "<ac:adf-extension><ac:adf-node type=\"layout\"><ac:adf-content><p>Content layout</p></ac:adf-content></ac:adf-node></ac:adf-extension>";
    let reversed = storage_to_markdown(content_only);
    assert!(
        reversed
            .markdown
            .contains("> _[Confluence macro not converted: layout]_"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed.markdown.contains("Content layout"),
        "{}",
        reversed.markdown
    );
    assert_eq!(reversed.unknown_macros, vec!["layout"]);

    let no_node = "<ac:adf-extension><ac:adf-fallback><p>Fallback only</p></ac:adf-fallback></ac:adf-extension>";
    let reversed = storage_to_markdown(no_node);
    assert!(
        reversed
            .markdown
            .contains("> _[Confluence macro not converted: extension]_"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed.markdown.contains("Fallback only"),
        "{}",
        reversed.markdown
    );
    assert_eq!(reversed.unknown_macros, vec!["extension"]);

    let empty_panel_content = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">warning</ac:adf-attribute><ac:adf-content></ac:adf-content></ac:adf-node><ac:adf-fallback><div class=\"panel\"><div class=\"panelContent\"><p>Fallback words</p></div></div></ac:adf-fallback></ac:adf-extension>";
    let reversed = storage_to_markdown(empty_panel_content);
    assert!(
        reversed.markdown.contains("> **WARNING:** Fallback words"),
        "{}",
        reversed.markdown
    );
    assert_eq!(
        reversed.markdown.matches("Fallback words").count(),
        1,
        "{}",
        reversed.markdown
    );
    assert!(reversed.unknown_macros.is_empty());
}

#[test]
fn reverse_nested_adf_nodes_keep_outer_content_and_inner_box() {
    let storage = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">info</ac:adf-attribute><ac:adf-content><p>Outer before</p><ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">note</ac:adf-attribute><ac:adf-content><p>Inner words</p></ac:adf-content></ac:adf-node><ac:adf-fallback><p>Inner fallback</p></ac:adf-fallback></ac:adf-extension><p>Outer after</p></ac:adf-content></ac:adf-node><ac:adf-fallback><p>Outer fallback</p></ac:adf-fallback></ac:adf-extension>";
    let reversed = storage_to_markdown(storage);
    let md = &reversed.markdown;
    assert!(md.contains("Outer before"), "{md}");
    assert!(md.contains("> **NOTE:** Inner words"), "{md}");
    assert!(md.contains("Outer after"), "{md}");
    assert!(!md.contains("Inner fallback"), "{md}");
    assert!(!md.contains("Outer fallback"), "{md}");
    let before = md.find("Outer before").unwrap();
    let inner = md.find("Inner words").unwrap();
    let after = md.find("Outer after").unwrap();
    assert!(before < inner && inner < after, "{md}");
    assert!(
        reversed.unknown_macros.is_empty(),
        "{:?}",
        reversed.unknown_macros
    );
}

#[test]
fn reverse_panel_boxes_quote_every_line_and_publish_back_as_one_box() {
    let storage = "<ac:structured-macro ac:name=\"info\"><ac:rich-text-body><p>First para</p><p>Second para</p></ac:rich-text-body></ac:structured-macro>";
    let reversed = storage_to_markdown(storage);
    let md = &reversed.markdown;
    assert!(
        md.contains("> **INFO:** First para\n>\n> Second para"),
        "{md}"
    );
    for line in md.lines() {
        assert!(line == ">" || line.starts_with("> "), "{line:?} in {md}");
    }
    let published = markdown_to_storage(md, None).unwrap().storage;
    assert_eq!(published.matches("<ac:structured-macro").count(), 1);
    assert!(published.contains("ac:name=\"info\""), "{published}");
    assert!(
        published.contains("<p>First para</p><p>Second para</p>"),
        "{published}"
    );

    let adf = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">info</ac:adf-attribute><ac:adf-content><p>Alpha</p><p>Beta</p></ac:adf-content></ac:adf-node><ac:adf-fallback><p>Ignored fallback</p></ac:adf-fallback></ac:adf-extension>";
    let reversed = storage_to_markdown(adf);
    let md = &reversed.markdown;
    assert!(md.contains("> **INFO:** Alpha\n>\n> Beta"), "{md}");
    let published = markdown_to_storage(md, None).unwrap().storage;
    assert_eq!(published.matches("<ac:structured-macro").count(), 1);
    assert!(published.contains("ac:name=\"info\""), "{published}");
    assert!(published.contains("<p>Alpha</p><p>Beta</p>"), "{published}");

    let note = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">note</ac:adf-attribute><ac:adf-content><p>One</p><p>Two</p></ac:adf-content></ac:adf-node></ac:adf-extension>";
    let reversed = storage_to_markdown(note);
    let md = &reversed.markdown;
    assert!(md.contains("> **NOTE:** One\n>\n> Two"), "{md}");
    let published = markdown_to_storage(md, None).unwrap().storage;
    assert!(!published.contains("ac:name=\"note\""), "{published}");
    let one = published.find("One").expect("One kept");
    let two = published.find("Two").expect("Two kept");
    assert!(one < two, "{published}");
}

#[test]
fn reverse_broken_boxes_keep_text_and_report_unconverted_parts() {
    let broken_adf = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-attribute key=\"panel-type\">info</ac:adf-attribute><ac:adf-attribute key=\"local-id\">broken-id</ac:adf-attribute><ac:adf-content><p>Broken box words</p></ac:adf-content></ac:adf-node>";
    let reversed = storage_to_markdown(broken_adf);
    assert!(
        reversed.markdown.contains("Broken box words"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("<ac:adf"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("broken-id"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed
            .markdown
            .contains("> _[Confluence macro not converted: panel]_"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed.unknown_macros.iter().any(|name| name == "panel"),
        "{:?}",
        reversed.unknown_macros
    );

    let broken_with_fallback = "<ac:adf-extension><ac:adf-node type=\"panel\"><ac:adf-content><p>Content broken</p></ac:adf-content></ac:adf-node><ac:adf-fallback><div><p>Fallback broken</p></div></ac:adf-fallback>";
    let reversed = storage_to_markdown(broken_with_fallback);
    assert!(
        reversed.markdown.contains("Fallback broken"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("Content broken"),
        "{}",
        reversed.markdown
    );
    assert_eq!(reversed.markdown.matches("Fallback broken").count(), 1);
    assert!(
        !reversed.markdown.contains("<ac:adf"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed.unknown_macros.iter().any(|name| name == "panel"),
        "{:?}",
        reversed.unknown_macros
    );

    let broken_macro = "<ac:structured-macro ac:name=\"info\"><ac:rich-text-body><p>Broken macro words</p></ac:rich-text-body>";
    let reversed = storage_to_markdown(broken_macro);
    assert!(
        reversed.markdown.contains("Broken macro words"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("<ac:structured-macro"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed.unknown_macros.iter().any(|name| name == "info"),
        "{:?}",
        reversed.unknown_macros
    );
}

#[test]
fn reverse_keeps_unknown_macro_text_parameters_links_and_tasks() {
    let storage = "<ac:confluence><ac:structured-macro ac:name=\"expand\"><ac:parameter ac:name=\"title\">More</ac:parameter><ac:rich-text-body><p>Expanded words</p></ac:rich-text-body></ac:structured-macro><ac:structured-macro ac:name=\"note\"><ac:plain-text-body><![CDATA[plain body text]]></ac:plain-text-body></ac:structured-macro><ac:structured-macro ac:name=\"status\"><ac:parameter ac:name=\"title\">DONE</ac:parameter></ac:structured-macro><ac:structured-macro ac:name=\"jira\"><ac:parameter ac:name=\"key\">ASMA-1</ac:parameter></ac:structured-macro><ac:link><ri:page ri:content-title=\"Target Page\"/></ac:link><ac:link><ri:attachment ri:filename=\"file.pdf\"/></ac:link><ac:task-list><ac:task><ac:task-id>1</ac:task-id><ac:task-status>complete</ac:task-status><ac:task-body>Done item</ac:task-body></ac:task><ac:task><ac:task-id>2</ac:task-id><ac:task-status>incomplete</ac:task-status><ac:task-body>Open item</ac:task-body></ac:task></ac:task-list><ac:foo></ac:foo></ac:confluence>";
    let reversed = storage_to_markdown(storage);
    let md = &reversed.markdown;
    assert!(md.contains("expand"), "{md}");
    assert!(md.contains("Expanded words"), "{md}");
    assert!(md.contains("plain body text"), "{md}");
    assert!(md.contains("status: DONE"), "{md}");
    assert!(md.contains("jira: ASMA-1"), "{md}");
    assert!(md.contains("Target Page"), "{md}");
    assert!(md.contains("file.pdf"), "{md}");
    assert!(md.contains("- [x] Done item"), "{md}");
    assert!(md.contains("- [ ] Open item"), "{md}");
    assert!(md.contains("ac:foo"), "{md}");
    for name in ["expand", "note", "status", "jira", "ac:foo"] {
        assert!(
            reversed.unknown_macros.iter().any(|seen| seen == name),
            "{:?}",
            reversed.unknown_macros
        );
    }
}

#[test]
fn code_macro_uses_named_language_and_ignores_macro_end_inside_cdata() {
    let storage = "<ac:structured-macro ac:name=\"code\"><ac:parameter ac:name=\"title\">Title</ac:parameter><ac:parameter ac:name=\"breakoutMode\">wide</ac:parameter><ac:parameter ac:name=\"language\">rust</ac:parameter><ac:plain-text-body><![CDATA[let x = \"&amp;\";\n</ac:structured-macro> still code]]></ac:plain-text-body></ac:structured-macro><p>After</p>";
    let reversed = storage_to_markdown(storage);
    assert!(
        reversed.markdown.contains("```rust"),
        "{}",
        reversed.markdown
    );
    assert!(
        !reversed.markdown.contains("```title"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed.markdown.contains("let x = \"&amp;\";"),
        "{}",
        reversed.markdown
    );
    assert!(
        reversed
            .markdown
            .contains("</ac:structured-macro> still code"),
        "{}",
        reversed.markdown
    );
    assert!(reversed.markdown.contains("After"), "{}", reversed.markdown);
    assert!(
        reversed.unknown_macros.is_empty(),
        "{:?}",
        reversed.unknown_macros
    );
}

#[test]
fn tables_keep_whichever_cell_kind_comes_first() {
    let table = storage_to_markdown(
        "<table><tr><th>A</th><td>B</td></tr><tr><td>1</td><th>2</th></tr></table>",
    );
    assert!(table.markdown.contains("| A | B |"), "{}", table.markdown);
    assert!(table.markdown.contains("| 1 | 2 |"), "{}", table.markdown);
}

#[test]
fn raw_html_empties_are_closed_and_lone_ampersand_escaped() {
    let storage =
        converted("Before\n\n<div>a & b<br><img src=\"https://example.invalid/x.png\"></div>\n");
    assert!(storage.contains("a &amp; b"), "{storage}");
    assert!(storage.contains("<br />"), "{storage}");
    assert!(
        storage.contains("<img src=\"https://example.invalid/x.png\" />"),
        "{storage}"
    );
}

#[test]
fn multi_paragraph_info_panel_stays_a_macro() {
    let storage = converted("> **INFO:** One\n>\n> Two\n");
    assert!(storage.contains("ac:name=\"info\""), "{storage}");
    assert!(storage.contains("<p>One</p><p>Two</p>"), "{storage}");
}

#[test]
fn round_trip_keeps_nested_lists_numbers_table_breaks_and_rules() {
    let markdown = "# Formatting\n\n- one\n  - one a\n  - one b\n- two\n\n1. first\n2. second\n   1. sub first\n   2. sub second\n\n| A | B |\n|---|---|\n| x<br>y | z |\n\n---\n\nAfter rule\n";
    let first = markdown_to_storage(markdown, None).unwrap().storage;
    assert!(
        first.contains("<ul><li>one<ul><li>one a</li><li>one b</li></ul></li><li>two</li></ul>")
    );
    assert!(first.contains(
        "<ol><li>first</li><li>second<ol><li>sub first</li><li>sub second</li></ol></li></ol>"
    ));
    assert!(first.contains("<td>x<br />y</td>"));
    assert!(first.contains("<hr />"));
    let reversed = storage_to_markdown(&first);
    let second_markdown = &reversed.markdown;
    assert!(
        second_markdown.contains("- one\n  - one a\n  - one b\n- two"),
        "{second_markdown}"
    );
    assert!(
        second_markdown.contains("1. first\n2. second\n   1. sub first\n   2. sub second"),
        "{second_markdown}"
    );
    assert!(
        second_markdown.contains("| x<br>y | z |"),
        "{second_markdown}"
    );
    assert!(
        second_markdown.lines().any(|line| line == "---"),
        "{second_markdown}"
    );
    let second = markdown_to_storage(second_markdown, None).unwrap().storage;
    assert_eq!(second, first);
}

#[test]
fn images_inside_a_checkout_may_use_relative_parent_folders() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".git")).unwrap();
    std::fs::create_dir_all(root.path().join("docs/sub")).unwrap();
    std::fs::create_dir_all(root.path().join("assets")).unwrap();
    std::fs::write(root.path().join("assets/My Pic.png"), "png").unwrap();
    std::fs::write(root.path().join("note.txt"), "text").unwrap();
    let docs = root.path().join("docs");
    let result = markdown_to_storage(
        "![Pic](../assets/My%20Pic.png)\n\n![Bad](../note.txt)\n",
        Some(&docs),
    );
    let error = result.unwrap_err();
    assert!(error.message.contains("note.txt"), "{}", error.message);
    let ok = markdown_to_storage("![Pic](../assets/My%20Pic.png)\n", Some(&docs)).unwrap();
    assert!(
        ok.storage.contains("ri:filename=\"My Pic.png\""),
        "{}",
        ok.storage
    );
    let no_panic = markdown_to_storage("![Odd](bad%aé.png)", Some(&docs));
    assert!(no_panic.is_ok());
}

#[tokio::test]
async fn pagination_next_must_stay_on_the_site_and_below_the_base_path() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "results": [],
            "_links": {"next": "/api/v2/spaces?cursor=1"}
        })))
        .mount(&server)
        .await;
    let client = ConfluenceClient::with_credentials(
        format!("{}/wiki", server.uri()),
        "user@example.invalid",
        "token",
        JiraReadLimits::default(),
    )
    .unwrap();
    let error = client.spaces(10).await.unwrap_err();
    assert_eq!(error.failure, JiraReadFailure::Configuration);
    assert!(error.detail().contains("base path"), "{}", error.detail());

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/wiki/api/v2/spaces"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "results": [],
            "_links": {"next": "https://other.invalid/wiki/api/v2/spaces?cursor=1"}
        })))
        .mount(&server)
        .await;
    let client = ConfluenceClient::with_credentials(
        format!("{}/wiki", server.uri()),
        "user@example.invalid",
        "token",
        JiraReadLimits::default(),
    )
    .unwrap();
    let error = client.spaces(10).await.unwrap_err();
    assert_eq!(error.failure, JiraReadFailure::Configuration);
    assert!(
        error.detail().contains("configured site"),
        "{}",
        error.detail()
    );
}
