use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::contract::{CollectionState, EntryFilter};
use crate::{Catalog, poll_until_stopped};

const PROBE_LIMIT: Duration = Duration::from_millis(500);
const READ_LIMIT: Duration = Duration::from_secs(4);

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
    calls: Arc<AtomicUsize>,
    returned: Arc<AtomicBool>,
}

fn gate_read(fixture: &mut Fixture) -> ReadGate {
    let path_to_block = fixture.blocked.clone();
    let (started, wait_for_start) = oneshot::channel();
    let (release, wait_for_release) = mpsc::channel();
    let gate = Mutex::new(Some((started, wait_for_release)));
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let returned = Arc::new(AtomicBool::new(false));
    let read_returned = Arc::clone(&returned);
    fixture.catalog.discovery.read = Some(Arc::new(move |path| {
        observed.fetch_add(1, Ordering::Relaxed);
        if path == path_to_block
            && let Some((started, release)) = gate.lock().unwrap().take()
        {
            let _ = started.send(());
            let released = release.recv_timeout(READ_LIMIT);
            read_returned.store(true, Ordering::Release);
            released.map_err(std::io::Error::other)?;
        }
        std::fs::read(path)
    }));
    ReadGate {
        started: wait_for_start,
        release,
        calls,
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
async fn stalled_plan_read_keeps_http_responsive_and_retains_published_evidence() {
    let mut fixture = Fixture::new();
    let baseline = fixture.catalog.collect_once().await.unwrap();
    assert_eq!(baseline.state, CollectionState::Complete);
    assert_eq!(baseline.entries, 2);

    let snapshot_path = Catalog::snapshot_path(fixture.catalog.state_root());
    let snapshot = std::fs::read(&snapshot_path).unwrap();
    let before = fixture.catalog.entries(&EntryFilter::default()).unwrap();
    std::fs::write(&fixture.blocked, "# Next title\n").unwrap();
    let gate = gate_read(&mut fixture);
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
    assert!(
        catalog.collect_once().await.is_err(),
        "an active sweep keeps its generation"
    );

    let timed_out = tokio::time::timeout(Duration::from_secs(2), running)
        .await
        .expect("the scan deadline must return before the read unblocks")
        .unwrap();
    assert_eq!(timed_out.state, CollectionState::Incomplete);
    assert!(
        timed_out
            .diagnostics
            .iter()
            .any(|entry| entry.contains("deadline"))
    );
    assert!(!timed_out.snapshot_written);
    assert!(!gate.returned.load(Ordering::Acquire));

    for _ in 0..3 {
        let retry = tokio::time::timeout(PROBE_LIMIT, catalog.collect_once())
            .await
            .unwrap()
            .unwrap();
        assert!(!retry.finished);
        assert!(
            retry
                .diagnostics
                .iter()
                .any(|entry| entry.contains("in flight"))
        );
    }
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    assert_eq!(catalog.status().unwrap().generation, baseline.generation);
    assert_eq!(catalog.entries(&EntryFilter::default()).unwrap(), before);
    assert_eq!(std::fs::read(snapshot_path).unwrap(), snapshot);

    let evidence = catalog.status().unwrap();
    gate.release.send(()).unwrap();
    wait_for_worker(&catalog).await;
    assert_eq!(
        gate.calls.load(Ordering::Relaxed),
        1,
        "cancelled scan read another plan"
    );
    assert_eq!(catalog.status().unwrap(), evidence);
    let next = catalog.collect_once().await.unwrap();
    assert!(next.finished);
    assert_eq!(next.entries, 2);
    assert!(next.generation > baseline.generation);
    assert_ne!(catalog.entries(&EntryFilter::default()).unwrap(), before);
}

#[tokio::test]
async fn poller_shutdown_releases_lease_and_ignores_late_read_completion() {
    let mut fixture = Fixture::new();
    let gate = gate_read(&mut fixture);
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
    wait_for_worker(&catalog).await;
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    assert_eq!(catalog.status().unwrap(), evidence);
}

#[tokio::test]
async fn process_cap_refuses_ninth_scan_while_eight_timed_out_reads_are_still_held() {
    let mut held = Vec::new();
    for _ in 0..8 {
        let mut fixture = Fixture::new();
        let gate = gate_read(&mut fixture);
        let catalog = Arc::new(fixture.catalog);
        let sweep = {
            let catalog = Arc::clone(&catalog);
            tokio::spawn(async move { catalog.collect_once().await.unwrap() })
        };
        held.push((fixture._directory, catalog, gate, sweep));
    }

    let mut held_reads = Vec::new();
    for (directory, catalog, gate, sweep) in held {
        tokio::time::timeout(PROBE_LIMIT, gate.started)
            .await
            .unwrap()
            .unwrap();
        let report = tokio::time::timeout(Duration::from_secs(2), sweep)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(report.state, CollectionState::Incomplete);
        assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
        assert!(!gate.returned.load(Ordering::Acquire));
        held_reads.push((directory, catalog, gate.release, gate.returned));
    }

    let mut contender = Fixture::new();
    let gate = gate_read(&mut contender);
    let report = tokio::time::timeout(Duration::from_secs(2), contender.catalog.collect_once())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        gate.calls.load(Ordering::Relaxed),
        0,
        "a ninth process worker entered I/O"
    );
    assert_eq!(report.state, CollectionState::Incomplete);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|entry| entry.contains("process discovery worker limit"))
    );
    assert!(
        held_reads
            .iter()
            .all(|(_, _, _, returned)| !returned.load(Ordering::Acquire))
    );

    let (_directory, catalog, release, _returned) = held_reads.pop().unwrap();
    release.send(()).unwrap();
    wait_for_worker(&catalog).await;
    contender.catalog.discovery.read = None;
    assert!(contender.catalog.collect_once().await.unwrap().finished);
    for (_directory, catalog, release, _returned) in held_reads {
        release.send(()).unwrap();
        wait_for_worker(&catalog).await;
    }
}

#[test]
fn read_file_discards_successful_bytes_when_cancelled_inside_the_read() {
    let (cancel, stopping) = watch::channel(());
    let sender = Mutex::new(Some(cancel));
    let read = move |_: &Path| {
        drop(sender.lock().unwrap().take().unwrap());
        Ok(b"late successful data".to_vec())
    };
    let scan = Scan {
        deadline: Instant::now() + Duration::from_secs(1),
        stopping: &stopping,
        read: &read,
    };
    let error = scan
        .read_file(Path::new("inert"))
        .expect_err("late successful bytes escaped the read guard");
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
}
