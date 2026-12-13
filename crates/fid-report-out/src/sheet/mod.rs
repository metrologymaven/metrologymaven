//! Spreadsheet and CSV exports of the tables of a resolved report (spec node `RPT.OUTPUT.SHEET`).
//!
//! - [`cell`]: a table as typed cells, the step both formats share.
//! - [`csv`]: one CSV file for each table, and the metadata record.

pub mod cell;
pub mod csv;
