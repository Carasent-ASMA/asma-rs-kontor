//! What the desk reads from GitHub and what it posts there.
//!
//! GitHub holds the desk's memory: the mark on a commit says what was decided,
//! and the desk's own post says why. Nothing else is needed after a restart.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use jiff::{Timestamp, ToSpan};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::report::{Mark, Outcome};
use crate::room::PullRequest;

/// The name of the desk's mark, and how it knows its own posts.
const NAME: &str = "kontor-pr-desk";
/// A pull request without a new commit for this long is left alone.
const QUIET_DAYS: i64 = 14;
/// Ends the text of a mark that is tried again by itself.
pub const AGAIN: &str = "Tried again in an hour.";
/// The most earlier discussion a reviewer is given.
const MOST_TALK: usize = 40_000;

const FIELDS: &str = r#"number title body state isDraft baseRefOid headRefOid author{__typename}
 commits(last:1){nodes{commit{committedDate status{context(name:"kontor-pr-desk"){state description createdAt}}}}}
 comments(last:$talk){nodes{body createdAt authorAssociation viewerDidAuthor author{login}}}
 reviews(last:$talk){nodes{body createdAt authorAssociation viewerDidAuthor author{login}}}"#;

/// One comment or review with text.
#[derive(Debug, Clone)]
pub struct Post {
    /// Who wrote it.
    pub by: String,
    /// When.
    pub at: Timestamp,
    /// The text.
    pub body: String,
    /// Whether the writer belongs to the project.
    pub member: bool,
    /// Whether it was written with the desk's own login. A person may share it.
    pub own: bool,
}

impl Post {
    fn by_desk(&self) -> bool {
        self.own && self.body.contains(&format!("<!-- {NAME} "))
    }

    /// A command stands alone on a line. Text in a quote, in code or in the
    /// desk's own posts is never one.
    fn orders_review(&self) -> bool {
        let mut code = false;
        self.member
            && !self.by_desk()
            && self.body.lines().any(|line| {
                code ^= line.trim_start().starts_with("```");
                !code && line.trim_end() == "/desk review"
            })
    }
}

/// The desk's mark on a commit.
#[derive(Debug, Clone)]
pub struct Marked {
    /// `PENDING`, `SUCCESS`, `FAILURE` or `ERROR`.
    pub state: String,
    /// The visible text.
    pub text: String,
    /// When it was set.
    pub at: Timestamp,
}

/// A pull request as GitHub shows it now.
#[derive(Debug, Clone)]
pub struct Open {
    /// What a review needs.
    pub pr: PullRequest,
    /// Whether it can still be merged.
    pub open: bool,
    /// Whether a person asks for a review.
    pub ready: bool,
    /// When the newest commit was made.
    pub committed: Timestamp,
    /// The desk's mark on the newest commit.
    pub mark: Option<Marked>,
    /// Comments and reviews, oldest first.
    pub posts: Vec<Post>,
}

impl Open {
    fn read(repository: &str, node: &Value) -> Option<Self> {
        let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
        let time = |value: &Value| value.as_str()?.parse::<Timestamp>().ok();
        let commit = node.pointer("/commits/nodes/0/commit")?;
        let mark = commit
            .pointer("/status/context")
            .filter(|mark| !mark.is_null());
        let mut posts = Vec::new();
        for list in ["/comments/nodes", "/reviews/nodes"] {
            for post in node.pointer(list)?.as_array()? {
                posts.push(Post {
                    by: text(&post["author"]["login"]),
                    at: time(&post["createdAt"])?,
                    body: text(&post["body"]),
                    member: matches!(
                        post["authorAssociation"].as_str(),
                        Some("OWNER" | "MEMBER" | "COLLABORATOR")
                    ),
                    own: post["viewerDidAuthor"] == true,
                });
            }
        }
        posts.retain(|post| !post.body.trim().is_empty());
        posts.sort_by_key(|post| post.at);
        Some(Self {
            pr: PullRequest {
                repository: repository.to_owned(),
                number: node["number"].as_u64()?,
                title: text(&node["title"]),
                body: text(&node["body"]),
                base: text(&node["baseRefOid"]),
                head: text(&node["headRefOid"]),
            },
            open: node["state"] == "OPEN",
            ready: node["isDraft"] == false && node["author"]["__typename"] != "Bot",
            committed: time(&commit["committedDate"])?,
            mark: match mark {
                Some(mark) => Some(Marked {
                    state: text(&mark["state"]),
                    text: text(&mark["description"]),
                    at: time(&mark["createdAt"])?,
                }),
                None => None,
            },
            posts,
        })
    }

