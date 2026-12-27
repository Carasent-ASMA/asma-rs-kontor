// The controls deliberately serialize on a process-wide std mutex so one
// held ceiling cannot interfere with another test. Nothing in these tests is
// spawned across the lock, so holding it across await is intentional.
#![allow(clippy::await_holding_lock)]

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, mpsc};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::contract::{CollectionState, EntryFilter, RegistryState};
use crate::{Catalog, poll_until_stopped};

const PROBE_LIMIT: Duration = Duration::from_millis(500);
const READ_LIMIT: Duration = Duration::from_secs(4);

/// These controls share the process-wide reader/discovery ceilings. Serialize
/// them so a held ceiling in one test cannot refuse an unrelated test's read.
static TEST_GATE: Mutex<()> = Mutex::new(());

struct Fixture {
    _directory: tempfile::TempDir,
    catalog: Catalog,
    blocked: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let blocked = directory.path().join("blocked.md");
        let untouched = directory.path().join("untouched.md");
        let settings_path = Catalog::settings_path(directory.path());
        std::fs::write(&blocked, "# Original title\n").unwrap();
        std::fs::write(&untouched, "# Untouched title\n").unwrap();
        std::fs::write(
            &settings_path,
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": 1,
                "scanBudgetSeconds": 1,
                "cadenceSeconds": 1,
                "sources": [
                    {"id": "blocked", "kind": "plan", "path": blocked, "logicalPlanId": "blocked"},
                    {"id": "untouched", "kind": "plan", "path": untouched, "logicalPlanId": "untouched"}
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let catalog = Catalog::open(directory.path()).unwrap();
        Self {
            _directory: directory,
            catalog,
            blocked: blocked.canonicalize().unwrap(),
        }
    }
}

/// Block only the selected regular-file read. The guard's own finite timeout
/// also releases the worker if a failed assertion abandons this fixture.
struct ReadGate {
    started: oneshot::Receiver<()>,
    release: mpsc::Sender<()>,
    /// Calls that reached the blocked path.
    calls: Arc<AtomicUsize>,
    /// Calls that reached the read hook at all.
    total_calls: Arc<AtomicUsize>,
    returned: Arc<AtomicBool>,
}

fn gate_read(fixture: &mut Fixture, read_budget: Duration) -> ReadGate {
    let path_to_block = fixture.blocked.clone();
    gate_path(fixture, path_to_block, read_budget)
}

fn gate_path(fixture: &mut Fixture, path_to_block: PathBuf, read_budget: Duration) -> ReadGate {
    fixture.catalog.discovery.read_budget = Some(read_budget);
    let (started, wait_for_start) = oneshot::channel();
    let (release, wait_for_release) = mpsc::channel();
    let gate = Mutex::new(Some((started, wait_for_release)));
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let total_calls = Arc::new(AtomicUsize::new(0));
    let observed_total = Arc::clone(&total_calls);
    let returned = Arc::new(AtomicBool::new(false));
    let read_returned = Arc::clone(&returned);
    fixture.catalog.discovery.read = Some(Arc::new(move |path| {
        observed_total.fetch_add(1, Ordering::Relaxed);
        if path == path_to_block {
            observed.fetch_add(1, Ordering::Relaxed);
            let mut gate = gate.lock().unwrap();
            if let Some((started, release)) = gate.take() {
                let _ = started.send(());
                let released = release.recv_timeout(READ_LIMIT);
                read_returned.store(true, Ordering::Release);
                released.map_err(std::io::Error::other)?;
            }
        }
        std::fs::read(path)
    }));
    ReadGate {
        started: wait_for_start,
        release,
        calls,
        total_calls,
        returned,
    }
}

async fn wait_for_worker(catalog: &Catalog) {
    let slot = tokio::time::timeout(PROBE_LIMIT, catalog.discovery.slot.acquire())
        .await
        .expect("worker retired after the controlled read returned")
        .unwrap();
    drop(slot);
}

async fn wait_for_readers(catalog: &Catalog) {
    tokio::time::timeout(PROBE_LIMIT, async {
        while catalog.discovery.readers.in_flight() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reader accounting retired after the controlled read returned");
}

/// Exercise a plain read-only HTTP exchange on the same current-thread runtime
/// as the poller, over an in-memory transport without a network listener.
async fn status_http(catalog: &Catalog) -> Vec<u8> {
    let (mut client, mut server) = tokio::io::duplex(4096);
    let request = b"GET /status HTTP/1.1\r\nHost: fixture\r\n\r\n";
    let response = async move {
        let mut incoming = [0; 39];
        assert_eq!(request.len(), incoming.len());
        server.read_exact(&mut incoming).await.unwrap();
        assert_eq!(&incoming, request);
        let status = catalog.status().unwrap();
        server.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        server
            .write_all(&serde_json::to_vec(&status).unwrap())
            .await
            .unwrap();
    };
    let exchange = async {
        client.write_all(request).await.unwrap();
        let mut answer = Vec::new();
        client.read_to_end(&mut answer).await.unwrap();
        answer
    };
    let (_, answer) = tokio::join!(response, exchange);
    answer
}

#[tokio::test]
async fn stalled_plan_read_identifies_the_source_keeps_other_progress_and_never_publishes_late() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut fixture = Fixture::new();
    let baseline = fixture.catalog.collect_once().await.unwrap();
    assert_eq!(baseline.state, CollectionState::Complete);
    assert_eq!(baseline.entries, 2);

    let snapshot_path = Catalog::snapshot_path(fixture.catalog.state_root());
    let snapshot = std::fs::read(&snapshot_path).unwrap();
    let before = fixture.catalog.entries(&EntryFilter::default()).unwrap();
    std::fs::write(&fixture.blocked, "# Next title\n").unwrap();
    let gate = gate_read(&mut fixture, Duration::from_millis(100));
    let catalog = Arc::new(fixture.catalog);
    let running = tokio::spawn({
        let catalog = Arc::clone(&catalog);
        async move { catalog.collect_once().await.unwrap() }
    });

    tokio::time::timeout(PROBE_LIMIT, gate.started)
        .await
        .unwrap()
        .unwrap();
    let response = tokio::time::timeout(PROBE_LIMIT, status_http(&catalog))
        .await
        .expect("HTTP exchange responded while the source read was stopped");
    let body = response.strip_prefix(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
    let status: crate::CatalogStatus = serde_json::from_slice(body).unwrap();
    assert_eq!(status.generation, baseline.generation);
    assert!(!gate.returned.load(Ordering::Acquire));

    let timed_out = tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .expect("the bounded read must return before the read unblocks")
        .unwrap();
    assert_eq!(timed_out.state, CollectionState::Incomplete);
    assert!(
        timed_out
            .diagnostics
            .iter()
            .any(|entry| entry.contains("blocked") && entry.contains("read budget")),
        "the blocked source and stage are named: {:?}",
        timed_out.diagnostics
    );
    assert!(
        timed_out.entries >= 1,
        "the second source was read while the first reader was still blocked"
    );
    assert!(!timed_out.snapshot_written);
    assert!(!gate.returned.load(Ordering::Acquire));
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);

    // A retry must not start a second reader for the same blocked path, and it
    // must still read the untouched source while the first reader is held.
    let retry = tokio::time::timeout(PROBE_LIMIT, catalog.collect_once())
        .await
        .unwrap()
        .unwrap();
    assert!(!retry.finished);
    assert_eq!(retry.entries, 1);
    assert!(
        retry
            .diagnostics
            .iter()
            .any(|entry| entry.contains("already being read") && entry.contains("blocked")),
        "the retry reports the in-flight source: {:?}",
        retry.diagnostics
    );
    assert_eq!(
        gate.calls.load(Ordering::Relaxed),
        1,
        "the retry started a second reader for the same path"
    );
    assert_eq!(catalog.status().unwrap().generation, baseline.generation);
    assert_eq!(catalog.entries(&EntryFilter::default()).unwrap(), before);
    assert_eq!(std::fs::read(snapshot_path).unwrap(), snapshot);

    let evidence = catalog.status().unwrap();
    gate.release.send(()).unwrap();
    wait_for_readers(&catalog).await;
    wait_for_worker(&catalog).await;
    assert_eq!(
        gate.calls.load(Ordering::Relaxed),
        1,
        "a late reader was started again"
    );
    assert_eq!(
        catalog.status().unwrap(),
        evidence,
        "late bytes changed the persisted projection"
    );
    assert_eq!(catalog.entries(&EntryFilter::default()).unwrap(), before);

    let next = catalog.collect_once().await.unwrap();
    assert!(next.finished);
    assert_eq!(next.entries, 2);
    assert!(next.generation > baseline.generation);
    assert_ne!(catalog.entries(&EntryFilter::default()).unwrap(), before);
}

#[tokio::test]
async fn repository_read_timeout_is_partial_and_keeps_prior_facts() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let directory = tempfile::tempdir().unwrap();
    let repo = directory.path().join("repo");
    std::fs::create_dir_all(repo.join("plans")).unwrap();
    std::fs::write(repo.join("plans/stable.md"), "# Stable\n").unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "catalog@example.invalid"]);
    git(&["config", "user.name", "Catalog Fixture"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "stable"]);

    let settings = CatalogSettings {
        schema_version: 1,
        repositories: vec![RepositoryConfig {
            root: repo.clone(),
            include_github_plans: false,
        }],
        scan_budget_seconds: 1,
        cadence_seconds: 1,
        ..CatalogSettings::default()
    };
    std::fs::write(
        Catalog::settings_path(directory.path()),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    let state = directory.path().to_path_buf();
    let mut fixture = Fixture {
        _directory: directory,
        catalog: Catalog::open(&state).unwrap(),
        blocked: repo.join("plans/stable.md").canonicalize().unwrap(),
    };
    let baseline = fixture.catalog.collect_once().await.unwrap();
    assert_eq!(baseline.state, CollectionState::Complete);
    assert_eq!(baseline.entries, 1);
    let before = fixture.catalog.entries(&EntryFilter::default()).unwrap();
    std::fs::write(&fixture.blocked, "# Changed\n").unwrap();

    let gate = gate_read(&mut fixture, Duration::from_millis(100));
    let report = fixture.catalog.collect_once().await.unwrap();
    assert_eq!(report.state, CollectionState::Incomplete);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("repository plan") && entry.contains("read budget")),
        "the repository stage and path are named: {:?}",
        report.diagnostics
    );
    assert_eq!(
        fixture
            .catalog
            .entries(&EntryFilter::default())
            .unwrap()
            .entries,
        before.entries,
        "a timed-out repository plan was promoted"
    );

    gate.release.send(()).unwrap();
    wait_for_readers(&fixture.catalog).await;
    wait_for_worker(&fixture.catalog).await;
    let next = fixture.catalog.collect_once().await.unwrap();
    assert!(next.finished);
    assert_ne!(
        fixture
            .catalog
            .entries(&EntryFilter::default())
            .unwrap()
            .entries,
        before.entries
    );
}

