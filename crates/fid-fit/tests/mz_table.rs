//! Acceptance criteria of the spec node KRN.MZ.EXT.UNDEF. The check of AC-3 runs here on every build.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::cards;
use fid_fit::contract::{algorithm_id, Fit, FitError, Method, Primitive};
use fid_fit::ls_rect::Corner;
use fid_fit::ls_slot::SlotOptions;
use fid_fit::mz_plan::{RectangleMz, SlotMz};
use fid_fit::mz_table::{canonical_json, digest, lookup, named, problems, TABLE};
use fid_fit::{mz_circ, mz_cone, mz_curve, mz_cyl, mz_ell, mz_flat, mz_line3, mz_sph};
use fid_kci::{parse_card, AlgorithmId};

/// The minimum-zone algorithms of this crate, asked of their implementations.
fn implemented() -> Vec<AlgorithmId> {
    let fits: [&dyn Fit; 10] = [
        &mz_circ::Circle2Mz,
        &mz_cone::ConeMz,
        &mz_cyl::CylinderMz,
        &mz_ell::EllipseMz,
        &mz_flat::Line2Mz,
        &mz_line3::Line3Mz,
        &mz_flat::PlaneMz,
        &RectangleMz { corner: Corner::Sharp },
        &SlotMz { options: SlotOptions::default() },
        &mz_sph::SphereMz,
    ];
    fits.iter().map(|f| f.algorithm_id()).chain([mz_curve::algorithm()]).collect()
}

fn with_cards() -> Vec<AlgorithmId> {
    cards::CARDS.iter().map(|c| parse_card(c).unwrap().id).collect()
}

#[test]
fn ac1_lookups() {
    let mut found = 0;
    for &p in Primitive::ALL {
        match lookup(p) {
            Ok(r) => {
                assert_eq!(r.algorithm, format!("fit.{}.mz@1.0.0", p.slug()));
                assert_eq!(algorithm_id(p, Method::MinimumZone, (1, 0, 0)).unwrap().to_string(), r.algorithm);
                found += 1;
            }
            Err(e) => {
                assert_eq!(e, FitError::MethodUndefined { primitive: p, method: Method::MinimumZone });
                assert_eq!(e.code(), "method_undefined");
                assert_eq!(algorithm_id(p, Method::MinimumZone, (1, 0, 0)).unwrap_err(), e);
            }
        }
    }
    assert_eq!((found, TABLE.len()), (10, 11));
    assert_eq!(named("curve2d").unwrap().algorithm, "fit.curve2d.mz@1.0.0");
    let undefined: Vec<&str> = Primitive::ALL.iter().filter(|p| lookup(**p).is_err()).map(|p| p.slug()).collect();
    assert_eq!(undefined, ["point", "circle3", "torus", "paraboloid", "polyline", "spline"]);
}

/// AC-2, on x86-64, ARM64 and wasm32.
#[test]
fn ac2_the_table_as_data() {
    let json = canonical_json();
    assert!(TABLE.windows(2).all(|w| w[0].primitive < w[1].primitive));
    assert!(json.starts_with(
        r#"[{"algorithm":"fit.circle2.mz@1.0.0","primitive":"circle2","reference_basis_hint":"fiducial-ORS"},{"#
    ));
    assert_eq!(json.matches("primitive").count(), 11);
    assert_eq!(digest().as_str(), "sha256:bd5938c58085c91e665fce2f6c46742b80ead0dd605d27334670de86722737a1");
}

#[test]
fn ac3_the_table_is_complete() {
    let (fits, cards) = (implemented(), with_cards());
    assert_eq!(problems(&TABLE, &fits, &cards), Vec::<String>::new());
    // A torus without a row, a row without an implementation, and one without a card.
    let torus = AlgorithmId::parse("fit.torus.mz@1.0.0").unwrap();
    let more: Vec<_> = fits.iter().cloned().chain([torus]).collect();
    assert_eq!(problems(&TABLE, &more, &cards), ["fit.torus.mz@1.0.0: not in the table"]);
    assert_eq!(problems(&TABLE, &fits[1..], &cards), ["fit.circle2.mz@1.0.0: no implementation"]);
    let fewer: Vec<_> = cards.iter().filter(|c| c.feature != "cone").cloned().collect();
    assert_eq!(problems(&TABLE, &fits, &fewer), ["fit.cone.mz@1.0.0: no spec card"]);
}
