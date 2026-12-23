//! GEO.CAD.TOPO.TRIM on a face that is periodic in both directions: which side of a loop is
//! material must come from the loop's direction, and no loop may count in one chart copy only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/solids.rs"]
mod solids;
#[path = "common/torus.rs"]
mod torus;

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use fid_geo_cad::{
    derive_pcurves, mesh_face, tessellate_edges, validate, EdgeTessParams, FaceIx, FaceMeshParams, Sense, TrimClass,
    TrimIndex, DEFAULT_TOL_M, DEFAULT_VALID_TOL_M,
};
use solids::{turns, Rng, Shape, IDENTITY, SKEW};
use torus::{band_face, holds, torus_face, Band, Rect};

/// `classify_uv`; wherever that says inside or outside, `inside_uv` has to say the same (REQ-006).
fn classify_uv(index: &fid_geo_cad::TrimIndex, u: f64, v: f64, tol: f64) -> Result<TrimClass, fid_geo_cad::TrimError> {
    let class = fid_geo_cad::classify_uv(index, u, v, tol);
    if let Ok(c @ (TrimClass::Inside | TrimClass::Outside)) = class {
        assert_eq!(fid_geo_cad::inside_uv(index, u, v), Ok(c == TrimClass::Inside), "({u:e}, {v:e})");
    }
    class
}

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

/// Bands round the tube and round the axis, thin to nearly whole, with and without a seam, with
/// windows, and one whose circles start anywhere.
#[test]
fn bands_that_wind() {
    let (mut done, mut bad) = (0, Vec::new());
    let mut rng = Rng::new("torus-bands");
    let window = |round: usize, [lo, hi]: [f64; 2]| {
        let (a, b) = ([lo + 0.3 * (hi - lo), lo + 0.6 * (hi - lo)], [2.0, 2.9]);
        if round == 1 {
            Rect::new(a, b, true)
        } else {
            Rect::new(b, a, true)
        }
    };
    for at in [IDENTITY, SKEW].into_iter().chain(turns(8)) {
        for round in [0, 1] {
            for range in [[0.3, 1.4], [-0.5, 0.01], [0.2, 6.2], [2.0, 2.0 + 1e-3], [0.0, FRAC_PI_2], [-PI, 0.0]] {
                for seam in [false, true] {
                    for start in [0.0, PI, rng.within(0.1, 1.5)] {
                        for windows in [vec![], vec![window(round, range)]] {
                            for sense in [Sense::Same, Sense::Reversed] {
                                let band = Band { round, range, start, seam };
                                let body = band_face(at, 30.0, 10.0, sense, band, &windows).unwrap();
                                let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
                                let ix = TrimIndex::build(&body, &pc, body.loops()[0].face()).unwrap();
                                let name = format!("{at:?} {band:?} {windows:?} {sense:?}");
                                assert_eq!(ix.undecidable(), None, "{name}");
                                let v = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
                                assert!(v.defects.is_empty() && v.unchecked.is_empty(), "{name}: {v:?}");
                                for i in 0..16 {
                                    let mut uv = [rng.within(-TAU, 2.0 * TAU), rng.within(-TAU, 2.0 * TAU)];
                                    if i % 4 == 0 {
                                        // Level with the corners, and in the band.
                                        uv[round] = start;
                                        uv[1 - round] = rng.within(range[0], range[1]);
                                    }
                                    let d = band.depth(uv);
                                    let near = windows.iter().any(|r| r.depth(uv).abs() < 1e-6);
                                    if d.abs() < 1e-6 || near {
                                        continue;
                                    }
                                    done += 1;
                                    let inside = d > 0.0 && holds(&windows, uv);
                                    let want = if inside { TrimClass::Inside } else { TrimClass::Outside };
                                    let got = classify_uv(&ix, uv[0], uv[1], 1e-8).unwrap();
                                    if got != want {
                                        bad.push(format!("{name} at {uv:?}: {got:?}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(done > 15_000, "{done}");
    assert!(bad.is_empty(), "{} of {done} wrong, first {}", bad.len(), bad[0]);
}

/// A whole torus, bounded only by its two seams: every point is on it.
#[test]
fn a_whole_torus() {
    let mut rng = Rng::new("torus-whole");
    for at in [IDENTITY, SKEW].into_iter().chain(turns(100)) {
        let body = Shape::Torus(30.0, 7.0).body(at).unwrap().body;
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        let ix = TrimIndex::build(&body, &pc, body.loops()[0].face()).unwrap();
        let v = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
        assert!(v.defects.is_empty() && v.unchecked.is_empty(), "{at:?}: {v:?}");
        for _ in 0..40 {
            let uv = [rng.within(-TAU, 2.0 * TAU), rng.within(-TAU, 2.0 * TAU)];
            assert_eq!(classify_uv(&ix, uv[0], uv[1], 1e-8), Ok(TrimClass::Inside), "{at:?} {uv:?}");
        }
        assert_eq!(classify_uv(&ix, 0.0, 0.0, 1e-8), Ok(TrimClass::Inside), "{at:?}: the corner of the seams");
    }
}

/// The mesh covers the material and never the windows, whichever of the two the loops run round.
#[test]
fn the_mesher_never_returns_the_windows() {
    for rects in cases() {
        for sense in [Sense::Same, Sense::Reversed] {
            let body = torus_face(SKEW, 30.0, 10.0, sense, &rects, false).unwrap();
            let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
            let edges = tessellate_edges(&body, &pc, &EdgeTessParams::new(1e-5, 0.2).unwrap()).unwrap();
            let f = body.loops()[0].face();
            let m = mesh_face(&body, &pc, &edges, f, &FaceMeshParams::new(1e-5).unwrap()).unwrap();
            assert!(m.tris().len() > 10);
            for t in m.tris() {
                let uv = t.map(|v| m.verts()[v as usize].uv());
                let c = [0, 1].map(|i| (uv[0][i] + uv[1][i] + uv[2][i]) / 3.0);
                assert!(holds(&rects, c), "{rects:?} {sense:?} at {c:?}");
            }
        }
    }
}
