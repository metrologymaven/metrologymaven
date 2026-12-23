//! Mesh cuts against hand-made shapes: vertices, edges and faces in the plane, open and
//! non-manifold meshes, vertex numbering, and the 2D frame of a slice.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_geo_types::{FrameRef, Mesh};
use fid_scan_sect::cut::{Curve, Cutter};
use fid_scan_sect::slice::{Frame2d, Slab};
use fid_scan_sect::Plane;

const F: FrameRef = FrameRef::from_bytes([1; 16]);

fn cut(points: &[[f64; 3]], triangles: &[[u64; 3]], plane: Plane) -> Vec<Curve> {
    let mesh = Mesh::from_points(F, points, triangles).unwrap();
    Cutter::new(&mesh, &|p| Some(*p), &|_| false).unwrap().cut(&plane).unwrap()
}
fn at_z(z: f64) -> Plane {
    Plane::new([0., 0., z], [0., 0., 1.]).unwrap()
}
fn clean(c: &Curve) {
    let n = c.points.len();
    for i in 0..n {
        assert_ne!(c.points[i], c.points[(i + 1) % n], "repeated vertex");
    }
    assert_eq!(c.normals.len(), if c.closed { n } else { n - 1 });
}

/// The octahedron with corners at distance 1: four corners lie exactly on z = 0.
const OCTA: [[f64; 3]; 6] = [[1., 0., 0.], [0., 1., 0.], [-1., 0., 0.], [0., -1., 0.], [0., 0., 1.], [0., 0., -1.]];
const OCTA_T: [[u64; 3]; 8] = [[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4], [1, 0, 5], [2, 1, 5], [3, 2, 5], [0, 3, 5]];

#[test]
fn vertices_on_the_plane_are_neither_repeated_nor_missing() {
    let c = cut(&OCTA, &OCTA_T, at_z(0.));
    assert_eq!(c.len(), 1);
    clean(&c[0]);
    assert!(c[0].closed);
    let mut corners = c[0].points.clone();
    corners.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut want = OCTA[..4].to_vec();
    want.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(corners, want);
    for (i, n) in c[0].normals.iter().enumerate() {
        let (a, b) = c[0].segment(i).unwrap();
        assert!(n[0] * (a[0] + b[0]) + n[1] * (a[1] + b[1]) > 1.4 && n[2] == 0.);
    }
    // Touching the top corner from below is a point, not a curve; above there is nothing.
    assert!(cut(&OCTA, &OCTA_T, at_z(1.)).is_empty());
    assert!(cut(&OCTA, &OCTA_T, at_z(-1.)).is_empty());
    assert!(cut(&OCTA, &OCTA_T, at_z(2.)).is_empty());
}

