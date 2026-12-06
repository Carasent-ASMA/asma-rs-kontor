//! Local discovery of configured repositories and worktrees.
//!
//! # What is read
//!
//! Exactly the plan-shaped Markdown the existing direct reader recognises:
//! tracked files under `_docs/`, `plan/` and `plans/`; `.github/plans` only on a
//! root that explicitly permits it; and non-ignored untracked files marked as
//! drafts. A QNR file under `.github/plans/qnr` is an execution unit, never an
//! epic.
//!
//! # What is never read
//!
//! A symlink reached through repository discovery, a file over 2 MiB, anything
//! outside a configured root, and any file whose path is not plan-shaped. The
//! scanner does not open `.env`, credential stores, tokens or provider homes.
//!
//! # Why `git` and not a watch
//!
//! `git ls-files` is the one operation that can distinguish tracked from
//! non-ignored untracked content without re-implementing `.gitignore` rules.
//! Watches would only accelerate a sweep; correctness never depends on one
//! being delivered, so this module installs none.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant as StdInstant};

use kontor_core::id::Timestamp;
use serde::Deserialize;
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::time::Instant;

use crate::config::{
    CatalogSettings, OperatorSource, RepositoryConfig, SourceKind, SourceRevisionKind, valid_epic,
    valid_logical_plan_id, valid_workstream,
};
use crate::contract::{
    AssociationKind, AssociationRelation, Conflict, ConflictKind, ContentKind, ContentRevision,
    Diagnostic, DiagnosticSeverity, EntryKind, RegistryState, RegistryStatus, RepositoryCoverage,
    RepositoryState, RevisionKind,
};
use crate::store::{ObservedAssociation, ObservedEntry, ObservedOccurrence, ScannedRoot};

/// A bounded file read's ceiling, matching the existing direct reader.
pub const MAX_SOURCE_BYTES: u64 = 2 * 1024 * 1024;
/// The maximum plan documents one sweep will retain.
pub const MAX_ENTRIES: usize = 4096;
/// The maximum Markdown paths one repository will consider.
pub const MAX_PATHS: usize = 8192;
/// The per-git-command deadline.
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
/// Readers one catalog instance may have in flight at once.
const READER_SLOTS: usize = 4;
/// Native readers the whole process may have in flight at once.
///
/// A per-instance pool alone cannot bound readers retained by a replaced
/// `Discovery`: a stuck native call outlives the attempt that started it. This
/// ceiling is charged by the reader itself and released only when that reader
/// exits, so a replacement instance cannot multiply stuck readers.
const PROCESS_READER_SLOTS: usize = 16;
/// How long one file may take before the sweep treats it as unknown.
const DEFAULT_READ_BUDGET: Duration = Duration::from_secs(5);
/// How often a waiting caller re-checks cancellation and its deadline.
const READER_POLL: Duration = Duration::from_millis(20);
/// The reader thread only holds a small stack; bytes live on the heap.
const READER_STACK_BYTES: usize = 256 * 1024;

/// A control seam for the reader-spawn refusal path. The real failure is an
/// OS refusal to create the thread; the test needs the same typed answer
/// without depending on a host-specific resource limit.
#[cfg(test)]
static FAIL_READER_SPAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static PROCESS_READERS: LazyLock<Mutex<ProcessReaderState>> =
    LazyLock::new(|| Mutex::new(ProcessReaderState::new(PROCESS_READER_SLOTS)));

struct ProcessReaderState {
    limit: usize,
    in_flight: usize,
}

impl ProcessReaderState {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            in_flight: 0,
        }
    }
}

struct ProcessReaderGuard;

impl ProcessReaderGuard {
    fn acquire() -> Option<Self> {
        let mut state = PROCESS_READERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.in_flight >= state.limit {
            return None;
        }
        state.in_flight += 1;
        Some(Self)
    }
}

impl Drop for ProcessReaderGuard {
    fn drop(&mut self) {
        let mut state = PROCESS_READERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.in_flight = state.in_flight.saturating_sub(1);
    }
}

/// The process-wide reader count, for diagnostics and controls.
fn process_readers_in_flight() -> usize {
    PROCESS_READERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .in_flight
}

#[cfg(test)]
fn set_process_reader_limit(limit: usize) {
    PROCESS_READERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .limit = limit.max(1);
}

#[cfg(test)]
fn reset_process_reader_state() {
    let mut state = PROCESS_READERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    state.limit = PROCESS_READER_SLOTS;
    state.in_flight = 0;
}

/// One reserved native read. The guard is moved into the reader thread and is
/// the only release path, so accounting persists exactly until the reader
/// exits, even when the waiting sweep has already given up.
struct ReaderGuard {
    inner: Arc<Mutex<ReaderState>>,
    path: PathBuf,
}

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.in_flight.remove(&self.path);
        state.free = state.free.saturating_add(1);
    }
}

struct ReaderState {
    free: usize,
    in_flight: BTreeMap<PathBuf, InFlightRead>,
}

/// Per-instance reader accounting and in-flight/quarantine records.
#[derive(Clone)]
struct ReaderPool {
    inner: Arc<Mutex<ReaderState>>,
}

impl Default for ReaderPool {
    fn default() -> Self {
        Self::new(READER_SLOTS)
    }
}

impl ReaderPool {
    fn new(slots: usize) -> Self {
        let slots = slots.max(1);
        Self {
            inner: Arc::new(Mutex::new(ReaderState {
                free: slots,
                in_flight: BTreeMap::new(),
            })),
        }
    }

    /// Reserve one reader for `path`.
    ///
    /// The path check and the slot reservation happen under one lock: a path
    /// already being read is refused as in-flight, so a retry cannot add a
    /// duplicate reader for the same stuck file.
    fn begin(
        &self,
        stage: &'static str,
        subject: Option<String>,
        path: &Path,
    ) -> Result<ReaderGuard, ReadRefusal> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = state.in_flight.get(path) {
            return Err(ReadRefusal::InFlight(entry.clone()));
        }
        if state.free == 0 {
            return Err(ReadRefusal::Capacity {
                in_flight: state.in_flight.values().cloned().collect(),
            });
        }
        state.free -= 1;
        state.in_flight.insert(
            path.to_path_buf(),
            InFlightRead {
                stage,
                subject,
                path: path.to_path_buf(),
                since: StdInstant::now(),
            },
        );
        Ok(ReaderGuard {
            inner: Arc::clone(&self.inner),
            path: path.to_path_buf(),
        })
    }

    fn snapshot(&self) -> Vec<InFlightRead> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .in_flight
            .values()
            .cloned()
            .collect()
    }

    #[cfg(test)]
    fn in_flight(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .in_flight
            .len()
    }
}

/// A read the caller may still wait for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadPolicy {
    Registry,
    RepositoryPlan,
    ExplicitSource,
    #[allow(dead_code)]
    BytesOnly,
}

#[derive(Clone, Debug)]
struct InFlightRead {
    stage: &'static str,
    subject: Option<String>,
    path: PathBuf,
    since: StdInstant,
}

#[derive(Debug)]
enum ReadRefusal {
    InFlight(InFlightRead),
    Capacity { in_flight: Vec<InFlightRead> },
}

impl ReadRefusal {
    fn describe(&self) -> String {
        match self {
            Self::InFlight(entry) => format!(
                "is already being read ({}, {} ms)",
                describe_read(entry),
                entry.since.elapsed().as_millis()
            ),
            Self::Capacity { in_flight } => format!(
                "could not start because this instance's reader capacity is exhausted ({} in flight)",
                in_flight.len()
            ),
        }
    }
}

#[derive(Debug)]
enum ReadFailure {
    Interrupted,
    Timeout {
        path: PathBuf,
        in_flight: Vec<InFlightRead>,
    },
    Refused {
        path: PathBuf,
        refusal: ReadRefusal,
    },
    ProcessCapacity {
        path: PathBuf,
        in_flight: usize,
    },
    Missing {
        path: PathBuf,
    },
    NotFile {
        path: PathBuf,
    },
    Unreadable {
        path: PathBuf,
        kind: std::io::ErrorKind,
    },
    /// A reader could not be started or ended without an answer. This is
    /// unknown work, never evidence that the target is absent or invalid.
    Unavailable {
        path: PathBuf,
        kind: std::io::ErrorKind,
    },
    Unbounded {
        path: PathBuf,
        len: u64,
    },
    Symlink {
        path: PathBuf,
    },
}

impl ReadFailure {
    /// Whether this failure leaves the input unknown rather than definitively
    /// absent or invalid. Unknown work must never be promoted as complete.
    fn unknown(&self) -> bool {
        matches!(
            self,
            Self::Interrupted
                | Self::Timeout { .. }
                | Self::Refused { .. }
                | Self::ProcessCapacity { .. }
                | Self::Unavailable { .. }
        )
    }

