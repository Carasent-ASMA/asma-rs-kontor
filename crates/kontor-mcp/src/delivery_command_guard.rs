//! A literal command floor for Claude delivery Bash calls.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

const MAX_REQUEST_BYTES: u64 = 1024 * 1024;
const MAX_COMMAND_NESTING: usize = 32;
const MALFORMED: &str = "Malformed Claude delivery command guard input.";
const HOOKS_PATH_REASON: &str = "Changing Git core.hooksPath is blocked.";

#[derive(serde::Deserialize)]
struct Event {
    hook_event_name: String,
    tool_name: String,
    cwd: PathBuf,
    tool_input: Input,
}

#[derive(serde::Deserialize)]
struct Input {
    command: String,
}

#[derive(Default)]
struct Statement {
    words: Vec<String>,
    outputs: Vec<String>,
}

#[derive(Clone, Copy)]
enum Redirect {
    Input,
    Output,
    HereDoc { strip_tabs: bool },
}

// Recognize literal shell words, simple command separators and redirections.
// Expansion and the behavior of invoked programs are outside this check.
fn statements(command: &str) -> Option<Vec<Statement>> {
    let mut statements = vec![];
    let mut statement = Statement::default();
    let mut word = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut quote = None;
    let mut redirect = None;
    let mut here_docs = vec![];
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (None, '\'' | '"') => {
                started = true;
                quoted = true;
                quote = Some(ch);
            }
            (None | Some('"'), '\\') => {
                let next = chars.next()?;
                if next != '\n' {
                    started = true;
                    if quote.is_some() && !matches!(next, '$' | '`' | '"' | '\\') {
                        word.push(ch);
                    }
                    word.push(next);
                }
            }
            (None, '#') if !started => {
                while chars.peek().is_some_and(|ch| *ch != '\n') {
                    chars.next();
                }
            }
            (None, ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>') => {
                if started
                    && !quoted
                    && redirect.is_none()
                    && matches!(ch, '<' | '>')
                    && word.bytes().all(|byte| byte.is_ascii_digit())
                {
                    word.clear();
                    started = false;
                }
                if started {
                    match redirect.take() {
                        Some(Redirect::Output) => statement.outputs.push(std::mem::take(&mut word)),
                        Some(Redirect::Input) => word.clear(),
                        Some(Redirect::HereDoc { strip_tabs }) => {
                            here_docs.push((std::mem::take(&mut word), strip_tabs));
                        }
                        None => statement.words.push(std::mem::take(&mut word)),
                    }
                    started = false;
                    quoted = false;
                }

                if matches!(ch, '<' | '>') {
                    if redirect.is_some() {
                        return None;
                    }
                    let repeated = chars.peek() == Some(&ch);
                    if repeated {
                        chars.next();
                    }
                    redirect = Some(match (ch, repeated, chars.peek()) {
                        ('>', _, Some('|' | '&')) => {
                            chars.next();
                            Redirect::Output
                        }
                        ('>', _, _) => Redirect::Output,
                        ('<', true, Some('<')) | ('<', false, Some('&')) => {
                            chars.next();
                            Redirect::Input
                        }
                        ('<', true, Some('-')) => {
                            chars.next();
                            Redirect::HereDoc { strip_tabs: true }
                        }
                        ('<', true, _) => Redirect::HereDoc { strip_tabs: false },
                        _ => Redirect::Input,
                    });
                } else if !matches!(ch, ' ' | '\t') {
                    if redirect.is_some() {
                        return None;
                    }
                    statements.push(std::mem::take(&mut statement));
                    if ch == '\n' {
                        for (delimiter, strip_tabs) in here_docs.drain(..) {
                            loop {
                                let line: String =
                                    chars.by_ref().take_while(|ch| *ch != '\n').collect();
                                let ending = if strip_tabs {
                                    line.trim_start_matches('\t')
                                } else {
                                    &line
                                };
                                if ending == delimiter {
                                    break;
                                }
                                chars.peek()?;
                            }
                        }
                    }
                }
            }
            _ => {
                started = true;
                word.push(ch);
            }
        }
    }
    if quote.is_some() || (!started && redirect.is_some()) {
        return None;
    }
    if started {
        match redirect {
            Some(Redirect::Output) => statement.outputs.push(word),
            Some(Redirect::Input | Redirect::HereDoc { .. }) => {}
            None => statement.words.push(word),
        }
    }
    statements.push(statement);
    Some(statements)
}

fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn shared_config_target(cwd: &Path, shared_config: &Path, word: &str) -> bool {
    let path = cwd.join(word);
    let mut normalized = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(part),
        }
    }
    if normalized == shared_config || normalized.ends_with(".git/config") {
        return true;
    }
    // On a case-insensitive filesystem, a differently spelled name can be
    // the same protected file. Use identity instead of folding unrelated paths.
    #[cfg(unix)]
    if normalized
        .file_name()
        .zip(shared_config.file_name())
        .is_some_and(|(name, protected)| name.eq_ignore_ascii_case(protected))
    {
        return std::fs::metadata(normalized)
            .ok()
            .zip(std::fs::metadata(shared_config).ok())
            .is_some_and(|(file, protected)| {
                (file.dev(), file.ino()) == (protected.dev(), protected.ino())
            });
    }
    false
}

fn hooks_path_setting(value: &str) -> bool {
    let key = value.split_once('=').map_or(value, |(key, _)| key);
    key.eq_ignore_ascii_case("core.hooksPath")
}

fn git_config_mutation<'a>(
    args: &[&'a str],
    is_shared: &impl Fn(&str) -> bool,
) -> Option<(bool, Vec<&'a str>)> {
    let mut shared = true;
    let mut mutation = false;
    let mut positional = vec![];
    let mut args = args.iter().copied().peekable();
    while let Some(arg) = args.next() {
        match arg {
            "--global" | "--system" => shared = false,
            "--file" | "-f" => shared = args.next().is_some_and(is_shared),
            "--type" => {
                args.next();
            }
            "--list" | "-l" | "--get" | "--get-all" | "--get-regexp" | "--get-urlmatch"
            | "--get-color" | "--get-colorbool" | "--blob" => return None,
            "--add" | "--replace-all" | "--unset" | "--unset-all" | "--rename-section"
            | "--remove-section" | "--edit" | "-e" => mutation = true,
            "--" => {
                positional.extend(args);
                break;
            }
            _ if arg.starts_with("--file=") => shared = is_shared(&arg["--file=".len()..]),
            _ if arg.starts_with("-f") => shared = is_shared(&arg["-f".len()..]),
            _ if arg.starts_with('-') => {}
            _ => positional.push(arg),
        }
    }
    match positional.first().copied() {
        Some("list" | "get") => return None,
        Some("set" | "unset" | "rename-section" | "remove-section" | "edit") => {
            mutation = true;
            positional.remove(0);
        }
        _ => {}
    }
    (mutation || positional.len() >= 2).then_some((shared, positional))
}

fn commit_short_no_verify(args: &[&str]) -> bool {
    let mut args = args.iter().copied();
    while let Some(argument) = args.next() {
        if argument == "--" {
            break;
        }
        if matches!(
            argument,
            "--author"
                | "--cleanup"
                | "--date"
                | "--file"
                | "--fixup"
                | "--message"
                | "--pathspec-from-file"
                | "--reedit-message"
                | "--reuse-message"
                | "--squash"
                | "--template"
                | "--trailer"
        ) {
            args.next();
            continue;
        }
        let Some(cluster) = argument
            .strip_prefix('-')
            .filter(|flags| !flags.starts_with('-'))
        else {
            continue;
        };
        let mut flags = cluster.chars().peekable();
        while let Some(flag) = flags.next() {
            match flag {
                'n' => return true,
                'a' | 'e' | 'i' | 'o' | 'p' | 'q' | 's' | 'v' | 'z' => {}
                'c' | 'C' | 'F' | 'm' | 't' => {
                    // A value consumes the rest of this cluster, or the next word.
                    if flags.peek().is_none() {
                        args.next();
                    }
                    break;
                }
                // Optional values of -S and -u are attached. Leave other arities opaque.
                _ => break,
            }
        }
    }
    false
}

