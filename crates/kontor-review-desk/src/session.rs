//! One reviewer, from the assignment to a checked report.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kontor_runtime_paseo::client::{
    PASEO_DEFAULT_ENDPOINT, PaseoCommand, PaseoLiveTransport, PaseoRpc, PaseoTransport,
    ReviewCreate,
};
use kontor_runtime_paseo::wire::{
    PaseoAgent, PaseoAgentCreated, PaseoAgentStatus, PaseoDirection, PaseoMessageAccepted,
    PaseoProjection, PaseoTimelinePage, PaseoWorkspaceCreated,
};
use secrecy::SecretString;
use serde::Serialize;
use serde_json::Value;
use tokio::time::Instant;

use crate::settings::Model;

const POLL: Duration = Duration::from_secs(5);
/// How long an idle session may stay silent before it counts as failed.
const SILENCE: Duration = Duration::from_secs(90);
/// How many times in a row a question to Paseo may fail.
const PATIENCE: u32 = 4;
/// Why there is no report when the company refuses more work for now.
pub const LIMIT: &str = "usage limit reached";

/// One review room in Paseo: a workspace whose folder is the prepared room.
#[derive(Debug)]
pub struct Desk<'a> {
    paseo: &'a dyn PaseoTransport,
    workspace: String,
    room: PathBuf,
    timeout: Duration,
}

/// The session a report came from, as Paseo reports it.
#[derive(Debug, Clone, Serialize)]
pub struct Seat {
    /// The native session id.
    pub agent: String,
    /// The route that really ran.
    pub model: Model,
    /// Whether the first answer had to be sent back.
    pub corrected: bool,
    /// Seconds from start to report.
    pub seconds: u64,
}

/// Talk to the Paseo server of this computer.
///
/// # Errors
/// Refuses an empty command or name.
pub fn paseo(command: &str, name: &str) -> Result<PaseoLiveTransport, String> {
    let host = SecretString::from("127.0.0.1:6767".to_owned());
    PaseoLiveTransport::new(command, host, PASEO_DEFAULT_ENDPOINT, name, 60)
        .map_err(|e| e.to_string())
}

pub(crate) fn id() -> String {
    uuid::Uuid::now_v7().to_string()
}

impl<'a> Desk<'a> {
    /// Show the prepared room in Paseo. `timeout` limits one answer.
    ///
    /// # Errors
    /// Says why Paseo did not open the room.
    pub async fn open(
        paseo: &'a dyn PaseoTransport,
        project: &str,
        room: &Path,
        title: &str,
        timeout: Duration,
    ) -> Result<Self, String> {
        // The real path, so it can be compared with where a session starts.
        let room = room.canonicalize().map_err(|e| e.to_string())?;
        let mut desk = Desk {
            paseo,
            workspace: String::new(),
            room,
            timeout,
        };
        let request = PaseoRpc::review_room_create(id(), project, desk.folder()?, title);
        let created: PaseoWorkspaceCreated = desk.call(request, "PaseoWorkspaceCreated").await?;
        desk.workspace = created
            .workspace
            .ok_or_else(|| created.error.unwrap_or("no room was opened".to_owned()))?
            .id;
        Ok(desk)
    }

    /// The Paseo workspace of this room.
    #[must_use]
    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    fn folder(&self) -> Result<&str, String> {
        self.room
            .to_str()
            .ok_or("the room path is not text".to_owned())
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        request: PaseoRpc,
        subject: &'static str,
    ) -> Result<T, String> {
        let frame = self
            .paseo
            .request(&request)
            .await
            .map_err(|e| e.to_string())?;
        frame.resolve(&request, subject).map_err(|e| e.to_string())
    }

    /// [`Self::call`] for reads, which can be repeated without harm.
    async fn read<T: serde::de::DeserializeOwned>(
        &self,
        request: impl Fn() -> PaseoRpc,
        subject: &'static str,
    ) -> Result<T, String> {
        for _ in 1..PATIENCE {
            if let Ok(answer) = self.call(request(), subject).await {
                return Ok(answer);
            }
            tokio::time::sleep(POLL).await;
        }
        self.call(request(), subject).await
    }

