//! Prove that the standard LFS bindings cannot be selected by this merge.
//! Read raw objects, index entries and attribute files. Never ask a filter
//! to process a sample or substitute settings to disable it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use kontor_core::id::ContentHash;
use kontor_core::publication::CommitSha;

use super::{Plan, Result, git, read};

const INVALID: &str = "unqualified_lfs_attributes";
const SETTINGS: &str = "unsupported_git_execution_settings";
const NAME: &str = ".gitattributes";

type Manifest = BTreeMap<PathBuf, (String, String)>;
type Files = BTreeMap<PathBuf, Option<(u64, u64, ContentHash)>>;

#[derive(PartialEq)]
pub(super) struct Proof {
    controls: Manifest,
    files: Files,
    locations: [PathBuf; 3],
    config: ContentHash,
}

fn bindings(root: &Path, ours: bool) -> Result<ContentHash> {
    // Keep every occurrence, including an earlier binding in another scope.
    let config = read(
        root,
        &[
            "config",
            "--null",
            "--get-regexp",
            if ours {
                r"^(filter\.|core\.attributesfile$|attr\.tree$|merge\.)"
            } else {
                r"^(filter\.|core\.attributesfile$|attr\.tree$|merge\..*\.driver$)"
            },
        ],
    )?;
    let mut entries: Vec<_> = config
        .split_terminator('\0')
        .filter(|s| !s.starts_with("core.attributesfile\n"))
        .collect();
    entries.sort_unstable();
    if ours && entries.pop() != Some("merge.ours.driver\ntrue") {
        return Err(SETTINGS);
    }
    if entries
        != [
            "filter.lfs.clean\ngit-lfs clean -- %f",
            "filter.lfs.process\ngit-lfs filter-process",
            "filter.lfs.required\ntrue",
            "filter.lfs.smudge\ngit-lfs smudge -- %f",
        ]
    {
        return Err(SETTINGS);
    }
    Ok(ContentHash::of(config.as_bytes()))
}

fn safe_attributes(data: &[u8], ours: bool) -> Result<()> {
    // Even a macro, unset attribute or ambiguous comment remains unqualified.
    // Git's built-in binary macro also supplies an implicit -merge.
    let contains = |word: &[u8]| {
        data.windows(word.len())
            .any(|w| w.eq_ignore_ascii_case(word))
    };
    if data.contains(&0)
        || contains(b"filter")
        || (ours && (contains(b"merge") || contains(b"binary")))
    {
        return Err(INVALID);
    }
    Ok(())
}

fn manifest(root: &Path, tree: Option<&str>, parents: &mut BTreeSet<PathBuf>) -> Result<Manifest> {
    let entries = match tree {
        Some(rev) => read(root, &["ls-tree", "-rz", rev])?,
        None => read(root, &["ls-files", "--stage", "-z"])?,
    };
    let mut controls = Manifest::new();
    for entry in entries.split_terminator('\0') {
        let (meta, name) = entry.split_once('\t').ok_or(INVALID)?;
        if name
            .split('/')
            .any(|s| matches!(s, "" | "." | "..") || s.eq_ignore_ascii_case(".git"))
        {
            return Err(INVALID);
        }
        let path = Path::new(name);
        if let Some(dir) = path.parent() {
            parents.insert(root.join(dir));
        }
        let leaf = name.rsplit('/').next().ok_or(INVALID)?;
        if !leaf.eq_ignore_ascii_case(NAME) {
            continue;
        }
        let fields: Vec<_> = meta.split(' ').collect();
        let (mode, oid) = match fields.as_slice() {
            [mode, "blob", oid] if tree.is_some() => (*mode, *oid),
            [mode, oid, "0"] if tree.is_none() => (*mode, *oid),
            _ => return Err(INVALID),
        };
        CommitSha::parse(oid).map_err(|_| INVALID)?;
        if leaf != NAME
            || !matches!(mode, "100644" | "100755")
            || controls
                .insert(root.join(path), (mode.to_owned(), oid.to_owned()))
                .is_some()
        {
            return Err(INVALID);
        }
    }
    Ok(controls)
}

fn inspect_file(path: &Path, files: &mut Files, ours: bool) -> Result<()> {
    let mut parent = PathBuf::new();
    for part in path.parent().ok_or(INVALID)?.components() {
        if !matches!(part, Component::RootDir | Component::Normal(_)) {
            return Err(INVALID);
        }
        parent.push(part);
        match fs::symlink_metadata(&parent) {
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Ok(info) if info.is_dir() => (),
            _ => return Err(INVALID),
        }
    }
    let fact = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Ok(before) if before.is_file() => {
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(
                    (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
                )
                .open(path)
                .map_err(|_| INVALID)?;
            let info = file.metadata().map_err(|_| INVALID)?;
            if !info.is_file() || (before.dev(), before.ino()) != (info.dev(), info.ino()) {
                return Err(INVALID);
            }
            let mut data = Vec::new();
            file.read_to_end(&mut data).map_err(|_| INVALID)?;
            safe_attributes(&data, ours)?;
            Some((info.dev(), info.ino(), ContentHash::of(&data)))
        }
        _ => return Err(INVALID),
    };
    files.insert(path.to_owned(), fact);
    Ok(())
}