    fn describe(&self) -> String {
        match self {
            Self::Interrupted => "was interrupted before it returned".to_owned(),
            Self::Timeout { path, in_flight } => format!(
                "did not return within the read budget at `{}` (readers still in flight: {})",
                path.display(),
                describe_in_flight(in_flight)
            ),
            Self::Refused { path, refusal } => {
                format!("{} at `{}`", refusal.describe(), path.display())
            }
            Self::ProcessCapacity { path, in_flight } => format!(
                "could not start a reader at `{}` because the process reader ceiling is exhausted ({in_flight} process readers in flight)",
                path.display()
            ),
            Self::Missing { path } => format!("does not exist at `{}`", path.display()),
            Self::NotFile { path } => format!("is not a regular file at `{}`", path.display()),
            Self::Unreadable { path, kind } => {
                format!("could not be read at `{}` ({kind})", path.display())
            }
            Self::Unavailable { path, kind } => format!(
                "could not start or finish a reader at `{}` ({kind})",
                path.display()
            ),
            Self::Unbounded { path, len } => {
                format!("is larger than 2 MiB at `{}` ({len} bytes)", path.display())
            }
            Self::Symlink { path } => {
                format!("is a symlink at `{}` and was not followed", path.display())
            }
        }
    }

    #[allow(dead_code)]
    fn into_io(self) -> std::io::Error {
        match self {
            Self::Interrupted => std::io::ErrorKind::Interrupted.into(),
            Self::Timeout { .. } => std::io::ErrorKind::TimedOut.into(),
            Self::Refused { .. } | Self::ProcessCapacity { .. } => {
                std::io::ErrorKind::WouldBlock.into()
            }
            Self::Missing { .. } => std::io::ErrorKind::NotFound.into(),
            Self::NotFile { .. } | Self::Symlink { .. } => std::io::ErrorKind::InvalidInput.into(),
            Self::Unreadable { kind, .. } | Self::Unavailable { kind, .. } => kind.into(),
            Self::Unbounded { .. } => std::io::ErrorKind::InvalidData.into(),
        }
    }
}

fn describe_read(entry: &InFlightRead) -> String {
    match &entry.subject {
        Some(subject) => format!("{} `{subject}`", entry.stage),
        None => entry.stage.to_owned(),
    }
}

fn describe_in_flight(entries: &[InFlightRead]) -> String {
    if entries.is_empty() {
        return "none".to_owned();
    }
    entries
        .iter()
        .map(|entry| {
            format!(
                "{} at {} ({} ms)",
                describe_read(entry),
                entry.path.display(),
                entry.since.elapsed().as_millis()
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// One completed bounded read, including the metadata the sweep needs.
struct ReadReceipt {
    canonical: PathBuf,
    bytes: Vec<u8>,
    modified_at: String,
    byte_length: u64,
}

/// Read at most the configured ceiling even if a file grows after its metadata
/// check. The hook path is bounded the same way after it returns.
fn bounded_file_read(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn check_bound(bytes: Vec<u8>, path: &Path) -> Result<Vec<u8>, ReadFailure> {
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        Err(ReadFailure::Unbounded {
            path: path.to_path_buf(),
            len: bytes.len() as u64,
        })
    } else {
        Ok(bytes)
    }
}

fn file_modified_at(metadata: &std::fs::Metadata) -> String {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .and_then(|seconds| Timestamp::from_second(seconds).ok())
        .map_or_else(|| Timestamp::now().to_string(), |time| time.to_string())
}

fn perform_read(
    policy: ReadPolicy,
    path: &Path,
    read: &ReadFile,
) -> Result<ReadReceipt, ReadFailure> {
    let map_io = |error: std::io::Error, path: &Path| match error.kind() {
        std::io::ErrorKind::NotFound => ReadFailure::Missing {
            path: path.to_path_buf(),
        },
        kind => ReadFailure::Unreadable {
            path: path.to_path_buf(),
            kind,
        },
    };
    match policy {
        ReadPolicy::BytesOnly => {
            let bytes = read(path).map_err(|error| map_io(error, path))?;
            let bytes = check_bound(bytes, path)?;
            Ok(ReadReceipt {
                canonical: path.to_path_buf(),
                byte_length: bytes.len() as u64,
                bytes,
                modified_at: Timestamp::now().to_string(),
            })
        }
        ReadPolicy::Registry => {
            let metadata = std::fs::metadata(path).map_err(|error| map_io(error, path))?;
            if !metadata.is_file() {
                return Err(ReadFailure::NotFile {
                    path: path.to_path_buf(),
                });
            }
            if metadata.len() > MAX_SOURCE_BYTES {
                return Err(ReadFailure::Unbounded {
                    path: path.to_path_buf(),
                    len: metadata.len(),
                });
            }
            let bytes = read(path).map_err(|error| map_io(error, path))?;
            let bytes = check_bound(bytes, path)?;
            let byte_length = bytes.len() as u64;
            let modified_at = file_modified_at(&metadata);
            Ok(ReadReceipt {
                canonical: path.to_path_buf(),
                bytes,
                modified_at,
                byte_length,
            })
        }
        ReadPolicy::ExplicitSource => {
            let canonical = std::fs::canonicalize(path).map_err(|error| map_io(error, path))?;
            let metadata =
                std::fs::symlink_metadata(&canonical).map_err(|error| map_io(error, &canonical))?;
            if !metadata.is_file() {
                return Err(ReadFailure::NotFile { path: canonical });
            }
            if metadata.len() > MAX_SOURCE_BYTES {
                return Err(ReadFailure::Unbounded {
                    path: canonical.clone(),
                    len: metadata.len(),
                });
            }
            let bytes = read(&canonical).map_err(|error| map_io(error, &canonical))?;
            let bytes = check_bound(bytes, &canonical)?;
            let byte_length = bytes.len() as u64;
            let modified_at = file_modified_at(&metadata);
            Ok(ReadReceipt {
                canonical,
                bytes,
                modified_at,
                byte_length,
            })
        }
        ReadPolicy::RepositoryPlan => {
            let metadata = std::fs::symlink_metadata(path).map_err(|error| map_io(error, path))?;
            if metadata.file_type().is_symlink() {
                return Err(ReadFailure::Symlink {
                    path: path.to_path_buf(),
                });
            }
            if !metadata.is_file() {
                return Err(ReadFailure::NotFile {
                    path: path.to_path_buf(),
                });
            }
            if metadata.len() > MAX_SOURCE_BYTES {
                return Err(ReadFailure::Unbounded {
                    path: path.to_path_buf(),
                    len: metadata.len(),
                });
            }
            let canonical = std::fs::canonicalize(path).map_err(|error| map_io(error, path))?;
            let bytes = read(&canonical).map_err(|error| map_io(error, &canonical))?;
            let bytes = check_bound(bytes, &canonical)?;
            let byte_length = bytes.len() as u64;
            let modified_at = file_modified_at(&metadata);
            Ok(ReadReceipt {
                canonical,
                bytes,
                modified_at,
                byte_length,
            })
        }
    }
}

/// The result of one discovery pass.
#[derive(Debug, Clone)]
pub struct Discovered {
    /// Staged entries.
    pub entries: Vec<ObservedEntry>,
    /// Per-repository coverage.
    pub coverage: Vec<RepositoryCoverage>,
    /// Attempt-level diagnostics.
    pub diagnostics: Vec<String>,
    /// The registry projection.
    pub registry: RegistryStatus,
    /// Files considered.
    pub files_seen: usize,
    /// Whether every configured root was attempted before the budget expired.
    pub finished: bool,
    /// Roots whose complete contents were read in this pass.
    ///
    /// Only these may be used to prove absence: a failed, partial or unreached
    /// root has not been read completely, so nothing it held can be called
    /// deleted.
    pub scanned_roots: Vec<ScannedRoot>,
}

/// Discover everything the effective settings name.
///
/// The budget is checked between roots and between files. Running out is a
/// partial pass (`finished = false`), never an error and never deletion.
pub async fn discover(settings: &CatalogSettings, now: Timestamp) -> Discovered {
    let budget = Duration::from_secs(settings.scan_budget_seconds.clamp(1, 3600));
    discover_with_budget(settings, now, budget).await
}

/// Discover with an explicit budget.
pub async fn discover_with_budget(
    settings: &CatalogSettings,
    now: Timestamp,
    budget: Duration,
) -> Discovered {
    Discovery::default().scan(settings, now, budget).await
}

// A daemon normally has one Catalog, but standalone discovery and separate
// Catalog instances in one process also share a finite, non-queuing ceiling.
static PROCESS_SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(8)));

type ReadFile = dyn Fn(&Path) -> std::io::Result<Vec<u8>> + Send + Sync;

pub(crate) struct Discovery {
    slot: Arc<Semaphore>,
    readers: ReaderPool,
    #[cfg(test)]
    read: Option<Arc<ReadFile>>,
    #[cfg(test)]
    read_budget: Option<Duration>,
}

impl Default for Discovery {
    fn default() -> Self {
        Self {
            slot: Arc::new(Semaphore::new(1)),
            readers: ReaderPool::default(),
            #[cfg(test)]
            read: None,
            #[cfg(test)]
            read_budget: None,
        }
    }
}

impl Discovery {
    /// Run the read-only sweep off the daemon's executor.
    ///
    /// The discovery worker owns its slot until it exits; a native read owns a
    /// reader slot and a process-wide reader charge until *that* call exits.
    /// The two accountings are independent, so a replacement attempt can make
    /// progress while an older reader is still blocked, without ever queueing
    /// an unbounded number of readers behind it.
    pub(crate) async fn scan(
        &self,
        settings: &CatalogSettings,
        now: Timestamp,
        budget: Duration,
    ) -> Discovered {
        let deadline = Instant::now() + budget;
        let Ok(slot) = Arc::clone(&self.slot).try_acquire_owned() else {
            return Discovered::interrupted(
                settings,
                "A previous discovery worker is still in flight.",
            );
        };
        let Ok(process_slot) = Arc::clone(&PROCESS_SLOTS).try_acquire_owned() else {
            return Discovered::interrupted(
                settings,
                "The process discovery worker limit is in use.",
            );
        };
        let inputs = settings.clone();
        let (reply, result) = oneshot::channel();
        let (cancel, stopping) = watch::channel(());
        let read: Arc<ReadFile> = Arc::new(bounded_file_read);
        #[cfg(test)]
        let read = self.read.clone().unwrap_or(read);
        let readers = self.readers.clone();
        #[cfg(test)]
        let read_budget = self.read_budget.unwrap_or(DEFAULT_READ_BUDGET);
        #[cfg(not(test))]
        let read_budget = DEFAULT_READ_BUDGET;
        // An in-flight spawn_blocking task would keep the daemon runtime alive
        // on shutdown. This detached worker has its own executor for the
        // existing Git child deadlines and holds no catalog or Realm state.
        let worker = std::thread::Builder::new()
            .name("kontor-plan-discovery".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let discovered = runtime.block_on(async {
                    let mut cancelled = stopping.clone();
                    tokio::select! {
                        biased;
                        _ = cancelled.changed() => None,
                        discovered = discover_until(
                            &inputs,
                            now,
                            deadline,
                            &stopping,
                            read,
                            readers,
                            read_budget,
                        ) => Some(discovered),
                    }
                });
                drop(runtime);
                drop(process_slot);
                drop(slot);
                if let Some(discovered) = discovered {
                    let _ = reply.send(discovered);
                }
            });
        let outcome = if worker.is_err() {
            Discovered::interrupted(settings, "The discovery worker could not start.")
        } else {
            tokio::select! {
                biased;
                () = tokio::time::sleep_until(deadline) => {
                    let blocked = self.readers.snapshot();
                    let reason = if blocked.is_empty() {
                        "The discovery deadline elapsed before the worker returned.".to_owned()
                    } else {
                        format!(
                            "The discovery deadline elapsed before the worker returned. Readers still in flight: {}.",
                            describe_in_flight(&blocked)
                        )
                    };
                    Discovered::interrupted(settings, &reason)
                }
                result = result => result.unwrap_or_else(|_| {
                    Discovered::interrupted(settings, "The discovery worker stopped before returning coverage.")
                }),
            }
        };
        drop(cancel);
        outcome
    }
}

impl Discovered {
    pub(crate) fn interrupted(settings: &CatalogSettings, reason: &str) -> Self {
        let path = settings
            .registry_path
            .as_ref()
            .map(|path| path.display().to_string());
        Self {
            entries: Vec::new(),
            coverage: settings.repositories.iter().map(not_reached).collect(),
            diagnostics: vec![reason.to_owned()],
            registry: RegistryStatus {
                state: if path.is_some() {
                    RegistryState::Invalid
                } else {
                    RegistryState::Absent
                },
                path,
                revision: None,
                workstreams: 0,
                diagnostics: vec![reason.to_owned()],
            },
            files_seen: 0,
            finished: false,
            scanned_roots: Vec::new(),
        }
    }
}

fn not_reached(repository: &RepositoryConfig) -> RepositoryCoverage {
    RepositoryCoverage {
        root: repository.root.display().to_string(),
        repository_id: None,
        head: None,
        state: RepositoryState::NotReached,
        files_seen: 0,
        entries_observed: 0,
        github_plans_permitted: repository.include_github_plans,
        error: None,
    }
}

struct Scan<'a> {
    deadline: Instant,
    stopping: &'a watch::Receiver<()>,
    read: Arc<ReadFile>,
    readers: &'a ReaderPool,
    read_budget: Duration,
}

