//! Local Git inspection reads exactly the selected project and grants no authority.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;

const CONFIG: &str = "schema_version: 1
project:
  key: ICE
  tracker: {project_key: ICE, key_pattern: '^ICE-[0-9]+$', credential_alias: private-marker}
  forge: {base_branch: stable/v2, repositories: [example/ice-repo]}
  resource_roots: {modules: example/ice-repo}
  worktree_layout: 'trees/tasks/<key-slug>/<module>'
  check_runs: [ice/build, ice/publication]
  branch:
    types: [fix, docs]
    display_order: [docs, fix]
    pattern: '^(fix|docs)/ICE-<number>-<slug>$'
    commit_pattern: '^ICE-<number> <summary>$'
";

fn project(text: &str) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("orchestration");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("orchestration.yml"), text).unwrap();
    root
}

fn policy(root: &Path, arguments: &[&str], exit: i32) -> Value {
    let output = Command::cargo_bin("kontor")
        .expect("the kontor binary")
        .env_remove("KONTOR_STATE_ROOT")
        .env("KONTOR_CONFIG_DIR", root.join("unused"))
        .args(["--tier", "observer", "git-policy", "--config-dir"])
        .arg(root)
        .args(arguments)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!value.to_string().contains("private-marker"));
    if exit == 0 {
        assert_eq!(value["status"], 200);
        assert_eq!(value["body"]["publication_authority"], false);
    } else {
        assert_eq!(value["dispatched"], false);
        assert_eq!(value["code"], "invalid_request");
    }
    value
}

#[test]
fn cli_alias_is_accepted_and_unknown_cli_keys_are_refused() {
    let with_alias = project(&format!(
        "{CONFIG}  cli:\n    command: example\n    verbs: [git]\n    alias: demo\n"
    ));
    let selected = policy(with_alias.path(), &[], 0);
    assert_eq!(selected["body"]["project_key"], "ICE");
    let unknown = project(&format!(
        "{CONFIG}  cli:\n    command: example\n    verbs: [git]\n    extra: true\n"
    ));
    let refused = policy(unknown.path(), &[], 2);
    assert_eq!(refused["rule"], "unknown project.cli field");
    let unsafe_alias = project(&format!(
        "{CONFIG}  cli:\n    command: example\n    verbs: [git]\n    alias: kontor\n"
    ));
    let refused = policy(unsafe_alias.path(), &[], 2);
    assert_eq!(refused["rule"], "invalid project.cli.alias");
}

#[test]
fn template_and_literal_projects_keep_distinct_defaults_and_allowed_types() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/examples");
    let args = [
        "--branch",
        "feat/EXM-1-add-feature",
        "--commit-subject",
        "EXM-1 Add feature",
    ];
    let result = policy(&example, &args, 0);
    let body = &result["body"];
    assert_eq!(body["project_key"], "EXM");
    assert_eq!(body["base_branch"], "main");
    assert_eq!(body["repository_root_alias"], "example-project");
    assert_eq!(body["worktree_root"], ".worktrees");
    assert_eq!(body["check_runs"], json!(["publication-branch-title"]));
    assert_eq!(body["branch_key"], "EXM-1");
    assert_eq!(body["commit_key"], "EXM-1");
    assert_eq!(body["display_order"], body["branch_types"]);
    let root = project(CONFIG);
    let selected = policy(root.path(), &[], 0);
    let body = &selected["body"];
    assert_eq!(body["project_key"], "ICE");
    assert_eq!(body["key_prefix"], "ICE-");
    assert_eq!(body["repository_root_alias"], "ice-repo");
    assert_eq!(body["worktree_layout"], "trees/tasks/<key-slug>/<module>");
    assert_eq!(body["worktree_root"], "trees/tasks");
    assert_eq!(body["check_runs"], json!(["ice/build", "ice/publication"]));
    assert_eq!(body["branch_prefixes"], json!(["fix/", "docs/"]));
    assert_eq!(body["base_branch"], "stable/v2");
    assert_eq!(
        body["protected_branches"],
        json!(["main", "master", "stable/v2"])
    );
    assert_eq!(body["branch_types"], json!(["fix", "docs"]));
    assert_eq!(body["display_order"], json!(["docs", "fix"]));
    assert_eq!(body["commit_pattern"], "^ICE-<number> <summary>$");
    assert_eq!(body["branch_key"], Value::Null);
    assert_eq!(
        policy(root.path(), &["--branch", "docs/ICE-2-note"], 0)["body"]["branch_key"],
        "ICE-2"
    );
    assert_eq!(
        policy(root.path(), &["--commit-subject", "ICE-3 Update"], 0)["body"]["commit_key"],
        "ICE-3"
    );
}

