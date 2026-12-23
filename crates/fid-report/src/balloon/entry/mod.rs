//! Readings taken with a hand gauge (`RPT.BALLOON.ENTRY.RECORD`).
//!
//! - `report.enter_reading@1` (`W2`) records one typed value as a result with the
//!   basis `DIRECT_READING`;
//! - `report.enter_series_reading@1` (`W2`) records one for each of several stages of a
//!   run, all in one event or none (`RPT.BALLOON.ENTRY.SERIES`, module [`series`]);
//! - `report.void_reading@1` (`W2`) takes a reading back, with a reason;
//! - `report.list_reading@1` (`R0`) lists them, voided ones too.
//!
//! A reading is two things: what was typed ([`ManualReading`]: the value exactly as typed, the
//! gauge, who, when) and the result made from it, a [`fid_gdt::ResultRecord`] in the result store of
//! `GDT.CHAR.RECORD`, where every other result is. So reports read it like any other result, and a
//! voided one is no longer found there. The record names no DMT row: nothing was evaluated.
//!
//! Everybody can enter and void readings: a person, a script or an agent. Each says who did it (D-072).
//!
//! Nothing about uncertainty or conformance is computed here. The class comes from the gauge check
//! (`RPT.BALLOON.GAUGE`), the statement, the rule and the decision from UNC through [`ReadingUnc`].
//!
//! The event ([`EnterEvent`], [`SeriesEvent`]) holds both, the record without its `journal_entry`: that is the hash of
//! the very entry the event is in. Entering is therefore two steps, as for the other evaluations of
//! `fid-gdt`: [`enter_reading`] plans it and changes nothing, [`commit_reading`] gets the hash.

pub mod command;
pub mod defs;
pub mod error;
pub mod event;
pub mod model;
pub mod replay;
pub mod series;
pub mod store;

pub use command::{
    commit_reading, enter_reading, execute_enter, execute_list, execute_void, void_reading, EnterReading, Entered,
    EntryEnv, EntryWarning, ReadingUnc, RunStages, Stamp, Stated, VoidReading, Voided,
};
pub use defs::command_defs;
pub use error::EntryError;
pub use event::{EnterEvent, SeriesEvent, VoidEvent};
pub use model::{Actor, ManualReading, ReadingFlag, ReadingId, VoidInfo};
pub use replay::{replay, EntryReplay, RecordedEntry};
pub use series::{commit_series, enter_series, execute_series, EnterSeries, EnteredSeries, SeriesError, SeriesStamp};
pub use store::{Reading, ReadingStore};

/// Command and event ID: enter one reading (`W2`).
pub const ENTER_READING: &str = "report.enter_reading@1";
/// Command and event ID: enter a series of readings (`W2`).
pub const ENTER_SERIES_READING: &str = "report.enter_series_reading@1";
/// Command and event ID: void a reading (`W2`).
pub const VOID_READING: &str = "report.void_reading@1";
/// Command ID: list readings (`R0`, not journaled).
pub const LIST_READING: &str = "report.list_reading@1";

/// Longest typed value, in bytes (`REQ-007`).
pub const MAX_VALUE_BYTES: usize = 64;
/// Most readings of one series (`RPT.BALLOON.ENTRY.SERIES` REQ-005).
pub const MAX_SERIES: usize = 500;
/// Longest reason or note, in bytes (`REQ-009`).
pub const MAX_REMARK_BYTES: usize = 500;
