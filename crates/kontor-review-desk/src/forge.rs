//! What the desk reads from GitHub and what it posts there.
//!
//! GitHub holds the desk's memory: the mark on a commit says what was decided,
//! and the desk's own post says why. Nothing else is needed after a restart.

use std::collections::BTreeSet;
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
pub(crate) const NAME: &str = "kontor-pr-desk";
/// Hidden marker binding a post to its exact review inputs and attempt.
const SCOPED: &str = "kontor-pr-desk-review";
/// A pull request without a new commit for this long is left alone.
const QUIET_DAYS: i64 = 14;
/// Ends the text of a mark that is tried again by itself.
pub const AGAIN: &str = "Tried again in an hour.";
/// How long to wait before asking GitHub again.
pub(crate) const PAUSES: [u64; 5] = if cfg!(test) {
    [0; 5]
} else {
    [5, 15, 30, 60, 120]
};
/// The most a reviewer is given of the desk's last post, and of the answers.
const MOST_TALK: usize = 30_000;

const FIELDS: &str = r#"number title body state isDraft baseRefOid headRefOid author{__typename}
 commits(last:1){nodes{commit{committedDate status{context(name:"kontor-pr-desk"){state description createdAt}}}}}
 comments(last:$talk){pageInfo{hasPreviousPage startCursor} nodes{id body createdAt authorAssociation viewerDidAuthor author{login}}}
 reviews(last:$talk){pageInfo{hasPreviousPage startCursor} nodes{id body createdAt authorAssociation viewerDidAuthor author{login}}}"#;

const POST_NODE: &str = "id body createdAt authorAssociation viewerDidAuthor author{login}";

/// One comment or review with text.
#[derive(Debug, Clone)]
pub struct Post {
    /// Stable GitHub identity of this comment or review.
    pub id: String,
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
    pub fn orders_review(&self) -> bool {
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
    /// Older-comment cursor when GitHub returned only the newest page.
    pub(crate) older_comments: Option<String>,
    /// Older-review cursor when GitHub returned only the newest page.
    pub(crate) older_reviews: Option<String>,
    /// Why the complete discussion could not be read before admission.
    pub order_read_error: Option<String>,
}

fn read_post_nodes(nodes: &Value) -> Option<Vec<Post>> {
    let list = nodes.as_array()?;
    let mut posts = Vec::new();
    for post in list {
        let by = post["author"]["login"].as_str().unwrap_or("").to_owned();
        let at = post["createdAt"].as_str()?.parse::<Timestamp>().ok()?;
        let body = post["body"].as_str().unwrap_or("").to_owned();
        let raw_id = post["id"].as_str().unwrap_or("").to_owned();
        let id = if raw_id.is_empty() {
            format!(
                "legacy:{by}:{at}:{:016x}",
                crate::pending::stable_hash(&body)
            )
        } else {
            raw_id
        };
        posts.push(Post {
            id,
            by,
            at,
            body,
            member: matches!(
                post["authorAssociation"].as_str(),
                Some("OWNER" | "MEMBER" | "COLLABORATOR")
            ),
            own: post["viewerDidAuthor"] == true,
        });
    }
    Some(posts)
}

fn older_cursor(node: &Value, kind: &str) -> Option<String> {
    let page = &node[kind]["pageInfo"];
    if page["hasPreviousPage"] != true {
        return None;
    }
    Some(page["startCursor"].as_str().unwrap_or_default().to_owned())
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
            posts.extend(read_post_nodes(node.pointer(list)?)?);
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
            older_comments: older_cursor(node, "comments"),
            older_reviews: older_cursor(node, "reviews"),
            order_read_error: None,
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
        self.waits_with_orders(now, ordered)
    }

