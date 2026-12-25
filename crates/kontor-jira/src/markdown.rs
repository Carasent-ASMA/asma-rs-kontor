//! Closed Markdown to Jira ADF conversion with line-named refusals.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};

use crate::markdown_build::{append_text, end, line_of, line_starts, push_block, start};

pub use crate::adf::{canonical_adf, canonical_adf_hash};

/// A Markdown construct that Jira ADF cannot carry, with its 1-based line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownError {
    /// The 1-based line of the unsupported construct.
    pub line: usize,
    /// What is unsupported.
    pub message: String,
}

impl MarkdownError {
    pub(crate) fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for MarkdownError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for MarkdownError {}

/// Convert Markdown into one ADF document, refusing anything outside the
/// closed node set.
///
/// # Errors
/// Returns [`MarkdownError`] naming the line and the unsupported construct.
pub fn markdown_to_adf(text: &str) -> Result<Value, MarkdownError> {
    let lines = line_starts(text);
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut stack: Vec<Open> = vec![Open::Doc {
        content: Vec::new(),
    }];
    let mut marks: Vec<Value> = Vec::new();
    let mut in_head = false;
    let mut row = None;
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        let line = line_of(&lines, range.start);
        match event {
            Event::Start(tag) => {
                match &tag {
                    Tag::TableHead => in_head = true,
                    Tag::TableRow => row = Some((line, range.start, range.start)),
                    Tag::TableCell => {
                        if let Some((_, _, last_end)) = row.as_mut() {
                            *last_end = range.end;
                        }
                    }
                    _ => {}
                }
                start(&mut stack, &mut marks, tag, line)?;
            }
            Event::End(tag) => {
                if matches!(tag, TagEnd::TableHead) {
                    in_head = false;
                    row = None;
                } else if matches!(tag, TagEnd::TableRow) {
                    if !in_head && let Some((row_line, row_start, last_end)) = row {
                        reject_extra_table_cells(text, row_line, row_start, last_end)?;
                    }
                    row = None;
                }
                end(&mut stack, &mut marks, tag, line)?;
            }
            Event::Text(value) => append_text(&mut stack, &value, &marks, line)?,
            Event::Code(value) => {
                if marks.iter().any(|mark| {
                    matches!(
                        mark.get("type").and_then(Value::as_str),
                        Some("strong" | "em")
                    )
                }) {
                    return Err(MarkdownError::new(
                        line,
                        format!(
                            "inline code combined with bold or italic is not supported by Jira: \
                             `{value}`; keep the code span separate from the emphasis"
                        ),
                    ));
                }
                let mut code_marks = marks.clone();
                code_marks.push(json!({"type": "code"}));
                append_text(&mut stack, &value, &code_marks, line)?;
            }
            Event::SoftBreak => append_text(&mut stack, "\n", &marks, line)?,
            Event::HardBreak => {
                return Err(MarkdownError::new(
                    line,
                    "hard line breaks are not supported by ADF",
                ));
            }
            Event::Rule => push_block(&mut stack, json!({"type": "rule"}), line)?,
            Event::Html(_) | Event::InlineHtml(_) => {
                return Err(MarkdownError::new(
                    line,
                    "raw HTML is not supported by the Jira converter",
                ));
            }
            Event::TaskListMarker(_) => {
                return Err(MarkdownError::new(
                    line,
                    "GFM task lists are not supported by ADF",
                ));
            }
            Event::FootnoteReference(_) => {
                return Err(MarkdownError::new(
                    line,
                    "footnotes are not supported by ADF",
                ));
            }
            Event::InlineMath(_) | Event::DisplayMath(_) => {
                return Err(MarkdownError::new(line, "math is not supported by ADF"));
            }
        }
    }
    match stack.pop() {
        Some(Open::Doc { content }) => Ok(json!({"type": "doc", "version": 1, "content": content})),
        _ => Err(MarkdownError::new(
            1,
            "Markdown could not be closed into one document",
        )),
    }
}

fn reject_extra_table_cells(
    text: &str,
    row_line: usize,
    row_start: usize,
    last_cell_end: usize,
) -> Result<(), MarkdownError> {
    let line_end = text[row_start..]
        .find(['\n', '\r'])
        .map_or(text.len(), |offset| row_start + offset);
    if last_cell_end > line_end {
        return Ok(());
    }
    let rest = text[last_cell_end..line_end].trim_matches(|c: char| c.is_ascii_whitespace());
    let rest = rest.strip_prefix('|').unwrap_or(rest);
    let rest = rest.trim_matches(|c: char| c.is_ascii_whitespace());
    if rest.is_empty() {
        return Ok(());
    }
    Err(MarkdownError::new(
        row_line,
        "table row has more cells than the table header; ADF tables need one cell per header column",
    ))
}

pub(crate) enum Open {
    Doc {
        content: Vec<Value>,
    },
    Paragraph {
        content: Vec<Value>,
    },
    Heading {
        level: u8,
        content: Vec<Value>,
    },
    BlockQuote {
        content: Vec<Value>,
    },
    List {
        node_type: &'static str,
        order: Option<u64>,
        items: Vec<Value>,
    },
    Item {
        blocks: Vec<Value>,
        inline: Vec<Value>,
    },
    CodeBlock {
        language: Option<String>,
        text: String,
    },
    Table {
        rows: Vec<Value>,
        row: Option<Vec<Value>>,
        cell: Option<Vec<Value>>,
        in_head: bool,
    },
}
