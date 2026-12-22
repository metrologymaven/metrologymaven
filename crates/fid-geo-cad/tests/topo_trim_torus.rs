//! GEO.CAD.TOPO.TRIM on a face that is periodic in both directions: which side of a loop is
//! material must come from the loop's direction, and no loop may count in one chart copy only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/solids.rs"]
mod solids;
#[path = "common/torus.rs"]
mod torus;

use std::f64::consts::TAU;

use fid_geo_cad::{
    classify_uv, derive_pcurves, mesh_face, tessellate_edges, EdgeTessParams, FaceFailReason, FaceIx, FaceMeshParams,
    Sense, TrimClass, TrimIndex, DEFAULT_TOL_M,
};
use solids::{turns, Rng, IDENTITY, SKEW};
use torus::{holds, torus_face, Rect};

/// One window; two windows, one of them across both period lines; a patch with a hole; a patch
/// that covers most of the torus.
fn cases() -> Vec<Vec<Rect>> {
    let window = Rect::new([0.5, 0.9], [-0.4, 0.4], true);
    vec![
        vec![window],
        vec![window, Rect::new([-0.6, 0.3], [2.6, 3.9], true)],
        vec![Rect::new([0.2, 1.4], [-0.9, 0.8], false), window],
        vec![Rect::new([0.1, 6.1], [0.2, 6.2], false), Rect::new([2.0, 4.5], [1.0, 5.0], true)],
    ]
}

/// The first loop's class at seeded points of every copy, against the rectangles.
#[test]
fn every_point_is_on_its_side_of_the_loops() {
    let (mut done, mut bad) = (0, Vec::new());
    let mut rng = Rng::new("torus-trim");
    for at in [IDENTITY, SKEW].into_iter().chain(turns(20)) {
        for rects in cases() {
            for sense in [Sense::Same, Sense::Reversed] {
                // Derived pcurves, imported ones, and imported ones with every loop in another copy.
                for form in 0..3 {
                    let mut rects = rects.clone();
                    if form == 2 {
                        for (i, r) in rects.iter_mut().enumerate() {
                            r.shift = [[0, 0], [-1, 1]][i % 2];
                        }
                    }
                    let body = torus_face(at, 30.0, 10.0, sense, &rects, form > 0).unwrap();
                    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
                    let f: FaceIx = body.loops()[0].face();
                    let ix = TrimIndex::build(&body, &pc, f).unwrap();
                    assert_eq!(ix.undecidable(), None, "{at:?} {rects:?} {sense:?} {form}");
                    for _ in 0..40 {
                        let uv = [rng.within(-TAU, 2.0 * TAU), rng.within(-TAU, 2.0 * TAU)];
                        if rects.iter().any(|r| r.depth(uv).abs() < 1e-6) {
                            continue;
                        }
                        done += 1;
                        let want = if holds(&rects, uv) { TrimClass::Inside } else { TrimClass::Outside };
                        let got = classify_uv(&ix, uv[0], uv[1], 1e-8).unwrap();
                        if got != want {
                            bad.push(format!("{at:?} {rects:?} {sense:?} form {form} at {uv:?}: {got:?}"));
                        }
                    }
                }
            }
        }
    }
    assert!(done > 15_000, "{done}");
    assert!(bad.is_empty(), "{} of {done} wrong, first {}", bad.len(), bad[0]);
}

/// A patch meshes. A face bounded by windows only is refused, because the mesher has no chart
/// boundary to cut the torus open along; it must never return the windows as the face.
#[test]
fn the_mesher_never_returns_the_windows() {
    for rects in cases() {
        let patch = !rects[0].hole;
        for sense in [Sense::Same, Sense::Reversed] {
            let body = torus_face(SKEW, 30.0, 10.0, sense, &rects, false).unwrap();
            let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
            let edges = tessellate_edges(&body, &pc, &EdgeTessParams::new(1e-5, 0.2).unwrap()).unwrap();
            let f = body.loops()[0].face();
            let r = mesh_face(&body, &pc, &edges, f, &FaceMeshParams::new(1e-5).unwrap());
            if patch {
                assert!(r.unwrap().tris().len() > 10);
            } else {
                assert_eq!(r.unwrap_err().reason, FaceFailReason::CentroidNotInside { class: TrimClass::Outside });
            }
        }
    }
}
