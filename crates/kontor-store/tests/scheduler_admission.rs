//! Durable admission and lease mechanics, against a real file-backed database.
//!
//! The pass in `kontor-scheduler` is proved pure by its own suite. This one
//! proves what a decision *does*: that a run, a lease, a launch intent and the
//! decision itself become durable together or not at all, that two schedulers
//! cannot both admit one task, and that a lease is a claim on a place rather than
//! a statement about work.
//!
//! Every test uses a file-backed store, because the properties under test are
//! properties of a database with indexes, triggers and a write lock — an
//! `:memory:` database would prove nothing about the exclusion that stops a
//! second admission.
//!
//! The mutants this suite exists to kill:
//!
//! * an admission that writes the run before it proves the lease is free, so a
//!   refused admission leaves a queued run behind;
//! * a lease conflict checked in Rust only, so a caller that bypassed the store's
//!   own function gets the overlap anyway;
//! * project-local module contention, which is the collision the v1 index could
//!   not see;
//! * a replayed admission that queues a second run, a second lease or a second
//!   launch;
//! * classifying an open TeamRun by its children, so a stranded envelope admits
//!   a duplicate replacement;
//! * an expired lease that concludes something about the run that held it;
//! * a stale holder that can still renew or release after its token advanced;
//! * a capacity ceiling trusted from the snapshot rather than recounted.

mod support;

use std::collections::{BTreeMap, BTreeSet};

use kontor_core::DomainError;
use kontor_core::calendar::{ExecutionAuthorization, TimeRange, WorkScope};
use kontor_core::id::{
    AccountProfileId, AgentRunId, AggregateRevision, CanonicalDocument, CommandReceiptId,
    ContentHash, CurrencyCode, ExecutionAuthorizationId, ExternalId, ExternalName, IdempotencyKey,
    MiniProjectId, ModuleKey, Money, ProjectId, ResourceLeaseId, RuntimeBindingId, RuntimeKindKey,
    SCHEMA_VERSION, SpecVersion, TaskId, TaskWorkflowId, TeamRunId, TeamTemplateId, Timestamp,
    parse_utc_timestamp,
};
use kontor_core::receipt::{AggregateRef, CommandKind};
use kontor_core::repository::{
    CalendarRepository, CommandRepository, CredentialReference, CredentialReferenceKind,
    NewAbandonReceipt, NewAccountProfile, NewAgentRun, NewCommandIntent, NewMiniProject,
    NewProject, NewTask, NewTeamRun, ProjectRepository, RepositoryError, RunClosure, RunRepository,
    SpecRepository, TeamRunClosure,
};
use kontor_core::spec::{
    BudgetBounds, HoldLiftCondition, HoldReasonCode, RoleAuthority, TeamRunSnapshot,
    TeamTemplateRevision,
};
use kontor_core::state::{
    DesiredRunState, RunLifecycle, TaskState, TeamEvidenceSource, TeamTerminalEvidence,
    TerminalEvidence, TerminalEvidenceSource, TerminalOutcome,
};
use kontor_scheduler::model::{AuthorizationBudget, AuthorizationEvidence, covering_authority};
use kontor_scheduler::{
    AdmissionEventId, AdmittedCandidate, CalendarAdmission, CapacityConfig, CapacityLimitKind,
    CapacitySnapshot, OrderingInputs, RejectionCode, RejectionEvidence,
};
use kontor_store::{
    AdmissionCommit, AdmissionOutcome, AdmissionScanKey, AuthorizationRevocation, LeaseEventKind,
    LeaseRelease, LeaseRenewal, NewHoldTerms, RecordedRejection, SqliteStore,
};
use rusqlite::Connection;
use rusqlite::types::Value;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

fn at(text: &str) -> Timestamp {
    parse_utc_timestamp(text).expect("a canonical UTC fixture timestamp")
}

fn now() -> Timestamp {
    at("2026-08-12T09:00:00Z")
}

fn later(seconds: i64) -> Timestamp {
    now() + jiff::SignedDuration::from_secs(seconds)
}

fn name(text: &str) -> ExternalName {
    ExternalName::parse(text).expect("a valid external name")
}

fn module(text: &str) -> ModuleKey {
    ModuleKey::parse(text).expect("a valid module key")
}

fn role(text: &str) -> kontor_core::id::RoleKey {
    kontor_core::id::RoleKey::parse(text).expect("a valid role key")
}

fn runtime_kind() -> RuntimeKindKey {
    RuntimeKindKey::parse("sa.runtime").expect("a valid runtime key")
}

fn document(marker: &str) -> CanonicalDocument {
    CanonicalDocument::from_value(&serde_json::json!({
        "schema_version": 1,
        "marker": marker,
    }))
    .expect("a canonical document")
}

fn recovery_document(admitted: &AdmittedCandidate) -> CanonicalDocument {
    CanonicalDocument::from_value(&serde_json::json!({
        "schema_version": 1,
        "admitted": admitted,
    }))
    .expect("recovery evidence")
}

/// Ceilings wide enough that only a test that narrows one sees a capacity refusal.
fn wide_capacity() -> CapacityConfig {
    CapacityConfig {
        global_max_in_flight: 50,
        project_max_in_flight: 50,
        mission_max_in_flight: 50,
        account_max_in_flight: 50,
        provider_max_in_flight: 50,
        runtime_max_in_flight: 50,
        adaptive: kontor_scheduler::AdaptiveWindowConfig {
            initial: 50,
            floor: 1,
            ceiling: 50,
            growth_step: 1,
        },
        // These fixtures exercise the in-flight ceilings. `None` is what a realm
        // that declared no headroom policy holds, so they judge what they did
        // before.
        headroom: None,
    }
}

struct Harness {
    _directory: TempDir,
    store: SqliteStore,
}

/// One project's worth of the graph an admission needs above it.
struct Scope {
    project: ProjectId,
    mission: MiniProjectId,
    account: AccountProfileId,
    template: TeamTemplateRevision,
    authorization: ExecutionAuthorizationId,
}

/// The local receipt and the grant are distinct durable rows even in a fixture.
struct FixtureGrant {
    id: ExecutionAuthorizationId,
    scope: WorkScope,
    budget: BudgetBounds,
    end: Timestamp,
    intent: CanonicalDocument,
}

impl FixtureGrant {
    fn omitted(id: ExecutionAuthorizationId, scope: WorkScope) -> Self {
        Self {
            id,
            scope,
            budget: BudgetBounds::unconstrained(),
            end: at("2026-08-13T00:00:00Z"),
            intent: CanonicalDocument::from_value(&serde_json::json!({
                "schema_version": 1,
                "operation": "execution_arm",
                "budget": null,
                "budget_omission_version": 1,
            }))
            .expect("the fixture proves omitted budget"),
        }
    }

    fn record(&self, store: &SqliteStore, owner: &Scope, label: &str) {
        let capability_receipt = CommandReceiptId::generate();
        store
            .record_intent(&NewCommandIntent {
                project_id: owner.project,
                receipt_id: capability_receipt,
                idempotency_key: IdempotencyKey::parse(&format!("{label}-authorize"))
                    .expect("a valid key"),
                kind: CommandKind::AuthorizeExecution,
                target: self.scope.aggregate(owner.project),
                target_revision: AggregateRevision::INITIAL,
                intent: self.intent.clone(),
                payload: document("authorize-payload"),
                desired: None,
                not_before: now(),
                created_at: now(),
            })
            .expect("the capability receipt is recorded");

        store
            .insert_authorization(&ExecutionAuthorization {
                id: self.id,
                project_id: owner.project,
                scope: self.scope,
                selected_tasks: Vec::new(),
                allowed_start: TimeRange {
                    start: at("2026-08-12T00:00:00Z"),
                    end: self.end,
                },
                max_concurrency: 50,
                budget: self.budget,
                created_by: owner.account,
                capability_receipt,
                created_at: now(),
            })
            .expect("the authorization is stored");
    }
}

impl Harness {
    fn new() -> Self {
        let directory = support::state_root();
        let store =
            SqliteStore::open(&directory.path().join("kontor.db")).expect("the store opens");
        Self {
            _directory: directory,
            store,
        }
    }

    fn reopen(self) -> Self {
        let Self { _directory, store } = self;
        drop(store);
        let store = SqliteStore::open(&_directory.path().join("kontor.db"))
            .expect("the disposable store reopens");
        Self { _directory, store }
    }

    fn raw(&self) -> Connection {
        let connection = Connection::open(self._directory.path().join("kontor.db"))
            .expect("a raw connection opens");
        connection
            .pragma_update(None, "foreign_keys", true)
            .expect("foreign keys can be enabled");
        connection
    }

    /// A project with a goal, an account, a team template and an authorization
    /// that arms every task in it.
    fn scope(&self, label: &str) -> Scope {
        let scope = self.unarmed_scope(label);
        FixtureGrant::omitted(scope.authorization, WorkScope::Project).record(
            &self.store,
            &scope,
            label,
        );
        scope
    }

    fn unarmed_scope(&self, label: &str) -> Scope {
        self.unarmed_scope_with_ids(label, ProjectId::generate(), None)
    }

    fn unarmed_scope_with_ids(
        &self,
        label: &str,
        project: ProjectId,
        authorization: Option<ExecutionAuthorizationId>,
    ) -> Scope {
        self.store
            .create_project(&NewProject {
                id: project,
                name: name(label),
                root_path: name(&format!("/tmp/{label}")),
                created_at: now(),
            })
            .expect("a project is created");

        let mission = MiniProjectId::generate();
        self.store
            .create_mini_project(&NewMiniProject {
                id: mission,
                project_id: project,
                name: name(&format!("{label} goal")),
                created_at: now(),
            })
            .expect("a goal is created");

        let account = AccountProfileId::generate();
        self.store
            .create_account_profile(&NewAccountProfile {
                id: account,
                project_id: project,
                label: name(&format!("{label} account")),
                external_account_id: None,
                harness: runtime_kind(),
                credential_ref: CredentialReference {
                    kind: CredentialReferenceKind::ConfigHome,
                    alias: kontor_core::id::CredentialAlias::parse("sa-alpha")
                        .expect("a valid alias"),
                },
                environment: document("environment"),
                routing: document("routing"),
                capability: document("capability"),
                provider_identity: None,
                enabled: true,
                created_at: now(),
            })
            .expect("an account profile is created");

        let template = TeamTemplateRevision {
            template_id: TeamTemplateId::generate(),
            version: SpecVersion::FIRST,
            name: name(&format!("{label} team")),
            definition: document("team"),
            role_authority: vec![RoleAuthority {
                role: role("sa.maker"),
                may_evaluate: Vec::new(),
                may_waive: Vec::new(),
            }],
        };
        self.store
            .insert_team_template(project, &template)
            .expect("the template is stored");

        Scope {
            project,
            mission,
            account,
            template,
            authorization: authorization.unwrap_or_else(ExecutionAuthorizationId::generate),
        }
    }

    fn task(&self, scope: &Scope, title: &str, state: TaskState) -> TaskId {
        self.task_with_id(scope, title, state, TaskId::generate())
    }

    fn task_with_id(&self, scope: &Scope, title: &str, state: TaskState, task: TaskId) -> TaskId {
        self.store
            .create_task(&NewTask {
                id: task,
                project_id: scope.project,
                mini_project_id: Some(scope.mission),
                title: name(title),
                module: None,
                state,
                created_at: now(),
            })
            .expect("a task is created");
        task
    }

    /// A decision in its admitted shape, as the pass would have produced it.
    fn admitted(
        &self,
        scope: &Scope,
        task: TaskId,
        module_key: Option<ModuleKey>,
        worktree: Option<ExternalName>,
    ) -> AdmittedCandidate {
        AdmittedCandidate {
            project_id: scope.project,
            task_id: task,
            revision: AggregateRevision::INITIAL,
            workflow_id: TaskWorkflowId::generate(),
            ordering: OrderingInputs {
                priority: 500,
                created_at: now(),
                task_id: task,
            },
            capacity: CapacitySnapshot {
                remaining: [(CapacityLimitKind::Global, 50)].into_iter().collect(),
                effective: 50,
                binding: CapacityLimitKind::Global,
            },
            module: module_key,
            changed_modules: BTreeSet::new(),
            worktree,
            authorization_id: Some(scope.authorization),
            calendar: CalendarAdmission::unrestricted(),
            account_profile_id: Some(scope.account),
            runtime_kind: runtime_kind(),
            runtime_generation: 7,
            intake_receipt_id: None,
            placement_attestation_digest: None,
        }
    }
}

/// The mutable ids one admission mints, kept together so a replay can reuse the
/// launch key while everything else is fresh.
struct Parts {
    team_run: TeamRunId,
    agent_run: AgentRunId,
    receipt: CommandReceiptId,
    launch_key: IdempotencyKey,
    admission: AdmissionEventId,
    module_lease: ResourceLeaseId,
    worktree_lease: ResourceLeaseId,
}

impl Parts {
    fn new(label: &str) -> Self {
        Self {
            team_run: TeamRunId::generate(),
            agent_run: AgentRunId::generate(),
            receipt: CommandReceiptId::generate(),
            launch_key: IdempotencyKey::parse(&format!("launch-{label}")).expect("a valid key"),
            admission: AdmissionEventId::generate(),
            module_lease: ResourceLeaseId::generate(),
            worktree_lease: ResourceLeaseId::generate(),
        }
    }
}

/// Assemble the commit request the way a daemon would.
fn commit<'a>(
    scope: &Scope,
    admitted: &'a AdmittedCandidate,
    peers: &'a BTreeSet<TaskId>,
    parts: &Parts,
    template: &TeamTemplateRevision,
    decided_at: Timestamp,
) -> AdmissionCommit<'a> {
    AdmissionCommit {
        admitted,
        serializes_with: peers,
        capacity: wide_capacity(),
        team_run: NewTeamRun {
            id: parts.team_run,
            project_id: scope.project,
            task_id: admitted.task_id,
            snapshot: TeamRunSnapshot::from_revision(template, SCHEMA_VERSION),
            created_at: decided_at,
        },
        agent_run: NewAgentRun {
            id: parts.agent_run,
            project_id: scope.project,
            team_run_id: parts.team_run,
            parent_agent_run_id: None,
            role: role("sa.maker"),
            account_profile_id: admitted.account_profile_id,
            binding: None,
            created_at: decided_at,
        },
        launch: NewCommandIntent {
            project_id: scope.project,
            receipt_id: parts.receipt,
            idempotency_key: parts.launch_key.clone(),
            kind: CommandKind::LaunchRun,
            target: AggregateRef::AgentRun {
                agent_run_id: parts.agent_run,
            },
            target_revision: AggregateRevision::INITIAL,
            intent: document("launch-intent"),
            payload: document("launch-payload"),
            desired: Some(DesiredRunState::RunRequested),
            not_before: decided_at,
            created_at: decided_at,
        },
        admission_event_id: parts.admission,
        module_lease_id: admitted.module.as_ref().map(|_| parts.module_lease),
        worktree_lease_id: admitted.worktree.as_ref().map(|_| parts.worktree_lease),
        holder_instance: ExternalId::parse("scheduler-instance-a").expect("a valid holder"),
        lease_expires_at: decided_at + jiff::SignedDuration::from_secs(300),
        evidence: document("admission-evidence"),
        decided_at,
    }
}

fn count(connection: &Connection, sql: &str) -> i64 {
    connection
        .query_row(sql, [], |row| row.get(0))
        .expect("the count is readable")
}

