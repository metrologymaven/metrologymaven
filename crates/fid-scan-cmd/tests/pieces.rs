//! A nominal whose file gives every triangle vertices of its own is one surface all the same. What a version recorded
//! that did not know that is computed again as it was.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::{FrameRef, Mesh};
use fid_scan_cmd::{Element, Project};
use synth::*;

/// A block of 10 by 10 by 10 mm. With `loose` triangles no two of them share a vertex.
fn block(loose: bool) -> Element {
    let at = |k: u64| [k & 1, k >> 1 & 1, k >> 2].map(|bit| 0.01 * bit as f64);
    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [1, 3, 7, 5], [3, 2, 6, 7], [2, 0, 4, 6]];
    let faces: Vec<[u64; 3]> = sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();
    let (points, faces) = if loose {
        let points = faces.iter().flatten().map(|v| at(*v)).collect();
        (points, (0..12).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect())
    } else {
        ((0..8).map(at).collect::<Vec<_>>(), faces)
    };
    mesh(Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap())
}

#[test]
fn a_surface_in_pieces_has_an_inside() {
    let line = |method: &str| {
        format!("compare surface-cad --actual {} --nominal {} --method {method} --max-distance 0.001 --max-angle 3 --alignment none", id(1), id(2))
    };
    let mut p = Project::default();
    // 0.05 mm inside the material: over a diagonal, near an edge of the block, and over the middle of a triangle.
    p.elements.insert(id(1), cloud(&[[0.005, 0.005, 0.00995], [0.00995, 0.004, 0.00994], [0.007, 0.002, 0.00995]]));
    p.elements.insert(id(2), block(false));
    let mut loose = p.clone();
    loose.elements.insert(id(2), block(true));
    let number = |r: &fid_canon::CValue, k: &str| num(field(r, k));
    for method in ["shortest", "normal"] {
        let (_, whole) = cli(&mut p, &line(method)).unwrap();
        let (_, pieces) = cli(&mut loose, &line(method)).unwrap();
        for (r, name) in [(&whole, "whole"), (&pieces, "pieces")] {
            assert_eq!(number(r, "valid"), 3., "{name} {method}");
            assert!((number(r, "min") + 5e-5).abs() < 1e-9 && (number(r, "max") + 5e-5).abs() < 1e-9, "{name}: {r:?}");
        }
    }
}

#[test]
fn an_earlier_result_stays_and_the_right_one_goes_beside_it() {
    let mut old = Project { pieces: true, ..Project::default() };
    old.elements.insert(id(1), cloud(&[[0.005, 0.005, 0.00995]]));
    old.elements.insert(id(2), block(true));
    let start = old.clone();
    let line =
        format!("compare surface-cad --actual {} --nominal {} --method shortest --max-distance 0.001 --max-angle 3 --alignment none", id(1), id(2));
    let (first, report) = cli(&mut old, &line).unwrap();
    // The wrong sign of the earlier version.
    assert!(num(field(&report, "max")) > 0.);
    let recorded = old.journal.last().unwrap().clone();
    // Not marked as earlier, it would be another result.
    let mut new = Project { pieces: false, ..start.clone() };
    assert!(new.replay(&recorded).is_err());
    let mut new = start;
    new.replay(&recorded).unwrap();
    new.pieces = false;
    let (second, report) = cli(&mut new, &line).unwrap();
    assert!(num(field(&report, "max")) < 0.);
    assert_ne!(first, second);
    assert!(first.iter().chain(&second).all(|k| new.elements.contains_key(k)));
}
