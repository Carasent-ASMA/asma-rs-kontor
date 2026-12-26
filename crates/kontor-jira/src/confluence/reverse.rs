//! Confluence Storage Format to Markdown, keeping unknown macros visible.

use super::entities::unescape_html;
use super::reverse_html::html_to_md;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reversed {
    pub markdown: String,
    pub unknown_macros: Vec<String>,
}

/// Convert storage XHTML to Markdown and list every macro that was not
/// converted so the caller can report it.
#[must_use]
pub fn storage_to_markdown(storage_xhtml: &str) -> Reversed {
    let mut body = storage_xhtml.to_owned();
    strip_envelope(&mut body);
    let mut unknown_macros = Vec::new();
    let body = process_macros(&body, &mut unknown_macros);
    let body = html_to_md(&body, &mut unknown_macros);
    let mut markdown = collapse_newlines(body.trim());
    markdown.push('\n');
    Reversed {
        markdown,
        unknown_macros,
    }
}

fn strip_envelope(body: &mut String) {
    for (start, end) in [("<?xml", "?>"), ("<!DOCTYPE", ">")] {
        while let Some(begin) = body.find(start) {
            let Some(relative) = body[begin..].find(end) else {
                break;
            };
            body.replace_range(begin..begin + relative + end.len(), "");
        }
    }
    *body = body
        .replace("<ac:confluence>", "")
        .replace("</ac:confluence>", "");
}

pub(super) fn process_macros(input: &str, unknown: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = input;
    loop {
        let macro_start = find_outside_cdata(rest, "<ac:structured-macro");
        let adf_start = find_outside_cdata(rest, "<ac:adf-extension");
        let (start, is_adf) = match (macro_start, adf_start) {
            (None, None) => break,
            (Some(start), None) => (start, false),
            (None, Some(start)) => (start, true),
            (Some(macro_at), Some(adf_at)) => {
                if adf_at < macro_at {
                    (adf_at, true)
                } else {
                    (macro_at, false)
                }
            }
        };
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(tag_end) = find_tag_end(after, 1) else {
            out.push_str(after);
            return out;
        };
        let opening = &after[..=tag_end];
        let self_closing = opening.trim_end().ends_with("/>");
        if is_adf {
            if self_closing {
                rest = &after[tag_end + 1..];
                continue;
            }
            let Some(end) = matching_element_close(
                &after[tag_end + 1..],
                "<ac:adf-extension",
                "</ac:adf-extension>",
            ) else {
                let broken = &after[tag_end + 1..];
                let kind = adf_node_kind(broken);
                out.push_str(&adf_unconverted(&kind, broken, unknown));
                return out;
            };
            let inner = &after[tag_end + 1..tag_end + 1 + end];
            out.push_str(&adf_extension_to_md(inner, unknown));
            rest = &after[tag_end + 1 + end + "</ac:adf-extension>".len()..];
            continue;
        }
        let name = attribute(opening, "ac:name").unwrap_or_default();
        let (inner, consumed) = if self_closing {
            (String::new(), tag_end + 1)
        } else {
            match matching_element_close(
                &after[tag_end + 1..],
                "<ac:structured-macro",
                "</ac:structured-macro>",
            ) {
                Some(end) => (
                    after[tag_end + 1..tag_end + 1 + end].to_owned(),
                    tag_end + 1 + end + "</ac:structured-macro>".len(),
                ),
                None => {
                    let broken = &after[tag_end + 1..];
                    out.push_str(&structured_unconverted(&name, broken, unknown));
                    return out;
                }
            }
        };
        match name.as_str() {
            "code" => out.push_str(&code_macro_to_md(&inner)),
            "info" => out.push_str(&panel_to_md(&inner, "INFO", unknown)),
            "warning" => out.push_str(&panel_to_md(&inner, "WARNING", unknown)),
            "tip" => out.push_str(&panel_to_md(&inner, "TIP", unknown)),
            _ => out.push_str(&unknown_macro(&name, &inner, unknown)),
        }
        rest = &after[consumed..];
    }
    out.push_str(rest);
    out
}

