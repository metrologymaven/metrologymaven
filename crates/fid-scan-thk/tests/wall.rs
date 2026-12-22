//! Wall thickness of shapes with a closed-form answer, thread invariance, and the field builder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_geo_dist::batch::BatchConfig;
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_scan_cmp::DevStatus;
use fid_scan_thk::ray::ray_thickness;
use fid_scan_thk::sphere::sphere_thickness;
use fid_scan_thk::{
    stats, Definition, Limits, SurfaceView, ThicknessField, ThicknessFieldBuilder, ThicknessProvenance, WallParams,
};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

const F: FrameRef = FrameRef::from_bytes([1; 16]);

fn provenance(definition: Definition) -> ThicknessProvenance {
    ThicknessProvenance { definition, params: vec![], sources: vec![], alignment: None }
}
fn measure(s: &SurfaceView<'_>, d: Definition, params: &WallParams, threads: usize) -> ThicknessField {
    let mut out = ThicknessFieldBuilder::new(s.len(), provenance(d));
    let config = BatchConfig { threads, ..BatchConfig::default() };
    let method = if d == Definition::Ray { ray_thickness } else { sphere_thickness };
    method(s, params, None, &config, &AtomicBool::new(false), &mut out).unwrap();
    out.finish().unwrap()
}

/// Two concentric spheres made of the same subdivided octahedron, normals out of the material.
fn shell(outer: f64, inner: f64) -> (Mesh, usize) {
    let mut dirs: Vec<[f64; 3]> =
        vec![[1., 0., 0.], [0., 1., 0.], [-1., 0., 0.], [0., -1., 0.], [0., 0., 1.], [0., 0., -1.]];
    let mut faces: Vec<[usize; 3]> =
        vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4], [1, 0, 5], [2, 1, 5], [3, 2, 5], [0, 3, 5]];
    for _ in 0..5 {
        let mut mid = BTreeMap::new();
        let mut half = |a: usize, b: usize, dirs: &mut Vec<[f64; 3]>| {
            *mid.entry((a.min(b), a.max(b))).or_insert_with(|| {
                let m: [f64; 3] = std::array::from_fn(|k| dirs[a][k] + dirs[b][k]);
                let l = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                dirs.push(m.map(|v| v / l));
                dirs.len() - 1
            })
        };
        faces = faces
            .iter()
            .flat_map(|&[a, b, c]| {
                let (x, y, z) = (half(a, b, &mut dirs), half(b, c, &mut dirs), half(c, a, &mut dirs));
                [[a, x, z], [x, b, y], [z, y, c], [x, y, z]]
            })
            .collect();
    }
    let n = dirs.len();
    let points: Vec<[f64; 3]> =
        [outer, inner].iter().flat_map(|r| dirs.iter().map(move |d| d.map(|v| v * r))).collect();
    let mut triangles: Vec<[u64; 3]> = faces.iter().map(|f| f.map(|v| v as u64)).collect();
    triangles.extend(faces.iter().map(|&[a, b, c]| [a, c, b].map(|v| (v + n) as u64)));
    (Mesh::from_points(F, &points, &triangles).unwrap(), n)
}

#[test]
fn a_hollow_sphere_has_one_wall_thickness() {
    let (mesh, outer) = shell(0.05, 0.047);
    let s = SurfaceView::mesh(&mesh, &|_| false).unwrap();
    for d in [Definition::Sphere, Definition::Ray] {
        let one = measure(&s, d, &WallParams::new(0.01), 1);
        for i in 0..outer {
            assert!((one.value(i).unwrap() - 0.003).abs() <= 1e-6, "{d:?} {i} {:?}", one.value(i));
        }
        assert_eq!(measure(&s, d, &WallParams::new(0.01), 16).digest(), one.digest());
    }
}

/// A 1 mm rib, 10 mm high, on a 5 mm base, as a prism along y with 0.25 mm cells on the rib flanks.
/// Its flank vertices are the first `n` points of each side.
fn rib() -> (Mesh, Vec<usize>) {
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut triangles: Vec<[u64; 3]> = Vec::new();
    let mut flank = Vec::new();
    // The outline in x, z, counter-clockwise seen along -y, in mm.
    let outline: [([f64; 2], usize); 8] = [
        ([-10., 0.], 1),
        ([10., 0.], 1),
        ([10., 5.], 1),
        ([0.5, 5.], 40),
        ([0.5, 15.], 1),
        ([-0.5, 15.], 40),
        ([-0.5, 5.], 1),
        ([-10., 5.], 1),
    ];
    let (depth, cells) = (0.01, 40u64);
    for (k, &(a, n)) in outline.iter().enumerate() {
        let b = outline[(k + 1) % outline.len()].0;
        let first = points.len() as u64;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let (x, z) = (a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]));
            for j in 0..=cells {
                if n > 1 && z > 6.5 && z < 13.5 && j > 0 && j < cells {
                    flank.push(points.len());
                }
                points.push([x * 1e-3, depth * j as f64 / cells as f64, z * 1e-3]);
            }
        }
        let row = cells + 1;
        for i in 0..n as u64 {
            for j in 0..cells {
                let c = first + i * row + j;
                triangles.extend([[c, c + row + 1, c + row], [c, c + 1, c + row + 1]]);
            }
        }
    }
    (Mesh::from_points(F, &points, &triangles).unwrap(), flank)
}

