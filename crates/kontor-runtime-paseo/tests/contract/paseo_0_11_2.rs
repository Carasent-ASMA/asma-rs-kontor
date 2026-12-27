//! KR-08 / TEST-004: the adapter against the Paseo 0.11.2 contract baseline.
//!
//! Paseo 0.11 moved three facts this adapter depends on: keyed creation with a
//! durable lifecycle (`agent.create.request` + `creation.subscribe.request`),
//! caller-journaled message delivery (`agentRequestReceipts`), and the
//! permission lifecycle on the agent snapshot rather than in the transcript.
//! These tests pin the adapter to the shapes and guarantees the 0.11.2 source
//! defines; the host may run a later build, but this is the contract baseline
//! DEP-001 keeps separate from it.

use super::*;
use kontor_runtime::admission::ReplacedBinding;

const SERVER_INFO_0_11_2: &str = include_str!("../fixtures/paseo-0.11.2/protocol/server-info.json");
const AGENT_CREATE_RESPONSE: &str =
    include_str!("../fixtures/paseo-0.11.2/protocol/agent-create-response.json");
const CREATION_SUBSCRIBE_RESPONSE: &str =
    include_str!("../fixtures/paseo-0.11.2/protocol/creation-subscribe-response.json");
const CREATION_SUBSCRIBE_OUTCOME_UNKNOWN: &str =
    include_str!("../fixtures/paseo-0.11.2/protocol/creation-subscribe-outcome-unknown.json");

fn keyed(raw: &str, key: &str) -> serde_json::Value {
    v(&raw.replace("__IDEMPOTENCY_KEY__", key))
}

/// A daemon on the 0.11.2 baseline that can also carry an OpenCode posture.
fn paseo_0_11_2_daemon() -> RecordedPaseo {
    opencode_capable_daemon().announcing(&v(SERVER_INFO_0_11_2))
}

#[tokio::test]
async fn a_cold_adapter_proves_a_recorded_keyed_attempt_by_its_caller_supplied_id() {
    use kontor_core::id::ContentHash;

    let binding_id = RuntimeBindingId::generate();
    let native_id = binding_id.to_string();
    let recorded = paseo_0_11_2_daemon().journaling(&native_id, EPOCH_RAW, Vec::new());
    let (plane, workspace) = Plane::prepared(recorded).await;
    let request = keyed_opencode_launch(&plane, &workspace, binding_id).await;
    let intent = standard_intent(binding_id, run(RUN_IMPLEMENT));
    plane.daemon.set_answer_rpc(
        "agent.create.request",
        completed_answer(&intent, &native_id),
    );

    let (outcome, seen) = launch_recording(&plane, &request, false).await;
    outcome.expect("a recorded keyed attempt launches and binds exactly as before");
    assert_claim_bound(&plane, run(RUN_IMPLEMENT), "a recorded keyed launch");
    assert_eq!(plane.daemon.count("rpc agent.create.request"), 1);
    let [(attempt, true)] = seen.as_slice() else {
        panic!("one attempt, recorded before its keyed create: {seen:?}");
    };
    assert!(attempt.keyed, "a keyed create is recorded as keyed");
    assert_eq!(attempt.binding_id, binding_id);
    assert_eq!(attempt.intent_digest.to_string(), intent);
    assert_eq!(
        attempt.prompt_digest,
        ContentHash::of(b"bootstrap the role")
    );
    let attempt = attempt.clone();

    // The process dies: a cold adapter over the same recorded plane, with an
    // empty checkpoint of another generation and no binding restored.
    plane.daemon.set_answer_rpc(
        "fetch_agents_request",
        listing(&[&agent_for(&intent, &native_id)]),
    );
    journal_first_turn(&plane, &native_id);
    let Plane { daemon, adapter } = plane;
    drop(adapter);
    let cold = PaseoAdapter::new(
        config(),
        Box::new(Arc::clone(&daemon)),
        PaseoCheckpoint::fresh(2, name(HOST_KEY)),
    )
    .expect("an empty checkpoint restores");
    let before = RECOVERY_EFFECTS.map(|rpc| daemon.count(rpc));
    let identity = cold
        .lookup_launch_attempt(
            team_run(),
            run(RUN_IMPLEMENT),
            &slot("implement-a"),
            &attempt,
        )
        .await
        .unwrap_or_else(|error| {
            panic!(
                "the keyed native is proved: {error:?} after {:?}",
                daemon.calls()
            )
        });
    assert_eq!(
        identity.native_id.as_str(),
        native_id,
        "the caller-supplied native id"
    );
    assert_eq!(
        identity.generation, attempt.generation,
        "the original generation, not the cold one"
    );
    assert_eq!(
        RECOVERY_EFFECTS.map(|rpc| daemon.count(rpc)),
        before,
        "a passive read creates, archives, messages and subscribes nothing"
    );

    daemon.set_answer_rpc(
        "fetch_agents_request",
        listing(&[&agent_for(&intent, "agent-same-labels")]),
    );
    assert_recovery_held(
        &cold,
        &daemon,
        &attempt,
        run(RUN_IMPLEMENT),
        "another native under the same labels",
    )
    .await;
}

