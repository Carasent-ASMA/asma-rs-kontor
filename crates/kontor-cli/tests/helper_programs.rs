//! Helper programs named `kontor-NAME` found on `PATH`.

#![cfg(unix)]

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_kontor")
}

struct Trial {
    root: tempfile::TempDir,
    home: PathBuf,
    helpers: PathBuf,
}

impl Trial {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let helpers = root.path().join("bin");
        fs::create_dir_all(home.join("xdg-config")).unwrap();
        fs::create_dir_all(home.join("xdg-state")).unwrap();
        fs::create_dir_all(&helpers).unwrap();
        Self {
            root,
            home,
            helpers,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(binary());
        command
            .env_remove("KONTOR_CONFIG_DIR")
            .env_remove("KONTOR_COMPLETE")
            .env_remove("COMPLETE")
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join("xdg-config"))
            .env("XDG_STATE_HOME", self.home.join("xdg-state"))
            .env("PATH", &self.helpers);
        command
    }

    fn helper(&self, name: &str, body: &str) -> PathBuf {
        let path = self.helpers.join(format!("kontor-{name}"));
        write_executable(&path, body);
        path
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }
}

fn write_executable(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

const MARK_AND_RUN: &str = "printf 'HELPER-RAN\\n'\n: > \"$KONTOR_HELPER_MARK\"\n";

const ECHO_ARGS: &str =
    "printf 'argc=%s\\n' \"$#\"\nfor arg in \"$@\"; do\n    printf 'arg=[%s]\\n' \"$arg\"\ndone\n";

fn args_output(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn helper_receives_arguments_verbatim_and_no_shell_is_involved() {
    let trial = Trial::new();
    trial.helper("args", ECHO_ARGS);
    let marker = trial.marker("shell-expanded");
    let arguments = [
        "two words".to_owned(),
        "quote's \"double\"".to_owned(),
        format!("$(echo pwned > {})", marker.display()),
        "; echo pwned".to_owned(),
        "-n".to_owned(),
        "--".to_owned(),
        "--flag=value".to_owned(),
        "a;b".to_owned(),
        "back`tick`".to_owned(),
    ];
    let output = trial
        .command()
        .arg("args")
        .args(&arguments)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let mut expected = vec![format!("argc={}", arguments.len())];
    expected.extend(arguments.iter().map(|argument| format!("arg=[{argument}]")));
    assert_eq!(args_output(&output), expected);
    assert!(!marker.exists(), "a shell expanded an argument");
}

#[test]
fn helper_inherits_environment_stdin_and_streams_untouched() {
    let trial = Trial::new();
    trial.helper(
        "io",
        "IFS= read -r line || true\n\
         printf 'env=%s\\n' \"$KONTOR_HELPER_TEST\"\n\
         printf 'stdin=%s\\n' \"$line\"\n\
         printf 'err-bytes' >&2\n",
    );
    let mut child = trial
        .command()
        .arg("io")
        .env("KONTOR_HELPER_TEST", "kept value")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"hello stdin\n").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "env=kept value\nstdin=hello stdin\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "err-bytes");
}

#[test]
fn helper_exit_codes_pass_through_including_signal_ending() {
    let trial = Trial::new();
    trial.helper(
        "code",
        "if [ \"$1\" = signal ]; then\n    kill -TERM $$\nfi\nexit \"$1\"\n",
    );
    for code in [0, 1, 7, 42] {
        let output = trial
            .command()
            .arg("code")
            .arg(code.to_string())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
    let killed = trial.command().args(["code", "signal"]).output().unwrap();
    assert_eq!(killed.status.code(), Some(143), "{killed:?}");
    assert!(killed.stdout.is_empty(), "{killed:?}");
    assert!(killed.stderr.is_empty(), "{killed:?}");
}

#[test]
fn real_kontor_command_wins_over_same_named_helper() {
    let trial = Trial::new();
    let marker = trial.marker("real-command-helper-ran");
    trial.helper("git", MARK_AND_RUN);
    trial.helper("realm-get", MARK_AND_RUN);
    trial.helper("help", MARK_AND_RUN);

    for arguments in [
        vec!["git", "--help"],
        vec!["realm-get", "--help"],
        vec!["help"],
    ] {
        let output = trial
            .command()
            .args(&arguments)
            .env("KONTOR_HELPER_MARK", &marker)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{arguments:?}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("HELPER-RAN"), "{arguments:?}: {stdout}");
        assert!(
            !marker.exists(),
            "{arguments:?} ran a helper over a real command"
        );
    }
}

#[test]
fn flags_before_a_name_never_dispatch_a_helper() {
    let trial = Trial::new();
    let marker = trial.marker("flag-helper-ran");
    trial.helper("foo", MARK_AND_RUN);
    for arguments in [
        vec!["--help"],
        vec!["-h"],
        vec!["--version"],
        vec!["--help", "foo"],
    ] {
        let output = trial
            .command()
            .args(&arguments)
            .env("KONTOR_HELPER_MARK", &marker)
            .output()
            .unwrap();
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("HELPER-RAN"), "{arguments:?}: {stdout}");
        assert!(!marker.exists(), "{arguments:?} ran a helper");
    }
}

