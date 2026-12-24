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
    render_node(&node, &[], true, true, &mut lines);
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
    lines: &mut Vec<String>,
) {
    let prefix = build_prefix(ancestors, is_root, is_last);
    lines.push(format!("{prefix}{}", node.label));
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
            lines,
        );
    }
}

fn build_prefix(ancestors: &[bool], is_root: bool, is_last: bool) -> String {
    let mut prefix = String::new();
    for &has_next in ancestors {
        prefix.push_str(if has_next { "│   " } else { "    " });
    }
    if !is_root {
        prefix.push_str(if is_last { "└── " } else { "├── " });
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
    let modules: Vec<serde_json::Value> = statuses
        .iter()
        .map(|status| {
            serde_json::json!({
                "ahead": status.ahead,
                "behind": status.behind,
                "branch": &status.branch,
                "counts": {
                    "?": status.untracked,
                    "D": status.deleted,
                    "M": status.modified,
                },
                "dangling": status.dangling,
                "dirty": status.dirty(),
                "files": &status.files,
                "missing": status.missing,
                "path": &status.path,
                "unpushed": status.unpushed,
            })
        })
        .collect();
    let mut text = serde_json::to_string(&serde_json::json!({
        "schemaVersion": 1,
        "modules": modules,
    }))
    .expect("status JSON is serializable");
    text.push('\n');
    text
}
