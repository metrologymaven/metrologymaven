//! GEO.CAD.TESS.BODY on faces that GEO.CAD.TESS.FACE cuts open or meshes about another axis: the
//! mesh is closed, meets the chordal tolerance, and has the volume of the solid. Edges and cuts are
//! not split, so triangles beside them can miss the angular tolerance: such a face is named.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/solids.rs"]
mod solids;

use std::f64::consts::{FRAC_PI_2, PI};
use std::sync::atomic::AtomicBool;

use fid_geo_cad::{tessellate, TessTolerance};
use fid_geo_types::FrameRef;
use solids::{turns, Shape, IDENTITY, SKEW};

fn volume(shape: Shape) -> f64 {
    let ball = |r: f64| 4.0 * PI * r * r * r / 3.0;
    match shape {
        Shape::Cylinder(r, h) => PI * r * r * h,
        Shape::Cone(r, q, h) => PI * h * (r * r + r * q + q * q) / 3.0,
        Shape::HalfCone(r, h) => PI * r * r * h / 6.0,
        Shape::Sphere(r) | Shape::Ball(r, ..) | Shape::Whole(r) => ball(r),
        Shape::Cut(r, h, ..) => ball(r) - PI * (r - h) * (r - h) * (2.0 * r + h) / 3.0,
        Shape::Pin(r, h, ..) => PI * r * r * h + ball(r) / 2.0,
        Shape::Torus(m, r) => 2.0 * PI * PI * m * r * r,
        _ => unreachable!(),
    }
}

/// Long, thin and nearly flat shapes: the work and the memory for them stay within the bounds.
#[test]
fn no_solid_is_too_much_work() {
    for (shape, t, a) in [
        (Shape::Cylinder(0.5, 100.0), 1e-6, 0.2),
        (Shape::Cylinder(50.0, 100.0), 1e-6, 0.2),
        (Shape::Cylinder(50.0, 100.0), 1e-5, 0.02),
        (Shape::Dome(10.0, 12.0, 0.001, 15.0), 1e-5, 0.1),
        (Shape::Round(20.0, 14.0, 9.0, 3.0), 1e-5, 0.1),
    ] {
        for at in [IDENTITY, SKEW] {
            let body = shape.body(at).unwrap().body;
            let (frame, wish) = (FrameRef::from_bytes([7; 16]), TessTolerance::new(t, a));
            let clock = std::time::Instant::now();
            let m = tessellate(&body, frame, wish, 2, &AtomicBool::new(false)).unwrap();
            println!("{shape:?} {t} {a}: {} triangles, {:?}", m.mesh.triangle_count(), clock.elapsed());
            assert!(m.failed_faces.is_empty(), "{shape:?} {t} {a}: {:?}", m.failed_faces);
            assert!(m.mesh.facts().closed && m.achieved_chordal_m <= t, "{shape:?} {t} {a}: {:?}", m.coarse_faces);
        }
    }
}

#[test]
fn cut_and_turned_faces_keep_both_tolerances() {
    let shapes = [
        Shape::Cylinder(12.5, 30.0),
        Shape::Cone(15.0, 6.0, 20.0),
        Shape::Cone(9.0, 0.0, 14.0),
        Shape::HalfCone(9.0, 14.0),
        Shape::Sphere(17.0),
        // A reference ball as some systems write it: one face without any edge.
        Shape::Whole(12.7),
        Shape::Whole(0.5),
        Shape::Ball(17.0, 0.3, 0.4),
        Shape::Ball(17.0, FRAC_PI_2, 0.0),
        Shape::Cut(17.0, 9.0, 0.0, 0.4),
        Shape::Cut(17.0, -12.0, 2.5, 0.4),
        Shape::Cut(17.0, 0.0, FRAC_PI_2, 0.0),
        Shape::Pin(5.0, 12.0, 0.0, 0.0),
        Shape::Pin(5.0, 12.0, 0.3, 0.0),
        Shape::Torus(30.0, 7.0),
        Shape::Torus(20.0, 15.0),
        Shape::Torus(20.0, 19.0),
    ];
    let mut bad = Vec::new();
    let mut coarse = 0;
    for shape in shapes {
        for at in [IDENTITY, SKEW].into_iter().chain(turns(1)) {
            for (t, a) in [(1e-4, 0.2), (1e-5, 0.1)] {
                let body = shape.body(at).unwrap().body;
                let m = tessellate(
                    &body,
                    FrameRef::from_bytes([7; 16]),
                    TessTolerance::new(t, a),
                    2,
                    &AtomicBool::new(false),
                )
                .unwrap();
                let name = format!("{shape:?} {} {t} {a}", at.den);
                let facts = m.mesh.facts();
                let v = |i: u64| m.mesh.vertex(i).unwrap();
                let six = |[a, b, c]: [[f64; 3]; 3]| {
                    a[0] * (b[1] * c[2] - b[2] * c[1])
                        + a[1] * (b[2] * c[0] - b[0] * c[2])
                        + a[2] * (b[0] * c[1] - b[1] * c[0])
                };
                let (mut inside, mut area) = (0.0, 0.0);
                for x in m.mesh.triangles() {
                    let [a, b, c] = x.map(v);
                    inside += six([a, b, c]) / 6.0;
                    area += 0.5 * solids::len(solids::cross(solids::diff(b, a), solids::diff(c, a)));
                }
                let want = volume(shape) * 1e-9;
                println!(
                    "{name}: {} triangles, {:e} m {:e} rad, volume {:e} off, {:?} {:?}",
                    m.mesh.triangle_count(),
                    m.achieved_chordal_m,
                    m.achieved_angular_rad,
                    inside - want,
                    m.failed_faces,
                    m.coarse_faces
                );
                let sound = facts.closed && facts.oriented && facts.degenerate == 0 && m.failed_faces.is_empty();
                let kept = m.achieved_chordal_m <= t && (m.achieved_angular_rad <= a || !m.coarse_faces.is_empty());
                coarse += m.coarse_faces.len();
                if !sound || !kept || (inside - want).abs() > t * area {
                    bad.push(format!("{name} {facts:?}"));
                }
            }
        }
    }
    println!("{coarse} faces miss the angular tolerance");
    assert!(bad.is_empty(), "{bad:#?}");
}
