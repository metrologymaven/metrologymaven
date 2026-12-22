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

const F: FrameRef = FrameRef::from_bytes([1; 16]);

fn provenance(definition: Definition) -> ThicknessProvenance {
    ThicknessProvenance { definition, params: vec![], sources: vec![], alignment: None }
}
fn measure(s: &SurfaceView<'_>, d: Definition, params: &WallParams, threads: usize) -> ThicknessField {
    let mut out = ThicknessFieldBuilder::new(s.len(), provenance(d));
    let config = BatchConfig { threads, ..BatchConfig::default() };
    let method = if d == Definition::Ray { ray_thickness } else { sphere_thickness };
    method(s, params, None, &config, &|| false, &mut out).unwrap();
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

/// A 6 by 5 by 3 mm block in square cells of `h` mm on all six faces, turned by `r`. With `apart` every
/// face has its own vertices, moved out by one unit in the last place.
fn block(h: f64, r: [[f64; 3]; 3], apart: bool) -> (Mesh, Vec<[f64; 3]>) {
    let size = [6., 5., 3.];
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    let mut seen = BTreeMap::new();
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let (nu, nv) = ((size[u] / h).round() as usize, (size[v] / h).round() as usize);
        for side in [0., 1.] {
            let mut at = |i: usize, j: usize| {
                let mut q = [0.; 3];
                q[axis] = side * size[axis];
                q[u] = i as f64 * h;
                q[v] = j as f64 * h;
                let key = (if apart { 2 * axis + side as usize } else { 0 }, q.map(|x| (x * 1e6).round() as i64));
                *seen.entry(key).or_insert_with(|| {
                    points.push(q);
                    points.len() as u64 - 1
                })
            };
            for i in 0..nu {
                for j in 0..nv {
                    let c = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                    let c = if side > 0. { c } else { [c[0], c[3], c[2], c[1]] };
                    triangles.extend([[c[0], c[1], c[2]], [c[0], c[2], c[3]]]);
                }
            }
        }
    }
    let turned: Vec<[f64; 3]> = points
        .iter()
        .enumerate()
        .map(|(k, q)| {
            let p = r.map(|row| 1e-3 * (row[0] * q[0] + row[1] * q[1] + row[2] * q[2]));
            if apart && k % 2 == 1 {
                p.map(f64::next_up)
            } else {
                p
            }
        })
        .collect();
    (Mesh::from_points(F, &turned, &triangles).unwrap(), points)
}

/// In a block the largest ball at a point of a face is known everywhere: it reaches the opposite face or
/// the nearest side. On a rim there is none, and one cell from it only the cell size shows.
#[test]
fn no_ball_reports_the_mesh_size_at_a_sharp_edge() {
    let size = [6., 5., 3.];
    let (s, c) = (40. / 41., 9. / 41.);
    let turned = [[c, -s, 0.], [0.6 * s, 0.6 * c, -0.8], [0.8 * s, 0.8 * c, 0.6]];
    let straight = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    for (h, r, apart) in [
        (1., straight, false),
        (0.5, straight, false),
        (0.2, straight, false),
        (1., turned, false),
        (0.5, turned, false),
        (0.2, turned, false),
        (0.5, straight, true),
        (0.2, turned, true),
    ] {
        let (mesh, local) = block(h, r, apart);
        let surface = SurfaceView::mesh(&mesh, &|_| false).unwrap();
        let field = measure(&surface, Definition::Sphere, &WallParams::new(0.02), 4);
        let (mut walls, mut rims, mut beside) = (0, 0, 0);
        let mut lowest = f64::INFINITY;
        for (i, q) in local.iter().enumerate() {
            let gap: Vec<f64> = (0..3).map(|k| q[k].min(size[k] - q[k])).collect();
            let on: Vec<usize> = (0..3).filter(|&k| gap[k] < 1e-9).collect();
            let side = (0..3).filter(|k| !on.contains(k)).map(|k| gap[k]).fold(f64::INFINITY, f64::min);
            if on.len() > 1 || side < 1.01 * h && 2. * side < size[on[0]] {
                rims += 1;
                assert_eq!(field.status(i), Some(DevStatus::NoMatch), "{h} {q:?} {:?}", field.value(i));
            } else {
                walls += 1;
                let want = 1e-3 * size[on[0]].min(2. * side);
                assert!((field.value(i).unwrap() - want).abs() < 1e-9, "{h} {q:?} {:?} {want}", field.value(i));
                // A side limits it exactly when it is nearer than half the wall.
                let gap = 2. * side - size[on[0]];
                if gap.abs() > 1e-9 {
                    assert_eq!(field.is_edge_limited(i), gap < 0., "{h} {q:?}");
                }
                beside += u64::from(field.is_edge_limited(i));
                lowest = lowest.min(want);
            }
        }
        assert!(walls > 10 && rims > 50, "{walls} {rims}");
        // The headline is the thinnest wall at every cell size; the edges are told apart.
        let all = stats(&field, &Limits::new(0.0029, 0.0031).unwrap(), None).unwrap();
        assert!((all.min.unwrap() - 0.003).abs() < 1e-9 && all.below == 0, "{all:?}");
        assert_eq!((all.edge_limited, all.no_match), (beside, rims));
        assert!((all.min_with_edges.unwrap() - lowest).abs() < 1e-9);
    }
}