#[tokio::test]
async fn registry_read_timeout_is_unknown_and_retains_the_prior_projection() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let directory = tempfile::tempdir().unwrap();
    let registry = directory.path().join("workstreams.yml");
    let blocked = directory.path().join("blocked.md");
    let untouched = directory.path().join("untouched.md");
    std::fs::write(
        &registry,
        "schema_version: 1\nworkstreams:\n  alpha:\n    name: Alpha\n  beta:\n    name: Beta\n",
    )
    .unwrap();
    std::fs::write(&blocked, "# Blocked\n").unwrap();
    std::fs::write(&untouched, "# Untouched\n").unwrap();
    std::fs::write(
        Catalog::settings_path(directory.path()),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "scanBudgetSeconds": 1,
            "cadenceSeconds": 1,
            "registryPath": registry,
            "sources": [
                {"id": "blocked", "kind": "plan", "path": blocked, "logicalPlanId": "blocked"},
                {"id": "untouched", "kind": "plan", "path": untouched, "logicalPlanId": "untouched"}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let state = directory.path().to_path_buf();
    let mut fixture = Fixture {
        _directory: directory,
        catalog: Catalog::open(&state).unwrap(),
        blocked: blocked.canonicalize().unwrap(),
    };
    let baseline = fixture.catalog.collect_once().await.unwrap();
    assert_eq!(baseline.state, CollectionState::Complete);
    let before = fixture.catalog.status().unwrap();
    assert_eq!(before.registry.state, RegistryState::Ready);
    assert_eq!(before.registry.workstreams, 2);
    assert!(before.registry.revision.is_some());

    // The registry policy reads the configured path itself (it does not
    // canonicalize first), so the gate keys on that exact path.
    let gate = gate_path(&mut fixture, registry.clone(), Duration::from_millis(100));
    let catalog = Arc::new(fixture.catalog);
    let running = tokio::spawn({
        let catalog = Arc::clone(&catalog);
        async move { catalog.collect_once().await.unwrap() }
    });
    tokio::time::timeout(PROBE_LIMIT, gate.started)
        .await
        .unwrap()
        .unwrap();
    let report = tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .expect("the registry read budget returns")
        .unwrap();
    assert_eq!(report.state, CollectionState::Incomplete);
    assert!(!report.snapshot_written);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("workstream registry") && entry.contains("unknown")),
        "the unknown registry is named: {:?}",
        report.diagnostics
    );
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    assert!(
        gate.total_calls.load(Ordering::Relaxed) >= 3,
        "the sweep did not continue past the blocked registry"
    );
    // The incomplete sweep must not replace the prior ready projection.
    assert_eq!(catalog.status().unwrap().registry, before.registry);
    assert_eq!(catalog.status().unwrap().generation, before.generation);

    gate.release.send(()).unwrap();
    wait_for_readers(&catalog).await;
    wait_for_worker(&catalog).await;
    assert!(catalog.collect_once().await.unwrap().finished);
    assert_eq!(
        catalog.status().unwrap().registry,
        before.registry,
        "the healthy sweep changed the registry projection"
    );
}

