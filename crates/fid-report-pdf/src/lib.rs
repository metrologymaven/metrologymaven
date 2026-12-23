//! PDF report renderer of the Report app. Spec node `RPT.OUTPUT.PDF`.
//!
//! [`text`] (`RPT.OUTPUT.PDF.TEXT`): the bundled font set, deterministic shaping to glyph IDs with integer
//! advances in micrometres, line-break opportunities, glyph fallback, font subsetting with a ToUnicode map,
//! and PDF text objects. [`layout`] (`RPT.OUTPUT.PDF.LAYOUT`): the blocks of a resolved report on pages.
//! [`picture`] (`RPT.MODEL.BLOCKS.CMPVIEW`): the PNG files that a report names by digest.
//! [`write`] (`RPT.OUTPUT.PDF.WRITE`, with the drawing of `RPT.OUTPUT.PDF.DRAW`): the pages as a PDF file.

mod draw;
pub mod layout;
pub mod picture;
pub mod text;
pub mod write;
