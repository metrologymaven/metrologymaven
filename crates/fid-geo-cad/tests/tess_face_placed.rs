//! GEO.CAD.TESS.FACE on derived pcurves at many placements: every face of a sound solid
//! meshes, however the solid is turned.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/solids.rs"]
mod solids;

use std::collections::BTreeSet;

use fid_geo_cad::{derive_pcurves, mesh_face, tessellate_edges, EdgeTessParams, FaceIx, FaceMeshParams, DEFAULT_TOL_M};
use solids::{turns, Shape, IDENTITY, SKEW};

fn faults(shape: Shape, places: usize) -> Vec<String> {
    let mut out = Vec::new();
    for at in [IDENTITY, SKEW].into_iter().chain(turns(places)) {
        let body = shape.body(at).unwrap().body;
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        let ep = EdgeTessParams::new(1e-5, 0.2).unwrap();
        let edges = tessellate_edges(&body, &pc, &ep).unwrap();
        for f in body.loops().iter().map(|l| l.face()).collect::<BTreeSet<FaceIx>>() {
            let params = FaceMeshParams::new(1e-5).unwrap();
            if let Err(e) = mesh_face(&body, &pc, &edges, f, &params) {
                out.push(format!("{at:?} face {}: {:?}", f.index(), e.reason));
            }
        }
    }
    out
}

fn check(shape: Shape) {
    let bad = faults(shape, 5);
    assert!(bad.is_empty(), "{shape:?}: {} faces, first {}", bad.len(), bad[0]);
}

#[test]
fn prisms_and_rounds() {
    check(Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0));
    check(Shape::Fillet4(50.0, 30.0, 12.0, 4.0, false));
    check(Shape::Round(20.0, 14.0, 9.0, 3.0));
}

#[test]
fn turned_solids() {
    check(Shape::Cylinder(12.5, 30.0));
    check(Shape::Cone(15.0, 6.0, 20.0));
    check(Shape::Sphere(17.0));
}

/// The triangles of a pointed cone meet at the apex; `tess_cut.rs` checks the mesh itself.
#[test]
fn pointed_cones() {
    check(Shape::Cone(9.0, 0.0, 14.0));
    check(Shape::HalfCone(9.0, 14.0));
}
