//! Explicit completion-only disposition of unavailable historical producer provenance.
use super::*;
use kontor_api::applications::{HistoricalEvidencePacketDto, HistoricalTaskEvidenceDto};
use kontor_scheduler::{HistoricalCompletionEvidence, HistoricalTaskEvidence};

/// Maximum explicit provenance reason accepted with one disposition.
const MAX_HISTORICAL_REASON_BYTES: usize = 2048;
/// Maximum UTF-8 packet bytes accepted per disposition, matching the contract.
const MAX_HISTORICAL_PACKET_BYTES: usize = 64 * 1024;
/// Bound on retained historical dispositions across generations in one run.
const MAX_HISTORICAL_RECORDS: usize = 32;
/// Bound on aggregate raw packet bytes retained across those records.
const MAX_HISTORICAL_PACKET_TOTAL_BYTES: usize = 256 * 1024;

/// Check the persisted-string rules on raw admitted text without normalizing
/// line endings, so the committed packet bytes and SHA-256 remain exact.
fn valid_persisted_text(text: &str) -> bool {
    !text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        && kontor_core::id::reject_sensitive_text("historical evidence", text).is_ok()
}

impl Services {
    fn validate_historical_task(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        pin: &HistoricalTaskEvidence,
    ) -> Result<(), ApiError> {
        let state = self.state()?;
        let task = self.task_row(project_id, pin.task_id)?;
        if task.mini_project_id != Some(epic_id)
            || task.state != TaskState::Done
            || task.imported_state.is_some()
            || task.revision != pin.expected_task_revision
        {
            return Err(self.deny(
                ApiErrorCode::RevisionConflict,
                "historical completion evidence requires the exact native Done task in this epic",
            ));
        }
        let inspection = state
            .with_store(|store| store.snapshot_task_inspection(project_id, pin.task_id))
            .map_err(|error| self.refuse(&error))?
            .value
            .ok_or_else(|| self.deny(ApiErrorCode::NotFound, "the historical task is missing"))?;
        let workflow = inspection.workflow.ok_or_else(|| {
            self.deny(
                ApiErrorCode::RevisionConflict,
                "historical completion evidence requires an active workflow",
            )
        })?;
        if !workflow.active
            || workflow.id != pin.workflow_id
            || workflow.revision != pin.expected_workflow_revision
            || workflow.snapshot.definition_hash != pin.workflow_hash
            || workflow.snapshot.definition.gates.iter().any(|gate| {
                inspection.gates.get(&gate.id) != Some(&kontor_core::state::GateState::Passed)
            })
        {
            return Err(self.deny(
                ApiErrorCode::RevisionConflict,
                "the historical task workflow drifted or a required gate is not passed",
            ));
        }
        Ok(())
    }