#[test]
fn refuses_protected_branches_wrong_projects_and_mismatched_subjects() {
    let root = project(CONFIG);
    for branch in ["stable/v2", "main", "master"] {
        assert_eq!(
            policy(root.path(), &["--branch", branch], 2)["rule"],
            "protected_branch"
        );
    }
    for branch in [
        "feat/ICE-1-add",
        "fix/EXM-2-note",
        "fix/ICE-02-note",
        "releases/v1.2.3",
    ] {
        policy(root.path(), &["--branch", branch], 2);
    }
    for subject in [
        "EXM-1 Test",
        "ICE-2 private-marker",
        "ICE-1  Extra",
        "ICE-1 ",
        "ICE-1 X\nY",
    ] {
        policy(
            root.path(),
            &["--branch", "fix/ICE-1-add", "--commit-subject", subject],
            2,
        );
    }
}

#[test]
fn malformed_policy_refuses_before_reporting_a_valid_branch() {
    for (needle, replacement) in [
        ("schema_version: 1", "schema_version: 2"),
        ("project_key: ICE", "project_key: EXM"),
        ("^ICE-[0-9]+$", "^EXM-[0-9]+$"),
        ("^ICE-[0-9]+$", ".*"),
        ("stable/v2", "HEAD"),
        ("stable/v2", "../other"),
        ("ice-repo", "all"),
        ("modules: example/ice-repo", "modules: other/ice-repo"),
        ("trees/tasks/", "../tasks/"),
        ("ice/build", "ice/publication"),
        ("[docs, fix]", "[fix, fix]"),
        ("[fix, docs]", "[fix, bogus]"),
        ("fix|docs", "fix|feat"),
        ("^ICE-<number>", "^OTHER-<number>"),
        ("commit_pattern:", "private-marker:"),
    ] {
        let root = project(&CONFIG.replace(needle, replacement));
        policy(root.path(), &["--branch", "fix/ICE-1-add"], 2);
    }
}

#[cfg(unix)]
#[test]
fn an_entry_outside_the_selected_folder_is_never_used() {
    let other = project(CONFIG);
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(
        other.path().join("orchestration"),
        root.path().join("orchestration"),
    )
    .unwrap();
    policy(root.path(), &[], 2);
}

const CATALOG: &str = "version: 1
defaults: {branch: develop}
modules:
  - {path: packages/lib, url: 'https://example.invalid/team/ice-lib.git', branch: release/v3}
  - {path: apps/web, url: 'git@example.invalid:team/ice-web.git'}
";

const PREVIEW: [&str; 6] = [
    "--ticket",
    "ICE-72",
    "--branch-type",
    "fix",
    "--summary",
    "Repair cold-start setup",
];

const TOOLING: &str = "schema_version: 1
git:
  commit_types: [feat, style]
  subject_max_length: 28
  ai_subject_max_length: 19
  hook_subject_max_length: 32
  summary_initial: uppercase_ascii
";

