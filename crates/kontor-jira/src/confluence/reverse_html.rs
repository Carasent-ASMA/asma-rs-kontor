//! HTML-side transformations of Confluence storage XHTML to Markdown.

use super::entities::unescape_html;
use super::reverse::{attribute, find_outside_cdata, find_tag_end};
use super::reverse_protect::{protect_fences, protect_inline, restore};

pub(super) fn html_to_md(html: &str, unknown: &mut Vec<String>) -> String {
    let (mut text, mut saved) = protect_fences(&strip_cdata(html));
    for level in (1..=6).rev() {
        let marker = format!("h{level}");
        let prefix = "#".repeat(level);
        text = replace_elements(&text, &marker, |inner| {
            format!("\n{prefix} {}\n", strip_tags(inner).trim())
        });
    }
    text = replace_elements(&text, "strong", |inner| format!("**{inner}**"));
    text = replace_elements(&text, "b", |inner| format!("**{inner}**"));
    text = replace_elements(&text, "em", |inner| format!("*{inner}*"));
    text = replace_elements(&text, "i", |inner| format!("*{inner}*"));
    text = replace_elements(&text, "code", |inner| format!("`{}`", unescape_html(inner)));
    text = protect_inline(&text, &mut saved);
    text = convert_ac_links(&text, unknown);
    text = convert_tasks(&text);
    text = convert_links(&text);
    text = convert_ac_images(&text);
    text = convert_img(&text);
    text = convert_tables(&text);
    text = convert_lists(&text);
    text = replace_elements(&text, "p", |inner| format!("\n{inner}\n"));
    text = replace_open_tags(&text, "br", "\n").replace("<br/>", "\n");
    text = replace_open_tags(&text, "hr", "\n---\n").replace("<hr/>", "\n---\n");
    text = replace_elements(&text, "blockquote", |inner| {
        let lines = inner
            .trim()
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("\n{lines}\n")
    });
    text = convert_residual_elements(&text, unknown);
    text = strip_tags(&text);
    text = unescape_html(&text);
    text = restore(&text, &saved);
    text = text.replace(BR_SENTINEL, "<br>");
    collapse_newlines(&text)
}

const BR_SENTINEL: &str = "\u{E000}";

fn strip_cdata(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<![CDATA[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 9..];
        let Some(end) = after.find("]]>") else {
            out.push_str(after);
            return out;
        };
        out.push_str(&after[..end]);
        rest = &after[end + 3..];
    }
    out.push_str(rest);
    out
}

fn replace_elements(input: &str, tag: &str, convert: impl Fn(&str) -> String) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find(&open) {
        let after_name = &rest[start + open.len()..];
        if !after_name.starts_with(['>', ' ', '\t', '\r', '\n', '/']) {
            out.push_str(&rest[..start + open.len()]);
            rest = after_name;
            continue;
        }
        let Some(tag_end) = rest[start..].find('>') else {
            break;
        };
        let tag_end = start + tag_end;
        let Some(close_at) = rest[tag_end..].find(&close) else {
            break;
        };
        let close_at = tag_end + close_at;
        out.push_str(&rest[..start]);
        let inner = &rest[tag_end + 1..close_at];
        out.push_str(&convert(inner));
        rest = &rest[close_at + close.len()..];
    }
    out.push_str(rest);
    out
}

fn replace_open_tags(input: &str, tag: &str, replacement: &str) -> String {
    let open = format!("<{tag}");
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find(&open) {
        let after_name = &rest[start + open.len()..];
        if !after_name.starts_with(['>', ' ', '\t', '\r', '\n', '/']) {
            out.push_str(&rest[..start + open.len()]);
            rest = after_name;
            continue;
        }
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push_str(replacement);
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

fn convert_ac_links(text: &str, unknown: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<ac:link") {
        let after = &rest[start..];
        let Some(tag_end) = find_tag_end(after, 1) else {
            break;
        };
        out.push_str(&rest[..start]);
        let opening = &after[..=tag_end];
        if opening.trim_end().ends_with("/>") {
            let label = attribute(opening, "ri:content-title")
                .or_else(|| attribute(opening, "ri:filename"));
            match label {
                Some(label) if !label.trim().is_empty() => out.push_str(label.trim()),
                _ => note_element("ac:link", unknown, &mut out),
            }
            rest = &after[tag_end + 1..];
            continue;
        }
        let Some(close_rel) = after[tag_end + 1..].find("</ac:link>") else {
            break;
        };
        let inner = &after[tag_end + 1..tag_end + 1 + close_rel];
        let own = element_raw(inner, "ac:plain-text-link-body")
            .or_else(|| element_raw(inner, "ac:link-body"))
            .map(|raw| strip_tags(&strip_cdata(&raw)).trim().to_owned())
            .filter(|value| !value.is_empty());
        let label = own
            .or_else(|| {
                element_raw(inner, "ri:content-title")
                    .map(|raw| strip_tags(&strip_cdata(&raw)).trim().to_owned())
                    .filter(|value| !value.is_empty())
            })
            .or_else(|| attribute(inner, "ri:content-title"))
            .or_else(|| attribute(inner, "ri:filename"));
        match label
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            Some(label) => out.push_str(&label),
            None => note_element("ac:link", unknown, &mut out),
        }
        rest = &after[tag_end + 1 + close_rel + "</ac:link>".len()..];
    }
    out.push_str(rest);
    out
}

