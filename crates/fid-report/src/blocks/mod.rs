//! Shipped report block kinds, payload schemas, resolvers and commands
//! (spec node `RPT.MODEL.BLOCKS`).
//!
//! Implemented leaves:
//! - [`chart`]: chart series reference and display options (`RPT.MODEL.BLOCKS.CHART`).
//! - [`view`]: restorable NamedView and captured snapshot (`RPT.MODEL.BLOCKS.VIEW`).
//! - [`table`]: characteristic table block (`RPT.MODEL.BLOCKS.TABLE`, `table` v1,
//!   `report.set_table_block@1`).
//! - [`text`]: text, image, header and footer blocks (`RPT.MODEL.BLOCKS.TEXT`,
//!   `text`/`image`/`header`/`footer` v1, `report.set_text_block@1`,
//!   `report.set_image_block@1`).

pub mod chart;
pub mod examples;
pub mod table;
pub mod text;
pub mod view;
