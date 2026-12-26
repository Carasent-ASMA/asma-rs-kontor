//! Immutable review evidence and exact required specialist coverage.
//!
//! The checkpoint lives inside the desk's one durable record for a pull
//! request. A content-addressed proof of the checker report and required
//! consultation set is written once and never changes, so editing a checkpoint
//! cannot drop a required specialist or turn missing coverage green.
//!
//! Roles are stored through their ordinary serde form, so a role file that
//! later gives the desk more names needs no new storage format here.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::report::{Consultation, Harm, Report};
use crate::room::{ChangedFile, PullRequest, Risk, risks};
use crate::session::Seat;
use crate::settings::{Model, Settings, Specialist};

/// One unfinished review, with every consultation that already finished.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    /// `owner/name`.
    pub repository: String,
    /// The pull request number.
    pub number: u64,
    /// The reviewed base commit.
    pub base: String,
    /// The reviewed head commit.
    pub head: String,
    /// The pull request title shown in the review room.
    pub title: String,
    /// The pull request description shown in the review room.
    pub body: String,
    /// Canonical review configuration that produced this evidence.
    pub policy: String,
    /// The durable review attempt that owns this evidence.
    #[serde(default)]
    pub attempt: String,
    /// The fixed risks that fired.
    pub risks: Vec<Risk>,
    /// The checker's session as Paseo reported it.
    pub checker_seat: Seat,
    /// The checker's report and its questions.
    pub checker: Report,
    /// Changed files the settings call files without text.
    pub no_text: Vec<String>,
    /// Changed files a reviewer cannot read.
    pub unreadable: Vec<String>,
    /// Unreadable files that need a person.
    pub gaps: Vec<String>,
    /// Every selected role and its answer or missing reason.
    pub consultations: Vec<Consultation>,
    /// The completed seat for each consultation, aligned with `consultations`.
    pub seats: Vec<Option<Seat>>,
    /// A receipt binding each completed report and seat to its own consultation,
    /// aligned with `consultations`.
    pub receipts: Vec<Option<String>>,
}

impl Pending {
    /// How many consultations already have a report.
    #[must_use]
    pub fn completed(&self) -> usize {
        self.consultations
            .iter()
            .filter(|consultation| consultation.report.is_ok())
            .count()
    }

    /// Whether any selected role still has no report.
    #[must_use]
    pub fn has_missing(&self) -> bool {
        self.consultations
            .iter()
            .any(|consultation| consultation.report.is_err())
    }

    pub(crate) fn consistent(&self) -> bool {
        self.seats.len() == self.consultations.len()
            && self.receipts.len() == self.consultations.len()
            && self
                .consultations
                .iter()
                .zip(&self.seats)
                .zip(&self.receipts)
                .all(|((consultation, seat), receipt)| {
                    consultation.report.is_ok() == seat.is_some()
                        && consultation.report.is_ok() == receipt.is_some()
                })
    }

    fn binding(
        &self,
        index: usize,
        consultation: &Consultation,
        report: &Report,
        seat: &Seat,
    ) -> String {
        let value = json!({
            "repository": self.repository,
            "number": self.number,
            "base": self.base,
            "head": self.head,
            "title": self.title,
            "body": self.body,
            "policy": self.policy,
            "attempt": self.attempt,
            "index": index,
            "specialist": consultation.specialist,
            "questions": consultation.questions,
            "seat": seat,
            "report": report,
        });
        format!("{:016x}", stable_hash(&value.to_string()))
    }

    pub(crate) fn bindings_valid(&self) -> bool {
        if !self.consistent() {
            return false;
        }
        self.consultations
            .iter()
            .zip(&self.seats)
            .zip(&self.receipts)
            .enumerate()
            .all(|(index, ((consultation, seat), receipt))| {
                match (&consultation.report, seat, receipt) {
                    (Ok(report), Some(seat), Some(receipt)) => {
                        receipt == &self.binding(index, consultation, report, seat)
                    }
                    (Err(_), None, None) => true,
                    _ => false,
                }
            })
    }

    /// Store one completed consultation with the receipt that binds its report
    /// and session to this exact role and set of questions.
    pub fn complete(&mut self, index: usize, report: Report, seat: Seat) {
        let Some(consultation) = self.consultations.get(index) else {
            return;
        };
        let receipt = self.binding(index, consultation, &report, &seat);
        let consultation = &mut self.consultations[index];
        consultation.report = Ok(report);
        self.seats[index] = Some(seat);
        self.receipts[index] = Some(receipt);
    }

