//! What reviewers answer, and what the desk makes of it.
//!
//! Reviewers never state a result. They list problems and questions, and
//! [`decide`] turns those into one of four results.

use serde::{Deserialize, Serialize};

use crate::roles::{AdvisorRules, Book};
use crate::room::{ChangedFile, Risk};

/// A problem that the change brings in. [`Finding::blocks`] says whether it
/// stops the merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    /// The changed file, relative to the repository.
    pub file: String,
    /// The line at the reviewed commit.
    pub line: u32,
    /// What is wrong.
    pub problem: String,
    /// How it fails: the input or state, the wrong result and who is harmed.
    pub failure: String,
    /// The harm.
    pub harm: Harm,
    /// Whether it happens to someone who does ordinary things.
    pub normal_use: bool,
}

impl Finding {
    /// The rule for stopping a merge: a leak or lost data always, also when it
    /// is rare. Anything else only when it happens in normal use.
    #[must_use]
    pub fn blocks(&self) -> bool {
        self.harm.is_grave() || (self.normal_use && self.harm != Harm::None)
    }

    fn needs_confirming(&self) -> bool {
        self.blocks() && !self.harm.is_grave()
    }
}

/// Something worth saying that blocks nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggestion {
    /// The changed file, relative to the repository.
    pub file: String,
    /// The line at the reviewed commit.
    pub line: u32,
    /// The suggestion.
    pub text: String,
    /// The worst that follows when nobody acts on it.
    pub harm: Harm,
    /// The author says that it is solved or cannot happen, and that is wrong.
    pub claimed_solved: bool,
}

/// The harm of a problem, or of a bad answer to a question, worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Harm {
    /// Someone sees or does what they must not.
    Leak,
    /// Stored data becomes wrong or is lost.
    Data,
    /// A user meets an error or a wrong result.
    UserError,
    /// Another service stops working.
    BrokenService,
    /// Nothing serious.
    None,
}

impl Harm {
    /// Security, patient data and data loss.
    #[must_use]
    pub fn is_grave(self) -> bool {
        matches!(self, Self::Leak | Self::Data)
    }
}

/// Something the checker could not settle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// The changed file, relative to the repository.
    pub file: String,
    /// The line at the reviewed commit.
    pub line: u32,
    /// The question.
    pub question: String,
    /// The harm if the answer is bad.
    pub harm: Harm,
    /// Who can settle it.
    pub ask: String,
}

/// A specialist's verdict on one question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// It is a real problem.
    Problem,
    /// It is not, and the proof shows why.
    NoProblem,
    /// The files do not settle it.
    CannotTell,
}

/// A specialist's answer to one question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// The question's number, counted from 1.
    pub question: usize,
    /// The verdict.
    pub verdict: Verdict,
    /// The file and lines that show it.
    pub proof: String,
}

/// One reviewer's whole answer. [`Report::read`] requires every list that
/// belongs to the role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// Problems that the change brings in.
    pub blocking: Vec<Finding>,
    /// Everything else worth saying.
    pub suggestions: Vec<Suggestion>,
    /// What the files do not settle.
    pub questions: Vec<Question>,
    /// Only from a specialist.
    #[serde(default)]
    pub answers: Vec<Answer>,
    /// Changed files the reviewer did not read.
    #[serde(default)]
    pub unread: Vec<String>,
}

impl Report {
    /// The harm decides where an entry belongs, not the list the reviewer put it
    /// in. A suggestion about a leak or lost data is a question, and so is real
    /// harm that the author wrongly calls solved. A question without harm is a
    /// suggestion. A wording suggestion about unsaved work in a guide is
    /// editorial. Explicit risks, contradicted claims and leaks still escalate.
    fn sort_by_harm(&mut self, rules: &AdvisorRules, prose: &[ChangedFile]) {
        let (grave, small): (Vec<_>, Vec<_>) = std::mem::take(&mut self.suggestions)
            .into_iter()
            .partition(|s| {
                let editorial = s.harm == Harm::Data
                    && !s.claimed_solved
                    && !s.text.trim().is_empty()
                    && prose.iter().any(|file| file.path == s.file);
                !editorial && (s.harm.is_grave() || (s.claimed_solved && s.harm != Harm::None))
            });
        let (real, harmless): (Vec<_>, Vec<_>) = std::mem::take(&mut self.questions)
            .into_iter()
            .partition(|q| q.harm != Harm::None);
        let grave = grave.into_iter().map(|s| Question {
            ask: rules.owner(s.harm).unwrap_or_default().to_owned(),
            file: s.file,
            line: s.line,
            question: s.text,
            harm: s.harm,
        });
        // Said twice, it is still one question with one answer.
        for question in real.into_iter().chain(grave) {
            if !self.questions.contains(&question) {
                self.questions.push(question);
            }
        }
        self.suggestions = small;
        self.suggestions
            .extend(harmless.into_iter().map(|q| Suggestion {
                file: q.file,
                line: q.line,
                text: q.question,
                harm: q.harm,
                claimed_solved: false,
            }));
    }

