//! A limit belongs to an existing, already journalled turn. Never turn a lost
//! reply to a switch into permission to create a second chat.
use super::*;
use kontor_runtime_paseo::wire::{covers_window, expand_to_sequences};

#[derive(Clone, Debug)]
pub(crate) struct Continuation {
    pub(super) agent: String,
    pub(super) model: Model,
    pub(super) seen: u64,
    pub(super) started: Instant,
    pub(super) labels: BTreeMap<String, String>,
}

impl Continuation {
    pub(crate) fn compatible(&self, target: &Model) -> bool {
        self.model.provider != target.provider
            || (self.model.effort == target.effort
                && (target.model != self.model.model || target.company == self.model.company))
    }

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
    // The native switch copies the source toolPolicy. It is not a target
    // argument on 0.22.4. Reject any conflicting projection when present.
    if value
        .get("toolPolicy")
        .is_some_and(|policy| *policy != serde_json::json!({"preapproved":[],"unmatched":"deny"}))
    {
        return Err("the review tool policy changed".into());
    }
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
    /// Read back to the saved refusal. A tail by itself cannot identify a
    /// long resumed turn. Never splice different agents or timeline epochs.
    async fn latest(&self, chat: &str, seen: u64) -> Result<Value, String> {
        let mut before: Option<kontor_runtime_paseo::wire::PaseoTimelineCursor> = None;
        let mut newest = None;
        let mut history = Vec::new();
        let mut rows = Vec::new();
        for _ in 0..64 {
            let direction = if before.is_some() {
                PaseoDirection::Before
            } else {
                PaseoDirection::Tail
            };
            let mut page: Value = self
                .read(
                    || {
                        PaseoRpc::timeline_fetch(
                            id(),
                            chat,
                            PaseoProjection::Projected,
                            direction,
                            before.as_ref(),
                            40,
                        )
                    },
                    "PaseoTimelinePage",
                )
                .await?;
            let parsed: PaseoTimelinePage =
                serde_json::from_value(page.clone()).map_err(|e| e.to_string())?;
            // A Before page owns the starts below its cursor. Its calls
            // can finish in newer windows, filling their apparent gaps.
            let first = parsed
                .entries
                .first()
                .ok_or("the refusal is missing")?
                .seq_start;
            let high = *newest.get_or_insert_with(|| {
                parsed
                    .entries
                    .iter()
                    .map(|e| e.seq_end)
                    .max()
                    .unwrap_or(first)
            });
            let upper = match &before {
                Some(cursor) => cursor.seq.checked_sub(1).ok_or("invalid history cursor")?,
                None => high,
            };
            if parsed.agent_id != chat
                || parsed.direction != direction
                || parsed.projection != PaseoProjection::Projected
                || parsed.error.is_some()
                || parsed.declared_break().is_some()
                || (before.is_none() && parsed.has_newer)
                || parsed.epoch.is_empty()
                || before.as_ref().is_some_and(|c| parsed.epoch != c.epoch)
                || parsed
                    .entries
                    .windows(2)
                    .any(|w| w[0].seq_start >= w[1].seq_start)
                || parsed.entries.iter().any(|e| {
                    e.seq_start > upper
                        || e.seq_end > high
                        || e.seq_start > e.seq_end
                        || e.source_seq_ranges.iter().any(|r| {
                            r.start_seq > r.end_seq
                                || r.start_seq < e.seq_start
                                || r.end_seq > e.seq_end
                        })
                })
                || parsed
                    .start_cursor
                    .as_ref()
                    .is_some_and(|c| c.epoch != parsed.epoch || c.seq != first)
                || parsed
                    .end_cursor
                    .as_ref()
                    .is_some_and(|c| c.epoch != parsed.epoch || c.seq != upper)
                || (parsed.has_older && parsed.start_cursor.is_none())
            {
                return Err("the review history cannot be verified".into());
            }
            history.extend(parsed.entries);
            let entries = page["entries"].as_array_mut().ok_or("missing history")?;
            rows.append(entries);
            if first <= seen && seen <= high {
                let events = expand_to_sequences(&history, first, high)
                    .map_err(|_| "conflicting or oversized review history")?;
                if covers_window(&events, first, high) {
                    // Keep native plugin data, ordered by completion across
                    // the whole read, including calls from older windows.
                    rows.sort_by_key(|row| row["seqEnd"].as_u64());
                    if rows.windows(2).any(|w| w[0]["seqEnd"] == w[1]["seqEnd"]) {
                        return Err("duplicate review history position".into());
                    }
                    *entries = rows;
                    return Ok(page);
                }
            }
            before = parsed.start_cursor.filter(|_| parsed.has_older);
            if before.is_none() {
                return Err("the saved review boundary is unavailable".into());
            }
        }
        Err("the review history exceeded the read limit".into())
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
                self.stop_running_turn(chat, model, limits, labels).await;
                return Err("waiting for ZeroSub to settle this account".into());
            }
            if !self.resting(chat, model, limits, labels).await? {
                tokio::time::sleep(POLL).await;
                continue;
            }
            let page = self.latest(chat, *seen).await?;
            let parsed: PaseoTimelinePage =
                serde_json::from_value(page.clone()).map_err(|e| e.to_string())?;
            // Account continuations can stream progress and then hit a second
            // limit. Only a settled answer following its own switch is a report.
            if self.resting(chat, model, limits, labels).await? {
                let mut boundary = *seen;
                let mut continued = false;
                let mut instruction = None;
                const RESUME: &str = "You were interrupted by a usage limit; that has been sorted out. Continue exactly where you left off.";
                for row in page["entries"].as_array().ok_or("missing history")? {
                    let seq = row["seqEnd"].as_u64().ok_or("missing history position")?;
                    if seq <= *seen {
                        continue;
                    }
                    let item = &row["item"];
                    if item["type"] == "user_message"
                        && (instruction.replace(seq).is_some()
                            || item["text"].as_str().map(str::trim) != Some(RESUME))
                    {
                        return Err("the account outcome conflicts with a later turn".into());
                    }
                    if item["type"] == "plugin"
                        && item["pluginId"] == "zerosub"
                        && item["kind"] == "zerosub-switch"
                        && item["version"] == 1
                        && item["data"]["family"] == "claude"
                        && item["data"]["continued"] == true
                        && item["data"]["continuedIn"].is_null()
                    {
                        boundary = seq;
                        continued = true;
                    }
                }
                // The native resume instruction is valid only with ZeroSub's
                // matching same-chat event. Never admit a later human request.
                if let Some(seq) = instruction {
                    if !continued {
                        return Err("the ZeroSub instruction is unconfirmed".into());
                    }
                    boundary = boundary.max(seq);
                }
                if let Some((words, seq)) = last_words(&parsed, boundary) {
                    if !continued {
                        return Err("the resumed turn was not confirmed by ZeroSub".into());
                    }
                    match read(&words) {
                        Ok(report) => {
                            *seen = seq;
                            return Ok(Some(report));
                        }
                        Err(_) if refuses(&words) => *seen = seq,
                        Err(error) => return Err(error),
                    }
                }
                if exhausted(&page, *seen, "claude") && *seen >= boundary {
                    return Ok(None);
                }
            }
            tokio::time::sleep(POLL).await;
        }
    }

    // Cleanup never authorizes another launch. Only stop a known, still
    // running turn after the room, attempt, provider and restrictions match.
    async fn stop_running_turn(
        &self,
        chat: &str,
        model: &Model,
        limits: &Value,
        labels: &BTreeMap<String, String>,
    ) {
        if matches!(
            self.checked_status(chat, model, limits, labels).await,
            Ok(PaseoAgentStatus::Running | PaseoAgentStatus::Initializing)
        ) {
            let _ = self.paseo.run(&PaseoCommand::agent_stop(chat)).await;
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
        if !self.resting(chat, model, limits, labels).await? {
            return Err("the previous turn is still running".into());
        }
        Ok(())
    }

    async fn resting(
        &self,
        chat: &str,
        model: &Model,
        limits: &Value,
        labels: &BTreeMap<String, String>,
    ) -> Result<bool, String> {
        Ok(matches!(
            self.checked_status(chat, model, limits, labels).await?,
            PaseoAgentStatus::Idle | PaseoAgentStatus::Error
        ))
    }

    async fn checked_status(
        &self,
        chat: &str,
        model: &Model,
        limits: &Value,
        labels: &BTreeMap<String, String>,
    ) -> Result<PaseoAgentStatus, String> {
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
        check_session(agent, model, &self.room, limits, true)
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
        let mut changed = false;
        let options = self
            .move_once(&from, target, prompt, held, &mut changed)
            .await
            .map_err(|reason| {
                // STOP before the first write cannot have moved the chat.
                if !changed
                    && matches!(
                        reason.as_str(),
                        "the review was held before continuation" | "the desk was stopped"
                    )
                {
                    AskFailure::new(reason, Disposition::Stopped)
                } else {
                    uncertain(reason)
                }
            })?;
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
        if let Err(reason) = &result
            && reason != LIMIT
        {
            self.stop_running_turn(chat, target, &options, &from.labels)
                .await;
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

    pub(crate) async fn switch_support(&self) -> Result<(), String> {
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
        Ok(())
    }

    async fn move_once(
        &self,
        from: &Continuation,
        target: &Model,
        prompt: &str,
        held: impl Fn() -> bool,
        changed: &mut bool,
    ) -> Result<Value, String> {
        let chat = &from.agent;
        check_companies(&self.companies, &target.company, &target.model)?;
        self.switch_support().await?;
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
        let page = self.latest(chat, from.seen).await?;
        let parsed: PaseoTimelinePage =
            serde_json::from_value(page.clone()).map_err(|e| e.to_string())?;
        if !last_words(&parsed, from.seen.saturating_sub(1))
            .is_some_and(|(words, seq)| seq == from.seen && refuses(&words))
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
            if !from.compatible(target) {
                return Err("the account has no compatible model change".into());
            }
            if target.model != from.model.model {
                self.change(
                    PaseoRpc::review_model(id(), chat, &target.provider, &target.model),
                    chat,
                    &held,
                )
                .await?;
                *changed = true;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projected_tool_policy_cannot_replace_review_restrictions() {
        let mut agent = serde_json::json!({"id":"one","workspaceId":"work",
            "toolPolicy":{"preapproved":[],"unmatched":"deny"}});
        assert!(verify_target(&agent, "one", "work").is_ok());
        agent["toolPolicy"]["unmatched"] = serde_json::json!("allow");
        assert!(verify_target(&agent, "one", "work").is_err());
    }
}