    /// `repository#number`, the name people use.
    #[must_use]
    pub fn reference(&self) -> String {
        let short = self.pr.repository.rsplit('/').next().unwrap_or_default();
        format!("{short}#{}", self.pr.number)
    }

    /// Whether the newest commit waits for a review.
    #[must_use]
    pub fn waits(&self, now: Timestamp) -> bool {
        let since = self.mark.as_ref().map(|mark| mark.at);
        let ordered = self
            .posts
            .iter()
            .any(|post| post.orders_review() && since.is_none_or(|since| post.at > since));
        self.ready
            && (ordered
                || match &self.mark {
                    None => self.committed > now - (QUIET_DAYS * 24).hours(),
                    // Left by a desk that was stopped in the middle.
                    Some(mark) if mark.state == "PENDING" => true,
                    Some(mark) => mark.text.ends_with(AGAIN) && now > mark.at + 1.hour(),
                })
    }

    /// The result the desk already posted for this commit, when nobody asked for
    /// another review since. Then only its mark is missing.
    #[must_use]
    pub fn posted(&self) -> Option<Mark> {
        let last = self.posts.iter().rposition(Post::by_desk)?;
        if self.posts[last..].iter().any(Post::orders_review) {
            return None;
        }
        let start = format!("<!-- {NAME} {} ", self.pr.head);
        let (_, rest) = self.posts[last].body.split_once(&start)?;
        Some(match rest.split_whitespace().next()? {
            "passed" => Mark::Passed,
            "changes" => Mark::ChangesNeeded,
            _ => Mark::NotReviewed("see the review".to_owned()),
        })
    }

    /// The desk's last post and everything people wrote after it.
    #[must_use]
    pub fn earlier(&self) -> Option<String> {
        let first = self.posts.iter().rposition(Post::by_desk)?;
        let talk: Vec<String> = self.posts[first..]
            .iter()
            .map(|post| {
                let who = if post.by_desk() {
                    "this desk"
                } else {
                    &post.by
                };
                format!("### Written by {who} at {}\n\n{}", post.at, post.body)
            })
            .collect();
        Some(talk.join("\n\n").chars().take(MOST_TALK).collect())
    }
}

/// The desk's own login on this computer, through the `gh` command.
#[derive(Debug, Clone)]
pub struct Forge {
    /// Where the `gh` command is.
    pub gh: PathBuf,
}