fn git_refusal(args: &[&str], is_shared: &impl Fn(&str) -> bool) -> Option<&'static str> {
    let mut args = args.iter().copied().peekable();
    while let Some(arg) = args.peek().copied() {
        match arg {
            "-c" | "--config-env" => {
                args.next();
                if args.next().is_some_and(hooks_path_setting) {
                    return Some(HOOKS_PATH_REASON);
                }
            }
            "-C" | "--git-dir" | "--work-tree" | "--namespace" => {
                args.next();
                args.next();
            }
            _ if arg.starts_with('-') => {
                args.next();
                if arg
                    .strip_prefix("-c")
                    .or_else(|| arg.strip_prefix("--config-env="))
                    .is_some_and(hooks_path_setting)
                {
                    return Some(HOOKS_PATH_REASON);
                }
            }
            _ => break,
        }
    }

    let args: Vec<_> = args.collect();
    let (subcommand, rest) = args.split_first()?;
    if rest
        .iter()
        .take_while(|arg| **arg != "--")
        .any(|arg| *arg == "--no-verify")
        || (*subcommand == "commit" && commit_short_no_verify(rest))
    {
        return Some("Git --no-verify is blocked.");
    }
    match (*subcommand, rest) {
        ("submodule", ["update", ..]) => Some("Git submodule update is blocked."),
        ("submodule", ["deinit", ..]) => Some("Git submodule deinit is blocked."),
        ("rm", args) if args.contains(&"--cached") => Some("Git rm --cached is blocked."),
        ("clean", args) if args.iter().any(|arg| arg.starts_with('-')) => {
            Some("Git clean with flags is blocked.")
        }
        ("stash", _) => Some("Git stash is blocked."),
        ("config", args) => {
            let (shared, positional) = git_config_mutation(args, is_shared)?;
            if positional
                .first()
                .is_some_and(|key| hooks_path_setting(key))
            {
                Some(HOOKS_PATH_REASON)
            } else if shared {
                Some("Writing shared Git configuration is blocked.")
            } else {
                None
            }
        }
        _ => None,
    }
}

fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
    })
}

// Git reads indexed keys and values up to the literal count. Retain only the
// slots visible in this request, including explicitly empty values.
#[derive(Clone, Default)]
struct GitConfigEnv {
    count: Option<usize>,
    hooks_keys: BTreeSet<usize>,
    values: BTreeSet<usize>,
}

fn decimal(text: &str) -> Option<usize> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn git_config_count(text: &str) -> Option<usize> {
    // Git's strtoul accepts leading ASCII whitespace and either sign. A
    // negative magnitude can wrap to a small positive count at C ulong width.
    // Keep slot names strict and compare against the effective count.
    let text = text.trim_start_matches(|ch| matches!(ch, ' ' | '\t'..='\r'));
    if let Some(magnitude) = text.strip_prefix('-') {
        let magnitude = std::os::raw::c_ulong::try_from(decimal(magnitude)?).ok()?;
        return usize::try_from(magnitude.wrapping_neg()).ok();
    }
    decimal(text.strip_prefix('+').unwrap_or(text))
}

fn config_slot(name: &str, prefix: &str) -> Option<usize> {
    let slot = name.strip_prefix(prefix)?;
    if slot.len() > 1 && slot.starts_with('0') {
        return None;
    }
    decimal(slot)
}

impl GitConfigEnv {
    fn observe(&mut self, word: &str) {
        if let Some((name, value)) = word.split_once('=') {
            self.set(name, Some(value));
        }
    }

    fn set(&mut self, name: &str, value: Option<&str>) {
        if name == "GIT_CONFIG_COUNT" {
            self.count = value.and_then(git_config_count);
        } else if let Some(slot) = config_slot(name, "GIT_CONFIG_KEY_") {
            if value.is_some_and(|key| key.eq_ignore_ascii_case("core.hooksPath")) {
                self.hooks_keys.insert(slot);
            } else {
                self.hooks_keys.remove(&slot);
            }
        } else if let Some(slot) = config_slot(name, "GIT_CONFIG_VALUE_") {
            if value.is_some() {
                self.values.insert(slot);
            } else {
                self.values.remove(&slot);
            }
        }
    }

    fn sets_hooks_path(&self) -> bool {
        self.hooks_keys
            .range(..self.count.unwrap_or(0))
            .any(|slot| self.values.contains(slot))
    }
}