fn matching_element_close(input: &str, open: &str, close: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut cursor = 0usize;
    loop {
        let rest = &input[cursor..];
        let open_at = find_outside_cdata(rest, open);
        let close_at = find_outside_cdata(rest, close)?;
        if let Some(open_at) = open_at
            && open_at < close_at
        {
            let absolute = cursor + open_at;
            let after = &input[absolute..];
            let tag_end = find_tag_end(after, 1)?;
            if after[..=tag_end].trim_end().ends_with("/>") {
                cursor = absolute + tag_end + 1;
                continue;
            }
            depth += 1;
            cursor = absolute + open.len();
            continue;
        }
        depth -= 1;
        if depth == 0 {
            return Some(cursor + close_at);
        }
        cursor += close_at + close.len();
    }
}

fn adf_extension_to_md(inner: &str, unknown: &mut Vec<String>) -> String {
    let Some(node_inner) = first_adf_panel(inner) else {
        let kind = adf_node_kind(inner);
        return adf_unconverted(&kind, inner, unknown);
    };
    let kind = adf_attribute_value(&node_inner, "panel-type").unwrap_or_default();
    let content = element_inner(&node_inner, "ac:adf-content");
    let fallback = element_inner(inner, "ac:adf-fallback");
    let mut text = String::new();
    if let Some(raw) = content.as_deref() {
        text = adf_text(raw, unknown);
    }
    if text.is_empty()
        && let Some(raw) = fallback.as_deref()
    {
        text = adf_text(raw, unknown);
    }
    if text.is_empty() {
        return String::new();
    }
    let label = match kind.trim().to_ascii_lowercase().as_str() {
        "note" => "NOTE".to_owned(),
        "info" => "INFO".to_owned(),
        "warning" => "WARNING".to_owned(),
        "success" | "tip" => "TIP".to_owned(),
        "error" => "ERROR".to_owned(),
        "" => "NOTE".to_owned(),
        other => other.to_ascii_uppercase(),
    };
    quote_box(&label, &text)
}

fn adf_node_kind(input: &str) -> String {
    let Some(start) = find_outside_cdata(input, "<ac:adf-node") else {
        return "extension".to_owned();
    };
    let after = &input[start..];
    let Some(tag_end) = find_tag_end(after, 1) else {
        return "extension".to_owned();
    };
    attribute(&after[..=tag_end], "type")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "extension".to_owned())
}

fn adf_unconverted(kind: &str, inner: &str, unknown: &mut Vec<String>) -> String {
    let shown = if kind.trim().is_empty() {
        "extension"
    } else {
        kind.trim()
    };
    unknown.push(shown.to_owned());
    let text = adf_extension_text(inner, unknown);
    let mut out = format!("\n> _[Confluence macro not converted: {shown}]_\n");
    if !text.is_empty() {
        out.push('\n');
        out.push_str(&text);
        out.push('\n');
    }
    out
}

fn adf_extension_text(inner: &str, unknown: &mut Vec<String>) -> String {
    if let Some(raw) = element_inner(inner, "ac:adf-fallback") {
        let text = adf_text(&raw, unknown);
        if !text.is_empty() {
            return text;
        }
    }
    if let Some(raw) = element_inner(inner, "ac:adf-content") {
        let text = adf_text(&raw, unknown);
        if !text.is_empty() {
            return text;
        }
    }
    let remaining = strip_adf_markup(inner);
    if remaining.trim().is_empty() {
        String::new()
    } else {
        adf_text(&remaining, unknown)
    }
}

fn adf_text(raw: &str, unknown: &mut Vec<String>) -> String {
    let nested = process_macros(raw, unknown);
    html_to_md(&nested, unknown).trim().to_owned()
}

fn structured_unconverted(name: &str, inner: &str, unknown: &mut Vec<String>) -> String {
    let shown = if name.is_empty() {
        "unknown".to_owned()
    } else {
        name.to_owned()
    };
    unknown.push(shown.clone());
    let body = if let Some(raw) = element_inner(inner, "ac:rich-text-body") {
        adf_text(&raw, unknown)
    } else if let Some(raw) = element_inner(inner, "ac:plain-text-body") {
        plain_text_body(&raw).trim().to_owned()
    } else {
        super::entities::visible_text(inner)
    };
    let mut out = format!("\n> _[Confluence macro not converted: {shown}]_\n");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(&body);
        out.push('\n');
    }
    out
}