#[test]
fn unknown_name_without_helper_keeps_todays_answer() {
    let trial = Trial::new();
    let output = trial.command().arg("no-such-helper-xyz").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unrecognized subcommand"), "{stderr}");
    assert!(stderr.contains("no-such-helper-xyz"), "{stderr}");
}

#[test]
fn invalid_helper_names_never_run() {
    let trial = Trial::new();
    let marker = trial.marker("invalid-name-helper-ran");
    for name in ["a/b", "..", "Bad", "bad\tname"] {
        let path = trial.helpers.join(format!("kontor-{name}"));
        write_executable(&path, MARK_AND_RUN);
    }
    for name in ["a/b", "..", "Bad", "bad\tname"] {
        let output = trial
            .command()
            .arg(name)
            .env("KONTOR_HELPER_MARK", &marker)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{name:?}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("HELPER-RAN"), "{name:?}: {stdout}");
        assert!(!marker.exists(), "{name:?} ran a helper");
    }
}

#[test]
fn non_executable_helper_is_reported_and_not_run() {
    let trial = Trial::new();
    let marker = trial.marker("non-exec-helper-ran");
    let path = trial.helpers.join("kontor-frozen");
    fs::write(&path, format!("#!/bin/sh\n{MARK_AND_RUN}")).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o644);
    fs::set_permissions(&path, permissions).unwrap();

    let output = trial
        .command()
        .arg("frozen")
        .env("KONTOR_HELPER_MARK", &marker)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
    assert!(stderr.contains("kontor-frozen"), "{stderr}");
    assert!(stderr.contains(&path.display().to_string()), "{stderr}");
    assert!(stderr.contains("not executable"), "{stderr}");
    assert!(!marker.exists(), "a non-executable helper ran");
}

#[test]
fn directories_and_symlinks_to_directories_are_skipped() {
    let trial = Trial::new();
    let target = trial.root.path().join("target-dir");
    fs::create_dir_all(&target).unwrap();
    fs::create_dir_all(trial.helpers.join("kontor-folder")).unwrap();
    std::os::unix::fs::symlink(&target, trial.helpers.join("kontor-linked")).unwrap();

    for name in ["folder", "linked"] {
        let output = trial.command().arg(name).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{name}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("unrecognized subcommand"),
            "{name}: {stderr}"
        );
        assert!(!stderr.contains("not executable"), "{name}: {stderr}");
        assert!(!stderr.contains("could not be started"), "{name}: {stderr}");
    }
}