/// The far side of a wedge meets the ray at 30 degrees.
#[test]
fn a_ray_that_meets_a_surface_too_obliquely_has_no_thickness() {
    let (n, slope) = (10u64, 30f64.to_radians().tan());
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for up in [true, false] {
        let first = points.len() as u64;
        for i in 0..=n {
            for j in 0..=n {
                let (x, y) = (0.001 * i as f64, 0.001 * j as f64);
                points.push([x, y, if up { 0. } else { -0.002 - slope * x }]);
            }
        }
        for i in 0..n {
            for j in 0..n {
                let a = first + i * (n + 1) + j;
                let c = [a, a + n + 1, a + n + 2, a + 1];
                let c = if up { c } else { [c[0], c[3], c[2], c[1]] };
                triangles.extend([[c[0], c[1], c[2]], [c[0], c[2], c[3]]]);
            }
        }
    }
    let mesh = Mesh::from_points(F, &points, &triangles).unwrap();
    let s = SurfaceView::mesh(&mesh, &|_| false).unwrap();
    for (degrees, valid) in [(29f64, false), (31., true)] {
        let params = WallParams { max_angle: degrees.to_radians(), ..WallParams::new(0.05) };
        let field = measure(&s, Definition::Ray, &params, 1);
        for (i, p) in points.iter().enumerate().take(((n + 1) * (n + 1)) as usize) {
            match field.value(i) {
                Some(t) => assert!(valid && (t - 0.002 - slope * p[0]).abs() < 1e-12),
                None => assert!(!valid, "{p:?}"),
            }
        }
    }
}

/// A plate of 10 mm with a notch from the top down to 2 mm, as a prism along y; `half` is the notch's
/// half width at the top and `floor` at its bottom, in mm.
fn notched(half: f64, floor: f64) -> Mesh {
    let mut outline: Vec<[f64; 2]> = Vec::new();
    let mut line = |a: [f64; 2], b: [f64; 2]| {
        let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / 0.25).ceil().max(1.);
        outline.extend((0..n as usize).map(|i| {
            let t = i as f64 / n;
            [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
        }));
    };
    let ring = [[-15., 0.], [15., 0.], [15., 10.], [half, 10.], [floor, 2.], [-floor, 2.], [-half, 10.], [-15., 10.]];
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        if a != b {
            line(a, b);
        }
    }
    let (n, rows) = (outline.len() as u64, 80u64);
    let points: Vec<[f64; 3]> =
        (0..=rows).flat_map(|j| outline.iter().map(move |p| [p[0] * 1e-3, j as f64 * 2.5e-4, p[1] * 1e-3])).collect();
    let mut triangles = Vec::new();
    for j in 0..rows {
        for i in 0..n {
            let (a, b) = (j * n + i, j * n + (i + 1) % n);
            triangles.extend([[a, a + n, b + n], [a, b + n, b]]);
        }
    }
    Mesh::from_points(F, &points, &triangles).unwrap()
}