// These launchers take a literal executable after their own options.
// Do not search arguments of ordinary commands as though they were programs.
fn launcher_payload<'a>(
    program: &str,
    mut args: &'a [&'a str],
    git_env: &mut GitConfigEnv,
) -> &'a [&'a str] {
    while let Some((option, rest)) = args.split_first() {
        if *option == "--" {
            args = rest;
            break;
        }
        if program == "env" && assignment(option) {
            git_env.observe(option);
            args = rest;
            continue;
        }
        if matches!(
            (program, *option),
            ("env", "-i" | "--ignore-environment") | ("exec", "-c")
        ) {
            *git_env = GitConfigEnv::default();
            args = rest;
            continue;
        }
        if !option.starts_with('-') || *option == "-" {
            break;
        }
        if matches!(
            (program, *option),
            ("command", "-v" | "-V") | ("sudo", "-l" | "-v" | "-k" | "-K")
        ) {
            return &[];
        }
        args = match (program, *option) {
            ("env", "-u" | "--unset") => {
                if let Some(name) = rest.first() {
                    git_env.set(name, None);
                }
                rest.get(1..).unwrap_or_default()
            }
            ("env", option) if option.starts_with("--unset=") || option.starts_with("-u") => {
                let name = option.strip_prefix("--unset=").unwrap_or(&option[2..]);
                git_env.set(name, None);
                rest
            }
            ("exec", "-a")
            | ("env", "-C" | "--chdir")
            | ("nice", "-n" | "--adjustment")
            | ("timeout" | "gtimeout", "-s" | "--signal" | "-k" | "--kill-after")
            | ("sudo", "-u" | "--user" | "-g" | "--group" | "-C" | "-p" | "-R" | "-D")
            | (
                "xargs",
                "-a" | "-d" | "-E" | "-I" | "-L" | "-n" | "-P" | "-s" | "--arg-file"
                | "--delimiter" | "--eof" | "--replace" | "--max-lines" | "--max-args"
                | "--max-procs" | "--max-chars",
            ) => rest.get(1..).unwrap_or_default(),
            _ => rest,
        };
    }
    if matches!(program, "timeout" | "gtimeout") {
        // The first positional argument is the duration.
        args = args.get(1..).unwrap_or_default();
    }
    if matches!(program, "env" | "sudo") {
        while let Some((word, rest)) = args.split_first().filter(|(word, _)| assignment(word)) {
            git_env.observe(word);
            args = rest;
        }
    }
    args
}

