//! PDF report renderer of the Report app. Spec node `RPT.OUTPUT.PDF`.
//!
//! [`text`] (`RPT.OUTPUT.PDF.TEXT`): the bundled font set, deterministic shaping to glyph IDs with integer
//! advances in micrometres, line-break opportunities, glyph fallback, font subsetting with a ToUnicode map,
//! and PDF text objects. [`layout`] (`RPT.OUTPUT.PDF.LAYOUT`): the blocks of a resolved report on pages. The
//! painters and the PDF writer are later leaves (`RPT.OUTPUT.PDF.DRAW`, `.WRITE`).

pub mod layout;
pub mod text;
