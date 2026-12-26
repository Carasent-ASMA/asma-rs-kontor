//! Publication result helpers and compatibility views over the durable record.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::pending::stable_hash;
use crate::report::Outcome;
use crate::room::PullRequest;
use crate::store::{self, Record};

pub use crate::store::{Last, ReceiptState, StatusDispatch, TerminalProof};

/// Durable consumption of explicit `/desk review` orders by GitHub id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OrderBook {
    /// Repository.
    pub repository: String,
    /// Pull request number.
    pub number: u64,
    /// GitHub ids of orders already admitted by an attempt.
    #[serde(default)]
    pub consumed: Vec<String>,
}

/// Stable digest of one result and what was not checked.
#[must_use]
pub fn result_key(outcome: &Outcome, missed: &[String]) -> String {
    let text =
        serde_json::to_string(&json!({"outcome": outcome, "missed": missed})).unwrap_or_default();
    format!("{:016x}", stable_hash(&text))
}

/// Read consumed order ids for one pull request from its durable record.
///
/// # Errors
/// Refuses an unreadable or invalid record.
pub fn load_orders(folder: &Path, pr: &PullRequest) -> Result<Option<OrderBook>, String> {
    Ok(
        store::load(folder, &pr.repository, pr.number)?.map(|record| OrderBook {
            repository: record.repository,
            number: record.number,
            consumed: record.consumed_orders,
        }),
    )
}

/// Remember that the current effective policy superseded an older attempt for
/// these exact pull request inputs.
///
/// # Errors
/// Says why the marker could not be written.
pub fn mark_superseded(folder: &Path, pr: &PullRequest, policy: &str) -> Result<(), String> {
    if let Some(mut record) = store::load(folder, &pr.repository, pr.number)? {
        record.mark_superseded(pr, policy);
        store::save(folder, &mut record)
    } else {
        let mut record = Record::new(&pr.repository, pr.number);
        record.mark_superseded(pr, policy);
        store::create(folder, record).map(drop)
    }
}