#[test]
fn two_different_executables_are_ambiguous_and_one_file_twice_is_allowed() {
    let trial = Trial::new();
    let first = trial.root.path().join("bin-one");
    let second = trial.root.path().join("bin-two");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let first_path = first.join("kontor-dup");
    let second_path = second.join("kontor-dup");
    write_executable(&first_path, MARK_AND_RUN);
    write_executable(&second_path, MARK_AND_RUN);
    let marker = trial.marker("ambiguous-helper-ran");
    let path = std::env::join_paths([&first, &second]).unwrap();
    let output = trial
        .command()
        .arg("dup")
        .env("PATH", path)
        .env("KONTOR_HELPER_MARK", &marker)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
    assert!(stderr.contains("kontor-dup"), "{stderr}");
    assert!(stderr.contains("ambiguous"), "{stderr}");
    assert!(
        stderr.contains(&first_path.display().to_string()),
        "{stderr}"
    );
    assert!(
        stderr.contains(&second_path.display().to_string()),
        "{stderr}"
    );
    assert!(!marker.exists(), "an ambiguous helper ran");

    let same = trial.root.path().join("bin-same");
    fs::create_dir_all(&same).unwrap();
    write_executable(&same.join("kontor-once"), "printf 'ONCE\\n'\n");
    let repeated = std::env::join_paths([&same, &same]).unwrap();
    let output = trial
        .command()
        .arg("once")
        .env("PATH", repeated)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ONCE\n");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn non_executable_duplicate_blocks_helper_in_either_path_order() {
    let trial = Trial::new();
    let executable_dir = trial.root.path().join("bin-exec");
    let non_executable_dir = trial.root.path().join("bin-nonexec");
    let middle_dir = trial.root.path().join("bin-middle");
    let later_dir = trial.root.path().join("bin-later");
    for directory in [
        &executable_dir,
        &non_executable_dir,
        &middle_dir,
        &later_dir,
    ] {
        fs::create_dir_all(directory).unwrap();
    }
    let executable_path = executable_dir.join("kontor-mixed");
    write_executable(&executable_path, MARK_AND_RUN);
    let non_executable_path = non_executable_dir.join("kontor-mixed");
    let later_non_executable_path = later_dir.join("kontor-mixed");
    for path in [&non_executable_path, &later_non_executable_path] {
        fs::write(path, format!("#!/bin/sh\n{MARK_AND_RUN}")).unwrap();
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o644);
        fs::set_permissions(path, permissions).unwrap();
    }
    let cases = [
        (
            "executable-first",
            vec![&executable_dir, &non_executable_dir],
            &non_executable_path,
        ),
        (
            "non-executable-first",
            vec![&non_executable_dir, &executable_dir],
            &non_executable_path,
        ),
        (
            "executable-then-later-non-executable",
            vec![&executable_dir, &middle_dir, &later_dir],
            &later_non_executable_path,
        ),
    ];
    for (label, directories, blocked_path) in cases {
        let marker_name = format!("mixed-helper-ran-{label}");
        let marker = trial.marker(&marker_name);
        let path = std::env::join_paths(directories).unwrap();
        let output = trial
            .command()
            .arg("mixed")
            .env("PATH", path)
            .env("KONTOR_HELPER_MARK", &marker)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{label}: {output:?}");
        assert!(output.stdout.is_empty(), "{label}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(stderr.lines().count(), 1, "{label}: {stderr:?}");
        assert!(stderr.contains("kontor-mixed"), "{label}: {stderr}");
        assert!(
            stderr.contains(&blocked_path.display().to_string()),
            "{label}: {stderr}"
        );
        assert!(stderr.contains("not executable"), "{label}: {stderr}");
        assert!(
            !stderr.contains(&executable_path.display().to_string()),
            "{label}: diagnostic named the executable instead: {stderr}"
        );
        assert!(!marker.exists(), "{label}: the executable helper ran");
    }
}

