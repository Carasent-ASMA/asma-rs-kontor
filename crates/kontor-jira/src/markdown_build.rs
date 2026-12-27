//! Event-stack builders for the closed Markdown to ADF converter.

use pulldown_cmark::{Alignment, CodeBlockKind, HeadingLevel, LinkType, Tag, TagEnd};
use serde_json::{Map, Value, json};

use crate::markdown::{MarkdownError, Open};

pub(crate) fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

pub(crate) fn line_of(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|&start| start <= offset).max(1)
}

pub(crate) fn start(
    stack: &mut Vec<Open>,
    marks: &mut Vec<Value>,
    tag: Tag<'_>,
    line: usize,
) -> Result<(), MarkdownError> {
    match tag {
        Tag::Paragraph => stack.push(Open::Paragraph {
            content: Vec::new(),
        }),
        Tag::Heading { level, .. } => stack.push(Open::Heading {
            level: heading_level(level),
            content: Vec::new(),
        }),
        Tag::BlockQuote(_) => stack.push(Open::BlockQuote {
            content: Vec::new(),
        }),
        Tag::CodeBlock(kind) => {
            let language = match kind {
                CodeBlockKind::Fenced(info) => fence_language(&info, line)?,
                CodeBlockKind::Indented => None,
            };
            stack.push(Open::CodeBlock {
                language,
                text: String::new(),
            });
        }
        Tag::List(order) => {
            let (node_type, order) = match order {
                Some(value) => ("orderedList", (value != 1).then_some(value)),
                None => ("bulletList", None),
            };
            stack.push(Open::List {
                node_type,
                order,
                items: Vec::new(),
            });
        }
        Tag::Item => stack.push(Open::Item {
            blocks: Vec::new(),
            inline: Vec::new(),
        }),
        Tag::Table(alignments) => {
            if alignments
                .iter()
                .any(|alignment| *alignment != Alignment::None)
            {
                return Err(MarkdownError::new(
                    line,
                    "aligned tables are not supported by ADF; remove the alignment markers",
                ));
            }
            stack.push(Open::Table {
                rows: Vec::new(),
                row: None,
                cell: None,
                in_head: false,
            });
        }
        Tag::TableHead => {
            let Some(Open::Table { row, in_head, .. }) = stack.last_mut() else {
                return Err(MarkdownError::new(line, "unexpected table header"));
            };
            *in_head = true;
            *row = Some(Vec::new());
        }
        Tag::TableRow => {
            let Some(Open::Table { row, .. }) = stack.last_mut() else {
                return Err(MarkdownError::new(line, "unexpected table row"));
            };
            *row = Some(Vec::new());
        }
        Tag::TableCell => {
            let Some(Open::Table { cell, .. }) = stack.last_mut() else {
                return Err(MarkdownError::new(line, "unexpected table cell"));
            };
            *cell = Some(Vec::new());
        }
        Tag::Emphasis => marks.push(json!({"type": "em"})),
        Tag::Strong => marks.push(json!({"type": "strong"})),
        Tag::Link {
            link_type,
            dest_url,
            title,
            ..
        } => {
            if dest_url.is_empty() {
                return Err(MarkdownError::new(
                    line,
                    "Markdown link without a usable href",
                ));
            }
            if !title.is_empty() {
                return Err(MarkdownError::new(
                    line,
                    "attribute 'title' on <a> is not supported by ADF",
                ));
            }
            let href = if link_type == LinkType::Email && !dest_url.starts_with("mailto:") {
                format!("mailto:{dest_url}")
            } else {
                dest_url.to_string()
            };
            marks.push(json!({"type": "link", "attrs": {"href": href}}));
        }
        Tag::Image { .. } => {
            return Err(MarkdownError::new(line, "images are not supported by ADF"));
        }
        Tag::Strikethrough => {
            return Err(MarkdownError::new(
                line,
                "strikethrough (~~) is not supported by ADF",
            ));
        }
        Tag::HtmlBlock => {
            return Err(MarkdownError::new(
                line,
                "raw HTML is not supported by the Jira converter",
            ));
        }
        Tag::FootnoteDefinition(_) => {
            return Err(MarkdownError::new(
                line,
                "footnotes are not supported by ADF",
            ));
        }
        Tag::Superscript
        | Tag::Subscript
        | Tag::DefinitionList
        | Tag::DefinitionListTitle
        | Tag::DefinitionListDefinition
        | Tag::MetadataBlock(_) => {
            return Err(MarkdownError::new(line, "unsupported Markdown construct"));
        }
    }
    Ok(())
}