/// The 0.11.2 identity advertises the features this suite depends on.
#[test]
fn the_0_11_2_baseline_advertises_keyed_creation_and_delivery_receipts() {
    let identity = v(SERVER_INFO_0_11_2);
    let parsed: kontor_runtime_paseo::wire::PaseoServerInfo =
        serde_json::from_value(identity).expect("recorded server_info is the pinned shape");
    assert!(parsed.supports_creation_lifecycle());
    assert!(parsed.supports(kontor_runtime_paseo::wire::PaseoFeature::AgentRequestReceipts));
    assert!(
        kontor_runtime_paseo::wire::REQUIRED_FEATURES
            .contains(&kontor_runtime_paseo::wire::PaseoFeature::AgentRequestReceipts),
        "a daemon without caller-journaled receipts cannot be driven autonomously"
    );
    assert_eq!(parsed.version.as_deref(), Some("0.11.2"));
}

/// One OpenCode launch on a caller-chosen binding, so the test can name the
/// native id the keyed create must carry.
async fn keyed_opencode_launch(
    plane: &Plane,
    workspace: &WorkspaceBindingSnapshot,
    binding_id: RuntimeBindingId,
) -> LaunchRequest {
    plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_IMPLEMENT),
            binding_id,
            replaces: None,
            requested_at: at("2026-08-10T09:00:00Z"),
        })
        .await
        .expect("admission")
        .into_authority()
        .expect("an authority")
        .into_request(LaunchParts {
            scope: execution_scope(),
            display_name: name("Implement • KON-19"),
            agent_run_id: run(RUN_IMPLEMENT),
            team_run_id: team_run(),
            role_slot_id: slot("implement-a"),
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
        })
}

fn agent_for(intent: &str, native_id: &str) -> serde_json::Value {
    let mut agent = opencode_agent(intent, Some(true), false);
    agent["agent"]["id"] = serde_json::json!(native_id);
    agent
}

fn completed_answer(intent: &str, native_id: &str) -> serde_json::Value {
    let mut answer = keyed(AGENT_CREATE_RESPONSE, native_id);
    answer["agent"] = agent_for(intent, native_id)["agent"].clone();
    answer["creation"]["agentId"] = serde_json::json!(native_id);
    answer
}

fn completed_subscription(native_id: &str) -> serde_json::Value {
    let mut answer = keyed(CREATION_SUBSCRIBE_RESPONSE, native_id);
    answer["snapshot"]["agentId"] = serde_json::json!(native_id);
    answer
}

/// The launch's original first turn, journaled on `native_id`.
fn journal_first_turn(plane: &Plane, native_id: &str) {
    plane.daemon.append_journal_item(
        native_id,
        serde_json::json!({
            "type": "user_message",
            "text": "bootstrap the role",
            "clientMessageId": native_id,
        }),
    );
}

