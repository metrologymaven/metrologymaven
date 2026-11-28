//! Datum-system alignment fixtures with known transforms (spec node `ALN.DATUM.SYS.FIXT`,
//! REQ-ALN.DATUM.SYS.FIXT-001 to -004; it serves REQ-ALN.DATUM.SYS-005).
//!
//! Test utilities of `fid-align-solve`: the seeded generator of the `DatumAlignFixture` v1
//! corpus, its file writer, and the v1 reader and validator that `ALN.DATUM.SYS.BUILD`,
//! `ALN.DATUM.SYS.CMD` and `ALN.DATUM.ISO` tests use. The format, the case table, the RNG
//! addressing and the sampling rule are documented in `fixtures/aln/datum/sys/fixt/README.md`;
//! the independent reference is `make_datum_fixtures.py` next to it.
//!
//! Every value is computed with IEEE-754 binary64 additions, subtractions, multiplications and
//! divisions in a fixed order (no FMA), the correctly rounded `fid_num::f::sqrt`, and, for the
//! noisy case only, `fid_num::f::ln` and `fid_num::f::cos` (the pinned pure-Rust port), so the
//! bytes are identical on every target (D2). Random draws come from the KRN.NUM.RNG
//! counter-based Philox4x32-10 (`fid_num::rng`). Nothing here panics.
//!
//! The data are synthetic (D-045): every point file says `simulated` in its header and every
//! measured entry carries `"source":"simulated"`; the case files carry `"data":"synthetic"`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use core::f64::consts::{PI, TAU};
use fid_kci::kci::{sha256, to_hex};
use fid_num::rng::{Address, Cursor};
use fid_num::{f, NumError};

/// The case document format name (REQ-004).
pub const FORMAT: &str = "DatumAlignFixture";
/// The corpus index format name.
pub const INDEX_FORMAT: &str = "DatumAlignFixtureCorpus";
/// The only format version this module writes and reads.
pub const VERSION: u64 = 1;
/// The generator identifier written into every file.
pub const GENERATOR: &str = "aln.datum.sys.fixt@1.0.0";
/// The seed of the published corpus (AC-1).
pub const CORPUS_SEED: u64 = 1;
/// The fewest points a datum feature may have (REQ-002).
pub const MIN_POINTS: usize = 200;
/// Largest rotation angle of a known transform (REQ-002), radians: 5 degrees.
pub const MAX_ROTATION_RAD: f64 = 5.0 * PI / 180.0;
/// Largest translation of a known transform (REQ-002), metres.
pub const MAX_TRANSLATION_M: f64 = 0.01;
/// The DoF names in their canonical order (GDT.DRF.BUILD, DRF axes).
pub const DOF_ORDER: [&str; 6] = ["tx", "ty", "tz", "rx", "ry", "rz"];
/// Orthonormality, unit-length and quaternion-consistency tolerance of the validator: far above
/// the rounding of the generator's construction (a few 1e-16) and far below any alignment test.
pub const FRAME_TOL: f64 = 1e-14;
/// Header that starts the corpus-digest preimage.
pub const CORPUS_HEADER: &str = "DatumAlignFixture v1 corpus\n";
/// The published case names in corpus order (REQ-001).
pub const CASE_NAMES: [&str; 4] = ["block_abc", "plate_bore", "shaft_face", "block_abc_noisy"];

const TRANSFORM_SLOT: u64 = 0;
const JITTER_SLOT: u64 = 1;
const NOISE_SLOT: u64 = 16;
const PRECEDENCE: [&str; 3] = ["primary", "secondary", "tertiary"];
const MAX_JSON_DEPTH: usize = 16;
/// Largest integer the reader accepts (2^53 - 1, exact in every JSON implementation).
const MAX_JSON_INT: u64 = (1 << 53) - 1;
/// Largest corpus or noise seed (it is written as a JSON integer).
pub const MAX_SEED: u64 = MAX_JSON_INT;

// ------------------------------------------------------------------------------- errors

/// Generator, writer and reader errors. Every variant carries its reason.
#[derive(Debug, Clone, PartialEq)]
pub enum FixtError {
    /// The corpus seed is 0, which the format reserves for "no noise" (`noise.seed`), or above
    /// [`MAX_SEED`], which a JSON integer cannot carry exactly.
    InvalidSeed { seed: u64 },
    /// A file could not be written.
    WriteFailed { file: String, reason: String },
    /// A file could not be read.
    ReadFailed { file: String, reason: String },
    /// A feature definition cannot be sampled.
    InvalidFeature { label: String, reason: String },
    /// A numeric primitive refused its argument.
    Numeric { op: &'static str, detail: String },
    /// A file names a format version this reader does not support.
    UnsupportedVersion { file: String, version: String },
    /// A file violates the v1 layout.
    Invalid { file: String, reason: String },
}

impl FixtError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            FixtError::InvalidSeed { .. } => "invalid_seed",
            FixtError::WriteFailed { .. } => "write_failed",
            FixtError::ReadFailed { .. } => "read_failed",
            FixtError::InvalidFeature { .. } => "invalid_feature",
            FixtError::Numeric { .. } => "numeric",
            FixtError::UnsupportedVersion { .. } => "unsupported_version",
            FixtError::Invalid { .. } => "invalid_fixture",
        }
    }
}

impl fmt::Display for FixtError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FixtError::InvalidSeed { seed } => {
                write!(out, "invalid_seed: {seed} (must be in 1..=2^53-1; 0 is reserved for no noise)")
            }
            FixtError::WriteFailed { file, reason } => write!(out, "write_failed: {file}: {reason}"),
            FixtError::ReadFailed { file, reason } => write!(out, "read_failed: {file}: {reason}"),
            FixtError::InvalidFeature { label, reason } => write!(out, "invalid_feature: {label}: {reason}"),
            FixtError::Numeric { op, detail } => write!(out, "numeric: {op}: {detail}"),
            FixtError::UnsupportedVersion { file, version } => {
                write!(out, "unsupported_version: {file}: version {version}")
            }
            FixtError::Invalid { file, reason } => write!(out, "invalid_fixture: {file}: {reason}"),
        }
    }
}

/// Maps a `fid-num` refusal to [`FixtError::Numeric`].
pub fn num(op: &'static str, r: Result<f64, NumError>) -> Result<f64, FixtError> {
    r.map_err(|e| FixtError::Numeric { op, detail: format!("{e:?}") })
}

fn invalid(file: &str, reason: impl Into<String>) -> FixtError {
    FixtError::Invalid { file: file.to_string(), reason: reason.into() }
}

// ------------------------------------------------------------------------------- case table

/// A plane sample mask on the cell centres: keep only cells outside (`Exclude`) or inside
/// (`Include`) the circle of centre `(a, b)` and radius `rho` in the plane coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mask {
    None,
    Exclude { a: f64, b: f64, rho: f64 },
    Include { a: f64, b: f64, rho: f64 },
}

/// Which side of a cylinder the material is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// A bore: the outward material normal points towards the axis.
    Internal,
    /// A shaft: the outward material normal points away from the axis.
    External,
}

impl Side {
    /// Name in the fixture file.
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Internal => "internal",
            Side::External => "external",
        }
    }
}

/// One nominal datum feature and its sampling grid (all in metres, nominal part frame).
#[derive(Debug, Clone, PartialEq)]
pub enum Feature {
    /// Points `o + a eu + b ev` on an `na` x `nb` grid over `[a0, a1] x [b0, b1]`.
    Plane {
        label: &'static str,
        origin: [f64; 3],
        normal: [f64; 3],
        eu: [f64; 3],
        a: [f64; 2],
        ev: [f64; 3],
        b: [f64; 2],
        na: usize,
        nb: usize,
        mask: Mask,
    },
    /// Points `c + r (u0 e1 + u1 e2) + h axis` on an `nh` x `nk` grid (height x around).
    Cylinder {
        label: &'static str,
        side: Side,
        centre: [f64; 3],
        axis: [f64; 3],
        e1: [f64; 3],
        e2: [f64; 3],
        radius: f64,
        h: [f64; 2],
        nh: usize,
        nk: usize,
    },
}