#[test]
fn checkpoint_settings_are_opt_in_and_project_specific() {
    let root = project(CONFIG);
    let file = root.path().join("orchestration/tooling.yml");
    let standalone = ["--commit-subject", "feat: Add feature"];
    for content in [None, Some("schema_version: 1\n")] {
        if let Some(text) = content {
            fs::write(&file, text).unwrap();
        }
        assert!(policy(root.path(), &PREVIEW, 0)["body"]["git"].is_null());
        policy(root.path(), &["--commit-subject", "ICE-1 legacy."], 0);
        policy(root.path(), &standalone, 2);
    }
    fs::write(&file, TOOLING).unwrap();
    let result = policy(root.path(), &standalone, 0);
    assert!(result["body"]["commit_key"].is_null());
    assert_eq!(
        result["body"]["git"],
        json!({
            "commit_types": ["feat", "style"], "summary_initial": "uppercase_ascii",
            "subject_max_length": 28, "ai_subject_max_length": 19, "hook_subject_max_length": 32,
        })
    );
    policy(root.path(), &["--branch", "fix/ICE-1-title"], 0);
    for (subject, exit) in [
        ("ICE-1 Title", 0),
        ("feat: ICE-1 Add feature", 0),
        ("style!(a-2): ICE-1 Title", 0),
        ("feat: Add feature", 2),
        ("feat: ICE-10 Add feature", 2),
        ("feat: EXM-1 Add", 2),
        ("feat(UI): ICE-1 Add", 2),
        ("fix: ICE-1 Add", 2),
        ("ICE-1 update", 2),
        ("feat: ICE-1 title", 0),
        ("feat: ICE-1 Title.", 2),
        ("ICE-1 Title.", 2),
        ("feat(a)!: ICE-1 Add", 2),
    ] {
        policy(
            root.path(),
            &["--branch", "fix/ICE-1-title", "--commit-subject", subject],
            exit,
        );
    }
    for subject in ["style: add", "style: Åpne", "feat:  Add", "feat: Add\nMore"] {
        policy(root.path(), &["--commit-subject", subject], 2);
    }
    fs::write(&file, TOOLING.replace("style", "audit")).unwrap();
    policy(root.path(), &["--commit-subject", "audit: Check data"], 0);
    policy(root.path(), &["--commit-subject", "style: Check data"], 2);
}

#[test]
fn final_preview_and_direct_input_share_capitalization_and_character_limits() {
    let root = project(CONFIG);
    let file = root.path().join("orchestration/tooling.yml");
    fs::write(&file, TOOLING).unwrap();
    let mut args = PREVIEW;
    policy(root.path(), &args, 2);
    args[5] = "Title.";
    policy(root.path(), &args, 2);
    args[5] = "lowercase";
    policy(root.path(), &args, 2);
    fs::write(&file, TOOLING.replace("uppercase_ascii", "any")).unwrap();
    policy(root.path(), &args, 0);
    for (count, exit) in [(21, 0), (22, 2)] {
        let summary = "ø".repeat(count);
        let mut args = PREVIEW;
        args[5] = &summary;
        policy(root.path(), &args, exit);
        policy(
            root.path(),
            &["--commit-subject", &format!("ICE-72 {summary}")],
            exit,
        );
    }
}

#[test]
fn malformed_checkpoint_settings_never_disable_checks() {
    let root = project(CONFIG);
    for (from, to) in [
        ("[feat, style]", "[]"),
        ("feat, style", "feat, feat"),
        ("feat, style", "Feat"),
        ("feat, style", "aé"),
        ("feat, style", "feat!"),
        ("feat, style", "feat, 3"),
        (": 28", ": 0"),
        (": 19", ": -1"),
        (": 32", ": true"),
        ("uppercase_ascii", "other"),
        ("git:", "git:\n  private-marker: 1"),
        ("  subject_max_length: 28\n", ""),
    ] {
        fs::write(
            root.path().join("orchestration/tooling.yml"),
            TOOLING.replace(from, to),
        )
        .unwrap();
        policy(root.path(), &[], 2);
    }
}

#[cfg(unix)]
#[test]
fn external_or_dangling_tooling_files_are_not_missing_settings() {
    let root = project(CONFIG);
    let other = tempfile::tempdir().unwrap();
    let target = other.path().join("tooling.yml");
    std::os::unix::fs::symlink(&target, root.path().join("orchestration/tooling.yml")).unwrap();
    policy(root.path(), &[], 2);
    fs::write(target, TOOLING).unwrap();
    policy(root.path(), &[], 2);
}

