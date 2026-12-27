//! Progress shared with the Ctrl+C report of the Confluence commands.

use std::sync::{Arc, Mutex};

#[derive(Default)]
struct ProgressState {
    done: Vec<String>,
    current: Option<String>,
    write_in_flight: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Progress(Arc<Mutex<ProgressState>>);

impl Progress {
    fn with<T>(&self, update: impl FnOnce(&mut ProgressState) -> T) -> T {
        let mut state = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        update(&mut state)
    }

    pub(crate) fn set_current(&self, description: impl Into<String>) {
        self.with(|state| state.current = Some(description.into()));
    }

    pub(crate) fn clear_current(&self) {
        self.with(|state| {
            state.current = None;
            state.write_in_flight = false;
        });
    }

    pub(crate) fn begin_write(&self) {
        self.with(|state| state.write_in_flight = true);
    }

    pub(crate) fn end_write(&self) {
        self.with(|state| state.write_in_flight = false);
    }

    pub(crate) fn completed(&self, description: impl Into<String>) {
        self.with(|state| state.done.push(description.into()));
    }

    pub(crate) fn interrupted_message(&self, command: &str) -> String {
        self.with(|state| {
            let done = if state.done.is_empty() {
                if state.write_in_flight {
                    "the current change is under way".to_owned()
                } else {
                    "nothing was created or changed yet".to_owned()
                }
            } else {
                format!("already done: {}", state.done.join("; "))
            };
            let current = state
                .current
                .clone()
                .unwrap_or_else(|| "no file was in work".to_owned());
            let unclear = if state.write_in_flight {
                "the in-flight write is unclear: check Confluence before retrying"
            } else {
                "no write was in flight"
            };
            format!(
                "Confluence {command} interrupted (Ctrl+C): {done}; in work: {current}; {unclear}"
            )
        })
    }
}
