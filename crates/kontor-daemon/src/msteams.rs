//! Optional Microsoft Teams access for one local realm. No background polling.
mod graph;
mod oauth;
mod receipt;

use kontor_api::{
    error::ApiErrorCode,
    msteams::{Connector, Operation},
};
use kontor_core::id::RealmId;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use zeroize::{Zeroize, Zeroizing};

type Failure = (ApiErrorCode, &'static str);
type Result<T> = std::result::Result<T, Failure>;
const INVALID: Failure = (ApiErrorCode::InvalidRequest, "Invalid Teams request");
const NETWORK: Failure = (
    ApiErrorCode::Unavailable,
    "Microsoft Graph unavailable or access refused",
);
const KEYCHAIN: Failure = (
    ApiErrorCode::Unavailable,
    "Teams Keychain unavailable or inconsistent",
);
const DENIED: Failure = (
    ApiErrorCode::Forbidden,
    "Teams access denied or confirmation declined",
);
const UNCERTAIN: Failure = (
    ApiErrorCode::Unavailable,
    "Unconfirmed Teams operation. Check the original result in Teams before any new request",
);

fn digest(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

#[derive(Serialize, Deserialize)]
struct Selection {
    id: String,
    label: String,
}

#[derive(Serialize, Deserialize)]
struct Account {
    tenant: String,
    client: String,
    refresh: String,
    selected: BTreeMap<String, Selection>,
}
impl Drop for Account {
    fn drop(&mut self) {
        self.refresh.zeroize()
    }
}
impl Account {
    fn resolve(&self, handle: &str) -> Result<&str> {
        self.selected
            .get(handle)
            .map(|s| s.id.as_str())
            .ok_or(DENIED)
    }
    fn grant(&mut self, id: String, label: String) -> Result<String> {
        if let Some((handle, _)) = self.selected.iter().find(|(_, value)| value.id == id) {
            return Ok(handle.clone());
        }
        if self.selected.len() >= 32 {
            return Err(INVALID);
        }
        // A new connection or re-grant must never revive a previous handle.
        let handle = format!("chat-{}", uuid::Uuid::now_v7().simple());
        self.selected
            .insert(handle.clone(), Selection { id, label });
        Ok(handle)
    }
}

pub(super) struct Teams {
    root: PathBuf,
    realm: RealmId,
    serial: tokio::sync::Mutex<()>,
}

impl Teams {
    pub(super) fn new(root: &Path, realm: RealmId) -> Self {
        Self {
            root: root.into(),
            realm,
            serial: tokio::sync::Mutex::new(()),
        }
    }

    fn service(&self) -> Result<String> {
        let path = self.root.canonicalize().map_err(|_| KEYCHAIN)?;
        Ok(format!(
            "kontor-msteams:{}:{}",
            self.realm,
            digest(path.as_os_str().as_encoded_bytes())
        ))
    }

    // Use the in-process OS API: do not grant a generic shell utility access.
    async fn load(&self) -> Result<Option<Account>> {
        let service = self.service()?;
        tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(&service, "connection").map_err(|_| KEYCHAIN)?;
            match entry.get_secret() {
                Ok(raw) => serde_json::from_slice(&Zeroizing::new(raw))
                    .map(Some)
                    .map_err(|_| KEYCHAIN),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(_) => Err(KEYCHAIN),
            }
        })
        .await
        .map_err(|_| KEYCHAIN)?
    }

    async fn save(&self, account: Option<&Account>) -> Result<()> {
        let service = self.service()?;
        let data = account
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|_| KEYCHAIN)?
            .map(Zeroizing::new);
        tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(&service, "connection").map_err(|_| KEYCHAIN)?;
            match data {
                Some(bytes) => {
                    entry.set_secret(&bytes).map_err(|_| KEYCHAIN)?;
                    let check = Zeroizing::new(entry.get_secret().map_err(|_| KEYCHAIN)?);
                    if *check != *bytes {
                        return Err(KEYCHAIN);
                    }
                }
                None => {
                    match entry.delete_credential() {
                        Ok(()) | Err(keyring::Error::NoEntry) => (),
                        Err(_) => return Err(KEYCHAIN),
                    }
                    if !matches!(entry.get_secret(), Err(keyring::Error::NoEntry)) {
                        return Err(KEYCHAIN);
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| KEYCHAIN)?
    }

    async fn run(&self, op: Operation) -> Result<Value> {
        if matches!(op, Operation::Disconnect) {
            self.save(None).await?;
            return Ok(json!({"status":"disconnected"}));
        }
        let cached = self.load().await?;
        if matches!(op, Operation::Status) {
            return Ok(
                json!({"configured":cached.is_some(),"selected":cached.as_ref().map_or(0, |a|a.selected.len())}),
            );
        }
        let http = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(25))
            .build()
            .map_err(|_| NETWORK)?;
        if let Operation::Connect(setup) = op {
            if cached.is_some() {
                return Err((
                    ApiErrorCode::RevisionConflict,
                    "Disconnect the current Microsoft account first",
                ));
            }
            let mut account = Account {
                tenant: setup.tenant,
                client: setup.client,
                refresh: String::new(),
                selected: BTreeMap::new(),
            };
            oauth::sign_in(&http, &mut account).await?;
            self.save(Some(&account)).await?;
            return Ok(json!({"status":"connected","selected":0}));
        }
        let mut account =
            cached.ok_or((ApiErrorCode::Unavailable, "Microsoft Teams disconnected"))?;
        match &op {
            Operation::Chats => {
                return Ok(
                    json!({"chats":account.selected.iter().map(|(chat,s)| json!({"chat":chat,"label_at_selection":s.label})).collect::<Vec<_>>()}),
                );
            }
            Operation::Remove(remove) => {
                account.selected.remove(&remove.chat).ok_or(DENIED)?;
                self.save(Some(&account)).await?;
                return Ok(json!({"status":"removed"}));
            }
            Operation::Read(chat) => {
                account.resolve(chat)?;
            }
            Operation::Send(body) => {
                account.resolve(&body.chat)?;
                validate_message(&body.message)?;
            }
            _ => (),
        }
        let access = oauth::refresh(&http, &mut account).await?;
        self.save(Some(&account)).await?;
        let graph = graph::Graph {
            http: &http,
            access,
            #[cfg(test)]
            mock: None,
        };
        match op {
            Operation::Discover => graph.discover().await,
            Operation::Select(select) => {
                let destination = graph.destination(&select.chat_id).await?;
                confirm(&format!("Allow operators in Kontor realm {} to read this chat and propose messages?\n\n{}",self.realm,destination)).await?;
                let label = destination
                    .split("\nID: ")
                    .next()
                    .ok_or(INVALID)?
                    .to_owned();
                let handle = account.grant(select.chat_id, label)?;
                self.save(Some(&account)).await?;
                Ok(json!({"chat":handle}))
            }
            Operation::Read(chat) => graph.read(account.resolve(&chat)?).await,
            Operation::Send(body) => {
                let id = account.resolve(&body.chat)?;
                let destination = graph.destination(id).await?;
                confirm(&format!(
                    "Send once as the connected Teams user?\n{}\n\nMessage (plain text):\n{}",
                    destination, body.message
                ))
                .await?;
                graph.send(id, &body.message).await
            }
            _ => Err(INVALID),
        }
    }
}

