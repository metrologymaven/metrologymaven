#![allow(clippy::unwrap_used)]
use fid_geo_types::{FrameRef, Mesh};
use fid_scan_mesh::{
    edit::{Action, Params},
    holes::flat::{self, Shape, Which},
    smooth, MeshView, VerifiedMeshView,
};
fn mesh(p: &[[f64; 3]], t: &[[u64; 3]]) -> Mesh {
    Mesh::from_points(FrameRef::from_bytes([1; 16]), p, t).unwrap()
}
fn view(m: &Mesh) -> VerifiedMeshView<'_> {
    let v = MeshView::unflagged(m);
    v.verified(&v.digest()).unwrap()
}
fn params(action: Action) -> Params {
    Params { action, selection: None }
}
fn cube() -> Mesh {
    mesh(
        &[
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [1., 0., 1.],
            [1., 1., 1.],
            [0., 1., 1.],
        ],
        &[[0, 2, 1], [0, 3, 2], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]],
    )
}
#[test]
fn consistent_winding_provenance_and_strict_perimeter() {
    let m = cube();
    let fill = |which| flat::fill(view(&m), &params(Action::Fill { which, shape: Shape::Flat }));
    assert!(fill(Which::Below(4.)).unwrap().1.is_empty());
    assert!(matches!(fill(Which::Loop(6)),Err(e) if e.code()=="scan.mesh.unknown_loop"));
    for which in [Which::Below(4.01), Which::Loop(4), Which::Edge([7, 4])] {
        let (out, reports) = fill(which).unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].id, 4);
        assert_eq!(reports[0].triangles, 2);
        assert_eq!(reports[0].area, 1.);
        assert_eq!(out.quality_after().boundary_loops, 0);
        assert!(out.mesh().facts().oriented);
        let v = MeshView::of_output(&out).unwrap();
        assert_eq!(v.synthesized(0), Some(false));
        assert_eq!(v.synthesized(10), Some(true));
    }
}
#[test]
fn curvature_interpolates_a_planar_hole() {
    let m = mesh(
        &[
            [0., 0., 0.],
            [3., 0., 0.],
            [3., 3., 0.],
            [0., 3., 0.],
            [1., 1., 0.],
            [2., 1., 0.],
            [2., 2., 0.],
            [1., 2., 0.],
        ],
        &[[0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]],
    );
    let (out, holes) = flat::fill(
        view(&m),
        &params(Action::Fill { which: Which::Loop(4), shape: Shape::Curvature { max_edge_length: None } }),
    )
    .unwrap();
    assert!(holes[0].triangles > 2);
    assert!((holes[0].area - 1.).abs() < 1e-12);
    assert!(out.mesh().vertices().z.iter().all(|z| z.abs() < 1e-12));
}
#[test]
fn smoothing_clamp_and_boundary() {
    let m = cube();
    let (out, r) = smooth::run(
        view(&m),
        &params(Action::Smooth { max_displacement: 0.001, iterations: 10, lambda: 0.5, mu: -0.53 }),
        None,
    )
    .unwrap();
    assert!(r.max_displacement <= 0.001);
    for i in 4..8 {
        assert_eq!(out.mesh().vertex(i), m.vertex(i));
    }
}
#[test]
fn spikes_and_component_deletion() {
    let mut pts = Vec::new();
    let mut tris = Vec::new();
    for j in 0..31 {
        for i in 0..31 {
            let z = if i % 6 == 3 && j % 6 == 3 { 0.001 } else { 0. };
            pts.push([i as f64 * 0.01, j as f64 * 0.01, z]);
            if i < 30 && j < 30 {
                let a = j * 31 + i;
                tris.extend([[a, a + 1, a + 32], [a, a + 32, a + 31]]);
            }
        }
    }
    let m = mesh(&pts, &tris);
    let (out, r) = smooth::run(view(&m), &params(Action::Spikes { threshold: 0.0002 }), None).unwrap();
    assert_eq!(r.relocated, 25);
    assert!(out.mesh().vertices().z.iter().all(|z| z.abs() < 1e-10));
    for j in 0..40 {
        let a = pts.len() as u64;
        let x = j as f64 + 1.;
        pts.extend([[x, 0., 0.], [x, 0.01, 0.], [x, 0., 0.01]]);
        tris.push([a, a + 1, a + 2]);
    }
    let m = mesh(&pts, &tris);
    let (clean, r) =
        smooth::run(view(&m), &params(Action::Noise { min_triangles: Some(50), min_area: None }), None).unwrap();
    assert_eq!(r.components_removed, 40);
    assert_eq!(r.triangles_removed, 40);
    assert_eq!(clean.mesh().triangle_count(), 1800);
}

