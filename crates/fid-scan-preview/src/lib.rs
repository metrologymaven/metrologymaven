//! R1 display-only GPU surface preview. The command has read-only access to
//! geometry. Its sole public outputs are marked display handles and fields.
pub mod field;
pub use fid_view_defs::scan::preview as command_defs;
pub use field::PreviewField;

pub mod command;
pub mod display;
mod gpu;
pub mod xcheck;
pub use command::{Preview, Query};
pub use xcheck::cross_check;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "code")]
pub enum Error {
    #[serde(rename = "preview_unavailable")]
    Unavailable { reason: &'static str },
    #[serde(rename = "scan.cmp.invalid_parameter")]
    InvalidInput,
    #[serde(rename = "geo.frame.mismatch")]
    FrameMismatch,
}
impl Error {
    pub const NO_ADAPTER: Self = Self::Unavailable { reason: "no_adapter" };
    const DEVICE_LOST: Self = Self::Unavailable { reason: "device_lost" };
    const OOM: Self = Self::Unavailable { reason: "out_of_memory" };
}
pub type Result<T> = std::result::Result<T, Error>;
