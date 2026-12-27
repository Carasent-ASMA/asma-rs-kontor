//! End-to-end checks of the local guidance command against independent task histories.

use assert_cmd::Command;
use serde_json::{Value, json};

fn request() -> Value {
    json!({
        "project":"a".repeat(64), "policy_hash":"b".repeat(64),
        "provider":"example", "model":"route/revision-one", "effort":"high",
        "binding_key":"team/example/implement", "role":"SWE", "operation":"behavior-test",
        "risk":"routine", "goal_id":"current", "brief":"Keep this assignment intact.\nPrivate marker.",
        "history":[]
    })
}

fn invoke(bytes: Vec<u8>, ok: bool) -> Value {
    let result = Command::cargo_bin("kontor")
        .unwrap()
        .args(["guidance", "--request", "stdin"])
        .env_remove("KONTOR_STATE_ROOT")
        .write_stdin(bytes)
        .output()
        .unwrap();
    assert_eq!(result.status.success(), ok, "{result:?}");
    let envelope: Value = serde_json::from_slice(&result.stdout).unwrap();
    if ok {
        assert_eq!(envelope["status"], 200);
        assert_eq!(envelope["body"]["proposal_only"], true);
        assert_eq!(envelope["body"]["native_actuation_authorized"], false);
    } else {
        assert_eq!(envelope["code"], "invalid_request");
        assert_eq!(envelope["dispatched"], false);
        assert!(!format!("{result:?}").contains("Private marker"));
    }
    envelope["body"].clone()
}

fn evaluate(value: &Value) -> Value {
    invoke(serde_json::to_vec(value).unwrap(), true)
}

fn refused(value: &Value) {
    invoke(serde_json::to_vec(value).unwrap(), false);
}

fn observation(profile: &str, goal: &str, level: &str, outcome: &str, digit: char) -> Value {
    json!({"profile":profile,"goal_id":goal,"level":level,"outcome":outcome,
           "evidence_hash":digit.to_string().repeat(64)})
}

#[test]
fn shortens_only_the_optional_procedure_and_preserves_the_entire_brief() {
    let mut req = request();
    let cold = evaluate(&req);
    assert_eq!(cold["level"], "guided");
    let profile = cold["profile"].as_str().unwrap();
    req["history"] = json!([
        observation(profile, "first", "guided", "verified", '1'),
        observation(profile, "second", "guided", "verified", '2'),
    ]);
    let trial = evaluate(&req);
    assert_eq!(trial["reason"], "minimal_trial");
    assert_eq!(trial["level"], "minimal");
    let core = trial["prompt"].as_str().unwrap();
    assert!(core.starts_with(req["brief"].as_str().unwrap()));
    assert!(core.contains("independent checks"));
    assert!(cold["prompt"].as_str().unwrap().starts_with(core));
    req["history"]
        .as_array_mut()
        .unwrap()
        .push(observation(profile, "third", "minimal", "verified", '3'));
    assert_eq!(evaluate(&req)["reason"], "verified_minimal");
    req["risk"] = json!("consequential");
    let high = evaluate(&req);
    assert_eq!(high["level"], "structured");
    assert!(high["prompt"].as_str().unwrap().starts_with(core));
}

#[test]
fn respects_project_settings_and_refuses_unrecognized_inputs_without_echoing_the_brief() {
    let mut req = request();
    req["settings"] = json!({"minimum":"structured","revision":"v3"});
    assert_eq!(evaluate(&req)["reason"], "project_minimum");
    for settings in [
        json!({"verified_streak":1}),
        json!({"verified_streak":21}),
        json!({"permission":true}),
    ] {
        req["settings"] = settings;
        refused(&req);
    }
    req["settings"] = json!({});
    req["risk"] = json!("unknown");
    refused(&req);
    invoke(b"Private marker".repeat(12000), false);
}

#[test]
fn guidance_refuses_reused_history_goals_and_evidence() {
    let mut valid = request();
    let cold = evaluate(&valid);
    let profile = cold["profile"].as_str().unwrap();
    valid["history"] = json!([
        observation(profile, "first", "guided", "verified", '1'),
        observation(profile, "second", "guided", "verified", '2'),
    ]);

    let accepted = evaluate(&valid);
    assert_eq!(accepted["profile"], profile);
    assert_eq!(accepted["level"], "minimal");
    assert_eq!(accepted["reason"], "minimal_trial");
    assert_eq!(accepted["sample_count"], 2);

    let mut duplicate_goal = valid.clone();
    duplicate_goal["history"][1]["goal_id"] = valid["history"][0]["goal_id"].clone();
    refused(&duplicate_goal);

    let mut replayed_evidence = valid.clone();
    replayed_evidence["history"][1]["evidence_hash"] = valid["history"][0]["evidence_hash"].clone();
    refused(&replayed_evidence);

    let mut current_goal_in_history = valid.clone();
    current_goal_in_history["history"][1]["goal_id"] = valid["goal_id"].clone();
    refused(&current_goal_in_history);
}

