//! The versioned project configuration registration and resolver contract.
//!
//! One private record under `<state>/kontor/projects/<identity>/source.json`
//! registers one project's canonical configuration folder. Explicit
//! `--config-dir` wins over `KONTOR_CONFIG_DIR`, which wins over the verified
//! registered folder. The resolver is offline and never reads a legacy ASMA
//! pointer, the working directory as a fallback, or another project.
//!
//! This crate is the shared Rust implementation used by the `kontor` CLI and
//! available to service/daemon consumers. The read-only `kontor config resolve`
//! command exposes the same contract as JSON to non-Rust consumers.

mod identity;
mod registration;
mod resolve;
pub mod settings;
pub mod trial;

pub use identity::{
    ENTRY, ProjectIdentity, project_identity, project_identity_digest, project_root_at,
    workspace_root_upward,
};
pub use registration::{Registration, read_registration};
pub use resolve::{
    Origin, Selection, UNREGISTERED, default_state_root, resolve_process, resolve_with,
    verify_project,
};

/// Version of the private registration record contract written by new binds.
pub const REGISTRATION_SCHEMA_VERSION: u32 = 1;

/// Version of the read-only JSON resolver interface (`kontor config resolve`).
pub const RESOLVER_INTERFACE_VERSION: u32 = 1;