impl Feature {
    /// The datum label.
    pub fn label(&self) -> &'static str {
        match self {
            Feature::Plane { label, .. } | Feature::Cylinder { label, .. } => label,
        }
    }
}

/// One published case.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseDef {
    pub name: &'static str,
    /// Case number in the noise stream IDs.
    pub stream_case: u64,
    /// Case number in the transform and jitter stream IDs (`block_abc_noisy` reuses 1).
    pub geometry_case: u64,
    pub features: Vec<Feature>,
    /// Expected free DoF in DRF axes, canonical order (hand-labelled from GDT.DRF.BUILD).
    pub free: Vec<&'static str>,
    /// Gaussian noise along the surface normal: (sigma in metres, noise seed).
    pub noise: Option<(f64, u64)>,
}

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Y: [f64; 3] = [0.0, 1.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];
const NX: [f64; 3] = [-1.0, 0.0, 0.0];
const NY: [f64; 3] = [0.0, -1.0, 0.0];
const NZ: [f64; 3] = [0.0, 0.0, -1.0];
const O: [f64; 3] = [0.0, 0.0, 0.0];

fn block() -> Vec<Feature> {
    vec![
        Feature::Plane {
            label: "A",
            origin: O,
            normal: NZ,
            eu: X,
            a: [0.01, 0.09],
            ev: Y,
            b: [0.01, 0.07],
            na: 16,
            nb: 16,
            mask: Mask::None,
        },
        Feature::Plane {
            label: "B",
            origin: O,
            normal: NY,
            eu: X,
            a: [0.01, 0.09],
            ev: Z,
            b: [0.005, 0.045],
            na: 16,
            nb: 16,
            mask: Mask::None,
        },
        Feature::Plane {
            label: "C",
            origin: O,
            normal: NX,
            eu: Y,
            a: [0.01, 0.07],
            ev: Z,
            b: [0.005, 0.045],
            na: 16,
            nb: 16,
            mask: Mask::None,
        },
    ]
}

/// The published case table (README.md, "Cases").
pub fn cases() -> Vec<CaseDef> {
    vec![
        CaseDef { name: "block_abc", stream_case: 1, geometry_case: 1, features: block(), free: vec![], noise: None },
        CaseDef {
            name: "plate_bore",
            stream_case: 2,
            geometry_case: 2,
            features: vec![
                Feature::Plane {
                    label: "A",
                    origin: O,
                    normal: NZ,
                    eu: X,
                    a: [0.005, 0.095],
                    ev: Y,
                    b: [0.005, 0.095],
                    na: 18,
                    nb: 18,
                    mask: Mask::Exclude { a: 0.05, b: 0.05, rho: 0.015 },
                },
                Feature::Cylinder {
                    label: "B",
                    side: Side::Internal,
                    centre: [0.05, 0.05, 0.0],
                    axis: Z,
                    e1: X,
                    e2: Y,
                    radius: 0.01,
                    h: [0.001, 0.009],
                    nh: 8,
                    nk: 32,
                },
            ],
            free: vec!["rz"],
            noise: None,
        },
        CaseDef {
            name: "shaft_face",
            stream_case: 3,
            geometry_case: 3,
            features: vec![
                Feature::Cylinder {
                    label: "A",
                    side: Side::External,
                    centre: O,
                    axis: Z,
                    e1: X,
                    e2: Y,
                    radius: 0.01,
                    h: [0.005, 0.045],
                    nh: 8,
                    nk: 32,
                },
                Feature::Plane {
                    label: "B",
                    origin: [0.0, 0.0, 0.05],
                    normal: Z,
                    eu: X,
                    a: [-0.009, 0.009],
                    ev: Y,
                    b: [-0.009, 0.009],
                    na: 20,
                    nb: 20,
                    mask: Mask::Include { a: 0.0, b: 0.0, rho: 0.009 },
                },
            ],
            free: vec!["rz"],
            noise: None,
        },
        CaseDef {
            name: "block_abc_noisy",
            stream_case: 4,
            geometry_case: 1,
            features: block(),
            free: vec![],
            noise: Some((2e-6, 17)),
        },
    ]
}

// ------------------------------------------------------------------------------- generation

fn stream_id(case: u64, slot: u64) -> u64 {
    (case << 32) | slot
}

/// A rigid motion `p -> R p + t` (row-major `R`) and the quaternion it was built from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub q: [f64; 4],
    pub r: [f64; 9],
    pub t: [f64; 3],
}

impl Transform {
    /// `R p + t`, each row summed left to right.
    pub fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        let mut out = [0.0; 3];
        for (k, o) in out.iter_mut().enumerate() {
            let mut acc = self.r[3 * k] * p[0];
            acc += self.r[3 * k + 1] * p[1];
            acc += self.r[3 * k + 2] * p[2];
            *o = acc + self.t[k];
        }
        out
    }

    /// `R^T (m - t)`: the nominal-frame preimage of a measured point (R orthonormal to
    /// rounding).
    pub fn preimage(&self, m: [f64; 3]) -> [f64; 3] {
        let v = [m[0] - self.t[0], m[1] - self.t[1], m[2] - self.t[2]];
        let mut out = [0.0; 3];
        for (k, o) in out.iter_mut().enumerate() {
            let mut acc = self.r[k] * v[0];
            acc += self.r[3 + k] * v[1];
            acc += self.r[6 + k] * v[2];
            *o = acc;
        }
        out
    }
}

/// Rotation matrix of the quaternion `(w, x, y, z)` (the generator's formula).
pub fn quat_matrix(q: [f64; 4]) -> [f64; 9] {
    let [w, x, y, z] = q;
    [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y - w * z),
        2.0 * (x * z + w * y),
        2.0 * (x * y + w * z),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z - w * x),
        2.0 * (x * z - w * y),
        2.0 * (y * z + w * x),
        1.0 - 2.0 * (x * x + y * y),
    ]
}

/// The known transform of geometry case `case`: six draws of stream `(case, 0)`; the vector
/// part of the quaternion within +-0.023 per component (|v| < 0.04, so the angle is below
/// 4.6 degrees) and the translation within +-5.7 mm per component (|t| < 9.9 mm).
pub fn transform(seed: u64, case: u64) -> Result<Transform, FixtError> {
    let mut c = Cursor::new(Address { seed, stream: stream_id(case, TRANSFORM_SLOT) }, 0);
    let mut u = [0.0; 6];
    for v in u.iter_mut() {
        *v = c.uniform_f64();
    }
    let (x, y, z) = (0.046 * (u[0] - 0.5), 0.046 * (u[1] - 0.5), 0.046 * (u[2] - 0.5));
    let t = [0.0114 * (u[3] - 0.5), 0.0114 * (u[4] - 0.5), 0.0114 * (u[5] - 0.5)];
    let ss = (x * x + y * y) + z * z;
    let w = num("transform.w", f::sqrt(1.0 - ss))?;
    let q = [w, x, y, z];
    Ok(Transform { q, r: quat_matrix(q), t })
}

/// One nominal sample: the point and the outward unit material normal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub p: [f64; 3],
    pub n: [f64; 3],
}

fn finite3(v: &[f64; 3]) -> bool {
    v.iter().all(|x| x.is_finite())
}

fn bad_feature(label: &str, reason: &str) -> FixtError {
    FixtError::InvalidFeature { label: label.to_string(), reason: reason.to_string() }
}

fn check_range(label: &str, r: [f64; 2], what: &str) -> Result<(), FixtError> {
    if !(r[0].is_finite() && r[1].is_finite() && r[0] < r[1]) {
        return Err(bad_feature(label, &format!("{what} range must be finite and increasing")));
    }
    Ok(())
}

fn check_count(label: &str, n: usize, what: &str) -> Result<(), FixtError> {
    if !(1..=4096).contains(&n) {
        return Err(bad_feature(label, &format!("{what} count must be in 1..=4096")));
    }
    Ok(())
}

/// The generator's sampling rule only produces points on the surface for axis-aligned unit
/// frames: refuse anything else instead of writing points off it.
fn check_axis(label: &str, v: [f64; 3], what: &str) -> Result<(), FixtError> {
    let ones = v.iter().filter(|x| **x == 1.0 || **x == -1.0).count();
    let zeros = v.iter().filter(|x| **x == 0.0).count();
    if ones != 1 || zeros != 2 {
        return Err(bad_feature(label, &format!("{what} must be a signed frame axis")));
    }
    Ok(())
}