    /// Whether the newest commit waits for a review, given an authoritative
    /// explicit-order decision made by GitHub id rather than timestamps.
    #[must_use]
    pub fn waits_with_orders(&self, now: Timestamp, ordered: bool) -> bool {
        self.ready
            && (ordered
                || match &self.mark {
                    None => self.committed > now - (QUIET_DAYS * 24).hours(),
                    // A yellow mark waits for no one but an explicit order.
                    Some(mark) if mark.state == "PENDING" && mark.text.starts_with(PERSON) => false,
                    // Left by a desk that was stopped in the middle.
                    Some(mark) if mark.state == "PENDING" => true,
                    Some(mark) => mark.text.ends_with(AGAIN) && now > mark.at + 1.hour(),
                })
    }

    /// Explicit review orders on the pull request, oldest first.
    #[must_use]
    pub fn review_orders(&self) -> Vec<&Post> {
        self.posts
            .iter()
            .filter(|post| post.orders_review())
            .collect()
    }

    /// When the desk's own post carrying this exact marker was created.
    #[must_use]
    pub fn marker_at(&self, marker: &str) -> Option<Timestamp> {
        self.posts
            .iter()
            .find(|post| post.by_desk() && post.body.contains(marker))
            .map(|post| post.at)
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
        Some(parse_word(rest.split_whitespace().next()?))
    }

    /// Whether the desk owns a post carrying this exact hidden marker.
    #[must_use]
    pub fn has_desk_marker(&self, marker: &str) -> bool {
        self.posts
            .iter()
            .any(|post| post.by_desk() && post.body.contains(marker))
    }