/// Under a notch the ball rests on the tip or the rim of its floor, which is the wall there.
#[test]
fn a_thin_wall_under_a_notch_is_not_a_side() {
    for (half, floor) in [(8. * 15f64.to_radians().tan(), 0.), (0.15, 0.15), (8. * 30f64.to_radians().tan(), 0.)] {
        let mesh = notched(half, floor);
        let s = SurfaceView::mesh(&mesh, &|_| false).unwrap();
        let field = measure(&s, Definition::Sphere, &WallParams::new(0.015), 4);
        let mut seen = 0;
        for i in 0..field.len() {
            let [x, y, z] = mesh.vertex(i as u64).unwrap();
            // The bottom, away from the open ends of the prism.
            if z != 0. || x.abs() > 0.0006 || (y - 0.01).abs() > 0.004 {
                continue;
            }
            // The ball through (x, 0) and the nearest point of the floor, or flat under the floor.
            let gap = (x.abs() - floor * 1e-3).max(0.);
            let want = (0.002f64.powi(2) + gap * gap) / 0.002;
            assert!((field.value(i).unwrap() - want).abs() < 1e-6, "{half} {x}: {:?} {want}", field.value(i));
            assert!(!field.is_edge_limited(i), "{half} {floor} {x}");
            seen += 1;
        }
        assert!(seen > 100);
    }
}

/// A block of 20 by 20 by 6 mm as a cloud: the ball beside an edge is the same however it is turned.
#[test]
fn a_block_cloud_is_the_same_turned_and_straight() {
    let mut rows: Vec<([f64; 3], [f64; 3])> = Vec::new();
    let size = [0.02, 0.02, 0.006];
    for k in 0..3 {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        let cells = |k: usize| (size[k] / 0.0005f64).round() as usize;
        for side in [0., 1.] {
            for i in 0..cells(a) {
                for j in 0..cells(b) {
                    let (mut p, mut n) = ([0.; 3], [0.; 3]);
                    p[k] = side * size[k];
                    p[a] = (i as f64 + 0.5) * 0.0005;
                    p[b] = (j as f64 + 0.5) * 0.0005;
                    n[k] = 2. * side - 1.;
                    rows.push((p, n));
                }
            }
        }
    }
    for angle in [0f64, 0.3, -0.3, 1.1] {
        let (s, c) = angle.sin_cos();
        let turn =
            |[x, y, z]: [f64; 3]| [c * x - s * y, 0.6 * (s * x + c * y) - 0.8 * z, 0.8 * (s * x + c * y) + 0.6 * z];
        let points: Vec<[f64; 3]> = rows.iter().map(|r| turn(r.0)).collect();
        let cloud = PointCloud::from_points(F, &points).unwrap();
        let view = SurfaceView::cloud(&cloud, &|i| Some(turn(rows[i as usize].1))).unwrap();
        let field = measure(&view, Definition::Sphere, &WallParams::new(0.01), 4);
        for (i, (p, n)) in rows.iter().enumerate().filter(|(_, r)| r.1[2] != 0.) {
            let beside = p[0].min(0.02 - p[0]).min(p[1]).min(0.02 - p[1]);
            if beside < 0.001 {
                continue;
            }
            let want = (2. * beside).min(0.006);
            // A cloud has gaps of half a millimetre between its points.
            let got = field.value(i).unwrap();
            assert!((got - want).abs() < 1.5e-4, "{angle} {p:?} {n:?}: {got} {want}");
            if (2. * beside - 0.006).abs() > 1e-4 {
                assert_eq!(field.is_edge_limited(i), 2. * beside < 0.006, "{angle} {p:?}");
            }
        }
    }
}