    /// Keep every record for history, but only unchanged current-era pins may be consumed.
    ///
    /// Pin drift drops a record from the judged view; a repository or other
    /// infrastructure failure is returned rather than reported as a valid
    /// non-applicability verdict.
    pub(super) fn validated_history_state(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        current: &CompletionState,
    ) -> Result<CompletionState, ApiError> {
        let mut judged = current.clone();
        let mut retained = Vec::with_capacity(current.historical_evidence.len());
        for record in &current.historical_evidence {
            let mut applicable = record.generation == current.generation;
            if applicable {
                for pin in &record.tasks {
                    match self.validate_historical_task(project_id, epic_id, pin) {
                        Ok(()) => {}
                        Err(error)
                            if matches!(
                                error.code,
                                ApiErrorCode::RevisionConflict | ApiErrorCode::NotFound
                            ) =>
                        {
                            applicable = false;
                            break;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            if applicable {
                retained.push(record.clone());
            }
        }
        judged.historical_evidence = retained;
        Ok(judged)
    }

    pub(super) fn require_current_historical_evidence(
        &self,
        project_id: ProjectId,
        epic_id: MiniProjectId,
        current: &CompletionState,
    ) -> Result<(), ApiError> {
        for record in current
            .historical_evidence
            .iter()
            .filter(|record| record.generation == current.generation)
        {
            for pin in &record.tasks {
                self.validate_historical_task(project_id, epic_id, pin)?;
            }
        }
        Ok(())
    }

    pub(super) async fn historical_completion_observation(
        &self,
        stored: &StoredEpicCompletion,
        current: &CompletionState,
        evidence_hash: &ContentHash,
        reason: &str,
        packet: &HistoricalEvidencePacketDto,
        tasks: &[HistoricalTaskEvidenceDto],
    ) -> Result<CompletionObservation, ApiError> {
        if current.phase != CompletionPhase::Tickets
            || reason.trim().is_empty()
            || reason.len() > MAX_HISTORICAL_REASON_BYTES
            || !valid_persisted_text(reason)
            || tasks.is_empty()
            || tasks.len() > 128
        {
            return Err(self.deny(ApiErrorCode::InvalidRequest, "historical evidence requires the ticket gate, a bounded sensitive-free provenance reason and exact tasks"));
        }
        self.require_current_historical_evidence(
            stored.project_id,
            stored.mini_project_id,
            current,
        )?;
        let actual = self.epic_ticket_evidence(stored.project_id, &current.ticket_requirements)?;
        let effective = kontor_scheduler::completion_ticket_evidence(current, &actual);
        let mut seen_tasks = BTreeSet::new();
        let mut pins = Vec::new();
        for offered in tasks {
            if !seen_tasks.insert(offered.task_id) {
                return Err(self.deny(
                    ApiErrorCode::InvalidRequest,
                    "historical evidence repeats a task",
                ));
            }
            let artifact_keys = offered
                .artifact_keys
                .iter()
                .map(|key| ExternalName::parse(key).map_err(|error| self.refuse_domain(&error)))
                .collect::<Result<BTreeSet<_>, _>>()?;
            let requirement = current
                .ticket_requirements
                .iter()
                .find(|task| task.task_id == offered.task_id)
                .ok_or_else(|| {
                    self.deny(
                        ApiErrorCode::InvalidRequest,
                        "historical evidence names a task outside the frozen completion contract",
                    )
                })?;
            let present = effective
                .iter()
                .find(|task| task.task_id == offered.task_id)
                .ok_or_else(|| {
                    self.deny(
                        ApiErrorCode::InvalidRequest,
                        "the historical task has no current evidence projection",
                    )
                })?;
            if artifact_keys.is_empty()
                || artifact_keys.len() != offered.artifact_keys.len()
                || !artifact_keys.is_subset(&requirement.evidence)
                || !artifact_keys.is_disjoint(&present.evidence)
            {
                return Err(self.deny(ApiErrorCode::InvalidRequest, "historical evidence must name distinct, declared, currently missing artifact keys"));
            }
            let pin = HistoricalTaskEvidence {
                task_id: offered.task_id,
                expected_task_revision: offered.expected_task_revision,
                workflow_id: offered.workflow_id,
                expected_workflow_revision: offered.expected_workflow_revision,
                workflow_hash: offered.workflow_hash.clone(),
                artifact_keys,
            };
            self.validate_historical_task(stored.project_id, stored.mini_project_id, &pin)?;
            pins.push(pin);
        }
        let root = self.project_row(stored.project_id)?.root_path;
        let git_dir = artifact_submission::verified_git_blob(
            root.as_str(),
            &packet.commit,
            &packet.path,
            &packet.sha256,
        )
        .await
        .map_err(|rule| self.deny(ApiErrorCode::RevisionConflict, rule))?;
        let locator = serde_json::json!({"kind":"git_blob","git_dir":git_dir,"commit":packet.commit,"path":packet.path,"sha256":packet.sha256});
        let bytes = committee_evidence::read_registered_git_blob(&locator)
            .await
            .map_err(|rule| self.deny(ApiErrorCode::RevisionConflict, rule))?;
        if bytes.is_empty() || bytes.len() > MAX_HISTORICAL_PACKET_BYTES {
            return Err(self.deny(
                ApiErrorCode::InvalidRequest,
                "historical verification packet must contain at most 64 KiB of UTF-8 text",
            ));
        }
        let body = String::from_utf8(bytes).map_err(|_| {
            self.deny(
                ApiErrorCode::InvalidRequest,
                "historical verification packet is not UTF-8",
            )
        })?;
        if body.trim().is_empty() {
            return Err(self.deny(
                ApiErrorCode::InvalidRequest,
                "historical verification packet is blank",
            ));
        }
        if !valid_persisted_text(&body) {
            return Err(self.deny(
                ApiErrorCode::InvalidRequest,
                "historical verification packet contains control characters or sensitive material",
            ));
        }
        let retained_packets: usize = current
            .historical_evidence
            .iter()
            .map(|record| record.packet.len())
            .sum();
        if current.historical_evidence.len() >= MAX_HISTORICAL_RECORDS
            || retained_packets.saturating_add(body.len()) > MAX_HISTORICAL_PACKET_TOTAL_BYTES
        {
            return Err(self.deny(
                ApiErrorCode::InvalidRequest,
                "historical evidence exceeds its bounded aggregate size",
            ));
        }
        // The filesystem read awaited external work. Recheck all mutable pins before commit.
        for pin in &pins {
            self.validate_historical_task(stored.project_id, stored.mini_project_id, pin)?;
        }
        let record = HistoricalCompletionEvidence {
            disposition: kontor_scheduler::HistoricalEvidenceDisposition::ProvenanceUnavailable,
            evidence_hash: evidence_hash.clone(),
            generation: current.generation,
            reason: reason.to_owned(),
            recorded_by: kontor_scheduler::HistoricalEvidenceAuthority::Admin,
            git_dir,
            commit: packet.commit.clone(),
            path: packet.path.clone(),
            sha256: packet.sha256.clone(),
            packet: body,
            tasks: pins,
        };
        // Admit only if the resulting completion state still fits the bounded
        // TPM wake projection with the raw packet referenced by hash/locator.
        let mut probe = current.clone();
        probe.historical_evidence.push(record.clone());
        let probe_state = serde_json::to_value(&probe).map_err(|_| {
            self.deny(
                ApiErrorCode::Unavailable,
                "the completion state does not serialize",
            )
        })?;
        let wake_reason = ExternalName::parse("completion_advanced")
            .map_err(|error| self.refuse_domain(&error))?;
        let projection = completion_wake_projection(
            stored.project_id,
            stored.mini_project_id,
            probe.revision,
            &wake_reason,
            &stored.definition_hash,
            &probe_state,
        )
        .map_err(|_| {
            self.deny(
                ApiErrorCode::Unavailable,
                "the completion wake does not serialize",
            )
        })?;
        BoundedText::parse(&format!("{COMPLETION_WAKE_PREFIX}{projection}")).map_err(|_| {
            self.deny(
                ApiErrorCode::InvalidRequest,
                "historical evidence exceeds the bounded completion wake projection",
            )
        })?;
        Ok(CompletionObservation::HistoricalEvidenceRecorded {
            record,
            evidence: actual,
        })
    }
}
