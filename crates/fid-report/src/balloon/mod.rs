//! 2D drawing ballooning: drawing revision import, sheet coordinates, PDF auto-text
//! extraction, the balloon register, characteristics from balloons and the ballooned-drawing
//! report block (`RPT.BALLOON`).

pub mod auto_export;
pub mod auto_parse;
pub mod auto_propose;
pub mod auto_text;
pub mod block;
pub mod char;
pub mod entry;
pub mod gauge;
pub mod register;
pub mod sheet;