fn element_raw(input: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = input.find(&open)?;
    let tag_end = find_tag_end(input, start + open.len())?;
    if input[start..=tag_end].trim_end().ends_with("/>") {
        return None;
    }
    let close = format!("</{tag}>");
    let close_at = input[tag_end + 1..].find(&close)? + tag_end + 1;
    Some(input[tag_end + 1..close_at].to_owned())
}

fn convert_tasks(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(pos) = rest.find('<') {
        let after = &rest[pos..];
        if let Some(after_close) = after.strip_prefix("</ac:task-list>") {
            out.push_str(&rest[..pos]);
            rest = after_close;
            continue;
        }
        if after.starts_with("<ac:task-list") {
            out.push_str(&rest[..pos]);
            let Some(tag_end) = find_tag_end(after, 1) else {
                break;
            };
            rest = &after[tag_end + 1..];
            continue;
        }
        if after.starts_with("<ac:task>") || after.starts_with("<ac:task ") {
            let Some(tag_end) = find_tag_end(after, 1) else {
                break;
            };
            let opening = &after[..=tag_end];
            if opening.trim_end().ends_with("/>") {
                out.push_str(&rest[..pos]);
                rest = &after[tag_end + 1..];
                continue;
            }
            let Some(close_rel) = after[tag_end + 1..].find("</ac:task>") else {
                break;
            };
            let inner = &after[tag_end + 1..tag_end + 1 + close_rel];
            out.push_str(&rest[..pos]);
            let complete = element_raw(inner, "ac:task-status")
                .map(|value| {
                    let value = strip_tags(&strip_cdata(&value));
                    value.trim().eq_ignore_ascii_case("complete")
                })
                .unwrap_or(false);
            let body = element_raw(inner, "ac:task-body")
                .map(|value| strip_tags(&strip_cdata(&value)).trim().to_owned())
                .unwrap_or_default();
            let marker = if complete { "x" } else { " " };
            out.push_str(&format!("\n- [{marker}] {body}\n"));
            rest = &after[tag_end + 1 + close_rel + "</ac:task>".len()..];
            continue;
        }
        out.push_str(&rest[..pos + 1]);
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

fn convert_links(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<a") {
        let after = &rest[start + 2..];
        if !after.starts_with(['>', ' ', '\t', '\r', '\n']) {
            out.push_str(&rest[..start + 2]);
            rest = after;
            continue;
        }
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        let opening = &rest[start..start + end + 1];
        let Some(href) = attribute(opening, "href") else {
            out.push_str(&rest[..start + end + 1]);
            rest = &rest[start + end + 1..];
            continue;
        };
        let Some(close) = rest[start + end + 1..].find("</a>") else {
            break;
        };
        let close = start + end + 1 + close;
        out.push_str(&rest[..start]);
        out.push_str(&format!("[{}]({href})", &rest[start + end + 1..close]));
        rest = &rest[close + 4..];
    }
    out.push_str(rest);
    out
}

fn convert_ac_images(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<ac:image") {
        let after = &rest[start..];
        let Some(end) = after.find("</ac:image>") else {
            break;
        };
        let inner = &after[..end];
        out.push_str(&rest[..start]);
        if let Some(filename) = attribute(inner, "ri:filename") {
            out.push_str(&format!("![]({filename})"));
        }
        rest = &after[end + "</ac:image>".len()..];
    }
    out.push_str(rest);
    out
}