fn shell_payload<'a>(mut args: &'a [&'a str]) -> Option<&'a str> {
    while let Some((option, rest)) = args.split_first() {
        match *option {
            "--" | "-" => return None,
            "--rcfile" | "--init-file" | "-O" | "+O" | "-o" | "+o" => {
                args = rest.get(1..)?;
            }
            option if option.starts_with("--") => args = rest,
            option if option.starts_with('-') => {
                if option[1..].contains('c') {
                    return rest.first().copied();
                }
                args = rest;
            }
            _ => return None,
        }
    }
    None
}

fn command_refusal(
    words: &[&str],
    cwd: &Path,
    shared_config: &Path,
    depth: usize,
    mut git_env: GitConfigEnv,
) -> Option<&'static str> {
    if depth >= MAX_COMMAND_NESTING {
        return Some(MALFORMED);
    }
    let mut words = words;
    while let Some((word, rest)) = words.split_first() {
        if let ["function", _, "{", remaining @ ..] = words {
            words = remaining;
            continue;
        }
        if !matches!(
            *word,
            "!" | "{" | "}" | "if" | "then" | "elif" | "else" | "while" | "until" | "do"
        ) && !assignment(word)
        {
            break;
        }
        git_env.observe(word);
        words = rest;
    }
    let (&program, args) = words.split_first()?;
    let program = basename(program);
    let is_shared = |word: &str| shared_config_target(cwd, shared_config, word);
    if matches!(
        program,
        "builtin"
            | "command"
            | "exec"
            | "env"
            | "time"
            | "timeout"
            | "gtimeout"
            | "nice"
            | "nohup"
            | "sudo"
            | "xargs"
    ) {
        return command_refusal(
            launcher_payload(program, args, &mut git_env),
            cwd,
            shared_config,
            depth + 1,
            git_env,
        );
    }
    if matches!(program, "sh" | "bash" | "dash" | "zsh" | "ksh") {
        return text_refusal(
            shell_payload(args)?,
            cwd,
            shared_config,
            depth + 1,
            &git_env,
        );
    }
    if program == "find" {
        for (index, arg) in args.iter().enumerate() {
            if matches!(*arg, "-exec" | "-execdir" | "-ok" | "-okdir") {
                let payload = &args[index + 1..];
                let end = payload.iter().position(|arg| matches!(*arg, ";" | "+"));
                if let Some(end) = end {
                    if let Some(reason) = command_refusal(
                        &payload[..end],
                        cwd,
                        shared_config,
                        depth + 1,
                        git_env.clone(),
                    ) {
                        return Some(reason);
                    }
                }
            }
        }
    }
    if program == "git" {
        if git_env.sets_hooks_path() {
            return Some(HOOKS_PATH_REASON);
        }
        return git_refusal(args, &is_shared);
    }
    if program == "rm" {
        let flags = args.iter().take_while(|arg| **arg != "--");
        let has_flag = |short: char, long: &str| {
            flags.clone().any(|arg| {
                *arg == long
                    || arg
                        .strip_prefix('-')
                        .is_some_and(|flags| !flags.starts_with('-') && flags.contains(short))
            })
        };
        if (has_flag('r', "--recursive") || has_flag('R', "--recursive"))
            && has_flag('f', "--force")
        {
            return Some("Recursive forced removal is blocked.");
        }
    }
    let writes_shared_config = match program {
        "cp" | "install" => args.last().is_some_and(|word| is_shared(word)),
        "mv" | "rm" | "tee" | "touch" | "truncate" => args.iter().any(|word| is_shared(word)),
        "sed" | "perl" => {
            args.iter().take_while(|arg| **arg != "--").any(|arg| {
                *arg == "--in-place"
                    || arg.starts_with("--in-place=")
                    || arg
                        .strip_prefix('-')
                        .is_some_and(|flags| !flags.starts_with('-') && flags.contains('i'))
            }) && args.iter().any(|word| is_shared(word))
        }
        _ => false,
    };
    writes_shared_config.then_some("Writing shared Git configuration is blocked.")
}

fn text_refusal(
    command: &str,
    cwd: &Path,
    shared_config: &Path,
    depth: usize,
    git_env: &GitConfigEnv,
) -> Option<&'static str> {
    let Some(statements) = statements(command) else {
        return Some(MALFORMED);
    };
    statements.iter().find_map(|statement| {
        if statement
            .outputs
            .iter()
            .any(|word| shared_config_target(cwd, shared_config, word))
        {
            return Some("Writing shared Git configuration is blocked.");
        }
        let words: Vec<_> = statement.words.iter().map(String::as_str).collect();
        command_refusal(&words, cwd, shared_config, depth, git_env.clone())
    })
}

fn decide(rest: &[OsString], request: &[u8]) -> Option<&'static str> {
    let [config] = rest else {
        return Some(MALFORMED);
    };
    let config = Path::new(config);
    let Ok(event) = serde_json::from_slice::<Event>(request) else {
        return Some(MALFORMED);
    };
    if event.hook_event_name != "PreToolUse"
        || event.tool_name != "Bash"
        || !event.cwd.is_absolute()
        || !config.is_absolute()
        || event.tool_input.command.trim().is_empty()
        || event.tool_input.command.contains('\0')
    {
        return Some(MALFORMED);
    }
    text_refusal(
        &event.tool_input.command,
        &event.cwd,
        config,
        0,
        &GitConfigEnv::default(),
    )
}

pub(crate) fn run(rest: &[OsString]) -> ExitCode {
    let mut request = Vec::new();
    let read = io::stdin()
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut request);
    let reason = if read.is_ok_and(|bytes| bytes as u64 <= MAX_REQUEST_BYTES) {
        decide(rest, &request)
    } else {
        Some(MALFORMED)
    };
    let reply = reason.map_or_else(
        || serde_json::json!({}),
        |reason| {
            serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": reason
                }
            })
        },
    );
    println!("{reply}");
    ExitCode::SUCCESS
}