#[test]
fn a_launch_receipt_is_claimed_once_across_reopen_and_replay() {
    use kontor_core::receipt::CommandReceiptState;
    use kontor_store::CommandRecovery;

    let harness = Harness::new();
    let scope = harness.scope("claimed");
    let task = harness.task(&scope, "Claimed task", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, None, None);
    let peers = BTreeSet::new();
    let parts = Parts::new("claimed");
    let admit = |harness: &Harness, at: Timestamp| {
        harness.store.admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            at,
        ))
    };
    assert!(
        !admit(&harness, now())
            .expect("the admission commits")
            .replayed
    );

    // A crash before the claim: reopened, the intent is still provably unsent.
    let harness = harness.reopen();
    let unsent = harness
        .store
        .classify_command_recovery(scope.project, parts.receipt)
        .expect("the receipt classifies");
    assert!(
        matches!(unsent, CommandRecovery::Undispatched { receipt_id, .. } if receipt_id == parts.receipt),
        "an unclaimed intent is undispatched"
    );

    let first = ExternalId::parse("attempt-first").expect("a correlation");
    harness
        .store
        .claim_receipt_for_dispatch(scope.project, parts.receipt, &first, later(1))
        .expect("the one claim wins");
    let claimed = harness
        .store
        .get_receipt_by_key(&parts.launch_key)
        .expect("the receipt reads")
        .expect("the receipt exists");
    assert_eq!(claimed.state, CommandReceiptState::DispatchPending);

    // A crash after the claim, before any evidence: the attempt may be out.
    let harness = harness.reopen();
    let pending = harness
        .store
        .classify_command_recovery(scope.project, parts.receipt)
        .expect("the receipt classifies");
    assert!(
        matches!(
            &pending,
            CommandRecovery::AmbiguousOrLaunched {
                correlation: Some(correlation),
                native_identity: None,
                ..
            } if *correlation == first
        ),
        "a claimed attempt is ambiguous, exactly as recorded"
    );
    for correlation in [
        first.clone(),
        ExternalId::parse("attempt-second").expect("a correlation"),
    ] {
        assert!(
            harness
                .store
                .claim_receipt_for_dispatch(scope.project, parts.receipt, &correlation, later(2))
                .is_err(),
            "no second claim after reopen"
        );
    }
    let replay = admit(&harness, later(3)).expect("the admission replays");
    assert!(replay.replayed);
    assert_eq!(replay.receipt.state, CommandReceiptState::DispatchPending);
    assert_eq!(replay.receipt.correlation.as_ref(), Some(&first));
    assert_eq!(
        replay.receipt.attempts, claimed.attempts,
        "a replay is not another dispatch"
    );

    // The one write a positive passive readback makes, at the store layer
    // only: the proved native on the claimed receipt as dispatched, under its
    // own correlation, exactly once. Nothing confirms it or grants anything.
    let native = kontor_core::state::NativeRuntimeIdentity {
        runtime_kind: runtime_kind(),
        host: name("recorded-host"),
        generation: 1,
        native_id: ExternalId::parse("native-recorded").expect("a native id"),
    };
    let dispatch = |harness: &Harness, occurred_at: Timestamp| {
        harness
            .store
            .apply_command_transition(&kontor_store::CommandTransition {
                project_id: scope.project,
                receipt_id: parts.receipt,
                to: CommandReceiptState::Dispatched,
                correlation: Some(first.clone()),
                native_identity: Some(native.clone()),
                evidence_ref: None,
                no_effect: None,
                occurred_at,
            })
            .expect("the proved send is recorded")
            .receipt
    };
    let dispatched = dispatch(&harness, later(4));
    let repeated = dispatch(&harness, later(5));
    let harness = harness.reopen();
    let reopened = dispatch(&harness, later(6));
    for (case, receipt) in [
        ("recorded", &dispatched),
        ("repeated", &repeated),
        ("after reopen", &reopened),
    ] {
        assert_eq!(
            receipt.state,
            CommandReceiptState::Dispatched,
            "{case}: not confirmed"
        );
        assert_eq!(receipt.correlation.as_ref(), Some(&first), "{case}");
        assert_eq!(receipt.native_identity.as_ref(), Some(&native), "{case}");
        assert_eq!(
            receipt.attempts,
            claimed.attempts + 1,
            "{case}: dispatched exactly once"
        );
    }
    let replay = admit(&harness, later(7)).expect("the admission replays");
    assert!(replay.replayed);
    assert_eq!(replay.receipt.state, CommandReceiptState::Dispatched);
    assert_eq!(
        replay.receipt.attempts, dispatched.attempts,
        "a replay is not another send"
    );
    assert!(
        harness
            .store
            .claim_receipt_for_dispatch(scope.project, parts.receipt, &first, later(8))
            .is_err(),
        "a recorded send is never claimed again"
    );
}

#[test]
fn concurrent_claims_of_one_launch_receipt_have_exactly_one_winner() {
    let harness = Harness::new();
    let scope = harness.scope("contended");
    let task = harness.task(&scope, "Contended task", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, None, None);
    let peers = BTreeSet::new();
    let parts = Parts::new("contended");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect("the admission commits");
    let path = harness._directory.path().join("kontor.db");
    let barrier = std::sync::Barrier::new(2);
    let (project, receipt) = (scope.project, parts.receipt);
    let wins = std::thread::scope(|threads| {
        let contenders: Vec<_> = ["attempt-left", "attempt-right"]
            .into_iter()
            .map(|text| {
                let (path, barrier) = (&path, &barrier);
                threads.spawn(move || {
                    let store = SqliteStore::open(path).expect("a second connection opens");
                    let correlation = ExternalId::parse(text).expect("a correlation");
                    barrier.wait();
                    store
                        .claim_receipt_for_dispatch(project, receipt, &correlation, later(1))
                        .is_ok()
                })
            })
            .collect();
        contenders
            .into_iter()
            .map(|contender| contender.join().expect("a contender finishes"))
            .filter(|won| *won)
            .count()
    });
    assert_eq!(
        wins, 1,
        "exactly one concurrent callback claims the receipt"
    );
    let claimed = harness
        .store
        .get_receipt_by_key(&parts.launch_key)
        .expect("the receipt reads")
        .expect("the receipt exists");
    assert!(
        claimed.correlation.as_ref().is_some_and(
            |correlation| ["attempt-left", "attempt-right"].contains(&correlation.as_str())
        ),
        "the winner's correlation is the one recorded"
    );
}

#[test]
fn only_versioned_original_omission_permits_an_unmetered_budget() {
    use serde_json::json;

    let sentinel = BudgetBounds::unconstrained();
    let legacy = json!({"schema_version": 1, "operation": "execution_arm", "budget": null});
    let mut omission = legacy.clone();
    omission["budget_omission_version"] = 1.into();
    let mut contradictory = omission.clone();
    contradictory["max_commands"] = 1.into();
    let mut missing = omission.clone();
    missing.as_object_mut().unwrap().remove("budget");
    let mut future = omission.clone();
    future["budget_omission_version"] = 2.into();
    for intent in [
        None,
        Some(&legacy),
        Some(&contradictory),
        Some(&missing),
        Some(&future),
    ] {
        let budget = AuthorizationBudget::from_arming_intent(sentinel, intent);
        assert_eq!(budget, AuthorizationBudget::Unknown);
        assert!(!budget.allows_effects());
    }
    let budget = AuthorizationBudget::from_arming_intent(sentinel, Some(&omission));
    assert_eq!(budget, AuthorizationBudget::Omitted);
    assert!(budget.allows_effects());
    let explicit = BudgetBounds {
        max_commands: 1,
        ..sentinel
    };
    let budget = AuthorizationBudget::from_arming_intent(explicit, Some(&omission));
    assert_eq!(budget, AuthorizationBudget::Bounded(explicit));
    assert!(!budget.allows_effects());
}

#[test]
fn missing_serialized_budget_evidence_defaults_to_unknown() {
    let evidence = AuthorizationEvidence {
        id: ExecutionAuthorizationId::generate(),
        project_id: ProjectId::generate(),
        scope: WorkScope::Project,
        selected_tasks: BTreeSet::new(),
        allowed_start: now(),
        allowed_end: later(60),
        max_concurrency: 1,
        budget: AuthorizationBudget::Omitted,
    };
    let mut wire = serde_json::to_value(&evidence).expect("evidence serializes");
    assert_eq!(
        serde_json::from_value::<AuthorizationEvidence>(wire.clone()).unwrap(),
        evidence
    );
    wire.as_object_mut().unwrap().remove("budget");
    let legacy = serde_json::from_value::<AuthorizationEvidence>(wire).unwrap();
    assert_eq!(legacy.budget, AuthorizationBudget::Unknown);
    assert!(!legacy.budget.allows_effects());
}

#[test]
fn explicit_budget_bounds_refuse_the_reserved_tuple_and_overflow() {
    let sentinel = BudgetBounds::unconstrained();
    let explicit = BudgetBounds {
        max_cost: Money {
            currency: CurrencyCode::parse("NOK").unwrap(),
            ..sentinel.max_cost
        },
        ..sentinel
    };
    assert!(sentinel.validate_storable().is_ok());
    assert!(sentinel.validate_explicit_arming().is_err());
    assert!(explicit.validate_explicit_arming().is_ok());
    let overflow = (i64::MAX as u64) + 1;
    for budget in [
        BudgetBounds {
            max_tokens: overflow,
            ..explicit
        },
        BudgetBounds {
            max_commands: overflow,
            ..explicit
        },
        BudgetBounds {
            max_duration_seconds: overflow,
            ..explicit
        },
        BudgetBounds {
            max_cost: Money {
                minor_units: overflow,
                ..explicit.max_cost
            },
            ..explicit
        },
    ] {
        assert!(budget.validate_explicit_arming().is_err());
    }
}

// ---------------------------------------------------------------------------
// Atomicity
// ---------------------------------------------------------------------------

#[test]
fn an_admission_writes_the_run_the_lease_the_intent_and_the_decision_together() {
    let harness = Harness::new();
    let scope = harness.scope("atomic");
    let task = harness.task(&scope, "Admitted task", TaskState::Ready);
    let admitted = harness.admitted(
        &scope,
        task,
        Some(module("directory.app")),
        Some(name("/trees/one")),
    );
    let peers = BTreeSet::new();
    let parts = Parts::new("atomic");

    let outcome = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect("the admission commits");

    assert!(!outcome.replayed);
    assert_eq!(outcome.admission_event_id, parts.admission);
    assert_eq!(outcome.module_lease_id, Some(parts.module_lease));
    assert_eq!(outcome.worktree_lease_id, Some(parts.worktree_lease));
    assert!(outcome.reclaimed.is_empty());

    // The run is queued and its desired state is the launch's — the intent's
    // compare-and-swap ran in the same transaction.
    let run = harness
        .store
        .get_agent_run(scope.project, parts.agent_run)
        .expect("the run is readable")
        .expect("the run exists");
    assert_eq!(run.projection.lifecycle, RunLifecycle::Queued);
    assert_eq!(run.projection.desired, DesiredRunState::RunRequested);
    assert_eq!(run.account_profile_id, Some(scope.account));
    assert!(
        run.binding.is_none(),
        "an admitted run is queued, not launched"
    );

    // The launch is in the outbox, undispatched. Nothing contacted a runtime.
    let due = harness
        .store
        .claim_outbox(scope.project, now(), 10)
        .expect("the outbox is readable");
    assert!(
        due.iter()
            .any(|entry| entry.receipt_id == parts.receipt && entry.dispatched_at.is_none())
    );

    // Both leases exist, active, at the first fencing token, and each has exactly
    // one `acquired` event.
    for (lease_id, expected_place, expected_tree) in [
        (
            parts.module_lease,
            name("directory.app"),
            Some(name("/trees/one")),
        ),
        (parts.worktree_lease, name("/trees/one"), None),
    ] {
        let lease = harness
            .store
            .get_lease(scope.project, lease_id)
            .expect("the lease is readable")
            .expect("the lease exists");
        assert!(lease.is_active());
        assert_eq!(lease.resource_key, expected_place);
        assert_eq!(lease.worktree_key, expected_tree);
        assert_eq!(lease.fencing_token, 1);
        assert_eq!(lease.agent_run_id, parts.agent_run);
        assert_eq!(lease.admission_event_id, Some(parts.admission));
        assert_eq!(
            harness
                .store
                .lease_history(scope.project, lease_id)
                .expect("the history is readable"),
            vec![(1, LeaseEventKind::Acquired, 1)]
        );
    }

    let connection = harness.raw();
    assert_eq!(
        count(
            &connection,
            "SELECT count(*) FROM scheduler_admission_events WHERE decision = 'admitted'"
        ),
        1
    );
    assert_eq!(
        count(&connection, "SELECT count(*) FROM resource_leases"),
        2
    );
}

fn qnr_recovery_fixture() -> (serde_json::Value, AdmittedCandidate) {
    let archive: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/scheduler/qnr-v2-2026-08-19-admission.json"
    ))
    .expect("the copied QNR admission is JSON");
    let historical = serde_json::from_value(archive["admitted"].clone())
        .expect("the historical candidate has typed admission identities");
    (archive, historical)
}

fn qnr_recovery_scope(harness: &Harness, historical: &AdmittedCandidate) -> Scope {
    let scope = harness.unarmed_scope_with_ids(
        "qnr-recovery-fixture",
        historical.project_id,
        Some(
            historical
                .authorization_id
                .expect("the historical event names its grant"),
        ),
    );
    // This synthetic receipt seeds the disposable host. The archived evidence
    // itself carries no original arming receipt.
    FixtureGrant::omitted(scope.authorization, WorkScope::Project).record(
        &harness.store,
        &scope,
        "qnr-recovery-fixture",
    );
    scope
}

fn record_qnr_recovery_fixture(
    harness: &Harness,
    scope: &Scope,
    task: TaskId,
    archive: &serde_json::Value,
) -> Parts {
    let host = harness.admitted(scope, task, None, None);
    let peers = BTreeSet::new();
    let parts = Parts::new("qnr-recovery-fixture");
    let mut request = commit(scope, &host, &peers, &parts, &scope.template, now());
    request.evidence = CanonicalDocument::from_value(archive)
        .expect("the copied QNR admission is a canonical document");
    let outcome = harness
        .store
        .admit_candidate(&request)
        .expect("the fixture-hosting admission commits");
    assert_eq!(outcome.receipt.idempotency_key, parts.launch_key);
    assert_eq!(outcome.receipt.id, parts.receipt);
    parts
}

/// Decode the copied QNR admission through its exact historical join keys.
#[test]
fn exact_recovery_decodes_the_durable_qnr_admission_shape() {
    let (archive, historical) = qnr_recovery_fixture();
    let harness = Harness::new();
    let scope = qnr_recovery_scope(&harness, &historical);
    let task = harness.task_with_id(
        &scope,
        "Recovery fixture host",
        TaskState::Ready,
        historical.task_id,
    );
    let parts = record_qnr_recovery_fixture(&harness, &scope, task, &archive);

    let recovered = harness
        .store
        .recoverable_admission(scope.project, parts.team_run, parts.agent_run)
        .expect("the immutable event is readable")
        .expect("the exact run pair resolves");
    assert_eq!(recovered.admitted.project_id, scope.project);
    assert_eq!(recovered.admitted.task_id, task);
    assert_eq!(
        recovered.admitted.authorization_id,
        Some(scope.authorization)
    );
    assert_eq!(recovered.admitted, historical);
    assert_eq!(recovered.launch_key, parts.launch_key);
    assert_eq!(
        recovered.admitted.runtime_kind,
        RuntimeKindKey::parse("paseo.agent").expect("the durable runtime kind")
    );

    assert!(archive["admitted"].get("budget").is_none());
    let archived_budget =
        AuthorizationBudget::from_arming_intent(BudgetBounds::unconstrained(), Some(&archive));
    assert_eq!(archived_budget, AuthorizationBudget::Unknown);
    assert!(!archived_budget.allows_effects());
}

