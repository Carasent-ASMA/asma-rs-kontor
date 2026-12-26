//! Markdown to Confluence Storage Format.

use std::path::{Path, PathBuf};

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::markdown::MarkdownError;
use crate::markdown_build::{line_of, line_starts};

use super::convert_html::raw_html;
use super::convert_images::{ImageState, Images, render_image};
use super::frontmatter::body_after_front_matter;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    pub storage: String,
    pub images: Vec<PathBuf>,
    pub missing_images: Vec<String>,
}

pub fn markdown_to_storage(
    markdown: &str,
    base_dir: Option<&Path>,
) -> Result<Converted, MarkdownError> {
    let body = body_after_front_matter(markdown);
    let body_offset = body.as_ptr() as usize - markdown.as_ptr() as usize;
    let starts = line_starts(markdown);
    let options = Options::ENABLE_TABLES;
    let mut frames: Vec<String> = vec![String::new()];
    let mut html_stack: Vec<(String, usize)> = Vec::new();
    let mut images = Images::default();
    let mut image: Option<ImageState> = None;
    let mut code: Option<(Option<String>, String)> = None;
    let mut in_table_head = false;
    let mut table_alignments: Vec<Alignment> = Vec::new();
    let mut table_column = 0usize;

    for (event, range) in Parser::new_ext(body, options).into_offset_iter() {
        let line = line_of(&starts, body_offset + range.start);
        if let Some((_, text)) = code.as_mut() {
            match event {
                Event::Text(value) => text.push_str(&value),
                Event::End(TagEnd::CodeBlock) => {
                    let (language, text) = code.take().unwrap_or_default();
                    let emitted = code_macro(language.as_deref(), &text);
                    push(&mut frames, &emitted);
                }
                _ => {}
            }
            continue;
        }
        if let Some(state) = image.as_mut() {
            match event {
                Event::Text(value) | Event::Code(value) => state.alt.push_str(&value),
                Event::End(TagEnd::Image) => {
                    let state = image.take().unwrap_or(ImageState {
                        src: String::new(),
                        title: String::new(),
                        alt: String::new(),
                        line,
                    });
                    let emitted = render_image(&state, base_dir, &mut images, true)?;
                    push(&mut frames, &emitted);
                }
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => push(&mut frames, "<p>"),
                Tag::Heading { level, .. } => {
                    push(&mut frames, &format!("<h{}>", heading(level)));
                }
                Tag::BlockQuote(_) => frames.push(String::new()),
                Tag::CodeBlock(kind) => {
                    let language = match kind {
                        CodeBlockKind::Fenced(info) => language_name(&info),
                        CodeBlockKind::Indented => None,
                    };
                    code = Some((language, String::new()));
                }
                Tag::List(start) => {
                    let marker = match start {
                        Some(number) if number != 1 => format!("<ol start=\"{number}\">"),
                        Some(_) => "<ol>".to_owned(),
                        None => "<ul>".to_owned(),
                    };
                    push(&mut frames, &marker);
                }
                Tag::Item => push(&mut frames, "<li>"),
                Tag::Table(alignments) => {
                    table_alignments = alignments;
                    table_column = 0;
                    push(&mut frames, "<table>");
                }
                Tag::TableHead => {
                    in_table_head = true;
                    table_column = 0;
                    push(&mut frames, "<thead><tr>");
                }
                Tag::TableRow => {
                    if !in_table_head {
                        table_column = 0;
                        push(&mut frames, "<tr>");
                    }
                }
                Tag::TableCell => {
                    let base = if in_table_head { "th" } else { "td" };
                    let emitted = cell_open(base, table_alignments.get(table_column));
                    table_column += 1;
                    push(&mut frames, &emitted);
                }
                Tag::Emphasis => push(&mut frames, "<em>"),
                Tag::Strong => push(&mut frames, "<strong>"),
                Tag::Link {
                    dest_url, title, ..
                } => {
                    let href = escape_attr(&dest_url);
                    if title.is_empty() {
                        push(&mut frames, &format!("<a href=\"{href}\">"));
                    } else {
                        push(
                            &mut frames,
                            &format!("<a href=\"{href}\" title=\"{}\">", escape_attr(&title)),
                        );
                    }
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    image = Some(ImageState {
                        src: dest_url.into_string(),
                        title: title.into_string(),
                        alt: String::new(),
                        line,
                    });
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => push(&mut frames, "</p>"),
                TagEnd::Heading(level) => {
                    push(&mut frames, &format!("</h{}>", heading(level)));
                }
                TagEnd::BlockQuote(_) => {
                    let inner = frames.pop().unwrap_or_default();
                    let emitted = blockquote(&inner);
                    push(&mut frames, &emitted);
                }
                TagEnd::List(ordered) => {
                    push(&mut frames, if ordered { "</ol>" } else { "</ul>" });
                }
                TagEnd::Item => push(&mut frames, "</li>"),
                TagEnd::Table => {
                    table_alignments.clear();
                    push(&mut frames, "</tbody></table>");
                }
                TagEnd::TableHead => {
                    in_table_head = false;
                    push(&mut frames, "</tr></thead><tbody>");
                }
                TagEnd::TableRow => {
                    if !in_table_head {
                        push(&mut frames, "</tr>");
                    }
                }
                TagEnd::TableCell => {
                    push(&mut frames, if in_table_head { "</th>" } else { "</td>" });
                }
                TagEnd::Emphasis => push(&mut frames, "</em>"),
                TagEnd::Strong => push(&mut frames, "</strong>"),
                TagEnd::Link => push(&mut frames, "</a>"),
                _ => {}
            },
            Event::Text(value) => push(&mut frames, &escape_text(&value)),
            Event::Code(value) => {
                push(
                    &mut frames,
                    &format!("<code>{}</code>", escape_text(&value)),
                );
            }
            Event::SoftBreak | Event::HardBreak => push(&mut frames, "<br />"),
            Event::Rule => push(&mut frames, "<hr />"),
            Event::Html(fragment) | Event::InlineHtml(fragment) => {
                let emitted = raw_html(&fragment, line, &mut html_stack, base_dir, &mut images)?;
                push(&mut frames, &emitted);
            }
            _ => {}
        }
    }
    if let Some((open, line)) = html_stack.last() {
        return Err(MarkdownError {
            line: *line,
            message: format!("raw HTML is not well formed: <{open}> is not closed"),
        });
    }
    let body_html = frames.into_iter().next().unwrap_or_default();
    Ok(Converted {
        storage: format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE ac:confluence SYSTEM \"confluence.dtd\"><ac:confluence>{body_html}</ac:confluence>"
        ),
        images: images.paths,
        missing_images: images.missing,
    })
}

