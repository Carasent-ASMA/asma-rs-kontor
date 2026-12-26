//! Well-formed raw HTML validation and image rewriting for conversion.

use std::collections::BTreeMap;
use std::path::Path;

use crate::markdown::MarkdownError;

use super::convert::escape_attr;
use super::convert_images::{ImageState, Images, local_image};
use super::entities::is_entity;

pub(super) fn raw_html(
    fragment: &str,
    line: usize,
    stack: &mut Vec<(String, usize)>,
    base_dir: Option<&Path>,
    images: &mut Images,
) -> Result<String, MarkdownError> {
    let mut out = String::new();
    let mut index = 0;
    let bytes = fragment.as_bytes();
    while index < bytes.len() {
        if bytes[index] != b'<' {
            let next = fragment[index..]
                .find('<')
                .map_or(fragment.len(), |offset| index + offset);
            out.push_str(&escape_lone_ampersands(&fragment[index..next]));
            index = next;
            continue;
        }
        if fragment[index..].starts_with("<!--") {
            let Some(end) = fragment[index + 4..].find("-->") else {
                return Err(html_error(line, "unclosed HTML comment"));
            };
            let end = index + 4 + end + 3;
            out.push_str(&fragment[index..end]);
            index = end;
            continue;
        }
        if fragment[index..].starts_with("<!") || fragment[index..].starts_with("<?") {
            return Err(html_error(line, "raw HTML declarations are not supported"));
        }
        let Some(end) = find_tag_end(fragment, index + 1) else {
            return Err(html_error(line, "raw HTML tag is not closed"));
        };
        let inner = fragment[index + 1..end].trim();
        let original = &fragment[index..=end];
        if let Some(closing) = inner.strip_prefix('/') {
            let name = closing.trim().to_ascii_lowercase();
            if !valid_tag_name(&name) {
                return Err(html_error(line, "malformed raw HTML closing tag"));
            }
            match stack.pop() {
                Some((open, _)) if open == name => {}
                Some((open, _)) => {
                    return Err(html_error(
                        line,
                        &format!("raw HTML closing </{name}> does not match <{open}>"),
                    ));
                }
                None => {
                    return Err(html_error(
                        line,
                        &format!("raw HTML closing </{name}> has no opening tag"),
                    ));
                }
            }
            out.push_str(&escape_lone_ampersands(original));
            index = end + 1;
            continue;
        }
        let self_closing = inner.ends_with('/');
        let content = inner.strip_suffix('/').unwrap_or(inner).trim_end();
        let name_end = content
            .find(|character: char| character.is_whitespace())
            .unwrap_or(content.len());
        let name = content[..name_end].to_ascii_lowercase();
        if !valid_tag_name(&name) {
            return Err(html_error(line, "malformed raw HTML tag"));
        }
        if name.starts_with("ac:") || name.starts_with("ri:") {
            return Err(html_error(line, "raw HTML cannot add a Confluence macro"));
        }
        let attributes =
            parse_attributes(&content[name_end..]).map_err(|reason| html_error(line, reason))?;
        let void = is_void(&name);
        if !self_closing && !void {
            stack.push((name.clone(), line));
        }
        if name == "img"
            && let Some(base_dir) = base_dir
            && let Some(src) = attributes.get("src")
        {
            let state = ImageState {
                src: src.clone(),
                title: attributes.get("title").cloned().unwrap_or_default(),
                alt: attributes.get("alt").cloned().unwrap_or_default(),
                line,
            };
            if let Some(done) = local_image(src, base_dir, line, images)? {
                let alt = if state.alt.is_empty() {
                    String::new()
                } else {
                    format!(" ac:alt=\"{}\"", escape_attr(&state.alt))
                };
                out.push_str(&format!(
                    "<ac:image{alt}><ri:attachment ri:filename=\"{}\"/></ac:image>",
                    escape_attr(&done)
                ));
                index = end + 1;
                continue;
            }
        }
        if self_closing || void {
            let without_end = original.trim_end_matches('>').trim_end();
            let without_slash = without_end.trim_end_matches('/').trim_end();
            out.push_str(&format!("{} />", escape_lone_ampersands(without_slash)));
        } else {
            out.push_str(&escape_lone_ampersands(original));
        }
        index = end + 1;
    }
    Ok(out)
}

fn find_tag_end(fragment: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, character) in fragment[start..].char_indices() {
        match quote {
            Some(active) if character == active => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '>' => return Some(start + offset),
            None => {}
        }
    }
    None
}

fn parse_attributes(rest: &str) -> Result<BTreeMap<String, String>, &'static str> {
    let mut attributes = BTreeMap::new();
    let mut index = 0;
    let trimmed = rest.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    while index < chars.len() {
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        if index >= chars.len() {
            break;
        }
        let start = index;
        while index < chars.len() && !chars[index].is_whitespace() && chars[index] != '=' {
            index += 1;
        }
        if start == index {
            return Err("malformed raw HTML attribute");
        }
        let name: String = chars[start..index].iter().collect();
        if !name
            .chars()
            .all(|character| character.is_alphanumeric() || "_:.-".contains(character))
        {
            return Err("malformed raw HTML attribute");
        }
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        let mut value = String::new();
        if index < chars.len() && chars[index] == '=' {
            index += 1;
            while index < chars.len() && chars[index].is_whitespace() {
                index += 1;
            }
            if index >= chars.len() {
                return Err("malformed raw HTML attribute value");
            }
            if chars[index] == '"' || chars[index] == '\'' {
                let quote = chars[index];
                index += 1;
                let start = index;
                while index < chars.len() && chars[index] != quote {
                    index += 1;
                }
                if index >= chars.len() {
                    return Err("unclosed raw HTML attribute quote");
                }
                value = chars[start..index].iter().collect();
                index += 1;
            } else {
                let start = index;
                while index < chars.len() && !chars[index].is_whitespace() && chars[index] != '/' {
                    index += 1;
                }
                value = chars[start..index].iter().collect();
            }
        }
        attributes.insert(name.to_ascii_lowercase(), value);
    }
    Ok(attributes)
}

fn valid_tag_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, ':' | '-' | '_')
        })
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn html_error(line: usize, message: &str) -> MarkdownError {
    MarkdownError {
        line,
        message: format!("raw HTML is not well formed: {message}"),
    }
}

fn escape_lone_ampersands(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'&' {
            let next = text[index..]
                .find('&')
                .map_or(text.len(), |offset| index + offset);
            out.push_str(&text[index..next]);
            index = next;
            continue;
        }
        if is_entity(&text[index..]) {
            out.push('&');
        } else {
            out.push_str("&amp;");
        }
        index += 1;
    }
    out
}