#[test]
fn exact_recovery_refuses_the_durable_qnr_fixture_under_another_task() {
    let (archive, historical) = qnr_recovery_fixture();
    let harness = Harness::new();
    let scope = qnr_recovery_scope(&harness, &historical);
    let other_task = harness.task(&scope, "Mismatched recovery host", TaskState::Ready);
    assert_ne!(other_task, historical.task_id);
    let parts = record_qnr_recovery_fixture(&harness, &scope, other_task, &archive);

    let result =
        harness
            .store
            .recoverable_admission(scope.project, parts.team_run, parts.agent_run);
    assert_eq!(
        result,
        Err(w17_budget_hold()),
        "the archived task must match the durable host"
    );
}

#[test]
fn unconfirmed_admissions_are_unknown_unbound_queued_roots_only() {
    let harness = Harness::new();
    let scope = harness.scope("unconfirmed-roots");
    let peers = BTreeSet::new();

    let task = harness.task(&scope, "Unconfirmed", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, None, None);
    let parts = Parts::new("unconfirmed");
    let mut request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    request.evidence = recovery_document(&admitted);
    harness
        .store
        .admit_candidate(&request)
        .expect("the unconfirmed admission commits");

    let observed_task = harness.task(&scope, "Observed", TaskState::Ready);
    let observed = harness.admitted(&scope, observed_task, None, None);
    let observed_parts = Parts::new("observed");
    let mut observed_request = commit(
        &scope,
        &observed,
        &peers,
        &observed_parts,
        &scope.template,
        now(),
    );
    observed_request.evidence = recovery_document(&observed);
    harness
        .store
        .admit_candidate(&observed_request)
        .expect("the observed admission commits");

    let bound_task = harness.task(&scope, "Bound", TaskState::Ready);
    let bound = harness.admitted(&scope, bound_task, None, None);
    let bound_parts = Parts::new("bound");
    let mut bound_request = commit(&scope, &bound, &peers, &bound_parts, &scope.template, now());
    bound_request.evidence = recovery_document(&bound);
    harness
        .store
        .admit_candidate(&bound_request)
        .expect("the bound admission commits");

    let raw = harness.raw();
    raw.execute(
        "UPDATE agent_runs SET observed_state = 'queued' WHERE project_id = ?1 AND id = ?2",
        rusqlite::params![
            scope.project.to_string(),
            observed_parts.agent_run.to_string()
        ],
    )
    .expect("the runtime observation is represented");
    raw.execute(
        "INSERT INTO runtime_bindings
             (id, project_id, agent_run_id, runtime_kind, host, generation, native_id, bound_at)
         VALUES (?1, ?2, ?3, 'sa.runtime', 'host-1', 7, 'native-1', ?4)",
        rusqlite::params![
            RuntimeBindingId::generate().to_string(),
            scope.project.to_string(),
            bound_parts.agent_run.to_string(),
            now().to_string()
        ],
    )
    .expect("the runtime binding is represented");

    let recoverable = harness
        .store
        .unconfirmed_admissions(Some(scope.project), Some(scope.mission), None, 10)
        .expect("unconfirmed admissions are readable");
    assert_eq!(recoverable.len(), 1);
    assert_eq!(recoverable[0].team_run_id, parts.team_run);
    assert_eq!(recoverable[0].agent_run_id, parts.agent_run);
    assert_eq!(recoverable[0].recovery.launch_key, parts.launch_key);
}

#[test]
fn a_blocked_first_page_cannot_hide_later_admissions() {
    // The resident scan's bound. Sixteen admissions that never recover are
    // exactly one page, which is what made them able to hide everything else.
    const PAGE: u32 = 16;
    const CANDIDATES: usize = 20;

    let harness = Harness::new();
    let scope = harness.scope("fair-rotation");
    let peers = BTreeSet::new();

    // Twenty eligible admissions in a known order. Distinct `decided_at`
    // values make the scan order total, so "the first page" is a fact rather
    // than a tie-break.
    let mut order = Vec::new();
    for index in 0..CANDIDATES {
        let task = harness.task(&scope, &format!("Candidate {index:02}"), TaskState::Ready);
        let admitted = harness.admitted(&scope, task, None, None);
        let parts = Parts::new(&format!("fair-{index:02}"));
        let decided_at = at(&format!("2026-08-12T09:00:{:02}Z", index + 1));
        let mut request = commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            decided_at,
        );
        request.evidence = recovery_document(&admitted);
        harness
            .store
            .admit_candidate(&request)
            .expect("the admission commits");
        order.push(parts.agent_run);
    }

    let page = |after: Option<&AdmissionScanKey>| {
        harness
            .store
            .unconfirmed_admissions(Some(scope.project), Some(scope.mission), after, PAGE)
            .expect("unconfirmed admissions are readable")
    };

    // The first page is the oldest sixteen and nothing else. This is the whole
    // of what a scan that always restarted at the oldest row could ever see.
    let first = page(None);
    assert_eq!(first.len(), PAGE as usize, "the scan stays bounded");
    assert_eq!(
        first
            .iter()
            .map(|admission| admission.agent_run_id)
            .collect::<Vec<_>>(),
        order[..PAGE as usize].to_vec(),
        "the first page is the oldest admissions, in order"
    );

    // None of the later admissions is in that page. Without a resume point a
    // page that never recovers would be re-read forever and these four would
    // never be attempted at all — the starvation this guards.
    for later in &order[PAGE as usize..] {
        assert!(
            !first
                .iter()
                .any(|admission| &admission.agent_run_id == later),
            "a later admission must not be reachable in the first page"
        );
    }

    // Resuming after the first page reaches exactly the admissions it hid,
    // while every one of those sixteen is still eligible and untouched.
    let second = page(Some(&first[first.len() - 1].scan_key));
    assert_eq!(
        second
            .iter()
            .map(|admission| admission.agent_run_id)
            .collect::<Vec<_>>(),
        order[PAGE as usize..].to_vec(),
        "the scan behind a blocked page reaches the admissions it was hiding"
    );

    // Past the last admission the cursored read is empty. That is the signal to
    // wrap, not a statement that there is nothing to do.
    let exhausted = page(Some(&second[second.len() - 1].scan_key));
    assert!(
        exhausted.is_empty(),
        "past the last admission a cursored scan reads nothing"
    );

    // Following the resident rule exactly — resume after the last row seen, and
    // wrap when a cursored read comes back empty — every eligible admission is
    // visited even though not one of them ever recovers.
    let mut cursor: Option<AdmissionScanKey> = None;
    let mut seen: BTreeSet<AgentRunId> = BTreeSet::new();
    let mut scans = 0;
    while scans < 8 && seen.len() < CANDIDATES {
        let mut batch = page(cursor.as_ref());
        if batch.is_empty() && cursor.is_some() {
            cursor = None;
            batch = page(None);
        }
        assert!(
            batch.len() <= PAGE as usize,
            "no scan may exceed the bound it was given"
        );
        if let Some(last) = batch.last() {
            cursor = Some(last.scan_key.clone());
        }
        seen.extend(batch.iter().map(|admission| admission.agent_run_id));
        scans += 1;
    }
    assert_eq!(
        seen.len(),
        CANDIDATES,
        "every eligible admission is eventually revisited under the bound"
    );

    // And the rotation returns to the beginning rather than stopping at the
    // end: after wrapping, the oldest page is readable again.
    let wrapped = page(None);
    assert_eq!(
        wrapped
            .iter()
            .map(|admission| admission.agent_run_id)
            .collect::<Vec<_>>(),
        order[..PAGE as usize].to_vec(),
        "wrapping returns the rotation to the oldest admissions"
    );
}

#[test]
fn admissions_sharing_a_decided_at_are_not_skipped_by_the_resume_point() {
    // Two admissions decided in the same instant, and one later. If the resume
    // point compared `decided_at` alone, then resuming after the first of the
    // pair would skip its sibling entirely: the sibling's timestamp is not
    // greater, so it would never be read again and would starve behind a
    // position that had already passed it.
    let harness = Harness::new();
    let scope = harness.scope("tied-decided-at");
    let peers = BTreeSet::new();
    let shared = at("2026-08-12T09:00:01Z");

    for (label, decided_at) in [
        ("tie-a", shared),
        ("tie-b", shared),
        ("later", at("2026-08-12T09:00:02Z")),
    ] {
        let task = harness.task(&scope, label, TaskState::Ready);
        let admitted = harness.admitted(&scope, task, None, None);
        let parts = Parts::new(label);
        let mut request = commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            decided_at,
        );
        request.evidence = recovery_document(&admitted);
        harness
            .store
            .admit_candidate(&request)
            .expect("the admission commits");
    }

    let page = |after: Option<&AdmissionScanKey>, limit: u32| {
        harness
            .store
            .unconfirmed_admissions(Some(scope.project), Some(scope.mission), after, limit)
            .expect("unconfirmed admissions are readable")
    };

    // Learn the scan order rather than assume it: the tie is broken by the
    // event id, which is generated.
    let full = page(None, 16);
    assert_eq!(full.len(), 3, "all three admissions are eligible");
    assert_eq!(
        full[0].admitted_at, full[1].admitted_at,
        "the first two must genuinely share a decided_at, or this proves nothing"
    );

    // One at a time, following the same rule the resident scan follows.
    let first = page(None, 1);
    assert_eq!(first[0].agent_run_id, full[0].agent_run_id);

    let second = page(Some(&first[0].scan_key), 1);
    assert_eq!(
        second.len(),
        1,
        "the sibling sharing the instant must still be reachable"
    );
    assert_eq!(
        second[0].agent_run_id, full[1].agent_run_id,
        "resuming after one of a tied pair reaches its sibling, not the next instant"
    );

    let third = page(Some(&second[0].scan_key), 1);
    assert_eq!(
        third[0].agent_run_id, full[2].agent_run_id,
        "and only then the later instant"
    );
}

#[test]
fn a_refused_admission_writes_nothing_at_all() {
    let harness = Harness::new();
    let scope = harness.scope("nothing");
    let task = harness.task(&scope, "Moved task", TaskState::Ready);
    // The decision was computed against revision 1; the task is at revision 1 but
    // has left `ready`, which is the shape of a task somebody resumed, parked or
    // cancelled between the snapshot and the commit.
    let mut admitted = harness.admitted(&scope, task, Some(module("directory.app")), None);
    admitted.revision = AggregateRevision::parse(9).expect("a revision");
    let peers = BTreeSet::new();
    let parts = Parts::new("nothing");

    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect_err("a stale revision refuses the admission");
    assert!(
        matches!(error, RepositoryError::Domain(_)),
        "a moved revision is a domain conflict, got {error:?}"
    );

    let connection = harness.raw();
    for table in [
        "team_runs",
        "agent_runs",
        "resource_leases",
        "lease_events",
        "scheduler_admission_events",
        "command_outbox",
    ] {
        let rows = count(&connection, &format!("SELECT count(*) FROM {table}"));
        let expected = i64::from(table == "command_outbox");
        assert_eq!(
            rows, expected,
            "`{table}` must carry nothing from a refused admission \
             (the authorization's own receipt is the one outbox row)"
        );
    }
}

#[test]
fn a_task_that_left_ready_is_refused_even_at_the_admitted_revision() {
    let harness = Harness::new();
    let scope = harness.scope("left-ready");
    let task = harness.task(&scope, "Draft task", TaskState::Draft);
    let admitted = harness.admitted(&scope, task, None, None);
    let peers = BTreeSet::new();
    let parts = Parts::new("left-ready");

    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect_err("a task that is not ready is refused");
    assert!(
        matches!(error, RepositoryError::Conflict { .. }),
        "{error:?}"
    );
}

// ---------------------------------------------------------------------------
// Exclusion
// ---------------------------------------------------------------------------

#[test]
fn two_schedulers_never_admit_the_same_module_twice_even_across_projects() {
    let harness = Harness::new();
    let first = harness.scope("realm-a");
    let second = harness.scope("realm-b");
    let shared = module("directory.app");

    let task_a = harness.task(&first, "Task A", TaskState::Ready);
    let admitted_a = harness.admitted(&first, task_a, Some(shared.clone()), None);
    let peers = BTreeSet::new();
    let parts_a = Parts::new("realm-a");
    harness
        .store
        .admit_candidate(&commit(
            &first,
            &admitted_a,
            &peers,
            &parts_a,
            &first.template,
            now(),
        ))
        .expect("the first admission commits");

    // A *different project* in the same Realm. v1's index was keyed on
    // project_id, so this is exactly the overlap it could not prevent — and the
    // module is one place on disk whatever the project rows say.
    let task_b = harness.task(&second, "Task B", TaskState::Ready);
    let admitted_b = harness.admitted(&second, task_b, Some(shared), None);
    let parts_b = Parts::new("realm-b");
    let error = harness
        .store
        .admit_candidate(&commit(
            &second,
            &admitted_b,
            &peers,
            &parts_b,
            &second.template,
            now(),
        ))
        .expect_err("one module is held once across the Realm");
    // The subject matters. The store refuses this with its *own* rule, before the
    // index or the trigger has to; a bare `storage` conflict here would mean the
    // pre-check had gone and the caller was being handed a raw constraint failure
    // to interpret. The structural backstop is proved separately, against direct
    // SQL that never came through this function.
    assert!(
        matches!(
            error,
            RepositoryError::Conflict {
                subject: "resource lease",
                ..
            }
        ),
        "{error:?}"
    );

    let connection = harness.raw();
    assert_eq!(
        count(&connection, "SELECT count(*) FROM resource_leases"),
        1,
        "the refused admission left no lease"
    );
    assert_eq!(count(&connection, "SELECT count(*) FROM agent_runs"), 1);
}

