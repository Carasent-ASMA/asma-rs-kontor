//! What the desk reads from GitHub and what it posts there.
//!
//! GitHub holds the desk's memory: the mark on a commit says what was decided,
//! and the desk's own post says why. Nothing else is needed after a restart.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use jiff::{Timestamp, ToSpan};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::report::{Mark, Outcome, PERSON};
use crate::room::{PullRequest, quoted};

/// The name of the desk's mark, and how it knows its own posts.
const NAME: &str = "kontor-pr-desk";
/// The hidden line that starts the desk's note.
pub(crate) const MARK: &str = "<!-- kontor-pr-desk ";
/// The hidden receipt line of a published review post.
const ATTEMPT_MARK: &str = "<!-- kontor-pr-desk-attempt ";

/// The desk's hidden note line of a post, when its last non-empty line is one.
pub(crate) fn desk_line(body: &str) -> Option<&str> {
    let line = body.lines().rev().find(|line| !line.trim().is_empty())?;
    line.starts_with(MARK).then_some(line)
}

/// The commit and decision word of the desk's hidden note.
pub(crate) fn desk_marker(body: &str) -> Option<(&str, &str)> {
    let rest = desk_line(body)?.strip_prefix(MARK)?;
    let mut words = rest[..rest.find("-->")?].split_whitespace();
    let (commit, word) = (words.next()?, words.next()?);
    words.next().is_none().then_some((commit, word))
}
/// A pull request without a new commit for this long is left alone.
const QUIET_DAYS: i64 = 14;
/// Ends the text of a mark that is tried again by itself after an hour.
pub const AGAIN: &str = "Tried again in an hour.";
/// Ends the text of a mark that is tried again in the next round.
pub const SOON: &str = "Tried again in the next round.";

/// When a failed review is tried again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// Not tried again without a new commit or an explicit order.
    Never,
    /// Tried again after an hour.
    Hour,
    /// Tried again in the next round.
    Soon,
}
/// How long to wait before asking GitHub again.
const PAUSES: [u64; 5] = if cfg!(test) {
    [0; 5]
} else {
    [5, 15, 30, 60, 120]
};
/// The most a reviewer is given of the desk's last post, and of the answers.
const MOST_TALK: usize = 30_000;

const FIELDS: &str = r#"number title body state isDraft baseRefOid headRefOid author{__typename}
 commits(last:1){nodes{commit{committedDate status{context(name:"kontor-pr-desk"){state description createdAt targetUrl}}}}}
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
    pub(crate) fn by_desk(&self) -> bool {
        self.own && desk_line(&self.body).is_some()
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
    /// The publication token carried by the status target, when it has one.
    pub token: Option<String>,
}

/// The token marker carried in a status target URL.
const STATUS_TOKEN: &str = "#kontor-pr-desk-attempt-";

// The status links back to the exact attempt. Bind the receipt to the
// same inputs as same_scope so an old status cannot validate an edited PR.
pub(crate) fn publication_scope(pr: &PullRequest) -> kontor_core::id::ContentHash {
    let inputs = json!([
        pr.repository.to_ascii_lowercase(),
        pr.number,
        pr.base,
        pr.head,
        pr.title,
        pr.body
    ]);
    kontor_core::id::ContentHash::of(inputs.to_string().as_bytes())
}

pub(crate) fn publication_token(pr: &PullRequest) -> String {
    format!("{}.{}", uuid::Uuid::now_v7(), publication_scope(pr))
}