fn convert_img(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<img") {
        let after = &rest[start + 4..];
        if !after.starts_with(['>', ' ', '\t', '\r', '\n', '/']) {
            out.push_str(&rest[..start + 4]);
            rest = after;
            continue;
        }
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        let tag = &rest[start..start + end + 1];
        out.push_str(&rest[..start]);
        if let Some(src) = attribute(tag, "src") {
            out.push_str(&format!("![]({src})"));
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

fn convert_tables(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<table") {
        let Some(close) = rest[start..].find("</table>") else {
            break;
        };
        let close = start + close;
        out.push_str(&rest[..start]);
        let table = &rest[start..close + "</table>".len()];
        let mut rows = Vec::new();
        let mut body = table;
        while let Some(row_start) = body.find("<tr") {
            let Some(row_end) = body[row_start..].find("</tr>") else {
                break;
            };
            let row = &body[row_start..row_start + row_end];
            let mut cells = Vec::new();
            let mut cell_rest = row;
            while let Some((cell_start, closing)) = first_cell_open(cell_rest) {
                let Some(cell_tag_end) = cell_rest[cell_start..].find('>') else {
                    break;
                };
                let after_open = cell_start + cell_tag_end + 1;
                let Some(cell_close) = cell_rest[after_open..].find(closing) else {
                    break;
                };
                let raw = strip_cdata(&cell_rest[after_open..after_open + cell_close]);
                let preserved = replace_open_tags(&raw, "br", BR_SENTINEL);
                cells.push(strip_tags(&preserved).trim().to_owned());
                cell_rest = &cell_rest[after_open + cell_close + closing.len()..];
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
            body = &body[row_start + row_end + 5..];
        }
        if let Some(header) = rows.first() {
            let mut lines = Vec::new();
            lines.push(format!("| {} |", header.join(" | ")));
            lines.push(format!("| {} |", vec!["---"; header.len()].join(" | ")));
            for row in rows.iter().skip(1) {
                let mut padded = row.clone();
                padded.resize(header.len(), String::new());
                lines.push(format!("| {} |", padded.join(" | ")));
            }
            out.push('\n');
            out.push_str(&lines.join("\n"));
            out.push('\n');
        }
        rest = &rest[close + "</table>".len()..];
    }
    out.push_str(rest);
    out
}

struct ListState {
    ordered: bool,
    next: usize,
    indent: String,
    child_indent: String,
}

fn convert_lists(input: &str) -> String {
    let mut out = String::new();
    let mut stack: Vec<ListState> = Vec::new();
    let mut item = String::new();
    let mut in_item = false;
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        if start > 0 {
            let text = &rest[..start];
            if in_item {
                item.push_str(text);
            } else {
                out.push_str(text);
            }
        }
        rest = &rest[start..];
        let Some(end) = rest.find('>') else {
            if in_item {
                item.push_str(rest);
            } else {
                out.push_str(rest);
            }
            rest = "";
            break;
        };
        let tag = &rest[..=end];
        let lower = tag.to_ascii_lowercase();
        if lower.starts_with("</li>") {
            finish_item(&mut out, &mut stack, &mut item, &mut in_item);
        } else if lower.starts_with("</ul>") || lower.starts_with("</ol>") {
            finish_item(&mut out, &mut stack, &mut item, &mut in_item);
            stack.pop();
        } else {
            let name = lower[1..]
                .split(|character: char| {
                    character.is_whitespace() || character == '/' || character == '>'
                })
                .next()
                .unwrap_or("");
            match name {
                "ul" | "ol" => {
                    finish_item(&mut out, &mut stack, &mut item, &mut in_item);
                    let indent = stack
                        .last()
                        .map(|list| list.child_indent.clone())
                        .unwrap_or_default();
                    let ordered = name == "ol";
                    let next = if ordered {
                        attribute(tag, "start")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                            .unwrap_or(1)
                    } else {
                        1
                    };
                    stack.push(ListState {
                        ordered,
                        next,
                        indent,
                        child_indent: String::new(),
                    });
                }
                "li" => {
                    in_item = true;
                    item.clear();
                }
                _ if in_item => item.push_str(tag),
                _ => out.push_str(tag),
            }
        }
        rest = &rest[end + 1..];
    }
    finish_item(&mut out, &mut stack, &mut item, &mut in_item);
    out.push_str(rest);
    out
}

fn finish_item(out: &mut String, stack: &mut [ListState], item: &mut String, in_item: &mut bool) {
    if *in_item && !item.trim().is_empty() {
        flush_item(out, stack, item);
    }
    item.clear();
    *in_item = false;
}

fn flush_item(out: &mut String, stack: &mut [ListState], item: &mut String) {
    let Some(list) = stack.last_mut() else {
        return;
    };
    let text = item_text(item);
    item.clear();
    let marker = if list.ordered {
        let marker = format!("{}. ", list.next);
        list.next += 1;
        marker
    } else {
        "- ".to_owned()
    };
    list.child_indent = format!("{}{}", list.indent, " ".repeat(marker.len()));
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("{}{}{}\n", list.indent, marker, text));
}