impl Scan<'_> {
    fn interrupted(&self) -> bool {
        self.stopping.has_changed().is_err() || Instant::now() >= self.deadline
    }

    fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Perform one bounded native read, attributed to its stage and subject.
    ///
    /// The reservation is taken before the thread starts. The thread owns the
    /// reservation until it exits, so a timed-out read stays accounted in the
    /// per-instance pool and the process-wide ceiling; its reply channel is
    /// dropped, so late bytes can never be published.
    fn read_source(
        &self,
        policy: ReadPolicy,
        stage: &'static str,
        subject: Option<&str>,
        path: &Path,
    ) -> Result<ReadReceipt, ReadFailure> {
        if self.interrupted() {
            return Err(ReadFailure::Interrupted);
        }
        let guard = self
            .readers
            .begin(stage, subject.map(ToOwned::to_owned), path)
            .map_err(|refusal| ReadFailure::Refused {
                path: path.to_path_buf(),
                refusal,
            })?;
        let Some(process_guard) = ProcessReaderGuard::acquire() else {
            return Err(ReadFailure::ProcessCapacity {
                path: path.to_path_buf(),
                in_flight: process_readers_in_flight(),
            });
        };
        #[cfg(test)]
        if FAIL_READER_SPAWN.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ReadFailure::Unavailable {
                path: path.to_path_buf(),
                kind: std::io::ErrorKind::Other,
            });
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let read = Arc::clone(&self.read);
        let owned_path = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("kontor-plan-reader".into())
            .stack_size(READER_STACK_BYTES)
            .spawn(move || {
                let result = perform_read(policy, &owned_path, read.as_ref());
                let _ = sender.send(result);
                drop(process_guard);
                drop(guard);
            });
        if let Err(error) = spawned {
            return Err(ReadFailure::Unavailable {
                path: path.to_path_buf(),
                kind: error.kind(),
            });
        }
        let read_deadline = StdInstant::now() + self.read_budget.min(self.remaining());
        loop {
            if self.interrupted() {
                return Err(ReadFailure::Interrupted);
            }
            let remaining = read_deadline.saturating_duration_since(StdInstant::now());
            if remaining.is_zero() {
                return Err(ReadFailure::Timeout {
                    path: path.to_path_buf(),
                    in_flight: self.readers.snapshot(),
                });
            }
            match receiver.recv_timeout(remaining.min(READER_POLL)) {
                Ok(Ok(receipt)) => {
                    if self.interrupted() {
                        return Err(ReadFailure::Interrupted);
                    }
                    return Ok(receipt);
                }
                Ok(Err(failure)) => return Err(failure),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(ReadFailure::Unavailable {
                        path: path.to_path_buf(),
                        kind: std::io::ErrorKind::Other,
                    });
                }
            }
        }
    }

    /// The bytes-only seam retained for the cancellation contract and future
    /// callers that do not need the policy-specific receipt.
    #[allow(dead_code)]
    fn read_file(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        self.read_source(ReadPolicy::BytesOnly, "read", None, path)
            .map(|receipt| receipt.bytes)
            .map_err(ReadFailure::into_io)
    }
}