fn inspect_checkout(
    root: &Path,
    parents: &BTreeSet<PathBuf>,
    files: &mut Files,
    ours: bool,
) -> Result<()> {
    // Include ignored and untracked files. A directory symlink may not stand
    // in for a parent of any existing or incoming tree entry.
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).map_err(|_| INVALID)? {
            let entry = entry.map_err(|_| INVALID)?;
            let name = entry.file_name();
            if name.eq_ignore_ascii_case(".git") {
                continue;
            }
            let kind = entry.file_type().map_err(|_| INVALID)?;
            let path = entry.path();
            if name.eq_ignore_ascii_case(NAME) {
                if name != NAME {
                    return Err(INVALID);
                }
                inspect_file(&path, files, ours)?;
            } else if kind.is_dir() {
                pending.push(path);
            } else if kind.is_symlink() && parents.iter().any(|p| p.starts_with(&path)) {
                return Err(INVALID);
            }
        }
    }
    Ok(())
}

fn git_path(root: &Path, args: &[&str]) -> Result<PathBuf> {
    let output = git(root).args(args).output().map_err(|_| INVALID)?;
    let raw = std::str::from_utf8(&output.stdout)
        .map_err(|_| INVALID)?
        .strip_suffix('\n')
        .ok_or(INVALID)?;
    if !output.status.success() || raw.is_empty() || raw.contains(['\r', '\n', '\0']) {
        return Err(INVALID);
    }
    let path = root.join(raw);
    if path.starts_with(root) || path.components().any(|c| c == Component::ParentDir) {
        return Err(INVALID);
    }
    // An "external" path under the checkout could be replaced by this
    // merge. Check physical directory identity as well as path spelling.
    let owner = fs::metadata(root).map_err(|_| INVALID)?;
    for parent in path.ancestors().skip(1) {
        match fs::symlink_metadata(parent) {
            Ok(info) if (info.dev(), info.ino()) == (owner.dev(), owner.ino()) => {
                return Err(INVALID);
            }
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(INVALID),
            _ => (),
        }
    }
    Ok(path)
}

impl Proof {
    pub(super) fn capture(plan: &Plan, base: &str, ours: bool) -> Result<Self> {
        let root = &plan.target;
        let config = bindings(root, ours)?;
        let ancestor = read(root, &["merge-base", "--all", &plan.pin, base])?;
        CommitSha::parse(&ancestor).map_err(|_| "ambiguous_merge_base")?;
        let mut parents = BTreeSet::new();
        let controls = manifest(root, Some(&plan.pin), &mut parents)?;
        for tree in [Some(base), Some(ancestor.as_str()), None] {
            if manifest(root, tree, &mut parents)? != controls {
                return Err(INVALID);
            }
        }
        let mut files = Files::new();
        for (path, (_, oid)) in &controls {
            let blob = git(root)
                .args(["cat-file", "blob", oid])
                .output()
                .map_err(|_| INVALID)?;
            if !blob.status.success() {
                return Err(INVALID);
            }
            safe_attributes(&blob.stdout, ours)?;
            inspect_file(path, &mut files, ours)?;
        }
        let locations = [
            git_path(
                root,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "info/attributes",
                ],
            )?,
            git_path(root, &["var", "GIT_ATTR_GLOBAL"])?,
            git_path(root, &["var", "GIT_ATTR_SYSTEM"])?,
        ];
        let [local, global, system] = &locations;
        inspect_file(local, &mut files, ours)?;
        inspect_file(global, &mut files, ours)?;
        // Git may resolve its system file through an OS directory alias.
        // Require a root-owned alias to a protected system directory, bind
        // both names and inspect the real control, even when absent.
        let dir = system.parent().ok_or(INVALID)?;
        let mut resolved = system.clone();
        if let Ok(meta) = fs::symlink_metadata(dir)
            && meta.is_symlink()
        {
            let physical = dir.canonicalize().map_err(|_| INVALID)?;
            let dest = fs::metadata(&physical).map_err(|_| INVALID)?;
            if !cfg!(target_os = "macos")
                || system != Path::new("/etc/gitattributes")
                || physical != Path::new("/private/etc")
                || meta.uid() != 0
                || dest.uid() != 0
                || !dest.is_dir()
                || dest.mode() & 0o022 != 0
            {
                return Err(INVALID);
            }
            resolved = physical.join(system.file_name().ok_or(INVALID)?);
        }
        inspect_file(&resolved, &mut files, ours)?;
        inspect_checkout(root, &parents, &mut files, ours)?;
        if bindings(root, ours)? != config {
            return Err(SETTINGS);
        }
        Ok(Self {
            controls,
            files,
            locations,
            config,
        })
    }

    pub(super) fn verify_projection(&self, root: &Path, tree: &str) -> Result<()> {
        if manifest(root, Some(tree), &mut BTreeSet::new())? != self.controls {
            return Err(INVALID);
        }
        Ok(())
    }
}
