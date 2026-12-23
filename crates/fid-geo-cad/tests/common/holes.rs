//! Plates with many holes, for tests of planes with many loops.
#![allow(dead_code)]

use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};

const PI: f64 = std::f64::consts::PI;
/// Pitch of the holes, thickness of the plate and radius of a hole, metres.
pub const PITCH: f64 = 0.01;
pub const THICK: f64 = 0.005;
pub const R: f64 = 0.002;

fn line(origin: [f64; 3], along: [f64; 3], side: [f64; 3]) -> Option<CurveDef> {
    CurveDef::analytic(CurveParams::Line { frame: Frame { origin, axis: side, ref_dir: along } }).ok()
}

fn flat(origin: [f64; 3], axis: [f64; 3], ref_dir: [f64; 3]) -> SurfaceDef {
    SurfaceDef::analytic(SurfaceParams::Plane { frame: Frame { origin, axis, ref_dir } }).unwrap()
}

const X: [f64; 3] = [1.0, 0.0, 0.0];
const UP: [f64; 3] = [0.0, 0.0, 1.0];

/// The holes of a plate of `nx` by `ny`: every second one is a little smaller.
pub fn holes(nx: usize, ny: usize) -> Vec<([f64; 2], f64)> {
    let mid = |k: usize| k as f64 * PITCH + PITCH / 2.0;
    (0..nx * ny).map(|k| ([mid(k % nx), mid(k / nx)], if k % 2 == 0 { R } else { 0.7 * R })).collect()
}

/// One side of the plate at height `z`: a face with the outline and a circle for every hole. Gives the
/// edges and first vertices of the outline and of the rims.
#[allow(clippy::type_complexity)]
fn side(b: &mut BodyBuilder, size: [f64; 2], holes: &[([f64; 2], f64)], z: f64) -> (usize, [Vec<usize>; 4]) {
    let corners = [[0.0, 0.0], [size[0], 0.0], size, [0.0, size[1]]];
    let vs: Vec<usize> = corners.iter().map(|c| b.add_vertex([c[0], c[1], z], None)).collect();
    let ring: Vec<usize> = (0..4)
        .map(|k| {
            let (p, q) = (corners[k], corners[(k + 1) % 4]);
            let len = (q[0] - p[0]).abs() + (q[1] - p[1]).abs();
            let d = [(q[0] - p[0]) / len, (q[1] - p[1]) / len, 0.0];
            b.add_edge(line([p[0], p[1], z], d, UP), vs[k], vs[(k + 1) % 4], [0.0, len], None)
        })
        .collect();
    let (mut tips, mut rims) = (Vec::new(), Vec::new());
    for &(c, radius) in holes {
        let v = b.add_vertex([c[0] + radius, c[1], z], None);
        let frame = Frame { origin: [c[0], c[1], z], axis: UP, ref_dir: X };
        let circle = CurveDef::analytic(CurveParams::Circle { frame, radius }).unwrap();
        tips.push(v);
        rims.push(b.add_edge(Some(circle), v, v, [0.0, 2.0 * PI], None));
    }
    let top = z > 0.0;
    let (outer, inner) = if top { (Sense::Same, Sense::Reversed) } else { (Sense::Reversed, Sense::Same) };
    let mut run = ring.clone();
    if !top {
        run.reverse();
    }
    let cs = run.iter().map(|&e| b.add_coedge(e, outer, None, None)).collect();
    let mut loops = vec![b.add_loop(cs, true, None)];
    for &e in &rims {
        let c = b.add_coedge(e, inner, None, None);
        loops.push(b.add_loop(vec![c], false, None));
    }
    let face = b.add_face(flat([0.0, 0.0, z], [0.0, 0.0, if top { 1.0 } else { -1.0 }], X), Sense::Same, loops, None);
    (face, [vs, ring, tips, rims])
}

/// The upper side of the plate alone, and its area.
pub fn sheet(nx: usize, ny: usize) -> (Body, f64) {
    let size = [nx as f64 * PITCH, ny as f64 * PITCH];
    let holes = holes(nx, ny);
    let mut b = BodyBuilder::new([3; 16]);
    let (face, _) = side(&mut b, size, &holes, THICK);
    b.add_shell(vec![face], false);
    (b.build().unwrap(), size[0] * size[1] - holes.iter().map(|h| PI * h.1 * h.1).sum::<f64>())
}

