//! Human tree and schema-v1 JSON rendering.

use std::collections::HashMap;
use std::path::Path;

use super::status::RepoStatus;

pub(crate) fn render_tree(
    root: &Path,
    statuses: &[RepoStatus],
    root_alias: &str,
    full: bool,
    show_all: bool,
    width: usize,
) -> String {
    let mut visible: Vec<&RepoStatus> = statuses
        .iter()
        .filter(|status| show_all || status.actionable())
        .collect();
    visible.sort_by(|left, right| {
        right
            .unpushed
            .cmp(&left.unpushed)
            .then_with(|| right.dirty().cmp(&left.dirty()))
            .then_with(|| left.path.cmp(&right.path))
    });

    let root_status = statuses.iter().find(|status| status.path == ".");
    let branch = root_status.map_or("HEAD", |status| status.branch.as_str());
    let root_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let mut node = Node {
        label: format!("{root_name}  {branch}"),
        children: Vec::new(),
    };

    let mut domains: Vec<(String, Vec<Node>)> = Vec::new();
    let mut domain_index: HashMap<String, usize> = HashMap::new();
    for status in visible {
        let domain = if status.path == "." {
            "root".to_owned()
        } else {
            status
                .path
                .split_once('/')
                .map_or(status.path.clone(), |(first, _)| first.to_owned())
        };
        let index = match domain_index.get(&domain) {
            Some(index) => *index,
            None => {
                let index = domains.len();
                domain_index.insert(domain.clone(), index);
                domains.push((domain, Vec::new()));
                index
            }
        };
        let mut children = Vec::new();
        let limit = if full { usize::MAX } else { 20 };
        for line in status.files.iter().take(limit) {
            children.push(Node {
                label: line.clone(),
                children: Vec::new(),
            });
        }
        domains[index].1.push(Node {
            label: status_label(status, root_alias),
            children,
        });
    }
    for (domain, children) in domains {
        node.children.push(Node {
            label: format!("{domain}/"),
            children,
        });
    }

    let mut lines = Vec::new();
    render_node(&node, &[], true, true, width, &mut lines);
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

struct Node {
    label: String,
    children: Vec<Node>,
}

fn render_node(
    node: &Node,
    ancestors: &[bool],
    is_root: bool,
    is_last: bool,
    width: usize,
    lines: &mut Vec<String>,
) {
    let components = ancestors.len() + usize::from(!is_root);
    let occupied = components * 4;
    if width <= occupied {
        // Rich's line renderer drops labels with no remaining cell width,
        // and every descendant has even less room.
        return;
    }
    let available = width - occupied;
    let wrapped = wrap_text(&node.label, available);
    let first_prefix = build_prefix(ancestors, is_root, is_last, false);
    let continuation_prefix = build_prefix(ancestors, is_root, is_last, true);
    for (index, line) in wrapped.into_iter().enumerate() {
        let prefix = if index == 0 {
            &first_prefix
        } else {
            &continuation_prefix
        };
        lines.push(format!("{prefix}{line}"));
    }
    let child_ancestors = if is_root {
        ancestors.to_vec()
    } else {
        let mut next = ancestors.to_vec();
        next.push(!is_last);
        next
    };
    for (index, child) in node.children.iter().enumerate() {
        render_node(
            child,
            &child_ancestors,
            false,
            index + 1 == node.children.len(),
            width,
            lines,
        );
    }
}

fn build_prefix(ancestors: &[bool], is_root: bool, is_last: bool, continuation: bool) -> String {
    let mut prefix = String::new();
    for &has_next in ancestors {
        prefix.push_str(if has_next { "│   " } else { "    " });
    }
    if !is_root {
        if continuation {
            prefix.push_str(if is_last { "    " } else { "│   " });
        } else {
            prefix.push_str(if is_last { "└── " } else { "├── " });
        }
    }
    prefix
}

fn status_label(status: &RepoStatus, root_alias: &str) -> String {
    let name = if status.path == "." {
        root_alias.to_owned()
    } else {
        status
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&status.path)
            .to_owned()
    };
    if status.missing {
        return format!("{name}  missing");
    }
    let mut counts = Vec::new();
    if status.modified > 0 {
        counts.push(format!("M{}", status.modified));
    }
    if status.untracked > 0 {
        counts.push(format!("?{}", status.untracked));
    }
    if status.deleted > 0 {
        counts.push(format!("D{}", status.deleted));
    }
    if status.ahead > 0 {
        counts.push(format!("↑{}", status.ahead));
    }
    if status.behind > 0 {
        counts.push(format!("↓{}", status.behind));
    }
    if status.unpushed > 0 {
        counts.push(format!("↑{} unpushed", status.unpushed));
    }
    if status.dangling > 0 {
        counts.push(format!("⚠{} dangling", status.dangling));
    }
    let suffix = if counts.is_empty() {
        "  clean".to_owned()
    } else {
        format!("  {}", counts.join(" "))
    };
    format!("{name}  {}{suffix}", status.branch)
}

