//! Keep generated Markdown code away from the HTML tag stripping stage.

const OPEN: char = '\u{e000}';
const CLOSE: char = '\u{e001}';

fn sentinel(index: usize) -> String {
    format!("{OPEN}{index}{CLOSE}")
}

pub(super) fn protect_fences(text: &str) -> (String, Vec<String>) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::new();
    let mut saved = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if lines[index].trim_start().starts_with("```") {
            let mut end = index + 1;
            while end < lines.len() && !lines[end].trim_start().starts_with("```") {
                end += 1;
            }
            if end < lines.len() {
                let block = lines[index..=end].concat();
                let token = sentinel(saved.len());
                saved.push(block);
                out.push_str(&token);
                if !lines[end].ends_with('\n') {
                    out.push('\n');
                }
                index = end + 1;
                continue;
            }
        }
        out.push_str(lines[index]);
        index += 1;
    }
    (out, saved)
}

pub(super) fn protect_inline(text: &str, saved: &mut Vec<String>) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'`' {
            let next = text[index..]
                .find('`')
                .map_or(text.len(), |offset| index + offset);
            out.push_str(&text[index..next]);
            index = next;
            continue;
        }
        let run_end = bytes[index..]
            .iter()
            .position(|byte| *byte != b'`')
            .map_or(bytes.len(), |offset| index + offset);
        let fence = &text[index..run_end];
        if let Some(close) = text[run_end..].find(fence) {
            let end = run_end + close + fence.len();
            let token = sentinel(saved.len());
            saved.push(text[index..end].to_owned());
            out.push_str(&token);
            index = end;
        } else {
            out.push_str(&text[index..run_end]);
            index = run_end;
        }
    }
    out
}

pub(super) fn restore(text: &str, saved: &[String]) -> String {
    let mut out = text.to_owned();
    for (index, block) in saved.iter().enumerate() {
        out = out.replace(&sentinel(index), block);
    }
    out
}