async fn discover_until(
    settings: &CatalogSettings,
    now: Timestamp,
    deadline: Instant,
    stopping: &watch::Receiver<()>,
    read: Arc<ReadFile>,
    readers: ReaderPool,
    read_budget: Duration,
) -> Discovered {
    let scan = Scan {
        deadline,
        stopping,
        read,
        readers: &readers,
        read_budget,
    };
    if scan.interrupted() {
        return Discovered::interrupted(settings, "Discovery stopped before reading the catalog.");
    }
    let mut diagnostics = Vec::new();
    let registry = read_registry(settings.registry_path.as_deref(), &mut diagnostics, &scan);
    let mut coverage = Vec::new();
    let mut staged: BTreeMap<String, ObservedEntry> = BTreeMap::new();
    let mut files_seen = 0usize;
    let mut finished = !registry.unknown;
    let mut scanned_roots = Vec::new();

    for repository in &settings.repositories {
        if scan.interrupted() {
            finished = false;
            coverage.push(not_reached(repository));
            continue;
        }
        let outcome = scan_repository(repository, &registry, now, &scan).await;
        files_seen += outcome.coverage.files_seen;
        if outcome.coverage.state == RepositoryState::Scanned
            && let Some(id) = &outcome.coverage.repository_id
        {
            scanned_roots.push(ScannedRoot {
                repository_id: id.clone(),
                repository_root: outcome.coverage.root.clone(),
            });
        }
        diagnostics.extend(outcome.diagnostics);
        for entry in outcome.entries {
            merge_entry(&mut staged, entry);
        }
        coverage.push(outcome.coverage);
    }

    let identities: Vec<(PathBuf, String)> = coverage
        .iter()
        .filter_map(|repository| {
            repository
                .repository_id
                .clone()
                .map(|id| (PathBuf::from(&repository.root), id))
        })
        .collect();
    for source in &settings.sources {
        if source.kind != SourceKind::Plan {
            continue;
        }
        if scan.interrupted() {
            finished = false;
            diagnostics.push(format!(
                "The scan budget expired before explicit source `{}` was read.",
                source.id
            ));
            continue;
        }
        let result = read_explicit_source(source, &identities, now, &scan);
        if scan.interrupted() {
            finished = false;
            break;
        }
        match result {
            Ok((entry, extra)) => {
                diagnostics.extend(extra);
                merge_entry(&mut staged, entry);
            }
            Err(failure) => {
                let absent = failure.diagnostic.code == "explicit_source_absent";
                diagnostics.push(failure.diagnostic.message);
                if failure.unknown {
                    // An unread input is not evidence that the whole scope was
                    // read. The sweep stays incomplete so no prior fact is
                    // promoted or tombstoned on its behalf.
                    finished = false;
                }
                if !absent {
                    // A source that is not a readable plan document is one bad
                    // source, not evidence that the whole root was read. Drop
                    // the containing root's absence evidence so its occurrence
                    // cannot be tombstoned. When the reader never established
                    // a canonical target, withhold every root's evidence rather
                    // than touch the failed path a second time.
                    match failure.canonical {
                        Some(canonical) => {
                            scanned_roots.retain(|root| {
                                let root_path = Path::new(&root.repository_root);
                                !source.path.starts_with(root_path)
                                    && !canonical.starts_with(root_path)
                            });
                        }
                        None => scanned_roots.clear(),
                    }
                }
            }
        }
    }

    // Explicit and declared associations can disagree. The operator's explicit
    // choice is retained; the declaration is retained as a conflicting
    // declaration, and neither creates a registry entry or a verified join.
    for entry in staged.values_mut() {
        apply_association_conflicts(entry, &registry, now);
    }

    let mut entries: Vec<ObservedEntry> = staged.into_values().collect();
    if entries.len() > MAX_ENTRIES {
        diagnostics.push(format!(
            "The sweep observed more than {MAX_ENTRIES} plan documents; the extra documents were not retained, so this sweep cannot prove absence."
        ));
        entries.truncate(MAX_ENTRIES);
        finished = false;
        scanned_roots.clear();
    }
    scan_epic_duplicates(&mut entries, now, &mut diagnostics);
    if scan.interrupted() {
        finished = false;
        scanned_roots.clear();
    }

    Discovered {
        entries,
        coverage,
        diagnostics,
        registry: registry.status,
        files_seen,
        finished,
        scanned_roots,
    }
}

struct RepositoryScan {
    coverage: RepositoryCoverage,
    entries: Vec<ObservedEntry>,
    diagnostics: Vec<String>,
}

struct RegistryProjection {
    status: RegistryStatus,
    keys: BTreeSet<String>,
    /// The registry bytes were not obtained because the read is unknown, not
    /// because the registry is absent or invalid. The sweep must not replace
    /// the prior projection in that case.
    unknown: bool,
}

async fn scan_repository(
    repository: &RepositoryConfig,
    registry: &RegistryProjection,
    now: Timestamp,
    scan: &Scan<'_>,
) -> RepositoryScan {
    let deadline = scan.deadline;
    let mut diagnostics = Vec::new();
    let mut partial = false;
    let configured = match std::fs::canonicalize(&repository.root) {
        Ok(root) if root.is_dir() => root,
        Ok(_) => {
            return failed_repository(
                repository,
                "The configured repository root is not a directory.".to_owned(),
            );
        }
        Err(error) => {
            return failed_repository(
                repository,
                format!(
                    "The configured repository root could not be resolved ({}).",
                    error.kind()
                ),
            );
        }
    };
    let top_level = match git(&configured, &["rev-parse", "--show-toplevel"], deadline).await {
        Ok(text) => canonicalize_text(&text),
        Err(error) => {
            return failed_repository(
                repository,
                format!("The configured root is not a readable git working tree ({error})."),
            );
        }
    };
    if top_level.as_deref() != Some(configured.as_path()) {
        return failed_repository(
            repository,
            "The configured root is not the repository top level; a wider scan was refused."
                .to_owned(),
        );
    }
    let common = match git(&configured, &["rev-parse", "--git-common-dir"], deadline).await {
        Ok(text) => common_directory(&configured, &text),
        Err(error) => {
            return failed_repository(
                repository,
                format!("The repository identity could not be read ({error})."),
            );
        }
    };
    let head = git(&configured, &["rev-parse", "HEAD"], deadline)
        .await
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let repository_id = format!(
        "repo-{}",
        &crate::config::sha256(common.to_string_lossy().as_bytes())[..16]
    );

    let tracked = match git(&configured, &["ls-files", "-z", "--", "*.md"], deadline).await {
        Ok(text) => split_paths(&text),
        Err(error) => {
            return failed_repository(
                repository,
                format!("Tracked files could not be listed ({error})."),
            );
        }
    };
    let untracked = match git(
        &configured,
        &[
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--",
            "*.md",
        ],
        deadline,
    )
    .await
    {
        Ok(text) => split_paths(&text),
        Err(error) => {
            diagnostics.push(format!(
                "Ignored/untracked files could not be listed for one repository ({error}); this root cannot prove absence."
            ));
            partial = true;
            Vec::new()
        }
    };

    let mut candidates: Vec<(String, ContentKind)> = Vec::new();
    for path in tracked {
        if candidate_path(&path, repository.include_github_plans) {
            candidates.push((path, ContentKind::Tracked));
        }
    }
    for path in untracked {
        if candidate_path(&path, repository.include_github_plans) {
            candidates.push((path, ContentKind::UntrackedDraft));
        }
    }
    candidates.sort_by(|left, right| left.0.cmp(&right.0));
    candidates.dedup_by(|left, right| left.0 == right.0);
    if candidates.len() > MAX_PATHS {
        diagnostics.push(format!(
            "One repository listed more than {MAX_PATHS} candidate Markdown paths; the extra paths were not read, so this root cannot prove absence."
        ));
        candidates.truncate(MAX_PATHS);
        partial = true;
    }

    let mut entries = Vec::new();
    let mut files_seen = 0usize;
    for (relative, content_kind) in candidates {
        if scan.interrupted() {
            diagnostics.push(
                "The scan budget expired inside a repository; its absence evidence is withheld."
                    .to_owned(),
            );
            return RepositoryScan {
                coverage: RepositoryCoverage {
                    root: configured.display().to_string(),
                    repository_id: Some(repository_id),
                    head,
                    state: RepositoryState::NotReached,
                    files_seen,
                    entries_observed: entries.len(),
                    github_plans_permitted: repository.include_github_plans,
                    error: None,
                },
                entries,
                diagnostics,
            };
        }
        files_seen += 1;
        let path = configured.join(&relative);
        let receipt = match bounded_read_inside(&configured, &path, scan) {
            Ok(receipt) => receipt,
            Err(Skip::Diagnostic(diagnostic)) => {
                diagnostics.push(diagnostic);
                partial = true;
                continue;
            }
            Err(Skip::Silent) => continue,
        };
        let bytes = receipt.bytes;
        let modified_at = receipt.modified_at;
        let byte_length = receipt.byte_length;
        let document = parse_document(&bytes, &relative);
        if !document.plan_shaped {
            continue;
        }
        let kind = if relative.starts_with(".github/plans/qnr/") {
            EntryKind::ExecutionUnit
        } else {
            EntryKind::Plan
        };
        let logical_plan_id = document.explicit_id.as_deref().map_or_else(
            || generated_logical_id(&repository_id, &relative),
            ToOwned::to_owned,
        );
        let observed = ObservedEntry {
            logical_plan_id,
            explicit_id: document.explicit_id.clone(),
            preserve_id: document.explicit_id.is_some(),
            kind,
            title: document.title.clone(),
            occurrences: vec![ObservedOccurrence {
                occurrence_id: generated_occurrence_id(
                    &repository_id,
                    &configured,
                    &relative,
                    content_kind,
                ),
                repository_id: repository_id.clone(),
                repository_root: configured.display().to_string(),
                relative_path: relative.clone(),
                content_kind,
                revision_kind: match content_kind {
                    ContentKind::UntrackedDraft => RevisionKind::SavedDraft,
                    _ => RevisionKind::WorkingCopy,
                },
                content: ContentRevision {
                    revision_id: crate::config::sha256(&bytes),
                    byte_length,
                    modified_at,
                    title: document.title.clone(),
                    epic: document.epic.clone(),
                    workstream: document.workstream.clone(),
                },
                source_ids: Vec::new(),
                expected_sha256: None,
            }],
            associations: document.associations(&relative, registry, &now, &mut diagnostics),
            diagnostics: document.diagnostics(&relative, &now),
            conflicts: Vec::new(),
            rename_alias: None,
        };
        entries.push(observed);
    }

    RepositoryScan {
        coverage: RepositoryCoverage {
            root: configured.display().to_string(),
            repository_id: Some(repository_id),
            head,
            state: if partial {
                RepositoryState::Partial
            } else {
                RepositoryState::Scanned
            },
            files_seen,
            entries_observed: entries.len(),
            github_plans_permitted: repository.include_github_plans,
            error: None,
        },
        entries,
        diagnostics,
    }
}

