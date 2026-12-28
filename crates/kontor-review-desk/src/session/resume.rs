//! A limit belongs to an existing, already journalled turn. Never turn a lost
//! reply to a switch into permission to create a second chat.
use super::*;

#[derive(Clone, Debug)]
pub(crate) struct Continuation {
    pub(super) agent: String,
    pub(super) model: Model,
    pub(super) seen: u64,
    pub(super) started: Instant,
    pub(super) labels: BTreeMap<String, String>,
}

impl Continuation {
    pub(crate) fn saved(&self, desk: &Desk<'_>, role: &str) -> crate::attempt::Limited {
        crate::attempt::Limited {
            attempt: String::new(),
            room: desk
                .room
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .into(),
            workspace: desk.workspace.clone(),
            agent: self.agent.clone(),
            model: self.model.clone(),
            seen: self.seen,
            role: role.into(),
        }
    }

    pub(crate) fn restore(t: crate::attempt::Limited, labels: &BTreeMap<String, String>) -> Self {
        let mut labels = labels.clone();
        labels.insert("reviewSeat".into(), t.role);
        Self {
            agent: t.agent,
            labels,
            model: t.model,
            seen: t.seen,
            started: Instant::now(),
        }
    }
}

fn verify_target(value: &Value, id: &str, workspace: &str) -> Result<(), String> {
    if value["id"] != id
        || value["workspaceId"] != workspace
        || !value["archivedAt"].is_null()
        || value["pendingPermissions"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        || value["labels"]["paseo.parent-agent-id"].is_string()
        || value["parentAgentId"].is_string()
    {
        return Err("the review chat or its workspace changed".into());
    }
    Ok(())
}

impl Desk<'_> {
    async fn latest(&self, chat: &str) -> Result<Value, String> {
        let page: Value = self
            .read(
                || {
                    PaseoRpc::timeline_fetch(
                        id(),
                        chat,
                        PaseoProjection::Projected,
                        PaseoDirection::Tail,
                        None,
                        40,
                    )
                },
                "PaseoTimelinePage",
            )
            .await?;
        let parsed: PaseoTimelinePage =
            serde_json::from_value(page.clone()).map_err(|e| e.to_string())?;
        if parsed.agent_id != chat || parsed.reset || parsed.gap || parsed.stale_cursor {
            return Err("the review history cannot be verified".into());
        }
        Ok(page)
    }

    // ZeroSub alone decides whether another account can run this Claude turn.
    // Do not send another prompt while that decision or continuation is pending.
    pub(super) async fn zero_sub<T>(
        &self,
        chat: &str,
        model: &Model,
        limits: &Value,
        seen: &mut u64,
        labels: &BTreeMap<String, String>,
        read: impl Fn(&str) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let until = Instant::now() + self.timeout.min(Duration::from_secs(300));
        loop {
            if self.stopped() || Instant::now() >= until {
                return Err("waiting for ZeroSub to settle this account".into());
            }
            let page = self.latest(chat).await?;
            let parsed: PaseoTimelinePage =
                serde_json::from_value(page.clone()).map_err(|e| e.to_string())?;
            if exhausted(&page, *seen, "claude") {
                if last_words(&parsed, *seen).is_some() {
                    return Err("the account outcome conflicts with a later turn".into());
                }
                self.current(chat, model, limits, labels).await?;
                return Ok(None);
            }
            if let Some((words, seq)) = last_words(&parsed, *seen) {
                self.current(chat, model, limits, labels).await?;
                let row = page["entries"].as_array().and_then(|rows| {
                    rows.iter().rev().find(|e| {
                        e["item"]["pluginId"] == "zerosub" && e["item"]["kind"] == "zerosub-switch"
                    })
                });
                if !row.is_some_and(|r| {
                    r["seqEnd"].as_u64().is_some_and(|s| s > *seen && s < seq)
                        && r["item"]["type"] == "plugin"
                        && r["item"]["version"] == 1
                        && r["item"]["data"]["family"] == "claude"
                        && r["item"]["data"]["continued"] == true
                        && r["item"]["data"]["continuedIn"].is_null()
                }) {
                    return Err("the resumed turn was not confirmed by ZeroSub".into());
                }
                *seen = seq;
                return read(&words).map(Some);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    pub(crate) async fn review<T>(
        &self,
        model: &Model,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
    ) -> Result<(T, Seat), AskFailure> {
        let mut labels = labels.clone();
        labels.insert("reviewSeat".into(), title.to_owned());
        self.ask_inner(model, title, &labels, prompt, read, true)
            .await
    }

    async fn current(
        &self,
        chat: &str,
        model: &Model,
        limits: &Value,
        labels: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let response: Value = self
            .read(|| PaseoRpc::agent_fetch(id(), chat), "PaseoAgentAnswer")
            .await?;
        let agent = &response["agent"];
        verify_target(agent, chat, &self.workspace)?;
        if labels
            .iter()
            .any(|(key, value)| agent["labels"][key] != *value)
            || agent["providerOptionsApplied"] == false
            || agent["currentModeId"] != if zerosub(model) { "default" } else { "build" }
            || model
                .effort
                .as_ref()
                .is_some_and(|effort| agent["effectiveThinkingOptionId"] != *effort)
        {
            return Err("the review identity or effective provider settings changed".into());
        }
        if !matches!(
            check_session(agent, model, &self.room, limits, true)?,
            PaseoAgentStatus::Idle | PaseoAgentStatus::Error
        ) {
            return Err("the previous turn is still running".into());
        }
        Ok(())
    }

    async fn change(
        &self,
        request: PaseoRpc,
        chat: &str,
        held: &impl Fn() -> bool,
    ) -> Result<(), String> {
        if held() || self.stopped() {
            return Err("the review was held before continuation".into());
        }
        let frame = match self.stop.as_deref() {
            Some(path) => self
                .paseo
                .request_unless_stopped(&request, path)
                .await
                .map_err(|e| e.to_string())?
                .ok_or("the desk was stopped")?,
            None => self
                .paseo
                .request(&request)
                .await
                .map_err(|e| e.to_string())?,
        };
        let receipt: Value = frame
            .resolve(&request, "review continuation")
            .map_err(|e| e.to_string())?;
        if receipt["agentId"] != chat
            || receipt["accepted"] != true
            || !receipt["error"].is_null()
            || receipt["deliveryStatus"] == "queued"
        {
            return Err("Paseo did not confirm the review continuation".into());
        }
        Ok(())
    }

    pub(crate) async fn resume<T>(
        &self,
        from: Continuation,
        target: &Model,
        prompt: &str,
        read: impl Fn(&str) -> Result<T, String>,
        held: impl Fn() -> bool,
    ) -> Result<(T, Seat), AskFailure> {
        let uncertain = |r| AskFailure::new(r, Disposition::Uncertain);
        let options = self
            .move_once(&from, target, prompt, held)
            .await
            .map_err(uncertain)?;
        let chat = &from.agent;
        let mut seen = from.seen;
        let result = self
            .converse(chat, target, &options, prompt, &read, &mut seen)
            .await;
        if zerosub(target)
            && result.as_ref().is_err_and(|e| e == LIMIT)
            && let Some(report) = self
                .zero_sub(chat, target, &options, &mut seen, &from.labels, read)
                .await
                .map_err(uncertain)?
        {
            return Ok((
                report,
                Seat {
                    agent: from.agent,
                    model: target.clone(),
                    corrected: false,
                    seconds: from.started.elapsed().as_secs(),
                },
            ));
        }
        self.current(chat, target, &options, &from.labels)
            .await
            .map_err(uncertain)?;
        match result {
            Ok((report, corrected)) => Ok((
                report,
                Seat {
                    agent: from.agent,
                    model: target.clone(),
                    corrected,
                    seconds: from.started.elapsed().as_secs(),
                },
            )),
            Err(reason) if reason == LIMIT => {
                let mut failure = AskFailure::new(reason, Disposition::Clean);
                failure.continuation = Some(Box::new(Continuation {
                    model: target.clone(),
                    seen,
                    ..from
                }));
                Err(failure)
            }
            Err(reason) => Err(uncertain(reason)),
        }
    }

    async fn move_once(
        &self,
        from: &Continuation,
        target: &Model,
        prompt: &str,
        held: impl Fn() -> bool,
    ) -> Result<Value, String> {
        let chat = &from.agent;
        check_companies(&self.companies, &target.company, &target.model)?;
        let server = self
            .paseo
            .server_identity()
            .await
            .map_err(|e| e.to_string())?;
        if !server
            .version
            .as_deref()
            .is_some_and(|v| kontor_runtime_paseo::wire::version_at_least(v, "0.22.4"))
            || server.features.get("agentRequestReceipts") != Some(&true)
        {
            return Err("Paseo cannot confirm a restricted same-chat switch".into());
        }
        let request_for = |m: &Model| {
            PaseoRpc::review_provider_switch(
                id(),
                chat,
                &id(),
                &m.provider,
                &m.model,
                m.effort.as_deref(),
                prompt,
            )
            .map_err(|e| e.to_string())
        };
        let source = request_for(&from.model)?;
        let request = request_for(target)?;
        let options = request.message["providerOptions"].clone();
        self.current(
            chat,
            &from.model,
            &source.message["providerOptions"],
            &from.labels,
        )
        .await?;
        let page = self.latest(chat).await?;
        let parsed: PaseoTimelinePage =
            serde_json::from_value(page.clone()).map_err(|e| e.to_string())?;
        if !last_words(&parsed, 0).is_some_and(|(words, seq)| seq == from.seen && refuses(&words))
            || parsed
                .entries
                .iter()
                .any(|e| e.seq_end > from.seen && e.item.item_type != "plugin")
            || (zerosub(&from.model) && !exhausted(&page, from.seen, "claude"))
        {
            return Err("the original limit turn could not be confirmed".into());
        }
        self.current(
            chat,
            &from.model,
            &source.message["providerOptions"],
            &from.labels,
        )
        .await?;
        if target.provider == from.model.provider {
            if from.model.effort != target.effort
                || (target.model == from.model.model && target.company != from.model.company)
            {
                return Err("the account has no compatible model change".into());
            }
            if target.model != from.model.model {
                self.change(
                    PaseoRpc::review_model(id(), chat, &target.provider, &target.model),
                    chat,
                    &held,
                )
                .await?;
                self.current(chat, target, &options, &from.labels).await?;
            }
            self.change(
                PaseoRpc::send_message(id(), chat, &id(), prompt),
                chat,
                &held,
            )
            .await?;
        } else {
            self.change(request, chat, &held).await?;
        }
        Ok(options)
    }
}

pub(super) fn zerosub(m: &Model) -> bool {
    m.provider == "claude" || m.provider.starts_with("claude-")
}

fn exhausted(page: &Value, seen: u64, provider: &str) -> bool {
    let Some(row) = page["entries"].as_array().and_then(|entries| {
        entries
            .iter()
            .rev()
            .find(|e| e["item"]["pluginId"] == "zerosub" && e["item"]["kind"] == "zerosub-switch")
    }) else {
        return false;
    };
    let item = &row["item"];
    let data = &item["data"];
    row["seqEnd"].as_u64().is_some_and(|seq| seq > seen)
        && item["type"] == "plugin"
        && item["version"] == 1
        && data["family"] == provider
        && data["reason"] == "exhausted"
        && data["outcome"] == "stayed"
        && data["continued"] == false
        && data["from"].is_string()
        && data["from"] == data["to"]
        && ["continuedIn", "toProvider", "toFamily"]
            .iter()
            .all(|k| data.get(*k).is_some_and(Value::is_null))
        && ["delivery", "allowLimited", "sameConversation"]
            .iter()
            .all(|k| data.get(*k).is_none())
}