/// The plate with the holes right through, and the area of its upper side.
pub fn plate(nx: usize, ny: usize) -> (Body, f64) {
    let size = [nx as f64 * PITCH, ny as f64 * PITCH];
    let holes = holes(nx, ny);
    let mut b = BodyBuilder::new([3; 16]);
    let (low, [lv, lring, lt, lrims]) = side(&mut b, size, &holes, 0.0);
    let (high, [hv, hring, ht, hrims]) = side(&mut b, size, &holes, THICK);
    let mut faces = vec![low, high];
    let corners = [[0.0, 0.0], [size[0], 0.0], size, [0.0, size[1]]];
    let posts: Vec<usize> = (0..4)
        .map(|k| b.add_edge(line([corners[k][0], corners[k][1], 0.0], UP, X), lv[k], hv[k], [0.0, THICK], None))
        .collect();
    for k in 0..4 {
        let axis = [[0.0, -1.0, 0.0], X, [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]][k];
        let cs = [(lring[k], true), (posts[(k + 1) % 4], true), (hring[k], false), (posts[k], false)]
            .map(|(e, same)| b.add_coedge(e, if same { Sense::Same } else { Sense::Reversed }, None, None));
        let lp = b.add_loop(cs.to_vec(), true, None);
        faces.push(b.add_face(flat([corners[k][0], corners[k][1], 0.0], axis, UP), Sense::Same, vec![lp], None));
    }
    for (k, &(c, radius)) in holes.iter().enumerate() {
        let seam = b.add_edge(line([c[0] + radius, c[1], 0.0], UP, X), lt[k], ht[k], [0.0, THICK], None);
        let cs = [(lrims[k], false), (seam, true), (hrims[k], true), (seam, false)]
            .map(|(e, same)| b.add_coedge(e, if same { Sense::Same } else { Sense::Reversed }, None, None));
        let lp = b.add_loop(cs.to_vec(), true, None);
        let frame = Frame { origin: [c[0], c[1], 0.0], axis: UP, ref_dir: X };
        let s = SurfaceDef::analytic(SurfaceParams::Cylinder { frame, radius }).unwrap();
        faces.push(b.add_face(s, Sense::Reversed, vec![lp], None));
    }
    b.add_shell(faces, true);
    (b.build().unwrap(), size[0] * size[1] - holes.iter().map(|h| PI * h.1 * h.1).sum::<f64>())
}

/// A plane face with the outline of `size` and rectangular openings between two corners.
pub fn slotted(size: [f64; 2], slots: &[[f64; 4]]) -> (Body, f64) {
    let mut b = BodyBuilder::new([3; 16]);
    let mut loops = Vec::new();
    let mut area = size[0] * size[1];
    let all = core::iter::once([0.0, 0.0, size[0], size[1]]).chain(slots.iter().copied());
    for (k, [x0, y0, x1, y1]) in all.enumerate() {
        let mut c = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        if k > 0 {
            c.reverse();
            area -= (x1 - x0) * (y1 - y0);
        }
        let vs = c.map(|p| b.add_vertex([p[0], p[1], THICK], None));
        let cs = (0..4)
            .map(|k| {
                let (p, q) = (c[k], c[(k + 1) % 4]);
                let len = (q[0] - p[0]).abs() + (q[1] - p[1]).abs();
                let d = [(q[0] - p[0]) / len, (q[1] - p[1]) / len, 0.0];
                let e = b.add_edge(line([p[0], p[1], THICK], d, UP), vs[k], vs[(k + 1) % 4], [0.0, len], None);
                b.add_coedge(e, Sense::Same, None, None)
            })
            .collect();
        loops.push(b.add_loop(cs, k == 0, None));
    }
    let f = b.add_face(flat([0.0, 0.0, THICK], UP, X), Sense::Same, loops, None);
    b.add_shell(vec![f], false);
    (b.build().unwrap(), area)
}