pub(crate) fn end(
    stack: &mut Vec<Open>,
    marks: &mut Vec<Value>,
    tag: TagEnd,
    line: usize,
) -> Result<(), MarkdownError> {
    match tag {
        TagEnd::Paragraph => {
            let Some(Open::Paragraph { content }) = stack.pop() else {
                return Err(MarkdownError::new(line, "unexpected paragraph end"));
            };
            push_block(
                stack,
                json!({"type": "paragraph", "content": content}),
                line,
            )?;
        }
        TagEnd::Heading(_) => {
            let Some(Open::Heading { level, content }) = stack.pop() else {
                return Err(MarkdownError::new(line, "unexpected heading end"));
            };
            push_block(
                stack,
                json!({"type": "heading", "attrs": {"level": level}, "content": content}),
                line,
            )?;
        }
        TagEnd::BlockQuote(_) => {
            let Some(Open::BlockQuote { content }) = stack.pop() else {
                return Err(MarkdownError::new(line, "unexpected quote end"));
            };
            push_block(
                stack,
                json!({"type": "blockquote", "content": content}),
                line,
            )?;
        }
        TagEnd::CodeBlock => {
            let Some(Open::CodeBlock { language, text }) = stack.pop() else {
                return Err(MarkdownError::new(line, "unexpected code block end"));
            };
            let text = text.strip_suffix('\n').unwrap_or(&text);
            let mut node = Map::new();
            node.insert("type".to_owned(), json!("codeBlock"));
            if !text.is_empty() && text != "\u{200c}" {
                node.insert(
                    "content".to_owned(),
                    json!([{"type": "text", "text": text}]),
                );
            }
            if let Some(language) = language {
                node.insert("attrs".to_owned(), json!({"language": language}));
            }
            push_block(stack, Value::Object(node), line)?;
        }
        TagEnd::List(_) => {
            let Some(Open::List {
                node_type,
                order,
                items,
            }) = stack.pop()
            else {
                return Err(MarkdownError::new(line, "unexpected list end"));
            };
            let mut node = Map::new();
            node.insert("type".to_owned(), json!(node_type));
            if let Some(order) = order {
                node.insert("attrs".to_owned(), json!({"order": order}));
            }
            node.insert("content".to_owned(), Value::Array(items));
            push_block(stack, Value::Object(node), line)?;
        }
        TagEnd::Item => {
            let Some(Open::Item { mut blocks, inline }) = stack.pop() else {
                return Err(MarkdownError::new(line, "unexpected list item end"));
            };
            if !inline.is_empty() || blocks.is_empty() {
                blocks.push(json!({"type": "paragraph", "content": inline}));
            }
            let Some(Open::List { items, .. }) = stack.last_mut() else {
                return Err(MarkdownError::new(line, "list item outside a list"));
            };
            items.push(json!({"type": "listItem", "content": blocks}));
        }
        TagEnd::Table => {
            let Some(Open::Table { rows, .. }) = stack.pop() else {
                return Err(MarkdownError::new(line, "unexpected table end"));
            };
            push_block(stack, json!({"type": "table", "content": rows}), line)?;
        }
        TagEnd::TableHead | TagEnd::TableRow => {
            let Some(Open::Table {
                rows, row, in_head, ..
            }) = stack.last_mut()
            else {
                return Err(MarkdownError::new(line, "unexpected table row end"));
            };
            if let Some(cells) = row.take() {
                rows.push(json!({"type": "tableRow", "content": cells}));
            }
            if matches!(tag, TagEnd::TableHead) {
                *in_head = false;
            }
        }
        TagEnd::TableCell => {
            let Some(Open::Table {
                row, cell, in_head, ..
            }) = stack.last_mut()
            else {
                return Err(MarkdownError::new(line, "unexpected table cell end"));
            };
            let content = cell.take().unwrap_or_default();
            let node_type = if *in_head { "tableHeader" } else { "tableCell" };
            let cell = json!({
                "type": node_type,
                "content": [{"type": "paragraph", "content": content}]
            });
            let Some(row) = row.as_mut() else {
                return Err(MarkdownError::new(line, "table cell outside a row"));
            };
            row.push(cell);
        }
        TagEnd::Emphasis => pop_mark(marks, "em", line)?,
        TagEnd::Strong => pop_mark(marks, "strong", line)?,
        TagEnd::Link => pop_mark(marks, "link", line)?,
        TagEnd::Image => {
            return Err(MarkdownError::new(line, "images are not supported by ADF"));
        }
        TagEnd::Strikethrough => {
            return Err(MarkdownError::new(
                line,
                "strikethrough (~~) is not supported by ADF",
            ));
        }
        TagEnd::HtmlBlock => {
            return Err(MarkdownError::new(
                line,
                "raw HTML is not supported by the Jira converter",
            ));
        }
        other => {
            return Err(MarkdownError::new(
                line,
                format!("unsupported Markdown end event {other:?}"),
            ));
        }
    }
    Ok(())
}

