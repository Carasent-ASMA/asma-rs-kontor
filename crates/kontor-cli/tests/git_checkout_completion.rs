//! Branch completion for `kontor git checkout` through the completion protocol
//! and real zsh/fish completion functions.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use tempfile::TempDir;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

fn clean_environment(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    for name in [
        "KONTOR_CONFIG_DIR",
        "KONTOR_COMPLETE",
        "COMPLETE",
        "COLUMNS",
        "LINES",
    ] {
        command.env_remove(name);
    }
}

fn git_output(cwd: &Path, args: &[&str]) -> Output {
    let mut command = Command::new("git");
    clean_environment(&mut command);
    command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command.output().expect("git runs")
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = git_output(cwd, args);
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn init_repo(path: &Path, origin: Option<&Path>) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q", "-b", "master"]);
    git(path, &["config", "user.name", "Test"]);
    git(path, &["config", "user.email", "test@example.com"]);
    fs::write(path.join("tracked.txt"), "base\n").unwrap();
    git(path, &["add", "tracked.txt"]);
    git(path, &["commit", "-qm", "base"]);
    if let Some(origin) = origin {
        fs::create_dir_all(origin).unwrap();
        git(origin, &["init", "-q", "--bare", "-b", "master"]);
        git(
            path,
            &[
                "remote",
                "add",
                "origin",
                origin.to_str().expect("utf-8 origin"),
            ],
        );
        git(path, &["push", "-q", "-u", "origin", "master"]);
    }
}

struct Fixture {
    temp: TempDir,
    config: PathBuf,
    root: PathBuf,
    home: PathBuf,
    xdg: PathBuf,
}

impl Fixture {
    fn new(entries: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("example-work");
        init_repo(&root, Some(&temp.path().join("root-origin.git")));
        let mut catalog = String::from("version: 1\ndefaults:\n  branch: master\nmodules:\n");
        for path in entries {
            catalog.push_str(&format!(
                "  - path: {path}\n    url: git@example.invalid:example/{}.git\n",
                path.rsplit('/').next().unwrap()
            ));
        }
        fs::write(root.join("modules.yml"), catalog).unwrap();
        let mut ignore = vec![".worktrees/".to_owned(), "_tools/".to_owned()];
        for path in entries {
            ignore.push(format!("/{path}/"));
        }
        fs::write(root.join(".gitignore"), format!("{}\n", ignore.join("\n"))).unwrap();
        git(&root, &["add", ".gitignore", "modules.yml"]);
        git(&root, &["commit", "-qm", "workspace"]);
        git(&root, &["push", "-q", "origin", "master"]);

        let config = temp.path().join("config");
        fs::create_dir_all(config.join("orchestration")).unwrap();
        fs::write(
            config.join("orchestration/orchestration.yml"),
            "schema_version: 1\nproject:\n  key: EXM\n  repository_catalog: modules.yml\n  resource_roots:\n    modules: 'example-org/example-root'\n  worktree_layout: '.worktrees/<key-slug>/<module>'\n  forge:\n    base_branch: 'master'\n",
        )
        .unwrap();
        let home = temp.path().join("isolated-home");
        let xdg = temp.path().join("isolated-xdg");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&xdg).unwrap();
        Fixture {
            temp,
            config,
            root,
            home,
            xdg,
        }
    }

    fn module(&self, path: &str) -> PathBuf {
        let module = self.root.join(path);
        let origin = self
            .temp
            .path()
            .join(format!("{}.git", path.replace('/', "-")));
        init_repo(&module, Some(&origin));
        module
    }

    fn isolated(&self, command: &mut Command) {
        clean_environment(command);
        command
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.xdg)
            .env("XDG_STATE_HOME", self.temp.path().join("state"));
    }
}

fn add_branch(repo: &Path, name: &str) {
    git(repo, &["branch", name]);
}

fn add_remote_branch(repo: &Path, name: &str) {
    git(repo, &["branch", name]);
    git(repo, &["push", "-q", "origin", name]);
    git(repo, &["branch", "-D", name]);
}

fn run_completion(mut command: Command, shell: &str, words: &[&str]) -> Output {
    command.env("KONTOR_COMPLETE", shell);
    if shell == "zsh" {
        command.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string());
        command.env("_CLAP_IFS", "\n");
    }
    command.arg("--").args(words);
    command.output().unwrap()
}

fn candidates(output: &Output, shell: &str) -> Vec<String> {
    assert!(
        output.status.success(),
        "{shell} completion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{shell} completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            if shell == "zsh" {
                line.split_once(':')
                    .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
            } else {
                line.split_once('\t')
                    .map_or_else(|| line.to_owned(), |(value, _)| value.to_owned())
            }
        })
        .collect()
}

