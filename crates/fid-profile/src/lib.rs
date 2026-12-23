//! Governance profiles for Metrology Maven (spec node `TRUST.PROFILE`).
//!
//! - [`defs`] (`TRUST.PROFILE.DEFS`): the three built-in profiles as data, the tenant
//!   parameters a site may set on them, and the canonical profile document whose SHA-256
//!   digest is recorded in every Result Package and journal session. Nothing here enforces
//!   a profile.
//!
//! - [`query`] (`TRUST.PROFILE.GATE.QUERY`): the read-only [`ProfileQuery`] interface,
//!   immutable `Arc`-shared [`ProfileSnapshot`], and deterministic [`GuiGates`] flags.
//!
//! - [`stamp`] (`TRUST.PROFILE.GATE.STAMP`): the active profile for packages and journal sessions, and what a journal
//!   says of the profile at each entry.
//!
//! This crate links no CORE crate, so the verifier can read profile documents.

pub mod defs;
pub mod query;
pub mod stamp;

pub use defs::{
    instantiate, AgentWrites, CanonicalProfile, MeaningCode, Params, ProfileDoc, ProfileError, ProfileName,
    ProgramReleaseByOther, TenantMeaning, TenantParams,
};
pub use query::{
    GateSwitch, GuiGates, ProfileQuery, ProfileSnapshot, SelectionReader, SelectionSlot, SlotReader,
    StoredProfileQuery, StoredSelection, CONFIG_KEY,
};