pub(crate) fn render_json(statuses: &[RepoStatus]) -> String {
    let mut out = String::from("{\"modules\": [");
    for (index, status) in statuses.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str("{\"ahead\": ");
        out.push_str(&status.ahead.to_string());
        out.push_str(", \"behind\": ");
        out.push_str(&status.behind.to_string());
        out.push_str(", \"branch\": ");
        out.push_str(&json_string(&status.branch));
        out.push_str(", \"counts\": {\"?\": ");
        out.push_str(&status.untracked.to_string());
        out.push_str(", \"D\": ");
        out.push_str(&status.deleted.to_string());
        out.push_str(", \"M\": ");
        out.push_str(&status.modified.to_string());
        out.push_str("}, \"dangling\": ");
        out.push_str(&status.dangling.to_string());
        out.push_str(", \"dirty\": ");
        out.push_str(if status.dirty() { "true" } else { "false" });
        out.push_str(", \"files\": [");
        for (file_index, file) in status.files.iter().enumerate() {
            if file_index > 0 {
                out.push_str(", ");
            }
            out.push_str(&json_string(file));
        }
        out.push_str("], \"missing\": ");
        out.push_str(if status.missing { "true" } else { "false" });
        out.push_str(", \"path\": ");
        out.push_str(&json_string(&status.path));
        out.push_str(", \"unpushed\": ");
        out.push_str(&status.unpushed.to_string());
        out.push('}');
    }
    out.push_str("], \"schemaVersion\": 1}\n");
    out
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if (character as u32) < 0x20 || (character as u32) >= 0x7f => {
                let mut units = [0u16; 2];
                for unit in character.encode_utf16(&mut units).iter() {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut result = Vec::new();
    for raw_line in text.split('\n') {
        let line = expand_tabs(raw_line);
        let offsets = divide_line(&line, width);
        let characters: Vec<char> = line.chars().collect();
        let mut previous = 0;
        for offset in offsets {
            if offset > previous && offset <= characters.len() {
                result.push(trim_line(
                    characters[previous..offset].iter().collect::<String>(),
                    width,
                ));
                previous = offset;
            }
        }
        result.push(trim_line(
            characters[previous..].iter().collect::<String>(),
            width,
        ));
    }
    result
}

fn trim_line(mut line: String, width: usize) -> String {
    let length = line.chars().count();
    if length > width {
        let excess = length - width;
        let first_whitespace = line.chars().position(char::is_whitespace).map(|start| {
            line.chars()
                .skip(start)
                .take_while(|c| c.is_whitespace())
                .count()
        });
        if let Some(whitespace_count) = first_whitespace {
            let crop = whitespace_count.min(excess);
            line = line.chars().take(length - crop).collect();
        }
    }
    let length = line.chars().count();
    if length > width {
        line = line.chars().take(width).collect();
    }
    line
}

fn expand_tabs(line: &str) -> String {
    if !line.contains('\t') {
        return line.to_owned();
    }
    let mut out = String::new();
    let mut column = 0usize;
    for character in line.chars() {
        if character == '\t' {
            let spaces = 8 - (column % 8);
            for _ in 0..spaces {
                out.push(' ');
            }
            column += spaces;
        } else {
            out.push(character);
            column += 1;
        }
    }
    out
}

fn divide_line(text: &str, width: usize) -> Vec<usize> {
    let characters: Vec<char> = text.chars().collect();
    let mut words: Vec<(usize, usize)> = Vec::new();
    let mut index = 0usize;
    while index < characters.len() {
        let start = index;
        while index < characters.len() && characters[index].is_whitespace() {
            index += 1;
        }
        if index >= characters.len() {
            break;
        }
        while index < characters.len() && !characters[index].is_whitespace() {
            index += 1;
        }
        while index < characters.len() && characters[index].is_whitespace() {
            index += 1;
        }
        words.push((start, index));
    }

    let mut breaks = Vec::new();
    let mut cell_offset: isize = 0;
    let width_signed = width as isize;
    for (start_index, end_index) in words {
        let word: Vec<char> = characters[start_index..end_index].to_vec();
        let trimmed_length = word
            .iter()
            .rev()
            .skip_while(|character| character.is_whitespace())
            .count();
        let remaining = width_signed - cell_offset;
        if remaining >= trimmed_length as isize {
            cell_offset += word.len() as isize;
        } else if trimmed_length > width {
            let folded = chop_cells(&word, width);
            let folded_count = folded.len();
            let mut start = start_index;
            for (position, line) in folded.into_iter().enumerate() {
                if start != 0 {
                    breaks.push(start);
                }
                if position + 1 == folded_count {
                    cell_offset = line.len() as isize;
                } else {
                    start += line.len();
                }
            }
        } else if cell_offset != 0 && start_index != 0 {
            breaks.push(start_index);
            cell_offset = word.len() as isize;
        }
    }
    breaks
}

fn chop_cells(word: &[char], width: usize) -> Vec<Vec<char>> {
    if word.is_empty() {
        return Vec::new();
    }
    word.chunks(width.max(1)).map(<[char]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_matches_word_boundaries_and_folds_long_paths() {
        let wrapped = wrap_text(
            " M some/path/that/is/long/xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            22,
        );
        assert_eq!(
            wrapped,
            [
                " M ",
                "some/path/that/is/long",
                "/xxxxxxxxxxxxxxxxxxxxx",
                "xxxxxxxxx"
            ]
        );
    }
}