/// One canonical repository path survives the whole store round-trip and is one
/// lock.
///
/// The 2026-08-19 QNR admission above had to spell its module
/// `shared.asma-core-helpers` because the key rule refused `/`, so the lock, the
/// `mod:` tag and the checkout on disk were three names for one place. This is
/// that path rerun on an isolated fixture, against the spelling the tag actually
/// carries.
#[test]
fn a_canonical_repository_path_is_one_module_through_the_store_and_back() {
    let harness = Harness::new();
    let scope = harness.scope("canonical-path");
    let path = "shared/asma-core-helpers";
    let shared = module(path);
    let peers = BTreeSet::new();

    let task_a = harness.task(&scope, "Path holder", TaskState::Ready);
    let admitted_a = harness.admitted(&scope, task_a, Some(shared.clone()), None);
    let parts_a = Parts::new("path-holder");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_a,
            &peers,
            &parts_a,
            &scope.template,
            now(),
        ))
        .expect("a path-spelled module admits");

    // Persisted as the path itself. A surrogate written here would be a second
    // name for the one place the lock exists to serialize.
    let connection = harness.raw();
    let stored: String = connection
        .query_row(
            "SELECT resource_key FROM resource_leases WHERE lease_kind = 'module'",
            [],
            |row| row.get(0),
        )
        .expect("the module lease is readable");
    assert_eq!(stored, path);

    // And read back through the scheduler's own claim query as the same key —
    // the read that used to fail, because the row could not re-parse.
    let claims = harness
        .store
        .active_module_claims(now())
        .expect("the claims are readable");
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].module, shared);
    assert_eq!(claims[0].module.as_str(), path);

    // Two callers spelling the module the same canonical way contend for the one
    // lock, with no dotted surrogate anywhere between them.
    let task_b = harness.task(&scope, "Path contender", TaskState::Ready);
    let admitted_b = harness.admitted(&scope, task_b, Some(module(path)), None);
    let parts_b = Parts::new("path-contender");
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_b,
            &peers,
            &parts_b,
            &scope.template,
            now(),
        ))
        .expect_err("one canonical path is one lock");
    assert!(
        matches!(
            error,
            RepositoryError::Conflict {
                subject: "resource lease",
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        count(&connection, "SELECT count(*) FROM resource_leases"),
        1,
        "the refused contender left no second lease"
    );
}

#[test]
fn a_live_dotted_holdout_refuses_a_slash_admission_and_keeps_its_row() {
    let harness = Harness::new();
    let scope = harness.scope("holdout");
    let peers = BTreeSet::new();
    let dotted = module("shared.asma-core-helpers");
    let slash = module("shared/asma-core-helpers");

    let holder = harness.task(&scope, "Dotted holdout", TaskState::Ready);
    let admitted_holdout = harness.admitted(
        &scope,
        holder,
        Some(dotted.clone()),
        Some(name("/trees/qnr-a")),
    );
    let parts_holdout = Parts::new("dotted-holdout");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_holdout,
            &peers,
            &parts_holdout,
            &scope.template,
            now(),
        ))
        .expect("the live dotted holdout admits");

    let contender = harness.task(&scope, "Slash admission", TaskState::Ready);
    let admitted_slash = harness.admitted(
        &scope,
        contender,
        Some(slash.clone()),
        Some(name("/trees/qnr-a")),
    );
    let parts_slash = Parts::new("slash-contender");
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_slash,
            &peers,
            &parts_slash,
            &scope.template,
            now(),
        ))
        .expect_err("a slash key must not steal a live dotted lease of the same module");
    assert!(
        matches!(
            error,
            RepositoryError::Conflict {
                subject: "resource lease",
                ..
            }
        ),
        "{error:?}"
    );

    let connection = harness.raw();
    let keys: Vec<String> = {
        let mut statement = connection
            .prepare(
                "SELECT resource_key FROM resource_leases
                 WHERE lease_kind = 'module' AND released_at IS NULL AND expired_at IS NULL
                 ORDER BY resource_key",
            )
            .expect("the lease query prepares");
        statement
            .query_map([], |row| row.get(0))
            .expect("the lease query runs")
            .map(|row| row.expect("a resource_key"))
            .collect()
    };
    assert_eq!(keys, vec!["shared.asma-core-helpers".to_owned()]);

    // The identity trigger is the rule for a caller that never came through
    // `admit_candidate`. A slash insert against the live dotted row must abort
    // without rewriting it.
    let forged = connection.execute(
        "INSERT INTO resource_leases
             (id, project_id, resource_key, worktree_key, agent_run_id, acquired_at,
              lease_kind, expires_at, fencing_token, holder_instance)
         VALUES (?1, ?2, 'shared/asma-core-helpers', '/trees/qnr-a', ?3,
                 '2026-08-12T09:00:00Z', 'module', '2026-08-12T09:05:00Z', 1, 'forged')",
        rusqlite::params![
            ResourceLeaseId::generate().to_string(),
            scope.project.to_string(),
            parts_holdout.agent_run.to_string()
        ],
    );
    assert!(
        forged.is_err(),
        "direct SQL must not steal a live dotted module holdout"
    );
    let still: String = connection
        .query_row(
            "SELECT resource_key FROM resource_leases
             WHERE id = ?1 AND released_at IS NULL AND expired_at IS NULL",
            [parts_holdout.module_lease.to_string()],
            |row| row.get(0),
        )
        .expect("the holdout row is still there");
    assert_eq!(still, "shared.asma-core-helpers");

    // Distinct verified trees of the same identity remain allowed.
    let other_tree = harness.scope("holdout-b");
    let other_task = harness.task(&other_tree, "Other tree", TaskState::Ready);
    let admitted_other = harness.admitted(
        &other_tree,
        other_task,
        Some(slash),
        Some(name("/trees/qnr-b")),
    );
    let parts_other = Parts::new("slash-other-tree");
    harness
        .store
        .admit_candidate(&commit(
            &other_tree,
            &admitted_other,
            &peers,
            &parts_other,
            &other_tree.template,
            now(),
        ))
        .expect("a distinct verified tree of the same module still admits");
}

#[test]
fn every_changed_module_takes_a_lease_and_the_secondary_contends() {
    let harness = Harness::new();
    let scope = harness.scope("multi-module");
    let peers = BTreeSet::new();
    let primary = module("shared/asma-core-helpers");
    let extra = module("editor/asma-app-editor");

    let first = harness.task(&scope, "Touches two modules", TaskState::Ready);
    let mut admitted_first = harness.admitted(&scope, first, Some(primary.clone()), None);
    admitted_first.changed_modules.insert(extra.clone());
    let parts_first = Parts::new("two-modules");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_first,
            &peers,
            &parts_first,
            &scope.template,
            now(),
        ))
        .expect("a task that changes two modules admits");

    let connection = harness.raw();
    let keys: Vec<String> = {
        let mut statement = connection
            .prepare(
                "SELECT resource_key FROM resource_leases
                 WHERE lease_kind = 'module' AND released_at IS NULL AND expired_at IS NULL
                 ORDER BY resource_key",
            )
            .expect("the lease query prepares");
        statement
            .query_map([], |row| row.get(0))
            .expect("the lease query runs")
            .map(|row| row.expect("a resource_key"))
            .collect()
    };
    assert_eq!(
        keys,
        vec![
            "editor/asma-app-editor".to_owned(),
            "shared/asma-core-helpers".to_owned()
        ]
    );

    let second = harness.task(&scope, "Collides on the extra", TaskState::Ready);
    let admitted_second = harness.admitted(&scope, second, Some(extra), None);
    let parts_second = Parts::new("extra-contender");
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_second,
            &peers,
            &parts_second,
            &scope.template,
            now(),
        ))
        .expect_err("the secondary module is locked");
    assert!(
        matches!(
            error,
            RepositoryError::Conflict {
                subject: "resource lease",
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        count(
            &connection,
            "SELECT count(*) FROM resource_leases WHERE lease_kind = 'module'
             AND released_at IS NULL AND expired_at IS NULL"
        ),
        2,
        "the refused contender left no third module lease"
    );
}

#[test]
fn a_lapsed_dotted_holdout_is_reclaimable_by_the_canonical_slash_key() {
    let harness = Harness::new();
    let first_scope = harness.scope("lapsed-holdout");
    let peers = BTreeSet::new();
    let dotted = module("shared.asma-core-helpers");
    let slash = module("shared/asma-core-helpers");

    let holder = harness.task(&first_scope, "Lapsed holdout", TaskState::Ready);
    let admitted_holdout = harness.admitted(&first_scope, holder, Some(dotted), None);
    let parts_holdout = Parts::new("lapsed-dotted");
    harness
        .store
        .admit_candidate(&commit(
            &first_scope,
            &admitted_holdout,
            &peers,
            &parts_holdout,
            &first_scope.template,
            now(),
        ))
        .expect("the dotted holdout admits");

    let reclaim_at = later(600);
    let second_scope = harness.scope("slash-reclaim");
    let reclaimer = harness.task(&second_scope, "Slash reclaimer", TaskState::Ready);
    let admitted_slash = harness.admitted(&second_scope, reclaimer, Some(slash), None);
    let parts_slash = Parts::new("slash-reclaim");
    let outcome = harness
        .store
        .admit_candidate(&commit(
            &second_scope,
            &admitted_slash,
            &peers,
            &parts_slash,
            &second_scope.template,
            reclaim_at,
        ))
        .expect("a lapsed dotted holdout is reclaimable by the slash key");
    assert_eq!(outcome.reclaimed, vec![parts_holdout.module_lease]);

    let connection = harness.raw();
    let dotted_key: String = connection
        .query_row(
            "SELECT resource_key FROM resource_leases WHERE id = ?1",
            [parts_holdout.module_lease.to_string()],
            |row| row.get(0),
        )
        .expect("the holdout row is readable");
    assert_eq!(dotted_key, "shared.asma-core-helpers");
    let expired: Option<String> = connection
        .query_row(
            "SELECT expired_at FROM resource_leases WHERE id = ?1",
            [parts_holdout.module_lease.to_string()],
            |row| row.get(0),
        )
        .expect("the holdout expiry is readable");
    assert!(
        expired.is_some(),
        "the dotted row was expired, not rewritten"
    );
    let slash_key: String = connection
        .query_row(
            "SELECT resource_key FROM resource_leases WHERE id = ?1",
            [parts_slash.module_lease.to_string()],
            |row| row.get(0),
        )
        .expect("the slash lease is readable");
    assert_eq!(slash_key, "shared/asma-core-helpers");
}

#[test]
fn the_exclusion_holds_against_direct_sql_that_never_came_through_the_store() {
    let harness = Harness::new();
    let scope = harness.scope("trigger");
    let task = harness.task(&scope, "Held task", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, Some(module("directory.app")), None);
    let peers = BTreeSet::new();
    let parts = Parts::new("trigger");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect("the admission commits");

    // A caller that skipped `admit_candidate` entirely. The Rust pre-check is a
    // courtesy; the index and the trigger are the rule.
    let connection = harness.raw();
    let forged = connection.execute(
        "INSERT INTO resource_leases
             (id, project_id, resource_key, worktree_key, agent_run_id, acquired_at,
              lease_kind, expires_at, fencing_token, holder_instance)
         VALUES (?1, ?2, 'directory.app', NULL, ?3, '2026-08-12T09:00:00Z',
                 'module', '2026-08-12T09:05:00Z', 1, 'forged')",
        rusqlite::params![
            ResourceLeaseId::generate().to_string(),
            scope.project.to_string(),
            parts.agent_run.to_string()
        ],
    );
    assert!(
        forged.is_err(),
        "direct SQL must not be able to double-claim a module"
    );

    // An isolated claim on the same module is refused too: an unisolated holder
    // excludes every contender, which no index can say on its own.
    let isolated = connection.execute(
        "INSERT INTO resource_leases
             (id, project_id, resource_key, worktree_key, agent_run_id, acquired_at,
              lease_kind, expires_at, fencing_token, holder_instance)
         VALUES (?1, ?2, 'directory.app', '/trees/other', ?3, '2026-08-12T09:00:00Z',
                 'module', '2026-08-12T09:05:00Z', 1, 'forged')",
        rusqlite::params![
            ResourceLeaseId::generate().to_string(),
            scope.project.to_string(),
            parts.agent_run.to_string()
        ],
    );
    assert!(
        isolated.is_err(),
        "an unisolated holder excludes an isolated contender too"
    );
}

#[test]
fn distinct_verified_trees_may_hold_one_module_and_a_shared_tree_may_not() {
    let harness = Harness::new();
    let scope = harness.scope("trees");
    let shared = module("directory.app");
    let peers = BTreeSet::new();

    let task_a = harness.task(&scope, "Tree A", TaskState::Ready);
    let admitted_a = harness.admitted(&scope, task_a, Some(shared.clone()), Some(name("/trees/a")));
    let parts_a = Parts::new("tree-a");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_a,
            &peers,
            &parts_a,
            &scope.template,
            now(),
        ))
        .expect("the first tree admits");

    // A distinct verified tree over the same module: admitted.
    let task_b = harness.task(&scope, "Tree B", TaskState::Ready);
    let admitted_b = harness.admitted(&scope, task_b, Some(shared.clone()), Some(name("/trees/b")));
    let parts_b = Parts::new("tree-b");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_b,
            &peers,
            &parts_b,
            &scope.template,
            now(),
        ))
        .expect("a distinct tree isolates the same module");

    // The *same* tree again is not isolation, and it is also a second claim on the
    // tree itself.
    let task_c = harness.task(&scope, "Tree A again", TaskState::Ready);
    let admitted_c = harness.admitted(&scope, task_c, Some(shared), Some(name("/trees/a")));
    let parts_c = Parts::new("tree-a-again");
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted_c,
            &peers,
            &parts_c,
            &scope.template,
            now(),
        ))
        .expect_err("a duplicate tree is not isolation");
    assert!(
        matches!(error, RepositoryError::Conflict { .. }),
        "{error:?}"
    );

    let claims = harness
        .store
        .active_module_claims(now())
        .expect("the claims are readable");
    assert_eq!(claims.len(), 2);
    let trees: BTreeSet<Option<ExternalName>> =
        claims.iter().map(|claim| claim.worktree.clone()).collect();
    assert_eq!(
        trees,
        [Some(name("/trees/a")), Some(name("/trees/b"))]
            .into_iter()
            .collect()
    );
    assert_eq!(
        harness
            .store
            .active_worktree_leases(now())
            .expect("the trees are readable"),
        [name("/trees/a"), name("/trees/b")].into_iter().collect()
    );
}

#[test]
fn a_pre_fix_module_lease_recovers_its_declared_task_worktree() {
    let harness = Harness::new();
    let scope = harness.scope("legacy-tree");
    let task = harness.task(&scope, "Legacy tree", TaskState::Ready);
    let tree = name("/trees/legacy");
    harness
        .store
        .set_task_worktree(scope.project, task, &tree)
        .expect("the task worktree is declared");

    let admitted = harness.admitted(
        &scope,
        task,
        Some(module("shared.module")),
        Some(tree.clone()),
    );
    let parts = Parts::new("legacy-tree");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &BTreeSet::new(),
            &parts,
            &scope.template,
            now(),
        ))
        .expect("the task admits");

    let raw = harness.raw();
    raw.execute_batch(
        "DROP TRIGGER resource_leases_advance_rules;
         DROP TRIGGER resource_leases_require_lease_event;",
    )
    .expect("the fixture can model the pre-fix row shape");
    raw.execute(
        "UPDATE resource_leases SET worktree_key = NULL WHERE id = ?1",
        [parts.module_lease.to_string()],
    )
    .expect("the fixture models a lease written before worktree retention");

    let claims = harness
        .store
        .active_module_claims(now())
        .expect("the claims are readable");
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].worktree, Some(tree));
}

