//! Bounded async execution with one Ctrl+C observation shared by the local
//! Git and Jira commands.

use std::future::Future;
use std::time::Duration;

use crate::git::checkout::process::interrupted;

pub(crate) fn run_future<F: Future>(future: F) -> F::Output {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| handle.block_on(future))
        }
        _ => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread Tokio runtime");
            runtime.block_on(future)
        }
    }
}

pub(crate) async fn run_future_interruptible<F: Future>(
    future: F,
) -> Result<F::Output, Interrupted> {
    tokio::select! {
        result = future => Ok(result),
        _ = wait_interrupted() => Err(Interrupted),
    }
}

pub(crate) struct Interrupted;

async fn wait_interrupted() {
    while !interrupted() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