fn validate_message(text: &str) -> Result<()> {
    if text.trim().is_empty()
        || text.len() > 600
        || text.lines().count() > 8
        || !text.chars().all(graph::visible)
    {
        return Err(INVALID);
    }
    Ok(())
}

// Pass data over stdin. The script, buttons and title are constants. No
// destination or message content is ever code, an argument or a log line.
async fn confirm(body: &str) -> Result<()> {
    const SCRIPT: &str = r#"
ObjC.import('Foundation')
const app=Application.currentApplication()
app.includeStandardAdditions=true
const data=$.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile
const text=ObjC.unwrap($.NSString.alloc.initWithDataEncoding(data,$.NSUTF8StringEncoding))
const answer=app.displayDialog(text,{withTitle:'Kontor · Microsoft Teams',buttons:['Cancel','Approve once'],defaultButton:'Cancel',cancelButton:'Cancel',givingUpAfter:90})
if(answer.gaveUp || answer.buttonReturned!=='Approve once') throw Error('refused')
"#;
    let mut child = tokio::process::Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", SCRIPT])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| DENIED)?;
    let mut input = child.stdin.take().ok_or(DENIED)?;
    input.write_all(body.as_bytes()).await.map_err(|_| DENIED)?;
    drop(input);
    let status = tokio::time::timeout(Duration::from_secs(100), child.wait())
        .await
        .map_err(|_| DENIED)?
        .map_err(|_| DENIED)?;
    if !status.success() {
        return Err(DENIED);
    }
    Ok(())
}

#[async_trait::async_trait]
impl Connector for Teams {
    async fn execute(&self, op: Operation, key: Option<&str>) -> Result<Value> {
        if !cfg!(target_os = "macos") {
            return Err((
                ApiErrorCode::UnsupportedCapability,
                "Microsoft Teams currently requires macOS",
            ));
        }
        // One realm lock across refresh, revocation, confirmation and dispatch.
        let _guard = self.serial.try_lock().map_err(|_| {
            (
                ApiErrorCode::Unavailable,
                "Teams busy, retry with the same key",
            )
        })?;
        let write = matches!(
            op,
            Operation::Connect(_)
                | Operation::Select(_)
                | Operation::Remove(_)
                | Operation::Disconnect
                | Operation::Send(_)
        );
        if !write {
            return self.run(op).await;
        }
        let receipt = match receipt::Receipt::begin(&self.root, key.ok_or(INVALID)?, &op)? {
            receipt::Begin::Replay(value) => return Ok(value),
            receipt::Begin::Fresh(receipt) => receipt,
        };
        let result = self.run(op).await;
        receipt.finish(&result)?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty() -> Account {
        Account {
            tenant: String::new(),
            client: String::new(),
            refresh: String::new(),
            selected: BTreeMap::new(),
        }
    }
    #[test]
    fn msteams_revocation_and_account_change_fence_old_handles() {
        let mut first = empty();
        let mut other = empty();
        let handle = first.grant("id".into(), "sample".into()).unwrap();
        assert_eq!(first.resolve(&handle).unwrap(), "id");
        assert_eq!(first.resolve("id"), Err(DENIED));
        assert_ne!(handle, other.grant("id".into(), "sample".into()).unwrap());
        assert_eq!(other.resolve(&handle), Err(DENIED));
        first.selected.remove(&handle);
        assert_ne!(first.grant("id".into(), "sample".into()).unwrap(), handle);
        assert_eq!(first.resolve(&handle), Err(DENIED));
    }
    #[test]
    fn msteams_rejects_misleading_or_oversized_confirmation() {
        for text in ["", "   ", "abc\u{202e}def", "hi\0", &"x".repeat(601)] {
            assert_eq!(validate_message(text), Err(INVALID));
        }
        assert!(validate_message("First line\nSecond line").is_ok());
    }
}