    /// The result posted for this exact review scope when nobody asked for
    /// another review since that post.
    #[must_use]
    pub fn posted_for_scope(&self, scope: &str) -> Option<Mark> {
        let prefix = format!("<!-- {SCOPED} {scope} ");
        let mut found: Option<(usize, Mark)> = None;
        for (index, post) in self.posts.iter().enumerate() {
            if !post.by_desk() {
                continue;
            }
            let Some((_, rest)) = post.body.split_once(&prefix) else {
                continue;
            };
            let fields = rest.split_once(" -->").map_or(rest, |(fields, _)| fields);
            let Some(word) = fields.split_whitespace().last() else {
                continue;
            };
            found = Some((index, parse_word(word)));
        }
        let (index, mark) = found?;
        if self.posts[index + 1..].iter().any(Post::orders_review) {
            return None;
        }
        Some(mark)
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

/// One commit status read from GitHub's exact-commit status endpoint.
#[derive(Debug, Clone)]
pub(crate) struct StatusRead {
    pub(crate) state: String,
    pub(crate) context: String,
    pub(crate) text: String,
    pub(crate) target_url: Option<String>,
}

/// The desk's own login on this computer, through the `gh` command.
#[derive(Debug, Clone)]
pub struct Forge {
    /// Where the `gh` command is.
    pub gh: PathBuf,
}

/// Attempt-specific target URL attached to a commit status, keeping the status
/// context stable while making recovery independent of earlier identical marks.
pub(crate) fn status_target_url(pr: &PullRequest, attempt: &str) -> String {
    format!(
        "https://github.com/{}/pull/{}#kontor-review-attempt-{attempt}",
        pr.repository, pr.number
    )
}

/// Unique target URL for one exact GitHub status write, including two writes
/// with identical text in one attempt.
pub(crate) fn status_target_url_for(pr: &PullRequest, attempt: &str, dispatch_id: &str) -> String {
    format!(
        "https://github.com/{}/pull/{}#kontor-review-attempt-{attempt}-dispatch-{dispatch_id}",
        pr.repository, pr.number
    )
}

/// Whether a target URL carries one exact dispatch identity rather than only
/// an attempt-wide anchor shared by every status write in that attempt.
pub(crate) fn is_unique_status_target_url(pr: &PullRequest, attempt: &str, url: &str) -> bool {
    let prefix = format!(
        "https://github.com/{}/pull/{}#kontor-review-attempt-{attempt}-dispatch-",
        pr.repository, pr.number
    );
    url.strip_prefix(&prefix).is_some_and(|id| !id.is_empty())
}

fn split(repository: &str) -> Result<(&str, &str), String> {
    repository
        .split_once('/')
        .ok_or_else(|| "a repository is written as owner/name".to_owned())
}

impl Forge {
    async fn api(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.api_method(path, body, None).await
    }

    async fn api_get_paginated(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.api_method_flags(path, body, Some("GET"), &["--paginate", "--slurp"])
            .await
    }

    async fn api_method(
        &self,
        path: &str,
        body: &Value,
        method: Option<&str>,
    ) -> Result<Value, String> {
        self.api_method_flags(path, body, method, &[]).await
    }

    async fn api_method_flags(
        &self,
        path: &str,
        body: &Value,
        method: Option<&str>,
        flags: &[&str],
    ) -> Result<Value, String> {
        let work = async {
            let mut command = tokio::process::Command::new(&self.gh);
            command.args(["api", path]);
            if let Some(method) = method {
                command.args(["--method", method]);
            }
            command.args(flags);
            let mut child = command
                .args(["--input", "-"])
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
            // What GitHub said comes first. `gh` may add a link for logging in.
            let said = detail.lines().find(|line| line.starts_with("gh: "));
            return Err(format!(
                "the GitHub call {path} failed: {}",
                said.or(detail.lines().last()).unwrap_or("no reason")
            ));
        }
        serde_json::from_slice(&answer.stdout).map_err(|e| e.to_string())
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
            let mut page = page;
            // A search node carries only the newest comments and reviews. Read
            // every older page for a pull request whose discussion continues,
            // so an explicit order can never hide behind newer comments.
            for open in &mut page {
                let repository = open.pr.repository.clone();
                if let Err(reason) = self.complete_posts(&repository, open).await {
                    open.order_read_error = Some(reason);
                }
            }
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
        let node = &answer["data"]["repository"]["pullRequest"];
        let mut open = Open::read(repository, node)
            .ok_or_else(|| format!("GitHub's answer for {repository} is incomplete"))?;
        self.complete_posts(repository, &mut open).await?;
        Ok(open)
    }

    async fn complete_posts(&self, repository: &str, open: &mut Open) -> Result<(), String> {
        let number_value = open.pr.number;
        if let Some(cursor) = open.older_comments.take() {
            self.read_older_posts(
                repository,
                number_value,
                "comments",
                true,
                Some(cursor),
                &mut open.posts,
            )
            .await?;
        }
        if let Some(cursor) = open.older_reviews.take() {
            self.read_older_posts(
                repository,
                number_value,
                "reviews",
                true,
                Some(cursor),
                &mut open.posts,
            )
            .await?;
        }
        let mut seen = BTreeSet::new();
        open.posts.retain(|post| seen.insert(post.id.clone()));
        open.posts.retain(|post| !post.body.trim().is_empty());
        open.posts.sort_by_key(|post| post.at);
        Ok(())
    }

    async fn read_older_posts(
        &self,
        repository: &str,
        number: u64,
        kind: &str,
        mut has_previous: bool,
        mut cursor: Option<String>,
        posts: &mut Vec<Post>,
    ) -> Result<(), String> {
        if !has_previous {
            return Ok(());
        }
        let (owner, name) = split(repository)?;
        let query = format!(
            "query($owner:String!,$name:String!,$talk:Int!,$before:String){{repository(owner:$owner,name:$name){{pullRequest(number:{number}){{{kind}(last:$talk,before:$before){{pageInfo{{hasPreviousPage startCursor}} nodes{{{POST_NODE}}}}}}}}}}}"
        );
        let mut cursors = BTreeSet::new();
        for _ in 0..128 {
            if !has_previous {
                return Ok(());
            }
            let Some(before) = cursor.clone().filter(|cursor| !cursor.is_empty()) else {
                return Err("GitHub's discussion pagination has no cursor".to_owned());
            };
            if !cursors.insert(before.clone()) {
                return Err("GitHub repeated a discussion cursor".to_owned());
            }
            let body = json!({
                "query": query,
                "variables": {"owner": owner, "name": name, "talk": 100, "before": before},
            });
            let answer = self.insist("graphql", &body).await?;
            let page = &answer["data"]["repository"]["pullRequest"][kind];
            let Some(nodes) = read_post_nodes(
                page.pointer("/nodes")
                    .ok_or_else(|| "GitHub's older discussion page is incomplete".to_owned())?,
            ) else {
                return Err("GitHub's older discussion page is incomplete".to_owned());
            };
            posts.extend(nodes);
            has_previous = page["pageInfo"]["hasPreviousPage"] == true;
            cursor = page["pageInfo"]["startCursor"].as_str().map(str::to_owned);
        }
        Err("GitHub's discussion is too long to read completely".to_owned())
    }

    /// Read the desk's statuses for one exact commit, not the newest commit of
    /// the pull request.
    ///
    /// # Errors
    /// Says why GitHub did not return a complete status list.
    pub(crate) async fn statuses_for(
        &self,
        repository: &str,
        head: &str,
    ) -> Result<Vec<StatusRead>, String> {
        let path = format!("repos/{repository}/commits/{head}/statuses");
        let answer = self.api_get_paginated(&path, &json!({})).await?;
        let pages: Vec<&Vec<Value>> = match &answer {
            Value::Array(entries) if entries.iter().all(Value::is_array) => {
                let mut pages = Vec::new();
                for page in entries {
                    pages.push(
                        page.as_array()
                            .ok_or_else(|| "GitHub's status pages are not complete".to_owned())?,
                    );
                }
                pages
            }
            Value::Array(entries) => vec![entries],
            _ => return Err("GitHub's status list is not a list".to_owned()),
        };
        let mut found = Vec::new();
        for entries in pages {
            for entry in entries {
                let state = entry["state"]
                    .as_str()
                    .ok_or_else(|| "GitHub's status list has an invalid entry".to_owned())?
                    .to_owned();
                let context = entry["context"].as_str().unwrap_or_default().to_owned();
                let text = entry["description"].as_str().unwrap_or_default().to_owned();
                let target_url = entry
                    .get("target_url")
                    .or_else(|| entry.get("targetUrl"))
                    .and_then(Value::as_str)
                    .filter(|url| !url.is_empty())
                    .map(str::to_owned);
                found.push(StatusRead {
                    state,
                    context,
                    text,
                    target_url,
                });
            }
        }
        Ok(found)
    }

    /// Put the desk's mark on the reviewed commit once, without retrying.
    ///
    /// Callers that retry a status dispatch must revalidate the current inputs
    /// and policy before every attempt and use this single attempt.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub(crate) async fn mark_once(
        &self,
        pr: &PullRequest,
        state: &str,
        text: &str,
    ) -> Result<(), String> {
        self.mark_once_for_attempt(pr, state, text, "").await
    }

    /// Put one attempt-bound mark on the exact reviewed commit, without retrying.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub(crate) async fn mark_once_for_attempt(
        &self,
        pr: &PullRequest,
        state: &str,
        text: &str,
        attempt: &str,
    ) -> Result<(), String> {
        let mut target_url = String::new();
        if !attempt.is_empty() {
            target_url = status_target_url(pr, attempt);
        }
        self.mark_once_at(pr, state, text, &target_url).await
    }

