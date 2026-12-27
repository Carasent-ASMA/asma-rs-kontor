//! Native public client. Only the daemon sees the code, verifier and token response.
use super::*;
use aws_lc_rs::rand::fill;
use axum::{Router, extract::Query, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use tokio::{net::TcpListener, sync::oneshot};
use url::Url;
use zeroize::Zeroizing;

const SCOPE: &str = "offline_access https://graph.microsoft.com/Chat.Read https://graph.microsoft.com/ChatMessage.Send";
const AUTH: Failure = (
    ApiErrorCode::Unavailable,
    "Microsoft sign-in is required or consent was denied",
);
const TIMEOUT: Duration = Duration::from_secs(180);

pub(super) fn random() -> Result<String> {
    let mut bytes = [0; 32];
    fill(&mut bytes).map_err(|_| AUTH)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn authority(account: &Account, action: &str) -> Result<Url> {
    // Parse again after Keychain load. No caller can supply a hostname.
    let tenant = uuid::Uuid::parse_str(&account.tenant).map_err(|_| INVALID)?;
    uuid::Uuid::parse_str(&account.client).map_err(|_| INVALID)?;
    Url::parse(&format!(
        "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/{action}"
    ))
    .map_err(|_| INVALID)
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
}

fn callback_router(nonce: String) -> (Router, oneshot::Receiver<Option<Zeroizing<String>>>) {
    let (tx, rx) = oneshot::channel();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let app = Router::new().route(
        "/",
        get(move |Query(reply): Query<Callback>| {
            let tx = tx.clone();
            let matches = reply.state == nonce;
            async move {
                if !matches {
                    return "Unrecognized sign-in request.";
                }
                if let Ok(mut tx) = tx.lock()
                    && let Some(sender) = tx.take()
                {
                    let _ = sender.send(reply.code.map(Zeroizing::new));
                }
                "Return to Kontor to check sign-in. You can close this page."
            }
        }),
    );
    (app, rx)
}

fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub(super) async fn sign_in(http: &reqwest::Client, account: &mut Account) -> Result<()> {
    let verifier = Zeroizing::new(random()?);
    let challenge = pkce_challenge(&verifier);
    let nonce = random()?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| AUTH)?;
    // localhost may resolve to either family. Own both loopback sockets
    // before opening the browser, or abort without starting a sign-in.
    let port = listener.local_addr().map_err(|_| AUTH)?.port();
    let ipv6 = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port))
        .await
        .map_err(|_| AUTH)?;
    let redirect = format!("http://localhost:{port}/");
    let mut url = authority(account, "authorize")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", account.client.as_str()),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        ("response_mode", "query"),
        ("scope", SCOPE),
        ("state", &nonce),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("prompt", "select_account"),
    ]);
    let (app, mut rx) = callback_router(nonce);
    // Give the full URL only to the system browser via stdin. There is no
    // public loopback endpoint disclosing the state or PKCE challenge.
    const OPEN_BROWSER: &str = r#"
ObjC.import('AppKit')
const data=$.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile
const text=$.NSString.alloc.initWithDataEncoding(data,$.NSUTF8StringEncoding)
if(!$.NSWorkspace.sharedWorkspace.openURL($.NSURL.URLWithString(text))) throw Error('browser unavailable')
"#;
    run_script(OPEN_BROWSER, url.as_str(), Duration::from_secs(10))
        .await
        .map_err(|_| AUTH)?;
    let v6app = app.clone();
    let code = tokio::select! {
        _ = axum::serve(listener,app) => return Err(AUTH),
        _ = axum::serve(ipv6,v6app) => return Err(AUTH),
        _ = tokio::time::sleep(TIMEOUT) => return Err(AUTH),
        c = &mut rx => c.map_err(|_|AUTH)?.ok_or(AUTH)?,
    };
    let _ = exchange(
        http,
        account,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ],
    )
    .await?;
    if account.refresh.is_empty() {
        return Err(AUTH);
    }
    Ok(())
}