fn item_text(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            return out.trim().to_owned();
        };
        let tag = &rest[start + 1..start + end];
        let name = tag
            .trim_start_matches('/')
            .split(|character: char| character.is_whitespace() || character == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if name == "br" {
            out.push('\n');
        } else if name != "p" {
            out.push_str(&rest[start..=start + end]);
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out.trim().to_owned()
}

fn first_cell_open(input: &str) -> Option<(usize, &'static str)> {
    let mut found: Option<(usize, &'static str)> = None;
    for (tag, closing) in [("<td", "</td>"), ("<th", "</th>")] {
        let mut from = 0;
        while let Some(relative) = input[from..].find(tag) {
            let at = from + relative;
            let next = input.as_bytes().get(at + tag.len()).copied();
            if next.is_some_and(|byte| byte == b'>' || byte == b'/' || byte.is_ascii_whitespace()) {
                if found.is_none_or(|(best, _)| at < best) {
                    found = Some((at, closing));
                }
                break;
            }
            from = at + 1;
        }
    }
    found
}

fn is_confluence_tag(after: &str) -> bool {
    let body = if let Some(rest) = after.strip_prefix("</") {
        rest
    } else if let Some(rest) = after.strip_prefix('<') {
        rest
    } else {
        return false;
    };
    body.starts_with("ac:") || body.starts_with("ri:")
}

fn convert_residual_elements(input: &str, unknown: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some(pos) = rest.find('<') {
        let after = &rest[pos..];
        if !is_confluence_tag(after) {
            out.push_str(&rest[..pos + 1]);
            rest = &after[1..];
            continue;
        }
        out.push_str(&rest[..pos]);
        let Some(tag_end) = find_tag_end(after, 1) else {
            out.push_str(after);
            return out;
        };
        let original = &after[..=tag_end];
        let inner_start = tag_end + 1;
        if original.starts_with("</") {
            rest = &after[inner_start..];
            continue;
        }
        let body = &original[1..];
        let name_end = body
            .find(|character: char| {
                character.is_whitespace() || character == '/' || character == '>'
            })
            .unwrap_or(body.len());
        let name = body[..name_end].to_ascii_lowercase();
        if name == "ac:adf-attribute" {
            if original.trim_end().ends_with("/>") {
                rest = &after[inner_start..];
            } else {
                let close_tag = format!("</{name}>");
                if let Some(close_rel) = find_outside_cdata(&after[inner_start..], &close_tag) {
                    rest = &after[inner_start + close_rel + close_tag.len()..];
                } else {
                    rest = &after[inner_start..];
                }
            }
            continue;
        }
        if original.trim_end().ends_with("/>") {
            note_element(&name, unknown, &mut out);
            rest = &after[inner_start..];
            continue;
        }
        let close_tag = format!("</{name}>");
        let Some(close_rel) = find_outside_cdata(&after[inner_start..], &close_tag) else {
            note_element(&name, unknown, &mut out);
            rest = &after[inner_start..];
            continue;
        };
        let inner = &after[inner_start..inner_start + close_rel];
        let visible = unescape_html(&strip_tags(&strip_cdata(inner)));
        if visible.trim().is_empty() {
            note_element(&name, unknown, &mut out);
        } else {
            out.push_str(&convert_residual_elements(inner, unknown));
        }
        rest = &after[inner_start + close_rel + close_tag.len()..];
    }
    out.push_str(rest);
    out
}

fn note_element(name: &str, unknown: &mut Vec<String>, out: &mut String) {
    unknown.push(name.to_owned());
    out.push_str(&format!("\n> _[Confluence macro not converted: {name}]_\n"));
}

fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            return out;
        };
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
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
