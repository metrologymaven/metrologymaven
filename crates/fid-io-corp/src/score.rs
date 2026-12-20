//! Native offline scoring entry point, shared with the project command adapter.
use fid_canon::CValue;
pub use fid_io_mesh::score_command::{command_defs, COMMAND};
use fid_io_reg::{Principal, RootSet};
pub use fid_io_score::formats::Formats;
pub use fid_io_score::score::{run as run_with, run_checked, FormatNormaliser, NormalisedDoc, Result};
pub fn run(roots: &RootSet, who: Principal, params: &CValue) -> Result<CValue> {
    run_with(&Formats, roots, who, params)
}
