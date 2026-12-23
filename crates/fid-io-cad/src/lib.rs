//! CAD files into a project (spec node `IO.CAD`).
//!
//! - [`step`] (`IO.CAD.STEP.CMD`): `import.cad_step@1`, exact bodies from a STEP file.
//! - [`doc`]: the payload of an imported body: the address of its exact geometry and of the file it
//!   came from, and its place in the assembly.

pub mod doc;
pub mod step;

/// Registers the import formats of this crate.
pub fn register(reg: &mut fid_io_reg::Registry) -> Result<(), fid_io_reg::DetectError> {
    step::register(reg)
}

/// Every command this crate declares.
pub fn command_defs() -> Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let bad = |e: String| fid_registry::DefError::BadId(e);
    let mut reg = fid_io_reg::Registry::new();
    register(&mut reg).map_err(|e| bad(e.code().into()))?;
    let id = fid_io_reg::FormatId::new(step::FORMAT).map_err(|e| bad(e.code().into()))?;
    let def = fid_io_reg::env::import::command::format_def(&reg, &id, &[]).map_err(|e| bad(e.to_string()))?;
    Ok(vec![def])
}
