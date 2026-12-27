//! Concurrent `kontor worktree add`: rollback removes only what its own run made.

#[path = "git_branch_support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use support::*;

fn server_with_101() -> JiraServer {
    JiraServer::start(vec![jira_issue(
        101,
        "EXM-101",
        "Bug",
        "Fix the login crash",
        "2026-01-03T10:00:00.000Z",
        &["backend"],
    )])
}

fn add_command(
    fixture: &Fixture,
    module: &Path,
    module_path: &str,
    wrapper: &Path,
    site: &str,
) -> std::process::Command {
    let mut command = fixture.command(module);
    fixture.with_jira(&mut command, site);
    command
        .env("PATH", path_with_wrapper(wrapper))
        .arg("worktree")
        .args(["add", "EXM-101", "--mod", module_path])
        .arg("--config-dir")
        .arg(&fixture.config)
        .arg("--project-root")
        .arg(&fixture.root);
    command
}

fn worktree_target(fixture: &Fixture) -> PathBuf {
    fixture.root.join(".worktrees/exm-101/one")
}

const BRANCH: &str = "refs/heads/fix/EXM-101-fix-the-login-crash";

#[test]
fn race_before_branch_creation_keeps_first_runs_worktree() {
    let server = server_with_101();
    let fixture = Fixture::new_with_site(&["shared/one"], Some(&server.url));
    let module = fixture.module("shared/one");
    let target = worktree_target(&fixture);
    let mark = fixture.temp.path().join("race-mark");
    let first_out = fixture.temp.path().join("first.out");
    let first_rc = fixture.temp.path().join("first.rc");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "branch" and "--no-track" in args and not os.path.exists(os.environ["KONTOR_RACE_MARK"]):
    open(os.environ["KONTOR_RACE_MARK"], "w").write("1")
    first_args = [
        os.environ["KONTOR_RACE_BIN"], "worktree", "add", "EXM-101",
        "--mod", "shared/one",
        "--config-dir", os.environ["KONTOR_RACE_CONFIG"],
        "--project-root", os.environ["KONTOR_RACE_ROOT"],
    ]
    env = os.environ.copy()
    # Git children have JIRA_* stripped by kontor; the nested add needs the
    # fixture's synthetic credentials to reach its local Jira stand-in.
    env["JIRA_EMAIL"] = "jira-person@example.invalid"
    env["JIRA_API_TOKEN"] = "secret-token"
    with open(os.environ["KONTOR_RACE_OUT"], "w") as out:
        rc = subprocess.run(
            first_args,
            cwd=os.environ["KONTOR_RACE_CWD"],
            env=env,
            stdout=out,
            stderr=subprocess.STDOUT,
        ).returncode
    open(os.environ["KONTOR_RACE_RC"], "w").write(str(rc))
"#,
    );
    let output: Output = add_command(&fixture, &module, "shared/one", &wrapper, &server.url)
        .env("KONTOR_RACE_MARK", &mark)
        .env("KONTOR_RACE_BIN", binary())
        .env("KONTOR_RACE_CONFIG", &fixture.config)
        .env("KONTOR_RACE_ROOT", &fixture.root)
        .env("KONTOR_RACE_CWD", &module)
        .env("KONTOR_RACE_OUT", &first_out)
        .env("KONTOR_RACE_RC", &first_rc)
        .output()
        .unwrap();
    let first_text = fs::read_to_string(&first_out).unwrap_or_default();
    assert_eq!(
        fs::read_to_string(&first_rc).unwrap_or_default(),
        "0",
        "first run failed: {first_text}"
    );
    assert!(first_text.contains("Worktree ready"), "{first_text}");
    assert!(
        target.is_dir(),
        "first worktree removed: {}",
        combined(&output)
    );
    assert!(target.join("tracked.txt").is_file());
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(
        git_try(&module, &["show-ref", "--verify", "--quiet", BRANCH])
            .status
            .success(),
        "first run branch removed: {text}"
    );
    let listed = git(&module, &["worktree", "list", "--porcelain"]);
    let recorded = target.canonicalize().unwrap();
    assert!(
        listed.contains(&format!("worktree {}", recorded.display())),
        "first run record removed: {listed}"
    );
}

