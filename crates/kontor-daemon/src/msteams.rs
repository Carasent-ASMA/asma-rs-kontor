//! Optional Microsoft Teams access for one local realm. No background polling.
mod graph;
mod oauth;
mod receipt;

use kontor_accounts::{
    KeychainBackend, KeychainFailure, KeychainTarget, KeychainWriter, SystemKeychain,
};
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
use zeroize::Zeroize;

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
    "Unconfirmed Teams operation. Check Teams or local connection and selected chats before any new request",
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

trait TeamsKeychain: Send + Sync {
    fn secret(&self, target: &KeychainTarget)
    -> std::result::Result<SecretString, KeychainFailure>;
    fn set_secret(
        &self,
        target: &KeychainTarget,
        secret: &SecretString,
    ) -> std::result::Result<(), KeychainFailure>;
    fn delete_secret(&self, target: &KeychainTarget) -> std::result::Result<(), KeychainFailure>;
}

impl<T: KeychainBackend + KeychainWriter> TeamsKeychain for T {
    fn secret(
        &self,
        target: &KeychainTarget,
    ) -> std::result::Result<SecretString, KeychainFailure> {
        KeychainBackend::secret(self, target)
    }

    fn set_secret(
        &self,
        target: &KeychainTarget,
        secret: &SecretString,
    ) -> std::result::Result<(), KeychainFailure> {
        KeychainWriter::set_secret(self, target, secret)
    }

    fn delete_secret(&self, target: &KeychainTarget) -> std::result::Result<(), KeychainFailure> {
        KeychainWriter::delete_secret(self, target)
    }
}

pub(super) struct Teams {
    root: PathBuf,
    realm: RealmId,
    serial: tokio::sync::Mutex<()>,
    keychain_lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    keychain: std::sync::Arc<dyn TeamsKeychain>,
}

impl Teams {
    pub(super) fn new(root: &Path, realm: RealmId) -> Self {
        Self::with_backend(root, realm, std::sync::Arc::new(SystemKeychain))
    }

    fn with_backend(
        root: &Path,
        realm: RealmId,
        keychain: std::sync::Arc<dyn TeamsKeychain>,
    ) -> Self {
        Self {
            root: root.into(),
            realm,
            serial: tokio::sync::Mutex::new(()),
            keychain_lock: Default::default(),
            keychain,
        }
    }

    fn target(&self) -> Result<KeychainTarget> {
        let path = self.root.canonicalize().map_err(|_| KEYCHAIN)?;
        Ok(KeychainTarget::new(
            format!(
                "kontor-msteams:{}:{}",
                self.realm,
                digest(path.as_os_str().as_encoded_bytes())
            ),
            "connection",
        ))
    }