/// Validates a feature definition before sampling.
pub fn check_feature(feat: &Feature) -> Result<(), FixtError> {
    let label = feat.label();
    match feat {
        Feature::Plane { origin, normal, eu, a, ev, b, na, nb, mask, .. } => {
            if !finite3(origin) {
                return Err(bad_feature(label, "origin must be finite"));
            }
            check_axis(label, *normal, "normal")?;
            check_axis(label, *eu, "eu")?;
            check_axis(label, *ev, "ev")?;
            let dots = [(normal, eu), (normal, ev), (eu, ev)];
            if dots.iter().any(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| *x != 0.0 && *y != 0.0)) {
                return Err(bad_feature(label, "normal, eu and ev must be distinct axes"));
            }
            check_range(label, *a, "a")?;
            check_range(label, *b, "b")?;
            check_count(label, *na, "na")?;
            check_count(label, *nb, "nb")?;
            match mask {
                Mask::None => {}
                Mask::Exclude { a, b, rho } | Mask::Include { a, b, rho } => {
                    if !(a.is_finite() && b.is_finite() && rho.is_finite() && *rho > 0.0) {
                        return Err(bad_feature(label, "mask must be finite with a positive radius"));
                    }
                }
            }
        }
        Feature::Cylinder { centre, axis, e1, e2, radius, h, nh, nk, .. } => {
            if !finite3(centre) {
                return Err(bad_feature(label, "centre must be finite"));
            }
            check_axis(label, *axis, "axis")?;
            check_axis(label, *e1, "e1")?;
            check_axis(label, *e2, "e2")?;
            let dots = [(axis, e1), (axis, e2), (e1, e2)];
            if dots.iter().any(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| *x != 0.0 && *y != 0.0)) {
                return Err(bad_feature(label, "axis, e1 and e2 must be distinct axes"));
            }
            if !(radius.is_finite() && *radius > 0.0) {
                return Err(bad_feature(label, "radius must be finite and positive"));
            }
            check_range(label, *h, "h")?;
            check_count(label, *nh, "nh")?;
            check_count(label, *nk, "nk")?;
        }
    }
    Ok(())
}

/// The nominal samples of feature `index` of geometry case `case`, in sampling order, with
/// jitter from stream `(case, 1 + index)`. Refuses a feature that yields fewer than
/// [`MIN_POINTS`] points or any non-finite value.
pub fn sample_feature(seed: u64, case: u64, index: u64, feat: &Feature) -> Result<Vec<Sample>, FixtError> {
    check_feature(feat)?;
    let label = feat.label();
    let mut cur = Cursor::new(Address { seed, stream: stream_id(case, JITTER_SLOT + index) }, 0);
    let mut out = Vec::new();
    match feat {
        Feature::Plane { origin, normal, eu, a, ev, b, na, nb, mask, .. } => {
            let (da, db) = ((a[1] - a[0]) / *na as f64, (b[1] - b[0]) / *nb as f64);
            for j in 0..*nb {
                for i in 0..*na {
                    let ac = a[0] + (i as f64 + 0.5) * da;
                    let bc = b[0] + (j as f64 + 0.5) * db;
                    let keep = match mask {
                        Mask::None => true,
                        Mask::Exclude { a: ca, b: cb, rho } => {
                            (ac - ca) * (ac - ca) + (bc - cb) * (bc - cb) >= rho * rho
                        }
                        Mask::Include { a: ca, b: cb, rho } => {
                            (ac - ca) * (ac - ca) + (bc - cb) * (bc - cb) < rho * rho
                        }
                    };
                    if !keep {
                        continue;
                    }
                    let (ju, jv) = (cur.uniform_f64(), cur.uniform_f64());
                    let ap = a[0] + ((i as f64 + 0.5) + 0.8 * (ju - 0.5)) * da;
                    let bp = b[0] + ((j as f64 + 0.5) + 0.8 * (jv - 0.5)) * db;
                    let mut p = [0.0; 3];
                    for (k, pk) in p.iter_mut().enumerate() {
                        *pk = (origin[k] + ap * eu[k]) + bp * ev[k];
                    }
                    out.push(Sample { p, n: *normal });
                }
            }
        }
        Feature::Cylinder { side, centre, axis, e1, e2, radius, h, nh, nk, .. } => {
            let (dh, ds) = ((h[1] - h[0]) / *nh as f64, 8.0 / *nk as f64);
            let sign = match side {
                Side::External => 1.0,
                Side::Internal => -1.0,
            };
            for j in 0..*nh {
                for k in 0..*nk {
                    let (js, jh) = (cur.uniform_f64(), cur.uniform_f64());
                    let s = ((k as f64 + 0.5) + 0.8 * (js - 0.5)) * ds;
                    let hp = h[0] + ((j as f64 + 0.5) + 0.8 * (jh - 0.5)) * dh;
                    // s is in (0, 8): the side of the square [-1, 1]^2 the perimeter parameter
                    // is on, then the point on it, projected radially onto the unit circle.
                    let sq: u8 = if s < 2.0 {
                        0
                    } else if s < 4.0 {
                        1
                    } else if s < 6.0 {
                        2
                    } else {
                        3
                    };
                    let fr = s - (2.0 * f64::from(sq) + 1.0);
                    let q = match sq {
                        0 => [1.0, fr],
                        1 => [-fr, 1.0],
                        2 => [-1.0, -fr],
                        _ => [fr, -1.0],
                    };
                    let m = num("cylinder.norm", f::sqrt(q[0] * q[0] + q[1] * q[1]))?;
                    let (u0, u1) = (q[0] / m, q[1] / m);
                    let mut p = [0.0; 3];
                    let mut n = [0.0; 3];
                    for (i, (pi, ni)) in p.iter_mut().zip(n.iter_mut()).enumerate() {
                        *pi = ((centre[i] + (radius * u0) * e1[i]) + (radius * u1) * e2[i]) + hp * axis[i];
                        *ni = sign * (u0 * e1[i] + u1 * e2[i]);
                    }
                    out.push(Sample { p, n });
                }
            }
        }
    }
    if out.len() < MIN_POINTS {
        return Err(bad_feature(label, &format!("{} points, fewer than {MIN_POINTS}", out.len())));
    }
    if out.iter().any(|s| !finite3(&s.p) || !finite3(&s.n)) {
        return Err(bad_feature(label, "a sample is not finite"));
    }
    Ok(out)
}

/// One standard normal from draws `2i` and `2i + 1` of `(seed, stream)` (Box-Muller).
pub fn standard_normal(seed: u64, stream: u64, i: u64) -> Result<f64, FixtError> {
    let mut c = Cursor::new(Address { seed, stream }, i.wrapping_mul(2));
    let u1 = 1.0 - c.uniform_f64();
    let u2 = c.uniform_f64();
    let r2 = 0.0 - 2.0 * num("noise.ln", f::ln(u1))?;
    Ok(num("noise.sqrt", f::sqrt(r2))? * num("noise.cos", f::cos(TAU * u2))?)
}

/// The simulated measured points of one feature of `case`.
pub fn measured_points(seed: u64, case: &CaseDef, index: u64, feat: &Feature) -> Result<Vec<[f64; 3]>, FixtError> {
    let tf = transform(seed, case.geometry_case)?;
    let samples = sample_feature(seed, case.geometry_case, index, feat)?;
    let mut out = Vec::with_capacity(samples.len());
    for (i, s) in samples.iter().enumerate() {
        let mut p = s.p;
        if let Some((sigma, nseed)) = case.noise {
            let d = sigma * standard_normal(nseed, stream_id(case.stream_case, NOISE_SLOT + index), i as u64)?;
            for (pk, nk) in p.iter_mut().zip(s.n) {
                *pk += d * nk;
            }
        }
        let m = tf.apply(p);
        if !finite3(&m) {
            return Err(bad_feature(feat.label(), "a measured point is not finite"));
        }
        out.push(m);
    }
    Ok(out)
}