/// The general form of "two schedulers never admit one task twice".
///
/// Every other exclusion has a gap for this case: the task's own module lease does
/// not contend with the task that holds it, the launch idempotency key is the
/// caller's to vary, and the task row may still read `ready`. So the transaction
/// refuses a task that already has an open TeamRun envelope, whatever else is
/// different about the second request.
#[test]
fn a_non_terminal_team_run_blocks_replacement_after_its_only_child_ends() {
    let harness = Harness::new();
    let scope = harness.scope("twice");
    let task = harness.task(&scope, "Admitted once", TaskState::Ready);
    let peers = BTreeSet::new();

    let first_admitted = harness.admitted(&scope, task, None, None);
    let first_parts = Parts::new("twice-first");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &first_admitted,
            &peers,
            &first_parts,
            &scope.template,
            now(),
        ))
        .expect("the first admission commits");

    // Leave the TeamRun envelope open after its only child ends. This is the
    // stranded state that must keep both admission and snapshot classification
    // anchored to the envelope rather than to its children.
    let run = harness
        .store
        .get_agent_run(scope.project, first_parts.agent_run)
        .expect("the first run is readable")
        .expect("the first run exists");
    let abandon_intent = document("abandon-child-only");
    let abandon_receipt = harness
        .store
        .record_abandon_receipt(&NewAbandonReceipt {
            project_id: scope.project,
            receipt_id: CommandReceiptId::generate(),
            idempotency_key: IdempotencyKey::parse("abandon-child-only").expect("a valid key"),
            target: AggregateRef::AgentRun {
                agent_run_id: first_parts.agent_run,
            },
            target_revision: run.revision,
            intent: abandon_intent.clone(),
            recorded_at: now(),
        })
        .expect("the abandon receipt is recorded");
    harness
        .store
        .close_agent_run(&RunClosure {
            project_id: scope.project,
            agent_run_id: first_parts.agent_run,
            expected_revision: run.revision,
            evidence: TerminalEvidence {
                outcome: TerminalOutcome::Abandoned,
                source: TerminalEvidenceSource::OperatorAbandon {
                    receipt_id: abandon_receipt,
                },
                evidence_hash: abandon_intent.hash().clone(),
                closed_at: now(),
            },
        })
        .expect("the only child run closes");
    assert_eq!(
        harness
            .store
            .get_team_run(scope.project, first_parts.team_run)
            .expect("the team run is readable")
            .expect("the team run exists")
            .lifecycle,
        RunLifecycle::Queued
    );

    // A second instance, deciding from a snapshot taken before the first
    // committed: a different launch key, a different run, no module to collide on.
    let second_admitted = harness.admitted(&scope, task, None, None);
    let second_parts = Parts::new("twice-second");
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &second_admitted,
            &peers,
            &second_parts,
            &scope.template,
            now(),
        ))
        .expect_err("one task is admitted once");
    assert!(
        matches!(error, RepositoryError::Conflict { .. }),
        "{error:?}"
    );

    let connection = harness.raw();
    assert_eq!(count(&connection, "SELECT count(*) FROM agent_runs"), 1);
    assert_eq!(count(&connection, "SELECT count(*) FROM team_runs"), 1);
    assert_eq!(
        count(
            &connection,
            "SELECT count(*) FROM scheduler_admission_events WHERE decision = 'admitted'"
        ),
        1
    );

    // The same fact is what a caller reads when it builds the next snapshot.
    assert_eq!(
        harness
            .store
            .tasks_with_open_runs()
            .expect("the in-flight tasks are readable"),
        [task].into_iter().collect()
    );
}

/// A settled-turn closure is terminal while its persistent seats are expected to
/// stay live. It releases those seats, so the task leaves the in-flight set and a
/// replacement may be admitted even though the old child run has not ended.
#[test]
fn a_settled_turn_closure_with_a_live_child_frees_the_task() {
    let harness = Harness::new();
    let scope = harness.scope("settled-live");
    let task = harness.task(&scope, "Settled while seated", TaskState::Ready);
    let first_admitted = harness.admitted(&scope, task, None, None);
    let peers = BTreeSet::new();
    let first_parts = Parts::new("settled-live-first");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &first_admitted,
            &peers,
            &first_parts,
            &scope.template,
            now(),
        ))
        .expect("the first admission commits");

    let team = harness
        .store
        .get_team_run(scope.project, first_parts.team_run)
        .expect("the team run is readable")
        .expect("the team run exists");
    let child = harness
        .store
        .get_agent_run(scope.project, first_parts.agent_run)
        .expect("the only child is readable")
        .expect("the only child exists");
    assert!(
        child.terminal.is_none(),
        "the persistent seat is still live, which is the point of the source"
    );

    harness
        .store
        .close_team_run(&TeamRunClosure {
            project_id: scope.project,
            team_run_id: first_parts.team_run,
            expected_revision: team.revision,
            evidence: TeamTerminalEvidence {
                outcome: TerminalOutcome::Succeeded,
                source: TeamEvidenceSource::SettledTurns {
                    team_run_id: first_parts.team_run,
                },
                evidence_hash: ContentHash::of(b"every declared slot settled"),
                closed_at: now(),
            },
        })
        .expect("a settled-turn closure is accepted with a live child");

    let closed = harness
        .store
        .get_team_run(scope.project, first_parts.team_run)
        .expect("the team run is readable")
        .expect("the team run exists");
    assert!(
        closed.lifecycle.is_terminal(),
        "the settled-turn closure ends the envelope"
    );
    let live = harness
        .store
        .get_agent_run(scope.project, first_parts.agent_run)
        .expect("the only child is readable")
        .expect("the only child exists");
    assert!(
        live.terminal.is_none(),
        "closing the envelope did not close the persistent seat"
    );
    assert!(
        !harness
            .store
            .tasks_with_open_runs()
            .expect("the in-flight tasks are readable")
            .contains(&task),
        "the closed envelope, not its live child, decides what is in flight"
    );

    // The same read is what admission and serialization peers use, so a
    // replacement may now be admitted beside the still-live seat.
    let replacement = harness.admitted(&scope, task, None, None);
    let replacement_parts = Parts::new("settled-live-second");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &replacement,
            &peers,
            &replacement_parts,
            &scope.template,
            now(),
        ))
        .expect("a replacement is admitted once the envelope is terminal");
}

#[test]
fn a_serialization_peer_with_an_open_run_blocks_the_admission() {
    let harness = Harness::new();
    let scope = harness.scope("serialize");
    let peers_none = BTreeSet::new();

    let peer_task = harness.task(&scope, "Peer", TaskState::Ready);
    let peer_admitted = harness.admitted(&scope, peer_task, None, None);
    let peer_parts = Parts::new("peer");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &peer_admitted,
            &peers_none,
            &peer_parts,
            &scope.template,
            now(),
        ))
        .expect("the peer admits");

    // The pass could not have seen this: another instance admitted the peer after
    // the snapshot was taken. Only a read under the write lock catches it.
    let task = harness.task(&scope, "Serialized", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, None, None);
    let peers: BTreeSet<TaskId> = [peer_task].into_iter().collect();
    let parts = Parts::new("serialized");
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect_err("a peer with an open run blocks");
    assert!(
        matches!(error, RepositoryError::Conflict { .. }),
        "{error:?}"
    );
}

#[test]
fn a_ceiling_is_recounted_from_the_rows_rather_than_trusted() {
    let harness = Harness::new();
    let scope = harness.scope("ceiling");
    let peers = BTreeSet::new();

    let first_task = harness.task(&scope, "First", TaskState::Ready);
    let first_admitted = harness.admitted(&scope, first_task, None, None);
    let first_parts = Parts::new("ceiling-first");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &first_admitted,
            &peers,
            &first_parts,
            &scope.template,
            now(),
        ))
        .expect("the first admission commits");

    // The decision claims 50 units of headroom. The store recounts and finds the
    // configured ceiling of one already spent, so the claim buys nothing.
    let task = harness.task(&scope, "Second", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, None, None);
    let parts = Parts::new("ceiling-second");
    let mut request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    request.capacity.global_max_in_flight = 1;
    let error = harness
        .store
        .admit_candidate(&request)
        .expect_err("a spent ceiling refuses the admission");
    // Its own variant, not a conflict. Nothing the caller presented was stale,
    // so the two refusals mean different things and are typed differently.
    assert_eq!(
        error,
        RepositoryError::CapacityExhausted { scope: "global" },
        "{error:?}"
    );

    // Each keyed ceiling is recounted independently, and each says which one it
    // was — internally. That name is what the boundary withholds, so it has to
    // exist here to be withheld there.
    for expected in ["project", "goal", "account"] {
        let mut request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
        match expected {
            "project" => request.capacity.project_max_in_flight = 1,
            "goal" => request.capacity.mission_max_in_flight = 1,
            _ => request.capacity.account_max_in_flight = 1,
        }
        let error = harness
            .store
            .admit_candidate(&request)
            .expect_err("each keyed ceiling is recounted");
        assert_eq!(
            error,
            RepositoryError::CapacityExhausted { scope: expected },
            "{error:?}"
        );
    }
}

#[test]
fn four_five_seat_teams_spend_four_capacity_envelopes() {
    let harness = Harness::new();
    let scope = harness.scope("team-capacity");
    let peers = BTreeSet::new();

    for team in 0..4 {
        let task = harness.task(&scope, &format!("Team {team}"), TaskState::Ready);
        let admitted = harness.admitted(&scope, task, None, None);
        let parts = Parts::new(&format!("team-capacity-{team}"));
        let mut request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
        request.capacity.global_max_in_flight = 4;
        request.capacity.project_max_in_flight = 4;
        request.capacity.mission_max_in_flight = 4;
        request.capacity.account_max_in_flight = 4;
        harness
            .store
            .admit_candidate(&request)
            .expect("each of four TeamRun envelopes admits");

        for seat in 1..5 {
            harness
                .store
                .create_agent_run(&NewAgentRun {
                    id: AgentRunId::generate(),
                    project_id: scope.project,
                    team_run_id: parts.team_run,
                    parent_agent_run_id: None,
                    role: role(&format!("seat-{team}-{seat}")),
                    account_profile_id: Some(scope.account),
                    binding: None,
                    created_at: now(),
                })
                .expect("the declared seat is durable");
        }
    }

    let open_seats: i64 = harness
        .raw()
        .query_row(
            "SELECT count(*) FROM agent_runs WHERE lifecycle = 'queued'",
            [],
            |row| row.get(0),
        )
        .expect("the seat population is readable");
    assert_eq!(open_seats, 20);

    let task = harness.task(&scope, "Fifth team", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, None, None);
    let parts = Parts::new("team-capacity-fifth");
    let mut request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    request.capacity.global_max_in_flight = 4;
    assert_eq!(
        harness.store.admit_candidate(&request),
        Err(RepositoryError::CapacityExhausted { scope: "global" })
    );
}

#[test]
fn a_dependency_that_has_not_finished_blocks_the_admission() {
    let harness = Harness::new();
    let scope = harness.scope("deps");
    let dependency = harness.task(&scope, "Dependency", TaskState::Ready);
    let task = harness.task(&scope, "Dependent", TaskState::Ready);
    harness
        .store
        .set_task_dependencies(scope.project, task, &[dependency])
        .expect("the edge is stored");

    let admitted = harness.admitted(&scope, task, None, None);
    let peers = BTreeSet::new();
    let parts = Parts::new("deps");
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect_err("an unfinished dependency blocks");
    assert!(
        matches!(error, RepositoryError::Conflict { .. }),
        "{error:?}"
    );
}

// ---------------------------------------------------------------------------
// Replay
// ---------------------------------------------------------------------------

#[test]
fn a_replayed_admission_produces_one_durable_admission_and_no_second_launch() {
    let harness = Harness::new();
    let scope = harness.scope("replay");
    let task = harness.task(&scope, "Replayed task", TaskState::Ready);
    let admitted = harness.admitted(
        &scope,
        task,
        Some(module("directory.app")),
        Some(name("/trees/one")),
    );
    let peers = BTreeSet::new();
    let parts = Parts::new("replay");

    let first = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect("the admission commits");
    assert!(!first.replayed);

    // The acknowledgement was lost, so the caller re-sends the request it already
    // built — the same ids, the same launch key, the same intent — which is what a
    // retry after a lost reply actually looks like. Only the clock has moved.
    let second = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            later(30),
        ))
        .expect("the retry finds the original admission");

    assert!(second.replayed);
    assert_eq!(second.admission_event_id, first.admission_event_id);
    assert_eq!(second.receipt.id, first.receipt.id);
    assert_eq!(second.module_lease_id, first.module_lease_id);
    assert_eq!(second.worktree_lease_id, first.worktree_lease_id);

    let connection = harness.raw();
    assert_eq!(count(&connection, "SELECT count(*) FROM agent_runs"), 1);
    assert_eq!(count(&connection, "SELECT count(*) FROM team_runs"), 1);
    assert_eq!(
        count(&connection, "SELECT count(*) FROM resource_leases"),
        2
    );
    assert_eq!(
        count(
            &connection,
            "SELECT count(*) FROM scheduler_admission_events WHERE decision = 'admitted'"
        ),
        1
    );
    assert_eq!(
        count(
            &connection,
            "SELECT count(*) FROM command_outbox WHERE receipt_id = (
                 SELECT id FROM command_receipts WHERE kind = 'launch_run')"
        ),
        1,
        "one launch, not two"
    );
}

#[test]
fn a_reused_launch_key_naming_a_different_task_is_refused() {
    let harness = Harness::new();
    let scope = harness.scope("reuse");
    let peers = BTreeSet::new();

    let first_task = harness.task(&scope, "First", TaskState::Ready);
    let first_admitted = harness.admitted(&scope, first_task, None, None);
    let parts = Parts::new("reuse");
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &first_admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect("the first admission commits");

    // The same key, a different run. The intent digest and the target both differ,
    // so this is a different command wearing a used key rather than a retry.
    let other_task = harness.task(&scope, "Other", TaskState::Ready);
    let other_admitted = harness.admitted(&scope, other_task, None, None);
    let mut other_parts = Parts::new("reuse-other");
    other_parts.launch_key = parts.launch_key.clone();
    let error = harness
        .store
        .admit_candidate(&commit(
            &scope,
            &other_admitted,
            &peers,
            &other_parts,
            &scope.template,
            now(),
        ))
        .expect_err("a reused key with a different target is refused");
    assert!(matches!(error, RepositoryError::Domain(_)), "{error:?}");
}

// ---------------------------------------------------------------------------
// Receipt-backed W17 admission controls
// ---------------------------------------------------------------------------

type AdmissionRows = BTreeMap<&'static str, Vec<Vec<Value>>>;

fn w17_snapshot(connection: &Connection, label: &str) -> AdmissionRows {
    let mut snapshot = BTreeMap::new();
    for table in [
        "tasks",
        "execution_authorizations",
        "execution_authorization_tasks",
        "execution_authorization_revocations",
        "execution_hold_conditions",
        "team_runs",
        "agent_runs",
        "command_receipts",
        "command_targets",
        "command_outbox",
        "scheduler_admission_events",
        "resource_leases",
        "lease_events",
        "runtime_events",
    ] {
        let mut query = connection
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
            .expect("a fixture table can be read");
        let columns = query.column_count();
        let rows = query
            .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
            .expect("the fixture rows can be queried")
            .collect::<rusqlite::Result<_>>()
            .expect("all the fixture rows are readable");
        snapshot.insert(table, rows);
    }
    println!("W17-SNAPSHOT {label} {snapshot:?}");
    snapshot
}

fn w17_admission(harness: &Harness, scope: &Scope) -> AdmittedCandidate {
    let task = harness.task(scope, "W17 guarded task", TaskState::Ready);
    harness.admitted(
        scope,
        task,
        Some(module("w17.admission")),
        Some(name("/trees/w17-admission")),
    )
}

fn w17_budget_hold() -> RepositoryError {
    DomainError::MissingEvidence {
        subject: "ExecutionBudget",
        rule: "the admission lacks proven omission or complete consumed usage and proposed charge",
    }
    .into()
}