#[test]
fn curvature_follows_measured_sphere_ring() {
    // A twenty millimetre opening. All measured vertices belong to the same
    // spherical cap, with the outer ring one local edge away.
    let n = 16usize;
    let at = |r: f64, i: usize| {
        let (s, c) = (std::f64::consts::TAU * i as f64 / n as f64).sin_cos();
        [r * c, r * s, (0.05f64.powi(2) - r * r).sqrt()]
    };
    let points = [0.01, 0.0139].into_iter().flat_map(|r| (0..n).map(move |i| at(r, i))).collect::<Vec<_>>();
    let triangles = (0..n as u64)
        .flat_map(|i| {
            let j = (i + 1) % n as u64;
            let (a, b) = (i + n as u64, j + n as u64);
            [[i, a, b], [i, b, j]]
        })
        .collect::<Vec<_>>();
    let original = mesh(&points, &triangles);
    let (out, reports) = flat::fill(
        view(&original),
        &params(Action::Fill { which: Which::Loop(0), shape: Shape::Curvature { max_edge_length: None } }),
    )
    .unwrap();
    assert!(reports[0].area > 0.);
    assert!(out.mesh().vertex_count() > original.vertex_count());
    for i in 0..original.vertex_count() {
        assert_eq!(original.vertex(i), out.mesh().vertex(i));
    }
    let max_error = (original.vertex_count()..out.mesh().vertex_count())
        .map(|i| {
            let p = out.mesh().vertex(i).unwrap();
            (p.iter().map(|v| v * v).sum::<f64>().sqrt() - 0.05).abs()
        })
        .fold(0.0, f64::max);
    assert!(max_error <= 50e-6, "largest sphere residual: {max_error} m");
}