#[test]
fn a_ball_measures_the_rib_that_a_tilted_ray_overestimates() {
    let (mesh, flank) = rib();
    let s = SurfaceView::mesh(&mesh, &|_| false).unwrap();
    let ball = measure(&s, Definition::Sphere, &WallParams::new(0.01), 4);
    assert!(flank.len() > 1000);
    for &i in &flank {
        assert!((ball.value(i).unwrap() - 0.001).abs() <= 2e-6, "{:?} {:?}", mesh.vertex(i as u64), ball.value(i));
    }
    // The same flanks as a cloud whose normals are 30 degrees off.
    let points: Vec<[f64; 3]> = flank.iter().map(|&i| mesh.vertex(i as u64).unwrap()).collect();
    let cloud = PointCloud::from_points(F, &points).unwrap();
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let tilted = |i: u64| Some([if points[i as usize][0] > 0. { cos } else { -cos }, 0., sin]);
    let s = SurfaceView::cloud(&cloud, &tilted).unwrap();
    let params = WallParams { max_angle: 1.2, corridor: Some(2e-4), ..WallParams::new(0.01) };
    let ray = measure(&s, Definition::Ray, &params, 4);
    let mut over = 0;
    for (i, p) in points.iter().enumerate().filter(|(_, p)| p[2] > 0.0085 && p[2] < 0.0115) {
        // The corridor reaches a little up the opposite flank, so the first point is a bit early.
        let t = ray.value(i).unwrap_or_else(|| panic!("{p:?}"));
        assert!(t > 1.02e-3 && t < 1.27e-3, "{t}");
        over += 1;
    }
    assert!(over > 500);
}

#[test]
fn a_ray_through_an_edge_or_a_corner_is_not_lost() {
    // A unit box whose top corners and edge midpoints lie exactly over those of the bottom.
    let n = 4u64;
    let mut points = Vec::new();
    let mut triangles = Vec::new();
    for (z, up) in [(1., true), (0., false)] {
        let first = points.len() as u64;
        for j in 0..=n {
            for i in 0..=n {
                points.push([i as f64 / n as f64, j as f64 / n as f64, z]);
            }
        }
        for j in 0..n {
            for i in 0..n {
                let c = first + j * (n + 1) + i;
                let q = [c, c + 1, c + n + 2, c + n + 1];
                let t = if up {
                    [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]
                } else {
                    [[q[0], q[2], q[1]], [q[0], q[3], q[2]]]
                };
                triangles.extend(t);
            }
        }
    }
    let mesh = Mesh::from_points(F, &points, &triangles).unwrap();
    let s = SurfaceView::mesh(&mesh, &|_| false).unwrap();
    let f = measure(&s, Definition::Ray, &WallParams::new(2.), 1);
    for (i, p) in points.iter().enumerate() {
        assert_eq!(f.value(i), Some(1.), "{p:?}");
    }
}

#[test]
fn the_builder_refuses_bad_values_and_incomplete_fields() {
    for bad in [-0.001, f64::NAN, f64::INFINITY] {
        let mut b = ThicknessFieldBuilder::new(1, provenance(Definition::Ray));
        assert_eq!(b.valid(0, bad).unwrap_err().code(), "scan.thk.bad_value");
        assert_eq!(b.finish().unwrap_err().code(), "scan.thk.bad_value");
    }
    let mut b = ThicknessFieldBuilder::new(3, provenance(Definition::Ray));
    b.valid(0, 0.002).unwrap();
    assert!(b.valid(0, 0.002).is_err() && b.valid(3, 0.002).is_err());
    b.no_match(1).unwrap();
    b.excluded(2).unwrap();
    let f = b.finish().unwrap();
    assert_eq!((f.value(0), f.value(1), f.value(2)), (Some(0.002), None, None));
    assert_eq!(f.statuses(), [DevStatus::Valid, DevStatus::NoMatch, DevStatus::Excluded]);
    // A value on a limit is within it.
    let s = stats(&f, &Limits::new(0.002, 0.002).unwrap(), None).unwrap();
    assert_eq!((s.below, s.within, s.above, s.no_match, s.excluded), (0, 1, 0, 1, 1));
    assert_eq!(Limits::new(1., 0.).unwrap_err().code(), "scan.thk.bad_limits");
    assert_eq!(stats(&f, &Limits::new(0., 1.).unwrap(), Some(&[true])).unwrap_err().code(), "geo.selection.stale");
}