/// A keyed delivery's earlier seat is adopted only as the native its keyed
/// create claims, on its original first turn, with no further journal read; an
/// exact-intent seat under another native id holds the claim with no effect.
#[tokio::test]
async fn an_earlier_keyed_seat_is_adopted_only_as_its_keyed_native() {
    for keyed_native in [true, false] {
        let binding_id = RuntimeBindingId::generate();
        let native_id = binding_id.to_string();
        let recorded = paseo_0_11_2_daemon().journaling(&native_id, EPOCH_RAW, Vec::new());
        let (plane, workspace) = Plane::prepared(recorded).await;
        let request = keyed_opencode_launch(&plane, &workspace, binding_id).await;
        let intent = standard_intent(binding_id, run(RUN_IMPLEMENT));
        let found = if keyed_native {
            native_id.clone()
        } else {
            "another-native".to_owned()
        };
        plane.daemon.set_answer_rpc(
            "fetch_agents_request",
            listing(&[&agent_for(&intent, &found)]),
        );
        journal_first_turn(&plane, &native_id);

        let outcome = plane.adapter.launch(&request).await;
        if keyed_native {
            outcome.expect("the keyed earlier seat with its first turn is adopted");
        } else {
            let error = outcome
                .expect_err("an exact-intent seat under another native is not this create's");
            assert!(
                matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
                    if rule.contains("keyed create claims")),
                "held as unknown: {error:?}"
            );
            assert!(slot_is_held(&plane).await, "the claim is kept");
        }
        assert_no_effect(&plane, &found);
        assert_eq!(
            plane.daemon.count("rpc creation.subscribe.request"),
            0,
            "no further journal read"
        );
    }
}

/// Lose the create's reply and let the durable journal answer `journal`.
fn lost_with_journal(plane: &Plane, journal: serde_json::Value) {
    plane.daemon.lose_next_rpc("agent.create.request");
    plane
        .daemon
        .set_answer_rpc("creation.subscribe.request", journal);
}

/// The keyed lost-reply evidence: the journaled agent and its completed
/// durable record, its original first turn, and a label census that lists it
/// once the two censuses before the create have run.
fn lost_reply_evidence(plane: &Plane, native_id: &str, intent: &str) {
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", agent_for(intent, native_id));
    plane.daemon.set_answer_rpc(
        "creation.subscribe.request",
        completed_subscription(native_id),
    );
    for _ in 0..2 {
        plane
            .daemon
            .queue_answer_rpc("fetch_agents_request", v(AGENT_LIST_EMPTY));
    }
    plane.daemon.set_answer_rpc(
        "fetch_agents_request",
        listing(&[&agent_for(intent, native_id)]),
    );
    journal_first_turn(plane, native_id);
}