#[test]
fn race_before_folder_claim_keeps_foreign_folder_and_removes_own_branch() {
    let server = server_with_101();
    let fixture = Fixture::new_with_site(&["shared/25"], Some(&server.url));
    let module = fixture.module("shared/25");
    let target = fixture.root.join(".worktrees/exm-101/25");
    let mark = fixture.temp.path().join("folder-race-mark");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "branch" and "--no-track" in args and not os.path.exists(os.environ["KONTOR_RACE_MARK"]):
    open(os.environ["KONTOR_RACE_MARK"], "w").write("1")
    target = os.environ["KONTOR_RACE_TARGET"]
    os.makedirs(target, exist_ok=True)
    with open(os.path.join(target, "from-other.txt"), "w") as kept:
        kept.write("keep\n")
"#,
    );
    let mut command = add_command(&fixture, &module, "shared/25", &wrapper, &server.url);
    let output = command
        .env("KONTOR_RACE_MARK", &mark)
        .env("KONTOR_RACE_TARGET", &target)
        .output()
        .unwrap();
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("already exists"), "{text}");
    assert_eq!(
        fs::read_to_string(target.join("from-other.txt")).unwrap(),
        "keep\n"
    );
    assert!(
        !git_try(&module, &["show-ref", "--verify", "--quiet", BRANCH])
            .status
            .success(),
        "rollback kept its own created branch: {text}"
    );
    let listed = git(&module, &["worktree", "list", "--porcelain"]);
    assert!(
        !listed.contains(&format!("worktree {}", target.display())),
        "failed add registered a worktree: {listed}"
    );
}

fn assert_foreign_worktree_is_left_alone(detached: bool) {
    let server = server_with_101();
    let fixture = Fixture::new_with_site(&["shared/25"], Some(&server.url));
    let module = fixture.module("shared/25");
    let target = fixture.root.join(".worktrees/exm-101/25");
    if !detached {
        git(&module, &["checkout", "-q", "-b", "case/foreign"]);
        fs::write(module.join("foreign.txt"), "foreign\n").unwrap();
        git(&module, &["add", "foreign.txt"]);
        git(&module, &["commit", "-qm", "foreign worktree"]);
        git(&module, &["checkout", "-q", "master"]);
    }
    let mark = fixture.temp.path().join("foreign-target-mark");
    let wrapper = install_wrapper(
        &fixture,
        r#"
if cmd == "worktree" and "add" in args and not os.path.exists(os.environ["KONTOR_RACE_MARK"]):
    open(os.environ["KONTOR_RACE_MARK"], "w").write("1")
    module = os.environ["KONTOR_RACE_MODULE"]
    target = os.environ["KONTOR_RACE_TARGET"]
    if os.environ["KONTOR_RACE_DETACHED"] == "1":
        subprocess.run(
            [REAL, "-C", module, "worktree", "add", "--detach", target, "HEAD"],
            check=True,
        )
        with open(os.path.join(target, "foreign.txt"), "w") as kept:
            kept.write("foreign\n")
    else:
        subprocess.run(
            [REAL, "-C", module, "worktree", "add", target, "case/foreign"],
            check=True,
        )
"#,
    );
    let output = add_command(&fixture, &module, "shared/25", &wrapper, &server.url)
        .env("KONTOR_RACE_MARK", &mark)
        .env("KONTOR_RACE_MODULE", &module)
        .env("KONTOR_RACE_TARGET", &target)
        .env("KONTOR_RACE_DETACHED", if detached { "1" } else { "0" })
        .output()
        .unwrap();
    let text = combined(&output);
    assert_ne!(output.status.code(), Some(0), "{text}");
    assert!(target.is_dir(), "foreign worktree folder removed: {text}");
    assert_eq!(
        fs::read_to_string(target.join("foreign.txt")).unwrap(),
        "foreign\n",
        "foreign file changed: {text}"
    );
    let recorded = target.canonicalize().unwrap();
    let listed = git(&module, &["worktree", "list", "--porcelain"]);
    let block = listed
        .split("\n\n")
        .find(|block| {
            block
                .lines()
                .any(|line| line == format!("worktree {}", recorded.display()))
        })
        .unwrap_or_else(|| panic!("foreign worktree record removed: {listed}\n{text}"));
    if detached {
        assert!(
            !block.lines().any(|line| line.starts_with("branch ")),
            "detached record changed: {block}"
        );
        assert!(
            !git_try(&target, &["symbolic-ref", "-q", "--short", "HEAD"])
                .status
                .success(),
            "detached foreign worktree changed: {text}"
        );
    } else {
        assert!(
            block.contains("branch refs/heads/case/foreign"),
            "foreign branch changed: {block}"
        );
        assert_eq!(
            git(&target, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "case/foreign"
        );
    }
    assert!(
        !git_try(&module, &["show-ref", "--verify", "--quiet", BRANCH])
            .status
            .success(),
        "rollback kept this run's own branch: {text}"
    );
}

#[test]
fn race_foreign_worktree_with_branch_at_target_is_left_alone() {
    assert_foreign_worktree_is_left_alone(false);
}

#[test]
fn race_foreign_detached_worktree_at_target_is_left_alone() {
    assert_foreign_worktree_is_left_alone(true);
}
