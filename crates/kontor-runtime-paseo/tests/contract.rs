//! The Paseo 0.8.0 adapter, judged against sanitized recordings of the live
//! daemon and the shared capability-aware contract.
//!
//! Two kinds of test live here, and the split is deliberate. The shared
//! contracts from `kontor_tests_contract` prove this adapter is the *same kind
//! of thing* as every other one — identity preserved, undeclared operations
//! refused before dispatch, no acknowledgement mistaken for a completion. The
//! Paseo-specific cases prove the things only this runtime can get wrong.
//!
//! The mutants this suite exists to kill:
//!
//! * believing a CLI answer that omits the project, the workspace, the labels
//!   and the parent — every placement rule is decided from a session readback,
//!   and skipping it is how a role edits somebody else's tree;
//! * taking an answer by correlation id alone, so an `rpc_error` or another
//!   question's answer decides a placement rule;
//! * treating an unsolicited `agent_stream` frame as the answer to whatever
//!   request happens to be pending, or draining another agent's frames into
//!   this session's timeline;
//! * treating an idle or `finished` agent as a finished run, which replaces a
//!   seat that was merely waiting and doubles the hierarchy every turn, or
//!   missing that retirement is an `archivedAt` stamp rather than a status;
//! * launching into a seat a previous process already filled, or into two seats
//!   for one role name;
//! * retrying a launch, a message or a permission answer whose acknowledgement
//!   was lost, instead of reconciling first;
//! * paging a `projected` timeline, whose collapsed source ranges are holes a
//!   canonical cursor cannot see, or paging past a `gap`/`reset`/`staleCursor`
//!   the page itself declared;
//! * allocating a fresh epoch for a raw one a restore already knew, which makes
//!   every persisted cursor point into a numbering that no longer exists;
//! * writing Paseo's internal state to fix a display name, or letting the host
//!   target reach a ledger, a checkpoint, an error or a fixture.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use kontor_core::consultation::ConsultationRunId;
use kontor_core::id::{
    AgentRunId, CommitteeRunId, ExternalId, ExternalName, MiniProjectId, PlanningPairRunId,
    RoleSlotId, RuntimeBindingId, RuntimeKindKey, SeatBindingId, TaskId, TeamRunId,
};
use kontor_core::planning_pair::PlanningPairSlot;
use kontor_core::spec::SeatAutonomy;
use kontor_core::spec::{EffortLevel, ModelRef, ModelRung, ProviderRef};
use kontor_core::state::{
    ObservedContainerKind, ObservedRunState, RuntimeContact, TerminalOutcome,
};
use kontor_runtime::adapter::{
    ConsultationPermissionInspectRequest, ConsultationPermissionResponseRequest,
    CorrelationChallengeBoundary, HostedSeatClaimRequest, HostedSeatInspectRequest,
    HostedSeatLaunchRequest, HostedSeatMessageRequest, HostedSeatNativeState,
    HostedSeatRetireRequest, LaunchOutcome, PersistentSeatNativeState, RetitleSeatRequest,
    RuntimeAdapter, RuntimeError, RuntimeResult,
};
use kontor_runtime::admission::{AdmissionRequest, RoleSlotKey};
use kontor_runtime::capability::{RuntimeBindingSnapshot, RuntimeCapability, TrustGrade};
use kontor_runtime::durable_seat::HostedSeatScope;
use kontor_runtime::observation::{ReconciliationAction, ReconciliationFinding};
use kontor_runtime::request::{
    AdoptRequest, CancelRequest, CorrelationChallengeCompletionRequest,
    CorrelationChallengeRequest, HistoryRequest, InspectRequest, LaunchParts, LaunchPlacement,
    LaunchRequest, LiveSubscribeRequest, MessageId, PermissionDecision, PermissionResponseRequest,
    ReconcileSessionLabelsRequest, ResumeRequest, SendMessageRequest,
};
use kontor_runtime::scope::{EpicScope, ExecutionScope, TaskScope};
use kontor_runtime::timeline::{
    EventSubject, HistoryCursor, HistoryReader, SessionEventKind, TimelineBreak, TimelinePosition,
};
use kontor_runtime::workspace::{
    WorkspaceBindingId, WorkspaceBindingSnapshot, WorkspacePrepareRequest, WorkspaceRoot,
};
use kontor_tests_contract::{
    SESSION_KINDS, adapter_contract, assert_native_id_is_not_a_kontor_id, at, closes,
    drain_history, reconciliation_contract, session_content_contract, text,
};

use kontor_core::id::{ContentHash, TopologyNodeId};
use kontor_core::spec::{NodeProjectionCapability, TopologySnapshot};
use kontor_core::state::NativeRuntimeIdentity;
use kontor_runtime::container::{
    ContainerBinding, ContainerBindingId, ContainerBindingSnapshot, ContainerInspectRequest,
    ContainerProjection, ContainerRecoveryRequest, ContainerRecreationRequest, ContainerRequest,
    RetitleContainerRequest,
};
use kontor_runtime_paseo::adapter::{
    PaseoAdapter, PaseoAdoptionIntent, PaseoCheckpoint, PaseoCompaction, PaseoConfig,
    PaseoDelivery, PaseoExecutionScope, PaseoProjectOutcome, PaseoSlotPlan, PaseoTaskScope,
};
use kontor_runtime_paseo::client::{PaseoCommand, PaseoTransport};
use kontor_runtime_paseo::fixture::{RecordedMcp, RecordedPaseo};
use kontor_runtime_paseo::mcp::PaseoMcp;
use kontor_runtime_paseo::wire::{MAX_FRAME_BYTES, label};

#[path = "contract/hosted_directory.rs"]
mod hosted_directory;

#[path = "contract/paseo_0_11_2.rs"]
mod paseo_0_11_2;

#[path = "contract/host_routes.rs"]
mod host_routes;
#[path = "contract/seat_profiles.rs"]
mod seat_profiles;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("fixtures/paseo-0.8.0/", $name))
    };
}

const VERSION: &str = fixture!("cli/version.txt");
const CLI_WORKSPACE_CREATED: &str = fixture!("cli/workspace-created.json");
const CLI_AGENT_STARTED: &str = fixture!("cli/agent-started.json");
const CLI_AGENT_UPDATED: &str = fixture!("cli/agent-updated.json");
const CLI_AGENT_UPDATED_NEW_ID: &str = fixture!("cli/agent-updated-new-id.json");
const CLI_AGENT_ARCHIVED: &str = fixture!("cli/agent-archived.json");
const CLI_AGENT_STOPPED: &str = fixture!("cli/agent-stopped.json");
const CLI_AGENT_RELOADED: &str = fixture!("cli/agent-reloaded.json");
const SUBSCRIPTION_ACK: &str = fixture!("protocol/subscription-ack.json");

const SERVER_INFO: &str = fixture!("protocol/server-info.json");
const SERVER_INFO_DEGRADED: &str = fixture!("protocol/server-info-degraded.json");
const PROJECT_LIST: &str = fixture!("protocol/project-list.json");
const PROJECT_LIST_EMPTY: &str = fixture!("protocol/project-list-empty.json");
const PROJECT_LIST_RENAMED: &str = fixture!("protocol/project-list-renamed.json");
const PROJECT_LIST_DUPLICATE: &str = fixture!("protocol/project-list-duplicate-name.json");
const PROJECT_ADDED: &str = fixture!("protocol/project-added.json");
const WORKSPACE_LIST_EMPTY: &str = fixture!("protocol/workspace-list-empty.json");
const WORKSPACE_LIST_ONE: &str = fixture!("protocol/workspace-list-one.json");
const WORKSPACE_LIST_TWO: &str = fixture!("protocol/workspace-list-two.json");
const WORKSPACE_OTHER_PROJECT: &str = fixture!("protocol/workspace-other-project.json");
const WORKSPACE_ROOT_LOCAL: &str = fixture!("protocol/workspace-root-local.json");
const WORKSPACE_OTHER_CWD: &str = fixture!("protocol/workspace-other-cwd.json");
const WORKSPACE_PASEO_OWNED: &str = fixture!("protocol/workspace-paseo-owned.json");
const WORKSPACE_NO_ID: &str = fixture!("protocol/workspace-no-id.json");
const AGENT: &str = fixture!("protocol/agent.json");
const AGENT_IDLE_FINISHED: &str = fixture!("protocol/agent-idle-finished.json");
const AGENT_STOPPED: &str = fixture!("protocol/agent-closed.json");
const AGENT_ARCHIVED: &str = fixture!("protocol/agent-archived.json");
const AGENT_WRONG_PARENT_LABEL: &str = fixture!("protocol/agent-wrong-parent-label.json");
const AGENT_ADOPTED_PROVIDER_ROTATED: &str =
    fixture!("protocol/agent-adopted-provider-rotated.json");
const AGENT_OTHER_WORKSPACE: &str = fixture!("protocol/agent-other-workspace.json");
const AGENT_OTHER_CWD: &str = fixture!("protocol/agent-other-cwd.json");
const AGENT_FOREIGN: &str = fixture!("protocol/agent-foreign.json");
const AGENT_NO_PROJECT_LABEL: &str = fixture!("protocol/agent-no-project-label.json");
const AGENT_NO_WORKSPACE: &str = fixture!("protocol/agent-no-workspace.json");
const AGENT_ADOPTED: &str = fixture!("protocol/agent-adopted.json");
const AGENT_LIST_EMPTY: &str = fixture!("protocol/agent-list-empty.json");
const AGENT_LIST_IMPLEMENT: &str = fixture!("protocol/agent-list-implement.json");
const AGENT_LIST_WITH_FOREIGN: &str = fixture!("protocol/agent-list-with-foreign.json");
const AGENT_LIST_DUPLICATE_SLOT: &str = fixture!("protocol/agent-list-duplicate-slot.json");
const AGENT_LIST_ARCHIVED_ONLY: &str = fixture!("protocol/agent-list-archived-only.json");
const AGENT_NOT_FOUND: &str = fixture!("protocol/agent-not-found.json");
const TIMELINE_GAP: &str = fixture!("protocol/timeline-gap.json");
const TIMELINE_COLLAPSED: &str = fixture!("protocol/timeline-projected-collapsed.json");
const TIMELINE_MESSAGE_TWICE: &str = fixture!("protocol/timeline-message-twice.json");
const TIMELINE_MESSAGE_LANDED: &str = fixture!("protocol/timeline-message-landed.json");
const AGENT_PERMISSION_OPEN: &str = fixture!("protocol/agent-permission-open.json");
const PERMISSION_RESOLVED: &str = fixture!("protocol/permission-resolved.json");
const PERMISSION_RESOLVED_OTHER_AGENT: &str =
    fixture!("protocol/permission-resolved-other-agent.json");
const TIMELINE_MESSAGE_LANDED_NEW_EPOCH: &str =
    fixture!("protocol/timeline-message-landed-new-epoch.json");
const TIMELINE_PAGE_ONE_OF_TWO: &str = fixture!("protocol/timeline-page-one-of-two.json");
const TIMELINE_PAGE_TWO_RENUMBERED: &str = fixture!("protocol/timeline-page-two-renumbered.json");
const AGENT_LIST_SLOT_MOVED: &str = fixture!("protocol/agent-list-slot-moved.json");
const SERVER_INFO_OTHER_VERSION: &str = fixture!("protocol/unsupported-app-version.json");
const SERVER_INFO_NEWER_VERSION: &str = fixture!("protocol/newer-app-version.json");
const TIMELINE_RESET: &str = fixture!("protocol/timeline-reset.json");
const TIMELINE_STALE_CURSOR: &str = fixture!("protocol/timeline-stale-cursor.json");
const CLI_STOPPED_NONE: &str = fixture!("cli/agent-stopped-none.json");
const CLI_STOPPED_OTHER_ID: &str = fixture!("cli/agent-stopped-other-id.json");

// The pinned canonical identifiers the fixtures and the tests share. Generating
// them would make a fixture unable to name them.
const RUN_IMPLEMENT: &str = "01890000-0000-7000-8000-000000000001";
const RUN_QA: &str = "01890000-0000-7000-8000-000000000002";
const TEAM_RUN: &str = "01890000-0000-7000-8000-0000000000a1";
const TASK: &str = "01890000-0000-7000-8000-0000000000b1";
const MESSAGE: &str = "01890000-0000-7000-8000-000000000011";
const MESSAGE_ALT: &str = "01890000-0000-7000-8000-000000000012";

const HOST_KEY: &str = "paseo-dev";
const RUNTIME_KIND: &str = "paseo.agent";
const MINI_PROJECT: &str = "01890000-0000-7000-8000-0000000000c1";
const PROJECT_ID: &str = "prj_epic";
const WORKSPACE_ID: &str = "wks_task11";
const AGENT_ID: &str = "agt_implement";
// The exact stale, cross-epic caller from ASMA-7681. It remains in the legacy
// runtime setting to prove that an explicit-workspace launch never sends it.
const ORCHESTRATOR: &str = "619d6f8a-0bbc-4b8d-a3ad-8e38a0cd8234";
const CWD: &str = "/w/epic/task-11";
const EPOCH_RAW: &str = "8f2b1c34-0000-4000-8000-000000000001";

fn v(raw: &str) -> serde_json::Value {
    // The recordings predate the typed MiniProjectId on execution scope
    // and used a human placeholder in labels. Keep the recordings immutable
    // while upgrading that one synthetic value to the canonical id this
    // contract now exercises.
    let preserve_foreign_parent = raw == AGENT_WRONG_PARENT_LABEL;
    let raw = raw.replace("kon-mini-1", MINI_PROJECT);
    let mut value: serde_json::Value = serde_json::from_str(&raw).expect("a fixture is valid JSON");
    // The recordings were captured while Kontor planted a host-global caller
    // label. New launches are top-level in their explicit workspace. Normalize
    // that retired synthetic label out of ordinary fixtures while retaining the
    // dedicated foreign-parent fixture that proves such drift is refused.
    if !preserve_foreign_parent {
        remove_legacy_parent_labels(&mut value);
    }
    value
}

fn consultation_agent(
    raw: &str,
    run_id: ConsultationRunId,
    seat_binding_id: SeatBindingId,
) -> serde_json::Value {
    let mut value = v(raw);
    let labels = value
        .pointer_mut("/agent/labels")
        .and_then(serde_json::Value::as_object_mut)
        .expect("the agent fixture has labels");
    labels.insert(
        label::CONSULTATION_RUN.to_owned(),
        serde_json::Value::String(format!("{}/{}", run_id.family().as_str(), run_id.as_text())),
    );
    labels.insert(
        label::SEAT_BINDING.to_owned(),
        serde_json::Value::String(seat_binding_id.to_string()),
    );
    value
}

fn remove_legacy_parent_labels(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::Object(labels)) = fields.get_mut("labels") {
                labels.remove("paseo.parent-agent-id");
            }
            for nested in fields.values_mut() {
                remove_legacy_parent_labels(nested);
            }
        }
        serde_json::Value::Array(entries) => {
            for entry in entries {
                remove_legacy_parent_labels(entry);
            }
        }
        _ => {}
    }
}

fn external(text: &str) -> ExternalId {
    ExternalId::parse(text).expect("a valid external id")
}

fn name(text: &str) -> ExternalName {
    ExternalName::parse(text).expect("a valid external name")
}

fn project_name() -> ExternalName {
    // Match the immutable Paseo 0.8.0 project-list recording so legacy
    // contracts bind that project instead of exercising project creation.
    // Caller-rendered bullet naming is covered independently at the request
    // boundary and must not be smuggled into this correlation fixture.
    name("Epic · ASMA-7744 · Kontor MVP")
}

fn slot(text: &str) -> RoleSlotId {
    RoleSlotId::parse(text).expect("a valid role slot id")
}

fn run(text: &str) -> AgentRunId {
    AgentRunId::parse(text).expect("the fixture pins a canonical AgentRunId")
}

fn team_run() -> TeamRunId {
    TeamRunId::parse(TEAM_RUN).expect("the fixture pins a canonical TeamRunId")
}

fn task() -> TaskId {
    TaskId::parse(TASK).expect("the fixture pins a canonical TaskId")
}

fn root() -> WorkspaceRoot {
    WorkspaceRoot::parse(CWD).expect("an absolute canonical path")
}

fn temporary_repository() -> tempfile::TempDir {
    let repository = tempfile::tempdir().expect("a temporary repository");
    for arguments in [
        vec!["init", "--initial-branch=master"],
        vec!["config", "user.email", "kontor@example.test"],
        vec!["config", "user.name", "Kontor Contract"],
        vec!["commit", "--allow-empty", "-m", "initial"],
        vec!["switch", "-c", "feat/control-plane-in-flight"],
        vec![
            "commit",
            "--allow-empty",
            "-m",
            "unmerged control-plane work",
        ],
    ] {
        let output = std::process::Command::new("git")
            .args(arguments)
            .current_dir(repository.path())
            .output()
            .expect("git is available to the contract test");
        assert!(
            output.status.success(),
            "temporary repository setup failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    repository
}

fn managed_worktree(
    repository: &tempfile::TempDir,
    branch: &str,
) -> (PaseoConfig, WorkspaceRoot, std::path::PathBuf) {
    let path = repository.path().join(".worktrees").join(branch);
    let mut runtime_config = config();
    runtime_config.project_root_cwd = WorkspaceRoot::parse(
        repository
            .path()
            .to_str()
            .expect("the temporary path is UTF-8"),
    )
    .expect("an absolute project root");
    let root = WorkspaceRoot::parse(path.to_str().expect("the temporary path is UTF-8"))
        .expect("an absolute task worktree");
    runtime_config
        .scope
        .as_mut()
        .expect("legacy scope")
        .canonical_worktree_cwd = root.clone();
    (runtime_config, root, path)
}

fn managed_catalog_module_worktree(
    repository: &tempfile::TempDir,
    slug: &str,
    branch: &str,
) -> (PaseoConfig, WorkspaceRoot, std::path::PathBuf) {
    let module_source = tempfile::tempdir().expect("a temporary module source");
    for arguments in [
        vec!["init", "--initial-branch=master"],
        vec!["config", "user.email", "kontor@example.test"],
        vec!["config", "user.name", "Kontor Contract"],
        vec!["commit", "--allow-empty", "-m", "module initial"],
    ] {
        let output = std::process::Command::new("git")
            .args(arguments)
            .current_dir(module_source.path())
            .output()
            .expect("git is available to the contract test");
        assert!(
            output.status.success(),
            "temporary module setup failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let module = repository.path().join("_tools/asma-rs-kontor");
    let added = std::process::Command::new("git")
        .args(["-c", "protocol.file.allow=always", "submodule", "add"])
        .arg(module_source.path())
        .arg("_tools/asma-rs-kontor")
        .current_dir(repository.path())
        .output()
        .expect("git can add the local fixture submodule");
    assert!(
        added.status.success(),
        "temporary submodule setup failed: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    let committed = std::process::Command::new("git")
        .args(["commit", "-am", "add fixture module"])
        .current_dir(repository.path())
        .output()
        .expect("git can commit the fixture submodule");
    assert!(
        committed.status.success(),
        "temporary submodule commit failed: {}",
        String::from_utf8_lossy(&committed.stderr)
    );

    let path = repository
        .path()
        .join(".worktrees")
        .join(slug)
        .join("asma-rs-kontor");
    std::fs::create_dir_all(path.parent().expect("the worktree has a parent"))
        .expect("the fixture worktree parent is created");
    let worktree = std::process::Command::new("git")
        .args(["worktree", "add", "-b", branch])
        .arg(&path)
        .current_dir(&module)
        .output()
        .expect("git can create the fixture module worktree");
    assert!(
        worktree.status.success(),
        "temporary module worktree setup failed: {}",
        String::from_utf8_lossy(&worktree.stderr)
    );

    let mut runtime_config = config();
    runtime_config.project_root_cwd = WorkspaceRoot::parse(
        repository
            .path()
            .to_str()
            .expect("the temporary path is UTF-8"),
    )
    .expect("an absolute project root");
    let root = WorkspaceRoot::parse(path.to_str().expect("the temporary path is UTF-8"))
        .expect("an absolute task worktree");
    runtime_config
        .scope
        .as_mut()
        .expect("legacy scope")
        .canonical_worktree_cwd = root.clone();
    (runtime_config, root, path)
}

fn workspace_readback_at(fixture: &str, root: &WorkspaceRoot, branch: &str) -> serde_json::Value {
    let mut readback = v(fixture);
    readback["entries"][0]["projectRootPath"] = serde_json::json!(root.as_str());
    readback["entries"][0]["workspaceDirectory"] = serde_json::json!(root.as_str());
    readback["entries"][0]["project"]["checkout"]["cwd"] = serde_json::json!(root.as_str());
    readback["entries"][0]["project"]["checkout"]["worktreeRoot"] =
        serde_json::json!(root.as_str());
    readback["entries"][0]["project"]["checkout"]["currentBranch"] = serde_json::json!(branch);
    readback
}

/// The standard-fallback context policy a seat launches under when the test is
/// about something else.
///
/// The current Paseo daemon exposes no per-seat context configuration, so the
/// effective half is `not_enforced` — which is exactly what this adapter must
/// keep reporting.
fn standard_context_policy() -> kontor_core::spec::ContextPolicySnapshot {
    kontor_core::spec::ContextPolicySnapshot::standard(
        &kontor_core::spec::ContextWindowBounds::unknown(),
        false,
        kontor_core::id::SCHEMA_VERSION,
        at("2026-08-10T09:00:00Z"),
    )
    .expect("the standard fallback freezes")
}

// ---------------------------------------------------------------------------
// 0.8.0 content builders
// ---------------------------------------------------------------------------

/// One canonical entry, in the shape `fetch_agent_timeline_response` carries.
fn entry(seq: u64, item: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "item": item,
        "timestamp": "2026-08-10T09:30:00.000Z",
        "seqStart": seq,
        "seqEnd": seq,
        "sourceSeqRanges": [{ "startSeq": seq, "endSeq": seq }],
        "collapsed": [],
    })
}

/// A user message carrying the caller's own id as Paseo echoes it back.
fn user_entry(seq: u64, client_message_id: &str) -> serde_json::Value {
    entry(
        seq,
        serde_json::json!({
            "type": "user_message",
            "text": "synthetic text",
            "clientMessageId": client_message_id,
        }),
    )
}

fn assistant_entry(seq: u64) -> serde_json::Value {
    entry(
        seq,
        serde_json::json!({ "type": "assistant_message", "text": "synthetic text" }),
    )
}

fn tool_entry(seq: u64, call_id: &str) -> serde_json::Value {
    entry(
        seq,
        serde_json::json!({
            "type": "tool_call",
            "callId": call_id,
            "name": "synthetic name",
            "status": "completed",
            "error": serde_json::Value::Null,
            "detail": { "type": "plain_text", "text": "synthetic text" },
        }),
    )
}

/// One unsolicited `agent_stream` frame carrying timeline content.
fn stream_entry(agent_id: &str, seq: u64, epoch: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "agent_stream",
        "payload": {
            "agentId": agent_id,
            "event": {
                "type": "timeline",
                "provider": "claude",
                "item": { "type": "assistant_message", "text": "synthetic text" },
            },
            "timestamp": "2026-08-10T09:30:00.000Z",
            "seq": seq,
            "epoch": epoch,
        },
    })
}

// ---------------------------------------------------------------------------
// Plane construction
// ---------------------------------------------------------------------------

fn scope() -> PaseoExecutionScope {
    PaseoExecutionScope {
        jira_epic_key: external("ASMA-7744"),
        mini_project_short_title: name("Kontor MVP"),
        plan_item_key: external("KON-MVP-11"),
        jira_issue_key: external("ASMA-7755"),
        ticket_short_code: external("KON-11"),
        seat_display_roles: [
            (slot("implement-a"), (name("Implement"), Some(name("A")))),
            (slot("implement-b"), (name("Implement"), Some(name("B")))),
            (slot("qa-a"), (name("QA"), None)),
        ]
        .into_iter()
        .collect(),
        // The epic's repository root, which is *not* the task worktree: a
        // project registered from the worktree would be one project per task.
        project_root_cwd: WorkspaceRoot::parse("/w/epic").expect("absolute"),
        canonical_worktree_cwd: root(),
        task_scopes: BTreeMap::new(),
        orchestrator_agent_id: external(ORCHESTRATOR),
    }
}

fn epic_scope() -> EpicScope {
    EpicScope {
        mini_project_id: MiniProjectId::parse(MINI_PROJECT).expect("a canonical epic id"),
        external_epic_key: external("ASMA-7744"),
        short_title: name("Kontor MVP"),
    }
}

fn execution_scope() -> ExecutionScope {
    ExecutionScope::for_task(
        epic_scope(),
        TaskScope {
            task_id: task(),
            external_issue_key: external("ASMA-7755"),
            short_code: Some(external("KON-11")),
            worktree: root(),
        },
    )
}

fn epic_execution_scope() -> ExecutionScope {
    ExecutionScope::for_epic(epic_scope())
}

fn config() -> PaseoConfig {
    PaseoConfig {
        runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("a valid runtime key"),
        host_key: name(HOST_KEY),
        mini_project_id: Some(external(MINI_PROJECT)),
        project_root_cwd: scope().project_root_cwd.clone(),
        scope: Some(scope()),
        max_concurrent_sessions: 8,
        unavailable_providers: BTreeSet::new(),
        provider_selects_account: false,
        provider_fallbacks: BTreeMap::new(),
        adopted_containers: BTreeMap::new(),
        // No seat MCP composition in the contract fixtures: the cwds here are
        // symbolic paths, not real worktrees.
        permission_posture: None,
        seat_mcp: None,
    }
}

fn model_rung() -> ModelRung {
    ModelRung {
        provider: ProviderRef("claude".to_owned()),
        model: ModelRef("claude-opus-5".to_owned()),
        effort: None,
    }
}

/// Route-equivalent commands. A ledger key is subcommand and addressed id only,
/// so the arguments here are irrelevant to which answers they route.
fn any_workspace_create() -> PaseoCommand {
    PaseoCommand::workspace_create(CWD, PROJECT_ID, "t")
}

fn any_agent_run() -> PaseoCommand {
    PaseoCommand::agent_run(
        WORKSPACE_ID,
        CWD,
        &model_rung(),
        kontor_core::spec::SeatAutonomy::standard(),
        "t",
        &BTreeMap::new(),
        None,
        "p",
    )
    .expect("the fixture provider has a pinned permission mode")
}

/// A daemon scripted for the whole happy path: create the workspace, launch one
/// agent, read everything back.
fn daemon() -> RecordedPaseo {
    RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .answering(&any_agent_run(), CLI_AGENT_STARTED)
        .answering(&PaseoCommand::agent_stop(AGENT_ID), CLI_AGENT_STOPPED)
        .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
        .answering(&PaseoCommand::agent_reload(AGENT_ID), CLI_AGENT_RELOADED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        // Paseo has one workspace request, so the census before a create and
        // the readback after it are the same route answering twice — first an
        // empty project, then the workspace the create put in it. A single
        // standing answer would make "was one created?" unaskable.
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_ONE))
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
        .answering_rpc("fetch_agent_request", v(AGENT))
        .answering_rpc(
            "agent.timeline.set_subscription.request",
            v(SUBSCRIPTION_ACK),
        )
        .journaling(AGENT_ID, EPOCH_RAW, Vec::new())
}

struct Plane {
    daemon: Arc<RecordedPaseo>,
    adapter: PaseoAdapter,
}

impl Plane {
    fn build(recorded: RecordedPaseo, checkpoint: PaseoCheckpoint) -> Self {
        Self::build_with_config(recorded, checkpoint, config())
    }

    fn build_with_config(
        recorded: RecordedPaseo,
        checkpoint: PaseoCheckpoint,
        config: PaseoConfig,
    ) -> Self {
        let daemon = Arc::new(recorded);
        let adapter = PaseoAdapter::new(config, Box::new(Arc::clone(&daemon)), checkpoint)
            .expect("a consistent checkpoint restores");
        Self { daemon, adapter }
    }

    fn fresh(recorded: RecordedPaseo) -> Self {
        Self::build(recorded, PaseoCheckpoint::fresh(1, name(HOST_KEY)))
    }

    /// A fresh plane that can also reach the daemon's MCP facade.
    fn with_facade(recorded: RecordedPaseo, facade: impl PaseoMcp + 'static) -> Self {
        let daemon = Arc::new(recorded);
        let adapter = PaseoAdapter::new(
            config(),
            Box::new(Arc::clone(&daemon)),
            PaseoCheckpoint::fresh(1, name(HOST_KEY)),
        )
        .expect("a consistent checkpoint restores")
        .with_mcp(Box::new(facade));
        Self { daemon, adapter }
    }

    /// A plane with the epic project and the task workspace already prepared.
    async fn prepared(recorded: RecordedPaseo) -> (Self, WorkspaceBindingSnapshot) {
        let plane = Self::fresh(recorded);
        plane
            .adapter
            .prepare_project("cmd-prepare-1", &project_name())
            .await
            .expect("the epic project is prepared");
        let snapshot = plane.prepare_workspace().await.expect("a task workspace");
        (plane, snapshot)
    }

    async fn prepare_workspace(&self) -> RuntimeResult<WorkspaceBindingSnapshot> {
        self.adapter
            .prepare_workspace(&WorkspacePrepareRequest {
                scope: execution_scope(),
                team_run_id: team_run(),
                task_id: task(),
                workspace_binding_id: WorkspaceBindingId::generate(),
                display_name: name("TSW · ASMA-7755 · KON-11"),
                root: root(),
                requested_at: at("2026-08-10T09:00:00Z"),
            })
            .await
            .map(|outcome| outcome.snapshot)
    }

    /// Admit and build one launch for `slot_id` under `agent_run_id`.
    async fn launch_request(
        &self,
        agent_run_id: AgentRunId,
        slot_id: &RoleSlotId,
        workspace: &WorkspaceBindingSnapshot,
    ) -> RuntimeResult<LaunchRequest> {
        self.launch_request_for(agent_run_id, slot_id, workspace, model_rung())
            .await
    }

    async fn launch_request_for(
        &self,
        agent_run_id: AgentRunId,
        slot_id: &RoleSlotId,
        workspace: &WorkspaceBindingSnapshot,
        model_rung: ModelRung,
    ) -> RuntimeResult<LaunchRequest> {
        self.launch_request_for_with_autonomy(
            agent_run_id,
            slot_id,
            workspace,
            model_rung,
            SeatAutonomy::standard(),
        )
        .await
    }

    async fn launch_request_for_with_autonomy(
        &self,
        agent_run_id: AgentRunId,
        slot_id: &RoleSlotId,
        workspace: &WorkspaceBindingSnapshot,
        model_rung: ModelRung,
        autonomy: SeatAutonomy,
    ) -> RuntimeResult<LaunchRequest> {
        let binding_id = RuntimeBindingId::generate();
        let authority = self
            .adapter
            .admit_launch(&AdmissionRequest {
                slot: RoleSlotKey::new(team_run(), slot_id.clone()),
                agent_run_id,
                binding_id,
                replaces: None,
                requested_at: at("2026-08-10T09:00:00Z"),
            })
            .await?
            .into_authority()?;
        Ok(authority.into_request(LaunchParts {
            scope: execution_scope(),
            display_name: name("Implement • KON-19"),
            agent_run_id,
            team_run_id: team_run(),
            role_slot_id: slot_id.clone(),
            task_id: task(),
            binding_id,
            placement: Some(LaunchPlacement::Workspace(workspace.clone())),
            cwd: root(),
            account_profile_id: None,
            prompt: text("bootstrap the role"),
            model_rung,
            context_policy: standard_context_policy(),
            autonomy,
            requested_at: at("2026-08-10T09:00:00Z"),
        }))
    }

    /// Admit an adoption-only recovery for one already-created native.
    async fn recovery_request(
        &self,
        agent_run_id: AgentRunId,
        slot_id: &RoleSlotId,
        workspace: &WorkspaceBindingSnapshot,
        expected_native_id: &str,
    ) -> RuntimeResult<LaunchRequest> {
        let binding_id = RuntimeBindingId::generate();
        let authority = self
            .adapter
            .admit_launch(&AdmissionRequest {
                slot: RoleSlotKey::new(team_run(), slot_id.clone()),
                agent_run_id,
                binding_id,
                replaces: None,
                requested_at: at("2026-08-10T09:00:00Z"),
            })
            .await?
            .into_authority()?;
        Ok(authority.into_recovery_request(
            LaunchParts {
                scope: execution_scope(),
                display_name: name("Implement • KON-19"),
                agent_run_id,
                team_run_id: team_run(),
                role_slot_id: slot_id.clone(),
                task_id: task(),
                binding_id,
                placement: Some(LaunchPlacement::Workspace(workspace.clone())),
                cwd: root(),
                account_profile_id: None,
                prompt: text("bootstrap the role"),
                model_rung: model_rung(),
                context_policy: standard_context_policy(),
                autonomy: kontor_core::spec::SeatAutonomy::standard(),
                requested_at: at("2026-08-10T09:00:00Z"),
            },
            ExternalId::parse(expected_native_id)?,
        ))
    }

    async fn launch(
        &self,
        agent_run_id: AgentRunId,
        slot_id: &RoleSlotId,
        workspace: &WorkspaceBindingSnapshot,
    ) -> RuntimeResult<LaunchOutcome> {
        let request = self
            .launch_request(agent_run_id, slot_id, workspace)
            .await?;
        self.adapter.launch(&request).await
    }
}

/// The whole happy path: prepared plane, one launched Implement seat.
async fn launched() -> (Plane, RuntimeBindingSnapshot) {
    let (plane, workspace) = Plane::prepared(daemon()).await;
    let outcome = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the Implement seat launches");
    (plane, outcome.snapshot)
}

// ---------------------------------------------------------------------------
// Shared contracts
// ---------------------------------------------------------------------------

#[tokio::test]
async fn shared_adapter_contract_holds() {
    let (plane, workspace) = Plane::prepared(daemon()).await;
    let request = plane
        .launch_request(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("admission");
    adapter_contract(&plane.adapter, &request)
        .await
        .expect("the shared adapter contract holds");
}

#[tokio::test]
async fn shared_session_content_contract_holds() {
    let (plane, binding) = launched().await;
    session_content_contract(&plane.adapter, &binding)
        .await
        .expect("the shared session-content contract holds");
}

#[tokio::test]
async fn shared_reconciliation_contract_holds() {
    let (plane, binding) = launched().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    reconciliation_contract(&plane.adapter, &[binding])
        .await
        .expect("the shared reconciliation contract holds");
}

#[tokio::test]
async fn shared_native_ids_are_not_kontor_ids() {
    for native in [PROJECT_ID, WORKSPACE_ID, AGENT_ID, ORCHESTRATOR, EPOCH_RAW] {
        assert_native_id_is_not_a_kontor_id(native);
    }
}

/// A partial-TeamRun recovery is an adoption of one exact, already-created
/// native. The complete census snapshot is bound directly; no CLI launch or
/// prompt is available on this request shape.
#[tokio::test]
async fn adoption_only_launch_binds_exactly_one_existing_native_without_an_effect() {
    let (plane, workspace) = Plane::prepared(daemon()).await;
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    let request = plane
        .recovery_request(
            run(RUN_IMPLEMENT),
            &slot("implement-a"),
            &workspace,
            AGENT_ID,
        )
        .await
        .expect("the exact recovery is admitted");

    let outcome = plane
        .adapter
        .launch(&request)
        .await
        .expect("the one exact live native is adopted");
    assert_eq!(outcome.snapshot.identity().native_id.as_str(), AGENT_ID);
    assert_eq!(
        plane.daemon.count("agent run"),
        0,
        "adoption-only recovery never launches a native"
    );
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        0,
        "and never switches to the provider-native create path"
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        0,
        "the existing seat is not prompted by recovery"
    );
}

/// The expected full-label native is not sufficient when a second live native
/// carries the same TeamRun and role-slot labels. Recovery holds the claim: it
/// neither chooses between the two occupants nor creates or prompts anything.
#[tokio::test]
async fn adoption_only_launch_refuses_a_second_live_native_in_the_same_slot() {
    let mut mixed = v(AGENT_LIST_IMPLEMENT);
    let mut other = mixed["entries"][0].clone();
    other["agent"]["id"] = serde_json::json!("agt_other");
    other["agent"]["labels"][label::AGENT_RUN] = serde_json::json!("kontor-run-other");
    mixed["entries"]
        .as_array_mut()
        .expect("entries")
        .push(other);

    let (plane, workspace) = Plane::prepared(daemon()).await;
    plane.daemon.set_answer_rpc("fetch_agents_request", mixed);
    let request = plane
        .recovery_request(
            run(RUN_IMPLEMENT),
            &slot("implement-a"),
            &workspace,
            AGENT_ID,
        )
        .await
        .expect("the exact recovery is admitted before its census");

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("two live slot occupants make adoption ambiguous");
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "ambiguity holds the claim: {error:?}"
    );
    let retry = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T09:05:00Z"),
        })
        .await;
    let held = match retry {
        Err(_) => true,
        Ok(outcome) => outcome.into_authority().is_err(),
    };
    assert!(held, "the unresolved adoption must retain its launch claim");
    assert_eq!(plane.daemon.count("agent run"), 0);
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 0);
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

/// None, many, wrong-id, terminal, and incomplete are all the same authority
/// answer: the census did not prove the exact existing live native. The claim
/// is held and no create or prompt is attempted.
#[tokio::test]
async fn adoption_only_launch_refuses_every_non_exact_census_without_an_effect() {
    let mut many = v(AGENT_LIST_IMPLEMENT);
    let mut second = many["entries"][0].clone();
    second["agent"]["id"] = serde_json::json!("agt_other");
    many["entries"]
        .as_array_mut()
        .expect("entries")
        .push(second);

    let mut terminal = v(AGENT_LIST_IMPLEMENT);
    terminal["entries"][0]["agent"]["status"] = serde_json::json!("closed");

    let mut incomplete = v(AGENT_LIST_EMPTY);
    incomplete["pageInfo"] = serde_json::json!({ "nextCursor": "cur_next", "hasMore": true });

    let cases = [
        ("zero", v(AGENT_LIST_EMPTY), AGENT_ID),
        ("many", many, AGENT_ID),
        ("mismatch", v(AGENT_LIST_IMPLEMENT), "agt_other"),
        ("terminal", terminal, AGENT_ID),
        ("incomplete", incomplete, AGENT_ID),
    ];
    for (name, census, expected_native_id) in cases {
        let (plane, workspace) = Plane::prepared(daemon()).await;
        plane.daemon.set_answer_rpc("fetch_agents_request", census);
        let request = plane
            .recovery_request(
                run(RUN_IMPLEMENT),
                &slot("implement-a"),
                &workspace,
                expected_native_id,
            )
            .await
            .unwrap_or_else(|error| panic!("{name} recovery admits before census: {error:?}"));
        let error = plane
            .adapter
            .launch(&request)
            .await
            .expect_err("a non-exact census cannot authorize adoption");
        assert!(
            matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
            "{name} holds the claim: {error:?}"
        );
        assert_eq!(plane.daemon.count("agent run"), 0, "{name} must not launch");
        assert_eq!(
            plane.daemon.count("rpc create_agent_request"),
            0,
            "{name} must not create"
        );
        assert_eq!(
            plane.daemon.count("rpc send_agent_message_request"),
            0,
            "{name} must not prompt"
        );
    }
}

// ---------------------------------------------------------------------------
// hierarchy_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn hierarchy_is_one_project_one_workspace_one_agent_per_slot() {
    let (plane, binding) = launched().await;
    let record = plane
        .adapter
        .seat_record(binding.binding_id())
        .expect("the seat records its whole correlation chain");

    assert_eq!(record.project_id.as_str(), PROJECT_ID);
    assert_eq!(record.workspace_id.as_str(), WORKSPACE_ID);
    assert_eq!(record.agent_id.as_str(), AGENT_ID);
    assert_eq!(record.parent_agent_id, None);
    assert_eq!(record.canonical_worktree_cwd, root());
    assert_eq!(record.host_key.as_str(), HOST_KEY);
    assert_eq!(record.jira_epic_key.as_str(), "ASMA-7744");
    assert_eq!(record.plan_item_key.as_str(), "KON-MVP-11");
    assert_eq!(record.team_run_id, team_run());
    assert_eq!(record.role_slot_id, slot("implement-a"));
    assert_eq!(
        record.provider_session_id.as_ref().map(ExternalId::as_str),
        Some("prov_sess_1")
    );

    // One project created, one workspace created, one agent run. The whole
    // acceptance criterion is that these counts stay at one.
    assert_eq!(plane.daemon.count("rpc project.add.request"), 0);
    assert_eq!(plane.daemon.count("workspace create"), 1);
    assert_eq!(plane.daemon.count("agent run"), 1);
}

#[tokio::test]
async fn hierarchy_reuses_one_epic_project_across_two_task_worktrees() {
    let first = Plane::fresh(daemon());
    let outcome = first
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("the epic project is prepared");
    assert_eq!(first.daemon.count("rpc project.add.request"), 0);

    // A second ticket in the same epic is a second plane restored from the same
    // project binding. It creates no project of its own.
    let mut checkpoint = PaseoCheckpoint::fresh(1, name(HOST_KEY));
    checkpoint.project = Some(outcome.binding().clone());
    let second = Plane::build(daemon(), checkpoint);
    let again = second
        .adapter
        .prepare_project("cmd-2", &project_name())
        .await
        .expect("the persisted binding is authoritative");
    assert_eq!(again.binding().project_id, outcome.binding().project_id);
    assert_eq!(second.daemon.count("rpc project.add.request"), 0);
}

#[tokio::test]
async fn hierarchy_role_slot_reconciliation_reuses_an_idle_seat_and_materializes_a_missing_one() {
    let (plane, _) = Plane::prepared(daemon()).await;
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));

    let plans = plane
        .adapter
        .reconcile_role_slots(team_run(), &[slot("implement-a"), slot("qa-a")])
        .await
        .expect("the declared roster reconciles");

    assert!(
        matches!(&plans[0], PaseoSlotPlan::Reuse { agent_id, needs_reload, .. }
            if agent_id.as_str() == AGENT_ID && !needs_reload),
        "an existing seat is reused rather than reported vacant, got {:?}",
        plans[0]
    );
    assert!(
        matches!(&plans[1], PaseoSlotPlan::Materialize { .. }),
        "a seat with no agent is materialized exactly once, got {:?}",
        plans[1]
    );
}

#[tokio::test]
async fn capacity_counts_active_processes_not_persistent_idle_seats() {
    let mut idle_foreign = v(AGENT_LIST_IMPLEMENT);
    idle_foreign["entries"][0]["agent"]["id"] = serde_json::json!("agt_idle_foreign");
    idle_foreign["entries"][0]["agent"]["labels"][label::AGENT_RUN] =
        serde_json::json!("kontor-run-01890000-0000-7000-8000-000000000099");
    idle_foreign["entries"][0]["agent"]["labels"][label::TEAM_RUN] =
        serde_json::json!("kontor-team-01890000-0000-7000-8000-000000000099");
    idle_foreign["entries"][0]["agent"]["labels"][label::ROLE] = serde_json::json!("other-slot");
    idle_foreign["entries"][0]["agent"]["labels"][label::ROLE_SLOT] =
        serde_json::json!("other-slot");
    let recorded = daemon().answering_rpc("fetch_agents_request", idle_foreign);
    let mut runtime_config = config();
    runtime_config.max_concurrent_sessions = 1;
    let plane = Plane::build_with_config(
        recorded,
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
        runtime_config,
    );
    plane
        .adapter
        .prepare_project("capacity-project", &project_name())
        .await
        .expect("the project is prepared");
    let workspace = plane
        .prepare_workspace()
        .await
        .expect("the workspace is prepared");
    let launched = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("one idle persistent seat spends no concurrent execution slot");
    assert_eq!(launched.snapshot.agent_run_id(), run(RUN_IMPLEMENT));
    assert_eq!(plane.daemon.count("agent run"), 1);
}

#[tokio::test]
async fn provider_outage_refuses_before_launch_instead_of_waking_the_seat() {
    let mut runtime_config = config();
    runtime_config
        .unavailable_providers
        .insert("claude".to_owned());
    let plane = Plane::build_with_config(
        daemon(),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
        runtime_config,
    );
    plane
        .adapter
        .prepare_project("provider-outage-project", &project_name())
        .await
        .expect("the project is prepared");
    let workspace = plane
        .prepare_workspace()
        .await
        .expect("the workspace is prepared");
    let refusal = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect_err("an unavailable Claude provider must not be dispatched");
    assert!(matches!(
        refusal,
        RuntimeError::ProviderUnavailable { provider } if provider == "claude"
    ));
    assert_eq!(plane.daemon.count("agent run"), 0);
}

/// A provider outage is the sole exception to persistent idle-seat reuse, and
/// only for the exact provider the native session itself reports. The
/// predecessor is archived in place and its transcript/native id remain the
/// evidence a linked successor will cite.
#[tokio::test]
async fn provider_outage_retires_only_the_exact_idle_provider_seat() {
    let (_, binding) = launched().await;
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_ONE));
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT_IDLE_FINISHED));
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_ARCHIVED_ONLY));
    let mut runtime_config = config();
    runtime_config
        .unavailable_providers
        .insert("claude".to_owned());
    let plane = Plane::build_with_config(
        recorded,
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
        runtime_config,
    );
    assert_eq!(
        plane
            .adapter
            .restore_bindings(std::slice::from_ref(&binding))
            .await
            .expect("the exact idle seat reattests"),
        vec![binding.clone()]
    );

    let mismatch = plane
        .adapter
        .retire_unavailable_provider(&binding, "codex", at("2026-08-20T05:00:00Z"))
        .await
        .expect_err("another provider cannot authorize this retirement");
    assert!(matches!(
        mismatch,
        RuntimeError::ReplacementNotEvidenced { .. }
    ));
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 0);

    let mut foreign = v(AGENT_IDLE_FINISHED);
    foreign["agent"]["labels"][label::AGENT_RUN] =
        serde_json::json!("kontor-run-01890000-0000-7000-8000-000000000099");
    plane.daemon.set_answer_rpc("fetch_agent_request", foreign);
    let foreign = plane
        .adapter
        .retire_unavailable_provider(&binding, "claude", at("2026-08-20T05:00:30Z"))
        .await
        .expect_err("a recycled native id cannot retire another run's session");
    assert_eq!(foreign, RuntimeError::CorrelationFailed);
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 0);
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_IDLE_FINISHED));

    let retired = plane
        .adapter
        .retire_unavailable_provider(&binding, "claude", at("2026-08-20T05:01:00Z"))
        .await
        .expect("the configured unavailable provider retires the exact idle seat");
    assert_eq!(
        closes(&plane.adapter, &retired, &binding).await,
        Some(TerminalOutcome::Cancelled)
    );
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
}

#[tokio::test]
async fn hierarchy_two_live_agents_in_one_slot_block_rather_than_pick_one() {
    let (plane, _) = Plane::prepared(daemon()).await;
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_DUPLICATE_SLOT));

    let plans = plane
        .adapter
        .reconcile_role_slots(team_run(), &[slot("implement-a")])
        .await
        .expect("the census is taken");
    assert!(
        matches!(&plans[0], PaseoSlotPlan::Blocked { .. }),
        "two live agents for one seat is divergence, not a choice, got {:?}",
        plans[0]
    );
}

#[tokio::test]
async fn hierarchy_an_archived_agent_leaves_its_slot_vacant() {
    let (plane, _) = Plane::prepared(daemon()).await;
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_ARCHIVED_ONLY));
    let plans = plane
        .adapter
        .reconcile_role_slots(team_run(), &[slot("implement-a")])
        .await
        .expect("the census is taken");
    assert!(matches!(&plans[0], PaseoSlotPlan::Materialize { .. }));
}

// ---------------------------------------------------------------------------
// preparation_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn preparation_is_idempotent_and_creates_nothing_on_replay() {
    let (plane, first) = Plane::prepared(daemon()).await;
    assert_eq!(plane.daemon.count("workspace create"), 1);

    plane.daemon.take_calls();
    let again = plane
        .prepare_workspace()
        .await
        .expect("a repeated preparation returns the original binding");
    assert_eq!(again, first);
    // The capability probe still runs — an operation the runtime no longer
    // declares must be refused rather than answered from a cache — but nothing
    // that touches a workspace does.
    assert!(
        plane.daemon.mutations().is_empty(),
        "a replayed preparation creates nothing, got {:?}",
        plane.daemon.mutations()
    );
    assert!(
        !plane
            .daemon
            .calls()
            .iter()
            .any(|call| call.contains("workspace")),
        "a replayed preparation is answered from state, got {:?}",
        plane.daemon.calls()
    );
}

#[tokio::test]
async fn preparation_reuses_an_existing_workspace_without_creating_one() {
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let (plane, snapshot) = Plane::prepared(recorded).await;

    assert_eq!(
        snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID,
        "the existing workspace is bound"
    );
    assert_eq!(
        plane.daemon.count("workspace create"),
        0,
        "an exact (project, canonical cwd) match is reused, never duplicated"
    );
}

// ---------------------------------------------------------------------------
// OpenCode delivery: one create, gated on an applied-policy acknowledgement
// ---------------------------------------------------------------------------

/// A daemon that advertises `providerOptionsApplied`.
fn opencode_capable_daemon() -> RecordedPaseo {
    let mut identity = v(SERVER_INFO);
    identity["features"]["providerOptionsApplied"] = serde_json::json!(true);
    daemon().announcing(&identity)
}

fn opencode_rung() -> ModelRung {
    ModelRung {
        provider: ProviderRef("opencode".to_owned()),
        model: ModelRef("deepseek/deepseek-v4-flash".to_owned()),
        effort: None,
    }
}

/// The message id the create is built with, derived from the launch.
fn first_turn_id(_agent_run_id: AgentRunId, binding_id: RuntimeBindingId) -> String {
    binding_id.to_string()
}

/// The launch-intent digest this launch will carry, derived independently of the
/// adapter from the same inputs it is given.
fn expected_intent(
    binding: RuntimeBindingId,
    run: AgentRunId,
    autonomy: SeatAutonomy,
    role_slot_id: &str,
    title: &str,
    prompt: &str,
) -> String {
    let posture = kontor_runtime_paseo::render_posture("opencode", autonomy, &[])
        .expect("opencode expresses this posture");
    let client_message_id = first_turn_id(run, binding);
    let mut config = serde_json::json!({
        "provider": "opencode",
        "cwd": CWD,
        "model": "deepseek/deepseek-v4-flash",
        "title": title,
    });
    config["modeId"] = serde_json::json!(posture.mode.expect("a mode"));
    config["providerOptions"] =
        serde_json::json!({ "permission": posture.permission.expect("a block") });
    // The digest covers the whole message, in the envelope the daemon is sent:
    // `initialPrompt` and `clientMessageId` are siblings of `config`.
    let message = serde_json::json!({
        "workspaceId": WORKSPACE_ID,
        "config": config,
        "initialPrompt": prompt,
        "clientMessageId": client_message_id,
    });
    kontor_runtime_paseo::LaunchIntent {
        binding_id: &binding.to_string(),
        agent_run_id: &run.to_string(),
        workspace_id: WORKSPACE_ID,
        role_slot_id,
        config: &message,
        prompt,
        client_message_id: &client_message_id,
    }
    .digest()
    .to_string()
}

/// The intent for the standard single-seat launch below.
fn standard_intent(binding: RuntimeBindingId, run: AgentRunId) -> String {
    expected_intent(
        binding,
        run,
        SeatAutonomy::Bounded,
        "implement-a",
        "Implement • KON-19",
        "bootstrap the role",
    )
}

/// The agent the daemon reports for a created OpenCode seat.
///
/// `applied` is the per-agent acknowledgement: `Some(true)` is the only value a
/// launch may bind on, `Some(false)` the daemon saying it did not apply the
/// policy, and `None` a daemon that does not answer.
fn opencode_agent(intent: &str, applied: Option<bool>, archived: bool) -> serde_json::Value {
    let mut agent = v(AGENT);
    let body = agent["agent"].as_object_mut().expect("an agent object");
    body.insert("provider".to_owned(), serde_json::json!("opencode"));
    body.insert(
        "model".to_owned(),
        serde_json::json!("deepseek/deepseek-v4-flash"),
    );
    body.insert("currentModeId".to_owned(), serde_json::json!("build"));
    if let Some(applied) = applied {
        body.insert(
            "providerOptionsApplied".to_owned(),
            serde_json::json!(applied),
        );
    }
    if archived {
        body.insert(
            "archivedAt".to_owned(),
            serde_json::json!("2026-08-10T09:00:00.000Z"),
        );
    }
    let labels = body
        .get_mut("labels")
        .and_then(serde_json::Value::as_object_mut)
        .expect("labels");
    labels.insert("kontor.launch_intent".to_owned(), serde_json::json!(intent));
    agent
}

/// The prompt the standard launch's create sends as its first turn.
const FIRST_TURN_PROMPT: &str = "bootstrap the role";

/// A canonical timeline page for the recovery scan.
///
/// `client_message_id` present means the launch's original first turn, with
/// the exact prompt its create sent, is provably on the agent; `None` means
/// the page carries somebody else's turn instead.
fn first_turn_page(client_message_id: Option<&str>) -> serde_json::Value {
    let mut page = v(TIMELINE_MESSAGE_LANDED);
    let item = &mut page["entries"][0]["item"];
    match client_message_id {
        Some(id) => {
            item["clientMessageId"] = serde_json::json!(id);
            item["text"] = serde_json::json!(FIRST_TURN_PROMPT);
        }
        None => item["clientMessageId"] = serde_json::json!("some-other-turn"),
    }
    page["hasOlder"] = serde_json::json!(false);
    page["gap"] = serde_json::json!(false);
    page
}

/// One canonical entry at native sequence `seq`: an item of `item_type`
/// carrying `id` and `text` when given.
fn canonical_entry(
    seq: u64,
    item_type: &str,
    id: Option<&str>,
    text: Option<&str>,
) -> serde_json::Value {
    let mut entry = v(TIMELINE_MESSAGE_LANDED)["entries"][0].clone();
    entry["item"] = serde_json::json!({ "type": item_type });
    if let Some(id) = id {
        entry["item"]["clientMessageId"] = serde_json::json!(id);
    }
    if let Some(text) = text {
        entry["item"]["text"] = serde_json::json!(text);
    }
    entry["seqStart"] = serde_json::json!(seq);
    entry["seqEnd"] = serde_json::json!(seq);
    entry["sourceSeqRanges"] = serde_json::json!([{ "startSeq": seq, "endSeq": seq }]);
    entry
}

/// A user turn at `seq` under `id`, with `text` when given.
fn user_turn(seq: u64, id: &str, text: Option<&str>) -> serde_json::Value {
    canonical_entry(seq, "user_message", Some(id), text)
}

/// An assistant reply at `seq`: a non-user item, never a turn.
fn reply(seq: u64) -> serde_json::Value {
    canonical_entry(seq, "assistant_message", None, Some("synthetic reply"))
}

/// A canonical page read `direction` holding `entries`, ascending and
/// nonempty, its cursors at their first and last sequence, with older content
/// before it when `has_older`.
fn canonical_page(
    direction: &str,
    entries: &[serde_json::Value],
    has_older: bool,
) -> serde_json::Value {
    let mut page = first_turn_page(None);
    let epoch = page["epoch"].clone();
    let at = |entry: Option<&serde_json::Value>| serde_json::json!({ "epoch": epoch, "seq": entry.map(|entry| entry["seqStart"].clone()) });
    page["direction"] = serde_json::json!(direction);
    page["startCursor"] = at(entries.first());
    page["endCursor"] = at(entries.last());
    page["entries"] = serde_json::json!(entries);
    page["hasOlder"] = serde_json::json!(has_older);
    page
}

/// Serve `pages` to the recovery walk in read order, the last one standing.
fn serve_timeline(plane: &Plane, pages: &[serde_json::Value]) {
    if let Some((last, earlier)) = pages.split_last() {
        for page in earlier {
            plane
                .daemon
                .queue_answer_rpc("fetch_agent_timeline_request", page.clone());
        }
        plane
            .daemon
            .set_answer_rpc("fetch_agent_timeline_request", last.clone());
    }
}

/// The `create_agent_request` answer for a created seat.
fn created_answer(agent: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "status": "agent_created", "agent": agent["agent"] })
}

/// The slot census answer listing exactly `agents`.
fn listing(agents: &[&serde_json::Value]) -> serde_json::Value {
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] = agents
        .iter()
        .map(|agent| serde_json::json!({ "agent": agent["agent"] }))
        .collect();
    listed
}

/// A second admission for the standard slot, for another run: whether it is
/// granted an authority, or the refusal itself.
async fn readmission(plane: &Plane) -> Result<bool, RuntimeError> {
    let outcome = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T09:05:00Z"),
        })
        .await?;
    Ok(outcome.into_authority().is_ok())
}

/// Whether a second admission for the standard slot is refused because a
/// launch into it is still in flight, so the claim of an unresolved launch is
/// still held. Any other answer, an unrelated refusal included, is not.
async fn slot_is_held(plane: &Plane) -> bool {
    matches!(
        readmission(plane).await,
        Err(RuntimeError::SlotAlreadyAdmitted { rule }) if rule.contains("already in flight")
    )
}

/// A launch whose own frame seat may exist unbound held exactly its claim: it
/// refused with that unknown, the checkpoint keeps only this launch's claim by
/// slot, run and binding with nothing bound or occupied for it, and only then
/// is a second admission refused as in flight.
async fn assert_unbound_claim_held(
    plane: &Plane,
    error: &RuntimeError,
    agent_run_id: AgentRunId,
    binding_id: RuntimeBindingId,
    case: &str,
) {
    assert_claim_held(
        plane,
        error,
        "exists unbound",
        agent_run_id,
        binding_id,
        case,
    )
    .await;
}

/// A launch held exactly its claim under the unknown naming `rule_part`: the
/// checkpoint keeps only this launch's claim by slot, run and binding with
/// nothing bound or occupied for it, and only then is a second admission
/// refused as in flight.
async fn assert_claim_held(
    plane: &Plane,
    error: &RuntimeError,
    rule_part: &str,
    agent_run_id: AgentRunId,
    binding_id: RuntimeBindingId,
    case: &str,
) {
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains(rule_part)),
        "{case}: held as unknown: {error:?}"
    );
    let checkpoint = plane.adapter.checkpoint();
    assert!(
        matches!(checkpoint.claims.as_slice(), [claim]
            if claim.slot == RoleSlotKey::new(team_run(), slot("implement-a"))
                && claim.agent_run_id == agent_run_id
                && claim.binding_id == binding_id),
        "{case}: exactly this launch's claim: {:?}",
        checkpoint.claims
    );
    assert!(
        !checkpoint
            .bindings
            .iter()
            .any(|snapshot| snapshot.agent_run_id() == agent_run_id),
        "{case}: nothing was bound"
    );
    assert!(checkpoint.seats.is_empty(), "{case}: no seat was occupied");
    assert!(
        slot_is_held(plane).await,
        "{case}: a second admission is refused as in flight"
    );
}

/// The launch's claim became its bound seat.
fn assert_claim_bound(plane: &Plane, agent_run_id: AgentRunId, case: &str) {
    let checkpoint = plane.adapter.checkpoint();
    assert!(
        checkpoint.claims.is_empty(),
        "{case}: no claim is left in flight"
    );
    assert!(
        checkpoint
            .bindings
            .iter()
            .any(|snapshot| snapshot.agent_run_id() == agent_run_id),
        "{case}: the run is bound"
    );
}

/// No create, prompt or compensation reached the daemon.
fn assert_no_effect(plane: &Plane, case: &str) {
    for rpc in [
        "rpc create_agent_request",
        "rpc agent.create.request",
        "rpc send_agent_message_request",
        "rpc archive_agent_request",
    ] {
        assert_eq!(
            plane.daemon.count(rpc),
            0,
            "{case}: {rpc} after {:?}",
            plane.daemon.calls()
        );
    }
}

/// Build one OpenCode launch request against a plane.
async fn opencode_launch_in_slot(
    plane: &Plane,
    workspace: &WorkspaceBindingSnapshot,
    role_slot_id: &str,
    title: &str,
    agent_run_id: AgentRunId,
) -> (LaunchRequest, RuntimeBindingId, AgentRunId) {
    let binding_id = RuntimeBindingId::generate();
    let authority = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot(role_slot_id)),
            agent_run_id,
            binding_id,
            replaces: None,
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("admission")
        .into_authority()
        .expect("an authority");
    let request = authority.into_request(LaunchParts {
        scope: execution_scope(),
        display_name: name(title),
        agent_run_id,
        team_run_id: team_run(),
        role_slot_id: slot(role_slot_id),
        task_id: task(),
        binding_id,
        placement: Some(LaunchPlacement::Workspace(workspace.clone())),
        cwd: root(),
        account_profile_id: None,
        prompt: text("bootstrap the role"),
        model_rung: opencode_rung(),
        context_policy: standard_context_policy(),
        autonomy: SeatAutonomy::Bounded,
        requested_at: at("2026-08-10T09:00:00Z"),
    });
    (request, binding_id, agent_run_id)
}

async fn opencode_launch(
    plane: &Plane,
    workspace: &WorkspaceBindingSnapshot,
) -> (LaunchRequest, RuntimeBindingId, AgentRunId) {
    opencode_launch_in_slot(
        plane,
        workspace,
        "implement-a",
        "Implement • KON-19",
        run(RUN_IMPLEMENT),
    )
    .await
}

/// Every RPC a passive read of a recorded attempt must never send.
const RECOVERY_EFFECTS: [&str; 6] = [
    "rpc create_agent_request",
    "rpc agent.create.request",
    "rpc send_agent_message_request",
    "rpc archive_agent_request",
    "rpc agent.timeline.set_subscription.request",
    "rpc creation.subscribe.request",
];

/// `request` launched through a recording gate that refuses when `refuse`,
/// with every attempt the gate was handed and whether no create had been sent
/// when it was.
async fn launch_recording(
    plane: &Plane,
    request: &LaunchRequest,
    refuse: bool,
) -> (
    RuntimeResult<LaunchOutcome>,
    Vec<(kontor_runtime::adapter::LaunchAttempt, bool)>,
) {
    use kontor_runtime::adapter::{LaunchAttempt, LaunchAttemptGate};
    let daemon = Arc::clone(&plane.daemon);
    let seen = std::sync::Mutex::new(Vec::new());
    let outcome = {
        let gate = |attempt: &LaunchAttempt| -> RuntimeResult<()> {
            let unsent = daemon.count("rpc create_agent_request") == 0
                && daemon.count("rpc agent.create.request") == 0;
            seen.lock()
                .expect("the gate record")
                .push((attempt.clone(), unsent));
            if refuse {
                return Err(RuntimeError::DeliveryConfirmationUnknown {
                    rule: "the test gate refuses this attempt",
                });
            }
            Ok(())
        };
        let gate: &LaunchAttemptGate<'_> = &gate;
        plane.adapter.launch_attempt(request, Some(gate)).await
    };
    (outcome, seen.into_inner().expect("the gate record"))
}

/// A recorded attempt that `cold` reads back stays unresolved, with no effect.
async fn assert_recovery_held(
    cold: &PaseoAdapter,
    daemon: &RecordedPaseo,
    attempt: &kontor_runtime::adapter::LaunchAttempt,
    agent_run_id: AgentRunId,
    case: &str,
) {
    let before = RECOVERY_EFFECTS.map(|rpc| daemon.count(rpc));
    let read = cold
        .lookup_launch_attempt(team_run(), agent_run_id, &slot("implement-a"), attempt)
        .await;
    assert!(
        read.is_err(),
        "{case}: an unproved attempt stays unresolved, not {read:?}"
    );
    assert_eq!(
        RECOVERY_EFFECTS.map(|rpc| daemon.count(rpc)),
        before,
        "{case}: a passive read makes no effect"
    );
}

/// Every grant a server identity carries, withdrawn: each list of names is
/// emptied and each flag cleared.
fn withdraw_grants(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) if items.iter().all(serde_json::Value::is_string) => {
            items.clear();
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(withdraw_grants),
        serde_json::Value::Object(fields) => fields.values_mut().for_each(withdraw_grants),
        serde_json::Value::Bool(flag) => *flag = false,
        _ => {}
    }
}

#[test]
fn a_launch_attempt_correlation_round_trips_only_in_canonical_form() {
    use kontor_core::id::ContentHash;
    use kontor_runtime::adapter::LaunchAttempt;

    let longest = LaunchAttempt {
        binding_id: RuntimeBindingId::generate(),
        keyed: true,
        generation: u64::MAX,
        intent_digest: ContentHash::of(b"intent"),
        prompt_digest: ContentHash::of(b"prompt"),
        context_digest: ContentHash::of(b"context"),
    };
    let shortest = LaunchAttempt {
        keyed: false,
        generation: 0,
        ..longest.clone()
    };
    for attempt in [&longest, &shortest] {
        let correlation = attempt.to_correlation().expect("every attempt encodes");
        assert!(
            correlation.as_str().len() <= 256,
            "{}",
            correlation.as_str()
        );
        assert_eq!(
            LaunchAttempt::from_correlation(&correlation).as_ref(),
            Some(attempt)
        );
    }
    let encoded = longest
        .to_correlation()
        .expect("the longest attempt encodes");
    let parts: Vec<String> = encoded.as_str().split('.').map(str::to_owned).collect();
    let replaced = |index: usize, with: &str| {
        let mut changed = parts.clone();
        changed[index] = with.to_owned();
        changed.join(".")
    };
    let mut malformed = vec![
        replaced(0, "la2"),
        replaced(1, "not-a-binding"),
        replaced(2, "2"),
        replaced(2, ""),
        replaced(3, "0ffffffffffffffff"),
        replaced(3, "+ffffffffffffffff"),
        replaced(3, "FFFFFFFFFFFFFFFF"),
        replaced(3, "10000000000000000"),
        replaced(3, ""),
        replaced(4, &"a".repeat(63)),
        replaced(5, &"A".repeat(64)),
        replaced(6, ""),
        format!("{}.0", encoded.as_str()),
        parts[..6].join("."),
    ];
    let upper = parts[1].to_uppercase();
    if upper != parts[1] {
        malformed.push(replaced(1, &upper));
    }
    for (case, text) in malformed.iter().enumerate() {
        if let Ok(correlation) = ExternalId::parse(text) {
            assert_eq!(
                LaunchAttempt::from_correlation(&correlation),
                None,
                "case {case}: {text}"
            );
        }
    }
}

#[tokio::test]
async fn a_recording_gate_fixes_the_exact_attempt_before_its_one_create() {
    use kontor_core::id::ContentHash;
    use kontor_runtime::adapter::LaunchAttempt;

    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    plane
        .daemon
        .set_answer_rpc("create_agent_request", created_answer(&agent));

    let (outcome, seen) = launch_recording(&plane, &request, false).await;
    outcome.expect("a recorded healthy attempt launches and binds exactly as before");
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
    let [(attempt, true)] = seen.as_slice() else {
        panic!("one attempt, recorded before its create: {seen:?}");
    };
    assert_eq!(attempt.binding_id, binding_id);
    assert!(!attempt.keyed, "an unkeyed create is recorded as unkeyed");
    assert_eq!(attempt.intent_digest.to_string(), intent);
    assert_eq!(
        attempt.prompt_digest,
        ContentHash::of(FIRST_TURN_PROMPT.as_bytes())
    );
    let correlation = attempt.to_correlation().expect("the attempt encodes");
    assert_eq!(
        LaunchAttempt::from_correlation(&correlation).as_ref(),
        Some(attempt)
    );
}

#[tokio::test]
async fn a_refusing_gate_sends_nothing_and_keeps_the_claim() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;

    let (outcome, seen) = launch_recording(&plane, &request, true).await;
    let error = outcome.expect_err("a refused attempt is not sent");
    assert_eq!(seen.len(), 1);
    assert_no_effect(&plane, "a refused attempt");
    // Any hold wording will do; the claim itself must be exactly this launch's.
    assert_claim_held(
        &plane,
        &error,
        "",
        agent_run_id,
        binding_id,
        "a refused attempt",
    )
    .await;
}

#[tokio::test]
async fn a_cold_adapter_proves_a_recorded_attempt_passively_or_holds_it() {
    use kontor_core::id::ContentHash;
    use kontor_runtime::adapter::LaunchAttempt;

    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    plane.daemon.lose_next_rpc("create_agent_request");
    let (outcome, seen) = launch_recording(&plane, &request, false).await;
    let error = outcome.expect_err("a recorded attempt whose create answer was lost is unresolved");
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
    assert_claim_held(
        &plane,
        &error,
        "",
        agent_run_id,
        binding_id,
        "a lost create answer",
    )
    .await;
    let [(attempt, true)] = seen.as_slice() else {
        panic!("one attempt, recorded before its create: {seen:?}");
    };
    let attempt = attempt.clone();

    // The process dies: a cold adapter over the same recorded plane, with an
    // empty checkpoint of another generation and no binding restored.
    let Plane { daemon, adapter } = plane;
    drop(adapter);
    let cold = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&daemon)),
        PaseoCheckpoint::fresh(2, name(HOST_KEY)),
    )
    .expect("an empty checkpoint restores");
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    let turn = first_turn_page(Some(&first_turn_id(agent_run_id, binding_id)));
    daemon.set_answer_rpc("fetch_agents_request", listing(&[&agent]));
    daemon.set_answer_rpc("fetch_agent_timeline_request", turn.clone());
    let role = slot("implement-a");

    let before = RECOVERY_EFFECTS.map(|rpc| daemon.count(rpc));
    let identity = cold
        .lookup_launch_attempt(team_run(), agent_run_id, &role, &attempt)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "the exact recorded native is proved: {error:?} after {:?}",
                daemon.calls()
            )
        });
    assert_eq!(identity.native_id.as_str(), AGENT_ID);
    assert_eq!(
        identity.generation, attempt.generation,
        "the original generation, not the cold one"
    );
    assert_eq!(
        RECOVERY_EFFECTS.map(|rpc| daemon.count(rpc)),
        before,
        "a passive read makes no effect"
    );

    daemon.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    assert_recovery_held(
        &cold,
        &daemon,
        &attempt,
        agent_run_id,
        "no native on the plane",
    )
    .await;
    let archived = opencode_agent(&intent, Some(true), true);
    let mut twin = agent.clone();
    twin["agent"]["id"] = serde_json::json!("agent-recorded-twin");
    let mut moved = agent.clone();
    moved["agent"]["cwd"] = serde_json::json!("/elsewhere/kontor-worktree");
    for (case, listed) in [
        ("an archived native", listing(&[&archived])),
        ("an extra native in the slot", listing(&[&agent, &twin])),
        ("a native outside the pinned worktree", listing(&[&moved])),
    ] {
        daemon.set_answer_rpc("fetch_agents_request", listed);
        assert_recovery_held(&cold, &daemon, &attempt, agent_run_id, case).await;
    }
    daemon.set_answer_rpc("fetch_agents_request", listing(&[&agent]));

    let mut changed = turn.clone();
    changed["entries"][0]["item"]["text"] = serde_json::json!("a different first prompt");
    daemon.set_answer_rpc("fetch_agent_timeline_request", changed);
    assert_recovery_held(
        &cold,
        &daemon,
        &attempt,
        agent_run_id,
        "a changed first-turn body",
    )
    .await;
    daemon.set_answer_rpc("fetch_agent_timeline_request", turn.clone());

    for (case, placed) in [
        ("a workspace in another folder", WORKSPACE_OTHER_CWD),
        ("a root or plain local workspace", WORKSPACE_ROOT_LOCAL),
        ("a workspace of another project", WORKSPACE_OTHER_PROJECT),
        ("a worktree Paseo provisioned itself", WORKSPACE_PASEO_OWNED),
    ] {
        daemon.set_answer_rpc("fetch_workspaces_request", v(placed));
        assert_recovery_held(&cold, &daemon, &attempt, agent_run_id, case).await;
    }
    daemon.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_ONE));

    for (case, recorded) in [
        (
            "a keyed record of an unkeyed native",
            LaunchAttempt {
                keyed: true,
                ..attempt.clone()
            },
        ),
        (
            "another launch intent",
            LaunchAttempt {
                intent_digest: ContentHash::of(b"another intent"),
                ..attempt.clone()
            },
        ),
        (
            "another first prompt",
            LaunchAttempt {
                prompt_digest: ContentHash::of(b"another prompt"),
                ..attempt.clone()
            },
        ),
        (
            "another generation",
            LaunchAttempt {
                generation: attempt.generation + 1,
                ..attempt.clone()
            },
        ),
        (
            "another placement context",
            LaunchAttempt {
                context_digest: ContentHash::of(b"another context"),
                ..attempt.clone()
            },
        ),
        (
            "another binding",
            LaunchAttempt {
                binding_id: RuntimeBindingId::generate(),
                ..attempt.clone()
            },
        ),
    ] {
        assert_recovery_held(&cold, &daemon, &recorded, agent_run_id, case).await;
    }

    // Nothing was bound or learned: the exact record still proves the same native.
    let again = cold
        .lookup_launch_attempt(team_run(), agent_run_id, &role, &attempt)
        .await
        .expect("a passive read leaves nothing behind");
    assert_eq!(again, identity);

    let mut withdrawn = v(SERVER_INFO);
    withdraw_grants(&mut withdrawn);
    let unread = Plane::build(
        opencode_capable_daemon().announcing(&withdrawn),
        PaseoCheckpoint::fresh(2, name(HOST_KEY)),
    );
    unread
        .daemon
        .set_answer_rpc("fetch_agents_request", listing(&[&agent]));
    unread
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", turn);
    let refused = unread
        .adapter
        .lookup_launch_attempt(team_run(), agent_run_id, &role, &attempt)
        .await;
    assert!(refused.is_err(), "no read grant, no proof: {refused:?}");
    assert_eq!(
        unread.daemon.count("rpc fetch_agents_request"),
        0,
        "no native is asked about without a read grant"
    );
}

/// An OpenCode delivery launch on a daemon that does not advertise
/// `providerOptionsApplied` is refused before **any** native call.
///
/// The feature is the whole gate, and deliberately not a version: Kontor shipped
/// a version-gated path once whose permission the daemon validated, persisted and
/// dropped. A daemon that will not assert the capability is refused however new
/// it is — having created nothing, messaged nothing, archived nothing, and
/// written nothing into the worktree.
#[tokio::test]
async fn an_opencode_delivery_launch_is_refused_with_no_native_effect() {
    let repository = temporary_repository();
    let branch = "feat/ASMA-9001-posture-readback";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let readback = workspace_readback_at(WORKSPACE_LIST_ONE, &worktree_root, branch);

    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let recorded = Arc::new(
        recorded
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", readback),
    );
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-posture-readback", &project_name())
        .await
        .expect("the epic project is prepared");

    let task_scope = TaskScope {
        task_id: task(),
        external_issue_key: external("ASMA-9001"),
        short_code: Some(external("OP-20")),
        worktree: WorkspaceRoot::parse(worktree.to_str().expect("UTF-8"))
            .expect("the declared worktree"),
    };
    let workspace = adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: ExecutionScope::for_task(epic_scope(), task_scope.clone()),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • ASMA-9001 • OP-20"),
            root: task_scope.worktree.clone(),
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("the task worktree is prepared")
        .snapshot;

    let agent_run_id = run(RUN_IMPLEMENT);
    let binding_id = RuntimeBindingId::generate();
    let authority = adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id,
            binding_id,
            replaces: None,
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("admission")
        .into_authority()
        .expect("an authority");
    let request = authority.into_request(LaunchParts {
        scope: ExecutionScope::for_task(epic_scope(), task_scope.clone()),
        display_name: name("Implement • OP-20"),
        agent_run_id,
        team_run_id: team_run(),
        role_slot_id: slot("implement-a"),
        task_id: task(),
        binding_id,
        placement: Some(LaunchPlacement::Workspace(workspace)),
        cwd: task_scope.worktree.clone(),
        account_profile_id: None,
        prompt: text("bootstrap the role"),
        model_rung: ModelRung {
            provider: ProviderRef("opencode".to_owned()),
            model: ModelRef("deepseek/deepseek-v4-flash".to_owned()),
            effort: None,
        },
        context_policy: standard_context_policy(),
        autonomy: kontor_core::spec::SeatAutonomy::Bounded,
        requested_at: at("2026-08-10T09:00:00Z"),
    });

    // Measured across the launch alone: the workspace above is this test's own
    // setup, not something the refused launch created.
    //
    // The invariant is **zero native effects**, not zero calls. Reads are
    // legitimate on this path — the daemon's own `provider diagnostic` is one —
    // and the claim being pinned is that nothing was *created*. Here the refusal
    // lands before even that read, so the count is unchanged as well.
    let before = recorded.calls();
    let error = adapter
        .launch(&request)
        .await
        .expect_err("a posture that cannot be carried must not spawn a seat");
    // The *reason* matters: this must be the capability gate, not some later
    // refusal that happens to land first. Without naming it, deleting the gate
    // would leave something else refusing and this test still green.
    match error {
        RuntimeError::LaunchNotAdmitted { rule } => assert!(
            rule.contains("providerOptionsApplied"),
            "refused for the advertised capability, not incidentally: {rule}"
        ),
        other => panic!("refused as an admission failure, typed: {other:?}"),
    }
    let after = recorded.calls();
    assert_eq!(
        recorded.count("agent run"),
        0,
        "no seat was spawned on the refused launch"
    );
    for effectful in [
        "agent run",
        "create_agent_request",
        "send_agent_message_request",
        "archive_agent_request",
        "workspace create",
        "project add",
    ] {
        assert_eq!(
            after.iter().filter(|call| call.contains(effectful)).count(),
            before
                .iter()
                .filter(|call| call.contains(effectful))
                .count(),
            "the refused launch created nothing: `{effectful}`"
        );
    }
    assert_eq!(
        after.len(),
        before.len(),
        "and on this branch it read nothing either: {:?}",
        &after[before.len().min(after.len())..]
    );
    // And it writes nothing into the worktree: no seat configuration is composed
    // for OpenCode on any path.
    assert!(
        !worktree.join(".opencode").exists() && !worktree.join("opencode.json").exists(),
        "an OpenCode launch leaves the worktree untouched"
    );
    let exclude = worktree.join(".git");
    if exclude.is_file() {
        let contents = std::fs::read_to_string(&exclude).unwrap_or_default();
        assert!(
            !contents.contains("opencode"),
            "and adds no git exclude entry"
        );
    }
}

/// The whole path: one create carrying everything, one binding, no second effect.
#[tokio::test]
async fn an_opencode_delivery_is_one_create_and_one_binding() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    plane
        .daemon
        .set_answer_rpc("create_agent_request", created_answer(&agent));

    plane
        .adapter
        .launch(&request)
        .await
        .expect("an applied posture is what a delivery seat binds on");

    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
    assert_eq!(
        plane.daemon.count("agent run"),
        0,
        "OpenCode never goes through the CLI create"
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        0,
        "the prompt rides on the create; a separate turn is a second effect"
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_request"),
        0,
        "the create's own snapshot is what the seat is judged from"
    );
    assert_eq!(plane.daemon.count("rpc archive_agent_request"), 0);

    // Everything the seat needs is on that one request.
    let sent = plane.daemon.sent_messages("create_agent_request");
    let [create] = sent.as_slice() else {
        panic!("exactly one create was sent: {sent:?}")
    };
    assert!(
        create["config"]["providerOptions"]["permission"].is_object(),
        "the permission travels on the create: {create}"
    );
    // In the envelope the live daemon is sent: siblings of `config`, exactly
    // where `PaseoRpc::agent_create` already puts them.
    assert_eq!(create["initialPrompt"], "bootstrap the role");
    assert_eq!(
        create["clientMessageId"],
        first_turn_id(agent_run_id, binding_id),
        "the message id is derived from the launch, so a retry asks about the same turn"
    );
    assert_eq!(create["labels"]["kontor.launch_intent"], intent);
    assert_eq!(
        create["type"], "create_agent_request",
        "and it is the request type whose answer this adapter correlates"
    );
}

/// A daemon that does not answer the applied question refuses the launch, and
/// the seat it made is archived and read back terminal.
#[tokio::test]
async fn a_missing_applied_acknowledgement_refuses_and_compensates() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    // Created, but the snapshot carries no `providerOptionsApplied` at all.
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        created_answer(&opencode_agent(&intent, None, false)),
    );
    plane.daemon.set_answer_rpc(
        "archive_agent_request",
        serde_json::json!({ "status": "agent_archived" }),
    );
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", opencode_agent(&intent, None, true));

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an unproved posture is never bound");

    assert!(
        matches!(&error, RuntimeError::LaunchNotAdmitted { rule } if rule.contains("providerOptionsApplied")),
        "refused for the missing acknowledgement: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc archive_agent_request"),
        1,
        "the seat that could not be proved was archived"
    );
}

/// A daemon that says it did *not* apply the policy is refused just as hard.
#[tokio::test]
async fn a_false_applied_acknowledgement_refuses_and_compensates() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        created_answer(&opencode_agent(&intent, Some(false), false)),
    );
    plane.daemon.set_answer_rpc(
        "archive_agent_request",
        serde_json::json!({ "status": "agent_archived" }),
    );
    plane.daemon.set_answer_rpc(
        "fetch_agent_request",
        opencode_agent(&intent, Some(false), true),
    );

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("`false` is the daemon saying the policy did not apply");
    assert!(
        matches!(&error, RuntimeError::LaunchNotAdmitted { rule } if rule.contains("providerOptionsApplied")),
        "{error:?}"
    );
    assert_eq!(plane.daemon.count("rpc archive_agent_request"), 1);
}

/// An archive whose effect cannot be confirmed leaves the seat recoverable and
/// says so, rather than reporting a cleanup that may not have happened.
#[tokio::test]
async fn an_unconfirmed_compensation_refuses_recoverably() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        created_answer(&opencode_agent(&intent, Some(false), false)),
    );
    plane.daemon.set_answer_rpc(
        "archive_agent_request",
        serde_json::json!({ "status": "agent_archived" }),
    );
    // The readback still reports a live agent: the archive did not take, or
    // cannot be shown to have taken.
    plane.daemon.set_answer_rpc(
        "fetch_agent_request",
        opencode_agent(&intent, Some(false), false),
    );

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an unproved seat is never bound");
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "the refusal says the cleanup is unconfirmed: {error:?}"
    );
}

/// A lost archive acknowledgement does not make a completed cleanup a failure.
///
/// The acknowledgement can go missing after the daemon has already archived the
/// seat. Reporting that as an error would call a finished cleanup undone — and
/// because a plain transport error releases the launch claim, it would licence a
/// second create for a run that already has a native. The readback runs anyway,
/// and the agent's own terminal state settles it.
#[tokio::test]
async fn a_lost_archive_acknowledgement_still_reads_the_seat_back() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    // Created, and refused: the daemon did not report the policy applied.
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        created_answer(&opencode_agent(&intent, None, false)),
    );
    // The archive lands; its acknowledgement does not.
    plane.daemon.lose_next_rpc("archive_agent_request");
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", opencode_agent(&intent, None, true));

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an unproved seat is never bound");

    // The refusal is the posture one, not a transport failure: compensation
    // succeeded, so the launch fails for the reason it actually had.
    assert!(
        matches!(&error, RuntimeError::LaunchNotAdmitted { rule }
            if rule.contains("providerOptionsApplied")),
        "the lost ack must not become the reported cause: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc archive_agent_request"),
        1,
        "the archive was attempted exactly once"
    );
    assert!(
        plane.daemon.count("rpc fetch_agent_request") >= 1,
        "and the seat was read back despite the lost acknowledgement: {:?}",
        plane.daemon.calls()
    );
}

/// A lost archive acknowledgement whose readback shows a live seat is
/// unresolved, and keeps the claim.
#[tokio::test]
async fn a_lost_archive_acknowledgement_over_a_live_seat_stays_unresolved() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        created_answer(&opencode_agent(&intent, None, false)),
    );
    plane.daemon.lose_next_rpc("archive_agent_request");
    // Still live: the archive cannot be shown to have taken.
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", opencode_agent(&intent, None, false));

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an unproved seat is never bound");
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "the seat stays recoverable and the claim is kept: {error:?}"
    );
}

/// A compensating readback that cannot be fetched is unresolved too.
#[tokio::test]
async fn an_unfetchable_compensating_readback_stays_unresolved() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        created_answer(&opencode_agent(&intent, None, false)),
    );
    plane.daemon.set_answer_rpc(
        "archive_agent_request",
        serde_json::json!({ "status": "agent_archived" }),
    );
    plane.daemon.lose_next_rpc("fetch_agent_request");

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an archive nobody could read back proves nothing");
    assert!(
        matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains("could not be read back")),
        "unresolved for the unreadable readback: {error:?}"
    );
}

/// A lost create answer is settled by the exact-intent census, never by a second
/// create: one native, one prompt, one binding.
///
/// The create lands and its answer is lost. Reconciliation looks for the launch
/// intent it planted, finds the one agent carrying it, and adopts that — so the
/// seat this launch already made is the seat it binds.
#[tokio::test]
async fn a_lost_create_answer_adopts_the_one_agent_it_made() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] = serde_json::json!([{ "agent": agent["agent"] }]);

    // The slot census and the capacity census run before the create and find
    // nothing. Every census after it sees the agent the create actually made.
    plane.daemon.lose_next_rpc("create_agent_request");
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", listed);
    // Labels prove a create happened; the timeline proves the turn did. Both are
    // required before an unwatched seat is adopted.
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        first_turn_page(Some(&first_turn_id(agent_run_id, binding_id))),
    );

    let outcome = plane.adapter.launch(&request).await;
    let ledger = plane.daemon.calls();
    outcome.unwrap_or_else(|error| {
        panic!("reconciliation should adopt the created agent: {error:?} after {ledger:?}")
    });

    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "exactly one native create: resending is how one seat gets two sessions"
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        0,
        "and one prompt, which rode on that create"
    );
    assert_eq!(
        plane.daemon.count("rpc archive_agent_request"),
        0,
        "the adopted seat is this launch's own; nothing is compensated"
    );
}

/// A lost create answer with **no** matching agent is unresolved — and the seat
/// claim is kept, so the next attempt cannot create a second agent.
#[tokio::test]
async fn a_lost_create_answer_with_no_match_keeps_the_claim() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, _, _) = opencode_launch(&plane, &workspace).await;
    plane.daemon.lose_next_rpc("create_agent_request");

    let error =
        plane.adapter.launch(&request).await.expect_err(
            "a create whose answer was lost and whose effect is invisible is unresolved",
        );
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "unresolved, not a plain failure: {error:?}"
    );
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);

    // The claim is still held. A second admission for the same slot must not be
    // granted, because granting it is what licences a second create.
    let retry = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T09:05:00Z"),
        })
        .await;
    let held = match retry {
        Err(_) => true,
        Ok(outcome) => outcome.into_authority().is_err(),
    };
    assert!(
        held,
        "an unresolved create must keep the seat claim, or the next attempt makes a second agent"
    );
}

/// `agent_create_failed` does **not** release the claim.
///
/// It is not evidence that no agent exists. In the exact v0.6.1 backport the
/// session path sets `promptFailure: "throw"` and `createAgentCommand` creates
/// the agent before it sends the initial prompt — so a prompt that fails throws
/// out of the command with `createdAgentId` still null, and the catch reports
/// `agent_create_failed` while the agent is running. Releasing on that word
/// would licence a second create for a run that already has a native.
#[tokio::test]
async fn a_reported_create_failure_keeps_the_claim_and_censuses() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, _, _) = opencode_launch(&plane, &workspace).await;
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        serde_json::json!({
            "status": "agent_create_failed",
            "error": "initial prompt failed after the agent was created",
        }),
    );

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("a reported failure is not proof that nothing was made");
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "unresolved, so the claim is kept: {error:?}"
    );
    assert!(
        plane.daemon.count("rpc fetch_agents_request") >= 3,
        "and the census ran rather than the word being believed: {:?}",
        plane.daemon.calls()
    );

    // The slot is still held. Handing it back is what would allow a second
    // create for a run that may already own a native agent.
    let retry = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T09:05:00Z"),
        })
        .await;
    let held = match retry {
        Err(_) => true,
        Ok(outcome) => outcome.into_authority().is_err(),
    };
    assert!(held, "a reported create failure must not free the seat");
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "and nothing was created a second time"
    );
}

/// `agent_create_unresolved` takes the same reconcile path as everything else.
///
/// The deployed candidate emits this when it created an agent and could not
/// confirm archiving it, and it names that agent. Kontor does not bind on the
/// name: it censuses and proves the first turn, exactly as for a reported
/// failure or an unrecognised status. One path serves patched and unpatched
/// daemons, so correctness never depends on which build answered.
#[tokio::test]
async fn an_unresolved_create_reconciles_and_keeps_the_claim() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, _, _) = opencode_launch(&plane, &workspace).await;
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        serde_json::json!({
            "status": "agent_create_unresolved",
            "requestId": "req-1",
            "agentId": AGENT_ID,
            "error": "compensation could not be confirmed",
        }),
    );

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("a create the daemon could not settle is not settled here either");
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "unresolved, so the claim is kept: {error:?}"
    );
    assert!(
        plane.daemon.count("rpc fetch_agents_request") >= 3,
        "the census ran rather than the named agent being trusted: {:?}",
        plane.daemon.calls()
    );
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "and nothing was created a second time"
    );

    // The named agent is not adopted on the daemon's say-so, and the seat stays
    // claimed so no other launch can make a second one for this run.
    let retry = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T09:05:00Z"),
        })
        .await;
    let held = match retry {
        Err(_) => true,
        Ok(outcome) => outcome.into_authority().is_err(),
    };
    assert!(held, "an unresolved create must not free the seat");
}

/// An unresolved create whose agent *is* findable and provably prompted is
/// adopted — through the census, not through the named id.
#[tokio::test]
async fn an_unresolved_create_adopts_only_through_the_census_and_the_turn_proof() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] = serde_json::json!([{ "agent": agent["agent"] }]);

    plane.daemon.set_answer_rpc(
        "create_agent_request",
        serde_json::json!({
            "status": "agent_create_unresolved",
            "requestId": "req-1",
            "agentId": AGENT_ID,
            "error": "compensation could not be confirmed",
        }),
    );
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", listed);
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        first_turn_page(Some(&first_turn_id(agent_run_id, binding_id))),
    );

    plane
        .adapter
        .launch(&request)
        .await
        .expect("an agent carrying this intent, provably prompted, is this launch's own");

    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "one create, adopted rather than repeated"
    );
    assert!(
        plane.daemon.count("rpc fetch_agent_timeline_request") >= 1,
        "and the turn was proved, not assumed from the daemon's named id"
    );
}

/// An agent carrying the launch intent whose first turn is *not* on its timeline
/// is never bound — it was created and never told anything.
#[tokio::test]
async fn a_matching_agent_without_its_first_turn_is_not_adopted() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] = serde_json::json!([{ "agent": agent["agent"] }]);

    plane.daemon.lose_next_rpc("create_agent_request");
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", listed);
    // The agent exists and carries the right labels, but its timeline holds
    // somebody else's turn.
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", first_turn_page(None));

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("a seat that was never prompted is not this launch's seat to bind");
    assert!(
        matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains("never told anything")),
        "refused because the turn is absent: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "and no second create"
    );
    assert_eq!(
        plane.daemon.count("rpc archive_agent_request"),
        0,
        "nor is a seat we cannot account for archived"
    );
}

/// An exact-intent seat an earlier attempt left is not adopted on labels. Each
/// observation that does not prove its original first turn holds the claim
/// with no create, prompt or compensation: an absent turn, a non-user echo, an
/// empty history, a changed epoch label without the turn, a truncated history,
/// a declared gap, reset or stale cursor, a page for another agent or in
/// another projection beside the matching turn, and a failed read.
#[tokio::test]
async fn an_earlier_exact_seat_without_its_proved_first_turn_holds_the_claim() {
    type Page = fn(&str) -> Option<serde_json::Value>;
    /// The matching turn on a page that declares `flag`.
    fn flagged(id: &str, flag: &str) -> Option<serde_json::Value> {
        let mut page = first_turn_page(Some(id));
        page[flag] = serde_json::json!(true);
        Some(page)
    }
    const DECLARED: &str = "declares a reset, a stale cursor or dropped entries";
    let cases: [(&str, Page, &str); 11] = [
        (
            "absent",
            |_| Some(first_turn_page(None)),
            "never told anything",
        ),
        (
            "non-user echo",
            |id| {
                let mut page = first_turn_page(Some(id));
                page["entries"][0]["item"]["type"] = serde_json::json!("assistant_message");
                Some(page)
            },
            "never told anything",
        ),
        (
            "empty",
            |_| {
                let mut page = first_turn_page(None);
                page["entries"] = serde_json::json!([]);
                Some(page)
            },
            "never told anything",
        ),
        (
            "changed epoch label alone, without the turn",
            |_| {
                let mut page = first_turn_page(None);
                page["epoch"] = serde_json::json!("another-epoch");
                page["startCursor"]["epoch"] = serde_json::json!("another-epoch");
                page["endCursor"]["epoch"] = serde_json::json!("another-epoch");
                Some(page)
            },
            "never told anything",
        ),
        (
            "truncated",
            |_| {
                let mut page = first_turn_page(None);
                page["hasOlder"] = serde_json::json!(true);
                page["startCursor"] = serde_json::Value::Null;
                Some(page)
            },
            "no cursor onward",
        ),
        ("gap beside the turn", |id| flagged(id, "gap"), DECLARED),
        ("reset beside the turn", |id| flagged(id, "reset"), DECLARED),
        (
            "stale cursor beside the turn",
            |id| flagged(id, "staleCursor"),
            DECLARED,
        ),
        (
            "another agent beside the turn",
            |id| {
                let mut page = first_turn_page(Some(id));
                page["agentId"] = serde_json::json!("another-agent");
                Some(page)
            },
            "answered for another agent",
        ),
        (
            "another projection beside the turn",
            |id| {
                let mut page = first_turn_page(Some(id));
                page["projection"] = serde_json::json!("projected");
                Some(page)
            },
            "canonical projection",
        ),
        ("unreadable", |_| None, "could not be read"),
    ];
    for (case, page, rule_part) in cases {
        let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
        let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
        let intent = standard_intent(binding_id, agent_run_id);
        let agent = opencode_agent(&intent, Some(true), false);
        plane
            .daemon
            .set_answer_rpc("fetch_agents_request", listing(&[&agent]));
        match page(&first_turn_id(agent_run_id, binding_id)) {
            Some(page) => {
                plane
                    .daemon
                    .set_answer_rpc("fetch_agent_timeline_request", page);
            }
            None => {
                plane.daemon.lose_next_rpc("fetch_agent_timeline_request");
            }
        }

        let error = plane.adapter.launch(&request).await.expect_err(case);
        assert!(
            matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
                if rule.contains(rule_part)),
            "{case}: held as unknown: {error:?}"
        );
        assert_no_effect(&plane, case);
        assert!(slot_is_held(&plane).await, "{case}: the claim is kept");
    }
}

/// The lost-acknowledgement positive: an earlier exact-intent seat carrying its
/// original first turn is adopted from this attempt's census, only after that
/// turn was read, with no create, prompt or compensation.
#[tokio::test]
async fn an_earlier_exact_seat_with_its_original_first_turn_is_adopted_without_an_effect() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", listing(&[&agent]));
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        first_turn_page(Some(&first_turn_id(agent_run_id, binding_id))),
    );

    let outcome = plane.adapter.launch(&request).await;
    let ledger = plane.daemon.calls();
    outcome.unwrap_or_else(|error| {
        panic!("the proved earlier seat is adopted: {error:?} after {ledger:?}")
    });
    assert_no_effect(&plane, "adopted");
    assert!(
        plane.daemon.count("rpc fetch_agent_timeline_request") >= 1,
        "adopted only after its first turn was read"
    );
}

/// The ways the standard OpenCode launch reaches the first-turn proof: a lost
/// create answer and an unresolved create, each settled by the census after
/// its one create, and an earlier seat already in this attempt's census.
const RECOVERIES: [&str; 3] = ["lost", "unresolved", "earlier"];

/// Script recovery `path` up to the first-turn proof of `agent`.
fn recovering(plane: &Plane, path: &str, agent: &serde_json::Value) {
    match path {
        "lost" => plane.daemon.lose_next_rpc("create_agent_request"),
        "unresolved" => plane.daemon.set_answer_rpc(
            "create_agent_request",
            serde_json::json!({
                "status": "agent_create_unresolved",
                "requestId": "req-1",
                "agentId": AGENT_ID,
                "error": "compensation could not be confirmed",
            }),
        ),
        _ => {}
    }
    if path != "earlier" {
        for _ in 0..2 {
            plane
                .daemon
                .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
        }
    }
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", listing(&[agent]));
}

/// Recovery `path` made only the create it began with, if any: no second
/// create, no prompt and no archive.
fn assert_recovery_effects(plane: &Plane, path: &str, case: &str) {
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        usize::from(path != "earlier"),
        "{case}: creates"
    );
    for rpc in [
        "rpc agent.create.request",
        "rpc send_agent_message_request",
        "rpc archive_agent_request",
    ] {
        assert_eq!(plane.daemon.count(rpc), 0, "{case}: {rpc}");
    }
}

/// A recovery proves the original prompt, not only its message id, and walks
/// to the origin so an older page can still contradict a turn found on a newer
/// one. On a lost, an unresolved and an earlier recovery alike, the original id
/// with another body or no text, a later repeat of that id, an original
/// contradicted on an older page, an earlier different user turn on the same
/// or an older page, and a found turn whose walk then has no cursor, no end or
/// a declared gap all hold exactly the claim with no further effect.
#[tokio::test]
async fn a_recovery_without_its_exact_original_prompt_holds_the_claim() {
    type Timeline = fn(&str) -> Vec<serde_json::Value>;
    const BODY: &str = "exact prompt";
    const REPEATED: &str = "more than one user turn";
    const PRECEDED: &str = "precedes this launch's message";
    let cases: [(&str, Timeline, Option<&str>); 9] = [
        (
            "the original id with another body",
            |id| {
                let turn = user_turn(1, id, Some("another prompt"));
                vec![canonical_page("tail", &[turn], false)]
            },
            Some(BODY),
        ),
        (
            "the original id without text",
            |id| vec![canonical_page("tail", &[user_turn(1, id, None)], false)],
            Some(BODY),
        ),
        (
            "a later repeat of the original id",
            |id| {
                let turns = [
                    user_turn(1, id, Some(FIRST_TURN_PROMPT)),
                    reply(2),
                    user_turn(3, id, Some(FIRST_TURN_PROMPT)),
                ];
                vec![canonical_page("tail", &turns, false)]
            },
            Some(REPEATED),
        ),
        (
            "an original contradicted on an older page",
            |id| {
                let found = user_turn(2, id, Some(FIRST_TURN_PROMPT));
                let older = user_turn(1, id, Some("another prompt"));
                vec![
                    canonical_page("tail", &[found], true),
                    canonical_page("before", &[older], false),
                ]
            },
            Some(REPEATED),
        ),
        (
            "an earlier different user turn",
            |id| {
                let turns = [
                    user_turn(1, "an-earlier-turn", Some("earlier work")),
                    user_turn(2, id, Some(FIRST_TURN_PROMPT)),
                ];
                vec![canonical_page("tail", &turns, false)]
            },
            Some(PRECEDED),
        ),
        (
            "an earlier different user turn on an older page",
            |id| {
                let found = user_turn(2, id, Some(FIRST_TURN_PROMPT));
                let older = user_turn(1, "an-earlier-turn", Some("earlier work"));
                vec![
                    canonical_page("tail", &[found], true),
                    canonical_page("before", &[older], false),
                ]
            },
            Some(PRECEDED),
        ),
        (
            "a found turn with no cursor onward",
            |id| {
                let found = user_turn(2, id, Some(FIRST_TURN_PROMPT));
                let mut tail = canonical_page("tail", &[found], true);
                tail["startCursor"] = serde_json::Value::Null;
                vec![tail]
            },
            Some("no cursor onward"),
        ),
        (
            "a found turn whose contiguous history outruns the page budget",
            |id| {
                let found = user_turn(5, id, Some(FIRST_TURN_PROMPT));
                let mut pages = vec![canonical_page("tail", &[found], true)];
                pages.extend(
                    (1..=4)
                        .rev()
                        .map(|seq| canonical_page("before", &[reply(seq)], seq > 1)),
                );
                pages
            },
            Some("page budget"),
        ),
        (
            "a found turn with a gap on an older page",
            |id| {
                let found = user_turn(2, id, Some(FIRST_TURN_PROMPT));
                let mut older = canonical_page("before", &[reply(1)], false);
                older["gap"] = serde_json::json!(true);
                vec![canonical_page("tail", &[found], true), older]
            },
            None,
        ),
    ];
    for path in RECOVERIES {
        for (case, timeline, rule_part) in cases {
            let case = format!("{path}: {case}");
            let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
            let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
            let intent = standard_intent(binding_id, agent_run_id);
            let agent = opencode_agent(&intent, Some(true), false);
            recovering(&plane, path, &agent);
            serve_timeline(&plane, &timeline(&first_turn_id(agent_run_id, binding_id)));

            let error = plane.adapter.launch(&request).await.expect_err(&case);
            // A declared gap reaches each caller as that caller's own unknown.
            let expected = rule_part.unwrap_or(if path == "earlier" {
                "dropped entries"
            } else {
                "did not prove its outcome"
            });
            assert_claim_held(&plane, &error, expected, agent_run_id, binding_id, &case).await;
            assert_recovery_effects(&plane, path, &case);
        }
    }
}

/// Ordinary later work changes nothing: with the original turn and its exact
/// prompt at the origin, and a reply and a later user turn under another id on
/// a newer page, every recovery path adopts the seat after reading both pages,
/// with no second create, prompt or archive.
#[tokio::test]
async fn a_recovery_with_ordinary_later_work_adopts_its_original_seat() {
    for path in RECOVERIES {
        let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
        let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
        let intent = standard_intent(binding_id, agent_run_id);
        let agent = opencode_agent(&intent, Some(true), false);
        recovering(&plane, path, &agent);
        let id = first_turn_id(agent_run_id, binding_id);
        let later = [
            reply(3),
            user_turn(4, "a-later-turn", Some("more work")),
            reply(5),
        ];
        let origin = [user_turn(1, &id, Some(FIRST_TURN_PROMPT)), reply(2)];
        serve_timeline(
            &plane,
            &[
                canonical_page("tail", &later, true),
                canonical_page("before", &origin, false),
            ],
        );

        let outcome = plane.adapter.launch(&request).await;
        outcome.unwrap_or_else(|error| panic!("{path}: the original seat is adopted: {error:?}"));
        assert_claim_bound(&plane, agent_run_id, path);
        assert_eq!(
            plane.daemon.count("rpc fetch_agent_timeline_request"),
            2,
            "{path}: walked to the origin"
        );
        assert_recovery_effects(&plane, path, path);
    }
}

/// A first turn is judged by native sequence, never by array position. On a
/// lost, an unresolved and an earlier recovery alike, a later original listed
/// before an earlier user turn, two entries at one sequence, a hole inside the
/// tail, cursors beyond the entries or in another epoch, a tail that leaves
/// newer content unread, an empty tail claiming older content, an older page
/// listed in reverse or overlapping the newer one, and an empty older page all
/// hold exactly the claim with no further effect. Ascending pages, alone or
/// meeting at their boundary, still adopt the seat.
#[tokio::test]
async fn a_first_turn_is_judged_by_native_sequence_not_array_position() {
    type Timeline = fn(&str) -> Vec<serde_json::Value>;
    const ORDER: &str = "contiguous, ordered history";
    fn original(seq: u64, id: &str) -> serde_json::Value {
        user_turn(seq, id, Some(FIRST_TURN_PROMPT))
    }
    fn other(seq: u64) -> serde_json::Value {
        user_turn(seq, "another-turn", Some("other work"))
    }
    fn with_cursors(mut page: serde_json::Value, start: u64, end: u64) -> serde_json::Value {
        page["startCursor"]["seq"] = serde_json::json!(start);
        page["endCursor"]["seq"] = serde_json::json!(end);
        page
    }
    let cases: [(&str, Timeline, Option<&str>); 12] = [
        (
            "a later original listed before an earlier user turn",
            |id| {
                let tail = canonical_page("tail", &[original(2, id), other(1)], false);
                vec![with_cursors(tail, 1, 2)]
            },
            Some(ORDER),
        ),
        (
            "two entries at one sequence",
            |id| {
                let tail = canonical_page("tail", &[original(1, id), other(1)], false);
                vec![with_cursors(tail, 1, 1)]
            },
            Some(ORDER),
        ),
        (
            "a hole inside the tail",
            |id| {
                let tail = canonical_page("tail", &[original(1, id), other(3)], false);
                vec![with_cursors(tail, 1, 3)]
            },
            Some(ORDER),
        ),
        (
            "cursors beyond the entries",
            |id| {
                let tail = canonical_page("tail", &[original(1, id), reply(2)], false);
                vec![with_cursors(tail, 1, 3)]
            },
            Some(ORDER),
        ),
        (
            "a cursor in another epoch",
            |id| {
                let mut tail = canonical_page("tail", &[original(1, id)], false);
                tail["startCursor"]["epoch"] = serde_json::json!("another-epoch");
                vec![tail]
            },
            Some(ORDER),
        ),
        (
            "a tail that leaves newer content unread",
            |id| {
                let mut tail = canonical_page("tail", &[original(1, id)], false);
                tail["hasNewer"] = serde_json::json!(true);
                vec![tail]
            },
            Some(ORDER),
        ),
        (
            "an empty tail claiming older content",
            |_| {
                let mut tail = canonical_page("tail", &[], true);
                tail["startCursor"] = serde_json::Value::Null;
                tail["endCursor"] = serde_json::Value::Null;
                vec![tail]
            },
            Some(ORDER),
        ),
        (
            "an older page listed in reverse",
            |id| {
                let older = canonical_page("before", &[original(2, id), other(1)], false);
                vec![
                    canonical_page("tail", &[reply(3)], true),
                    with_cursors(older, 1, 2),
                ]
            },
            Some(ORDER),
        ),
        (
            "an older page overlapping the newer one",
            |id| {
                vec![
                    canonical_page("tail", &[other(2)], true),
                    canonical_page("before", &[original(1, id), reply(2)], false),
                ]
            },
            Some(ORDER),
        ),
        (
            "an empty older page",
            |id| {
                let mut older = canonical_page("before", &[], false);
                older["startCursor"] = serde_json::Value::Null;
                older["endCursor"] = serde_json::Value::Null;
                vec![canonical_page("tail", &[original(2, id)], true), older]
            },
            Some(ORDER),
        ),
        (
            "ascending, the original first",
            |id| {
                let turns = [original(1, id), reply(2), other(3)];
                vec![canonical_page("tail", &turns, false)]
            },
            None,
        ),
        (
            "ascending pages that meet at their boundary",
            |id| {
                vec![
                    canonical_page("tail", &[other(2)], true),
                    canonical_page("before", &[original(1, id)], false),
                ]
            },
            None,
        ),
    ];
    for path in RECOVERIES {
        for (case, timeline, rule_part) in cases {
            let case = format!("{path}: {case}");
            let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
            let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
            let intent = standard_intent(binding_id, agent_run_id);
            let agent = opencode_agent(&intent, Some(true), false);
            recovering(&plane, path, &agent);
            let pages = timeline(&first_turn_id(agent_run_id, binding_id));
            serve_timeline(&plane, &pages);

            let outcome = plane.adapter.launch(&request).await;
            match rule_part {
                Some(rule_part) => {
                    let error = outcome.expect_err(&case);
                    assert_claim_held(&plane, &error, rule_part, agent_run_id, binding_id, &case)
                        .await;
                }
                None => {
                    outcome.unwrap_or_else(|error| panic!("{case}: adopted: {error:?}"));
                    assert_claim_bound(&plane, agent_run_id, &case);
                }
            }
            assert_eq!(
                plane.daemon.count("rpc fetch_agent_timeline_request"),
                pages.len(),
                "{case}: pages read"
            );
            assert_recovery_effects(&plane, path, &case);
        }
    }
}

/// A first turn is judged on the responses Paseo itself sent, before canonical
/// reconstruction can replace a folded page's cursors with computed ones or
/// keep only the first page's projection. The legitimate history, from the
/// first sequence or a later one, is a folded tail that ends where an earlier
/// anchor completes and carries ordinary later work, an older page whose
/// window runs past its last entry to a hole, and the innermost page whose
/// anchor fills that hole from beyond its own window. A second history closes
/// its older page's hole only on the second of two successive fills. On a
/// lost, an unresolved and an earlier recovery alike, either cursor of any
/// page of the first one sequence off its window or stamped in another epoch,
/// a missing start on any of them while it claims older content, anchors out
/// of order or past a window, a rebuilt original under an end past its reply,
/// and any response of the second in another projection, an empty fill
/// included, all hold exactly the claim at the read that carried the
/// contradiction, before any further fill, with no further effect. Both
/// histories as sent, the first without its optional cursors, and a rebuilt
/// original inside its window adopt the seat.
#[tokio::test]
async fn a_first_turn_judges_every_raw_window_before_reconstruction() {
    type Timeline = Box<dyn Fn(u64, &str) -> Vec<serde_json::Value>>;
    const ORDER: &str = "contiguous, ordered history";
    const ONWARD: &str = "no cursor onward";
    const CANONICAL: &str = "canonical projection";
    const PAGES: [&str; 3] = ["folded tail", "older page", "innermost page"];
    const RESPONSES: [&str; 4] = ["tail", "older page", "first fill", "second fill"];
    const SKEWS: [(bool, &str); 2] = [(true, "one past its window"), (false, "in another epoch")];
    /// A tool call anchored at `seq` and completing at `end`, folded into one
    /// entry as Paseo projects it.
    fn folded_tool(seq: u64, end: u64) -> serde_json::Value {
        let range = |at: u64| serde_json::json!({ "startSeq": at, "endSeq": at });
        let mut tool = canonical_entry(seq, "tool_call", None, None);
        tool["seqEnd"] = serde_json::json!(end);
        tool["sourceSeqRanges"] = serde_json::json!([range(seq), range(end)]);
        tool["collapsed"] = serde_json::json!(["tool_lifecycle"]);
        tool
    }
    /// `page` with its native window at `start..=end`.
    fn windowed(mut page: serde_json::Value, start: u64, end: u64) -> serde_json::Value {
        page["startCursor"]["seq"] = serde_json::json!(start);
        page["endCursor"]["seq"] = serde_json::json!(end);
        page
    }
    /// The legitimate history after `base`, in read order: the tail, the page
    /// read before it, and the page read to fill that page's hole.
    fn history(base: u64, id: &str) -> Vec<serde_json::Value> {
        let tail = [
            user_turn(base + 6, "a-later-turn", Some("more work")),
            folded_tool(base + 7, base + 9),
            reply(base + 8),
        ];
        let older = [reply(base + 3), reply(base + 4)];
        let innermost = [
            user_turn(base + 1, id, Some(FIRST_TURN_PROMPT)),
            folded_tool(base + 2, base + 5),
        ];
        vec![
            windowed(canonical_page("tail", &tail, true), base + 6, base + 9),
            windowed(canonical_page("before", &older, true), base + 3, base + 5),
            windowed(
                canonical_page("before", &innermost, false),
                base + 1,
                base + 2,
            ),
        ]
    }
    /// The original turn without source ranges, so the tail is rebuilt, and a
    /// reply after it, under a tail window ending `end` past `base`.
    fn unranged(base: u64, id: &str, end: u64) -> Vec<serde_json::Value> {
        let mut original = user_turn(base + 1, id, Some(FIRST_TURN_PROMPT));
        original["sourceSeqRanges"] = serde_json::json!([]);
        let tail = canonical_page("tail", &[original, reply(base + 2)], false);
        vec![windowed(tail, base + 1, base + end)]
    }
    /// A history whose older page has a hole only the second page read to fill
    /// it closes, in read order: the tail, that older page, the first fill,
    /// and the second fill, whose tool call completes in the hole.
    fn twice_filled(base: u64, id: &str) -> Vec<serde_json::Value> {
        let tail = [
            user_turn(base + 8, "a-later-turn", Some("more work")),
            reply(base + 9),
        ];
        let older = [reply(base + 5), reply(base + 6)];
        let first_fill = [reply(base + 3), reply(base + 4)];
        let second_fill = [
            user_turn(base + 1, id, Some(FIRST_TURN_PROMPT)),
            folded_tool(base + 2, base + 7),
        ];
        vec![
            canonical_page("tail", &tail, true),
            windowed(canonical_page("before", &older, true), base + 5, base + 7),
            canonical_page("before", &first_fill, true),
            canonical_page("before", &second_fill, false),
        ]
    }
    let mut cases: Vec<(String, Timeline, Option<&str>, usize)> = Vec::new();
    for (index, page) in PAGES.into_iter().enumerate() {
        for (past, skew) in SKEWS {
            for cursor in ["startCursor", "endCursor"] {
                cases.push((
                    format!("the {page}'s {cursor} {skew}"),
                    Box::new(move |base: u64, id: &str| {
                        let mut pages = history(base, id);
                        let at = &mut pages[index][cursor];
                        if past {
                            let seq = at["seq"].as_u64().expect("a numbered cursor");
                            at["seq"] = serde_json::json!(seq + 1);
                        } else {
                            at["epoch"] = serde_json::json!("another-epoch");
                        }
                        pages
                    }),
                    Some(ORDER),
                    index + 1,
                ));
            }
        }
        cases.push((
            format!("the {page} claiming older content without a start"),
            Box::new(move |base: u64, id: &str| {
                let mut pages = history(base, id);
                pages[index]["startCursor"] = serde_json::Value::Null;
                pages[index]["hasOlder"] = serde_json::json!(true);
                pages
            }),
            Some(ONWARD),
            index + 1,
        ));
    }
    cases.push(("the history as sent".to_owned(), Box::new(history), None, 3));
    cases.push((
        "the history without its optional cursors".to_owned(),
        Box::new(|base: u64, id: &str| {
            let mut pages = history(base, id);
            for page in &mut pages {
                page["endCursor"] = serde_json::Value::Null;
            }
            pages[2]["startCursor"] = serde_json::Value::Null;
            pages
        }),
        None,
        3,
    ));
    cases.push((
        "a rebuilt original inside its window".to_owned(),
        Box::new(|base: u64, id: &str| unranged(base, id, 2)),
        None,
        1,
    ));
    cases.push((
        "a rebuilt original under an end past its reply".to_owned(),
        Box::new(|base: u64, id: &str| unranged(base, id, 3)),
        Some(ORDER),
        1,
    ));
    cases.push((
        "the folded tail listing its anchors out of order".to_owned(),
        Box::new(|base: u64, id: &str| {
            let mut pages = history(base, id);
            pages[0]["entries"]
                .as_array_mut()
                .expect("entries")
                .swap(1, 2);
            pages
        }),
        Some(ORDER),
        1,
    ));
    cases.push((
        "the older page anchoring an entry past its window".to_owned(),
        Box::new(|base: u64, id: &str| {
            let mut pages = history(base, id);
            pages[1]["entries"]
                .as_array_mut()
                .expect("entries")
                .push(reply(base + 6));
            pages
        }),
        Some(ORDER),
        2,
    ));
    cases.push((
        "the twice-filled history as sent".to_owned(),
        Box::new(twice_filled),
        None,
        4,
    ));
    for (index, response) in RESPONSES.into_iter().enumerate() {
        cases.push((
            format!("the twice-filled {response} answering in another projection"),
            Box::new(move |base: u64, id: &str| {
                let mut pages = twice_filled(base, id);
                pages[index]["projection"] = serde_json::json!("projected");
                pages
            }),
            Some(CANONICAL),
            index + 1,
        ));
    }
    cases.push((
        "the twice-filled second fill answering empty in another projection".to_owned(),
        Box::new(|base: u64, id: &str| {
            let mut pages = twice_filled(base, id);
            let fill = &mut pages[3];
            fill["projection"] = serde_json::json!("projected");
            fill["entries"] = serde_json::json!([]);
            fill["startCursor"] = serde_json::Value::Null;
            fill["endCursor"] = serde_json::Value::Null;
            pages
        }),
        Some(CANONICAL),
        4,
    ));
    for (path, base) in RECOVERIES
        .into_iter()
        .flat_map(|path| [(path, 0), (path, 40)])
    {
        for (case, timeline, outcome, reads) in &cases {
            let case = format!("{path} from {}: {case}", base + 1);
            let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
            let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
            let intent = standard_intent(binding_id, agent_run_id);
            let agent = opencode_agent(&intent, Some(true), false);
            recovering(&plane, path, &agent);
            serve_timeline(
                &plane,
                &timeline(base, &first_turn_id(agent_run_id, binding_id)),
            );

            let launched = plane.adapter.launch(&request).await;
            match outcome {
                Some(rule_part) => {
                    let error = launched.expect_err(&case);
                    assert_claim_held(&plane, &error, rule_part, agent_run_id, binding_id, &case)
                        .await;
                }
                None => {
                    launched.unwrap_or_else(|error| panic!("{case}: adopted: {error:?}"));
                    assert_claim_bound(&plane, agent_run_id, &case);
                }
            }
            assert_eq!(
                plane.daemon.count("rpc fetch_agent_timeline_request"),
                *reads,
                "{case}: reads"
            );
            assert_recovery_effects(&plane, path, &case);
        }
    }
}

/// An earlier exact-intent seat that is ambiguous, or shares the slot with
/// another live agent, holds the claim even with its first turn on the
/// timeline: neither is provably this launch's own.
#[tokio::test]
async fn an_ambiguous_or_contested_earlier_seat_holds_the_claim() {
    for (case, contested) in [("ambiguous", false), ("contested", true)] {
        let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
        let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
        let intent = standard_intent(binding_id, agent_run_id);
        let agent = opencode_agent(&intent, Some(true), false);
        let other_intent = if contested {
            "another-launch-intent"
        } else {
            intent.as_str()
        };
        let mut second = opencode_agent(other_intent, Some(true), false);
        second["agent"]["id"] = serde_json::json!("agent-second");
        plane
            .daemon
            .set_answer_rpc("fetch_agents_request", listing(&[&agent, &second]));
        plane.daemon.set_answer_rpc(
            "fetch_agent_timeline_request",
            first_turn_page(Some(&first_turn_id(agent_run_id, binding_id))),
        );

        let error = plane.adapter.launch(&request).await.expect_err(case);
        let expected = if contested {
            "only live agent"
        } else {
            "several agents"
        };
        assert!(
            matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
                if rule.contains(expected)),
            "{case}: {error:?}"
        );
        assert_no_effect(&plane, case);
        assert!(slot_is_held(&plane).await, "{case}: the claim is kept");
    }
}

/// A legacy non-created answer is settled after an attempt like any other: a
/// settling read that does not decode keeps the claim, with the one create and
/// no compensation.
#[tokio::test]
async fn a_reported_create_failure_whose_settling_read_fails_keeps_the_claim() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        serde_json::json!({
            "status": "agent_create_failed",
            "error": "initial prompt failed after the agent was created",
        }),
    );
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", listing(&[&agent]));
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({ "entries": "not-a-page" }),
    );

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an undecodable settling read proves nothing");
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "held as unknown: {error:?}"
    );
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
    assert_eq!(plane.daemon.count("rpc archive_agent_request"), 0);
    assert!(slot_is_held(&plane).await, "the claim is kept");
}

/// Before any effect, a failed census is still a plain refusal: holding is only
/// for effects that may exist.
#[tokio::test]
async fn a_census_failure_before_any_effect_is_still_a_plain_refusal() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, _, _) = opencode_launch(&plane, &workspace).await;
    plane.daemon.lose_next_rpc("fetch_agents_request");

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an unread census admits nothing");
    assert!(
        !matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "a plain refusal before any attempt: {error:?}"
    );
    assert_no_effect(&plane, "pre-effect");
    assert!(
        plane.adapter.checkpoint().claims.is_empty(),
        "the pre-effect refusal released its claim"
    );
    assert!(
        matches!(readmission(&plane).await, Ok(true)),
        "the released slot admits another launch"
    );
}

/// A proved earlier seat stays this launch's claim until it is bound and
/// occupied. The proved positive binds it with no effect; a capacity census
/// that fails after the proof, or a proved seat whose provider session id is
/// empty, holds exactly this launch's claim as unknown, again with no create,
/// prompt or archive.
#[tokio::test]
async fn a_proved_earlier_seat_keeps_its_claim_until_it_is_bound() {
    type Variant = fn(&Plane, &mut serde_json::Value);
    let cases: [(&str, Variant, bool); 3] = [
        ("proved", |_, _| {}, true),
        (
            "capacity census lost after the proof",
            |plane, agent| {
                plane
                    .daemon
                    .queue_answer_rpc("fetch_agents_request", listing(&[&*agent]));
                plane.daemon.lose_next_rpc("fetch_agents_request");
            },
            false,
        ),
        (
            "empty provider session id",
            |_, agent| {
                agent["agent"]["persistence"]["sessionId"] = serde_json::json!("");
            },
            false,
        ),
    ];
    for (case, variant, bound) in cases {
        let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
        let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
        let intent = standard_intent(binding_id, agent_run_id);
        let mut agent = opencode_agent(&intent, Some(true), false);
        variant(&plane, &mut agent);
        plane
            .daemon
            .set_answer_rpc("fetch_agents_request", listing(&[&agent]));
        plane.daemon.set_answer_rpc(
            "fetch_agent_timeline_request",
            first_turn_page(Some(&first_turn_id(agent_run_id, binding_id))),
        );

        let outcome = plane.adapter.launch(&request).await;
        assert_no_effect(&plane, case);
        assert_eq!(
            plane.daemon.count("rpc fetch_agents_request"),
            2,
            "{case}: both censuses"
        );
        assert_eq!(
            plane.daemon.count("rpc fetch_agent_timeline_request"),
            1,
            "{case}: the first turn was proved first"
        );
        if bound {
            outcome.unwrap_or_else(|error| panic!("{case}: the proved seat is bound: {error:?}"));
            assert_claim_bound(&plane, agent_run_id, case);
        } else {
            let error = outcome.expect_err(case);
            assert_unbound_claim_held(&plane, &error, agent_run_id, binding_id, case).await;
        }
    }
}

/// A returned create is this launch's seat until it is bound and occupied. The
/// whole positive binds it; the same create answering an empty provider
/// session id holds exactly this launch's claim as unknown after its one
/// create, with no prompt, archive, CLI create or second create.
#[tokio::test]
async fn a_created_seat_keeps_its_claim_until_it_is_bound() {
    for (case, empty_session) in [("created", false), ("empty provider session id", true)] {
        let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
        let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
        let intent = standard_intent(binding_id, agent_run_id);
        let mut agent = opencode_agent(&intent, Some(true), false);
        if empty_session {
            agent["agent"]["persistence"]["sessionId"] = serde_json::json!("");
        }
        plane
            .daemon
            .set_answer_rpc("create_agent_request", created_answer(&agent));

        let outcome = plane.adapter.launch(&request).await;
        assert_eq!(
            plane.daemon.count("rpc create_agent_request"),
            1,
            "{case}: one create"
        );
        assert_eq!(
            plane.daemon.count("rpc fetch_agents_request"),
            2,
            "{case}: both censuses ran before the create"
        );
        for rpc in [
            "agent run",
            "rpc agent.create.request",
            "rpc fetch_agent_timeline_request",
            "rpc send_agent_message_request",
            "rpc archive_agent_request",
        ] {
            assert_eq!(plane.daemon.count(rpc), 0, "{case}: {rpc}");
        }
        if empty_session {
            let error = outcome.expect_err(case);
            assert_unbound_claim_held(&plane, &error, agent_run_id, binding_id, case).await;
        } else {
            outcome.unwrap_or_else(|error| panic!("{case}: the created seat is bound: {error:?}"));
            assert_claim_bound(&plane, agent_run_id, case);
        }
    }
}

/// A legacy create whose answer comes back refused, misrouted, of another type
/// or invalid, or claims success beside an error, keeps the claim with the
/// lost-reply evidence available and reads nothing further: neither the label
/// census nor the first turn that would adopt the agent is consulted.
#[tokio::test]
async fn a_contradicted_legacy_create_answer_keeps_the_claim_without_a_census() {
    type Setup = fn(&Plane, &serde_json::Value);
    const FRAME: &str = "not a valid frame";
    let cases: [(&str, Setup, &str); 5] = [
        (
            "refused",
            |plane, _| plane.daemon.refuse_next_rpc("create_agent_request"),
            FRAME,
        ),
        (
            "misrouted",
            |plane, _| plane.daemon.misroute_next_rpc("create_agent_request"),
            FRAME,
        ),
        (
            "wrong response type",
            |plane, _| {
                plane
                    .daemon
                    .wrong_response_type_next_rpc("create_agent_request");
            },
            FRAME,
        ),
        (
            "malformed",
            |plane, _| {
                plane.daemon.set_answer_rpc(
                    "create_agent_request",
                    serde_json::json!({ "agent": "not-an-agent" }),
                );
            },
            FRAME,
        ),
        (
            "success beside an error",
            |plane, agent| {
                let mut answer = created_answer(agent);
                answer["error"] = serde_json::json!("synthetic refusal");
                plane.daemon.set_answer_rpc("create_agent_request", answer);
            },
            "alongside an error",
        ),
    ];
    for (case, setup, rule_part) in cases {
        let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
        let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
        let intent = standard_intent(binding_id, agent_run_id);
        let agent = opencode_agent(&intent, Some(true), false);
        for _ in 0..2 {
            plane
                .daemon
                .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
        }
        plane
            .daemon
            .set_answer_rpc("fetch_agents_request", listing(&[&agent]));
        plane.daemon.set_answer_rpc(
            "fetch_agent_timeline_request",
            first_turn_page(Some(&first_turn_id(agent_run_id, binding_id))),
        );
        setup(&plane, &agent);

        let error = plane.adapter.launch(&request).await.expect_err(case);
        assert!(
            matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
                if rule.contains(rule_part)),
            "{case}: held as unknown: {error:?}"
        );
        assert_eq!(plane.daemon.count("rpc create_agent_request"), 1, "{case}");
        assert_eq!(
            plane.daemon.count("rpc fetch_agent_timeline_request"),
            0,
            "{case}: nothing was adopted on a later read"
        );
        for rpc in [
            "rpc send_agent_message_request",
            "rpc archive_agent_request",
        ] {
            assert_eq!(plane.daemon.count(rpc), 0, "{case}: {rpc}");
        }
        assert!(slot_is_held(&plane).await, "{case}: the claim is kept");
    }
}

/// A timeline renumbered mid-scan is two transcripts, not one.
#[tokio::test]
async fn a_renumbered_timeline_refuses_rather_than_stitching_pages() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] = serde_json::json!([{ "agent": agent["agent"] }]);

    plane.daemon.lose_next_rpc("create_agent_request");
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", listed);

    // The tail page says an older page follows; that older page arrives under a
    // different epoch.
    let mut tail = first_turn_page(None);
    tail["hasOlder"] = serde_json::json!(true);
    tail["startCursor"] =
        serde_json::json!({ "epoch": "8f2b1c34-0000-4000-8000-000000000001", "seq": 1 });
    let mut renumbered = first_turn_page(Some(&first_turn_id(agent_run_id, binding_id)));
    renumbered["epoch"] = serde_json::json!("8f2b1c34-0000-4000-8000-000000000002");
    // The walk asks `tail` first and `before` after, and a page must answer the
    // direction it was asked for.
    renumbered["direction"] = serde_json::json!("before");
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_timeline_request", tail);
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", renumbered);

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("two numberings are not one transcript");
    assert!(
        matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains("renumbered")),
        "refused for the renumbering, not incidentally: {error:?}"
    );
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
}

/// A scan that runs out of pages proves nothing, and says so.
#[tokio::test]
async fn an_unfinished_timeline_scan_refuses_rather_than_concluding() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    let agent = opencode_agent(&intent, Some(true), false);
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] = serde_json::json!([{ "agent": agent["agent"] }]);

    plane.daemon.lose_next_rpc("create_agent_request");
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", listed);

    // A contiguous history one page longer than the walk may read, whose origin
    // would prove the turn: only the page budget stops the walk.
    let id = first_turn_id(agent_run_id, binding_id);
    let pages: Vec<serde_json::Value> = (1..=5)
        .rev()
        .map(|seq| {
            let entry = if seq == 1 {
                user_turn(seq, &id, Some(FIRST_TURN_PROMPT))
            } else {
                reply(seq)
            };
            canonical_page(if seq == 5 { "tail" } else { "before" }, &[entry], seq > 1)
        })
        .collect();
    serve_timeline(&plane, &pages);

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("a scan that did not finish settles nothing");
    assert!(
        matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains("page budget")),
        "refused for the budget, not for an absent id: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_timeline_request"),
        4,
        "the walk read exactly its page budget"
    );
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
}

/// A census that could not enumerate fully never concludes "no agent exists".
#[tokio::test]
async fn an_incomplete_census_quarantines_rather_than_concluding() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, _, _) = opencode_launch(&plane, &workspace).await;
    plane.daemon.lose_next_rpc("create_agent_request");

    // The two censuses before the create answer normally. After it, every page
    // claims another page follows, so the enumeration never ends.
    let mut endless = v(AGENT_LIST_EMPTY);
    endless["pageInfo"] = serde_json::json!({ "nextCursor": "cur_next", "hasMore": true });
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", endless);

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("a partial enumeration settles nothing");
    // The *reason* has to be the incompleteness. "No agent carries this intent"
    // is the same variant and a different claim — one says the enumeration could
    // not answer, the other says it answered "none". A test that accepts either
    // cannot see a census that stopped paginating and called itself complete.
    assert!(
        matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains("did not enumerate fully")),
        "quarantined for incompleteness, not concluded: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "and no second create was attempted"
    );
}

/// A create that lands but cannot be bound is unresolved, not stranded: the
/// launch intent is on the agent and the claim is kept so a census adopts it.
#[tokio::test]
async fn a_bind_failure_after_a_created_seat_stays_unresolved() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    // A snapshot that verifies — the id is non-empty, so placement accepts it —
    // but that the durable bind refuses, because an external id may not carry
    // whitespace.
    let mut agent = opencode_agent(&intent, Some(true), false);
    agent["agent"]["id"] = serde_json::json!("agt implement");
    plane
        .daemon
        .set_answer_rpc("create_agent_request", created_answer(&agent));

    let error = plane.adapter.launch(&request).await.expect_err(
        "a seat that exists and could not be bound is unresolved, never silently dropped",
    );
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "unresolved so reconciliation adopts it: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "and no second create"
    );
}

/// A created seat whose snapshot does not verify is archived and read back
/// terminal, not left running for nobody.
#[tokio::test]
async fn an_invalid_created_native_is_archived_and_read_back() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);
    // Created, and placed in a workspace this launch never asked for.
    let mut agent = opencode_agent(&intent, Some(true), false);
    agent["agent"]["workspaceId"] = serde_json::json!("wks_somewhere_else");
    plane
        .daemon
        .set_answer_rpc("create_agent_request", created_answer(&agent));
    plane.daemon.set_answer_rpc(
        "archive_agent_request",
        serde_json::json!({ "status": "agent_archived" }),
    );
    plane.daemon.set_answer_rpc(
        "fetch_agent_request",
        opencode_agent(&intent, Some(true), true),
    );

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("a seat in the wrong place is never bound");
    assert!(
        matches!(error, RuntimeError::WorkspaceMismatch { .. }),
        "refused for the placement it actually has: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc archive_agent_request"),
        1,
        "the seat that was created and refused is archived"
    );
}

/// Several agents carrying one launch intent is divergence, not a choice.
///
/// The intent covers the whole create and the prompt, so two agents can only
/// carry it if the plane has genuinely diverged. Picking one would bind a run to
/// a session that may belong to another.
#[tokio::test]
async fn several_matching_agents_quarantine_rather_than_adopt() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (request, binding_id, agent_run_id) = opencode_launch(&plane, &workspace).await;
    let intent = standard_intent(binding_id, agent_run_id);

    let first = opencode_agent(&intent, Some(true), false);
    let mut second = opencode_agent(&intent, Some(true), false);
    second["agent"]["id"] = serde_json::json!("agt_implement_twin");
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] =
        serde_json::json!([{ "agent": first["agent"] }, { "agent": second["agent"] }]);

    plane.daemon.lose_next_rpc("create_agent_request");
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", listed);

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("two agents for one intent is not something to choose between");
    assert!(
        matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains("diverged")),
        "quarantined for divergence: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        1,
        "and nothing was created a second time"
    );
    assert_eq!(
        plane.daemon.count("rpc archive_agent_request"),
        0,
        "nor archived: which of the two is ours is exactly what is unknown"
    );
}

/// An agent carrying this intent that some run already owns is refused.
///
/// Adopting it would give one native session two owners. The seat is left alone
/// — it is somebody's — and the launch says it could not settle.
#[tokio::test]
async fn a_reconciled_match_already_bound_is_refused() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;

    // One seat, launched and bound, holding native `agt_implement`.
    let (first, first_binding, first_run) = opencode_launch(&plane, &workspace).await;
    let first_intent = standard_intent(first_binding, first_run);
    plane.daemon.set_answer_rpc(
        "create_agent_request",
        created_answer(&opencode_agent(&first_intent, Some(true), false)),
    );
    plane
        .adapter
        .launch(&first)
        .await
        .expect("the first seat binds");

    // A second seat in another slot. Its create answer is lost, and the census
    // hands back an agent carrying *its* intent but the native the first seat
    // already owns.
    let (second, second_binding, second_run) = opencode_launch_in_slot(
        &plane,
        &workspace,
        "implement-b",
        "Implement • KON-19 • B",
        run(RUN_QA),
    )
    .await;
    let second_intent = expected_intent(
        second_binding,
        second_run,
        SeatAutonomy::Bounded,
        "implement-b",
        "Implement • KON-19 • B",
        "bootstrap the role",
    );
    let mut collided = opencode_agent(&second_intent, Some(true), false);
    {
        let labels = collided["agent"]["labels"].as_object_mut().expect("labels");
        labels.insert(
            "kontor.agent-run".to_owned(),
            serde_json::json!(format!("kontor-run-{RUN_QA}")),
        );
        labels.insert("kontor.role".to_owned(), serde_json::json!("implement-b"));
        labels.insert(
            "kontor.role_slot_id".to_owned(),
            serde_json::json!("implement-b"),
        );
    }
    let mut listed = v(AGENT_LIST_IMPLEMENT);
    listed["entries"] = serde_json::json!([{ "agent": collided["agent"] }]);

    plane.daemon.lose_next_rpc("create_agent_request");
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc("fetch_agents_request", listed);

    let error = plane
        .adapter
        .launch(&second)
        .await
        .expect_err("a session another run owns is never adopted");
    assert!(
        matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
            if rule.contains("already bound")),
        "refused because the match belongs to a run: {error:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc archive_agent_request"),
        0,
        "and the seat that other run owns is left alone"
    );
}

/// Two OpenCode seats in one worktree get two creates, two intents and two
/// bindings, and neither writes anything into the tree they share.
#[tokio::test]
async fn two_opencode_seats_in_one_worktree_are_created_independently() {
    let (plane, workspace) = Plane::prepared(opencode_capable_daemon()).await;
    let (first, first_binding, first_run) = opencode_launch(&plane, &workspace).await;
    let (second, second_binding, second_run) = opencode_launch_in_slot(
        &plane,
        &workspace,
        "implement-b",
        "Implement • KON-19 • B",
        run(RUN_QA),
    )
    .await;

    let first_intent = standard_intent(first_binding, first_run);
    let second_intent = expected_intent(
        second_binding,
        second_run,
        SeatAutonomy::Bounded,
        "implement-b",
        "Implement • KON-19 • B",
        "bootstrap the role",
    );
    assert_ne!(
        first_intent, second_intent,
        "two seats in one worktree must be distinguishable to the census"
    );

    let mut second_agent = opencode_agent(&second_intent, Some(true), false);
    second_agent["agent"]["id"] = serde_json::json!("agt_implement_b");
    {
        let labels = second_agent["agent"]["labels"]
            .as_object_mut()
            .expect("labels");
        labels.insert(
            "kontor.agent-run".to_owned(),
            serde_json::json!(format!("kontor-run-{RUN_QA}")),
        );
        labels.insert("kontor.role".to_owned(), serde_json::json!("implement-b"));
        labels.insert(
            "kontor.role_slot_id".to_owned(),
            serde_json::json!("implement-b"),
        );
    }
    let seats = [
        (&first, opencode_agent(&first_intent, Some(true), false)),
        (&second, second_agent),
    ];

    for (index, (request, agent)) in seats.iter().enumerate() {
        plane
            .daemon
            .set_answer_rpc("create_agent_request", created_answer(agent));
        plane
            .adapter
            .launch(request)
            .await
            .unwrap_or_else(|error| panic!("{error:?} after {:?}", plane.daemon.calls()));

        // The seat just launched is live and visible to every census that
        // follows. Its neighbour must still get through: a census keyed on
        // anything broader than one slot would find it and refuse.
        if index == 0 {
            let mut census = v(AGENT_LIST_IMPLEMENT);
            census["entries"] = serde_json::json!([{ "agent": agent["agent"] }]);
            plane.daemon.set_answer_rpc("fetch_agents_request", census);
        }
    }

    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        2,
        "one create each: {:?}",
        plane.daemon.calls()
    );
    assert_eq!(plane.daemon.count("rpc archive_agent_request"), 0);
}

/// Changing only the prompt changes the launch intent.
///
/// The message id is derived from the launch, so without the prompt inside the
/// digest a reconciling census would match a turn that said something else and
/// call it this one.
#[test]
fn the_launch_intent_covers_the_prompt_and_its_message_id() {
    let binding = RuntimeBindingId::generate();
    let agent_run = run(RUN_IMPLEMENT);
    let config = serde_json::json!({ "provider": "opencode", "cwd": CWD });
    let intent = |prompt: &str, message_id: &str| {
        kontor_runtime_paseo::LaunchIntent {
            binding_id: &binding.to_string(),
            agent_run_id: &agent_run.to_string(),
            workspace_id: WORKSPACE_ID,
            role_slot_id: "implement-a",
            config: &config,
            prompt,
            client_message_id: message_id,
        }
        .digest()
        .to_string()
    };

    let base = intent("do the work", "msg-1");
    assert_eq!(base, intent("do the work", "msg-1"), "and it is stable");
    assert_ne!(
        base,
        intent("do something else entirely", "msg-1"),
        "a different instruction is a different launch"
    );
    assert_ne!(
        base,
        intent("do the work", "msg-2"),
        "and so is a different turn identity"
    );

    // The fields cannot run together. Without a delimiter between them, a prompt
    // ending one character early and a message id starting one character late
    // hash to the same value — two different launches with one identity, which
    // is exactly what a census would then confuse.
    assert_ne!(
        intent("do the work", "msg-1"),
        intent("do the wor", "kmsg-1"),
        "adjacent fields must not be able to borrow each other's characters"
    );
}

/// The control: the same launch on a provider whose posture *is* carried by its
/// mode still reaches the native effect. Without this, the refusal test above
/// would pass even if launches were broken for some unrelated reason.
#[tokio::test]
async fn a_claude_launch_in_the_same_worktree_still_reaches_the_native_effect() {
    let repository = temporary_repository();
    let branch = "feat/ASMA-9002-posture-control";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let readback = workspace_readback_at(WORKSPACE_LIST_ONE, &worktree_root, branch);

    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let recorded = Arc::new(
        recorded
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", readback),
    );
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-posture-control", &project_name())
        .await
        .expect("the epic project is prepared");

    let task_scope = TaskScope {
        task_id: task(),
        external_issue_key: external("ASMA-9002"),
        short_code: Some(external("OP-20")),
        worktree: WorkspaceRoot::parse(worktree.to_str().expect("UTF-8"))
            .expect("the declared worktree"),
    };
    let workspace = adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: ExecutionScope::for_task(epic_scope(), task_scope.clone()),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • ASMA-9002 • OP-20"),
            root: task_scope.worktree.clone(),
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("the task worktree is prepared")
        .snapshot;

    let agent_run_id = run(RUN_IMPLEMENT);
    let binding_id = RuntimeBindingId::generate();
    let authority = adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id,
            binding_id,
            replaces: None,
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("admission")
        .into_authority()
        .expect("an authority");
    let request = authority.into_request(LaunchParts {
        scope: ExecutionScope::for_task(epic_scope(), task_scope.clone()),
        display_name: name("Implement • OP-20"),
        agent_run_id,
        team_run_id: team_run(),
        role_slot_id: slot("implement-a"),
        task_id: task(),
        binding_id,
        placement: Some(LaunchPlacement::Workspace(workspace)),
        cwd: task_scope.worktree.clone(),
        account_profile_id: None,
        prompt: text("bootstrap the role"),
        model_rung: model_rung(),
        context_policy: standard_context_policy(),
        autonomy: kontor_core::spec::SeatAutonomy::Bounded,
        requested_at: at("2026-08-10T09:00:00Z"),
    });

    let _ = adapter.launch(&request).await;
    assert_eq!(
        recorded.count("agent run"),
        1,
        "a provider whose posture is its mode is not gated"
    );
}

#[tokio::test]
async fn preparation_creates_an_absent_declared_git_worktree_before_registering_it() {
    let repository = temporary_repository();
    let branch = "feat/ASMA-9000-absent-checkout";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let readback = workspace_readback_at(WORKSPACE_LIST_ONE, &worktree_root, branch);

    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let recorded = Arc::new(
        recorded
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", readback),
    );
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-absent-worktree", &project_name())
        .await
        .expect("the epic project is prepared");

    assert!(!worktree.exists(), "the regression begins with no checkout");
    let outcome = adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: ExecutionScope::for_task(
                epic_scope(),
                TaskScope {
                    task_id: task(),
                    external_issue_key: external("ASMA-9000"),
                    short_code: Some(external("ASMA-9000")),
                    worktree: worktree_root,
                },
            ),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • ASMA-9000 • DYNAMIC"),
            root: WorkspaceRoot::parse(
                worktree.to_str().expect("the temporary path remains UTF-8"),
            )
            .expect("the declared worktree remains valid"),
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("an absent canonical checkout is prepared autonomously");

    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );
    assert!(
        worktree.join(".git").is_file(),
        "git created a linked worktree"
    );
    let branch = std::process::Command::new("git")
        .args([
            "-C",
            worktree.to_str().expect("UTF-8 path"),
            "branch",
            "--show-current",
        ])
        .output()
        .expect("the prepared checkout is readable");
    assert!(branch.status.success());
    assert_eq!(
        String::from_utf8_lossy(&branch.stdout).trim(),
        "feat/ASMA-9000-absent-checkout"
    );
    let master = std::process::Command::new("git")
        .args([
            "-C",
            repository.path().to_str().expect("UTF-8 path"),
            "rev-parse",
            "master",
        ])
        .output()
        .expect("the default branch is readable");
    let prepared = std::process::Command::new("git")
        .args([
            "-C",
            worktree.to_str().expect("UTF-8 path"),
            "rev-parse",
            "HEAD",
        ])
        .output()
        .expect("the prepared branch is readable");
    let in_flight = std::process::Command::new("git")
        .args([
            "-C",
            repository.path().to_str().expect("UTF-8 path"),
            "rev-parse",
            "HEAD",
        ])
        .output()
        .expect("the in-flight branch is readable");
    assert!(master.status.success() && prepared.status.success() && in_flight.status.success());
    assert_eq!(
        master.stdout, prepared.stdout,
        "a new task starts from the default branch"
    );
    assert_ne!(
        in_flight.stdout, prepared.stdout,
        "a new task never inherits the control plane's in-flight branch"
    );
    assert_eq!(recorded.count("workspace create"), 1);
}

/// The preparation request the absent-checkout tests share: a ticket scope
/// whose durable worktree is the managed path `worktree` encodes.
fn absent_checkout_request(
    epic: EpicScope,
    issue: &str,
    worktree_root: WorkspaceRoot,
    worktree: &std::path::Path,
) -> WorkspacePrepareRequest {
    WorkspacePrepareRequest {
        scope: ExecutionScope::for_task(
            epic,
            TaskScope {
                task_id: task(),
                external_issue_key: external(issue),
                short_code: Some(external(issue)),
                worktree: worktree_root,
            },
        ),
        team_run_id: team_run(),
        task_id: task(),
        workspace_binding_id: WorkspaceBindingId::generate(),
        display_name: name("TSW • ASMA-9000 • DYNAMIC"),
        root: WorkspaceRoot::parse(worktree.to_str().expect("the temporary path remains UTF-8"))
            .expect("the declared worktree remains valid"),
        requested_at: at("2026-08-10T09:00:00Z"),
    }
}

/// An adapter over a fresh recorded daemon whose epic project is prepared and
/// whose workspace list is empty, so the next preparation would have to create.
async fn adapter_with_prepared_project(
    runtime_config: PaseoConfig,
    command: &str,
) -> (PaseoAdapter, Arc<RecordedPaseo>) {
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let recorded =
        Arc::new(recorded.answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY)));
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project(command, &project_name())
        .await
        .expect("the epic project is prepared");
    (adapter, recorded)
}

/// An adapter whose recorded daemon first reports no workspace and then the
/// one Kontor created at `worktree_root` on `branch`.
async fn adapter_expecting_a_created_workspace(
    runtime_config: PaseoConfig,
    worktree_root: &WorkspaceRoot,
    branch: &str,
    command: &str,
) -> PaseoAdapter {
    let readback = workspace_readback_at(WORKSPACE_LIST_ONE, worktree_root, branch);
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let recorded = Arc::new(
        recorded
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", readback),
    );
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project(command, &project_name())
        .await
        .expect("the epic project is prepared");
    adapter
}

fn local_branch_exists(repository: &tempfile::TempDir, branch: &str) -> bool {
    std::process::Command::new("git")
        .args([
            "-C",
            repository.path().to_str().expect("UTF-8 path"),
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .status()
        .expect("git inspects the repository")
        .success()
}

fn current_branch_of(worktree: &std::path::Path) -> String {
    let current = std::process::Command::new("git")
        .args([
            "-C",
            worktree.to_str().expect("UTF-8 path"),
            "branch",
            "--show-current",
        ])
        .output()
        .expect("the prepared checkout is readable");
    String::from_utf8_lossy(&current.stdout).trim().to_owned()
}

#[tokio::test]
async fn preparation_refuses_to_mint_a_branch_outside_the_publication_grammar() {
    // The exact shape the ASMA-8101 audit found: a declared path `.worktrees/<slug>`
    // used to become a keyless branch `<slug>` and was published as such.
    let repository = temporary_repository();
    let branch = "absent-checkout";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let (adapter, recorded) = adapter_with_prepared_project(runtime_config, "cmd-keyless").await;

    let refused = adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-9000",
            worktree_root,
            &worktree,
        ))
        .await
        .expect_err("a keyless branch is never minted");
    assert!(
        matches!(
            &refused,
            RuntimeError::WorkspacePreparationFailed { rule }
                if rule.starts_with("branch_shape_invalid")
        ),
        "the refusal names the grammar rule, got {refused:?}"
    );
    assert!(!worktree.exists(), "no checkout was created");
    assert!(
        !local_branch_exists(&repository, branch),
        "no branch was created"
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_refuses_to_mint_a_branch_bound_to_another_key() {
    let repository = temporary_repository();
    let branch = "feat/ASMA-1-somebody-elses-ticket";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let (adapter, _) = adapter_with_prepared_project(runtime_config, "cmd-foreign-key").await;

    let refused = adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-9000",
            worktree_root,
            &worktree,
        ))
        .await
        .expect_err("a canonical branch with a foreign key is not this task's branch");
    assert!(
        matches!(
            &refused,
            RuntimeError::WorkspacePreparationFailed { rule }
                if rule.starts_with("branch_binding_mismatch")
        ),
        "{refused:?}"
    );
    assert!(!local_branch_exists(&repository, branch));
}

#[tokio::test]
async fn preparation_accepts_the_epic_key_as_the_default_branch_identity() {
    // One epic, one branch: a task worktree on the epic's branch is the default
    // the commit workflow prescribes, so the epic key binds as well as the task's.
    let repository = temporary_repository();
    let branch = "feat/ASMA-7744-kontor-mvp";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let adapter = adapter_expecting_a_created_workspace(
        runtime_config,
        &worktree_root,
        branch,
        "cmd-epic-branch",
    )
    .await;

    adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-9000",
            worktree_root,
            &worktree,
        ))
        .await
        .expect("the epic-keyed branch is minted");
    assert!(local_branch_exists(&repository, branch));
    assert_eq!(current_branch_of(&worktree), branch);
}

#[tokio::test]
async fn preparation_cannot_mint_a_branch_for_a_scope_without_a_confirmed_key() {
    // A legacy epic whose "key" is an internal id has nothing a branch could be
    // bound to. Refusing beats naming a published branch after a UUID.
    let repository = temporary_repository();
    let branch = "feat/ASMA-9000-unconfirmed";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let (adapter, _) = adapter_with_prepared_project(runtime_config, "cmd-unconfirmed").await;
    let legacy = EpicScope {
        mini_project_id: MiniProjectId::generate(),
        external_epic_key: external("legacy-epic"),
        short_title: name("Legacy title"),
    };

    let refused = adapter
        .prepare_workspace(&absent_checkout_request(
            legacy,
            "01a0721b-ea31-7482-952f-f6f004019537",
            worktree_root,
            &worktree,
        ))
        .await
        .expect_err("no confirmed key, no branch");
    assert!(
        matches!(
            &refused,
            RuntimeError::WorkspacePreparationFailed { rule }
                if rule.starts_with("binding_unconfirmed")
        ),
        "{refused:?}"
    );
    assert!(!local_branch_exists(&repository, branch));
}

#[tokio::test]
async fn preparation_adopts_an_existing_branch_whatever_it_was_named() {
    // The grammar governs what Kontor creates. A branch that already exists is
    // history — refusing it would strand every checkout made before ASMA-8101.
    let repository = temporary_repository();
    let branch = "cat-11";
    let status = std::process::Command::new("git")
        .args([
            "-C",
            repository.path().to_str().expect("UTF-8 path"),
            "branch",
            branch,
            "master",
        ])
        .status()
        .expect("git creates the historical branch");
    assert!(status.success());
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let adapter = adapter_expecting_a_created_workspace(
        runtime_config,
        &worktree_root,
        branch,
        "cmd-historical-branch",
    )
    .await;

    adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-9000",
            worktree_root,
            &worktree,
        ))
        .await
        .expect("an existing branch is checked out, not judged");
    assert!(
        worktree.join(".git").is_file(),
        "git created a linked worktree"
    );
    assert_eq!(current_branch_of(&worktree), branch);
}

#[tokio::test]
async fn preparation_accepts_an_asma_managed_catalog_module_worktree() {
    let repository = temporary_repository();
    let branch = "feat/ASMA-8062-native-naming";
    let (runtime_config, worktree_root, worktree) =
        managed_catalog_module_worktree(&repository, "asma-8062", branch);
    let readback = workspace_readback_at(WORKSPACE_LIST_ONE, &worktree_root, branch);

    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let recorded = Arc::new(
        recorded
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", readback),
    );
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-catalog-module", &project_name())
        .await
        .expect("the epic project is prepared");

    adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: ExecutionScope::for_task(
                epic_scope(),
                TaskScope {
                    task_id: task(),
                    external_issue_key: external("ASMA-8062"),
                    short_code: Some(external("KBI-8062")),
                    worktree: worktree_root.clone(),
                },
            ),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • KBI-8062"),
            root: worktree_root,
            requested_at: at("2026-09-01T17:00:00Z"),
        })
        .await
        .expect("the catalog module checkout is safely attested");

    assert!(worktree.join(".git").is_file());
    assert_eq!(recorded.count("workspace create"), 1);
}

#[tokio::test]
async fn preparation_refuses_a_catalog_module_worktree_on_an_unrelated_branch() {
    let repository = temporary_repository();
    let branch = "feat/ASMA-9999-unrelated";
    let (runtime_config, worktree_root, _) =
        managed_catalog_module_worktree(&repository, "asma-8062", branch);

    let recorded = Arc::new(daemon());
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-catalog-module-branch-drift", &project_name())
        .await
        .expect("the epic project is prepared");

    let error = adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: ExecutionScope::for_task(
                epic_scope(),
                TaskScope {
                    task_id: task(),
                    external_issue_key: external("ASMA-8062"),
                    short_code: Some(external("KBI-8062")),
                    worktree: worktree_root.clone(),
                },
            ),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • KBI-8062"),
            root: worktree_root,
            requested_at: at("2026-09-01T17:00:00Z"),
        })
        .await
        .expect_err("an unrelated module branch is refused");

    assert_eq!(
        error,
        RuntimeError::WorkspacePreparationFailed {
            rule: "branch_binding_mismatch: the branch key is not the confirmed tracker key of the epic or task it serves"
        }
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_refuses_a_task_catalog_branch_bound_to_the_epic_key() {
    // The defect: slug and branch were each checked against the whole confirmed
    // set, so a task-owned catalog checkout could ride the containing epic's
    // branch. A task checkout binds both fields to the task key.
    let repository = temporary_repository();
    let branch = "feat/ASMA-7744-epic-integration";
    let (runtime_config, worktree_root, worktree) =
        managed_catalog_module_worktree(&repository, "asma-8062", branch);
    let (adapter, recorded) =
        adapter_with_prepared_project(runtime_config, "cmd-task-epic-branch").await;

    let refused = adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-8062",
            worktree_root,
            &worktree,
        ))
        .await
        .expect_err("a task checkout may not ride the containing epic's branch");
    assert_eq!(
        refused,
        RuntimeError::WorkspacePreparationFailed {
            rule: "branch_binding_mismatch: the branch key is not the confirmed tracker key of the epic or task it serves"
        }
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_refuses_a_catalog_branch_bound_to_a_different_task_key() {
    // The compatibility scope may carry the ticket's stored key and the
    // plane's configured key. The slug selects one of them, and the actual
    // branch must carry that same key: mixing the two is refused.
    let repository = temporary_repository();
    let branch = "feat/ASMA-7755-other-task";
    let (runtime_config, worktree_root, worktree) =
        managed_catalog_module_worktree(&repository, "asma-8062", branch);
    let (adapter, recorded) =
        adapter_with_prepared_project(runtime_config, "cmd-task-two-keys").await;

    let refused = adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-8062",
            worktree_root,
            &worktree,
        ))
        .await
        .expect_err("a slug and branch naming different task keys must be refused");
    assert_eq!(
        refused,
        RuntimeError::WorkspacePreparationFailed {
            rule: "branch_binding_mismatch: the branch key is not the confirmed tracker key of the epic or task it serves"
        }
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_accepts_a_catalog_checkout_on_the_configured_task_key() {
    // The same ticket spelled with the plane's configured key in both fields
    // is one coherent identity, and the checkout is attested.
    let repository = temporary_repository();
    let branch = "feat/ASMA-7755-other-task";
    let (runtime_config, worktree_root, worktree) =
        managed_catalog_module_worktree(&repository, "asma-7755", branch);
    let readback = workspace_readback_at(WORKSPACE_LIST_ONE, &worktree_root, branch);

    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let recorded = Arc::new(
        recorded
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", readback),
    );
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-catalog-configured-task", &project_name())
        .await
        .expect("the epic project is prepared");

    adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-8062",
            worktree_root,
            &worktree,
        ))
        .await
        .expect("a checkout whose slug and branch share the configured task key is attested");
    assert_eq!(recorded.count("workspace create"), 1);
}

#[tokio::test]
async fn preparation_refuses_an_epic_catalog_slug_for_a_task_checkout() {
    // The inverse mismatch: the containing epic's key may not name the slug of
    // a checkout that serves one of its tasks.
    let repository = temporary_repository();
    let branch = "feat/ASMA-8062-native-naming";
    let (runtime_config, worktree_root, worktree) =
        managed_catalog_module_worktree(&repository, "asma-7744", branch);
    let (adapter, recorded) =
        adapter_with_prepared_project(runtime_config, "cmd-epic-slug-task").await;

    let refused = adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-8062",
            worktree_root,
            &worktree,
        ))
        .await
        .expect_err("a task checkout may not be named after the containing epic");
    assert_eq!(
        refused,
        RuntimeError::WorkspacePreparationFailed {
            rule: "the managed catalog worktree slug is not the confirmed task key"
        }
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_refuses_an_absent_catalog_module_worktree() {
    // The ASMA CLI owns catalog checkout creation. An absent two-segment
    // worktree is refused rather than minted under a guessed branch.
    let repository = temporary_repository();
    let path = repository
        .path()
        .join(".worktrees/asma-8062/asma-rs-kontor");
    let mut runtime_config = config();
    runtime_config.project_root_cwd = WorkspaceRoot::parse(
        repository
            .path()
            .to_str()
            .expect("the temporary path is UTF-8"),
    )
    .expect("an absolute project root");
    let worktree_root = WorkspaceRoot::parse(path.to_str().expect("the temporary path is UTF-8"))
        .expect("an absolute task worktree");
    runtime_config
        .scope
        .as_mut()
        .expect("legacy scope")
        .canonical_worktree_cwd = worktree_root.clone();

    let (adapter, recorded) =
        adapter_with_prepared_project(runtime_config, "cmd-absent-catalog").await;
    let refused = adapter
        .prepare_workspace(&absent_checkout_request(
            epic_scope(),
            "ASMA-8062",
            worktree_root,
            &path,
        ))
        .await
        .expect_err("an absent catalog worktree is refused");
    assert_eq!(
        refused,
        RuntimeError::WorkspacePreparationFailed {
            rule: "the ASMA CLI catalog worktree must exist before Kontor can attach it"
        }
    );
    assert!(
        !path.exists(),
        "Kontor must not synthesize the catalog checkout"
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_refuses_a_foreign_repository_inside_the_catalog_worktree_directory() {
    let repository = temporary_repository();
    let foreign = tempfile::tempdir().expect("a temporary foreign repository");
    for arguments in [
        vec!["init", "--initial-branch=master"],
        vec!["config", "user.email", "kontor@example.test"],
        vec!["config", "user.name", "Kontor Contract"],
        vec!["commit", "--allow-empty", "-m", "foreign initial"],
        vec!["switch", "-c", "feat/ASMA-8062-foreign"],
    ] {
        let output = std::process::Command::new("git")
            .args(arguments)
            .current_dir(foreign.path())
            .output()
            .expect("git is available to the contract test");
        assert!(
            output.status.success(),
            "foreign repository setup failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let path = repository
        .path()
        .join(".worktrees/asma-8062/asma-rs-kontor");
    std::fs::create_dir_all(path.parent().expect("the worktree has a parent"))
        .expect("the managed parent is created");
    let cloned = std::process::Command::new("git")
        .arg("clone")
        .arg(foreign.path())
        .arg(&path)
        .output()
        .expect("git can clone the foreign fixture");
    assert!(
        cloned.status.success(),
        "foreign clone setup failed: {}",
        String::from_utf8_lossy(&cloned.stderr)
    );
    let mut runtime_config = config();
    runtime_config.project_root_cwd = WorkspaceRoot::parse(
        repository
            .path()
            .to_str()
            .expect("the temporary path is UTF-8"),
    )
    .expect("an absolute project root");
    let worktree_root = WorkspaceRoot::parse(path.to_str().expect("the temporary path is UTF-8"))
        .expect("an absolute task worktree");
    runtime_config
        .scope
        .as_mut()
        .expect("legacy scope")
        .canonical_worktree_cwd = worktree_root.clone();

    let recorded = Arc::new(daemon());
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-foreign-catalog-module", &project_name())
        .await
        .expect("the epic project is prepared");

    let error = adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: ExecutionScope::for_task(
                epic_scope(),
                TaskScope {
                    task_id: task(),
                    external_issue_key: external("ASMA-8062"),
                    short_code: Some(external("KBI-8062")),
                    worktree: worktree_root.clone(),
                },
            ),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • KBI-8062"),
            root: worktree_root,
            requested_at: at("2026-09-01T17:00:00Z"),
        })
        .await
        .expect_err("a foreign repository is refused");

    assert_eq!(
        error,
        RuntimeError::WorkspacePreparationFailed {
            rule: "the declared worktree belongs to another Git repository"
        }
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_refuses_branch_drift_before_registering_a_workspace() {
    let repository = temporary_repository();
    let expected_branch = "feat/ASMA-9000-expected";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, expected_branch);
    let output = std::process::Command::new("git")
        .args([
            "worktree",
            "add",
            "-b",
            "fix/ASMA-9000-wrong",
            worktree.to_str().expect("the worktree path is UTF-8"),
            "master",
        ])
        .current_dir(repository.path())
        .output()
        .expect("git is available");
    assert!(
        output.status.success(),
        "the drifted fixture is created: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let recorded = Arc::new(daemon());
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    adapter
        .prepare_project("cmd-branch-drift", &project_name())
        .await
        .expect("the epic project is prepared");
    let error = adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: ExecutionScope::for_task(
                epic_scope(),
                TaskScope {
                    task_id: task(),
                    external_issue_key: external("ASMA-9000"),
                    short_code: Some(external("ASMA-9000")),
                    worktree: worktree_root.clone(),
                },
            ),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • ASMA-9000 • DYNAMIC"),
            root: worktree_root,
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect_err("branch drift is refused rather than registered");

    assert_eq!(
        error,
        RuntimeError::WorkspacePreparationFailed {
            rule: "the declared worktree is checked out on a different branch"
        }
    );
    assert_eq!(recorded.count("workspace create"), 0);
}

#[tokio::test]
async fn preparation_reports_rename_pending_and_writes_nothing() {
    // Drift is observed on the *bound* project. Without a binding the display
    // name is the only correlation Paseo's `project.add` leaves behind, so
    // "the name does not match" and "this epic has no project yet" are the same
    // observation; with one, the id is authority and the name is just data.
    let recorded = daemon();
    recorded.set_answer_rpc("project.list.request", v(PROJECT_LIST_RENAMED));
    let mut checkpoint = PaseoCheckpoint::fresh(1, name(HOST_KEY));
    checkpoint.project = Some(kontor_runtime_paseo::adapter::PaseoProjectBinding {
        mini_project_id: external(MINI_PROJECT),
        host_key: name(HOST_KEY),
        project_id: external(PROJECT_ID),
        observed_name: "Epic · ASMA-7744 · Kontor MVP".to_owned(),
    });
    let plane = Plane::build(recorded, checkpoint);

    let outcome = plane
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("a drifted name is still a usable project");
    match outcome {
        PaseoProjectOutcome::ReadyWithRenamePending {
            binding,
            desired_name,
            observed_name,
        } => {
            assert_eq!(binding.project_id.as_str(), PROJECT_ID);
            assert_eq!(desired_name, project_name().as_str());
            assert_eq!(observed_name, "kontor mvp (old name)");
        }
        other => panic!("display drift must be reported, got {other:?}"),
    }
    // Nothing was written: no rename, and emphatically no better-named twin.
    assert!(
        plane.daemon.mutations().is_empty(),
        "a display name is not worth writing Paseo's internal state for, got {:?}",
        plane.daemon.mutations()
    );
    assert_eq!(plane.daemon.count("rpc project.add.request"), 0);
    // …and the drift does not block work: the binding is usable exactly as it
    // is, because an id is authority and a display string is not.
    assert_eq!(outcome_binding_id(&plane).await, PROJECT_ID);
}

async fn outcome_binding_id(plane: &Plane) -> String {
    plane
        .adapter
        .project_binding()
        .expect("preparation persisted a binding")
        .project_id
        .as_str()
        .to_owned()
}

#[tokio::test]
async fn preparation_adds_one_project_and_reads_it_back_by_exact_id() {
    let recorded = daemon();
    // Empty before, present after: the add is real and the binding is made from
    // the readback rather than from the acknowledgement.
    recorded.queue_answer_rpc("project.list.request", v(PROJECT_LIST_EMPTY));
    recorded.set_answer_rpc("project.add.request", v(PROJECT_ADDED));
    let plane = Plane::fresh(recorded);

    let outcome = plane
        .adapter
        .prepare_project("cmd-durable-1", &project_name())
        .await
        .expect("a project is created");
    assert!(!outcome.rename_pending());
    assert_eq!(plane.daemon.count("rpc project.add.request"), 1);
}

#[tokio::test]
async fn preparation_refuses_two_projects_carrying_one_epic_name() {
    let recorded = daemon();
    recorded.set_answer_rpc("project.list.request", v(PROJECT_LIST_DUPLICATE));
    let plane = Plane::fresh(recorded);

    assert!(
        plane
            .adapter
            .prepare_project("cmd-1", &project_name())
            .await
            .is_err(),
        "an ambiguous prior effect must not become a second project"
    );
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn preparation_refuses_duplicate_canonical_workspace_aliases() {
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    let mut duplicate = v(WORKSPACE_LIST_TWO);
    duplicate["entries"][1]["name"] = serde_json::json!("stale ticket workspace title");
    duplicate["entries"][1]["title"] = serde_json::json!("stale ticket workspace title");
    recorded.set_answer_rpc("fetch_workspaces_request", duplicate);
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("the project is prepared");

    let refused = plane
        .prepare_workspace()
        .await
        .expect_err("an exact alias may not hide a stale duplicate at the same path");
    assert!(matches!(refused, RuntimeError::WorkspaceMismatch { .. }));
    assert_eq!(
        plane.daemon.count("workspace create"),
        0,
        "divergence is reported before anything is created"
    );
}

#[tokio::test]
async fn preparation_refuses_a_workspace_readback_from_another_project() {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_OTHER_PROJECT));
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("project");

    let refused = plane
        .prepare_workspace()
        .await
        .expect_err("a workspace in another epic project is not this task's");
    assert!(matches!(refused, RuntimeError::WorkspaceMismatch { .. }));
}

#[tokio::test]
async fn preparation_refuses_a_second_root_for_one_team_run() {
    let (plane, _) = Plane::prepared(daemon()).await;
    let elsewhere = plane
        .adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: execution_scope(),
            team_run_id: team_run(),
            task_id: task(),
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW · ASMA-7755 · KON-11"),
            root: WorkspaceRoot::parse("/w/epic/task-99").expect("absolute"),
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect_err("one team run works in one place");
    assert!(matches!(elsewhere, RuntimeError::WorkspaceMismatch { .. }));
}

#[tokio::test]
async fn preparation_survives_a_lost_create_ack_without_a_second_create() {
    let recorded = daemon();
    recorded.lose_next(&any_workspace_create());
    // Paseo committed the effect before the channel died, so the census that
    // must run before any retry has something true to find: the pre-create page
    // `daemon()` queues is empty, and every page after it holds the workspace.
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("project");

    assert!(
        plane.prepare_workspace().await.is_err(),
        "a lost acknowledgement is not a success"
    );
    let recovered = plane
        .prepare_workspace()
        .await
        .expect("the retry finds the effect the lost ack hid");
    assert_eq!(recovered.binding.identity.native_id.as_str(), WORKSPACE_ID);
    assert_eq!(
        plane.daemon.count("workspace create"),
        1,
        "the create count stays at one across a lost acknowledgement"
    );
}

#[tokio::test]
async fn preparation_replays_the_original_ids_after_a_restart_with_zero_creates() {
    let (plane, first) = Plane::prepared(daemon()).await;
    let checkpoint = plane.adapter.checkpoint();
    drop(plane);

    let restarted = Plane::build(daemon(), checkpoint);
    let again = restarted
        .prepare_workspace()
        .await
        .expect("a restored plane replays its own preparation");
    assert_eq!(again, first);
    assert!(
        restarted.daemon.mutations().is_empty(),
        "a restored preparation creates nothing, got {:?}",
        restarted.daemon.mutations()
    );
    assert_eq!(restarted.daemon.count("workspace create"), 0);
}

// ---------------------------------------------------------------------------
// prelaunch_
// ---------------------------------------------------------------------------

/// Every prelaunch refusal asserts the same two things: the typed error, and a
/// call ledger with no mutation in it.
async fn assert_prelaunch_refusal(recorded: RecordedPaseo) -> RuntimeError {
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("project");
    let workspace = plane.prepare_workspace().await;
    let error = match workspace {
        Err(error) => error,
        Ok(workspace) => plane
            .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
            .await
            .expect_err("this placement must be refused"),
    };
    assert_eq!(
        plane.daemon.count("agent run"),
        0,
        "a refused placement starts no agent"
    );
    error
}

#[tokio::test]
async fn prelaunch_refuses_a_root_or_plain_local_workspace() {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_ROOT_LOCAL));
    let error = assert_prelaunch_refusal(recorded).await;
    assert!(matches!(error, RuntimeError::WorkspaceMismatch { .. }));
}

#[tokio::test]
async fn prelaunch_refuses_a_canonical_cwd_mismatch() {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_OTHER_CWD));
    let error = assert_prelaunch_refusal(recorded).await;
    assert!(matches!(error, RuntimeError::WorkspaceMismatch { .. }));
}

#[tokio::test]
async fn prelaunch_refuses_a_paseo_provisioned_worktree() {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_PASEO_OWNED));
    let error = assert_prelaunch_refusal(recorded).await;
    assert!(matches!(error, RuntimeError::WorkspaceMismatch { .. }));
}

#[tokio::test]
async fn prelaunch_adopts_only_the_exact_configured_paseo_worktree() {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_PASEO_OWNED));
    let mut configured = config();
    configured
        .adopted_containers
        .insert(node(NODE_B), external(WORKSPACE_ID));
    let plane = Plane::build_with_config(
        recorded,
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
        configured,
    );
    plane
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("project");
    let workspace = plane
        .prepare_workspace()
        .await
        .expect("the exact configured native workspace is adopted");

    plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the explicitly adopted workspace remains placement-safe");
    assert_eq!(plane.daemon.count("agent run"), 1);
}

#[tokio::test]
async fn prelaunch_refuses_a_workspace_with_no_id() {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_NO_ID));
    let error = assert_prelaunch_refusal(recorded).await;
    assert!(matches!(
        error,
        RuntimeError::WorkspaceMismatch { .. } | RuntimeError::CorrelationFailed
    ));
}

#[tokio::test]
async fn prelaunch_refuses_an_agent_the_readback_places_elsewhere() {
    for (fixture, why) in [
        (AGENT_OTHER_WORKSPACE, "another workspace"),
        (AGENT_OTHER_CWD, "another working directory"),
    ] {
        let recorded = daemon();
        recorded.set_answer_rpc("fetch_agent_request", v(fixture));
        let (plane, workspace) = Plane::prepared(recorded).await;
        let error = plane
            .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
            .await
            .expect_err("an agent in {why} is not this seat");
        assert!(
            matches!(error, RuntimeError::WorkspaceMismatch { .. }),
            "placing an agent in {why} must be refused, got {error:?}"
        );
    }
}

#[tokio::test]
async fn prelaunch_refuses_a_duplicate_active_role_slot() {
    let recorded = daemon();
    // A previous process already filled this seat. The admission ledger cannot
    // know that; only a native census can.
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    let (plane, workspace) = Plane::prepared(recorded).await;

    let error = plane
        .launch(run(RUN_QA), &slot("implement-a"), &workspace)
        .await
        .expect_err("a seat a live agent already holds is not free");
    assert!(matches!(error, RuntimeError::SlotAlreadyAdmitted { .. }));
    assert_eq!(plane.daemon.count("agent run"), 0);
}

#[tokio::test]
async fn prelaunch_refuses_a_workspace_binding_this_runtime_did_not_prepare() {
    let (plane, workspace) = Plane::prepared(daemon()).await;
    let (other, _) = Plane::prepared(daemon()).await;
    // Self-consistent, correctly correlated, and not the one this runtime made.
    let forged = other.prepare_workspace().await.expect("a second binding");
    assert_ne!(forged, workspace);

    let error = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &forged)
        .await
        .expect_err("a workspace binding is only evidence from its own runtime");
    assert!(matches!(error, RuntimeError::WorkspaceMismatch { .. }));
    assert_eq!(plane.daemon.count("agent run"), 0);
}

#[tokio::test]
async fn prelaunch_trusts_no_cli_answer_without_a_protocol_readback() {
    // The CLI says the agent started, and says nothing about where. The
    // protocol readback says it is in another project's workspace. Believing
    // the CLI is what this refusal exists to prevent.
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT_OTHER_WORKSPACE));
    let (plane, workspace) = Plane::prepared(recorded).await;

    assert!(
        plane
            .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
            .await
            .is_err(),
        "an id is not a placement"
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_request"),
        1,
        "the readback happened, and it is what decided"
    );
}

#[tokio::test]
async fn prelaunch_refuses_a_route_the_readback_did_not_apply() {
    for (field, value) in [("provider", "codex"), ("model", "claude-fable-5-1")] {
        let recorded = daemon();
        let mut wrong = v(AGENT);
        wrong["agent"][field] = serde_json::json!(value);
        recorded.set_answer_rpc("fetch_agent_request", wrong);
        let (plane, workspace) = Plane::prepared(recorded).await;

        let error = plane
            .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
            .await
            .expect_err("a runtime default cannot replace the selected route");
        assert_eq!(error, RuntimeError::CorrelationFailed, "field: {field}");
    }
}

#[tokio::test]
async fn prelaunch_refuses_a_permission_mode_the_readback_did_not_apply() {
    let recorded = daemon();
    let mut wrong = v(AGENT);
    wrong["agent"]["currentModeId"] = serde_json::json!("default");
    recorded.set_answer_rpc("fetch_agent_request", wrong);
    let (plane, workspace) = Plane::prepared(recorded).await;

    let error = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect_err("Paseo must apply the pinned permission mode");
    assert_eq!(
        error,
        RuntimeError::PermissionModeMismatch {
            provider: "claude".to_owned(),
            expected: Some("auto".to_owned()),
            found: Some("default".to_owned()),
        }
    );
}

#[tokio::test]
async fn prelaunch_refuses_an_effort_the_readback_did_not_apply() {
    let recorded = daemon();
    let mut wrong = v(AGENT);
    wrong["agent"]["thinkingOptionId"] = serde_json::json!("high");
    wrong["agent"]["effectiveThinkingOptionId"] = serde_json::json!("high");
    recorded.set_answer_rpc("fetch_agent_request", wrong);
    let (plane, workspace) = Plane::prepared(recorded).await;
    let mut requested = model_rung();
    requested.effort = Some(EffortLevel::Xhigh);
    let request = plane
        .launch_request_for(
            run(RUN_IMPLEMENT),
            &slot("implement-a"),
            &workspace,
            requested,
        )
        .await
        .expect("the seat is admitted");

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("the effective effort must match the launch");
    assert_eq!(error, RuntimeError::CorrelationFailed);
}

// ---------------------------------------------------------------------------
// role_slot_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn role_slot_same_role_needs_distinct_slots_to_run_in_parallel() {
    let (plane, workspace) = Plane::prepared(daemon()).await;
    plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the first seat launches");

    // Same role name, second slot: legal, and it is the only spelling that is.
    plane
        .daemon
        .set_answer(&any_agent_run(), fixture!("cli/agent-started-qa.json"));
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(fixture!("protocol/agent-qa.json")));
    plane
        .launch(run(RUN_QA), &slot("qa-a"), &workspace)
        .await
        .expect("a distinct slot is a distinct seat");
    assert_eq!(plane.daemon.count("agent run"), 2);
}

#[tokio::test]
async fn role_slot_a_same_slot_race_yields_one_permit_and_one_agent() {
    let (plane, workspace) = Plane::prepared(daemon()).await;
    let seat = RoleSlotKey::new(team_run(), slot("implement-a"));

    let first = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: seat.clone(),
            agent_run_id: run(RUN_IMPLEMENT),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("the first caller is admitted");
    assert!(first.resumed().is_none());

    // A second caller for the same seat, with freshly minted run and binding
    // ids, finds the seat spoken for. Minting new ids does not help, because
    // the seat is the key.
    let second = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: seat,
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect_err("one seat admits one launch");
    assert!(matches!(second, RuntimeError::SlotAlreadyAdmitted { .. }));

    let request = first
        .into_authority()
        .expect("the first caller holds the authority")
        .into_request(LaunchParts {
            scope: execution_scope(),
            display_name: name("Implement • KON-19"),
            agent_run_id: run(RUN_IMPLEMENT),
            team_run_id: team_run(),
            role_slot_id: slot("implement-a"),
            task_id: task(),
            binding_id: RuntimeBindingId::generate(),
            placement: Some(LaunchPlacement::Workspace(workspace)),
            cwd: root(),
            account_profile_id: None,
            prompt: text("bootstrap"),
            model_rung: model_rung(),
            context_policy: standard_context_policy(),
            autonomy: kontor_core::spec::SeatAutonomy::standard(),
            requested_at: at("2026-08-10T09:00:00Z"),
        });
    // The parts name a different binding than the reservation does, so even the
    // admitted caller is refused rather than trusted.
    assert!(matches!(
        plane
            .adapter
            .launch(&request)
            .await
            .expect_err("mismatched"),
        RuntimeError::LaunchNotAdmitted { .. }
    ));
    assert_eq!(plane.daemon.count("agent run"), 0);
}

// ---------------------------------------------------------------------------
// lost_launch_ack_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn lost_launch_ack_binds_the_one_correlated_agent_without_a_second_run() {
    let recorded = daemon();
    recorded.lose_next(&any_agent_run());
    // The census before the launch is empty; the recovery census, taken after
    // Paseo committed the effect, finds exactly one agent carrying this
    // launch's full label set.
    recorded.queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    // Capacity is a separate project-wide process census. It must not consume
    // the post-effect recovery readback in this ordered recording.
    recorded.queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    recorded.queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    let (plane, workspace) = Plane::prepared(recorded).await;

    let outcome = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the agent Paseo already created is found by its labels");
    assert_eq!(outcome.snapshot.identity().native_id.as_str(), AGENT_ID);
    assert_eq!(
        plane.daemon.count("agent run"),
        1,
        "recovery is a census, never a second launch"
    );
}

#[tokio::test]
async fn lost_launch_ack_retry_adopts_the_exact_existing_agent_without_relaunching() {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    let (plane, workspace) = Plane::prepared(recorded).await;

    let outcome = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the exact agent from the lost acknowledgement is adopted");
    assert_eq!(outcome.snapshot.identity().native_id.as_str(), AGENT_ID);
    assert_eq!(
        plane.daemon.count("agent run"),
        0,
        "retry adoption must not create a second agent"
    );
}

#[tokio::test]
async fn lost_launch_ack_with_no_match_stays_unknown_rather_than_relaunching() {
    let recorded = daemon();
    recorded.lose_next(&any_agent_run());
    let (plane, workspace) = Plane::prepared(recorded).await;

    let error = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect_err("whether Paseo created an agent is not known");
    assert!(matches!(
        error,
        RuntimeError::DeliveryConfirmationUnknown { .. }
    ));
    assert_eq!(
        plane.daemon.count("agent run"),
        1,
        "a blind relaunch is how one seat acquires two agents"
    );
    let retry = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect_err("the unresolved launch still owns this seat claim");
    assert!(matches!(retry, RuntimeError::SlotAlreadyAdmitted { .. }));
    assert_eq!(
        plane.daemon.count("agent run"),
        1,
        "the held claim refuses a second create"
    );
}

#[tokio::test]
async fn lost_launch_ack_with_two_matches_diverges() {
    let recorded = daemon();
    recorded.lose_next(&any_agent_run());
    recorded.queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    // Capacity is a separate project-wide process census. It must not consume
    // the post-effect recovery readback in this ordered recording.
    recorded.queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    recorded.queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_DUPLICATE_SLOT));
    let (plane, workspace) = Plane::prepared(recorded).await;

    let error = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect_err("picking one of two would bind a run to somebody else's agent");
    assert_eq!(error, RuntimeError::CorrelationFailed);
    assert_eq!(plane.daemon.count("agent run"), 1);
}

// ---------------------------------------------------------------------------
// adoption_
// ---------------------------------------------------------------------------

async fn adoptable_plane() -> (Plane, WorkspaceBindingSnapshot) {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_WITH_FOREIGN));
    recorded.set_answer(
        &PaseoCommand::agent_update_labels("agt_foreign", &BTreeMap::new()),
        CLI_AGENT_UPDATED,
    );
    Plane::prepared(recorded).await
}

fn adopt_request() -> AdoptRequest {
    AdoptRequest {
        agent_run_id: run(RUN_IMPLEMENT),
        binding_id: RuntimeBindingId::generate(),
        native: kontor_core::state::NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("valid"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external("agt_foreign"),
        },
        adopted_at: at("2026-08-10T09:10:00Z"),
    }
}

#[tokio::test]
async fn adoption_preserves_the_native_identity() {
    let (plane, _) = adoptable_plane().await;
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_request", v(AGENT_FOREIGN));
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_request", v(AGENT_ADOPTED));
    plane.adapter.authorize_adoption(PaseoAdoptionIntent {
        scope: execution_scope(),
        native_agent_id: external("agt_foreign"),
        team_run_id: team_run(),
        role_slot_id: slot("implement-a"),
        task_id: task(),
    });

    let outcome = plane
        .adapter
        .adopt(&adopt_request())
        .await
        .expect("an authorized adoption binds the session that is already there");
    assert_eq!(
        outcome.snapshot.identity().native_id.as_str(),
        "agt_foreign",
        "adoption binds the existing agent and does not create one"
    );
    assert_eq!(
        plane.daemon.count("agent run"),
        0,
        "adoption never launches"
    );
    assert_eq!(plane.daemon.count("agent update agt_foreign"), 1);
    let record = plane
        .adapter
        .seat_record(outcome.snapshot.binding_id())
        .expect("an adopted seat records its chain");
    assert_eq!(
        record.provider_session_id.as_ref().map(ExternalId::as_str),
        Some("prov_sess_foreign"),
        "the provider session the operator's work lives in is preserved"
    );
}

#[tokio::test]
async fn adoption_without_an_authorized_intent_touches_nothing() {
    let (plane, _) = adoptable_plane().await;
    plane.daemon.take_calls();

    let error = plane
        .adapter
        .adopt(&adopt_request())
        .await
        .expect_err("discovery is read-only; adoption needs explicit authorization");
    assert!(matches!(error, RuntimeError::LaunchNotAdmitted { .. }));
    assert!(
        plane.daemon.mutations().is_empty(),
        "an unauthorized adoption writes no label at all, got {:?}",
        plane.daemon.mutations()
    );
}

#[tokio::test]
async fn adoption_refuses_a_session_that_already_belongs_to_a_run() {
    let (plane, _) = adoptable_plane().await;
    // The session already carries a Kontor run label. Re-labelling it would move
    // it out from under the run that owns it.
    plane.daemon.set_answer_rpc("fetch_agent_request", v(AGENT));
    plane.adapter.authorize_adoption(PaseoAdoptionIntent {
        scope: execution_scope(),
        native_agent_id: external("agt_foreign"),
        team_run_id: team_run(),
        role_slot_id: slot("implement-a"),
        task_id: task(),
    });
    plane.daemon.take_calls();

    assert_eq!(
        plane
            .adapter
            .adopt(&adopt_request())
            .await
            .expect_err("a session that belongs to a run is not an orphan"),
        RuntimeError::CorrelationFailed
    );
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn adoption_refuses_a_readback_whose_identity_changed() {
    // Two distinct identity changes, because they are caught by two different
    // things and a single fixture that trips both would let either be deleted
    // silently: the CLI acknowledging another agent id is refused before the
    // readback, and the *same* id with a rotated provider session — a fresh
    // conversation wearing the old name — is refused by the adoption check
    // against the readback.
    for (readback, cli, why) in [
        (AGENT_ADOPTED, CLI_AGENT_UPDATED_NEW_ID, "another agent id"),
        (
            AGENT_ADOPTED_PROVIDER_ROTATED,
            CLI_AGENT_UPDATED,
            "a rotated provider session",
        ),
    ] {
        let (plane, _) = adoptable_plane().await;
        plane
            .daemon
            .queue_answer_rpc("fetch_agent_request", v(AGENT_FOREIGN));
        plane
            .daemon
            .queue_answer_rpc("fetch_agent_request", v(readback));
        plane.daemon.set_answer(
            &PaseoCommand::agent_update_labels("agt_foreign", &BTreeMap::new()),
            cli,
        );
        plane.adapter.authorize_adoption(PaseoAdoptionIntent {
            scope: execution_scope(),
            native_agent_id: external("agt_foreign"),
            team_run_id: team_run(),
            role_slot_id: slot("implement-a"),
            task_id: task(),
        });

        assert_eq!(
            plane
                .adapter
                .adopt(&adopt_request())
                .await
                .expect_err("adoption that changes the identity is not adoption"),
            RuntimeError::CorrelationFailed,
            "adopting into {why} is a create wearing an update's name"
        );
    }
}

// ---------------------------------------------------------------------------
// freshness_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn freshness_a_missing_session_is_lost_contact_and_never_terminal() {
    let (plane, binding) = launched().await;
    // The agent is gone from the census entirely.
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));

    let report = plane
        .adapter
        .reconcile(std::slice::from_ref(&binding))
        .await
        .expect("reconciliation runs");
    let finding = report
        .findings
        .iter()
        .find(|finding| matches!(finding, ReconciliationFinding::MissingSession { .. }))
        .expect("a bound session that is not there is missing");
    assert_eq!(
        finding.action(),
        ReconciliationAction::ProposeLostContactReview
    );
    assert!(
        report.findings.iter().all(|finding| !matches!(
            finding.proposed_state(),
            Some(kontor_core::state::DerivedRunState::Terminal { .. })
        )),
        "a session that disappeared did not finish"
    );
}

#[tokio::test]
async fn freshness_idle_and_finished_agents_stay_resumable_seats() {
    let (plane, binding) = launched().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_IDLE_FINISHED));

    let observed = plane
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:20:00Z"),
        })
        .await
        .expect("an idle agent is inspectable");
    assert_eq!(observed.state, ObservedRunState::WaitingInput);
    assert_eq!(observed.contact, RuntimeContact::Reachable);
    assert_eq!(
        closes(&plane.adapter, &observed, &binding).await,
        None,
        "`attentionReason=finished` on an idle seat is the turn ending, not the run"
    );

    // …and the next turn is the same agent id, with nothing reloaded.
    plane.daemon.take_calls();
    let resumed = plane
        .adapter
        .resume(&ResumeRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:21:00Z"),
        })
        .await
        .expect("an idle seat takes the next turn");
    assert_eq!(resumed.identity.native_id.as_str(), AGENT_ID);
    assert_eq!(
        plane.daemon.count(&format!("agent reload {AGENT_ID}")),
        0,
        "reloading to simulate a new turn would discard live work"
    );
}

#[tokio::test]
async fn freshness_a_stopped_agent_is_reloaded_and_keeps_its_identity() {
    let (plane, binding) = launched().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_STOPPED));

    let observed = plane
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:20:00Z"),
        })
        .await
        .expect("a stopped agent is inspectable");
    assert_eq!(observed.state, ObservedRunState::Unknown);
    assert_eq!(observed.contact, RuntimeContact::ProcessMissing);
    assert_eq!(
        closes(&plane.adapter, &observed, &binding).await,
        None,
        "a stopped process is lost contact, not a verdict"
    );

    // Resume reloads exactly this case, and the readback must be the same seat.
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_request", v(AGENT_STOPPED));
    let mut corrected = v(AGENT);
    corrected["agent"]["title"] = serde_json::json!("Implement • KON-11");
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_request", corrected);
    plane
        .adapter
        .resume(&ResumeRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:22:00Z"),
        })
        .await
        .expect("an explicitly stopped seat may be reloaded");
    assert_eq!(plane.daemon.count(&format!("agent reload {AGENT_ID}")), 1);
}

#[tokio::test]
async fn freshness_only_a_fresh_archived_readback_is_terminal_evidence() {
    let (plane, binding) = launched().await;

    // A stop acknowledgement is not evidence, however cheerful.
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_request", v(AGENT));
    let cancelled = plane
        .adapter
        .cancel(&CancelRequest {
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:30:00Z"),
        })
        .await
        .expect("the stop is accepted");
    assert_eq!(
        closes(&plane.adapter, &cancelled, &binding).await,
        None,
        "an acknowledgement is not a completion"
    );

    // An explicit archive, read back fresh, is.
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_ARCHIVED));
    let retired = plane
        .adapter
        .retire(&binding, at("2026-08-10T09:31:00Z"))
        .await
        .expect("an archived readback follows an explicit archive intent");
    assert_eq!(
        closes(&plane.adapter, &retired, &binding).await,
        Some(TerminalOutcome::Cancelled)
    );
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
}

#[tokio::test]
async fn continuity_an_archived_binding_restores_for_terminal_inspection() {
    let (_, binding) = launched().await;
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_ARCHIVED_ONLY));
    // Paseo's fetch-one response can omit the archive stamp even though
    // its include-archived directory returns it. The archive-aware directory
    // must win for terminal inspection.
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT));
    let (restarted, _) = Plane::prepared(recorded).await;

    assert_eq!(
        restarted
            .adapter
            .restore_bindings(std::slice::from_ref(&binding))
            .await
            .expect("an archived binding remains inspectable after restart"),
        vec![binding.clone()]
    );
    let observed = restarted
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:32:00Z"),
        })
        .await
        .expect("the restored archived seat is inspected by exact identity");
    assert_eq!(
        observed.native_sequence,
        u64::try_from(at("2026-08-10T09:32:00Z").as_microsecond()).unwrap(),
        "each point-in-time read has a distinct control sequence"
    );
    assert_eq!(
        closes(&restarted.adapter, &observed, &binding).await,
        Some(TerminalOutcome::Cancelled)
    );
}

#[tokio::test]
async fn continuity_an_unfrozen_legacy_binding_recovers_only_by_exact_native_readback() {
    let (_, original) = launched().await;
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT));
    let (restarted, _) = Plane::prepared(recorded).await;

    let recovered = restarted
        .adapter
        .recover_unfrozen_bindings(std::slice::from_ref(&original.binding))
        .await
        .expect("the exact live legacy seat is recoverable");
    assert_eq!(recovered.len(), 1);
    assert_eq!(
        recovered[0].binding, original.binding,
        "recovery observes new evidence but never rewrites binding authority"
    );
    assert_eq!(recovered[0].identity(), original.identity());
    restarted
        .adapter
        .issued_binding(&recovered[0])
        .await
        .expect("the recovered snapshot is now held by this adapter");
    assert_eq!(
        restarted.daemon.count("agent run"),
        0,
        "recovery is readback only and never launches a replacement"
    );
}

#[tokio::test]
async fn continuity_an_archived_binding_restores_after_its_workspace_is_retired() {
    let (_, binding) = launched().await;
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_ARCHIVED_ONLY));
    // With no placement left to re-prove, the exact-agent read itself must
    // carry the archive stamp. A directory-only stamp is insufficient for this
    // narrower terminal-recovery exception.
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT_ARCHIVED));
    let (restarted, _) = Plane::prepared(recorded).await;
    // The task topology was retired before the daemon restarted, so the exact
    // archived agent remains readable while its old workspace no longer appears
    // in the active workspace census.
    restarted
        .daemon
        .set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY));

    assert_eq!(
        restarted
            .adapter
            .restore_bindings(std::slice::from_ref(&binding))
            .await
            .expect("an archived binding remains inspectable after placement retirement"),
        vec![binding.clone()]
    );
    let observed = restarted
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:32:00Z"),
        })
        .await
        .expect("the restored archived seat is inspected by exact identity");
    assert_eq!(
        closes(&restarted.adapter, &observed, &binding).await,
        Some(TerminalOutcome::Cancelled)
    );
}

#[tokio::test]
async fn continuity_a_live_binding_whose_workspace_still_exists_needs_its_placement() {
    let (_, binding) = launched().await;
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    // The seat moved out of its canonical worktree while its workspace stayed
    // in the census. The placement cannot be re-proved and the owner is not
    // retired, which is exactly the case the readback exception must not cover:
    // a seat that wandered is not a seat whose worktree was retired under it.
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT_OTHER_CWD));
    let (restarted, _) = Plane::prepared(recorded).await;

    assert!(
        restarted
            .adapter
            .restore_bindings(std::slice::from_ref(&binding))
            .await
            .expect("the missing placement is an attestation result")
            .is_empty(),
        "a workspace this plane can still see is not a retired owner"
    );
}

/// The restart shape a retired task worktree leaves behind: nothing is
/// prepared, so the epic project cannot be recovered from the adapter's own
/// map, and the workspace the agent still names is in no project's census.
async fn workspace_owner_retired_plane(answer: &str) -> Plane {
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    recorded.set_answer_rpc("fetch_agent_request", v(answer));
    let (restarted, _) = Plane::prepared(recorded).await;
    restarted
        .daemon
        .set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY));
    restarted
}

#[tokio::test]
async fn continuity_a_live_seat_whose_workspace_owner_is_gone_restores_readback_only() {
    let (_, binding) = launched().await;
    let restarted = workspace_owner_retired_plane(AGENT).await;

    assert_eq!(
        restarted
            .adapter
            .restore_bindings(std::slice::from_ref(&binding))
            .await
            .expect("an exactly readable native outlives its retired workspace"),
        vec![binding.clone()],
        "the open run must stay settleable after its task worktree is retired"
    );
    let observed = restarted
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:32:00Z"),
        })
        .await
        .expect("the restored seat is readable by exact identity");
    assert_eq!(
        observed.identity,
        *binding.identity(),
        "the whole native identity is preserved, not re-minted"
    );
    assert_eq!(observed.agent_run_id, binding.agent_run_id());
}

#[tokio::test]
async fn continuity_an_observation_states_whether_the_seat_can_be_driven() {
    // A placed seat and a readback-only one are both reachable. Only the
    // placement tells a caller which of the two it is holding, so the
    // observation carries it rather than leaving reachability to imply it.
    let (plane, binding) = launched().await;
    let placed = plane
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:32:00Z"),
        })
        .await
        .expect("a placed seat inspects");
    assert!(placed.drivable, "a placed seat is drivable");

    let restarted = workspace_owner_retired_plane(AGENT).await;
    restarted
        .adapter
        .restore_bindings(std::slice::from_ref(&binding))
        .await
        .expect("the readback-only restore succeeds");
    let readback = restarted
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:32:00Z"),
        })
        .await
        .expect("the readback-only seat inspects");
    assert_eq!(readback.contact, RuntimeContact::Reachable);
    assert!(
        !readback.drivable,
        "a seat restored without a placement is readable but not drivable"
    );
}

#[tokio::test]
async fn continuity_a_readback_only_seat_refuses_every_driving_operation() {
    let (_, binding) = launched().await;
    let restarted = workspace_owner_retired_plane(AGENT).await;
    restarted
        .adapter
        .restore_bindings(std::slice::from_ref(&binding))
        .await
        .expect("the readback-only restore succeeds");

    let refused = restarted
        .adapter
        .send(&message(&binding, "drive the seat"))
        .await
        .expect_err("a seat with no placement is readable, never drivable");
    assert_eq!(refused, RuntimeError::WorkspaceBindingRequired);

    let refused = restarted
        .adapter
        .correlation_challenge_boundary(&binding)
        .await
        .expect_err("no placement means no challenge may be prepared either");
    assert_eq!(refused, RuntimeError::WorkspaceBindingRequired);
}

#[tokio::test]
async fn continuity_a_restore_reads_the_workspace_census_once_however_many_claims() {
    let (_, binding) = launched().await;
    let restarted = workspace_owner_retired_plane(AGENT).await;
    // A realm that has been running for weeks hands back hundreds of open
    // claims in one restore. The directory read must not scale with them: a
    // per-claim census spends the bounded restart window before it reaches the
    // oldest claims, which are exactly the ones this exception exists for.
    let claims = vec![
        binding.clone(),
        binding.clone(),
        binding.clone(),
        binding.clone(),
    ];
    let projects_before = restarted.daemon.count("rpc project.list.request");
    let workspaces_before = restarted.daemon.count("rpc fetch_workspaces_request");

    let restored = restarted
        .adapter
        .restore_bindings(&claims)
        .await
        .expect("every claim is judged against one census");

    assert_eq!(
        restarted.daemon.count("rpc project.list.request") - projects_before,
        1,
        "the project directory is enumerated once per restore, not once per claim"
    );
    assert_eq!(
        restarted.daemon.count("rpc fetch_workspaces_request") - workspaces_before,
        1,
        "the workspace directory is enumerated once per restore, not once per claim"
    );
    assert_eq!(
        restored.len(),
        claims.len(),
        "the last claim in the sweep is judged as fully as the first"
    );
}

#[tokio::test]
async fn continuity_an_unreadable_census_fails_the_whole_restore() {
    let (_, binding) = launched().await;
    let restarted = workspace_owner_retired_plane(AGENT).await;
    // An enumeration that did not answer must never read as "no project owns
    // this workspace", which is the one shape that widens the exception.
    restarted.daemon.lose_next_rpc("project.list.request");

    restarted
        .adapter
        .restore_bindings(std::slice::from_ref(&binding))
        .await
        .expect_err("an unreadable census fails the restore instead of implying retirement");
}

#[tokio::test]
async fn continuity_an_absent_census_alone_is_not_a_retired_owner() {
    // Two agents that would also fail project recovery against an empty census,
    // and neither is the retired-worktree shape: one never said which epic it
    // belonged to, the other never claimed a workspace at all. Reading "not
    // found" as "retired" would restore both.
    for (answer, why) in [
        (
            AGENT_NO_PROJECT_LABEL,
            "an agent that names no epic project",
        ),
        (
            AGENT_NO_WORKSPACE,
            "an agent that never claimed a workspace",
        ),
    ] {
        let (_, binding) = launched().await;
        let restarted = workspace_owner_retired_plane(answer).await;
        assert!(
            restarted
                .adapter
                .restore_bindings(std::slice::from_ref(&binding))
                .await
                .expect("the refusal is an attestation result")
                .is_empty(),
            "{why} has no retired workspace owner to recover"
        );
    }
}

#[tokio::test]
async fn continuity_a_retired_workspace_never_restores_another_identity() {
    let (_, binding) = launched().await;
    // Exactly the recoverable census shape, answered by a different native that
    // carries none of this run's labels.
    let restarted = workspace_owner_retired_plane(AGENT_FOREIGN).await;

    assert!(
        restarted
            .adapter
            .restore_bindings(std::slice::from_ref(&binding))
            .await
            .expect("the mismatch is an attestation result, not a transport error")
            .is_empty(),
        "a retired workspace never widens which identity may be restored"
    );
}

#[tokio::test]
async fn freshness_an_archive_that_is_not_observed_evidences_nothing() {
    let (plane, binding) = launched().await;
    // Paseo acknowledged the archive and then kept reporting the agent running.
    let refused = plane
        .adapter
        .retire(&binding, at("2026-08-10T09:31:00Z"))
        .await
        .expect_err("an acknowledgement is not an archived state");
    assert_eq!(refused, RuntimeError::CorrelationFailed);
}

#[tokio::test]
async fn freshness_a_refused_or_misaddressed_stop_is_not_a_stop() {
    // Two ways an acknowledgement can be present and mean nothing: Paseo said
    // no, and Paseo said yes about somebody else's agent. Reading either as a
    // stop would hand the control plane a cancellation that never happened.
    for (ack, why) in [
        (CLI_STOPPED_NONE, "the runtime refused"),
        (
            CLI_STOPPED_OTHER_ID,
            "the runtime answered about another agent",
        ),
    ] {
        let (plane, binding) = launched().await;
        plane
            .daemon
            .set_answer(&PaseoCommand::agent_stop(AGENT_ID), ack);
        assert_eq!(
            plane
                .adapter
                .cancel(&CancelRequest {
                    binding,
                    requested_at: at("2026-08-10T09:30:00Z"),
                })
                .await
                .expect_err("an acknowledgement that is not about this stop is not a stop"),
            RuntimeError::CorrelationFailed,
            "{why}"
        );
    }
}

#[tokio::test]
async fn freshness_a_retired_session_cannot_be_resumed() {
    let (plane, binding) = launched().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_ARCHIVED));
    let refused = plane
        .adapter
        .resume(&ResumeRequest {
            resolved_route: None,
            binding,
            requested_at: at("2026-08-10T09:40:00Z"),
        })
        .await
        .expect_err("a retired seat is finished, not waiting");
    assert!(matches!(refused, RuntimeError::StaleBinding { .. }));
}

#[tokio::test]
async fn freshness_a_degraded_daemon_is_observed_but_never_driven() {
    let recorded = daemon();
    recorded.set_identity(&v(SERVER_INFO_DEGRADED));
    let plane = Plane::fresh(recorded);

    let declared = plane
        .adapter
        .discover_capabilities()
        .await
        .expect("a degraded daemon still answers");
    assert_eq!(declared.trust_grade, TrustGrade::C);
    assert!(declared.supports(RuntimeCapability::Inspect));
    assert!(!declared.supports(RuntimeCapability::Launch));
    assert!(!declared.supports(RuntimeCapability::PrepareWorkspace));

    // And the missing capability is refused as exactly that, before dispatch.
    plane.daemon.take_calls();
    let refused = plane
        .prepare_workspace()
        .await
        .expect_err("a daemon that did not advertise its features is not driven");
    assert_eq!(
        refused,
        RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareWorkspace
        }
    );
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn security_declared_read_only_daemon_permissions_expose_only_reads() {
    let mut identity = v(SERVER_INFO_NEWER_VERSION);
    identity["permissions"] = serde_json::json!(["workspace.read"]);
    let recorded = daemon();
    recorded.set_identity(&identity);
    let plane = Plane::fresh(recorded);

    let declared = plane
        .adapter
        .discover_capabilities()
        .await
        .expect("a restricted daemon still declares its safe read surface");
    assert_eq!(declared.trust_grade, TrustGrade::C);
    assert!(declared.supports(RuntimeCapability::Discovery));
    assert!(declared.supports(RuntimeCapability::Inspect));
    assert!(!declared.supports(RuntimeCapability::Launch));
    assert!(!declared.supports(RuntimeCapability::PrepareWorkspace));
    assert!(!declared.supports(RuntimeCapability::RetitleContainer));

    plane.daemon.take_calls();
    let refused = plane
        .prepare_workspace()
        .await
        .expect_err("workspace.read cannot authorize a workspace mutation");
    assert_eq!(
        refused,
        RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareWorkspace
        }
    );
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn security_session_permissions_bound_the_composed_surface_with_or_without_mcp() {
    for with_mcp in [false, true] {
        for (permissions, reads, drives, retitles) in [
            (None, true, true, true),
            (Some(serde_json::json!([])), false, false, false),
            (
                Some(serde_json::json!(["workspace.read"])),
                true,
                false,
                false,
            ),
            (
                Some(serde_json::json!(["workspace.write", "workspace.manage"])),
                false,
                false,
                false,
            ),
            (
                Some(serde_json::json!(["workspace.read", "workspace.write"])),
                true,
                false,
                false,
            ),
            (
                Some(serde_json::json!(["workspace.read", "workspace.manage"])),
                true,
                false,
                true,
            ),
            (
                Some(serde_json::json!([
                    "workspace.read",
                    "workspace.write",
                    "workspace.manage"
                ])),
                true,
                true,
                true,
            ),
        ] {
            let mut identity = v(SERVER_INFO_NEWER_VERSION);
            if let Some(permissions) = permissions {
                identity["permissions"] = permissions;
            }
            let recorded = daemon();
            recorded.set_identity(&identity);
            let plane = if with_mcp {
                Plane::with_facade(recorded, RecordedMcp::new())
            } else {
                Plane::fresh(recorded)
            };
            let capabilities = plane
                .adapter
                .discover_capabilities()
                .await
                .expect("discovery");
            assert_eq!(capabilities.supports(RuntimeCapability::Inspect), reads);
            assert_eq!(capabilities.supports(RuntimeCapability::Launch), drives);
            assert_eq!(
                capabilities.supports(RuntimeCapability::RetitleContainer),
                retitles
            );
            if !reads {
                assert!(capabilities.supported.is_empty());
            }
            if !drives {
                plane.daemon.take_calls();
                assert!(matches!(
                    plane.prepare_workspace().await,
                    Err(RuntimeError::UnsupportedCapability {
                        capability: RuntimeCapability::PrepareWorkspace
                    })
                ));
                assert!(plane.daemon.mutations().is_empty());
            }
            if !retitles {
                assert!(matches!(
                    plane
                        .adapter
                        .retitle_container(&retitle(node(NODE_A)))
                        .await,
                    Err(RuntimeError::UnsupportedCapability {
                        capability: RuntimeCapability::RetitleContainer
                    })
                ));
                assert!(plane.daemon.mutations().is_empty());
            }
        }
    }
}

#[tokio::test]
async fn security_restricted_connections_cannot_mutate_previously_valid_seats() {
    for permissions in [
        serde_json::json!([]),
        serde_json::json!(["workspace.read"]),
        serde_json::json!(["workspace.read", "workspace.manage"]),
        serde_json::json!(["workspace.write", "workspace.manage"]),
    ] {
        let (plane, binding) = launched().await;
        let mut identity = v(SERVER_INFO_NEWER_VERSION);
        identity["permissions"] = permissions;
        plane.daemon.set_identity(&identity);
        plane.daemon.take_calls();
        assert!(matches!(
            plane
                .adapter
                .retire(&binding, at("2026-09-05T07:00:00Z"))
                .await,
            Err(RuntimeError::UnsupportedCapability { .. })
        ));
        assert!(matches!(
            plane
                .adapter
                .cancel(&CancelRequest {
                    binding: binding.clone(),
                    requested_at: at("2026-09-05T07:00:00Z")
                })
                .await,
            Err(RuntimeError::UnsupportedCapability { .. })
        ));
        assert!(matches!(
            plane
                .adapter
                .send(&SendMessageRequest {
                    binding: binding.clone(),
                    message_id: MessageId::parse(MESSAGE).expect("message"),
                    body: text("must not send"),
                    sent_at: at("2026-09-05T07:00:00Z"),
                })
                .await,
            Err(RuntimeError::UnsupportedCapability { .. })
        ));
        assert!(matches!(
            plane
                .adapter
                .respond_permission(&permission(&binding, PermissionDecision::Allow))
                .await,
            Err(RuntimeError::UnsupportedCapability { .. })
        ));
        let request = RetitleSeatRequest {
            identity: binding.identity().clone(),
            provider_session_id: Some(external("prov_sess_1")),
            container_native_id: external(WORKSPACE_ID),
            desired_title: name("Must not rename"),
            requested_at: at("2026-09-05T07:00:00Z"),
        };
        assert!(matches!(
            plane.adapter.retitle_seat(&request).await,
            Err(RuntimeError::UnsupportedCapability { .. })
        ));
        assert!(
            plane.daemon.mutations().is_empty(),
            "a previously issued binding cannot bypass fresh connection permissions"
        );
        if !identity["permissions"]
            .as_array()
            .expect("permissions")
            .iter()
            .any(|p| p == "workspace.read")
        {
            assert!(matches!(
                plane.adapter.preview_retitle_seat(&request).await,
                Err(RuntimeError::UnsupportedCapability { .. })
            ));
            assert!(matches!(
                plane
                    .adapter
                    .reconcile_role_slots(team_run(), &[slot("implement-a")])
                    .await,
                Err(RuntimeError::UnsupportedCapability { .. })
            ));
        }
    }
    let recorded = daemon();
    let mut identity = v(SERVER_INFO_NEWER_VERSION);
    identity["permissions"] = serde_json::json!(["workspace.read", "workspace.write"]);
    recorded.set_identity(&identity);
    let plane = Plane::fresh(recorded);
    assert!(matches!(
        plane
            .adapter
            .prepare_project("no-management", &project_name())
            .await,
        Err(RuntimeError::UnsupportedCapability { .. })
    ));
    assert!(
        plane.daemon.mutations().is_empty(),
        "agent-write cannot create a project"
    );
}

#[tokio::test]
async fn security_declared_permissions_without_workspace_read_expose_nothing() {
    let mut identity = v(SERVER_INFO_NEWER_VERSION);
    identity["permissions"] = serde_json::json!(["workspace.write", "workspace.manage"]);
    let recorded = daemon();
    recorded.set_identity(&identity);
    let plane = Plane::fresh(recorded);

    let declared = plane
        .adapter
        .discover_capabilities()
        .await
        .expect("an explicit restricted identity is still parseable");
    assert_eq!(declared.trust_grade, TrustGrade::C);
    assert!(
        declared.supported.is_empty(),
        "without workspace.read the connection cannot even inspect a session"
    );
}

// ---------------------------------------------------------------------------
// continuity_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn continuity_a_wrong_parent_refuses_the_launch() {
    // The agent snapshot records parentage in exactly one place — the
    // `paseo.parent-agent-id` label — so there is one half to check here, not
    // the two the 0.2.5 wire allowed. The 0.2.5 adapter compared the label
    // against an independent `parentAgentId` field; that field does not exist on
    // this snapshot, and a second check reading the same label under another
    // name would be a check that cannot fail.
    let recorded = daemon();
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT_WRONG_PARENT_LABEL));
    let (plane, workspace) = Plane::prepared(recorded).await;

    assert_eq!(
        plane
            .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
            .await
            .expect_err("an agent under another orchestrator is not this seat"),
        RuntimeError::CorrelationFailed
    );
}

#[tokio::test]
async fn continuity_top_level_ownership_and_predecessor_survive_a_restart() {
    let (plane, binding) = launched().await;
    plane
        .adapter
        .link_predecessor(binding.binding_id(), external("agt_predecessor"))
        .expect("the successor links what it replaced");

    let checkpoint = plane.adapter.checkpoint();
    drop(plane);
    let restarted = Plane::build(daemon(), checkpoint);

    let record = restarted
        .adapter
        .seat_record(binding.binding_id())
        .expect("the chain survives a restart");
    assert_eq!(record.parent_agent_id, None);
    assert_eq!(
        record.previous_agent_id.as_ref().map(ExternalId::as_str),
        Some("agt_predecessor")
    );
    // …and the binding it names is still vouched for, which is what makes it
    // usable rather than merely present.
    restarted
        .adapter
        .issued_binding(&binding)
        .await
        .expect("a restored binding is still the runtime's own");
}

#[tokio::test]
async fn continuity_a_restored_seat_refuses_a_second_launch() {
    let (plane, workspace) = Plane::prepared(daemon()).await;
    plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the seat is filled");
    let checkpoint = plane.adapter.checkpoint();
    drop(plane);

    let restarted = Plane::build(daemon(), checkpoint);
    let refused = restarted
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: None,
            requested_at: at("2026-08-10T10:00:00Z"),
        })
        .await
        .expect_err("a restored occupied seat is still occupied");
    assert!(matches!(refused, RuntimeError::SlotAlreadyAdmitted { .. }));
    assert!(restarted.daemon.mutations().is_empty());
}

#[tokio::test]
async fn continuity_a_checkpoint_from_another_host_or_generation_is_refused() {
    let (plane, _) = launched().await;
    let good = plane.adapter.checkpoint();

    let mut foreign_host = good.clone();
    foreign_host.host_key = name("paseo-somewhere-else");
    assert!(
        PaseoAdapter::new(config(), Box::new(Arc::new(daemon())), foreign_host).is_err(),
        "a checkpoint taken against another host describes another runtime"
    );

    let mut wrong_generation = good.clone();
    wrong_generation.generation = 2;
    assert!(
        PaseoAdapter::new(config(), Box::new(Arc::new(daemon())), wrong_generation).is_err(),
        "a repeated native id in a new generation is a different session"
    );

    let mut colliding_epochs = good;
    colliding_epochs.epochs = vec![("epoch-a".to_owned(), 1), ("epoch-b".to_owned(), 1)];
    assert!(
        PaseoAdapter::new(config(), Box::new(Arc::new(daemon())), colliding_epochs).is_err(),
        "two raw epochs mapping to one Kontor epoch splices two numberings into one cursor"
    );
}

// ---------------------------------------------------------------------------
// timeline_
// ---------------------------------------------------------------------------

/// A plane whose seat already has four canonical entries.
async fn with_history() -> (Plane, RuntimeBindingSnapshot) {
    let recorded = daemon().journaling(
        AGENT_ID,
        EPOCH_RAW,
        vec![
            user_entry(1, "msg_someone_else"),
            assistant_entry(2),
            tool_entry(3, "call_1"),
            tool_entry(4, "call_1"),
        ],
    );
    let (plane, workspace) = Plane::prepared(recorded).await;
    let outcome = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the seat launches");
    (plane, outcome.snapshot)
}

/// A tail window is spliced only where its pages actually meet.
///
/// The bounded window is assembled by stepping backwards a page at a time, and
/// the original guard only proved each step made *progress* — that the older
/// page ended before the cursor it was fetched behind. Progress is not a join. A
/// runtime that skips a sequence between two pages satisfies it while handing
/// back a window with a hole in the middle, and every check downstream reads
/// that as one continuous stretch of session.
///
/// The journal here is missing sequence 5, so at two entries a page the newest
/// page ends at 6 and the page behind it ends at 4. Backwards progress holds;
/// the join does not.
#[tokio::test]
async fn a_tail_window_refuses_pages_that_do_not_join() {
    let recorded = daemon().journaling(
        AGENT_ID,
        EPOCH_RAW,
        vec![
            user_entry(1, "msg_someone_else"),
            assistant_entry(2),
            tool_entry(3, "call_1"),
            tool_entry(4, "call_1"),
            // 5 is absent.
            user_entry(6, "msg_current"),
            assistant_entry(7),
        ],
    );
    let (plane, workspace) = Plane::prepared(recorded).await;
    let binding = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the seat launches")
        .snapshot;

    let refused = plane
        .adapter
        .tail_window(&binding, 2, 8)
        .await
        .expect_err("a window whose pages do not join must be refused");
    assert!(
        matches!(
            refused,
            RuntimeError::TimelineRefetchRequired {
                reason: TimelineBreak::SequenceGap
            }
        ),
        "the refusal names the gap rather than the read: {refused:?}"
    );
}

/// The same walk over a contiguous journal assembles the window it should.
///
/// The control for the fence above: without it this test would be the only
/// evidence the merge works at all, and with it the pair pins both directions.
#[tokio::test]
async fn a_tail_window_joins_contiguous_pages() {
    let (plane, binding) = with_history().await;
    let window = plane
        .adapter
        .tail_window(&binding, 2, 8)
        .await
        .expect("a contiguous journal assembles");
    let sequences: Vec<u64> = window
        .items
        .iter()
        .map(|event| event.position.sequence)
        .collect();
    assert_eq!(
        sequences,
        vec![1, 2, 3, 4],
        "every page joins the one after it, in order"
    );
    assert!(
        window.next.is_none(),
        "a tail window ends at the tail; there is nothing after it"
    );
}

#[tokio::test]
async fn timeline_history_then_live_has_no_gap_and_no_overlap() {
    let (plane, binding) = with_history().await;
    let (history, anchor) = drain_history(&plane.adapter, &binding, 2)
        .await
        .expect("history pages");
    assert_eq!(
        history
            .iter()
            .map(|event| event.position.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4],
        "one Kontor event per native sequence"
    );
    assert_eq!(anchor.sequence, 4);

    // Live delivers strictly after the anchor, and the buffered frame and the
    // catch-up fetch of the same entry are one event.
    plane
        .daemon
        .push_stream(AGENT_ID, vec![stream_entry(AGENT_ID, 5, EPOCH_RAW)]);
    let mut live = plane
        .adapter
        .subscribe_live(&LiveSubscribeRequest {
            binding: binding.clone(),
            kinds: SESSION_KINDS.iter().copied().collect(),
            strict_after: anchor,
        })
        .await
        .expect("a live subscription");
    let mut delivered = Vec::new();
    while let Some(event) = live.next_event() {
        delivered.push(event.expect("no break").position.sequence);
    }
    assert_eq!(
        delivered,
        vec![5],
        "nothing before the anchor is redelivered"
    );
    assert!(
        live.closed_without_terminal(),
        "a stream that ends is a channel fact, never a completion"
    );
}

#[tokio::test]
async fn timeline_cursor_free_read_walks_back_to_the_epoch_origin() {
    let (plane, binding) = with_history().await;
    let epoch = "8f2b1c34-0000-4000-8000-000000000001";
    let tail = (101..=200).map(assistant_entry).collect::<Vec<_>>();
    let origin = (1..=100).map(assistant_entry).collect::<Vec<_>>();

    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-fixture",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "tail",
            "projection": "canonical",
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 101, "maxSeq": 200, "nextSeq": 201 },
            "startCursor": { "epoch": epoch, "seq": 101 },
            "endCursor": { "epoch": epoch, "seq": 200 },
            "hasOlder": true,
            "hasNewer": false,
            "entries": tail,
            "error": serde_json::Value::Null,
        }),
    );
    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-fixture",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "before",
            "projection": "canonical",
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 1, "maxSeq": 100, "nextSeq": 101 },
            "startCursor": { "epoch": epoch, "seq": 1 },
            "endCursor": { "epoch": epoch, "seq": 100 },
            "hasOlder": false,
            "hasNewer": true,
            "entries": origin,
            "error": serde_json::Value::Null,
        }),
    );
    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-fixture",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "after",
            "projection": "canonical",
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 101, "maxSeq": 200, "nextSeq": 201 },
            "startCursor": { "epoch": epoch, "seq": 101 },
            "endCursor": { "epoch": epoch, "seq": 200 },
            "hasOlder": true,
            "hasNewer": false,
            "entries": (101..=200).map(assistant_entry).collect::<Vec<_>>(),
            "error": serde_json::Value::Null,
        }),
    );

    let mut first = plane
        .adapter
        .history(&HistoryRequest {
            binding: binding.clone(),
            cursor: None,
            page_size: 100,
        })
        .await
        .expect("a cursor-free read reaches the epoch origin");
    let mut reader = HistoryReader::start(binding.binding_id(), first.epoch);
    reader
        .accept_page(&mut first)
        .expect("the epoch-origin page is continuous from sequence one");
    assert_eq!(
        first.items.first().map(|event| event.position.sequence),
        Some(1)
    );
    assert_eq!(
        first.items.last().map(|event| event.position.sequence),
        Some(100)
    );
    let continuation = first.next.clone().expect("newer history remains");

    let mut second = plane
        .adapter
        .history(&HistoryRequest {
            binding: binding.clone(),
            cursor: Some(continuation),
            page_size: 100,
        })
        .await
        .expect("the continuation reads strictly after the origin page");
    let mut resumed = HistoryReader::resuming(binding.binding_id(), reader.anchor());
    resumed
        .accept_page(&mut second)
        .expect("the after page has no gap or overlap");
    assert_eq!(
        second.items.first().map(|event| event.position.sequence),
        Some(101)
    );
    assert_eq!(
        second.items.last().map(|event| event.position.sequence),
        Some(200)
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_timeline_request"),
        3,
        "the runtime is read tail, before, then after"
    );
}

#[tokio::test]
async fn timeline_cursor_free_read_restarts_from_a_fresh_tail_after_runtime_refetch() {
    let (plane, binding) = with_history().await;
    let invalidated_epoch = "8f2b1c34-0000-4000-8000-000000000011";
    let stable_epoch = "8f2b1c34-0000-4000-8000-000000000012";

    // The first discovery succeeds, but Paseo invalidates the numbering while
    // Kontor is walking from that tail towards the epoch origin. Nothing from
    // this attempt may escape: the only safe recovery is a new cursor-free tail.
    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-invalidated-tail",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "tail",
            "projection": "canonical",
            "epoch": invalidated_epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 3, "maxSeq": 4, "nextSeq": 5 },
            "startCursor": { "epoch": invalidated_epoch, "seq": 3 },
            "endCursor": { "epoch": invalidated_epoch, "seq": 4 },
            "hasOlder": true,
            "hasNewer": false,
            "entries": [assistant_entry(3), assistant_entry(4)],
            "error": serde_json::Value::Null,
        }),
    );
    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-invalidated-before",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "before",
            "projection": "canonical",
            "epoch": invalidated_epoch,
            "reset": true,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 1, "maxSeq": 2, "nextSeq": 3 },
            "startCursor": { "epoch": invalidated_epoch, "seq": 1 },
            "endCursor": { "epoch": invalidated_epoch, "seq": 2 },
            "hasOlder": false,
            "hasNewer": true,
            "entries": [assistant_entry(1), assistant_entry(2)],
            "error": serde_json::Value::Null,
        }),
    );

    // A fresh tail now names a stable epoch and reaches its origin. The page
    // Kontor returns must belong wholly to this second attempt.
    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-stable-tail",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "tail",
            "projection": "canonical",
            "epoch": stable_epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 3, "maxSeq": 4, "nextSeq": 5 },
            "startCursor": { "epoch": stable_epoch, "seq": 3 },
            "endCursor": { "epoch": stable_epoch, "seq": 4 },
            "hasOlder": true,
            "hasNewer": false,
            "entries": [assistant_entry(3), assistant_entry(4)],
            "error": serde_json::Value::Null,
        }),
    );
    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-stable-origin",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "before",
            "projection": "canonical",
            "epoch": stable_epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 1, "maxSeq": 2, "nextSeq": 3 },
            "startCursor": { "epoch": stable_epoch, "seq": 1 },
            "endCursor": { "epoch": stable_epoch, "seq": 2 },
            "hasOlder": false,
            "hasNewer": true,
            "entries": [assistant_entry(1), assistant_entry(2)],
            "error": serde_json::Value::Null,
        }),
    );

    let page = plane
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 2,
        })
        .await
        .expect("a fresh cursor-free walk recovers after runtime invalidation");
    assert_eq!(
        page.items
            .iter()
            .map(|event| event.position.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_timeline_request"),
        4,
        "the invalidated walk is discarded and restarted from a new tail"
    );
}

#[tokio::test]
async fn timeline_a_collapsed_projection_expands_to_one_event_per_native_sequence() {
    let (plane, binding) = with_history().await;
    // Paseo 0.9 answers every read from its projection: one entry covering a
    // tool lifecycle's two sequences.
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_COLLAPSED));

    let page = plane
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("a collapsed range is expanded rather than refused");
    let read: Vec<(u64, SessionEventKind)> = page
        .items
        .iter()
        .map(|event| (event.position.sequence, event.kind))
        .collect();
    assert_eq!(
        read,
        [(2, SessionEventKind::Log), (3, SessionEventKind::ToolCall)],
        "the absorbed sequence is a stand-in and the tool call sits at its seqEnd"
    );
}

#[tokio::test]
async fn timeline_an_older_page_folds_in_the_anchor_that_completes_inside_it() {
    let (plane, binding) = with_history().await;
    let epoch = "8f2b1c34-0000-4000-8000-000000000021";
    let page = |direction: &str, start: u64, has_older: bool, entries: Vec<serde_json::Value>| {
        serde_json::json!({
            "requestId": "req-projected",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": direction,
            "projection": "canonical",
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 1, "maxSeq": 7, "nextSeq": 8 },
            "startCursor": { "epoch": epoch, "seq": start },
            "endCursor": serde_json::Value::Null,
            "hasOlder": has_older,
            "hasNewer": false,
            "entries": entries,
            "error": serde_json::Value::Null,
        })
    };
    // call_a starts at 2 and completes at 5; Paseo anchors it at 2, so the
    // page selected by seqStart 3–4 has a hole at 5 that only the next older
    // page can fill.
    let mut straddling = tool_entry(2, "call_a");
    straddling["seqEnd"] = serde_json::json!(5);
    straddling["sourceSeqRanges"] =
        serde_json::json!([{ "startSeq": 2, "endSeq": 2 }, { "startSeq": 5, "endSeq": 5 }]);
    straddling["collapsed"] = serde_json::json!(["tool_lifecycle"]);
    for answer in [
        page(
            "tail",
            6,
            true,
            vec![tool_entry(6, "call_6"), tool_entry(7, "call_7")],
        ),
        page(
            "before",
            3,
            true,
            vec![tool_entry(3, "call_3"), tool_entry(4, "call_4")],
        ),
        page(
            "before",
            1,
            false,
            vec![user_entry(1, "msg_someone_else"), straddling],
        ),
    ] {
        plane
            .daemon
            .queue_answer_rpc("fetch_agent_timeline_request", answer);
    }

    let origin = plane
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 2,
        })
        .await
        .expect("the hole is filled from the page holding its anchor");
    let read: Vec<(u64, SessionEventKind)> = origin
        .items
        .iter()
        .map(|event| (event.position.sequence, event.kind))
        .collect();
    assert_eq!(
        read,
        [
            (1, SessionEventKind::Message),
            (2, SessionEventKind::Log),
            (3, SessionEventKind::ToolCall),
            (4, SessionEventKind::ToolCall),
            (5, SessionEventKind::ToolCall),
        ]
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_timeline_request"),
        3,
        "tail, the holed older page, then the page holding its anchor"
    );
}

#[tokio::test]
async fn timeline_a_native_gap_breaks_the_page() {
    let (plane, binding) = with_history().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_GAP));

    // Paseo declares the hole on the response itself, so the refusal happens
    // one step earlier than it did on the 0.2.5 wire: the page never becomes
    // events at all, because paging over a gap the daemon just admitted to is
    // the thing the flag exists to prevent.
    let refused = plane
        .adapter
        .history(&HistoryRequest {
            binding: binding.clone(),
            cursor: None,
            page_size: 10,
        })
        .await
        .expect_err("a page that declares a gap is not a page");
    assert_eq!(
        refused,
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::SequenceGap
        }
    );
}

#[tokio::test]
async fn timeline_a_declared_break_forces_a_canonical_refetch() {
    // Paseo puts `gap`, `reset` and `staleCursor` on the timeline *response*
    // rather than on the stream, so this is where a hole is admitted to and
    // where delivery has to stop. Each one ends the read and demands a
    // canonical refetch; none of them says anything about the run.
    for (page, reason) in [
        (TIMELINE_GAP, TimelineBreak::SequenceGap),
        (TIMELINE_RESET, TimelineBreak::EpochChanged),
        (TIMELINE_STALE_CURSOR, TimelineBreak::EpochChanged),
    ] {
        let (plane, binding) = with_history().await;
        let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
            .await
            .expect("history");
        plane
            .daemon
            .set_answer_rpc("fetch_agent_timeline_request", v(page));

        let refused = plane
            .adapter
            .subscribe_live(&LiveSubscribeRequest {
                binding: binding.clone(),
                kinds: SESSION_KINDS.iter().copied().collect(),
                strict_after: anchor,
            })
            .await
            .expect_err("a suppressed gap is a hole the control plane cannot see");
        assert_eq!(
            refused,
            RuntimeError::TimelineRefetchRequired { reason },
            "a declared break must demand a refetch"
        );
        // And it changed no lifecycle state.
        let checkpoint = plane.adapter.checkpoint();
        assert_eq!(checkpoint.bindings.len(), 1);
    }
}

#[tokio::test]
async fn timeline_a_replacement_notification_invalidates_the_saved_cursor() {
    let (plane, binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
        .await
        .expect("history");
    plane.daemon.push_stream(
        AGENT_ID,
        vec![serde_json::json!({
            "type": "agent.timeline.replacement",
            "payload": {
                "agentId": AGENT_ID,
                "epoch": "8f2b1c34-0000-4000-8000-000000000051"
            }
        })],
    );

    let refused = plane
        .adapter
        .subscribe_live(&LiveSubscribeRequest {
            binding: binding.clone(),
            kinds: SESSION_KINDS.iter().copied().collect(),
            strict_after: anchor,
        })
        .await
        .expect_err("a replacement makes every saved cursor stale");
    assert_eq!(
        refused,
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::EpochChanged
        }
    );
    // A new cursor-free canonical read is the recovery boundary. Its entries
    // come from that read, never from the replacement notification.
    let new_epoch = "8f2b1c34-0000-4000-8000-000000000051";
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "canonical-replacement", "agentId": AGENT_ID,
            "agent": null, "direction": "tail", "projection": "canonical",
            "epoch": new_epoch, "reset": false, "staleCursor": false, "gap": false,
            "window": { "minSeq": 1, "maxSeq": 1, "nextSeq": 2 },
            "startCursor": { "epoch": new_epoch, "seq": 1 },
            "endCursor": { "epoch": new_epoch, "seq": 1 },
            "hasOlder": false, "hasNewer": false, "entries": [assistant_entry(1)], "error": null,
        }),
    );
    let recovered = plane
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("cursor-free canonical recovery");
    assert_eq!(recovered.items.len(), 1);
    assert_eq!(recovered.items[0].position.sequence, 1);
    assert_ne!(recovered.items[0].position.epoch, anchor.epoch);
}

#[tokio::test]
async fn timeline_replacement_recovers_requested_and_resolved_permissions_from_agent_state() {
    for was_pending in [false, true] {
        let (plane, binding) = if was_pending {
            with_permission().await
        } else {
            with_history().await
        };
        let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
            .await
            .expect("initial history");
        let pending = |adapter: &PaseoAdapter| {
            adapter
                .checkpoint()
                .pending_permissions
                .iter()
                .any(|(id, permission)| {
                    *id == binding.binding_id() && permission.as_str() == "perm_1"
                })
        };
        assert_eq!(pending(&plane.adapter), was_pending);
        plane.daemon.push_stream(
            AGENT_ID,
            vec![serde_json::json!({
                "type": "agent.timeline.replacement",
                "payload": {"agentId": AGENT_ID, "epoch": EPOCH_RAW}
            })],
        );
        assert!(matches!(
            plane
                .adapter
                .subscribe_live(&LiveSubscribeRequest {
                    binding: binding.clone(),
                    kinds: SESSION_KINDS.iter().copied().collect(),
                    strict_after: anchor,
                })
                .await,
            Err(RuntimeError::TimelineRefetchRequired { .. })
        ));
        // A missing authoritative agent read cannot complete recovery merely
        // because canonical history itself remains available.
        plane.daemon.set_answer_rpc(
            "fetch_agent_request",
            v(fixture!("protocol/agent-not-found.json")),
        );
        plane
            .daemon
            .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
        let request = HistoryRequest {
            binding: binding.clone(),
            cursor: None,
            page_size: 10,
        };
        assert!(plane.adapter.history(&request).await.is_err());
        assert_eq!(pending(&plane.adapter), was_pending);
        plane.daemon.set_answer_rpc(
            "fetch_agent_request",
            v(if was_pending {
                AGENT
            } else {
                AGENT_PERMISSION_OPEN
            }),
        );
        plane
            .adapter
            .history(&request)
            .await
            .expect("canonical recovery refreshes permission state");
        assert_eq!(
            pending(&plane.adapter),
            !was_pending,
            "discarded lifecycle events are recovered from pendingPermissions"
        );
        if was_pending {
            plane.daemon.take_calls();
            assert!(
                plane
                    .adapter
                    .respond_permission(&permission(&binding, PermissionDecision::Allow))
                    .await
                    .is_err()
            );
            assert!(
                plane.daemon.mutations().is_empty(),
                "resolved permission is refused before sending a stale answer"
            );
        }
    }
}

#[tokio::test]
async fn timeline_canonical_history_remains_readable_for_archived_agents() {
    let (plane, binding) = with_history().await;
    plane.daemon.set_answer_rpc(
        "fetch_agent_request",
        v(fixture!("protocol/agent-not-found.json")),
    );
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_ARCHIVED_ONLY));
    let page = plane
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("terminal evidence may still read archived canonical history");
    assert!(!page.items.is_empty());
}

#[tokio::test]
async fn timeline_replacement_isolates_other_agents_and_rejects_malformed_notifications() {
    for (payload, correlation_failure) in [
        (
            serde_json::json!({ "agentId": "another-agent", "epoch": "new" }),
            true,
        ),
        (serde_json::json!({ "agentId": AGENT_ID }), false),
        (
            serde_json::json!({ "agentId": AGENT_ID, "epoch": "" }),
            false,
        ),
        (serde_json::json!({ "epoch": "new" }), false),
        (serde_json::Value::Null, false),
    ] {
        let (plane, binding) = with_history().await;
        let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
            .await
            .expect("history");
        plane.daemon.push_stream(
            AGENT_ID,
            vec![serde_json::json!({
                "type": "agent.timeline.replacement", "payload": payload,
            })],
        );
        let result = plane
            .adapter
            .subscribe_live(&LiveSubscribeRequest {
                binding,
                kinds: SESSION_KINDS.iter().copied().collect(),
                strict_after: anchor,
            })
            .await;
        if correlation_failure {
            result.expect("another agent's replacement does not invalidate this session");
        } else {
            assert!(matches!(result, Err(RuntimeError::Domain(_))));
        }
    }
}

/// ASMA-8203. The epoch a caller was given survives a restart that carries no
/// checkpoint — which is how the daemon actually starts.
///
/// `PaseoCheckpoint::fresh` is what the daemon builds its adapter with, so the
/// registry begins empty every time and allocates by first-sighting order. The
/// same seat therefore reported epoch 5, then 11, then 1 for one unchanged
/// transcript, and a tuple observed before a restart named different content
/// after it. The durable mapping is what closes that, so the test restarts the
/// way production does: fresh, then seeded from what was drained.
#[tokio::test]
async fn timeline_epochs_survive_a_fresh_restart_through_the_durable_mapping() {
    let (plane, binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
        .await
        .expect("history");

    // What the control plane would have persisted: everything allocated so far.
    let durable = plane.adapter.pending_timeline_epochs();
    assert!(
        !durable.is_empty(),
        "reading history allocates a mapping that has to be made durable"
    );
    assert!(
        durable
            .iter()
            .any(|(raw, epoch)| raw == EPOCH_RAW && *epoch == anchor.epoch),
        "the raw epoch the read resolved is the one handed over: {durable:?}"
    );
    // Reading the list does not discharge it. A caller that read and then
    // failed to commit must still find the pairs here, which is the whole
    // reason this is a peek and not a take.
    assert_eq!(
        plane.adapter.pending_timeline_epochs(),
        durable,
        "an unacknowledged mapping is still pending"
    );
    // Acknowledging is what ends the obligation, and it ends exactly that one.
    plane.adapter.ack_timeline_epochs(&durable);
    assert!(
        plane.adapter.pending_timeline_epochs().is_empty(),
        "an acknowledged mapping is no longer pending"
    );
    // Exactly what the daemon carries across a restart: the bindings come back
    // through `restore_bindings`, and the epoch registry does **not** — that is
    // the gap this repair closes, so the checkpoint is emptied of it here.
    let mut carried = plane.adapter.checkpoint();
    carried.epochs.clear();
    drop(plane);

    let restarted = Plane::build(
        daemon().journaling(AGENT_ID, EPOCH_RAW, vec![user_entry(1, "msg_someone_else")]),
        carried,
    );
    restarted
        .adapter
        .restore_timeline_epochs(&durable)
        .expect("the durable mapping is adopted");
    // Restored pairs are not pending again: they came from the store.
    assert!(
        restarted.adapter.pending_timeline_epochs().is_empty(),
        "restoring is not a fresh allocation"
    );

    // The same raw epoch resolves to the same u64 it did before the restart.
    let page = restarted
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("a fresh process reads the same session");
    assert_eq!(
        page.epoch, anchor.epoch,
        "the same raw epoch must resolve to the same Kontor epoch across a restart"
    );
}

/// The crash window: allocated but never persisted must expose nothing that
/// outlives the process.
#[tokio::test]
async fn an_undrained_epoch_allocation_does_not_survive_the_process() {
    let (plane, _binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &plane.adapter.checkpoint().bindings[0], 10)
        .await
        .expect("history");
    // Deliberately do not drain: this models a crash between allocating the
    // number and committing it.
    drop(plane);

    let restarted = Plane::build(
        daemon().journaling(AGENT_ID, EPOCH_RAW, vec![user_entry(1, "msg_someone_else")]),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    );
    // Nothing durable was handed over, so the new process is free to allocate
    // afresh — which is safe precisely because no tuple was ever exposed under
    // the lost number. What must never happen is the new process believing it
    // already knows a mapping it was never given.
    restarted
        .adapter
        .restore_timeline_epochs(&[])
        .expect("an empty durable set restores");
    assert!(
        restarted.adapter.pending_timeline_epochs().is_empty(),
        "a fresh process starts with nothing pending"
    );
    let _ = anchor;
}

/// A durable mapping that contradicts one this process already issued is a
/// renumbering, and is refused rather than silently adopted.
#[tokio::test]
async fn a_contradicting_durable_epoch_mapping_is_refused() {
    let (plane, _binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &plane.adapter.checkpoint().bindings[0], 10)
        .await
        .expect("history");
    let contradiction = vec![(EPOCH_RAW.to_owned(), anchor.epoch + 1)];
    plane
        .adapter
        .restore_timeline_epochs(&contradiction)
        .expect_err("a raw epoch cannot hold two Kontor numbers");
    // And a zero is not a epoch at all.
    plane
        .adapter
        .restore_timeline_epochs(&[("some-other-raw".to_owned(), 0)])
        .expect_err("a timeline epoch is one-based");
}

#[tokio::test]
async fn timeline_restart_keeps_the_raw_epoch_mapping() {
    let (plane, binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
        .await
        .expect("history");
    let checkpoint = plane.adapter.checkpoint();
    assert_eq!(
        checkpoint.epochs,
        vec![(EPOCH_RAW.to_owned(), anchor.epoch)],
        "the raw epoch is persisted as itself, never hashed"
    );
    drop(plane);

    let restarted = Plane::build(
        daemon().journaling(AGENT_ID, EPOCH_RAW, vec![user_entry(1, "msg_someone_else")]),
        checkpoint,
    );
    // Continuing from the persisted cursor must resolve the *same* Kontor epoch.
    // Allocating a fresh one would make the cursor point into a numbering that
    // no longer exists, and the read would silently start over.
    let page = restarted
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: Some(HistoryCursor::issue(
                RuntimeBindingSnapshot::binding_id(&restarted.adapter.checkpoint().bindings[0]),
                anchor,
            )),
            page_size: 10,
        })
        .await
        .expect("a restored cursor still resolves");
    assert_eq!(page.epoch, anchor.epoch);
}

#[tokio::test]
async fn timeline_a_renumbered_epoch_breaks_a_restored_cursor() {
    // The other half of the epoch rule, and the dangerous one. Keeping the
    // mapping is only useful if a raw epoch the mapping does *not* know is
    // refused: silently allocating a fresh Kontor epoch for it would splice a
    // renumbered transcript onto a cursor from the old numbering, and every
    // sequence after that would be a lie the continuity guard cannot see.
    let (plane, binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
        .await
        .expect("history");
    let checkpoint = plane.adapter.checkpoint();
    drop(plane);

    let restarted = Plane::build(
        daemon().journaling(
            AGENT_ID,
            "8f2b1c34-0000-4000-8000-00000000000f",
            vec![user_entry(1, "msg_someone_else")],
        ),
        checkpoint,
    );
    let refused = restarted
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: Some(HistoryCursor::issue(
                RuntimeBindingSnapshot::binding_id(&restarted.adapter.checkpoint().bindings[0]),
                anchor,
            )),
            page_size: 10,
        })
        .await
        .expect_err("a raw epoch the registry does not know is a renumbering");
    assert_eq!(
        refused,
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::EpochChanged
        }
    );
}

#[tokio::test]
async fn timeline_a_cursor_from_another_session_is_refused() {
    let (plane, binding) = with_history().await;
    let refused = plane
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: Some(HistoryCursor::issue(
                RuntimeBindingId::generate(),
                TimelinePosition::start_of(1),
            )),
            page_size: 10,
        })
        .await
        .expect_err("a foreign cursor is refused rather than reset");
    assert!(matches!(refused, RuntimeError::InvalidCursor { .. }));
}

#[tokio::test]
async fn timeline_a_permission_observed_on_a_readback_stays_pending() {
    // A raised request is a row in the agent snapshot's `pendingPermissions`,
    // and observing it is what makes answering it possible at all: a permission
    // the adapter never saw raised cannot be answered.
    let (plane, binding) = with_permission().await;
    let checkpoint = plane.adapter.checkpoint();
    assert_eq!(
        checkpoint.pending_permissions,
        vec![(binding.binding_id(), external("perm_1"))],
        "a request Paseo reports pending is pending"
    );

    resolve_permission(&plane);
    plane
        .adapter
        .respond_permission(&PermissionResponseRequest {
            binding,
            permission_id: external("perm_1"),
            response_id: MessageId::parse(MESSAGE).expect("pinned"),
            decision: PermissionDecision::Allow,
            responded_at: at("2026-08-10T09:50:00Z"),
        })
        .await
        .expect("a pending permission can be answered");
}

// ---------------------------------------------------------------------------
// message_
// ---------------------------------------------------------------------------

fn message(binding: &RuntimeBindingSnapshot, body: &str) -> SendMessageRequest {
    SendMessageRequest {
        binding: binding.clone(),
        message_id: MessageId::parse(MESSAGE).expect("pinned"),
        body: text(body),
        sent_at: at("2026-08-10T09:40:00Z"),
    }
}

#[tokio::test]
async fn message_same_id_yields_one_native_message_and_one_ack() {
    let (plane, binding) = launched().await;
    let request = message(&binding, "the next turn");

    let first = plane
        .adapter
        .send(&request)
        .await
        .expect("the message lands");
    let replay = plane.adapter.send(&request).await.expect("a retry replays");
    assert_eq!(first, replay, "a retried message replays its own result");
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "the second call never reached the wire"
    );
    assert_eq!(
        plane.daemon.journal_len(AGENT_ID),
        1,
        "exactly one native user message exists for this id"
    );
    assert_eq!(
        first.position.sequence, 1,
        "the position comes from the timeline, not from a counter this adapter kept"
    );
}

/// The delivery value, followed end to end.
///
/// Three facts, and each one is a different way for the same mistake to hide:
/// the id Kontor puts on the wire is Paseo's `messageId`, the id Paseo echoes
/// back on the resulting user message is `clientMessageId`, and only that echo
/// makes a canonical event addressable. Reading the provider's own `messageId`
/// instead would still produce an acknowledgement with a plausible position —
/// just the wrong one — so the decoy below is the assertion, not the setup.
#[tokio::test]
async fn message_only_the_echoed_client_id_positions_the_kontor_message() {
    // A user message already on the transcript whose *provider* id is the very
    // id this send is about. Nothing else in the journal can tell the two
    // fields apart.
    let decoy = entry(
        1,
        serde_json::json!({
            "type": "user_message",
            "text": "synthetic text",
            "messageId": MESSAGE,
        }),
    );
    let (plane, workspace) =
        Plane::prepared(daemon().journaling(AGENT_ID, EPOCH_RAW, vec![decoy])).await;
    let binding = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the Implement seat launches")
        .snapshot;

    let acknowledged = plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect("the message lands");

    // What went on the wire is the Kontor id, under Paseo's own field name.
    let sent = plane.daemon.sent_messages("send_agent_message_request");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0]["messageId"],
        serde_json::json!(MESSAGE),
        "the send carries the durable Kontor MessageId and never a native one"
    );

    // The echo is a second entry, and the acknowledgement's position is that
    // entry's — not the decoy's, which has held sequence 1 all along.
    assert_eq!(plane.daemon.journal_len(AGENT_ID), 2);
    assert_eq!(
        acknowledged.position.sequence, 2,
        "the acknowledgement settles on the echoed send, not on a provider id"
    );

    // And the canonical read says the same thing event by event, which is what
    // a settlement later reads: exactly one addressable Kontor message, at the
    // position the acknowledgement named.
    let page = plane
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("canonical history reads");
    assert_eq!(
        page.items
            .iter()
            .map(|event| (event.position.sequence, event.subject.clone()))
            .collect::<Vec<_>>(),
        vec![
            (1, EventSubject::None),
            (
                2,
                EventSubject::Message(MessageId::parse(MESSAGE).expect("pinned"))
            ),
        ],
        "a provider's own messageId is content, not an acknowledgement of our send"
    );
}

#[tokio::test]
async fn a_null_id_timeline_correlates_only_one_new_server_challenge() {
    let recorded = daemon().without_journal_client_message_ids();
    let (plane, workspace) = Plane::prepared(recorded).await;
    let binding = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the exact seat launches")
        .snapshot;
    plane.daemon.append_journal_item(
        AGENT_ID,
        serde_json::json!({
            "type": "user_message",
            "text": "an older uncorrelated request",
            "clientMessageId": null,
        }),
    );
    plane.daemon.append_journal_item(
        AGENT_ID,
        serde_json::json!({
            "type": "user_message",
            "text": "another older uncorrelated request",
            "clientMessageId": null,
        }),
    );
    let CorrelationChallengeBoundary {
        position: after,
        native_epoch,
    } = plane
        .adapter
        .correlation_challenge_boundary(&binding)
        .await
        .expect("the canonical tail is an exact post-history boundary");
    assert_eq!(after.sequence, 2, "the challenge starts after old history");
    let body = text("Kontor correlation challenge nonce-8118: verify the frozen artifact.");
    let expected_response = text("Confirmed: the frozen artifact and checksum are unchanged.");
    let request = CorrelationChallengeRequest {
        binding: binding.clone(),
        message_id: MessageId::parse(MESSAGE).expect("pinned"),
        body: body.clone(),
        after,
        native_epoch: native_epoch.clone(),
        may_dispatch: true,
        sent_at: at("2026-08-10T09:40:00Z"),
    };

    plane.daemon.lose_next_rpc("send_agent_message_request");
    let acknowledgement = plane
        .adapter
        .send_correlation_challenge(&request)
        .await
        .expect("canonical content reconciles the challenge after its acknowledgement is lost");
    assert_eq!(acknowledgement.message.position.sequence, 3);
    assert_eq!(
        plane.daemon.journal_client_message_ids(AGENT_ID),
        vec![None, None, None],
        "the proof does not depend on a native client id"
    );

    let mut reconcile_only = request.clone();
    reconcile_only.may_dispatch = false;
    assert_eq!(
        plane
            .adapter
            .send_correlation_challenge(&reconcile_only)
            .await
            .expect("a retry only reconciles the exact body"),
        acknowledgement
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "a durable retry never sends the challenge twice"
    );

    plane.daemon.append_journal_item(
        AGENT_ID,
        serde_json::json!({
            "type": "assistant_message",
            "text": expected_response.as_str(),
        }),
    );
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_IDLE_FINISHED));
    let completion = CorrelationChallengeCompletionRequest {
        binding: binding.clone(),
        message_id: request.message_id,
        message_position: acknowledgement.message.position,
        after: request.after,
        native_epoch,
        body: body.clone(),
        expected_response,
    };
    let terminal = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect("one exact terminal response proves the new turn");
    assert_eq!(terminal.sequence, 4);
    assert_eq!(binding.binding_id(), acknowledgement.message.binding_id);

    plane.daemon.append_journal_item(
        AGENT_ID,
        serde_json::json!({
            "type": "user_message",
            "text": body.as_str(),
            "clientMessageId": null,
        }),
    );
    let duplicate = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect_err("a repeated exact challenge body is never accepted as one turn");
    assert!(matches!(duplicate, RuntimeError::DuplicateMessage { .. }));
}

/// The exact live ASMA-8234 shape: Paseo streamed one assistant answer as 17
/// adjacent entries under one provider messageId. Only their concatenation is
/// the reply, and no single entry equals it.
const ANSWER_CHUNKS: [&str; 17] = [
    "Con", "fir", "med", ": ", "the", " fro", "zen", " art", "ifa", "ct ", "and", " che", "cks",
    "um ", "are", " unch", "anged.",
];
const ANSWER_MESSAGE_ID: &str = "msg_0e447b";

/// One challenge, sent and acknowledged, with nothing answering it yet.
async fn answered_challenge() -> (Plane, CorrelationChallengeCompletionRequest) {
    let recorded = daemon().without_journal_client_message_ids();
    let (plane, workspace) = Plane::prepared(recorded).await;
    let binding = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the exact seat launches")
        .snapshot;
    plane.daemon.append_journal_item(
        AGENT_ID,
        serde_json::json!({
            "type": "user_message",
            "text": "an older uncorrelated request",
            "clientMessageId": null,
        }),
    );
    plane.daemon.append_journal_item(
        AGENT_ID,
        serde_json::json!({
            "type": "user_message",
            "text": "another older uncorrelated request",
            "clientMessageId": null,
        }),
    );
    let CorrelationChallengeBoundary {
        position: after,
        native_epoch,
    } = plane
        .adapter
        .correlation_challenge_boundary(&binding)
        .await
        .expect("the canonical tail is an exact post-history boundary");
    let body = text("Kontor correlation challenge nonce-8234: verify the frozen artifact.");
    let expected_response = text(&ANSWER_CHUNKS.concat());
    let request = CorrelationChallengeRequest {
        binding: binding.clone(),
        message_id: MessageId::parse(MESSAGE).expect("pinned"),
        body: body.clone(),
        after,
        native_epoch: native_epoch.clone(),
        may_dispatch: true,
        sent_at: at("2026-09-19T00:40:00Z"),
    };
    let acknowledgement = plane
        .adapter
        .send_correlation_challenge(&request)
        .await
        .expect("the challenge is dispatched once");
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_IDLE_FINISHED));
    let completion = CorrelationChallengeCompletionRequest {
        binding,
        message_id: request.message_id,
        message_position: acknowledgement.message.position,
        after,
        native_epoch,
        body,
        expected_response,
    };
    (plane, completion)
}

/// Append one assistant chunk, optionally under a named provider message id.
fn append_chunk(plane: &Plane, text: &str, message_id: Option<&str>) {
    plane.daemon.append_journal_item(
        AGENT_ID,
        serde_json::json!({
            "type": "assistant_message",
            "text": text,
            "messageId": message_id,
        }),
    );
}

fn append_whole_answer(plane: &Plane, message_id: &str) {
    for chunk in ANSWER_CHUNKS {
        append_chunk(plane, chunk, Some(message_id));
    }
}

#[tokio::test]
async fn a_chunked_assistant_answer_coalesces_into_one_terminal_confirmation() {
    let (plane, completion) = answered_challenge().await;
    assert_eq!(
        ANSWER_CHUNKS.concat(),
        completion.expected_response.as_str(),
        "the fixture's chunks are exactly the expected answer"
    );
    assert!(
        !ANSWER_CHUNKS
            .iter()
            .any(|chunk| *chunk == completion.expected_response.as_str()),
        "no single chunk is the answer, which is the whole defect"
    );
    append_whole_answer(&plane, ANSWER_MESSAGE_ID);

    let terminal = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect("17 adjacent chunks under one provider id are one terminal answer");
    assert_eq!(
        terminal.sequence, 20,
        "the proved position is the group's last chunk, not its first"
    );
}

#[tokio::test]
async fn a_chunk_carried_under_another_message_id_is_not_one_answer() {
    let (plane, completion) = answered_challenge().await;
    for (index, chunk) in ANSWER_CHUNKS.iter().enumerate() {
        let id = if index == 9 {
            "msg_someone_else"
        } else {
            ANSWER_MESSAGE_ID
        };
        append_chunk(&plane, chunk, Some(id));
    }
    let refused = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect_err("chunks under two provider ids are two partial answers");
    assert!(matches!(
        refused,
        RuntimeError::ReplacementNotEvidenced { .. }
    ));
}

#[tokio::test]
async fn chunks_interrupted_by_other_content_are_not_one_answer() {
    let (plane, completion) = answered_challenge().await;
    for (index, chunk) in ANSWER_CHUNKS.iter().enumerate() {
        if index == 9 {
            plane.daemon.append_journal_item(
                AGENT_ID,
                serde_json::json!({
                    "type": "user_message",
                    "text": "an interleaved turn",
                    "clientMessageId": null,
                }),
            );
        }
        append_chunk(&plane, chunk, Some(ANSWER_MESSAGE_ID));
    }
    let refused = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect_err("non-contiguous chunks never coalesce across the interruption");
    assert!(matches!(
        refused,
        RuntimeError::ReplacementNotEvidenced { .. }
    ));
}

#[tokio::test]
async fn a_partial_chunked_answer_is_refused() {
    let (plane, completion) = answered_challenge().await;
    for chunk in ANSWER_CHUNKS.iter().take(ANSWER_CHUNKS.len() - 1) {
        append_chunk(&plane, chunk, Some(ANSWER_MESSAGE_ID));
    }
    let refused = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect_err("a prefix of the answer is not the answer");
    assert!(matches!(
        refused,
        RuntimeError::ReplacementNotEvidenced { .. }
    ));
}

#[tokio::test]
async fn extra_bytes_inside_the_group_are_refused() {
    let (plane, completion) = answered_challenge().await;
    append_whole_answer(&plane, ANSWER_MESSAGE_ID);
    append_chunk(&plane, " And one more thing.", Some(ANSWER_MESSAGE_ID));
    let refused = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect_err("the concatenation must equal the answer, not merely start with it");
    assert!(matches!(
        refused,
        RuntimeError::ReplacementNotEvidenced { .. }
    ));
}

#[tokio::test]
async fn a_whole_answer_that_is_not_terminal_is_refused() {
    let (plane, completion) = answered_challenge().await;
    append_whole_answer(&plane, ANSWER_MESSAGE_ID);
    append_chunk(&plane, "an unrelated later remark", Some("msg_later"));
    let refused = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect_err("content after the answer means the group is not the session's last word");
    assert!(matches!(
        refused,
        RuntimeError::ReplacementNotEvidenced { .. }
    ));
}

#[tokio::test]
async fn a_repeated_whole_answer_is_refused() {
    let (plane, completion) = answered_challenge().await;
    append_whole_answer(&plane, ANSWER_MESSAGE_ID);
    append_whole_answer(&plane, "msg_second_copy");
    let refused = plane
        .adapter
        .prove_correlation_challenge_completion(&completion)
        .await
        .expect_err("two whole answers are never one unique confirmation");
    assert!(matches!(refused, RuntimeError::DuplicateMessage { .. }));
}

#[tokio::test]
async fn message_a_changed_body_under_one_id_is_rejected() {
    let (plane, binding) = launched().await;
    plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect("the first body lands");

    let refused = plane
        .adapter
        .send(&message(&binding, "a different instruction"))
        .await
        .expect_err("one identifier is one effect");
    assert!(matches!(refused, RuntimeError::DuplicateMessage { .. }));
    assert_eq!(plane.daemon.journal_len(AGENT_ID), 1);
}

#[tokio::test]
async fn message_a_lost_ack_is_reconciled_rather_than_resent() {
    let (plane, binding) = launched().await;
    plane.daemon.lose_next_rpc("send_agent_message_request");
    // Paseo committed the effect before the channel died, and canonical history
    // is where that is visible.
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_MESSAGE_LANDED));

    let acknowledged = plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect("the timeline settles what the acknowledgement could not");
    assert_eq!(acknowledged.position.sequence, 1);
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "the message was never sent a second time"
    );
}

#[tokio::test]
async fn message_an_incomplete_confirmation_scan_never_authorizes_a_resend() {
    let (plane, binding) = launched().await;
    plane.daemon.lose_next_rpc("send_agent_message_request");

    let epoch = "8f2b1c34-0000-4000-8000-000000000001";
    let page = |direction: &str| {
        serde_json::json!({
            "requestId": "req-fixture",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": direction,
            "projection": "canonical",
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 102, "maxSeq": 201, "nextSeq": 202 },
            "startCursor": { "epoch": epoch, "seq": 102 },
            "endCursor": { "epoch": epoch, "seq": 201 },
            "hasOlder": true,
            "hasNewer": false,
            "entries": (102..=201).map(assistant_entry).collect::<Vec<_>>(),
            "error": serde_json::Value::Null,
        })
    };
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agent_timeline_request", page("tail"));
        for _ in 0..3 {
            plane
                .daemon
                .queue_answer_rpc("fetch_agent_timeline_request", page("before"));
        }
    }

    let request = message(&binding, "the next turn");
    let first = plane
        .adapter
        .send(&request)
        .await
        .expect_err("a partial scan cannot settle the lost acknowledgement");
    assert!(
        matches!(first, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "{first:?}"
    );

    let replay = plane
        .adapter
        .send(&request)
        .await
        .expect_err("a retry stays confirmation-unknown when the scan is incomplete");
    assert!(
        matches!(replay, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "{replay:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "stopping at a page budget is not proof that authorizes another send"
    );
}

/// OG-058. A confirming read that could not reach the daemon is not evidence
/// that nothing was delivered.
///
/// Both arms below are the same operational moment: Paseo goes away around the
/// time it is handed a message. The confirming read is the only thing that can
/// settle what happened, and when *it* cannot answer either, the one report
/// that must not be produced is a bare channel fault — the control plane turns
/// that into "nothing was changed", and an operator acting on it resends into a
/// seat that already has the instruction.
#[tokio::test]
async fn message_a_confirmation_read_that_cannot_answer_is_unconfirmed_delivery() {
    // The send is accepted, and the read that would position it dies.
    let (accepted, binding) = launched().await;
    accepted
        .daemon
        .lose_next_rpc("fetch_agent_timeline_request");
    let refused = accepted
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect_err("a read that did not answer cannot acknowledge a position");
    assert!(
        matches!(refused, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "an accepted send whose confirmation failed is unconfirmed delivery, not a dead channel: {refused:?}"
    );
    assert_eq!(
        accepted.daemon.journal_len(AGENT_ID),
        1,
        "the message really is in the transcript the read could not reach"
    );
    assert_eq!(accepted.daemon.count("rpc send_agent_message_request"), 1);

    // And the worse case, which is the one that actually happens: the channel
    // dies *during* the send, so the confirming read fails the same way.
    let (lost, binding) = launched().await;
    lost.daemon.lose_next_rpc("send_agent_message_request");
    lost.daemon.lose_next_rpc("fetch_agent_timeline_request");
    let refused = lost
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect_err("delivery began and nothing could confirm it");
    assert!(
        matches!(refused, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "a channel that died after delivery began must not report as one that never carried it: {refused:?}"
    );
    assert_eq!(
        lost.daemon.count("rpc send_agent_message_request"),
        1,
        "an unconfirmed delivery is never a licence to send again"
    );
}

#[tokio::test]
async fn message_a_history_read_keeps_confirmation_unknown_until_a_complete_proof() {
    let (plane, binding) = launched().await;
    plane.daemon.lose_next_rpc("send_agent_message_request");
    let mut absent = v(TIMELINE_MESSAGE_LANDED);
    absent["entries"] = serde_json::json!([assistant_entry(1)]);
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", absent);

    let request = message(&binding, "the next turn");
    let refused = plane
        .adapter
        .send(&request)
        .await
        .expect_err("the lost acknowledgement is initially unknown");
    assert!(matches!(
        refused,
        RuntimeError::DeliveryConfirmationUnknown { .. }
    ));

    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_MESSAGE_LANDED));
    let page = plane
        .adapter
        .history(&HistoryRequest {
            binding: binding.clone(),
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("canonical history exposes the exact message id");
    assert_eq!(page.items[0].position.sequence, 1);

    let reads_before_replay = plane.daemon.count("rpc fetch_agent_timeline_request");
    plane.daemon.lose_next_rpc("fetch_agent_timeline_request");
    let replay = plane
        .adapter
        .send(&request)
        .await
        .expect_err("one history page cannot prove uniqueness across the transcript");
    assert!(
        matches!(replay, RuntimeError::Transport { .. }),
        "{replay:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_timeline_request"),
        reads_before_replay + 1,
        "an unconfirmed retry still owes its complete canonical proof"
    );
    let proved = plane
        .adapter
        .send(&request)
        .await
        .expect("the subsequent complete scan proves one occurrence");
    assert_eq!(proved.position.sequence, 1);
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "history reconciliation never becomes a second native message"
    );
}

#[tokio::test]
async fn message_a_lost_ack_older_than_the_tail_page_is_reconciled_backwards() {
    let (plane, binding) = launched().await;
    plane.daemon.lose_next_rpc("send_agent_message_request");

    let epoch = "8f2b1c34-0000-4000-8000-000000000001";
    let newest = (102..=201).map(assistant_entry).collect::<Vec<_>>();
    plane.daemon.queue_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-fixture",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "tail",
            "projection": "canonical",
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 102, "maxSeq": 201, "nextSeq": 202 },
            "startCursor": { "epoch": epoch, "seq": 102 },
            "endCursor": { "epoch": epoch, "seq": 201 },
            "hasOlder": true,
            "hasNewer": false,
            "entries": newest,
            "error": serde_json::Value::Null,
        }),
    );
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        serde_json::json!({
            "requestId": "req-fixture",
            "agentId": AGENT_ID,
            "agent": serde_json::Value::Null,
            "direction": "before",
            "projection": "canonical",
            "epoch": epoch,
            "reset": false,
            "staleCursor": false,
            "gap": false,
            "window": { "minSeq": 101, "maxSeq": 101, "nextSeq": 102 },
            "startCursor": { "epoch": epoch, "seq": 101 },
            "endCursor": { "epoch": epoch, "seq": 101 },
            "hasOlder": false,
            "hasNewer": true,
            "entries": [user_entry(101, MESSAGE)],
            "error": serde_json::Value::Null,
        }),
    );

    let acknowledged = plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect("the backward scan finds an accepted message beyond the newest page");

    assert_eq!(acknowledged.position.sequence, 101);
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_timeline_request"),
        2,
        "reconciliation reads the newest page, then the older page"
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "an accepted message is never resent"
    );
}

#[tokio::test]
async fn message_a_lost_ack_under_a_renumbered_epoch_is_a_break_not_a_fresh_epoch() {
    let (plane, binding) = with_history().await;
    // Reading the content is what makes an epoch this session's epoch.
    drain_history(&plane.adapter, &binding, 10)
        .await
        .expect("history");
    plane.daemon.lose_next_rpc("send_agent_message_request");
    // The reconciliation's answer comes back under a raw epoch this session has
    // never been read in. "Did my message land?" cannot be answered out of a
    // numbering the question was not asked in — and allocating a fresh epoch
    // here would turn that unanswerable into a confident `no`, which authorizes
    // exactly the resend the reconciliation exists to prevent.
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        v(TIMELINE_MESSAGE_LANDED_NEW_EPOCH),
    );

    let refused = plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect_err("an unknown raw epoch during reconciliation is a break");
    assert_eq!(
        refused,
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::EpochChanged
        }
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "the message was never sent a second time"
    );
}

#[tokio::test]
async fn message_a_scan_pins_the_epoch_for_every_later_reconciliation() {
    // No `history` call anywhere in this test. A plane that is driven rather
    // than read still has to have an epoch, and the reconciliation's own scan is
    // what gives it one — otherwise the expectation is never set, and every raw
    // epoch that turns up is allocated as if it were the first.
    let (plane, binding) = launched().await;
    plane.daemon.lose_next_rpc("send_agent_message_request");
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_MESSAGE_LANDED));
    plane
        .adapter
        .send(&message(&binding, "the first turn"))
        .await
        .expect("the timeline settles what the acknowledgement could not");

    // A later reconciliation, answered under a raw epoch this session has never
    // been read in. Allocating a fresh one here answers "did it land?" out of a
    // numbering the question was never asked in, and a `no` from it authorizes
    // the resend the whole reconciliation exists to prevent.
    plane.daemon.lose_next_rpc("send_agent_message_request");
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        v(TIMELINE_MESSAGE_LANDED_NEW_EPOCH),
    );
    let refused = plane
        .adapter
        .send(&SendMessageRequest {
            binding: binding.clone(),
            message_id: MessageId::parse(MESSAGE_ALT).expect("pinned"),
            body: text("the next turn"),
            sent_at: at("2026-08-10T09:41:00Z"),
        })
        .await
        .expect_err("a renumbered epoch during a later reconciliation is a break");
    assert_eq!(
        refused,
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::EpochChanged
        }
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        2,
        "one attempt each, and neither was sent a second time"
    );
}

#[tokio::test]
async fn message_a_renumbering_between_two_pages_of_one_scan_is_a_break() {
    // No cursor exists yet — this scan is the first read of the session, so
    // there is nothing persisted for its pages to be judged against. The
    // continuity that has to hold is *within* the scan: page one arrives under
    // one epoch, and page two under another, which is Paseo renumbering the
    // transcript while it was being read.
    let (plane, binding) = launched().await;
    plane.daemon.lose_next_rpc("send_agent_message_request");
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_PAGE_ONE_OF_TWO));
    plane.daemon.set_answer_rpc(
        "fetch_agent_timeline_request",
        v(TIMELINE_PAGE_TWO_RENUMBERED),
    );

    let refused = plane
        .adapter
        .send(&message(&binding, "the first turn"))
        .await
        .expect_err("page two belongs to a transcript page one was not part of");
    assert_eq!(
        refused,
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::EpochChanged
        }
    );
    assert_eq!(
        plane.daemon.count("rpc fetch_agent_timeline_request"),
        2,
        "the scan did page on: the break is between two pages, not on the first"
    );

    // Page two carries the landed message and an open permission request, and
    // neither may leave a mark: content read out of a numbering this scan was
    // not asking in is not evidence about anything.
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "one attempt, and no resend authorized by page two"
    );
    let checkpoint = plane.adapter.checkpoint();
    assert!(
        matches!(
            checkpoint.deliveries.as_slice(),
            [(_, _, PaseoDelivery::ConfirmationUnknown)]
        ),
        "the delivery stays unconfirmed rather than acknowledged from page two"
    );
    assert!(
        checkpoint.pending_permissions.is_empty(),
        "page two's permission request was never opened"
    );
    assert!(
        checkpoint.cursors.is_empty(),
        "a scan that broke mid-way has no single epoch to claim"
    );
}

#[tokio::test]
async fn message_two_native_entries_for_one_id_are_divergence() {
    let (plane, binding) = launched().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_MESSAGE_TWICE));

    let refused = plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect_err("one id delivered twice is not a luckier answer");
    assert!(matches!(refused, RuntimeError::DuplicateMessage { .. }));
}

#[tokio::test]
async fn message_restart_replays_the_original_ack_without_a_second_send() {
    let (plane, binding) = launched().await;
    let request = message(&binding, "the next turn");
    let first = plane
        .adapter
        .send(&request)
        .await
        .expect("the message lands");

    let checkpoint = plane.adapter.checkpoint();
    assert_eq!(checkpoint.deliveries.len(), 1);
    let journal = plane.daemon.journal_len(AGENT_ID);
    drop(plane);

    // A new adapter over a new daemon that has never seen this message. If the
    // ledger did not survive, this would send again — and the count says whether
    // it did.
    let restarted = Plane::build(daemon(), checkpoint);
    let replay = restarted
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect("the restored ledger answers");
    assert_eq!(replay, first, "the acknowledgement is the same one");
    assert_eq!(
        restarted.daemon.count("rpc send_agent_message_request"),
        0,
        "a restart must not duplicate a delivery"
    );
    assert_eq!(journal, 1);
}

/// A send can be the first operation to learn an epoch. Its durability debt
/// must survive the handoff to storage and retain the same position when a
/// fresh adapter encounters another native epoch before revisiting this one.
#[tokio::test]
async fn message_delivery_epoch_survives_restart_and_interleaved_allocation() {
    let (plane, binding) = launched().await;
    assert!(plane.adapter.pending_timeline_epochs().is_empty());
    let ack = plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect("delivered under an initially unknown epoch");
    let durable = plane.adapter.pending_timeline_epochs();
    assert!(
        durable
            .iter()
            .any(|(raw, epoch)| raw == EPOCH_RAW && *epoch == ack.position.epoch)
    );
    plane.adapter.ack_timeline_epochs(&durable);
    let mut carried = plane.adapter.checkpoint();
    carried.epochs.clear();
    carried.cursors.clear();
    carried.deliveries.clear();
    drop(plane);
    let other_raw = "11111111-2222-4333-8444-555555555555";
    let restarted = Plane::build(
        daemon().journaling(AGENT_ID, other_raw, vec![user_entry(1, "unrelated")]),
        carried,
    );
    restarted
        .adapter
        .restore_timeline_epochs(&durable)
        .expect("load the committed mappings");
    let other = restarted
        .adapter
        .history(&HistoryRequest {
            binding: binding.clone(),
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("a different epoch is encountered first");
    assert_ne!(other.epoch, ack.position.epoch);
    restarted
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", v(TIMELINE_MESSAGE_LANDED));
    let page = restarted
        .adapter
        .history(&HistoryRequest {
            binding,
            cursor: None,
            page_size: 10,
        })
        .await
        .expect("the original native transcript remains addressable");
    assert_eq!(page.epoch, ack.position.epoch);
    assert!(
        page.items
            .iter()
            .any(|event| event.position == ack.position)
    );
    assert_eq!(restarted.daemon.count("rpc send_agent_message_request"), 0);
}

// ---------------------------------------------------------------------------
// permission_
// ---------------------------------------------------------------------------

/// A plane whose seat has one permission request open.
///
/// An open request is a row in the agent snapshot's `pendingPermissions`, so
/// reading *the agent* — not the transcript — is what makes it known. The seat also
/// starts with two entries of content, because the acknowledgement a resolution
/// produces is stamped at the session's last read position and a session nobody
/// has read has none.
async fn with_permission() -> (Plane, RuntimeBindingSnapshot) {
    let recorded = daemon().journaling(
        AGENT_ID,
        EPOCH_RAW,
        vec![user_entry(1, "msg_someone_else"), assistant_entry(2)],
    );
    recorded.set_answer_rpc("fetch_agent_request", v(AGENT_PERMISSION_OPEN));
    recorded.set_answer_rpc("agent_permission_response", v(PERMISSION_RESOLVED));
    let (plane, workspace) = Plane::prepared(recorded).await;
    let outcome = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the seat launches");
    drain_history(&plane.adapter, &outcome.snapshot, 10)
        .await
        .expect("history");
    // An inspect is a fresh agent readback, and that is where the pending
    // request is observed.
    plane
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: outcome.snapshot.clone(),
            requested_at: at("2026-08-10T09:45:00Z"),
        })
        .await
        .expect("an inspect reads the pending permission");
    (plane, outcome.snapshot)
}

/// Answer as Paseo would once the request has left `pendingPermissions`.
fn resolve_permission(plane: &Plane) {
    plane.daemon.set_answer_rpc("fetch_agent_request", v(AGENT));
}

fn permission(
    binding: &RuntimeBindingSnapshot,
    decision: PermissionDecision,
) -> PermissionResponseRequest {
    PermissionResponseRequest {
        binding: binding.clone(),
        permission_id: external("perm_1"),
        response_id: MessageId::parse(MESSAGE).expect("pinned"),
        decision,
        responded_at: at("2026-08-10T09:50:00Z"),
    }
}

#[tokio::test]
async fn permission_response_is_session_bound_and_idempotent() {
    let (plane, binding) = with_permission().await;
    let request = permission(&binding, PermissionDecision::Allow);
    resolve_permission(&plane);

    let first = plane
        .adapter
        .respond_permission(&request)
        .await
        .expect("the answer is applied");
    assert_eq!(first.decision, PermissionDecision::Allow);
    assert_eq!(
        first.position.sequence, 2,
        "no resolution appears in the transcript, so the acknowledgement \
         is stamped at the session's last read position rather than at an \
         invented one"
    );

    let replay = plane
        .adapter
        .respond_permission(&request)
        .await
        .expect("the same answer replays");
    assert_eq!(first, replay);
    assert_eq!(
        plane.daemon.count("rpc agent_permission_response"),
        1,
        "the replay never reached the wire"
    );

    // A contradicting answer is refused rather than applied.
    let refused = plane
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Deny))
        .await
        .expect_err("an answered request is not answerable again differently");
    assert!(matches!(refused, RuntimeError::PermissionConflict { .. }));
}

#[tokio::test]
async fn committee_permission_is_bound_to_the_exact_run_seat_and_native() {
    let run_id = ConsultationRunId::Committee(
        CommitteeRunId::parse(MINI_PROJECT).expect("a Committee run id"),
    );
    let seat_binding_id = SeatBindingId::parse(RUN_QA).expect("a consultation SeatBinding");
    let wrong_seat = SeatBindingId::parse(TEAM_RUN).expect("another SeatBinding");
    let open = consultation_agent(AGENT_PERMISSION_OPEN, run_id, seat_binding_id);
    let resolved = consultation_agent(AGENT, run_id, seat_binding_id);
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .then_answering_rpc("fetch_agent_request", open.clone())
        .then_answering_rpc("fetch_agent_request", open.clone())
        .then_answering_rpc("fetch_agent_request", open)
        .then_answering_rpc("fetch_agent_request", resolved)
        .answering_rpc("agent_permission_response", v(PERMISSION_RESOLVED));
    let plane = Plane::fresh(recorded);
    let identity = NativeRuntimeIdentity {
        runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("the runtime kind"),
        host: name(HOST_KEY),
        generation: 1,
        native_id: external(AGENT_ID),
    };

    let refused = plane
        .adapter
        .inspect_consultation_permissions(&ConsultationPermissionInspectRequest {
            resolved_route: None,
            run_id,
            seat_binding_id: wrong_seat,
            identity: identity.clone(),
            requested_at: at("2026-08-10T09:42:00Z"),
        })
        .await
        .expect_err("another logical seat cannot inspect this native");
    assert!(matches!(refused, RuntimeError::CorrelationFailed));
    assert_eq!(plane.daemon.count("rpc agent_permission_response"), 0);

    let inspection = plane
        .adapter
        .inspect_consultation_permissions(&ConsultationPermissionInspectRequest {
            resolved_route: None,
            run_id,
            seat_binding_id,
            identity: identity.clone(),
            requested_at: at("2026-08-10T09:43:00Z"),
        })
        .await
        .expect("the exact Committee filler is inspectable");
    assert_eq!(inspection.pending_permissions, vec![external("perm_1")]);

    let response_id = MessageId::parse(MESSAGE).expect("a stable response id");
    let response = plane
        .adapter
        .respond_consultation_permission(&ConsultationPermissionResponseRequest {
            resolved_route: None,
            run_id,
            seat_binding_id,
            identity,
            permission_id: external("perm_1"),
            response_id,
            decision: PermissionDecision::Allow,
            responded_at: at("2026-08-10T09:44:00Z"),
        })
        .await
        .expect("the exact pending permission is answered");
    assert_eq!(response.seat_binding_id, seat_binding_id);
    assert_eq!(response.permission_id, external("perm_1"));
    assert_eq!(response.response_id, response_id);
    assert_eq!(response.decision, PermissionDecision::Allow);
    assert_eq!(
        plane.daemon.count("rpc agent_permission_response"),
        1,
        "one exact response causes one native effect"
    );
}

#[tokio::test]
async fn consultation_recovery_retires_legacy_modes_but_refuses_another_route() {
    use kontor_runtime::adapter::ConsultationSeatRetireRequest;
    let run_id = ConsultationRunId::Committee(CommitteeRunId::parse(MINI_PROJECT).unwrap());
    let seat_binding_id = SeatBindingId::parse(RUN_QA).unwrap();
    for (mode, status) in [("plan", "idle"), ("acceptEdits", "idle"), ("plan", "error")] {
        let mut before = consultation_agent(AGENT_IDLE_FINISHED, run_id, seat_binding_id);
        before["agent"]["status"] = serde_json::json!(status);
        before["agent"]["currentModeId"] = serde_json::json!(mode);
        before["agent"]["labels"][label::READ_ONLY] = serde_json::json!("true");
        let mut archived_list = v(AGENT_LIST_ARCHIVED_ONLY);
        archived_list["entries"][0]["agent"] =
            consultation_agent(AGENT_ARCHIVED, run_id, seat_binding_id)["agent"].clone();
        archived_list["entries"][0]["agent"]["labels"][label::READ_ONLY] =
            serde_json::json!("true");
        archived_list["entries"][0]["agent"]["status"] = serde_json::json!("closed");
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
            .then_answering_rpc("fetch_agent_request", before.clone())
            .answering_rpc("fetch_agent_request", v(AGENT_NOT_FOUND))
            .answering_rpc("fetch_agents_request", archived_list);
        let plane = Plane::fresh(recorded);
        let request = ConsultationSeatRetireRequest {
            resolved_route: None,
            seat_binding_id,
            identity: NativeRuntimeIdentity {
                runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).unwrap(),
                host: name(HOST_KEY),
                generation: 1,
                native_id: external(AGENT_ID),
            },
            model_rung: model_rung(),
            route_provenance: kontor_runtime::adapter::ConsultationRouteProvenance::template(
                ContentHash::of(b"template"),
            ),
            requested_at: kontor_core::id::Timestamp::now(),
        };
        plane
            .adapter
            .retire_consultation_seat(&request)
            .await
            .unwrap();
        assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
        plane
            .adapter
            .retire_consultation_seat(&request)
            .await
            .unwrap();
        assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
        before["agent"]["model"] = serde_json::json!("foreign-model");
        plane.daemon.set_answer_rpc("fetch_agent_request", before);
        assert!(matches!(
            plane.adapter.retire_consultation_seat(&request).await,
            Err(RuntimeError::CorrelationFailed)
        ));
        assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
    }
}

/// A consultation on a per-service OpenCode alias retires as OpenCode: no
/// `kontor.read_only` and the operator-accepted fallback marker carrying the
/// route provenance hash. The matching launch writes exactly that pair.
#[tokio::test]
async fn an_opencode_alias_consultation_retires_with_its_fallback_marker() {
    use kontor_runtime::adapter::ConsultationSeatRetireRequest;
    let run_id = ConsultationRunId::Committee(CommitteeRunId::parse(MINI_PROJECT).unwrap());
    let seat_binding_id = SeatBindingId::parse(RUN_QA).unwrap();
    let requested = fleet_provenance();
    let mut before = consultation_agent(AGENT, run_id, seat_binding_id);
    before["agent"]["provider"] = serde_json::json!("opencode-zai");
    before["agent"]["model"] = serde_json::json!("zai-coding-plan/glm-5.3");
    before["agent"]["status"] = serde_json::json!("idle");
    before["agent"]["labels"][label::OPERATOR_ACCEPTED_FALLBACK] =
        serde_json::json!(requested.policy_hash.as_str());
    let archived = consultation_agent(AGENT_ARCHIVED, run_id, seat_binding_id);
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
        .then_answering_rpc("fetch_agent_request", before)
        .answering_rpc("fetch_agent_request", archived);
    let plane = Plane::fresh(recorded);
    let request = ConsultationSeatRetireRequest {
        resolved_route: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).unwrap(),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: ModelRung {
            provider: ProviderRef("opencode-zai".to_owned()),
            model: ModelRef("zai-coding-plan/glm-5.3".to_owned()),
            effort: None,
        },
        route_provenance: kontor_runtime::adapter::ConsultationRouteProvenance::fleet_configuration(
            requested.policy_hash.clone(),
        ),
        requested_at: kontor_core::id::Timestamp::now(),
    };
    plane
        .adapter
        .retire_consultation_seat(&request)
        .await
        .expect("an OpenCode alias predecessor carries the labels its retire demands");
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
}

#[tokio::test]
async fn completed_consultation_release_checks_identity_and_replays_after_lost_confirmation() {
    use kontor_runtime::adapter::ConsultationSessionReleaseRequest;
    let run_id = ConsultationRunId::Committee(CommitteeRunId::parse(MINI_PROJECT).unwrap());
    let seat_binding_id = SeatBindingId::parse(RUN_QA).unwrap();
    let archived = consultation_agent(AGENT_ARCHIVED, run_id, seat_binding_id);
    let mut archived_list = v(AGENT_LIST_ARCHIVED_ONLY);
    archived_list["entries"][0]["agent"] = archived["agent"].clone();
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
        .then_answering_rpc(
            "fetch_agent_request",
            consultation_agent(AGENT_PERMISSION_OPEN, run_id, seat_binding_id),
        )
        .answering_rpc("fetch_agent_request", v(AGENT_NOT_FOUND))
        .answering_rpc("fetch_agents_request", archived_list);
    let plane = Plane::fresh(recorded);
    let request = ConsultationSessionReleaseRequest {
        run_id,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).unwrap(),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        requested_at: kontor_core::id::Timestamp::now(),
    };
    plane
        .adapter
        .release_consultation_session(&request)
        .await
        .unwrap();
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
    plane
        .adapter
        .release_consultation_session(&request)
        .await
        .unwrap();
    assert_eq!(
        plane.daemon.count(&format!("agent archive {AGENT_ID}")),
        1,
        "archive already happened; retry must only read back"
    );
    let mut wrong = request.clone();
    wrong.seat_binding_id = SeatBindingId::parse(TEAM_RUN).unwrap();
    assert!(matches!(
        plane.adapter.release_consultation_session(&wrong).await,
        Err(RuntimeError::CorrelationFailed)
    ));
    let mut wrong_run = request;
    wrong_run.run_id = ConsultationRunId::Committee(CommitteeRunId::parse(TEAM_RUN).unwrap());
    assert!(matches!(
        plane.adapter.release_consultation_session(&wrong_run).await,
        Err(RuntimeError::CorrelationFailed)
    ));
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
}

#[tokio::test]
async fn permission_an_unknown_request_is_refused_before_dispatch() {
    let (plane, binding) = launched().await;
    plane.daemon.take_calls();
    let refused = plane
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect_err("a permission this runtime never saw raised cannot be answered");
    assert!(matches!(refused, RuntimeError::PermissionConflict { .. }));
    assert!(
        plane.daemon.mutations().is_empty(),
        "nothing was dispatched, got {:?}",
        plane.daemon.mutations()
    );
}

#[tokio::test]
async fn permission_an_unknown_delivery_is_reconciled_not_resent() {
    let (plane, binding) = with_permission().await;
    plane.daemon.lose_next_rpc("agent_permission_response");
    // Paseo applied it before the channel died, so the readback no longer
    // reports the request pending.
    resolve_permission(&plane);

    let acknowledged = plane
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect("the timeline settles what the acknowledgement could not");
    assert_eq!(acknowledged.position.sequence, 2);
    assert_eq!(
        plane.daemon.count("rpc agent_permission_response"),
        1,
        "an unknown outcome is never blindly resent"
    );
}

#[tokio::test]
async fn permission_survives_a_restart_as_the_same_acknowledgement() {
    let (plane, binding) = with_permission().await;
    resolve_permission(&plane);
    let first = plane
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect("the answer is applied");
    let checkpoint = plane.adapter.checkpoint();
    drop(plane);

    let restarted = Plane::build(daemon(), checkpoint);
    let replay = restarted
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect("the restored ledger answers");
    assert_eq!(first, replay);
    assert_eq!(
        restarted.daemon.count("rpc agent_permission_response"),
        0,
        "a restart must not duplicate a permission response"
    );
}

#[tokio::test]
async fn permission_an_open_request_survives_a_restart_and_is_answered_once() {
    let (plane, binding) = with_permission().await;

    // The request is open and unanswered. A checkpoint that forgot it would
    // make a perfectly valid answer arrive at an adapter that has never heard
    // of the request — refused for being unknown, which is not what happened.
    let checkpoint = plane.adapter.checkpoint();
    assert_eq!(
        checkpoint.pending_permissions,
        vec![(binding.binding_id(), external("perm_1"))],
        "an unanswered request survives naming the session that raised it"
    );
    drop(plane);

    let recorded = daemon().journaling(
        AGENT_ID,
        EPOCH_RAW,
        vec![user_entry(1, "msg_someone_else"), assistant_entry(2)],
    );
    recorded.set_answer_rpc("agent_permission_response", v(PERMISSION_RESOLVED));
    let restarted = Plane::build(recorded, checkpoint);
    let acknowledged = restarted
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect("a request raised before the restart is still answerable after it");
    assert_eq!(
        restarted.daemon.count("rpc agent_permission_response"),
        1,
        "the answer reached the runtime exactly once"
    );

    // And it is answered once: the restored ledger now owns the answer, so the
    // same request replays instead of dispatching a second time.
    let replay = restarted
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect("the same answer replays");
    assert_eq!(acknowledged, replay);
    assert_eq!(
        restarted.daemon.count("rpc agent_permission_response"),
        1,
        "a resolved request is never dispatched twice"
    );
}

#[tokio::test]
async fn permission_a_resolution_paseo_reports_is_never_answered_a_second_time() {
    // The operator answered it in Paseo's own UI. There is no acknowledgement of
    // Kontor's for it — no response id, no decision — only the request having
    // left `pendingPermissions`, which on this wire is the whole of the
    // evidence that somebody answered.
    let (plane, binding) = with_permission().await;
    resolve_permission(&plane);
    plane
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:46:00Z"),
        })
        .await
        .expect("a readback shows the request resolved");
    plane.daemon.take_calls();

    let refused = plane
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect_err("a request Paseo shows answered is not answerable again");
    assert!(matches!(refused, RuntimeError::PermissionConflict { .. }));
    assert!(
        plane.daemon.mutations().is_empty(),
        "nothing was dispatched, got {:?}",
        plane.daemon.mutations()
    );

    let checkpoint = plane.adapter.checkpoint();
    assert!(
        checkpoint.pending_permissions.is_empty(),
        "an answered request is not pending"
    );
    assert_eq!(
        checkpoint.resolved_in_history,
        vec![external("perm_1")],
        "the resolution is what has to survive, because no acknowledgement can"
    );
    drop(plane);

    // After the restart the daemon reports the request pending again — a
    // provider that re-raises it, or simply a readback taken before Paseo
    // settled. Without the persisted resolution it looks open, and the
    // duplicate answer the operator never asked for goes out.
    let restarted = Plane::build(daemon(), checkpoint);
    restarted
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_PERMISSION_OPEN));
    restarted
        .adapter
        .inspect(&InspectRequest {
            resolved_route: None,
            binding: binding.clone(),
            requested_at: at("2026-08-10T09:47:00Z"),
        })
        .await
        .expect("a readback");
    restarted.daemon.take_calls();

    let refused = restarted
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect_err("re-reading the request does not reopen an answered one");
    assert!(matches!(refused, RuntimeError::PermissionConflict { .. }));
    assert!(
        restarted.daemon.mutations().is_empty(),
        "nothing was dispatched after the restart, got {:?}",
        restarted.daemon.mutations()
    );
    // …and the re-read did not put it back into the pending set either. A
    // checkpoint that lists an answered request as pending is an untrue fact
    // about the plane, whether or not the refusal above happens to mask it.
    assert!(
        restarted
            .adapter
            .checkpoint()
            .pending_permissions
            .is_empty(),
        "an answered request never becomes pending again"
    );
}

// ---------------------------------------------------------------------------
// placement_ — a seat is re-proved where it is on every turn, not once
// ---------------------------------------------------------------------------

/// A launched seat whose next readback puts it somewhere else.
async fn moved(agent: &str) -> (Plane, RuntimeBindingSnapshot) {
    let (plane, binding) = launched().await;
    plane.daemon.set_answer_rpc("fetch_agent_request", v(agent));
    plane.daemon.take_calls();
    (plane, binding)
}

#[tokio::test]
async fn placement_a_moved_session_is_driven_no_further() {
    // Labels travel with an agent, so every one of these still answers its
    // census wearing the right name. Only the placement readback disagrees.
    for agent in [AGENT_OTHER_WORKSPACE, AGENT_OTHER_CWD] {
        let (plane, binding) = moved(agent).await;
        let refused = plane
            .adapter
            .resume(&ResumeRequest {
                resolved_route: None,
                binding: binding.clone(),
                requested_at: at("2026-08-10T09:20:00Z"),
            })
            .await
            .expect_err("a moved session is not resumed");
        assert!(
            matches!(refused, RuntimeError::WorkspaceMismatch { .. }),
            "got {refused:?}"
        );

        let (plane, binding) = moved(agent).await;
        let refused = plane
            .adapter
            .send(&message(&binding, "the next turn"))
            .await
            .expect_err("a moved session is not messaged");
        assert!(
            matches!(refused, RuntimeError::WorkspaceMismatch { .. }),
            "got {refused:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "the turn never reached the wire, got {:?}",
            plane.daemon.mutations()
        );
        assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
    }
}

#[tokio::test]
async fn placement_a_workspace_that_stopped_being_the_task_worktree_stops_the_turn() {
    // The agent has not moved. The *workspace* has been re-registered under it —
    // as the project root, as a plain local directory, or replaced by one Paseo
    // provisioned for itself. None of that is visible from the agent readback.
    for workspace in [
        WORKSPACE_ROOT_LOCAL,
        WORKSPACE_PASEO_OWNED,
        WORKSPACE_OTHER_PROJECT,
    ] {
        let (plane, binding) = launched().await;
        plane
            .daemon
            .set_answer_rpc("fetch_workspaces_request", v(workspace));
        plane.daemon.take_calls();

        let refused = plane
            .adapter
            .send(&message(&binding, "the next turn"))
            .await
            .expect_err("a workspace that is no longer the task worktree stops the turn");
        assert!(
            matches!(refused, RuntimeError::WorkspaceMismatch { .. }),
            "got {refused:?}"
        );
        assert_eq!(
            plane.daemon.count("rpc send_agent_message_request"),
            0,
            "the refusal came before the wire"
        );
    }
}

#[tokio::test]
async fn placement_adoption_reproves_the_workspace_before_it_writes_a_label() {
    let (plane, _) = adoptable_plane().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_FOREIGN));
    plane.adapter.authorize_adoption(PaseoAdoptionIntent {
        scope: execution_scope(),
        native_agent_id: external("agt_foreign"),
        team_run_id: team_run(),
        role_slot_id: slot("implement-a"),
        task_id: task(),
    });
    // The session is where it should be; the workspace under it is not.
    plane
        .daemon
        .set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_PASEO_OWNED));
    plane.daemon.take_calls();

    let refused = plane
        .adapter
        .adopt(&adopt_request())
        .await
        .expect_err("a session is not adopted into a worktree Paseo owns");
    assert!(
        matches!(refused, RuntimeError::WorkspaceMismatch { .. }),
        "got {refused:?}"
    );
    // Adoption's whole risk is the label write onto somebody else's session.
    assert!(
        plane.daemon.mutations().is_empty(),
        "no label was written, got {:?}",
        plane.daemon.mutations()
    );
}

#[tokio::test]
async fn placement_a_reregistered_workspace_is_not_reused_under_its_old_id() {
    // The id survives the re-registration, so every id-based check still agrees:
    // the census finds the seat, the agent reports the right workspace id, and
    // the labels are untouched. Only the workspace readback disagrees.
    for workspace in [
        WORKSPACE_ROOT_LOCAL,
        WORKSPACE_PASEO_OWNED,
        WORKSPACE_OTHER_PROJECT,
    ] {
        let (plane, _) = Plane::prepared(daemon()).await;
        plane
            .daemon
            .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
        plane
            .daemon
            .set_answer_rpc("fetch_workspaces_request", v(workspace));

        let plans = plane
            .adapter
            .reconcile_role_slots(team_run(), &[slot("implement-a")])
            .await
            .expect("the census is taken");
        // Not `Reuse`: that plans the seat's next turn there.
        assert!(
            matches!(plans.as_slice(), [PaseoSlotPlan::Blocked { .. }]),
            "a {workspace:?} workspace produced {plans:?}"
        );

        // …and not `Materialize` either, which is the other half and the one an
        // agent-side check can never reach: with no seat there yet, there is no
        // misplaced agent to notice, and the plan would *create* one in a
        // workspace that stopped being the task worktree.
        plane
            .daemon
            .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
        let plans = plane
            .adapter
            .reconcile_role_slots(team_run(), &[slot("implement-a")])
            .await
            .expect("the census is taken");
        assert!(
            matches!(plans.as_slice(), [PaseoSlotPlan::Blocked { .. }]),
            "an empty census in a {workspace:?} workspace produced {plans:?}"
        );
    }
}

#[tokio::test]
async fn placement_a_labelled_agent_outside_the_workspace_blocks_the_slot() {
    let (plane, _) = Plane::prepared(daemon()).await;
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_SLOT_MOVED));

    let plans = plane
        .adapter
        .reconcile_role_slots(team_run(), &[slot("implement-a")])
        .await
        .expect("the census is taken");
    // Neither reuse nor materialize: reusing drives the seat in the wrong tree,
    // and materializing leaves two live agents answering for one slot.
    assert!(
        matches!(plans.as_slice(), [PaseoSlotPlan::Blocked { .. }]),
        "got {plans:?}"
    );
}

// ---------------------------------------------------------------------------
// security_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn security_a_daemon_off_the_pinned_baseline_is_observed_not_driven() {
    // Every DTO, argv and label spelling here was recorded against 0.8.0, so a
    // build *older* than that was never proven to speak them and Grade A is
    // exactly the claim that it was. A newer build is a different question and
    // is driven — see `security_a_newer_daemon_is_driven_at_full_capability`,
    // which is the regression test for the 0.4.0 fleet outage an equality pin
    // caused. The degraded fixture is the other half: a build at or above the
    // baseline that withholds a required feature is just as undriveable, and
    // for a different reason.
    for (info, why) in [
        (
            SERVER_INFO_OTHER_VERSION,
            "an application version below the recorded baseline",
        ),
        (SERVER_INFO_DEGRADED, "a missing required feature"),
    ] {
        let recorded = daemon();
        recorded.set_identity(&v(info));
        let plane = Plane::fresh(recorded);

        let declared = plane
            .adapter
            .discover_capabilities()
            .await
            .expect("the runtime is still reachable, which is a separate fact");
        assert_eq!(
            declared.trust_grade,
            TrustGrade::C,
            "{why} makes a Paseo build advisory"
        );
        assert!(declared.supports(RuntimeCapability::Inspect));
        assert!(
            !declared.supports(RuntimeCapability::Launch),
            "nothing is driven on a build this adapter was not recorded against"
        );
    }
}

/// A daemon newer than the recorded baseline is driven, not quarantined.
///
/// The regression test for a real outage: Paseo `0.4.0` shipped, the baseline
/// was compared for equality, and every binding in the realm became
/// unattestable at once — bindings frozen under `0.3.1` assert capabilities a
/// build the adapter refused to recognize is not credited with. Nothing on the
/// wire had changed. A version above the floor is now driven at full
/// capability, and a genuine removal is caught by the required-feature check
/// instead, which asks the daemon what it can do rather than inferring it from
/// a number.
#[tokio::test]
async fn security_a_newer_daemon_is_driven_at_full_capability() {
    let recorded = daemon();
    recorded.set_identity(&v(SERVER_INFO_NEWER_VERSION));
    let plane = Plane::fresh(recorded);

    let declared = plane
        .adapter
        .discover_capabilities()
        .await
        .expect("the runtime is reachable");

    assert_eq!(
        declared.trust_grade,
        TrustGrade::A,
        "a release above the baseline advertising every required feature is authoritative"
    );
    assert!(
        declared.supports(RuntimeCapability::Launch),
        "a newer Paseo is driven rather than quarantined"
    );
    assert!(declared.supports(RuntimeCapability::PrepareWorkspace));
}

#[tokio::test]
async fn security_an_oversized_frame_is_refused_at_every_acceptance_point() {
    let oversized = serde_json::json!({ "filler": "x".repeat(MAX_FRAME_BYTES) });
    let bound = RuntimeError::Transport {
        rule: "frame exceeded the bounded frame size",
    };

    // The request/response half: an answer is refused before it is parsed into
    // anything the adapter would then act on.
    let (plane, binding) = with_history().await;
    plane
        .daemon
        .set_answer_rpc("fetch_agent_timeline_request", oversized.clone());
    let refused = plane
        .adapter
        .history(&HistoryRequest {
            binding: binding.clone(),
            cursor: None,
            page_size: 10,
        })
        .await
        .expect_err("an oversized answer is refused");
    assert_eq!(refused, bound);
    let reads = plane.daemon.sent_messages("fetch_agent_timeline_request");
    let limits: Vec<_> = reads
        .iter()
        .map(|read| read["limit"].as_u64().unwrap())
        .collect();
    assert_eq!(
        limits,
        [10, 5, 2, 1],
        "one oversized entry remains refused after bounded read retries"
    );

    // The pushed half: a subscription frame is bounded too, and refused before
    // the epoch registry or the timeline guard sees it.
    let (plane, binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
        .await
        .expect("history");
    plane.daemon.push_stream(AGENT_ID, vec![oversized]);
    let refused = plane
        .adapter
        .subscribe_live(&LiveSubscribeRequest {
            binding: binding.clone(),
            kinds: SESSION_KINDS.iter().copied().collect(),
            strict_after: anchor,
        })
        .await
        .expect_err("an oversized stream frame is refused");
    assert_eq!(refused, bound);
    // And it changed no lifecycle state.
    plane
        .adapter
        .issued_binding(&binding)
        .await
        .expect("the binding is untouched by a refused frame");
}

#[tokio::test]
async fn security_no_endpoint_or_credential_reaches_a_ledger_checkpoint_or_error() {
    let (plane, binding) = launched().await;
    plane
        .adapter
        .send(&message(&binding, "the next turn"))
        .await
        .expect("a message");

    let ledger = format!("{:?}", plane.daemon.calls());
    let checkpoint = format!("{:?}", plane.adapter.checkpoint());
    let surfaces = [ledger, checkpoint, format!("{:?}", plane.adapter.config())];
    for surface in &surfaces {
        for forbidden in [
            "--host",
            "http://",
            "https://",
            "password",
            "@",
            "the next turn",
        ] {
            assert!(
                !surface.contains(forbidden),
                "a client-visible surface must not carry {forbidden}: {surface}"
            );
        }
    }
    // What it *does* carry is the non-secret host key, which is the whole point
    // of storing a key rather than a target.
    assert!(surfaces[1].contains(HOST_KEY));
}

#[tokio::test]
async fn security_every_lifecycle_command_is_argv_json_and_hostless() {
    let (plane, _) = launched().await;
    for call in plane.daemon.calls() {
        assert!(
            !call.contains("--host") && !call.contains(CWD),
            "a ledger entry must be a subcommand and an id, got {call}"
        );
    }
    // The commands themselves ask for JSON and never carry the host, which the
    // transport owns.
    for command in [
        PaseoCommand::version(),
        any_workspace_create(),
        any_agent_run(),
        PaseoCommand::agent_stop(AGENT_ID),
        PaseoCommand::agent_archive(AGENT_ID),
        PaseoCommand::agent_reload(AGENT_ID),
        PaseoCommand::workspace_archive(WORKSPACE_ID),
        PaseoCommand::agent_update_labels(AGENT_ID, &BTreeMap::new()),
    ] {
        assert!(command.argv().iter().any(|argument| argument == "--json"));
        assert!(!command.argv().iter().any(|argument| argument == "--host"));
    }
}

#[tokio::test]
async fn security_the_full_label_set_is_planted_and_verified() {
    let (plane, binding) = launched().await;
    // Every label key the plan names travels, and the readback is what proves
    // it: a launch whose agent lacks one is refused, which the placement tests
    // above exercise from the other side.
    let record = plane
        .adapter
        .seat_record(binding.binding_id())
        .expect("a seat record");
    assert_eq!(record.agent_id.as_str(), AGENT_ID);
    let answer: serde_json::Value = v(AGENT);
    for key in label::ALL {
        assert!(
            answer["agent"]["labels"].get(*key).is_some(),
            "{key} must be planted on the agent"
        );
    }
    assert!(
        answer["agent"]["labels"].get(label::PARENT_AGENT).is_none(),
        "Kontor-owned seats must remain top-level in the attested workspace"
    );
}

/// A legacy internal-id leak is repaired on the same AgentRun/native session,
/// and a second pass proves idempotence by issuing no second label mutation.
#[tokio::test]
async fn security_session_label_reconcile_repairs_the_external_epic_key_in_place_once() {
    let plane = Plane::fresh(daemon());
    plane
        .adapter
        .prepare_project("prepare-label-repair-project", &project_name())
        .await
        .expect("the epic project is prepared");
    let container = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect("the task container is prepared")
        .snapshot;
    let binding_id = RuntimeBindingId::generate();
    let authority = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_IMPLEMENT),
            binding_id,
            replaces: None,
            requested_at: at("2026-08-20T05:00:00Z"),
        })
        .await
        .expect("the seat is admitted")
        .into_authority()
        .expect("new launch authority");
    let launched = plane
        .adapter
        .launch(&authority.into_request(LaunchParts {
            scope: execution_scope(),
            display_name: name("Implement • KON-19"),
            agent_run_id: run(RUN_IMPLEMENT),
            team_run_id: team_run(),
            role_slot_id: slot("implement-a"),
            task_id: task(),
            binding_id,
            placement: Some(LaunchPlacement::Container(container.clone())),
            cwd: root(),
            account_profile_id: None,
            prompt: text("bootstrap the role"),
            model_rung: model_rung(),
            context_policy: standard_context_policy(),
            autonomy: kontor_core::spec::SeatAutonomy::standard(),
            requested_at: at("2026-08-20T05:00:00Z"),
        }))
        .await
        .expect("the seat launches");

    let mut leaked = v(AGENT);
    leaked["agent"]["labels"][label::JIRA_EPIC] = serde_json::json!(MINI_PROJECT);
    leaked["agent"]["title"] =
        serde_json::json!("SWE · grid-column-ops-and-question-ownership-invariant");
    plane.daemon.queue_answer_rpc("fetch_agent_request", leaked);
    let mut corrected = v(AGENT);
    corrected["agent"]["title"] = serde_json::json!("Implement • KON-11");
    plane
        .daemon
        .queue_answer_rpc("fetch_agent_request", corrected);
    plane.daemon.set_answer(
        &PaseoCommand::agent_update(AGENT_ID, Some("Implement • KON-11"), &BTreeMap::new()),
        r#"{"agentId":"agt_implement"}"#,
    );

    let request = ReconcileSessionLabelsRequest {
        binding: launched.snapshot.clone(),
        scope: execution_scope(),
        team_run_id: team_run(),
        role_slot_id: slot("implement-a"),
        desired_title: name("Implement • KON-11"),
        container,
        requested_at: at("2026-08-20T05:01:00Z"),
    };
    let mut restricted = v(SERVER_INFO_NEWER_VERSION);
    restricted["permissions"] = serde_json::json!(["workspace.read", "workspace.manage"]);
    plane.daemon.set_identity(&restricted);
    plane.daemon.take_calls();
    assert!(matches!(
        plane.adapter.reconcile_session_labels(&request).await,
        Err(RuntimeError::UnsupportedCapability { .. })
    ));
    assert!(
        plane.daemon.mutations().is_empty(),
        "workspace management cannot update agent labels"
    );
    plane.daemon.set_identity(&v(SERVER_INFO_NEWER_VERSION));
    let repaired = plane
        .adapter
        .reconcile_session_labels(&request)
        .await
        .expect("the stale labels are repaired");
    assert!(repaired.changed);
    assert_eq!(repaired.identity, *launched.snapshot.identity());
    assert_eq!(repaired.title, "Implement • KON-11");
    assert_eq!(
        repaired.labels.get(label::JIRA_EPIC).map(String::as_str),
        Some("ASMA-7744")
    );
    assert_eq!(
        repaired.labels.get(label::PROJECT_ID).map(String::as_str),
        Some(MINI_PROJECT)
    );
    assert_eq!(plane.daemon.count("agent update agt_implement"), 1);
    assert_eq!(
        plane.daemon.titles("agent update agt_implement"),
        ["Implement • KON-11"],
        "the same mutation repairs the canonical seat title"
    );

    for _ in 0..2 {
        let mut corrected = v(AGENT);
        corrected["agent"]["title"] = serde_json::json!("Implement • KON-11");
        plane
            .daemon
            .queue_answer_rpc("fetch_agent_request", corrected);
    }
    let replayed = plane
        .adapter
        .reconcile_session_labels(&request)
        .await
        .expect("already-correct labels are unchanged");
    assert!(!replayed.changed);
    assert_eq!(replayed.identity, repaired.identity);
    assert_eq!(
        plane.daemon.count("agent update agt_implement"),
        1,
        "an idempotent repair performs no second mutation"
    );
}

#[tokio::test]
async fn seat_retitle_accepts_an_older_persisted_generation_and_refuses_a_future_one() {
    let mut stale = v(AGENT);
    stale["agent"]["title"] = serde_json::json!("LSA descriptive title");
    let mut corrected = stale.clone();
    corrected["agent"]["title"] = serde_json::json!("LSA • ASMA-7675 • QNR-P1");
    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(
                &PaseoCommand::agent_update(
                    AGENT_ID,
                    Some("LSA • ASMA-7675 • QNR-P1"),
                    &BTreeMap::new(),
                ),
                r#"{"agentId":"agt_implement"}"#,
            )
            .then_answering_rpc("fetch_agent_request", stale)
            .answering_rpc("fetch_agent_request", corrected),
    );
    let adapter = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(2, name(HOST_KEY)),
    )
    .expect("the restarted adapter builds");
    let durable_identity = NativeRuntimeIdentity {
        runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
        host: name(HOST_KEY),
        generation: 1,
        native_id: external(AGENT_ID),
    };
    let request = RetitleSeatRequest {
        identity: durable_identity.clone(),
        provider_session_id: Some(external("prov_sess_1")),
        container_native_id: external(WORKSPACE_ID),
        desired_title: name("LSA • ASMA-7675 • QNR-P1"),
        requested_at: at("2026-08-20T05:02:00Z"),
    };

    let applied = adapter
        .retitle_seat(&request)
        .await
        .expect("the generation-one seat is repaired by generation two");
    assert_eq!(applied.identity, durable_identity);
    assert_eq!(applied.provider_session_id, request.provider_session_id);
    assert_eq!(applied.container_native_id, request.container_native_id);
    assert_eq!(applied.observed_title, request.desired_title.as_str());

    let current = RetitleSeatRequest {
        identity: NativeRuntimeIdentity {
            generation: 2,
            ..durable_identity.clone()
        },
        ..request.clone()
    };
    let current_preview = adapter
        .preview_retitle_seat(&current)
        .await
        .expect("the current runtime generation is inside the accepted bound");
    assert_eq!(current_preview.identity, current.identity);
    assert!(!current_preview.changed);

    let future = RetitleSeatRequest {
        identity: NativeRuntimeIdentity {
            generation: 3,
            ..durable_identity
        },
        desired_title: name("must not apply"),
        ..request
    };
    let refused = adapter.retitle_seat(&future).await;
    assert!(matches!(refused, Err(RuntimeError::StaleBinding { .. })));
    assert_eq!(
        recorded.count("agent update agt_implement"),
        1,
        "a future generation is refused before mutation"
    );
}

#[tokio::test]
async fn seat_retitle_classifies_an_exact_missing_native_agent_as_stale() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering_rpc(
            "fetch_agent_request",
            v(fixture!("protocol/agent-not-found.json")),
        );
    let plane = Plane::fresh(recorded);
    let request = RetitleSeatRequest {
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external("agt_kontor_does_not_exist"),
        },
        provider_session_id: None,
        container_native_id: external(WORKSPACE_ID),
        desired_title: name("LSA • ASMA-7675 • QNR-P1"),
        requested_at: at("2026-08-20T05:03:00Z"),
    };

    let refused = plane.adapter.preview_retitle_seat(&request).await;
    assert!(matches!(refused, Err(RuntimeError::StaleBinding { .. })));
    assert_eq!(
        plane.daemon.count("agent update agt_kontor_does_not_exist"),
        0,
        "a missing exact identity is evidence only and must not create or rename a seat"
    );
}

#[tokio::test]
async fn seat_retitle_classifies_an_exact_archived_native_agent_as_stale() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering_rpc(
            "fetch_agent_request",
            v(fixture!("protocol/agent-archived.json")),
        )
        .answering_rpc(
            "fetch_agent_request",
            v(fixture!("protocol/agent-archived.json")),
        );
    let plane = Plane::fresh(recorded);
    let request = RetitleSeatRequest {
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        provider_session_id: None,
        // The active ASW was recovered after this exact Advisor archived, so
        // its migration target names the successor workspace while the native
        // history still names the predecessor. Lifecycle inspection must not
        // misclassify that expected historical parent difference as a live
        // correlation failure.
        container_native_id: external("wks_recovered_asw"),
        desired_title: name("SA"),
        requested_at: at("2026-08-20T05:04:00Z"),
    };

    let refused = plane.adapter.preview_retitle_seat(&request).await;
    assert!(matches!(refused, Err(RuntimeError::StaleBinding { .. })));
    let inspected = plane
        .adapter
        .inspect_persistent_seat(&request)
        .await
        .expect("the same exact archived identity has a lifecycle readback");
    assert_eq!(inspected.identity, request.identity);
    assert_eq!(inspected.state, PersistentSeatNativeState::Archived);
    assert_eq!(
        plane.daemon.count("agent update agt_implement"),
        0,
        "an archived exact identity is historical evidence and must not be renamed"
    );
}

// ---------------------------------------------------------------------------
// compaction_
// ---------------------------------------------------------------------------

#[tokio::test]
async fn compaction_is_reported_unsupported_and_never_simulated() {
    let (plane, _) = launched().await;
    assert_eq!(
        plane.adapter.compaction_status(false),
        PaseoCompaction::Unsupported
    );
    assert_eq!(
        plane.adapter.compaction_status(true),
        PaseoCompaction::Pending,
        "a policy that demands a compacted seat blocks rather than proceeds"
    );
    // And nothing was reloaded, replaced or archived to pretend otherwise.
    assert!(
        !plane
            .daemon
            .calls()
            .iter()
            .any(|call| call.starts_with("agent reload") || call.starts_with("agent archive")),
        "compaction is never simulated with a reload or a replacement"
    );
}

// ---------------------------------------------------------------------------
// transport_ — the session socket's own fail-closed rules
// ---------------------------------------------------------------------------

#[tokio::test]
async fn transport_an_unrecognized_app_version_refuses_every_driving_operation() {
    // The pushed identity is the gate, and it is checked before anything is
    // driven rather than after something has already been started. A daemon on
    // an unrecognized build stays observable — that is what keeps an unknown
    // Paseo visible in the adoption inbox — and every operation that would
    // change it is refused as exactly the capability it is.
    let recorded = daemon();
    recorded.set_identity(&v(SERVER_INFO_OTHER_VERSION));
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-1", &project_name())
        .await
        .expect("reading the project list is not driving anything");
    plane.daemon.take_calls();

    let refused = plane
        .prepare_workspace()
        .await
        .expect_err("an undeclared capability produces no effect");
    assert_eq!(
        refused,
        RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareWorkspace
        }
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "the refusal happened before the wire, got {:?}",
        plane.daemon.mutations()
    );
}

#[tokio::test]
async fn transport_a_wrong_request_correlation_fails_closed() {
    // Two shapes of the same defect, and the second is the one an id-only check
    // lets through: an answer stamped with somebody else's correlation id, and
    // an answer stamped with *this* id that is a different kind of answer
    // entirely. Both would decide a placement rule from a frame about something
    // else, so both refuse.
    for (inject, why) in [
        (
            "misroute" as &str,
            "an answer carrying another request's id",
        ),
        ("wrong-type", "a same-id answer of another response type"),
    ] {
        let (plane, binding) = launched().await;
        plane.daemon.take_calls();
        if inject == "misroute" {
            plane.daemon.misroute_next_rpc("fetch_agent_request");
        } else {
            plane
                .daemon
                .wrong_response_type_next_rpc("fetch_agent_request");
        }

        let refused = plane
            .adapter
            .inspect(&InspectRequest {
                resolved_route: None,
                binding: binding.clone(),
                requested_at: at("2026-08-10T10:00:00Z"),
            })
            .await
            .expect_err("{why} is not this request's answer");
        assert!(
            matches!(refused, RuntimeError::Transport { .. }),
            "{why} must fail closed, got {refused:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "a misrouted answer changes nothing, got {:?}",
            plane.daemon.mutations()
        );
    }
}

#[tokio::test]
async fn transport_an_unsolicited_frame_for_another_agent_never_drains_for_this_one() {
    // The socket is multiplexed, so agent B's pushed frames arrive on the same
    // connection as agent A's answers. Routing them by arrival — or by the
    // subscription that happens to be open — would splice another session's
    // content into this one's timeline, at sequence numbers that look perfectly
    // ordinary.
    let (plane, binding) = with_history().await;
    let (_, anchor) = drain_history(&plane.adapter, &binding, 10)
        .await
        .expect("history");
    plane.daemon.push_stream(
        AGENT_ID,
        vec![
            stream_entry("agt_qa", 5, EPOCH_RAW),
            stream_entry(AGENT_ID, 5, EPOCH_RAW),
        ],
    );

    let mut live = plane
        .adapter
        .subscribe_live(&LiveSubscribeRequest {
            binding: binding.clone(),
            kinds: SESSION_KINDS.iter().copied().collect(),
            strict_after: anchor,
        })
        .await
        .expect("a live subscription");
    let mut delivered = Vec::new();
    while let Some(event) = live.next_event() {
        delivered.push(event.expect("no break").position.sequence);
    }
    assert_eq!(
        delivered,
        vec![5],
        "exactly this agent's frame is delivered, once"
    );

    // …and the other agent's frame is still where it belongs, unread by this
    // session's drain.
    let theirs = plane
        .daemon
        .drain_stream("agt_qa")
        .await
        .expect("the other agent's queue");
    assert_eq!(
        theirs.len(),
        1,
        "agent B's frame was buffered for agent B, not consumed by agent A"
    );
}

#[tokio::test]
async fn permission_an_acknowledgement_for_another_agent_is_refused() {
    // The resolution frame is correlated by the permission request id, and that
    // id is all it shares with the answer. So the agent it names is checked too:
    // a resolution about somebody else's session, carrying the id this request
    // was sent under, would otherwise close a permission on evidence from
    // another conversation.
    let (plane, binding) = with_permission().await;
    resolve_permission(&plane);
    plane.daemon.set_answer_rpc(
        "agent_permission_response",
        v(PERMISSION_RESOLVED_OTHER_AGENT),
    );

    let refused = plane
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect_err("a resolution about another agent is not this answer");
    assert_eq!(
        refused,
        RuntimeError::Transport {
            rule: "runtime acknowledged something other than this permission answer"
        }
    );
}

// ---------------------------------------------------------------------------
// Context policy and compaction
// ---------------------------------------------------------------------------

fn compaction_policy(
    enforcement: kontor_core::spec::ContextEnforcement,
) -> kontor_core::spec::ContextPolicySnapshot {
    let declared = kontor_core::spec::ContextWindowPolicy {
        enforcement,
        ..kontor_core::spec::ContextWindowPolicy::standard()
    };
    let resolved =
        kontor_core::spec::resolve_context_window(&kontor_core::spec::ContextPolicyInputs {
            role_slot: Some(&declared),
            ..kontor_core::spec::ContextPolicyInputs::default()
        })
        .expect("the slot declaration resolves");
    let requested =
        kontor_core::spec::RequestedContextPolicy::of(&resolved, kontor_core::id::SCHEMA_VERSION);
    // Paseo declares no context configuration, so the effective half is derived
    // against an unsupported runtime — which is what `not_enforced` means.
    let effective = kontor_core::spec::EffectiveContextPolicy::derive(
        &requested,
        &kontor_core::spec::ContextWindowBounds::unknown(),
        false,
    )
    .expect("best effort derives against an incapable runtime");
    kontor_core::spec::ContextPolicySnapshot::freeze(
        requested,
        effective,
        at("2026-08-10T09:00:00Z"),
    )
    .expect("both halves freeze")
}

/// The current daemon surface exposes neither capability, and says so.
#[tokio::test]
async fn the_current_daemon_advertises_no_context_or_compaction_capability() {
    let (plane, _) = launched().await;
    let declared = plane
        .adapter
        .discover_capabilities()
        .await
        .expect("capabilities are discoverable");

    assert!(
        !declared.supports(RuntimeCapability::ContextPolicy),
        "Paseo exposes no per-seat context configuration"
    );
    assert!(
        !declared.supports(RuntimeCapability::Compact),
        "Paseo exposes no compaction operation"
    );
    // Unknown bounds stay unknown: no number is invented on the daemon's behalf.
    assert_eq!(declared.limits.context_window.safe_ceiling_tokens, None);
    assert_eq!(declared.limits.context_window.minimum_trigger_tokens, None);
}

/// MUT-CTX-05. Reporting an unenforced Paseo compaction as `Confirmed` makes
/// this fail — and so does substituting any daemon mutation for it.
#[tokio::test]
async fn best_effort_compaction_is_reported_not_enforced_and_mutates_nothing() {
    let (plane, binding) = launched().await;
    let before = binding.identity().clone();
    plane.daemon.take_calls();

    let receipt = plane
        .adapter
        .compact(&kontor_runtime::request::CompactRequest {
            binding: binding.clone(),
            receipt_id: kontor_core::id::CompactionReceiptId::generate(),
            trigger: kontor_core::compaction::CompactionTrigger::Threshold,
            policy: compaction_policy(kontor_core::spec::ContextEnforcement::BestEffort),
            context_pack_hash: kontor_core::id::ContentHash::of(b"context-pack"),
            handoff_hash: None,
            requested_at: at("2026-08-10T09:30:00Z"),
        })
        .await
        .expect("an incapable daemon reports rather than fails");

    assert_eq!(
        receipt.status,
        kontor_core::compaction::CompactionStatus::NotEnforced
    );
    assert_ne!(
        receipt.status,
        kontor_core::compaction::CompactionStatus::Confirmed
    );
    // Nothing was re-read, because nothing was done.
    assert_eq!(receipt.native_after, None);
    assert!(receipt.telemetry.is_unknown());

    // The substitutions that would look like compaction from outside, and are
    // all a different session: none of them happened.
    assert!(
        plane.daemon.mutations().is_empty(),
        "an unsupported compaction must emit no daemon mutation, got {:?}",
        plane.daemon.mutations()
    );
    for forbidden in [
        "reload", "archive", "close", "cancel", "create", "spawn", "replace",
    ] {
        assert!(
            !plane
                .daemon
                .calls()
                .iter()
                .any(|call| call.contains(forbidden)),
            "`{forbidden}` is not a compaction substitute, got {:?}",
            plane.daemon.calls()
        );
    }
    // The seat is still the same native session it was.
    assert_eq!(binding.identity(), &before);
}

/// A `required` policy never reaches a Paseo seat at all.
///
/// The approved policy allows either branch — block reuse with `pending`, or
/// reject the launch before any effect. On this daemon it is the second, and it
/// happens at the earliest possible moment: the effective half cannot even be
/// derived, so no launch is ever assembled, let alone dispatched.
///
/// That is stronger than a `pending` receipt would be, and it is why a required
/// seat cannot silently run unenforced here.
#[tokio::test]
async fn a_required_policy_cannot_be_frozen_for_a_seat_this_daemon_runs() {
    let declared = kontor_core::spec::ContextWindowPolicy {
        enforcement: kontor_core::spec::ContextEnforcement::Required,
        ..kontor_core::spec::ContextWindowPolicy::standard()
    };
    let resolved =
        kontor_core::spec::resolve_context_window(&kontor_core::spec::ContextPolicyInputs {
            role_slot: Some(&declared),
            ..kontor_core::spec::ContextPolicyInputs::default()
        })
        .expect("the slot declaration resolves");
    let requested =
        kontor_core::spec::RequestedContextPolicy::of(&resolved, kontor_core::id::SCHEMA_VERSION);

    let refused = kontor_core::spec::EffectiveContextPolicy::derive(
        &requested,
        &kontor_core::spec::ContextWindowBounds::unknown(),
        // Paseo declares no `ContextPolicy` capability.
        false,
    )
    .expect_err("a required policy cannot be honoured by this daemon");
    assert!(matches!(
        refused,
        kontor_core::DomainError::MissingEvidence { .. }
    ));
}

// ---------------------------------------------------------------------------
// OP-02 · container projection
// ---------------------------------------------------------------------------

const NODE_A: &str = "01890000-0000-7000-8000-0000000000b1";
const NODE_B: &str = "01890000-0000-7000-8000-0000000000b2";
const WORKSPACE_LIST_NODE: &str = fixture!("protocol/workspace-list-node.json");
const WORKSPACE_LIST_NODE_STALE_TITLE: &str =
    fixture!("protocol/workspace-list-node-stale-title.json");
/// What the plane's own scope renders for `NODE_A`'s task-scoped container.
const CANONICAL_NODE_TITLE: &str = "TSW · ASMA-7755 · KON-11";
const WORKSPACE_LIST_OTHER_NODE: &str = fixture!("protocol/workspace-list-other-node.json");
const WORKSPACE_NODE_OTHER_PROJECT: &str = fixture!("protocol/workspace-node-other-project.json");

fn node(text: &str) -> TopologyNodeId {
    TopologyNodeId::parse(text).expect("a canonical node id")
}

fn topology() -> TopologySnapshot {
    TopologySnapshot {
        spec_id: kontor_core::id::TopologySpecId::generate(),
        version: kontor_core::id::SpecVersion::FIRST,
        canonical_hash: ContentHash::parse(&"b".repeat(64)).expect("a canonical hash"),
    }
}

/// The bound epic project every child below is placed in.
fn bound_root(node_id: TopologyNodeId) -> ContainerBinding {
    ContainerBinding {
        id: ContainerBindingId::generate(),
        topology_node_id: node_id,
        projection: ContainerProjection::NativeRoot,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("a runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(PROJECT_ID),
        },
        root: None,
        bound_at: at("2026-08-16T09:00:00Z"),
    }
}

fn child_request(node_id: TopologyNodeId, parent: Option<ContainerBinding>) -> ContainerRequest {
    ContainerRequest {
        container_binding_id: ContainerBindingId::generate(),
        topology_node_id: node_id,
        topology: topology(),
        scope: Some(execution_scope()),
        capabilities: vec![
            NodeProjectionCapability::NativeChild,
            NodeProjectionCapability::SessionHost,
        ],
        display_name: name("TSW · ASMA-7755 · KON-11"),
        parent,
        cwd: Some(WorkspaceRoot::parse(CWD).expect("an absolute path")),
        bound_native_id: None,
        epic_container: false,
        task_id: None,
        team_run_id: None,
        requested_at: at("2026-08-16T09:05:00Z"),
    }
}

#[tokio::test]
async fn exact_container_inspection_preserves_raw_uuid_titles_and_native_identity() {
    let raw_title = "01890000-0000-7000-8000-0000000000ff";
    let mut projects = v(PROJECT_LIST);
    projects["projects"][0]["projectDisplayName"] = serde_json::json!(raw_title);
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", projects)
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);
    let root_binding = bound_root(node(NODE_B));

    let root_readback = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: root_binding.clone(),
            native_parent: None,
            scope: Some(epic_execution_scope()),
            epic_container: true,
            requested_at: at("2026-09-06T12:00:00Z"),
        })
        .await
        .expect("the exact persisted project is inspected");
    assert_eq!(root_readback.observed_kind, ObservedContainerKind::Project);
    assert_eq!(root_readback.visible_title, raw_title);
    assert_eq!(root_readback.canonical_cwd.as_ref(), Some(&root()));
    assert_eq!(root_readback.native_parent, None);
    assert_eq!(root_readback.binding.identity, root_binding.identity);
    assert_eq!(root_readback.observed_at, at("2026-09-06T12:00:00Z"));
    assert_eq!(
        root_readback.correlation.label.topology_node_id(),
        node(NODE_B)
    );
    assert_eq!(
        plane
            .adapter
            .project_binding()
            .expect("only exact ESW inspection may rehydrate the project")
            .project_id,
        external(PROJECT_ID)
    );

    let child_binding = ContainerBinding {
        id: ContainerBindingId::generate(),
        topology_node_id: node(NODE_A),
        projection: ContainerProjection::NativeChild,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(WORKSPACE_ID),
        },
        root: Some(root()),
        bound_at: at("2026-08-16T09:05:00Z"),
    };
    let child_readback = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: child_binding.clone(),
            native_parent: Some(root_binding.identity.clone()),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-09-06T12:01:00Z"),
        })
        .await
        .expect("the exact persisted workspace is inspected inside its exact parent");
    assert_eq!(
        child_readback.observed_kind,
        ObservedContainerKind::Workspace
    );
    assert_eq!(child_readback.visible_title, CANONICAL_NODE_TITLE);
    assert_eq!(child_readback.canonical_cwd.as_ref(), Some(&root()));
    assert_eq!(child_readback.native_parent, Some(root_binding.identity));
    assert_eq!(child_readback.binding.identity, child_binding.identity);
    assert!(
        plane.daemon.mutations().is_empty(),
        "inspection never creates or renames"
    );
}

/// A daemon restart clears the adapter's node ledger, while Kontor keeps the
/// exact container binding in its store. The scheduler reads that binding back
/// immediately before launch. That exact-id inspection must rehydrate the
/// ephemeral ledger; otherwise the already-admitted run is stranded with
/// `WorkspaceBindingRequired` despite the native workspace being present.
#[tokio::test]
async fn exact_container_inspection_rehydrates_launch_placement_after_restart() {
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);
    let parent = bound_root(node(NODE_B));
    let binding = ContainerBinding {
        id: ContainerBindingId::generate(),
        topology_node_id: node(NODE_A),
        projection: ContainerProjection::NativeChild,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(WORKSPACE_ID),
        },
        root: Some(root()),
        bound_at: at("2026-08-16T09:05:00Z"),
    };
    let inspected = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding,
            native_parent: Some(parent.identity),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-09-19T20:35:38Z"),
        })
        .await
        .expect("the exact persisted workspace is re-attested after restart");
    let container = ContainerBindingSnapshot {
        binding: inspected.binding,
        capabilities: plane
            .adapter
            .discover_capabilities()
            .await
            .expect("the same runtime capability set is current"),
        correlation: inspected.correlation,
    };
    let binding_id = RuntimeBindingId::generate();
    let authority = plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_IMPLEMENT),
            binding_id,
            replaces: None,
            requested_at: at("2026-09-19T20:35:39Z"),
        })
        .await
        .expect("the existing slot is admitted")
        .into_authority()
        .expect("new launch authority");

    let launched = plane
        .adapter
        .launch(&authority.into_request(LaunchParts {
            scope: execution_scope(),
            display_name: name("Implement • KON-19"),
            agent_run_id: run(RUN_IMPLEMENT),
            team_run_id: team_run(),
            role_slot_id: slot("implement-a"),
            task_id: task(),
            binding_id,
            placement: Some(LaunchPlacement::Container(container)),
            cwd: root(),
            account_profile_id: None,
            prompt: text("bootstrap the role"),
            model_rung: model_rung(),
            context_policy: standard_context_policy(),
            autonomy: SeatAutonomy::standard(),
            requested_at: at("2026-09-19T20:35:39Z"),
        }))
        .await
        .expect("fresh exact-id inspection restores launch placement");

    assert_eq!(launched.snapshot.agent_run_id(), run(RUN_IMPLEMENT));
    assert_eq!(plane.daemon.count("workspace create"), 0);
}

#[tokio::test]
async fn container_inspection_never_resolves_a_matching_title_or_cwd() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);
    let parent = bound_root(node(NODE_B));
    let missing = ContainerBinding {
        id: ContainerBindingId::generate(),
        topology_node_id: node(NODE_A),
        projection: ContainerProjection::NativeChild,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external("01890000-0000-7000-8000-0000000000ee"),
        },
        root: Some(root()),
        bound_at: at("2026-08-16T09:05:00Z"),
    };
    let error = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: missing,
            native_parent: Some(parent.identity),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-09-06T12:02:00Z"),
        })
        .await
        .expect_err("a matching title and cwd cannot replace an absent exact id");
    assert!(matches!(error, RuntimeError::CorrelationFailed));
    assert!(plane.daemon.mutations().is_empty());
}

fn local_archive_workspace() -> serde_json::Value {
    let mut workspace = v(WORKSPACE_LIST_ONE);
    workspace["entries"][0]["workspaceKind"] = serde_json::json!("directory");
    workspace
}

fn archive_daemon() -> RecordedPaseo {
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    recorded.set_answer_rpc("fetch_workspaces_request", local_archive_workspace());
    recorded.set_answer_rpc(
        "list_terminals_request",
        serde_json::json!({"cwd": CWD, "terminals": []}),
    );
    recorded.set_answer_rpc(
        "workspace.script.list.request",
        serde_json::json!({"workspaceId": WORKSPACE_ID, "scripts": [], "error": null}),
    );
    recorded.set_answer_rpc(
        "workspace_setup_status_request",
        serde_json::json!({"workspaceId": WORKSPACE_ID, "snapshot": null}),
    );
    recorded
}

fn archive_child() -> kontor_runtime::container::ArchiveContainerRequest {
    kontor_runtime::container::ArchiveContainerRequest {
        topology_node_id: node(NODE_A),
        container_binding_id: ContainerBindingId::generate(),
        projection: ContainerProjection::NativeChild,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(WORKSPACE_ID),
        },
        bound_project_native_id: Some(external(PROJECT_ID)),
        canonical_cwd: WorkspaceRoot::parse(CWD).expect("cwd"),
        requested_at: at("2026-09-05T10:00:00Z"),
    }
}

#[tokio::test]
async fn native_child_archive_confirms_absence_and_replays_after_a_lost_ack() {
    for lost_ack in [false, true] {
        let plane = Plane::fresh(archive_daemon());
        plane.daemon.forget_queued_rpc("fetch_workspaces_request");
        plane
            .daemon
            .queue_answer_rpc("fetch_workspaces_request", local_archive_workspace());
        plane
            .daemon
            .set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY));
        let command = PaseoCommand::workspace_archive(WORKSPACE_ID);
        plane.daemon.set_answer(&command, "{}");
        if lost_ack {
            plane.daemon.lose_next(&command);
        }
        let request = archive_child();
        let first = plane
            .adapter
            .archive_container(&request)
            .await
            .expect("fresh absence settles cleanup");
        assert!(first.changed);
        assert_eq!(first.request, request);
        assert_eq!(plane.daemon.mutations(), vec![command.route().to_owned()]);
        plane.daemon.take_calls();
        let retry = plane
            .adapter
            .archive_container(&request)
            .await
            .expect("already absent is recovered");
        assert!(!retry.changed);
        assert_eq!(retry.request, request);
        assert!(
            plane.daemon.mutations().is_empty(),
            "retry must not repeat native archive"
        );
    }
}

#[tokio::test]
async fn native_child_archive_refuses_unsafe_targets_before_any_mutation() {
    for case in [
        "foreign-parent",
        "wrong-cwd",
        "owned-worktree",
        "root-claiming-a-parent",
        "child-naming-no-parent",
        "foreign-host",
        "future-generation",
        "active-session",
        "orphan-session",
        "read-only",
        "missing-read",
        "git-worktree",
        "running-script",
        "terminal",
        "running-setup",
        "script-error",
        "wrong-script-workspace",
        "malformed-terminals",
        "malformed-setup",
    ] {
        let plane = Plane::fresh(archive_daemon());
        plane.daemon.forget_queued_rpc("fetch_workspaces_request");
        let mut request = archive_child();
        match case {
            "foreign-parent" => {
                request.bound_project_native_id = Some(external("prj_somebody_else"));
            }
            "git-worktree" => plane.daemon.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_ONE)),
            "running-script" => plane.daemon.set_answer_rpc("workspace.script.list.request", serde_json::json!({"workspaceId": WORKSPACE_ID, "scripts": [{"lifecycle": "running"}], "error": null})),
            "terminal" => plane.daemon.set_answer_rpc("list_terminals_request", serde_json::json!({"cwd": CWD, "terminals": [{"id": "interactive-shell"}]})),
            "running-setup" => plane.daemon.set_answer_rpc("workspace_setup_status_request", serde_json::json!({"workspaceId": WORKSPACE_ID, "snapshot": {"status": "running"}})),
            "script-error" => plane.daemon.set_answer_rpc("workspace.script.list.request", serde_json::json!({"workspaceId": WORKSPACE_ID, "scripts": [], "error": "unavailable"})),
            "wrong-script-workspace" => plane.daemon.set_answer_rpc("workspace.script.list.request", serde_json::json!({"workspaceId": "foreign-workspace", "scripts": [], "error": null})),
            "malformed-setup" => plane.daemon.set_answer_rpc("workspace_setup_status_request", serde_json::json!({"workspaceId": WORKSPACE_ID})),
            "malformed-terminals" => plane.daemon.set_answer_rpc("list_terminals_request", serde_json::json!({"cwd": CWD})),
            "wrong-cwd" => request.canonical_cwd = WorkspaceRoot::parse("/other/cwd").expect("cwd"),
            "owned-worktree" => plane
                .daemon
                .set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_PASEO_OWNED)),
            // A root has no parent to name, and a child cannot be addressed
            // without one. Both are refused by the request's own shape, before
            // the adapter looks anything up.
            "root-claiming-a-parent" => request.projection = ContainerProjection::NativeRoot,
            "child-naming-no-parent" => request.bound_project_native_id = None,
            "foreign-host" => request.identity.host = name("another-host"),
            "future-generation" => request.identity.generation = 2,
            "active-session" | "orphan-session" => {
                plane
                    .daemon
                    .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
                if case == "orphan-session" {
                    plane
                        .daemon
                        .set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY));
                }
            }
            "read-only" | "missing-read" => {
                let mut identity = v(SERVER_INFO);
                identity["permissions"] = if case == "read-only" {
                    serde_json::json!(["workspace.read"])
                } else {
                    serde_json::json!(["workspace.manage"])
                };
                plane.daemon.set_identity(&identity);
            }
            _ => unreachable!(),
        }
        assert!(
            plane.adapter.archive_container(&request).await.is_err(),
            "{case} must refuse"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "{case} must mutate nothing"
        );
    }
}

#[tokio::test]
async fn native_child_archive_does_not_trust_a_successful_ack_without_absence() {
    let plane = Plane::fresh(archive_daemon());
    plane.daemon.forget_queued_rpc("fetch_workspaces_request");
    plane
        .daemon
        .set_answer(&PaseoCommand::workspace_archive(WORKSPACE_ID), "{}");
    assert_eq!(
        plane
            .adapter
            .archive_container(&archive_child())
            .await
            .expect_err("workspace remains"),
        RuntimeError::CorrelationFailed
    );
    assert_eq!(
        plane.daemon.mutations(),
        vec![
            PaseoCommand::workspace_archive(WORKSPACE_ID)
                .route()
                .to_owned()
        ]
    );
}

#[tokio::test]
async fn native_child_archive_rejects_incomplete_censuses_and_adopted_targets() {
    for route in [
        "project.list.request",
        "fetch_workspaces_request",
        "fetch_agents_request",
    ] {
        for malformed in [
            serde_json::json!({}),
            serde_json::json!({"entries": [], "pageInfo": {}}),
            serde_json::json!({"entries": [], "pageInfo": {"hasMore": true, "nextCursor": null}}),
            serde_json::json!({"projects": [], "entries": [], "pageInfo": {"hasMore": false, "nextCursor": null}, "error": "unavailable"}),
        ] {
            let plane = Plane::fresh(archive_daemon());
            plane.daemon.set_answer_rpc(route, malformed);
            assert!(
                plane
                    .adapter
                    .archive_container(&archive_child())
                    .await
                    .is_err(),
                "{route} must not certify malformed absence"
            );
            assert!(plane.daemon.mutations().is_empty());
        }
    }
    // A malformed post-mutation page is not a successful native readback.
    let plane = Plane::fresh(archive_daemon());
    plane
        .daemon
        .queue_answer_rpc("fetch_workspaces_request", local_archive_workspace());
    plane
        .daemon
        .set_answer_rpc("fetch_workspaces_request", serde_json::json!({}));
    plane
        .daemon
        .set_answer(&PaseoCommand::workspace_archive(WORKSPACE_ID), "{}");
    assert!(
        plane
            .adapter
            .archive_container(&archive_child())
            .await
            .is_err()
    );
    assert_eq!(plane.daemon.mutations().len(), 1);

    let mut configured = config();
    configured
        .adopted_containers
        .insert(node(NODE_A), external(WORKSPACE_ID));
    let plane = Plane::build_with_config(
        archive_daemon(),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
        configured,
    );
    assert!(
        plane
            .adapter
            .archive_container(&archive_child())
            .await
            .is_err()
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "an adopted child is preserved"
    );
}

fn ecp_request(node_id: TopologyNodeId, parent: ContainerBinding) -> ContainerRequest {
    ContainerRequest {
        container_binding_id: ContainerBindingId::generate(),
        topology_node_id: node_id,
        topology: topology(),
        scope: Some(epic_execution_scope()),
        capabilities: vec![
            NodeProjectionCapability::NativeChild,
            NodeProjectionCapability::SessionHost,
        ],
        display_name: name("ECP · ASMA-7744 · Kontor MVP"),
        parent: Some(parent),
        cwd: Some(root()),
        bound_native_id: None,
        epic_container: false,
        task_id: None,
        team_run_id: None,
        requested_at: at("2026-08-16T09:05:00Z"),
    }
}

/// The retitle request for `NODE_A`'s bound container.
///
/// The structural name is what the control plane can render on its own — the node
/// kind's template and the node id — so a test that ends up with it in a title has
/// caught the derivation failing to happen.
fn retitle(node_id: TopologyNodeId) -> RetitleContainerRequest {
    RetitleContainerRequest {
        topology_node_id: node_id,
        container_binding_id: ContainerBindingId::generate(),
        projection: ContainerProjection::NativeChild,
        bound_native_id: external(WORKSPACE_ID),
        bound_project_native_id: Some(external(PROJECT_ID)),
        generation: 1,
        desired_title: name(CANONICAL_NODE_TITLE),
        requested_at: at("2026-08-17T09:00:00Z"),
    }
}

fn stale_container_recovery(stale_native_id: &str) -> ContainerRecoveryRequest {
    ContainerRecoveryRequest {
        topology_node_id: node(NODE_A),
        container_binding_id: ContainerBindingId::generate(),
        stale_identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("a runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(stale_native_id),
        },
        bound_project_native_id: external(PROJECT_ID),
        canonical_cwd: root(),
        task_container: true,
        expected_title: name(CANONICAL_NODE_TITLE),
        requested_at: at("2026-09-04T08:00:00Z"),
    }
}

fn stale_container_recreation(stale_native_id: &str) -> ContainerRecreationRequest {
    let recovery = stale_container_recovery(stale_native_id);
    ContainerRecreationRequest {
        topology_node_id: recovery.topology_node_id,
        container_binding_id: recovery.container_binding_id,
        absent_identity: recovery.stale_identity,
        bound_project_native_id: recovery.bound_project_native_id,
        canonical_cwd: recovery.canonical_cwd,
        task_container: recovery.task_container,
        expected_title: recovery.expected_title,
        requested_at: recovery.requested_at,
    }
}

/// Every mutating call the plane made, which is the create counter the frozen
/// record's evidence items are stated in terms of.
fn creates(plane: &Plane) -> Vec<String> {
    plane.daemon.mutations()
}

#[tokio::test]
async fn container_recreation_refuses_non_worktree_ticket_readback() {
    for kind in ["local_checkout", "directory", "checkout", "unknown"] {
        let mut wrong_kind = v(WORKSPACE_LIST_NODE);
        wrong_kind["entries"][0]["workspaceKind"] = serde_json::json!(kind);
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", wrong_kind);
        let plane = Plane::fresh(recorded);

        let error = plane
            .adapter
            .recreate_container(&stale_container_recreation("wks_stale"))
            .await
            .expect_err(
                "matching path and title cannot turn a local checkout into a ticket worktree",
            );
        assert!(
            matches!(error, RuntimeError::StaleBinding { .. }),
            "{kind}: {error:?}"
        );
        assert_eq!(
            creates(&plane).len(),
            1,
            "a refused readback must not create again"
        );
    }
}

#[tokio::test]
async fn container_recovery_and_lost_creation_adoption_validate_subject_kind() {
    for (task_container, kind, accepted) in [
        (true, "worktree", true),
        (true, "local_checkout", false),
        (true, "directory", false),
        (true, "checkout", false),
        (true, "unknown", false),
        (false, "worktree", true),
        (false, "local_checkout", true),
        (false, "directory", true),
        (false, "checkout", false),
        (false, "unknown", false),
    ] {
        let mut listing = v(WORKSPACE_LIST_NODE);
        listing["entries"][0]["workspaceKind"] = serde_json::json!(kind);
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", listing);
        let plane = Plane::fresh(recorded);
        let mut recovery = stale_container_recovery("wks_stale");
        recovery.task_container = task_container;
        let mut recreation = stale_container_recreation("wks_stale");
        recreation.task_container = task_container;

        let recovery_result = plane.adapter.preview_container_recovery(&recovery).await;
        let preview_result = plane
            .adapter
            .preview_container_recreation(&recreation)
            .await;
        let apply_result = plane.adapter.recreate_container(&recreation).await;
        assert_eq!(
            recovery_result.is_ok(),
            accepted,
            "recovery task={task_container} kind={kind}: {recovery_result:?}"
        );
        assert_eq!(
            preview_result.is_ok(),
            accepted,
            "preview task={task_container} kind={kind}: {preview_result:?}"
        );
        assert_eq!(
            apply_result.is_ok(),
            accepted,
            "apply task={task_container} kind={kind}: {apply_result:?}"
        );
        for result in [preview_result, apply_result].into_iter().flatten() {
            assert!(!result.created, "adoption cannot create another workspace");
        }
        assert!(creates(&plane).is_empty());
    }
}

/// Evidence item 1 (runtime half): exact native absent plus zero candidates
/// creates exactly one native and preserves the whole placement tuple.
#[tokio::test]
async fn container_recreation_creates_exactly_one_native_when_the_path_is_vacant() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);
    let request = stale_container_recreation("wks_stale");

    let outcome = plane
        .adapter
        .recreate_container(&request)
        .await
        .expect("a vacant canonical path is recreated");

    assert!(outcome.created, "a vacant path must report a real creation");
    assert_eq!(
        creates(&plane).len(),
        1,
        "exactly one native may be built: {:?}",
        creates(&plane)
    );

    // The whole preserved tuple, field by field. A recreation that kept the
    // node but moved the container would pass a looser assertion than this.
    assert_eq!(
        outcome.snapshot.topology_node_id(),
        request.topology_node_id
    );
    assert_eq!(outcome.snapshot.binding.id, request.container_binding_id);
    assert_eq!(
        outcome.snapshot.binding.projection,
        ContainerProjection::NativeChild
    );
    assert_eq!(outcome.snapshot.root(), Some(&request.canonical_cwd));
    assert_eq!(outcome.observed_title, request.expected_title.as_str());
    assert_ne!(
        outcome.snapshot.binding.identity.native_id, request.absent_identity.native_id,
        "the replacement must not carry the identity proved absent"
    );
    outcome
        .snapshot
        .ensure_correlated()
        .expect("the created native carries this node's label");
}

/// Evidence item 3: a create whose acknowledgement was lost is adopted by the
/// retry, never built a second time.
#[tokio::test]
async fn container_recreation_adopts_its_own_lost_creation_instead_of_building_twice() {
    // The retry's census now finds the native the lost attempt created: one
    // candidate, exact parent, exact canonical path, exact rendered title.
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);

    let outcome = plane
        .adapter
        .recreate_container(&stale_container_recreation("wks_stale"))
        .await
        .expect("the lost creation is adopted");

    assert!(
        !outcome.created,
        "adopting a prior creation is not a creation, and the difference is the evidence"
    );
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID,
        "the exact native the lost attempt created is the one bound"
    );
    assert!(
        creates(&plane).is_empty(),
        "a retry after a lost acknowledgement must issue no create: {:?}",
        creates(&plane)
    );
}

/// Evidence item 2 (runtime half): every refusal fails closed, before a create.
#[tokio::test]
async fn container_recreation_refuses_live_native_ambiguity_and_title_drift() {
    let mut duplicates = v(WORKSPACE_LIST_NODE);
    let mut second = duplicates["entries"][0].clone();
    second["id"] = serde_json::json!("wks_duplicate");
    duplicates["entries"]
        .as_array_mut()
        .expect("entries are an array")
        .push(second);

    for (answer, stale, expected) in [
        // The persisted native is still alive: recreation must never run beside
        // a container the node still owns.
        (v(WORKSPACE_LIST_NODE), WORKSPACE_ID, "still-live native"),
        (duplicates, "wks_stale", "several candidates"),
        (
            v(WORKSPACE_LIST_NODE_STALE_TITLE),
            "wks_stale",
            "title drift",
        ),
    ] {
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", answer);
        let plane = Plane::fresh(recorded);

        let error = plane
            .adapter
            .recreate_container(&stale_container_recreation(stale))
            .await
            .expect_err(expected);

        assert!(
            matches!(
                error,
                RuntimeError::StaleBinding { .. } | RuntimeError::WorkspaceMismatch { .. }
            ),
            "{expected} must fail closed: {error:?}"
        );
        assert!(
            creates(&plane).is_empty(),
            "{expected} must refuse before any native is built: {:?}",
            creates(&plane)
        );
    }
}

/// The still-live check earns its place here, and nowhere else.
///
/// When the persisted native is alive but sitting at some *other* path, the
/// canonical path is genuinely empty — so a census that only counted candidates
/// would call it vacant and build a second native beside a container the node
/// still owns. Nothing downstream can catch that: the new native would read
/// back perfectly, at the right parent, path and title.
///
/// Found by mutation: deleting the still-live guard left every other recreation
/// test green, because they all place the live native *on* the canonical path
/// where the readback's absent-id check happens to catch it.
#[tokio::test]
async fn container_recreation_refuses_a_live_persisted_native_parked_at_another_path() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_OTHER_CWD));
    let plane = Plane::fresh(recorded);

    // `WORKSPACE_OTHER_CWD` holds the persisted native, alive, in the exact
    // parent — but at `/w/epic/task-99` rather than the canonical path.
    let error = plane
        .adapter
        .recreate_container(&stale_container_recreation(WORKSPACE_ID))
        .await
        .expect_err("a live persisted native is never recreated, wherever it is parked");

    assert!(
        matches!(error, RuntimeError::StaleBinding { .. }),
        "a live persisted native must be reported as a stale binding: {error:?}"
    );
    assert!(
        creates(&plane).is_empty(),
        "no native may be built beside a live one: {:?}",
        creates(&plane)
    );
}

/// Evidence item 2, post-create ambiguity: when the readback cannot prove the
/// native it just built landed in the exact persisted parent, the attempt
/// refuses, binds nothing, and does not try again inside the same call.
///
/// This is the one refusal that can follow a real create, so the count matters
/// more here than anywhere else: it must be exactly one, never two.
#[tokio::test]
async fn container_recreation_refuses_a_created_native_it_cannot_read_back_in_the_exact_parent() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        // Vacant, so one create is authorized; the readback then reports the
        // native under another project.
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_NODE_OTHER_PROJECT));
    let plane = Plane::fresh(recorded);

    let error = plane
        .adapter
        .recreate_container(&stale_container_recreation("wks_stale"))
        .await
        .expect_err("a native that cannot be read back in the exact parent is refused");

    assert!(
        matches!(
            error,
            RuntimeError::CorrelationFailed
                | RuntimeError::StaleBinding { .. }
                | RuntimeError::WorkspaceMismatch { .. }
        ),
        "post-create ambiguity must fail closed: {error:?}"
    );
    assert_eq!(
        creates(&plane).len(),
        1,
        "a failed readback must not provoke a second create: {:?}",
        creates(&plane)
    );
}

/// The preview half writes nothing, whichever answer it reaches.
#[tokio::test]
async fn container_recreation_preview_never_mutates() {
    for answer in [v(WORKSPACE_LIST_EMPTY), v(WORKSPACE_LIST_NODE)] {
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", answer);
        let plane = Plane::fresh(recorded);

        plane
            .adapter
            .preview_container_recreation(&stale_container_recreation("wks_stale"))
            .await
            .expect("the preview reaches an answer");

        assert!(
            creates(&plane).is_empty(),
            "a preview must be write-free: {:?}",
            creates(&plane)
        );
    }
}

#[tokio::test]
async fn stale_container_recovery_requires_one_exact_parent_path_and_title_candidate() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);

    let outcome = plane
        .adapter
        .preview_container_recovery(&stale_container_recovery("wks_stale"))
        .await
        .expect("the sole exact candidate is recoverable");

    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );
    assert_eq!(outcome.snapshot.binding.root.as_ref(), Some(&root()));
    assert_eq!(outcome.observed_title, CANONICAL_NODE_TITLE);
    assert!(
        plane.daemon.mutations().is_empty(),
        "a recovery preview must produce no native effect"
    );
}

#[tokio::test]
async fn stale_container_recovery_refuses_a_still_live_old_identity() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);

    let error = plane
        .adapter
        .preview_container_recovery(&stale_container_recovery(WORKSPACE_ID))
        .await
        .expect_err("a live old identity is not a stale-binding recovery");
    assert!(matches!(error, RuntimeError::StaleBinding { .. }));
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn stale_container_recovery_refuses_zero_multiple_and_wrong_title_candidates() {
    let mut duplicates = v(WORKSPACE_LIST_NODE);
    let mut second = duplicates["entries"][0].clone();
    second["id"] = serde_json::json!("wks_duplicate");
    duplicates["entries"]
        .as_array_mut()
        .expect("entries are an array")
        .push(second);

    for (answer, expected) in [
        (v(WORKSPACE_LIST_EMPTY), "zero"),
        (duplicates, "multiple"),
        (v(WORKSPACE_LIST_NODE_STALE_TITLE), "wrong title"),
    ] {
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", answer);
        let plane = Plane::fresh(recorded);
        let error = plane
            .adapter
            .preview_container_recovery(&stale_container_recovery("wks_stale"))
            .await
            .expect_err(expected);
        assert!(
            matches!(
                error,
                RuntimeError::StaleBinding { .. } | RuntimeError::WorkspaceMismatch { .. }
            ),
            "{expected} must fail closed: {error:?}"
        );
        assert!(plane.daemon.mutations().is_empty());
    }
}

/// A container is addressed by the node that owns it while its title stays
/// human-readable.
#[tokio::test]
async fn a_container_is_keyed_by_topology_node_and_not_by_team_run() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);
    let node_id = node(NODE_A);

    let outcome = plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect("the child container is prepared");

    assert!(outcome.created, "an empty project had nothing to adopt");
    assert_eq!(outcome.snapshot.topology_node_id(), node_id);
    assert_eq!(
        outcome.snapshot.correlation.label.topology_node_id(),
        node_id,
        "Kontor keeps the node correlation internally"
    );
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );

    // A second preparation of the same node reaches the wire and is answered
    // from what it reads back, not from the adapter's ledger — there is
    // deliberately no cache short-circuit. What stays true is the part that
    // matters: it is idempotent and it mutates nothing, because the readback
    // says the container is already there.
    let before = plane.daemon.mutations().len();
    let again = plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect("the same node is idempotent");
    assert!(!again.created);
    assert_eq!(plane.daemon.mutations().len(), before);
}

/// A lost acknowledgement must not leave two containers behind.
///
/// The create reached Paseo and the answer did not come back. On the retry the
/// workspace is already there under the unique title and canonical path, so it
/// is adopted rather than made a second time.
#[tokio::test]
async fn a_lost_acknowledgement_adopts_the_container_it_already_made() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE))
        .losing_acknowledgement(&any_workspace_create());
    let plane = Plane::fresh(recorded);
    let node_id = node(NODE_A);

    plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect_err("the acknowledgement never arrived");

    let creates = plane
        .daemon
        .count(PaseoCommand::workspace_create(CWD, PROJECT_ID, "t").route());
    let outcome = plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect("the retry finds the container it already made");

    assert!(
        !outcome.created,
        "the container existed; a second one must not be created"
    );
    assert_eq!(
        plane
            .daemon
            .count(PaseoCommand::workspace_create(CWD, PROJECT_ID, "t").route()),
        creates,
        "the retry issued no second create"
    );
}

/// A restart loses the adapter's ledger and not the container.
///
/// The way back is the id Kontor persisted. Nothing is created, and nothing is
/// searched for by name.
#[tokio::test]
async fn a_restart_reconciles_by_the_stored_native_id() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);

    let mut request = child_request(node(NODE_A), Some(bound_root(node(NODE_B))));
    request.bound_native_id = Some(external(WORKSPACE_ID));
    let outcome = plane
        .adapter
        .prepare_container(&request)
        .await
        .expect("the stored container is re-attested");

    assert!(!outcome.created);
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "re-attesting a binding changes nothing: {:?}",
        plane.daemon.mutations()
    );
}

/// Once Kontor stored the native id, a later title edit does not change identity.
#[tokio::test]
async fn a_stored_container_is_reconciled_by_id_after_title_drift() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_OTHER_NODE));
    let plane = Plane::fresh(recorded);

    let mut request = child_request(node(NODE_A), Some(bound_root(node(NODE_B))));
    request.bound_native_id = Some(external(WORKSPACE_ID));
    let outcome = plane
        .adapter
        .prepare_container(&request)
        .await
        .expect("the stored id remains authoritative");
    assert!(!outcome.created);
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );
}

/// A duplicated logical alias is ambiguous and is never guessed.
#[tokio::test]
async fn duplicate_canonical_titles_and_paths_block_creation() {
    let mut duplicates = v(WORKSPACE_LIST_NODE);
    let mut second = duplicates["entries"][0].clone();
    second["id"] = serde_json::json!("wks_duplicate");
    duplicates["entries"]
        .as_array_mut()
        .expect("entries are an array")
        .push(second);
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", duplicates);
    let plane = Plane::fresh(recorded);

    let refused = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect_err("two logical aliases are ambiguous");
    assert!(
        matches!(refused, RuntimeError::WorkspaceMismatch { .. }),
        "the ambiguity is explicit: {refused:?}"
    );
    assert!(plane.daemon.mutations().is_empty());
}

/// A title migration may leave one workspace at the canonical path under its
/// old title. Admission must stop and ask for an in-place retitle; creating a
/// second workspace at the same cwd is identity duplication, not recovery.
#[tokio::test]
async fn a_differently_titled_workspace_at_the_canonical_path_blocks_creation() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc(
            "fetch_workspaces_request",
            v(WORKSPACE_LIST_NODE_STALE_TITLE),
        );
    let plane = Plane::fresh(recorded);

    let refused = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect_err("title drift at the same cwd is not a vacant placement");

    assert!(matches!(refused, RuntimeError::WorkspaceMismatch { .. }));
    assert_eq!(
        plane.daemon.count("workspace create"),
        0,
        "the existing identity must be retitled, never duplicated"
    );
}

/// Regression for the live legacy-Core-Team bootstrap refusal. An ECP is a
/// deliberately local workspace; invoking the real hosted-seat entry point is
/// what proves that only leadership uses the ECP validator. A helper-only test
/// would stay green if this call site were accidentally wired back to the
/// ticket-worktree validator.
#[tokio::test]
async fn a_hosted_core_team_seat_launches_in_the_exact_local_ecp() {
    let seat_binding_id = SeatBindingId::generate();
    let mut workspace = v(WORKSPACE_ROOT_LOCAL);
    workspace["entries"][0]["name"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
    workspace["entries"][0]["title"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");

    let mut agent = v(AGENT);
    agent["agent"]["title"] = serde_json::json!("LSA · ASMA-7744");
    agent["agent"]["labels"] = serde_json::json!({
        "jira.epic": "ASMA-7744",
        "kontor.project_id": MINI_PROJECT,
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
        "kontor.role": "lsa",
        "kontor.role_slot_id": "lsa",
        "kontor.workspace_id": WORKSPACE_ID,
        "kontor.worktree": CWD,
    });

    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", workspace)
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
        .answering_rpc(
            "create_agent_request",
            serde_json::json!({
                "status": "agent_created",
                "agent": {"id": AGENT_ID}
            }),
        )
        .answering_rpc("fetch_agent_request", agent);
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-hosted-ecp", &project_name())
        .await
        .expect("the epic project is prepared");
    let container = plane
        .adapter
        .prepare_container(&ecp_request(node(NODE_A), bound_root(node(NODE_B))))
        .await
        .expect("the existing exact ECP is bound")
        .snapshot;

    // Real daemon order: prepare, inspect at a later instant, then launch.
    // The inspection refreshes the proof even though every native id is stable.
    let inspection = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: container.binding.clone(),
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: Some(epic_execution_scope()),
            epic_container: false,
            requested_at: at("2026-08-16T09:09:00Z"),
        })
        .await
        .expect("the exact ECP is inspected after preparation");
    assert_ne!(container.correlation, inspection.correlation);
    let fresh_container = ContainerBindingSnapshot {
        binding: inspection.binding,
        capabilities: container.capabilities.clone(),
        correlation: inspection.correlation,
    };
    let mut launch = HostedSeatLaunchRequest {
        resolved_route: None,
        seat_binding_id,
        role_slot_id: slot("lsa"),
        display_name: name("LSA · ASMA-7744"),
        container,
        cwd: root(),
        scope: HostedSeatScope::Epic(epic_execution_scope()),
        prompt: text("continue epic leadership through Kontor"),
        role_prompt: Some(text("You are the Lead Software Architect.")),
        credential: kontor_runtime::adapter::ScopedSeatCredential::new(
            "kontor-seat-v2.test.1.redacted".to_owned(),
        ),
        fenced_predecessor_native_ids: Vec::new(),
        model_rung: model_rung(),
        fleet_provenance: None,
        autonomy: SeatAutonomy::standard(),
        context_policy: standard_context_policy(),
        requested_at: at("2026-08-16T09:10:00Z"),
    };
    let stale = plane
        .adapter
        .launch_hosted_seat(&launch)
        .await
        .expect_err("a caller must propagate the latest inspected proof");
    assert!(matches!(stale, RuntimeError::WorkspaceMismatch { .. }));
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 0);
    launch.container = fresh_container;
    let outcome = plane
        .adapter
        .launch_hosted_seat(&launch)
        .await
        .expect("the Core Team seat launches with the exact inspected proof");

    assert!(outcome.created);
    assert_eq!(outcome.identity.native_id.as_str(), AGENT_ID);
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
    let sent = plane.daemon.sent_messages("create_agent_request");
    let [create] = sent.as_slice() else {
        panic!("exactly one create was sent: {sent:?}")
    };
    assert_eq!(
        create["config"]["systemPrompt"], "You are the Lead Software Architect.",
        "the persona did not reach the session config: {create}"
    );
    assert_eq!(
        create["initialPrompt"],
        "continue epic leadership through Kontor"
    );
}

/// Hosted Codex aliases and OpenCode cannot inherit a Claude cwd config. Their
/// actual launch must carry the scoped MCP, with no secret in durable config.
#[tokio::test]
async fn hosted_leadership_injects_scoped_mcp_through_the_actual_launch() {
    for (provider, model, mode) in [
        ("codex", "gpt-5.6-sol", "full-access"),
        ("codex-a", "gpt-5.6-sol", "full-access"),
        ("codex-b", "gpt-5.6-sol", "full-access"),
        ("opencode", "deepseek/deepseek-flash", "build"),
    ] {
        for enabled in [true, false] {
            let seat_binding_id = SeatBindingId::generate();
            let mut workspace = v(WORKSPACE_ROOT_LOCAL);
            workspace["entries"][0]["name"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
            workspace["entries"][0]["title"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
            let mut agent = v(AGENT);
            agent["agent"]["provider"] = serde_json::json!(provider);
            agent["agent"]["model"] = serde_json::json!(model);
            agent["agent"]["currentModeId"] = serde_json::json!(mode);
            agent["agent"]["labels"] = serde_json::json!({
                "jira.epic": "ASMA-7744", "kontor.project_id": MINI_PROJECT,
                "kontor.seat_binding_id": seat_binding_id.to_string(),
                "kontor.hosted_seat": "true", "kontor.role": "lsa",
                "kontor.role_slot_id": "lsa", "kontor.workspace_id": WORKSPACE_ID,
                "kontor.worktree": CWD,
            });
            let recorded = RecordedPaseo::new()
                .answering(&PaseoCommand::version(), VERSION)
                .announcing(&v(SERVER_INFO))
                .answering_rpc("project.list.request", v(PROJECT_LIST))
                .answering_rpc("fetch_workspaces_request", workspace)
                .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
                .answering_rpc(
                    "create_agent_request",
                    serde_json::json!({
                        "status": "agent_created", "agent": {"id": AGENT_ID}
                    }),
                )
                .answering_rpc("fetch_agent_request", agent);
            let mut configured = config();
            configured.seat_mcp = enabled.then(|| kontor_runtime_paseo::seat_mcp::SeatMcp {
                command: "/realm/bin/kontor-mcp".to_owned(),
                state_root: "/realm/state".into(),
            });
            let plane = Plane::build_with_config(
                recorded,
                PaseoCheckpoint::fresh(1, name(HOST_KEY)),
                configured,
            );
            plane
                .adapter
                .prepare_project("cmd-hosted-mcp", &project_name())
                .await
                .unwrap();
            let container = plane
                .adapter
                .prepare_container(&ecp_request(node(NODE_A), bound_root(node(NODE_B))))
                .await
                .unwrap()
                .snapshot;
            let request = HostedSeatLaunchRequest {
                resolved_route: None,
                seat_binding_id,
                role_slot_id: slot("lsa"),
                display_name: name("LSA"),
                container,
                cwd: root(),
                scope: HostedSeatScope::Epic(epic_execution_scope()),
                prompt: text("continue governed leadership"),
                role_prompt: None,
                credential: kontor_runtime::adapter::ScopedSeatCredential::new(
                    "hosted-scope-secret".to_owned(),
                ),
                fenced_predecessor_native_ids: Vec::new(),
                model_rung: ModelRung {
                    provider: ProviderRef(provider.to_owned()),
                    model: ModelRef(model.to_owned()),
                    effort: None,
                },
                fleet_provenance: None,
                autonomy: SeatAutonomy::Bounded,
                context_policy: standard_context_policy(),
                requested_at: at("2026-08-16T09:10:00Z"),
            };
            let outcome = plane.adapter.launch_hosted_seat(&request).await.unwrap();
            assert!(outcome.created);
            let sent = plane.daemon.sent_messages("create_agent_request");
            assert_eq!(sent.len(), 1);
            let config = &sent[0]["config"];
            assert_eq!(config["provider"], provider);
            if enabled {
                assert_eq!(
                    config["mcpServers"]["kontor"]["args"],
                    serde_json::json!([
                        "--state-root",
                        "/realm/state",
                        "--credential-tier",
                        "operator",
                        "--serve-profile",
                        "leadership"
                    ]),
                    "{provider} must receive its own leadership MCP"
                );
                assert_eq!(
                    config["toolPolicy"]["preapproved"]
                        .as_array()
                        .unwrap()
                        .len(),
                    6
                );
            } else {
                assert!(config.get("mcpServers").is_none());
                assert!(config.get("toolPolicy").is_none());
            }
            assert!(
                !serde_json::to_string(&sent)
                    .unwrap()
                    .contains("hosted-scope-secret")
            );
            assert!(!format!("{:?}", plane.adapter.checkpoint()).contains("hosted-scope-secret"));
        }
    }
}

/// REQ-001: a leadership seat launches under the autonomy it was given, and the
/// readback proves it rather than a config diff asserting it.
///
/// Both directions are exercised against the real entry point. A seat asked for
/// `Bounded` that comes back `bypassPermissions` launches; the same seat coming
/// back `auto` — the mode it would have had before ASMA-8193 — is refused as a
/// mismatch rather than bound and quietly run under the wrong authority.
///
/// The refusal arm is the load-bearing one. Restoring the hardcoded
/// `SeatAutonomy::Supervised` in either the create or the verify makes exactly
/// one of these two arms fail, so neither can be satisfied by a constant.
#[tokio::test]
async fn a_leadership_seat_launches_and_reads_back_the_autonomy_it_was_given() {
    for (reported_mode, agrees) in [("bypassPermissions", true), ("auto", false)] {
        let seat_binding_id = SeatBindingId::generate();
        let mut workspace = v(WORKSPACE_ROOT_LOCAL);
        workspace["entries"][0]["name"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
        workspace["entries"][0]["title"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");

        let mut agent = v(AGENT);
        agent["agent"]["title"] = serde_json::json!("LSA · ASMA-7744");
        agent["agent"]["currentModeId"] = serde_json::json!(reported_mode);
        agent["agent"]["labels"] = serde_json::json!({
            "jira.epic": "ASMA-7744",
            "kontor.project_id": MINI_PROJECT,
            "kontor.seat_binding_id": seat_binding_id.to_string(),
            "kontor.hosted_seat": "true",
            "kontor.role": "lsa",
            "kontor.role_slot_id": "lsa",
            "kontor.workspace_id": WORKSPACE_ID,
            "kontor.worktree": CWD,
        });

        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", workspace)
            .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
            .answering_rpc(
                "create_agent_request",
                serde_json::json!({
                    "status": "agent_created",
                    "agent": {"id": AGENT_ID}
                }),
            )
            .answering_rpc("fetch_agent_request", agent);
        let plane = Plane::fresh(recorded);
        plane
            .adapter
            .prepare_project("cmd-hosted-bounded", &project_name())
            .await
            .expect("the epic project is prepared");
        let container = plane
            .adapter
            .prepare_container(&ecp_request(node(NODE_A), bound_root(node(NODE_B))))
            .await
            .expect("the existing exact ECP is bound")
            .snapshot;

        let outcome = plane
            .adapter
            .launch_hosted_seat(&HostedSeatLaunchRequest {
                resolved_route: None,
                seat_binding_id,
                role_slot_id: slot("lsa"),
                display_name: name("LSA · ASMA-7744"),
                container,
                cwd: root(),
                scope: HostedSeatScope::Epic(epic_execution_scope()),
                prompt: text("continue epic leadership through Kontor"),
                role_prompt: None,
                credential: kontor_runtime::adapter::ScopedSeatCredential::new(
                    "kontor-seat-v2.test.3.redacted".to_owned(),
                ),
                fenced_predecessor_native_ids: Vec::new(),
                model_rung: model_rung(),
                fleet_provenance: None,
                autonomy: SeatAutonomy::Bounded,
                context_policy: standard_context_policy(),
                requested_at: at("2026-08-16T09:10:00Z"),
            })
            .await;

        if agrees {
            let outcome = outcome.expect("a bounded leadership seat launches");
            assert!(outcome.created);
            assert_eq!(outcome.identity.native_id.as_str(), AGENT_ID);
        } else {
            assert!(
                matches!(
                    outcome,
                    Err(RuntimeError::PermissionModeMismatch { ref expected, ref found, .. })
                        if expected.as_deref() == Some("bypassPermissions")
                            && found.as_deref() == Some("auto")
                ),
                "a seat that came back supervised must be refused, not bound: {outcome:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_attached_hosted_seat_with_no_provider_thread_recovers_in_place() {
    let seat_binding_id = SeatBindingId::generate();
    let mut workspace = v(WORKSPACE_ROOT_LOCAL);
    workspace["entries"][0]["name"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
    workspace["entries"][0]["title"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
    let labels = serde_json::json!({
        "jira.epic": "ASMA-7744",
        "kontor.project_id": MINI_PROJECT,
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
        "kontor.role": "lsa",
        "kontor.role_slot_id": "lsa",
        "kontor.workspace_id": WORKSPACE_ID,
        "kontor.worktree": CWD,
    });
    let mut failed = v(AGENT);
    failed["agent"]["title"] = serde_json::json!("LSA · ASMA-7744");
    failed["agent"]["labels"] = labels.clone();
    failed["agent"]["status"] = serde_json::json!("error");
    failed["agent"]["runtimeInfo"] = serde_json::Value::Null;
    failed["agent"]["persistence"] = serde_json::Value::Null;
    let census = serde_json::json!({
        "requestId": "req-fixture",
        "entries": [{"agent": failed["agent"].clone(), "project": failed["project"].clone()}],
        "pageInfo": {"nextCursor": null, "prevCursor": null, "hasMore": false}
    });
    let mut recovered = v(AGENT);
    recovered["agent"]["title"] = serde_json::json!("LSA · ASMA-7744");
    recovered["agent"]["labels"] = labels;
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&PaseoCommand::agent_reload(AGENT_ID), CLI_AGENT_RELOADED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", workspace)
        .answering_rpc("fetch_agents_request", census)
        .then_answering_rpc("fetch_agent_request", failed)
        .answering_rpc("fetch_agent_request", recovered);
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-hosted-pre-thread-recovery", &project_name())
        .await
        .expect("the epic project is prepared");
    let container = plane
        .adapter
        .prepare_container(&ecp_request(node(NODE_A), bound_root(node(NODE_B))))
        .await
        .expect("the exact ECP is bound")
        .snapshot;
    let outcome = plane
        .adapter
        .launch_hosted_seat(&HostedSeatLaunchRequest {
            resolved_route: None,
            seat_binding_id,
            role_slot_id: slot("lsa"),
            display_name: name("LSA · ASMA-7744"),
            container,
            cwd: root(),
            scope: HostedSeatScope::Epic(epic_execution_scope()),
            prompt: text("continue epic leadership through Kontor"),
            role_prompt: None,
            credential: kontor_runtime::adapter::ScopedSeatCredential::new(
                "kontor-seat-v2.test.recovery.redacted".to_owned(),
            ),
            fenced_predecessor_native_ids: Vec::new(),
            model_rung: model_rung(),
            fleet_provenance: None,
            // The recovery re-enters the same native under the same posture it
            // was launched with; a reload that silently changed mode would be a
            // replacement, not a recovery (ASMA-8193, ASMA-8115).
            autonomy: SeatAutonomy::standard(),
            context_policy: standard_context_policy(),
            requested_at: at("2026-08-16T09:10:00Z"),
        })
        .await
        .expect("the exact attached seat reloads and rehydrates its provider thread");
    assert!(!outcome.created);
    assert_eq!(outcome.identity.native_id.as_str(), AGENT_ID);
    assert_eq!(
        outcome.provider_session_id.as_ref().map(ExternalId::as_str),
        Some("prov_sess_1")
    );
    assert_eq!(plane.daemon.count("agent reload agt_implement"), 1);
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 0);
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn an_oversized_hosted_history_is_reconciled_through_smaller_reads_without_resending() {
    let seat_binding_id = SeatBindingId::generate();
    let mut agent = v(AGENT);
    agent["agent"]["labels"] = serde_json::json!({
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
    });
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("fetch_agent_request", agent)
        .then_answering_rpc(
            "fetch_agent_timeline_request",
            serde_json::json!({
                "filler": "x".repeat(MAX_FRAME_BYTES)
            }),
        )
        .answering_rpc("fetch_agent_timeline_request", v(TIMELINE_MESSAGE_LANDED));
    let plane = Plane::fresh(recorded);
    let outcome = plane
        .adapter
        .message_hosted_seat(&HostedSeatMessageRequest {
            resolved_route: None,
            seat_binding_id,
            identity: NativeRuntimeIdentity {
                runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
                host: name(HOST_KEY),
                generation: 1,
                native_id: external(AGENT_ID),
            },
            message_id: MessageId::parse(MESSAGE).expect("message id"),
            body: text("frozen completion wake"),
            sent_at: at("2026-08-20T05:10:00Z"),
        })
        .await
        .expect("smaller canonical pages retain the actual delivery proof");
    assert_eq!(outcome.position.sequence, 1);
    assert_eq!(plane.daemon.count("rpc fetch_agent_timeline_request"), 2);
    let reads = plane.daemon.sent_messages("fetch_agent_timeline_request");
    assert_eq!(reads[0]["limit"], 500);
    assert_eq!(reads[1]["limit"], 250);
    assert_eq!(reads[0]["cursor"], reads[1]["cursor"]);
    assert_eq!(reads[0]["direction"], reads[1]["direction"]);
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn a_fresh_adapter_reconciles_a_hosted_wake_from_canonical_history() {
    let seat_binding_id = SeatBindingId::generate();
    let mut agent = v(AGENT);
    agent["agent"]["labels"] = serde_json::json!({
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
    });
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("fetch_agent_request", agent)
        .answering_rpc("fetch_agent_timeline_request", v(TIMELINE_MESSAGE_LANDED));
    // `fresh` deliberately has no issued-binding/message ledger. The only
    // acknowledgement available after a daemon restart is Paseo's canonical
    // clientMessageId history for the exact hosted native.
    let plane = Plane::fresh(recorded);
    let outcome = plane
        .adapter
        .message_hosted_seat(&HostedSeatMessageRequest {
            resolved_route: None,
            seat_binding_id,
            identity: NativeRuntimeIdentity {
                runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
                host: name(HOST_KEY),
                generation: 1,
                native_id: external(AGENT_ID),
            },
            message_id: MessageId::parse(MESSAGE).expect("pinned message id"),
            body: text("frozen completion wake"),
            sent_at: at("2026-08-20T05:10:00Z"),
        })
        .await
        .expect("canonical history reconciles the hosted wake");
    assert_eq!(outcome.message_id.to_string(), MESSAGE);
    assert_eq!(outcome.position.sequence, 1);
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        0,
        "restart reconciliation never repeats the native message"
    );
}

/// A native already committed to append-only hosted-seat history no longer has
/// submission authority for the logical seat, even if Paseo still projects its
/// old labels. A route replay may therefore ignore that exact fenced identity
/// while every unrecognized live claimant remains a hard admission conflict.
#[tokio::test]
async fn a_fenced_historical_hosted_native_does_not_block_its_successor() {
    let seat_binding_id = SeatBindingId::generate();
    let retired_id = "agt_retired_predecessor";
    let mut workspace = v(WORKSPACE_ROOT_LOCAL);
    workspace["entries"][0]["name"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
    workspace["entries"][0]["title"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");

    let labels = serde_json::json!({
        "jira.epic": "ASMA-7744",
        "kontor.project_id": MINI_PROJECT,
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
        "kontor.role": "lsa",
        "kontor.role_slot_id": "lsa",
        "kontor.workspace_id": WORKSPACE_ID,
        "kontor.worktree": CWD,
    });
    let mut retired = v(AGENT);
    retired["agent"]["id"] = serde_json::json!(retired_id);
    retired["agent"]["labels"] = labels.clone();
    let retired_list = serde_json::json!({
        "requestId": "req-fixture",
        "entries": [{
            "agent": retired["agent"].clone(),
            "project": retired["project"].clone()
        }],
        "pageInfo": {"nextCursor": null, "prevCursor": null, "hasMore": false}
    });

    let mut successor = v(AGENT);
    successor["agent"]["title"] = serde_json::json!("LSA · ASMA-7744");
    successor["agent"]["labels"] = labels;
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", workspace)
        .answering_rpc("fetch_agents_request", retired_list)
        .answering_rpc(
            "create_agent_request",
            serde_json::json!({
                "status": "agent_created",
                "agent": {"id": AGENT_ID}
            }),
        )
        .answering_rpc("fetch_agent_request", successor);
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-hosted-fenced-predecessor", &project_name())
        .await
        .expect("the epic project is prepared");
    let container = plane
        .adapter
        .prepare_container(&ecp_request(node(NODE_A), bound_root(node(NODE_B))))
        .await
        .expect("the existing exact ECP is bound")
        .snapshot;

    let mut request = HostedSeatLaunchRequest {
        resolved_route: None,
        seat_binding_id,
        role_slot_id: slot("lsa"),
        display_name: name("LSA · ASMA-7744"),
        container,
        cwd: root(),
        scope: HostedSeatScope::Epic(epic_execution_scope()),
        prompt: text("continue epic leadership through Kontor"),
        role_prompt: None,
        credential: kontor_runtime::adapter::ScopedSeatCredential::new(
            "kontor-seat-v2.test.2.redacted".to_owned(),
        ),
        fenced_predecessor_native_ids: Vec::new(),
        model_rung: model_rung(),
        fleet_provenance: None,
        autonomy: SeatAutonomy::standard(),
        context_policy: standard_context_policy(),
        requested_at: at("2026-08-16T09:10:00Z"),
    };
    let refused = plane
        .adapter
        .launch_hosted_seat(&request)
        .await
        .expect_err("an unrecognized live claimant remains an admission conflict");
    assert!(
        matches!(
            refused,
            RuntimeError::SlotAlreadyAdmitted { .. } | RuntimeError::CorrelationFailed
        ),
        "unexpected refusal: {refused:?}"
    );
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 0);

    request.fenced_predecessor_native_ids = vec![external(retired_id)];
    let outcome = plane
        .adapter
        .launch_hosted_seat(&request)
        .await
        .expect("the immutable history fence admits a distinct successor");

    assert!(outcome.created);
    assert_eq!(outcome.identity.native_id.as_str(), AGENT_ID);
    assert_eq!(plane.daemon.count("rpc create_agent_request"), 1);
    assert_eq!(
        plane.daemon.count(&format!("agent archive {retired_id}")),
        0,
        "the already-fenced native is never mutated by successor launch"
    );
}

/// Claiming a hand-started session is metadata-only: the native id and provider
/// conversation survive, while a duplicate visible title is released by exact
/// id. The final readback proves both mutations and the frozen route.
#[tokio::test]
async fn an_existing_session_claim_preserves_identity_and_releases_duplicate_titles() {
    let seat_binding_id = SeatBindingId::generate();
    let canonical_title = "LSA · ASMA-7744";
    let conflict_id = "agt_conflict";
    let conflict_title = format!("Unclaimed · lsa · {conflict_id}");
    let canonical_labels = [
        (label::JIRA_EPIC.to_owned(), "ASMA-7744".to_owned()),
        (label::PROJECT_ID.to_owned(), MINI_PROJECT.to_owned()),
        (label::SEAT_BINDING.to_owned(), seat_binding_id.to_string()),
        (label::HOSTED_SEAT.to_owned(), "true".to_owned()),
        (label::ROLE.to_owned(), "lsa".to_owned()),
        (label::ROLE_SLOT.to_owned(), "lsa".to_owned()),
        (label::WORKSPACE_ID.to_owned(), WORKSPACE_ID.to_owned()),
        (label::WORKTREE.to_owned(), CWD.to_owned()),
    ]
    .into_iter()
    .collect::<BTreeMap<_, _>>();
    let conflict_labels = [(
        label::TITLE_RELEASED_FOR.to_owned(),
        seat_binding_id.to_string(),
    )]
    .into_iter()
    .collect::<BTreeMap<_, _>>();

    let mut claimant_before = v(AGENT);
    claimant_before["agent"]["title"] = serde_json::json!("hand-started LSA");
    claimant_before["agent"]["labels"] = serde_json::json!({});
    let mut claimant_after = claimant_before.clone();
    claimant_after["agent"]["title"] = serde_json::json!(canonical_title);
    claimant_after["agent"]["labels"] = serde_json::to_value(&canonical_labels).expect("labels");

    let mut conflict_before = claimant_before.clone();
    conflict_before["agent"]["id"] = serde_json::json!(conflict_id);
    conflict_before["agent"]["title"] = serde_json::json!(canonical_title);
    conflict_before["agent"]["runtimeInfo"]["sessionId"] = serde_json::json!("prov_sess_conflict");
    conflict_before["agent"]["persistence"]["sessionId"] = serde_json::json!("prov_sess_conflict");
    let mut conflict_after = conflict_before.clone();
    conflict_after["agent"]["title"] = serde_json::json!(conflict_title);
    conflict_after["agent"]["labels"] = serde_json::to_value(&conflict_labels).expect("labels");

    let agent_list = |claimant: &serde_json::Value, conflict: &serde_json::Value| {
        serde_json::json!({
            "requestId": "req-fixture",
            "entries": [
                { "agent": claimant["agent"].clone(), "project": claimant["project"].clone() },
                { "agent": conflict["agent"].clone(), "project": conflict["project"].clone() }
            ],
            "pageInfo": { "nextCursor": null, "prevCursor": null, "hasMore": false }
        })
    };
    let before_list = agent_list(&claimant_before, &conflict_before);
    let after_list = agent_list(&claimant_after, &conflict_after);
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(
            &PaseoCommand::agent_update(conflict_id, Some(&conflict_title), &conflict_labels),
            r#"{"agentId":"agt_conflict"}"#,
        )
        .answering(
            &PaseoCommand::agent_update(AGENT_ID, Some(canonical_title), &canonical_labels),
            r#"{"agentId":"agt_implement"}"#,
        )
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_ROOT_LOCAL))
        .then_answering_rpc("fetch_agent_request", claimant_before.clone())
        .then_answering_rpc("fetch_agent_request", claimant_before)
        .then_answering_rpc("fetch_agent_request", conflict_after)
        .then_answering_rpc("fetch_agent_request", claimant_after.clone())
        .answering_rpc("fetch_agent_request", claimant_after)
        .then_answering_rpc("fetch_agents_request", before_list.clone())
        .then_answering_rpc("fetch_agents_request", before_list)
        .answering_rpc("fetch_agents_request", after_list);
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-seat-claim", &project_name())
        .await
        .expect("the epic project is prepared");
    let request = HostedSeatClaimRequest {
        resolved_route: None,
        seat_binding_id,
        role_slot_id: slot("lsa"),
        display_name: name(canonical_title),
        container_native_id: external(WORKSPACE_ID),
        cwd: root(),
        scope: HostedSeatScope::Epic(epic_execution_scope()),
        claimant_native_id: external(AGENT_ID),
        expected_claimant_provider_session_id: None,
        expected_predecessor: None,
        requested_at: at("2026-08-20T05:05:00Z"),
    };

    let preview = plane
        .adapter
        .preview_hosted_seat_claim(&request)
        .await
        .expect("the exact existing session can be previewed");
    assert_eq!(preview.identity.native_id.as_str(), AGENT_ID);
    assert_eq!(
        preview.provider_session_id.as_ref().map(ExternalId::as_str),
        Some("prov_sess_1")
    );
    assert_eq!(preview.title_conflicts.len(), 1);
    assert_eq!(preview.title_conflicts[0].native_id.as_str(), conflict_id);

    let mut apply = request;
    apply.expected_claimant_provider_session_id = preview.provider_session_id.clone();
    let outcome = plane
        .adapter
        .claim_hosted_seat(&apply)
        .await
        .expect("the metadata-only claim is applied and re-read");
    assert!(outcome.changed);
    assert!(outcome.claim.already_claimed);
    assert_eq!(outcome.claim.identity, preview.identity);
    assert_eq!(
        outcome.claim.provider_session_id,
        preview.provider_session_id
    );
    assert_eq!(outcome.claim.model_rung, preview.model_rung);
    assert_eq!(plane.daemon.count("agent update agt_implement"), 1);
    assert_eq!(plane.daemon.count("agent update agt_conflict"), 1);
    assert_eq!(plane.daemon.count("agent archive"), 0);
}

/// Hosted-seat titles are scoped to their exact native container. A delivery
/// seat in a sibling TSW may legitimately carry the same role title; its Kontor
/// ownership remains authoritative in that workspace and must neither block nor
/// be rewritten by an ECP claim.
#[tokio::test]
async fn a_sibling_workspace_title_does_not_block_an_exact_hosted_seat_claim() {
    let seat_binding_id = SeatBindingId::generate();
    let canonical_title = "SWE";
    let mut claimant = v(AGENT);
    claimant["agent"]["title"] = serde_json::json!("hand-started SWE");
    claimant["agent"]["labels"] = serde_json::json!({});

    let mut sibling = claimant.clone();
    sibling["agent"]["id"] = serde_json::json!("agt_sibling_swe");
    sibling["agent"]["title"] = serde_json::json!(canonical_title);
    sibling["agent"]["workspaceId"] = serde_json::json!("wks_sibling_tsw");
    sibling["agent"]["cwd"] = serde_json::json!("/w/sibling-tsw");
    sibling["agent"]["runtimeInfo"]["sessionId"] = serde_json::json!("prov_sess_sibling");
    sibling["agent"]["persistence"]["sessionId"] = serde_json::json!("prov_sess_sibling");
    sibling["agent"]["labels"] = serde_json::json!({
        "kontor.seat_binding_id": SeatBindingId::generate().to_string(),
        "kontor.hosted_seat": "true",
        "kontor.role_slot": "swe",
        "kontor.workspace_id": "wks_sibling_tsw",
        "kontor.worktree": "/w/sibling-tsw"
    });
    let listing = serde_json::json!({
        "requestId": "req-fixture",
        "entries": [
            { "agent": claimant["agent"].clone(), "project": claimant["project"].clone() },
            { "agent": sibling["agent"].clone(), "project": sibling["project"].clone() }
        ],
        "pageInfo": { "nextCursor": null, "prevCursor": null, "hasMore": false }
    });
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_ROOT_LOCAL))
        .answering_rpc("fetch_agent_request", claimant)
        .answering_rpc("fetch_agents_request", listing);
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-seat-claim-sibling", &project_name())
        .await
        .expect("the epic project is prepared");

    let preview = plane
        .adapter
        .preview_hosted_seat_claim(&HostedSeatClaimRequest {
            resolved_route: None,
            seat_binding_id,
            role_slot_id: slot("swe"),
            display_name: name(canonical_title),
            container_native_id: external(WORKSPACE_ID),
            cwd: root(),
            scope: HostedSeatScope::Epic(epic_execution_scope()),
            claimant_native_id: external(AGENT_ID),
            expected_claimant_provider_session_id: None,
            expected_predecessor: None,
            requested_at: at("2026-09-14T17:30:00Z"),
        })
        .await
        .expect("a sibling TSW title is outside the ECP collision domain");

    assert!(preview.title_conflicts.is_empty());
    assert_eq!(preview.identity.native_id.as_str(), AGENT_ID);
    assert_eq!(plane.daemon.count("agent update"), 0);
    assert_eq!(plane.daemon.count("agent archive"), 0);
}

/// An admin-authorized Core Team route correction archives the exact idle,
/// failed or closed native predecessor and proves the archive by the same id. A
/// replay observes the archived stamp and emits no second native effect.
#[tokio::test]
async fn an_exact_idle_hosted_seat_can_be_retired_once_with_evidence_preserved() {
    for status in ["idle", "error", "closed"] {
        let seat_binding_id = SeatBindingId::generate();
        let labels = serde_json::json!({
            "kontor.seat_binding_id": seat_binding_id.to_string(),
            "kontor.hosted_seat": "true",
        });
        let mut before = v(AGENT);
        before["agent"]["status"] = serde_json::json!(status);
        before["agent"]["labels"] = labels.clone();
        let mut after = before.clone();
        after["agent"]["archivedAt"] = serde_json::json!("2026-08-20T05:10:00.000Z");
        after["agent"]["status"] = serde_json::json!("closed");

        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
            .announcing(&v(SERVER_INFO))
            .then_answering_rpc("fetch_agent_request", before)
            .answering_rpc("fetch_agent_request", after);
        let plane = Plane::fresh(recorded);
        let request = HostedSeatRetireRequest {
            resolved_route: None,
            placement: Some(kontor_runtime::adapter::HostedSeatRetirePlacement {
                workspace_native_id: external(WORKSPACE_ID),
                canonical_cwd: WorkspaceRoot::parse(CWD).expect("cwd"),
                provider_session_id: None,
            }),
            seat_binding_id,
            identity: NativeRuntimeIdentity {
                runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
                host: name(HOST_KEY),
                generation: 1,
                native_id: external(AGENT_ID),
            },
            model_rung: model_rung(),
            autonomy: SeatAutonomy::standard(),
            requested_at: at("2026-08-20T05:10:00Z"),
        };

        let retired = plane
            .adapter
            .retire_hosted_seat(&request)
            .await
            .expect("the exact idle predecessor is retired");
        assert_eq!(retired.identity, request.identity);
        assert_eq!(plane.daemon.count("agent archive agt_implement"), 1);

        let replayed = plane
            .adapter
            .retire_hosted_seat(&request)
            .await
            .expect("the archived predecessor is an idempotent readback");
        assert_eq!(replayed.identity, request.identity);
        assert_eq!(
            plane.daemon.count("agent archive agt_implement"),
            1,
            "retirement replay must not archive twice"
        );
    }
}

/// Paseo removes an archived agent from its exact active lookup even though
/// the include-archived directory still carries the immutable archive stamp.
/// Retirement must use that directory only for terminal proof, both after the
/// first effect and when an apply is retried after losing its acknowledgement.
#[tokio::test]
async fn hosted_seat_retirement_replays_when_exact_fetch_hides_the_archive() {
    let seat_binding_id = SeatBindingId::generate();
    let labels = serde_json::json!({
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
    });
    let mut before = v(AGENT);
    before["agent"]["labels"] = labels.clone();
    let mut archived = v(AGENT_LIST_ARCHIVED_ONLY);
    archived["entries"][0]["agent"]["labels"] = labels;
    archived["entries"][0]["agent"]["status"] = serde_json::json!("closed");

    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
        .announcing(&v(SERVER_INFO))
        .then_answering_rpc("fetch_agent_request", before)
        .answering_rpc("fetch_agent_request", v(AGENT_NOT_FOUND))
        .answering_rpc("fetch_agents_request", archived);
    let plane = Plane::fresh(recorded);
    let request = HostedSeatRetireRequest {
        resolved_route: None,
        placement: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: model_rung(),
        autonomy: SeatAutonomy::standard(),
        requested_at: at("2026-08-20T05:10:00Z"),
    };

    let retired = plane
        .adapter
        .retire_hosted_seat(&request)
        .await
        .expect("the archive is proved from the include-archived directory");
    assert_eq!(retired.identity, request.identity);

    let replayed = plane
        .adapter
        .retire_hosted_seat(&request)
        .await
        .expect("a lost post-archive acknowledgement replays without a second effect");
    assert_eq!(replayed.identity, request.identity);
    assert_eq!(plane.daemon.count("agent archive agt_implement"), 1);
}

#[tokio::test]
async fn hosted_cleanup_refuses_running_or_moved_sessions_before_native_retirement() {
    for case in [
        "running",
        "error-with-permission",
        "closed-with-permission",
        "workspace",
        "cwd",
        "provider-conversation",
        "read-only",
        "missing-read",
    ] {
        let seat_binding_id = SeatBindingId::generate();
        let mut before = v(AGENT);
        before["agent"]["labels"] = serde_json::json!({"kontor.seat_binding_id": seat_binding_id.to_string(), "kontor.hosted_seat": "true"});
        let mut request = HostedSeatRetireRequest {
            resolved_route: None,
            seat_binding_id,
            identity: NativeRuntimeIdentity {
                runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime"),
                host: name(HOST_KEY),
                generation: 1,
                native_id: external(AGENT_ID),
            },
            model_rung: model_rung(),
            autonomy: SeatAutonomy::standard(),
            requested_at: at("2026-09-05T12:00:00Z"),
            placement: Some(kontor_runtime::adapter::HostedSeatRetirePlacement {
                workspace_native_id: external(WORKSPACE_ID),
                canonical_cwd: WorkspaceRoot::parse(CWD).expect("cwd"),
                provider_session_id: None,
            }),
        };
        match case {
            "running" => before["agent"]["status"] = serde_json::json!("running"),
            "error-with-permission" | "closed-with-permission" => {
                before["agent"]["status"] =
                    serde_json::json!(case.trim_end_matches("-with-permission"));
                before["agent"]["pendingPermissions"] =
                    v(AGENT_PERMISSION_OPEN)["agent"]["pendingPermissions"].clone();
            }
            "workspace" => before["agent"]["workspaceId"] = serde_json::json!("wks_other"),
            "cwd" => before["agent"]["cwd"] = serde_json::json!("/somebody/else"),
            "provider-conversation" => {
                request
                    .placement
                    .as_mut()
                    .expect("placement")
                    .provider_session_id = Some(external("expected-prior-conversation"))
            }
            _ => {}
        }
        let plane = Plane::fresh(daemon().answering_rpc("fetch_agent_request", before));
        if matches!(case, "read-only" | "missing-read") {
            let mut identity = v(SERVER_INFO);
            identity["permissions"] = if case == "read-only" {
                serde_json::json!(["workspace.read"])
            } else {
                serde_json::json!(["workspace.write"])
            };
            plane.daemon.set_identity(&identity);
        }
        assert!(
            plane.adapter.retire_hosted_seat(&request).await.is_err(),
            "{case} refuses"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "{case} does not archive"
        );
    }
}

#[tokio::test]
async fn hosted_seat_inspection_reports_an_exact_hidden_archive_without_mutation() {
    let seat_binding_id = SeatBindingId::generate();
    let mut archived = v(AGENT_LIST_ARCHIVED_ONLY);
    archived["entries"][0]["agent"]["labels"] = serde_json::json!({
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
    });
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("fetch_agent_request", v(AGENT_NOT_FOUND))
        .answering_rpc("fetch_agents_request", archived);
    let plane = Plane::fresh(recorded);
    let request = HostedSeatInspectRequest {
        resolved_route: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: model_rung(),
        autonomy: SeatAutonomy::standard(),
        requested_at: at("2026-08-20T05:10:00Z"),
    };

    let inspection = plane
        .adapter
        .inspect_hosted_seat(&request)
        .await
        .expect("the include-archived census proves the exact native");
    assert_eq!(inspection.identity, request.identity);
    assert_eq!(inspection.state, HostedSeatNativeState::Archived);
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn hosted_seat_inspection_reports_a_missing_exact_native_without_mutation() {
    let seat_binding_id = SeatBindingId::generate();
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("fetch_agent_request", v(AGENT_NOT_FOUND))
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    let plane = Plane::fresh(recorded);
    let request = HostedSeatInspectRequest {
        resolved_route: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: model_rung(),
        autonomy: SeatAutonomy::standard(),
        requested_at: at("2026-08-20T05:10:00Z"),
    };

    let inspection = plane
        .adapter
        .inspect_hosted_seat(&request)
        .await
        .expect("absence from both exact and archive-aware census is authoritative");
    assert_eq!(inspection.identity, request.identity);
    assert_eq!(inspection.state, HostedSeatNativeState::Missing);
    assert!(plane.daemon.mutations().is_empty());
}

/// A terminal archive is accepted from its exact correlated predecessor even
/// when that legacy seat used a permission mode the current policy rejects.
/// The seat is no longer driveable, so live-route validation must not wedge
/// the logical Core Team binding before its archived readback can settle.
#[tokio::test]
async fn an_archived_hosted_seat_replays_before_live_permission_mode_validation() {
    let seat_binding_id = SeatBindingId::generate();
    let mut archived = v(AGENT);
    archived["agent"]["labels"] = serde_json::json!({
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
    });
    archived["agent"]["currentModeId"] = serde_json::json!("bypassPermissions");
    archived["agent"]["archivedAt"] = serde_json::json!("2026-08-20T05:10:00.000Z");
    archived["agent"]["status"] = serde_json::json!("closed");

    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("fetch_agent_request", archived);
    let plane = Plane::fresh(recorded);
    let request = HostedSeatRetireRequest {
        resolved_route: None,
        placement: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: model_rung(),
        autonomy: SeatAutonomy::standard(),
        requested_at: at("2026-08-20T05:10:00Z"),
    };

    let retired = plane
        .adapter
        .retire_hosted_seat(&request)
        .await
        .expect("the exact archived predecessor settles despite its legacy mode");

    assert_eq!(retired.identity, request.identity);
    assert!(
        plane.daemon.mutations().is_empty(),
        "an archived replay performs no second native effect"
    );
}

fn hosted_retire_request(seat_binding_id: SeatBindingId) -> HostedSeatRetireRequest {
    HostedSeatRetireRequest {
        resolved_route: None,
        placement: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: model_rung(),
        autonomy: SeatAutonomy::standard(),
        requested_at: at("2026-08-20T05:10:00Z"),
    }
}

fn hosted_labels(seat_binding_id: SeatBindingId) -> serde_json::Value {
    serde_json::json!({
        "kontor.seat_binding_id": seat_binding_id.to_string(),
        "kontor.hosted_seat": "true",
    })
}

/// Paseo writes `archivedAt` before it closes the runtime. An archive the
/// retirement did not perform itself — a lost acknowledgement, an operator's
/// manual archive — is therefore evidence only with the `closed` status a
/// successful close persists. A failed close, a reopened predecessor or a
/// pending permission keeps the seat unretired, and nothing is archived again.
#[tokio::test]
async fn an_archive_stamp_without_close_evidence_does_not_retire_a_hosted_seat() {
    for (status, permission) in [
        // A failed close: the stamp beside a runtime that still reads idle.
        ("idle", false),
        ("error", false),
        // Reopened after the archive.
        ("running", false),
        ("initializing", false),
        ("closed", true),
    ] {
        let seat_binding_id = SeatBindingId::generate();
        let mut archived = v(AGENT);
        archived["agent"]["labels"] = hosted_labels(seat_binding_id);
        archived["agent"]["archivedAt"] = serde_json::json!("2026-08-20T05:10:00.000Z");
        archived["agent"]["status"] = serde_json::json!(status);
        if permission {
            archived["agent"]["pendingPermissions"] =
                v(AGENT_PERMISSION_OPEN)["agent"]["pendingPermissions"].clone();
        }
        let plane = Plane::fresh(
            RecordedPaseo::new()
                .answering(&PaseoCommand::version(), VERSION)
                .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
                .announcing(&v(SERVER_INFO))
                .answering_rpc("fetch_agent_request", archived),
        );

        let refused = plane
            .adapter
            .retire_hosted_seat(&hosted_retire_request(seat_binding_id))
            .await;

        assert!(
            matches!(refused, Err(RuntimeError::ReplacementNotEvidenced { .. })),
            "{status} (pending permission: {permission}) was accepted as retired: {refused:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "{status} (pending permission: {permission}) wrote to the runtime"
        );
    }
}

/// Readbacks of a predecessor reopened after this call's own archive: still
/// archived but working, or unarchived again (a prompt unarchives) while
/// working or idle.
const REOPENED_AFTER_ACK: [(Option<&str>, &str); 3] = [
    (Some("2026-08-20T05:10:00.000Z"), "running"),
    (None, "running"),
    (None, "idle"),
];

/// Asserts a post-acknowledgement reopen refused as no retirement, never as
/// predecessor absence, after exactly the one intended archive.
fn assert_reopen_refused(plane: &Plane, refused: RuntimeResult<impl std::fmt::Debug>) {
    let error = refused.expect_err("a reopened predecessor was accepted as retired");
    assert!(
        matches!(error, RuntimeError::ReplacementNotEvidenced { .. }),
        "{error:?}"
    );
    assert!(!error.proves_hosted_predecessor_absent());
    assert_eq!(
        plane.daemon.mutations(),
        vec![PaseoCommand::agent_archive(AGENT_ID).route().to_owned()]
    );
}

/// The acknowledgement proves the close happened, not that nothing reopened
/// the predecessor afterwards. A readback that finds it working or unarchived
/// again is no retirement, and the successor must not launch beside it.
#[tokio::test]
async fn an_acknowledged_archive_that_reads_back_working_does_not_retire_a_hosted_seat() {
    for (archived_at, status) in REOPENED_AFTER_ACK {
        let seat_binding_id = SeatBindingId::generate();
        let mut before = v(AGENT);
        before["agent"]["labels"] = hosted_labels(seat_binding_id);
        let mut reopened = before.clone();
        reopened["agent"]["archivedAt"] = serde_json::json!(archived_at);
        reopened["agent"]["status"] = serde_json::json!(status);
        let plane = Plane::fresh(
            RecordedPaseo::new()
                .answering(&PaseoCommand::version(), VERSION)
                .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
                .announcing(&v(SERVER_INFO))
                .then_answering_rpc("fetch_agent_request", before)
                .answering_rpc("fetch_agent_request", reopened),
        );

        let refused = plane
            .adapter
            .retire_hosted_seat(&hosted_retire_request(seat_binding_id))
            .await;

        assert_reopen_refused(&plane, refused);
    }
}

/// Version boundary. The recorded Paseo 0.8.0 archive readback carries its
/// stamp beside an `idle` status, which is indistinguishable from a failed
/// close. On such a host an archive the retirement did not perform is no
/// evidence, so the replacement is refused fail-safe rather than admitted on
/// the stamp. No compatibility with those hosts is claimed for this path.
#[tokio::test]
async fn a_paseo_0_8_archive_readback_is_not_retirement_evidence() {
    use kontor_runtime::adapter::ConsultationSeatRetireRequest;
    let seat_binding_id = SeatBindingId::generate();
    let mut hosted = v(AGENT_ARCHIVED);
    hosted["agent"]["labels"] = hosted_labels(seat_binding_id);
    assert_eq!(
        hosted["agent"]["status"], "idle",
        "the recorded 0.8.0 shape"
    );
    let plane = Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("fetch_agent_request", hosted),
    );
    assert!(matches!(
        plane
            .adapter
            .retire_hosted_seat(&hosted_retire_request(seat_binding_id))
            .await,
        Err(RuntimeError::ReplacementNotEvidenced { .. })
    ));
    assert!(plane.daemon.mutations().is_empty());

    let run_id = ConsultationRunId::Committee(CommitteeRunId::parse(MINI_PROJECT).unwrap());
    let seat_binding_id = SeatBindingId::parse(RUN_QA).unwrap();
    let mut consultation = consultation_agent(AGENT_ARCHIVED, run_id, seat_binding_id);
    consultation["agent"]["labels"][label::READ_ONLY] = serde_json::json!("true");
    let plane = Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("fetch_agent_request", consultation),
    );
    let request = ConsultationSeatRetireRequest {
        resolved_route: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).unwrap(),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: model_rung(),
        route_provenance: kontor_runtime::adapter::ConsultationRouteProvenance::template(
            ContentHash::of(b"template"),
        ),
        requested_at: kontor_core::id::Timestamp::now(),
    };
    assert!(matches!(
        plane.adapter.retire_consultation_seat(&request).await,
        Err(RuntimeError::ReplacementNotEvidenced { .. })
    ));
    assert!(plane.daemon.mutations().is_empty());
}

/// A consultation recovery follows the same rule after its own archive: a
/// predecessor reading back working or unarchived again was reopened and is
/// not retired.
#[tokio::test]
async fn an_acknowledged_consultation_archive_that_reads_back_working_is_refused() {
    use kontor_runtime::adapter::ConsultationSeatRetireRequest;
    let run_id = ConsultationRunId::Committee(CommitteeRunId::parse(MINI_PROJECT).unwrap());
    let seat_binding_id = SeatBindingId::parse(RUN_QA).unwrap();
    let request = ConsultationSeatRetireRequest {
        resolved_route: None,
        seat_binding_id,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).unwrap(),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(AGENT_ID),
        },
        model_rung: model_rung(),
        route_provenance: kontor_runtime::adapter::ConsultationRouteProvenance::template(
            ContentHash::of(b"template"),
        ),
        requested_at: kontor_core::id::Timestamp::now(),
    };
    for (archived_at, status) in REOPENED_AFTER_ACK {
        let mut before = consultation_agent(AGENT_IDLE_FINISHED, run_id, seat_binding_id);
        before["agent"]["labels"][label::READ_ONLY] = serde_json::json!("true");
        let mut reopened = before.clone();
        reopened["agent"]["archivedAt"] = serde_json::json!(archived_at);
        reopened["agent"]["status"] = serde_json::json!(status);
        let plane = Plane::fresh(
            RecordedPaseo::new()
                .answering(&PaseoCommand::version(), VERSION)
                .answering(&PaseoCommand::agent_archive(AGENT_ID), CLI_AGENT_ARCHIVED)
                .then_answering_rpc("fetch_agent_request", before)
                .answering_rpc("fetch_agent_request", reopened),
        );
        let refused = plane.adapter.retire_consultation_seat(&request).await;
        assert_reopen_refused(&plane, refused);
    }
}

/// A legacy alias at the canonical path is retitle-required, not vacancy.
#[tokio::test]
async fn a_nonmatching_alias_at_the_canonical_path_blocks_duplication() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        // This fixture carries a legacy suffixed title.
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_OTHER_NODE));
    let plane = Plane::fresh(recorded);

    let refused = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect_err("the existing identity must be retitled, not duplicated");
    assert!(matches!(refused, RuntimeError::WorkspaceMismatch { .. }));
    assert!(
        plane.daemon.mutations().is_empty(),
        "the refusal neither creates nor mutates the existing identity: {:?}",
        plane.daemon.mutations()
    );
}

/// A child with no bound parent stops, and never falls back to a project of its
/// own.
#[tokio::test]
async fn a_child_without_its_parent_binding_never_falls_back_to_a_new_project() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST));
    let plane = Plane::fresh(recorded);

    let refusal = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), None))
        .await
        .expect_err("a child whose root is missing has nowhere to be");
    assert_eq!(
        refusal,
        RuntimeError::WorkspaceMismatch {
            rule: "a native_child requires the exact native parent binding"
        }
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "nothing is created when the parent binding is absent: {:?}",
        plane.daemon.mutations()
    );
}

/// A configured root is adopted by exact readback, and never registered again.
#[tokio::test]
async fn a_configured_root_is_adopted_by_exact_id_and_never_created() {
    let mut configured = config();
    let root_node = node(NODE_B);
    configured
        .adopted_containers
        .insert(root_node, external(PROJECT_ID));
    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST)),
    );
    let adapter = PaseoAdapter::new(
        configured,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("the plane builds");

    let outcome = adapter
        .prepare_container(&ContainerRequest {
            container_binding_id: ContainerBindingId::generate(),
            topology_node_id: root_node,
            topology: topology(),
            scope: Some(epic_execution_scope()),
            capabilities: vec![NodeProjectionCapability::NativeRoot],
            display_name: name("Epic · ASMA-7871"),
            parent: None,
            cwd: Some(WorkspaceRoot::parse("/w/epic").expect("an absolute path")),
            bound_native_id: None,
            epic_container: true,
            task_id: None,
            team_run_id: None,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect("the configured project is adopted");

    assert!(!outcome.created, "an adopted root is not registered again");
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        PROJECT_ID
    );
    assert!(
        recorded.mutations().is_empty(),
        "adoption is a readback and nothing else: {:?}",
        recorded.mutations()
    );
}

/// A fresh native root receives the caller-rendered Team Definition title
/// before Kontor persists its binding.
///
/// Paseo's `project.add` request accepts only a directory, so the daemon first
/// derives the visible title from that directory's UUID basename. The adapter
/// must correct that native default through the supported project-rename
/// envelope and prove the same id, root and canonical title by readback.
#[tokio::test]
async fn a_fresh_native_root_is_canonicalized_before_binding() {
    let raw_title = "01a0721b-ea30-7fe3-88a5-4d33ca613414";
    let desired_title = "ESW • APIE-8101";
    let root_path = "/state/runtime-roots/01a0721b-ea30-7fe3-88a5-4d33ca613414";
    let project = |title: &str| {
        serde_json::json!({
            "projectId": PROJECT_ID,
            "projectKey": "github.com/kontor/epic",
            "projectDisplayName": title,
            "projectCustomName": if title == raw_title { serde_json::Value::Null } else { serde_json::json!(title) },
            "projectCustomIconRevision": null,
            "projectRootPath": root_path,
            "projectKind": "git"
        })
    };
    let project_list = |title: &str| {
        serde_json::json!({
            "requestId": "req-fixture",
            "projects": [project(title)]
        })
    };
    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO_NEWER_VERSION))
            .answering_rpc(
                "project.add.request",
                serde_json::json!({
                    "requestId": "req-fixture",
                    "project": project(raw_title),
                    "error": null,
                    "errorCode": null
                }),
            )
            .then_answering_rpc("project.list.request", project_list(raw_title))
            .answering_rpc("project.list.request", project_list(desired_title))
            .answering_rpc(
                "project.rename.request",
                serde_json::json!({
                    "requestId": "req-fixture",
                    "projectId": PROJECT_ID,
                    "accepted": true,
                    "customName": desired_title,
                    "error": null
                }),
            ),
    );
    let adapter = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("the plane builds");
    let request = ContainerRequest {
        container_binding_id: ContainerBindingId::generate(),
        topology_node_id: node(NODE_B),
        topology: topology(),
        scope: Some(epic_execution_scope()),
        capabilities: vec![NodeProjectionCapability::NativeRoot],
        display_name: name(desired_title),
        parent: None,
        cwd: Some(WorkspaceRoot::parse(root_path).expect("an absolute epic root")),
        bound_native_id: None,
        epic_container: true,
        task_id: None,
        team_run_id: None,
        requested_at: at("2026-09-06T07:00:00Z"),
    };

    let outcome = adapter
        .prepare_container(&request)
        .await
        .expect("the canonical project is prepared");

    assert!(outcome.created);
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        PROJECT_ID
    );
    assert_eq!(
        outcome
            .snapshot
            .binding
            .root
            .as_ref()
            .map(WorkspaceRoot::as_str),
        Some(root_path)
    );
    assert_eq!(recorded.count("rpc project.add.request"), 1);
    assert_eq!(recorded.count("rpc project.rename.request"), 1);
    assert!(adapter.container_binding(node(NODE_B)).is_some());
}

/// A daemon that cannot guarantee the project-rename contract never gets a
/// `project.add`. On the supported 0.8.0 baseline the correlated rename is
/// implied by the floor plus `workspace.manage`; a build that cannot carry it
/// is below the floor, where native-root preparation is withheld entirely — so
/// the refusal lands on `PrepareProject` before any project is created.
#[tokio::test]
async fn a_fresh_native_root_requires_project_rename_before_creation() {
    let mut pre_rename = v(SERVER_INFO);
    pre_rename["version"] = serde_json::json!("0.3.9");
    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&pre_rename)
            .answering_rpc("project.add.request", v(PROJECT_ADDED)),
    );
    let adapter = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("the plane builds");

    let error = adapter
        .prepare_container(&ContainerRequest {
            container_binding_id: ContainerBindingId::generate(),
            topology_node_id: node(NODE_B),
            topology: topology(),
            scope: Some(epic_execution_scope()),
            capabilities: vec![NodeProjectionCapability::NativeRoot],
            display_name: name("ESW • APIE-8101"),
            parent: None,
            cwd: Some(
                WorkspaceRoot::parse("/state/runtime-roots/01a0721b-ea30-7fe3-88a5-4d33ca613414")
                    .expect("an absolute epic root"),
            ),
            bound_native_id: None,
            epic_container: true,
            task_id: None,
            team_run_id: None,
            requested_at: at("2026-09-06T07:00:00Z"),
        })
        .await
        .expect_err("a UUID-titled native project must not be created without rename support");

    assert_eq!(
        error,
        RuntimeError::UnsupportedCapability {
            capability: RuntimeCapability::PrepareProject
        }
    );
    assert_eq!(recorded.count("rpc project.add.request"), 0);
    assert!(adapter.container_binding(node(NODE_B)).is_none());
}

/// An acknowledged rename is not completion. If exact readback still carries
/// the derived UUID title, the native root remains unbound and therefore cannot
/// become a schedulable Kontor container.
#[tokio::test]
async fn a_fresh_native_root_refuses_a_stale_title_readback() {
    let raw_title = "01a0721b-ea30-7fe3-88a5-4d33ca613414";
    let root_path = "/state/runtime-roots/01a0721b-ea30-7fe3-88a5-4d33ca613414";
    let project = serde_json::json!({
        "projectId": PROJECT_ID,
        "projectKey": "github.com/kontor/epic",
        "projectDisplayName": raw_title,
        "projectCustomName": null,
        "projectCustomIconRevision": null,
        "projectRootPath": root_path,
        "projectKind": "git"
    });
    let project_list = serde_json::json!({
        "requestId": "req-fixture",
        "projects": [project.clone()]
    });
    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO_NEWER_VERSION))
            .answering_rpc(
                "project.add.request",
                serde_json::json!({
                    "requestId": "req-fixture",
                    "project": project,
                    "error": null,
                    "errorCode": null
                }),
            )
            .answering_rpc("project.list.request", project_list)
            .answering_rpc(
                "project.rename.request",
                serde_json::json!({
                    "requestId": "req-fixture",
                    "projectId": PROJECT_ID,
                    "accepted": true,
                    "customName": "ESW • APIE-8101",
                    "error": null
                }),
            ),
    );
    let adapter = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("the plane builds");

    let error = adapter
        .prepare_container(&ContainerRequest {
            container_binding_id: ContainerBindingId::generate(),
            topology_node_id: node(NODE_B),
            topology: topology(),
            scope: Some(epic_execution_scope()),
            capabilities: vec![NodeProjectionCapability::NativeRoot],
            display_name: name("ESW • APIE-8101"),
            parent: None,
            cwd: Some(WorkspaceRoot::parse(root_path).expect("an absolute epic root")),
            bound_native_id: None,
            epic_container: true,
            task_id: None,
            team_run_id: None,
            requested_at: at("2026-09-06T07:00:00Z"),
        })
        .await
        .expect_err("a stale native title may not become a durable binding");

    assert_eq!(
        error,
        RuntimeError::WorkspaceMismatch {
            rule: "the native project did not come back carrying the title it was renamed to"
        }
    );
    assert_eq!(recorded.count("rpc project.add.request"), 1);
    assert_eq!(recorded.count("rpc project.rename.request"), 1);
    assert!(adapter.container_binding(node(NODE_B)).is_none());
}

/// A root without its own directory is refused instead of silently becoming the
/// first epic registered from the plane's shared checkout.
#[tokio::test]
async fn a_root_that_names_no_directory_is_refused_without_a_shared_checkout_fallback() {
    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("project.add.request", v(PROJECT_ADDED)),
    );
    let adapter = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("the plane builds");

    let refused = adapter
        .prepare_container(&ContainerRequest {
            container_binding_id: ContainerBindingId::generate(),
            topology_node_id: node(NODE_B),
            topology: topology(),
            scope: Some(epic_execution_scope()),
            capabilities: vec![NodeProjectionCapability::NativeRoot],
            display_name: name("Epic · ASMA-7872"),
            parent: None,
            // The whole point: nothing above the leaf carries one.
            cwd: None,
            bound_native_id: None,
            epic_container: true,
            task_id: None,
            team_run_id: None,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect_err("an unscoped root may not reuse the plane checkout");

    assert!(
        matches!(refused, RuntimeError::WorkspaceMismatch { .. }),
        "got {refused:?}"
    );
    assert_eq!(
        recorded.count("rpc project.add.request"),
        0,
        "a missing explicit root reaches no create surface"
    );
}

/// GAP-06. One runtime adapter is a host plane, not one epic. A second epic must
/// therefore get a distinct native root, prepare a task absent from the static
/// compatibility map, and retain both project identities across restart.
#[tokio::test]
async fn two_epics_share_one_plane_without_sharing_a_project_or_static_task_scope() {
    assert_two_epic_plane(false).await;
}

#[tokio::test]
async fn a_neutral_plane_materializes_only_supplied_epics_and_preserves_them_across_restart() {
    assert_two_epic_plane(true).await;
}

async fn assert_two_epic_plane(neutral: bool) {
    let mut runtime_config = config();
    if neutral {
        runtime_config.mini_project_id = None;
        runtime_config.scope = None;
    }
    let project = |id: &str, display: &str, root: &str| {
        serde_json::json!({
            "projectId": id,
            "projectKey": format!("fixture/{id}"),
            "projectDisplayName": display,
            "projectCustomName": null,
            "projectCustomIconRevision": null,
            "projectRootPath": root,
            "projectKind": "git"
        })
    };
    let first_project = project(
        "prj_epic_a",
        "Epic · ASMA-7744 · Kontor MVP",
        "/state/runtime-roots/asma-7744",
    );
    let second_project = project(
        "prj_epic_b",
        "Epic · ASMA-9000 · QNR V2",
        "/state/runtime-roots/asma-9000",
    );
    let projects = serde_json::json!({
        "requestId": "req-fixture",
        "projects": [first_project.clone(), second_project.clone()]
    });
    let added = |project: serde_json::Value| {
        serde_json::json!({
            "requestId": "req-fixture",
            "project": project,
            "error": null,
            "errorCode": null
        })
    };

    let mut second_workspace = v(WORKSPACE_LIST_ONE);
    let entry = &mut second_workspace["entries"][0];
    entry["projectId"] = serde_json::json!("prj_epic_b");
    entry["projectDisplayName"] = serde_json::json!("Epic · ASMA-9000 · QNR V2");
    entry["projectCustomName"] = serde_json::json!("Epic · ASMA-9000 · QNR V2");
    entry["projectRootPath"] = serde_json::json!("/w/qnr/task-1");
    entry["workspaceDirectory"] = serde_json::json!("/w/qnr/task-1");
    entry["name"] = serde_json::json!("TSW · ASMA-9001 · QNR-01");
    entry["title"] = serde_json::json!("TSW · ASMA-9001 · QNR-01");
    entry["project"]["projectName"] = serde_json::json!("Epic · ASMA-9000 · QNR V2");
    entry["project"]["workspaceName"] = serde_json::json!("TSW · ASMA-9001 · QNR-01");
    entry["project"]["checkout"]["cwd"] = serde_json::json!("/w/qnr/task-1");
    entry["project"]["checkout"]["worktreeRoot"] = serde_json::json!("/w/qnr/task-1");

    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO_NEWER_VERSION))
            .then_answering_rpc("project.add.request", added(first_project))
            .then_answering_rpc("project.add.request", added(second_project))
            .answering_rpc("project.list.request", projects.clone())
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", second_workspace),
    );
    let adapter = PaseoAdapter::new(
        runtime_config.clone(),
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("the host plane builds");

    let first_scope = epic_execution_scope();
    let second_epic = EpicScope {
        mini_project_id: MiniProjectId::parse("01890000-0000-7000-8000-0000000000c2")
            .expect("a second epic id"),
        external_epic_key: external("ASMA-9000"),
        short_title: name("QNR V2"),
    };
    let second_task =
        TaskId::parse("01890000-0000-7000-8000-0000000000b9").expect("a second task id");
    let second_root = WorkspaceRoot::parse("/w/qnr/task-1").expect("an absolute worktree");
    let second_scope = ExecutionScope::for_task(
        second_epic.clone(),
        TaskScope {
            task_id: second_task,
            external_issue_key: external("ASMA-9001"),
            short_code: Some(external("QNR-01")),
            worktree: second_root.clone(),
        },
    );

    let first = adapter
        .prepare_container(&ContainerRequest {
            container_binding_id: ContainerBindingId::generate(),
            topology_node_id: node(NODE_B),
            topology: topology(),
            scope: Some(first_scope),
            capabilities: vec![NodeProjectionCapability::NativeRoot],
            display_name: name("Epic · ASMA-7744 · Kontor MVP"),
            parent: None,
            cwd: Some(
                WorkspaceRoot::parse("/state/runtime-roots/asma-7744")
                    .expect("an absolute epic root"),
            ),
            bound_native_id: None,
            epic_container: true,
            task_id: None,
            team_run_id: None,
            requested_at: at("2026-08-19T09:00:00Z"),
        })
        .await
        .expect("the first epic root is prepared");
    let second_node = TopologyNodeId::generate();
    let second = adapter
        .prepare_container(&ContainerRequest {
            container_binding_id: ContainerBindingId::generate(),
            topology_node_id: second_node,
            topology: topology(),
            scope: Some(ExecutionScope::for_epic(second_epic)),
            capabilities: vec![NodeProjectionCapability::NativeRoot],
            display_name: name("Epic · ASMA-9000 · QNR V2"),
            parent: None,
            cwd: Some(
                WorkspaceRoot::parse("/state/runtime-roots/asma-9000")
                    .expect("an absolute epic root"),
            ),
            bound_native_id: None,
            epic_container: true,
            task_id: None,
            team_run_id: None,
            requested_at: at("2026-08-19T09:01:00Z"),
        })
        .await
        .expect("the second epic root is prepared");

    assert_ne!(
        first.snapshot.binding.identity,
        second.snapshot.binding.identity
    );
    assert_eq!(recorded.count("rpc project.add.request"), 2);

    let workspace = adapter
        .prepare_workspace(&WorkspacePrepareRequest {
            scope: second_scope,
            team_run_id: TeamRunId::generate(),
            task_id: second_task,
            workspace_binding_id: WorkspaceBindingId::generate(),
            display_name: name("TSW • ASMA-9001 • QNR-2"),
            root: second_root,
            requested_at: at("2026-08-19T09:02:00Z"),
        })
        .await
        .expect("a dynamic task absent from runtimes.json is prepared");
    assert_eq!(
        workspace.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );
    assert_eq!(
        recorded
            .titles("workspace create")
            .last()
            .map(String::as_str),
        Some("TSW • ASMA-9001 • QNR-2"),
        "the adapter must pass the caller-rendered title verbatim"
    );

    let checkpoint = adapter.checkpoint();
    if neutral {
        assert!(
            checkpoint.project.is_none(),
            "no invented legacy epic binding"
        );
        assert_eq!(checkpoint.projects.len(), 2);
    } else {
        assert_eq!(
            checkpoint
                .project
                .as_ref()
                .expect("legacy epic")
                .project_id
                .as_str(),
            "prj_epic_a"
        );
        assert_eq!(checkpoint.projects.len(), 1);
        assert_eq!(checkpoint.projects[0].project_id.as_str(), "prj_epic_b");
    }

    let restarted_runtime = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", projects),
    );
    let restarted = PaseoAdapter::new(
        runtime_config.clone(),
        Box::new(Arc::clone(&restarted_runtime)),
        checkpoint,
    )
    .expect("both epic bindings restore");
    let mut first_replay = ContainerRequest {
        container_binding_id: first.snapshot.binding.id,
        topology_node_id: first.snapshot.binding.topology_node_id,
        topology: topology(),
        scope: Some(epic_execution_scope()),
        capabilities: vec![NodeProjectionCapability::NativeRoot],
        display_name: name("Epic · ASMA-7744 · Kontor MVP"),
        parent: None,
        cwd: first.snapshot.binding.root.clone(),
        bound_native_id: Some(first.snapshot.binding.identity.native_id.clone()),
        epic_container: true,
        task_id: None,
        team_run_id: None,
        requested_at: at("2026-08-19T09:03:00Z"),
    };
    let first_restored = restarted
        .prepare_container(&first_replay)
        .await
        .expect("the first persisted root re-attests");
    first_replay.container_binding_id = second.snapshot.binding.id;
    first_replay.topology_node_id = second.snapshot.binding.topology_node_id;
    first_replay.scope = Some(ExecutionScope::for_epic(EpicScope {
        mini_project_id: MiniProjectId::parse("01890000-0000-7000-8000-0000000000c2")
            .expect("a second epic id"),
        external_epic_key: external("ASMA-9000"),
        short_title: name("QNR V2"),
    }));
    first_replay.cwd = second.snapshot.binding.root.clone();
    first_replay.bound_native_id = Some(second.snapshot.binding.identity.native_id.clone());
    let second_restored = restarted
        .prepare_container(&first_replay)
        .await
        .expect("the second persisted root re-attests");
    assert!(!first_restored.created && !second_restored.created);
    assert_eq!(restarted_runtime.count("rpc project.add.request"), 0);
}

/// The shape comes from the pinned capabilities, and an undeclared one produces
/// no native effect at all.
#[tokio::test]
async fn an_undeclared_capability_reaches_no_paseo_surface() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO_DEGRADED))
        .answering_rpc("project.list.request", v(PROJECT_LIST));
    let plane = Plane::fresh(recorded);

    let refusal = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect_err("a degraded daemon prepares nothing");
    assert!(
        matches!(
            refusal,
            RuntimeError::UnsupportedCapability { .. } | RuntimeError::InsufficientTrust { .. }
        ),
        "{refusal:?}"
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "an undeclared capability produces no effect: {:?}",
        plane.daemon.mutations()
    );
}

/// A `logical_only` node has no native container, and asking for one is a
/// refusal rather than an empty success.
#[tokio::test]
async fn a_logical_only_node_is_never_given_a_native_container() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST));
    let plane = Plane::fresh(recorded);

    let mut request = child_request(node(NODE_A), None);
    request.capabilities = vec![NodeProjectionCapability::LogicalOnly];
    request.cwd = None;
    let refusal = plane
        .adapter
        .prepare_container(&request)
        .await
        .expect_err("a logical node has nothing to place");
    assert_eq!(
        refusal,
        RuntimeError::WorkspaceMismatch {
            rule: "a logical_only node has no native container to prepare"
        }
    );
    assert!(plane.daemon.mutations().is_empty());
}

/// A container that landed in a project other than the bound parent is refused.
///
/// This is the rule the request validator cannot enforce: the parent binding is
/// present and correct, and Paseo still put the workspace somewhere else. The
/// create's own answer omits `projectId`, so only the readback can catch it —
/// accepting it would place a node's work in a project nobody is watching.
#[tokio::test]
async fn a_container_created_outside_the_bound_parent_is_refused() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        // The readback: our label, another project.
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_NODE_OTHER_PROJECT));
    let plane = Plane::fresh(recorded);

    let refusal = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect_err("a container in another project is not this node's place");
    assert!(
        matches!(refusal, RuntimeError::CorrelationFailed)
            || matches!(refusal, RuntimeError::WorkspaceMismatch { .. }),
        "{refusal:?}"
    );
    assert!(
        plane.adapter.container_binding(node(NODE_A)).is_none(),
        "a refused placement leaves no binding behind"
    );
}

#[tokio::test]
async fn ticket_materialization_creates_the_absent_checkout_before_workspace_registration() {
    let repository = temporary_repository();
    let branch = "feat/ASMA-9001-ticket-materialization";
    let (runtime_config, worktree_root, worktree) = managed_worktree(&repository, branch);
    let readback = workspace_readback_at(WORKSPACE_LIST_NODE, &worktree_root, branch);
    let recorded = Arc::new(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", readback),
    );
    let adapter = PaseoAdapter::new(
        runtime_config,
        Box::new(Arc::clone(&recorded)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a fresh adapter");
    let request = ContainerRequest {
        scope: Some(ExecutionScope::for_task(
            epic_scope(),
            TaskScope {
                task_id: task(),
                external_issue_key: external("ASMA-9001"),
                short_code: Some(external("ASMA-9001")),
                worktree: worktree_root.clone(),
            },
        )),
        cwd: Some(worktree_root),
        task_id: Some(task()),
        ..child_request(node(NODE_A), Some(bound_root(node(NODE_B))))
    };

    assert!(!worktree.exists(), "the declared checkout starts absent");
    let outcome = adapter
        .prepare_container(&request)
        .await
        .expect("ticket materialization prepares and registers the checkout");

    assert!(outcome.created);
    assert!(worktree.join(".git").is_file());
    let observed = std::process::Command::new("git")
        .args([
            "-C",
            worktree.to_str().expect("the worktree path is UTF-8"),
            "branch",
            "--show-current",
        ])
        .output()
        .expect("the prepared checkout is readable");
    assert!(observed.status.success());
    assert_eq!(String::from_utf8_lossy(&observed.stdout).trim(), branch);
    assert_eq!(recorded.count("workspace create"), 1);
}

/// A topology-created TSW consumes the complete daemon-rendered name verbatim.
///
/// The runtime adapter owns placement and correlation, not naming policy. The
/// regression this pins is either an adapter-local formatter overriding the
/// pinned topology template or an internal node id leaking into a live title.
#[tokio::test]
async fn a_task_scoped_child_uses_the_caller_rendered_title_without_a_node_id() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);
    let node_id = node(NODE_A);

    // Exactly what topology admission sends: the finished external name plus
    // the durable identities used only for correlation.
    let request = ContainerRequest {
        display_name: name("TSW • ASMA-7755 • KON-11"),
        task_id: Some(task()),
        ..child_request(node_id, Some(bound_root(node(NODE_B))))
    };
    let outcome = plane
        .adapter
        .prepare_container(&request)
        .await
        .expect("the child container is prepared");

    let titles = plane.daemon.titles("workspace create");
    assert_eq!(titles.len(), 1, "one container, one title: {titles:?}");
    assert_eq!(titles[0], request.display_name.as_str());
    assert!(
        !titles[0].contains(&node_id.to_string()),
        "machine identity stays in Kontor's binding: {}",
        titles[0]
    );

    // The internal correlation remains available without leaking into display.
    assert_eq!(
        outcome.snapshot.correlation.label.topology_node_id(),
        node_id,
        "the binding still names the topology node"
    );
    assert_eq!(outcome.snapshot.topology_node_id(), node_id);
}

/// A child that names no task keeps the name its caller derived.
///
/// The project and epic roots are structural, not ticket-scoped: there is no
/// task scope to render them from, and rendering them from one would put a
/// ticket's name on a container that outlives it.
#[tokio::test]
async fn a_child_that_names_no_task_keeps_the_structural_name() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let plane = Plane::fresh(recorded);

    plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect("the child container is prepared");

    let titles = plane.daemon.titles("workspace create");
    assert!(
        titles[0].starts_with("TSW · ASMA-7755 · KON-11"),
        "the caller's own name is used verbatim: {}",
        titles[0]
    );
}

/// A task absent from the fleet compatibility map is placed from the durable
/// execution scope while retaining the caller-rendered title.
///
/// Static task scopes preserve old display spellings; they are not an admission
/// allowlist. Treating them as one strands every task created after the daemon
/// was configured, even though Kontor already supplied the exact Jira key,
/// short code and canonical worktree in the request.
#[tokio::test]
async fn a_dynamic_task_uses_its_durable_scope_without_a_static_task_entry() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    // A plane serving several tickets, none of them the one asked for.
    let mut scoped = config();
    scoped.scope.as_mut().expect("legacy scope").task_scopes = [(
        TaskId::parse("01890000-0000-7000-8000-0000000000c9").expect("a canonical TaskId"),
        PaseoTaskScope {
            plan_item_key: external("KON-MVP-12"),
            jira_issue_key: external("ASMA-7756"),
            ticket_short_code: external("KON-12"),
            canonical_worktree_cwd: root(),
            permission_overrides: Vec::new(),
        },
    )]
    .into_iter()
    .collect();
    let daemon = std::sync::Arc::new(recorded);
    let adapter = PaseoAdapter::new(
        scoped,
        Box::new(std::sync::Arc::clone(&daemon)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .expect("a consistent checkpoint restores");

    let node_id = node(NODE_A);
    let display_name = name("TSW • ASMA-7755 • KON-11");
    let outcome = adapter
        .prepare_container(&ContainerRequest {
            display_name: display_name.clone(),
            task_id: Some(task()),
            ..child_request(node_id, Some(bound_root(node(NODE_B))))
        })
        .await
        .expect("durable task scope is sufficient for native placement");

    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );
    assert_eq!(
        daemon.titles("workspace create"),
        [display_name.as_str()],
        "the durable request scope places the caller-named workspace"
    );
}

/// A plane with no route to the daemon's MCP facade cannot rename a native
/// child container, and says so rather than failing vaguely.
///
/// The protocol carries `project.rename.request` for the epic root, but no
/// workspace rename verb: a child container travels over the daemon's MCP
/// facade. A facade-less plane therefore answers `unsupported_capability` for a
/// child binding — after reading the container back, because the plan is the
/// same one an apply would use — and leaves it alone.
#[tokio::test]
async fn a_plane_with_no_facade_route_refuses_to_retitle_and_reaches_nothing() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc(
            "fetch_workspaces_request",
            v(WORKSPACE_LIST_NODE_STALE_TITLE),
        );
    let plane = Plane::fresh(recorded);

    for refused in [
        plane
            .adapter
            .retitle_container(&retitle(node(NODE_A)))
            .await,
        plane
            .adapter
            .preview_retitle_container(&retitle(node(NODE_A)))
            .await,
    ] {
        assert!(
            matches!(
                refused,
                Err(RuntimeError::UnsupportedCapability {
                    capability: RuntimeCapability::RetitleContainer
                })
            ),
            "the refusal must name the capability rather than fail vaguely: {refused:?}"
        );
    }
    assert!(
        plane.daemon.mutations().is_empty(),
        "an unsupported operation must reach nothing: {:?}",
        plane.daemon.mutations()
    );
    assert!(
        plane.daemon.titles("workspace create").is_empty(),
        "and it must certainly not create a replacement container"
    );
}

/// An ESW binding names a native Paseo project, not a workspace/session. A
/// build without the correlated project rename (before 0.4.0) must report the
/// missing capability, and must not fall back to the workspace-facade route
/// that exists for child containers.
#[tokio::test]
async fn a_native_project_retitle_refuses_without_treating_the_project_as_a_workspace() {
    let mut pre_rename = v(SERVER_INFO);
    pre_rename["version"] = serde_json::json!("0.3.9");
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&pre_rename);
    let facade = std::sync::Arc::new(RecordedMcp::new());
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));
    let request = RetitleContainerRequest {
        projection: ContainerProjection::NativeRoot,
        bound_native_id: external(PROJECT_ID),
        bound_project_native_id: None,
        desired_title: name("ESW • ASMA-7744 • OP"),
        ..retitle(node(NODE_B))
    };

    for refused in [
        plane.adapter.preview_retitle_container(&request).await,
        plane.adapter.retitle_container(&request).await,
    ] {
        assert!(matches!(
            refused,
            Err(RuntimeError::UnsupportedCapability {
                capability: RuntimeCapability::RetitleContainer
            })
        ));
    }
    assert!(
        facade.calls().is_empty(),
        "no workspace rename was attempted"
    );
    assert!(plane.daemon.mutations().is_empty());
}

/// Paseo 0.4.0 implements the supported project-rename envelope but omits the
/// optional `projectRename` server-info flag. Kontor recognizes the release
/// that introduced the envelope and repairs the ESW project in place. The
/// project id and root path are read back unchanged; no workspace facade call
/// or replacement project is involved.
#[tokio::test]
async fn a_native_project_retitle_uses_project_rename_and_preserves_identity() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO_NEWER_VERSION))
        .then_answering_rpc("project.list.request", v(PROJECT_LIST_RENAMED))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc(
            "project.rename.request",
            serde_json::json!({
                "requestId": "fixture",
                "projectId": PROJECT_ID,
                "accepted": true,
                "customName": "Epic · ASMA-7744 · Kontor MVP",
                "error": null
            }),
        );
    let plane = Plane::fresh(recorded);
    let request = RetitleContainerRequest {
        projection: ContainerProjection::NativeRoot,
        bound_native_id: external(PROJECT_ID),
        bound_project_native_id: None,
        desired_title: name("Epic · ASMA-7744 · Kontor MVP"),
        ..retitle(node(NODE_B))
    };

    let preview = plane
        .adapter
        .preview_retitle_container(&request)
        .await
        .expect("the advertised operation can be previewed");
    assert!(preview.changed);
    assert_eq!(preview.observed_title, "kontor mvp (old name)");

    // Preview consumed the queued stale read. Put it back for apply's plan;
    // the standing answer remains the post-rename readback.
    plane
        .daemon
        .queue_answer_rpc("project.list.request", v(PROJECT_LIST_RENAMED));
    let outcome = plane
        .adapter
        .retitle_container(&request)
        .await
        .expect("the project is renamed through the supported envelope");
    assert!(outcome.changed);
    assert_eq!(outcome.observed_title, "Epic · ASMA-7744 · Kontor MVP");
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        PROJECT_ID
    );
    assert_eq!(
        outcome
            .snapshot
            .binding
            .root
            .as_ref()
            .map(WorkspaceRoot::as_str),
        Some(CWD)
    );
    assert_eq!(plane.daemon.count("rpc project.rename.request"), 1);
    assert_eq!(plane.daemon.count("rpc project.add.request"), 0);
}

/// The capability is declared from what the plane can actually reach, so a
/// caller can tell before asking: a supported daemon with `workspace.manage`
/// carries the correlated project rename, a read-only one does not, and a
/// pre-0.4.0 build has no operation to declare.
#[tokio::test]
async fn the_retitle_capability_follows_the_permission_and_the_rename_floor() {
    let supported = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO));
    assert!(
        Plane::fresh(supported)
            .adapter
            .discover_capabilities()
            .await
            .expect("the plane answers its capabilities")
            .supports(RuntimeCapability::RetitleContainer),
        "a supported plane carries the native project rename without a facade"
    );

    let mut read_only = v(SERVER_INFO);
    read_only["permissions"] = serde_json::json!(["workspace.read"]);
    let restricted = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&read_only);
    assert!(
        !Plane::fresh(restricted)
            .adapter
            .discover_capabilities()
            .await
            .expect("a read-only plane still answers")
            .supports(RuntimeCapability::RetitleContainer),
        "without workspace.manage the rename is not authorized"
    );

    let mut pre_rename = v(SERVER_INFO);
    pre_rename["version"] = serde_json::json!("0.3.9");
    let before_the_operation = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&pre_rename);
    assert!(
        !Plane::fresh(before_the_operation)
            .adapter
            .discover_capabilities()
            .await
            .expect("a pre-rename plane is still observable")
            .supports(RuntimeCapability::RetitleContainer),
        "a build before 0.4.0 has no rename envelope to reach"
    );
}

/// `project.rename.request` has been on the wire since 0.4.0, but neither
/// 0.8.0 nor a newer build advertises the optional `projectRename` server-info
/// flag. The supported floor grants the operation for every build the adapter
/// drives; a build below it is observed rather than driven, yet the rename
/// stays declared because it sets a title and reads it back, so no placement
/// decision can ride on it.
#[tokio::test]
async fn project_retitle_is_granted_by_the_floor_without_the_missing_feature_flag() {
    for identity in [SERVER_INFO, SERVER_INFO_NEWER_VERSION] {
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(identity));
        assert!(
            Plane::fresh(recorded)
                .adapter
                .discover_capabilities()
                .await
                .expect("the plane answers its capabilities")
                .supports(RuntimeCapability::RetitleContainer),
            "a supported build carries the rename the flag omits"
        );
    }

    let below = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO_OTHER_VERSION));
    let declared = Plane::fresh(below)
        .adapter
        .discover_capabilities()
        .await
        .expect("the below-floor plane is still observable");
    assert_eq!(
        declared.trust_grade,
        TrustGrade::C,
        "a build below the floor is observed, never driven"
    );
    assert!(
        declared.supports(RuntimeCapability::RetitleContainer),
        "the rename arrived before the floor and is declared at every grade"
    );
    assert!(
        !declared.supports(RuntimeCapability::Launch),
        "placement does not ride on a build below the floor"
    );
}

/// A retitle renames the bound workspace by id and reads the title back.
///
/// Everything else about the container is proved untouched by the readback: the
/// same native id, the same project, the same directory.
#[tokio::test]
async fn a_retitle_renames_the_bound_workspace_and_reads_the_title_back() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        // The plan sees the stale title; the readback sees the corrected one,
        // which is what a real daemon reports after the rename.
        .then_answering_rpc(
            "fetch_workspaces_request",
            v(WORKSPACE_LIST_NODE_STALE_TITLE),
        )
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let facade = std::sync::Arc::new(RecordedMcp::new().answering(
        "rename_workspace",
        serde_json::json!({ "content": [{ "type": "text", "text": "renamed" }] }),
    ));
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));
    plane
        .adapter
        .prepare_project("cmd-prepare-1", &project_name())
        .await
        .expect("the epic project is bound");

    let outcome = plane
        .adapter
        .retitle_container(&retitle(node(NODE_A)))
        .await
        .expect("the container is retitled");

    assert!(outcome.changed, "the stale title actually differed");
    assert_eq!(
        outcome.desired_title.as_str(),
        CANONICAL_NODE_TITLE,
        "the title is derived from the plane's own scope"
    );
    assert_eq!(
        outcome.observed_title, CANONICAL_NODE_TITLE,
        "and it is read back rather than echoed"
    );
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID,
        "the native id every binding resolves by is untouched"
    );
    assert_eq!(
        outcome.snapshot.correlation.label.topology_node_id(),
        node(NODE_A),
        "and the container still proves it belongs to this node"
    );

    // The one call, carrying the id and the title and nothing that could move it.
    let arguments = facade.arguments("rename_workspace");
    assert_eq!(arguments.len(), 1, "exactly one rename: {arguments:?}");
    assert_eq!(arguments[0]["workspaceId"], WORKSPACE_ID);
    assert_eq!(arguments[0]["title"], CANONICAL_NODE_TITLE);
    assert_eq!(
        arguments[0].as_object().map(serde_json::Map::len),
        Some(2),
        "a rename that carried a parent, a directory or a placement would be a \
         re-placement: {arguments:?}"
    );
    assert!(
        plane.daemon.titles("workspace create").is_empty(),
        "a rename must never create a replacement container"
    );
    assert!(
        !plane
            .daemon
            .mutations()
            .iter()
            .any(|made| made.contains("archive")),
        "and must never archive the one it is repairing: {:?}",
        plane.daemon.mutations()
    );
}

/// A container already carrying the right title is the goal, not an error — and
/// nothing is renamed to achieve it.
#[tokio::test]
async fn a_retitle_of_an_already_correct_container_changes_nothing() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let facade = std::sync::Arc::new(RecordedMcp::new());
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));
    plane
        .adapter
        .prepare_project("cmd-prepare-1", &project_name())
        .await
        .expect("the epic project is bound");

    let outcome = plane
        .adapter
        .retitle_container(&retitle(node(NODE_A)))
        .await
        .expect("an already-correct container is answered");

    assert!(!outcome.changed, "there was nothing to change");
    assert_eq!(outcome.observed_title, CANONICAL_NODE_TITLE);
    assert!(
        facade.calls().is_empty(),
        "a replay must not rename anything: {:?}",
        facade.calls()
    );
}

/// A daemon restart clears the adapter's prepared-project cache, but it does not
/// invalidate a container binding. The durable ancestor project carried on the
/// request is sufficient to locate the exact workspace again.
#[tokio::test]
async fn a_retitle_reads_the_persisted_parent_project_after_restart() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let facade = std::sync::Arc::new(RecordedMcp::new());
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));

    // Deliberately do not prepare the project. This is the state immediately
    // after Kontor restarts with the binding still present in its store.
    let preview = plane
        .adapter
        .preview_retitle_container(&retitle(node(NODE_A)))
        .await
        .expect("the persisted project ancestry survives an adapter restart");

    assert!(
        !preview.changed,
        "the existing workspace is already canonical"
    );
    assert_eq!(
        preview.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID,
        "the exact persisted workspace identity is read back"
    );
    assert!(
        facade.calls().is_empty(),
        "a read-only preview cannot rename the workspace"
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "the restart-safe lookup cannot recreate or archive topology"
    );
}

/// A preview answers what an apply would do and renames nothing.
#[tokio::test]
async fn a_preview_reports_the_correction_without_making_it() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc(
            "fetch_workspaces_request",
            v(WORKSPACE_LIST_NODE_STALE_TITLE),
        );
    let facade = std::sync::Arc::new(RecordedMcp::new());
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));
    plane
        .adapter
        .prepare_project("cmd-prepare-1", &project_name())
        .await
        .expect("the epic project is bound");

    let preview = plane
        .adapter
        .preview_retitle_container(&retitle(node(NODE_A)))
        .await
        .expect("the preview is answered");

    assert!(preview.changed, "the container is not correct yet");
    assert_eq!(preview.desired_title.as_str(), CANONICAL_NODE_TITLE);
    assert!(
        preview
            .observed_title
            .starts_with("Ticket Session Workspace ·"),
        "a preview reports what the container carries now: {}",
        preview.observed_title
    );
    assert!(
        facade.calls().is_empty(),
        "a preview must reach nothing that writes: {:?}",
        facade.calls()
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "and nothing that writes on the other surfaces either: {:?}",
        plane.daemon.mutations()
    );
}

/// The container is found by its durable native id, never by title or directory.
#[tokio::test]
async fn a_retitle_refuses_a_native_id_the_bound_project_does_not_hold() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        // The project holds a workspace whose title and directory are exactly the
        // ones being looked for, under a different id.
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_OTHER_NODE));
    let facade = std::sync::Arc::new(RecordedMcp::new());
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));
    plane
        .adapter
        .prepare_project("cmd-prepare-1", &project_name())
        .await
        .expect("the epic project is bound");

    let refused = plane
        .adapter
        .retitle_container(&RetitleContainerRequest {
            bound_native_id: external("wks_not_here"),
            ..retitle(node(NODE_A))
        })
        .await;

    assert!(
        matches!(refused, Err(RuntimeError::StaleBinding { .. })),
        "a native id the project does not hold must be refused: {refused:?}"
    );
    assert!(
        facade.calls().is_empty(),
        "and nothing may be renamed on the way to finding that out: {:?}",
        facade.calls()
    );
}

/// A generation ahead of this plane's cannot describe anything it bound.
#[tokio::test]
async fn a_retitle_refuses_a_generation_this_plane_has_not_reached() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let facade = std::sync::Arc::new(RecordedMcp::new());
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));

    let refused = plane
        .adapter
        .retitle_container(&RetitleContainerRequest {
            generation: 9,
            ..retitle(node(NODE_A))
        })
        .await;

    assert!(
        matches!(refused, Err(RuntimeError::StaleBinding { .. })),
        "a generation this plane has never reached must be refused: {refused:?}"
    );
    assert!(facade.calls().is_empty());
}

/// A facade that accepted the rename and did not perform it is not a success.
#[tokio::test]
async fn a_rename_the_daemon_did_not_perform_is_never_reported_as_done() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        // Still stale on the readback: the daemon answered the call and changed
        // nothing.
        .answering_rpc(
            "fetch_workspaces_request",
            v(WORKSPACE_LIST_NODE_STALE_TITLE),
        );
    let facade = RecordedMcp::new().answering(
        "rename_workspace",
        serde_json::json!({ "content": [{ "type": "text", "text": "renamed" }] }),
    );
    let plane = Plane::with_facade(recorded, facade);
    plane
        .adapter
        .prepare_project("cmd-prepare-1", &project_name())
        .await
        .expect("the epic project is bound");

    let refused = plane
        .adapter
        .retitle_container(&retitle(node(NODE_A)))
        .await;

    assert!(
        matches!(refused, Err(RuntimeError::WorkspaceMismatch { .. })),
        "a title that did not change must not be reported as changed: {refused:?}"
    );
}

/// One renderer: the title a retitle derives is the title the bind path gives a
/// container it creates.
#[tokio::test]
async fn the_retitle_and_the_bind_path_agree_on_what_a_container_is_called() {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE));
    let facade = std::sync::Arc::new(RecordedMcp::new());
    let plane = Plane::with_facade(recorded, std::sync::Arc::clone(&facade));
    plane
        .adapter
        .prepare_project("cmd-prepare-1", &project_name())
        .await
        .expect("the epic project is bound");

    plane
        .adapter
        .prepare_container(&ContainerRequest {
            task_id: Some(task()),
            ..child_request(node(NODE_A), Some(bound_root(node(NODE_B))))
        })
        .await
        .expect("the child container is prepared");
    let created = plane.daemon.titles("workspace create");
    assert_eq!(created.len(), 1, "one container was created: {created:?}");

    let preview = plane
        .adapter
        .preview_retitle_container(&retitle(node(NODE_A)))
        .await
        .expect("the preview is answered");
    assert_eq!(
        preview.desired_title.as_str(),
        created[0],
        "a repair must not rename a container the bind path named correctly"
    );
    assert!(!preview.changed, "so there is nothing to repair");
}

// ---------------------------------------------------------------------------
// ASMA-8234 position 3a — the shared bound-container proof
// ---------------------------------------------------------------------------
//
// Every test below addresses a container by the id Kontor persisted, on a plane
// whose own ledger is empty. That is the restart path, and it is the whole
// point of the correction: the answer has to come from a readback, because the
// adapter has nothing cached to answer from.

/// One workspace directory listing with an exact native shape planted on it.
fn workspace_list_of_kind(kind: &str) -> serde_json::Value {
    let mut listing = v(WORKSPACE_LIST_NODE);
    listing["entries"][0]["workspaceKind"] = serde_json::json!(kind);
    listing
}

/// A request that addresses a container Kontor already holds a binding for.
fn bound_child_request(
    node_id: TopologyNodeId,
    bound: &str,
    scope: ExecutionScope,
) -> ContainerRequest {
    ContainerRequest {
        bound_native_id: Some(external(bound)),
        scope: Some(scope),
        ..child_request(node_id, Some(bound_root(node(NODE_B))))
    }
}

/// A plane that has never prepared anything: the restart state.
fn restarted_plane(listing: serde_json::Value) -> Plane {
    Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", listing),
    )
}

/// Item 2: a bound ticket container is re-proved by exact id after a restart.
#[tokio::test]
async fn a_bound_tsw_container_is_reconciled_by_exact_id_after_a_restart() {
    let plane = restarted_plane(workspace_list_of_kind("worktree"));
    let node_id = node(NODE_A);

    let outcome = plane
        .adapter
        .prepare_container(&bound_child_request(
            node_id,
            WORKSPACE_ID,
            execution_scope(),
        ))
        .await
        .expect("the exact bound ticket container is re-proved");

    assert!(
        !outcome.created,
        "reconciling an existing container creates nothing"
    );
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );
    assert_eq!(outcome.snapshot.topology_node_id(), node_id);
    assert_eq!(
        outcome.snapshot.root().map(WorkspaceRoot::as_str),
        Some(CWD),
        "the exact canonical root is preserved"
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "a reconcile mutates nothing: {:?}",
        plane.daemon.mutations()
    );
}

/// Item 1: the same, for an epic-level container, whose shape is deliberately
/// *not* a worktree.
#[tokio::test]
async fn a_bound_ecp_container_is_reconciled_by_exact_id_after_a_restart() {
    for kind in ["directory", "local_checkout"] {
        let plane = restarted_plane(workspace_list_of_kind(kind));
        let node_id = node(NODE_A);

        let outcome = plane
            .adapter
            .prepare_container(&bound_child_request(
                node_id,
                WORKSPACE_ID,
                epic_execution_scope(),
            ))
            .await
            .unwrap_or_else(|error| panic!("an epic container may be a {kind}: {error:?}"));

        assert!(!outcome.created);
        assert_eq!(
            outcome.snapshot.binding.identity.native_id.as_str(),
            WORKSPACE_ID
        );
        assert_eq!(
            outcome.snapshot.root().map(WorkspaceRoot::as_str),
            Some(CWD)
        );
        assert!(plane.daemon.mutations().is_empty());
    }
}

/// Taskless containers may host an ECP or an isolated consultation. Shapes
/// outside either supported use remain refused.
#[tokio::test]
async fn a_bound_epic_container_refuses_unaudited_shapes() {
    for kind in ["checkout", "something_else"] {
        let plane = restarted_plane(workspace_list_of_kind(kind));

        let error = plane
            .adapter
            .prepare_container(&bound_child_request(
                node(NODE_A),
                WORKSPACE_ID,
                epic_execution_scope(),
            ))
            .await
            .expect_err(kind);

        assert!(
            matches!(error, RuntimeError::StaleBinding { .. }),
            "an epic container that is a {kind} is stale: {error:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "a refused shape mutates nothing: {:?}",
            plane.daemon.mutations()
        );
    }
}

/// Item 3, semantic shape: a ticket container refuses every non-worktree shape.
#[tokio::test]
async fn a_bound_tsw_container_refuses_every_non_worktree_shape() {
    for kind in ["directory", "local_checkout", "checkout", "something_else"] {
        let plane = restarted_plane(workspace_list_of_kind(kind));

        let error = plane
            .adapter
            .prepare_container(&bound_child_request(
                node(NODE_A),
                WORKSPACE_ID,
                execution_scope(),
            ))
            .await
            .expect_err(kind);

        assert!(
            matches!(error, RuntimeError::StaleBinding { .. }),
            "a ticket container that is a {kind} is stale: {error:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "a refused shape mutates nothing: {:?}",
            plane.daemon.mutations()
        );
    }
}

/// Item 4: an exact bound id the runtime does not hold is stale, and is never
/// a licence to make a replacement beside the one that went missing.
#[tokio::test]
async fn a_missing_exact_bound_id_is_stale_and_creates_nothing() {
    let plane = restarted_plane(v(WORKSPACE_LIST_EMPTY));

    let error = plane
        .adapter
        .prepare_container(&bound_child_request(
            node(NODE_A),
            "wks_gone",
            execution_scope(),
        ))
        .await
        .expect_err("a bound id the runtime cannot show is stale");

    assert!(
        matches!(error, RuntimeError::StaleBinding { .. }),
        "an absent bound container is stale, never a create: {error:?}"
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "no create, no search, no replacement: {:?}",
        plane.daemon.mutations()
    );
}

/// Item 3: the bound container must be inside the exact parent this node is
/// placed under.
#[tokio::test]
async fn a_bound_container_outside_its_exact_parent_is_stale() {
    let plane = restarted_plane(v(WORKSPACE_NODE_OTHER_PROJECT));

    let error = plane
        .adapter
        .prepare_container(&bound_child_request(
            node(NODE_A),
            WORKSPACE_ID,
            execution_scope(),
        ))
        .await
        .expect_err("a container under another parent is not this node's");

    assert!(
        matches!(error, RuntimeError::StaleBinding { .. }),
        "{error:?}"
    );
    assert!(plane.daemon.mutations().is_empty());
}

/// Item 3: the canonical directory is proved from the readback, not copied
/// from the request.
///
/// This is the case the correction exists for. Before it, the snapshot carried
/// `request.cwd` regardless of where the container had actually been re-rooted,
/// so every later placement check agreed with a directory nobody had verified.
#[tokio::test]
async fn a_bound_container_re_rooted_since_binding_is_stale() {
    let plane = restarted_plane(v(WORKSPACE_OTHER_CWD));

    let error = plane
        .adapter
        .prepare_container(&bound_child_request(
            node(NODE_A),
            WORKSPACE_ID,
            execution_scope(),
        ))
        .await
        .expect_err("a re-rooted container no longer works where the node declares");

    assert!(
        matches!(error, RuntimeError::StaleBinding { .. }),
        "{error:?}"
    );
    assert!(plane.daemon.mutations().is_empty());
}

/// Item 6: a title that has drifted is not an identity change.
///
/// The container is addressed by id. An operator who renamed it did not move
/// it, and the reconcile must still return the same native bound to the same
/// node — the opposite of the parent, path and shape checks above.
#[tokio::test]
async fn a_bound_container_whose_title_drifted_is_still_the_same_container() {
    let plane = restarted_plane(v(WORKSPACE_LIST_NODE_STALE_TITLE));

    let outcome = plane
        .adapter
        .prepare_container(&bound_child_request(
            node(NODE_A),
            WORKSPACE_ID,
            execution_scope(),
        ))
        .await
        .expect("a renamed container is still the bound container");

    assert!(!outcome.created);
    assert_eq!(
        outcome.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID,
        "identity survives a title change"
    );
    assert!(plane.daemon.mutations().is_empty());
}

/// Item 3: host, runtime kind and generation are proved on the exact-id
/// readback surface, which is where a full persisted identity is presented.
#[tokio::test]
async fn an_exact_id_inspection_refuses_a_foreign_host_kind_or_generation() {
    let base = bound_container_binding();
    let foreign_kind = NativeRuntimeIdentity {
        runtime_kind: RuntimeKindKey::parse("other.runtime").expect("a runtime kind"),
        ..base.identity.clone()
    };
    let foreign_host = NativeRuntimeIdentity {
        host: name("another-host"),
        ..base.identity.clone()
    };
    let stale_generation = NativeRuntimeIdentity {
        generation: base.identity.generation + 1,
        ..base.identity.clone()
    };

    for (identity, what) in [
        (foreign_kind, "runtime kind"),
        (foreign_host, "runtime host"),
        (stale_generation, "generation"),
    ] {
        let plane = restarted_plane(workspace_list_of_kind("worktree"));
        let request = ContainerInspectRequest {
            binding: ContainerBinding {
                identity,
                ..base.clone()
            },
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-08-16T09:05:00Z"),
        };

        let error = plane
            .adapter
            .inspect_container(&request)
            .await
            .expect_err(what);

        assert!(
            matches!(error, RuntimeError::StaleBinding { .. }),
            "a foreign {what} is stale: {error:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "a refused inspection mutates nothing"
        );
    }
}

/// Item 5: inspection is read-only whether it succeeds or refuses.
#[tokio::test]
async fn an_exact_id_inspection_writes_nothing_either_way() {
    for listing in [workspace_list_of_kind("worktree"), v(WORKSPACE_LIST_EMPTY)] {
        let plane = restarted_plane(listing);
        let request = ContainerInspectRequest {
            binding: bound_container_binding(),
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-08-16T09:05:00Z"),
        };

        let _ = plane.adapter.inspect_container(&request).await;

        assert!(
            plane.daemon.mutations().is_empty(),
            "inspection is read-only: {:?}",
            plane.daemon.mutations()
        );
    }
}

/// The exact persisted binding the inspection surface addresses.
fn bound_container_binding() -> ContainerBinding {
    ContainerBinding {
        id: ContainerBindingId::generate(),
        topology_node_id: node(NODE_A),
        projection: ContainerProjection::NativeChild,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("a runtime kind"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(WORKSPACE_ID),
        },
        root: Some(WorkspaceRoot::parse(CWD).expect("an absolute path")),
        bound_at: at("2026-08-16T09:00:00Z"),
    }
}

/// The case the cache short-circuit got wrong, and the reason it was removed.
///
/// The adapter has prepared this node once, so its ledger holds a perfectly
/// good snapshot. Then the container moves. A preparation answered from that
/// ledger reports the container as present and correctly rooted — it reaches no
/// wire, so it cannot know otherwise — and every placement check downstream
/// agrees with it. That is the mismatch five call sites reported and could not
/// explain.
///
/// Proving it needs a *warm* plane: every other test here starts cold, which is
/// precisely why a restored bypass survived them all.
#[tokio::test]
async fn a_warm_ledger_never_answers_for_a_container_that_moved() {
    let plane = Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            // First: the container is where it should be, and the ledger warms.
            .then_answering_rpc(
                "fetch_workspaces_request",
                workspace_list_of_kind("worktree"),
            )
            // Then: it has been re-rooted somewhere else.
            .answering_rpc("fetch_workspaces_request", v(WORKSPACE_OTHER_CWD)),
    );
    let node_id = node(NODE_A);

    let first = plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect("the container is prepared and the ledger warms");
    assert_eq!(
        first.snapshot.binding.identity.native_id.as_str(),
        WORKSPACE_ID
    );

    // The same node, now addressed by the id Kontor persisted. A cached answer
    // would return the warm snapshot and call it proof.
    let error = plane
        .adapter
        .prepare_container(&bound_child_request(
            node_id,
            WORKSPACE_ID,
            execution_scope(),
        ))
        .await
        .expect_err("a moved container must not be answered from memory");

    assert!(
        matches!(error, RuntimeError::StaleBinding { .. }),
        "the readback, not the ledger, decides: {error:?}"
    );
}

/// The same shape, for a container that is gone rather than moved.
#[tokio::test]
async fn a_warm_ledger_never_answers_for_a_container_that_vanished() {
    let plane = Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .then_answering_rpc(
                "fetch_workspaces_request",
                workspace_list_of_kind("worktree"),
            )
            .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY)),
    );
    let node_id = node(NODE_A);

    plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect("the ledger warms");

    let error = plane
        .adapter
        .prepare_container(&bound_child_request(
            node_id,
            WORKSPACE_ID,
            execution_scope(),
        ))
        .await
        .expect_err("a vanished container is never reported as present");

    assert!(
        matches!(error, RuntimeError::StaleBinding { .. }),
        "{error:?}"
    );
}

/// Item 3, lockstep with the fake: an unbound request is never answered by
/// reconciling whatever this process last put in its own map.
///
/// Kontor holds no binding for this node. Adoption by local memory would bind
/// it to a container this adapter merely happens to remember — authority by
/// coincidence rather than by the realm's own record.
#[tokio::test]
async fn an_unbound_request_is_never_adopted_from_the_adapters_own_memory() {
    let plane = Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            // Warm the ledger, then report the canonical path empty, then
            // answer the post-create readback.
            .then_answering_rpc(
                "fetch_workspaces_request",
                workspace_list_of_kind("worktree"),
            )
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc(
                "fetch_workspaces_request",
                workspace_list_of_kind("worktree"),
            ),
    );
    let node_id = node(NODE_A);

    plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect("the ledger warms");

    // No `bound_native_id`: Kontor is not claiming a binding here. The census
    // now finds nothing, so this must create rather than silently reconcile the
    // remembered id.
    let outcome = plane
        .adapter
        .prepare_container(&child_request(node_id, Some(bound_root(node(NODE_B)))))
        .await
        .expect("an unbound request falls through to placement");

    assert!(
        outcome.created,
        "an empty census with no persisted binding is a creation, not a remembered adoption"
    );
}

/// Item 5: a refused inspection never enters the ledger.
///
/// Rehydration is the *reward* for a complete proof, and it is deliberately
/// the last thing the inspection does. An inspection that seeded the ledger on
/// its way to refusing would leave behind exactly the thing a later placement
/// trusts — a binding no readback ever confirmed.
#[tokio::test]
async fn a_refused_inspection_never_rehydrates_the_ledger() {
    let base = bound_container_binding();
    let node_id = base.topology_node_id;

    for (identity, what) in [
        (
            NativeRuntimeIdentity {
                host: name("another-host"),
                ..base.identity.clone()
            },
            "a foreign host",
        ),
        (
            NativeRuntimeIdentity {
                generation: base.identity.generation + 1,
                ..base.identity.clone()
            },
            "a stale generation",
        ),
        (
            NativeRuntimeIdentity {
                native_id: external("wks_gone"),
                ..base.identity.clone()
            },
            "a native the runtime cannot show",
        ),
    ] {
        let plane = restarted_plane(workspace_list_of_kind("worktree"));
        assert!(
            plane.adapter.container_binding(node_id).is_none(),
            "the ledger starts empty"
        );

        let error = plane
            .adapter
            .inspect_container(&ContainerInspectRequest {
                binding: ContainerBinding {
                    identity,
                    ..base.clone()
                },
                native_parent: Some(bound_root(node(NODE_B)).identity),
                scope: Some(execution_scope()),
                epic_container: false,
                requested_at: at("2026-08-16T09:05:00Z"),
            })
            .await
            .expect_err(what);

        assert!(
            matches!(
                error,
                RuntimeError::StaleBinding { .. }
                    | RuntimeError::WorkspaceMismatch { .. }
                    | RuntimeError::CorrelationFailed
            ),
            "{what} is refused: {error:?}"
        );
        assert!(
            plane.adapter.container_binding(node_id).is_none(),
            "{what} must leave the ledger empty"
        );
        assert!(plane.daemon.mutations().is_empty());
    }
}

/// And a complete inspection *does* rehydrate, which is what makes the refusal
/// above meaningful rather than merely true of a method that never writes.
#[tokio::test]
async fn a_complete_inspection_rehydrates_the_ledger_from_its_proof() {
    let plane = restarted_plane(workspace_list_of_kind("worktree"));
    let binding = bound_container_binding();
    let node_id = binding.topology_node_id;
    assert!(plane.adapter.container_binding(node_id).is_none());

    plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: binding.clone(),
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect("the exact container is proved");

    let rehydrated = plane
        .adapter
        .container_binding(node_id)
        .expect("a proved inspection rehydrates");
    assert_eq!(rehydrated.binding.identity, binding.identity);
    assert!(plane.daemon.mutations().is_empty(), "still read-only");
}

/// A durable desk's workspace belongs to no epic. Inspecting it proves the
/// container exactly as for an epic's child, but must not file its project in
/// the epic-keyed project ledger, or the desk would answer for that epic's
/// later launches (ASMA-8450).
#[tokio::test]
async fn a_desk_workspace_inspection_rehydrates_its_container_and_no_epic_project() {
    let plane = restarted_plane(workspace_list_of_kind("worktree"));
    let binding = bound_container_binding();
    plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: binding.clone(),
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: None,
            epic_container: false,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect("the exact desk workspace is proved");
    assert_eq!(
        plane
            .adapter
            .container_binding(binding.topology_node_id)
            .expect("a proved inspection rehydrates")
            .binding
            .identity,
        binding.identity
    );
    assert!(
        plane.adapter.project_binding().is_none(),
        "a desk's project is nobody's epic project"
    );
    assert!(plane.daemon.mutations().is_empty(), "still read-only");

    // The same proof under an epic scope does file the epic's project, which
    // is what makes the absence above a property of the desk.
    let epic = restarted_plane(workspace_list_of_kind("worktree"));
    epic.adapter
        .inspect_container(&ContainerInspectRequest {
            binding,
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect("the exact epic child is proved");
    assert!(epic.adapter.project_binding().is_some());
}

/// A desk request never claims to be an epic's container. One that did would
/// be refused by its shape alone, before Paseo is asked anything, so the
/// refusal leaves no native project or ledger entry behind (ASMA-8450).
#[tokio::test]
async fn an_epic_claim_without_its_epic_is_refused_before_any_paseo_call() {
    let plane = restarted_plane(workspace_list_of_kind("worktree"));
    let calls_before = plane.daemon.calls();
    let prepared = plane
        .adapter
        .prepare_container(&ContainerRequest {
            container_binding_id: ContainerBindingId::generate(),
            topology_node_id: node(NODE_B),
            topology: topology(),
            scope: None,
            capabilities: vec![NodeProjectionCapability::NativeRoot],
            display_name: name("DESK · ADAM"),
            parent: None,
            cwd: Some(WorkspaceRoot::parse(CWD).expect("an absolute path")),
            bound_native_id: None,
            epic_container: true,
            task_id: None,
            team_run_id: None,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect_err("an epic container without its epic");
    assert_eq!(
        prepared,
        RuntimeError::WorkspaceMismatch {
            rule: "an epic project container must name the epic it represents"
        }
    );
    let inspected = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: bound_root(node(NODE_B)),
            native_parent: None,
            scope: None,
            epic_container: true,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect_err("an epic inspection without its epic");
    assert_eq!(
        inspected,
        RuntimeError::WorkspaceMismatch {
            rule: "an epic container inspection must name the epic it represents"
        }
    );
    assert_eq!(
        plane.daemon.calls(),
        calls_before,
        "Paseo was asked nothing"
    );
    assert!(plane.adapter.container_binding(node(NODE_B)).is_none());
    assert!(plane.adapter.project_binding().is_none());
}

#[tokio::test]
async fn inspection_refuses_changed_child_cwd_before_rehydrating_either_ledger() {
    let plane = restarted_plane(v(WORKSPACE_OTHER_CWD));
    let binding = bound_container_binding();
    let error = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: binding.clone(),
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: Some(execution_scope()),
            epic_container: false,
            requested_at: at("2026-09-20T12:00:00Z"),
        })
        .await
        .expect_err("an exact native id does not prove its unchanged working directory");
    assert!(matches!(error, RuntimeError::StaleBinding { .. }));
    assert!(
        plane
            .adapter
            .container_binding(binding.topology_node_id)
            .is_none()
    );
    assert!(plane.adapter.project_binding().is_none());
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn inspection_refuses_changed_root_cwd_before_rehydrating_either_ledger() {
    let plane = restarted_plane(workspace_list_of_kind("worktree"));
    let mut binding = bound_root(node(NODE_B));
    binding.root = Some(WorkspaceRoot::parse("/wrong/persisted/root").expect("absolute root"));
    let error = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: binding.clone(),
            native_parent: None,
            scope: Some(epic_execution_scope()),
            epic_container: true,
            requested_at: at("2026-09-20T12:00:00Z"),
        })
        .await
        .expect_err("an exact project id does not prove its unchanged root");
    assert!(matches!(error, RuntimeError::StaleBinding { .. }));
    assert!(
        plane
            .adapter
            .container_binding(binding.topology_node_id)
            .is_none()
    );
    assert!(plane.adapter.project_binding().is_none());
    assert!(plane.daemon.mutations().is_empty());
}

#[tokio::test]
async fn inspection_refuses_inapplicable_workspace_shapes_before_rehydration() {
    for (scope, kind) in [
        (execution_scope(), "directory"),
        (execution_scope(), "local_checkout"),
        (execution_scope(), "checkout"),
        (epic_execution_scope(), "checkout"),
        (epic_execution_scope(), "something_else"),
    ] {
        let plane = restarted_plane(workspace_list_of_kind(kind));
        let binding = bound_container_binding();
        let error = plane
            .adapter
            .inspect_container(&ContainerInspectRequest {
                binding: binding.clone(),
                native_parent: Some(bound_root(node(NODE_B)).identity),
                scope: Some(scope),
                epic_container: false,
                requested_at: at("2026-09-20T12:00:00Z"),
            })
            .await
            .expect_err("the same path does not prove an applicable workspace shape");
        assert!(
            matches!(error, RuntimeError::StaleBinding { .. }),
            "{kind}: {error:?}"
        );
        assert!(
            plane
                .adapter
                .container_binding(binding.topology_node_id)
                .is_none()
        );
        assert!(plane.adapter.project_binding().is_none());
        assert!(plane.daemon.mutations().is_empty());
    }
}

#[tokio::test]
async fn an_epic_consultation_worktree_reconciles_and_inspects_after_restart() {
    let plane = restarted_plane(workspace_list_of_kind("worktree"));
    let request = bound_child_request(node(NODE_A), WORKSPACE_ID, epic_execution_scope());
    assert!(
        request
            .scope
            .as_ref()
            .is_some_and(|scope| scope.task.is_none()),
        "an epic review serves no ticket"
    );
    let prepared = plane
        .adapter
        .prepare_container(&request)
        .await
        .expect("an epic consultation retains its bound Git worktree after restart");
    let inspection = plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: prepared.snapshot.binding.clone(),
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: Some(epic_execution_scope()),
            epic_container: false,
            requested_at: at("2026-09-20T12:00:00Z"),
        })
        .await
        .expect("the same consultation worktree is freshly attested");
    assert!(!prepared.created);
    assert_eq!(inspection.binding.identity.native_id.as_str(), WORKSPACE_ID);
    assert_eq!(inspection.canonical_cwd, Some(root()));
    assert!(plane.daemon.mutations().is_empty());

    // Container reconciliation serves both consultations and leadership;
    // the hosted-seat operation still applies the stricter ECP shape rule.
    let refused = plane
        .adapter
        .launch_hosted_seat(&HostedSeatLaunchRequest {
            resolved_route: None,
            seat_binding_id: SeatBindingId::generate(),
            role_slot_id: slot("lsa"),
            display_name: name("LSA"),
            container: ContainerBindingSnapshot {
                binding: inspection.binding,
                capabilities: prepared.snapshot.capabilities,
                correlation: inspection.correlation,
            },
            cwd: root(),
            scope: HostedSeatScope::Epic(epic_execution_scope()),
            prompt: text("leadership requires its own local ECP"),
            role_prompt: None,
            credential: kontor_runtime::adapter::ScopedSeatCredential::new("test".to_owned()),
            fenced_predecessor_native_ids: Vec::new(),
            model_rung: model_rung(),
            fleet_provenance: None,
            autonomy: SeatAutonomy::standard(),
            context_policy: standard_context_policy(),
            requested_at: at("2026-09-20T12:01:00Z"),
        })
        .await
        .expect_err("a consultation worktree never becomes a leadership ECP");
    assert!(matches!(
        refused,
        RuntimeError::WorkspaceMismatch {
            rule: "a Core Team seat may be placed only in the epic's local ECP workspace"
        }
    ));
    assert!(plane.daemon.mutations().is_empty());
}

/// An intact ECP does not attest the claimant's own workspace or cwd. Both
/// preview and apply must re-read the claimant before any metadata mutation.
#[tokio::test]
async fn a_hosted_claim_refuses_a_moved_claimant_with_a_valid_ecp() {
    for field in ["workspaceId", "cwd"] {
        let mut claimant = v(AGENT);
        claimant["agent"]["title"] = serde_json::json!("hand-started LSA");
        claimant["agent"]["labels"] = serde_json::json!({});
        claimant["agent"][field] = serde_json::json!(if field == "workspaceId" {
            "wks_somewhere_else"
        } else {
            "/w/somewhere-else"
        });
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", v(WORKSPACE_ROOT_LOCAL))
            .answering_rpc("fetch_agent_request", claimant)
            .answering_rpc(
                "fetch_agents_request",
                serde_json::json!({
                    "requestId": "req-fixture", "entries": [],
                    "pageInfo": {"nextCursor": null, "prevCursor": null, "hasMore": false}
                }),
            );
        let plane = Plane::fresh(recorded);
        plane
            .adapter
            .prepare_project("cmd-claim-location-proof", &project_name())
            .await
            .expect("the valid epic project");
        let request = HostedSeatClaimRequest {
            resolved_route: None,
            seat_binding_id: SeatBindingId::generate(),
            role_slot_id: slot("lsa"),
            display_name: name("LSA"),
            container_native_id: external(WORKSPACE_ID),
            cwd: root(),
            scope: HostedSeatScope::Epic(epic_execution_scope()),
            claimant_native_id: external(AGENT_ID),
            expected_claimant_provider_session_id: None,
            expected_predecessor: None,
            requested_at: at("2026-09-20T16:00:00Z"),
        };
        let preview = plane
            .adapter
            .preview_hosted_seat_claim(&request)
            .await
            .expect_err("moved claimant must refuse preview even with a valid ECP");
        assert!(
            matches!(preview, RuntimeError::WorkspaceMismatch { .. }),
            "{preview:?}"
        );
        let apply = plane
            .adapter
            .claim_hosted_seat(&request)
            .await
            .expect_err("moved claimant must refuse apply even with a valid ECP");
        assert!(
            matches!(apply, RuntimeError::WorkspaceMismatch { .. }),
            "{apply:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "no metadata or native write"
        );
    }
}

// ---------------------------------------------------------------------------
// ASMA-8204: native root cleanup
// ---------------------------------------------------------------------------

/// A daemon whose epic root is empty: no workspaces left, no sessions left.
///
/// That is the only state a root may be removed from, so it is the fixture the
/// positive cases start in and the negative cases each break in exactly one way.
fn root_archive_daemon() -> RecordedPaseo {
    let recorded = daemon();
    recorded.forget_queued_rpc("fetch_workspaces_request");
    recorded.set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY));
    recorded.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    recorded
}

/// The epic root itself, addressed by the identity its binding froze.
fn archive_root() -> kontor_runtime::container::ArchiveContainerRequest {
    kontor_runtime::container::ArchiveContainerRequest {
        topology_node_id: node(NODE_A),
        container_binding_id: ContainerBindingId::generate(),
        projection: ContainerProjection::NativeRoot,
        identity: NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).expect("runtime"),
            host: name(HOST_KEY),
            generation: 1,
            native_id: external(PROJECT_ID),
        },
        // A root is the project. There is no ancestor to name.
        bound_project_native_id: None,
        canonical_cwd: WorkspaceRoot::parse(CWD).expect("cwd"),
        requested_at: at("2026-09-17T10:00:00Z"),
    }
}

#[tokio::test]
async fn native_root_removal_proves_absence_and_replays_after_a_lost_ack() {
    for lost_ack in [false, true] {
        let plane = Plane::fresh(root_archive_daemon());
        // Present once, then gone: the census before the removal and the proof
        // after it are the same route answering twice.
        plane.daemon.forget_queued_rpc("project.list.request");
        plane
            .daemon
            .queue_answer_rpc("project.list.request", v(PROJECT_LIST));
        plane
            .daemon
            .set_answer_rpc("project.list.request", v(PROJECT_LIST_EMPTY));
        if lost_ack {
            plane.daemon.lose_next_rpc("project.remove.request");
        }
        let request = archive_root();

        let first = plane
            .adapter
            .archive_container(&request)
            .await
            .expect("a proved-absent root settles cleanup");
        assert!(first.changed, "the first pass removed the project");
        assert_eq!(first.request, request, "the answer names the same identity");
        assert_eq!(
            plane.daemon.mutations(),
            vec!["rpc project.remove.request".to_owned()],
            "exactly one native removal, whatever the acknowledgement did"
        );
        assert_eq!(
            plane
                .daemon
                .sent_messages("project.remove.request")
                .first()
                .and_then(|sent| sent.get("projectId").cloned()),
            Some(serde_json::json!(PROJECT_ID)),
            "removal is addressed by exact id and nothing else"
        );

        plane.daemon.take_calls();
        let retry = plane
            .adapter
            .archive_container(&request)
            .await
            .expect("prior absence is recovered, not repeated");
        assert!(!retry.changed, "a retry after absence changed nothing");
        assert_eq!(retry.request, request);
        assert!(
            plane.daemon.mutations().is_empty(),
            "a replay must not remove a second time"
        );
    }
}

#[tokio::test]
async fn native_root_removal_refuses_unsafe_targets_before_any_mutation() {
    // Each case is paired with the refusal it must produce. Asserting only
    // "it errored" would let a case pass on somebody else's gate — which is
    // exactly how a guard gets deleted without a test noticing.
    for (case, expected) in [
        (
            "adopted",
            "adopted containers are preserved by scoped cleanup",
        ),
        (
            "occupied-by-a-workspace",
            "the native root still holds a workspace",
        ),
        (
            "occupied-by-a-session",
            "the native root still contains an unarchived session",
        ),
        (
            "wrong-cwd",
            "the native root came back rooted in another directory",
        ),
        ("no-remove-capability", "UnsupportedCapability"),
        (
            "foreign-host",
            "the container belongs to another runtime host or a future generation",
        ),
        (
            "future-generation",
            "the container belongs to another runtime host or a future generation",
        ),
        (
            "root-claiming-a-parent",
            "a native root archive names a parent project it cannot have",
        ),
    ] {
        let mut config = config();
        if case == "adopted" {
            config
                .adopted_containers
                .insert(node(NODE_A), external(PROJECT_ID));
        }
        let plane = Plane::build_with_config(
            root_archive_daemon(),
            PaseoCheckpoint::fresh(1, name(HOST_KEY)),
            config,
        );
        let mut request = archive_root();
        match case {
            "adopted" => {}
            "occupied-by-a-workspace" => plane
                .daemon
                .set_answer_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_ONE)),
            "occupied-by-a-session" => plane
                .daemon
                .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT)),
            "wrong-cwd" => {
                request.canonical_cwd = WorkspaceRoot::parse("/w/somewhere-else").expect("cwd");
            }
            "no-remove-capability" => {
                let mut identity = v(SERVER_INFO);
                identity["features"]["projectRemove"] = serde_json::json!(false);
                plane.daemon.set_identity(&identity);
            }
            "foreign-host" => request.identity.host = name("another-host"),
            "future-generation" => request.identity.generation = 2,
            "root-claiming-a-parent" => {
                request.bound_project_native_id = Some(external(PROJECT_ID));
            }
            _ => unreachable!(),
        }
        let Err(error) = plane.adapter.archive_container(&request).await else {
            panic!("{case} must refuse, but cleanup settled");
        };
        assert!(
            format!("{error:?}").contains(expected),
            "{case} must refuse on its own gate, not another: {error:?}"
        );
        assert!(
            plane.daemon.mutations().is_empty(),
            "{case} must mutate nothing"
        );
    }
}

#[tokio::test]
async fn native_root_removal_does_not_trust_an_ack_without_absence() {
    let plane = Plane::fresh(root_archive_daemon());
    // The daemon keeps listing the project after answering the removal. An
    // acknowledgement is not evidence; the listing is, and it disagrees.
    plane
        .daemon
        .set_answer_rpc("project.remove.request", serde_json::json!({}));
    let request = archive_root();
    assert!(
        matches!(
            plane.adapter.archive_container(&request).await,
            Err(RuntimeError::CorrelationFailed)
        ),
        "a root still present after removal is not cleanup"
    );
    assert_eq!(
        plane.daemon.mutations(),
        vec!["rpc project.remove.request".to_owned()],
        "the removal was attempted exactly once before the census refused it"
    );
}

/// HV-001: an epic root spelled `/` still has to prove its sessions are gone.
///
/// The verifier's rejection probe, kept as a regression. `WorkspaceRoot` accepts
/// the filesystem root as a spellable place, so an epic can legitimately be
/// bound to `/` — and every absolute session directory is then inside it. The
/// original containment test stripped the root prefix and demanded a separator
/// after it, which is true for `/w/epic` + `/w/epic/task` and false for `/` +
/// `/dangling-session`. A live unarchived session was therefore read as outside
/// the root it was plainly in, and the irreversible exact-id project removal
/// went ahead over the top of it.
///
/// The assertion that matters is the pair: refused *and* nothing mutated.
#[tokio::test]
async fn native_root_removal_refuses_a_live_session_under_the_filesystem_root() {
    let plane = Plane::fresh(root_archive_daemon());

    // The epic root is the filesystem root, and the daemon says so.
    let mut listed = v(PROJECT_LIST);
    listed["projects"][0]["projectRootPath"] = serde_json::json!("/");
    plane.daemon.forget_queued_rpc("project.list.request");
    plane.daemon.set_answer_rpc("project.list.request", listed);

    // Nothing lists the session any more — it is dangling — but it is running,
    // unarchived, and its directory is inside the root about to be removed.
    let mut agents = v(AGENT_LIST_IMPLEMENT);
    agents["entries"][0]["agent"]["cwd"] = serde_json::json!("/dangling-session");
    agents["entries"][0]["agent"]["workspaceId"] = serde_json::Value::Null;
    plane.daemon.set_answer_rpc("fetch_agents_request", agents);

    let mut request = archive_root();
    request.canonical_cwd = WorkspaceRoot::parse("/").expect("the filesystem root is a place");

    let Err(error) = plane.adapter.archive_container(&request).await else {
        panic!("a root holding a live session must refuse, but cleanup settled");
    };
    assert!(
        format!("{error:?}").contains("the native root still contains an unarchived session"),
        "it must refuse on the session gate, not another: {error:?}"
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "no project may be removed while a session is live inside it"
    );
}

/// The acknowledgement ceiling: a long session could not confirm any send.
///
/// Reconciliation walks back from the tail under `RECONCILE_PAGE_BUDGET` pages
/// of `MAX_HISTORY_PAGE`, and refuses unless it reached the beginning — because
/// only a complete read can count occurrences across a whole transcript. The
/// exact `clientMessageId` is found on the first page, near the tail, and then
/// discarded. Past two thousand canonical entries every send is therefore
/// refused as confirmation-unknown however healthy the runtime is, which is what
/// stopped large seats acknowledging messages that had plainly landed.
///
/// Both halves are asserted from one fixture, so the second is not taking the
/// first on trust: with no recorded boundary the scan still exhausts its budget
/// and still refuses, and with the boundary this issuance was recorded against
/// it proves itself from the suffix and acknowledges the delivery that is
/// already there.
#[tokio::test]
async fn a_long_session_acknowledges_from_a_bounded_suffix() {
    let mut entries: Vec<serde_json::Value> = (1..=2400)
        .map(|seq| {
            if seq == 2300 {
                user_entry(seq, MESSAGE)
            } else {
                assistant_entry(seq)
            }
        })
        .collect();
    entries.push(assistant_entry(2401));
    let recorded = daemon().journaling(AGENT_ID, EPOCH_RAW, entries);
    let (plane, workspace) = Plane::prepared(recorded).await;
    let binding = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the seat launches")
        .snapshot;
    let request = message(&binding, "reconcile this");
    let wanted = MessageId::parse(MESSAGE).expect("pinned");

    // Without a boundary: whole history is required, the budget runs out first,
    // and the honest answer is that nothing is proven either way.
    plane
        .adapter
        .note_unconfirmed_delivery(wanted, &request.body_hash(), None)
        .expect("recorded as unconfirmed");
    assert!(
        matches!(
            plane.adapter.send(&request).await,
            Err(RuntimeError::DeliveryConfirmationUnknown { .. })
        ),
        "a transcript past the page budget cannot be proven whole, and must not resend"
    );

    // With the tail this message was issued after, the same scan reaches the
    // floor inside the budget and acknowledges the delivery already present.
    let floor = TimelinePosition {
        epoch: 1,
        sequence: 2299,
    };
    plane
        .adapter
        .note_unconfirmed_delivery(wanted, &request.body_hash(), Some(floor))
        .expect("recorded with its issuance boundary");
    let acknowledged = plane
        .adapter
        .send(&request)
        .await
        .expect("the suffix proves the delivery landed");
    assert_eq!(acknowledged.message_id, wanted);
    assert_eq!(
        acknowledged.position,
        TimelinePosition {
            epoch: 1,
            sequence: 2300
        },
        "it adopts the occurrence that is actually there, not a fresh send"
    );
}

async fn suffix_plane(entries: Vec<serde_json::Value>) -> (Plane, RuntimeBindingSnapshot) {
    let (plane, workspace) =
        Plane::prepared(daemon().journaling(AGENT_ID, EPOCH_RAW, entries)).await;
    let binding = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .unwrap()
        .snapshot;
    (plane, binding)
}

fn suffix_floor(sequence: u64) -> TimelinePosition {
    TimelinePosition { epoch: 1, sequence }
}

#[tokio::test]
async fn issuance_suffix_first_send_and_fresh_adapter_replay_keep_one_native_message() {
    let (plane, binding) = suffix_plane((1..=2400).map(assistant_entry).collect()).await;
    let boundary = plane.adapter.tail_window(&binding, 1, 1).await.unwrap().end;
    assert_eq!(boundary.sequence, 2400);
    let durable_epochs = plane.adapter.pending_timeline_epochs();
    plane.adapter.ack_timeline_epochs(&durable_epochs);
    let request = message(&binding, "one long-session instruction");
    plane
        .adapter
        .note_issuance_boundary(request.message_id, boundary)
        .unwrap();
    let ack = plane
        .adapter
        .send(&request)
        .await
        .expect("first send acknowledges beyond four historical pages");
    assert_eq!(ack.position.sequence, 2401);
    let native = Arc::clone(&plane.daemon);
    drop(plane);
    native.set_answer_rpc("fetch_agents_request", v(AGENT_LIST_IMPLEMENT));
    let restarted = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&native)),
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
    )
    .unwrap();
    restarted.restore_timeline_epochs(&durable_epochs).unwrap();
    restarted
        .restore_bindings(std::slice::from_ref(&binding))
        .await
        .unwrap();
    restarted
        .note_unconfirmed_delivery(request.message_id, &request.body_hash(), Some(boundary))
        .unwrap();
    let recovered = restarted
        .send(&request)
        .await
        .expect("fresh adapter proves the original suffix without resending");
    assert_eq!(recovered.position, ack.position);
    assert_eq!(
        native.count("rpc send_agent_message_request"),
        1,
        "the runtime's deduplication never gets a second request to hide"
    );
    assert_eq!(
        native
            .journal_client_message_ids(AGENT_ID)
            .iter()
            .filter(|id| id.as_deref() == Some(MESSAGE))
            .count(),
        1
    );
}

#[tokio::test]
async fn issuance_suffix_duplicate_is_refused_without_a_send() {
    let (plane, binding) = suffix_plane(
        (1..=3000)
            .map(|seq| {
                if seq == 2600 || seq == 2999 {
                    user_entry(seq, MESSAGE)
                } else {
                    assistant_entry(seq)
                }
            })
            .collect(),
    )
    .await;
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(2500)),
        )
        .unwrap();
    assert!(matches!(
        plane.adapter.send(&request).await,
        Err(RuntimeError::DuplicateMessage { .. })
    ));
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn issuance_suffix_excludes_preissuance_occurrences_in_the_boundary_page() {
    let (plane, binding) = suffix_plane(
        (1..=2700)
            .map(|seq| {
                if seq == 2400 || seq == 2500 || seq == 2600 {
                    user_entry(seq, MESSAGE)
                } else {
                    assistant_entry(seq)
                }
            })
            .collect(),
    )
    .await;
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(2500)),
        )
        .unwrap();
    let ack = plane
        .adapter
        .send(&request)
        .await
        .expect("only the occurrence after issuance is this delivery");
    assert_eq!(ack.position.sequence, 2600);
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn issuance_suffix_changed_epoch_refuses_even_when_the_message_is_visible() {
    let (plane, binding) = suffix_plane(
        (1..=2700)
            .map(|seq| {
                if seq == 2600 {
                    user_entry(seq, MESSAGE)
                } else {
                    assistant_entry(seq)
                }
            })
            .collect(),
    )
    .await;
    plane
        .adapter
        .restore_timeline_epochs(&[(EPOCH_RAW.to_owned(), 2)])
        .unwrap();
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(2500)),
        )
        .unwrap();
    assert_eq!(
        plane.adapter.send(&request).await.unwrap_err(),
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::EpochChanged
        }
    );
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn issuance_suffix_partial_absence_never_authorizes_a_send() {
    let (plane, binding) = suffix_plane(
        (1..=5000)
            .map(|seq| {
                if seq == 2500 {
                    user_entry(seq, MESSAGE)
                } else {
                    assistant_entry(seq)
                }
            })
            .collect(),
    )
    .await;
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(1000)),
        )
        .unwrap();
    assert!(matches!(
        plane.adapter.send(&request).await,
        Err(RuntimeError::DeliveryConfirmationUnknown { .. })
    ));
    assert_eq!(plane.daemon.count("rpc fetch_agent_timeline_request"), 4);
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn issuance_suffix_an_unrelated_message_is_not_adopted_as_delivery() {
    let (plane, binding) = suffix_plane(
        (1..=2400)
            .map(|seq| {
                if seq == 2300 {
                    user_entry(seq, MESSAGE_ALT)
                } else {
                    assistant_entry(seq)
                }
            })
            .collect(),
    )
    .await;
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(2200)),
        )
        .unwrap();
    let ack = plane
        .adapter
        .send(&request)
        .await
        .expect("complete absence permits exactly one original effect");
    assert_eq!(
        ack.position.sequence, 2401,
        "the unrelated occurrence at 2300 is not a delivery proof"
    );
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 1);
}

#[tokio::test]
async fn issuance_suffix_a_hole_inside_the_boundary_page_is_not_a_complete_proof() {
    let (plane, binding) = suffix_plane(
        (1..=2700)
            .filter(|seq| *seq != 2501)
            .map(|seq| {
                if seq == 2600 {
                    user_entry(seq, MESSAGE)
                } else {
                    assistant_entry(seq)
                }
            })
            .collect(),
    )
    .await;
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(2500)),
        )
        .unwrap();
    assert_eq!(
        plane.adapter.send(&request).await.unwrap_err(),
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::SequenceGap
        }
    );
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn issuance_suffix_a_hole_between_pages_is_not_a_complete_proof() {
    let (plane, binding) = suffix_plane(
        (1..=3500)
            .filter(|seq| *seq != 3000)
            .map(|seq| {
                if seq == 3400 {
                    user_entry(seq, MESSAGE)
                } else {
                    assistant_entry(seq)
                }
            })
            .collect(),
    )
    .await;
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(2500)),
        )
        .unwrap();
    assert_eq!(
        plane.adapter.send(&request).await.unwrap_err(),
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::SequenceGap
        }
    );
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn issuance_suffix_an_early_history_end_does_not_prove_absence() {
    let (plane, binding) = suffix_plane((2502..=2700).map(assistant_entry).collect()).await;
    let request = message(&binding, "uncertain");
    plane
        .adapter
        .note_unconfirmed_delivery(
            request.message_id,
            &request.body_hash(),
            Some(suffix_floor(2500)),
        )
        .unwrap();
    assert_eq!(
        plane.adapter.send(&request).await.unwrap_err(),
        RuntimeError::TimelineRefetchRequired {
            reason: TimelineBreak::SequenceGap
        }
    );
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

#[tokio::test]
async fn archived_predecessor_proof_is_read_only_and_rejects_ambiguous_recovery() {
    use kontor_core::state::NativeRuntimeIdentity;
    use kontor_runtime::adapter::HostedSeatRetirePlacement;
    for case in [
        "valid",
        "live",
        "permission",
        "workspace",
        "cwd",
        "conversation",
        "generation",
        "label",
        "successor",
        "archived-successor",
        "known-history",
        "census-omits-predecessor",
        "census-drift",
        "failed-close",
        "reopened",
        "census-running",
        "census-idle",
        "census-permission",
        "exact-failed-close",
        "exact-reopened",
    ] {
        let seat_binding_id = SeatBindingId::generate();
        let mut agent = v(AGENT)["agent"].clone();
        agent["labels"] = serde_json::json!({
            "kontor.seat_binding_id": seat_binding_id.to_string(),
            "kontor.hosted_seat": "true",
        });
        agent["archivedAt"] = serde_json::json!("2026-09-20T05:42:26.512Z");
        // What Paseo 0.12 persists once an archive closed the runtime.
        agent["status"] = serde_json::json!("closed");
        let mut request = HostedSeatRetireRequest {
            resolved_route: None,
            seat_binding_id,
            identity: NativeRuntimeIdentity {
                runtime_kind: RuntimeKindKey::parse(RUNTIME_KIND).unwrap(),
                host: name(HOST_KEY),
                generation: 1,
                native_id: external(AGENT_ID),
            },
            model_rung: model_rung(),
            autonomy: SeatAutonomy::standard(),
            requested_at: at("2026-09-21T09:00:00Z"),
            placement: Some(HostedSeatRetirePlacement {
                workspace_native_id: external(WORKSPACE_ID),
                canonical_cwd: WorkspaceRoot::parse(CWD).unwrap(),
                provider_session_id: None,
            }),
        };
        match case {
            "live" => agent["archivedAt"] = serde_json::Value::Null,
            "permission" => {
                agent["pendingPermissions"] =
                    v(AGENT_PERMISSION_OPEN)["agent"]["pendingPermissions"].clone()
            }
            "workspace" => agent["workspaceId"] = serde_json::json!("wks_another"),
            "cwd" => agent["cwd"] = serde_json::json!("/another/directory"),
            "conversation" => {
                request.placement.as_mut().unwrap().provider_session_id =
                    Some(external("different-conversation"))
            }
            "generation" => request.identity.generation = 99,
            // The stamp is written before the close; a failed close leaves it
            // beside a live runtime that still reads idle.
            "failed-close" | "exact-failed-close" => agent["status"] = serde_json::json!("idle"),
            "reopened" | "exact-reopened" => agent["status"] = serde_json::json!("running"),
            "label" => {
                agent["labels"]["kontor.seat_binding_id"] =
                    serde_json::json!(SeatBindingId::generate())
            }
            _ => {}
        }
        let mut census = v(AGENT_LIST_ARCHIVED_ONLY);
        census["entries"][0]["agent"] = agent.clone();
        if matches!(case, "successor" | "archived-successor" | "known-history") {
            let mut successor = agent.clone();
            successor["id"] = serde_json::json!("unacknowledged-successor");
            if case == "successor" {
                successor["archivedAt"] = serde_json::Value::Null;
            }
            let mut entry = census["entries"][0].clone();
            entry["agent"] = successor;
            census["entries"].as_array_mut().unwrap().push(entry);
        }
        let known_history = if case == "known-history" {
            vec![external("unacknowledged-successor")]
        } else {
            vec![]
        };
        if case == "census-omits-predecessor" {
            census["entries"] = serde_json::json!([]);
        }
        if case == "census-drift" {
            census["entries"][0]["agent"]["archivedAt"] = serde_json::Value::Null;
        }
        // The two readbacks diverge: a census-* census contradicts a closed
        // exact fetch, and an exact-* fetch is contradicted by a closed census.
        match case {
            "census-running" => {
                census["entries"][0]["agent"]["status"] = serde_json::json!("running")
            }
            "census-idle" => census["entries"][0]["agent"]["status"] = serde_json::json!("idle"),
            "census-permission" => {
                census["entries"][0]["agent"]["pendingPermissions"] =
                    v(AGENT_PERMISSION_OPEN)["agent"]["pendingPermissions"].clone()
            }
            "exact-failed-close" | "exact-reopened" => {
                census["entries"][0]["agent"]["status"] = serde_json::json!("closed")
            }
            _ => {}
        }
        let mut exact = v(AGENT);
        exact["agent"] = agent;
        let plane = Plane::fresh(
            daemon()
                .answering_rpc("fetch_agent_request", exact)
                .answering_rpc("fetch_agents_request", census),
        );
        let outcome = plane
            .adapter
            .prove_archived_hosted_seat(&request, &known_history)
            .await;
        if matches!(case, "valid" | "known-history") {
            let proof = outcome.expect("the exact archived predecessor is provable");
            assert_eq!(proof.identity, request.identity);
            assert_eq!(proof.archived_at, at("2026-09-20T05:42:26.512Z"));
        } else if matches!(
            case,
            "live"
                | "permission"
                | "failed-close"
                | "reopened"
                | "census-drift"
                | "census-running"
                | "census-idle"
                | "census-permission"
                | "exact-failed-close"
                | "exact-reopened"
        ) {
            // A predecessor that either readback shows not provably retired is
            // refused as such; a closed but unarchived agent can be prompted
            // back to life.
            assert!(
                matches!(outcome, Err(RuntimeError::ReplacementNotEvidenced { .. })),
                "{case}: {outcome:?}"
            );
        } else {
            assert!(outcome.is_err(), "{case} was accepted");
        }
        assert!(
            plane.daemon.mutations().is_empty(),
            "{case} wrote to the runtime"
        );
    }
}

#[tokio::test]
async fn message_a_history_page_cannot_hide_a_duplicate_outside_that_page() {
    for floor in [None, Some(suffix_floor(2500))] {
        let first = if floor.is_some() { 2600 } else { 1 };
        let second = if floor.is_some() { 2999 } else { 2 };
        let tail = if floor.is_some() { 3000 } else { 2 };
        let (plane, binding) = suffix_plane(
            (1..=tail)
                .map(|seq| {
                    if seq == first || seq == second {
                        user_entry(seq, MESSAGE)
                    } else {
                        assistant_entry(seq)
                    }
                })
                .collect(),
        )
        .await;
        plane.adapter.tail_window(&binding, 1, 1).await.unwrap();
        let request = message(&binding, "uncertain");
        plane
            .adapter
            .note_unconfirmed_delivery(request.message_id, &request.body_hash(), floor)
            .unwrap();
        let page = plane
            .adapter
            .history(&HistoryRequest {
                binding: binding.clone(),
                cursor: Some(HistoryCursor::issue(
                    binding.binding_id(),
                    suffix_floor(first - 1),
                )),
                page_size: 1,
            })
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(
            page.items[0].subject,
            EventSubject::Message(request.message_id)
        );
        assert!(
            matches!(
                plane.adapter.send(&request).await,
                Err(RuntimeError::DuplicateMessage { .. })
            ),
            "a single-page observation must not bypass duplicate detection: {floor:?}"
        );
        assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
    }
}

// ---------------------------------------------------------------------------
// ASMA-8280 G-3: fleet launch provenance on the native label surface
// ---------------------------------------------------------------------------

fn fleet_provenance() -> kontor_runtime::FleetLaunchProvenance {
    kontor_runtime::FleetLaunchProvenance {
        policy_hash: kontor_core::id::ContentHash::of(b"activated policy"),
        source_bundle_hash: Some(kontor_core::id::ContentHash::of(b"bundle")),
        binding_key: "leadership/abc/lsa".to_owned(),
        chain: "lead".to_owned(),
        step: 2,
        sub_step: 1,
        vendor: "openai".to_owned(),
        eligibility: Some(kontor_runtime::LaunchEligibility {
            unavailable_accounts: BTreeSet::from(["claude-a".to_owned()]),
            excluded_vendors: BTreeSet::new(),
        }),
    }
}

/// Every fleet label `provenance` is written as, merged into `labels`.
fn with_fleet_labels(
    mut labels: serde_json::Value,
    provenance: &kontor_runtime::FleetLaunchProvenance,
) -> serde_json::Value {
    for (key, value) in kontor_runtime_paseo::wire::fleet_provenance_labels(provenance).unwrap() {
        labels[key] = serde_json::json!(value);
    }
    labels
}

/// A hosted leadership launch writes its fleet provenance as exact native
/// labels and reports what the agent's own labels hold — the scripted
/// readback, never the request. A readback whose fleet label drifted refuses
/// the launch; no provenance requested is no provenance observed.
#[tokio::test]
async fn hosted_leadership_writes_and_reads_back_its_fleet_provenance() {
    let requested = fleet_provenance();
    for case in ["observed", "drifted", "not_requested"] {
        let seat_binding_id = SeatBindingId::generate();
        let mut workspace = v(WORKSPACE_ROOT_LOCAL);
        workspace["entries"][0]["name"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
        workspace["entries"][0]["title"] = serde_json::json!("ECP · ASMA-7744 · Kontor MVP");
        let mut agent = v(AGENT);
        agent["agent"]["provider"] = serde_json::json!("codex");
        agent["agent"]["model"] = serde_json::json!("gpt-5.6-sol");
        agent["agent"]["currentModeId"] = serde_json::json!("full-access");
        let base = serde_json::json!({
            "jira.epic": "ASMA-7744", "kontor.project_id": MINI_PROJECT,
            "kontor.seat_binding_id": seat_binding_id.to_string(),
            "kontor.hosted_seat": "true", "kontor.role": "lsa",
            "kontor.role_slot_id": "lsa", "kontor.workspace_id": WORKSPACE_ID,
            "kontor.worktree": CWD,
        });
        let mut labels = if case == "not_requested" {
            base
        } else {
            with_fleet_labels(base, &requested)
        };
        if case == "drifted" {
            labels["kontor.fleet.vendor"] = serde_json::json!("anthropic");
        }
        agent["agent"]["labels"] = labels;
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .answering_rpc("fetch_workspaces_request", workspace)
            .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
            .answering_rpc(
                "create_agent_request",
                serde_json::json!({"status": "agent_created", "agent": {"id": AGENT_ID}}),
            )
            .answering_rpc("fetch_agent_request", agent);
        let plane = Plane::build_with_config(
            recorded,
            PaseoCheckpoint::fresh(1, name(HOST_KEY)),
            config(),
        );
        plane
            .adapter
            .prepare_project("cmd-hosted-fleet", &project_name())
            .await
            .unwrap();
        let container = plane
            .adapter
            .prepare_container(&ecp_request(node(NODE_A), bound_root(node(NODE_B))))
            .await
            .unwrap()
            .snapshot;
        let request = HostedSeatLaunchRequest {
            resolved_route: None,
            seat_binding_id,
            role_slot_id: slot("lsa"),
            display_name: name("LSA"),
            container,
            cwd: root(),
            scope: HostedSeatScope::Epic(epic_execution_scope()),
            prompt: text("continue governed leadership"),
            role_prompt: None,
            credential: kontor_runtime::adapter::ScopedSeatCredential::new(
                "hosted-fleet-secret".to_owned(),
            ),
            fenced_predecessor_native_ids: Vec::new(),
            model_rung: ModelRung {
                provider: ProviderRef("codex".to_owned()),
                model: ModelRef("gpt-5.6-sol".to_owned()),
                effort: None,
            },
            fleet_provenance: (case != "not_requested").then(|| requested.clone()),
            autonomy: SeatAutonomy::Bounded,
            context_policy: standard_context_policy(),
            requested_at: at("2026-08-16T09:10:00Z"),
        };
        let launched = plane.adapter.launch_hosted_seat(&request).await;
        match case {
            "drifted" => {
                assert!(
                    matches!(launched, Err(RuntimeError::CorrelationFailed)),
                    "a drifted fleet label must refuse: {launched:?}"
                );
            }
            "observed" => {
                let outcome = launched.expect("the seat launches");
                assert_eq!(
                    outcome.fleet_provenance,
                    kontor_runtime::FleetProvenanceObservation::Observed {
                        surface: "paseo.agent.labels".to_owned(),
                        provenance: requested.clone(),
                    }
                );
                let sent = plane.daemon.sent_messages("create_agent_request");
                let written = &sent[0]["labels"];
                for (key, value) in
                    kontor_runtime_paseo::wire::fleet_provenance_labels(&requested).unwrap()
                {
                    assert_eq!(written[&key], value, "{key} was not written: {written}");
                }
            }
            _ => {
                let outcome = launched.expect("the seat launches");
                assert_eq!(
                    outcome.fleet_provenance,
                    kontor_runtime::FleetProvenanceObservation::NotRequested
                );
                let sent = plane.daemon.sent_messages("create_agent_request");
                assert!(
                    sent[0]["labels"].get("kontor.fleet.policy_hash").is_none(),
                    "nothing requested is nothing written"
                );
            }
        }
    }
}

/// A delivery launch carries its fleet provenance into the exact label set its
/// readback requires: an agent whose labels hold it is observed, and one whose
/// labels do not is refused rather than observed from the request.
#[tokio::test]
async fn a_delivery_launch_reads_its_fleet_provenance_back_from_the_agent() {
    let requested = fleet_provenance();
    for carried in [true, false] {
        let (plane, workspace) = Plane::prepared(daemon()).await;
        let mut agent = v(AGENT);
        if carried {
            agent["agent"]["labels"] =
                with_fleet_labels(agent["agent"]["labels"].clone(), &requested);
        }
        plane.daemon.set_answer_rpc("fetch_agent_request", agent);
        let request = plane
            .launch_request(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
            .await
            .expect("admission")
            .with_fleet_provenance(Some(requested.clone()));
        let launched = plane.adapter.launch(&request).await;
        if carried {
            let outcome = launched.expect("the seat launches");
            assert_eq!(
                outcome.fleet_provenance,
                kontor_runtime::FleetProvenanceObservation::Observed {
                    surface: "paseo.agent.labels".to_owned(),
                    provenance: requested.clone(),
                }
            );
        } else {
            assert!(
                matches!(launched, Err(RuntimeError::CorrelationFailed)),
                "an agent without the fleet labels must refuse: {launched:?}"
            );
        }
    }
    // A launch that requests none observes none.
    let (plane, workspace) = Plane::prepared(daemon()).await;
    let outcome = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the Implement seat launches");
    assert_eq!(
        outcome.fleet_provenance,
        kontor_runtime::FleetProvenanceObservation::NotRequested
    );
}

// ---------------------------------------------------------------------------
// ASMA-8282 D-3: the planning pair member surface.
//
// Every real Paseo route is refused for a planning pair member today, Claude
// included: this Paseo acknowledges no applied closed tool restriction for a
// created session, so a member's restriction could never be observed. The
// Claude composition — guard, serve profile, creation frame, labels — is kept
// and proved here by constructing it directly on source fixtures, never by an
// advertised runtime launch or a hypothetical acknowledgement flag. The guard
// is a stand-in script with the real `kontor-mcp` guard's decisions, which
// `kontor-mcp`'s own tests prove on the shipped binary.
// ---------------------------------------------------------------------------

/// A fixture `kontor-mcp` that answers the guard protocol as the real member
/// guard does — or, when `honours` is false, as a binary that does not know
/// the member profile and denies everything. Every run leaves `ran` beside it.
fn member_guard(directory: &std::path::Path, honours: bool) -> String {
    let path = directory.join("kontor-mcp");
    let member = if honours {
        r#"case "$*" in
  "--consultation-tool-guard --serve-profile planning_pair_member")
    case "$input" in
      *'"mcp__kontor__kontor_planning_pair_run_get"'*|*'"mcp__kontor__kontor_planning_pair_findings_record"'*|*'"mcp__kontor__kontor_planning_pair_answer_record"'*) decision=allow;;
    esac;;
esac"#
    } else {
        ""
    };
    let ran = directory.join("ran");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\ntouch '{}'\ninput=$(cat)\ndecision=deny\n{member}\nprintf '{{\"hookSpecificOutput\":{{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"%s\"}}}}\\n' \"$decision\"\n",
            ran.display()
        ),
    )
    .expect("the fixture guard is written");
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("the fixture guard is executable");
    path.to_str().expect("a UTF-8 path").to_owned()
}

/// A temporary git worktree a member's surface is composed into.
fn member_cwd() -> (tempfile::TempDir, WorkspaceRoot) {
    let directory = tempfile::tempdir().expect("a temporary member cwd");
    let output = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(directory.path())
        .output()
        .expect("git is available to the contract test");
    assert!(output.status.success());
    let canonical = std::fs::canonicalize(directory.path()).expect("a canonical cwd");
    let root = WorkspaceRoot::parse(canonical.to_str().expect("a UTF-8 path"))
        .expect("an absolute member cwd");
    (directory, root)
}

/// A recorded fixture with its symbolic worktree path replaced by `cwd`.
fn at_cwd(raw: &str, cwd: &WorkspaceRoot) -> serde_json::Value {
    v(&raw.replace(CWD, cwd.as_str()))
}

fn member_rung(provider: &str, model: &str) -> ModelRung {
    ModelRung {
        provider: ProviderRef(provider.to_owned()),
        model: ModelRef(model.to_owned()),
        effort: None,
    }
}

fn member_routes(
    seat_a: ModelRung,
    seat_b: ModelRung,
) -> Vec<kontor_runtime::planning_pair::PlanningPairMemberRoute> {
    vec![
        kontor_runtime::planning_pair::PlanningPairMemberRoute {
            slot: PlanningPairSlot::SeatA,
            model_rung: seat_a,
        },
        kontor_runtime::planning_pair::PlanningPairMemberRoute {
            slot: PlanningPairSlot::SeatB,
            model_rung: seat_b,
        },
    ]
}

/// One member's frozen context and the launch request it travels on.
fn member_request(
    container: ContainerBindingSnapshot,
    cwd: &WorkspaceRoot,
    rung: ModelRung,
    occupancy_generation: u64,
) -> kontor_runtime::adapter::ConsultationLaunchRequest {
    let run_id = PlanningPairRunId::generate();
    let seat_binding_id = SeatBindingId::generate();
    let placement_hash = ContentHash::of(b"placement receipt");
    let mut requested = fleet_provenance();
    requested.vendor = "anthropic".to_owned();
    let context = kontor_runtime::planning_pair::PlanningPairLaunchContext {
        run_id,
        seat_binding_id,
        slot: PlanningPairSlot::SeatA,
        occupancy_generation,
        profile: kontor_core::planning_pair::PlanningPairPin {
            profile_id: kontor_core::id::PlanningPairProfileId::generate(),
            version: kontor_core::id::SpecVersion::FIRST,
            definition_hash: ContentHash::of(b"planning pair document"),
        },
        topology: topology(),
        team_definition: kontor_core::spec::TeamDefinitionSnapshot {
            definition_id: kontor_core::id::TeamDefinitionId::generate(),
            version: kontor_core::id::SpecVersion::FIRST,
            canonical_hash: ContentHash::of(b"team definition"),
        },
        role_catalog: kontor_runtime::planning_pair::PlanningPairCatalogPin {
            catalog_id: kontor_core::id::RoleCatalogId::generate(),
            version: kontor_core::id::SpecVersion::FIRST,
            canonical_hash: ContentHash::of(b"role catalog"),
        },
        topology_node_id: container.topology_node_id(),
        cwd: cwd.clone(),
        route: rung.clone(),
        vendor: "anthropic".to_owned(),
        placement_hash: placement_hash.clone(),
        requested_fleet_provenance: requested.clone(),
    };
    kontor_runtime::adapter::ConsultationLaunchRequest {
        resolved_route: None,
        run_id: ConsultationRunId::PlanningPair(run_id),
        seat_binding_id,
        role_slot_id: slot("seat-a"),
        display_name: name("SEAT A"),
        container,
        cwd: cwd.clone(),
        scope: execution_scope(),
        prompt: text("give one planning finding"),
        credential: kontor_runtime::adapter::ScopedSeatCredential::new(
            "planning-pair-member-secret".to_owned(),
        ),
        model_rung: rung,
        route_provenance: kontor_runtime::adapter::ConsultationRouteProvenance::fleet_configuration(
            placement_hash,
        ),
        fleet_provenance: Some(requested),
        context_policy: standard_context_policy(),
        requested_at: at("2026-10-02T09:10:00Z"),
        planning_pair: Some(context),
    }
}

/// A plane with its member container prepared in `cwd`, its seat MCP
/// composed with `guard`, and its call ledger cleared.
async fn member_plane(
    cwd: &WorkspaceRoot,
    guard: Option<String>,
) -> (Plane, ContainerBindingSnapshot) {
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", at_cwd(WORKSPACE_LIST_NODE, cwd))
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
        .answering_rpc(
            "create_agent_request",
            serde_json::json!({"status": "agent_created", "agent": {"id": AGENT_ID}}),
        );
    let mut configured = config();
    configured.seat_mcp = guard.map(|command| kontor_runtime_paseo::seat_mcp::SeatMcp {
        command,
        state_root: "/realm/state".into(),
    });
    let plane = Plane::build_with_config(
        recorded,
        PaseoCheckpoint::fresh(1, name(HOST_KEY)),
        configured,
    );
    plane
        .adapter
        .prepare_project("cmd-planning-pair", &project_name())
        .await
        .expect("the epic project is prepared");
    let mut request = child_request(node(NODE_A), Some(bound_root(node(NODE_B))));
    request.cwd = Some(cwd.clone());
    let container = plane
        .adapter
        .prepare_container(&request)
        .await
        .expect("the member container is prepared")
        .snapshot;
    plane.daemon.take_calls();
    (plane, container)
}

/// D-3, no waiver: every real Paseo route is refused for a planning pair
/// member, each with its own gap and provider, before the launch claim, any
/// plane call, any composed file, any process and any session. Claude is
/// refused too, even with seat MCP and a member-enforcing guard configured:
/// no applied closed tool restriction is acknowledged for a created session.
#[tokio::test]
async fn every_real_planning_pair_member_route_is_refused_before_any_effect() {
    use kontor_runtime::planning_pair::MemberSurfaceGap;
    for (provider, model, gap) in [
        (
            "claude",
            "claude-opus-5",
            MemberSurfaceGap::RestrictionUnacknowledged,
        ),
        (
            "claude-b",
            "claude-opus-5",
            MemberSurfaceGap::RestrictionUnacknowledged,
        ),
        (
            "codex",
            "gpt-5.6-sol",
            MemberSurfaceGap::ClosedToolsUnavailable,
        ),
        (
            "codex-b",
            "gpt-5.6-sol",
            MemberSurfaceGap::ClosedToolsUnavailable,
        ),
        ("cursor", "grok-4.7", MemberSurfaceGap::ReadOnlyUnenforced),
        (
            "opencode",
            "deepseek/deepseek-flash",
            MemberSurfaceGap::ReadOnlyUnenforced,
        ),
        ("pi", "pi-1", MemberSurfaceGap::NotComposed),
        ("copilot", "gpt-5.6-sol", MemberSurfaceGap::NotComposed),
    ] {
        let (_cwd_dir, cwd) = member_cwd();
        let guard_dir = tempfile::tempdir().expect("a guard directory");
        let guard = member_guard(guard_dir.path(), true);
        let (plane, container) = member_plane(&cwd, Some(guard)).await;
        let route = member_rung(provider, model);
        let expected = RuntimeError::PlanningPairMemberSurfaceUnsupported {
            provider: provider.to_owned(),
            gap,
        };
        assert_eq!(
            plane
                .adapter
                .validate_planning_pair_member_surface(&member_routes(
                    route.clone(),
                    route.clone()
                )),
            Err(expected.clone()),
            "{provider}"
        );
        assert_eq!(
            plane
                .adapter
                .launch_consultation(&member_request(container, &cwd, route, 1))
                .await,
            Err(expected),
            "{provider}"
        );
        assert!(plane.daemon.calls().is_empty(), "{provider}: no plane call");
        assert!(
            !std::path::Path::new(cwd.as_str())
                .join(".mcp.json")
                .exists()
                && !std::path::Path::new(cwd.as_str()).join(".claude").exists(),
            "{provider}: nothing composed"
        );
        assert!(
            !guard_dir.path().join("ran").exists(),
            "{provider}: the guard binary was never run"
        );
    }
    // The pair is asked about exactly its two routes, seat A then seat B.
    let (_cwd_dir, cwd) = member_cwd();
    let (plane, _) = member_plane(&cwd, None).await;
    let claude = member_rung("claude", "claude-opus-5");
    for routes in [
        member_routes(claude.clone(), claude.clone())[..1].to_vec(),
        {
            let mut reversed = member_routes(claude.clone(), claude.clone());
            reversed.reverse();
            reversed
        },
    ] {
        assert!(matches!(
            plane.adapter.validate_planning_pair_member_surface(&routes),
            Err(RuntimeError::LaunchNotAdmitted { .. })
        ));
    }
}

/// Frontier A, typed unsupported: Paseo composes no same-native planning pair
/// member reconcile, so every route, Claude included, is refused as an
/// unsupported capability before any plane call, composed file or guard run.
/// Nothing is created, resumed, retired or archived.
#[tokio::test]
async fn paseo_reconciles_no_planning_pair_member_native_and_refuses_before_any_effect() {
    for (provider, model) in [
        ("claude", "claude-opus-5"),
        ("codex", "gpt-5.6-sol"),
        ("cursor", "grok-4.7"),
    ] {
        let (_cwd_dir, cwd) = member_cwd();
        let guard_dir = tempfile::tempdir().expect("a guard directory");
        let guard = member_guard(guard_dir.path(), true);
        let (plane, container) = member_plane(&cwd, Some(guard)).await;
        let launch = member_request(container.clone(), &cwd, member_rung(provider, model), 1);
        let request = kontor_runtime::planning_pair::PlanningPairMemberReconcileRequest {
            context: launch.planning_pair.expect("a member context"),
            identity: NativeRuntimeIdentity {
                native_id: ExternalId::parse(AGENT_ID).expect("a native id"),
                ..container.binding.identity.clone()
            },
            requested_at: at("2026-10-02T09:20:00Z"),
        };
        assert_eq!(
            plane.adapter.reconcile_planning_pair_member(&request).await,
            Err(RuntimeError::UnsupportedCapability {
                capability: kontor_runtime::capability::RuntimeCapability::Resume,
            }),
            "{provider}"
        );
        assert!(plane.daemon.calls().is_empty(), "{provider}: no plane call");
        assert!(
            !std::path::Path::new(cwd.as_str())
                .join(".mcp.json")
                .exists()
                && !std::path::Path::new(cwd.as_str()).join(".claude").exists(),
            "{provider}: nothing composed"
        );
        assert!(
            !guard_dir.path().join("ran").exists(),
            "{provider}: the guard binary was never run"
        );
    }
}

/// Frontier C, C-M: every real Paseo route's pre-effect answer, read through
/// the readiness seam, is a typed route refusal for the first blocker and an
/// unassessed peer. The selected policy stays a selection, the caller plane
/// stays unsupported, and nothing is authorized; there is no plane call, no
/// composed file and no guard run.
#[tokio::test]
async fn every_real_route_reads_as_a_route_refusal_in_the_readiness_seam() {
    use kontor_runtime::planning_pair::{CallerPlane, MemberPlane, PlanningPairReadiness};
    let member = |slot, provider: &str, model: &str, vendor: &str| {
        kontor_core::planning_pair::PlanningPairMember {
            slot,
            binding_key: format!("pair/{provider}"),
            route: member_rung(provider, model),
            vendor: vendor.to_owned(),
        }
    };
    for ((a, a_model, a_vendor, gap), (b, b_model, b_vendor)) in [
        (
            (
                "claude",
                "claude-opus-5",
                "anthropic",
                "restriction_unacknowledged",
            ),
            ("codex", "gpt-5.6-sol", "openai"),
        ),
        (
            (
                "codex-b",
                "gpt-5.6-sol",
                "openai",
                "closed_tools_unavailable",
            ),
            ("cursor", "grok-4.7", "xai"),
        ),
        (
            ("cursor", "grok-4.7", "xai", "read_only_unenforced"),
            ("claude-b", "claude-opus-5", "anthropic"),
        ),
        (
            (
                "opencode",
                "deepseek/deepseek-flash",
                "deepseek",
                "read_only_unenforced",
            ),
            ("claude", "claude-opus-5", "anthropic"),
        ),
    ] {
        let (_cwd_dir, cwd) = member_cwd();
        let guard_dir = tempfile::tempdir().expect("a guard directory");
        let guard = member_guard(guard_dir.path(), true);
        let (plane, _container) = member_plane(&cwd, Some(guard)).await;
        let placement = kontor_core::planning_pair::PlanningPairMembers::freeze(
            ContentHash::of(b"placement"),
            vec![
                member(PlanningPairSlot::SeatA, a, a_model, a_vendor),
                member(PlanningPairSlot::SeatB, b, b_model, b_vendor),
            ],
        )
        .expect("two members on distinct vendors");
        let answer = plane
            .adapter
            .validate_planning_pair_member_surface(&member_routes(
                member_rung(a, a_model),
                member_rung(b, b_model),
            ));
        let readiness = PlanningPairReadiness::assess(Some(&placement), &answer, [None, None]);
        assert_eq!(
            readiness.members[0].plane,
            MemberPlane::RouteUnsupported {
                provider: a.to_owned(),
                gap,
            },
            "{a}"
        );
        assert_eq!(
            readiness.members[1].plane,
            MemberPlane::RouteUnassessed,
            "{a}"
        );
        assert!(matches!(readiness.caller, CallerPlane::Unsupported { .. }));
        assert!(!readiness.every_plane_established());
        assert!(!readiness.native_actuation_authorized());
        assert!(plane.daemon.calls().is_empty(), "{a}: no plane call");
        assert!(
            !std::path::Path::new(cwd.as_str())
                .join(".mcp.json")
                .exists(),
            "{a}: nothing composed"
        );
        assert!(
            !guard_dir.path().join("ran").exists(),
            "{a}: the guard binary was never run"
        );
    }
}

/// The Claude member composition, constructed directly on source fixtures. It
/// is reusable composition only: no runtime launch uses it while every route
/// is refused, and nothing here is an acknowledgement or a qualification.
///
/// * The cwd gets the member serve profile in `.mcp.json` and the member guard
///   hook; the legacy consultation hook is untouched.
/// * The guard binary is attested for the member profile: an older or mixed
///   binary that does not enforce it fails the probe.
/// * The creation frame is Claude-only, in `default` mode, with the contained
///   tool restriction, the member serve profile and exactly the three member
///   tools preapproved from the one closed list, and the credential only in
///   the frame's secret environment.
#[tokio::test]
async fn the_claude_member_composition_is_constructible_on_source_fixtures_only() {
    let (_cwd_dir, cwd) = member_cwd();
    let guard_dir = tempfile::tempdir().expect("a guard directory");
    let seat = kontor_runtime_paseo::seat_mcp::SeatMcp {
        command: member_guard(guard_dir.path(), true),
        state_root: "/realm/state".into(),
    };
    seat.verify_planning_pair_member_guard()
        .expect("a member-enforcing guard is attested");
    let older_dir = tempfile::tempdir().expect("a guard directory");
    let older = kontor_runtime_paseo::seat_mcp::SeatMcp {
        command: member_guard(older_dir.path(), false),
        state_root: "/realm/state".into(),
    };
    assert!(
        older.verify_planning_pair_member_guard().is_err(),
        "a guard that does not enforce the member profile is not attested"
    );
    seat.compose_planning_pair_member(std::path::Path::new(cwd.as_str()))
        .expect("the member surface composes into a git worktree");
    let mcp: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::path::Path::new(cwd.as_str()).join(".mcp.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        mcp["mcpServers"]["kontor"]["args"],
        serde_json::json!([
            "--state-root",
            "/realm/state",
            "--credential-tier",
            "operator",
            "--serve-profile",
            "planning_pair_member"
        ])
    );
    let settings: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::path::Path::new(cwd.as_str()).join(".claude/settings.local.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        settings["hooks"]["PreToolUse"],
        serde_json::json!([{
            "matcher": ".*",
            "hooks": [{
                "type": "command",
                "command": format!(
                    "'{}' --consultation-tool-guard --serve-profile planning_pair_member || exit 2",
                    seat.command
                ),
                "timeout": 10
            }]
        }])
    );

    // The frame needs no plane; a scripted container snapshot stands in only
    // for the context's node id.
    let (_dir, other) = member_cwd();
    let (_plane, container) = member_plane(&other, None).await;
    let request = member_request(container, &cwd, member_rung("claude", "claude-opus-5"), 3);
    let context = request.planning_pair.as_ref().expect("a member context");
    let labels = kontor_runtime_paseo::wire::planning_pair_member_labels(context);
    assert_eq!(
        labels,
        [
            (
                "kontor.consultation_profile_hash",
                context.profile.definition_hash.as_str()
            ),
            ("kontor.occupancy_generation", "3"),
            ("kontor.placement_hash", context.placement_hash.as_str()),
            ("kontor.serve_profile", "planning_pair_member"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect::<BTreeMap<_, _>>()
    );
    let mut frame = kontor_runtime_paseo::client::PaseoRpc::planning_pair_member_agent_create(
        "request-1".to_owned(),
        WORKSPACE_ID,
        cwd.as_str(),
        &request.model_rung,
        "SEAT A",
        &labels,
        request.prompt.as_str(),
        request.credential.expose_secret(),
    )
    .expect("a Claude member frame is constructible");
    frame.with_planning_pair_member_mcp(&seat);
    let config = &frame.message["config"];
    assert_eq!(config["provider"], "claude");
    assert_eq!(config["modeId"], "default");
    assert_eq!(
        config["mcpServers"]["kontor"]["args"],
        mcp["mcpServers"]["kontor"]["args"]
    );
    assert_eq!(
        config["toolPolicy"]["preapproved"],
        serde_json::json!(
            kontor_core::planning_pair::MEMBER_MCP_TOOLS
                .iter()
                .map(|tool| serde_json::json!({"kind": "mcp", "server": "kontor", "tool": tool}))
                .collect::<Vec<_>>()
        )
    );
    assert_eq!(
        config["providerOptions"]["allowedTools"],
        serde_json::json!(["Read", "Glob", "Grep", "ToolSearch"])
    );
    for denied in [
        "Bash",
        "Write",
        "Edit",
        "NotebookEdit",
        "Agent",
        "Task",
        "Skill",
        "EnterPlanMode",
        "ExitPlanMode",
        "AskUserQuestion",
    ] {
        assert!(
            config["providerOptions"]["disallowedTools"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(denied)),
            "{denied}"
        );
    }
    assert_eq!(frame.message["labels"], serde_json::json!(labels));
    for surface in [
        frame.message.to_string(),
        serde_json::to_string(&mcp).unwrap(),
        serde_json::to_string(&settings).unwrap(),
        format!("{request:?}"),
    ] {
        assert!(
            !surface.contains("planning-pair-member-secret"),
            "{surface}"
        );
    }
    assert_eq!(
        frame.envelope()["message"]["env"]["KONTOR_AUTH"],
        "planning-pair-member-secret",
        "the credential crosses only the frame's secret environment"
    );
    for (provider, model) in [
        ("codex", "gpt-5.6-sol"),
        ("cursor", "grok-4.7"),
        ("opencode", "x"),
    ] {
        assert!(
            matches!(
                kontor_runtime_paseo::client::PaseoRpc::planning_pair_member_agent_create(
                    "request-2".to_owned(),
                    WORKSPACE_ID,
                    cwd.as_str(),
                    &member_rung(provider, model),
                    "SEAT A",
                    &labels,
                    "p",
                    "secret",
                ),
                Err(RuntimeError::PermissionModeUnsupported { .. })
            ),
            "{provider}: no member frame is constructible"
        );
    }
}

/// A member launch is held to its complete frozen context, and an Advisor or
/// Committee launch to having none: a missing, conflicting or foreign context
/// is refused before any plane call, and a valid one is then refused for its
/// route's gap.
#[tokio::test]
async fn a_member_launch_with_a_missing_or_conflicting_context_is_refused_before_any_plane_call() {
    let (_cwd_dir, cwd) = member_cwd();
    let (plane, container) = member_plane(&cwd, None).await;
    let claude = member_rung("claude", "claude-opus-5");
    let base = member_request(container, &cwd, claude, 2);
    let mut cases: Vec<(&str, kontor_runtime::adapter::ConsultationLaunchRequest)> = Vec::new();
    let mut missing = base.clone();
    missing.planning_pair = None;
    cases.push((
        "a planning pair member launch requires its complete frozen context",
        missing,
    ));
    let mut committee = base.clone();
    committee.run_id = ConsultationRunId::Committee(CommitteeRunId::generate());
    cases.push((
        "an Advisor or Committee launch carries no planning pair context",
        committee,
    ));
    let edit = |change: &dyn Fn(&mut kontor_runtime::planning_pair::PlanningPairLaunchContext)| {
        let mut request = base.clone();
        change(request.planning_pair.as_mut().expect("context"));
        request
    };
    cases.push((
        "the planning pair context names another run",
        edit(&|context| context.run_id = PlanningPairRunId::generate()),
    ));
    cases.push((
        "the planning pair context names another member seat",
        edit(&|context| context.seat_binding_id = SeatBindingId::generate()),
    ));
    cases.push((
        "the planning pair context names another member slot",
        edit(&|context| context.slot = PlanningPairSlot::SeatB),
    ));
    cases.push((
        "the planning pair context names no occupancy generation",
        edit(&|context| context.occupancy_generation = 0),
    ));
    cases.push((
        "the planning pair context froze another route",
        edit(&|context| context.route.model = ModelRef("claude-sonnet-5".to_owned())),
    ));
    cases.push((
        "the planning pair context names no actual vendor",
        edit(&|context| context.vendor = "unknown".to_owned()),
    ));
    cases.push((
        "the planning pair context names another member container",
        edit(&|context| context.topology_node_id = node(NODE_B)),
    ));
    cases.push((
        "the member route's provenance is not the frozen placement",
        edit(&|context| context.placement_hash = ContentHash::of(b"another placement")),
    ));
    cases.push((
        "the member launch requests another fleet provenance",
        edit(&|context| context.requested_fleet_provenance.step = 9),
    ));
    for (rule, request) in cases {
        let refused = plane.adapter.launch_consultation(&request).await;
        assert!(
            matches!(&refused, Err(RuntimeError::LaunchNotAdmitted { rule: found }) if *found == rule),
            "{rule}: {refused:?}"
        );
    }
    assert_eq!(
        plane.adapter.launch_consultation(&base).await,
        Err(RuntimeError::PlanningPairMemberSurfaceUnsupported {
            provider: "claude".to_owned(),
            gap: kontor_runtime::planning_pair::MemberSurfaceGap::RestrictionUnacknowledged,
        }),
        "a valid context is then refused for its route"
    );
    assert!(
        plane.daemon.calls().is_empty(),
        "no plane call for any refusal"
    );
}

/// A consultation launch writes its fleet provenance beside the consultation
/// labels and reports what the agent's labels hold; drift refuses the launch.
/// The OpenCode `route_provenance.evidence_hash` label path is untouched: a
/// Codex consultation still carries the read-only marker.
#[tokio::test]
async fn a_consultation_launch_writes_and_reads_back_its_fleet_provenance() {
    let requested = fleet_provenance();
    for drifted in [false, true] {
        let seat_binding_id = SeatBindingId::generate();
        let run_id = ConsultationRunId::Committee(CommitteeRunId::generate());
        let mut agent = v(AGENT);
        agent["agent"]["provider"] = serde_json::json!("codex");
        agent["agent"]["model"] = serde_json::json!("gpt-5.6-sol");
        agent["agent"]["currentModeId"] = serde_json::json!("auto-review");
        let mut labels = with_fleet_labels(
            serde_json::json!({
                "kontor.consultation_run": format!("{}/{}", run_id.family().as_str(), run_id.as_text()),
                "jira.epic": "ASMA-7744", "kontor.project_id": MINI_PROJECT,
                "kontor.seat_binding_id": seat_binding_id.to_string(),
                "kontor.role": "reviewer-a", "kontor.role_slot_id": "reviewer-a",
                "kontor.workspace_id": WORKSPACE_ID, "kontor.worktree": CWD,
                "kontor.read_only": "true",
            }),
            &requested,
        );
        if drifted {
            labels["kontor.fleet.policy_hash"] =
                serde_json::json!(kontor_core::id::ContentHash::of(b"another policy").as_str());
        }
        agent["agent"]["labels"] = labels;
        let recorded = RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("project.list.request", v(PROJECT_LIST))
            .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
            .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE))
            .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
            .answering_rpc(
                "create_agent_request",
                serde_json::json!({"status": "agent_created", "agent": {"id": AGENT_ID}}),
            )
            .answering_rpc("fetch_agent_request", agent);
        let plane = Plane::fresh(recorded);
        plane
            .adapter
            .prepare_project("cmd-consultation-fleet", &project_name())
            .await
            .expect("the epic project is prepared");
        let container = plane
            .adapter
            .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
            .await
            .expect("the consultation container is prepared")
            .snapshot;
        let request = kontor_runtime::adapter::ConsultationLaunchRequest {
            resolved_route: None,
            run_id,
            seat_binding_id,
            role_slot_id: slot("reviewer-a"),
            display_name: name("Reviewer A"),
            container,
            cwd: root(),
            scope: execution_scope(),
            prompt: text("review the change"),
            credential: kontor_runtime::adapter::ScopedSeatCredential::new(
                "consultation-fleet-secret".to_owned(),
            ),
            model_rung: ModelRung {
                provider: ProviderRef("codex".to_owned()),
                model: ModelRef("gpt-5.6-sol".to_owned()),
                effort: None,
            },
            route_provenance:
                kontor_runtime::adapter::ConsultationRouteProvenance::fleet_configuration(
                    requested.policy_hash.clone(),
                ),
            fleet_provenance: Some(requested.clone()),
            context_policy: standard_context_policy(),
            requested_at: at("2026-08-16T09:10:00Z"),
            planning_pair: None,
        };
        let launched = plane.adapter.launch_consultation(&request).await;
        if drifted {
            assert!(
                matches!(launched, Err(RuntimeError::CorrelationFailed)),
                "a drifted fleet label must refuse: {launched:?}"
            );
            continue;
        }
        let outcome = launched.expect("the consultation seat launches");
        assert_eq!(
            outcome.fleet_provenance,
            kontor_runtime::FleetProvenanceObservation::Observed {
                surface: "paseo.agent.labels".to_owned(),
                provenance: requested.clone(),
            }
        );
        let sent = plane.daemon.sent_messages("create_agent_request");
        assert_eq!(sent[0]["labels"]["kontor.read_only"], "true");
        assert_eq!(
            sent[0]["labels"]["kontor.fleet.policy_hash"],
            requested.policy_hash.as_str()
        );
    }
}

/// Synthetic exact allowance for a positive runtime contract; never a profile-only grant.
fn consultation_permission_policy(provider: &str, rung: &ModelRung) -> kontor_fleet::FleetSnapshot {
    let efforts: Vec<_> = rung
        .effort
        .map(|effort| effort.as_str())
        .into_iter()
        .collect();
    let model = rung.effort.map_or_else(
        || "review".to_owned(),
        |effort| format!("review@{}", effort.as_str()),
    );
    let document = serde_json::json!({
        "schema_version":2,
        "domains":{"review":{"provider":provider,"accounts":[rung.provider.0]}},
        "models":{"review":{"domain":"review","id":rung.model.0,"vendor":"example","efforts":efforts,"permission_eligible":true}},
        "chains":{"review":[[model]]},"bindings":{},
        "consultation_permissions":[{"account":rung.provider.0,"model":"review","effort":rung.effort.map(|effort| effort.as_str()),"mode":"plan"}],
    });
    kontor_fleet::FleetSnapshot::parse_policy(&document.to_string()).unwrap()
}

/// A consultation on a per-service OpenCode alias is launched as OpenCode:
/// it carries the operator-accepted fallback marker with the route provenance
/// hash and no read-only marker. Its retire check reads exactly that pair
/// (see `an_opencode_alias_consultation_retires_with_its_fallback_marker`),
/// so labelling the alias like a non-OpenCode provider would make its launch
/// and retirement disagree.
#[tokio::test]
async fn an_opencode_alias_consultation_launches_with_its_fallback_marker() {
    let rung = ModelRung {
        provider: ProviderRef("opencode-zai".to_owned()),
        model: ModelRef("zai-coding-plan/glm-5.3".to_owned()),
        effort: None,
    };
    let policy = consultation_permission_policy("opencode", &rung);
    let mut requested = fleet_provenance();
    requested.policy_hash = policy.hash().clone();
    let mut provenance = kontor_runtime::adapter::ConsultationRouteProvenance::fleet_configuration(
        policy.hash().clone(),
    );
    provenance.fleet_permissions = Some(policy.consultation_permissions());
    let seat_binding_id = SeatBindingId::generate();
    let run_id = ConsultationRunId::Committee(CommitteeRunId::generate());
    let mut agent = v(AGENT);
    agent["agent"]["provider"] = serde_json::json!("opencode-zai");
    agent["agent"]["model"] = serde_json::json!("zai-coding-plan/glm-5.3");
    agent["agent"]["currentModeId"] = serde_json::json!("plan");
    agent["agent"]["labels"] = with_fleet_labels(
        serde_json::json!({
            "kontor.consultation_run": format!("{}/{}", run_id.family().as_str(), run_id.as_text()),
            "jira.epic": "ASMA-7744", "kontor.project_id": MINI_PROJECT,
            "kontor.seat_binding_id": seat_binding_id.to_string(),
            "kontor.role": "reviewer-a", "kontor.role_slot_id": "reviewer-a",
            "kontor.workspace_id": WORKSPACE_ID, "kontor.worktree": CWD,
            "kontor.operator_accepted_fallback": requested.policy_hash.as_str(),
        }),
        &requested,
    );
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(&any_workspace_create(), CLI_WORKSPACE_CREATED)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .then_answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_EMPTY))
        .answering_rpc("fetch_workspaces_request", v(WORKSPACE_LIST_NODE))
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
        .answering_rpc(
            "create_agent_request",
            serde_json::json!({"status": "agent_created", "agent": {"id": AGENT_ID}}),
        )
        .answering_rpc("fetch_agent_request", agent);
    let plane = Plane::fresh(recorded);
    plane
        .adapter
        .prepare_project("cmd-consultation-opencode-alias", &project_name())
        .await
        .expect("the epic project is prepared");
    let container = plane
        .adapter
        .prepare_container(&child_request(node(NODE_A), Some(bound_root(node(NODE_B)))))
        .await
        .expect("the consultation container is prepared")
        .snapshot;
    let request = kontor_runtime::adapter::ConsultationLaunchRequest {
        resolved_route: None,
        run_id,
        seat_binding_id,
        role_slot_id: slot("reviewer-a"),
        display_name: name("Reviewer A"),
        container,
        cwd: root(),
        scope: execution_scope(),
        prompt: text("review the change"),
        credential: kontor_runtime::adapter::ScopedSeatCredential::new(
            "consultation-opencode-alias-secret".to_owned(),
        ),
        model_rung: ModelRung {
            provider: ProviderRef("opencode-zai".to_owned()),
            model: ModelRef("zai-coding-plan/glm-5.3".to_owned()),
            effort: None,
        },
        route_provenance: provenance,
        fleet_provenance: Some(requested.clone()),
        context_policy: standard_context_policy(),
        requested_at: at("2026-08-16T09:10:00Z"),
        planning_pair: None,
    };
    plane
        .adapter
        .launch_consultation(&request)
        .await
        .expect("an OpenCode alias is a supported consultation route");
    let sent = plane.daemon.sent_messages("create_agent_request");
    assert_eq!(
        sent[0]["labels"][label::OPERATOR_ACCEPTED_FALLBACK],
        requested.policy_hash.as_str(),
        "the alias carries the fallback hash its retire check demands"
    );
    assert!(
        sent[0]["labels"].get(label::READ_ONLY).is_none(),
        "an OpenCode alias must never be labelled read-only: {:?}",
        sent[0]["labels"]
    );
}

/// The workspace of a durable desk: a local directory under the desk's own
/// native project, as the daemon materializes it (ASMA-8450).
fn desk_workspace_listing() -> serde_json::Value {
    let mut listing = workspace_list_of_kind("directory");
    listing["entries"][0]["name"] = serde_json::json!("DWS · PR REVIEW");
    listing["entries"][0]["title"] = serde_json::json!("DWS · PR REVIEW");
    listing
}

/// A plane restarted with nothing prepared, whose desk workspace the daemon
/// re-proves by exact id before it launches a desk seat, as
/// `prove_existing_bound_container` does.
async fn desk_plane(recorded: RecordedPaseo) -> (Plane, ContainerBindingSnapshot) {
    let plane = Plane::fresh(recorded);
    let binding = bound_container_binding();
    plane
        .adapter
        .inspect_container(&ContainerInspectRequest {
            binding: binding.clone(),
            native_parent: Some(bound_root(node(NODE_B)).identity),
            scope: None,
            epic_container: false,
            requested_at: at("2026-08-16T09:05:00Z"),
        })
        .await
        .expect("the desk workspace is proved");
    let container = plane
        .adapter
        .container_binding(binding.topology_node_id)
        .expect("a proved inspection rehydrates");
    (plane, container)
}

fn desk_seat_launch(
    seat_binding_id: SeatBindingId,
    container: ContainerBindingSnapshot,
    project: NativeRuntimeIdentity,
) -> HostedSeatLaunchRequest {
    HostedSeatLaunchRequest {
        resolved_route: None,
        seat_binding_id,
        role_slot_id: slot("general"),
        display_name: name("LSA • GENERAL"),
        container,
        cwd: root(),
        scope: HostedSeatScope::Desk { project },
        prompt: text("Durable LSA • GENERAL seat of desk pr-review. It belongs to no epic."),
        role_prompt: None,
        credential: kontor_runtime::adapter::ScopedSeatCredential::new(
            "kontor-seat-v2.test.1.redacted".to_owned(),
        ),
        fenced_predecessor_native_ids: Vec::new(),
        model_rung: model_rung(),
        fleet_provenance: None,
        autonomy: SeatAutonomy::standard(),
        context_policy: standard_context_policy(),
        requested_at: at("2026-08-16T09:10:00Z"),
    }
}

/// A durable desk seat belongs to no epic (ASMA-8451). Its launch is the
/// hosted-seat launch, placed in the desk's exact persisted native project
/// read back by id: it carries the seat's correlation labels and no epic or
/// mini-project label, and it files nothing in the epic-keyed project ledger.
#[tokio::test]
async fn a_desk_seat_launches_in_its_desk_project_and_names_no_epic() {
    let seat_binding_id = SeatBindingId::generate();
    let desk_labels = serde_json::json!({
        label::SEAT_BINDING: seat_binding_id.to_string(),
        label::HOSTED_SEAT: "true",
        label::ROLE: "general",
        label::ROLE_SLOT: "general",
        label::WORKSPACE_ID: WORKSPACE_ID,
        label::WORKTREE: CWD,
    });
    let mut agent = v(AGENT);
    agent["agent"]["title"] = serde_json::json!("LSA • GENERAL");
    agent["agent"]["labels"] = desk_labels.clone();
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", desk_workspace_listing())
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
        .answering_rpc(
            "create_agent_request",
            serde_json::json!({"status": "agent_created", "agent": {"id": AGENT_ID}}),
        )
        .answering_rpc("fetch_agent_request", agent);
    let (plane, container) = desk_plane(recorded).await;

    let outcome = plane
        .adapter
        .launch_hosted_seat(&desk_seat_launch(
            seat_binding_id,
            container,
            bound_root(node(NODE_B)).identity,
        ))
        .await
        .expect("the desk seat launches in its desk project");

    assert!(outcome.created);
    assert_eq!(outcome.identity.native_id.as_str(), AGENT_ID);
    let sent = plane.daemon.sent_messages("create_agent_request");
    let [create] = sent.as_slice() else {
        panic!("exactly one create was sent: {sent:?}")
    };
    assert_eq!(create["workspaceId"], WORKSPACE_ID);
    assert_eq!(
        create["labels"], desk_labels,
        "a desk seat carries exactly its seat labels and no epic"
    );
    // The duplicate-launch census asked for this binding alone.
    let census = plane.daemon.sent_messages("fetch_agents_request");
    assert_eq!(
        census[0]["filter"]["labels"],
        serde_json::json!({label::SEAT_BINDING: seat_binding_id.to_string()})
    );
    assert!(
        plane.adapter.project_binding().is_none(),
        "the desk project is filed under no epic"
    );
}

/// An epic's desk Adam is placed exactly like a durable desk seat (ASMA-8452,
/// launch ruling (a)): in the desk's own native project, carrying its
/// role-led title and its seat labels and no epic or mini-project label. The
/// epic is named only by the title's key and by the daemon's logical subject,
/// and nothing is filed in the epic-keyed project ledger.
#[tokio::test]
async fn an_epic_desk_adam_launches_in_the_desk_project_and_names_no_epic() {
    let seat_binding_id = SeatBindingId::generate();
    let title = "LSA • ASMA-8449 • kontord durable desks";
    let adam_labels = serde_json::json!({
        label::SEAT_BINDING: seat_binding_id.to_string(),
        label::HOSTED_SEAT: "true",
        label::ROLE: "lsa",
        label::ROLE_SLOT: "lsa",
        label::WORKSPACE_ID: WORKSPACE_ID,
        label::WORKTREE: CWD,
    });
    let mut agent = v(AGENT);
    agent["agent"]["title"] = serde_json::json!(title);
    agent["agent"]["labels"] = adam_labels.clone();
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", desk_workspace_listing())
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
        .answering_rpc(
            "create_agent_request",
            serde_json::json!({"status": "agent_created", "agent": {"id": AGENT_ID}}),
        )
        .answering_rpc("fetch_agent_request", agent);
    let (plane, container) = desk_plane(recorded).await;
    let request = HostedSeatLaunchRequest {
        resolved_route: None,
        role_slot_id: slot("lsa"),
        display_name: name(title),
        prompt: text(
            "Core Team LSA seat of epic ASMA-8449, led from desk adam. Continue only work authorized through Kontor.",
        ),
        ..desk_seat_launch(
            seat_binding_id,
            container,
            bound_root(node(NODE_B)).identity,
        )
    };

    let outcome = plane
        .adapter
        .launch_hosted_seat(&request)
        .await
        .expect("the desk Adam launches in its desk project");

    assert!(outcome.created);
    let sent = plane.daemon.sent_messages("create_agent_request");
    let [create] = sent.as_slice() else {
        panic!("exactly one create was sent: {sent:?}")
    };
    assert_eq!(create["workspaceId"], WORKSPACE_ID);
    assert_eq!(
        create["labels"], adam_labels,
        "a desk Adam carries exactly its seat labels and no epic"
    );
    assert!(
        plane.adapter.project_binding().is_none(),
        "nothing is filed in the epic-keyed project ledger"
    );
}

/// A desk Adam's claim (ASMA-8452) finds its claimant where its launch would
/// place it: in the desk's own native project, read back by id, never through
/// the epic-keyed project ledger, which holds nothing for its epic. The
/// claimant takes the seat's title and labels and no epic or mini-project
/// label, and the ledger stays empty.
#[tokio::test]
async fn a_desk_adam_claim_resolves_the_desk_project_and_names_no_epic() {
    let seat_binding_id = SeatBindingId::generate();
    let title = "LSA • ASMA-8449 • kontord durable desks";
    let adam_labels = [
        (label::SEAT_BINDING.to_owned(), seat_binding_id.to_string()),
        (label::HOSTED_SEAT.to_owned(), "true".to_owned()),
        (label::ROLE.to_owned(), "lsa".to_owned()),
        (label::ROLE_SLOT.to_owned(), "lsa".to_owned()),
        (label::WORKSPACE_ID.to_owned(), WORKSPACE_ID.to_owned()),
        (label::WORKTREE.to_owned(), CWD.to_owned()),
    ]
    .into_iter()
    .collect::<BTreeMap<_, _>>();
    let mut claimant_before = v(AGENT);
    claimant_before["agent"]["title"] = serde_json::json!("hand-started LSA");
    claimant_before["agent"]["labels"] = serde_json::json!({});
    let mut claimant_after = claimant_before.clone();
    claimant_after["agent"]["title"] = serde_json::json!(title);
    claimant_after["agent"]["labels"] = serde_json::to_value(&adam_labels).expect("labels");
    let listing = |claimant: &serde_json::Value| {
        serde_json::json!({
            "requestId": "req-fixture",
            "entries": [
                { "agent": claimant["agent"].clone(), "project": claimant["project"].clone() }
            ],
            "pageInfo": { "nextCursor": null, "prevCursor": null, "hasMore": false }
        })
    };
    let recorded = RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .answering(
            &PaseoCommand::agent_update(AGENT_ID, Some(title), &adam_labels),
            r#"{"agentId":"agt_implement"}"#,
        )
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", desk_workspace_listing())
        .then_answering_rpc("fetch_agent_request", claimant_before.clone())
        .then_answering_rpc("fetch_agent_request", claimant_before.clone())
        .answering_rpc("fetch_agent_request", claimant_after.clone())
        .then_answering_rpc("fetch_agents_request", listing(&claimant_before))
        .then_answering_rpc("fetch_agents_request", listing(&claimant_before))
        .answering_rpc("fetch_agents_request", listing(&claimant_after));
    let (plane, _) = desk_plane(recorded).await;
    let request = HostedSeatClaimRequest {
        resolved_route: None,
        seat_binding_id,
        role_slot_id: slot("lsa"),
        display_name: name(title),
        container_native_id: external(WORKSPACE_ID),
        cwd: root(),
        scope: HostedSeatScope::Desk {
            project: bound_root(node(NODE_B)).identity,
        },
        claimant_native_id: external(AGENT_ID),
        expected_claimant_provider_session_id: None,
        expected_predecessor: None,
        requested_at: at("2026-10-11T09:00:00Z"),
    };

    // The epic's placement cannot resolve the claim: no epic project exists.
    let through_the_epic = plane
        .adapter
        .preview_hosted_seat_claim(&HostedSeatClaimRequest {
            resolved_route: None,
            scope: HostedSeatScope::Epic(epic_execution_scope()),
            ..request.clone()
        })
        .await
        .expect_err("the epic ledger holds no project for a desk Adam");
    assert!(
        matches!(through_the_epic, RuntimeError::WorkspaceMismatch { .. }),
        "{through_the_epic:?}"
    );

    let preview = plane
        .adapter
        .preview_hosted_seat_claim(&request)
        .await
        .expect("the claimant is found in the desk workspace");
    assert_eq!(preview.identity.native_id.as_str(), AGENT_ID);
    assert!(!preview.already_claimed);
    assert!(preview.title_conflicts.is_empty());

    let mut apply = request;
    apply.expected_claimant_provider_session_id = preview.provider_session_id.clone();
    let outcome = plane
        .adapter
        .claim_hosted_seat(&apply)
        .await
        .expect("the desk Adam claim is applied and re-read");
    assert!(outcome.changed);
    assert!(outcome.claim.already_claimed);
    assert_eq!(outcome.claim.identity, preview.identity);
    // The only write is the claimant's title and its exact desk labels.
    assert_eq!(plane.daemon.count("agent update agt_implement"), 1);
    assert_eq!(plane.daemon.count("agent archive"), 0);
    assert!(
        plane.adapter.project_binding().is_none(),
        "nothing is filed in the epic-keyed project ledger"
    );
}

/// The desk project is the exact persisted parent or nothing. A parent from
/// another runtime, host or generation, or one Paseo no longer holds, is
/// refused before any agent is created.
#[tokio::test]
async fn a_desk_seat_with_a_stale_or_unknown_parent_is_refused_before_any_effect() {
    let current = bound_root(node(NODE_B)).identity;
    let stale = [
        NativeRuntimeIdentity {
            runtime_kind: RuntimeKindKey::parse("other.agent").expect("a runtime kind"),
            ..current.clone()
        },
        NativeRuntimeIdentity {
            host: name("another-host"),
            ..current.clone()
        },
        NativeRuntimeIdentity {
            generation: 2,
            ..current.clone()
        },
    ];
    for parent in stale {
        let (plane, container) = desk_plane(restarted_plane_recording()).await;
        let refused = plane
            .adapter
            .launch_hosted_seat(&desk_seat_launch(
                SeatBindingId::generate(),
                container,
                parent.clone(),
            ))
            .await
            .expect_err("a stale desk parent");
        assert!(
            matches!(refused, RuntimeError::StaleBinding { .. }),
            "{parent:?}: {refused:?}"
        );
        assert!(plane.daemon.mutations().is_empty(), "{parent:?}");
        assert_eq!(plane.daemon.count("rpc create_agent_request"), 0);
    }
    let (plane, container) = desk_plane(restarted_plane_recording()).await;
    let refused = plane
        .adapter
        .launch_hosted_seat(&desk_seat_launch(
            SeatBindingId::generate(),
            container,
            NativeRuntimeIdentity {
                native_id: external("prj_gone"),
                ..current
            },
        ))
        .await
        .expect_err("a desk project Paseo does not hold");
    assert!(
        matches!(refused, RuntimeError::Transport { .. }),
        "{refused:?}"
    );
    assert!(plane.daemon.mutations().is_empty());
}

fn restarted_plane_recording() -> RecordedPaseo {
    RecordedPaseo::new()
        .answering(&PaseoCommand::version(), VERSION)
        .announcing(&v(SERVER_INFO))
        .answering_rpc("project.list.request", v(PROJECT_LIST))
        .answering_rpc("fetch_workspaces_request", desk_workspace_listing())
        .answering_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY))
}

fn census_entry(id: &str, binding: &str, status: &str) -> serde_json::Value {
    let mut agent = v(AGENT)["agent"].clone();
    agent["id"] = serde_json::json!(id);
    agent["status"] = serde_json::json!(status);
    agent["labels"] = serde_json::json!({label::SEAT_BINDING: binding});
    serde_json::json!({"agent": agent})
}

/// A desk seat census is read-only and authoritative: every native whose
/// binding label is exactly this seat's, archived ones included, each with
/// what it is doing. A native the directory returns under another binding is
/// not a carrier (ASMA-8451).
#[tokio::test]
async fn a_desk_seat_census_reports_every_exact_carrier_archived_included() {
    let binding = SeatBindingId::generate();
    let other = SeatBindingId::generate();
    let ours = binding.to_string();
    let mut waiting = census_entry("agt_waiting", &ours, "idle");
    waiting["agent"]["pendingPermissions"] = serde_json::json!([{
        "id": "perm_1",
        "provider": "claude",
        "name": "synthetic name",
        "kind": "tool",
        "title": "synthetic title"
    }]);
    let mut archived = census_entry("agt_archived", &ours, "closed");
    archived["agent"]["archivedAt"] = serde_json::json!("2026-08-16T09:00:00.000Z");
    let mut listing = v(AGENT_LIST_EMPTY);
    listing["entries"] = serde_json::json!([
        census_entry("agt_idle", &ours, "idle"),
        census_entry("agt_running", &ours, "running"),
        census_entry("agt_starting", &ours, "initializing"),
        waiting,
        census_entry("agt_closed", &ours, "closed"),
        census_entry("agt_errored", &ours, "error"),
        archived,
        census_entry("agt_elsewhere", &other.to_string(), "idle"),
    ]);
    let plane = Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("fetch_agents_request", listing),
    );

    let census = plane
        .adapter
        .census_hosted_seat(&kontor_runtime::durable_seat::HostedSeatCensusRequest {
            seat_binding_id: binding,
            requested_at: at("2026-08-16T09:10:00Z"),
        })
        .await
        .expect("the census is answered");

    use kontor_core::durable_seat::{DurableSeatActivity as A, DurableSeatCarrier};
    let carrier = |id: &str, archived: bool, activity: A| DurableSeatCarrier {
        native_id: external(id),
        archived,
        activity,
    };
    assert_eq!(
        census.carriers,
        vec![
            carrier("agt_idle", false, A::Idle),
            carrier("agt_running", false, A::Working),
            carrier("agt_starting", false, A::Working),
            carrier("agt_waiting", false, A::AwaitingPermission),
            carrier("agt_closed", false, A::Errored),
            carrier("agt_errored", false, A::Errored),
            carrier("agt_archived", true, A::Errored),
        ]
    );
    assert_eq!(census.observed_at, at("2026-08-16T09:10:00Z"));
    let sent = plane.daemon.sent_messages("fetch_agents_request");
    let [request] = sent.as_slice() else {
        panic!("exactly one page was read: {sent:?}")
    };
    assert_eq!(
        request["filter"],
        serde_json::json!({"includeArchived": true, "labels": {label::SEAT_BINDING: ours}})
    );
    assert!(
        plane.daemon.mutations().is_empty(),
        "a census changes nothing"
    );
}

/// A census that cannot be completed is refused, never answered empty: an
/// empty census is what licenses a restart.
#[tokio::test]
async fn an_incomplete_desk_seat_census_is_refused_rather_than_empty() {
    let mut truncated = v(AGENT_LIST_EMPTY);
    truncated["pageInfo"]["hasMore"] = serde_json::json!(true);
    let plane = Plane::fresh(
        RecordedPaseo::new()
            .answering(&PaseoCommand::version(), VERSION)
            .announcing(&v(SERVER_INFO))
            .answering_rpc("fetch_agents_request", truncated),
    );
    let refused = plane
        .adapter
        .census_hosted_seat(&kontor_runtime::durable_seat::HostedSeatCensusRequest {
            seat_binding_id: SeatBindingId::generate(),
            requested_at: at("2026-08-16T09:10:00Z"),
        })
        .await
        .expect_err("a page that promises more but names no cursor");
    assert!(
        matches!(refused, RuntimeError::Transport { .. }),
        "{refused:?}"
    );
}