/// A keyed create keeps its claim whenever its answer or durable record
/// contradicts binding this launch, with the whole lost-reply evidence still
/// available to any read that would override it. A frame that is refused,
/// misrouted, of another type or invalid, and an answer that states an error or
/// another key, is held with no further read. A durable record that carries an
/// error, is incomplete, or names another key, kind or native is held without
/// fetching the agent or falling through to labels; a fetch that fails or
/// answers for another native is held too. One create, no prompt, no archive;
/// the lost reply itself is still adopted.
#[tokio::test]
async fn a_contradicted_keyed_create_keeps_the_claim_without_an_overriding_read() {
    type Setup = fn(&Plane, &str, &str);
    type Case = (&'static str, Setup, Option<&'static str>, usize, usize);
    const FRAME: &str = "not a valid frame";
    const CONFLICT: &str = "states an error";
    const RECORD: &str = "error-free record";
    const SETTLE: &str = "did not prove its outcome";
    let cases: [Case; 15] = [
        (
            "lost reply",
            |plane, native_id, _| lost_with_journal(plane, completed_subscription(native_id)),
            None,
            1,
            1,
        ),
        (
            "refused",
            |plane, _, _| plane.daemon.refuse_next_rpc("agent.create.request"),
            Some(FRAME),
            0,
            0,
        ),
        (
            "misrouted",
            |plane, _, _| plane.daemon.misroute_next_rpc("agent.create.request"),
            Some(FRAME),
            0,
            0,
        ),
        (
            "wrong response type",
            |plane, _, _| {
                plane
                    .daemon
                    .wrong_response_type_next_rpc("agent.create.request");
            },
            Some(FRAME),
            0,
            0,
        ),
        (
            "malformed",
            |plane, _, _| {
                plane.daemon.set_answer_rpc(
                    "agent.create.request",
                    serde_json::json!({ "agent": "not-an-agent" }),
                );
            },
            Some(FRAME),
            0,
            0,
        ),
        (
            "error beside success",
            |plane, native_id, intent| {
                let mut answer = completed_answer(intent, native_id);
                answer["error"] = serde_json::json!("synthetic refusal");
                plane.daemon.set_answer_rpc("agent.create.request", answer);
            },
            Some(CONFLICT),
            0,
            0,
        ),
        (
            "foreign answer key",
            |plane, native_id, intent| {
                let mut answer = completed_answer(intent, native_id);
                answer["creation"]["idempotencyKey"] = serde_json::json!("another-key");
                plane.daemon.set_answer_rpc("agent.create.request", answer);
            },
            Some(CONFLICT),
            0,
            0,
        ),
        (
            "journal error",
            |plane, native_id, _| {
                let mut journal = completed_subscription(native_id);
                journal["error"] = serde_json::json!("synthetic refusal");
                lost_with_journal(plane, journal);
            },
            Some("answered with an error"),
            1,
            0,
        ),
        (
            "journal snapshot error",
            |plane, native_id, _| {
                let mut journal = completed_subscription(native_id);
                journal["snapshot"]["error"] = serde_json::json!("synthetic failure");
                lost_with_journal(plane, journal);
            },
            Some(RECORD),
            1,
            0,
        ),
        (
            "foreign journal agent",
            |plane, native_id, _| {
                let mut journal = completed_subscription(native_id);
                journal["snapshot"]["agentId"] = serde_json::json!("another-native");
                lost_with_journal(plane, journal);
            },
            Some(RECORD),
            1,
            0,
        ),
        (
            "wrong journal kind",
            |plane, native_id, _| {
                let mut journal = completed_subscription(native_id);
                journal["snapshot"]["kind"] = serde_json::json!("worktree");
                lost_with_journal(plane, journal);
            },
            Some(RECORD),
            1,
            0,
        ),
        (
            "wrong journal key",
            |plane, native_id, _| {
                let mut journal = completed_subscription(native_id);
                journal["snapshot"]["idempotencyKey"] = serde_json::json!("another-key");
                lost_with_journal(plane, journal);
            },
            Some(RECORD),
            1,
            0,
        ),
        (
            "incomplete journal",
            |plane, native_id, _| {
                let mut journal = completed_subscription(native_id);
                journal["snapshot"]["phase"] = serde_json::json!("provisioning");
                lost_with_journal(plane, journal);
            },
            Some(RECORD),
            1,
            0,
        ),
        (
            "undecodable read",
            |plane, native_id, _| {
                lost_with_journal(plane, completed_subscription(native_id));
                plane.daemon.set_answer_rpc(
                    "fetch_agent_request",
                    serde_json::json!({ "agent": "not-an-agent" }),
                );
            },
            Some(SETTLE),
            1,
            1,
        ),
        (
            "moved native",
            |plane, native_id, intent| {
                lost_with_journal(plane, completed_subscription(native_id));
                plane
                    .daemon
                    .set_answer_rpc("fetch_agent_request", agent_for(intent, "another-native"));
            },
            Some(SETTLE),
            1,
            1,
        ),
    ];
    for (case, setup, rule_part, subscriptions, fetches) in cases {
        let binding_id = RuntimeBindingId::generate();
        let native_id = binding_id.to_string();
        let recorded = paseo_0_11_2_daemon().journaling(&native_id, EPOCH_RAW, Vec::new());
        let (plane, workspace) = Plane::prepared(recorded).await;
        let request = keyed_opencode_launch(&plane, &workspace, binding_id).await;
        let intent = standard_intent(binding_id, run(RUN_IMPLEMENT));
        lost_reply_evidence(&plane, &native_id, &intent);
        setup(&plane, &native_id, &intent);

        let outcome = plane.adapter.launch(&request).await;
        match rule_part {
            None => {
                outcome
                    .unwrap_or_else(|error| panic!("{case}: the lost reply is adopted: {error:?}"));
            }
            Some(rule_part) => {
                let error = outcome.expect_err(case);
                assert!(
                    matches!(&error, RuntimeError::DeliveryConfirmationUnknown { rule }
                        if rule.contains(rule_part)),
                    "{case}: held as unknown: {error:?}"
                );
                assert_eq!(
                    plane.daemon.count("rpc fetch_agent_timeline_request"),
                    0,
                    "{case}: nothing was adopted on a later read"
                );
                assert!(slot_is_held(&plane).await, "{case}: the claim is kept");
            }
        }
        assert_eq!(plane.daemon.count("rpc agent.create.request"), 1, "{case}");
        assert_eq!(
            plane.daemon.count("rpc creation.subscribe.request"),
            subscriptions,
            "{case}: journal reads"
        );
        assert_eq!(
            plane.daemon.count("rpc fetch_agent_request"),
            fetches,
            "{case}: agent fetches"
        );
        for rpc in [
            "rpc create_agent_request",
            "rpc send_agent_message_request",
            "rpc archive_agent_request",
        ] {
            assert_eq!(plane.daemon.count(rpc), 0, "{case}: {rpc}");
        }
    }
}