pub(crate) fn status_token(target: &str) -> Option<String> {
    target
        .rsplit_once(STATUS_TOKEN)
        .map(|(_, token)| token.to_owned())
        .filter(|token| !token.is_empty())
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
                    token: status_token(&text(&mark["targetUrl"])),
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
                    // A yellow mark waits for no one but an explicit order.
                    Some(mark) if mark.state == "PENDING" && mark.text.starts_with(PERSON) => false,
                    // Left by a desk that was stopped in the middle.
                    Some(mark) if mark.state == "PENDING" => true,
                    // A working pair is still left, so the next round tries again.
                    Some(mark) if mark.text.ends_with(SOON) => true,
                    Some(mark) => mark.text.ends_with(AGAIN) && now > mark.at + 1.hour(),
                })
    }

    /// Whether this commit already has a desk post, even when a later order
    /// asked for another review.
    #[must_use]
    pub fn has_own_post(&self, head: &str) -> bool {
        let start = format!("<!-- {NAME} {head} ");
        self.posts
            .iter()
            .any(|post| post.by_desk() && post.body.contains(&start))
    }

    /// The newest valid explicit review order on this pull request.
    #[must_use]
    pub fn latest_order(&self) -> Option<Timestamp> {
        self.posts
            .iter()
            .filter(|post| post.orders_review())
            .map(|post| post.at)
            .max()
    }

    /// Whether a desk post carrying this publication token is already here.
    #[must_use]
    pub fn has_attempt_post(&self, token: &str) -> bool {
        let note = format!("{ATTEMPT_MARK}{token} -->");
        self.posts
            .iter()
            .any(|post| post.by_desk() && post.body.contains(&note))
    }

    /// The result of the desk's own hold-style post for this commit, when one
    /// exists. A hold report has no publication receipt token; an older hold
    /// already on GitHub still counts after a restart.
    #[must_use]
    pub fn hold_post(&self) -> Option<Mark> {
        self.posts.iter().rev().find_map(|post| {
            if !post.by_desk() || post.body.contains(ATTEMPT_MARK) {
                return None;
            }
            let (commit, word) = desk_marker(&post.body)?;
            if commit != self.pr.head {
                return None;
            }
            match word {
                "look" => Some(Mark::NeedsPerson("see the review".to_owned())),
                "changes" => Some(Mark::ChangesNeeded),
                "none" => Some(Mark::NotReviewed("see the review".to_owned())),
                _ => None,
            }
        })
    }

    /// Whether a hold-style post for the current commit is already here.
    #[must_use]
    pub fn has_hold_post(&self) -> bool {
        self.hold_post().is_some()
    }

    /// The result the desk already posted for this commit, when nobody asked for
    /// another review since. Then only its mark is missing.
    #[must_use]
    pub fn posted(&self) -> Option<Mark> {
        let last = self.posts.iter().rposition(Post::by_desk)?;
        if self.posts[last..].iter().any(Post::orders_review) {
            return None;
        }
        let (commit, word) = desk_marker(&self.posts[last].body)?;
        if commit != self.pr.head {
            return None;
        }
        Some(match word {
            "passed" => Mark::Passed,
            "changes" => Mark::ChangesNeeded,
            "look" => Mark::NeedsPerson("see the review".to_owned()),
            _ => Mark::NotReviewed("see the review".to_owned()),
        })
    }

    /// The desk's last post and everything people wrote after it.
    #[must_use]
    pub fn earlier(&self) -> Option<String> {
        let first = self.posts.iter().rposition(Post::by_desk)?;
        let mut talk = self.posts[first..].iter().map(|post| {
            let who = if post.by_desk() {
                "this desk"
            } else {
                &post.by
            };
            format!(
                "### Written by {who} at {}\n\n{}\n",
                post.at,
                quoted(&post.body)
            )
        });
        // When it is too long, the newest answers count.
        let own: String = talk.next()?.chars().take(MOST_TALK).collect();
        let answers: String = talk.collect();
        let cut = answers.chars().count().saturating_sub(MOST_TALK);
        let mut newest: String = answers.chars().skip(cut).collect();
        if cut > 0 {
            // Half a line would have lost the sign that somebody wrote it.
            newest = newest
                .split_once('\n')
                .map_or("", |(_, whole)| whole)
                .to_owned();
        }
        Some(format!("{own}\n{newest}"))
    }
}

/// The desk's own login on this computer, through the `gh` command.
#[derive(Debug, Clone)]
pub struct Forge {
    /// Where the `gh` command is.
    pub gh: PathBuf,
}

fn split(repository: &str) -> Result<(&str, &str), String> {
    repository
        .split_once('/')
        .ok_or_else(|| "a repository is written as owner/name".to_owned())
}

impl Forge {
    pub(crate) async fn api(&self, path: &str, body: &Value) -> Result<Value, String> {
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
            .map_err(|_| "gh could not run".to_owned())?;
        if !answer.status.success() {
            let detail = String::from_utf8_lossy(&answer.stderr);
            // Classify what GitHub said, but never keep its raw text: it can
            // quote paths, hosts or a login link.
            let busy = detail.contains("rate limit") || detail.contains("(HTTP 429)");
            let no =
                !busy && (detail.contains("(HTTP 4") || detail.contains("Could not resolve to"));
            let code = if busy {
                "rate limit"
            } else if no {
                "refused"
            } else {
                "failed"
            };
            return Err(format!("the GitHub call {path} failed ({code})"));
        }
        serde_json::from_slice(&answer.stdout)
            .map_err(|_| "GitHub's answer was not JSON".to_owned())
    }

    /// Ask until GitHub answers. Only for what may arrive twice. A finished
    /// review must not be lost to one broken connection.
    async fn insist(&self, path: &str, body: &Value) -> Result<Value, String> {
        for pause in PAUSES {
            match self.api(path, body).await {
                Err(reason) if !refused(&reason) => {
                    tokio::time::sleep(Duration::from_secs(pause)).await;
                }
                answer => return answer,
            }
        }
        self.api(path, body).await
    }

    /// One question about a repository.
    fn query(repository: &str, talk: u8, what: &str) -> Result<Value, String> {
        let (owner, name) = split(repository)?;
        let query = format!(
            "query($owner:String!,$name:String!,$talk:Int!){{repository(owner:$owner,name:$name){{{what}}}}}"
        );
        Ok(json!({"query": query, "variables": {"owner": owner, "name": name, "talk": talk}}))
    }