impl Forge {
    async fn api(&self, path: &str, body: &Value) -> Result<Value, String> {
        let work = async {
            let mut child = tokio::process::Command::new(&self.gh)
                .args(["api", path, "--input", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            if let Some(mut input) = child.stdin.take() {
                input.write_all(body.to_string().as_bytes()).await?;
            }
            child.wait_with_output().await
        };
        let answer = tokio::time::timeout(Duration::from_secs(60), work)
            .await
            .map_err(|_| "GitHub did not answer in time".to_owned())?
            .map_err(|e| format!("gh could not run: {e}"))?;
        if !answer.status.success() {
            let detail = String::from_utf8_lossy(&answer.stderr);
            return Err(format!(
                "GitHub refused {path}: {}",
                detail.lines().last().unwrap_or("no reason")
            ));
        }
        serde_json::from_slice(&answer.stdout).map_err(|e| e.to_string())
    }

    async fn query(&self, repository: &str, talk: u8, what: &str) -> Result<Value, String> {
        let (owner, name) = repository
            .split_once('/')
            .ok_or("a repository is written as owner/name")?;
        let query = format!(
            "query($owner:String!,$name:String!,$talk:Int!){{repository(owner:$owner,name:$name){{{what}}}}}"
        );
        let body =
            json!({"query": query, "variables": {"owner": owner, "name": name, "talk": talk}});
        let answer = self.api("graphql", &body).await?;
        Ok(answer["data"]["repository"].clone())
    }

    /// The open pull requests, the most recently changed first, with the newest
    /// comments.
    ///
    /// # Errors
    /// Says why GitHub gave no complete answer.
    pub async fn open(&self, repository: &str) -> Result<Vec<Open>, String> {
        let what = format!(
            "pullRequests(states:OPEN,first:100,orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{{FIELDS}}}}}"
        );
        let answer = self.query(repository, 10, &what).await?;
        answer["pullRequests"]["nodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().map(|n| Open::read(repository, n)).collect())
            .ok_or_else(|| format!("GitHub's list for {repository} is incomplete"))
    }

    /// One pull request as it is now, open or not, with the whole discussion.
    ///
    /// # Errors
    /// Says why GitHub gave no complete answer.
    pub async fn one(&self, repository: &str, number: u64) -> Result<Open, String> {
        let answer = self
            .query(
                repository,
                100,
                &format!("pullRequest(number:{number}){{{FIELDS}}}"),
            )
            .await?;
        Open::read(repository, &answer["pullRequest"])
            .ok_or_else(|| format!("GitHub's answer for {repository} is incomplete"))
    }

    /// Put the desk's mark on the reviewed commit.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub async fn mark(&self, pr: &PullRequest, state: &str, text: &str) -> Result<(), String> {
        let path = format!("repos/{}/statuses/{}", pr.repository, pr.head);
        // GitHub refuses a longer text.
        let text: String = text.chars().take(140).collect();
        let body = json!({"state": state, "context": NAME, "description": text});
        self.api(&path, &body).await.map(drop)
    }

    /// Post the findings as one review that approves and blocks nothing.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub async fn post(&self, pr: &PullRequest, text: &str) -> Result<(), String> {
        let path = format!("repos/{}/pulls/{}/reviews", pr.repository, pr.number);
        let body = json!({"event": "COMMENT", "commit_id": pr.head, "body": text});
        self.api(&path, &body).await.map(drop)
    }
}

/// Text from a model, made harmless: one line that mentions nobody, loads no
/// picture and opens no tag. An invisible space breaks each of them.
fn plain(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('@', "@\u{200b}")
        .replace('<', "<\u{200b}")
        .replace("![", "!\u{200b}[")
}

/// The post for one result. `None` when there is nothing to say.
#[must_use]
pub fn post(outcome: &Outcome, head: &str) -> Option<String> {
    let (word, title) = match &outcome.mark {
        Mark::Passed if outcome.doubts() => ("passed", "Nothing proven, one doubt open".to_owned()),
        Mark::Passed => ("passed", "Passed".to_owned()),
        Mark::ChangesNeeded => ("changes", "Changes needed".to_owned()),
        Mark::NotReviewed(reason) => ("none", format!("Not reviewed ({})", plain(reason))),
    };
    let place = |file: &str, line: u32| format!("`{}:{line}`", file.replace('`', "'"));
    let list = |title: &str, entries: Vec<String>| {
        if entries.is_empty() {
            return String::new();
        }
        let lines: String = entries.iter().map(|e| format!("- {e}\n")).collect();
        format!("\n**{title}**\n\n{lines}")
    };
    let blocking = outcome.blocking.iter().map(|(_, f)| {
        let (problem, failure) = (plain(&f.problem), plain(&f.failure));
        format!("{} {problem}\n  {failure}", place(&f.file, f.line))
    });
    let questions = outcome
        .open_questions
        .iter()
        .map(|q| format!("{} {}", place(&q.file, q.line), plain(&q.question)));
    let suggestions = outcome
        .suggestions
        .iter()
        .map(|(_, s)| format!("{} {}", place(&s.file, s.line), plain(&s.text)));
    let left_out = outcome.left_out.iter().map(|who| who.seat().to_owned());
    let found = [
        list("Fix before merge", blocking.collect()),
        list("Open questions", questions.collect()),
        list("Suggestions", suggestions.collect()),
        list("Specialists not asked, too many needed", left_out.collect()),
    ]
    .concat();
    if found.is_empty() {
        return None;
    }
    // GitHub refuses a longer post.
    let found: String = found.chars().take(60_000).collect();
    Some(format!(
        "### PR desk: {title}\n\nAn automatic review of the whole pull request at {head}. It is advice: you decide about the merge.\n{found}\n\
         Answer here if something is wrong. A new commit is checked by itself. To have this one checked again, write `/desk review` on a line of its own.\n\n\
         <!-- {NAME} {head} {word} -->"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{Finding, Harm, Question};
    use crate::settings::Specialist;

    const NOW: &str = "2026-01-20T12:00:00Z";

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    fn node(mark: Value, comments: Value) -> Open {
        let node = json!({
            "number": 7, "title": "T", "body": "B", "state": "OPEN", "isDraft": false,
            "baseRefOid": "b", "headRefOid": "h", "author": {"__typename": "User"},
            "commits": {"nodes": [{"commit": {"committedDate": "2026-01-19T00:00:00Z", "status": {"context": mark}}}]},
            "comments": {"nodes": comments}, "reviews": {"nodes": []},
        });
        Open::read("owner/name", &node).unwrap()
    }

    fn mark(state: &str, text: &str, at: &str) -> Value {
        json!({"state": state, "description": text, "createdAt": at})
    }

    fn comment(body: &str, who: &str) -> Value {
        json!([{"body": body, "createdAt": "2026-01-20T11:30:00Z", "authorAssociation": who, "viewerDidAuthor": true, "author": {"login": "someone"}}])
    }

    #[test]
    fn a_commit_is_checked_once_and_again_only_when_asked() {
        let none = json!([]);
        let waits = |mark: Value, comments: &Value| node(mark, comments.clone()).waits(now());
        assert!(waits(Value::Null, &none));
        for state in ["SUCCESS", "FAILURE", "ERROR"] {
            let done = mark(state, "Done", "2026-01-20T10:00:00Z");
            assert!(!waits(done.clone(), &none), "{state}");
            assert!(waits(
                done.clone(),
                &comment("Fixed.\n/desk review", "MEMBER")
            ));
            // Not from a stranger, in a quote, in code or in the desk's own post.
            for (text, who) in [
                ("/desk review", "NONE"),
                ("> /desk review", "MEMBER"),
                ("```\n/desk review\n```", "MEMBER"),
                ("please /desk review", "MEMBER"),
                ("/desk review\n<!-- kontor-pr-desk h passed -->", "MEMBER"),
            ] {
                assert!(!waits(done.clone(), &comment(text, who)), "{text}");
            }
        }
        // An order from before the result is used up.
        let later = mark("FAILURE", "Done", "2026-01-20T11:45:00Z");
        assert!(!waits(later, &comment("/desk review", "MEMBER")));
        // A stopped desk left the first, and the second waits for its hour.
        assert!(waits(mark("PENDING", "", NOW), &none));
        assert!(!waits(mark("ERROR", AGAIN, "2026-01-20T11:30:00Z"), &none));
        assert!(waits(mark("ERROR", AGAIN, "2026-01-20T10:30:00Z"), &none));
    }

    #[test]
    fn drafts_bots_and_quiet_pull_requests_are_left_alone() {
        let fresh = node(Value::Null, json!([]));
        assert!(!fresh.waits(now() + (15 * 24).hours()));
        let ordered = node(Value::Null, comment("/desk review", "MEMBER"));
        assert!(ordered.waits(now() + (15 * 24).hours()));
        let mut draft = ordered;
        draft.ready = false;
        assert!(!draft.waits(now()));
    }

    fn outcome(mark: Mark) -> Outcome {
        Outcome {
            mark,
            blocking: vec![],
            suggestions: vec![],
            open_questions: vec![],
            left_out: vec![],
        }
    }

    #[test]
    fn a_post_is_harmless_and_can_be_read_back() {
        assert_eq!(post(&outcome(Mark::Passed), "h"), None);
        let mut result = outcome(Mark::ChangesNeeded);
        result.blocking.push((
            "REV A".to_owned(),
            Finding {
                file: "a.ts".to_owned(),
                line: 3,
                problem: "Tell @everyone <img src=x> ![x](https://example.com)".to_owned(),
                failure: "/desk review".to_owned(),
                harm: Harm::Leak,
                normal_use: true,
            },
        ));
        result.open_questions.push(Question {
            file: "b.ts".to_owned(),
            line: 4,
            question: "Who may read it?".to_owned(),
            harm: Harm::Leak,
            ask: Specialist::Security,
        });
        let text = post(&result, "h").unwrap();
        assert!(!text.contains("@everyone") && !text.contains("<img") && !text.contains("![x]"));
        assert!(text.contains("`a.ts:3`") && text.contains("Who may read it?"));

        // An open question about a leak never stands under the word Passed.
        let mut doubt = result.clone();
        doubt.mark = Mark::Passed;
        doubt.blocking.clear();
        let doubt = post(&doubt, "h").unwrap();
        assert!(doubt.contains("one doubt open") && !doubt.contains("Passed"));

        // The desk stopped between the post and the mark, or GitHub refused the
        // mark. Neither leads to a second post.
        let posts = comment(&text, "MEMBER");
        for state in ["PENDING", "ERROR"] {
            let found = node(mark(state, AGAIN, NOW), posts.clone());
            assert_eq!(found.posted(), Some(Mark::ChangesNeeded));
            assert!(found.earlier().unwrap().contains("this desk"));
        }
        // Not when it was for another commit, or somebody asked again since.
        let other = post(&result, "other").unwrap();
        assert_eq!(node(Value::Null, comment(&other, "MEMBER")).posted(), None);
        let mut asked = posts.as_array().unwrap().clone();
        asked.extend(
            comment("/desk review", "MEMBER")
                .as_array()
                .unwrap()
                .clone(),
        );
        asked[1]["createdAt"] = json!(NOW);
        assert_eq!(node(Value::Null, Value::Array(asked)).posted(), None);
    }
}