    /// Whether this checkpoint already holds the exact completed answer for one
    /// acknowledged launch. Only a complete receipt binding the role, index,
    /// model, attempt, scope and session counts; an unbound or mismatched
    /// receipt never confirms a launch.
    #[must_use]
    pub fn completes_launch(&self, launch: &crate::launch::Launch, agent: Option<&str>) -> bool {
        if !self.bindings_valid()
            || self.attempt != launch.attempt
            || self.repository != launch.repository
            || self.number != launch.number
            || self.head != launch.head
        {
            return false;
        }
        let pr = PullRequest {
            repository: self.repository.clone(),
            number: self.number,
            title: self.title.clone(),
            body: self.body.clone(),
            base: self.base.clone(),
            head: self.head.clone(),
        };
        if scope(&pr, &self.policy) != launch.scope {
            return false;
        }
        let Some(agent) = agent.filter(|agent| !agent.trim().is_empty()) else {
            return false;
        };
        if launch.checker {
            return self.checker_seat.agent == agent && self.checker_seat.model == launch.model;
        }
        let Some(index) = launch.index else {
            return false;
        };
        let Some(consultation) = self.consultations.get(index) else {
            return false;
        };
        if consultation.specialist.seat() != launch.role {
            return false;
        }
        let Ok(report) = &consultation.report else {
            return false;
        };
        let Some(seat) = self.seats.get(index).and_then(Option::as_ref) else {
            return false;
        };
        let Some(receipt) = self.receipts.get(index).and_then(Option::as_ref) else {
            return false;
        };
        seat.agent == agent
            && seat.model == launch.model
            && receipt == &self.binding(index, consultation, report, seat)
    }

    /// Whether this evidence belongs to the same review inputs and its report
    /// receipts are intact.
    #[must_use]
    pub fn matches(&self, pr: &PullRequest, policy: &str) -> bool {
        self.repository == pr.repository
            && self.number == pr.number
            && self.base == pr.base
            && self.head == pr.head
            && self.title == pr.title
            && self.body == pr.body
            && self.policy == policy
            && self.bindings_valid()
    }

    /// Refuse inconsistent or unbound saved evidence.
    ///
    /// # Errors
    /// Names the inconsistent part.
    pub(crate) fn check_integrity(&self) -> Result<(), String> {
        if !self.consistent() {
            return Err("saved coverage has inconsistent seats or receipts".to_owned());
        }
        if !self.bindings_valid() {
            return Err("saved coverage has a report not bound to its own consultation".to_owned());
        }
        Ok(())
    }

    /// The immutable baseline retained outside the mutable checkpoint:
    /// the checker evidence, required consultations and questions, and every
    /// specialist answer already completed with its seat and receipt. Missing
    /// consultations retain only their requirement, not their transient reason.
    #[must_use]
    pub(crate) fn frozen(&self) -> Self {
        let mut copy = self.clone();
        for (index, consultation) in copy.consultations.iter_mut().enumerate() {
            if consultation.report.is_err() {
                consultation.report = Err("frozen review requirement".to_owned());
                copy.seats[index] = None;
                copy.receipts[index] = None;
            }
        }
        copy
    }

    fn check_requirements(&self, proof: &Self) -> Result<(), String> {
        if self.repository != proof.repository
            || self.number != proof.number
            || self.base != proof.base
            || self.head != proof.head
            || self.title != proof.title
            || self.body != proof.body
            || self.policy != proof.policy
            || self.attempt != proof.attempt
        {
            return Err("saved coverage belongs to other inputs or attempt".to_owned());
        }
        if self.risks != proof.risks
            || self.checker_seat.model != proof.checker_seat.model
            || self.checker_seat.agent != proof.checker_seat.agent
            || self.checker != proof.checker
            || self.no_text != proof.no_text
            || self.unreadable != proof.unreadable
            || self.gaps != proof.gaps
        {
            return Err("saved coverage does not match its immutable checker evidence".to_owned());
        }
        if self.consultations.len() != proof.consultations.len() {
            return Err("saved coverage dropped or added a required consultation".to_owned());
        }
        for (saved, required) in self.consultations.iter().zip(&proof.consultations) {
            if saved.specialist != required.specialist || saved.questions != required.questions {
                return Err(
                    "saved coverage changed the required specialist or its questions".to_owned(),
                );
            }
        }
        Ok(())
    }

    fn completed_matches(
        saved: &Consultation,
        saved_seat: &Option<Seat>,
        saved_receipt: &Option<String>,
        required: &Consultation,
        required_seat: &Option<Seat>,
        required_receipt: &Option<String>,
    ) -> bool {
        match (&saved.report, saved_seat, saved_receipt) {
            (Ok(report), Some(seat), Some(receipt)) => {
                required.report.as_ref().ok() == Some(report)
                    && required_seat.as_ref() == Some(seat)
                    && required_receipt.as_ref() == Some(receipt)
                    && saved.specialist == required.specialist
                    && saved.questions == required.questions
            }
            _ => false,
        }
    }