    /// Put one exact attempt-and-dispatch mark on the reviewed commit, without
    /// retrying.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub(crate) async fn mark_once_at(
        &self,
        pr: &PullRequest,
        state: &str,
        text: &str,
        target_url: &str,
    ) -> Result<(), String> {
        let path = format!("repos/{}/statuses/{}", pr.repository, pr.head);
        // GitHub refuses a longer text.
        let text: String = text.chars().take(140).collect();
        let mut body = json!({"state": state, "context": NAME, "description": text});
        if !target_url.is_empty() {
            body["target_url"] = json!(target_url);
        }
        self.api(&path, &body).await.map(drop)
    }

    /// Put the desk's mark on the reviewed commit.
    ///
    /// The desk itself revalidates before each retry through its own guarded
    /// dispatcher. This standalone helper keeps the retry behaviour for callers
    /// that already hold immutable inputs.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub async fn mark(&self, pr: &PullRequest, state: &str, text: &str) -> Result<(), String> {
        for pause in PAUSES {
            match self.mark_once(pr, state, text).await {
                Err(reason) if !refused(&reason) => {
                    tokio::time::sleep(Duration::from_secs(pause)).await;
                }
                answer => return answer,
            }
        }
        self.mark_once(pr, state, text).await
    }

    /// One attempt at a result review post, with an exact readback when the
    /// answer is lost. An ambiguous attempt is never resent: the caller keeps
    /// its receipt and reconciles the exact authored marker later.
    ///
    /// # Errors
    /// Says why the reviewed pull request changed during readback.
    pub async fn post_once(&self, pr: &PullRequest, text: &str) -> Result<PostOutcome, String> {
        let path = format!("repos/{}/pulls/{}/reviews", pr.repository, pr.number);
        let body = json!({"event": "COMMENT", "commit_id": pr.head, "body": text});
        let expected = scoped_marker_in(text);
        match self.api(&path, &body).await {
            Ok(_) => Ok(PostOutcome::Accepted),
            Err(reason) => {
                if refused(&reason) {
                    return Ok(PostOutcome::Refused(reason));
                }
                match self.one(&pr.repository, pr.number).await {
                    Ok(after) => {
                        if expected.is_some_and(|marker| after.has_desk_marker(marker)) {
                            return Ok(PostOutcome::Accepted);
                        }
                        if after.pr.repository != pr.repository
                            || after.pr.number != pr.number
                            || after.pr.base != pr.base
                            || after.pr.head != pr.head
                            || after.pr.title != pr.title
                            || after.pr.body != pr.body
                        {
                            return Err(format!(
                                "{reason}. The reviewed pull request changed before publication"
                            ));
                        }
                        Ok(PostOutcome::Uncertain(reason))
                    }
                    Err(_) => Ok(PostOutcome::Uncertain(reason)),
                }
            }
        }
    }

    /// Post the findings as one review that approves and blocks nothing. It is
    /// sent again only when GitHub does not have it.
    ///
    /// # Errors
    /// Says why GitHub refused it.
    pub async fn post(&self, pr: &PullRequest, text: &str) -> Result<(), String> {
        let expected = scoped_marker_in(text);
        if expected.is_some() {
            return match self.post_once(pr, text).await? {
                PostOutcome::Accepted => Ok(()),
                PostOutcome::Refused(reason) | PostOutcome::Uncertain(reason) => Err(reason),
            };
        }
        let path = format!("repos/{}/pulls/{}/reviews", pr.repository, pr.number);
        let body = json!({"event": "COMMENT", "commit_id": pr.head, "body": text});
        for pause in PAUSES {
            let Err(reason) = self.api(&path, &body).await else {
                return Ok(());
            };
            tokio::time::sleep(Duration::from_secs(pause)).await;
            let after = self.one(&pr.repository, pr.number).await?;
            if after.pr.head != pr.head || after.posted().is_some() {
                return Ok(());
            }
            if refused(&reason) {
                return Err(reason);
            }
        }
        Err("GitHub did not take the review".to_owned())
    }
}

