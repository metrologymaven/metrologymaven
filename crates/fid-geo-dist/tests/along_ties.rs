//! `SignTarget::project_along_ties`: the directional projection of GEO.DIST.BATCH (REQ-003,
//! pinned rule 4) with the count of exact ties it broke. Added for ALN.RPS.VECTOR.SURF, which
//! reports every tie-break (its REQ-004). Hand-labelled from rule 4 on dyadic squares, where
//! every intersection parameter is exact.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_dist::{MeshTarget, Projection, ProjectionOptions, SignTarget};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh};

fn frame() -> FrameRef {
    FrameRef::from_bytes([3; 16])
}

/// Two unit squares, each split along its diagonal x = y: triangles 0 and 1 at `z = z0`,
/// triangles 2 and 3 at `z = z1`.
fn squares(z0: f64, z1: f64) -> (Mesh, PrimitiveBvh) {
    let verts = [
        [0.0, 0.0, z0],
        [1.0, 0.0, z0],
        [1.0, 1.0, z0],
        [0.0, 1.0, z0],
        [0.0, 0.0, z1],
        [1.0, 0.0, z1],
        [1.0, 1.0, z1],
        [0.0, 1.0, z1],
    ];
    let tris = [[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
    let mesh = Mesh::from_points(frame(), &verts, &tris).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &[0, 1, 2, 3], 1).unwrap();
    (mesh, bvh)
}

fn hit_of(p: &Projection) -> (u64, f64) {
    match p {
        Projection::Hit(h) => (h.entity_id, h.signed_distance),
        Projection::NoHit => panic!("no hit"),
    }
}

#[test]
fn ties_are_counted_and_reset_by_a_nearer_hit() {
    let opts = ProjectionOptions::default();
    let up = [0.0, 0.0, 1.0];
    // The far square has the lower triangle indices, so its tie is seen first and must be
    // forgotten when the nearer square's triangles come.
    let (mesh, bvh) = squares(1.0, 0.0);
    let t = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    let p = [0.5, 0.5, 0.25];
    let (r, ties) = t.project_along_ties(p, up, &opts).unwrap();
    assert_eq!(hit_of(&r), (2, -0.25));
    assert_eq!(ties, 1, "triangle 3 meets the line at the same |t| and loses to 2");
    assert_eq!(r, t.project_along_brute(p, up, &opts).unwrap(), "the same result as rule 4");
    // Equidistant squares: all four triangles tie.
    let (mesh, bvh) = squares(1.0, -1.0);
    let t = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    let (r, ties) = t.project_along_ties([0.5, 0.5, 0.0], up, &opts).unwrap();
    assert_eq!(hit_of(&r), (0, 1.0));
    assert_eq!(ties, 3);
    // Off the diagonal: no tie, the nearer square wins.
    let (r, ties) = t.project_along_ties([0.75, 0.25, 0.5], up, &opts).unwrap();
    assert_eq!(hit_of(&r), (0, 0.5));
    assert_eq!(ties, 0);
    // No hit within the maximum distance: no ties are reported.
    let near = ProjectionOptions { max_distance: Some(0.5), ..ProjectionOptions::default() };
    let (r, ties) = t.project_along_ties([0.5, 0.5, 0.0], up, &near).unwrap();
    assert_eq!((r, ties), (Projection::NoHit, 0));
    // The line misses everything.
    let (r, ties) = t.project_along_ties([2.0, 0.5, 0.0], up, &opts).unwrap();
    assert_eq!((r, ties), (Projection::NoHit, 0));
    // Refusals are the same as `project_along`'s.
    let e = t.project_along_ties([0.5, 0.5, 0.0], [0.0; 3], &opts).unwrap_err();
    assert_eq!(e.code(), "invalid_direction");
}
