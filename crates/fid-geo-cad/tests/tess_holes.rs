//! GEO.CAD.TESS.FACE: planes with many holes, the most ordinary parts there are.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/holes.rs"]
mod parts;

use std::sync::atomic::AtomicBool;

use fid_geo_cad::{tessellate, Body, TessTolerance, Tessellation};
use fid_geo_types::FrameRef;
use parts::{holes, plate, sheet, slotted, THICK};

const PI: f64 = std::f64::consts::PI;

fn drawn(body: &Body, chordal_m: f64) -> Tessellation {
    let tol = TessTolerance::new(chordal_m, 0.2);
    let out = tessellate(body, FrameRef::from_bytes([7; 16]), tol, 1, &AtomicBool::new(false)).unwrap();
    assert!(out.failed_faces.is_empty(), "{:?}", out.failed_faces);
    out
}

/// The area of the triangles in the plane `z`, and whether all of them look `up` (1 or -1).
fn area(t: &Tessellation, z: f64, up: f64) -> f64 {
    let at = |v: u64| t.mesh.vertex(v).unwrap();
    let mut sum = 0.0;
    for tri in t.mesh.triangles() {
        let [a, b, c] = tri.map(at);
        if [a, b, c].iter().all(|p| p[2] == z) {
            let twice = up * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]));
            assert!(twice > 0.0);
            sum += twice / 2.0;
        }
    }
    sum
}

/// The triangles leave out polygons inside the circles, so they cover a little more than the face: at most
/// the chordal tolerance along every rim.
fn covers(t: &Tessellation, exact: f64, nx: usize, ny: usize, chordal_m: f64) {
    let rims: f64 = holes(nx, ny).iter().map(|h| 2.0 * PI * h.1).sum();
    let more = area(t, THICK, 1.0) - exact;
    assert!(more > 0.0 && more < chordal_m * rims, "{more} of {exact}");
}

/// A thousand holes ran out of work, so that both sides of the plate were missing.
#[test]
fn plane_with_a_thousand_round_holes() {
    for chordal_m in [1e-4, 1e-5] {
        let (body, exact) = sheet(32, 32);
        covers(&drawn(&body, chordal_m), exact, 32, 32, chordal_m);
    }
}

/// More holes than one work bound is for.
#[test]
fn a_perforated_sheet() {
    let (body, exact) = sheet(64, 40);
    covers(&drawn(&body, 1e-4), exact, 64, 40, 1e-4);
}

/// The whole part is closed, and its two sides are the same size.
#[test]
fn plate_drilled_through() {
    let (body, exact) = plate(12, 11);
    let t = drawn(&body, 1e-5);
    covers(&t, exact, 12, 11, 1e-5);
    assert!((area(&t, 0.0, -1.0) - area(&t, THICK, 1.0)).abs() < 1e-12);
    assert!(t.mesh.facts().closed);
}

/// Slots in rows: their sides and corners lie on common lines.
#[test]
fn plane_with_rows_of_slots() {
    for (nx, ny) in [(52, 1), (4, 13), (20, 20)] {
        let mut slots = Vec::new();
        for k in 0..nx * ny {
            let (x, y) = (0.001 + (k % nx) as f64 * 0.005, 0.002 + (k / nx) as f64 * 0.044);
            slots.push([x, y, x + 0.002, y + 0.04]);
        }
        let (body, exact) = slotted([nx as f64 * 0.005 + 0.001, ny as f64 * 0.044 + 0.002], &slots);
        let t = drawn(&body, 1e-5);
        assert!((area(&t, THICK, 1.0) / exact - 1.0).abs() < 1e-12);
    }
}

/// Loops that touch at a point where each has a vertex of its own, as writers leave a hole that just
/// reaches the foot of a rib; also where the two points differ by a rounding.
#[test]
fn loops_that_touch() {
    for off in [0.0, 1e-17, -1e-17, 1e-13, -1e-13, 9e-10, 6e-9] {
        // The second slot touches the first at a corner, the third the second.
        let slots =
            [[0.01, 0.01, 0.02, 0.02], [0.02 + off, 0.02 + off, 0.03, 0.03], [0.03, 0.01, 0.04, 0.02 + 2.0 * off]];
        let (body, exact) = slotted([0.05, 0.04], &slots);
        let t = drawn(&body, 1e-5);
        assert!((area(&t, THICK, 1.0) / exact - 1.0).abs() < 1e-6, "{off}");
        assert!(t.mesh.facts().oriented, "{off}");
    }
}

/// How long it takes, for a person to look at: `cargo test --release ... -- --ignored --nocapture`.
#[test]
#[ignore = "prints times"]
fn times() {
    for (name, n) in [("plane", 32), ("plate", 32), ("plane", 64)] {
        for chordal_m in [1e-4, 1e-5] {
            let body = if name == "plane" { sheet(n, n).0 } else { plate(n, n).0 };
            let at = std::time::Instant::now();
            let t = drawn(&body, chordal_m);
            let (s, tris) = (at.elapsed().as_secs_f64(), t.mesh.triangle_count());
            println!("{name}, {} holes, {chordal_m} m: {s:.2} s, {tris} triangles", n * n);
        }
    }
}
