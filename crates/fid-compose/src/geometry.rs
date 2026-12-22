//! Imported values as geometry, for the commands that select, describe and transform elements
//! ([`fid_geo_cmd::document`]).

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_geo_types::{FrameRef, GeometryElement, Mesh};
use fid_io_mesh::tmf::{self, Item};
use fid_io_reg::{Budget, Principal};

use crate::interop::{bad, imports};

/// The type of an imported mesh.
const MESH_TYPE: &str = "geo.mesh";

/// The imported geometry of a value ([`fid_geo_cmd::document::Decode`]).
pub(crate) fn decode(element_type: &str, value: &CValue) -> Option<Result<GeometryElement, BusError>> {
    (element_type == MESH_TYPE).then(|| {
        let bytes = imports::mesh_blob(value)?;
        let mut budget = Budget::new(Principal::Script, &Default::default()).map_err(bad)?;
        let item = tmf::decode_item(&bytes, &mut budget).map_err(|e| bad(e.code))?;
        Ok(GeometryElement::Mesh(in_world(&item)?))
    })
}

/// The mesh where the build of its file puts it. The transforms of 3MF take row vectors, and the
/// first one of an item is the outermost. One that mirrors turns every triangle around, so that
/// the outside stays outside.
fn in_world(item: &Item) -> Result<Mesh, BusError> {
    let mesh = &item.geometry.mesh;
    let mut mirrored = false;
    for m in &item.frames {
        let det = m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6])
            + m[2] * (m[3] * m[7] - m[4] * m[6]);
        mirrored ^= det < 0.0;
    }
    let moved = |p: [f64; 3]| {
        item.frames.iter().rev().fold(p, |[x, y, z], m| {
            [
                x * m[0] + y * m[3] + z * m[6] + m[9],
                x * m[1] + y * m[4] + z * m[7] + m[10],
                x * m[2] + y * m[5] + z * m[8] + m[11],
            ]
        })
    };
    let points: Vec<[f64; 3]> = (0..mesh.vertex_count()).filter_map(|i| mesh.vertex(i)).map(moved).collect();
    let turned = |[a, b, c]: [u64; 3]| if mirrored { [a, c, b] } else { [a, b, c] };
    let triangles: Vec<[u64; 3]> = mesh.triangles().map(turned).collect();
    Mesh::from_points(FrameRef::from_bytes([0; 16]), &points, &triangles).map_err(bad)
}
