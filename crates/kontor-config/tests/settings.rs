//! Read-only settings hashing matches the workflow pack snapshot contract.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;

use kontor_config::settings::{
    all_settings, digest_snapshot_files, fleet_reference, settings_effective_hash, sha256_hex,
    snapshot_digest, snapshot_files,
};

#[test]
fn editable_settings_are_hashed_without_rendering_content_and_snapshot_excludes_host_and_goals() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("orchestration")).unwrap();
    fs::create_dir_all(root.join("packs")).unwrap();
    fs::write(root.join("host.yml"), "secret: super-secret-value\n").unwrap();
    fs::write(
        root.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject: {key: ONE, resource_roots: {code: code}, fleet: orchestration/fleet.yml}\n",
    )
    .unwrap();
    fs::write(root.join("orchestration/fleet.yml"), "schema_version: 2\n").unwrap();
    fs::write(root.join("orchestration/goals.yml"), "goal: live\n").unwrap();
    fs::write(
        root.join("packs/session-prompts.yml"),
        "schema_version: 1\n",
    )
    .unwrap();
    fs::write(root.join("notes.md"), "ignored\n").unwrap();

    let all = all_settings(root).unwrap();
    let names: Vec<&str> = all.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "host.yml",
            "orchestration/fleet.yml",
            "orchestration/goals.yml",
            "orchestration/orchestration.yml",
            "packs/session-prompts.yml",
        ]
    );
    assert_eq!(all[0].hash, sha256_hex(b"secret: super-secret-value\n"));
    let rendered = format!("{all:?}");
    assert!(!rendered.contains("super-secret-value"));
    assert_eq!(settings_effective_hash(&all), settings_effective_hash(&all));

    let snapshot = snapshot_files(root).unwrap();
    let snapshot_names: Vec<&str> = snapshot.keys().map(String::as_str).collect();
    assert_eq!(
        snapshot_names,
        vec![
            "orchestration/fleet.yml",
            "orchestration/orchestration.yml",
            "packs/session-prompts.yml",
        ]
    );
    // Same canonical JSON as Python's json.dumps(..., sort_keys=True, separators=(",",":")).
    let expected = {
        let mut map = BTreeMap::new();
        for (name, bytes) in &snapshot {
            map.insert(name.clone(), sha256_hex(bytes));
        }
        let mut text = String::from("{");
        for (index, (name, hash)) in map.iter().enumerate() {
            if index > 0 {
                text.push(',');
            }
            text.push_str(&format!("\"{name}\":\"{hash}\""));
        }
        text.push('}');
        sha256_hex(text.as_bytes())
    };
    assert_eq!(snapshot_digest(root).unwrap(), expected);
    assert_eq!(digest_snapshot_files(&snapshot), expected);
    assert_eq!(fleet_reference(root).unwrap(), "orchestration/fleet.yml");

    // Non-ASCII keys use Python json.dumps ensure_ascii escaping, including surrogate pairs.
    let mut unicode = BTreeMap::new();
    unicode.insert("packs/é😀.yml".to_owned(), b"schema_version: 1\n".to_vec());
    let canonical = "{\"packs/\\u00e9\\ud83d\\ude00.yml\":\"5c9536c0f64193f535c425baf9f2c7431b89eb46bab5fb85d4bfcffabb565f43\"}";
    let expected_unicode = sha256_hex(canonical.as_bytes());
    assert_eq!(digest_snapshot_files(&unicode), expected_unicode);
}

#[test]
fn symlinked_settings_and_escaping_fleet_references_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("config");
    fs::create_dir_all(root.join("orchestration")).unwrap();
    let outside = temp.path().join("outside.yml");
    fs::write(&outside, "x: 1\n").unwrap();
    symlink(&outside, root.join("orchestration/fleet.yml")).unwrap();
    assert!(all_settings(&root).is_err());
    assert!(snapshot_files(&root).is_err());
    let link_dir = temp.path().join("linked-dir");
    symlink(temp.path(), &link_dir).unwrap();
    assert!(all_settings(&link_dir).is_err());
    fs::remove_file(root.join("orchestration/fleet.yml")).unwrap();
    fs::write(root.join("orchestration/fleet.yml"), "x: 1\n").unwrap();
    fs::write(
        root.join("orchestration/orchestration.yml"),
        "schema_version: 1\nproject: {key: ONE, resource_roots: {code: code}, fleet: ../outside.yml}\n",
    )
    .unwrap();
    assert!(fleet_reference(&root).is_err());
}