/// A1: the create carries the launch key and a caller-supplied native id, and
/// the prompt still rides on that one effect.
#[tokio::test]
async fn a_keyed_create_carries_the_launch_key_and_a_caller_supplied_agent_id() {
    let binding_id = RuntimeBindingId::generate();
    let native_id = binding_id.to_string();
    let recorded = paseo_0_11_2_daemon().journaling(&native_id, EPOCH_RAW, Vec::new());
    let (plane, workspace) = Plane::prepared(recorded).await;
    let request = keyed_opencode_launch(&plane, &workspace, binding_id).await;
    let intent = standard_intent(binding_id, run(RUN_IMPLEMENT));
    plane.daemon.set_answer_rpc(
        "agent.create.request",
        completed_answer(&intent, &native_id),
    );

    plane
        .adapter
        .launch(&request)
        .await
        .expect("a keyed create is admitted and bound");

    let sent = plane.daemon.sent_messages("agent.create.request");
    let [create] = sent.as_slice() else {
        panic!("exactly one keyed create was sent: {sent:?}")
    };
    assert_eq!(create["type"], "agent.create.request");
    assert_eq!(
        create["idempotencyKey"], native_id,
        "the launch key is the idempotency key, so a retry is the same operation"
    );
    assert_eq!(
        create["agentId"], native_id,
        "the caller supplies the native id the daemon will claim"
    );
    assert_eq!(
        create["initialPrompt"], "bootstrap the role",
        "the prompt still rides on the create rather than becoming a second effect"
    );
    assert_eq!(create["clientMessageId"], native_id);
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        0,
        "0.11.2 uses the lifecycle create, not the legacy spelling"
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        0,
        "and no separate first turn"
    );
}

/// A1: a lost create acknowledgement is settled from the durable creation
/// journal, so the same agent is adopted without a second create.
#[tokio::test]
async fn a_lost_keyed_create_acknowledgement_adopts_the_journaled_agent() {
    let binding_id = RuntimeBindingId::generate();
    let native_id = binding_id.to_string();
    let recorded = paseo_0_11_2_daemon().journaling(&native_id, EPOCH_RAW, Vec::new());
    let (plane, workspace) = Plane::prepared(recorded).await;
    let request = keyed_opencode_launch(&plane, &workspace, binding_id).await;
    let intent = standard_intent(binding_id, run(RUN_IMPLEMENT));
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", agent_for(&intent, &native_id));
    plane.daemon.set_answer_rpc(
        "creation.subscribe.request",
        completed_subscription(&native_id),
    );
    plane.daemon.append_journal_item(
        &native_id,
        serde_json::json!({
            "type": "user_message",
            "text": "bootstrap the role",
            "clientMessageId": native_id,
        }),
    );

    plane.daemon.lose_next_rpc("agent.create.request");
    plane
        .adapter
        .launch(&request)
        .await
        .expect("the journal settles the lost create");

    assert_eq!(
        plane.daemon.count("rpc agent.create.request"),
        1,
        "the create is attempted once; the retry is a read"
    );
    assert_eq!(
        plane.daemon.count("rpc creation.subscribe.request"),
        1,
        "the durable journal is the settling evidence"
    );
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        0,
        "never a legacy create as a fallback"
    );
}