pub(super) async fn refresh(http: &reqwest::Client, account: &mut Account) -> Result<SecretString> {
    let previous = Zeroizing::new(account.refresh.clone());
    exchange(
        http,
        account,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &previous),
        ],
    )
    .await
}

fn zeroizing_string<'de, D>(deserializer: D) -> std::result::Result<Zeroizing<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Zeroizing::new)
}

fn optional_zeroizing_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Zeroizing<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(|value| value.map(Zeroizing::new))
}

#[derive(Deserialize)]
struct Tokens {
    #[serde(deserialize_with = "zeroizing_string")]
    access_token: Zeroizing<String>,
    token_type: String,
    #[serde(default, deserialize_with = "optional_zeroizing_string")]
    refresh_token: Option<Zeroizing<String>>,
    scope: String,
}

async fn exchange(
    http: &reqwest::Client,
    account: &mut Account,
    fields: &[(&str, &str)],
) -> Result<SecretString> {
    let form = Zeroizing::new(
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &account.client)
            .append_pair("scope", SCOPE)
            .extend_pairs(fields.iter().copied())
            .finish(),
    );
    let response = http
        .post(authority(account, "token")?)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form.as_bytes().to_vec())
        .send()
        .await
        .map_err(|_| NETWORK)?;
    if !response.status().is_success() {
        return Err(AUTH);
    }
    let bytes = Zeroizing::new(graph::bounded(response, 65536).await?);
    accept(account, &bytes)
}

fn accept(account: &mut Account, bytes: &[u8]) -> Result<SecretString> {
    let mut tokens: Tokens = serde_json::from_slice(bytes).map_err(|_| AUTH)?;
    let access = SecretString::from(std::mem::take(&mut *tokens.access_token));
    if !tokens.token_type.eq_ignore_ascii_case("Bearer")
        || access.expose_secret().is_empty()
        || !["Chat.Read", "ChatMessage.Send"].iter().all(|required| {
            tokens
                .scope
                .split_whitespace()
                .any(|s| s.strip_prefix("https://graph.microsoft.com/").unwrap_or(s) == *required)
        })
    {
        return Err(AUTH);
    }
    if let Some(mut next) = tokens.refresh_token {
        if next.is_empty() {
            return Err(AUTH);
        }
        account.refresh.zeroize();
        account.refresh = std::mem::take(&mut *next);
    }
    Ok(access)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn msteams_only_matching_callback_consumes_the_sign_in() {
        let (app, mut rx) = callback_router("expected".into());
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        for path in ["start", "?state=other&code=ignored", "?code=ignored"] {
            let reply = http
                .get(format!("http://{address}/{path}"))
                .send()
                .await
                .unwrap();
            assert!(reply.headers().get("location").is_none());
            assert!(matches!(
                rx.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
        http.get(format!("http://{address}/?state=expected&code=accepted"))
            .send()
            .await
            .unwrap();
        assert_eq!(rx.try_recv().unwrap().unwrap().as_str(), "accepted");
        task.abort();
    }

    #[test]
    fn msteams_pkce_matches_rfc7636_appendix_b() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn msteams_renewal_requires_both_scopes_and_rotates_only_on_success() {
        let mut a = Account {
            tenant: "invalid/host".into(),
            client: String::new(),
            refresh: "first".into(),
            selected: BTreeMap::new(),
        };
        assert!(authority(&a, "token").is_err());
        let response = |scope: &str| {
            serde_json::to_vec(&json!({"scope":scope,"access_token":"synthetic","refresh_token":"next","token_type":"Bearer"})).unwrap()
        };
        assert!(accept(&mut a, &response("Chat.Read")).is_err());
        assert!(accept(&mut a, &response("ChatMessage.Send")).is_err());
        assert_eq!(a.refresh, "first");
        assert!(accept(&mut a, &response("Chat.Read ChatMessage.Send")).is_ok());
        assert_eq!(a.refresh, "next");
        assert!(accept(&mut a, &response(SCOPE)).is_ok());
        assert!(
            accept(
                &mut a,
                &response("https://untrusted.invalid/Chat.Read ChatMessage.Send")
            )
            .is_err()
        );
    }
}