#[test]
fn w17_guard_a1_requires_proven_omission_before_admission() {
    use serde_json::json;

    let bounded = BudgetBounds {
        max_tokens: 10,
        max_commands: 2,
        max_duration_seconds: 3,
        max_cost: Money {
            minor_units: 4,
            currency: CurrencyCode::parse("USD").unwrap(),
        },
    };
    for (label, limits, intent, omission) in [
        (
            "omitted",
            BudgetBounds::unconstrained(),
            json!({ "schema_version": 1, "operation": "execution_arm",
                    "budget": null, "budget_omission_version": 1 }),
            true,
        ),
        (
            "bounded",
            bounded,
            json!({ "schema_version": 1, "operation": "execution_arm", "budget": bounded }),
            false,
        ),
        (
            "legacy",
            BudgetBounds::unconstrained(),
            json!({ "schema_version": 1, "operation": "execution_arm", "budget": null }),
            false,
        ),
        (
            "bad-version",
            BudgetBounds::unconstrained(),
            json!({ "schema_version": 1, "operation": "execution_arm",
                    "budget": null, "budget_omission_version": 2 }),
            false,
        ),
        (
            "missing-budget",
            BudgetBounds::unconstrained(),
            json!({ "schema_version": 1, "operation": "execution_arm",
                    "budget_omission_version": 1 }),
            false,
        ),
    ] {
        let harness = Harness::new();
        let scope = harness.unarmed_scope(label);
        let grant = FixtureGrant {
            budget: limits,
            intent: CanonicalDocument::from_value(&intent).unwrap(),
            ..FixtureGrant::omitted(scope.authorization, WorkScope::Project)
        };
        grant.record(&harness.store, &scope, label);
        let admitted = w17_admission(&harness, &scope);
        let parts = Parts::new(label);
        let peers = BTreeSet::new();
        let raw = harness.raw();
        let before = w17_snapshot(&raw, &format!("A1 {label} before"));
        let result = harness.store.admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ));
        let after = w17_snapshot(&raw, &format!("A1 {label} after"));

        if omission {
            let outcome = result.expect("receipt-proven omission admits");
            assert!(!outcome.replayed);
            assert_eq!(outcome.receipt.id, parts.receipt);
            assert_eq!(outcome.admission_event_id, parts.admission);
            assert_eq!(outcome.module_lease_id, Some(parts.module_lease));
            assert_eq!(outcome.worktree_lease_id, Some(parts.worktree_lease));
            for (table, delta) in [
                ("team_runs", 1),
                ("agent_runs", 1),
                ("command_receipts", 1),
                ("command_targets", 1),
                ("command_outbox", 1),
                ("scheduler_admission_events", 1),
                ("resource_leases", 2),
                ("lease_events", 2),
                ("runtime_events", 1),
            ] {
                assert_eq!(after[table].len(), before[table].len() + delta, "{table}");
                assert!(
                    before[table].iter().all(|row| after[table].contains(row)),
                    "{table}"
                );
            }
            for table in [
                "execution_authorizations",
                "execution_authorization_tasks",
                "execution_authorization_revocations",
                "execution_hold_conditions",
                "tasks",
            ] {
                assert_eq!(after[table], before[table], "{table}");
            }
            // The runtime-events table also carries local intent bookkeeping.
            // Admission stores one such row and leaves delivery unclaimed.
            let local_kind: String = raw
                .query_row(
                    "SELECT event_kind FROM runtime_events WHERE command_receipt_id = ?1",
                    [parts.receipt.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(local_kind, "command_intent");
            let delivery: (Option<String>, Option<String>, i64) = raw.query_row(
                "SELECT dispatched_at, claim_token, attempts FROM command_outbox WHERE receipt_id = ?1",
                [parts.receipt.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).unwrap();
            assert_eq!(delivery, (None, None, 0));

            let identities: (String, String, String, String, String, String) = raw
                .query_row(
                    "SELECT task_id, project_id, authorization_id, team_run_id,
                            agent_run_id, launch_receipt_id FROM scheduler_admission_events
                     WHERE id = ?1",
                    [parts.admission.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )
                .unwrap();
            assert_eq!(
                identities,
                (
                    admitted.task_id.to_string(),
                    scope.project.to_string(),
                    scope.authorization.to_string(),
                    parts.team_run.to_string(),
                    parts.agent_run.to_string(),
                    parts.receipt.to_string(),
                )
            );
        } else {
            assert_eq!(
                result,
                Err(w17_budget_hold()),
                "{label}: explicit or unknown budget must hold"
            );
            assert_eq!(
                after, before,
                "{label}: refusal must leave every row intact"
            );
        }
    }
}

fn w17_covering(
    store: &SqliteStore,
    scope: &Scope,
    task: TaskId,
    at: Timestamp,
) -> (
    Option<ExecutionAuthorizationId>,
    Option<ExecutionAuthorizationId>,
    bool,
) {
    let (active, revoked) = store.list_execution_authorizations(scope.project).unwrap();
    let (covering, blocked_by) =
        covering_authority(&active, &revoked, Some(scope.mission), task, at);
    (
        covering.as_ref().map(|grant| grant.id),
        blocked_by,
        covering.is_some_and(|grant| grant.arms(scope.project, Some(scope.mission), task, at)),
    )
}

fn w17_revoke(store: &SqliteStore, scope: &Scope) {
    let receipt = CommandReceiptId::generate();
    store
        .record_intent(&NewCommandIntent {
            project_id: scope.project,
            receipt_id: receipt,
            idempotency_key: IdempotencyKey::parse("w17-revoke").unwrap(),
            kind: CommandKind::RevokeExecutionAuthorization,
            target: AggregateRef::Project {
                project_id: scope.project,
            },
            target_revision: AggregateRevision::INITIAL,
            intent: document("revoke"),
            payload: document("revoke-payload"),
            desired: None,
            not_before: now(),
            created_at: now(),
        })
        .expect("a disposable revocation receipt");
    store
        .revoke_authorization(
            scope.project,
            scope.authorization,
            &AuthorizationRevocation {
                revoked_at: later(1),
                revoked_by: scope.account,
                receipt,
                reason: name("W17 fixture revocation"),
            },
            &NewHoldTerms {
                condition: HoldLiftCondition::ReviewDate,
                reason_code: HoldReasonCode::WaitingOnDecision,
                review_by: later(120),
                dependency_task_id: None,
            },
        )
        .expect("the separate store records the revocation");
}

#[test]
fn w17_guard_a2_rechecks_covering_grant_drift() {
    #[derive(Clone, Copy, Debug)]
    enum Drift {
        Replacement,
        Revocation,
        Expiry,
        AbsenceToGrant,
    }

    for drift in [
        Drift::Replacement,
        Drift::Revocation,
        Drift::Expiry,
        Drift::AbsenceToGrant,
    ] {
        let harness = Harness::new();
        let scope = harness.unarmed_scope("drift-original");
        let mut admitted = w17_admission(&harness, &scope);
        let has_grant = !matches!(drift, Drift::AbsenceToGrant);
        if has_grant {
            let mut grant = FixtureGrant::omitted(scope.authorization, WorkScope::Project);
            if matches!(drift, Drift::Expiry) {
                grant.end = later(1);
            }
            grant.record(&harness.store, &scope, "drift-original");
        } else {
            admitted.authorization_id = None;
        }
        let raw = harness.raw();
        let snapshot_authority = w17_covering(&harness.store, &scope, admitted.task_id, now());
        assert_eq!(
            snapshot_authority,
            (admitted.authorization_id, None, has_grant),
            "{drift:?}"
        );
        let snapshot = w17_snapshot(&raw, &format!("A2 {drift:?} before drift"));

        let separate = SqliteStore::open(&harness._directory.path().join("kontor.db")).unwrap();
        let changed = ExecutionAuthorizationId::generate();
        let decided = later(2);
        let expected = match drift {
            Drift::Replacement | Drift::AbsenceToGrant => {
                FixtureGrant::omitted(
                    changed,
                    WorkScope::Task {
                        task_id: admitted.task_id,
                    },
                )
                .record(&separate, &scope, "drift-narrow");
                (Some(changed), None, true)
            }
            Drift::Revocation => {
                w17_revoke(&separate, &scope);
                (None, Some(scope.authorization), false)
            }
            // A window lapses at decision time without changing the immutable grant row.
            Drift::Expiry => (Some(scope.authorization), None, false),
        };
        assert_eq!(
            w17_covering(&separate, &scope, admitted.task_id, decided),
            expected,
            "{drift:?}"
        );
        drop(separate);
        println!("W17-IDENTITY A2 {drift:?} snapshot {snapshot_authority:?} current {expected:?}");
        let before = w17_snapshot(&raw, &format!("A2 {drift:?} before admission"));
        if matches!(drift, Drift::Expiry) {
            assert_eq!(before, snapshot);
        } else {
            assert_ne!(before, snapshot);
        }
        let parts = Parts::new("grant-drift");
        let result = harness.store.admit_candidate(&commit(
            &scope,
            &admitted,
            &BTreeSet::new(),
            &parts,
            &scope.template,
            decided,
        ));
        let after = w17_snapshot(&raw, &format!("A2 {drift:?} after refusal"));
        let rule = if matches!(drift, Drift::Expiry) {
            "the stored authorization does not arm this task now"
        } else {
            "the task's covering authorization changed"
        };
        assert_eq!(
            result,
            Err(RepositoryError::Conflict {
                subject: "admission",
                rule
            }),
            "{drift:?}"
        );
        assert_eq!(
            after, before,
            "{drift:?}: grant drift must leave every row intact"
        );
    }
}

#[test]
fn w17_guard_a3_replays_exact_identity_and_refuses_same_key_conflicts_after_reopen() {
    let harness = Harness::new();
    let scope = harness.scope("replay-identity");
    let admitted = w17_admission(&harness, &scope);
    let alternate_task = harness.task(&scope, "Other task", TaskState::Ready);
    let alternate = ExecutionAuthorizationId::generate();
    FixtureGrant::omitted(
        alternate,
        WorkScope::Task {
            task_id: alternate_task,
        },
    )
    .record(&harness.store, &scope, "replay-other");
    let parts = Parts::new("replay-identity");
    let peers = BTreeSet::new();
    let original = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    let first = harness
        .store
        .admit_candidate(&original)
        .expect("original admission");
    let durable = w17_snapshot(&harness.raw(), "A3 original committed");
    let exact = |store: &SqliteStore| {
        let replayed = store.admit_candidate(&original).expect("exact replay");
        assert_eq!(
            replayed,
            AdmissionOutcome {
                replayed: true,
                ..first.clone()
            }
        );
    };
    assert!(!first.replayed);
    exact(&harness.store);
    assert_eq!(w17_snapshot(&harness.raw(), "A3 exact replay"), durable);
    let harness = harness.reopen();
    exact(&harness.store);
    let raw = harness.raw();
    assert_eq!(w17_snapshot(&raw, "A3 reopened replay"), durable);

    for authorization_id in [Some(alternate), None] {
        let changed = AdmittedCandidate {
            authorization_id,
            ..admitted.clone()
        };
        let changed_request = commit(&scope, &changed, &peers, &parts, &scope.template, now());
        let result = harness.store.admit_candidate(&changed_request);
        let after = w17_snapshot(&raw, &format!("A3 changed grant {authorization_id:?}"));
        assert_eq!(
            result,
            Err(RepositoryError::Conflict {
                subject: "admission",
                rule: "the launch receipt belongs to another authorization",
            }),
            "A3 changed authorization must refuse even with identical key, target and intent",
        );
        assert_eq!(after, durable);
    }

    let mut other_parts = Parts::new("replay-target");
    other_parts.launch_key = parts.launch_key.clone();
    let target_changed = commit(
        &scope,
        &admitted,
        &peers,
        &other_parts,
        &scope.template,
        now(),
    );
    let mut intent_changed = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    intent_changed.launch.intent = document("different-launch-intent");
    for (label, request) in [("target", target_changed), ("intent", intent_changed)] {
        let result = harness.store.admit_candidate(&request);
        let after = w17_snapshot(&raw, &format!("A3 changed {label}"));
        assert_eq!(
            result,
            Err(DomainError::invalid(
                "CommandReceipt",
                "idempotency key reused with a different target or intent",
            )
            .into()),
            "A3 changed {label} must refuse",
        );
        assert_eq!(after, durable);
    }
}

/// Only a synthetic fixture's event bytes can be rewritten. Reinstate the
/// original immutable trigger in the same transaction as the corruption.
fn w17_replace_recovery_evidence(
    disposable: &mut Connection,
    event: AdmissionEventId,
    evidence: &CanonicalDocument,
    hash: &ContentHash,
) {
    let transaction = disposable.transaction().unwrap();
    let trigger: String = transaction
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE name = 'scheduler_admission_events_no_update'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    transaction
        .execute_batch("DROP TRIGGER scheduler_admission_events_no_update")
        .unwrap();
    assert_eq!(transaction.execute(
        "UPDATE scheduler_admission_events SET evidence = ?1, evidence_hash = ?2 WHERE id = ?3",
        (evidence.json(), hash.as_str(), event.to_string()),
    ).unwrap(), 1);
    transaction.execute_batch(&trigger).unwrap();
    transaction.commit().unwrap();
}

#[test]
fn w17_guard_a4_rejects_corrupt_or_misjoined_recovery_evidence() {
    let harness = Harness::new();
    let scope = harness.scope("recovery-identity");
    let admitted = w17_admission(&harness, &scope);
    let other = harness.scope("recovery-other-project");
    let other_task = harness.task(&scope, "Other recovery task", TaskState::Ready);
    let parts = Parts::new("recovery-identity");
    let peers = BTreeSet::new();
    let original = recovery_document(&admitted);
    let mut request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    request.evidence = original.clone();
    harness
        .store
        .admit_candidate(&request)
        .expect("joined admission");
    let read = || {
        harness
            .store
            .recoverable_admission(scope.project, parts.team_run, parts.agent_run)
    };
    let mut raw = harness.raw();
    let durable = w17_snapshot(&raw, "A4 joined before recovery");
    let recovered = read().unwrap().expect("correctly joined admission");
    assert_eq!(recovered.admitted, admitted);
    assert_eq!(recovered.launch_key, parts.launch_key);
    assert_eq!(w17_snapshot(&raw, "A4 joined after recovery"), durable);

    let mut altered: serde_json::Value = original.deserialize().unwrap();
    altered["note"] = "altered canonical bytes".into();
    let altered = CanonicalDocument::from_value(&altered).unwrap();
    assert_ne!(altered.hash(), original.hash());
    w17_replace_recovery_evidence(&mut raw, parts.admission, &altered, original.hash());
    let before = w17_snapshot(&raw, "A4 altered bytes and old digest before");
    assert_eq!(
        read().unwrap_err(),
        DomainError::invalid(
            "CanonicalDocument",
            "stored digest does not match the stored bytes"
        )
        .into(),
    );
    assert_eq!(
        w17_snapshot(&raw, "A4 altered bytes and old digest after"),
        before
    );

    for (label, wrong) in [
        (
            "project",
            AdmittedCandidate {
                project_id: other.project,
                ..admitted.clone()
            },
        ),
        (
            "task",
            AdmittedCandidate {
                task_id: other_task,
                ordering: OrderingInputs {
                    task_id: other_task,
                    ..admitted.ordering
                },
                ..admitted.clone()
            },
        ),
        (
            "authorization",
            AdmittedCandidate {
                authorization_id: Some(other.authorization),
                ..admitted.clone()
            },
        ),
    ] {
        let evidence = recovery_document(&wrong);
        CanonicalDocument::from_stored(evidence.json(), evidence.hash()).unwrap();
        w17_replace_recovery_evidence(&mut raw, parts.admission, &evidence, evidence.hash());
        let before = w17_snapshot(&raw, &format!("A4 wrong {label} before"));
        let result = read();
        let after = w17_snapshot(&raw, &format!("A4 wrong {label} after"));
        assert_eq!(
            result,
            Err(w17_budget_hold()),
            "A4 digest-valid wrong {label} identity must refuse",
        );
        assert_eq!(after, before);
    }
    w17_replace_recovery_evidence(&mut raw, parts.admission, &original, original.hash());
    assert_eq!(w17_snapshot(&raw, "A4 restored fixture"), durable);
    assert_eq!(read().unwrap().unwrap().admitted, admitted);
}

#[test]
fn w17_guard_a5_rolls_back_a_late_lease_event_write() {
    let harness = Harness::new();
    let scope = harness.scope("rollback-late");
    let admitted = w17_admission(&harness, &scope);
    let parts = Parts::new("rollback-late");
    let peers = BTreeSet::new();
    let request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    let raw = harness.raw();
    let before = w17_snapshot(&raw, "A5 before injection");
    // The trigger fires only after each named earlier write is visible within
    // the admission transaction. No SQLite error text is exposed by the store.
    raw.execute_batch(&format!(
        "CREATE TRIGGER w17_abort_worktree_acquire BEFORE INSERT ON lease_events
         WHEN NEW.lease_id = '{worktree}' AND NEW.event = 'acquired'
           AND EXISTS (SELECT 1 FROM team_runs WHERE id = '{team}')
           AND EXISTS (SELECT 1 FROM agent_runs WHERE id = '{agent}')
           AND EXISTS (SELECT 1 FROM command_receipts WHERE id = '{receipt}')
           AND EXISTS (SELECT 1 FROM command_outbox WHERE receipt_id = '{receipt}')
           AND EXISTS (SELECT 1 FROM runtime_events WHERE command_receipt_id = '{receipt}'
                            AND event_kind = 'command_intent')
           AND EXISTS (SELECT 1 FROM scheduler_admission_events WHERE id = '{admission}')
           AND EXISTS (SELECT 1 FROM resource_leases WHERE id = '{worktree}')
           AND EXISTS (SELECT 1 FROM lease_events WHERE lease_id = '{module}' AND event = 'acquired')
         BEGIN SELECT RAISE(ABORT, 'W17 late fixture write'); END;",
        worktree = parts.worktree_lease, team = parts.team_run, agent = parts.agent_run,
        receipt = parts.receipt, admission = parts.admission, module = parts.module_lease,
    )).unwrap();

    let result = harness.store.admit_candidate(&request);
    let after = w17_snapshot(&raw, "A5 after injected failure");
    assert_eq!(
        result,
        Err(RepositoryError::Conflict {
            subject: "storage",
            rule: "a uniqueness, check or immutability constraint refused the write",
        }),
    );
    assert_eq!(after, before, "A5 every earlier write must roll back");

    raw.execute_batch("DROP TRIGGER w17_abort_worktree_acquire")
        .unwrap();
    drop(raw);
    let harness = harness.reopen();
    let raw = harness.raw();
    assert_eq!(w17_snapshot(&raw, "A5 reopened after rollback"), before);
    let outcome = harness
        .store
        .admit_candidate(&request)
        .expect("same fixture with trigger removed");
    assert!(!outcome.replayed);
    assert_eq!(outcome.admission_event_id, parts.admission);
    assert_eq!(outcome.receipt.id, parts.receipt);
    assert_eq!(outcome.module_lease_id, Some(parts.module_lease));
    assert_eq!(outcome.worktree_lease_id, Some(parts.worktree_lease));
    w17_snapshot(&raw, "A5 success without injected trigger");
}

// ---------------------------------------------------------------------------
// Lease lifecycle
// ---------------------------------------------------------------------------

/// Admit one task and return its scope, parts and module lease.
fn admitted_with_module(harness: &Harness, label: &str) -> (Scope, Parts) {
    let scope = harness.scope(label);
    let task = harness.task(&scope, "Leased task", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, Some(module("directory.app")), None);
    let peers = BTreeSet::new();
    let parts = Parts::new(label);
    harness
        .store
        .admit_candidate(&commit(
            &scope,
            &admitted,
            &peers,
            &parts,
            &scope.template,
            now(),
        ))
        .expect("the admission commits");
    (scope, parts)
}

#[test]
fn a_renewal_rotates_the_token_and_an_old_token_can_neither_renew_nor_release() {
    let harness = Harness::new();
    let (scope, parts) = admitted_with_module(&harness, "fencing");

    let renewed = harness
        .store
        .renew_lease(&LeaseRenewal {
            project_id: scope.project,
            lease_id: parts.module_lease,
            presented_token: 1,
            expires_at: later(600),
            renewed_at: later(60),
        })
        .expect("the holder renews with the current token");
    assert_eq!(renewed.fencing_token, 2);
    assert_eq!(renewed.expires_at, later(600));
    assert!(renewed.is_active());

    // The stale holder: it was asleep while the lease was renewed, and the token
    // it remembers is no longer the one on the row.
    let stale_renew = harness.store.renew_lease(&LeaseRenewal {
        project_id: scope.project,
        lease_id: parts.module_lease,
        presented_token: 1,
        expires_at: later(900),
        renewed_at: later(120),
    });
    assert!(
        matches!(stale_renew, Err(RepositoryError::Conflict { .. })),
        "{stale_renew:?}"
    );

    let receipt = release_receipt(&harness, &scope, "stale-release");
    let stale_release = harness.store.release_lease(&LeaseRelease {
        project_id: scope.project,
        lease_id: parts.module_lease,
        presented_token: 1,
        receipt_id: receipt,
        released_at: later(120),
    });
    assert!(
        matches!(stale_release, Err(RepositoryError::Conflict { .. })),
        "a stale holder must not be able to release work it no longer owns: {stale_release:?}"
    );

    // A renewal that does not move the expiry forward spends a token for nothing.
    let backwards = harness.store.renew_lease(&LeaseRenewal {
        project_id: scope.project,
        lease_id: parts.module_lease,
        presented_token: 2,
        expires_at: later(300),
        renewed_at: later(120),
    });
    assert!(matches!(backwards, Err(RepositoryError::Conflict { .. })));

    // The current holder still can, and the history records every step.
    harness
        .store
        .release_lease(&LeaseRelease {
            project_id: scope.project,
            lease_id: parts.module_lease,
            presented_token: 2,
            receipt_id: release_receipt(&harness, &scope, "real-release"),
            released_at: later(180),
        })
        .expect("the current holder releases");
    assert_eq!(
        harness
            .store
            .lease_history(scope.project, parts.module_lease)
            .expect("the history is readable"),
        vec![
            (1, LeaseEventKind::Acquired, 1),
            (2, LeaseEventKind::Renewed, 2),
            (3, LeaseEventKind::Released, 2),
        ]
    );
}

/// A receipt a release can cite. Any recorded command in the project will do;
/// what matters is that the release is receipt-backed rather than inferred.
fn release_receipt(harness: &Harness, scope: &Scope, label: &str) -> CommandReceiptId {
    let receipt_id = CommandReceiptId::generate();
    harness
        .store
        .record_intent(&NewCommandIntent {
            project_id: scope.project,
            receipt_id,
            idempotency_key: IdempotencyKey::parse(&format!("release-{label}"))
                .expect("a valid key"),
            kind: CommandKind::ResumeTask,
            target: AggregateRef::Task {
                task_id: harness.task(scope, "Release carrier", TaskState::Ready),
            },
            target_revision: AggregateRevision::INITIAL,
            intent: document(&format!("release-intent-{label}")),
            payload: document(&format!("release-payload-{label}")),
            desired: None,
            not_before: now(),
            created_at: now(),
        })
        .expect("the release receipt is recorded");
    receipt_id
}

#[test]
fn a_lapsed_lease_is_reclaimable_and_says_nothing_about_the_run_that_held_it() {
    let harness = Harness::new();
    let (first_scope, first_parts) = admitted_with_module(&harness, "lapse");

    let before = harness
        .store
        .get_agent_run(first_scope.project, first_parts.agent_run)
        .expect("the run is readable")
        .expect("the run exists");
    assert_eq!(before.projection.lifecycle, RunLifecycle::Queued);

    // The lease was taken at 09:00 and lives 300 seconds. At 09:10 it has lapsed,
    // so the module is free — and a second project may take it.
    let reclaim_at = later(600);
    assert!(
        harness
            .store
            .active_module_claims(reclaim_at)
            .expect("the claims are readable")
            .is_empty(),
        "a lapsed lease does not hold its module"
    );

    let second_scope = harness.scope("lapse-reclaim");
    let task = harness.task(&second_scope, "Reclaimer", TaskState::Ready);
    let admitted = harness.admitted(&second_scope, task, Some(module("directory.app")), None);
    let peers = BTreeSet::new();
    let parts = Parts::new("lapse-reclaim");
    let outcome = harness
        .store
        .admit_candidate(&commit(
            &second_scope,
            &admitted,
            &peers,
            &parts,
            &second_scope.template,
            reclaim_at,
        ))
        .expect("a lapsed module is reclaimable");
    assert_eq!(outcome.reclaimed, vec![first_parts.module_lease]);

    // The lapsed lease is expired, not released: nobody decided it, so there is no
    // receipt — and the expiry is recorded as its own kind of event.
    let lapsed = harness
        .store
        .get_lease(first_scope.project, first_parts.module_lease)
        .expect("the lease is readable")
        .expect("the lease exists");
    assert!(!lapsed.is_active());
    assert!(lapsed.expired_at.is_some());
    assert!(
        lapsed.released_at.is_none(),
        "an expiry is not a release: nobody decided it"
    );
    assert_eq!(
        harness
            .store
            .lease_history(first_scope.project, first_parts.module_lease)
            .expect("the history is readable"),
        vec![
            (1, LeaseEventKind::Acquired, 1),
            (2, LeaseEventKind::Expired, 1),
        ]
    );

    // **The invariant that matters most.** Losing a lease concludes nothing about
    // the work: the run is exactly as it was, still open, with no terminal
    // evidence and no outcome invented for it.
    let after = harness
        .store
        .get_agent_run(first_scope.project, first_parts.agent_run)
        .expect("the run is readable")
        .expect("the run exists");
    assert_eq!(after.projection.lifecycle, RunLifecycle::Queued);
    assert!(after.terminal.is_none());
    assert!(after.closed_at.is_none());
    assert_eq!(after, before);

    // The successor records what it took the place over from.
    let successor = harness
        .store
        .get_lease(second_scope.project, parts.module_lease)
        .expect("the lease is readable")
        .expect("the lease exists");
    assert_eq!(
        successor.renewed_from_lease_id,
        Some(first_parts.module_lease)
    );
    assert_eq!(successor.fencing_token, 1);

    // And the reclaimed lease is beyond renewal or release, whatever token is
    // presented.
    assert!(
        harness
            .store
            .renew_lease(&LeaseRenewal {
                project_id: first_scope.project,
                lease_id: first_parts.module_lease,
                presented_token: 1,
                expires_at: later(1_200),
                renewed_at: later(700),
            })
            .is_err(),
        "an expired lease is reclaimed by a new lease, never revived"
    );
}

/// Reclaim lineage names a lease on the *same* place, never on the other one the
/// admission also claimed.
///
/// The mutant this kills is a single pooled list of everything the admission
/// reclaimed: with a module and a worktree both being taken over, the worktree
/// lease would cite the lease the module was reclaimed from — a link to a claim on
/// a different place, which is the one thing this column must not say.
#[test]
fn each_reclaimed_place_gives_its_own_lease_its_own_lineage() {
    let harness = Harness::new();
    let peers = BTreeSet::new();

    // A first admission holding both a module and a tree, at a short expiry.
    let first = harness.scope("lineage-first");
    let first_task = harness.task(&first, "First holder", TaskState::Ready);
    let first_admitted = harness.admitted(
        &first,
        first_task,
        Some(module("directory.app")),
        Some(name("/trees/one")),
    );
    let first_parts = Parts::new("lineage-first");
    harness
        .store
        .admit_candidate(&commit(
            &first,
            &first_admitted,
            &peers,
            &first_parts,
            &first.template,
            now(),
        ))
        .expect("the first admission commits");

    // Both leases lapse, and a second admission takes over both places at once.
    let reclaim_at = later(600);
    let second = harness.scope("lineage-second");
    let second_task = harness.task(&second, "Reclaimer", TaskState::Ready);
    let second_admitted = harness.admitted(
        &second,
        second_task,
        Some(module("directory.app")),
        Some(name("/trees/one")),
    );
    let second_parts = Parts::new("lineage-second");
    let outcome = harness
        .store
        .admit_candidate(&commit(
            &second,
            &second_admitted,
            &peers,
            &second_parts,
            &second.template,
            reclaim_at,
        ))
        .expect("both lapsed places are reclaimable");
    assert_eq!(outcome.reclaimed.len(), 2);

    let module_lease = harness
        .store
        .get_lease(second.project, second_parts.module_lease)
        .expect("the lease is readable")
        .expect("the lease exists");
    let worktree_lease = harness
        .store
        .get_lease(second.project, second_parts.worktree_lease)
        .expect("the lease is readable")
        .expect("the lease exists");
    assert_eq!(
        module_lease.renewed_from_lease_id,
        Some(first_parts.module_lease),
        "the module lease cites the module lease it took over from"
    );
    assert_eq!(
        worktree_lease.renewed_from_lease_id,
        Some(first_parts.worktree_lease),
        "the worktree lease cites the worktree lease it took over from"
    );
    assert_ne!(
        module_lease.renewed_from_lease_id,
        worktree_lease.renewed_from_lease_id
    );
}

/// A lease that was renewed and *then* lapsed is still reclaimable, and its expiry
/// is recorded at the token it actually ended on.
///
/// The two halves are one fact. `resource_leases_require_lease_event` matches the
/// appended event against the token on the row, so an expiry logged at the wrong
/// token is not merely mis-recorded — it is refused, and the place becomes
/// permanently unreclaimable. The mutant this kills is an expiry that assumes the
/// first token instead of reading the one the lease is holding.
#[test]
fn a_renewed_lease_that_lapses_is_reclaimable_at_the_token_it_ended_on() {
    let harness = Harness::new();
    let (first_scope, first_parts) = admitted_with_module(&harness, "renewed-lapse");

    harness
        .store
        .renew_lease(&LeaseRenewal {
            project_id: first_scope.project,
            lease_id: first_parts.module_lease,
            presented_token: 1,
            expires_at: later(600),
            renewed_at: later(60),
        })
        .expect("the holder renews");

    // Past the renewed expiry, so the place has lapsed at token 2.
    let reclaim_at = later(900);
    let second = harness.scope("renewed-lapse-next");
    let task = harness.task(&second, "Reclaimer", TaskState::Ready);
    let admitted = harness.admitted(&second, task, Some(module("directory.app")), None);
    let peers = BTreeSet::new();
    let parts = Parts::new("renewed-lapse-next");
    let outcome = harness
        .store
        .admit_candidate(&commit(
            &second,
            &admitted,
            &peers,
            &parts,
            &second.template,
            reclaim_at,
        ))
        .expect("a renewed lease that lapsed is still reclaimable");
    assert_eq!(outcome.reclaimed, vec![first_parts.module_lease]);

    assert_eq!(
        harness
            .store
            .lease_history(first_scope.project, first_parts.module_lease)
            .expect("the history is readable"),
        vec![
            (1, LeaseEventKind::Acquired, 1),
            (2, LeaseEventKind::Renewed, 2),
            (3, LeaseEventKind::Expired, 2),
        ],
        "the expiry is recorded at the token the lease was actually holding"
    );
}

#[test]
fn a_lease_may_not_be_renewed_once_the_run_it_protects_has_closed() {
    let harness = Harness::new();
    let (scope, parts) = admitted_with_module(&harness, "closed-run");

    // The closed run is the *precondition* here, not the subject: what is under
    // test is the lease rule. So the run is closed with direct SQL, the way
    // `schema_v1.rs` builds its preconditions, rather than through a closure path
    // whose own evidence rules belong to another ticket's suite.
    let closure_receipt = release_receipt(&harness, &scope, "closure");
    let connection = harness.raw();
    connection
        .execute(
            "UPDATE agent_runs
             SET lifecycle = 'parked', derived_state = 'terminal',
                 terminal_outcome = 'abandoned', terminal_source_kind = 'operator_abandon',
                 terminal_receipt_id = ?1, terminal_evidence_hash = ?2, closed_at = ?3,
                 revision = revision + 1
             WHERE project_id = ?4 AND id = ?5",
            rusqlite::params![
                closure_receipt.to_string(),
                "0".repeat(64),
                later(60).to_string(),
                scope.project.to_string(),
                parts.agent_run.to_string()
            ],
        )
        .expect("the run is closed");

    let error = harness.store.renew_lease(&LeaseRenewal {
        project_id: scope.project,
        lease_id: parts.module_lease,
        presented_token: 1,
        expires_at: later(600),
        renewed_at: later(120),
    });
    assert!(
        matches!(error, Err(RepositoryError::Conflict { .. })),
        "a lease exists to protect work, and this work is over: {error:?}"
    );
}

// ---------------------------------------------------------------------------
// The record
// ---------------------------------------------------------------------------

#[test]
fn refusals_are_recorded_and_neither_the_decision_nor_the_history_can_be_rewritten() {
    let harness = Harness::new();
    let scope = harness.scope("record");
    let task = harness.task(&scope, "Refused task", TaskState::Ready);

    let rejection = RecordedRejection::new(
        scope.project,
        task,
        RejectionCode::CapacityExhausted,
        &[RejectionEvidence::Capacity {
            limit: CapacityLimitKind::Global,
            remaining: 0,
        }],
    )
    .expect("the refusal canonicalizes");
    harness
        .store
        .record_admission_rejections(now(), std::slice::from_ref(&rejection))
        .expect("the refusal is recorded");

    let connection = harness.raw();
    assert_eq!(
        count(
            &connection,
            "SELECT count(*) FROM scheduler_admission_events
             WHERE decision = 'rejected' AND rejection_code = 'capacity_exhausted'"
        ),
        1
    );
    // A refusal started nothing, so it holds nothing.
    assert_eq!(
        count(
            &connection,
            "SELECT count(*) FROM scheduler_admission_events
             WHERE decision = 'rejected'
               AND (agent_run_id IS NOT NULL OR team_run_id IS NOT NULL
                    OR launch_receipt_id IS NOT NULL OR authorization_id IS NOT NULL)"
        ),
        0
    );
    assert_eq!(
        count(&connection, "SELECT count(*) FROM resource_leases"),
        0,
        "a refusal takes no place"
    );

    for statement in [
        "UPDATE scheduler_admission_events SET rejection_code = 'task_not_ready'",
        "DELETE FROM scheduler_admission_events",
    ] {
        assert!(
            connection.execute(statement, []).is_err(),
            "an admission decision is immutable: `{statement}` must be refused"
        );
    }
}

/// A lease stops being active only *because its history says so*.
///
/// This is the invariant the database owes on its own. The store appends the event
/// before it moves the row, but "the store does it correctly" is not the claim:
/// `lease_events` is where an audit reads which holder was authoritative when, and
/// a direct `UPDATE` that ends a lease without an event would leave that record
/// silently incomplete.
///
/// The mutants this kills are the two halves of the hole: a trigger that checks
/// only the *shape* of an update and not whether it was recorded, and one that
/// lets a termination rotate the fencing token in the same statement — so the
/// token a lease ended on would be a value nothing ever logged.
#[test]
fn ending_a_lease_by_direct_sql_without_its_event_is_refused() {
    let harness = Harness::new();
    let (scope, parts) = admitted_with_module(&harness, "require-event");
    let connection = harness.raw();
    let lease = parts.module_lease.to_string();
    let project = scope.project.to_string();

    // 1. A release with no `released` row anywhere.
    let receipt = release_receipt(&harness, &scope, "forged").to_string();
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET released_at = ?1, release_receipt_id = ?2
                 WHERE project_id = ?3 AND id = ?4",
                rusqlite::params![later(60).to_string(), receipt, project, lease],
            )
            .is_err(),
        "a release with no appended event must be refused"
    );

    // 2. An expiry with no `expired` row.
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET expired_at = ?1
                 WHERE project_id = ?2 AND id = ?3",
                rusqlite::params![later(60).to_string(), project, lease],
            )
            .is_err(),
        "an expiry with no appended event must be refused"
    );

    // 3. A renewal that rotates the token with nothing logging the rotation.
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET fencing_token = 2, expires_at = ?1
                 WHERE project_id = ?2 AND id = ?3",
                rusqlite::params![later(600).to_string(), project, lease],
            )
            .is_err(),
        "a token rotation with no appended event must be refused"
    );

    // 4. An event of the *wrong kind* does not satisfy the requirement. An
    //    `expired` row is not evidence of a release, however real it is.
    connection
        .execute(
            "INSERT INTO lease_events
                 (project_id, lease_id, sequence, event, fencing_token, receipt_id, occurred_at)
             VALUES (?1, ?2, 2, 'expired', 1, NULL, ?3)",
            rusqlite::params![project, lease, later(60).to_string()],
        )
        .expect("the history is append-only, not unwritable");
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET released_at = ?1, release_receipt_id = ?2
                 WHERE project_id = ?3 AND id = ?4",
                rusqlite::params![later(60).to_string(), receipt, project, lease],
            )
            .is_err(),
        "an `expired` event is not evidence of a release"
    );

    // 5. An event at the *wrong instant* does not satisfy it either: the row and
    //    its evidence have to agree about when it happened.
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET expired_at = ?1
                 WHERE project_id = ?2 AND id = ?3",
                rusqlite::params![later(120).to_string(), project, lease],
            )
            .is_err(),
        "an expiry must record the instant its event recorded"
    );

    // 6. Matching kind, token and instant: the update the appended event actually
    //    accounts for is admitted. The trigger binds the row to its history rather
    //    than freezing the row, which is what keeps a claim releasable at all.
    connection
        .execute(
            "UPDATE resource_leases SET expired_at = ?1
             WHERE project_id = ?2 AND id = ?3",
            rusqlite::params![later(60).to_string(), project, lease],
        )
        .expect("the expiry its own event records is admitted");
    let lease_row = harness
        .store
        .get_lease(scope.project, parts.module_lease)
        .expect("the lease is readable")
        .expect("the lease exists");
    assert!(!lease_row.is_active());
    assert_eq!(
        lease_row.fencing_token, 1,
        "ending a lease freezes the token it ended on"
    );
}

