//! HTML entity decoding through pulldown-cmark and visible-text comparison.

use pulldown_cmark::{Event, Parser};

/// Decode one complete HTML entity reference such as `&oslash;`.
pub(crate) fn decode_entity(entity: &str) -> Option<String> {
    let mut out = String::new();
    for event in Parser::new(entity) {
        match event {
            Event::Text(text) => out.push_str(&text),
            Event::Start(_) | Event::End(_) => {}
            _ => return None,
        }
    }
    if out != entity && !out.is_empty() {
        Some(out)
    } else {
        None
    }
}

/// The byte length and decoded text of an entity starting at the first byte.
pub(crate) fn entity_at(input: &str) -> Option<(usize, String)> {
    if !input.starts_with('&') {
        return None;
    }
    let bytes = input.as_bytes();
    let limit = bytes.len().min(40);
    let semicolon = bytes[1..limit].iter().position(|byte| *byte == b';')? + 1;
    let candidate = &input[..=semicolon];
    let decoded = decode_entity(candidate)?;
    Some((semicolon + 1, decoded))
}

/// Replace every recognised HTML entity and leave other ampersands untouched.
pub(crate) fn unescape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some((length, decoded)) = entity_at(after) {
            out.push_str(&decoded);
            rest = &after[length..];
        } else {
            out.push('&');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Whether an ampersand starts a recognised entity reference.
pub(crate) fn is_entity(input: &str) -> bool {
    entity_at(input).is_some()
}

/// Visible words of storage XHTML: tags off, entities decoded, spaces folded.
#[must_use]
pub fn visible_text(storage: &str) -> String {
    let mut text = String::with_capacity(storage.len());
    let bytes = storage.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if storage[index..].starts_with("<![CDATA[") {
            let start = index + 9;
            match storage[start..].find("]]>") {
                Some(end) => {
                    text.push_str(&storage[start..start + end]);
                    index = start + end + 3;
                }
                None => {
                    text.push_str(&storage[start..]);
                    break;
                }
            }
            continue;
        }
        if bytes[index] == b'<' {
            if storage[index..].starts_with("<!--") {
                if let Some(end) = storage[index + 4..].find("-->") {
                    index += 4 + end + 3;
                    continue;
                }
                break;
            }
            let mut cursor = index + 1;
            let mut quote = None;
            let mut closed = false;
            while cursor < bytes.len() {
                let character = storage[cursor..].chars().next().unwrap_or(' ');
                match quote {
                    Some(active) if character == active => quote = None,
                    Some(_) => {}
                    None if character == '"' || character == '\'' => quote = Some(character),
                    None if character == '>' => {
                        closed = true;
                        cursor += 1;
                        break;
                    }
                    None => {}
                }
                cursor += character.len_utf8();
            }
            if !closed {
                break;
            }
            index = cursor;
            continue;
        }
        let next = storage[index..]
            .find('<')
            .map_or(storage.len(), |offset| index + offset);
        if next == index {
            let character = storage[index..].chars().next().unwrap_or(' ');
            text.push(character);
            index += character.len_utf8();
        } else {
            text.push_str(&storage[index..next]);
            index = next;
        }
    }
    let decoded = unescape_html(&text);
    let mut folded = String::with_capacity(decoded.len());
    let mut space = false;
    for character in decoded.chars() {
        if character.is_whitespace() {
            if !space {
                folded.push(' ');
                space = true;
            }
        } else {
            folded.push(character);
            space = false;
        }
    }
    folded.trim().to_owned()
}
