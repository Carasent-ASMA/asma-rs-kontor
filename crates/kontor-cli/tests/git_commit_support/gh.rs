use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

use super::fixture::{Fixture, combined, find_program, git, git_try, path_with_wrapper};

/// A scripted `gh` executable that records every argv and login environment.
pub struct FakeGh {
    pub bin: PathBuf,
    pub git_bin: PathBuf,
    pub state: PathBuf,
    pub log: PathBuf,
}

#[derive(Debug, Clone)]
pub struct GhInvocation {
    pub argv: Vec<String>,
    pub env: Value,
}

impl FakeGh {
    pub fn install(fixture: &Fixture) -> Self {
        let bin = fixture.temp.path().join("fake-gh-bin");
        fs::create_dir_all(&bin).unwrap();
        let script = bin.join("gh");
        fs::write(&script, include_str!("fake_gh.py")).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        let git_bin = fixture.temp.path().join("fake-git-bin");
        fs::create_dir_all(&git_bin).unwrap();
        let real_git = find_program("git").expect("git on PATH");
        let local_origin = fixture.origin("shared/one");
        let wrapper = git_bin.join("git");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\ncase \" $* \" in\n  *' remote get-url '*) exec '{}' \"$@\" ;;\nesac\nexec '{}' -c url.{}.insteadOf=https://github.com/example/one.git -c url.{}.insteadOf=https://github.com/example/two.git \"$@\"\n",
                real_git.display(),
                real_git.display(),
                local_origin.display(),
                local_origin.display()
            ),
        )
        .unwrap();
        let mut permissions = fs::metadata(&wrapper).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&wrapper, permissions).unwrap();
        let gh = Self {
            bin,
            git_bin,
            state: fixture.temp.path().join("fake-gh-state.json"),
            log: fixture.temp.path().join("fake-gh.log"),
        };
        gh.configure(json!({}));
        gh
    }

    pub fn configure(&self, state: Value) {
        fs::write(&self.state, serde_json::to_vec(&state).unwrap()).unwrap();
    }

    pub fn set_command(&self, key: &str, responses: Value) {
        let mut state: Value =
            serde_json::from_str(&fs::read_to_string(&self.state).unwrap_or_default())
                .unwrap_or_else(|_| json!({}));
        state[key] = responses;
        self.configure(state);
    }

    pub fn reset_log(&self) {
        let _ = fs::remove_file(&self.log);
    }

    pub fn invocations(&self) -> Vec<GhInvocation> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let value: Value = serde_json::from_str(line).unwrap();
                GhInvocation {
                    argv: value["argv"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|item| item.as_str().unwrap().to_owned())
                        .collect(),
                    env: value["env"].clone(),
                }
            })
            .collect()
    }

    pub fn command(&self, fixture: &Fixture, cwd: &Path) -> Command {
        let mut command = fixture.command(cwd);
        let mut entries = vec![self.bin.clone(), self.git_bin.clone()];
        entries.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        command
            .env("PATH", std::env::join_paths(entries).unwrap())
            .env("FAKE_GH_STATE", &self.state)
            .env("FAKE_GH_LOG", &self.log);
        for name in ["GH_TOKEN", "GITHUB_TOKEN", "COPILOT_GITHUB_TOKEN"] {
            command.env_remove(name);
        }
        command
    }

    pub fn commit(&self, fixture: &Fixture, cwd: &Path, args: &[&str]) -> Output {
        let mut command = self.command(fixture, cwd);
        command
            .arg("git")
            .arg("commit")
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root);
        command.args(args);
        command.output().unwrap()
    }

    pub fn commit_with_env(
        &self,
        fixture: &Fixture,
        cwd: &Path,
        envs: &[(&str, &str)],
        args: &[&str],
    ) -> Output {
        let mut command = self.command(fixture, cwd);
        for (key, value) in envs {
            command.env(key, value);
        }
        command
            .arg("git")
            .arg("commit")
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root);
        command.args(args);
        command.output().unwrap()
    }

    pub fn merge_pr(&self, fixture: &Fixture, cwd: &Path, args: &[&str]) -> Output {
        let mut command = self.command(fixture, cwd);
        command
            .arg("git")
            .arg("merge-pr")
            .arg("--repo")
            .arg("shared/one")
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root);
        command.args(args);
        command.output().unwrap()
    }

    pub fn spawn_commit(
        &self,
        fixture: &Fixture,
        cwd: &Path,
        args: &[&str],
    ) -> std::process::Child {
        let mut command = self.command(fixture, cwd);
        command
            .arg("git")
            .arg("commit")
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root);
        command.args(args);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    pub fn spawn_merge_pr(
        &self,
        fixture: &Fixture,
        cwd: &Path,
        args: &[&str],
    ) -> std::process::Child {
        let mut command = self.command(fixture, cwd);
        command
            .arg("git")
            .arg("merge-pr")
            .arg("--repo")
            .arg("shared/one")
            .arg("--config-dir")
            .arg(&fixture.config)
            .arg("--project-root")
            .arg(&fixture.root);
        command.args(args);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    pub fn wait_for_call(&self, prefix: &[&str]) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let wanted: Vec<String> = prefix.iter().map(|item| (*item).to_owned()).collect();
        while std::time::Instant::now() < deadline {
            if self
                .invocations()
                .iter()
                .any(|call| call.argv.starts_with(wanted.as_slice()))
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("timed out waiting for gh {prefix:?}");
    }

    pub fn path_env(&self) -> OsString {
        path_with_wrapper(&self.bin)
    }
}

/// Stage a change, commit a feature branch, and return its head commit.
pub fn feature_with_commit(module: &Path, branch: &str, message: &str) -> String {
    git(module, &["switch", "-q", "-c", branch]);
    fs::write(module.join("tracked.txt"), format!("{message}\n")).unwrap();
    git(module, &["add", "tracked.txt"]);
    git(module, &["commit", "-qm", message]);
    git(module, &["rev-parse", "HEAD"])
}

pub fn staged(module: &Path, content: &str) {
    fs::write(module.join("tracked.txt"), content).unwrap();
    git(module, &["add", "tracked.txt"]);
}

pub fn use_github_origin(module: &Path, _fixture: &Fixture, slug: &str) {
    let url = format!("https://github.com/{slug}.git");
    let _ = git_try(module, &["config", "--unset-all", "remote.origin.pushurl"]);
    git(module, &["remote", "set-url", "origin", &url]);
}

pub fn combined_text(output: &Output) -> String {
    combined(output)
}