    /// Problems of the checker that stop a merge only when somebody confirms
    /// them. A leak or lost data needs no second opinion.
    #[must_use]
    pub fn claims(&self, rules: &AdvisorRules) -> Vec<Question> {
        let mut claims: Vec<Question> = self
            .blocking
            .iter()
            .filter(|f| f.needs_confirming())
            .map(|f| Question {
                file: f.file.clone(),
                line: f.line,
                question: format!("{} {}", f.problem, f.failure),
                harm: f.harm,
                ask: rules.owner(f.harm).unwrap_or_default().to_owned(),
            })
            .collect();
        claims.sort_by_key(|claim| claim.harm);
        claims
    }

    /// Find and check the report in a reviewer's last message.
    ///
    /// `asked` is how many questions a specialist was given, and `None` for the
    /// checker. `unreadable` files may be left unread; the desk knows them. The
    /// report must be the only one in the message and its last part: a file
    /// under review can hold an empty report, and a reviewer may quote it. A
    /// missing or misspelled list is an error and never empty.
    ///
    /// # Errors
    /// Says what is wrong, in words that can be sent back to the reviewer.
    pub fn read(
        text: &str,
        asked: Option<usize>,
        unreadable: &[&str],
        rules: &AdvisorRules,
    ) -> Result<Self, String> {
        Self::read_in_room(text, asked, unreadable, rules, &[])
    }

    pub(crate) fn read_in_room(
        text: &str,
        asked: Option<usize>,
        unreadable: &[&str],
        rules: &AdvisorRules,
        prose: &[ChangedFile],
    ) -> Result<Self, String> {
        type Object = serde_json::Map<String, serde_json::Value>;
        // Counted in the text and not among the objects, so a broken report
        // beside a quoted one, or the same list twice, is refused as well.
        let (object, raw) = (text.matches("\"blocking\"").count() == 1)
            .then(|| {
                text.match_indices('{').find_map(|(at, _)| {
                    let mut objects =
                        serde_json::Deserializer::from_str(&text[at..]).into_iter::<Object>();
                    let object = objects.next()?.ok()?;
                    let rest = text[at + objects.byte_offset()..]
                        .trim_matches(|c: char| c.is_whitespace() || c == '`');
                    (object.contains_key("blocking") && rest.is_empty())
                        .then(|| (object, &text[at..at + objects.byte_offset()]))
                })
            })
            .flatten()
            .ok_or("your last message must end with exactly one JSON object in the requested form, and quote no other")?;
        let mut lists = vec!["blocking", "questions", "suggestions", "unread"];
        if asked.is_some() {
            lists.push("answers");
        }
        lists.sort_unstable();
        let mut given: Vec<&str> = object.keys().map(String::as_str).collect();
        given.sort_unstable();
        if given != lists {
            return Err(format!(
                "the JSON object needs exactly these lists: {}",
                lists.join(", ")
            ));
        }
        // From the text, because the object above already lost what is given twice.
        let mut report: Self = serde_json::from_str(raw)
            .map_err(|e| format!("the JSON object has the wrong form: {e}"))?;
        report.sort_by_harm(rules, prose);
        for question in &report.questions {
            if !rules.knows(&question.ask) {
                return Err(format!(
                    "`{}` is not a listed advisor; ask one of: {}",
                    question.ask,
                    rules.names.join(", ")
                ));
            }
        }
        let mut unread = report.unread.clone();
        unread.retain(|path| !unreadable.contains(&path.as_str()));
        if !unread.is_empty() {
            return Err(format!(
                "you did not read these changed files: {}. Read them and report again",
                unread.join(", ")
            ));
        }
        for finding in &report.blocking {
            if [&finding.file, &finding.problem, &finding.failure]
                .iter()
                .any(|text| text.trim().is_empty())
            {
                return Err(
                    "every blocking problem needs a file, the problem and how it fails".to_owned(),
                );
            }
        }
        if report
            .questions
            .iter()
            .any(|q| q.file.trim().is_empty() || q.question.trim().is_empty())
        {
            return Err("every question needs a file and the question itself".to_owned());
        }
        if report.answers.len() != asked.unwrap_or(0) {
            return Err("give exactly one answer for each numbered question".to_owned());
        }
        for number in 1..=asked.unwrap_or(0) {
            let mut answers = report.answers.iter().filter(|a| a.question == number);
            match (answers.next(), answers.next()) {
                (Some(answer), None) if !answer.proof.trim().is_empty() => {}
                _ => {
                    return Err(format!(
                        "question {number} needs exactly one answer with proof"
                    ));
                }
            }
        }
        Ok(report)
    }
}

