//! Local-only project defaults and replay with a disposable destination.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::Barrier;

use assert_cmd::Command;
use kontor_core::id::ContentHash;
use serde_json::Value;

fn init(path: &Path, preview: bool) -> (i32, Value) {
    let mut command = Command::cargo_bin("kontor").unwrap();
    command
        .args(["--tier", "operator", "project-init", "--config-dir"])
        .arg(path);
    if preview {
        command.args(["--preview", "true"]);
    }
    let out = command.output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("private-canary"));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private-canary"));
    (
        out.status.code().unwrap(),
        serde_json::from_slice(&out.stdout).unwrap(),
    )
}

#[test]
fn preview_creates_nothing_and_install_is_private_and_unselected() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("settings");
    let (exit, preview) = init(&path, true);
    assert_eq!(exit, 0, "{preview}");
    assert_eq!(preview["body"]["status"], "would_create");
    assert!(!path.exists());
    let (exit, created) = init(&path, false);
    assert_eq!(exit, 0, "{created}");
    assert_eq!(created["body"]["status"], "created");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    let files = created["body"]["files"].as_array().unwrap();
    // Every shipped template is present, even when a future addition changes the count.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/examples");
    let mut pending = vec![source.clone()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let item = entry.unwrap().path();
            if item.is_symlink() {
                continue;
            }
            if item.is_dir() {
                pending.push(item);
                continue;
            }
            let name = item.strip_prefix(&source).unwrap();
            let name = name.to_str().unwrap();
            if matches!(name, "host.yml" | ".DS_Store") {
                continue;
            }
            let installed = match name {
                "attention.yml" | "attention.env" | "paseo-supervision.yml" => {
                    path.join("optional").join(name)
                }
                _ => path.join(name),
            };
            assert!(installed.is_file(), "missing shipped template {name}");
        }
    }
    assert_eq!(files.len(), 30);
    assert_eq!(preview["body"]["setup"], created["body"]["setup"]);
    let setup = &created["body"]["setup"];
    assert_eq!(setup["guide"], "README.md");
    assert_eq!(setup["required"], true);
    assert!(setup["steps"].as_array().unwrap().len() >= 5);
    for source in ["attention.yml", "attention.env", "paseo-supervision.yml"] {
        assert!(path.join("optional").join(source).is_file());
    }
    for file in files {
        assert_eq!(file["state"], "default");
        assert_eq!(file["sha256"], file["default_sha256"]);
        let name = file["path"].as_str().unwrap();
        let from = if name == "host.yml" {
            "host.example.yml"
        } else {
            name.strip_prefix("optional/").unwrap_or(name)
        };
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../config/examples")
            .join(from);
        let installed = path.join(name);
        assert_eq!(
            fs::metadata(&installed).unwrap().permissions().mode() & 0o077,
            0
        );
        assert_eq!(
            ContentHash::of(&fs::read(installed).unwrap()),
            ContentHash::of(&fs::read(example).unwrap()),
            "{name}"
        );
    }
    for excluded in [
        "attention.yml",
        "attention.env",
        "paseo-supervision.yml",
        "fleet-activation.json",
    ] {
        assert!(!path.join(excluded).exists());
    }
}

#[test]
fn preview_and_repeat_preserve_every_edit_without_printing_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("settings");
    let (_, created) = init(&path, false);
    let files = created["body"]["files"].as_array().unwrap();
    for file in files {
        fs::write(path.join(file["path"].as_str().unwrap()), "private-canary").unwrap();
    }
    for preview in [true, false] {
        let (exit, existing) = init(&path, preview);
        assert_eq!(exit, 0, "{existing}");
        assert_eq!(existing["body"]["status"], "existing");
        for file in existing["body"]["files"].as_array().unwrap() {
            assert_eq!(file["state"], "edited");
            assert_ne!(file["sha256"], file["default_sha256"]);
            assert_eq!(
                fs::read_to_string(path.join(file["path"].as_str().unwrap())).unwrap(),
                "private-canary"
            );
        }
    }
}

#[test]
fn partial_unrecognized_and_linked_trees_are_never_overlaid() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().canonicalize().unwrap();
    let path = parent.join("settings");
    fs::create_dir(&path).unwrap();
    assert_eq!(init(&path, false).0, 3);
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    let kept = path.join("private-canary");
    fs::write(&kept, "private-canary").unwrap();
    assert_eq!(init(&path, false).1["body"]["status"], "unrecognized");
    fs::rename(&kept, path.join("host.yml")).unwrap();
    assert_eq!(init(&path, false).1["body"]["status"], "incomplete");
    assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
    let link = parent.join("alias");
    symlink(&path, &link).unwrap();
    assert_eq!(init(&link, false).0, 2);
    assert_eq!(init(&link.join("nested"), false).0, 2);
    symlink(&parent, path.join("orchestration")).unwrap();
    assert_eq!(init(&path, false).0, 2);
    assert!(!path.join("nested").exists());
    assert_eq!(
        fs::read_to_string(path.join("host.yml")).unwrap(),
        "private-canary"
    );
}

#[test]
fn simultaneous_calls_publish_one_complete_tree() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("settings");
    let gate = Barrier::new(4);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    init(&path, false)
                })
            })
            .collect();
        let mut created = 0;
        for worker in workers {
            let (exit, response) = worker.join().unwrap();
            assert_eq!(exit, 0, "{response}");
            assert_eq!(response["body"]["files"].as_array().unwrap().len(), 30);
            created += usize::from(response["body"]["status"] == "created");
        }
        assert_eq!(created, 1);
    });
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn a_previous_starter_stays_usable_without_installing_new_samples() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("settings");
    assert_eq!(init(&path, false).0, 0);
    fs::rename(path.join("optional"), root.path().join("saved")).unwrap();
    fs::write(path.join("host.yml"), "private-canary").unwrap();
    let (exit, body) = init(&path, false);
    assert_eq!(exit, 0);
    assert_eq!(body["body"]["status"], "existing");
    assert!(!path.join("optional").exists());
    assert_eq!(
        fs::read_to_string(path.join("host.yml")).unwrap(),
        "private-canary"
    );
    let missing = body["body"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["state"] == "missing")
        .count();
    assert_eq!(missing, 3);
}

#[test]
fn walkthrough_rejects_redirected_input_and_incompatible_preview() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("settings");
    for preview in ["true", "false"] {
        let out = Command::cargo_bin("kontor")
            .unwrap()
            .args(["--tier", "operator", "project-init", "--config-dir"])
            .arg(&path)
            .args(["--interactive", "true", "--preview", preview])
            .write_stdin("private-canary\n")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        let body: Value = serde_json::from_slice(&out.stdout).unwrap();
        let expected = if preview == "true" {
            "project_init_preview_only"
        } else {
            "project_init_terminal_required"
        };
        assert!(body.to_string().contains(expected));
        assert!(!body.to_string().contains("private-canary"));
        assert!(!path.exists());
    }
}