#[test]
fn completion_offers_local_and_remote_branches_for_the_chosen_repository_in_both_shells() {
    let fixture = Fixture::new(&["shared/one", "other/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("other/two");
    add_branch(&one, "develop");
    add_branch(&one, "feature/local");
    add_remote_branch(&one, "remote/topic");
    git(
        &one,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/master",
        ],
    );
    add_branch(&two, "only-two");

    for shell in ["zsh", "fish"] {
        // Explicit --repo choice from outside the workspace.
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        command.current_dir(fixture.temp.path());
        let config = fixture.config.to_string_lossy().into_owned();
        let root = fixture.root.to_string_lossy().into_owned();
        let words = [
            "kontor",
            "git",
            "--repo",
            "shared/one",
            "checkout",
            "--config-dir",
            &config,
            "--project-root",
            &root,
            "",
        ];
        let output = run_completion(command, shell, &words);
        let values = candidates(&output, shell);
        assert!(
            !values.iter().any(|value| value == "origin"),
            "{shell}: symbolic origin/HEAD leaked as branch: {values:?}"
        );
        for expected in ["develop", "feature/local", "remote/topic"] {
            assert!(
                values.iter().any(|value| value == expected),
                "{shell}: {values:?} missing local/remote branch {expected}"
            );
        }
        assert!(
            !values.iter().any(|value| value == "origin/develop"),
            "{shell}: remote prefix leaked into {values:?}"
        );
        assert!(
            !values.iter().any(|value| value == "only-two"),
            "{shell}: branch from another repository leaked into {values:?}"
        );

        // Prefix filtering through the same completion engine.
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        command.current_dir(fixture.temp.path());
        let prefix_words = [
            "kontor",
            "git",
            "--repo",
            "shared/one",
            "checkout",
            "--config-dir",
            &config,
            "--project-root",
            &root,
            "fe",
        ];
        let output = run_completion(command, shell, &prefix_words);
        let values = candidates(&output, shell);
        assert!(
            values.iter().any(|value| value == "feature/local"),
            "{shell}: {values:?}"
        );
        assert!(
            !values.iter().any(|value| value == "develop"),
            "{shell}: {values:?}"
        );

        // Repository chosen from the current folder, without --repo.
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        command.current_dir(&one);
        let cwd_words = ["kontor", "git", "checkout", "--config-dir", &config, ""];
        let output = run_completion(command, shell, &cwd_words);
        let values = candidates(&output, shell);
        for expected in ["develop", "feature/local", "remote/topic"] {
            assert!(
                values.iter().any(|value| value == expected),
                "{shell} cwd: {values:?} missing branch {expected}"
            );
        }
        assert!(
            !values.iter().any(|value| value == "only-two"),
            "{shell} cwd: {values:?}"
        );
    }
}

#[test]
fn completion_is_quiet_and_quick_without_config_repository_or_git() {
    let fixture = Fixture::new(&["shared/one"]);
    let _one = fixture.module("shared/one");

    for shell in ["zsh", "fish"] {
        // No config folder selection.
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        command.current_dir(fixture.temp.path());
        let started = Instant::now();
        let output = run_completion(command, shell, &["kontor", "git", "checkout", "de"]);
        assert_eq!(output.status.code(), Some(0), "{shell}: {output:?}");
        assert!(output.stdout.is_empty(), "{shell}: {:?}", output.stdout);
        assert!(output.stderr.is_empty(), "{shell}: {:?}", output.stderr);
        assert!(started.elapsed() < Duration::from_secs(3));

        // Config exists but no repository context (outside workspace, no --repo).
        let config = fixture.config.to_string_lossy().into_owned();
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        command.current_dir(fixture.temp.path());
        let started = Instant::now();
        let output = run_completion(
            command,
            shell,
            &["kontor", "git", "checkout", "--config-dir", &config, "de"],
        );
        assert_eq!(output.status.code(), Some(0), "{shell}: {output:?}");
        assert!(output.stdout.is_empty(), "{shell}: {:?}", output.stdout);
        assert!(output.stderr.is_empty(), "{shell}: {:?}", output.stderr);
        assert!(started.elapsed() < Duration::from_secs(3));

        // Git is missing from PATH.
        let no_git = fixture.temp.path().join("no-git-bin");
        fs::create_dir_all(&no_git).unwrap();
        let mut command = Command::new(binary());
        fixture.isolated(&mut command);
        command.current_dir(&fixture.root).env("PATH", &no_git);
        let started = Instant::now();
        let output = run_completion(
            command,
            shell,
            &[
                "kontor",
                "git",
                "--repo",
                "shared/one",
                "checkout",
                "--config-dir",
                &config,
                "de",
            ],
        );
        assert_eq!(output.status.code(), Some(0), "{shell}: {output:?}");
        assert!(output.stdout.is_empty(), "{shell}: {:?}", output.stdout);
        assert!(output.stderr.is_empty(), "{shell}: {:?}", output.stderr);
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}

fn shell_path(name: &str) -> Option<PathBuf> {
    let candidates = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
    for directory in candidates {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn write_shell_init(fixture: &Fixture, shell: &str) -> PathBuf {
    let mut command = Command::new(binary());
    fixture.isolated(&mut command);
    let output = command
        .args(["shell-init", "--shell", shell])
        .arg("--config-dir")
        .arg(&fixture.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{shell} shell-init failed: {output:?}"
    );
    assert!(output.stderr.is_empty(), "{shell} shell-init wrote stderr");
    let path = fixture.temp.path().join(format!("init.{shell}"));
    fs::write(&path, output.stdout).unwrap();
    path
}

fn run_interactive(shell: &Path, script: &str, cwd: &Path, home: &Path, xdg: &Path) -> Output {
    let mut command = Command::new(shell);
    let is_zsh = shell.file_name().and_then(|name| name.to_str()) == Some("zsh");
    if is_zsh {
        command.args(["-f", "-i", "-c", script]);
    } else {
        command.args(["--no-config", "-i", "-c", script]);
    }
    command
        .current_dir(cwd)
        .env("TERM", "dumb")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", xdg)
        .env_remove("KONTOR_CONFIG_DIR")
        .env_remove("KONTOR_COMPLETE")
        .env_remove("COMPLETE")
        .output()
        .unwrap()
}

fn section<'a>(stdout: &'a str, name: &str) -> &'a str {
    stdout
        .split(name)
        .nth(1)
        .unwrap_or_else(|| panic!("missing section {name} in {stdout}"))
        .split("===")
        .next()
        .unwrap()
}

#[test]
fn real_fish_completion_offers_branches_for_the_selected_repository() {
    let Some(fish) = shell_path("fish") else {
        eprintln!("SKIPPED: fish is not installed; real fish checkout completion was not run");
        return;
    };
    let fixture = Fixture::new(&["shared/one", "other/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("other/two");
    add_branch(&one, "develop");
    add_branch(&one, "feature/local");
    add_remote_branch(&one, "remote/topic");
    git(
        &one,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/master",
        ],
    );
    add_branch(&two, "only-two");
    let init = write_shell_init(&fixture, "fish");
    let config = fixture.config.to_string_lossy().into_owned();
    let script = format!(
        "source '{}'\necho ===ALL===; complete -C 'kontor git --repo shared/one checkout --config-dir {} '\necho ===PREFIX===; complete -C 'kontor git --repo shared/one checkout --config-dir {} fe'",
        init.display(),
        config,
        config
    );
    let output = run_interactive(&fish, &script, &fixture.root, &fixture.home, &fixture.xdg);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "fish completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let all = section(&stdout, "===ALL===");
    for expected in ["develop", "feature/local", "remote/topic"] {
        assert!(
            all.contains(expected),
            "fish: missing {expected} in {stdout}"
        );
    }
    assert!(!all.contains("origin/develop"), "fish: {stdout}");
    assert!(
        !all.lines()
            .any(|line| line.trim_start().starts_with("origin\t") || line.trim() == "origin"),
        "fish: symbolic origin/HEAD leaked: {stdout}"
    );
    assert!(!all.contains("only-two"), "fish: {stdout}");
    let prefix = section(&stdout, "===PREFIX===");
    assert!(prefix.contains("feature/local"), "fish: {stdout}");
    assert!(!prefix.contains("develop"), "fish: {stdout}");
}

#[test]
fn real_zsh_completion_offers_branches_for_the_current_folder_repository() {
    let Some(zsh) = shell_path("zsh") else {
        eprintln!("SKIPPED: zsh is not installed; real zsh checkout completion was not run");
        return;
    };
    let fixture = Fixture::new(&["shared/one", "other/two"]);
    let one = fixture.module("shared/one");
    let two = fixture.module("other/two");
    add_branch(&one, "develop");
    add_branch(&one, "feature/local");
    add_remote_branch(&one, "remote/topic");
    git(
        &one,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/master",
        ],
    );
    add_branch(&two, "only-two");
    let init = write_shell_init(&fixture, "zsh");
    let dump = fixture.temp.path().join("zcompdump");
    let config = fixture.config.to_string_lossy().into_owned();
    let script = format!(
        "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\ntypeset -A compstate\n\
         _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
         _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
         print -r -- '===ALL==='; _complete kontor git checkout --config-dir '{}' ''\n\
         print -r -- '===PREFIX==='; _complete kontor git checkout --config-dir '{}' 'fe'\n\
         print -r -- '===MAP==='; print -r -- \"$_comps[kontor]\"",
        dump.display(),
        init.display(),
        config,
        config
    );
    let output = run_interactive(&zsh, &script, &one, &fixture.home, &fixture.xdg);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "zsh completion wrote stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let all = section(&stdout, "===ALL===");
    for expected in ["develop", "feature/local", "remote/topic"] {
        assert!(
            all.contains(expected),
            "zsh: missing {expected} in {stdout}"
        );
    }
    assert!(!all.contains("origin/develop"), "zsh: {stdout}");
    assert!(
        !all.lines()
            .any(|line| line.trim() == "origin" || line.trim_start().starts_with("origin:")),
        "zsh: symbolic origin/HEAD leaked: {stdout}"
    );
    assert!(!all.contains("only-two"), "zsh: {stdout}");
    let prefix = section(&stdout, "===PREFIX===");
    assert!(prefix.contains("feature/local"), "zsh: {stdout}");
    assert!(!prefix.contains("develop"), "zsh: {stdout}");
    assert_eq!(section(&stdout, "===MAP===").trim(), "_kontor_complete");
}
