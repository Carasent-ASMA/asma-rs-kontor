//! Canonical ADF serialization and SHA-256 hashing.

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Canonical JSON for hashing an ADF document: sorted keys, no spaces, UTF-8.
#[must_use]
pub fn canonical_adf(document: &Value) -> String {
    serde_json::to_string(document).unwrap_or_default()
}

/// SHA-256 of [`canonical_adf`] as lowercase hex; JSON `null` hashes as Python `null`.
#[must_use]
pub fn canonical_adf_hash(document: &Value) -> String {
    let canonical = canonical_adf(document);
    let digest = Sha256::digest(canonical.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}
