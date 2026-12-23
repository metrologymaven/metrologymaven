//! GEO.CAD.TOPO.TRIM on a torus whose own seams are cut away in part by a notch: the pieces of the boundary lie in
//! different copies of the chart, and what is left of a seam bounds nothing.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/notch.rs"]
mod notch;
#[path = "common/solids.rs"]
mod solids;
#[path = "common/torus.rs"]
mod torus;

use std::f64::consts::TAU;

use fid_geo_cad::{classify_uv, derive_pcurves, TrimClass, TrimIndex, DEFAULT_TOL_M};
use notch::{notches, torus_of};
use solids::{Rng, IDENTITY, SKEW};

/// The class of seeded points of every copy of the chart, wherever the loop starts.
#[test]
fn every_point_is_on_its_side_of_a_cut_seam() {
    let (mut done, mut bad, mut undecided) = (0, Vec::new(), Vec::new());
    let mut rng = Rng::new("torus-notch");
    for n in notches() {
        for at in [IDENTITY, SKEW] {
            for from in 0..12 {
                let body = n.body(at, from).unwrap();
                let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
                let ix = TrimIndex::build(&body, &pc, torus_of(&body).unwrap()).unwrap();
                if let Some(u) = ix.undecidable() {
                    undecided.push(format!("{n:?} from {from}: {u:?}"));
                    continue;
                }
                for _ in 0..20 {
                    let uv = [rng.within(-TAU, 2.0 * TAU), rng.within(-TAU, 2.0 * TAU)];
                    let depth = n.depth(uv);
                    if depth.abs() < 1e-6 {
                        continue;
                    }
                    done += 1;
                    let want = if depth < 0.0 { TrimClass::Inside } else { TrimClass::Outside };
                    let got = classify_uv(&ix, uv[0], uv[1], 1e-8).unwrap();
                    if got != want {
                        bad.push(format!("{n:?} from {from} at {uv:?}: {got:?}"));
                    }
                }
            }
        }
    }
    assert!(undecided.is_empty(), "{} not decided, first {}", undecided.len(), undecided[0]);
    assert!(bad.is_empty(), "{} of {done} wrong, first {}", bad.len(), bad[0]);
    assert!(done > 15_000, "{done}");
}