/// The unit cube; z = 1 holds a whole face.
fn cube() -> (Vec<[f64; 3]>, Vec<[u64; 3]>) {
    let p = (0..8).map(|i| [f64::from(i & 1), f64::from(i >> 1 & 1), f64::from(i >> 2 & 1)]).collect();
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let t = quads.iter().flat_map(|q: &[u64; 4]| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    (p, t)
}
fn length(c: &Curve) -> f64 {
    (0..c.normals.len())
        .map(|i| {
            let (a, b) = c.segment(i).unwrap();
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .sum()
}

#[test]
fn a_face_in_the_plane_gives_its_outline_on_one_side_only() {
    let (p, t) = cube();
    for z in [0.5, 1.] {
        let c = cut(&p, &t, at_z(z));
        assert_eq!(c.len(), 1, "{z}");
        clean(&c[0]);
        assert!(c[0].closed && (length(&c[0]) - 4.).abs() < 1e-15);
        assert!(c[0].points.iter().all(|q| q[2] == z));
    }
    assert!(cut(&p, &t, at_z(0.)).is_empty());
}

#[test]
fn a_triangle_soup_gives_the_same_curve_as_the_shared_mesh() {
    let (p, t) = cube();
    let soup: Vec<[f64; 3]> = t.iter().flatten().map(|&i| p[i as usize]).collect();
    let own: Vec<[u64; 3]> = (0..t.len() as u64).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
    let plane = Plane::new([0.5; 3], [0.6, 0., 0.8]).unwrap();
    let (a, b) = (cut(&p, &t, plane), cut(&soup, &own, plane));
    assert_eq!((a.len(), b.len()), (1, 1));
    assert!(b[0].closed);
    clean(&b[0]);
    let sorted = |c: &Curve| {
        let mut v: Vec<_> = c.points.iter().map(|q| q.map(f64::to_bits)).collect();
        v.sort_unstable();
        v
    };
    assert_eq!(sorted(&a[0]).len(), sorted(&b[0]).len());
    assert!((length(&a[0]) - length(&b[0])).abs() < 1e-15);
}

#[test]
fn open_and_skipped_triangles_leave_open_curves() {
    let (p, t) = cube();
    let mesh = Mesh::from_points(F, &p, &t).unwrap();
    // Without the face y = 0 (triangles 4 and 5) three sides remain.
    let cutter = Cutter::new(&mesh, &|p| Some(*p), &|i| i == 4 || i == 5).unwrap();
    assert_eq!(cutter.skipped(), 2);
    let c = cutter.cut(&at_z(0.5)).unwrap();
    assert_eq!(c.len(), 1);
    clean(&c[0]);
    assert!(!c[0].closed && (length(&c[0]) - 3.).abs() < 1e-15);
    // Without two opposite faces two sides remain, each its own curve.
    let cutter = Cutter::new(&mesh, &|p| Some(*p), &|i| (4..8).contains(&i)).unwrap();
    let c = cutter.cut(&at_z(0.5)).unwrap();
    assert_eq!(c.iter().map(|c| (c.closed, length(c))).collect::<Vec<_>>(), [(false, 1.), (false, 1.)]);
}

#[test]
fn a_non_manifold_edge_uses_every_segment_once() {
    // Three walls meeting in the edge x = y = 0.
    let p = [
        [0., 0., 0.],
        [0., 0., 1.],
        [1., 0., 0.],
        [1., 0., 1.],
        [-1., 1., 0.],
        [-1., 1., 1.],
        [-1., -1., 0.],
        [-1., -1., 1.],
    ];
    let mut t = Vec::new();
    for k in [2u64, 4, 6] {
        t.extend([[0, k, k + 1], [0, k + 1, 1]]);
    }
    let c = cut(&p, &t, at_z(0.5));
    c.iter().for_each(clean);
    let mut used: Vec<u64> = c.iter().flat_map(|c| c.sources.clone()).collect();
    used.sort_unstable();
    assert_eq!(used, (0..6).collect::<Vec<u64>>());
    assert!((c.iter().map(length).sum::<f64>() - (1. + 2. * 2f64.sqrt())).abs() < 1e-14);
}

#[test]
fn vertices_lie_on_an_oblique_plane() {
    let n = [2. / 7., 3. / 7., 6. / 7.];
    let plane = Plane::new([0.1, -0.2, 0.05], n).unwrap();
    let c = cut(&OCTA, &OCTA_T, plane);
    assert_eq!(c.len(), 1);
    for q in &c[0].points {
        let d = (q[0] - 0.1) * n[0] + (q[1] + 0.2) * n[1] + (q[2] - 0.05) * n[2];
        assert!(d.abs() <= 1e-12);
        assert!((q[0].abs() + q[1].abs() + q[2].abs() - 1.).abs() <= 1e-15, "on the surface");
    }
}

#[test]
fn the_slice_frame_is_right_handed_and_projects_its_base_point() {
    let n = [2. / 7., 3. / 7., 6. / 7.];
    let plane = Plane::new([1., 2., 3.], n).unwrap();
    let f = Frame2d::new(&plane, [5., -1., 2.], Some([0., 1., 0.])).unwrap();
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross =
        [f.x[1] * f.y[2] - f.x[2] * f.y[1], f.x[2] * f.y[0] - f.x[0] * f.y[2], f.x[0] * f.y[1] - f.x[1] * f.y[0]];
    for k in 0..3 {
        assert!((cross[k] - n[k]).abs() < 1e-15);
    }
    assert!(dot(f.x, n).abs() < 1e-15 && f.x[1] > 0.);
    assert!(dot([f.origin[0] - 1., f.origin[1] - 2., f.origin[2] - 3.], n).abs() < 1e-14);
    let q = f.to_2d(&f.to_3d([0.25, -0.5]));
    assert!((q[0] - 0.25).abs() < 1e-15 && (q[1] + 0.5).abs() < 1e-15);
    // Without a reference the axis least along the normal is X; along the normal is refused.
    assert_eq!(
        Frame2d::new(&plane, [0.; 3], None).unwrap().x,
        Frame2d::new(&plane, [0.; 3], Some([1., 0., 0.])).unwrap().x
    );
    assert_eq!(Frame2d::new(&plane, [0.; 3], Some(n)).unwrap_err().code(), "scan.sect.bad_definition");
    assert!(Slab::default().is_empty());
}
