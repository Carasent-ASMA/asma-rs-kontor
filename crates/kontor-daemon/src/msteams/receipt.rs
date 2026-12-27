//! Receipt journal for the external connector only. It holds neither message
//! bodies nor OAuth state. Commit the single-use intent before any effect.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use zeroize::Zeroizing;

pub(super) enum Begin {
    Fresh(Receipt),
    Replay(Value),
}
pub(super) struct Receipt {
    db: Connection,
    key: String,
}
const STORE: Failure = (
    ApiErrorCode::Unavailable,
    "Teams receipt storage unavailable. Check the original operation before proceeding",
);

impl Receipt {
    pub(super) fn begin(root: &Path, key: &str, op: &Operation) -> Result<Begin> {
        let path = root.join("msteams-receipts.sqlite3");
        if path.is_symlink() {
            return Err(STORE);
        }
        let db = Connection::open(path).map_err(|_| STORE)?;
        db.execute_batch(
            "PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS receipts(
            request_key TEXT PRIMARY KEY, digest TEXT NOT NULL, operation TEXT NOT NULL,
            created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, outcome TEXT);",
        )
        .map_err(|_| STORE)?;
        let key = digest(key.as_bytes());
        let raw = Zeroizing::new(serde_json::to_vec(op).map_err(|_| INVALID)?);
        let hash = digest(&raw);
        let kind = match op {
            Operation::Send(_) => "send",
            Operation::Connect(_) => "connect",
            Operation::Disconnect => "disconnect",
            Operation::Select(_) => "select",
            Operation::Remove(_) => "remove",
            _ => return Err(INVALID),
        };
        if db.execute("INSERT INTO receipts(request_key,digest,operation) VALUES (?1,?2,?3) ON CONFLICT(request_key) DO NOTHING",
            params![key,hash,kind]).map_err(|_|STORE)?==1 {
            return Ok(Begin::Fresh(Self{db,key}))
        }
        let row: Option<(String, Option<String>)> = db
            .query_row(
                "SELECT digest,outcome FROM receipts WHERE request_key=?1",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| STORE)?;
        let (prev, result) = row.ok_or(STORE)?;
        if prev != hash {
            return Err((
                ApiErrorCode::IdempotencyConflict,
                "Teams request key already used with other arguments",
            ));
        }
        let result = result.ok_or(UNCERTAIN)?;
        if result == "refused" {
            return Err((
                ApiErrorCode::Forbidden,
                "The previous Teams request was refused",
            ));
        }
        let mut value: Value = serde_json::from_str(&result).map_err(|_| STORE)?;
        value["replayed"] = json!(true);
        Ok(Begin::Replay(value))
    }

    pub(super) fn finish(self, result: &Result<Value>) -> Result<()> {
        let value = match result {
            Ok(value) => serde_json::to_string(value).map_err(|_| STORE)?,
            Err(e) if *e == UNCERTAIN => return Ok(()),
            Err(_) => "refused".to_owned(),
        };
        if self
            .db
            .execute(
                "UPDATE receipts SET outcome=?1 WHERE request_key=?2 AND outcome IS NULL",
                params![value, self.key],
            )
            .map_err(|_| UNCERTAIN)?
            != 1
        {
            return Err(UNCERTAIN);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn send(text: &str) -> Operation {
        Operation::Send(kontor_api::msteams::SendMessage {
            chat: "selected".into(),
            message: text.into(),
        })
    }
    #[test]
    fn msteams_uncertain_send_is_never_reissued_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let start = |message| Receipt::begin(dir.path(), "key", &send(message));
        let Begin::Fresh(intent) = start("private text").unwrap() else {
            panic!()
        };
        drop(intent);
        assert!(matches!(start("private text"), Err(UNCERTAIN)));
        assert!(matches!(
            start("changed"),
            Err((ApiErrorCode::IdempotencyConflict, _))
        ));
        let bytes = std::fs::read(dir.path().join("msteams-receipts.sqlite3")).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private text"));
    }
    #[test]
    fn msteams_completed_receipt_replays_only_the_exact_payload() {
        let dir = tempfile::tempdir().unwrap();
        let start = || Receipt::begin(dir.path(), "k", &send("one"));
        let Begin::Fresh(receipt) = start().unwrap() else {
            panic!()
        };
        receipt
            .finish(&Ok(json!({"status":"sent","message_id":"1"})))
            .unwrap();
        let Begin::Replay(value) = start().unwrap() else {
            panic!()
        };
        assert_eq!(value["message_id"], "1");
        assert_eq!(value["replayed"], true);
    }
}