fn failed_repository(repository: &RepositoryConfig, error: String) -> RepositoryScan {
    RepositoryScan {
        coverage: RepositoryCoverage {
            root: repository.root.display().to_string(),
            repository_id: None,
            head: None,
            state: RepositoryState::Failed,
            files_seen: 0,
            entries_observed: 0,
            github_plans_permitted: repository.include_github_plans,
            error: Some(error.clone()),
        },
        entries: Vec::new(),
        diagnostics: vec![error],
    }
}

/// A failed explicit-source read plus the facts the caller may still use.
struct SourceFailure {
    diagnostic: Diagnostic,
    /// The canonical target when the reader established it before blocking.
    /// `None` means the sweep must withhold every root's absence evidence
    /// rather than touch the failed path again.
    canonical: Option<PathBuf>,
    /// The input is unknown rather than definitively absent or invalid.
    unknown: bool,
}

fn source_failure(source: &OperatorSource, failure: ReadFailure, now: Timestamp) -> SourceFailure {
    let unknown = failure.unknown();
    let (code, message, canonical) = match failure {
        ReadFailure::Missing { path } => (
            "explicit_source_absent",
            format!(
                "Operator source `{}` could not be resolved (entity not found) at `{}`.",
                source.id,
                path.display()
            ),
            None,
        ),
        ReadFailure::NotFile { path } => (
            "explicit_source_unbounded",
            format!(
                "Operator source `{}` is not a regular file at `{}`.",
                source.id,
                path.display()
            ),
            Some(path),
        ),
        ReadFailure::Unbounded { path, len } => (
            "explicit_source_unbounded",
            format!(
                "Operator source `{}` is larger than 2 MiB at `{}` ({len} bytes).",
                source.id,
                path.display()
            ),
            Some(path),
        ),
        ReadFailure::Symlink { path } => (
            "explicit_source_unreadable",
            format!(
                "Operator source `{}` is a symlink at `{}` and was not followed.",
                source.id,
                path.display()
            ),
            Some(path),
        ),
        ReadFailure::Unreadable { path, kind } => (
            "explicit_source_unreadable",
            format!(
                "Operator source `{}` could not be read at `{}` ({kind}).",
                source.id,
                path.display()
            ),
            (path != source.path).then_some(path),
        ),
        ReadFailure::Unavailable { path, kind } => (
            "explicit_source_unreadable",
            format!(
                "Operator source `{}` could not start or finish a reader at `{}` ({kind}).",
                source.id,
                path.display()
            ),
            None,
        ),
        ReadFailure::Timeout { path, in_flight } => (
            "explicit_source_unreadable",
            format!(
                "Operator source `{}` did not return within the read budget at `{}`; readers still in flight: {}.",
                source.id,
                path.display(),
                describe_in_flight(&in_flight)
            ),
            None,
        ),
        ReadFailure::Refused { path, refusal } => (
            "explicit_source_unreadable",
            format!(
                "Operator source `{}` {} at `{}`.",
                source.id,
                refusal.describe(),
                path.display()
            ),
            None,
        ),
        ReadFailure::ProcessCapacity { path, in_flight } => (
            "explicit_source_unreadable",
            format!(
                "Operator source `{}` could not start a reader at `{}` because the process reader ceiling is exhausted ({in_flight} process readers in flight).",
                source.id,
                path.display()
            ),
            None,
        ),
        ReadFailure::Interrupted => (
            "explicit_source_unreadable",
            format!(
                "The scan budget expired before explicit source `{}` was read.",
                source.id
            ),
            None,
        ),
    };
    SourceFailure {
        diagnostic: Diagnostic {
            code: code.to_owned(),
            severity: DiagnosticSeverity::Warning,
            message,
            subject: Some(source.id.clone()),
            logical_plan_id: None,
            observed_at: now.to_string(),
        },
        canonical,
        unknown,
    }
}

fn read_explicit_source(
    source: &OperatorSource,
    repositories: &[(PathBuf, String)],
    now: Timestamp,
    scan: &Scan<'_>,
) -> Result<(ObservedEntry, Vec<String>), Box<SourceFailure>> {
    let mut diagnostics = Vec::new();
    let receipt = scan
        .read_source(
            ReadPolicy::ExplicitSource,
            "explicit source",
            Some(&source.id),
            &source.path,
        )
        .map_err(|failure| Box::new(source_failure(source, failure, now)))?;
    let path = receipt.canonical;
    let bytes = receipt.bytes;
    let modified_at = receipt.modified_at;
    let byte_length = receipt.byte_length;
    let revision_id = crate::config::sha256(&bytes);
    let document = parse_document(&bytes, &source.id.clone());
    let workstream = match (&source.workstream, &document.workstream) {
        (Some(explicit), Some(declared)) if explicit != declared => {
            diagnostics.push(format!(
                "Operator source `{}` retains its explicit workstream `{explicit}`; the plan declaration `{declared}` conflicts.",
                source.id
            ));
            Some(explicit.clone())
        }
        (Some(explicit), _) => Some(explicit.clone()),
        (None, declared) => declared.clone(),
    };
    let epic = match (&source.epic, &document.epic) {
        (Some(explicit), Some(declared)) if explicit != declared => {
            diagnostics.push(format!(
                "Operator source `{}` retains its explicit epic `{explicit}`; the plan declaration `{declared}` conflicts.",
                source.id
            ));
            Some(explicit.clone())
        }
        (Some(explicit), _) => Some(explicit.clone()),
        (None, declared) => declared.clone(),
    };
    let pin_matches = source
        .expected_sha256
        .as_deref()
        .map(|expected| expected == revision_id);
    let mut conflicts = Vec::new();
    if pin_matches == Some(false) {
        conflicts.push(Conflict {
            kind: ConflictKind::PinMismatch,
            logical_plan_id: None,
            message: format!(
                "Operator source `{}` does not match its declared pin.",
                source.id
            ),
            observed_at: now.to_string(),
        });
    }
    if source
        .workstream
        .as_ref()
        .zip(document.workstream.as_ref())
        .is_some_and(|(explicit, declared)| explicit != declared)
    {
        conflicts.push(Conflict {
            kind: ConflictKind::AssociationConflict,
            logical_plan_id: None,
            message: format!(
                "Operator source `{}` and its plan disagree about the workstream.",
                source.id
            ),
            observed_at: now.to_string(),
        });
    }
    let repository = repository_for(&path, repositories);
    let logical_plan_id = source
        .logical_plan_id
        .clone()
        .unwrap_or_else(|| generated_logical_id(&repository.0, &repository.2));
    let occurrence_id = generated_occurrence_id(
        &repository.0,
        &repository.1,
        &repository.2,
        ContentKind::ExternalSource,
    );
    let mut associations = Vec::new();
    if let Some(workstream) = &workstream {
        associations.push(ObservedAssociation {
            relation: AssociationRelation::Workstream,
            value: workstream.clone(),
            kind: AssociationKind::ExplicitOperator,
            source_id: Some(source.id.clone()),
            note: None,
        });
    }
    if let Some(epic) = &epic {
        associations.push(ObservedAssociation {
            relation: AssociationRelation::Epic,
            value: epic.clone(),
            kind: AssociationKind::ExplicitOperator,
            source_id: Some(source.id.clone()),
            note: None,
        });
    }
    if let Some(project) = &source.project_id {
        associations.push(ObservedAssociation {
            relation: AssociationRelation::Project,
            value: project.clone(),
            kind: AssociationKind::ExplicitOperator,
            source_id: Some(source.id.clone()),
            note: None,
        });
    }
    // The plan's own declaration stays visible even when the operator chose a
    // different value. It is a declaration, never a verified join.
    if let Some(declared) = &document.workstream
        && source.workstream.as_deref() != Some(declared.as_str())
    {
        associations.push(ObservedAssociation {
            relation: AssociationRelation::Workstream,
            value: declared.clone(),
            kind: AssociationKind::PlanDeclaration,
            source_id: None,
            note: None,
        });
    }
    if let Some(declared) = &document.epic
        && source.epic.as_deref() != Some(declared.as_str())
    {
        associations.push(ObservedAssociation {
            relation: AssociationRelation::Epic,
            value: declared.clone(),
            kind: AssociationKind::PlanDeclaration,
            source_id: None,
            note: None,
        });
    }
    let entry = ObservedEntry {
        logical_plan_id,
        explicit_id: document.explicit_id.clone(),
        preserve_id: true,
        kind: EntryKind::Plan,
        title: source
            .title
            .clone()
            .unwrap_or_else(|| document.title.clone()),
        occurrences: vec![ObservedOccurrence {
            occurrence_id,
            repository_id: repository.0,
            repository_root: repository.1.display().to_string(),
            relative_path: repository.2,
            content_kind: ContentKind::ExternalSource,
            revision_kind: match source.revision_kind {
                SourceRevisionKind::SavedDraft => RevisionKind::SavedDraft,
                SourceRevisionKind::ApprovedRevision => RevisionKind::ApprovedRevision,
                SourceRevisionKind::WorkingCopy => RevisionKind::WorkingCopy,
            },
            content: ContentRevision {
                revision_id,
                byte_length,
                modified_at,
                title: document.title.clone(),
                epic,
                workstream,
            },
            source_ids: vec![source.id.clone()],
            expected_sha256: source.expected_sha256.clone(),
        }],
        associations,
        diagnostics: Vec::new(),
        conflicts,
        rename_alias: None,
    };
    Ok((entry, diagnostics))
}

