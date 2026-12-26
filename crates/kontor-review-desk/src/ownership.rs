//! Compatibility view of the single active review attempt in the durable
//! per-pull-request record.

use std::path::Path;

use crate::store::{self, Record};

pub use crate::store::Attempt as ReviewOwner;

/// Create the first ownership state for a pull request.
///
/// # Errors
/// Refuses an existing or unreadable record.
pub fn create(folder: &Path, owner: &ReviewOwner) -> Result<(), String> {
    if let Some(mut record) = store::load(folder, &owner.repository, owner.number)? {
        if record.attempt.is_some() {
            return Err(format!(
                "the review ownership record for {}#{} already exists",
                owner.repository, owner.number
            ));
        }
        record.attempt = Some(owner.clone());
        record.orders_seeded = true;
        store::save(folder, &mut record)
    } else {
        let mut record = Record::new(&owner.repository, owner.number);
        record.attempt = Some(owner.clone());
        record.orders_seeded = true;
        store::create(folder, record).map(drop)
    }
}
