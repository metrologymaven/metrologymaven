//! GEO.CAD.TOPO.VALID on bodies as STEP files give them (`fixtures/geo/cad/topo/step/`), as
//! written and turned.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/solids.rs"]
mod solids;
#[path = "common/step.rs"]
mod step;

use std::cell::Cell;

use fid_geo_cad::{validate, validate_until, Body, DefectKind, ValidError};
use solids::{turns, IDENTITY, SKEW};

/// The names of the defects and of what was left unchecked for another reason than a loop that
/// winds (a sound band).
fn faults(name: &str, at: &str, body: &Body, tol: f64) -> Vec<String> {
    let r = match validate(body, tol, None) {
        Ok(r) => r,
        Err(e) => return vec![format!("{name} {at}: {e}")],
    };
    let open = |k: DefectKind| name == "open_loop" && k == DefectKind::OpenLoop;
    let mut out: Vec<String> =
        r.defects.iter().filter(|d| !open(d.kind())).map(|d| format!("{name} {at}: {d:?}")).collect();
    let left = r.unchecked.iter().filter(|u| u.reason != "LoopWinds");
    out.extend(left.map(|u| format!("{name} {at}: unchecked {} {}", u.check.code(), u.reason)));
    out
}

#[test]
fn bodies_from_step_files_are_sound() {
    let mut bad = Vec::new();
    for name in step::names() {
        let s = step::script(&name);
        let tol = s.get("tolerance_m").f();
        bad.extend(faults(&name, "as written", &step::as_written(&s), tol));
        for at in [IDENTITY, SKEW].into_iter().chain(turns(6)) {
            bad.extend(faults(&name, &format!("{at:?}"), &step::placed(&s, &at), tol));
        }
    }
    let first: Vec<_> = bad.iter().take(12).collect();
    assert!(bad.is_empty(), "{} faults, {first:#?}", bad.len());
}

/// `validate_until` asks at every step and stops at the first yes.
#[test]
fn validation_can_be_stopped() {
    let body = step::as_written(&step::script("pipe"));
    let asked = Cell::new(0);
    let whole = validate_until(&body, 1e-7, None, &|| {
        asked.set(asked.get() + 1);
        false
    });
    assert_eq!(whole, validate(&body, 1e-7, None));
    assert!(asked.get() > 2 * body.faces().len(), "asked {} times", asked.get());
    for stop in [0, 1, asked.get() - 1] {
        let n = Cell::new(0);
        let r = validate_until(&body, 1e-7, None, &|| {
            n.set(n.get() + 1);
            n.get() > stop
        });
        assert_eq!((r, n.get()), (Err(ValidError::Cancelled), stop + 1));
    }
}