/// Which specialists are called, and which are left out by the limit.
///
/// The fixed rules come first. The checker's questions about a leak or lost data
/// come after them, worst harm first, and can only add.
#[must_use]
pub fn specialists(
    risks: &[Risk],
    questions: &[Question],
    limit: usize,
    order: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut fixed: Vec<String> = Vec::new();
    for who in order {
        if risks.iter().any(|risk| risk.advisor == *who) && !fixed.contains(who) {
            fixed.push(who.clone());
        }
    }
    let mut asked: Vec<&Question> = questions.iter().filter(|q| q.harm.is_grave()).collect();
    asked.sort_by_key(|question| question.harm);
    let mut called: Vec<String> = fixed;
    for question in asked {
        if !called.contains(&question.ask) {
            called.push(question.ask.clone());
        }
    }
    let left_out = called.split_off(limit.min(called.len()));
    (called, left_out)
}

/// The questions one advisor gets, in the order they are numbered.
#[must_use]
pub fn questions_for(who: &str, questions: &[Question]) -> Vec<Question> {
    questions
        .iter()
        .filter(|q| q.ask == who && q.harm.is_grave())
        .cloned()
        .collect()
}

/// What one called advisor came back with.
#[derive(Debug, Clone, Serialize)]
pub struct Consultation {
    /// Who was called.
    pub specialist: String,
    /// What it was asked.
    pub questions: Vec<Question>,
    /// Its report, or why there is none.
    pub report: Result<Report, String>,
}

/// The start of every mark that needs a person, so a pending mark can tell
/// this result from a review that is still running.
pub const PERSON: &str = "A person must look";

/// The mark on the reviewed commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    /// Nobody found a blocking problem.
    Passed,
    /// At least one blocking problem.
    ChangesNeeded,
    /// A person must look, with the reason in plain words.
    NeedsPerson(String),
    /// The review is incomplete, with the reason.
    NotReviewed(String),
}

/// The desk's result for one commit.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    /// The mark.
    pub mark: Mark,
    /// Every blocking problem, with the seat that found it.
    pub blocking: Vec<(String, Finding)>,
    /// Everything else, with the seat that said it.
    pub suggestions: Vec<(String, Suggestion)>,
    /// Questions with real harm that nobody settled. They block nothing, but
    /// such a pull request is never merged automatically.
    pub open_questions: Vec<Question>,
    /// Advisors the limit left out. The same holds for them.
    pub left_out: Vec<String>,
}

/// The checker's seat name.
pub const CHECKER: &str = "REV A";