    /// The open pull requests that ask for a review, the most recently changed
    /// first, with the newest comments. One search for all repositories: a
    /// question for each of them uses up what GitHub allows in an hour.
    ///
    /// The desk closes the room of a pull request that is not in this list, so
    /// half a list is an error. GitHub shows at most 1000 results.
    ///
    /// # Errors
    /// Says why GitHub gave no complete answer.
    pub async fn open(&self, repositories: &[String]) -> Result<Vec<Open>, String> {
        let mut find = "is:pr is:open draft:false sort:updated-desc".to_owned();
        let mut names = String::new();
        for (n, repository) in repositories.iter().enumerate() {
            let (owner, name) = split(repository)?;
            let _ = write!(find, " repo:{repository}");
            // The search leaves out a wrong name without a word. This does not.
            let _ = write!(
                names,
                " r{n}:repository(owner:{},name:{}){{nameWithOwner}}",
                json!(owner),
                json!(name)
            );
        }
        let query = format!(
            "query($find:String!,$after:String,$talk:Int!){{search(query:$find,type:ISSUE,first:100,after:$after){{issueCount pageInfo{{endCursor}} nodes{{...on PullRequest{{repository{{nameWithOwner}} {FIELDS}}}}}}}{names}}}"
        );
        let mut all: Vec<Open> = Vec::new();
        let mut after = Value::Null;
        loop {
            let body =
                json!({"query": query, "variables": {"find": find, "after": after, "talk": 10}});
            // Not insisting: the desk looks again in a minute anyway.
            let answer = self.api("graphql", &body).await?;
            let data = &answer["data"];
            for (n, repository) in repositories.iter().enumerate() {
                let now = data[format!("r{n}")]["nameWithOwner"].as_str();
                if now.is_none_or(|now| !now.eq_ignore_ascii_case(repository)) {
                    return Err(format!("GitHub has another name for {repository}"));
                }
            }
            let search = &data["search"];
            let page: Option<Vec<Open>> = search["nodes"].as_array().and_then(|nodes| {
                let read = |node: &Value| {
                    let found = node["repository"]["nameWithOwner"].as_str()?;
                    // Never one that is not in the settings, whatever the search says.
                    let ours = |name: &&String| name.eq_ignore_ascii_case(found);
                    Open::read(repositories.iter().find(ours)?, node)
                };
                nodes.iter().map(read).collect()
            });
            let (Some(page), Some(count)) = (page, search["issueCount"].as_u64()) else {
                return Err("GitHub's list is not the one the desk asked for".to_owned());
            };
            // A change between two pages can show one twice and hide another.
            let before = all.len();
            for open in page {
                let same = |o: &Open| {
                    (&o.pr.repository, o.pr.number) == (&open.pr.repository, open.pr.number)
                };
                if !all.iter().any(same) {
                    all.push(open);
                }
            }
            if all.len() as u64 >= count {
                return Ok(all);
            }
            if all.len() == before {
                return Err("GitHub's list of open pull requests is not complete".to_owned());
            }
            after = search["pageInfo"]["endCursor"].clone();
        }
    }

    /// One pull request as it is now, open or not, with the whole discussion.
    ///
    /// # Errors
    /// Says why GitHub gave no complete answer.
    pub async fn one(&self, repository: &str, number: u64) -> Result<Open, String> {
        let what = format!("pullRequest(number:{number}){{{FIELDS}}}");
        let answer = self
            .insist("graphql", &Self::query(repository, 100, &what)?)
            .await?;
        Open::read(repository, &answer["data"]["repository"]["pullRequest"])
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
        self.insist(&path, &body).await.map(drop)
    }

    /// Dispatch one publication status exactly once, bound to its durable token.
    ///
    /// # Errors
    /// Says why GitHub refused it or why acceptance is unknown.
    pub async fn mark_tagged_once(
        &self,
        pr: &PullRequest,
        state: &str,
        text: &str,
        token: &str,
    ) -> Result<(), String> {
        let path = format!("repos/{}/statuses/{}", pr.repository, pr.head);
        let text: String = text.chars().take(140).collect();
        let target = format!(
            "https://github.com/{}/pull/{}#kontor-pr-desk-attempt-{token}",
            pr.repository, pr.number
        );
        let body = json!({
            "state": state,
            "context": NAME,
            "description": text,
            "target_url": target
        });
        self.api(&path, &body).await.map(drop)
    }

    /// Whether GitHub gave a clear refusal, proving the call had no effect.
    #[must_use]
    pub fn clearly_refused(reason: &str) -> bool {
        refused(reason)
    }

