//! A literal command floor for Claude delivery Bash calls.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

const MAX_REQUEST_BYTES: u64 = 1024 * 1024;
const MALFORMED: &str = "Malformed Claude delivery command guard input.";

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
    normalized == shared_config || normalized.ends_with(".git/config")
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

fn git_refusal(args: &[&str], is_shared: &impl Fn(&str) -> bool) -> Option<&'static str> {
    let mut args = args.iter().copied().peekable();
    while let Some(arg) = args.peek().copied() {
        match arg {
            "-c" | "--config-env" => {
                args.next();
                if args.next().is_some_and(hooks_path_setting) {
                    return Some("Changing Git core.hooksPath is blocked.");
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
                    return Some("Changing Git core.hooksPath is blocked.");
                }
            }
            _ => break,
        }
    }

    let args: Vec<_> = args.collect();
    let (subcommand, rest) = args.split_first()?;
    if rest.contains(&"--no-verify") {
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
                Some("Changing Git core.hooksPath is blocked.")
            } else if shared {
                Some("Writing shared Git configuration is blocked.")
            } else {
                None
            }
        }
        _ => None,
    }
}

fn refusal(statement: &Statement, cwd: &Path, shared_config: &Path) -> Option<&'static str> {
    let is_shared = |word: &str| shared_config_target(cwd, shared_config, word);
    if statement.outputs.iter().any(|word| is_shared(word)) {
        return Some("Writing shared Git configuration is blocked.");
    }
    let mut words = statement
        .words
        .iter()
        .map(String::as_str)
        .skip_while(|word| {
            matches!(
                *word,
                "!" | "if" | "then" | "else" | "do" | "command" | "exec" | "env"
            ) || word.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
            })
        });
    let program = basename(words.next()?);
    let args: Vec<_> = words.collect();
    if program == "git" {
        return git_refusal(&args, &is_shared);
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
            args.iter()
                .any(|arg| arg.starts_with("-i") || arg.starts_with("--in-place"))
                && args.iter().any(|word| is_shared(word))
        }
        _ => false,
    };
    writes_shared_config.then_some("Writing shared Git configuration is blocked.")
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
    let Some(statements) = statements(&event.tool_input.command) else {
        return Some(MALFORMED);
    };
    statements
        .iter()
        .find_map(|statement| refusal(statement, &event.cwd, config))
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