    // An OS prompt can outlive its caller. Keep the exclusion guard in the
    // blocking task until the OS actually returns, even after cancellation.
    async fn with_keychain<T: Send + 'static>(
        &self,
        failure: Failure,
        work: impl FnOnce(&dyn TeamsKeychain, &KeychainTarget) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let target = self.target()?;
        let keychain = std::sync::Arc::clone(&self.keychain);
        let guard = self
            .keychain_lock
            .clone()
            .try_lock_owned()
            .map_err(|_| KEYCHAIN)?;
        let task = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            work(keychain.as_ref(), &target)
        });
        tokio::time::timeout(Duration::from_secs(20), task)
            .await
            .map_err(|_| failure)?
            .map_err(|_| failure)?
    }

    async fn load(&self) -> Result<Option<Account>> {
        self.with_keychain(KEYCHAIN, |keychain, target| match keychain.secret(target) {
            Ok(raw) => serde_json::from_str(raw.expose_secret())
                .map(Some)
                .map_err(|_| KEYCHAIN),
            Err(KeychainFailure::NotFound) => Ok(None),
            Err(KeychainFailure::Denied) => Err(DENIED),
            Err(KeychainFailure::Unavailable) => Err(KEYCHAIN),
            Err(_) => Err(KEYCHAIN),
        })
        .await
    }

    async fn save(&self, account: Option<&Account>) -> Result<()> {
        let data = account
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| KEYCHAIN)?
            .map(SecretString::from);
        self.with_keychain(UNCERTAIN, move |keychain, target| {
            match &data {
                Some(bytes) => {
                    keychain
                        .set_secret(target, bytes)
                        .map_err(|failure| match failure {
                            KeychainFailure::Denied => DENIED,
                            KeychainFailure::NotFound => UNCERTAIN,
                            KeychainFailure::Unavailable => UNCERTAIN,
                            _ => UNCERTAIN,
                        })?;
                    let check = keychain.secret(target).map_err(|failure| match failure {
                        KeychainFailure::Denied => DENIED,
                        KeychainFailure::NotFound => UNCERTAIN,
                        KeychainFailure::Unavailable => UNCERTAIN,
                        _ => UNCERTAIN,
                    })?;
                    if check.expose_secret() != bytes.expose_secret() {
                        return Err(UNCERTAIN);
                    }
                }
                None => {
                    match keychain.delete_secret(target) {
                        Ok(()) | Err(KeychainFailure::NotFound) => (),
                        Err(KeychainFailure::Denied) => return Err(DENIED),
                        Err(_) => return Err(UNCERTAIN),
                    }
                    match keychain.secret(target) {
                        Err(KeychainFailure::NotFound) => (),
                        Err(KeychainFailure::Denied) => return Err(DENIED),
                        Err(_) => return Err(UNCERTAIN),
                        Ok(_) => return Err(UNCERTAIN),
                    }
                }
            }
            Ok(())
        })
        .await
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
                send_once(&graph, id, &body.message, confirm).await
            }
            _ => Err(INVALID),
        }
    }
    async fn execute_with(
        &self,
        op: Operation,
        key: Option<&str>,
        perform: impl AsyncFnOnce(Operation) -> Result<Value>,
    ) -> Result<Value> {
        // One realm lock across refresh, revocation, confirmation and dispatch.
        let _guard = self.serial.try_lock().map_err(|_| {
            (
                ApiErrorCode::Unavailable,
                "Teams busy. Retry later and keep the original key for writes",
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
            return perform(op).await;
        }
        let receipt = match receipt::Receipt::begin(&self.root, key.ok_or(INVALID)?, &op)? {
            receipt::Begin::Replay(value) => return Ok(value),
            receipt::Begin::Fresh(receipt) => receipt,
        };
        let result = perform(op).await;
        receipt.finish(&result)?;
        result
    }
}

async fn send_once(
    graph: &graph::Graph<'_>,
    id: &str,
    message: &str,
    approve: impl AsyncFnOnce(&str) -> Result<()>,
) -> Result<Value> {
    let destination = graph.destination(id).await?;
    approve(&format!(
        "Send once as the connected Teams user?\n{}\n\nMessage (plain text):\n{}",
        destination, message
    ))
    .await?;
    graph.send(id, message).await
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
    run_script(SCRIPT, body, Duration::from_secs(100)).await
}

async fn run_script(script: &'static str, body: &str, limit: Duration) -> Result<()> {
    tokio::time::timeout(limit, async {
        let mut child = tokio::process::Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript", "-e", script])
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| DENIED)?;
        let mut input = child.stdin.take().ok_or(DENIED)?;
        input.write_all(body.as_bytes()).await.map_err(|_| DENIED)?;
        drop(input);
        let status = child.wait().await.map_err(|_| DENIED)?;
        if !status.success() {
            return Err(DENIED);
        }
        Ok(())
    })
    .await
    .map_err(|_| DENIED)?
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
        self.execute_with(op, key, |op| self.run(op)).await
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
    #[tokio::test]
    async fn msteams_intent_precedes_confirmation_and_replays_no_external_effect() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let dir = tempfile::tempdir().unwrap();
        let teams = Teams::new(dir.path(), RealmId::generate());
        let mock = MockServer::start().await;
        let http = reqwest::Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .build()
            .unwrap();
        let graph = graph::Graph {
            http: &http,
            access: SecretString::from("synthetic"),
            mock: Some(&mock),
        };
        for (route, body) in [
            (
                "/v1.0/chats/demo",
                json!({"chatType":"oneOnOne","id":"demo"}),
            ),
            (
                "/v1.0/chats/demo/members",
                json!({"value":[{"displayName":"Test recipient"}]}),
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .expect(2)
                .mount(&mock)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/v1.0/chats/demo/messages"))
            .respond_with(ResponseTemplate::new(503))
            .expect(1)
            .mount(&mock)
            .await;
        let op = || {
            Operation::Send(kontor_api::msteams::SendMessage {
                chat: "selected".into(),
                message: "message text".into(),
            })
        };
        for (key, decision) in [("decline", Err(DENIED)), ("approve", Ok(()))] {
            let first = teams
                .execute_with(op(), Some(key), async |_: Operation| {
                    send_once(&graph, "demo", "message text", async |prompt: &str| {
                        assert!(
                            prompt.contains("Test recipient") && prompt.ends_with("message text")
                        );
                        assert!(matches!(
                            receipt::Receipt::begin(dir.path(), key, &op()),
                            Err(UNCERTAIN)
                        ));
                        decision
                    })
                    .await
                })
                .await;
            let replay = teams
                .execute_with(op(), Some(key), async |_: Operation| {
                    panic!("replayed effect")
                })
                .await;
            if decision.is_ok() {
                assert_eq!(first, Err(UNCERTAIN));
                assert_eq!(replay, Err(UNCERTAIN));
            } else {
                assert_eq!(first, Err(DENIED));
                assert!(matches!(replay, Err((ApiErrorCode::Forbidden, _))));
            }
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
    #[derive(Default)]
    struct FakeKeychain {
        stored: std::sync::Mutex<BTreeMap<String, SecretString>>,
        failure: Option<KeychainFailure>,
    }

    impl KeychainBackend for FakeKeychain {
        fn secret(
            &self,
            target: &KeychainTarget,
        ) -> std::result::Result<SecretString, KeychainFailure> {
            if let Some(failure) = self.failure {
                return Err(failure);
            }
            self.stored
                .lock()
                .unwrap()
                .get(target.service())
                .cloned()
                .ok_or(KeychainFailure::NotFound)
        }
    }

    impl KeychainWriter for FakeKeychain {
        fn set_secret(
            &self,
            target: &KeychainTarget,
            secret: &SecretString,
        ) -> std::result::Result<(), KeychainFailure> {
            if let Some(failure) = self.failure {
                return Err(failure);
            }
            self.stored
                .lock()
                .unwrap()
                .insert(target.service().to_owned(), secret.clone());
            Ok(())
        }

        fn delete_secret(
            &self,
            target: &KeychainTarget,
        ) -> std::result::Result<(), KeychainFailure> {
            if let Some(failure) = self.failure {
                return Err(failure);
            }
            self.stored.lock().unwrap().remove(target.service());
            Ok(())
        }
    }

    #[tokio::test]
    async fn msteams_keychain_roundtrips_and_maps_backend_failures() {
        let dir = tempfile::tempdir().unwrap();
        let realm = RealmId::generate();
        let fake = std::sync::Arc::new(FakeKeychain::default());
        let teams = Teams::with_backend(dir.path(), realm, fake);
        let mut account = empty();
        account.refresh = "synthetic-refresh".into();
        teams.save(Some(&account)).await.unwrap();
        let loaded = teams.load().await.unwrap().unwrap();
        assert_eq!(loaded.tenant, account.tenant);
        assert_eq!(loaded.client, account.client);
        assert_eq!(loaded.refresh, "synthetic-refresh");
        teams.save(None).await.unwrap();
        assert!(teams.load().await.unwrap().is_none());

        for (failure, expected) in [
            (KeychainFailure::Denied, DENIED),
            (KeychainFailure::Unavailable, KEYCHAIN),
        ] {
            let broken = std::sync::Arc::new(FakeKeychain {
                failure: Some(failure),
                ..Default::default()
            });
            let teams = Teams::with_backend(dir.path(), realm, broken);
            assert_eq!(teams.load().await.err(), Some(expected));
        }
        let denied = std::sync::Arc::new(FakeKeychain {
            failure: Some(KeychainFailure::Denied),
            ..Default::default()
        });
        let teams = Teams::with_backend(dir.path(), realm, denied);
        assert_eq!(teams.save(Some(&account)).await, Err(DENIED));
    }

    #[test]
    fn msteams_rejects_misleading_or_oversized_confirmation() {
        for text in [
            "",
            "   ",
            "abc\u{202e}def",
            "hi\0",
            "hello\u{e0041}",
            "a\u{e0100}",
            "a\u{fe0f}",
            "x\u{ad}",
            "x\u{034f}",
            "x\u{3164}",
            "x\u{2061}",
            "x\u{180e}",
            "x\u{0600}",
            "x\u{2800}",
            &"x".repeat(601),
        ] {
            assert_eq!(validate_message(text), Err(INVALID));
        }
        assert!(validate_message("First line\nSecond line").is_ok());
    }
}
