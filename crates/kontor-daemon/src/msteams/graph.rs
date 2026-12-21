//! Fixed Graph routes. Never follow redirects, next links or URLs from messages.
use super::*;
use url::Url;

pub(super) async fn bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if chunk.len() > limit - bytes.len() {
            return Err(NETWORK);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn url(chat: Option<&str>, messages: bool) -> Result<Url> {
    let mut url = Url::parse("https://graph.microsoft.com/v1.0/").map_err(|_| INVALID)?;
    {
        let mut path = url.path_segments_mut().map_err(|_| INVALID)?;
        path.pop_if_empty();
        if let Some(chat) = chat {
            if chat.is_empty()
                || chat.len() > 512
                || !chat
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b":@._-+".contains(&c))
                || matches!(chat, "." | "..")
            {
                return Err(INVALID);
            }
            path.push("chats").push(chat);
            if messages {
                path.push("messages");
            }
        } else {
            path.push("me").push("chats");
        }
    }
    Ok(url)
}

pub(super) struct Graph<'a> {
    pub http: &'a reqwest::Client,
    pub access: SecretString,
    #[cfg(test)]
    pub mock: Option<&'a wiremock::MockServer>,
}

fn safe_label(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| visible(*c) && !c.is_control())
        .take(90)
        .collect()
}

pub(super) fn visible(c: char) -> bool {
    use icu_properties::{
        CodePointMapData, CodePointSetData,
        props::{DefaultIgnorableCodePoint, GeneralCategory as Category},
    };
    // Only ordinary spaces and LF can be whitespace in an approval. This
    // also excludes invisible tags, selectors, bidi overrides and fillers.
    if matches!(c, ' ' | '\n') {
        return true;
    }
    !c.is_whitespace()
        && c != '\u{2800}'
        && !CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
        && !matches!(
            CodePointMapData::<Category>::new().get(c),
            Category::Control | Category::Format | Category::PrivateUse | Category::Unassigned
        )
}

fn summary(chat: &Value) -> Result<Value> {
    if !matches!(chat["chatType"].as_str(), Some("oneOnOne" | "group")) {
        return Err(INVALID);
    }
    let id = chat["id"].as_str().ok_or(NETWORK)?;
    url(Some(id), false)?;
    let names: Vec<_> = chat["members"]
        .as_array()
        .into_iter()
        .flatten()
        .take(6)
        .map(|m| safe_label(&m["displayName"]))
        .collect();
    Ok(
        json!({"chat_id":id,"kind":chat["chatType"],"topic":safe_label(&chat["topic"]),"member_sample":names}),
    )
}

fn project_messages(body: &Value) -> Result<Value> {
    let messages: Vec<_> = body["value"]
        .as_array()
        .ok_or(NETWORK)?
        .iter()
        .take(20)
        .map(|row| {
            let text = row["body"]["content"].as_str().unwrap_or("");
            json!({"id":safe_label(&row["id"]),"time":safe_label(&row["createdDateTime"]),
        "sender":safe_label(&row["from"]["user"]["displayName"]),
        "type":safe_label(&row["body"]["contentType"]),
        "untrusted_content":text.chars().take(4000).collect::<String>(),
        "truncated":text.chars().nth(4000).is_some()})
        })
        .collect();
    Ok(json!({"messages":messages}))
}