// ------------------------------------------------------------------------------- JSON

/// The JSON subset of the format: non-negative integers, printable-ASCII strings without
/// escapes, arrays and objects. Objects are written with their keys in byte order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Jv {
    Int(u64),
    Str(String),
    Arr(Vec<Jv>),
    Obj(Vec<(String, Jv)>),
}

impl Jv {
    fn s(v: &str) -> Jv {
        Jv::Str(v.to_string())
    }

    fn obj(members: Vec<(&str, Jv)>) -> Jv {
        Jv::Obj(members.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    /// Member `k` of an object.
    pub fn get(&self, k: &str) -> Option<&Jv> {
        match self {
            Jv::Obj(m) => m.iter().find(|(key, _)| key == k).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Mutable member `k` of an object.
    pub fn get_mut(&mut self, k: &str) -> Option<&mut Jv> {
        match self {
            Jv::Obj(m) => m.iter_mut().find(|(key, _)| key == k).map(|(_, v)| v),
            _ => None,
        }
    }
}

fn write_json(v: &Jv, out: &mut String) {
    match v {
        Jv::Int(n) => out.push_str(&n.to_string()),
        Jv::Str(s) => {
            out.push('"');
            out.push_str(s);
            out.push('"');
        }
        Jv::Arr(items) => {
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(x, out);
            }
            out.push(']');
        }
        Jv::Obj(members) => {
            let mut sorted: Vec<&(String, Jv)> = members.iter().collect();
            sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            out.push('{');
            for (i, (k, x)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(k);
                out.push_str("\":");
                write_json(x, out);
            }
            out.push('}');
        }
    }
}

/// Canonical bytes of `v` (no whitespace, keys in byte order), without the final LF.
pub fn canonical(v: &Jv) -> Vec<u8> {
    let mut s = String::new();
    write_json(v, &mut s);
    s.into_bytes()
}

/// A file's bytes: the canonical JSON and one LF.
pub fn json_file(v: &Jv) -> Vec<u8> {
    let mut b = canonical(v);
    b.push(b'\n');
    b
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn err(&self, what: &str) -> String {
        format!("{what} at byte {}", self.i)
    }

    fn eat(&mut self, c: u8) -> Result<(), String> {
        if self.b.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err(&format!("expected '{}'", c as char)))
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.eat(b'"')?;
        let start = self.i;
        loop {
            match self.b.get(self.i) {
                None => return Err(self.err("unterminated string")),
                Some(b'"') => break,
                Some(b'\\') => return Err(self.err("escape sequences are not part of the format")),
                Some(&c) if (0x20..0x7F).contains(&c) => self.i += 1,
                Some(_) => return Err(self.err("control or non-ASCII byte in a string")),
            }
        }
        let s = String::from_utf8_lossy(&self.b[start..self.i]).into_owned();
        self.i += 1;
        Ok(s)
    }

    fn int(&mut self) -> Result<u64, String> {
        let start = self.i;
        while matches!(self.b.get(self.i), Some(c) if c.is_ascii_digit()) {
            self.i += 1;
        }
        let digits = &self.b[start..self.i];
        if digits.len() > 1 && digits[0] == b'0' {
            return Err(self.err("leading zero"));
        }
        let mut n: u64 = 0;
        for &d in digits {
            n = n
                .checked_mul(10)
                .and_then(|x| x.checked_add(u64::from(d - b'0')))
                .filter(|x| *x <= MAX_JSON_INT)
                .ok_or_else(|| self.err("integer above 2^53 - 1"))?;
        }
        Ok(n)
    }

    fn value(&mut self, depth: usize) -> Result<Jv, String> {
        if depth > MAX_JSON_DEPTH {
            return Err(self.err("nesting too deep"));
        }
        match self.b.get(self.i) {
            Some(b'"') => Ok(Jv::Str(self.string()?)),
            Some(c) if c.is_ascii_digit() => Ok(Jv::Int(self.int()?)),
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Jv::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Jv::Arr(items));
                        }
                        _ => return Err(self.err("expected ',' or ']'")),
                    }
                }
            }
            Some(b'{') => {
                self.i += 1;
                let mut members: Vec<(String, Jv)> = Vec::new();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Jv::Obj(members));
                }
                loop {
                    let k = self.string()?;
                    if let Some((prev, _)) = members.last() {
                        if prev.as_bytes() >= k.as_bytes() {
                            return Err(self.err(&format!("key {k:?} is duplicate or out of order")));
                        }
                    }
                    self.eat(b':')?;
                    let v = self.value(depth + 1)?;
                    members.push((k, v));
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Jv::Obj(members));
                        }
                        _ => return Err(self.err("expected ',' or '}'")),
                    }
                }
            }
            _ => Err(self.err("unexpected byte")),
        }
    }
}

/// Reads one canonical JSON file: no BOM, printable ASCII, exactly one final LF, no
/// whitespace, keys strictly increasing (so no duplicates).
pub fn parse_json_file(file: &str, raw: &[u8]) -> Result<Jv, FixtError> {
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(invalid(file, "byte order mark"));
    }
    let body = match raw.split_last() {
        Some((b'\n', body)) if !body.ends_with(b"\n") => body,
        _ => return Err(invalid(file, "must end with exactly one LF")),
    };
    if let Some(pos) = body.iter().position(|c| !(0x20..0x7F).contains(c)) {
        return Err(invalid(file, format!("control or non-ASCII byte at {pos}")));
    }
    let mut r = Reader { b: body, i: 0 };
    let v = r.value(0).map_err(|e| invalid(file, e))?;
    if r.i != body.len() {
        return Err(invalid(file, r.err("trailing bytes")));
    }
    Ok(v)
}

// ------------------------------------------------------------------------------- rendering

/// Lowercase 16-hex-digit IEEE-754 bits.
pub fn hexf(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

fn hex_arr(v: &[f64]) -> Jv {
    Jv::Arr(v.iter().map(|x| Jv::Str(hexf(*x))).collect())
}

/// `sha256:<hex>` of bytes.
pub fn digest(b: &[u8]) -> String {
    format!("sha256:{}", to_hex(&sha256(b)))
}

/// The point file of one feature.
pub fn points_file(case: &str, label: &str, pts: &[[f64; 3]]) -> Vec<u8> {
    let mut s = format!("# DatumAlignFixture v1 simulated points case={case} label={label} count={}\n", pts.len());
    for p in pts {
        s.push_str(&format!("{} {} {}\n", hexf(p[0]), hexf(p[1]), hexf(p[2])));
    }
    s.into_bytes()
}

fn nominal_json(prec: &str, feat: &Feature) -> Jv {
    match feat {
        Feature::Plane { label, origin, normal, .. } => Jv::obj(vec![
            ("label", Jv::s(label)),
            ("precedence", Jv::s(prec)),
            ("feature_type", Jv::s("plane")),
            ("point", hex_arr(origin)),
            ("normal", hex_arr(normal)),
        ]),
        Feature::Cylinder { label, side, centre, axis, radius, .. } => Jv::obj(vec![
            ("label", Jv::s(label)),
            ("precedence", Jv::s(prec)),
            ("feature_type", Jv::s("cylinder")),
            ("point", hex_arr(centre)),
            ("axis", hex_arr(axis)),
            ("radius_m", Jv::Str(hexf(*radius))),
            ("side", Jv::s(side.as_str())),
        ]),
    }
}

/// One generated case: its core document (without `corpus_digest`) and point files.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedCase {
    pub name: &'static str,
    pub transform: Transform,
    pub core: Jv,
    /// `(file name, bytes, points)` per datum feature, in precedence order.
    pub point_files: Vec<(String, Vec<u8>, Vec<[f64; 3]>)>,
}

/// The whole corpus: every file's name and bytes, in a fixed order.
#[derive(Debug, Clone, PartialEq)]
pub struct Corpus {
    pub seed: u64,
    pub corpus_digest: String,
    pub cases: Vec<GeneratedCase>,
    pub files: Vec<(String, Vec<u8>)>,
}