    /// Post the findings as one review that approves and blocks nothing. It is
    /// sent again only when GitHub does not have it.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub async fn post(&self, pr: &PullRequest, text: &str) -> Result<(), String> {
        self.post_with(pr, text, None).await
    }

    /// Post one attempt's review, identified by a receipt token, and never
    /// mistake another desk post for this one.
    ///
    /// # Errors
    /// Says why GitHub refused it or why the result could not be confirmed.
    pub async fn post_tagged(
        &self,
        pr: &PullRequest,
        text: &str,
        token: &str,
    ) -> Result<(), String> {
        self.post_with(pr, text, Some(token)).await
    }

    async fn post_with(
        &self,
        pr: &PullRequest,
        text: &str,
        token: Option<&str>,
    ) -> Result<(), String> {
        let path = format!("repos/{}/pulls/{}/reviews", pr.repository, pr.number);
        let body = json!({"event": "COMMENT", "commit_id": pr.head, "body": text});
        // Send at most once. An empty or broken read after an uncertain send
        // never proves the post was refused, so only poll for its exact token.
        let Err(reason) = self.api(&path, &body).await else {
            return Ok(());
        };
        if refused(&reason) {
            return Err(reason);
        }
        let mut last_error = None;
        for pause in PAUSES {
            tokio::time::sleep(Duration::from_secs(pause)).await;
            match self.one(&pr.repository, pr.number).await {
                Ok(after) => {
                    last_error = None;
                    if let Some(token) = token {
                        if after.has_attempt_post(token) {
                            return Ok(());
                        }
                    } else if same_scope(&after.pr, pr) && after.posted().is_some() {
                        return Ok(());
                    }
                    if !same_scope(&after.pr, pr) {
                        return Err(
                            "the pull request changed while the review was being posted".to_owned()
                        );
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            if token.is_some() {
                format!("the review post could not be confirmed: {reason}")
            } else {
                "GitHub did not take the review".to_owned()
            }
        }))
    }
}

/// Whether two readings name the same frozen pull request inputs.
#[must_use]
pub fn same_scope(a: &PullRequest, b: &PullRequest) -> bool {
    a.repository == b.repository
        && a.number == b.number
        && a.base == b.base
        && a.head == b.head
        && a.title == b.title
        && a.body == b.body
}

/// Add the attempt receipt token to a review post before its hidden result mark,
/// trimming only the human-readable section so the complete receipt and final
/// marker fit within GitHub's character limit.
#[must_use]
pub fn stamp(text: String, token: &str) -> String {
    const MOST: usize = 65_535;
    let marker = format!("<!-- {NAME} ");
    let Some(at) = text.rfind(&marker) else {
        return text;
    };
    let receipt = format!("<!-- {NAME}-attempt {token} -->");
    let existing = text[..at].rfind(&receipt);
    let (cut_point, note) = match existing {
        Some(start) => (start, String::new()),
        None => (at, format!("{receipt}\n")),
    };
    let tail = &text[cut_point..];
    let tail_chars = tail.chars().count() + note.chars().count();
    let prefix = &text[..cut_point];
    let keep = MOST.saturating_sub(tail_chars);
    let mut out = String::with_capacity(MOST.min(text.len() + note.len()));
    let prefix_chars = prefix.chars().count();
    if prefix_chars <= keep {
        out.push_str(prefix);
    } else {
        let byte = prefix
            .char_indices()
            .nth(keep)
            .map_or(prefix.len(), |(index, _)| index);
        out.push_str(&prefix[..byte]);
    }
    out.push_str(&note);
    out.push_str(tail);
    out
}

/// Whether GitHub gave a clear no, so that asking again would not help. In doubt
/// it did not: asking once too often costs minutes, giving up costs a review.
fn refused(reason: &str) -> bool {
    let busy = reason.contains("rate limit");
    !busy && reason.contains("(refused)")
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

/// A reason cut to fit a heading.
fn shorten(text: &str, limit: usize) -> String {
    let one = plain(text);
    if one.chars().count() <= limit {
        return one;
    }
    let mut cut: String = one.chars().take(limit.saturating_sub(3)).collect();
    cut.push_str("...");
    cut
}

fn fold(indent: &str, title: &str, entries: &[String]) -> String {
    let (many, all) = (entries.len(), entries.concat());
    format!("{indent}<details><summary>{title} ({many})</summary>\n\n{all}\n{indent}</details>\n")
}

/// What several reviewers say about one line becomes one entry: the first text,
/// and the others folded below it.
fn entries<'a>(found: impl Iterator<Item = (&'a str, u32, String)>) -> Vec<String> {
    let mut places: Vec<(&str, u32, Vec<String>)> = Vec::new();
    for (file, line, text) in found {
        match places.iter_mut().find(|p| p.0 == file && p.1 == line) {
            Some(place) => place.2.push(format!("  - {text}\n")),
            None => {
                let first = format!("- `{}:{line}` {text}\n", plain(file).replace('`', "'"));
                places.push((file, line, vec![first]));
            }
        }
    }
    let one = |(_, _, texts): (&str, u32, Vec<String>)| match texts.as_slice() {
        [first, more @ ..] if !more.is_empty() => {
            format!("{first}{}", fold("  ", "More about this line", more))
        }
        _ => texts.concat(),
    };
    places.into_iter().map(one).collect()
}