fn strip_adf_markup(input: &str) -> String {
    let mut without_attributes = String::new();
    let mut rest = input;
    while let Some(start) = find_outside_cdata(rest, "<ac:adf-attribute") {
        without_attributes.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(tag_end) = find_tag_end(after, 1) else {
            rest = "";
            break;
        };
        if after[..=tag_end].trim_end().ends_with("/>") {
            rest = &after[tag_end + 1..];
            continue;
        }
        if let Some(close_rel) = matching_element_close(
            &after[tag_end + 1..],
            "<ac:adf-attribute",
            "</ac:adf-attribute>",
        ) {
            rest = &after[tag_end + 1 + close_rel + "</ac:adf-attribute>".len()..];
        } else {
            rest = "";
        }
    }
    without_attributes.push_str(rest);
    let mut out = String::new();
    let mut rest = without_attributes.as_str();
    while let Some(pos) = find_outside_cdata(rest, "<") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(tag_end) = find_tag_end(after, 1) else {
            out.push_str(after);
            return out;
        };
        let tag = &after[..=tag_end];
        let name = tag
            .trim_start_matches('<')
            .trim_start_matches('/')
            .trim_start();
        if !name.starts_with("ac:adf-") {
            out.push_str(tag);
        }
        rest = &after[tag_end + 1..];
    }
    out.push_str(rest);
    out
}

fn first_adf_panel(input: &str) -> Option<String> {
    let mut rest = input;
    while let Some(start) = find_outside_cdata(rest, "<ac:adf-node") {
        let after = &rest[start..];
        let tag_end = find_tag_end(after, 1)?;
        let opening = &after[..=tag_end];
        let node_type = attribute(opening, "type").unwrap_or_default();
        if opening.trim_end().ends_with("/>") {
            if node_type == "panel" {
                return Some(String::new());
            }
            rest = &after[tag_end + 1..];
            continue;
        }
        let close_rel =
            matching_element_close(&after[tag_end + 1..], "<ac:adf-node", "</ac:adf-node>")?;
        let node_inner = &after[tag_end + 1..tag_end + 1 + close_rel];
        if node_type == "panel" {
            return Some(node_inner.to_owned());
        }
        rest = &after[tag_end + 1 + close_rel + "</ac:adf-node>".len()..];
    }
    None
}

fn adf_attribute_value(input: &str, wanted: &str) -> Option<String> {
    let mut rest = input;
    while let Some(start) = find_outside_cdata(rest, "<ac:adf-attribute") {
        let after = &rest[start..];
        let tag_end = find_tag_end(after, 1)?;
        let opening = &after[..=tag_end];
        let key = attribute(opening, "key").unwrap_or_default();
        if opening.trim_end().ends_with("/>") {
            rest = &after[tag_end + 1..];
            continue;
        }
        let close_rel = matching_element_close(
            &after[tag_end + 1..],
            "<ac:adf-attribute",
            "</ac:adf-attribute>",
        )?;
        let value = &after[tag_end + 1..tag_end + 1 + close_rel];
        if key == wanted {
            return Some(unescape_html(value).trim().to_owned());
        }
        rest = &after[tag_end + 1 + close_rel + "</ac:adf-attribute>".len()..];
    }
    None
}

fn unknown_macro(name: &str, inner: &str, unknown: &mut Vec<String>) -> String {
    let shown = if name.is_empty() {
        "unknown".to_owned()
    } else {
        name.to_owned()
    };
    unknown.push(shown.clone());
    if matches!(name, "status" | "jira") {
        let value = parameter_value(inner, "title").or_else(|| parameter_value(inner, "key"));
        let label = match value.filter(|value| !value.is_empty()) {
            Some(value) => format!("{shown}: {value}"),
            None => shown,
        };
        return format!("\n> _[Confluence macro not converted: {label}]_\n");
    }
    let body = if let Some(raw) = element_inner(inner, "ac:rich-text-body") {
        let nested = process_macros(&raw, unknown);
        html_to_md(&nested, unknown).trim().to_owned()
    } else if let Some(raw) = element_inner(inner, "ac:plain-text-body") {
        plain_text_body(&raw).trim().to_owned()
    } else {
        String::new()
    };
    let mut out = format!("\n> _[Confluence macro not converted: {shown}]_\n");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(&body);
        out.push('\n');
    }
    out
}

