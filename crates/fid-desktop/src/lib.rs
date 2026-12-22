//! The Metrology Maven desktop application (spec nodes `VIZ.SHELL.DOCK.PAINT` and
//! `VIZ.SHELL.DOCK.WINDOW`, decision D-068).
//!
//! - [`paint`]: lays out and draws the toolkit-neutral panels of `fid-shell`. The OS window and
//!   the headless image use the same code, so a tested frame is the shown frame.

#![forbid(unsafe_code)]

pub mod error;
pub mod paint;

pub use error::DesktopError;