/// A keyed lost reply proves the original prompt on its journaled native, not
/// only the id. A first turn under the launch's id with another body or no
/// text, or one after an earlier different user turn, holds exactly the claim
/// after the one create and one journal read, with no prompt, archive or legacy
/// create; ordinary later work after the original turn is still adopted.
#[tokio::test]
async fn a_keyed_recovery_proves_the_original_prompt_not_only_its_id() {
    type Journal = fn(&Plane, &str);
    let cases: [(&str, Journal, Option<&str>); 4] = [
        (
            "another body",
            |plane, id| {
                plane.daemon.append_journal_item(
                    id,
                    serde_json::json!({
                        "type": "user_message",
                        "text": "another prompt",
                        "clientMessageId": id,
                    }),
                );
            },
            Some("exact prompt"),
        ),
        (
            "no text",
            |plane, id| {
                plane.daemon.append_journal_item(
                    id,
                    serde_json::json!({ "type": "user_message", "clientMessageId": id }),
                );
            },
            Some("exact prompt"),
        ),
        (
            "an earlier different user turn",
            |plane, id| {
                plane.daemon.append_journal_item(
                    id,
                    serde_json::json!({
                        "type": "user_message",
                        "text": "earlier work",
                        "clientMessageId": "an-earlier-turn",
                    }),
                );
                journal_first_turn(plane, id);
            },
            Some("precedes this launch's message"),
        ),
        (
            "ordinary later work",
            |plane, id| {
                journal_first_turn(plane, id);
                plane.daemon.append_journal_item(
                    id,
                    serde_json::json!({ "type": "assistant_message", "text": "synthetic reply" }),
                );
                plane.daemon.append_journal_item(
                    id,
                    serde_json::json!({
                        "type": "user_message",
                        "text": "more work",
                        "clientMessageId": "a-later-turn",
                    }),
                );
            },
            None,
        ),
    ];
    for (case, journal, rule_part) in cases {
        let binding_id = RuntimeBindingId::generate();
        let native_id = binding_id.to_string();
        let recorded = paseo_0_11_2_daemon().journaling(&native_id, EPOCH_RAW, Vec::new());
        let (plane, workspace) = Plane::prepared(recorded).await;
        let request = keyed_opencode_launch(&plane, &workspace, binding_id).await;
        let intent = standard_intent(binding_id, run(RUN_IMPLEMENT));
        plane
            .daemon
            .set_answer_rpc("fetch_agent_request", agent_for(&intent, &native_id));
        plane.daemon.set_answer_rpc(
            "creation.subscribe.request",
            completed_subscription(&native_id),
        );
        journal(&plane, &native_id);
        plane.daemon.lose_next_rpc("agent.create.request");

        let outcome = plane.adapter.launch(&request).await;
        match rule_part {
            None => {
                outcome.unwrap_or_else(|error| panic!("{case}: adopted: {error:?}"));
                assert_claim_bound(&plane, run(RUN_IMPLEMENT), case);
            }
            Some(rule_part) => {
                let error = outcome.expect_err(case);
                assert_claim_held(
                    &plane,
                    &error,
                    rule_part,
                    run(RUN_IMPLEMENT),
                    binding_id,
                    case,
                )
                .await;
            }
        }
        assert_eq!(plane.daemon.count("rpc agent.create.request"), 1, "{case}");
        assert_eq!(
            plane.daemon.count("rpc creation.subscribe.request"),
            1,
            "{case}: one journal read"
        );
        for rpc in [
            "rpc create_agent_request",
            "rpc send_agent_message_request",
            "rpc archive_agent_request",
        ] {
            assert_eq!(plane.daemon.count(rpc), 0, "{case}: {rpc}");
        }
    }
}