#[tokio::test]
async fn poller_shutdown_releases_lease_and_ignores_late_read_completion() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut fixture = Fixture::new();
    let gate = gate_read(&mut fixture, Duration::from_secs(5));
    let catalog = Arc::new(fixture.catalog);
    let (stop, stops) = watch::channel(false);
    let poller = tokio::spawn(poll_until_stopped(Arc::clone(&catalog), stops));
    tokio::time::timeout(PROBE_LIMIT, gate.started)
        .await
        .unwrap()
        .unwrap();
    stop.send(true).unwrap();
    tokio::time::timeout(PROBE_LIMIT, poller)
        .await
        .expect("the poller stopped while the read was still held")
        .unwrap();
    assert!(!gate.returned.load(Ordering::Acquire));
    let evidence = catalog.status().unwrap();
    assert_eq!(evidence.generation, 0);
    assert_eq!(evidence.collection.state, CollectionState::Incomplete);
    assert!(evidence.collector.owner.is_none());
    assert!(!Catalog::snapshot_path(catalog.state_root()).exists());
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);

    gate.release.send(()).unwrap();
    wait_for_readers(&catalog).await;
    wait_for_worker(&catalog).await;
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    assert_eq!(catalog.status().unwrap(), evidence);
}

#[tokio::test]
async fn process_discovery_cap_refuses_ninth_worker_without_entering_io() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut fixture = Fixture::new();
    let gate = gate_read(&mut fixture, Duration::from_millis(100));
    let catalog = Arc::new(fixture.catalog);
    let held: Vec<_> = (0..8)
        .map(|_| {
            PROCESS_SLOTS
                .clone()
                .try_acquire_owned()
                .expect("a process discovery slot")
        })
        .collect();
    let report = tokio::time::timeout(PROBE_LIMIT, catalog.collect_once())
        .await
        .expect("the refused attempt returns promptly")
        .unwrap();
    assert_eq!(report.state, CollectionState::Incomplete);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("process discovery worker limit"))
    );
    assert_eq!(
        gate.calls.load(Ordering::Relaxed),
        0,
        "the refused attempt entered I/O"
    );
    drop(held);
    // Release the hook before the follow-up so it reads normally rather than
    // timing out on a deliberately blocked source.
    gate.release.send(()).unwrap();
    assert!(catalog.collect_once().await.unwrap().finished);
}

