//! Durable single active review ownership per `(repository, pull request)`.
//!
//! One file owns the active review attempt for a pull request, independent of
//! its commit, text or policy scope. A new attempt may only start after the
//! earlier attempt's native sessions and publication effects are proved
//! retired. Explicit orders admitted by an attempt travel with its ownership
//! until they are covered or transferred to the next attempt.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::room::PullRequest;

/// The single active review attempt for one pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewOwner {
    /// `owner/name`.
    pub repository: String,
    /// The number in that repository.
    pub number: u64,
    /// Durable identity of the review attempt.
    pub attempt: String,
    /// Review input and policy identity of the attempt.
    pub scope: String,
    /// Reviewed base commit.
    pub base: String,
    /// Reviewed head commit.
    pub head: String,
    /// Reviewed pull request title.
    pub title: String,
    /// Reviewed pull request body.
    pub body: String,
    /// Canonical review policy of the attempt.
    pub policy: String,
    /// Explicit `/desk review` order ids this attempt must cover or transfer.
    #[serde(default)]
    pub admitted_orders: Vec<String>,
    /// Why this pull request is currently held, when it is.
    #[serde(default)]
    pub held: Option<String>,
    /// When ownership was first recorded or last updated.
    pub at: Timestamp,
}

impl ReviewOwner {
    /// Take ownership for one new attempt over these exact inputs.
    #[must_use]
    pub fn new(
        pr: &PullRequest,
        policy: &str,
        attempt: String,
        admitted_orders: Vec<String>,
        at: Timestamp,
    ) -> Self {
        Self {
            repository: pr.repository.clone(),
            number: pr.number,
            attempt,
            scope: crate::pending::scope(pr, policy),
            base: pr.base.clone(),
            head: pr.head.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            policy: policy.to_owned(),
            admitted_orders,
            held: None,
            at,
        }
    }

    /// The exact pull request inputs this attempt owns.
    #[must_use]
    pub fn pr(&self) -> PullRequest {
        PullRequest {
            repository: self.repository.clone(),
            number: self.number,
            title: self.title.clone(),
            body: self.body.clone(),
            base: self.base.clone(),
            head: self.head.clone(),
        }
    }

    fn matches(&self, repository: &str, number: u64) -> bool {
        self.repository == repository && self.number == number
    }
}

fn owners_dir(folder: &Path) -> PathBuf {
    folder.join("owners")
}

fn path(folder: &Path, repository: &str, number: u64) -> PathBuf {
    owners_dir(folder).join(format!(
        "owner-{}-{number}.json",
        repository.replace('/', "__")
    ))
}

fn lock(folder: &Path) -> Result<File, String> {
    let dir = owners_dir(folder);
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("owners.lock"))
        .map_err(|error| error.to_string())?;
    file.lock().map_err(|error| error.to_string())?;
    Ok(file)
}

fn with_lock<T>(folder: &Path, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let file = lock(folder)?;
    let result = work();
    let _ = file.unlock();
    result
}

fn load_unlocked(
    folder: &Path,
    repository: &str,
    number: u64,
) -> Result<Option<ReviewOwner>, String> {
    let file = path(folder, repository, number);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "the review ownership record {} could not be read: {error}",
                file.display()
            ));
        }
    };
    let owner: ReviewOwner = serde_json::from_str(&text).map_err(|error| {
        format!(
            "the review ownership record {} is not valid: {error}",
            file.display()
        )
    })?;
    if !owner.matches(repository, number) {
        return Err(format!(
            "the review ownership record {} belongs to another pull request",
            file.display()
        ));
    }
    Ok(Some(owner))
}

fn write_atomic(file: &Path, owner: &ReviewOwner) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let new = file.with_extension("new");
    let bytes = serde_json::to_vec(owner).map_err(|error| error.to_string())?;
    fs::write(&new, bytes)
        .and_then(|()| fs::rename(new, file))
        .map_err(|error| error.to_string())
}

/// Read the active owner for a pull request, if any.
///
/// # Errors
/// Refuses an unreadable, invalid or mismatched ownership record.
pub fn load(folder: &Path, repository: &str, number: u64) -> Result<Option<ReviewOwner>, String> {
    with_lock(folder, || load_unlocked(folder, repository, number))
}

/// Persist the active ownership record. Another attempt's live ownership is
/// never overwritten.
///
/// # Errors
/// Says why the existing ownership record could not be read or replaced.
pub fn save(folder: &Path, owner: &ReviewOwner) -> Result<(), String> {
    with_lock(folder, || {
        let file = path(folder, &owner.repository, owner.number);
        if let Some(existing) = load_unlocked(folder, &owner.repository, owner.number)?
            && existing.attempt != owner.attempt
        {
            return Err(format!(
                "the review ownership record {} belongs to another attempt",
                file.display()
            ));
        }
        write_atomic(&file, owner)
    })
}

