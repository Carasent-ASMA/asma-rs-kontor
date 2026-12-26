//! Durable evidence of a review that still misses some specialist answers.
//!
//! One file lives under the desk's own `results` folder for each repository,
//! pull request, base commit, head commit, PR text and review policy. A changed
//! input therefore never finds or reuses another review's evidence. Completed
//! consultations stay complete, and a later attempt recovers only what is
//! missing.
//!
//! Roles are stored through their ordinary serde form, so a role file that
//! later gives the desk more names needs no new storage format here.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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

    fn consistent(&self) -> bool {
        self.seats.len() == self.consultations.len()
            && self
                .consultations
                .iter()
                .zip(&self.seats)
                .all(|(consultation, seat)| consultation.report.is_ok() == seat.is_some())
    }

    /// Whether this evidence belongs to the same review inputs.
    #[must_use]
    pub fn matches(&self, pr: &PullRequest, policy: &str) -> bool {
        self.repository == pr.repository
            && self.number == pr.number
            && self.base == pr.base
            && self.head == pr.head
            && self.title == pr.title
            && self.body == pr.body
            && self.policy == policy
            && self.consistent()
    }

    fn same_review(&self, other: &Self) -> bool {
        self.repository == other.repository
            && self.number == other.number
            && self.base == other.base
            && self.head == other.head
            && self.title == other.title
            && self.body == other.body
            && self.policy == other.policy
    }

    /// Check that the saved coverage is exactly what this change, checker report
    /// and policy require, with one reply per asked question and an independent
    /// configured model for every completed consultation.
    ///
    /// # Errors
    /// Names the inconsistent or unsafe part.
    pub fn validate(&self, settings: &Settings, files: &[ChangedFile]) -> Result<(), String> {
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
        for ((consultation, seat), (who, questions)) in
            self.consultations.iter().zip(&self.seats).zip(&expected)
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
            match (&consultation.report, seat) {
                (Ok(report), Some(seat)) => {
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
                    validate_report(
                        report,
                        Some(questions.len()),
                        &self.unreadable,
                        "specialist",
                    )?;
                }
                (Err(_), None) => {}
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

fn stable_hash(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn key_hash(policy: &str, title: &str, body: &str) -> u64 {
    stable_hash(&format!("{policy}\u{1f}{title}\u{1f}{body}"))
}

fn file_name(
    repository: &str,
    number: u64,
    base: &str,
    head: &str,
    policy: &str,
    title: &str,
    body: &str,
) -> String {
    format!(
        "pending-{}-{number}-{head}-{base}-{:016x}.json",
        repository.replace('/', "__"),
        key_hash(policy, title, body)
    )
}

/// Where the evidence for these exact inputs lives.
#[must_use]
pub fn path(folder: &Path, pr: &PullRequest, policy: &str) -> PathBuf {
    folder.join("results").join(file_name(
        &pr.repository,
        pr.number,
        &pr.base,
        &pr.head,
        policy,
        &pr.title,
        &pr.body,
    ))
}

fn path_of(folder: &Path, pending: &Pending) -> PathBuf {
    folder.join("results").join(file_name(
        &pending.repository,
        pending.number,
        &pending.base,
        &pending.head,
        &pending.policy,
        &pending.title,
        &pending.body,
    ))
}

/// Read unfinished evidence only for the same inputs and a consistent record.
///
/// A missing file is `Ok(None)`. An unreadable, invalid or inconsistent file is
/// an error and is left untouched for a person instead of being treated as
/// absent.
///
/// # Errors
/// Names why the existing evidence cannot be trusted.
pub fn load(folder: &Path, pr: &PullRequest, policy: &str) -> Result<Option<Pending>, String> {
    let file = path(folder, pr, policy);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "the unfinished review evidence {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let pending: Pending = serde_json::from_str(&text).map_err(|error| {
        format!(
            "the unfinished review evidence {} is not valid: {error}",
            file.display()
        )
    })?;
    if !pending.matches(pr, policy) {
        return Err(format!(
            "the unfinished review evidence {} belongs to other inputs or is inconsistent",
            file.display()
        ));
    }
    Ok(Some(pending))
}

/// Write one unfinished review atomically, keeping invalid or other records
/// untouched.
///
/// # Errors
/// Says why the evidence could not be written or why an existing file was not
/// safe to replace.
pub fn save(folder: &Path, pending: &Pending) -> Result<(), String> {
    if !pending.consistent() {
        return Err("refusing to write inconsistent unfinished review evidence".to_owned());
    }
    let file = path_of(folder, pending);
    match fs::read_to_string(&file) {
        Ok(text) => {
            let existing: Pending = serde_json::from_str(&text).map_err(|error| {
                format!(
                    "the existing unfinished review evidence {} could not be read: {error}",
                    file.display()
                )
            })?;
            if !existing.consistent() || !existing.same_review(pending) {
                return Err(format!(
                    "the existing unfinished review evidence {} is inconsistent or belongs to other inputs",
                    file.display()
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "the existing unfinished review evidence {} could not be read: {error}",
                file.display()
            ));
        }
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let new = file.with_extension("new");
    let text = serde_json::to_vec(pending).map_err(|error| error.to_string())?;
    fs::write(&new, text)
        .and_then(|()| fs::rename(new, file))
        .map_err(|error| error.to_string())
}

/// Remove finished evidence for these exact inputs.
///
/// # Errors
/// Refuses to remove a file that is unreadable, invalid or belongs to other
/// inputs.
pub fn remove(folder: &Path, pr: &PullRequest, policy: &str) -> Result<(), String> {
    let file = path(folder, pr, policy);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "the finished review evidence {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let pending: Pending = serde_json::from_str(&text).map_err(|error| {
        format!(
            "the finished review evidence {} is not valid: {error}",
            file.display()
        )
    })?;
    if !pending.matches(pr, policy) {
        return Err(format!(
            "the finished review evidence {} belongs to other inputs or is inconsistent",
            file.display()
        ));
    }
    fs::remove_file(&file).map_err(|error| error.to_string())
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
        let pending = Pending {
            repository: pr.repository,
            number: pr.number,
            base: pr.base,
            head: pr.head,
            title: pr.title,
            body: pr.body,
            policy: policy(&settings),
            risks,
            checker_seat: seat("a1", "a", "m"),
            checker,
            no_text: vec![],
            unreadable: vec![],
            gaps: vec![],
            consultations: vec![
                consultation(
                    Specialist::Security,
                    vec![],
                    Ok(reports(0, Verdict::NoProblem)),
                ),
                consultation(
                    Specialist::Database,
                    vec![],
                    Err("no other company is available".to_owned()),
                ),
            ],
            seats: vec![Some(seat("a2", "b", "s")), None],
        };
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

    #[test]
    fn evidence_belongs_to_one_repository_pr_base_head_text_and_policy() {
        let folder = tempfile::tempdir().unwrap();
        let pr = pr();
        let policy = "policy";
        let (_, _, pending) = pending_valid();
        save(folder.path(), &pending).unwrap();
        assert!(load(folder.path(), &pr, &pending.policy).unwrap().is_some());
        assert!(load(folder.path(), &pr, policy).unwrap().is_none());
        for change in 0..5 {
            let mut other = pr.clone();
            match change {
                0 => other.repository = "owner/other".to_owned(),
                1 => other.number = 8,
                2 => other.base = "x".repeat(40),
                3 => other.head = "x".repeat(40),
                _ => other.body = "Changed".to_owned(),
            }
            assert!(
                load(folder.path(), &other, &pending.policy)
                    .unwrap()
                    .is_none(),
                "{change}"
            );
        }
        let file = path(folder.path(), &pr, &pending.policy);
        let mut wrong = pending.clone();
        wrong.body = "Changed".to_owned();
        std::fs::write(&file, serde_json::to_vec(&wrong).unwrap()).unwrap();
        assert!(load(folder.path(), &pr, &pending.policy).is_err());
    }

    #[test]
    fn an_invalid_saved_file_is_neither_treated_as_absent_nor_overwritten() {
        let folder = tempfile::tempdir().unwrap();
        let pr = pr();
        let policy = policy(&settings());
        let file = path(folder.path(), &pr, &policy);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for bad in [b"not json".to_vec(), b"{}".to_vec()] {
            std::fs::write(&file, &bad).unwrap();
            assert!(load(folder.path(), &pr, &policy).is_err());
            assert!(remove(folder.path(), &pr, &policy).is_err());
        }
        std::fs::write(&file, b"not json").unwrap();
        let (_, _, pending) = pending_valid();
        assert!(save(folder.path(), &pending).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"not json");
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
        assert!(
            wrong_role
                .validate(&settings, &files)
                .unwrap_err()
                .contains("exact required")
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
}