    /// Start one session, wait for its answer and read it with `read`.
    ///
    /// A session that stops early or answers in the wrong form gets one more
    /// chance, with everything it has read. After that it has failed. A session
    /// the desk gives up on is told to stop. It stays readable in the room.
    ///
    /// # Errors
    /// Says why there is no report. The caller may try the next model.
    pub async fn ask<T>(
        &self,
        model: &Model,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
    ) -> Result<(T, Seat), String> {
        let started = Instant::now();
        let request = PaseoRpc::review_agent_create(ReviewCreate {
            request_id: id(),
            workspace_id: &self.workspace,
            room: self.folder()?,
            provider: &model.provider,
            model: &model.model,
            effort: model.effort.as_deref(),
            title,
            labels,
            prompt,
        })
        .map_err(|e| e.to_string())?;
        let limits = request.message["config"]["providerOptions"].clone();
        let created: Value = self
            .call(request, "PaseoAgentCreated")
            .await
            .map_err(|e| format!("{e}. A session may still run in {}", self.workspace))?;
        let answer: PaseoAgentCreated =
            serde_json::from_value(created.clone()).map_err(|e| e.to_string())?;
        let agent = match answer.created() {
            Some(agent) => agent.id.clone(),
            None => {
                // Paseo may name a session it could not clean up itself.
                if let Some(id) = &answer.agent_id {
                    let _ = self.paseo.run(&PaseoCommand::agent_stop(id)).await;
                }
                return Err(answer
                    .error
                    .unwrap_or("the session was not created".to_owned()));
            }
        };
        let checked = check_session(&created["agent"], model, &self.room, &limits, false);
        let result = match checked {
            Ok(_) => self.converse(&agent, model, &limits, prompt, read).await,
            Err(reason) => Err(reason),
        };
        match result {
            Ok((report, corrected)) => {
                let seat = Seat {
                    agent,
                    model: model.clone(),
                    corrected,
                    seconds: started.elapsed().as_secs(),
                };
                Ok((report, seat))
            }
            Err(reason) => match self.paseo.run(&PaseoCommand::agent_stop(&agent)).await {
                Ok(stopped) if stopped.status == 0 => Err(reason),
                _ => Err(format!(
                    "{reason}. Session {agent} could not be stopped and may still run"
                )),
            },
        }
    }

    async fn converse<T>(
        &self,
        agent: &str,
        model: &Model,
        limits: &Value,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
    ) -> Result<(T, bool), String> {
        let mut seen = 0;
        let mut corrected = false;
        loop {
            let text = self.answer(agent, model, limits, &mut seen).await?;
            let problem = match text.as_deref().map_or_else(
                || Err("the session stopped before it answered".to_owned()),
                &read,
            ) {
                Ok(report) => return Ok((report, corrected)),
                // A refusal is one short sentence. Asking again changes nothing.
                Err(_) if text.as_deref().is_some_and(refuses) => return Err(LIMIT.to_owned()),
                Err(problem) if corrected => return Err(problem),
                Err(problem) => problem,
            };
            corrected = true;
            // A long session shortens its own memory and loses the requested form.
            let body = format!(
                "The desk has no usable answer from you: {problem}. Finish the review if you had not, then answer with the complete JSON object and nothing else. These were your instructions:\n\n{prompt}"
            );
            let accepted: PaseoMessageAccepted = self
                .call(
                    PaseoRpc::send_message(id(), agent, &id(), &body),
                    "PaseoMessageAccepted",
                )
                .await?;
            if !accepted.accepted {
                return Err("the session did not take the correction".to_owned());
            }
        }
    }

    /// Wait until the session rests, and return what it said after `seen`.
    /// `None` means it stopped without an answer, for example because the
    /// connection to its provider was lost.
    async fn answer(
        &self,
        agent: &str,
        model: &Model,
        limits: &Value,
        seen: &mut u64,
    ) -> Result<Option<String>, String> {
        let started = Instant::now();
        let mut resting_since = None;
        while started.elapsed() < self.timeout {
            tokio::time::sleep(POLL).await;
            let now: Value = self
                .read(|| PaseoRpc::agent_fetch(id(), agent), "PaseoAgentAnswer")
                .await?;
            let status = check_session(&now["agent"], model, &self.room, limits, true)?;
            if matches!(
                status,
                PaseoAgentStatus::Running | PaseoAgentStatus::Initializing
            ) {
                resting_since = None;
                continue;
            }
            let page: PaseoTimelinePage = self
                .read(
                    || {
                        PaseoRpc::timeline_fetch(
                            id(),
                            agent,
                            PaseoProjection::Projected,
                            PaseoDirection::Tail,
                            None,
                            40,
                        )
                    },
                    "PaseoTimelinePage",
                )
                .await?;
            if let Some((text, last)) = last_words(&page, *seen) {
                *seen = last;
                return Ok(Some(text));
            }
            if resting_since.get_or_insert_with(Instant::now).elapsed() > SILENCE {
                return Ok(None);
            }
        }
        Err("the session took too long".to_owned())
    }
}