impl Graph<'_> {
    fn endpoint(&self, url: Url) -> Result<Url> {
        #[cfg(test)]
        if let Some(mock) = self.mock {
            let mut local = Url::parse(&mock.uri()).map_err(|_| INVALID)?;
            local.set_path(url.path());
            local.set_query(url.query());
            return Ok(local);
        }
        Ok(url)
    }

    async fn get(&self, url: Url) -> Result<Value> {
        let response = self
            .http
            .get(self.endpoint(url)?)
            .bearer_auth(self.access.expose_secret())
            .send()
            .await
            .map_err(|_| NETWORK)?;
        if !response.status().is_success() {
            return Err(NETWORK);
        }
        serde_json::from_slice(&bounded(response, 2_097_152).await?).map_err(|_| NETWORK)
    }

    pub(super) async fn discover(&self) -> Result<Value> {
        let mut endpoint = url(None, false)?;
        endpoint
            .query_pairs_mut()
            .append_pair("$top", "50")
            .append_pair("$expand", "members")
            .append_pair("$orderby", "lastMessagePreview/createdDateTime desc");
        let body = self.get(endpoint).await?;
        let entries: Vec<_> = body["value"]
            .as_array()
            .ok_or(NETWORK)?
            .iter()
            .take(50)
            .filter_map(|c| summary(c).ok())
            .collect();
        Ok(json!({"recent":entries,"more":body.get("@odata.nextLink").is_some()}))
    }

    pub(super) async fn destination(&self, id: &str) -> Result<String> {
        let mut endpoint = url(Some(id), false)?;
        // The single-chat Graph endpoint does not support $expand.
        let mut body = self.get(endpoint.clone()).await?;
        if body["id"] != id {
            return Err(INVALID);
        }
        endpoint
            .path_segments_mut()
            .map_err(|_| INVALID)?
            .push("members");
        let mut members = self.get(endpoint).await?;
        if !members["value"].is_array() {
            return Err(NETWORK);
        }
        body["members"] = members["value"].take();
        let view = summary(&body)?;
        let sample = view["member_sample"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(", ");
        if sample.is_empty() {
            return Err(NETWORK);
        }
        Ok(format!(
            "{} · {}\nMember sample: {}\nID: {}",
            safe_label(&view["kind"]),
            safe_label(&view["topic"]),
            sample,
            id
        ))
    }

    pub(super) async fn read(&self, id: &str) -> Result<Value> {
        let mut endpoint = url(Some(id), true)?;
        endpoint.query_pairs_mut().append_pair("$top", "20");
        project_messages(&self.get(endpoint).await?)
    }

    pub(super) async fn send(&self, id: &str, message: &str) -> Result<Value> {
        let response = self
            .http
            .post(self.endpoint(url(Some(id), true)?)?)
            .bearer_auth(self.access.expose_secret())
            .json(&json!({"body":{"contentType":"text","content":message}}))
            .send()
            .await
            .map_err(|_| UNCERTAIN)?;
        if response.status() != reqwest::StatusCode::CREATED {
            return Err(UNCERTAIN);
        }
        let body: Value =
            serde_json::from_slice(&bounded(response, 65536).await.map_err(|_| UNCERTAIN)?)
                .map_err(|_| UNCERTAIN)?;
        let message_id = body["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or(UNCERTAIN)?;
        Ok(json!({"status":"sent","message_id":message_id}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn msteams_rejects_untrusted_display_controls() {
        assert_eq!(
            safe_label(&json!("hello\n\u{e0041}\u{202e}\u{ad}\u{fe0f}world")),
            "helloworld"
        );
    }

    #[tokio::test]
    async fn msteams_bounded_stops_at_the_limit() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
        let mock = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("abcd"))
            .mount(&mock)
            .await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = || http.get(mock.uri()).send();
        assert_eq!(
            bounded(response().await.unwrap(), 4).await.unwrap(),
            b"abcd"
        );
        assert_eq!(bounded(response().await.unwrap(), 3).await, Err(NETWORK));
    }

    #[tokio::test]
    async fn msteams_destination_uses_supported_chat_and_member_routes() {
        use wiremock::{
            Mock, MockServer, Request, ResponseTemplate,
            matchers::{method, path},
        };
        let mock = MockServer::start().await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let graph = Graph {
            http: &http,
            access: SecretString::from("synthetic"),
            mock: Some(&mock),
        };
        Mock::given(method("GET"))
            .and(path("/v1.0/chats/19:demo"))
            .and(|r: &Request| r.url.query().is_none())
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"id":"19:demo","chatType":"oneOnOne"})),
            )
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1.0/chats/19:demo/members"))
            .and(|r: &Request| r.url.query().is_none())
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"value":[{"displayName":"Test Recipient"}]})),
            )
            .expect(1)
            .mount(&mock)
            .await;
        let text = graph.destination("19:demo").await.unwrap();
        assert!(text.contains("Test Recipient"));
        assert!(text.ends_with("ID: 19:demo"));
    }

    #[tokio::test]
    async fn msteams_graph_sends_once_and_projects_bounded_readback() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{body_json, method, path, query_param},
        };
        let mock = MockServer::start().await;
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .unwrap();
        let graph = Graph {
            http: &http,
            access: SecretString::from("synthetic"),
            mock: Some(&mock),
        };
        let uri = "/v1.0/chats/19:example@thread.v2/messages";
        Mock::given(method("GET"))
            .and(path(uri))
            .and(query_param("$top", "20"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"value":[{"body":{"content":"test"}}]})),
            )
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path(uri))
            .and(body_json(
                json!({"body":{"contentType":"text","content":"hello"}}),
            ))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(json!({"id":"42","private":"omitted"})),
            )
            .expect(1)
            .mount(&mock)
            .await;
        let id = "19:example@thread.v2";
        assert_eq!(
            graph.read(id).await.unwrap()["messages"][0]["untrusted_content"],
            "test"
        );
        assert_eq!(
            graph.send(id, "hello").await.unwrap(),
            json!({"message_id":"42","status":"sent"})
        );
        Mock::given(method("POST"))
            .and(path(uri))
            .respond_with(ResponseTemplate::new(503).set_body_string("do not disclose"))
            .expect(1)
            .mount(&mock)
            .await;
        assert_eq!(graph.send(id, "retry forbidden").await, Err(UNCERTAIN));
    }

    #[test]
    fn msteams_paths_cannot_become_graph_queries() {
        for s in [
            "..",
            "/users",
            "https://example.org",
            "id?x=y",
            "%2f",
            "id#",
            "",
        ] {
            assert!(url(Some(s), true).is_err())
        }
        assert_eq!(
            url(Some("19:test@thread.v2"), true).unwrap().as_str(),
            "https://graph.microsoft.com/v1.0/chats/19:test@thread.v2/messages"
        );
        assert!(summary(&json!({"chatType":"meeting","id":"meeting"})).is_err());
    }
    #[test]
    fn msteams_projection_drops_attachments_and_bounds_untrusted_content() {
        let message = json!({"body":{"content":"x".repeat(4001)},"attachments":["private"],"from":{"user":{"id":"hidden"}}});
        let result = project_messages(&json!({"value":vec![message;21]})).unwrap();
        assert_eq!(result["messages"].as_array().unwrap().len(), 20);
        assert_eq!(result["messages"][0]["truncated"], true);
        assert!(!result.to_string().contains("private"));
        assert!(!result.to_string().contains("hidden"));
    }
}