#[test]
fn current_folder_is_never_searched() {
    let trial = Trial::new();
    let marker = trial.marker("current-folder-helper-ran");
    let path = trial.root.path().join("kontor-here");
    write_executable(&path, MARK_AND_RUN);
    let empty = trial.root.path().join("empty-bin");
    fs::create_dir_all(&empty).unwrap();
    let colon = OsString::from(format!(":{}", empty.display()));
    let dot = OsString::from(format!(".{}", std::path::MAIN_SEPARATOR));
    for search_path in [
        OsString::from(""),
        colon,
        dot,
        OsString::from(trial.root.path()),
    ] {
        let output = trial
            .command()
            .current_dir(trial.root.path())
            .arg("here")
            .env("PATH", &search_path)
            .env("KONTOR_HELPER_MARK", &marker)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{search_path:?}: {output:?}");
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains("HELPER-RAN"),
            "{search_path:?}"
        );
        assert!(
            !marker.exists(),
            "{search_path:?} searched the current folder"
        );
    }
}

#[test]
fn empty_path_entries_never_search_current_folder() {
    let trial = Trial::new();
    let marker = trial.marker("empty-entry-helper-ran");
    write_executable(&trial.root.path().join("kontor-emptyhere"), MARK_AND_RUN);
    let other = trial.root.path().join("other-bin");
    fs::create_dir_all(&other).unwrap();
    let search_path = OsString::from(format!(":{}", other.display()));
    let output = trial
        .command()
        .current_dir(trial.root.path())
        .arg("emptyhere")
        .env("PATH", &search_path)
        .env("KONTOR_HELPER_MARK", &marker)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("HELPER-RAN"));
    assert!(
        !marker.exists(),
        "an empty PATH entry searched the current folder"
    );
}

