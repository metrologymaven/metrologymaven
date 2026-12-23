//! For which features a minimum-zone fit is offered, and which algorithm it is (spec node
//! `KRN.MZ.EXT.UNDEF`). Everything else is refused as `method_undefined`, so that nobody gets the result of
//! another method in its place. That is no statement about the zone: a drawing can ask for the profile of a
//! torus, a paraboloid or a free-form curve, whose zone exists and is not computed here.
//!
//! [`TABLE`] is sorted by `primitive`, the feature segment of the algorithm. All but the last one are the
//! primitives of the contract by their slugs; `curve2d` places a given curve and has no primitive of its own
//! ([`CURVE2D`]). [`canonical_json`] and [`digest`] serve the table as data.

use core::fmt::Write;

use fid_kci::kci::sha256::sha256_digest;
use fid_kci::AlgorithmId;
use fid_types::Digest;

use crate::contract::{FitError, Method, Primitive, CURVE2D};

/// Where a reference for the zone can come from. `UNC` decides what a result of record says; this is a hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasisHint {
    /// The optimisation reference suite of this project.
    FiducialOrs,
    /// No published definition of the zone is known.
    None,
}

impl BasisHint {
    /// The name in the table's JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            BasisHint::FiducialOrs => "fiducial-ORS",
            BasisHint::None => "none",
        }
    }
}

/// One defined pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MzRow {
    pub primitive: &'static str,
    /// The algorithm ID.
    pub algorithm: &'static str,
    pub reference_basis_hint: BasisHint,
}

const fn row(primitive: &'static str, algorithm: &'static str, reference_basis_hint: BasisHint) -> MzRow {
    MzRow { primitive, algorithm, reference_basis_hint }
}

/// The defined pairs, by `primitive`.
pub const TABLE: [MzRow; 11] = [
    row("circle2", "fit.circle2.mz@1.0.0", BasisHint::FiducialOrs),
    row("cone", "fit.cone.mz@1.0.0", BasisHint::None),
    row(CURVE2D, "fit.curve2d.mz@1.0.0", BasisHint::None),
    row("cylinder", "fit.cylinder.mz@1.0.0", BasisHint::FiducialOrs),
    row("ellipse", "fit.ellipse.mz@1.0.0", BasisHint::None),
    row("line2", "fit.line2.mz@1.0.0", BasisHint::FiducialOrs),
    row("line3", "fit.line3.mz@1.0.0", BasisHint::FiducialOrs),
    row("plane", "fit.plane.mz@1.0.0", BasisHint::FiducialOrs),
    row("rectangle", "fit.rectangle.mz@1.0.0", BasisHint::None),
    row("slot", "fit.slot.mz@1.0.0", BasisHint::None),
    row("sphere", "fit.sphere.mz@1.0.0", BasisHint::FiducialOrs),
];

/// The row of a feature by its name.
pub fn named(primitive: &str) -> Option<&'static MzRow> {
    TABLE.iter().find(|r| r.primitive == primitive)
}

/// The row of a primitive.
///
/// # Errors
///
/// [`FitError::MethodUndefined`] with the primitive and [`Method::MinimumZone`].
pub fn lookup(primitive: Primitive) -> Result<&'static MzRow, FitError> {
    named(primitive.slug()).ok_or(FitError::MethodUndefined { primitive, method: Method::MinimumZone })
}

/// The table as canonical JSON: `[{"algorithm":..,"primitive":..,"reference_basis_hint":..},..]`.
pub fn canonical_json() -> String {
    let mut out = String::from("[");
    for (k, r) in TABLE.iter().enumerate() {
        let hint = r.reference_basis_hint.as_str();
        let comma = if k > 0 { "," } else { "" };
        // Writing to a string cannot fail.
        let _ = write!(
            out,
            "{comma}{{\"algorithm\":\"{}\",\"primitive\":\"{}\",\"reference_basis_hint\":\"{hint}\"}}",
            r.algorithm, r.primitive
        );
    }
    out.push(']');
    out
}

/// `sha256` of [`canonical_json`].
pub fn digest() -> Digest {
    sha256_digest(canonical_json().as_bytes())
}

/// What is wrong between `rows`, the algorithms that exist and those with a card: one line each, empty when
/// all agree. A row needs both, and every minimum-zone algorithm `fit.<primitive>.mz` needs a row.
pub fn problems(rows: &[MzRow], registered: &[AlgorithmId], cards: &[AlgorithmId]) -> Vec<String> {
    let mut out = Vec::new();
    let has = |ids: &[AlgorithmId], a: &str| ids.iter().any(|i| i.to_string() == a);
    for r in rows {
        if !has(registered, r.algorithm) {
            out.push(format!("{}: no implementation", r.algorithm));
        }
        if !has(cards, r.algorithm) {
            out.push(format!("{}: no spec card", r.algorithm));
        }
    }
    for id in registered.iter().filter(|i| i.module == "fit" && i.method == Method::MinimumZone.slug()) {
        let known = |r: &MzRow| r.primitive == id.feature && r.algorithm == id.to_string();
        if !rows.iter().any(known) {
            out.push(format!("{id}: not in the table"));
        }
    }
    out
}