fn repository_for(path: &Path, repositories: &[(PathBuf, String)]) -> (String, PathBuf, String) {
    for (root, repository_id) in repositories {
        if let Ok(relative) = path.strip_prefix(root) {
            return (
                repository_id.clone(),
                root.clone(),
                relative.to_string_lossy().replace('\\', "/"),
            );
        }
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    let repository_id = format!(
        "external-{}",
        &crate::config::sha256(parent.to_string_lossy().as_bytes())[..16]
    );
    (
        repository_id,
        parent.to_path_buf(),
        path.file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
    )
}

fn merge_entry(staged: &mut BTreeMap<String, ObservedEntry>, incoming: ObservedEntry) {
    // The same file may arrive twice: once from repository discovery and once
    // from an explicit operator source. Identity is the file, then the id: an
    // explicit source's validated logical id renames the discovered row rather
    // than creating a second answer for one file.
    let matched = staged.iter().find_map(|(key, existing)| {
        existing
            .occurrences
            .iter()
            .any(|current| {
                incoming
                    .occurrences
                    .iter()
                    .any(|next| same_occurrence(current, next))
            })
            .then(|| key.clone())
    });
    let key = matched.or_else(|| {
        staged
            .contains_key(&incoming.logical_plan_id)
            .then(|| incoming.logical_plan_id.clone())
    });
    match key {
        Some(key) => absorb_staged(staged, key, incoming),
        None => {
            staged.insert(incoming.logical_plan_id.clone(), incoming);
        }
    }
}

fn absorb_staged(
    staged: &mut BTreeMap<String, ObservedEntry>,
    key: String,
    incoming: ObservedEntry,
) {
    let mut existing = staged.remove(&key).expect("the matched entry");
    let final_id = if incoming.preserve_id {
        incoming.logical_plan_id.clone()
    } else {
        key
    };
    if final_id != existing.logical_plan_id
        && let Some(other) = staged.remove(&final_id)
    {
        absorb(&mut existing, other);
    }
    absorb(&mut existing, incoming);
    existing.logical_plan_id = final_id.clone();
    staged.insert(final_id, existing);
}

fn absorb(existing: &mut ObservedEntry, mut incoming: ObservedEntry) {
    for occurrence in incoming.occurrences.drain(..) {
        if let Some(current) = existing
            .occurrences
            .iter_mut()
            .find(|current| same_occurrence(current, &occurrence))
        {
            if occurrence.content_kind == ContentKind::ExternalSource {
                current.revision_kind = occurrence.revision_kind;
                current.expected_sha256 = occurrence.expected_sha256.clone();
                current.content.epic = occurrence.content.epic;
                current.content.workstream = occurrence.content.workstream;
            }
            for source_id in occurrence.source_ids {
                if !current.source_ids.contains(&source_id) {
                    current.source_ids.push(source_id);
                }
            }
            current.source_ids.sort();
        } else {
            existing.occurrences.push(occurrence);
        }
    }
    for association in incoming.associations {
        if !existing.associations.iter().any(|current| {
            current.relation == association.relation
                && current.value == association.value
                && current.kind == association.kind
                && current.source_id == association.source_id
        }) {
            existing.associations.push(association);
        }
    }
    for diagnostic in incoming.diagnostics {
        if !existing
            .diagnostics
            .iter()
            .any(|current| current.code == diagnostic.code && current.subject == diagnostic.subject)
        {
            existing.diagnostics.push(diagnostic);
        }
    }
    for conflict in incoming.conflicts {
        if !existing
            .conflicts
            .iter()
            .any(|current| current.kind == conflict.kind)
        {
            existing.conflicts.push(conflict);
        }
    }
    if incoming.explicit_id.is_some() {
        existing.explicit_id = incoming.explicit_id;
    }
    existing.preserve_id |= incoming.preserve_id;
}

fn same_occurrence(left: &ObservedOccurrence, right: &ObservedOccurrence) -> bool {
    left.repository_id == right.repository_id
        && left.repository_root == right.repository_root
        && left.relative_path == right.relative_path
        && (left.content_kind == right.content_kind
            || left.content_kind == ContentKind::ExternalSource
            || right.content_kind == ContentKind::ExternalSource)
}

fn apply_association_conflicts(
    entry: &mut ObservedEntry,
    registry: &RegistryProjection,
    now: Timestamp,
) {
    for occurrence in &entry.occurrences {
        if let Some(workstream) = &occurrence.content.workstream {
            let explicit: Vec<&str> = entry
                .associations
                .iter()
                .filter(|association| {
                    association.relation == AssociationRelation::Workstream
                        && association.kind == AssociationKind::ExplicitOperator
                })
                .map(|association| association.value.as_str())
                .collect();
            if explicit.iter().any(|value| *value != workstream) {
                entry.conflicts.push(Conflict {
                    kind: ConflictKind::AssociationConflict,
                    logical_plan_id: Some(entry.logical_plan_id.clone()),
                    message: "An explicit operator workstream conflicts with the plan declaration."
                        .to_owned(),
                    observed_at: now.to_string(),
                });
            } else if !entry.associations.iter().any(|association| {
                association.relation == AssociationRelation::Workstream
                    && association.value == *workstream
            }) {
                entry.associations.push(ObservedAssociation {
                    relation: AssociationRelation::Workstream,
                    value: workstream.clone(),
                    kind: AssociationKind::PlanDeclaration,
                    source_id: None,
                    note: registry_note(registry, workstream),
                });
            }
        }
        if let Some(epic) = &occurrence.content.epic
            && !entry.associations.iter().any(|association| {
                association.relation == AssociationRelation::Epic && association.value == *epic
            })
        {
            entry.associations.push(ObservedAssociation {
                relation: AssociationRelation::Epic,
                value: epic.clone(),
                kind: AssociationKind::PlanDeclaration,
                source_id: None,
                note: None,
            });
        }
    }
    let mut seen = BTreeSet::new();
    entry.associations.retain(|association| {
        seen.insert((
            association.relation,
            association.value.clone(),
            association.kind,
            association.source_id.clone(),
        ))
    });
}

fn registry_note(registry: &RegistryProjection, workstream: &str) -> Option<String> {
    match registry.status.state {
        RegistryState::Absent => Some("No workstream registry is configured.".to_owned()),
        RegistryState::Invalid => Some("The workstream registry could not be read.".to_owned()),
        RegistryState::Ready => {
            if registry.keys.contains(workstream) {
                None
            } else {
                Some(format!(
                    "Workstream `{workstream}` is not declared in the selected registry."
                ))
            }
        }
    }
}

fn scan_epic_duplicates(
    entries: &mut [ObservedEntry],
    _now: Timestamp,
    diagnostics: &mut Vec<String>,
) {
    let mut by_epic: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in entries.iter() {
        for occurrence in &entry.occurrences {
            if let Some(epic) = &occurrence.content.epic {
                by_epic
                    .entry(epic.clone())
                    .or_default()
                    .insert(entry.logical_plan_id.clone());
            }
        }
    }
    for (epic, plans) in by_epic {
        if plans.len() > 1 {
            diagnostics.push(format!(
                "{} logical plans declare epic {epic}; operator choice remains explicit.",
                plans.len()
            ));
        }
    }
}

/// The document facts local discovery uses.
struct PlanDocument {
    plan_shaped: bool,
    title: String,
    workstream: Option<String>,
    epic: Option<String>,
    explicit_id: Option<String>,
    diagnostics: Vec<(String, DiagnosticSeverity, String)>,
}

impl PlanDocument {
    fn diagnostics(&self, subject: &str, now: &Timestamp) -> Vec<Diagnostic> {
        self.diagnostics
            .iter()
            .map(|(code, severity, message)| Diagnostic {
                code: code.clone(),
                severity: *severity,
                message: message.clone(),
                subject: Some(subject.to_owned()),
                logical_plan_id: None,
                observed_at: now.to_string(),
            })
            .collect()
    }

    fn associations(
        &self,
        _subject: &str,
        registry: &RegistryProjection,
        now: &Timestamp,
        diagnostics: &mut Vec<String>,
    ) -> Vec<ObservedAssociation> {
        let mut associations = Vec::new();
        if let Some(workstream) = &self.workstream {
            match registry.status.state {
                RegistryState::Ready if !registry.keys.contains(workstream) => {
                    diagnostics.push(format!(
                        "Plan declares unknown workstream `{workstream}`; it remains a declaration and creates no registry entry."
                    ));
                }
                RegistryState::Absent => diagnostics.push(
                    "Plan declares a workstream but no registry is configured; it remains a declaration."
                        .to_owned(),
                ),
                _ => {}
            }
            associations.push(ObservedAssociation {
                relation: AssociationRelation::Workstream,
                value: workstream.clone(),
                kind: AssociationKind::PlanDeclaration,
                source_id: None,
                note: registry_note(registry, workstream),
            });
        }
        if let Some(epic) = &self.epic {
            associations.push(ObservedAssociation {
                relation: AssociationRelation::Epic,
                value: epic.clone(),
                kind: AssociationKind::PlanDeclaration,
                source_id: None,
                note: None,
            });
        }
        let _ = now;
        associations
    }
}

fn parse_document(bytes: &[u8], subject: &str) -> PlanDocument {
    let Ok(content) = std::str::from_utf8(bytes) else {
        return PlanDocument {
            plan_shaped: false,
            title: subject.to_owned(),
            workstream: None,
            epic: None,
            explicit_id: None,
            diagnostics: vec![(
                "source_not_utf8".to_owned(),
                DiagnosticSeverity::Warning,
                "The plan is not valid UTF-8 and its metadata remains unknown.".to_owned(),
            )],
        };
    };
    let mut document = PlanDocument {
        plan_shaped: false,
        title: title_of(content).unwrap_or_else(|| subject.to_owned()),
        workstream: None,
        epic: None,
        explicit_id: None,
        diagnostics: Vec::new(),
    };
    let fence = graph_fence(content);
    document.plan_shaped = fence.is_some() || primary_plan_path(subject);
    let front = front_matter(content);
    let mut frontmatter_epic = None;
    match front {
        FrontMatter::Absent => {}
        FrontMatter::Unterminated => document.diagnostics.push((
            "frontmatter_unterminated".to_owned(),
            DiagnosticSeverity::Warning,
            "Unterminated front matter; plan metadata remains unknown.".to_owned(),
        )),
        FrontMatter::Invalid => document.diagnostics.push((
            "frontmatter_invalid".to_owned(),
            DiagnosticSeverity::Warning,
            "Unsupported or invalid front matter; plan metadata remains unknown.".to_owned(),
        )),
        FrontMatter::Value(value) => {
            let Some(mapping) = value.as_mapping() else {
                document.diagnostics.push((
                    "frontmatter_invalid".to_owned(),
                    DiagnosticSeverity::Warning,
                    "Front matter is not a mapping; plan metadata remains unknown.".to_owned(),
                ));
                return finish_graph_with(document, fence.as_deref(), content, None);
            };
            let text = |key: &str| {
                mapping
                    .get(serde_yaml_ng::Value::String(key.to_owned()))
                    .and_then(serde_yaml_ng::Value::as_str)
            };
            if let Some(workstream) = text("workstream") {
                if valid_workstream(workstream) {
                    document.workstream = Some(workstream.to_owned());
                } else {
                    document.diagnostics.push((
                        "workstream_invalid".to_owned(),
                        DiagnosticSeverity::Warning,
                        "Unsupported workstream declaration; plan workstream remains unknown."
                            .to_owned(),
                    ));
                }
            }
            let declarations: Vec<&str> = ["epic", "jira_epic", "jira"]
                .into_iter()
                .filter_map(text)
                .collect();
            if declarations.is_empty() {
                // No epic declaration is valid.
            } else if declarations.iter().all(|value| valid_epic(value))
                && declarations.iter().collect::<BTreeSet<_>>().len() == 1
            {
                frontmatter_epic = Some(declarations[0].to_owned());
            } else {
                document.diagnostics.push((
                    "epic_invalid".to_owned(),
                    DiagnosticSeverity::Warning,
                    "Invalid or conflicting front matter epic declarations; epic remains unknown."
                        .to_owned(),
                ));
            }
            let ids: Vec<&str> = ["catalog_id", "plan_id"]
                .into_iter()
                .filter_map(text)
                .collect();
            if !ids.is_empty() && ids.iter().all(|value| *value == ids[0]) {
                // The same id under both spellings is one declaration.
                if valid_logical_plan_id(ids[0]) {
                    document.explicit_id = Some(ids[0].to_owned());
                } else {
                    document.diagnostics.push((
                        "explicit_id_invalid".to_owned(),
                        DiagnosticSeverity::Warning,
                        "An explicit plan id is invalid and was ignored.".to_owned(),
                    ));
                }
            } else if !ids.is_empty() {
                document.diagnostics.push((
                    "explicit_id_invalid".to_owned(),
                    DiagnosticSeverity::Warning,
                    "An explicit plan id is conflicting and was ignored.".to_owned(),
                ));
            }
        }
    }
    finish_graph_with(document, fence.as_deref(), content, frontmatter_epic)
}

fn finish_graph_with(
    mut document: PlanDocument,
    fence: Option<&str>,
    _content: &str,
    frontmatter_epic: Option<String>,
) -> PlanDocument {
    let graph_epic =
        fence.and_then(
            |fence| match serde_json::from_str::<serde_json::Value>(fence) {
                Ok(value) => value
                    .get("epic")
                    .and_then(|epic| epic.get("jira"))
                    .and_then(serde_json::Value::as_str)
                    .map(ToOwned::to_owned),
                Err(_) => {
                    document.diagnostics.push((
                        "graph_invalid".to_owned(),
                        DiagnosticSeverity::Warning,
                        "The plan-graph block is not valid JSON; its epic remains unknown."
                            .to_owned(),
                    ));
                    None
                }
            },
        );
    document.epic = match (graph_epic, frontmatter_epic) {
        (Some(graph), Some(front)) if graph != front => {
            document.diagnostics.push((
                "epic_conflict".to_owned(),
                DiagnosticSeverity::Warning,
                "The plan graph and front matter declare different epics; epic remains unknown."
                    .to_owned(),
            ));
            None
        }
        (Some(graph), _) => {
            if valid_epic(&graph) {
                Some(graph)
            } else {
                document.diagnostics.push((
                    "epic_invalid".to_owned(),
                    DiagnosticSeverity::Warning,
                    "The plan graph epic is not an ASMA epic key; epic remains unknown.".to_owned(),
                ));
                None
            }
        }
        (None, front) => front,
    };
    document
}

enum FrontMatter {
    Absent,
    Unterminated,
    Invalid,
    Value(serde_yaml_ng::Value),
}

fn front_matter(content: &str) -> FrontMatter {
    let trimmed = content.strip_prefix('\u{feff}').unwrap_or(content);
    let Some(rest) = trimmed
        .strip_prefix("---\n")
        .or_else(|| trimmed.strip_prefix("---\r\n"))
    else {
        return FrontMatter::Absent;
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let stripped = line.trim_end_matches(['\r', '\n']);
        if stripped == "---" || stripped == "..." {
            let header = &rest[..offset];
            return match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(header) {
                Ok(value) => FrontMatter::Value(value),
                Err(_) => FrontMatter::Invalid,
            };
        }
        offset += line.len();
    }
    FrontMatter::Unterminated
}

fn graph_fence(content: &str) -> Option<String> {
    let mut lines = content.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 {
            continue;
        }
        let Some(rest) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        else {
            continue;
        };
        if rest.trim() != "plan-graph" {
            continue;
        }
        let mut block = String::new();
        for line in lines.by_ref() {
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                return Some(block);
            }
            block.push_str(line);
            block.push('\n');
        }
        return Some(block);
    }
    None
}