/// The post for one result, also naming what was not checked. `None` when
/// there is nothing to say.
#[must_use]
pub fn post(
    outcome: &Outcome,
    head: &str,
    not_checked: &[String],
    book: &crate::roles::Book,
) -> Option<String> {
    post_with_progress(outcome, head, not_checked, book, None)
}

/// Only the live attempt can attest that the checker already finished.
pub(crate) fn post_with_progress(
    outcome: &Outcome,
    head: &str,
    not_checked: &[String],
    book: &crate::roles::Book,
    progress: Option<&str>,
) -> Option<String> {
    let (word, title) = match &outcome.mark {
        Mark::Passed => ("passed", "Passed".to_owned()),
        Mark::ChangesNeeded => ("changes", "Changes needed".to_owned()),
        Mark::NeedsPerson(_) => ("look", PERSON.to_owned()),
        Mark::NotReviewed(reason) => (
            "none",
            progress.map_or_else(
                || format!("Not reviewed ({})", shorten(reason, 200)),
                |summary| shorten(summary, 220),
            ),
        ),
    };
    let person = match &outcome.mark {
        Mark::NeedsPerson(reason) => format!("\n**{PERSON}**\n\n{}\n", plain(reason)),
        _ => String::new(),
    };
    let blocking = entries(outcome.blocking.iter().map(|(_, f)| {
        let text = format!("{}\n  {}", plain(&f.problem), plain(&f.failure));
        (f.file.as_str(), f.line, text)
    }));
    let questions = |grave: bool| {
        let some = outcome.open_questions.iter();
        let some = some.filter(|q| q.harm.is_grave() == grave);
        entries(some.map(|q| (q.file.as_str(), q.line, plain(&q.question))))
    };
    let suggestions = outcome.suggestions.iter();
    let suggestions = suggestions.map(|(_, s)| (s.file.as_str(), s.line, plain(&s.text)));
    let left_out: Vec<_> = outcome.left_out.iter().map(|who| book.seat(who)).collect();
    let open = |title: &str, entries: &[String]| match entries {
        [] => String::new(),
        _ => format!("\n**{title}**\n\n{}", entries.concat()),
    };
    // Only what can matter for the merge is seen at once.
    let folded = |title: &str, entries: &[String]| match entries {
        [] => String::new(),
        _ => format!("\n{}", fold("", title, entries)),
    };
    let mut found = [
        person,
        open("Fix before merge", &blocking),
        open("Open questions about leaks or lost data", &questions(true)),
        folded("Other questions", &questions(false)),
        folded("Suggestions", &entries(suggestions)),
    ]
    .concat();
    if !left_out.is_empty() {
        let seats = left_out.join(", ");
        found += &format!("\nNot asked, because too many specialists were needed: {seats}\n");
    }
    let mut missed = String::new();
    for reason in not_checked {
        let line = plain(reason);
        if !found.contains(&line) && !missed.contains(&line) {
            missed.push_str(&format!("- {line}\n"));
        }
    }
    if !missed.is_empty() {
        found += &format!("\n**Not checked**\n\n{missed}");
    }
    if found.is_empty() && !matches!(outcome.mark, Mark::NeedsPerson(_)) {
        return None;
    }
    let start = format!(
        "### PR desk: {title}\n\nAn automatic review of the whole pull request at {head}. It is advice: you decide about the merge.\n"
    );
    let end = format!(
        "\nAnswer here if something is wrong. A new commit is checked by itself. To have this one checked again, write `/desk review` on a line of its own.\n\n\
         <!-- {NAME} {head} {word} -->"
    );
    // GitHub refuses a longer post, and the hidden note at its end must stay.
    const MOST: usize = 65_535;
    let room = MOST.saturating_sub(start.chars().count() + end.chars().count());
    let found: String = found.chars().take(room).collect();
    Some(format!("{start}{found}{end}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{Finding, Harm, Question};

    const NOW: &str = "2026-01-20T12:00:00Z";

    fn post(outcome: &Outcome, head: &str, not_checked: &[String]) -> Option<String> {
        super::post(outcome, head, not_checked, &crate::roles::test_book())
    }

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    fn raw(mark: Value, comments: Value) -> Value {
        json!({
            "number": 7, "title": "T", "body": "B", "state": "OPEN", "isDraft": false,
            "baseRefOid": "b", "headRefOid": "h", "author": {"__typename": "User"},
            "commits": {"nodes": [{"commit": {"committedDate": "2026-01-19T00:00:00Z", "status": {"context": mark}}}]},
            "comments": {"nodes": comments}, "reviews": {"nodes": []},
        })
    }

    fn node(mark: Value, comments: Value) -> Open {
        Open::read("owner/name", &raw(mark, comments)).unwrap()
    }

    fn mark(state: &str, text: &str, at: &str) -> Value {
        json!({"state": state, "description": text, "createdAt": at})
    }

    /// A `gh` that notes each call and runs `script`, where `$n` says how often
    /// this path was called.
    fn gh(folder: &std::path::Path, script: &str) -> Forge {
        use std::os::unix::fs::PermissionsExt;
        let gh = folder.join("gh");
        let text = format!(
            "#!/bin/sh\ncd '{}'\ncat >asked\necho \"$2\" >>calls\nn=$(grep -c \"^$2$\" calls)\n{script}\n",
            folder.display()
        );
        std::fs::write(&gh, text).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        Forge { gh }
    }

    const BROKEN: &str = "{ echo 'net/http: TLS handshake timeout' >&2; exit 1; }";

    #[tokio::test]
    async fn a_broken_connection_loses_no_result() {
        let pr = node(Value::Null, json!([])).pr;
        let calls = |folder: &std::path::Path, path: &str| {
            let calls = std::fs::read_to_string(folder.join("calls")).unwrap();
            calls.lines().filter(|line| line.contains(path)).count()
        };

        let home = tempfile::tempdir().unwrap();
        let forge = gh(
            home.path(),
            &format!("[ $n -ge 4 ] || {BROKEN}\necho '{{}}'"),
        );
        forge.mark(&pr, "success", "Passed").await.unwrap();
        assert_eq!(calls(home.path(), "statuses"), 4);

        // The words of `gh` 2.86. Only a clear no is not asked again.
        let all = PAUSES.len() + 1;
        for (words, asked) in [
            ("gh: Not Found (HTTP 404)", 1),
            (
                "gh: Could not resolve to a PullRequest with the number of 7.",
                1,
            ),
            (
                "gh: Resource protected by organization SAML enforcement. (HTTP 403)\nAuthorize in your web browser: https://example.com/sso?request=secret",
                1,
            ),
            (
                "gh: You have exceeded a secondary rate limit. (HTTP 403)",
                all,
            ),
            ("gh: Something went wrong while executing your query.", all),
            ("gh: Bad Gateway (HTTP 502)", all),
        ] {
            let home = tempfile::tempdir().unwrap();
            let forge = gh(home.path(), &format!("echo '{words}' >&2; exit 1"));
            let reason = forge.mark(&pr, "success", "Passed").await.unwrap_err();
            assert!(!reason.contains("secret"), "{reason}");
            assert_eq!(calls(home.path(), "statuses"), asked, "{words}");
        }

        // GitHub took the first post without saying so, or never got it. An
        // unconfirmed write is never sent a second time.
        let own = json!([{"body": "<!-- kontor-pr-desk h passed -->", "createdAt": NOW, "authorAssociation": "MEMBER", "viewerDidAuthor": true, "author": {"login": "desk"}}]);
        for (posts, took) in [(own, true), (json!([]), false)] {
            let home = tempfile::tempdir().unwrap();
            let answer = json!({"data": {"repository": {"pullRequest": raw(Value::Null, posts)}}});
            std::fs::write(home.path().join("answer"), answer.to_string()).unwrap();
            let script = format!(
                "[ $2 = graphql ] && exec cat answer\n[ $n -ge 2 ] || {BROKEN}\necho '{{}}'"
            );
            let result = gh(home.path(), &script).post(&pr, "text").await;
            assert_eq!(result.is_ok(), took);
            assert_eq!(calls(home.path(), "reviews"), 1);
        }
    }

    #[tokio::test]
    async fn one_search_covers_all_repositories_and_no_others() {
        let names = ["owner/one".to_owned(), "owner/two".to_owned()];
        let found = |name: &str| {
            let mut found = raw(Value::Null, json!([]));
            found["repository"] = json!({"nameWithOwner": name});
            found
        };
        let ask = async |names: &[String], second: &str, count: u64, pages: &[Value]| {
            let home = tempfile::tempdir().unwrap();
            for (n, found) in (1..).zip(pages) {
                let answer = json!({"data": {
                    "search": {"issueCount": count, "pageInfo": {"endCursor": n.to_string()}, "nodes": found},
                    "r0": {"nameWithOwner": "owner/one"}, "r1": {"nameWithOwner": second}}});
                std::fs::write(home.path().join(format!("page{n}")), answer.to_string()).unwrap();
            }
            let open = gh(home.path(), "exec cat page$n").open(names).await;
            let read = |file| std::fs::read_to_string(home.path().join(file)).unwrap();
            let asked: Value = serde_json::from_str(&read("asked")).unwrap();
            assert_eq!(read("calls").lines().count(), pages.len());
            let open = open.map(|all| all.iter().map(Open::reference).collect::<Vec<_>>());
            (open, asked["variables"].clone())
        };
        let (one, two) = (found("Owner/One"), found("owner/two"));

        let (open, asked) = ask(&names, "owner/two", 2, &[json!([two, one])]).await;
        assert_eq!(open.unwrap(), ["two#7", "one#7"]);
        let find = asked["find"].as_str().unwrap();
        assert!(find.contains("is:open draft:false"), "{find}");
        assert!(find.contains(" repo:owner/one repo:owner/two"), "{find}");

        // More than one page. Half a list would close rooms that are in use.
        let (open, asked) = ask(&names, "owner/two", 2, &[json!([two]), json!([one])]).await;
        assert_eq!(open.unwrap(), ["two#7", "one#7"]);
        assert_eq!(asked["after"], "1");
        for second in [json!([]), json!([two])] {
            let (half, _) = ask(&names, "owner/two", 2, &[json!([two]), second]).await;
            assert!(half.unwrap_err().contains("not complete"));
        }

        // Renamed, so the search would leave it out without a word.
        let (renamed, _) = ask(&names, "owner/new", 0, &[json!([])]).await;
        assert!(renamed.unwrap_err().contains("owner/two"));
        // A list without names searches all of GitHub.
        let strange = [json!([found("stranger/one")])];
        assert!(ask(&names, "owner/two", 1, &strange).await.0.is_err());
        assert!(ask(&[], "owner/two", 1, &strange).await.0.is_err());
    }

    fn comment(body: &str, who: &str) -> Value {
        json!([{"body": body, "createdAt": "2026-01-20T11:30:00Z", "authorAssociation": who, "viewerDidAuthor": true, "author": {"login": "someone"}}])
    }

    #[test]
    fn a_status_target_carries_its_publication_token() {
        let marked = json!({"state": "SUCCESS", "description": "Passed", "createdAt": NOW,
            "targetUrl": "https://github.com/owner/name/pull/7#kontor-pr-desk-attempt-token-1"});
        let found = node(marked, json!([]));
        assert_eq!(found.mark.unwrap().token.as_deref(), Some("token-1"));
        assert_eq!(
            node(mark("SUCCESS", "Passed", NOW), json!([]))
                .mark
                .unwrap()
                .token,
            None
        );
    }

    #[test]
    fn a_stamped_post_fits_the_limit_and_keeps_its_final_marker() {
        let suffix = "\n<!-- kontor-pr-desk h1 look -->";
        let input = format!("{}{}", "x".repeat(65_535 - suffix.len()), suffix);
        let token = "01952d90-2ec0-74ea-9ab1-7392acb63dff";
        let stamped = stamp(input, token);
        assert!(stamped.chars().count() <= 65_535);
        assert!(stamped.ends_with(suffix));
        assert!(stamped.contains(token));
        assert_eq!(stamped.matches("kontor-pr-desk-attempt").count(), 1);
        let twice = stamp(stamped.clone(), token);
        assert_eq!(twice, stamped, "stamping twice repeated the receipt");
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
        // A working pair is left, so the next round tries again at once.
        assert!(waits(mark("ERROR", SOON, NOW), &none));
    }

    #[test]
    fn a_yellow_commit_waits_only_for_an_explicit_order() {
        let none = json!([]);
        let yellow = mark("PENDING", &format!("{PERSON}: nobody can read: a.bin"), NOW);
        assert!(!node(yellow.clone(), none.clone()).waits(now()));
        let ordered = json!([{"body": "/desk review", "createdAt": "2026-01-20T12:05:00Z", "authorAssociation": "MEMBER", "viewerDidAuthor": true, "author": {"login": "someone"}}]);
        assert!(node(yellow, ordered).waits(now()));
        // "Being reviewed" left behind by a stopped desk still waits.
        assert!(node(mark("PENDING", "Being reviewed", NOW), none).waits(now()));
    }

    #[test]
    fn old_and_new_posts_are_read_back_without_turning_yellow_green() {
        for (word, expected) in [
            ("passed", Mark::Passed),
            ("changes", Mark::ChangesNeeded),
            ("none", Mark::NotReviewed("see the review".to_owned())),
            ("look", Mark::NeedsPerson("see the review".to_owned())),
        ] {
            let body = format!("text\n\n<!-- {NAME} h {word} -->");
            assert_eq!(
                node(Value::Null, comment(&body, "MEMBER")).posted(),
                Some(expected)
            );
        }
    }

    #[test]
    fn yellow_always_has_a_post_and_names_what_was_not_checked() {
        let result = outcome(Mark::NeedsPerson("nobody can read: a.bin".to_owned()));
        let text = post(&result, "h", &[]).unwrap();
        assert_eq!(text.lines().next(), Some("### PR desk: A person must look"));
        assert!(text.contains("a.bin") && text.contains("<!-- kontor-pr-desk h look -->"));
        // After a restart the yellow mark is not reviewed again; when the mark
        // is lost the post reads it back as yellow.
        let posts = comment(&text, "MEMBER");
        let after_restart = node(
            mark("PENDING", &format!("{PERSON}: nobody can read: a.bin"), NOW),
            posts.clone(),
        );
        assert!(!after_restart.waits(now()));
        assert_eq!(
            after_restart.posted(),
            Some(Mark::NeedsPerson("see the review".to_owned()))
        );
        let lost = node(Value::Null, posts);
        assert_eq!(
            lost.posted(),
            Some(Mark::NeedsPerson("see the review".to_owned()))
        );

        let mut asked = outcome(Mark::ChangesNeeded);
        asked.left_out.push("contracts".to_owned());
        let text = post(
            &asked,
            "h",
            &[
                "specialist missing: REV DB".to_owned(),
                "nobody can read: b.bin".to_owned(),
            ],
        )
        .unwrap();
        assert!(text.contains("REV API") && text.contains("REV DB") && text.contains("b.bin"));
    }

    #[test]
    fn a_long_heading_is_cut_and_the_hidden_note_always_stays() {
        for count in [1_500, 3_000] {
            let files: Vec<String> = (0..count)
                .map(|n| format!("fixtures/binary/sample-{n:05}.dat"))
                .collect();
            let reason = format!("nobody can read: {}", files.join(", "));
            let yellow = post(
                &outcome(Mark::NeedsPerson(reason.clone())),
                "h",
                std::slice::from_ref(&reason),
            )
            .unwrap();
            let none = post(
                &outcome(Mark::NotReviewed(format!(
                    "specialist missing: REV DB; {reason}"
                ))),
                "h",
                &["specialist missing: REV DB".to_owned(), reason],
            )
            .unwrap();
            assert!(yellow.chars().count() < 65_536, "{count}");
            assert!(none.chars().count() < 65_536, "{count}");
            assert!(yellow.ends_with("<!-- kontor-pr-desk h look -->"));
            assert!(none.ends_with("<!-- kontor-pr-desk h none -->"));
            let heading = none.lines().next().unwrap();
            assert!(heading.chars().count() <= 240, "{heading}");
            assert!(heading.ends_with("...)"), "{heading}");
        }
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
        assert_eq!(post(&outcome(Mark::Passed), "h", &[]), None);
        let mut result = outcome(Mark::ChangesNeeded);
        result.blocking.push((
            "REV A".to_owned(),
            Finding {
                file: "a.ts\n\n![y](https://example.com)".to_owned(),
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
            ask: "security".to_owned(),
        });
        let text = post(&result, "h", &[]).unwrap();
        assert!(!text.contains("@everyone") && !text.contains("<img") && !text.contains("!["));
        assert!(text.contains("- `a.ts !") && text.contains("Who may read it?"));

        // The same line twice is one entry, and lesser matters are folded.
        let mut long = result.clone();
        long.blocking
            .push(("REV SEC".to_owned(), long.blocking[0].1.clone()));
        long.open_questions[0].harm = Harm::UserError;
        let long = post(&long, "h", &[]).unwrap();
        assert_eq!(long.matches("- `a.ts").count(), 1);
        assert!(long.contains("More about this line (1)") && long.contains("Other questions (1)"));

        // The desk stopped between the post and the mark, or GitHub refused the
        // mark. Neither leads to a second post.
        let posts = comment(&text, "MEMBER");
        for state in ["PENDING", "ERROR"] {
            let found = node(mark(state, AGAIN, NOW), posts.clone());
            assert_eq!(found.posted(), Some(Mark::ChangesNeeded));
            // Nobody can write in the name of the desk.
            let earlier = found.earlier().unwrap();
            assert!(
                earlier.starts_with("### Written by this desk") && earlier.contains("\n> - `a.ts")
            );
        }
        // A long answer never leaves a line without its sign.
        let mut long = posts.as_array().unwrap().clone();
        let answer = "forged ".repeat(MOST_TALK / 5) + "\nnewest";
        long.extend(comment(&answer, "MEMBER").as_array().unwrap().clone());
        let long = node(Value::Null, Value::Array(long)).earlier().unwrap();
        let bare = |line: &&str| !line.is_empty() && !line.starts_with(['>', '#']);
        assert_eq!(long.lines().find(bare), None);
        assert!(long.contains("> newest") && !long.contains("forged"));
        // Not when it was for another commit, or somebody asked again since.
        let other = post(&result, "other", &[]).unwrap();
        assert_eq!(node(Value::Null, comment(&other, "MEMBER")).posted(), None);
        // A quoted earlier marker with the same head does not hide the real one.
        let quoted =
            format!("> <!-- {NAME} h passed -->\n\nReview findings.\n\n<!-- {NAME} h changes -->");
        let quoted_posts = comment(&quoted, "MEMBER");
        let quoted = node(Value::Null, quoted_posts);
        assert_eq!(quoted.posted(), Some(Mark::ChangesNeeded));
        assert!(quoted.earlier().unwrap().contains("Review findings."));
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
