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
    defs.iter_mut().for_each(plain_source);
    Ok(defs)
}

/// The skeleton's `source` of an export command refers to a project element, but imported meshes
/// have the types of this crate (`geo.mesh`). The host resolves each ID against the active stage
/// under the journal's head guard, as it does for 3MF.
fn plain_source(def: &mut fid_registry::CommandDef) {
    use fid_canon::CValue::{Arr, Obj};
    let Obj(schema) = &mut def.params_schema else { return };
    let Some(Obj(props)) = schema.get_mut("properties") else { return };
    let Some(Obj(source)) = props.get_mut("source") else { return };
    let Some(Arr(forms)) = source.get_mut("anyOf") else { return };
    for form in forms {
        if let Obj(fields) = form {
            fields.remove("x-ref");
            fields.remove("x-selector");
        }
    }
}

/// Every command this crate declares.
pub fn command_defs() -> Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let mut defs = tmf::command_defs()?;
    defs.extend(mesh_command_defs()?);
    defs.extend(score_command::command_defs()?);
    Ok(defs)
}
