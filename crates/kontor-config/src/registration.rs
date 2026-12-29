//! The versioned private project registration record (`source.json`).
//!
//! Schema version 1 records carry `schema_version`, an absolute canonical
//! `config_dir`, the project identity digest and `source` (`local` or
//! `tracked`). Legacy unversioned records are accepted on read for migration;
//! every new write uses version 1.

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::Value as Json;

/// Registration keys must be unambiguous, including in legacy records.
struct Fields;
struct Field(Json);

impl<'de> Deserialize<'de> for Field {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Fields).map(Field)
    }
}

impl<'de> Visitor<'de> for Fields {
    type Value = Json;

    fn visit_str<E>(self, value: &str) -> Result<Json, E> {
        Ok(value.into())
    }
    fn visit_bool<E>(self, value: bool) -> Result<Json, E> {
        Ok(value.into())
    }
    fn visit_unit<E>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }
    fn visit_u64<E>(self, value: u64) -> Result<Json, E> {
        Ok(value.into())
    }
    fn visit_i64<E>(self, value: i64) -> Result<Json, E> {
        Ok(value.into())
    }
    fn visit_f64<E>(self, value: f64) -> Result<Json, E> {
        Ok(value.into())
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Json, S::Error> {
        let mut items = Vec::new();
        while let Some(Field(value)) = seq.next_element()? {
            items.push(value);
        }
        Ok(Json::Array(items))
    }

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a project registration object")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut fields = serde_json::Map::new();
        while let Some((key, Field(value))) = map.next_entry::<String, Field>()? {
            if fields.insert(key, value).is_some() {
                return Err(M::Error::custom("duplicate registration field"));
            }
        }
        Ok(Json::Object(fields))
    }
}

use crate::REGISTRATION_SCHEMA_VERSION;

const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// One validated private project registration record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// The schema version found in the record (`0` for a legacy unversioned record).
    pub schema_version: u32,
    /// The absolute canonical configuration folder recorded by the owner.
    pub config_dir: PathBuf,
    /// The 64-character lowercase SHA-256 project identity.
    pub project: String,
    /// `local` or `tracked`.
    pub source: String,
    /// The record path itself.
    pub record_path: PathBuf,
}

impl Registration {
    /// Whether the record predates the versioned schema.
    #[must_use]
    pub const fn is_legacy(&self) -> bool {
        self.schema_version == 0
    }
}

/// Read and validate one private registration record without following links.
///
/// # Errors
/// Returns one short diagnostic naming the record path or invalid field,
/// never its contents.
pub fn read_registration(record: &Path) -> Result<Registration, String> {
    if record.parent().is_some_and(Path::is_symlink) {
        return Err(format!("linked project registration: {}", record.display()));
    }
    let metadata = fs::symlink_metadata(record)
        .map_err(|_| format!("project record cannot be read: {}", record.display()))?;
    if !metadata.file_type().is_file() {
        return Err(format!(
            "project record is not a regular file: {}",
            record.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(format!(
                "project record is not owned by you: {}",
                record.display()
            ));
        }
        if metadata.mode() & 0o022 != 0 {
            return Err(format!(
                "project record is writable by group or others: {}",
                record.display()
            ));
        }
    }
    let file = File::open(record)
        .map_err(|_| format!("project record cannot be read: {}", record.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| format!("project record cannot be read: {}", record.display()))?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(format!(
            "project record cannot be read: {}",
            record.display()
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("project record is unreadable: {}", record.display()))?;
    let mut parser = serde_json::Deserializer::from_str(&text);
    let object = serde::Deserializer::deserialize_map(&mut parser, Fields)
        .and_then(|fields| parser.end().map(|()| fields))
        .map_err(|_| format!("project record is unreadable: {}", record.display()))?;
    let schema_version = match object.get("schema_version") {
        None => 0,
        Some(Json::Number(number))
            if number.is_u64()
                && number.as_u64() == Some(u64::from(REGISTRATION_SCHEMA_VERSION)) =>
        {
            REGISTRATION_SCHEMA_VERSION
        }
        Some(_) => {
            return Err(format!(
                "project record has unsupported schema_version: {}",
                record.display()
            ));
        }
    };
    let config_dir = object
        .get("config_dir")
        .and_then(Json::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!(
                "project record has no usable config folder: {}",
                record.display()
            )
        })?;
    let source = object
        .get("source")
        .and_then(Json::as_str)
        .filter(|value| matches!(*value, "local" | "tracked"))
        .ok_or_else(|| format!("project record is unreadable: {}", record.display()))?;
    if let Some(pin) = object.get("pending_snapshot")
        && (source != "local" || !pin.as_str().is_some_and(is_sha256))
    {
        return Err(format!("invalid pending snapshot: {}", record.display()));
    }
    if let Some(legacy) = object.get("legacy_watch_config_dir") {
        let valid = source == "local"
            && legacy.as_str().is_some_and(|value| {
                let folder = Path::new(value);
                !value.trim().is_empty()
                    && !value.contains('\0')
                    && !value.starts_with("//")
                    && folder.is_absolute()
                    && folder.components().collect::<PathBuf>().as_os_str() == folder.as_os_str()
                    && !folder
                        .components()
                        .any(|part| part == std::path::Component::ParentDir)
            });
        if !valid {
            return Err(format!(
                "invalid legacy watcher configuration folder: {}",
                record.display()
            ));
        }
    }
    let folder = PathBuf::from(config_dir);
    if !folder.is_absolute()
        || config_dir.contains('\0')
        || folder.components().collect::<PathBuf>().as_os_str() != folder.as_os_str()
        || folder
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(format!(
            "project record does not name an absolute folder: {}",
            record.display()
        ));
    }
    let project = object
        .get("project")
        .and_then(Json::as_str)
        .filter(|value| is_sha256(value))
        .ok_or_else(|| {
            format!(
                "project record has no valid project identity: {}",
                record.display()
            )
        })?;
    Ok(Registration {
        schema_version,
        config_dir: folder,
        project: project.to_owned(),
        source: source.to_owned(),
        record_path: record.to_path_buf(),
    })
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
