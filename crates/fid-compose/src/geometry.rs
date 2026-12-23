//! Imported values as geometry, for the commands that select, describe and transform elements
//! ([`fid_geo_cmd::document`]).

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_geo_cmd::document::{Decode, Unknown};
use fid_geo_types::{FrameRef, GeometryElement, Mesh};
use fid_io_mesh::tmf::{self, Item};
use fid_io_reg::{Budget, Principal};

use crate::assets::Assets;
use crate::interop::{bad, imports};
use std::sync::Arc;

/// The type of an imported mesh.
const MESH_TYPE: &str = "geo.mesh";

/// Reads the imported geometry of a value: from the project store, or from the event of an earlier version.
pub(crate) fn decoder(assets: Option<Arc<Assets>>) -> Decode {
    Arc::new(move |of: Unknown<'_>| {
        (of.element_type == MESH_TYPE).then(|| match of.value {
            CValue::Null => Ok(Vec::new()),
            CValue::Str(_) => Ok(vec![GeometryElement::Mesh(inline(of.value)?)]),
            _ => {
                let assets = assets.as_ref().ok_or_else(|| bad("this project has no store for imported geometry"))?;
                let meshes = assets.meshes(of.view, of.element, of.digest, of.value)?;
                Ok(meshes.iter().map(|mesh| GeometryElement::Mesh(Mesh::clone(mesh))).collect())
            }
        })
    })
}

/// A 3MF mesh that an earlier version kept in the event of its import.
fn inline(value: &CValue) -> Result<Mesh, BusError> {
    let bytes = imports::mesh_blob(value)?;
    let mut budget = Budget::new(Principal::Script, &Default::default()).map_err(bad)?;
    let item = tmf::decode_item(&bytes, &mut budget).map_err(|e| bad(e.code))?;
    in_world(&item)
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The unit cube of 1 mm in the file, with `frames` instead of its own.
    fn cube(file: &[u8], frames: Option<Vec<tmf::Transform>>) -> Mesh {
        let mut budget = Budget::new(Principal::Script, &Default::default()).unwrap();
        let mut item = tmf::read(file, None, false, &mut budget).unwrap().items.remove(0);
        item.frames = frames.unwrap_or(item.frames);
        in_world(&item).unwrap()
    }

    fn volume(mesh: &Mesh) -> f64 {
        let p = |i| mesh.vertex(i).unwrap();
        let six = |[a, b, c]: [u64; 3]| {
            let (a, b, c) = (p(a), p(b), p(c));
            a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])
        };
        mesh.triangles().map(six).sum::<f64>() / 6.0
    }

    /// By hand: the component is moved by 10 mm in x, then the item turns x to y and y to -x and
    /// moves by 15 mm in y.
    #[test]
    fn a_component_is_placed_from_the_inside_out() {
        let file = include_bytes!("../../../fixtures/io/mesh/tmf/component.3mf");
        let b = cube(file, None).aabb().unwrap();
        for (got, want) in b.min().iter().chain(&b.max()).zip([-0.001, 0.025, 0.0, 0.0, 0.026, 0.001]) {
            assert!((got - want).abs() < 1e-12, "{b:?}");
        }
    }

    #[test]
    fn a_mirrored_part_keeps_its_outside() {
        let file = include_bytes!("../../../fixtures/io/mesh/tmf/cube_mm.3mf");
        let mirror = [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        for frames in [vec![tmf::IDENTITY], vec![mirror], vec![mirror, mirror], vec![tmf::IDENTITY, mirror]] {
            assert!((volume(&cube(file, Some(frames))) - 1e-9).abs() < 1e-18);
        }
    }
}
