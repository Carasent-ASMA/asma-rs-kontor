//! Closed Markdown -> ADF conversion: exact shapes, refusals and word order.

use kontor_jira::markdown::{canonical_adf_hash, markdown_to_adf};
use serde_json::{Value, json};

fn types(doc: &Value) -> Vec<&str> {
    doc["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["type"].as_str().unwrap())
        .collect()
}

fn text_nodes(doc: &Value) -> Vec<String> {
    fn visit(value: &Value, out: &mut Vec<String>) {
        if let Some(object) = value.as_object() {
            if object.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = object.get("text").and_then(Value::as_str)
            {
                out.push(text.to_owned());
            }
            if let Some(content) = object.get("content").and_then(Value::as_array) {
                for child in content {
                    visit(child, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    visit(doc, &mut out);
    out
}

const GOLDEN: &str = "# H1 title

## H2 title

### H3 title

#### H4 title

##### H5 title

###### H6 title

A paragraph with **strong**, *em*, **strong _nested em_** and `inline code`
and a [link](https://example.com/x?y=1) and escaped \\*punctuation\\*.

- bullet one
    - nested bullet
- bullet two

1. ordered one
    - nested under ordered
2. ordered two

| Header A | Header B |
| --- | --- |
| cell 1 | cell 2 |

```python
print(\"hello\")
```

> a quote with **bold**

---

last paragraph
";

#[test]
fn golden_fixture_has_every_whitelisted_node_in_order() {
    let doc = markdown_to_adf(GOLDEN).unwrap();
    assert_eq!(doc["type"], "doc");
    assert_eq!(doc["version"], 1);
    assert_eq!(
        types(&doc),
        vec![
            "heading",
            "heading",
            "heading",
            "heading",
            "heading",
            "heading",
            "paragraph",
            "bulletList",
            "orderedList",
            "table",
            "codeBlock",
            "blockquote",
            "rule",
            "paragraph",
        ]
    );
    let levels: Vec<u64> = doc["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["type"] == "heading")
        .map(|node| node["attrs"]["level"].as_u64().unwrap())
        .collect();
    assert_eq!(levels, vec![1, 2, 3, 4, 5, 6]);
    let text = text_nodes(&doc);
    assert!(
        text.iter()
            .any(|value| value.contains("escaped *punctuation*"))
    );
    assert!(text.contains(&"inline code".to_owned()));
    let paragraph = &doc["content"][6]["content"];
    assert_eq!(
        paragraph[0],
        json!({"type": "text", "text": "A paragraph with "})
    );
    assert_eq!(
        paragraph[1],
        json!({"type": "text", "text": "strong", "marks": [{"type": "strong"}]})
    );
    assert_eq!(
        paragraph[5],
        json!({"type": "text", "text": "strong ", "marks": [{"type": "strong"}]})
    );
    assert_eq!(
        paragraph[6]["marks"],
        json!([{"type": "strong"}, {"type": "em"}])
    );
    let code = &doc["content"][10];
    assert_eq!(code["attrs"], json!({"language": "python"}));
    assert_eq!(code["content"][0]["text"], "print(\"hello\")");
    assert_eq!(
        doc["content"][9]["content"][0]["content"][0]["type"],
        "tableHeader"
    );
    assert_eq!(
        doc["content"][9]["content"][1]["content"][0]["type"],
        "tableCell"
    );
}

#[test]
fn nested_sibling_lists_and_ordered_start_match_the_expected_shape() {
    let doc =
        markdown_to_adf("- a\n    - b\n        1. c\n            cont\n        - d\n").unwrap();
    let outer = &doc["content"][0];
    assert_eq!(outer["type"], "bulletList");
    let inner = &outer["content"][0]["content"][1];
    assert_eq!(inner["type"], "bulletList");
    let middle = &inner["content"][0]["content"][1];
    assert_eq!(middle["type"], "orderedList");
    assert_eq!(
        middle["content"][0]["content"][0]["content"][0]["text"],
        "c\ncont"
    );
    let sibling = &inner["content"][0]["content"][2];
    assert_eq!(sibling["type"], "bulletList");
    assert_eq!(
        sibling["content"][0]["content"][0]["content"][0]["text"],
        "d"
    );

    let three = markdown_to_adf("3. x\n4. y\n").unwrap();
    assert_eq!(three["content"][0]["attrs"], json!({"order": 3}));
    let one = markdown_to_adf("1. x\n").unwrap();
    assert!(one["content"][0].get("attrs").is_none());
    let zero = markdown_to_adf("0. z\n1. o\n").unwrap();
    assert_eq!(zero["content"][0]["attrs"], json!({"order": 0}));
}

#[test]
fn code_language_trailing_newline_and_empty_blocks_match() {
    let doc = markdown_to_adf("```text\nx\n```").unwrap();
    assert_eq!(doc["content"][0]["content"][0]["text"], "x");
    let empty = markdown_to_adf("```\n```").unwrap();
    assert!(empty["content"][0].get("content").is_none());
    let zwnj = markdown_to_adf("```\n\u{200c}\n```").unwrap();
    assert!(zwnj["content"][0].get("content").is_none());
    let indented = markdown_to_adf("    code\n").unwrap();
    assert_eq!(indented["content"][0]["type"], "codeBlock");
    assert_eq!(indented["content"][0]["content"][0]["text"], "code");
}

#[test]
fn soft_breaks_are_newlines_and_canonical_hash_is_key_order_independent() {
    let doc = markdown_to_adf("Text\n**bold** start\n").unwrap();
    assert_eq!(
        text_nodes(&doc),
        vec!["Text\n".to_owned(), "bold".to_owned(), " start".to_owned()]
    );
    let first = json!({"type": "doc", "content": [{"type": "paragraph"}]});
    let second = json!({"content": [{"type": "paragraph"}], "type": "doc"});
    assert_eq!(canonical_adf_hash(&first), canonical_adf_hash(&second));
    assert_eq!(canonical_adf_hash(&Value::Null).len(), 64);
    assert_ne!(
        canonical_adf_hash(&Value::Null),
        canonical_adf_hash(&json!({"type": "doc"}))
    );
}

#[test]
fn refusals_name_the_line_and_the_unsupported_construct() {
    let cases = [
        ("ok\n\n![img](x.png)\n", 3, "images"),
        ("ok\n<div>raw</div>\n", 2, "raw HTML"),
        ("ok\n\n~~gone~~\n", 3, "strikethrough"),
        ("- [ ] task\n", 1, "task list"),
        ("ok\nline  \nbreak\n", 2, "hard line break"),
        (
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n",
            1,
            "aligned tables",
        ),
        ("ok\n\n# <b>x</b>\n", 3, "raw HTML"),
    ];
    for (source, line, needle) in cases {
        let error = markdown_to_adf(source).unwrap_err();
        assert_eq!(error.line, line, "{source:?}: {error}");
        assert!(error.message.contains(needle), "{source:?}: {error}");
        assert!(error.to_string().starts_with(&format!("line {line}: ")));
    }
    let error = markdown_to_adf("ok\n\n**see `x.py`**\n").unwrap_err();
    assert_eq!(error.line, 3);
    assert!(error.message.contains("`x.py`"));
    assert!(
        error
            .message
            .contains("inline code combined with bold or italic")
    );
}

#[test]
fn link_plus_code_keeps_marks_and_code_alone_is_allowed() {
    let doc = markdown_to_adf("[`x.py`](https://example.test)").unwrap();
    assert_eq!(
        doc["content"][0]["content"][0],
        json!({
            "type": "text",
            "text": "x.py",
            "marks": [
                {"type": "link", "attrs": {"href": "https://example.test"}},
                {"type": "code"}
            ]
        })
    );
    let bubble = markdown_to_adf("**bold** `code`\n").unwrap();
    assert_eq!(
        text_nodes(&bubble),
        vec!["bold".to_owned(), " ".to_owned(), "code".to_owned()]
    );
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn pick<'a>(&mut self, options: &[&'a str]) -> &'a str {
        let index = (self.next() as usize) % options.len();
        options[index]
    }
    fn word(&mut self) -> &'static str {
        self.pick(&["alpha", "beta", "gamma", "delta", "omega", "zeta"])
    }
}

fn words_of(doc: &Value) -> Vec<String> {
    text_nodes(doc)
        .iter()
        .flat_map(|text| {
            text.split(|character: char| !character.is_ascii_alphanumeric())
                .filter(|word| !word.is_empty())
                .map(str::to_owned)
        })
        .collect()
}

#[test]
fn property_two_thousand_random_accepted_texts_keep_every_word_in_order() {
    let mut random = Random(0x9791_2c4d_5e6f_7788);
    for case in 0..2000 {
        let blocks = 1 + (random.next() as usize) % 4;
        let mut source = String::new();
        let mut expected = Vec::new();
        for block in 0..blocks {
            if block > 0 {
                source.push_str("\n\n");
            }
            match random.next() % 8 {
                0 => {
                    let word = random.word();
                    source.push_str(&format!("### {word}\n"));
                    expected.push(word.to_owned());
                }
                1 => {
                    let count = 1 + (random.next() as usize) % 3;
                    for index in 0..count {
                        if index > 0 {
                            source.push(' ');
                        }
                        let word = random.word();
                        expected.push(word.to_owned());
                        match random.next() % 5 {
                            0 => source.push_str(&format!("**{word}**")),
                            1 => source.push_str(&format!("_{word}_")),
                            2 => source.push_str(&format!("`{word}`")),
                            3 => source.push_str(&format!("[{word}](https://example.test/{word})")),
                            _ => source.push_str(word),
                        }
                    }
                    source.push('\n');
                }
                2 => {
                    let count = 1 + (random.next() as usize) % 3;
                    for _ in 0..count {
                        let word = random.word();
                        expected.push(word.to_owned());
                        source.push_str(&format!("- {word}\n"));
                    }
                }
                3 => {
                    let start = 1 + (random.next() as usize) % 3;
                    let count = 1 + (random.next() as usize) % 3;
                    for index in 0..count {
                        let word = random.word();
                        expected.push(word.to_owned());
                        source.push_str(&format!("{}. {word}\n", start + index));
                    }
                }
                4 => {
                    let first = random.word();
                    let second = random.word();
                    expected.push(first.to_owned());
                    expected.push(second.to_owned());
                    source.push_str(&format!("```text\n{first} {second}\n```\n"));
                }
                5 => {
                    let cells = [random.word(), random.word(), random.word(), random.word()];
                    expected.extend(cells.iter().map(|word| (*word).to_owned()));
                    source.push_str(&format!(
                        "| {} | {} |\n| --- | --- |\n| {} | {} |\n",
                        cells[0], cells[1], cells[2], cells[3]
                    ));
                }
                6 => {
                    let word = random.word();
                    expected.push(word.to_owned());
                    source.push_str(&format!("> {word}\n"));
                }
                _ => {
                    let word = random.word();
                    expected.push(word.to_owned());
                    source.push_str(&format!("{word}\n\n---\n"));
                }
            }
        }
        let doc = markdown_to_adf(&source)
            .unwrap_or_else(|error| panic!("case {case} refused: {error}\n{source}"));
        let got = words_of(&doc);
        assert_eq!(got, expected, "case {case}\n{source}");
    }
}

#[test]
fn canonical_adf_and_hash_match_the_published_python_serialization() {
    let doc = json!({
        "type": "doc",
        "version": 1,
        "content": [{
            "type": "paragraph",
            "content": [{"type": "text", "text": "A"}]
        }]
    });
    assert_eq!(
        kontor_jira::markdown::canonical_adf(&doc),
        r#"{"content":[{"content":[{"text":"A","type":"text"}],"type":"paragraph"}],"type":"doc","version":1}"#
    );
    assert_eq!(
        canonical_adf_hash(&doc),
        "314331f649569f1b71b5d5400590c5c94c62558506ee5c100b05de83bf6b6eca"
    );
}

#[test]
fn email_autolinks_are_mailto_and_empty_items_keep_an_empty_paragraph() {
    let doc = markdown_to_adf("<user@example.test>\n").unwrap();
    assert_eq!(
        doc["content"][0]["content"][0]["marks"],
        json!([{
            "type": "link",
            "attrs": {"href": "mailto:user@example.test"}
        }])
    );
    let explicit = markdown_to_adf("[mail](user@example.test)\n").unwrap();
    assert_eq!(
        explicit["content"][0]["content"][0]["marks"][0]["attrs"]["href"],
        "user@example.test"
    );
    let empty_item = markdown_to_adf("-\n- b\n").unwrap();
    assert_eq!(
        empty_item["content"][0]["content"][0]["content"],
        json!([{"type": "paragraph", "content": []}])
    );
}

#[test]
fn table_rows_with_extra_cells_are_refused_instead_of_dropped() {
    for source in [
        "| A | B |\n| --- | --- |\n| 1 | 2 | lost |\n",
        "| A | B |\n| --- | --- |\n| 1 | 2 |  |\n",
        "> | A | B |\n> | --- | --- |\n> | 1 | 2 | lost |\n",
    ] {
        let error = markdown_to_adf(source).unwrap_err();
        assert_eq!(error.line, 3, "{source:?}: {error}");
        assert!(error.message.contains("more cells"), "{source:?}: {error}");
    }
    let ok = markdown_to_adf("| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 |\n").unwrap();
    assert_eq!(
        ok["content"][0]["content"][1]["content"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        ok["content"][0]["content"][2]["content"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let escaped = markdown_to_adf("| A | B |\n| --- | --- |\n| x\\|y | 2 |\n").unwrap();
    assert_eq!(
        escaped["content"][0]["content"][1]["content"][0]["content"][0]["content"][0]["text"],
        "x|y"
    );
}

#[test]
fn canonical_adf_matches_python_for_non_ascii_and_control_characters() {
    let doc = json!({
        "type": "doc",
        "version": 1,
        "content": [{"type": "text", "text": "Blåbær \u{0001} \u{2028} 😀"}]
    });
    assert_eq!(
        kontor_jira::markdown::canonical_adf(&doc),
        "{\"content\":[{\"text\":\"Blåbær \\u0001 \u{2028} 😀\",\"type\":\"text\"}],\"type\":\"doc\",\"version\":1}"
    );
    assert_eq!(
        canonical_adf_hash(&doc),
        "7a2eef91422dcf7de23e19199faab5518bfd7805f73e8a290f4fd4dc50814eba"
    );
}