fn with_channels(m: &Mesh) -> Mesh {
    use fid_geo_types::{AttributeSet, MeshOptions, TriangleAttrs};
    let n = m.vertex_count() as usize;
    let k = m.triangle_count() as usize;
    Mesh::with_options(
        m.frame(),
        m.vertices().clone(),
        AttributeSet {
            intensity: Some((0..n).map(|i| i as f32).collect()),
            colour: Some((0..n).map(|i| [i as u8; 3]).collect()),
            normal: Some([vec![0.; n], vec![0.; n], vec![1.; n]]),
            scanner_id: Some(vec![11; n]),
            timestamp_ns: Some((0..n as i64).collect()),
            quality: Some((0..n as u16).collect()),
            grid: Some((1, n as u64)),
            scan_origins: vec![(11, [0., 0., 1.])],
        },
        m.triangles().collect(),
        MeshOptions {
            triangle_attrs: TriangleAttrs { scanner_id: Some(vec![11; k]), quality: Some((0..k as u16).collect()) },
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn deletion_compacts_every_channel_and_new_patch_rows_have_no_scanner() {
    use fid_scan_mesh::edit::{NO_QUALITY, NO_SCANNER, NO_TIMESTAMP};
    let m = with_channels(&mesh(
        &[[2., 0., 0.], [2., 1., 0.], [2., 0., 1.], [0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]],
        &[[0, 1, 2], [3, 4, 5], [3, 5, 6]],
    ));
    let (out, _) =
        smooth::run(view(&m), &params(Action::Noise { min_triangles: Some(2), min_area: None }), None).unwrap();
    let a = out.mesh().vertex_attrs();
    assert_eq!(a.colour.as_ref().unwrap()[0], [3; 3]);
    assert_eq!(a.intensity.as_ref().unwrap(), &[3., 4., 5., 6.]);
    assert_eq!(a.quality.as_ref().unwrap(), &[3, 4, 5, 6]);
    assert_eq!(a.timestamp_ns.as_ref().unwrap(), &[3, 4, 5, 6]);
    assert_eq!(a.scan_origins, m.vertex_attrs().scan_origins);
    assert_eq!(a.normal_at(2), Some([0., 0., 1.]));
    assert_eq!(a.grid, None);
    assert_eq!(out.mesh().triangle_attrs().quality.as_ref().unwrap(), &[1, 2]);
    let ring = with_channels(&mesh(
        &[
            [0., 0., 0.],
            [3., 0., 0.],
            [3., 3., 0.],
            [0., 3., 0.],
            [1., 1., 0.],
            [2., 1., 0.],
            [2., 2., 0.],
            [1., 2., 0.],
        ],
        &[[0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]],
    ));
    let (out, _) = flat::fill(
        view(&ring),
        &params(Action::Fill { which: Which::Loop(4), shape: Shape::Curvature { max_edge_length: None } }),
    )
    .unwrap();
    let a = out.mesh().vertex_attrs();
    assert_eq!(a.timestamp_ns.as_ref().unwrap()[8], NO_TIMESTAMP);
    assert_eq!(a.scanner_id.as_ref().unwrap()[8], NO_SCANNER);
    assert_eq!(a.normal_at(8), Some([0., 0., 1.]));
    let t = out.mesh().triangle_attrs();
    assert_eq!(t.scanner_id.as_ref().unwrap()[8], NO_SCANNER);
    assert_eq!(t.quality.as_ref().unwrap()[8], NO_QUALITY);
    assert_eq!(&t.quality.as_ref().unwrap()[..8], &[0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn smooth_noisy_sphere_with_measured_radius_and_residual_limits() {
    use fid_num::rng::{Address, Cursor};
    use std::collections::BTreeMap;
    let norm = |p: [f64; 3]| p.iter().map(|x| x * x).sum::<f64>().sqrt();
    // Split octahedron edges with a shared vertex per midpoint. The final
    // mesh has 65,538 vertices with roughly 0.7 mm sampling on a 50 mm ball.
    let mut unit = vec![[1., 0., 0.], [0., 1., 0.], [-1., 0., 0.], [0., -1., 0.], [0., 0., 1.], [0., 0., -1.]];
    let mut triangles = (0..4u64).flat_map(|i| [[i, (i + 1) % 4, 4], [(i + 1) % 4, i, 5]]).collect::<Vec<_>>();
    for _ in 0..7 {
        let mut splits = BTreeMap::new();
        let mut midpoint = |a: u64, b: u64| {
            *splits.entry([a.min(b), a.max(b)]).or_insert_with(|| {
                let p = std::array::from_fn(|i| unit[a as usize][i] + unit[b as usize][i]);
                let n = norm(p);
                unit.push(p.map(|x| x / n));
                (unit.len() - 1) as u64
            })
        };
        triangles = triangles
            .into_iter()
            .flat_map(|[a, b, c]| {
                let (ab, bc, ca) = (midpoint(a, b), midpoint(b, c), midpoint(c, a));
                [[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]
            })
            .collect();
    }
    let mut rng = Cursor::new(Address { seed: 19, stream: 0 }, 0);
    for p in &mut unit {
        let noise = ((0..12).map(|_| rng.uniform_f64()).sum::<f64>() - 6.) * 20e-6;
        *p = p.map(|x| x * (0.05 + noise));
    }
    let original = mesh(&unit, &triangles);
    let (output, _) = smooth::run(
        view(&original),
        &params(Action::Smooth { max_displacement: 50e-6, iterations: 10, lambda: 0.5, mu: -0.53 }),
        None,
    )
    .unwrap();
    let smooth = output.mesh();
    assert_eq!(smooth.vertex_count(), original.vertex_count());
    for (i, p) in unit.iter().enumerate() {
        let q = smooth.vertex(i as u64).unwrap();
        assert!(norm(std::array::from_fn(|k| q[k] - p[k])) <= 50e-6);
    }
    let fit = |m: &Mesh| {
        // Least squares radius with the known centre and RMS to truth.
        let n = m.vertex_count() as f64;
        let (sum, ss) = (0..m.vertex_count()).fold((0., 0.), |(s, q), i| {
            let r = norm(m.vertex(i).unwrap());
            (s + r, q + (r - 0.05).powi(2))
        });
        (sum / n, (ss / n).sqrt())
    };
    let (r0, rms0) = fit(&original);
    let (r1, rms1) = fit(smooth);
    assert!(rms1 <= 0.6 * rms0, "RMS residual: {rms0} -> {rms1} m");
    assert!((r0 - r1).abs() < 2e-6, "fitted radius: {r0} -> {r1} m");
}