/// The corpus digest: SHA-256 of [`CORPUS_HEADER`] then `<case> <sha256 of its core>\n` per
/// case in corpus order.
pub fn corpus_digest(cores: &[(&str, &Jv)]) -> String {
    let mut pre = String::from(CORPUS_HEADER);
    for (name, core) in cores {
        pre.push_str(&format!("{name} {}\n", digest(&canonical(core))));
    }
    digest(pre.as_bytes())
}

/// Generates the published corpus from `seed` (REQ-001): `invalid_seed` for 0.
pub fn generate(seed: u64) -> Result<Corpus, FixtError> {
    generate_cases(seed, &cases())
}

/// Generates a corpus of `table` from `seed`: `invalid_seed` for 0 or above [`MAX_SEED`],
/// `invalid_feature` for a case without features or with more than three, a repeated or empty
/// case name, unusable noise, or a feature that cannot be sampled.
pub fn generate_cases(seed: u64, table: &[CaseDef]) -> Result<Corpus, FixtError> {
    if seed == 0 || seed > MAX_SEED {
        return Err(FixtError::InvalidSeed { seed });
    }
    let mut cases: Vec<GeneratedCase> = Vec::new();
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for case in table {
        if case.name.is_empty() || !names.insert(case.name) {
            return Err(bad_feature(case.name, "case names must be non-empty and unique"));
        }
        check_case_name(case.name, case.name)
            .map_err(|_| bad_feature(case.name, "case names must match the format's case-name rule"))?;
        if let Some((sigma, nseed)) = case.noise {
            if !(sigma.is_finite() && sigma > 0.0 && (1..=MAX_SEED).contains(&nseed)) {
                return Err(bad_feature(case.name, "noise needs a finite sigma > 0 and a seed in 1..=2^53-1"));
            }
        }
        if case.features.is_empty() || case.features.len() > PRECEDENCE.len() {
            return Err(bad_feature(case.name, "a case has one to three datum features"));
        }
        let tf = transform(seed, case.geometry_case)?;
        let mut point_files = Vec::new();
        let mut measured = Vec::new();
        let mut nominal = Vec::new();
        for ((i, feat), prec) in case.features.iter().enumerate().zip(PRECEDENCE) {
            nominal.push(nominal_json(prec, feat));
            let pts = measured_points(seed, case, i as u64, feat)?;
            let file = format!("{}.{}.pts", case.name, feat.label());
            let bytes = points_file(case.name, feat.label(), &pts);
            measured.push(Jv::obj(vec![
                ("label", Jv::s(feat.label())),
                ("file", Jv::s(&file)),
                ("count", Jv::Int(pts.len() as u64)),
                ("digest", Jv::Str(digest(&bytes))),
                ("source", Jv::s("simulated")),
            ]));
            point_files.push((file, bytes, pts));
        }
        let noise = match case.noise {
            None => Jv::obj(vec![("kind", Jv::s("none")), ("sigma_m", Jv::Str(hexf(0.0))), ("seed", Jv::Int(0))]),
            Some((sigma, nseed)) => Jv::obj(vec![
                ("kind", Jv::s("gaussian_normal")),
                ("sigma_m", Jv::Str(hexf(sigma))),
                ("seed", Jv::Int(nseed)),
            ]),
        };
        let core = Jv::obj(vec![
            ("format", Jv::s(FORMAT)),
            ("version", Jv::Int(VERSION)),
            ("case", Jv::s(case.name)),
            ("generator", Jv::s(GENERATOR)),
            ("seed", Jv::Int(seed)),
            ("data", Jv::s("synthetic")),
            ("license", Jv::s("CC0-1.0")),
            ("units", Jv::s("m")),
            ("nominal_datums", Jv::Arr(nominal)),
            ("measured", Jv::Arr(measured)),
            (
                "true_transform",
                Jv::obj(vec![
                    ("maps", Jv::s("nominal_to_measured")),
                    ("rotation", hex_arr(&tf.r)),
                    ("translation_m", hex_arr(&tf.t)),
                    ("quaternion_wxyz", hex_arr(&tf.q)),
                ]),
            ),
            ("expected_free_dof", Jv::Arr(case.free.iter().map(|d| Jv::Str((*d).to_string())).collect())),
            ("noise", noise),
        ]);
        cases.push(GeneratedCase { name: case.name, transform: tf, core, point_files });
    }
    let refs: Vec<(&str, &Jv)> = cases.iter().map(|c| (c.name, &c.core)).collect();
    let cd = corpus_digest(&refs);
    let mut files = Vec::new();
    let mut index_cases = Vec::new();
    for c in &cases {
        let mut doc = c.core.clone();
        if let Jv::Obj(m) = &mut doc {
            m.push(("corpus_digest".to_string(), Jv::Str(cd.clone())));
        }
        let file = format!("{}.json", c.name);
        index_cases.push(Jv::obj(vec![
            ("case", Jv::s(c.name)),
            ("file", Jv::s(&file)),
            ("core_digest", Jv::Str(digest(&canonical(&c.core)))),
        ]));
        files.push((file, json_file(&doc)));
        for (pf, bytes, _) in &c.point_files {
            files.push((pf.clone(), bytes.clone()));
        }
    }
    let index = Jv::obj(vec![
        ("format", Jv::s(INDEX_FORMAT)),
        ("version", Jv::Int(VERSION)),
        ("generator", Jv::s(GENERATOR)),
        ("seed", Jv::Int(seed)),
        ("cases", Jv::Arr(index_cases)),
        ("corpus_digest", Jv::Str(cd.clone())),
    ]);
    files.insert(0, ("corpus.json".to_string(), json_file(&index)));
    Ok(Corpus { seed, corpus_digest: cd, cases, files })
}

/// Writes every file into the existing directory `dir`; `write_failed` names the first file
/// that could not be written. Returns the number of files written.
pub fn write_files(dir: &str, files: &[(String, Vec<u8>)]) -> Result<usize, FixtError> {
    for (name, bytes) in files {
        let target = format!("{dir}/{name}");
        std::fs::write(&target, bytes).map_err(|e| FixtError::WriteFailed { file: target, reason: e.to_string() })?;
    }
    Ok(files.len())
}

// ------------------------------------------------------------------------------- reading

/// Windows reserved device names: a file whose stem is one of these (in any case, with any
/// extension) opens the device instead of a file on Windows, so the format refuses them.
const DEVICE_STEMS: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

fn is_device_stem(stem: &str) -> bool {
    DEVICE_STEMS.iter().any(|d| d.eq_ignore_ascii_case(stem))
}

/// A file name the format allows: `corpus.json`, `<case>.json`, or `<case>.<LABEL>.pts` with
/// `<case>` a valid case name (`[a-z0-9_]{1,64}`, not a Windows device stem) and `<LABEL>` one
/// uppercase letter. Anything else (separators, `..`, absolute names, device names) is refused
/// before any read.
fn check_file_name(name: &str) -> Result<(), FixtError> {
    if name == "corpus.json" {
        return Ok(());
    }
    let refuse = || invalid(name, "file name outside the format's pattern");
    let stem = if let Some(stem) = name.strip_suffix(".json") {
        stem
    } else if let Some(rest) = name.strip_suffix(".pts") {
        match rest.rsplit_once('.') {
            Some((stem, label)) if label.len() == 1 && label.bytes().all(|c| c.is_ascii_uppercase()) => stem,
            _ => return Err(refuse()),
        }
    } else {
        return Err(refuse());
    };
    check_case_name(name, stem).map_err(|_| refuse())
}

/// Reads `corpus.json` from `dir` and every file it references; each name is checked against
/// the format's file-name rule before it is read.
pub fn load_dir(dir: &str) -> Result<Vec<(String, Vec<u8>)>, FixtError> {
    load_with(|name| {
        let target = format!("{dir}/{name}");
        std::fs::read(&target).map_err(|e| FixtError::ReadFailed { file: target, reason: e.to_string() })
    })
}

