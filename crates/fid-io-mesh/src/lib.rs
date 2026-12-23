//! Mesh format readers, writers and shared builder of Metrology Maven (spec node
//! `IO.MESH`).
//!
//! Implemented leaves:
//! - `IO.MESH.MBLD`: [`MeshBuilder`], [`AttrTable`], [`ScalarColumn`], [`SourcePrecision`],
//!   [`MeshImportCounts`], [`BuiltMesh`], [`BuiltPointSet`], [`BuiltGeometry`],
//!   [`PrecisionReport`], [`f32_rounding_report`], [`count_non_manifold_edges`] and
//!   [`MeshBuildError`].
//! - `IO.MESH.STL`: [`stl`] — ASCII and binary STL reader/writer (`import.mesh_stl@1` and
//!   `export.mesh_stl@1` built on the `fid-io-reg` skeletons).
//!
//! Every mesh reader (STL, PLY, OBJ, 3MF) feeds [`MeshBuilder`]: vertices and faces are
//! kept in exact input order without merging, reordering, repairing or dropping elements
//! (REQ-IO.MESH.MBLD-001). Degenerate faces, non-manifold edges and unreferenced vertices
//! are counted exactly for the import report (REQ-IO.MESH.MBLD-002), out-of-range vertex
//! indices fail with `malformed` naming the offending face index (REQ-IO.MESH.MBLD-003),
//! and [`f32_rounding_report`] measures the maximum single-precision coordinate rounding
//! error in metres in `f64` (REQ-IO.MESH.MBLD-004).

pub mod attrs;
pub mod builder;
mod corners;
pub mod error;
pub mod obj;
pub mod ply;
pub mod precision;
pub mod staged;
pub mod stl;

pub use attrs::{AttrTable, CustomScalarType, ScalarColumn};
pub use builder::{
    count_non_manifold_edges, BuiltGeometry, BuiltMesh, BuiltPointSet, MeshBuilder, MeshImportCounts, SourcePrecision,
};
pub use error::MeshBuildError;
pub use precision::{f32_rounding_report, f32_rounding_report_buffer, f32_rounding_report_point_set, PrecisionReport};

pub mod score_command;
pub mod tmf;

/// Registers the import and export formats of this crate: STL, PLY, OBJ and 3MF.
pub fn register(reg: &mut fid_io_reg::Registry) -> Result<(), fid_io_reg::IoError> {
    stl::register_stl(reg)?;
    ply::register_ply(reg)?;
    obj::register_obj(reg)?;
    tmf::register(reg)
}

/// The import and export commands of STL, PLY and OBJ (`import.mesh_stl@1`, ...).
pub fn mesh_command_defs() -> Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let mut reg = fid_io_reg::Registry::new();
    register(&mut reg).map_err(|_| fid_registry::DefError::BadId("mesh formats".into()))?;
    let mut defs = Vec::new();
    for made in [stl::stl_command_defs(&reg), ply::ply_command_defs(&reg), obj::obj_command_defs(&reg)] {
        defs.extend(made.map_err(fid_registry::DefError::BadId)?);
    }
    defs.iter_mut().for_each(fid_io_reg::env::export::command::single_source);
    Ok(defs)
}

/// Every command this crate declares.
pub fn command_defs() -> Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let mut defs = tmf::command_defs()?;
    defs.extend(mesh_command_defs()?);
    defs.extend(score_command::command_defs()?);
    Ok(defs)
}

/// The `unit` option of an export as the caller gave it.
fn given_unit(options: &fid_canon::CValue) -> Option<fid_canon::CValue> {
    match options {
        fid_canon::CValue::Obj(o) => o.get("unit").cloned(),
        _ => None,
    }
}

/// These formats do not say what their numbers are. When the caller did not choose, they are metres,
/// and the report says so. The recorded options stay as given, so that a replay reports the same.
fn unit_assumed(options: &fid_canon::CValue, report: &mut fid_io_reg::report::ReportBuilder) {
    if given_unit(options).is_none() {
        if let Ok(code) = fid_io_reg::report::Code::new("unit_assumed") {
            let what = "m: the file does not hold its unit, and none was chosen";
            report.warn(&code, None, &fid_io_reg::UntrustedText::new(what));
        }
    }
}

/// A line as text. Names and comments are written in the alphabet of the writer's system: what is no UTF-8 is
/// taken as Latin-1, in which every byte is a character.
fn line_text(line: &[u8]) -> std::borrow::Cow<'_, str> {
    match std::str::from_utf8(line) {
        Ok(text) => text.into(),
        Err(_) => line.iter().map(|b| char::from(*b)).collect::<String>().into(),
    }
}