/// Result of one scoped review post attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostOutcome {
    /// GitHub accepted the post.
    Accepted,
    /// GitHub clearly refused it without accepting anything.
    Refused(String),
    /// The post may or may not have landed; reconcile by marker, never resend.
    Uncertain(String),
}

fn parse_word(word: &str) -> Mark {
    match word {
        "passed" => Mark::Passed,
        "changes" => Mark::ChangesNeeded,
        "look" => Mark::NeedsPerson("see the review".to_owned()),
        _ => Mark::NotReviewed("see the review".to_owned()),
    }
}

/// Extract the scoped hidden marker from a post body, when present.
fn scoped_marker_in(text: &str) -> Option<&str> {
    let start = format!("<!-- {SCOPED} ");
    let at = text.find(&start)?;
    let rest = &text[at..];
    let end = rest.find(" -->")?;
    Some(&rest[..end + 4])
}

/// Hidden marker binding a post to exact inputs, attempt and result.
#[must_use]
pub fn scoped_marker(scope: &str, attempt: &str, result: &str, outcome: &Outcome) -> String {
    let word = match &outcome.mark {
        Mark::Passed => "passed",
        Mark::ChangesNeeded => "changes",
        Mark::NeedsPerson(_) => "look",
        Mark::NotReviewed(_) => "none",
    };
    format!("<!-- {SCOPED} {scope} {attempt} {result} {word} -->")
}