/// Persist the first ownership record for a pull request.
///
/// # Errors
/// Refuses to overwrite any existing or unreadable ownership record.
pub fn create(folder: &Path, owner: &ReviewOwner) -> Result<(), String> {
    with_lock(folder, || {
        let file = path(folder, &owner.repository, owner.number);
        if load_unlocked(folder, &owner.repository, owner.number)?.is_some() {
            return Err(format!(
                "the review ownership record {} already exists",
                file.display()
            ));
        }
        write_atomic(&file, owner)
    })
}

/// Atomically replace one exact attempt with its successor, carrying ownership
/// of admitted orders across the change with no window where no record exists.
///
/// # Errors
/// Refuses a missing, unreadable or different attempt.
pub fn replace(folder: &Path, expected_attempt: &str, owner: &ReviewOwner) -> Result<(), String> {
    with_lock(folder, || {
        let file = path(folder, &owner.repository, owner.number);
        match load_unlocked(folder, &owner.repository, owner.number)? {
            Some(existing) if existing.attempt == expected_attempt => write_atomic(&file, owner),
            Some(_) => Err(format!(
                "the review ownership record {} belongs to another attempt",
                file.display()
            )),
            None => Err(format!(
                "the review ownership record {} disappeared before its replacement",
                file.display()
            )),
        }
    })
}

/// Release ownership for one pull request after its obligations are settled.
///
/// # Errors
/// Refuses an unreadable, invalid or mismatched ownership record.
pub fn remove(folder: &Path, repository: &str, number: u64) -> Result<(), String> {
    with_lock(folder, || {
        let file = path(folder, repository, number);
        if load_unlocked(folder, repository, number)?.is_some() {
            fs::remove_file(&file).map_err(|error| error.to_string())?;
        }
        Ok(())
    })
}

/// Release ownership only if this exact attempt still owns the pull request.
///
/// # Errors
/// Refuses an unreadable or invalid ownership record.
pub fn remove_attempt(
    folder: &Path,
    repository: &str,
    number: u64,
    attempt: &str,
) -> Result<bool, String> {
    with_lock(folder, || {
        let file = path(folder, repository, number);
        match load_unlocked(folder, repository, number)? {
            Some(existing) if existing.attempt == attempt => {
                fs::remove_file(&file).map_err(|error| error.to_string())?;
                Ok(true)
            }
            Some(_) => Ok(false),
            None => Ok(false),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr() -> PullRequest {
        PullRequest {
            repository: "owner/name".to_owned(),
            number: 1,
            title: "A change".to_owned(),
            body: "Body".to_owned(),
            base: "b".repeat(40),
            head: "h".repeat(40),
        }
    }

    fn owner(attempt: &str, orders: &[&str]) -> ReviewOwner {
        ReviewOwner::new(
            &pr(),
            "policy",
            attempt.to_owned(),
            orders.iter().map(|order| (*order).to_owned()).collect(),
            Timestamp::now(),
        )
    }

    #[test]
    fn one_active_owner_and_expected_attempt_replacement() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let first = owner("a1", &["order-1"]);
        create(folder, &first).unwrap();
        assert_eq!(load(folder, "owner/name", 1).unwrap(), Some(first.clone()));

        let second = owner("a2", &["order-1", "order-2"]);
        assert!(create(folder, &second).is_err());
        assert!(save(folder, &second).is_err());
        assert!(replace(folder, "wrong", &second).is_err());
        assert_eq!(load(folder, "owner/name", 1).unwrap(), Some(first.clone()));

        replace(folder, "a1", &second).unwrap();
        let saved = load(folder, "owner/name", 1).unwrap().unwrap();
        assert_eq!(saved.attempt, "a2");
        assert_eq!(saved.admitted_orders, ["order-1", "order-2"]);
        assert!(!remove_attempt(folder, "owner/name", 1, "a1").unwrap());
        assert!(remove_attempt(folder, "owner/name", 1, "a2").unwrap());
        assert_eq!(load(folder, "owner/name", 1).unwrap(), None);

        create(folder, &first).unwrap();
        remove(folder, "owner/name", 1).unwrap();
        assert_eq!(load(folder, "owner/name", 1).unwrap(), None);
    }

    #[test]
    fn an_unreadable_owner_is_refused_instead_of_replaced() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path();
        let file = path(folder, "owner/name", 1);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"not json").unwrap();
        let first = owner("a1", &[]);
        assert!(load(folder, "owner/name", 1).is_err());
        assert!(create(folder, &first).is_err());
        assert!(save(folder, &first).is_err());
        assert!(replace(folder, "a1", &first).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
    }
}