/// Refuse a session on another model than the one that was chosen, and one that
/// may do or read more than it should. Returns its status.
///
/// `model` in the snapshot is only the request. Which model runs is reported
/// apart, and once the session has `started` it must be there.
fn check_session(
    snapshot: &Value,
    model: &Model,
    room: &Path,
    limits: &Value,
    started: bool,
) -> Result<PaseoAgentStatus, String> {
    let agent: PaseoAgent = serde_json::from_value(snapshot.clone())
        .map_err(|_| "Paseo did not describe the session".to_owned())?;
    let running = snapshot
        .pointer("/runtimeInfo/model")
        .and_then(Value::as_str);
    let resting = !matches!(
        agent.status,
        PaseoAgentStatus::Running | PaseoAgentStatus::Initializing
    );
    if agent.provider != model.provider
        || agent.model != model.model
        || running.map_or(started && resting, |running| running != model.model)
    {
        return Err(format!(
            "the session ran on {}/{}",
            agent.provider,
            running.unwrap_or("an unknown model")
        ));
    }
    if snapshot.get("options") != Some(limits) {
        return Err("the session's limits were not applied".to_owned());
    }
    if Path::new(&agent.cwd) != room {
        return Err("the session did not start in its room".to_owned());
    }
    Ok(agent.status)
}

/// Whether an answer that holds no report says that the usage limit is reached.
fn refuses(text: &str) -> bool {
    text.len() < 300 && text.to_lowercase().contains("limit")
}

