//! The pull request review desk.
//!
//! Ordinary code decides which pull request is read, who reads it and what the
//! answers mean. Models only read and report. One checker always reads the
//! whole change. A specialist from another company joins when a fixed rule asks
//! for one, or when the checker names a question with real harm. The checker is
//! never asked how confident it is, and it can add a specialist but never
//! cancel one.
//!
//! A reviewer works in a throwaway room of plain files: no Git remote, no
//! command line, no network tool. See [`room`] for why the reviewed code sits
//! one folder below the session's own directory.

pub mod attempt;
pub mod check;
pub mod forge;
pub mod keeper;
pub mod live;
pub mod plan;
pub mod probe;
pub mod report;
pub mod roles;
pub mod room;
pub mod session;
pub mod settings;

#[cfg(test)]
pub(crate) mod test_support;
