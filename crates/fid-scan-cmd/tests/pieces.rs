//! A nominal whose file gives every triangle vertices of its own is one surface all the same.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use synth::*;

type V3 = [f64; 3];
type Faces = Vec<[V3; 3]>;

/// A block of 10 by 10 by 10 mm at `low`.
fn block(low: V3) -> Faces {
    let at = |k: usize| std::array::from_fn(|i| low[i] + 0.01 * (k >> i & 1) as f64);
    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [1, 3, 7, 5], [3, 2, 6, 7], [2, 0, 4, 6]];
    sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c].map(at), [a, c, d].map(at)]).collect()
}
/// The mesh in which triangles of the same group share their vertices.
fn grouped<K: PartialEq>(faces: &Faces, group: impl Fn(usize, &[V3; 3]) -> K) -> Element {
    let (mut keys, mut points, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    for (i, t) in faces.iter().enumerate() {
        triangles.push(t.map(|p| {
            let known = (0..points.len()).find(|k| points[*k] == p && keys[*k] == group(i, t));
            known.unwrap_or_else(|| {
                points.push(p);
                keys.push(group(i, t));
                points.len() - 1
            }) as u64
        }));
    }
    mesh(Mesh::from_points(FRAME, &points, &triangles).unwrap())
}
/// The plane in which a triangle lies.
fn plane(t: &[V3; 3]) -> (usize, i64) {
    let k = (0..3).find(|k| t[0][*k] == t[1][*k] && t[1][*k] == t[2][*k]).unwrap();
    (k, (t[0][k] * 1e6).round() as i64)
}

#[test]
fn a_surface_in_pieces_has_an_inside() {
    let line = |method: &str| {
        format!("compare surface-cad --actual {} --nominal {} --method {method} --max-distance 0.001 --max-angle 3 --alignment none", id(1), id(2))
    };
    let mut p = Project::default();
    // 0.05 mm inside the material: over a diagonal, near an edge of the block, and over the middle of a triangle.
    p.elements.insert(id(1), cloud(&[[0.005, 0.005, 0.00995], [0.00995, 0.004, 0.00994], [0.007, 0.002, 0.00995]]));
    p.elements.insert(id(2), grouped(&block([0.; 3]), |_, _| 0));
    let mut loose = p.clone();
    loose.elements.insert(id(2), grouped(&block([0.; 3]), |i, _| i));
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

/// Two blocks that touch along an edge, in a file that gives each plane vertices of its own: only that edge has no side.
#[test]
fn parts_that_touch_along_an_edge_keep_their_values() {
    let both: Faces = [block([0.; 3]), block([0.01, 0.01, 0.])].concat();
    let mut p = Project::default();
    p.elements.insert(id(1), cloud(&[[0.005, 0.005, 0.00995], [0.015, 0.012, 0.00995], [0.002, 0.007, 0.01005]]));
    for (k, name) in ["planes", "loose", "each block"].iter().enumerate() {
        let nominal = match k {
            0 => grouped(&both, |_, t| plane(t)),
            1 => grouped(&both, |i, _| i),
            _ => grouped(&both, |i, _| i / 12),
        };
        p.elements.insert(id(2 + k as u128), nominal);
        let line = format!(
            "compare surface-cad --actual {} --nominal {} --method shortest --max-distance 0.001 --max-angle 3 --alignment none",
            id(1),
            id(2 + k as u128)
        );
        let (_, r) = cli(&mut p, &line).unwrap();
        assert_eq!(num(field(&r, "valid")), 3., "{name}: {r:?}");
        assert!((num(field(&r, "min")) + 5e-5).abs() < 1e-9 && (num(field(&r, "max")) - 5e-5).abs() < 1e-9, "{name}");
    }
}

/// One triangle the wrong way round: a measured surface is used without it, however its file splits it; a nominal has
/// no outer side then, and the report says why there is no value.
#[test]
fn a_reversed_triangle_takes_no_word_away() {
    let mut faces = block([0.; 3]);
    faces[0].swap(0, 1);
    let mut p = Project::default();
    p.elements.insert(id(1), cloud(&[[0.005, 0.002, 0.01005], [0.002, 0.005, 0.01005]]));
    p.elements.insert(id(2), grouped(&faces, |_, _| 0));
    p.elements.insert(id(3), grouped(&faces, |i, _| i));
    for k in [2, 3] {
        let run = |p: &mut Project, command: &str, role: &str| {
            let how = "--method shortest --max-distance 0.001 --max-angle 3 --alignment none";
            cli(p, &format!("compare {command} --actual {} --{role} {} {how}", id(1), id(k))).unwrap().1
        };
        let seen = run(&mut p, "surface-actual", "reference");
        assert_eq!(num(field(&seen, "valid")), 2., "{k}: {seen:?}");
        let seen = run(&mut p, "surface-cad", "nominal");
        assert_eq!(num(field(&seen, "valid")), 0., "{k}: {seen:?}");
        let said = format!("{:?}", field(&seen, "attention"));
        assert!(said.contains("12 of the 12 triangles of the nominal have no outer side"), "{said}");
        assert!(said.contains("2 points have no value because"), "{said}");
    }
}