#[test]
fn global_options_before_name_are_consumed_and_not_passed() {
    let trial = Trial::new();
    trial.helper("show", ECHO_ARGS);
    let state_root = trial.root.path().join("state root");
    let cases = [
        (
            vec!["--tier", "operator", "show", "--x", "1"],
            vec!["--x", "1"],
        ),
        (vec!["--tier=operator", "show", "a b"], vec!["a b"]),
        (
            vec!["--state-root", state_root.to_str().unwrap(), "show", "arg"],
            vec!["arg"],
        ),
        (
            vec!["--state-root=/private/tmp/state", "show", "--flag"],
            vec!["--flag"],
        ),
        (
            vec![
                "--base-url",
                "http://127.0.0.1:1",
                "show",
                "--base-url",
                "kept",
            ],
            vec!["--base-url", "kept"],
        ),
        (
            vec!["show", "--help", "--version", "-h", "--"],
            vec!["--help", "--version", "-h", "--"],
        ),
    ];
    for (arguments, expected_args) in cases {
        let output = trial.command().args(&arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{arguments:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{arguments:?}: {output:?}");
        let mut expected = vec![format!("argc={}", expected_args.len())];
        expected.extend(expected_args.iter().map(|arg| format!("arg=[{arg}]")));
        assert_eq!(args_output(&output), expected, "{arguments:?}");
    }
}

#[test]
fn helper_that_cannot_be_started_names_helper_and_path_exit_2() {
    let trial = Trial::new();
    let path = trial.helpers.join("kontor-unstartable");
    write_executable(&path, MARK_AND_RUN);
    fs::write(&path, "#!/nonexistent/interpreter\n").unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).unwrap();

    let output = trial
        .command()
        .arg("unstartable")
        .env("KONTOR_HELPER_MARK", trial.marker("unstartable-ran"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
    assert!(stderr.contains("kontor-unstartable"), "{stderr}");
    assert!(stderr.contains(&path.display().to_string()), "{stderr}");
    assert!(stderr.contains("could not be started"), "{stderr}");
    assert!(!trial.marker("unstartable-ran").exists());
}

#[test]
fn help_all_lists_helper_names_from_path() {
    let trial = Trial::new();
    trial.helper("hello", "exit 0\n");
    let non_exec = trial.helpers.join("kontor-non-exec-list");
    fs::write(&non_exec, "#!/bin/sh\nexit 0\n").unwrap();
    let output = trial.command().args(["help", "--all"]).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("hello"), "{stdout}");
    assert!(stdout.contains("kontor-hello"), "{stdout}");
    assert!(!stdout.contains("non-exec-list"), "{stdout}");
}

fn completion(trial: &Trial, shell: &str, words: &[&str]) -> String {
    let mut command = trial.command();
    command.env("KONTOR_COMPLETE", shell).arg("--").args(words);
    if shell == "zsh" {
        command
            .env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string())
            .env("_CLAP_IFS", "\n");
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{shell} completion failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn completion_offers_helper_names_without_duplicating_real_commands() {
    let trial = Trial::new();
    trial.helper("hello", "exit 0\n");
    trial.helper("git", "exit 0\n");
    for shell in ["fish", "zsh"] {
        let output = completion(&trial, shell, &["kontor", "hel"]);
        assert!(output.contains("hello"), "{shell}: {output}");
        let root = completion(&trial, shell, &["kontor", ""]);
        let git_count = root
            .lines()
            .filter(|line| line.split(['\t', ':']).next() == Some("git"))
            .count();
        assert_eq!(git_count, 1, "{shell}: {root}");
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

fn shell_search_path(helpers: &Path) -> OsString {
    let mut paths = vec![helpers.to_path_buf()];
    paths.extend([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);
    std::env::join_paths(paths).unwrap()
}

#[test]
fn real_zsh_and_fish_complete_helper_names() {
    let trial = Trial::new();
    trial.helper("hello", "exit 0\n");
    let path = shell_search_path(&trial.helpers);

    if let Some(fish) = shell_path("fish") {
        let init = trial.root.path().join("init.fish");
        let generated = trial
            .command()
            .args(["shell-init", "--shell", "fish"])
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(generated.status.success(), "{generated:?}");
        fs::write(&init, generated.stdout).unwrap();
        let script = format!("source '{}'; complete -C 'kontor hel'", init.display());
        let output = Command::new(&fish)
            .args(["--no-config", "-c", &script])
            .env("TERM", "dumb")
            .env("HOME", &trial.home)
            .env("XDG_CONFIG_HOME", trial.home.join("xdg-config"))
            .env("XDG_STATE_HOME", trial.home.join("xdg-state"))
            .env("PATH", &path)
            .env_remove("KONTOR_CONFIG_DIR")
            .env_remove("KONTOR_COMPLETE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("hello"),
            "fish: {output:?}"
        );
    } else {
        eprintln!("SKIPPED: fish is not installed; real fish helper completion was not run");
    }

    if let Some(zsh) = shell_path("zsh") {
        let init = trial.root.path().join("init.zsh");
        let generated = trial
            .command()
            .args(["shell-init", "--shell", "zsh"])
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(generated.status.success(), "{generated:?}");
        fs::write(&init, generated.stdout).unwrap();
        let dump = trial.root.path().join("zcompdump-helpers");
        let script = format!(
            "autoload -Uz compinit\ncompinit -u -d '{}'\nsource '{}'\n\
             typeset -A compstate\n\
             _describe() {{ local _name=\"$3\"; local -a _a; _a=(\"${{(@P)_name}}\"); compstate[nmatches]=${{#_a}}; print -rl -- \"${{_a[@]}}\"; }}\n\
             _complete() {{ local _cmd=\"$1\"; shift; local _fn=\"${{_comps[$_cmd]}}\"; [[ -n $_fn ]] || return 1; words=(\"$_cmd\" \"$@\"); CURRENT=${{#words}}; $_fn }}\n\
             _complete kontor hel",
            dump.display(),
            init.display()
        );
        let output = Command::new(&zsh)
            .args(["-f", "-c", &script])
            .env("TERM", "dumb")
            .env("HOME", &trial.home)
            .env("ZDOTDIR", &trial.home)
            .env("XDG_CONFIG_HOME", trial.home.join("xdg-config"))
            .env("XDG_STATE_HOME", trial.home.join("xdg-state"))
            .env("PATH", &path)
            .env_remove("KONTOR_CONFIG_DIR")
            .env_remove("KONTOR_COMPLETE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("hello"),
            "zsh: {output:?}"
        );
    } else {
        eprintln!("SKIPPED: zsh is not installed; real zsh helper completion was not run");
    }
}