#[tokio::test]
async fn reader_cap_bounds_blocked_reads_and_reports_the_next_source() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut fixture = Fixture::new();
    fixture.catalog.discovery.readers = ReaderPool::new(1);
    let gate = gate_read(&mut fixture, Duration::from_millis(100));
    let catalog = Arc::new(fixture.catalog);
    let report = catalog.collect_once().await.unwrap();
    assert_eq!(report.state, CollectionState::Incomplete);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("capacity is exhausted") && entry.contains("untouched")),
        "the capped source is named: {:?}",
        report.diagnostics
    );
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        gate.total_calls.load(Ordering::Relaxed),
        1,
        "the capped source entered I/O despite the exhausted pool"
    );
    assert_eq!(catalog.discovery.readers.in_flight(), 1);

    gate.release.send(()).unwrap();
    wait_for_readers(&catalog).await;
    wait_for_worker(&catalog).await;
    assert_eq!(catalog.discovery.readers.in_flight(), 0);
    assert!(catalog.collect_once().await.unwrap().finished);
}

struct ResetProcessReaders;

impl Drop for ResetProcessReaders {
    fn drop(&mut self) {
        reset_process_reader_state();
    }
}

#[tokio::test]
async fn process_reader_ceiling_bounds_replacement_instances() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reset = ResetProcessReaders;
    set_process_reader_limit(2);

    let mut first = Fixture::new();
    let first_gate = gate_read(&mut first, Duration::from_secs(5));
    let first_catalog = Arc::new(first.catalog);
    let first_sweep = tokio::spawn({
        let catalog = Arc::clone(&first_catalog);
        async move { catalog.collect_once().await.unwrap() }
    });

    let mut second = Fixture::new();
    let second_gate = gate_read(&mut second, Duration::from_secs(5));
    let second_catalog = Arc::new(second.catalog);
    let second_sweep = tokio::spawn({
        let catalog = Arc::clone(&second_catalog);
        async move { catalog.collect_once().await.unwrap() }
    });

    tokio::time::timeout(PROBE_LIMIT, first_gate.started)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(PROBE_LIMIT, second_gate.started)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(process_readers_in_flight(), 2);

    let mut contender = Fixture::new();
    let contender_gate = gate_read(&mut contender, Duration::from_millis(100));
    let report = tokio::time::timeout(Duration::from_secs(2), contender.catalog.collect_once())
        .await
        .expect("the process-ceiling refusal returns promptly")
        .unwrap();
    assert_eq!(report.state, CollectionState::Incomplete);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("process reader ceiling")),
        "the process ceiling is named: {:?}",
        report.diagnostics
    );
    assert_eq!(
        contender_gate.calls.load(Ordering::Relaxed),
        0,
        "a reader started beyond the process ceiling"
    );
    assert_eq!(process_readers_in_flight(), 2);

    first_gate.release.send(()).unwrap();
    second_gate.release.send(()).unwrap();
    wait_for_readers(&first_catalog).await;
    wait_for_readers(&second_catalog).await;
    wait_for_worker(&first_catalog).await;
    wait_for_worker(&second_catalog).await;
    let _ = first_sweep.await.unwrap();
    let _ = second_sweep.await.unwrap();
    assert_eq!(process_readers_in_flight(), 0);

    contender.catalog.discovery.read = None;
    assert!(contender.catalog.collect_once().await.unwrap().finished);
}

