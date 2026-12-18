//! Selected project branch templates, resolved without a second grammar.

use kontor_core::branch::{BranchType, ProjectBranchRules};
use serde_yaml_ng::Value;

pub(crate) fn parse(text: &str) -> Result<Option<ProjectBranchRules>, &'static str> {
    let value: Value = serde_yaml_ng::from_str(text).map_err(|_| "invalid project.branch YAML")?;
    let Some(branch) = value
        .get("project")
        .and_then(|project| project.get("branch"))
    else {
        // Old published bundles without a project block keep their exact bytes.
        return Ok(None);
    };
    let branch = branch.as_mapping().ok_or("invalid project.branch")?;
    if branch.keys().any(|key| {
        !matches!(
            key.as_str(),
            Some("types" | "pattern" | "commit_pattern" | "display_order")
        )
    }) {
        return Err("unknown project.branch field");
    }
    let rules = ProjectBranchRules {
        project_key: value["project"]["key"]
            .as_str()
            .ok_or("invalid project.key")?
            .to_owned(),
        types: branch
            .get("types")
            .and_then(Value::as_sequence)
            .ok_or("invalid or missing project.branch.types")?
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .and_then(|text| BranchType::parse(text).ok())
                    .ok_or("invalid project.branch.types")
            })
            .collect::<Result<_, _>>()?,
        pattern: branch
            .get("pattern")
            .and_then(Value::as_str)
            .ok_or("invalid or missing project.branch.pattern")?
            .to_owned(),
        commit_pattern: branch
            .get("commit_pattern")
            .and_then(Value::as_str)
            .ok_or("invalid or missing project.branch.commit_pattern")?
            .to_owned(),
    };
    rules.validate()?;
    display_order(branch)?;
    Ok(Some(rules))
}

/// The optional `display_order`: the order a project CLI lists branch types
/// in. It must be a permutation of `types` and is checked, then dropped: the
/// rules keep `types` in their authored order, which stays the grammar.
fn display_order(branch: &serde_yaml_ng::Mapping) -> Result<(), &'static str> {
    const INVALID: &str =
        "project.branch.display_order must be a permutation of project.branch.types";
    let Some(order) = branch.get("display_order") else {
        return Ok(());
    };
    let texts = |value: &Value| -> Option<Vec<String>> {
        let mut texts = value
            .as_sequence()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        texts.sort_unstable();
        Some(texts)
    };
    match (texts(order), branch.get("types").and_then(texts)) {
        (Some(order), Some(types)) if order == types => Ok(()),
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    const INVALID: &str =
        "project.branch.display_order must be a permutation of project.branch.types";

    fn entry(extra: &str) -> String {
        format!(
            "project:\n  key: EXM\n  branch:\n    types: [feat, fix, chore]\n    pattern: '^(feat|fix|chore)/<KEY>-<number>-<slug>$'\n    commit_pattern: '^<KEY>-<number> <summary>$'\n{extra}"
        )
    }

    #[test]
    fn a_display_order_is_a_checked_permutation_that_changes_no_rule() {
        let rules = parse(&entry("")).unwrap().unwrap();
        let authored = ["feat", "fix", "chore"];
        assert!(rules.types.iter().map(|kind| kind.as_str()).eq(authored));
        for order in [
            "[chore, feat, fix]",
            "[feat, fix, chore]",
            "[fix, chore, feat]",
        ] {
            let ordered = parse(&entry(&format!("    display_order: {order}\n")));
            assert_eq!(ordered, Ok(Some(rules.clone())), "{order}");
        }
        for order in [
            "[chore, feat]",
            "[chore, feat, fix, docs]",
            "[chore, feat, feat]",
            "[feat, fix, chore, feat]",
            "[feat, fix, chore, chore, fix]",
            "[chore, feat, Fix]",
            "[chore, feat, 7]",
            "[chore, feat, null]",
            "[chore, feat, [fix]]",
            "[]",
            "chore",
            "null",
            "{feat: 1}",
        ] {
            let ordered = parse(&entry(&format!("    display_order: {order}\n")));
            assert_eq!(ordered, Err(INVALID), "{order}");
        }
        let unknown = parse(&entry("    display_orders: [chore, feat, fix]\n"));
        assert_eq!(unknown, Err("unknown project.branch field"));
        let invalid_types = entry("").replace("[feat, fix, chore]", "[feat, fix, fix]");
        let both = parse(&format!(
            "{invalid_types}    display_order: [feat, fix, fix]\n"
        ));
        assert_eq!(both, Err("invalid project.branch.types"));
    }
}