/// A release must record the instant its own event recorded.
///
/// Its own test because `ux_lease_events_terminal` allows one terminal event per
/// lease, so a lease that already carries a planted `expired` row cannot also be
/// used to probe the release clause.
///
/// The mutant this kills is a trigger that matches only the event's *kind*: a
/// `released` row appended for one instant would then license a release recorded
/// at any other, and the row and its evidence would disagree about when the claim
/// ended.
#[test]
fn a_release_must_record_the_instant_its_event_recorded() {
    let harness = Harness::new();
    let (scope, parts) = admitted_with_module(&harness, "release-instant");
    let connection = harness.raw();
    let lease = parts.module_lease.to_string();
    let project = scope.project.to_string();
    let receipt = release_receipt(&harness, &scope, "release-instant").to_string();

    // A real `released` event, at 09:01.
    connection
        .execute(
            "INSERT INTO lease_events
                 (project_id, lease_id, sequence, event, fencing_token, receipt_id, occurred_at)
             VALUES (?1, ?2, 2, 'released', 1, ?3, ?4)",
            rusqlite::params![project, lease, receipt, later(60).to_string()],
        )
        .expect("the event is appended");

    // A release claiming 09:02 is not the release that event records.
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET released_at = ?1, release_receipt_id = ?2
                 WHERE project_id = ?3 AND id = ?4",
                rusqlite::params![later(120).to_string(), receipt, project, lease],
            )
            .is_err(),
        "a release at another instant is not the one the event records"
    );

    // At the instant the event records, it is admitted.
    connection
        .execute(
            "UPDATE resource_leases SET released_at = ?1, release_receipt_id = ?2
             WHERE project_id = ?3 AND id = ?4",
            rusqlite::params![later(60).to_string(), receipt, project, lease],
        )
        .expect("the release its own event records is admitted");
    let released = harness
        .store
        .get_lease(scope.project, parts.module_lease)
        .expect("the lease is readable")
        .expect("the lease exists");
    assert_eq!(released.released_at, Some(later(60)));
}

