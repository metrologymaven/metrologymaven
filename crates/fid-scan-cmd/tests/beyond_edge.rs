//! SCAN.CMP.ACT: beyond the edge of a reference scan, and over a hole in it, there is nothing to compare with. Such a
//! point has no deviation and is counted.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use synth::*;

type V3 = [f64; 3];
const SCAN: V3 = [0., 0., 1.];

fn turned([x, y, z]: V3) -> V3 {
    let r = [[-15., 0., 20.], [16., -15., 12.], [12., 20., 9.]].map(|row: V3| row.map(|v| v / 25.));
    [0, 1, 2].map(|k| r[k][0] * x + r[k][1] * y + r[k][2] * z)
}
/// A flat square grid of n x n points, `side` mm wide, around the origin, without the cells that `hole` names.
fn plate(put: fn(V3) -> V3, n: usize, side: f64, z: f64, hole: impl Fn(f64, f64) -> bool) -> (Vec<V3>, Vec<[u64; 3]>) {
    let at = |i: usize| (i as f64 / (n - 1) as f64 - 0.5) * side * 1e-3;
    let points = (0..n * n).map(|k| put([at(k % n), at(k / n), z * 1e-3])).collect();
    let mut faces = Vec::new();
    for (i, j) in (0..n - 1).flat_map(|j| (0..n - 1).map(move |i| (i, j))) {
        let middle = [(at(i) + at(i + 1)) * 500., (at(j) + at(j + 1)) * 500.];
        if hole(middle[0], middle[1]) {
            continue;
        }
        let a = (j * n + i) as u64;
        let n = n as u64;
        faces.extend([[a, a + 1, a + n + 1], [a, a + n + 1, a + n]]);
    }
    (points, faces)
}
/// Whether a point of the scan lies over a reference 10 mm wide with a hole of 4 mm, or at most `more` mm beside it.
fn over([x, y]: [f64; 2], hole: bool, more: f64) -> bool {
    let within = |half: f64| x.abs() <= half + 1e-9 && y.abs() <= half + 1e-9;
    let in_hole = hole && x.abs() < 2. - more - 1e-9 && y.abs() < 2. - more - 1e-9;
    within(5. + more) && !in_hole
}

#[test]
fn what_sticks_out_beyond_a_reference_scan_has_no_deviation() {
    for put in [(|p| p) as fn(V3) -> V3, turned] {
        for hole in [false, true] {
            let cut = move |x: f64, y: f64| hole && x.abs() < 2. && y.abs() < 2.;
            let (points, faces) = plate(put, 51, 10., 0., cut);
            // The scan is 11.8 mm wide with points every 0.2 mm, 0.05 mm above; some of them are right above a rim.
            let (above, over_faces) = plate(put, 60, 11.8, 0.05, |_, _| false);
            let flat: Vec<[f64; 2]> =
                (0..3600).map(|k| [k % 60, k / 60].map(|i| (f64::from(i) / 59. - 0.5) * 11.8)).collect();
            let points_over = |more: f64| flat.iter().filter(|q| over(**q, hole, more)).count() as f64;
            let expected = points_over(0.);
            for reference in ["mesh", "cloud"] {
                let mut p = Project::default();
                // The points of a mesh with a hole are all there; those of a cloud are the ones that faces use.
                let used: Vec<bool> = (0..points.len() as u64).map(|i| faces.iter().any(|f| f.contains(&i))).collect();
                let of: Element = if reference == "mesh" {
                    mesh(Mesh::from_points(FRAME, &points, &faces).unwrap())
                } else {
                    let there: Vec<V3> = points.iter().zip(&used).filter(|(_, u)| **u).map(|(p, _)| *p).collect();
                    oriented(&there, &vec![put(SCAN); there.len()])
                };
                p.elements.insert(id(1), of);
                p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &above, &over_faces).unwrap()));
                let line = format!(
                    "compare surface-actual --actual {} --reference {} --method normal --max-distance 2mm",
                    id(2),
                    id(1)
                );
                let (made, report) = cli(&mut p, &line).unwrap();
                let of = |k: &str| num(field(&report, k));
                let what = format!("{reference}, hole {hole}: {report:?}");
                // A cloud has no edge: a point may be as far beside its nearest one as that is from its fourth
                // neighbour, which is two steps of 0.2 mm at a corner.
                let most = if reference == "mesh" { expected } else { points_over(0.4) };
                assert!((expected..=most).contains(&of("valid")), "{expected} to {most} for {what}");
                assert_eq!(of("valid") + of("no_match"), 3600., "{what}");
                for k in ["min", "max", "mean"] {
                    assert!((of(k) - 5e-5).abs() < 1e-9, "{k}: {what}");
                }
                // All of them are told as such, except the corners that are further away than is looked for.
                let beyond = field(&report, "beyond_edge");
                assert_eq!(num(field(beyond, "count")), of("no_match"), "{what}");
                let note = string(field(beyond, "note"));
                assert!(note.contains("beyond the edge of ") && note.contains("over a hole in it"), "{what}");
                // Of a cloud nobody can say more than that.
                assert_eq!(note.contains("too uneven to judge"), reference == "cloud", "{what}");
                assert_eq!(field(&report, "not_judged"), &V::Null, "{what}");
                assert!(p.elements.contains_key(&made[0]));
            }
        }
    }
}
