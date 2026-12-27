//! One read of an issue status for a pre-publication refusal.

use crate::async_run::{Interrupted, run_future, run_future_interruptible};

use super::client::{ClientSettings, build_client, normalize_issue_key};
use super::config::load_tracker;
use super::transition_errors::{
    Failure, client_problem, parse_status_payload, status_read_failure,
};

#[derive(Debug, Clone)]
pub(crate) struct StatusReading {
    pub name: String,
    pub category_key: String,
}

pub(crate) enum StatusRead {
    Ready(StatusReading),
    Failed(Failure),
    Interrupted,
}

pub(crate) fn read(config_dir: Option<&str>, key: &str) -> StatusRead {
    let tracker = match load_tracker(config_dir) {
        Ok(tracker) => tracker,
        Err(problem) => {
            return StatusRead::Failed(Failure::new("missing configuration", problem));
        }
    };
    let client = match build_client(&tracker, ClientSettings::command()) {
        Ok(client) => client,
        Err(problem) => return StatusRead::Failed(client_problem(problem)),
    };
    let key = normalize_issue_key(key);
    let outcome = run_future(run_future_interruptible(client.issue_status_value(&key)));
    match outcome {
        Err(Interrupted) => StatusRead::Interrupted,
        Ok(Err(error)) => StatusRead::Failed(status_read_failure(&error)),
        Ok(Ok(value)) => match parse_status_payload(&value) {
            Ok((name, category_key)) => StatusRead::Ready(StatusReading { name, category_key }),
            Err(failure) => StatusRead::Failed(failure),
        },
    }
}