fn push(frames: &mut [String], tag: &str) {
    if let Some(frame) = frames.last_mut() {
        frame.push_str(tag);
    }
}

fn cell_open(base: &str, alignment: Option<&Alignment>) -> String {
    let style = match alignment {
        Some(Alignment::Left) => " style=\"text-align: left;\"",
        Some(Alignment::Center) => " style=\"text-align: center;\"",
        Some(Alignment::Right) => " style=\"text-align: right;\"",
        _ => "",
    };
    format!("<{base}{style}>")
}

fn heading(level: pulldown_cmark::HeadingLevel) -> u8 {
    use pulldown_cmark::HeadingLevel;
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn language_name(info: &str) -> Option<String> {
    let token = info
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_start_matches('.');
    if token.is_empty()
        || !token
            .chars()
            .all(|character| character.is_alphanumeric() || "#.+-_".contains(character))
    {
        return None;
    }
    Some(token.to_owned())
}

fn code_macro(language: Option<&str>, code: &str) -> String {
    let trimmed = code.trim();
    let escaped = trimmed.replace("]]>", "]]]]><![CDATA[>");
    let parameter = language.map_or_else(String::new, |language| {
        format!(
            "<ac:parameter ac:name=\"language\">{}</ac:parameter>",
            escape_text(language)
        )
    });
    format!(
        "<ac:structured-macro ac:name=\"code\" ac:schema-version=\"1\">{parameter}<ac:plain-text-body><![CDATA[{escaped}]]></ac:plain-text-body></ac:structured-macro>"
    )
}

fn blockquote(inner: &str) -> String {
    let inner = inner.trim();
    if let Some(rest) = inner.strip_prefix("<p><strong>")
        && let Some((label, body)) = rest.split_once("</strong>")
        && let Some(name) = match label {
            "INFO:" => Some("info"),
            "WARNING:" => Some("warning"),
            "TIP:" => Some("tip"),
            _ => None,
        }
        && let Some(end) = body.find("</p>")
    {
        let first = body[..end].trim_start();
        let rest = body[end + 4..].trim();
        let paragraphs = if rest.is_empty() {
            format!("<p>{first}</p>")
        } else if rest.starts_with("<p") {
            format!("<p>{first}</p>{rest}")
        } else {
            String::new()
        };
        if !paragraphs.is_empty() {
            return format!(
                "<ac:structured-macro ac:name=\"{name}\" ac:schema-version=\"1\"><ac:rich-text-body>{paragraphs}</ac:rich-text-body></ac:structured-macro>"
            );
        }
    }
    format!("<blockquote>{inner}</blockquote>")
}

fn escape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(character),
        }
    }
    out
}

pub(super) fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(character),
        }
    }
    out
}
