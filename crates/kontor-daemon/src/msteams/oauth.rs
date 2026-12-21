//! Native public client. Only the daemon sees the code, verifier and token response.
use super::*;
use aws_lc_rs::rand::fill;
use axum::{Router, extract::Query, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use tokio::{net::TcpListener, sync::oneshot};
use url::Url;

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

pub(super) async fn sign_in(http: &reqwest::Client, account: &mut Account) -> Result<()> {
    let verifier = Zeroizing::new(random()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let nonce = random()?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| AUTH)?;
    let redirect = format!(
        "http://localhost:{}/",
        listener.local_addr().map_err(|_| AUTH)?.port()
    );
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
    let (tx, mut rx) = oneshot::channel();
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
    // Keep state and challenge off the process command line. A local browser
    // redirect hands the request to the fixed Microsoft authorization origin.
    let app = app.route(
        "/start",
        get(move || async move { axum::response::Redirect::to(url.as_str()) }),
    );
    let opened = tokio::process::Command::new("/usr/bin/open")
        .arg(format!("{redirect}start"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|_| AUTH)?;
    if !opened.success() {
        return Err(AUTH);
    }
    let mut server = std::pin::pin!(async move { axum::serve(listener, app).await });
    let code = tokio::select! {
        _ = &mut server => return Err(AUTH),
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

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    token_type: String,
    refresh_token: Option<String>,
    scope: String,
}

async fn exchange(
    http: &reqwest::Client,
    account: &mut Account,
    fields: &[(&str, &str)],
) -> Result<SecretString> {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &account.client)
        .append_pair("scope", SCOPE)
        .extend_pairs(fields.iter().copied())
        .finish();
    let response = http
        .post(authority(account, "token")?)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form)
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
    let tokens: Tokens = serde_json::from_slice(bytes).map_err(|_| AUTH)?;
    let access = SecretString::from(tokens.access_token);
    if !tokens.token_type.eq_ignore_ascii_case("Bearer")
        || access.expose_secret().is_empty()
        || !["Chat.Read", "ChatMessage.Send"]
            .iter()
            .all(|required| tokens.scope.split_whitespace().any(|s| s == *required))
    {
        return Err(AUTH);
    }
    if let Some(next) = tokens.refresh_token {
        if next.is_empty() {
            return Err(AUTH);
        }
        account.refresh.zeroize();
        account.refresh = next;
    }
    Ok(access)
}

#[cfg(test)]
mod tests {
    use super::*;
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
    }
}
