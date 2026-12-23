//! GEO.CAD.TOPO.TRIM: the shortcut over runs of boundary segments.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/solids.rs"]
mod solids;

#[path = "common/holes.rs"]
mod parts;

use fid_geo_cad::{classify_uv, derive_pcurves, TrimIndex, TrimSeg};
use solids::{Shape, IDENTITY, SKEW};

/// Leaving out whole runs of segments changes no answer: the same as with runs that rule out
/// nothing, at random places and beside, on and beyond the boundary by less than the band.
#[test]
fn runs_only_save_time() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    let shapes = [
        ("cone", Shape::Cone(5.0, 0.0, 13.0)),
        ("torus", Shape::Torus(20.0, 6.0)),
        ("plate", Shape::Plate(50.0, 30.0, 10.0, 20.0, 12.0, 4.0)),
        ("fillet4", Shape::Fillet4(50.0, 30.0, 12.0, 4.0, true)),
        ("dome", Shape::Dome(10.0, 12.0, 0.01, 15.0)),
        ("ball", Shape::Ball(10.0, 0.5, 0.3)),
    ];
    let (mut asked, mut spared) = (0, 0);
    let mut bodies: Vec<_> = vec![("holes", parts::sheet(9, 7).0), ("slots", parts::slotted([0.3, 0.1], &slots()).0)];
    for (name, shape) in shapes {
        for at in [IDENTITY, SKEW] {
            bodies.push((name, shape.body(at).unwrap().body));
        }
    }
    for (name, body) in bodies {
        let pcurves = derive_pcurves(&body, 1e-8).unwrap();
        for f in 0..body.faces().len() {
            let index = TrimIndex::build(&body, &pcurves, body.shells()[0].faces()[f]).unwrap();
            let segments = index.segments();
            if segments.is_empty() {
                continue;
            }
            let slow = index.clone().without_runs();
            let ends = |i: usize, most: fn(f64, f64) -> f64| {
                segments.iter().flat_map(|s| [s.a[i], s.b[i]]).reduce(most).unwrap()
            };
            let (lo, hi) = ([0, 1].map(|i| ends(i, f64::min)), [0, 1].map(|i| ends(i, f64::max)));
            for k in 0..400 {
                let mut uv = [0, 1].map(|i| lo[i] + (hi[i] - lo[i]) * (1.2 * random() - 0.1));
                if k % 2 == 0 {
                    let seg = &segments[(random() * segments.len() as f64) as usize];
                    let past = [0.0, 1e-9, 1e-6][k / 2 % 3] * (random() - 0.5);
                    uv = at_chart(seg, random(), past);
                }
                let tol = [1e-9, 1e-7, 1e-4][k % 3];
                let got = classify_uv(&index, uv[0], uv[1], tol);
                assert_eq!(got, classify_uv(&slow, uv[0], uv[1], tol), "{name} face {f} {uv:?} {tol}");
                asked += 1;
            }
            spared += usize::from(segments.len() > 128);
        }
    }
    assert!(asked > 10_000 && spared > 12, "{asked} questions, {spared} faces with several runs");
}

/// Sixty slots, too many for one look.
fn slots() -> Vec<[f64; 4]> {
    let at = |k: usize| [0.005 + (k % 15) as f64 * 0.019, 0.01 + (k / 15) as f64 * 0.02];
    (0..60).map(at).map(|p| [p[0], p[1], p[0] + 0.01, p[1] + 0.013]).collect()
}

/// A chart point of a segment, `past` beside it in both coordinates.
fn at_chart(seg: &TrimSeg, x: f64, past: f64) -> [f64; 2] {
    [0, 1].map(|i| (seg.a[i] + x * (seg.b[i] - seg.a[i])) + past)
}