    /// Whether a newer checkpoint is an extension of this immutable proof:
    /// every requirement is unchanged and every answer already retained is
    /// still present, exact and bound to its own seat and receipt. Newly
    /// completed answers are allowed; they become part of the next proof.
    ///
    /// # Errors
    /// Names the changed or missing part.
    pub(crate) fn compatible_with_proof(&self, proof: &Self) -> Result<(), String> {
        self.check_requirements(proof)?;
        for (index, required) in proof.consultations.iter().enumerate() {
            if required.report.is_ok()
                && !Self::completed_matches(
                    &self.consultations[index],
                    &self.seats[index],
                    &self.receipts[index],
                    required,
                    &proof.seats[index],
                    &proof.receipts[index],
                )
            {
                return Err(
                    "saved coverage dropped or changed a completed specialist answer".to_owned(),
                );
            }
        }
        Ok(())
    }

    /// Restore completed answers that survive in the immutable proof when the
    /// mutable checkpoint lost its aligned entries, while refusing any changed
    /// answer or any answer missing from the proof.
    ///
    /// # Errors
    /// Names the inconsistent entry.
    pub(crate) fn hydrate_from_proof(&mut self, proof: &Self) -> Result<(), String> {
        if !proof.consistent() {
            return Err("the retained review proof has inconsistent seats or receipts".to_owned());
        }
        if self.seats.len() != self.consultations.len()
            || self.receipts.len() != self.consultations.len()
        {
            return Err("saved coverage has inconsistent seats or receipts".to_owned());
        }
        self.check_requirements(proof)?;
        for index in 0..proof.consultations.len() {
            let proof_report = proof.consultations[index].report.as_ref().ok();
            let self_report = self.consultations[index].report.as_ref().ok();
            match (proof_report, self_report) {
                (Some(required), Some(saved)) => {
                    if required != saved {
                        return Err(
                            "saved coverage changed a completed specialist answer".to_owned()
                        );
                    }
                    let required_seat = proof.seats[index].as_ref().ok_or_else(|| {
                        "the retained review proof has inconsistent seats or receipts".to_owned()
                    })?;
                    let required_receipt = proof.receipts[index].as_ref().ok_or_else(|| {
                        "the retained review proof has inconsistent seats or receipts".to_owned()
                    })?;
                    match &self.seats[index] {
                        Some(seat) if seat != required_seat => {
                            return Err(
                                "saved coverage changed a completed specialist seat".to_owned()
                            );
                        }
                        Some(_) => {}
                        None => self.seats[index] = Some(required_seat.clone()),
                    }
                    match &self.receipts[index] {
                        Some(receipt) if receipt != required_receipt => {
                            return Err(
                                "saved coverage changed a completed specialist receipt".to_owned()
                            );
                        }
                        Some(_) => {}
                        None => self.receipts[index] = Some(required_receipt.clone()),
                    }
                }
                (Some(_), None) => {
                    self.consultations[index].report = proof.consultations[index].report.clone();
                    self.seats[index] = proof.seats[index].clone();
                    self.receipts[index] = proof.receipts[index].clone();
                }
                (None, Some(_)) => {
                    return Err(
                        "saved coverage has an answer missing from its immutable proof".to_owned(),
                    );
                }
                (None, None) => {
                    if self.seats[index].is_some() || self.receipts[index].is_some() {
                        return Err("saved coverage has inconsistent seats or receipts".to_owned());
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether this checkpoint still contains the exact checker evidence,
    /// required consultation set and completed answers of the retained proof.
    /// Extra or removed questions, consultations or completed answers are
    /// refused.
    ///
    /// # Errors
    /// Names the changed part.
    pub(crate) fn matches_proof(&self, proof: &Self) -> Result<(), String> {
        self.check_requirements(proof)?;
        for (index, required) in proof.consultations.iter().enumerate() {
            let saved = &self.consultations[index];
            match (required.report.is_ok(), saved.report.is_ok()) {
                (true, true) => {
                    if !Self::completed_matches(
                        saved,
                        &self.seats[index],
                        &self.receipts[index],
                        required,
                        &proof.seats[index],
                        &proof.receipts[index],
                    ) {
                        return Err(
                            "saved coverage changed a completed specialist answer".to_owned()
                        );
                    }
                }
                (true, false) => {
                    return Err("saved coverage dropped a completed specialist answer".to_owned());
                }
                (false, true) => {
                    return Err(
                        "saved coverage has an answer missing from its immutable proof".to_owned(),
                    );
                }
                (false, false) => {}
            }
        }
        Ok(())
    }

    /// Check that the saved coverage is exactly what this change, checker report
    /// and policy require, with one reply per asked question and an independent
    /// configured model for every completed consultation.
    ///
    /// # Errors
    /// Names the inconsistent or unsafe part.
    pub fn validate(&self, settings: &Settings, files: &[ChangedFile]) -> Result<(), String> {
        if !self.consistent() {
            return Err("saved coverage has inconsistent seats or receipts".to_owned());
        }
        let expected_risks = risks(files, settings);
        if self.risks != expected_risks {
            return Err("saved risks do not match this change and policy".to_owned());
        }
        let unreadable: Vec<String> = files
            .iter()
            .filter(|file| !file.readable)
            .map(|file| file.path.clone())
            .collect();
        if self.unreadable != unreadable {
            return Err("saved unreadable files do not match this change".to_owned());
        }
        let no_text: Vec<String> = unreadable
            .iter()
            .filter(|path| settings.no_text.0.is_match(path))
            .cloned()
            .collect();
        if self.no_text != no_text {
            return Err("saved no-text files do not match this policy".to_owned());
        }
        let gaps: Vec<String> = unreadable
            .iter()
            .filter(|path| !settings.no_text.0.is_match(path))
            .cloned()
            .collect();
        if self.gaps != gaps {
            return Err("saved unreadable gaps do not match this change".to_owned());
        }
        self.validate_coverage(settings)
    }

    fn validate_coverage(&self, settings: &Settings) -> Result<(), String> {
        if self.checker_seat.agent.trim().is_empty()
            || !settings.checkers.contains(&self.checker_seat.model)
        {
            return Err("saved checker session is not a configured checker".to_owned());
        }
        validate_report(&self.checker, None, &self.unreadable, "checker")?;

        let mut called = crate::report::specialists(&self.risks, &self.checker.questions);
        let claims = self.checker.claims();
        if called.is_empty() && !claims.is_empty() {
            called.push(Specialist::Contracts);
        }
        let confirms = called.first().copied();
        let expected: Vec<(Specialist, Vec<crate::report::Question>)> = called
            .iter()
            .map(|&who| {
                let mut questions = crate::report::questions_for(who, &self.checker.questions);
                if Some(who) == confirms {
                    questions.extend(claims.iter().cloned());
                }
                (who, questions)
            })
            .collect();
        if self.consultations.len() != expected.len() {
            return Err("saved coverage does not name the exact required specialists".to_owned());
        }
        let mut seen: Vec<Specialist> = Vec::new();
        let mut agents: Vec<String> = vec![self.checker_seat.agent.clone()];
        for (index, ((consultation, seat), (who, questions))) in self
            .consultations
            .iter()
            .zip(&self.seats)
            .zip(&expected)
            .enumerate()
        {
            if seen.contains(&consultation.specialist) {
                return Err("saved coverage names a specialist twice".to_owned());
            }
            seen.push(consultation.specialist);
            if consultation.specialist != *who || consultation.questions != *questions {
                return Err(
                    "saved coverage does not match the exact required specialist questions"
                        .to_owned(),
                );
            }
            match (&consultation.report, seat, &self.receipts[index]) {
                (Ok(report), Some(seat), Some(receipt)) => {
                    if seat.agent.trim().is_empty() || !settings.specialists.contains(&seat.model) {
                        return Err(
                            "saved specialist session is not a configured specialist".to_owned()
                        );
                    }
                    if seat.model.company == self.checker_seat.model.company {
                        return Err(
                            "saved specialist session shares the checker's company".to_owned()
                        );
                    }
                    if agents.contains(&seat.agent) {
                        return Err(
                            "saved coverage reuses one session for two required roles".to_owned()
                        );
                    }
                    agents.push(seat.agent.clone());
                    validate_report(
                        report,
                        Some(questions.len()),
                        &self.unreadable,
                        "specialist",
                    )?;
                    if receipt != &self.binding(index, consultation, report, seat) {
                        return Err(
                            "saved specialist report is not bound to its own consultation"
                                .to_owned(),
                        );
                    }
                }
                (Err(_), None, None) => {}
                _ => return Err("saved coverage has inconsistent seats".to_owned()),
            }
        }
        Ok(())
    }
}

fn validate_report(
    report: &Report,
    asked: Option<usize>,
    unreadable: &[String],
    role: &str,
) -> Result<(), String> {
    if report.unread.iter().any(|path| !unreadable.contains(path)) {
        return Err(format!("saved {role} report names an unknown unread file"));
    }
    if report.blocking.iter().any(|finding| {
        [&finding.file, &finding.problem, &finding.failure]
            .iter()
            .any(|text| text.trim().is_empty())
    }) {
        return Err(format!(
            "saved {role} report has an incomplete blocking finding"
        ));
    }
    if report
        .questions
        .iter()
        .any(|question| question.file.trim().is_empty() || question.question.trim().is_empty())
    {
        return Err(format!("saved {role} report has an incomplete question"));
    }
    if report
        .questions
        .iter()
        .any(|question| question.harm == Harm::None)
    {
        return Err(format!("saved {role} report has a harmless question"));
    }
    if report.suggestions.iter().any(|suggestion| {
        suggestion.harm.is_grave() || (suggestion.claimed_solved && suggestion.harm != Harm::None)
    }) {
        return Err(format!(
            "saved {role} report has a serious suggestion that belongs elsewhere"
        ));
    }
    match asked {
        None => {
            if !report.answers.is_empty() {
                return Err(format!("saved {role} report has unexpected answers"));
            }
        }
        Some(count) => {
            if report.answers.len() != count {
                return Err(format!(
                    "saved {role} report does not answer every asked question once"
                ));
            }
            for number in 1..=count {
                let mut answers = report
                    .answers
                    .iter()
                    .filter(|answer| answer.question == number);
                match (answers.next(), answers.next()) {
                    (Some(answer), None) if !answer.proof.trim().is_empty() => {}
                    _ => {
                        return Err(format!(
                            "saved {role} report has an invalid answer to question {number}"
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct RulePolicy<'a> {
    specialist: Specialist,
    reason: &'a str,
    path: Option<&'a str>,
    code: Option<&'a str>,
}

#[derive(Serialize)]
struct ReviewPolicy<'a> {
    checkers: &'a [Model],
    specialists: &'a [Model],
    max_specialists: usize,
    timeout_minutes: u64,
    rules_skip: &'a str,
    no_text: &'a str,
    rules: Vec<RulePolicy<'a>>,
}

/// Canonical text of every setting that shapes one review's consultations.
///
/// Live scheduling settings stay out: changing `sessions_per_day` or
/// `at_once` after a quota pause must not lose the unfinished evidence.
#[must_use]
pub fn policy(settings: &Settings) -> String {
    let rules = settings
        .rules
        .iter()
        .map(|rule| RulePolicy {
            specialist: rule.specialist,
            reason: &rule.reason,
            path: rule.path.as_ref().map(|pattern| pattern.0.as_str()),
            code: rule.code.as_ref().map(|pattern| pattern.0.as_str()),
        })
        .collect();
    let policy = ReviewPolicy {
        checkers: &settings.checkers,
        specialists: &settings.specialists,
        max_specialists: settings.max_specialists,
        timeout_minutes: settings.timeout_minutes,
        rules_skip: settings.rules_skip.0.as_str(),
        no_text: settings.no_text.0.as_str(),
        rules,
    };
    serde_json::to_string(&policy).unwrap_or_default()
}

pub(crate) fn stable_hash(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Stable identity of every review input that can shape a result.
#[must_use]
pub fn scope(pr: &PullRequest, policy: &str) -> String {
    let text = format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        pr.repository, pr.number, pr.base, pr.head, pr.title, pr.body, policy
    );
    format!("{:016x}", stable_hash(&text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{Answer, Question, Verdict};

    const SETTINGS: &str = r"
checkers: [{company: a, provider: p, model: m}]
specialists: [{company: b, provider: p, model: s}, {company: a, provider: p, model: s-a}]
max_specialists: 2
timeout_minutes: 1
rules_skip: 'a^'
no_text: '\.png$'
rules:
  - {specialist: security, reason: auth, path: 'auth'}
  - {specialist: database, reason: db, path: '\.sql$'}
";

    fn pr() -> PullRequest {
        PullRequest {
            repository: "owner/name".to_owned(),
            number: 7,
            title: "A change".to_owned(),
            body: "Body".to_owned(),
            base: "b".repeat(40),
            head: "h".repeat(40),
        }
    }

    fn settings() -> Settings {
        Settings::parse(SETTINGS).unwrap()
    }

    fn seat(agent: &str, company: &str, model: &str) -> Seat {
        Seat {
            agent: agent.to_owned(),
            model: Model {
                company: company.to_owned(),
                provider: "p".to_owned(),
                model: model.to_owned(),
                effort: None,
            },
            corrected: false,
            seconds: 1,
        }
    }

    fn reports(asked: usize, verdict: Verdict) -> Report {
        Report {
            blocking: vec![],
            suggestions: vec![],
            questions: vec![],
            answers: (1..=asked)
                .map(|number| Answer {
                    question: number,
                    verdict,
                    proof: "a.rs:1".to_owned(),
                })
                .collect(),
            unread: vec![],
        }
    }

    fn pending_valid() -> (Settings, Vec<ChangedFile>, Pending) {
        let settings = settings();
        let files = vec![
            ChangedFile {
                path: "auth.rs".to_owned(),
                lines: vec![],
                readable: true,
            },
            ChangedFile {
                path: "m.sql".to_owned(),
                lines: vec![],
                readable: true,
            },
        ];
        let risks = risks(&files, &settings);
        let checker = Report {
            blocking: vec![],
            suggestions: vec![],
            questions: vec![],
            answers: vec![],
            unread: vec![],
        };
        let consultation = |who, questions: Vec<Question>, report| Consultation {
            specialist: who,
            questions,
            report,
        };
        let pr = pr();
        let mut pending = Pending {
            repository: pr.repository,
            number: pr.number,
            base: pr.base,
            head: pr.head,
            title: pr.title,
            body: pr.body,
            policy: policy(&settings),
            attempt: "attempt-1".to_owned(),
            risks,
            checker_seat: seat("a1", "a", "m"),
            checker,
            no_text: vec![],
            unreadable: vec![],
            gaps: vec![],
            consultations: vec![
                consultation(Specialist::Security, vec![], Err("waiting".to_owned())),
                consultation(
                    Specialist::Database,
                    vec![],
                    Err("no other company is available".to_owned()),
                ),
            ],
            seats: vec![None, None],
            receipts: vec![None, None],
        };
        pending.complete(0, reports(0, Verdict::NoProblem), seat("a2", "b", "s"));
        (settings, files, pending)
    }

    #[test]
    fn policy_tracks_review_inputs_and_ignores_live_scheduling() {
        let first = policy(&Settings::parse(SETTINGS).unwrap());
        assert_eq!(first, policy(&Settings::parse(SETTINGS).unwrap()));
        for (from, to) in [
            ("max_specialists: 2", "max_specialists: 1"),
            ("model: s", "model: t"),
            ("reason: auth", "reason: auth again"),
            (r"\.png$", r"\.jpg$"),
            ("timeout_minutes: 1", "timeout_minutes: 2"),
        ] {
            let changed = SETTINGS.replace(from, to);
            assert_ne!(changed, SETTINGS, "{from}");
            assert_ne!(first, policy(&Settings::parse(&changed).unwrap()), "{from}");
        }
        let live = |per_day: usize| {
            format!(
                "{SETTINGS}\nlive:\n  server: srv\n  paseo: /bin/paseo\n  gh: /bin/gh\n  project: p\n  folder: /tmp/desk\n  repositories: [owner/name]\n  sessions_per_day: {per_day}\n  at_once: 1\n  replaces: ''\n"
            )
        };
        assert_eq!(first, policy(&Settings::parse(&live(10)).unwrap()));
        assert_eq!(
            policy(&Settings::parse(&live(10)).unwrap()),
            policy(&Settings::parse(&live(100)).unwrap())
        );
    }

    fn persist(folder: &std::path::Path, pending: &Pending) -> std::path::PathBuf {
        let pr = PullRequest {
            repository: pending.repository.clone(),
            number: pending.number,
            title: pending.title.clone(),
            body: pending.body.clone(),
            base: pending.base.clone(),
            head: pending.head.clone(),
        };
        let owner = crate::store::Attempt::new(
            &pr,
            &pending.policy,
            pending.attempt.clone(),
            Vec::new(),
            "2026-01-20T12:00:00Z".parse().unwrap(),
        );
        let mut record = crate::store::Record::new(&pr.repository, pr.number);
        record.attempt = Some(owner);
        crate::store::create(folder, record).unwrap();
        crate::store::save_coverage(
            folder,
            &pending.repository,
            pending.number,
            &pending.attempt,
            pending,
        )
        .unwrap();
        std::fs::read_dir(folder.join("records"))
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("record-"))
            .unwrap()
            .path()
    }

    #[test]
    fn evidence_belongs_to_one_repository_pr_base_head_text_and_policy() {
        let folder = tempfile::tempdir().unwrap();
        let pr = pr();
        let (_, _, pending) = pending_valid();
        let record_path = persist(folder.path(), &pending);
        let record = crate::store::load(folder.path(), &pending.repository, pending.number)
            .unwrap()
            .unwrap();
        assert_eq!(record.coverage.as_ref().unwrap().pending.head, pending.head);
        assert!(
            crate::store::save_coverage(
                folder.path(),
                &pending.repository,
                pending.number,
                "attempt-2",
                &pending,
            )
            .unwrap_err()
            .contains("another review attempt")
        );
        for change in 0..5 {
            let mut other = pr.clone();
            match change {
                0 => other.repository = "owner/other".to_owned(),
                1 => other.number = 8,
                2 => other.base = "x".repeat(40),
                3 => other.head = "x".repeat(40),
                _ => other.body = "Changed".to_owned(),
            }
            assert!(!pending.matches(&other, &pending.policy), "{change}");
        }
        assert!(!pending.matches(&pr, "policy"));
        let original = std::fs::read(&record_path).unwrap();
        let mut tampered: serde_json::Value = serde_json::from_slice(&original).unwrap();
        tampered["coverage"]["pending"]["head"] = json!("x".repeat(40));
        std::fs::write(&record_path, tampered.to_string()).unwrap();
        assert!(
            crate::store::load(folder.path(), &pending.repository, pending.number)
                .unwrap_err()
                .contains("cannot be trusted")
        );
        std::fs::write(&record_path, original).unwrap();
    }

    #[test]
    fn an_altered_checkpoint_cannot_drop_a_required_consultation() {
        let folder = tempfile::tempdir().unwrap();
        let (_, _, pending) = pending_valid();
        let record_path = persist(folder.path(), &pending);
        let original = std::fs::read(&record_path).unwrap();
        let mut tampered: serde_json::Value = serde_json::from_slice(&original).unwrap();
        let consultations = tampered["coverage"]["pending"]["consultations"]
            .as_array_mut()
            .unwrap();
        consultations.remove(1);
        tampered["coverage"]["pending"]["seats"]
            .as_array_mut()
            .unwrap()
            .truncate(1);
        tampered["coverage"]["pending"]["receipts"]
            .as_array_mut()
            .unwrap()
            .truncate(1);
        std::fs::write(&record_path, tampered.to_string()).unwrap();
        let error =
            crate::store::load(folder.path(), &pending.repository, pending.number).unwrap_err();
        assert!(error.contains("required consultation"), "{error}");
        assert_eq!(
            std::fs::read_to_string(
                folder.path().join("evidence").join(
                    std::fs::read_dir(folder.path().join("evidence"))
                        .unwrap()
                        .next()
                        .unwrap()
                        .unwrap()
                        .file_name()
                )
            )
            .unwrap(),
            serde_json::to_string(&pending.frozen()).unwrap()
        );
    }

    #[test]
    fn an_altered_checkpoint_cannot_drop_a_required_question() {
        let folder = tempfile::tempdir().unwrap();
        let (_, _, mut pending) = pending_valid();
        let question = crate::report::Question {
            file: "auth.rs".to_owned(),
            line: 1,
            question: "Who may read this?".to_owned(),
            harm: crate::report::Harm::Leak,
            ask: crate::settings::Specialist::Security,
        };
        pending.consultations[0].report = Err("waiting".to_owned());
        pending.seats[0] = None;
        pending.receipts[0] = None;
        pending.checker.questions.push(question.clone());
        pending.consultations[0].questions.push(question);
        pending.complete(0, reports(1, Verdict::NoProblem), seat("a2", "b", "s"));
        let record_path = persist(folder.path(), &pending);
        let original = std::fs::read(&record_path).unwrap();
        let proof_file = std::fs::read_dir(folder.path().join("evidence"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let proof_bytes = std::fs::read(&proof_file).unwrap();

        let mut tampered = pending.clone();
        tampered.consultations[0].questions.clear();
        let report = tampered.consultations[0].report.as_ref().unwrap().clone();
        tampered.receipts[0] = Some(tampered.binding(
            0,
            &tampered.consultations[0],
            &report,
            tampered.seats[0].as_ref().unwrap(),
        ));
        let mut changed = serde_json::from_slice::<serde_json::Value>(&original).unwrap();
        changed["coverage"]["pending"] = serde_json::to_value(&tampered).unwrap();
        std::fs::write(&record_path, changed.to_string()).unwrap();
        let error =
            crate::store::load(folder.path(), &pending.repository, pending.number).unwrap_err();
        assert!(
            error.contains("required specialist or its questions"),
            "{error}"
        );
        std::fs::write(&record_path, &original).unwrap();

        let mut changed = serde_json::from_slice::<serde_json::Value>(&original).unwrap();
        changed["coverage"]["pending"]["checker"]["questions"] = json!([]);
        std::fs::write(&record_path, changed.to_string()).unwrap();
        let error =
            crate::store::load(folder.path(), &pending.repository, pending.number).unwrap_err();
        assert!(error.contains("immutable checker evidence"), "{error}");
        assert_eq!(std::fs::read(&proof_file).unwrap(), proof_bytes);
    }

    #[test]
    fn an_invalid_saved_file_is_neither_treated_as_absent_nor_overwritten() {
        let folder = tempfile::tempdir().unwrap();
        let (_, _, pending) = pending_valid();
        let record_path = persist(folder.path(), &pending);
        for bad in [b"not json".to_vec(), b"{}".to_vec()] {
            std::fs::write(&record_path, &bad).unwrap();
            assert!(
                crate::store::load(folder.path(), &pending.repository, pending.number).is_err()
            );
            assert!(
                crate::store::save_coverage(
                    folder.path(),
                    &pending.repository,
                    pending.number,
                    &pending.attempt,
                    &pending,
                )
                .is_err()
            );
            assert_eq!(std::fs::read(&record_path).unwrap(), bad);
        }
    }

    #[test]
    fn another_attempt_cannot_clear_saved_evidence() {
        let folder = tempfile::tempdir().unwrap();
        let (_, _, pending) = pending_valid();
        let record_path = persist(folder.path(), &pending);
        let original = std::fs::read(&record_path).unwrap();
        let error = crate::store::update(
            folder.path(),
            &pending.repository,
            pending.number,
            |record| {
                record.coverage = None;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.contains("retained proof exists"), "{error}");
        assert_eq!(std::fs::read(&record_path).unwrap(), original);
    }

    #[test]
    fn saved_coverage_must_match_roles_replies_and_independent_models() {
        let (settings, files, mut pending) = pending_valid();
        pending.validate(&settings, &files).unwrap();

        let mut duplicate = pending.clone();
        duplicate.consultations[1].specialist = Specialist::Security;
        assert!(
            duplicate
                .validate(&settings, &files)
                .unwrap_err()
                .contains("twice")
                || duplicate
                    .validate(&settings, &files)
                    .unwrap_err()
                    .contains("exact required")
        );

        let mut same_company = pending.clone();
        same_company.seats[0] = Some(seat("a2", "a", "s-a"));
        assert!(
            same_company
                .validate(&settings, &files)
                .unwrap_err()
                .contains("company")
        );

        let mut unknown_model = pending.clone();
        unknown_model.seats[0] = Some(seat("a2", "b", "other"));
        assert!(
            unknown_model
                .validate(&settings, &files)
                .unwrap_err()
                .contains("configured specialist")
        );

        let mut bad_reply = pending.clone();
        bad_reply.consultations[0].report = Ok(reports(1, Verdict::NoProblem));
        assert!(
            bad_reply
                .validate(&settings, &files)
                .unwrap_err()
                .contains("answer")
        );

        let mut wrong_role = pending.clone();
        wrong_role.consultations.remove(1);
        wrong_role.seats.remove(1);
        wrong_role.receipts.remove(1);
        assert!(
            wrong_role
                .validate(&settings, &files)
                .unwrap_err()
                .contains("exact required")
        );

        // Two completed roles cannot share one native session or report receipt.
        let mut shared = pending.clone();
        shared.consultations[1].report = Ok(reports(0, Verdict::NoProblem));
        shared.seats[1] = Some(seat("a2", "b", "s"));
        shared.receipts[1] = Some(shared.receipts[0].clone().unwrap());
        assert!(
            shared
                .validate(&settings, &files)
                .unwrap_err()
                .contains("reuses one session")
        );
        let mut copied_report = pending.clone();
        copied_report.consultations[1].report = Ok(reports(0, Verdict::NoProblem));
        copied_report.seats[1] = Some(seat("other", "b", "s"));
        copied_report.receipts[1] = copied_report.receipts[0].clone();
        assert!(
            copied_report
                .validate(&settings, &files)
                .unwrap_err()
                .contains("bound")
        );

        // A grave data-loss question keeps Database in the exact required set
        // and gives it that exact question.
        let question = Question {
            file: "m.sql".to_owned(),
            line: 1,
            question: "Is data lost?".to_owned(),
            harm: Harm::Data,
            ask: Specialist::Database,
        };
        let mut data_question = pending.clone();
        data_question.checker.questions = vec![question.clone()];
        data_question.consultations[1].questions = vec![question];
        data_question.validate(&settings, &files).unwrap();
        let mut without_database = data_question.clone();
        without_database.consultations.remove(1);
        without_database.seats.remove(1);
        without_database.receipts.remove(1);
        assert!(
            without_database
                .validate(&settings, &files)
                .unwrap_err()
                .contains("exact required")
        );
        pending = data_question;
        pending.consultations[1].questions.clear();
        assert!(pending.validate(&settings, &files).is_err());
    }

    #[test]
    fn a_lost_checkpoint_is_not_treated_as_a_fresh_review() {
        let folder = tempfile::tempdir().unwrap();
        let (_, _, pending) = pending_valid();
        let record_path = persist(folder.path(), &pending);
        let original = std::fs::read(&record_path).unwrap();
        let mut tampered: serde_json::Value = serde_json::from_slice(&original).unwrap();
        tampered["coverage"] = serde_json::Value::Null;
        std::fs::write(&record_path, tampered.to_string()).unwrap();
        let error =
            crate::store::load(folder.path(), &pending.repository, pending.number).unwrap_err();
        assert!(
            error.contains("missing while its retained proof exists"),
            "{error}"
        );
        assert!(folder.path().join("evidence").exists());
    }
}
