//! Stand-in storage normalization and JSON projections.

use serde_json::{Value, json};

use super::server::{Folder, Page, Space};

pub(super) fn space_json(space: &Space) -> Value {
    json!({
        "id": space.id,
        "key": space.key,
        "name": space.name,
        "homepageId": space.id,
        "type": "global",
        "status": "current",
    })
}

pub(super) fn space_id_for(spaces: &[Space], key: &str) -> Option<String> {
    spaces
        .iter()
        .find(|space| space.key == key)
        .map(|space| space.id.clone())
}

pub(super) fn space_key_for(spaces: &[Space], id: &str) -> Option<String> {
    spaces
        .iter()
        .find(|space| space.id == id)
        .map(|space| space.key.clone())
}

pub(super) fn page_v2(page: &Page, spaces: &[Space], version: bool) -> Value {
    let space_id = space_id_for(spaces, &page.space_key).unwrap_or_default();
    let mut value = json!({
        "id": page.id,
        "title": page.title,
        "spaceId": space_id,
        "status": "current",
        "type": "page",
        "parentId": page.parent_id,
    });
    if version {
        value["version"] = json!({"number": page.version});
    }
    value
}

pub(super) fn page_v2_full(page: &Page, spaces: &[Space], with_body: bool) -> Value {
    let mut value = page_v2(page, spaces, true);
    if with_body {
        value["body"] = json!({
            "storage": {
                "representation": "storage",
                "value": normalize_storage(&page.body),
            }
        });
    }
    value
}

pub(super) fn folder_v2(folder: &Folder, spaces: &[Space]) -> Value {
    let space_id = space_id_for(spaces, &folder.space_key).unwrap_or_default();
    json!({
        "id": folder.id,
        "title": folder.title,
        "type": "folder",
        "status": "current",
        "spaceId": space_id,
        "parentId": folder.parent_id,
    })
}

pub(super) fn folder_old(folder: &Folder) -> Value {
    json!({
        "id": folder.id,
        "type": "folder",
        "status": "current",
        "title": folder.title,
        "space": {"key": folder.space_key},
        "parentId": folder.parent_id,
    })
}

pub(super) fn page_old(page: &Page, with_body: bool) -> Value {
    let ancestors = match &page.parent_id {
        Some(parent) => json!([{"id": "1"}, {"id": parent}]),
        None => json!([{"id": "1"}]),
    };
    let mut value = json!({
        "id": page.id,
        "title": page.title,
        "space": {"key": page.space_key},
        "version": {"number": page.version},
        "parentId": page.parent_id,
        "ancestors": ancestors,
    });
    if with_body {
        value["body"] = json!({
            "storage": {
                "representation": "storage",
                "value": normalize_storage(&page.body),
            }
        });
    }
    value
}

fn normalize_storage(body: &str) -> String {
    let mut text = body.to_owned();
    for (start, end) in [("<?xml", "?>"), ("<!DOCTYPE", ">")] {
        while let Some(begin) = text.find(start) {
            let Some(relative) = text[begin..].find(end) else {
                break;
            };
            text.replace_range(begin..begin + relative + end.len(), "");
        }
    }
    text = text
        .replace("<ac:confluence>", "")
        .replace("</ac:confluence>", "");
    let mut counter = 0usize;
    let mut with_ids = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<ac:structured-macro") {
        with_ids.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(end) = after.find('>') else {
            with_ids.push_str(after);
            rest = "";
            break;
        };
        let opening = &after[..=end];
        if opening.contains("ac:macro-id") {
            with_ids.push_str(opening);
        } else {
            counter += 1;
            let inner = &opening[..opening.len() - 1];
            let self_closing = inner.trim_end().ends_with('/');
            let base = if self_closing {
                inner.trim_end().trim_end_matches('/').trim_end()
            } else {
                inner
            };
            let close = if self_closing { " />" } else { ">" };
            with_ids.push_str(&format!(
                "{base} ac:macro-id=\"standin-macro-{counter}\" ac:local-id=\"standin-local-{counter}\"{close}"
            ));
        }
        rest = &after[end + 1..];
    }
    with_ids.push_str(rest);
    let mut text = with_ids;
    let mut p_counter = 0usize;
    let mut tagged = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<p>") {
        tagged.push_str(&rest[..start]);
        p_counter += 1;
        tagged.push_str(&format!("<p local-id=\"standin-p-{p_counter}\">"));
        rest = &rest[start + 3..];
    }
    tagged.push_str(rest);
    text = tagged;
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find("<![CDATA[") {
        out.push_str(&encode_entities(&rest[..start]));
        let after = &rest[start + 9..];
        match after.find("]]>") {
            Some(end) => {
                out.push_str(&rest[start..start + 9 + end + 3]);
                rest = &after[end + 3..];
            }
            None => return out,
        }
    }
    out.push_str(&encode_entities(rest));
    out
}

fn encode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        let replacement = match character {
            'ø' => Some("&oslash;"),
            'Ø' => Some("&Oslash;"),
            'å' => Some("&aring;"),
            'Å' => Some("&Aring;"),
            'æ' => Some("&aelig;"),
            'Æ' => Some("&AElig;"),
            '—' => Some("&mdash;"),
            '–' => Some("&ndash;"),
            '§' => Some("&sect;"),
            '·' => Some("&middot;"),
            '→' => Some("&rarr;"),
            '←' => Some("&larr;"),
            '×' => Some("&times;"),
            '…' => Some("&hellip;"),
            '’' => Some("&rsquo;"),
            '«' => Some("&laquo;"),
            '»' => Some("&raquo;"),
            '†' => Some("&dagger;"),
            _ => None,
        };
        if let Some(entity) = replacement {
            out.push_str(entity);
        } else {
            out.push(character);
        }
    }
    out
}

pub(super) fn normalize_title(title: &str) -> String {
    let mut out = String::new();
    let mut separator = false;
    for character in title.trim().chars().flat_map(char::to_lowercase) {
        if character == '-' || character == '_' || character.is_whitespace() {
            if !separator {
                out.push('-');
                separator = true;
            }
        } else {
            out.push(character);
            separator = false;
        }
    }
    out
}