#[test]
fn failure_and_intervention_raise_support_until_verified_recovery() {
    let mut req = request();
    let cold = evaluate(&req);
    let profile = cold["profile"].as_str().unwrap();
    req["history"] = json!([
        observation(profile, "first-success", "guided", "verified", '1'),
        observation(profile, "second-success", "guided", "verified", '2'),
    ]);
    assert_eq!(evaluate(&req)["level"], "minimal");

    for outcome in ["failed", "intervention"] {
        let mut attempt = req.clone();
        attempt["history"]
            .as_array_mut()
            .unwrap()
            .push(observation(profile, "setback", "minimal", outcome, '3'));
        let raised = evaluate(&attempt);
        assert_eq!(raised["level"], "structured", "{outcome}");
        assert_eq!(raised["reason"], "needs_support", "{outcome}");
        assert_eq!(raised["sample_count"], 3, "{outcome}");

        attempt["history"].as_array_mut().unwrap().push(observation(
            profile,
            "recovery",
            "structured",
            "verified",
            '4',
        ));
        let recovered = evaluate(&attempt);
        assert_eq!(recovered["level"], "guided", "{outcome}");
        assert_eq!(recovered["reason"], "building_evidence", "{outcome}");
        assert_eq!(recovered["sample_count"], 4, "{outcome}");
    }
}

#[test]
fn inconclusive_work_breaks_the_verified_streak() {
    let mut req = request();
    let cold = evaluate(&req);
    let profile = cold["profile"].as_str().unwrap();
    req["history"] = json!([
        observation(profile, "before", "guided", "verified", '1'),
        observation(profile, "unresolved", "guided", "inconclusive", '2'),
    ]);
    let inconclusive = evaluate(&req);
    assert_eq!(inconclusive["level"], "guided");
    assert_eq!(inconclusive["reason"], "inconclusive");
    assert_eq!(inconclusive["sample_count"], 2);

    req["history"]
        .as_array_mut()
        .unwrap()
        .push(observation(profile, "after", "guided", "verified", '3'));
    let rebuilding = evaluate(&req);
    assert_eq!(rebuilding["level"], "guided");
    assert_eq!(rebuilding["reason"], "building_evidence");
    assert_eq!(rebuilding["sample_count"], 3);
}

#[test]
fn guided_successes_only_count_for_their_guidance_profile() {
    let mut original = request();
    let cold = evaluate(&original);
    let profile = cold["profile"].as_str().unwrap();

    original["history"] = json!([
        observation(profile, "first", "guided", "verified", '1'),
        observation(profile, "second", "guided", "verified", '2'),
    ]);

    let control = evaluate(&original);
    assert_eq!(control["profile"], profile);
    assert_eq!(control["level"], "minimal");
    assert_eq!(control["reason"], "minimal_trial");
    assert_eq!(control["sample_count"], 2);

    for (field, revision) in [
        ("model", json!("route/revision-two")),
        ("role", json!("QA")),
        ("operation", json!("documentation-review")),
        ("project", json!("c".repeat(64))),
        ("policy_hash", json!("d".repeat(64))),
    ] {
        let mut revised = original.clone();
        revised[field] = revision;

        let result = evaluate(&revised);
        assert_ne!(
            result["profile"].as_str().unwrap(),
            profile,
            "changing {field} must change the profile"
        );
        assert_eq!(result["level"], "guided", "{field}");
        assert_eq!(result["reason"], "cold_start", "{field}");
        assert_eq!(result["sample_count"], 0, "{field}");
    }
}

#[test]
fn overlapping_goals_do_not_clear_a_setback_or_open_parallel_trials() {
    let mut req = request();
    let cold = evaluate(&req);
    let profile = cold["profile"].as_str().unwrap();
    req["history"] = json!([
        observation(profile, "one", "guided", "verified", '1'),
        observation(profile, "two", "guided", "verified", '2'),
    ]);
    req["trial_pending"] = json!(true);
    let deferred = evaluate(&req);
    assert_eq!(deferred["level"], "guided");
    assert_eq!(deferred["reason"], "trial_pending");
    req["trial_pending"] = json!(false);
    req["history"]
        .as_array_mut()
        .unwrap()
        .insert(0, observation(profile, "setback", "minimal", "failed", '3'));
    assert_eq!(evaluate(&req)["level"], "structured");
    req["history"].as_array_mut().unwrap().push(observation(
        profile,
        "incomplete",
        "structured",
        "inconclusive",
        '4',
    ));
    assert_eq!(evaluate(&req)["level"], "structured");
    req["history"].as_array_mut().unwrap().push(observation(
        profile,
        "fixed",
        "structured",
        "verified",
        '5',
    ));
    assert_eq!(evaluate(&req)["level"], "guided");
}

#[test]
fn a_longer_streak_and_a_profile_revision_are_effective() {
    let mut req = request();
    req["settings"] = json!({"verified_streak":3,"revision":"v1"});
    let profile = evaluate(&req)["profile"].as_str().unwrap().to_owned();
    req["history"] = json!([
        observation(&profile, "one", "guided", "verified", '1'),
        observation(&profile, "two", "guided", "verified", '2'),
    ]);
    assert_eq!(evaluate(&req)["level"], "guided");
    req["history"]
        .as_array_mut()
        .unwrap()
        .push(observation(&profile, "three", "guided", "verified", '3'));
    assert_eq!(evaluate(&req)["level"], "minimal");
    req["settings"]["revision"] = json!("v2");
    assert_eq!(evaluate(&req)["sample_count"], 0);
}