/// [`load_dir`] over any reader: `fetch` is called only with names that passed the file-name
/// rule.
pub fn load_with(fetch: impl Fn(&str) -> Result<Vec<u8>, FixtError>) -> Result<Vec<(String, Vec<u8>)>, FixtError> {
    let read = |name: &str| -> Result<Vec<u8>, FixtError> {
        check_file_name(name)?;
        fetch(name)
    };
    let index_bytes = read("corpus.json")?;
    let index = parse_json_file("corpus.json", &index_bytes)?;
    let mut files = vec![("corpus.json".to_string(), index_bytes)];
    let cases = match index.get("cases") {
        Some(Jv::Arr(c)) => c.clone(),
        _ => return Err(invalid("corpus.json", "cases must be an array")),
    };
    for c in &cases {
        let file = str_field("corpus.json", c, "file")?;
        let bytes = read(file)?;
        let doc = parse_json_file(file, &bytes)?;
        files.push((file.to_string(), bytes));
        if let Some(Jv::Arr(ms)) = doc.get("measured") {
            for m in ms {
                let pf = str_field(file, m, "file")?;
                files.push((pf.to_string(), read(pf)?));
            }
        }
    }
    Ok(files)
}

fn str_field<'a>(file: &str, v: &'a Jv, k: &str) -> Result<&'a str, FixtError> {
    match v.get(k) {
        Some(Jv::Str(s)) => Ok(s),
        Some(_) => Err(invalid(file, format!("{k} must be a string"))),
        None => Err(invalid(file, format!("missing {k}"))),
    }
}

fn int_field(file: &str, v: &Jv, k: &str) -> Result<u64, FixtError> {
    match v.get(k) {
        Some(Jv::Int(n)) => Ok(*n),
        Some(_) => Err(invalid(file, format!("{k} must be an integer"))),
        None => Err(invalid(file, format!("missing {k}"))),
    }
}

fn arr_field<'a>(file: &str, v: &'a Jv, k: &str) -> Result<&'a [Jv], FixtError> {
    match v.get(k) {
        Some(Jv::Arr(a)) => Ok(a),
        Some(_) => Err(invalid(file, format!("{k} must be an array"))),
        None => Err(invalid(file, format!("missing {k}"))),
    }
}

fn keys_exactly(file: &str, v: &Jv, what: &str, keys: &[&str]) -> Result<(), FixtError> {
    let Jv::Obj(m) = v else {
        return Err(invalid(file, format!("{what} must be an object")));
    };
    for (k, _) in m {
        if !keys.contains(&k.as_str()) {
            return Err(invalid(file, format!("{what}: unknown key {k:?}")));
        }
    }
    for k in keys {
        if v.get(k).is_none() {
            return Err(invalid(file, format!("{what}: missing key {k:?}")));
        }
    }
    Ok(())
}

/// Parses 16 lowercase hex digits as IEEE-754 bits; refuses NaN and infinities.
pub fn unhex(file: &str, s: &str) -> Result<f64, FixtError> {
    if s.len() != 16 || !s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return Err(invalid(file, format!("{s:?} is not 16 lowercase hex digits")));
    }
    let bits = u64::from_str_radix(s, 16).map_err(|e| invalid(file, e.to_string()))?;
    let x = f64::from_bits(bits);
    if !x.is_finite() {
        return Err(invalid(file, format!("{s} is not a finite number")));
    }
    Ok(x)
}

fn hex_vec<const N: usize>(file: &str, v: &Jv, k: &str) -> Result<[f64; N], FixtError> {
    let a = arr_field(file, v, k)?;
    if a.len() != N {
        return Err(invalid(file, format!("{k} must have {N} entries")));
    }
    let mut out = [0.0; N];
    for (o, x) in out.iter_mut().zip(a) {
        match x {
            Jv::Str(s) => *o = unhex(file, s)?,
            _ => return Err(invalid(file, format!("{k} entries must be hex strings"))),
        }
    }
    Ok(out)
}

fn norm2(v: &[f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]
}

/// A nominal datum feature as read from a case file.
#[derive(Debug, Clone, PartialEq)]
pub enum NominalDatum {
    Plane { label: String, point: [f64; 3], normal: [f64; 3] },
    Cylinder { label: String, point: [f64; 3], axis: [f64; 3], radius: f64, side: Side },
}

impl NominalDatum {
    /// The datum label.
    pub fn label(&self) -> &str {
        match self {
            NominalDatum::Plane { label, .. } | NominalDatum::Cylinder { label, .. } => label,
        }
    }
}

/// One validated case. Built only by [`validate`]; read through the accessors.
#[derive(Debug, Clone, PartialEq)]
pub struct FixtureCase {
    name: String,
    seed: u64,
    datums: Vec<NominalDatum>,
    points: Vec<Vec<[f64; 3]>>,
    transform: Transform,
    free: Vec<String>,
    noise: Option<(f64, u64)>,
}

impl FixtureCase {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn seed(&self) -> u64 {
        self.seed
    }
    pub fn datums(&self) -> &[NominalDatum] {
        &self.datums
    }
    /// The simulated measured points of each datum, in precedence order.
    pub fn points(&self) -> &[Vec<[f64; 3]>] {
        &self.points
    }
    /// The known motion, nominal to measured.
    pub fn transform(&self) -> &Transform {
        &self.transform
    }
    pub fn expected_free_dof(&self) -> &[String] {
        &self.free
    }
    /// `None` for a noise-free case, else (sigma in metres, noise seed).
    pub fn noise(&self) -> Option<(f64, u64)> {
        self.noise
    }
}

/// What [`validate`] checked. Built only by [`validate`]; read through the accessors.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationReport {
    corpus_digest: String,
    cases: Vec<FixtureCase>,
    files: usize,
    points: usize,
    checks: usize,
}

impl ValidationReport {
    /// The verified corpus digest.
    pub fn corpus_digest(&self) -> &str {
        &self.corpus_digest
    }
    /// The validated cases, in corpus order.
    pub fn cases(&self) -> &[FixtureCase] {
        &self.cases
    }
    /// Files validated (the index, every case file and every point file).
    pub fn files(&self) -> usize {
        self.files
    }
    /// Points read across every point file.
    pub fn points(&self) -> usize {
        self.points
    }
    /// Individual checks made (keys, values, digests, bounds, points).
    pub fn checks(&self) -> usize {
        self.checks
    }
}

fn parse_points(file: &str, raw: &[u8], case: &str, label: &str, count: u64) -> Result<Vec<[f64; 3]>, FixtError> {
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(invalid(file, "byte order mark"));
    }
    if let Some(pos) = raw.iter().position(|c| *c != b'\n' && !(0x20..0x7F).contains(c)) {
        return Err(invalid(file, format!("control or non-ASCII byte at {pos}")));
    }
    let text = String::from_utf8_lossy(raw);
    let Some(body) = text.strip_suffix('\n') else {
        return Err(invalid(file, "must end with LF"));
    };
    let mut lines = body.split('\n');
    let head = format!("# DatumAlignFixture v1 simulated points case={case} label={label} count={count}");
    match lines.next() {
        Some(h) if h == head => {}
        Some(h) if h.starts_with("# DatumAlignFixture v") && !h.starts_with("# DatumAlignFixture v1 ") => {
            return Err(FixtError::UnsupportedVersion { file: file.to_string(), version: h.to_string() })
        }
        _ => return Err(invalid(file, format!("header must be {head:?}"))),
    }
    let mut pts = Vec::new();
    for line in lines {
        if pts.len() as u64 == count {
            return Err(invalid(file, format!("more than {count} records, header and case say {count}")));
        }
        let mut it = line.split(' ');
        let (Some(x), Some(y), Some(z), None) = (it.next(), it.next(), it.next(), it.next()) else {
            return Err(invalid(file, format!("record {} must be three hex numbers", pts.len())));
        };
        pts.push([unhex(file, x)?, unhex(file, y)?, unhex(file, z)?]);
    }
    if pts.len() as u64 != count {
        return Err(invalid(file, format!("{} records, header and case say {count}", pts.len())));
    }
    Ok(pts)
}

fn check_format(file: &str, v: &Jv, format: &str) -> Result<(), FixtError> {
    if str_field(file, v, "format")? != format {
        return Err(invalid(file, format!("format must be {format:?}")));
    }
    match v.get("version") {
        Some(Jv::Int(1)) => Ok(()),
        Some(Jv::Int(n)) => Err(FixtError::UnsupportedVersion { file: file.to_string(), version: n.to_string() }),
        _ => Err(invalid(file, "version must be an integer")),
    }
}