/// The assistant text at the end of the page, if it is newer than `seen`.
fn last_words(page: &PaseoTimelinePage, seen: u64) -> Option<(String, u64)> {
    let mut parts: Vec<&str> = Vec::new();
    let mut last = seen;
    for entry in page.entries.iter().rev().filter(|e| e.seq_end > seen) {
        match entry.item.item_type.as_str() {
            "assistant_message" => {
                parts.push(entry.item.text.as_deref().unwrap_or(""));
                last = last.max(entry.seq_end);
            }
            "user_message" | "tool_call" => break,
            _ => {}
        }
    }
    parts.reverse();
    let text = parts.concat();
    (!text.trim().is_empty()).then_some((text, last))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use kontor_runtime::adapter::RuntimeResult;
    use kontor_runtime_paseo::client::{PaseoFrame, PaseoOutput};
    use kontor_runtime_paseo::wire::PaseoServerInfo;

    use super::*;

    fn page(items: &[(&str, &str)]) -> PaseoTimelinePage {
        let entries: Vec<_> = (1..)
            .zip(items)
            .map(|(seq, (kind, text))| serde_json::json!({"item": {"type": kind, "text": text}, "seqStart": seq, "seqEnd": seq}))
            .collect();
        serde_json::from_value(
            serde_json::json!({"direction": "tail", "projection": "projected", "entries": entries}),
        )
        .unwrap()
    }

    #[test]
    fn only_the_new_text_after_the_last_step_is_the_answer() {
        let first = page(&[
            ("assistant_message", "Reading."),
            ("tool_call", ""),
            ("assistant_message", "a"),
            ("reasoning", "hm"),
            ("assistant_message", "b"),
        ]);
        assert_eq!(last_words(&first, 0), Some(("ab".to_owned(), 5)));
        assert_eq!(last_words(&first, 5), None);
        assert_eq!(
            last_words(
                &page(&[("assistant_message", "a"), ("user_message", "again")]),
                0
            ),
            None
        );
    }

    /// A Paseo with one session that rests at once and says, turn by turn, what
    /// is listed. An empty turn is a session that broke off.
    #[derive(Debug)]
    struct Script {
        turns: Vec<&'static str>,
        /// The model that runs, whatever was asked for.
        running: &'static str,
        sent: AtomicUsize,
        asked: AtomicUsize,
        stopped: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl PaseoTransport for Script {
        async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
            unreachable!()
        }
        async fn run(&self, _: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
            self.stopped.fetch_add(1, Ordering::Relaxed);
            Ok(PaseoOutput::new(0, String::new()))
        }
        async fn drain_stream(&self, _: &str) -> RuntimeResult<Vec<serde_json::Value>> {
            unreachable!()
        }
        async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
            let turn = self.sent.load(Ordering::Relaxed);
            let broken = self.turns[turn].is_empty();
            let sent = PaseoRpc::review_agent_create(ReviewCreate {
                request_id: String::new(),
                workspace_id: "w",
                room: "/",
                provider: "claude",
                model: "m",
                effort: None,
                title: "",
                labels: &BTreeMap::new(),
                prompt: "",
            });
            let agent = serde_json::json!({
                "id": "a", "provider": "claude", "model": "m", "cwd": "/",
                "status": if broken { "error" } else { "idle" },
                "runtimeInfo": {"model": self.running},
                "options": sent?.message["config"]["providerOptions"],
            });
            // Every second read is lost.
            if request.request_type.starts_with("fetch_")
                && self.asked.fetch_add(1, Ordering::Relaxed).is_multiple_of(2)
            {
                return Ok(PaseoFrame::failed(
                    request.request_id.clone(),
                    "busy".to_owned(),
                ));
            }
            let payload = match request.request_type {
                "create_agent_request" => {
                    serde_json::json!({"status": "agent_created", "agent": agent})
                }
                "send_agent_message_request" => {
                    // The second chance repeats the instructions.
                    assert!(
                        request.message["text"]
                            .as_str()
                            .unwrap()
                            .ends_with("\n\ngo")
                    );
                    self.sent.fetch_add(1, Ordering::Relaxed);
                    serde_json::json!({"agentId": "a", "accepted": true})
                }
                "fetch_agent_timeline_request" => {
                    let mut items = vec![("tool_call", "")];
                    for said in &self.turns[..=turn] {
                        items.push(("user_message", "go"));
                        items.push(match *said {
                            "" => ("tool_call", ""),
                            said => ("assistant_message", said),
                        });
                    }
                    serde_json::to_value(page(&items)).unwrap()
                }
                _ => serde_json::json!({ "agent": agent }),
            };
            Ok(PaseoFrame::ok(
                request.response_type,
                request.request_id.clone(),
                payload,
            ))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_gets_one_second_chance_and_is_stopped_when_it_fails() {
        for (turns, running, second, result) in [
            (vec!["good"], "m", false, true),
            (vec!["bad", "good"], "m", true, true),
            (vec!["", "good"], "m", true, true),
            (vec!["bad", "bad", "good"], "m", true, false),
            (vec!["", "", "good"], "m", true, false),
            (vec!["good"], "free", false, false),
            // Nobody asks again when the company refuses.
            (vec!["You've hit your limit", "good"], "m", false, false),
        ] {
            let script = Script {
                turns: turns.clone(),
                running,
                sent: AtomicUsize::new(0),
                asked: AtomicUsize::new(0),
                stopped: AtomicUsize::new(0),
            };
            let desk = Desk {
                paseo: &script,
                workspace: "w".to_owned(),
                room: PathBuf::from("/"),
                timeout: Duration::from_secs(600),
            };
            let model = Model {
                company: "c".to_owned(),
                provider: "claude".to_owned(),
                model: "m".to_owned(),
                effort: None,
            };
            let answer = desk
                .ask(&model, "REV A", &BTreeMap::new(), "go", |text| match text {
                    "good" => Ok(()),
                    _ => Err("wrong form".to_owned()),
                })
                .await;
            assert_eq!(answer.is_ok(), result, "{turns:?} {answer:?}");
            assert_eq!(script.sent.load(Ordering::Relaxed) == 1, second);
            // A session the desk gives up on does not keep running.
            assert_eq!(script.stopped.load(Ordering::Relaxed) == 1, !result);
            assert!(answer.is_err() || answer.unwrap().1.corrected == second);
        }
    }

    #[test]
    fn another_model_other_limits_or_another_folder_are_refused() {
        let model = Model {
            company: "c".to_owned(),
            provider: "p".to_owned(),
            model: "m".to_owned(),
            effort: None,
        };
        let good = serde_json::json!({
            "id": "x", "provider": "p", "model": "m", "cwd": "/desk/room", "status": "idle",
            "runtimeInfo": {"model": "m"}, "options": {"tools": "Read"},
        });
        let limits = serde_json::json!({"tools": "Read"});
        let check = |change: &[(&str, Value)], started: bool| {
            let mut snapshot = good.clone();
            for (key, value) in change {
                snapshot[*key] = value.clone();
            }
            check_session(&snapshot, &model, Path::new("/desk/room"), &limits, started).is_ok()
        };
        assert!(check(&[], true));
        assert!(!check(
            &[("runtimeInfo", serde_json::json!({"model": "free"}))],
            true
        ));
        assert!(!check(&[("runtimeInfo", Value::Null)], true));
        assert!(check(&[("runtimeInfo", Value::Null)], false));
        assert!(!check(&[("model", serde_json::json!("free"))], true));
        assert!(!check(&[("options", serde_json::json!({}))], true));
        assert!(!check(&[("cwd", serde_json::json!("/desk"))], true));
    }
}