fn title_of(content: &str) -> Option<String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    for line in content.lines() {
        if let Some(title) = line.strip_prefix("# ") {
            let title = title.trim();
            if !title.is_empty() {
                return Some(title.chars().take(300).collect());
            }
        }
    }
    None
}

fn primary_plan_path(relative: &str) -> bool {
    if relative.starts_with(".github/plans/")
        || relative
            .split('/')
            .any(|part| part == "plan" || part == "plans")
    {
        return true;
    }
    let file = relative.rsplit('/').next().unwrap_or(relative);
    let lower = file.to_ascii_lowercase();
    if lower.starts_with("plan-") || lower.starts_with("plan_") || lower == "plan.md" {
        return true;
    }
    lower.contains("-plan.") || lower.contains("_plan.") || lower.contains("-plan-")
}

/// Whether a repository-relative Markdown path is in scope at all.
///
/// Every Markdown document in an in-scope directory is inspected, because a
/// plan under `_docs` may carry a `plan-graph` fence without a plan-shaped file
/// name. The document parser decides whether it is plan-shaped; this function
/// only refuses directories that are never plan material.
fn candidate_path(relative: &str, include_github_plans: bool) -> bool {
    let in_scope = relative.starts_with("_docs/")
        || relative.starts_with("plan/")
        || relative.starts_with("plans/")
        || (include_github_plans && relative.starts_with(".github/plans/"));
    in_scope && !excluded_path(relative)
}