pub(crate) fn pop_mark(
    marks: &mut Vec<Value>,
    expected: &str,
    line: usize,
) -> Result<(), MarkdownError> {
    let Some(mark) = marks.last() else {
        return Err(MarkdownError::new(line, "unexpected inline end"));
    };
    if mark.get("type").and_then(Value::as_str) != Some(expected) {
        return Err(MarkdownError::new(line, "mismatched inline end"));
    }
    marks.pop();
    Ok(())
}

pub(crate) fn fence_language(info: &str, line: usize) -> Result<Option<String>, MarkdownError> {
    let info = info.trim();
    if info.is_empty() {
        return Ok(None);
    }
    let language = if info.starts_with('{') && info.ends_with('}') {
        let inner = &info[1..info.len() - 1];
        let mut classes = Vec::new();
        for token in inner.split_whitespace() {
            if let Some(class) = token.strip_prefix('.') {
                classes.push(class);
            } else if token.starts_with('#') {
                return Err(MarkdownError::new(
                    line,
                    "attribute 'id' on <pre> is not supported by ADF",
                ));
            }
        }
        if classes.len() > 1 {
            return Err(MarkdownError::new(
                line,
                "attribute 'class' on <pre> is not supported by ADF",
            ));
        }
        classes.first().copied()
    } else {
        let mut tokens = info.split_whitespace();
        let first = tokens.next().unwrap_or_default();
        for extra in tokens {
            if !extra.starts_with("hl_lines=") && !extra.starts_with("hl_lines =") {
                return Err(MarkdownError::new(
                    line,
                    "code block info string is not a single language name",
                ));
            }
        }
        Some(first.strip_prefix('.').unwrap_or(first))
    };
    if let Some(language) = language {
        if language.is_empty()
            || !language
                .chars()
                .all(|character| character.is_alphanumeric() || "#.+-_".contains(character))
        {
            return Err(MarkdownError::new(
                line,
                "code block info string is not a single language name",
            ));
        }
        Ok(Some(language.to_owned()))
    } else {
        Ok(None)
    }
}

pub(crate) fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

pub(crate) fn current_inline_mut(stack: &mut [Open]) -> Option<&mut Vec<Value>> {
    match stack.last_mut()? {
        Open::Paragraph { content } | Open::Heading { content, .. } => Some(content),
        Open::Item { inline, .. } => Some(inline),
        Open::Table {
            cell: Some(cell), ..
        } => Some(cell),
        _ => None,
    }
}

pub(crate) fn append_text(
    stack: &mut [Open],
    text: &str,
    marks: &[Value],
    line: usize,
) -> Result<(), MarkdownError> {
    if let Some(Open::CodeBlock { text: buffer, .. }) = stack.last_mut() {
        buffer.push_str(text);
        return Ok(());
    }
    let Some(content) = current_inline_mut(stack) else {
        return Err(MarkdownError::new(line, "unexpected text outside a block"));
    };
    if text.is_empty() {
        return Ok(());
    }
    let marks_option = (!marks.is_empty()).then(|| Value::Array(marks.to_vec()));
    if let Some(last) = content.last_mut()
        && last.get("type").and_then(Value::as_str) == Some("text")
        && last.get("marks") == marks_option.as_ref()
    {
        let existing = last
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        last["text"] = json!(format!("{existing}{text}"));
        return Ok(());
    }
    let mut node = Map::new();
    node.insert("type".to_owned(), json!("text"));
    node.insert("text".to_owned(), json!(text));
    if let Some(marks) = marks_option {
        node.insert("marks".to_owned(), marks);
    }
    content.push(Value::Object(node));
    Ok(())
}

pub(crate) fn push_block(
    stack: &mut [Open],
    block: Value,
    line: usize,
) -> Result<(), MarkdownError> {
    match stack.last_mut() {
        Some(Open::Doc { content } | Open::BlockQuote { content }) => content.push(block),
        Some(Open::Item { blocks, inline }) => {
            if !inline.is_empty() {
                blocks.push(json!({"type": "paragraph", "content": std::mem::take(inline)}));
            }
            blocks.push(block);
        }
        _ => {
            return Err(MarkdownError::new(
                line,
                "a block appeared outside a container",
            ));
        }
    }
    Ok(())
}
