//! Compose optional procedural guidance for one already selected executor.
//! The coordinator supplies verified observations, oldest first. The output
//! changes neither the original assignment nor any enforcement decision.

use std::collections::BTreeSet;

use kontor_core::id::ContentHash;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Level {
    #[default]
    Minimal,
    Guided,
    Structured,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Risk {
    Routine,
    Consequential,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Verified,
    Failed,
    Intervention,
    Inconclusive,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    profile: String,
    goal_id: String,
    level: Level,
    outcome: Outcome,
    evidence_hash: String,
}

#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    minimum: Level,
    verified_streak: usize,
    revision: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            minimum: Level::Minimal,
            verified_streak: 2,
            revision: "1".to_owned(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    project: String,
    provider: String,
    model: String,
    effort: Option<String>,
    binding_key: String,
    policy_hash: String,
    role: String,
    operation: String,
    risk: Risk,
    goal_id: String,
    brief: String,
    #[serde(default)]
    settings: Settings,
    #[serde(default)]
    history: Vec<Observation>,
    #[serde(default)]
    trial_pending: bool,
}

fn digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn identifier(text: &str) -> bool {
    (1..=256).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

impl Request {
    fn validate(&self) -> Result<(), &'static str> {
        let mut goals = BTreeSet::from([self.goal_id.as_str()]);
        let mut evidence = BTreeSet::new();
        if !digest(&self.project)
            || !digest(&self.policy_hash)
            || ![
                &self.provider,
                &self.model,
                &self.binding_key,
                &self.role,
                &self.operation,
                &self.goal_id,
                &self.settings.revision,
            ]
            .into_iter()
            .all(|s| identifier(s))
            || self.effort.as_deref().is_some_and(|s| !identifier(s))
            || self.brief.trim().is_empty()
            || self.brief.contains('\0')
            || !(2..=20).contains(&self.settings.verified_streak)
            || self.history.len() > 20
            || self.history.iter().any(|obs| {
                !digest(&obs.profile)
                    || !digest(&obs.evidence_hash)
                    || !identifier(&obs.goal_id)
                    || !goals.insert(&obs.goal_id)
                    || !evidence.insert(&obs.evidence_hash)
            })
        {
            return Err("invalid guidance context");
        }
        Ok(())
    }

    fn profile(&self) -> Result<ContentHash, &'static str> {
        // Never pool evidence across model revisions, tasks of different
        // kinds, fleet policies, effort settings, roles or projects.
        let bytes = serde_json::to_vec(&(
            "guidance-v1",
            &self.project,
            &self.provider,
            &self.model,
            &self.effort,
            &self.binding_key,
            &self.policy_hash,
            &self.role,
            &self.operation,
            self.risk,
            &self.settings,
            CORE,
            GUIDED,
            STRUCTURED,
        ))
        .map_err(|_| "invalid profile")?;
        Ok(ContentHash::of(&bytes))
    }

    fn select(&self, recent: &[&Observation]) -> (Level, &'static str) {
        if matches!(self.risk, Risk::Consequential) {
            return (Level::Structured, "consequential");
        }
        let Some(last) = recent.first() else {
            return (Level::Guided, "cold_start");
        };
        // A late success from already assigned work cannot clear a setback.
        // Only a verified structured recovery clears that need for support.
        for row in recent {
            match row.outcome {
                Outcome::Failed | Outcome::Intervention => {
                    return (Level::Structured, "needs_support");
                }
                Outcome::Verified if row.level == Level::Structured => break,
                _ => {}
            }
        }
        if matches!(last.outcome, Outcome::Inconclusive) {
            return (Level::Guided, "inconclusive");
        }
        let mut streak = recent.iter().take_while(|row| {
            matches!(row.outcome, Outcome::Verified) && row.level != Level::Structured
        });
        if streak.clone().count() < self.settings.verified_streak {
            (Level::Guided, "building_evidence")
        } else if streak.any(|row| row.level == Level::Minimal) {
            (Level::Minimal, "verified_minimal")
        } else if self.trial_pending && self.settings.minimum == Level::Minimal {
            (Level::Guided, "trial_pending")
        } else {
            (Level::Minimal, "minimal_trial")
        }
    }
}

const CORE: &str = "Keep the agreed scope, ownership, permissions, stops and required independent checks. Preserve existing work. Verify effects before retries and report evidence and unresolved limits.";
const GUIDED: &str = "Inspect relevant instructions and current state. Choose the smallest effective change, test the outcome and recover ordinary failures within scope. Continue unaffected work.";
const STRUCTURED: &str = "1. Confirm the target, owner, current state and acceptance criteria.\n2. Check prerequisites and previous effects. Preserve a recovery point before consequential changes.\n3. Carry out only the authorized work. Verify each consequential effect against its intended target.\n4. Diagnose failures, preserve progress and retry safely. Continue unaffected work. Reuse decisions and escalate only a remaining reserved choice.\n5. Provide the result, independent checks still required, evidence and any precise resumption condition.";

/// Return a proposed brief. Never ingest history as text for the executor.
pub(super) fn evaluate(bytes: &[u8]) -> Result<Value, &'static str> {
    let request: Request = serde_json::from_slice(bytes).map_err(|_| "invalid request")?;
    request.validate()?;
    let profile = request.profile()?;
    let recent: Vec<_> = request
        .history
        .iter()
        .rev()
        .filter(|obs| obs.profile == profile.as_str())
        .collect();
    let (suggested, reason) = request.select(&recent);
    let level = suggested.max(request.settings.minimum);
    let mut prompt = format!("{}\n\n{CORE}", request.brief);
    if level != Level::Minimal {
        prompt.push('\n');
        prompt.push_str(if level == Level::Guided {
            GUIDED
        } else {
            STRUCTURED
        });
    }
    Ok(json!({
        "goal_id": request.goal_id,
        "level": level,
        "reason": if level == suggested {reason} else {"project_minimum"},
        "sample_count": recent.len(),
        "profile": profile.as_str(),
        "prompt_hash": ContentHash::of(prompt.as_bytes()).as_str(),
        "prompt": prompt,
        "proposal_only": true,
        "native_actuation_authorized": false,
    }))
}