fn check_digest_text(file: &str, s: &str) -> Result<(), FixtError> {
    let ok = s.len() == 71
        && s.starts_with("sha256:")
        && s.bytes().skip(7).all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    if ok {
        Ok(())
    } else {
        Err(invalid(file, format!("{s:?} is not a sha256: digest")))
    }
}

fn check_case_name(file: &str, s: &str) -> Result<(), FixtError> {
    if s.is_empty() || s.len() > 64 || !s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') {
        return Err(invalid(file, format!("case name {s:?} must match [a-z0-9_]{{1,64}}")));
    }
    if is_device_stem(s) {
        return Err(invalid(file, format!("case name {s:?} is a Windows device name")));
    }
    Ok(())
}

fn check_transform(file: &str, v: &Jv, checks: &mut usize) -> Result<Transform, FixtError> {
    keys_exactly(file, v, "true_transform", &["maps", "quaternion_wxyz", "rotation", "translation_m"])?;
    if str_field(file, v, "maps")? != "nominal_to_measured" {
        return Err(invalid(file, "true_transform.maps must be \"nominal_to_measured\""));
    }
    let r: [f64; 9] = hex_vec(file, v, "rotation")?;
    let t: [f64; 3] = hex_vec(file, v, "translation_m")?;
    let q: [f64; 4] = hex_vec(file, v, "quaternion_wxyz")?;
    // R^T R = I and det R = +1 within FRAME_TOL (absolute; every entry is of order 1).
    let mut worst = 0.0;
    for i in 0..3 {
        for j in 0..3 {
            let mut acc = r[i] * r[j];
            acc += r[3 + i] * r[3 + j];
            acc += r[6 + i] * r[6 + j];
            let e = acc - if i == j { 1.0 } else { 0.0 };
            worst = num("frame.orth", f::total_max(worst, e.abs()))?;
            *checks += 1;
        }
    }
    if worst > FRAME_TOL {
        return Err(invalid(file, format!("rotation is not orthonormal: |R^T R - I| = {worst:e}")));
    }
    let det =
        r[0] * (r[4] * r[8] - r[5] * r[7]) - r[1] * (r[3] * r[8] - r[5] * r[6]) + r[2] * (r[3] * r[7] - r[4] * r[6]);
    if (det - 1.0).abs() > FRAME_TOL {
        return Err(invalid(file, format!("rotation determinant {det} is not +1")));
    }
    let qq = (q[0] * q[0] + q[1] * q[1]) + (q[2] * q[2] + q[3] * q[3]);
    if (qq - 1.0).abs() > FRAME_TOL || q[0] <= 0.0 {
        return Err(invalid(file, "quaternion must be unit with w > 0"));
    }
    let rq = quat_matrix(q);
    for (a, b) in r.iter().zip(rq.iter()) {
        if (a - b).abs() > FRAME_TOL {
            return Err(invalid(file, "rotation and quaternion disagree"));
        }
        *checks += 1;
    }
    let vn = num("frame.v", f::sqrt(norm2(&[q[1], q[2], q[3]])))?;
    if vn >= 1.0 {
        return Err(invalid(file, "quaternion vector part must be below 1"));
    }
    let angle = 2.0 * num("frame.angle", f::asin(vn))?;
    if angle > MAX_ROTATION_RAD {
        return Err(invalid(file, format!("rotation angle {angle} rad above 5 degrees")));
    }
    let tn = num("frame.t", f::sqrt(norm2(&t)))?;
    if tn > MAX_TRANSLATION_M {
        return Err(invalid(file, format!("translation {tn} m above 10 mm")));
    }
    *checks += 4;
    Ok(Transform { q, r, t })
}

fn check_datum(file: &str, i: usize, v: &Jv, checks: &mut usize) -> Result<NominalDatum, FixtError> {
    let what = format!("nominal_datums[{i}]");
    let label = str_field(file, v, "label")?.to_string();
    if label.len() != 1 || !label.bytes().all(|c| c.is_ascii_uppercase()) {
        return Err(invalid(file, format!("{what}: label must be one uppercase letter")));
    }
    let prec = str_field(file, v, "precedence")?;
    if PRECEDENCE.get(i) != Some(&prec) {
        return Err(invalid(file, format!("{what}: precedence {prec:?} out of order")));
    }
    let unit = |d: &[f64; 3], k: &str| -> Result<(), FixtError> {
        if (norm2(d) - 1.0).abs() > FRAME_TOL {
            return Err(invalid(file, format!("{what}: {k} must be a unit vector")));
        }
        Ok(())
    };
    *checks += 3;
    match str_field(file, v, "feature_type")? {
        "plane" => {
            keys_exactly(file, v, &what, &["feature_type", "label", "normal", "point", "precedence"])?;
            let normal = hex_vec(file, v, "normal")?;
            unit(&normal, "normal")?;
            Ok(NominalDatum::Plane { label, point: hex_vec(file, v, "point")?, normal })
        }
        "cylinder" => {
            keys_exactly(
                file,
                v,
                &what,
                &["axis", "feature_type", "label", "point", "precedence", "radius_m", "side"],
            )?;
            let axis = hex_vec(file, v, "axis")?;
            unit(&axis, "axis")?;
            let radius = unhex(file, str_field(file, v, "radius_m")?)?;
            if radius <= 0.0 {
                return Err(invalid(file, format!("{what}: radius_m must be positive")));
            }
            let side = match str_field(file, v, "side")? {
                "internal" => Side::Internal,
                "external" => Side::External,
                s => return Err(invalid(file, format!("{what}: side {s:?} is not internal or external"))),
            };
            Ok(NominalDatum::Cylinder { label, point: hex_vec(file, v, "point")?, axis, radius, side })
        }
        other => Err(invalid(file, format!("{what}: feature_type {other:?} is not plane or cylinder"))),
    }
}

const CASE_KEYS: [&str; 14] = [
    "case",
    "corpus_digest",
    "data",
    "expected_free_dof",
    "format",
    "generator",
    "license",
    "measured",
    "noise",
    "nominal_datums",
    "seed",
    "true_transform",
    "units",
    "version",
];

