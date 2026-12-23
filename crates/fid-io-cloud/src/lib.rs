//! Point clouds in and out of a project (spec node `IO.CLOUD`).
//!
//! - [`stream`] (`IO.CLOUD.STREAM`): from the batches of a reader to the chunks of a cloud, and back.
//! - [`doc`]: the payload of an imported cloud: the address of its chunks, and what the file says
//!   about the points as a whole.
//! - [`ascii`] (`IO.CLOUD.ASCII`): tables of points as text.
//! - [`e57`] (`IO.CLOUD.E57.READ`): the scans of an E57 file.
//! - [`las`] (`IO.CLOUD.LAS.CMD`): LAS files.
//! - [`ptx`] (`IO.CLOUD.PTX`): the scans of a PTX file.

pub mod ascii;
pub mod doc;
pub mod e57;
pub mod las;
pub mod ptx;
mod spool;
pub mod stream;

/// Registers the import and export formats of this crate.
pub fn register(reg: &mut fid_io_reg::Registry) -> Result<(), fid_io_reg::DetectError> {
    ascii::register(reg)?;
    e57::register(reg)?;
    las::register(reg)?;
    ptx::register(reg)
}

/// Every command this crate declares.
pub fn command_defs() -> Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let mut reg = fid_io_reg::Registry::new();
    let bad = |e: String| fid_registry::DefError::BadId(e);
    register(&mut reg).map_err(|e| bad(e.code().into()))?;
    let mut defs = Vec::new();
    for (format, writes) in [(ascii::FORMAT, true), (e57::FORMAT, true), (las::FORMAT, true), (ptx::FORMAT, false)] {
        let id = fid_io_reg::FormatId::new(format).map_err(|e| bad(e.code().into()))?;
        use fid_io_reg::env::{export, import};
        defs.push(import::command::format_def(&reg, &id, &[]).map_err(|e| bad(e.to_string()))?);
        if writes {
            let mut def = export::command::format_def(&reg, &id, &[]).map_err(|e| bad(e.to_string()))?;
            // An E57 file holds many scans; the others hold one cloud.
            if format == e57::FORMAT {
                export::command::several_sources(&mut def);
            } else {
                export::command::single_source(&mut def);
            }
            defs.push(def);
        }
    }
    Ok(defs)
}