/// Ending a lease may not rotate its token or move its expiry.
///
/// The token a lease ended on is the one every later reader judges a stale holder
/// against, so a statement that ends the lease *and* moves it would leave that
/// comparison pointing at a value no holder ever held — even with a matching
/// event appended, because the event would be at the new token.
#[test]
fn a_termination_may_not_also_rotate_the_token_or_move_the_expiry() {
    let harness = Harness::new();
    let (scope, parts) = admitted_with_module(&harness, "freeze-on-end");
    let connection = harness.raw();
    let lease = parts.module_lease.to_string();
    let project = scope.project.to_string();

    // A perfectly well-formed `expired` event — at the token the update wants to
    // move to. The shape rule refuses the update anyway.
    connection
        .execute(
            "INSERT INTO lease_events
                 (project_id, lease_id, sequence, event, fencing_token, receipt_id, occurred_at)
             VALUES (?1, ?2, 2, 'expired', 2, NULL, ?3)",
            rusqlite::params![project, lease, later(60).to_string()],
        )
        .expect("the event is appended");
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET expired_at = ?1, fencing_token = 2
                 WHERE project_id = ?2 AND id = ?3",
                rusqlite::params![later(60).to_string(), project, lease],
            )
            .is_err(),
        "an expiry must not rotate the token"
    );
    assert!(
        connection
            .execute(
                "UPDATE resource_leases SET expired_at = ?1, expires_at = ?2
                 WHERE project_id = ?3 AND id = ?4",
                rusqlite::params![
                    later(60).to_string(),
                    later(900).to_string(),
                    project,
                    lease
                ],
            )
            .is_err(),
        "an expiry must not move the expiry it is ending on"
    );
}

/// The store's own release and expiry paths still work, and each leaves its event.
///
/// The negative tests above would also pass against a lease that had become
/// unreleasable, so this is the half that proves the trigger binds the row to its
/// history rather than freezing it.
#[test]
fn the_stores_own_release_and_expiry_paths_still_succeed_and_leave_their_evidence() {
    let harness = Harness::new();

    // Release, through the store.
    let (released_scope, released_parts) = admitted_with_module(&harness, "store-release");
    harness
        .store
        .release_lease(&LeaseRelease {
            project_id: released_scope.project,
            lease_id: released_parts.module_lease,
            presented_token: 1,
            receipt_id: release_receipt(&harness, &released_scope, "store-release"),
            released_at: later(60),
        })
        .expect("the holder releases through the store");
    let released = harness
        .store
        .get_lease(released_scope.project, released_parts.module_lease)
        .expect("the lease is readable")
        .expect("the lease exists");
    assert_eq!(released.released_at, Some(later(60)));
    assert!(released.expired_at.is_none());
    assert_eq!(
        harness
            .store
            .lease_history(released_scope.project, released_parts.module_lease)
            .expect("the history is readable"),
        vec![
            (1, LeaseEventKind::Acquired, 1),
            (2, LeaseEventKind::Released, 1),
        ]
    );

    // Renewal then release, so the terminal event is at a rotated token.
    let (renewed_scope, renewed_parts) = admitted_with_module(&harness, "store-renew");
    harness
        .store
        .renew_lease(&LeaseRenewal {
            project_id: renewed_scope.project,
            lease_id: renewed_parts.module_lease,
            presented_token: 1,
            expires_at: later(600),
            renewed_at: later(60),
        })
        .expect("the holder renews through the store");
    harness
        .store
        .release_lease(&LeaseRelease {
            project_id: renewed_scope.project,
            lease_id: renewed_parts.module_lease,
            presented_token: 2,
            receipt_id: release_receipt(&harness, &renewed_scope, "store-renew"),
            released_at: later(120),
        })
        .expect("the current holder releases");
    assert_eq!(
        harness
            .store
            .lease_history(renewed_scope.project, renewed_parts.module_lease)
            .expect("the history is readable"),
        vec![
            (1, LeaseEventKind::Acquired, 1),
            (2, LeaseEventKind::Renewed, 2),
            (3, LeaseEventKind::Released, 2),
        ],
        "the token on the row is always the token of its newest logged event"
    );

    // Expiry, through the admission that reclaims the place.
    let (lapsed_scope, lapsed_parts) = admitted_with_module(&harness, "store-expire");
    let reclaim_at = later(600);
    let reclaimer = harness.scope("store-expire-next");
    let task = harness.task(&reclaimer, "Reclaimer", TaskState::Ready);
    let admitted = harness.admitted(&reclaimer, task, Some(module("directory.app")), None);
    let peers = BTreeSet::new();
    let parts = Parts::new("store-expire-next");
    harness
        .store
        .admit_candidate(&commit(
            &reclaimer,
            &admitted,
            &peers,
            &parts,
            &reclaimer.template,
            reclaim_at,
        ))
        .expect("the lapsed place is reclaimable");
    assert_eq!(
        harness
            .store
            .lease_history(lapsed_scope.project, lapsed_parts.module_lease)
            .expect("the history is readable"),
        vec![
            (1, LeaseEventKind::Acquired, 1),
            (2, LeaseEventKind::Expired, 1),
        ]
    );
}

#[test]
fn a_lease_history_entry_can_be_neither_updated_nor_deleted() {
    let harness = Harness::new();
    let (_scope, _parts) = admitted_with_module(&harness, "immutable");
    let connection = harness.raw();
    for statement in [
        "UPDATE lease_events SET event = 'released'",
        "DELETE FROM lease_events",
        "DELETE FROM resource_leases",
    ] {
        assert!(
            connection.execute(statement, []).is_err(),
            "`{statement}` must be refused"
        );
    }
}

#[test]
fn the_decision_records_the_ordering_the_capacity_and_the_evidence_digest() {
    let harness = Harness::new();
    let scope = harness.scope("evidence");
    let task = harness.task(&scope, "Evidenced task", TaskState::Ready);
    let admitted = harness.admitted(&scope, task, None, None);
    let peers = BTreeSet::new();
    let parts = Parts::new("evidence");
    let request = commit(&scope, &admitted, &peers, &parts, &scope.template, now());
    let expected_digest = request.evidence.hash().clone();
    harness
        .store
        .admit_candidate(&request)
        .expect("the admission commits");

    let connection = harness.raw();
    let (stored_digest, authorization, decided_at): (String, String, String) = connection
        .query_row(
            "SELECT evidence_hash, authorization_id, decided_at
             FROM scheduler_admission_events WHERE decision = 'admitted'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("the decision is readable");
    assert_eq!(stored_digest, expected_digest.as_str());
    assert_eq!(authorization, scope.authorization.to_string());
    assert_eq!(decided_at, now().to_string());
}