pub(super) fn find_outside_cdata(input: &str, needle: &str) -> Option<usize> {
    let mut cursor = 0usize;
    while let Some(offset) = input[cursor..].find('<') {
        let absolute = cursor + offset;
        if input[absolute..].starts_with("<![CDATA[") {
            let after = &input[absolute + 9..];
            let end = after.find("]]>")?;
            cursor = absolute + 9 + end + 3;
            continue;
        }
        if input[absolute..].starts_with(needle) {
            return Some(absolute);
        }
        cursor = absolute + 1;
    }
    None
}

pub(super) fn find_tag_end(input: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, character) in input[from..].char_indices() {
        match quote {
            Some(active) if character == active => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '>' => return Some(from + offset),
            None => {}
        }
    }
    None
}

pub(super) fn attribute(tag: &str, name: &str) -> Option<String> {
    let pattern = format!("{name}=\"");
    let start = tag.find(&pattern)? + pattern.len();
    let end = tag[start..].find('"')?;
    Some(unescape_html(&tag[start..start + end]))
}

fn element_inner(input: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = find_outside_cdata(input, &open)?;
    let tag_end = find_tag_end(input, start + open.len())?;
    if input[start..=tag_end].trim_end().ends_with("/>") {
        return None;
    }
    let close = format!("</{tag}>");
    let close_rel = matching_element_close(&input[tag_end + 1..], &open, &close)?;
    Some(input[tag_end + 1..tag_end + 1 + close_rel].to_owned())
}

fn parameter_value(inner: &str, wanted: &str) -> Option<String> {
    let mut rest = inner;
    while let Some(start) = find_outside_cdata(rest, "<ac:parameter") {
        let after = &rest[start..];
        let tag_end = find_tag_end(after, 1)?;
        let opening = &after[..=tag_end];
        let name = attribute(opening, "ac:name").unwrap_or_default();
        if opening.trim_end().ends_with("/>") {
            rest = &after[tag_end + 1..];
            continue;
        }
        let close_at = find_outside_cdata(&after[tag_end + 1..], "</ac:parameter>")?;
        let value = &after[tag_end + 1..tag_end + 1 + close_at];
        if name == wanted {
            let cleaned = plain_text_body(value).trim().to_owned();
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
        rest = &after[tag_end + 1 + close_at + "</ac:parameter>".len()..];
    }
    None
}

fn code_macro_to_md(inner: &str) -> String {
    let language = parameter_value(inner, "language").unwrap_or_default();
    let Some(body) = element_inner(inner, "ac:plain-text-body") else {
        return String::new();
    };
    let code = plain_text_body(&body);
    let code = code.trim();
    format!("\n```{language}\n{code}\n```\n")
}

fn panel_to_md(inner: &str, label: &str, unknown: &mut Vec<String>) -> String {
    let Some(raw) = element_inner(inner, "ac:rich-text-body") else {
        return String::new();
    };
    let inner_md = adf_text(&raw, unknown);
    quote_box(label, &inner_md)
}

fn quote_box(label: &str, text: &str) -> String {
    let mut out = format!("\n> **{label}:**");
    let mut lines = text.lines();
    if let Some(first) = lines.next()
        && !first.is_empty()
    {
        out.push(' ');
        out.push_str(first);
    }
    for line in lines {
        out.push('\n');
        if line.is_empty() {
            out.push('>');
        } else {
            out.push_str("> ");
            out.push_str(line);
        }
    }
    out.push('\n');
    out
}

/// Text of a plain-text-body: CDATA content stays literal, XML text decodes.
fn plain_text_body(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find("<![CDATA[") {
        out.push_str(&unescape_html(&rest[..start]));
        let after = &rest[start + 9..];
        match after.find("]]>") {
            Some(end) => {
                out.push_str(&after[..end]);
                rest = &after[end + 3..];
            }
            None => {
                out.push_str(after);
                return out;
            }
        }
    }
    out.push_str(&unescape_html(rest));
    out
}

fn collapse_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0usize;
    for character in text.chars() {
        if character == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(character);
            }
        } else {
            newlines = 0;
            out.push(character);
        }
    }
    out
}