/// Whether GitHub gave a clear no, so that asking again would not help. In doubt
/// it did not: asking once too often costs minutes, giving up costs a review.
pub(crate) fn refused(reason: &str) -> bool {
    let busy = reason.contains("rate limit") || reason.contains("(HTTP 429)");
    !busy && (reason.contains("(HTTP 4") || reason.contains("Could not resolve to"))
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
pub fn post(outcome: &Outcome, head: &str, not_checked: &[String]) -> Option<String> {
    build_post(outcome, head, not_checked, None)
}

/// The post for one result carrying an exact scoped hidden marker.
#[must_use]
pub fn post_with_marker(
    outcome: &Outcome,
    head: &str,
    not_checked: &[String],
    marker: &str,
) -> Option<String> {
    build_post(outcome, head, not_checked, Some(marker))
}

fn build_post(
    outcome: &Outcome,
    head: &str,
    not_checked: &[String],
    marker: Option<&str>,
) -> Option<String> {
    let (word, title) = match &outcome.mark {
        Mark::Passed => ("passed", "Passed".to_owned()),
        Mark::ChangesNeeded => ("changes", "Changes needed".to_owned()),
        Mark::NeedsPerson(_) => ("look", PERSON.to_owned()),
        Mark::NotReviewed(reason) => ("none", format!("Not reviewed ({})", shorten(reason, 200))),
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
    let left_out: Vec<_> = outcome.left_out.iter().map(|who| who.seat()).collect();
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
    let hidden = marker.map_or_else(String::new, |marker| format!("{marker}\n\n"));
    let end = format!(
        "\nAnswer here if something is wrong. A new commit is checked by itself. To have this one checked again, write `/desk review` on a line of its own.\n\n\
         {hidden}<!-- {NAME} {head} {word} -->"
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
    use crate::settings::Specialist;

    const NOW: &str = "2026-01-20T12:00:00Z";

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

        // GitHub took the first post without saying so, or never got it.
        let own = json!([{"body": "<!-- kontor-pr-desk h passed -->", "createdAt": NOW, "authorAssociation": "MEMBER", "viewerDidAuthor": true, "author": {"login": "desk"}}]);
        for (posts, sent) in [(own, 1), (json!([]), 2)] {
            let home = tempfile::tempdir().unwrap();
            let answer = json!({"data": {"repository": {"pullRequest": raw(Value::Null, posts)}}});
            std::fs::write(home.path().join("answer"), answer.to_string()).unwrap();
            let script = format!(
                "[ $2 = graphql ] && exec cat answer\n[ $n -ge 2 ] || {BROKEN}\necho '{{}}'"
            );
            gh(home.path(), &script).post(&pr, "text").await.unwrap();
            assert_eq!(calls(home.path(), "reviews"), sent);
        }
    }

    #[tokio::test]
    async fn a_scoped_post_reads_back_its_exact_marker_even_after_a_new_order() {
        let pr = node(Value::Null, json!([])).pr;
        let mut result = outcome(Mark::ChangesNeeded);
        result.blocking.push((
            "REV A".to_owned(),
            Finding {
                file: "a.ts".to_owned(),
                line: 3,
                problem: "It breaks".to_owned(),
                failure: "A user sees it break".to_owned(),
                harm: Harm::Leak,
                normal_use: true,
            },
        ));
        let marker = scoped_marker("scope", "attempt", "result", &result);
        let text = post_with_marker(&result, "h", &[], &marker).unwrap();
        let own = json!([
            {"body": text, "createdAt": NOW, "authorAssociation": "MEMBER", "viewerDidAuthor": true, "author": {"login": "desk"}},
            {"body": "/desk review", "createdAt": "2026-01-20T12:05:00Z", "authorAssociation": "MEMBER", "viewerDidAuthor": false, "author": {"login": "someone"}}
        ]);
        let home = tempfile::tempdir().unwrap();
        let answer = json!({"data": {"repository": {"pullRequest": raw(Value::Null, own)}}});
        std::fs::write(home.path().join("answer"), answer.to_string()).unwrap();
        let script = format!("[ $2 = graphql ] && exec cat answer\n{BROKEN}");
        gh(home.path(), &script).post(&pr, &text).await.unwrap();
        let calls = std::fs::read_to_string(home.path().join("calls")).unwrap();
        assert_eq!(
            calls
                .lines()
                .filter(|line| line.contains("reviews"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_scoped_post_readback_refuses_changed_inputs() {
        let pr = node(Value::Null, json!([])).pr;
        let mut result = outcome(Mark::ChangesNeeded);
        result.blocking.push((
            "REV A".to_owned(),
            Finding {
                file: "a.ts".to_owned(),
                line: 3,
                problem: "It breaks".to_owned(),
                failure: "A user sees it break".to_owned(),
                harm: Harm::Leak,
                normal_use: true,
            },
        ));
        let marker = scoped_marker("scope", "attempt", "result", &result);
        let text = post_with_marker(&result, "h", &[], &marker).unwrap();
        let home = tempfile::tempdir().unwrap();
        let mut changed = raw(Value::Null, json!([]));
        changed["body"] = json!("Changed while reviewing");
        let answer = json!({"data": {"repository": {"pullRequest": changed}}});
        std::fs::write(home.path().join("answer"), answer.to_string()).unwrap();
        let script = format!("[ $2 = graphql ] && exec cat answer\n{BROKEN}");
        let reason = gh(home.path(), &script).post(&pr, &text).await.unwrap_err();
        assert!(reason.contains("changed before publication"), "{reason}");
        let calls = std::fs::read_to_string(home.path().join("calls")).unwrap();
        assert_eq!(
            calls
                .lines()
                .filter(|line| line.contains("reviews"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_scoped_post_with_an_empty_readback_is_uncertain_and_not_resent() {
        let pr = node(Value::Null, json!([])).pr;
        let mut result = outcome(Mark::ChangesNeeded);
        result.blocking.push((
            "REV A".to_owned(),
            Finding {
                file: "a.ts".to_owned(),
                line: 3,
                problem: "It breaks".to_owned(),
                failure: "A user sees it break".to_owned(),
                harm: Harm::Leak,
                normal_use: true,
            },
        ));
        let marker = scoped_marker("scope", "attempt", "result", &result);
        let text = post_with_marker(&result, "h", &[], &marker).unwrap();
        let home = tempfile::tempdir().unwrap();
        let answer = json!({"data": {"repository": {"pullRequest": raw(Value::Null, json!([]))}}});
        std::fs::write(home.path().join("answer"), answer.to_string()).unwrap();
        let script =
            "[ $2 = graphql ] && exec cat answer\necho 'gh: Bad Gateway (HTTP 502)' >&2; exit 1\n"
                .to_owned();
        let outcome = gh(home.path(), &script)
            .post_once(&pr, &text)
            .await
            .unwrap();
        assert!(matches!(outcome, PostOutcome::Uncertain(_)), "{outcome:?}");
        let calls = std::fs::read_to_string(home.path().join("calls")).unwrap();
        assert_eq!(
            calls
                .lines()
                .filter(|line| line.contains("reviews"))
                .count(),
            1
        );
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
        asked.left_out.push(Specialist::Contracts);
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
            ask: Specialist::Security,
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
