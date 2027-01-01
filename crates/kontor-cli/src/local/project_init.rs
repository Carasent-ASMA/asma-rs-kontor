//! Install an unselected, editable copy of the shipped project examples.
//! A complete tree appears in one no-replace rename. Existing trees are read only.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path};

use kontor_core::id::ContentHash;
use kontor_mcp::{Envelope, ToolSpec};
use rustix::fs::{Dir, Mode, OFlags, RenameFlags, openat, renameat_with};
use serde_json::{Value, json};

use crate::output::{self, ExitClass};

mod walkthrough;

macro_rules! examples {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../config/examples/", $name)) as &[u8]),)+
            ("host.yml", include_bytes!("../../../../config/examples/host.example.yml")),
            ("optional/attention.env", include_bytes!("../../../../config/examples/attention.env")),
            ("optional/attention.yml", include_bytes!("../../../../config/examples/attention.yml")),
            ("optional/paseo-supervision.yml", include_bytes!("../../../../config/examples/paseo-supervision.yml"))]
    };
}

// The daemon reads alert and watchdog policy at the root. Keep these opt-in
// samples below optional/ so copying the whole starter cannot enable them.
const FILES: &[(&str, &[u8])] = examples![
    ".gitignore",
    "README.md",
    "forge/github-app.example.yml",
    "host.example.yml",
    "orchestration/fix-consent.yml",
    "orchestration/fleet.yml",
    "orchestration/goals.yml",
    "orchestration/merge-permissions.yml",
    "orchestration/orchestration.schema.yml",
    "orchestration/orchestration.yml",
    "orchestration/pr-desk-fleet.yml",
    "orchestration/pr-desk.yml",
    "orchestration/pr-keeper.yml",
    "orchestration/review-desk.yml",
    "orchestration/route-qualifications.yml",
    "orchestration/teams/core-team.yml",
    "orchestration/tooling.yml",
    "orchestration/tpm-supervision.yml",
    "packs/advisors.yml",
    "packs/committee-presets.yml",
    "packs/operational-domain.yml",
    "packs/profiles.yml",
    "packs/session-prompts.yml",
    "packs/team.yml",
    "quota-signals.yml",
    "tracker/external-workflow.yml",
    "tracker/jira.yml",
    "tracker/ticket-fields.yml",
];

pub(super) fn run(tool: &'static ToolSpec, arguments: &Value) -> ExitClass {
    let path = Path::new(arguments["config_dir"].as_str().unwrap_or_default());
    let preview = arguments["preview"] == true;
    let interactive = arguments["interactive"] == true;
    if preview && interactive {
        return output::emit_local(
            tool.name,
            "invalid_request",
            "project_init_preview_only",
            "preview first, then run the walkthrough separately",
        );
    }
    match initialize(path, preview, interactive) {
        Ok(body) => output::emit(&Envelope {
            tool: tool.name.to_owned(),
            status: if body["code"].is_null() { 200 } else { 409 },
            body,
        }),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => output::emit_local(
            tool.name,
            "invalid_request",
            "project_init_cancelled",
            "setup cancelled before saving",
        ),
        Err(e) if e.kind() == io::ErrorKind::NotConnected => output::emit_local(
            tool.name,
            "invalid_request",
            "project_init_terminal_required",
            "run the walkthrough in a terminal",
        ),
        Err(_) => output::emit_local(
            tool.name,
            "invalid_request",
            "project_init_unsafe",
            "choose a fresh destination under an existing writable parent or inspect the existing folder without following links",
        ),
    }
}