/// A1/A2: a keyed create the daemon cannot settle is a typed unknown, not a
/// second create and not a plain channel refusal.
#[tokio::test]
async fn an_unsettled_keyed_create_keeps_the_claim_and_types_the_refusal() {
    let binding_id = RuntimeBindingId::generate();
    let native_id = binding_id.to_string();
    let recorded = paseo_0_11_2_daemon().journaling(&native_id, EPOCH_RAW, Vec::new());
    let (plane, workspace) = Plane::prepared(recorded).await;
    let request = keyed_opencode_launch(&plane, &workspace, binding_id).await;
    plane.daemon.set_answer_rpc(
        "creation.subscribe.request",
        keyed(CREATION_SUBSCRIBE_OUTCOME_UNKNOWN, &native_id),
    );
    plane.daemon.lose_next_rpc("agent.create.request");

    let error = plane
        .adapter
        .launch(&request)
        .await
        .expect_err("an outcome the daemon cannot prove is never bound");
    assert!(
        matches!(error, RuntimeError::DeliveryConfirmationUnknown { .. }),
        "typed unknown, so the seat claim is kept: {error:?}"
    );
    assert_eq!(plane.daemon.count("rpc agent.create.request"), 1);
    assert_eq!(
        plane.daemon.count("rpc create_agent_request"),
        0,
        "an unknown outcome never licences a second create"
    );
}

/// A2: every send returns a typed receipt, and a replay of the same id is the
/// receipt rather than a second delivery.
#[tokio::test]
async fn a_send_on_the_0_11_2_baseline_returns_one_typed_receipt() {
    let (plane, workspace) = Plane::prepared(paseo_0_11_2_daemon()).await;
    let outcome = plane
        .launch(run(RUN_IMPLEMENT), &slot("implement-a"), &workspace)
        .await
        .expect("the seat launches");
    let request = message(&outcome.snapshot, "the next turn");

    let first = plane
        .adapter
        .send(&request)
        .await
        .expect("the delivered message has an acknowledgement");
    let replay = plane
        .adapter
        .send(&request)
        .await
        .expect("the same id replays its own receipt");
    assert_eq!(first, replay);
    assert_eq!(first.message_id, request.message_id);
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        1,
        "a replay is answered from the ledger, never put on the wire twice"
    );
    assert_eq!(plane.daemon.journal_len(AGENT_ID), 1);
}

/// A4: a send addressed at an archived native is refused before the wire, so
/// Paseo's unarchive-on-message behaviour cannot reactivate a retired seat.
#[tokio::test]
async fn a_send_cannot_reactivate_an_archived_agent() {
    let (plane, binding) = launched().await;
    plane.daemon.take_calls();
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_ARCHIVED));

    let refused = plane
        .adapter
        .send(&message(&binding, "a turn for the successor"))
        .await
        .expect_err("an archived seat is not driveable");
    assert!(
        matches!(&refused, RuntimeError::StaleBinding { rule } if rule.contains("retired")),
        "refused as a retired seat: {refused:?}"
    );
    assert_eq!(
        plane.daemon.count("rpc send_agent_message_request"),
        0,
        "nothing was put on the wire, so Paseo cannot unarchive it"
    );
}

/// A4: the same refusal holds when the exact lookup hides the archived agent
/// and only the paginated archive listing proves it.
#[tokio::test]
async fn a_send_cannot_reactivate_an_agent_only_the_archive_listing_shows() {
    let (plane, binding) = launched().await;
    plane.daemon.take_calls();
    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_NOT_FOUND));
    plane
        .daemon
        .set_answer_rpc("fetch_agents_request", v(AGENT_LIST_ARCHIVED_ONLY));

    let refused = plane
        .adapter
        .send(&message(&binding, "a turn for the successor"))
        .await
        .expect_err("the archive listing proves the exact native is retired");
    assert!(
        matches!(&refused, RuntimeError::StaleBinding { rule } if rule.contains("retired")),
        "refused as a retired seat: {refused:?}"
    );
    assert_eq!(plane.daemon.count("rpc send_agent_message_request"), 0);
}