#[test]
fn preview_uses_the_selected_root_catalog_and_module_base_in_order() {
    let config = project(CONFIG);
    let root = config.path();
    let outside = tempfile::tempdir().unwrap();
    let catalog = outside.path().join("modules.yml");
    let path = catalog.to_str().unwrap();
    fs::write(&catalog, CATALOG).unwrap();
    let result = policy(root, &PREVIEW, 0);
    assert_eq!(
        result["body"]["preview"],
        json!({
            "branch": "fix/ICE-72-repair-cold-start-setup",
            "commit_subject": "ICE-72 Repair cold-start setup",
            "base_branch": "stable/v2",
            "module": "ice-repo",
            "worktree": "trees/tasks/ice-72/ice-repo",
            "tracker_verified": false,
        })
    );
    let mut args = PREVIEW.to_vec();
    args.extend(["--catalog", path, "--module", "ice-lib"]);
    let module = policy(root, &args, 0);
    let body = &module["body"];
    assert_eq!(body["preview"]["base_branch"], "release/v3");
    assert_eq!(body["preview"]["worktree"], "trees/tasks/ice-72/lib");
    assert_eq!(body["modules"]["ice-lib"]["path"], "packages/lib");
    assert_eq!(body["modules"]["ice-web"]["base_branch"], "develop");
    assert_eq!(fs::read_to_string(&catalog).unwrap(), CATALOG);
    assert!(!root.join("trees").exists());
    fs::write(
        &catalog,
        CATALOG.replace("defaults: {branch: develop}\n", ""),
    )
    .unwrap();
    let selected = policy(root, &["--catalog", path], 0);
    assert_eq!(
        selected["body"]["modules"]["ice-web"]["base_branch"],
        "stable/v2"
    );
}

#[test]
fn preview_refuses_unselected_names_and_verification_arguments() {
    let config = project(CONFIG);
    for (index, value) in [(1, "EXM-72"), (3, "feat"), (5, "private-marker\nnext")] {
        let mut args = PREVIEW;
        args[index] = value;
        policy(config.path(), &args, 2);
    }
    for extra in [["--module", "missing"], ["--branch", "fix/ICE-72-branch"]] {
        let mut args = PREVIEW.to_vec();
        args.extend(extra);
        policy(config.path(), &args, 2);
    }
    policy(config.path(), &PREVIEW[..4], 2);
}

#[test]
fn unsafe_or_ambiguous_catalog_entries_never_produce_a_preview() {
    let config = project(CONFIG);
    let catalog = config.path().join("modules.yml");
    let mut args = PREVIEW.to_vec();
    args.extend(["--catalog", catalog.to_str().unwrap()]);
    for (from, to) in [
        ("ice-web.git", "ROOT.git"),
        ("ice-web.git", "ICE-REPO.git"),
        ("ice-web.git", "Ice-Lib.git"),
        ("ice-web.git", ".git"),
        ("apps/web", "../web"),
        ("apps/web", "PACKAGES/lib"),
        ("apps/web", "other/LIB"),
        ("apps/web", "other/ice-repo"),
        ("release/v3", "HEAD"),
        ("develop", "refs/../bad"),
    ] {
        fs::write(&catalog, CATALOG.replace(from, to)).unwrap();
        policy(config.path(), &args, 2);
    }
}

#[test]
fn publication_projection_matches_only_the_selected_key_base_and_canonical_types() {
    let config = project(CONFIG);
    let ci = config.path().join("publication-policy.json");
    let args = ["--publication-policy", ci.to_str().unwrap()];
    let expected = json!({
        "schema_version": 1, "project_key": "ICE", "default_branch": "stable/v2",
        "branch_types": ["fix", "docs"],
    });
    fs::write(&ci, expected.to_string()).unwrap();
    let matched = policy(config.path(), &args, 0);
    assert_eq!(matched["body"]["publication_policy_matches"], true);
    for (field, value) in [
        ("schema_version", json!(2)),
        ("project_key", json!("EXM")),
        ("default_branch", json!("main")),
        ("branch_types", json!(["docs", "fix"])),
    ] {
        let mut drifted = expected.clone();
        drifted[field] = value;
        fs::write(&ci, drifted.to_string()).unwrap();
        let refusal = policy(config.path(), &args, 2);
        assert_eq!(
            refusal["rule"],
            "CI publication policy differs from selected project"
        );
        assert_eq!(fs::read_to_string(&ci).unwrap(), drifted.to_string());
    }
}