fn excluded_path(relative: &str) -> bool {
    let parts: Vec<&str> = relative.split('/').collect();
    let file = parts.last().copied().unwrap_or(relative);
    let lower = file.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "readme.md" | "index.md" | "adoption-record.md"
    ) || lower.ends_with("-router.md")
        || lower.ends_with("_router.md")
    {
        return true;
    }
    parts.iter().any(|part| {
        matches!(
            *part,
            "skills"
                | "node_modules"
                | "audit"
                | "audits"
                | "report"
                | "reports"
                | "history"
                | "evidence"
                | "reference"
        )
    })
}

enum Skip {
    Silent,
    Diagnostic(String),
}

fn bounded_read_inside(root: &Path, path: &Path, scan: &Scan<'_>) -> Result<ReadReceipt, Skip> {
    let relative = path.strip_prefix(root).map_or_else(
        |_| path.display().to_string(),
        |relative| relative.display().to_string(),
    );
    let receipt = scan
        .read_source(
            ReadPolicy::RepositoryPlan,
            "repository plan",
            Some(&relative),
            path,
        )
        .map_err(|failure| match failure {
            // A path listed by git and then removed is an observed removal,
            // not an unreadable root. The complete scan can prove its absence.
            ReadFailure::Missing { .. } | ReadFailure::NotFile { .. } => Skip::Silent,
            ReadFailure::Symlink { path } => Skip::Diagnostic(format!(
                "A plan path is a symlink and was not followed (`{}`).",
                path.display()
            )),
            ReadFailure::Unbounded { path, len } => Skip::Diagnostic(format!(
                "A plan is larger than 2 MiB and was not read (`{}`; {len} bytes).",
                path.display()
            )),
            ReadFailure::Interrupted => Skip::Diagnostic(
                "The scan budget expired while reading a plan; its absence evidence is withheld."
                    .to_owned(),
            ),
            failure => Skip::Diagnostic(format!(
                "A plan `{}` could not be read: {}.",
                path.display(),
                failure.describe()
            )),
        })?;
    if !receipt.canonical.starts_with(root) {
        return Err(Skip::Diagnostic(format!(
            "A plan resolved outside its configured root and was not read (`{}`).",
            path.display()
        )));
    }
    Ok(receipt)
}

fn split_paths(output: &str) -> Vec<String> {
    output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(|path| path.replace('\\', "/"))
        .collect()
}

fn generated_logical_id(repository_id: &str, relative: &str) -> String {
    format!(
        "plan-{}",
        &crate::config::sha256(format!("{repository_id}:{relative}").as_bytes())[..24]
    )
}

fn generated_occurrence_id(
    repository_id: &str,
    root: &Path,
    relative: &str,
    content_kind: ContentKind,
) -> String {
    format!(
        "occ-{}",
        &crate::config::sha256(
            format!(
                "{repository_id}|{}|{relative}|{}",
                root.display(),
                match content_kind {
                    ContentKind::Tracked => "tracked",
                    ContentKind::UntrackedDraft => "untracked_draft",
                    ContentKind::ExternalSource => "external_source",
                }
            )
            .as_bytes()
        )[..24]
    )
}

async fn git(
    root: &Path,
    arguments: &[&str],
    deadline: tokio::time::Instant,
) -> Result<String, String> {
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    let output = tokio::time::timeout_at(
        deadline.min(tokio::time::Instant::now() + GIT_TIMEOUT),
        command.output(),
    )
    .await
    .map_err(|_| "git did not answer before its deadline".to_owned())?
    .map_err(|error| format!("git could not be started ({})", error.kind()))?;
    if !output.status.success() {
        return Err(format!(
            "git exited with {}",
            output.status.code().unwrap_or(-1)
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| "git produced non-UTF-8 output".to_owned())
}

fn canonicalize_text(text: &str) -> Option<PathBuf> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    std::fs::canonicalize(trimmed).ok()
}

fn common_directory(root: &Path, text: &str) -> PathBuf {
    let trimmed = text.trim();
    let path = Path::new(trimmed);
    if path.is_absolute() {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        std::fs::canonicalize(root.join(path)).unwrap_or_else(|_| root.join(path))
    }
}

#[derive(Deserialize)]
struct RegistryDocument {
    schema_version: u32,
    workstreams: BTreeMap<String, serde_yaml_ng::Value>,
}

/// Decode the selected registry after its bytes have been acquired and hashed.
///
/// The caller keeps byte acquisition, the 2 MiB bound and the raw-byte hash;
/// this function only interprets the bytes. The first pass builds a YAML value
/// so duplicate mapping keys are refused instead of silently keeping the last
/// occurrence, and the second pass applies the schema and key types.
fn decode_registry(bytes: &[u8]) -> Result<RegistryDocument, String> {
    let value: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(bytes).map_err(|error| match error.location() {
            Some(location) => format!(
                "invalid at line {} column {}: {error}",
                location.line(),
                location.column()
            ),
            None => format!("invalid: {error}"),
        })?;
    serde_yaml_ng::from_value(value).map_err(|error| format!("invalid: {error}"))
}

fn read_registry(
    path: Option<&Path>,
    diagnostics: &mut Vec<String>,
    scan: &Scan<'_>,
) -> RegistryProjection {
    let Some(path) = path else {
        return RegistryProjection {
            status: RegistryStatus {
                path: None,
                revision: None,
                state: RegistryState::Absent,
                workstreams: 0,
                diagnostics: Vec::new(),
            },
            keys: BTreeSet::new(),
            unknown: false,
        };
    };
    let display = path.display().to_string();
    let bytes = match scan.read_source(ReadPolicy::Registry, "workstream registry", None, path) {
        Ok(receipt) => receipt.bytes,
        Err(failure) => {
            let unknown = failure.unknown();
            diagnostics.push(if unknown {
                format!(
                    "The workstream registry {}; the registry is unknown until a later sweep.",
                    failure.describe()
                )
            } else {
                format!(
                    "The workstream registry could not be read ({}); the registry is absent.",
                    failure.describe()
                )
            });
            return RegistryProjection {
                status: RegistryStatus {
                    path: Some(display),
                    revision: None,
                    state: RegistryState::Invalid,
                    workstreams: 0,
                    diagnostics: Vec::new(),
                },
                keys: BTreeSet::new(),
                unknown,
            };
        }
    };
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        diagnostics.push(
            "The workstream registry is larger than 2 MiB; the registry is absent.".to_owned(),
        );
        return RegistryProjection {
            status: RegistryStatus {
                path: Some(display),
                revision: None,
                state: RegistryState::Invalid,
                workstreams: 0,
                diagnostics: Vec::new(),
            },
            keys: BTreeSet::new(),
            unknown: false,
        };
    }
    let revision = crate::config::sha256(&bytes);
    let document: RegistryDocument = match decode_registry(&bytes) {
        Ok(document) => document,
        Err(reason) => {
            diagnostics.push(format!("The workstream registry is {reason}."));
            return RegistryProjection {
                status: RegistryStatus {
                    path: Some(display),
                    revision: Some(revision),
                    state: RegistryState::Invalid,
                    workstreams: 0,
                    diagnostics: Vec::new(),
                },
                keys: BTreeSet::new(),
                unknown: false,
            };
        }
    };
    if document.schema_version != 1 {
        diagnostics.push(format!(
            "The workstream registry schema_version {} is unsupported.",
            document.schema_version
        ));
        return RegistryProjection {
            status: RegistryStatus {
                path: Some(display),
                revision: Some(revision),
                state: RegistryState::Invalid,
                workstreams: 0,
                diagnostics: Vec::new(),
            },
            keys: BTreeSet::new(),
            unknown: false,
        };
    }
    let registry_diagnostics: Vec<String> = document
        .workstreams
        .keys()
        .filter(|key| !valid_workstream(key))
        .map(|key| format!("The registry declares an invalid workstream key `{key}`."))
        .collect();
    RegistryProjection {
        status: RegistryStatus {
            path: Some(display),
            revision: Some(revision),
            state: RegistryState::Ready,
            workstreams: document.workstreams.len(),
            diagnostics: registry_diagnostics,
        },
        keys: document.workstreams.keys().cloned().collect(),
        unknown: false,
    }
}

#[cfg(test)]
mod tests;
