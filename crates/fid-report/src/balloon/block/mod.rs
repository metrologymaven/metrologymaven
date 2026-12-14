//! Ballooned-drawing report block (`RPT.BALLOON.BLOCK`).
//!
//! - Block kind `drawing`, version 1 ([`DrawingKind`]). Its payload ([`DrawingPayload`])
//!   names a sheet and how to show it, never a balloon's number or place (REQ-002).
//! - `report.set_drawing_balloon@1` ([`set_drawing_balloon`]): `W2`, one journal event.
//! - [`resolve`] reads the balloons from the register when the report is generated and gives
//!   the sheet's place in the block's frame and one [`Glyph`] for each balloon, apart from the
//!   image of the sheet (REQ-004). Drawing them is `RPT.OUTPUT.PDF` and `RPT.DESIGN.PREVIEW`.
//!
//! All lengths are integers of `0.01 mm`. Nothing here is a float.

mod command;
mod content;
mod defs;
mod payload;

pub use command::{execute, preview_set_drawing_balloon, set_drawing_balloon, SetDrawingBalloon};
pub use content::{resolve, BlockPoint, DrawingContent, Glyph, GlyphStyle, LeftOut, OutcomeMark, Sources, Transform};
pub use defs::command_defs;
pub use payload::{DrawingKind, DrawingPayload, Scale, DRAWING_KIND, DRAWING_VERSION, MAX_SCALE_TERM};