/// A4: an archived predecessor is replaceable; a live one is not, even though
/// the citation itself is complete.
#[tokio::test]
async fn an_archived_predecessor_is_replaceable_and_a_live_one_is_refused() {
    let (plane, binding) = launched().await;
    let predecessor = ReplacedBinding {
        binding_id: binding.binding_id(),
        agent_run_id: binding.agent_run_id(),
        successor_agent_run_id: run(RUN_QA),
    };
    let admission = || AdmissionRequest {
        slot: RoleSlotKey::new(team_run(), slot("implement-a")),
        agent_run_id: run(RUN_QA),
        binding_id: RuntimeBindingId::generate(),
        replaces: Some(predecessor.clone()),
        requested_at: at("2026-08-10T09:05:00Z"),
    };

    plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT_ARCHIVED));
    let admitted = plane
        .adapter
        .admit_launch(&admission())
        .await
        .expect("the archive stamp is the runtime's own terminal evidence");
    assert!(admitted.into_authority().is_ok());

    // A separate plane, because the successful admission reserved the slot for
    // the successor run.
    let (live_plane, live_binding) = launched().await;
    let live_predecessor = ReplacedBinding {
        binding_id: live_binding.binding_id(),
        agent_run_id: live_binding.agent_run_id(),
        successor_agent_run_id: run(RUN_QA),
    };
    live_plane
        .daemon
        .set_answer_rpc("fetch_agent_request", v(AGENT));
    let refused = live_plane
        .adapter
        .admit_launch(&AdmissionRequest {
            slot: RoleSlotKey::new(team_run(), slot("implement-a")),
            agent_run_id: run(RUN_QA),
            binding_id: RuntimeBindingId::generate(),
            replaces: Some(live_predecessor),
            requested_at: at("2026-08-10T09:05:00Z"),
        })
        .await
        .expect_err("a live holder is not terminal evidence");
    assert!(
        matches!(refused, RuntimeError::ReplacementNotEvidenced { .. }),
        "refused as unevidenced: {refused:?}"
    );
}

/// A3: a native permission prompt is addressable through the adapter's typed
/// snapshot read, and answering it is a single correlated effect.
#[tokio::test]
async fn a_native_permission_prompt_is_typed_attention_and_answerable_once() {
    let (plane, binding) = with_permission().await;
    let pending = plane
        .adapter
        .pending_permissions(&binding)
        .await
        .expect("the open request is read from the agent snapshot");
    assert_eq!(pending, vec![external("perm_1")]);

    resolve_permission(&plane);
    let acknowledged = plane
        .adapter
        .respond_permission(&permission(&binding, PermissionDecision::Allow))
        .await
        .expect("the prompt this runtime raised can be answered");
    assert_eq!(acknowledged.decision, PermissionDecision::Allow);
    assert_eq!(
        plane.daemon.count("rpc agent_permission_response"),
        1,
        "one answer, correlated by the permission id"
    );
    let raised = plane
        .adapter
        .raised_permissions(&binding)
        .await
        .expect("the adapter still knows the request it answered");
    assert!(
        raised.contains(&external("perm_1")),
        "an answered request remains raised here, so an exact replay reaches the ledger"
    );
}

/// N-05: a settled consultation seat is archived and read back on 0.11.2, and
/// a replay is read-only.
#[tokio::test]
async fn a_settled_consultation_session_releases_on_the_0_11_2_baseline() {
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
        .answering_rpc("fetch_agents_request", archived_list)
        .announcing(&v(SERVER_INFO_0_11_2));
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
        .expect("the settled seat is archived and read back");
    assert_eq!(plane.daemon.count(&format!("agent archive {AGENT_ID}")), 1);
    plane
        .adapter
        .release_consultation_session(&request)
        .await
        .expect("a replay proves the archive without a second effect");
    assert_eq!(
        plane.daemon.count(&format!("agent archive {AGENT_ID}")),
        1,
        "release is exactly once"
    );
}