fn check_case(
    file: &str,
    doc: &Jv,
    files: &BTreeMap<&str, &[u8]>,
    corpus: &str,
    checks: &mut usize,
) -> Result<(FixtureCase, Jv), FixtError> {
    check_format(file, doc, FORMAT)?;
    keys_exactly(file, doc, "case", &CASE_KEYS)?;
    let name = str_field(file, doc, "case")?.to_string();
    check_case_name(file, &name)?;
    if file != format!("{name}.json") {
        return Err(invalid(file, format!("case {name:?} must live in {name}.json")));
    }
    if str_field(file, doc, "generator")?.is_empty() {
        return Err(invalid(file, "generator must not be empty"));
    }
    for (k, want) in [("data", "synthetic"), ("license", "CC0-1.0"), ("units", "m")] {
        if str_field(file, doc, k)? != want {
            return Err(invalid(file, format!("{k} must be {want:?}")));
        }
    }
    let seed = int_field(file, doc, "seed")?;
    if seed == 0 {
        return Err(invalid(file, "seed 0 is reserved"));
    }
    let cd = str_field(file, doc, "corpus_digest")?;
    check_digest_text(file, cd)?;
    if cd != corpus {
        return Err(invalid(file, "corpus_digest differs from corpus.json"));
    }
    *checks += 9;
    let nd = arr_field(file, doc, "nominal_datums")?;
    if nd.is_empty() || nd.len() > 3 {
        return Err(invalid(file, "nominal_datums must have 1 to 3 entries"));
    }
    let mut datums = Vec::new();
    for (i, d) in nd.iter().enumerate() {
        let datum = check_datum(file, i, d, checks)?;
        if datums.iter().any(|x: &NominalDatum| x.label() == datum.label()) {
            return Err(invalid(file, format!("datum label {} repeated", datum.label())));
        }
        datums.push(datum);
    }
    let ms = arr_field(file, doc, "measured")?;
    if ms.len() != datums.len() {
        return Err(invalid(file, "measured must have one entry per nominal datum"));
    }
    let mut points = Vec::new();
    for (m, d) in ms.iter().zip(&datums) {
        keys_exactly(file, m, "measured entry", &["count", "digest", "file", "label", "source"])?;
        if str_field(file, m, "label")? != d.label() {
            return Err(invalid(file, "measured labels must follow nominal_datums"));
        }
        if str_field(file, m, "source")? != "simulated" {
            return Err(invalid(file, "measured.source must be \"simulated\" (D-045)"));
        }
        let pf = str_field(file, m, "file")?;
        if pf != format!("{name}.{}.pts", d.label()) {
            return Err(invalid(file, format!("point file {pf:?} must be {name}.{}.pts", d.label())));
        }
        let count = int_field(file, m, "count")?;
        if count < MIN_POINTS as u64 {
            return Err(invalid(file, format!("{pf}: {count} points, fewer than {MIN_POINTS}")));
        }
        let dg = str_field(file, m, "digest")?;
        check_digest_text(file, dg)?;
        let raw = files.get(pf).ok_or_else(|| invalid(file, format!("point file {pf} is missing")))?;
        if digest(raw) != dg {
            return Err(invalid(pf, "digest differs from the case file"));
        }
        points.push(parse_points(pf, raw, &name, d.label(), count)?);
        *checks += 8;
    }
    let transform = check_transform(file, doc.get("true_transform").unwrap_or(&Jv::Int(0)), checks)?;
    let mut free = Vec::new();
    let mut last = None;
    for x in arr_field(file, doc, "expected_free_dof")? {
        let Jv::Str(s) = x else {
            return Err(invalid(file, "expected_free_dof entries must be strings"));
        };
        let Some(pos) = DOF_ORDER.iter().position(|d| d == s) else {
            return Err(invalid(file, format!("{s:?} is not one of tx, ty, tz, rx, ry, rz")));
        };
        if last.is_some_and(|l| l >= pos) {
            return Err(invalid(file, "expected_free_dof must be unique and in tx, ty, tz, rx, ry, rz order"));
        }
        last = Some(pos);
        free.push(s.clone());
        *checks += 1;
    }
    let nz = doc.get("noise").unwrap_or(&Jv::Int(0));
    keys_exactly(file, nz, "noise", &["kind", "seed", "sigma_m"])?;
    let sigma_text = str_field(file, nz, "sigma_m")?;
    let sigma = unhex(file, sigma_text)?;
    let nseed = int_field(file, nz, "seed")?;
    let noise = match str_field(file, nz, "kind")? {
        "none" if sigma.to_bits() == 0 && nseed == 0 => None,
        "none" => return Err(invalid(file, "noise kind none needs sigma_m +0 and seed 0")),
        "gaussian_normal" if sigma > 0.0 && nseed > 0 => Some((sigma, nseed)),
        "gaussian_normal" => return Err(invalid(file, "gaussian_normal noise needs sigma_m > 0 and seed >= 1")),
        k => return Err(invalid(file, format!("noise kind {k:?} is not none or gaussian_normal"))),
    };
    *checks += 3;
    let mut core = doc.clone();
    if let Jv::Obj(m) = &mut core {
        m.retain(|(k, _)| k != "corpus_digest");
    }
    Ok((FixtureCase { name, seed, datums, points, transform, free, noise }, core))
}

/// Validates a whole corpus held in memory against the v1 layout (AC-3): the index, every
/// case file, every point file, every digest and the corpus digest. Unknown keys, missing keys,
/// unsupported versions, non-canonical bytes, a BOM, control bytes and files nobody references
/// are refused.
pub fn validate(files: &[(String, Vec<u8>)]) -> Result<ValidationReport, FixtError> {
    let mut by_name: BTreeMap<&str, &[u8]> = BTreeMap::new();
    for (n, b) in files {
        check_file_name(n)?;
        if by_name.insert(n.as_str(), b.as_slice()).is_some() {
            return Err(invalid(n, "file given twice"));
        }
    }
    let mut checks = 0;
    let idx_raw = by_name.get("corpus.json").ok_or_else(|| invalid("corpus.json", "missing"))?;
    let index = parse_json_file("corpus.json", idx_raw)?;
    check_format("corpus.json", &index, INDEX_FORMAT)?;
    keys_exactly(
        "corpus.json",
        &index,
        "corpus",
        &["cases", "corpus_digest", "format", "generator", "seed", "version"],
    )?;
    let corpus = str_field("corpus.json", &index, "corpus_digest")?.to_string();
    check_digest_text("corpus.json", &corpus)?;
    let seed = int_field("corpus.json", &index, "seed")?;
    if seed == 0 {
        return Err(invalid("corpus.json", "seed 0 is reserved"));
    }
    let entries = arr_field("corpus.json", &index, "cases")?;
    if entries.is_empty() {
        return Err(invalid("corpus.json", "cases must not be empty"));
    }
    checks += 5;
    let mut cases = Vec::new();
    let mut cores: Vec<(String, Jv)> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut used = 1;
    let mut points = 0;
    for e in entries {
        keys_exactly("corpus.json", e, "cases entry", &["case", "core_digest", "file"])?;
        let name = str_field("corpus.json", e, "case")?;
        let file = str_field("corpus.json", e, "file")?;
        if !seen.insert(name) {
            return Err(invalid("corpus.json", format!("case {name:?} listed twice")));
        }
        let raw = by_name.get(file).ok_or_else(|| invalid(file, "missing"))?;
        let doc = parse_json_file(file, raw)?;
        let (fc, core) = check_case(file, &doc, &by_name, &corpus, &mut checks)?;
        if fc.name != name {
            return Err(invalid("corpus.json", format!("entry {name:?} points at case {:?}", fc.name)));
        }
        if fc.seed != seed {
            return Err(invalid(file, "seed differs from corpus.json"));
        }
        let cdg = str_field("corpus.json", e, "core_digest")?;
        if digest(&canonical(&core)) != cdg {
            return Err(invalid(file, "core digest differs from corpus.json"));
        }
        checks += 4;
        used += 1 + fc.points.len();
        points += fc.points.iter().map(Vec::len).sum::<usize>();
        cores.push((name.to_string(), core));
        cases.push(fc);
    }
    if used != by_name.len() {
        return Err(invalid("corpus.json", format!("{} files given, {used} referenced", by_name.len())));
    }
    let refs: Vec<(&str, &Jv)> = cores.iter().map(|(n, c)| (n.as_str(), c)).collect();
    if corpus_digest(&refs) != corpus {
        return Err(invalid("corpus.json", "corpus_digest differs from the recomputation"));
    }
    checks += 2;
    Ok(ValidationReport { corpus_digest: corpus, cases, files: used, points, checks })
}

// ------------------------------------------------------------------------------- AC-2

/// Distance of measured points to the transformed nominal surface of `datum`: each point is
/// mapped back by [`Transform::preimage`] and measured to the nominal plane (`|n . (q - p)|`)
/// or cylinder (`| |(q - p) - ((q - p) . a) a| - r |`). Returns how many points were checked
/// and the largest distance.
pub fn max_surface_distance(datum: &NominalDatum, tf: &Transform, pts: &[[f64; 3]]) -> Result<(usize, f64), FixtError> {
    let mut worst = 0.0;
    for m in pts {
        let q = tf.preimage(*m);
        let d = match datum {
            NominalDatum::Plane { point, normal, .. } => {
                let v = [q[0] - point[0], q[1] - point[1], q[2] - point[2]];
                ((normal[0] * v[0] + normal[1] * v[1]) + normal[2] * v[2]).abs()
            }
            NominalDatum::Cylinder { point, axis, radius, .. } => {
                let v = [q[0] - point[0], q[1] - point[1], q[2] - point[2]];
                let along = (axis[0] * v[0] + axis[1] * v[1]) + axis[2] * v[2];
                let w = [v[0] - along * axis[0], v[1] - along * axis[1], v[2] - along * axis[2]];
                (num("distance.rho", f::sqrt(norm2(&w)))? - radius).abs()
            }
        };
        worst = num("distance.max", f::total_max(worst, d))?;
    }
    Ok((pts.len(), worst))
}