/// Turn the reports into one result.
///
/// Nobody overrules a leak, lost data or what a specialist found. Any other problem
/// of the checker is one of its [`Report::claims`] and needs a specialist's yes.
/// A specialist settles only what the checker asked or claimed, and only with
/// proof. A proven problem always comes first. A missing specialist is not
/// reviewed; an unreadable file, a specialist the limit left out and an open
/// question about a leak or lost data need a person. A change with `unreadable`
/// files is never called reviewed.
#[must_use]
pub fn decide(
    checker: &Report,
    consultations: &[Consultation],
    left_out: Vec<String>,
    unreadable: &[&str],
    rules: &AdvisorRules,
    book: &Book,
) -> Outcome {
    let mut blocking: Vec<(String, Finding)> = Vec::new();
    let mut suggestions: Vec<(String, Suggestion)> = Vec::new();
    let mut open_questions: Vec<Question> = Vec::new();
    let mut missing = Vec::new();
    let mut add = |seat: &str, report: &Report| {
        let (stops, small): (Vec<_>, Vec<_>) = report.blocking.iter().partition(|f| f.blocks());
        blocking.extend(stops.into_iter().map(|f| (seat.to_owned(), f.clone())));
        suggestions.extend(small.into_iter().map(|f| {
            let suggestion = Suggestion {
                file: f.file.clone(),
                line: f.line,
                text: format!("{} {}", f.problem, f.failure),
                harm: f.harm,
                claimed_solved: false,
            };
            (seat.to_owned(), suggestion)
        }));
        suggestions.extend(
            report
                .suggestions
                .iter()
                .map(|s| (seat.to_owned(), s.clone())),
        );
    };
    let mut certain = checker.clone();
    certain.blocking.retain(|f| !f.needs_confirming());
    add(CHECKER, &certain);
    for consultation in consultations {
        let seat = book.seat(&consultation.specialist);
        match &consultation.report {
            Ok(report) => add(seat, report),
            Err(_) => missing.push(seat.to_owned()),
        }
    }
    // A specialist settles only what it was asked, never its own question.
    let own = consultations
        .iter()
        .flat_map(|c| c.report.iter().flat_map(|report| &report.questions));
    open_questions.extend(own.cloned());
    for question in checker.questions.iter().chain(&checker.claims(rules)) {
        let answer = consultations.iter().find_map(|consultation| {
            let number = consultation.questions.iter().position(|q| q == question)? + 1;
            let report = consultation.report.as_ref().ok()?;
            let answer = report.answers.iter().find(|a| a.question == number)?;
            Some((book.seat(&consultation.specialist), answer))
        });
        match answer {
            Some((_, answer)) if answer.verdict == Verdict::NoProblem => {}
            Some((seat, answer)) if answer.verdict == Verdict::Problem => {
                blocking.push((
                    seat.to_owned(),
                    Finding {
                        file: question.file.clone(),
                        line: question.line,
                        problem: question.question.clone(),
                        failure: answer.proof.clone(),
                        harm: question.harm,
                        // Anything else is confirmed only for normal use.
                        normal_use: !question.harm.is_grave(),
                    },
                ));
            }
            _ => open_questions.push(question.clone()),
        }
    }
    let mut gaps = Vec::new();
    if !missing.is_empty() {
        gaps.push(format!("specialist missing: {}", missing.join(", ")));
    }
    if !unreadable.is_empty() {
        gaps.push(format!("nobody can read: {}", unreadable.join(", ")));
    }
    let mut person = Vec::new();
    if missing.is_empty() && !unreadable.is_empty() {
        person.push(format!("nobody can read: {}", unreadable.join(", ")));
    }
    if !left_out.is_empty() {
        let seats: Vec<_> = left_out.iter().map(|who| book.seat(who)).collect();
        person.push(format!("not asked: {}", seats.join(", ")));
    }
    let mut worried: Vec<&str> = Vec::new();
    for question in open_questions.iter().filter(|q| q.harm.is_grave()) {
        if !worried.contains(&question.file.as_str()) {
            worried.push(&question.file);
        }
    }
    if !worried.is_empty() {
        person.push(format!(
            "open question about a leak or lost data: {}",
            worried.join(", ")
        ));
    }
    let mark = if !blocking.is_empty() {
        Mark::ChangesNeeded
    } else if !missing.is_empty() {
        Mark::NotReviewed(gaps.join("; "))
    } else if !person.is_empty() {
        Mark::NeedsPerson(person.join("; "))
    } else {
        Mark::Passed
    };
    Outcome {
        mark,
        blocking,
        suggestions,
        open_questions,
        left_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::Book;
    use crate::roles::{test_book, test_rules};

    fn rules() -> AdvisorRules {
        test_rules()
    }
    fn book() -> Book {
        test_book()
    }
    fn order() -> Vec<String> {
        ["security", "database", "contracts"]
            .map(str::to_owned)
            .to_vec()
    }

    fn question(file: &str, harm: Harm, ask: String) -> Question {
        Question {
            file: file.to_owned(),
            line: 1,
            question: "Is this checked?".to_owned(),
            harm,
            ask,
        }
    }

    fn finding(file: &str) -> Finding {
        let text = "x".to_owned();
        Finding {
            file: file.to_owned(),
            line: 1,
            problem: text.clone(),
            failure: text,
            harm: Harm::UserError,
            normal_use: true,
        }
    }

    /// Lost data, and rare.
    fn grave(file: &str) -> Finding {
        Finding {
            harm: Harm::Data,
            normal_use: false,
            ..finding(file)
        }
    }

    fn decide(checker: &Report, consultations: &[Consultation]) -> Outcome {
        super::decide(checker, consultations, vec![], &[], &rules(), &book())
    }

    fn report(blocking: Vec<Finding>, questions: Vec<Question>, answers: Vec<Answer>) -> Report {
        Report {
            blocking,
            suggestions: vec![],
            questions,
            answers,
            unread: vec![],
        }
    }

    fn answered(q: &Question, verdict: Verdict) -> Consultation {
        let answer = Answer {
            question: 1,
            verdict,
            proof: "a.rs:1".to_owned(),
        };
        Consultation {
            specialist: q.ask.clone(),
            questions: vec![q.clone()],
            report: Ok(report(vec![], vec![], vec![answer])),
        }
    }

    const EMPTY: &str = r#"{"blocking": [], "questions": [], "suggestions": [], "unread": []}"#;

    #[test]
    fn only_one_complete_report_at_the_end_is_read() {
        let read = |text: &str| Report::read(text, None, &[], &rules());
        assert!(
            read(&format!(
                "I saw {{\"a\": 1}} and {{x}}.\n```json\n{EMPTY}\n```"
            ))
            .is_ok()
        );
        // The change holds an empty report and the reviewer quotes it.
        assert!(read(&format!("x.ts contains {EMPTY}.\n{EMPTY}")).is_err());
        assert!(
            read(&format!(
                "x.ts contains {EMPTY}. My report: {{\"blocking\": [oops"
            ))
            .is_err()
        );
        // The only report is a quoted one, and the reviewer goes on.
        assert!(read(&format!("{EMPTY}\nThat file is wrong.")).is_err());
        // The real report is broken, or names a list twice, and an empty one follows.
        assert!(read(&format!("{{\"blocking\": [1],}} {EMPTY}")).is_err());
        assert!(read(&EMPTY.replace("\"unread\"", "\"blocking\": [], \"unread\"")).is_err());
        assert!(read("all good").is_err());
        for (list, other) in [
            ("\"questions\"", "\"question\""),
            ("\"unread\"", "\"unread_files\""),
            ("\"questions\": [],", ""),
            ("\"questions\"", "\"answers\""),
            // Given twice, the last one would win and the first would be lost.
            ("\"unread\"", "\"questions\": [], \"unread\""),
        ] {
            assert!(read(&EMPTY.replace(list, other)).is_err(), "{other}");
        }
    }

    #[test]
    fn an_incomplete_report_is_sent_back() {
        let unread = EMPTY.replace("\"unread\": []", "\"unread\": [\"a.rs\"]");
        let read = |known: &[&str]| Report::read(&unread, None, known, &rules());
        assert!(read(&["b.png"]).unwrap_err().contains("a.rs"));
        assert!(read(&["a.rs"]).is_ok());
        let empty = EMPTY.replace(
            "\"blocking\": []",
            r#""blocking": [{"file":"a","line":1,"problem":"p","failure":" ","harm":"data","normal_use":true}]"#,
        );
        assert!(
            Report::read(&empty, None, &[], &rules())
                .unwrap_err()
                .contains("how it fails")
        );
        let one = r#"{"blocking": [], "questions": [], "suggestions": [], "unread": [], "answers": [{"question":1,"verdict":"no_problem","proof":"a:1"}]}"#;
        assert!(Report::read(one, Some(1), &[], &rules()).is_ok());
        // One too few, and one the desk did not ask for.
        assert!(Report::read(one, Some(2), &[], &rules()).is_err());
        assert!(Report::read(one, Some(0), &[], &rules()).is_err());
        assert!(Report::read(&one.replace("a:1", ""), Some(1), &[], &rules()).is_err());
        let unsure = one.replace("\"proof\"", "\"sure\":false,\"proof\"");
        assert!(Report::read(&unsure, Some(1), &[], &rules()).is_err());
        assert!(
            Report::read(&one.replace(":1,", ":2,"), Some(1), &[], &rules())
                .unwrap_err()
                .contains("question 1")
        );
    }

    #[test]
    fn rules_come_first_and_questions_only_add_up_to_the_limit() {
        let risk = Risk {
            advisor: "contracts".to_owned(),
            reason: String::new(),
            file: String::new(),
        };
        let asks = [
            question("a", Harm::None, "security".to_owned()),
            question("b", Harm::Data, "database".to_owned()),
            question("c", Harm::Leak, "security".to_owned()),
            question("d", Harm::UserError, "contracts".to_owned()),
        ];
        assert_eq!(specialists(&[], &[], 2, &order()), (vec![], vec![]));
        assert_eq!(specialists(&[], &asks[..1], 2, &order()), (vec![], vec![]));
        // Smaller harm calls nobody, and a specialist called by a rule is not asked.
        assert_eq!(specialists(&[], &asks[3..], 2, &order()), (vec![], vec![]));
        assert_eq!(questions_for("contracts", &asks), vec![]);
        assert_eq!(questions_for("security", &asks).len(), 1);
        assert_eq!(
            specialists(&[risk], &asks, 2, &order()),
            (
                vec!["contracts".to_owned(), "security".to_owned()],
                vec!["database".to_owned()]
            )
        );
    }

    #[test]
    fn a_sloppy_problem_is_sent_back() {
        let good =
            r#"{"file":"a","line":1,"problem":"p","failure":"f","harm":"leak","normal_use":false}"#;
        let read = |entry: &str| {
            Report::read(
                &EMPTY.replace("\"blocking\": []", &format!("\"blocking\": [{entry}]")),
                None,
                &[],
                &rules(),
            )
        };
        assert!(read(good).unwrap().blocking[0].blocks());
        for (part, other) in [
            (",\"normal_use\":false", ""),
            ("false", "\"no\""),
            ("\"leak\"", "\"personal_data\""),
            ("\"harm\":\"leak\",", ""),
            ("\"line\"", "\"severity\":\"high\",\"line\""),
            ("\"harm\":\"leak\"", "\"harm\":\"leak\",\"harm\":\"none\""),
        ] {
            assert!(read(&good.replace(part, other)).is_err(), "{part} {other}");
        }
        let asks = |entry: &str| {
            let text = EMPTY.replace("\"questions\": []", &format!("\"questions\": [{entry}]"));
            Report::read(&text, None, &[], &rules())
        };
        let good = r#"{"file":"a","line":1,"question":"q","harm":"leak","ask":"security"}"#;
        assert!(asks(good).is_ok());
        for (part, other) in [
            ("\"q\"", "\" \""),
            ("\"a\"", "\"\""),
            ("\"line\"", "\"why\":\"w\",\"line\""),
            ("\"ask\":\"security\"", "\"ask\":\"unknown\""),
        ] {
            assert!(asks(&good.replace(part, other)).is_err(), "{part} {other}");
        }
        let error = asks(&good.replace("\"security\"", "\"unknown\"")).unwrap_err();
        assert!(
            error.contains("not a listed advisor") && error.contains("security"),
            "{error}"
        );
    }

    #[test]
    fn who_owns_a_harm_comes_from_the_role_rules() {
        let mut custom = rules();
        custom.names.push("billing".to_owned());
        custom
            .harm_owner
            .insert(Harm::BrokenService, "billing".to_owned());
        let remark =
            r#"{"file":"a","line":7,"text":"t","harm":"broken_service","claimed_solved":true}"#;
        let text = EMPTY.replace(
            "\"suggestions\": []",
            &format!("\"suggestions\": [{remark}]"),
        );
        let report = Report::read(&text, None, &[], &custom).unwrap();
        assert_eq!(report.questions.len(), 1);
        assert_eq!(report.questions[0].ask, "billing");
        let mut checker = report.clone();
        checker.blocking = vec![Finding {
            harm: Harm::BrokenService,
            normal_use: true,
            ..finding("a")
        }];
        assert_eq!(checker.claims(&custom)[0].ask, "billing");
        assert_eq!(
            specialists(&[], &report.questions, 2, &custom.names).0,
            Vec::<String>::new()
        );
        let question = question("a", Harm::Leak, "security".to_owned());
        assert_eq!(
            specialists(&[], &[question], 2, &custom.names).0,
            ["security"]
        );
    }

    #[test]
    fn the_harm_decides_the_list() {
        let read = |list: &str, entry: &str| {
            let text = EMPTY.replace(
                &format!("\"{list}\": []"),
                &format!("\"{list}\": [{entry}]"),
            );
            Report::read(&text, None, &[], &rules())
        };
        let report_of = |entry: &str| read("suggestions", entry).unwrap().questions.len();
        let remark = r#"{"file":"a","line":7,"text":"t","harm":"leak","claimed_solved":false}"#;
        for (harm, ask) in [
            ("leak", "security".to_owned()),
            ("data", "database".to_owned()),
        ] {
            let report = read("suggestions", &remark.replace("leak", harm)).unwrap();
            assert!(report.suggestions.is_empty());
            let q = &report.questions[0];
            assert_eq!(
                (q.file.as_str(), q.line, q.question.as_str()),
                ("a", 7, "t")
            );
            assert_eq!(q.ask, ask);
            // It calls the specialist, and stays open when nobody settles it.
            assert_eq!(
                specialists(&[], &report.questions, 2, &order()).0,
                vec![ask]
            );
            assert_eq!(decide(&report, &[]).open_questions.len(), 1);
        }
        for harm in ["user_error", "broken_service", "none"] {
            let report = read("suggestions", &remark.replace("leak", harm)).unwrap();
            assert_eq!((report.suggestions.len(), report.questions.len()), (1, 0));
            // Real harm that the author wrongly calls solved is a question.
            let claimed = remark.replace("leak", harm).replace("false", "true");
            let open = report_of(&claimed);
            assert_eq!(open, usize::from(harm != "none"));
        }
        let harmless = r#"{"file":"a","line":1,"question":"q","harm":"none","ask":"security"}"#;
        let report = read("questions", harmless).unwrap();
        assert_eq!((report.suggestions.len(), report.questions.len()), (1, 0));
        // The same thing in both lists is one question.
        let question = r#"{"file":"a","line":7,"question":"t","harm":"leak","ask":"security"}"#;
        let both = EMPTY
            .replace("\"questions\": []", &format!("\"questions\": [{question}]"))
            .replace(
                "\"suggestions\": []",
                &format!("\"suggestions\": [{remark}]"),
            );
        assert_eq!(
            Report::read(&both, None, &[], &rules())
                .unwrap()
                .questions
                .len(),
            1
        );
        // A remark without a harm, or a grave one without words, is sent back.
        assert!(read("suggestions", &remark.replace(",\"harm\":\"leak\"", "")).is_err());
        assert!(read("suggestions", &remark.replace("\"t\"", "\" \"")).is_err());
    }

    #[test]
    fn small_or_rare_problems_become_suggestions() {
        let blocks = |harm, normal_use| {
            let found = Finding {
                harm,
                normal_use,
                ..finding("a")
            };
            let specialist = Consultation {
                specialist: "contracts".to_owned(),
                questions: vec![],
                report: Ok(report(vec![found], vec![], vec![])),
            };
            let outcome = decide(&report(vec![], vec![], vec![]), &[specialist]);
            assert_eq!(outcome.blocking.len() + outcome.suggestions.len(), 1);
            assert!(outcome.suggestions.iter().all(|(_, s)| s.text == "x x"));
            outcome.mark == Mark::ChangesNeeded
        };
        for grave in [Harm::Leak, Harm::Data] {
            assert!(blocks(grave, false) && blocks(grave, true));
        }
        for other in [Harm::UserError, Harm::BrokenService] {
            assert!(blocks(other, true) && !blocks(other, false));
        }
        assert!(!blocks(Harm::None, true) && !blocks(Harm::None, false));
    }

    #[test]
    fn a_question_nobody_is_asked_stays_open() {
        for harm in [Harm::UserError, Harm::BrokenService] {
            let q = question("a", harm, "contracts".to_owned());
            let outcome = decide(&report(vec![], vec![q], vec![]), &[]);
            assert_eq!(
                (outcome.mark, outcome.open_questions.len()),
                (Mark::Passed, 1)
            );
        }
        // Neither is a specialist's own question.
        let q = question("a", Harm::Leak, "security".to_owned());
        let doubt = Consultation {
            specialist: q.ask.clone(),
            questions: vec![],
            report: Ok(report(vec![], vec![q], vec![])),
        };
        let outcome = decide(&report(vec![], vec![], vec![]), &[doubt]);
        assert_eq!(outcome.open_questions.len(), 1);
    }

    #[test]
    fn nobody_overrules_a_grave_problem() {
        let q = question("a", Harm::Leak, "security".to_owned());
        let checker = report(vec![grave("b")], vec![q.clone()], vec![]);
        let outcome = decide(&checker, &[answered(&q, Verdict::NoProblem)]);
        assert_eq!(outcome.mark, Mark::ChangesNeeded);
        assert!(outcome.open_questions.is_empty());
    }

    #[test]
    fn a_question_is_settled_only_by_its_answer() {
        let q = question("a", Harm::Leak, "security".to_owned());
        let checker = report(vec![], vec![q.clone()], vec![]);
        let settled = decide(&checker, &[answered(&q, Verdict::NoProblem)]);
        assert_eq!(
            (settled.mark, settled.open_questions.len()),
            (Mark::Passed, 0)
        );
        let unsure = decide(&checker, &[answered(&q, Verdict::CannotTell)]);
        assert_eq!(unsure.open_questions.len(), 1);
        assert!(matches!(unsure.mark, Mark::NeedsPerson(_)));
        let left_out = decide(&checker, &[]);
        assert_eq!(left_out.open_questions.len(), 1);
        assert!(matches!(left_out.mark, Mark::NeedsPerson(_)));
        // A specialist cannot settle what it brings up itself, in any words.
        let mut own = answered(&q, Verdict::NoProblem);
        own.report.as_mut().unwrap().questions = vec![q.clone()];
        assert_eq!(decide(&checker, &[own]).open_questions.len(), 1);
        let confirmed = decide(&checker, &[answered(&q, Verdict::Problem)]);
        assert_eq!(confirmed.mark, Mark::ChangesNeeded);
        assert_eq!(confirmed.blocking[0].0, "REV SEC");
        // Another problem close by does not swallow the confirmed one.
        let mut both = answered(&q, Verdict::Problem);
        both.report.as_mut().unwrap().blocking = vec![finding("a")];
        assert_eq!(decide(&checker, &[both]).blocking.len(), 2);
    }

    #[test]
    fn a_missing_specialist_never_passes() {
        let lost = Consultation {
            specialist: "database".to_owned(),
            questions: vec![],
            report: Err("no answer".to_owned()),
        };
        // A proven problem always wins over the gap.
        let outcome = decide(
            &report(vec![grave("a")], vec![], vec![]),
            std::slice::from_ref(&lost),
        );
        assert_eq!(outcome.mark, Mark::ChangesNeeded);
        assert_eq!(outcome.blocking.len(), 1);
        let empty = decide(&report(vec![], vec![], vec![]), std::slice::from_ref(&lost));
        assert_eq!(
            empty.mark,
            Mark::NotReviewed("specialist missing: REV DB".to_owned())
        );
    }

    #[test]
    fn a_file_nobody_can_read_never_passes() {
        let outcome = super::decide(
            &report(vec![], vec![], vec![]),
            &[],
            vec![],
            &["a.bin"],
            &rules(),
            &book(),
        );
        assert_eq!(
            outcome.mark,
            Mark::NeedsPerson("nobody can read: a.bin".to_owned())
        );
    }

    #[test]
    fn one_result_covers_every_row_in_order_and_several_at_once() {
        let lost = |who| Consultation {
            specialist: who,
            questions: vec![],
            report: Err("no answer".to_owned()),
        };
        let leak = question("leak.rs", Harm::Leak, "security".to_owned());
        let data = question("data.rs", Harm::Data, "database".to_owned());
        let ordinary = question("small.rs", Harm::UserError, "contracts".to_owned());
        let marked = |blocking, questions, left_out, unreadable| {
            super::decide(
                &report(blocking, questions, vec![]),
                &[lost("database".to_owned())],
                left_out,
                unreadable,
                &rules(),
                &book(),
            )
            .mark
        };
        // A proven problem gives ChangesNeeded, also with every gap at once.
        assert_eq!(
            marked(vec![grave("p.rs")], vec![], vec![], &[]),
            Mark::ChangesNeeded
        );
        assert_eq!(
            marked(
                vec![grave("p.rs"), finding("q.rs")],
                vec![leak.clone(), data.clone()],
                vec!["security".to_owned()],
                &["a.bin", "b.bin"],
            ),
            Mark::ChangesNeeded
        );
        // Then a missing specialist gives NotReviewed, with the old reason.
        assert_eq!(
            marked(vec![], vec![], vec![], &[]),
            Mark::NotReviewed("specialist missing: REV DB".to_owned())
        );
        assert_eq!(
            marked(vec![], vec![], vec![], &["a.bin"]),
            Mark::NotReviewed("specialist missing: REV DB; nobody can read: a.bin".to_owned())
        );
        // Then what was not checked needs a person, with files by name.
        let no_missing = |blocking, questions, left_out, unreadable| {
            super::decide(
                &report(blocking, questions, vec![]),
                &[],
                left_out,
                unreadable,
                &rules(),
                &book(),
            )
            .mark
        };
        assert_eq!(
            no_missing(vec![], vec![], vec![], &["a.bin", "b.bin"]),
            Mark::NeedsPerson("nobody can read: a.bin, b.bin".to_owned())
        );
        assert_eq!(
            no_missing(vec![], vec![], vec!["contracts".to_owned()], &[]),
            Mark::NeedsPerson("not asked: REV API".to_owned())
        );
        assert_eq!(
            no_missing(vec![], vec![leak.clone(), leak.clone()], vec![], &[]),
            Mark::NeedsPerson("open question about a leak or lost data: leak.rs".to_owned())
        );
        assert_eq!(
            no_missing(
                vec![],
                vec![leak, data, ordinary],
                vec!["contracts".to_owned()],
                &["dir/a.bin"],
            ),
            Mark::NeedsPerson(
                "nobody can read: dir/a.bin; not asked: REV API; open question about a leak or lost data: leak.rs, data.rs"
                    .to_owned()
            )
        );
        // Ordinary questions do not keep a complete review from passing.
        assert_eq!(
            no_missing(
                vec![],
                vec![question("q.rs", Harm::UserError, "contracts".to_owned())],
                vec![],
                &[]
            ),
            Mark::Passed
        );
        assert_eq!(no_missing(vec![], vec![], vec![], &[]), Mark::Passed);
    }

    #[test]
    fn a_problem_only_the_checker_saw_needs_a_yes_unless_it_is_grave() {
        let checker = report(vec![finding("a")], vec![], vec![]);
        let claim = checker.claims(&rules()).remove(0);
        assert_eq!(
            (claim.question.as_str(), claim.harm),
            ("x x", Harm::UserError)
        );

        let marks = [
            (Verdict::Problem, (Mark::ChangesNeeded, 1, 0)),
            (Verdict::NoProblem, (Mark::Passed, 0, 0)),
            (Verdict::CannotTell, (Mark::Passed, 0, 1)),
        ];
        for (verdict, expected) in marks {
            let o = decide(&checker, &[answered(&claim, verdict)]);
            assert_eq!((o.mark, o.blocking.len(), o.open_questions.len()), expected);
        }
        // Nobody answered: it stays visible and blocks nothing.
        let alone = decide(&checker, &[]);
        assert_eq!((alone.mark, alone.open_questions.len()), (Mark::Passed, 1));
        assert!(
            report(vec![grave("a")], vec![], vec![])
                .claims(&rules())
                .is_empty()
        );
    }
}
