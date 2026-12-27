//! One private attempt per linked checkout and task head. Never replace a
//! prior record or append to a changed file, including on refusal.
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

use rustix::fs::{Mode, OFlags, openat};
use serde_json::Value;

use super::{Result, Task};

pub(super) struct Intent<'a> {
    task: &'a Task,
    directory: &'a File,
    path: &'a Path,
    file: File,
    expected: Vec<u8>,
}

impl<'a> Intent<'a> {
    pub(super) fn create(task: &'a Task, directory: &'a File, path: &'a Path) -> Result<Self> {
        let fd = openat(
            directory,
            path.file_name().ok_or("invalid_task_git_directory")?,
            OFlags::CREATE
                | OFlags::EXCL
                | OFlags::RDWR
                | OFlags::APPEND
                | OFlags::CLOEXEC
                | OFlags::NOFOLLOW,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| "inspect_existing_integration_intent")?;
        Ok(Self {
            task,
            directory,
            path,
            file: File::from(fd),
            expected: Vec::new(),
        })
    }

    pub(super) fn owned(&self) -> bool {
        let Ok(dir) = fs::symlink_metadata(&self.task.git_dir) else {
            return false;
        };
        let Ok(initial) = self.file.metadata() else {
            return false;
        };
        let Ok(live) = fs::symlink_metadata(self.path) else {
            return false;
        };
        let mut actual = vec![0; self.expected.len()];
        dir.is_dir()
            && (dir.dev(), dir.ino()) == self.task.git_identity
            && live.is_file()
            && live.nlink() == 1
            && live.uid() == rustix::process::geteuid().as_raw()
            && live.mode() & 0o777 == 0o600
            && (initial.dev(), initial.ino()) == (live.dev(), live.ino())
            && live.len() == self.expected.len() as u64
            && self.file.read_exact_at(&mut actual, 0).is_ok()
            && actual == self.expected
    }

    pub(super) fn save(&mut self, record: &Value) -> bool {
        if !self.owned() {
            return false;
        }
        let line = format!("{record}\n");
        self.expected.extend_from_slice(line.as_bytes());
        self.file
            .write_all(line.as_bytes())
            .and_then(|_| self.file.sync_all())
            .and_then(|_| self.directory.sync_all())
            .is_ok()
            && self.owned()
    }
}