struct FailSpawnGuard;

impl Drop for FailSpawnGuard {
    fn drop(&mut self) {
        FAIL_READER_SPAWN.store(false, Ordering::Relaxed);
    }
}

#[tokio::test]
async fn reader_spawn_refusal_is_unknown_and_keeps_prior_facts() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fixture = Fixture::new();
    let baseline = fixture.catalog.collect_once().await.unwrap();
    assert_eq!(baseline.state, CollectionState::Complete);
    assert_eq!(baseline.entries, 2);
    let snapshot_path = Catalog::snapshot_path(fixture.catalog.state_root());
    let snapshot = std::fs::read(&snapshot_path).unwrap();
    let before = fixture.catalog.entries(&EntryFilter::default()).unwrap();

    let fail = FailSpawnGuard;
    FAIL_READER_SPAWN.store(true, Ordering::Relaxed);
    let report = fixture.catalog.collect_once().await.unwrap();
    assert_eq!(report.state, CollectionState::Incomplete);
    assert!(!report.finished);
    assert!(!report.snapshot_written);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("could not start or finish a reader")
                && entry.contains("blocked")),
        "the refused spawn is named: {:?}",
        report.diagnostics
    );
    assert_eq!(
        fixture.catalog.entries(&EntryFilter::default()).unwrap(),
        before,
        "a refused spawn changed the prior facts"
    );
    assert_eq!(std::fs::read(&snapshot_path).unwrap(), snapshot);
    drop(fail);

    let next = fixture.catalog.collect_once().await.unwrap();
    assert!(next.finished);
    assert_eq!(next.entries, 2);
}