fn directory(parent: &File, name: &std::ffi::OsStr) -> io::Result<File> {
    Ok(openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

fn initialize(path: &Path, preview: bool, interactive: bool) -> io::Result<Value> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let mut base = File::open(if path.is_absolute() { "/" } else { "." })?;
    for part in parent.components() {
        match part {
            Component::Normal(segment) => base = directory(&base, segment)?,
            Component::RootDir | Component::CurDir => (),
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
    }
    let mut created = false;
    let leaf = match directory(&base, name) {
        Ok(dir) => Some(dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if preview {
                None
            } else {
                let edits = if interactive {
                    walkthrough::terminal()?
                } else {
                    walkthrough::Edits::new()
                };
                created = install(parent, &base, name, &edits)?;
                Some(directory(&base, name)?)
            }
        }
        Err(error) => return Err(error),
    };
    let mut observed = BTreeMap::new();
    let mut unknown = 0;
    if let Some(dir) = &leaf {
        inspect(dir, "", &mut observed, &mut unknown)?;
    }
    let files: Vec<_> = FILES
        .iter()
        .map(|(path, data)| {
            let hash = ContentHash::of(data);
            let current = observed.get(*path);
            let state = match current {
                None if leaf.is_none() => "would_create",
                None => "missing",
                Some(found) if found == &hash => "default",
                Some(_) => "edited",
            };
            json!({"path": path, "state": state, "default_sha256": hash, "sha256": current})
        })
        .collect();
    let status = if leaf.is_none() {
        "would_create"
    } else if observed.is_empty() || unknown != 0 {
        "unrecognized"
    } else if FILES
        .iter()
        .any(|(file, _)| !file.starts_with("optional/") && !observed.contains_key(*file))
    {
        "incomplete"
    } else if created {
        "created"
    } else {
        "existing"
    };
    let mut body =
        json!({"status": status, "preview": preview, "files": files, "unknown_count": unknown});
    if matches!(status, "unrecognized" | "incomplete") {
        body["code"] = "ensure_mismatch".into();
    } else {
        // Setup is a human checklist. File presence or edits cannot prove readiness.
        body["setup"] = json!({
            "required": true,
            "answers_saved": interactive && created,
            "guide": "README.md",
            "steps": [
                "Confirm project identity, repositories, tracker and roles in orchestration/, tracker/ and packs/.",
                "Set local paths, tools and endpoints in the private host.yml.",
                "Choose models and role bindings in orchestration/fleet.yml. Match slots to verified local aliases in host.yml.",
                "Sign in privately to providers, tracker and forge. Store only references in configuration.",
                "Check access, calibrate reviewers and verify independent routes before selecting this folder for work.",
                "Leave optional/ samples inactive unless separately authorized."
            ]
        });
    }
    Ok(body)
}

fn install(
    parent: &Path,
    base: &File,
    name: &std::ffi::OsStr,
    edits: &walkthrough::Edits,
) -> io::Result<bool> {
    let stage = tempfile::Builder::new()
        .prefix(".kontor-init-")
        .tempdir_in(parent)?;
    let holder = directory(
        base,
        stage
            .path()
            .file_name()
            .ok_or(io::ErrorKind::InvalidInput)?,
    )?;
    let root = stage.path().join("project");
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    for (relative, bytes) in FILES {
        let file = root.join(relative);
        builder.create(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let mut output = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(file)?;
        output.write_all(edits.get(relative).map_or(*bytes, Vec::as_slice))?;
    }
    match renameat_with(&holder, "project", base, name, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::EXIST) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Descend only through known directories. Never echo local names or values.
fn inspect(
    dir: &File,
    prefix: &str,
    files: &mut BTreeMap<String, ContentHash>,
    unknown: &mut usize,
) -> io::Result<()> {
    let mut entries = Dir::read_from(dir)?;
    while let Some(entry) = entries.read() {
        let entry = entry?;
        let name = entry
            .file_name()
            .to_str()
            .map_err(|_| io::ErrorKind::InvalidData)?;
        if matches!(name, "." | "..") {
            continue;
        }
        let path = format!("{prefix}{name}");
        if FILES.iter().any(|(file, _)| *file == path) {
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let file = File::from(openat(dir, name, flags, Mode::empty())?);
            let meta = file.metadata()?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            const LIMIT: u64 = 4 * 1024 * 1024;
            let mut bytes = Vec::new();
            if file.take(LIMIT + 1).read_to_end(&mut bytes)? as u64 > LIMIT {
                return Err(io::ErrorKind::InvalidData.into());
            }
            files.insert(path, ContentHash::of(&bytes));
        } else if FILES
            .iter()
            .any(|(file, _)| file.starts_with(&format!("{path}/")))
        {
            inspect(
                &directory(dir, name.as_ref())?,
                &format!("{path}/"),
                files,
                unknown,
            )?;
        } else {
            *unknown += 1;
        }
    }
    Ok(())
}