fn alias_fixture(target: &Path, aliases: usize) -> (tempfile::TempDir, Catalog, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let untouched = directory.path().join("untouched.md");
    std::fs::write(&untouched, "# Untouched\n").unwrap();
    let mut sources = vec![serde_json::json!({
        "id": "untouched",
        "kind": "plan",
        "path": untouched,
        "logicalPlanId": "untouched"
    })];
    for index in 0..aliases {
        let alias = directory.path().join(format!("alias-{index}.md"));
        std::os::unix::fs::symlink(target, &alias).unwrap();
        sources.push(serde_json::json!({
            "id": format!("alias-{index}"),
            "kind": "plan",
            "path": alias,
            "logicalPlanId": format!("alias-{index}")
        }));
    }
    std::fs::write(
        Catalog::settings_path(directory.path()),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "scanBudgetSeconds": 1,
            "cadenceSeconds": 1,
            "sources": sources
        }))
        .unwrap(),
    )
    .unwrap();
    let catalog = Catalog::open(directory.path()).unwrap();
    (directory, catalog, target.canonicalize().unwrap())
}

#[tokio::test]
async fn aliases_consume_the_per_instance_and_process_reader_ceilings() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reset = ResetProcessReaders;
    let target_directory = tempfile::tempdir().unwrap();
    let target = target_directory.path().join("target.md");
    std::fs::write(&target, "# Target\n").unwrap();
    let (first_directory, first_catalog, canonical) = alias_fixture(&target, 5);
    let (second_directory, second_catalog, _) = alias_fixture(&target, 1);

    let shared = Arc::new((Mutex::new(false), Condvar::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let returned = Arc::new(AtomicBool::new(false));
    let hook = {
        let shared = Arc::clone(&shared);
        let calls = Arc::clone(&calls);
        let returned = Arc::clone(&returned);
        let canonical = canonical.clone();
        Arc::new(move |path: &Path| {
            if path == canonical {
                calls.fetch_add(1, Ordering::Relaxed);
                let (lock, cvar) = &*shared;
                let mut released = lock.lock().unwrap();
                while !*released {
                    let (guard, timeout) = cvar.wait_timeout(released, READ_LIMIT).unwrap();
                    released = guard;
                    if timeout.timed_out() {
                        break;
                    }
                }
                returned.store(true, Ordering::Release);
            }
            std::fs::read(path)
        })
    };
    let mut first = first_catalog;
    first.discovery.read = Some(hook);
    first.discovery.read_budget = Some(Duration::from_millis(100));

    let report = first.collect_once().await.unwrap();
    assert_eq!(report.state, CollectionState::Incomplete);
    assert_eq!(
        report.entries, 1,
        "the untouched source did not complete before the aliases saturated the pool"
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("alias-4") && entry.contains("capacity is exhausted")),
        "the fifth alias is refused by the per-instance pool: {:?}",
        report.diagnostics
    );
    assert_eq!(calls.load(Ordering::Relaxed), 4);
    assert!(!returned.load(Ordering::Acquire));
    assert_eq!(first.discovery.readers.in_flight(), 4);
    assert_eq!(process_readers_in_flight(), 4);

    set_process_reader_limit(4);
    let mut second = second_catalog;
    second.discovery.read_budget = Some(Duration::from_millis(100));
    let refused = second.collect_once().await.unwrap();
    assert_eq!(refused.state, CollectionState::Incomplete);
    assert!(
        refused
            .diagnostics
            .iter()
            .any(|entry| entry.contains("process reader ceiling")),
        "a second instance's alias is refused by the process ceiling: {:?}",
        refused.diagnostics
    );

    {
        let (lock, cvar) = &*shared;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    wait_for_readers(&first).await;
    wait_for_worker(&first).await;
    assert_eq!(process_readers_in_flight(), 0);
    set_process_reader_limit(PROCESS_READER_SLOTS);

    assert!(second.collect_once().await.unwrap().finished);
    drop((first_directory, second_directory, target_directory));
}

#[test]
fn read_file_discards_successful_bytes_when_cancelled_inside_the_read() {
    let _serial = TEST_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (cancel, stopping) = watch::channel(());
    let sender = Mutex::new(Some(cancel));
    let read: Arc<ReadFile> = Arc::new(move |_: &Path| {
        drop(sender.lock().unwrap().take().unwrap());
        Ok(b"late successful data".to_vec())
    });
    let readers = ReaderPool::default();
    let scan = Scan {
        deadline: Instant::now() + Duration::from_secs(1),
        stopping: &stopping,
        read,
        readers: &readers,
        read_budget: DEFAULT_READ_BUDGET,
    };
    let error = scan
        .read_file(Path::new("inert"))
        .expect_err("late successful bytes escaped the read guard");
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
}
