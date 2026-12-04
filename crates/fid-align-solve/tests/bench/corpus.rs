//! The seeded best-fit corpus `fid.aln.bfit.bench/v1` (REQ-ALN.BFIT.BENCH-001, -002, -005).
//!
//! The corpus is defined in `fixtures/aln/bfit/bench-v1/make_corpus.py`, the independent
//! Python reference whose `manifest.json` pins every digest; this module computes the same
//! bytes with the same operations in the same order (KNP-1: no FMA, `fid-num` square root and
//! logarithm, the Philox counter-based generator, no hash maps), so any change to either side
//! shows up as a digest mismatch (AC-1).
//!
//! Three families of four reference meshes (prismatic boxes, freeform height-field patches,
//! D-profile shafts), each with a 50,000-point noise-free measured cloud and a noisy one
//! (Gaussian, standard deviation 10 µm along the face normal), and a known pose
//! (rotation at most 2 degrees, translation under 1 % of the bounding-box diagonal) that maps
//! the measured clouds onto the reference: `p = R m + t`. The timing case is a 1,000,000
//! triangle freeform patch with one measured point per triangle (its centroid).

use std::collections::BTreeMap;

use fid_geo_types::{FrameRef, GeoTypeError, Mesh};
use fid_kci::kci::Sha256;
use fid_num::rng::{Address, Cursor};
use fid_num::NumError;
use fid_types::Digest;

/// The corpus format; the first bytes of the digest stream.
pub const FORMAT: &str = "fid.aln.bfit.bench/v1";
/// The timing case format.
pub const TIMING_FORMAT: &str = "fid.aln.bfit.bench.timing/v1";
/// The seed of the published corpus `fixtures/aln/bfit/bench-v1`.
pub const DEFAULT_SEED: u64 = 7;
/// Points in each measured cloud (REQ-001).
pub const CLOUD_POINTS: usize = 50_000;
/// Standard deviation of the noisy clouds, metres (REQ-001).
pub const NOISE_SIGMA_M: f64 = 1e-5;
/// Reference meshes per family; 3 families give 12 (REQ-001).
pub const PER_FAMILY: u32 = 4;
/// Cases in the corpus.
pub const CASES: u32 = 3 * PER_FAMILY;
/// Triangles of the timing reference and points of the timing cloud (REQ-005).
pub const TIMING_SIZE: usize = 1_000_000;
/// Most draws of each rejection loop (rotation, translation, polar Gaussian). The chance of
/// exhausting one is below 0.5^256; the error exists so that the loop is bounded.
pub const MAX_TRIES: u32 = 256;
/// The integer quaternion's scalar part and the bound on its vector part: the rotation angle
/// is at most `2 atan(1140 / 65536)`, about 1.993 degrees (REQ-002).
pub const QUAT_W: i64 = 65_536;
/// See [`QUAT_W`].
pub const QUAT_K: i64 = 1_140;
/// Translations are drawn in the ball of radius `sqrt(0.999)` times 1 % of the diagonal.
pub const TRANSLATION_BALL: f64 = 0.999;
/// The frame every corpus mesh and cloud is in.
pub const FRAME: FrameRef = FrameRef::from_bytes(*b"aln.bfit.bench.1");

const TIMING_CASE: u32 = 12;
const PRISM_CELLS: u32 = 6;
const FREEFORM_CELLS: u32 = 32;
const TIMING_NX: u32 = 1_000;
const TIMING_NY: u32 = 500;
const ARC_SEGMENTS: u32 = 48;
const LENGTH_SEGMENTS: u32 = 8;

type V3 = [f64; 3];
type M3 = [[f64; 3]; 3];

/// The three reference families (REQ-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// Axis-aligned boxes, every face a 6 x 6 grid: plane-rich prismatic parts.
    Prismatic,
    /// Cubic height-field patches on a 32 x 32 grid.
    Freeform,
    /// D-profile shafts: a cylinder with one flat and two end caps.
    Cylinder,
}

impl Family {
    /// All families in corpus order.
    pub const ALL: [Family; 3] = [Family::Prismatic, Family::Freeform, Family::Cylinder];

    /// The family's code in the digest stream.
    pub fn code(self) -> u8 {
        match self {
            Family::Prismatic => 0,
            Family::Freeform => 1,
            Family::Cylinder => 2,
        }
    }

    /// The family's name.
    pub fn name(self) -> &'static str {
        match self {
            Family::Prismatic => "prismatic",
            Family::Freeform => "freeform",
            Family::Cylinder => "cylinder",
        }
    }
}

/// A rigid pose `p = r m + t` (rotation rows, translation in metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub r: M3,
    pub t: V3,
}

/// Every way the generator refuses.
#[derive(Debug, Clone, PartialEq)]
pub enum BenchError {
    /// The seed text is not a canonical decimal `u64` (`invalid_seed`).
    InvalidSeed { text: String, reason: &'static str },
    /// A rejection loop used all [`MAX_TRIES`] draws.
    DrawExhausted { case: u32, what: &'static str },
    /// A generated triangle has zero area.
    ZeroArea { case: u32, triangle: usize },
    /// A count does not fit the digest stream's `u32`.
    TooLarge { case: u32, what: &'static str },
    /// The mesh refused the generated vertices or triangles.
    Mesh { case: u32, error: GeoTypeError },
    /// A `fid-num` operation refused (non-finite or out of domain).
    Numeric { case: u32, error: NumError },
    /// The results file could not be written (`write_failed`).
    WriteFailed { target: String, reason: String },
}

impl BenchError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            BenchError::InvalidSeed { .. } => "invalid_seed",
            BenchError::DrawExhausted { .. } => "draw_exhausted",
            BenchError::ZeroArea { .. } => "zero_area",
            BenchError::TooLarge { .. } => "too_large",
            BenchError::Mesh { .. } => "mesh_refused",
            BenchError::Numeric { .. } => "numeric",
            BenchError::WriteFailed { .. } => "write_failed",
        }
    }
}

/// Reads a seed: canonical decimal only (digits, no sign, no leading zero, no whitespace,
/// at most `u64::MAX`), so every seed has exactly one spelling.
pub fn parse_seed(text: &str) -> Result<u64, BenchError> {
    let bad = |reason| Err(BenchError::InvalidSeed { text: text.to_string(), reason });
    if text.is_empty() {
        return bad("empty");
    }
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return bad("not_decimal_digits");
    }
    if text.len() > 1 && text.starts_with('0') {
        return bad("leading_zero");
    }
    match text.parse::<u64>() {
        Ok(v) => Ok(v),
        Err(_) => bad("out_of_range"),
    }
}

/// One corpus case (REQ-001, REQ-002). Fields are private: the digest covers them.
#[derive(Debug, Clone)]
pub struct BenchCase {
    id: String,
    family: Family,
    j: u32,
    vertices: Vec<V3>,
    triangles: Vec<[u32; 3]>,
    reference: Mesh,
    measured: Vec<V3>,
    noisy: Vec<V3>,
    true_pose: Pose,
    diagonal: f64,
}

impl BenchCase {
    /// `<family>-<j>`, or `timing`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The family.
    pub fn family(&self) -> Family {
        self.family
    }

    /// The reference mesh.
    pub fn reference(&self) -> &Mesh {
        &self.reference
    }

    /// The reference vertices (as in the mesh).
    pub fn vertices(&self) -> &[V3] {
        &self.vertices
    }

    /// The reference triangles (as in the mesh).
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// The noise-free measured cloud.
    pub fn measured(&self) -> &[V3] {
        &self.measured
    }

    /// The noisy measured cloud (empty for the timing case).
    pub fn noisy(&self) -> &[V3] {
        &self.noisy
    }

    /// The known pose mapping the measured clouds onto the reference.
    pub fn true_pose(&self) -> &Pose {
        &self.true_pose
    }

    /// The reference bounding-box diagonal, metres.
    pub fn diagonal(&self) -> f64 {
        self.diagonal
    }

    /// The case's bytes in the digest stream.
    fn write_block(&self, h: &mut Sha256) {
        h.update(&[self.family.code()]);
        h.update(&self.j.to_le_bytes());
        write_points(h, &self.vertices);
        let mut buf = Vec::with_capacity(4 + 12 * self.triangles.len());
        buf.extend_from_slice(&(self.triangles.len() as u32).to_le_bytes());
        for t in &self.triangles {
            for &i in t {
                buf.extend_from_slice(&i.to_le_bytes());
            }
        }
        for row in &self.true_pose.r {
            for &x in row {
                buf.extend_from_slice(&x.to_le_bytes());
            }
        }
        for &x in &self.true_pose.t {
            buf.extend_from_slice(&x.to_le_bytes());
        }
        h.update(&buf);
        write_points(h, &self.measured);
        write_points(h, &self.noisy);
    }

    /// SHA-256 of the case's block alone.
    pub fn digest(&self) -> Digest {
        let mut h = Sha256::new();
        self.write_block(&mut h);
        Digest::from_bytes(h.finish())
    }
}

/// Counts were checked to fit `u32` when the case was built ([`check_counts`]).
fn write_points(h: &mut Sha256, pts: &[V3]) {
    let mut buf = Vec::with_capacity(4 + 24 * pts.len());
    buf.extend_from_slice(&(pts.len() as u32).to_le_bytes());
    for p in pts {
        for &x in p {
            buf.extend_from_slice(&x.to_le_bytes());
        }
    }
    h.update(&buf);
}

/// The 12 corpus cases and the seed they came from.
#[derive(Debug, Clone)]
pub struct Corpus {
    seed: u64,
    cases: Vec<BenchCase>,
}

impl Corpus {
    /// The seed.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The cases in corpus order.
    pub fn cases(&self) -> &[BenchCase] {
        &self.cases
    }

    /// SHA-256 of the whole corpus stream (AC-1).
    pub fn digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(FORMAT.as_bytes());
        h.update(&self.seed.to_le_bytes());
        h.update(&(self.cases.len() as u32).to_le_bytes());
        for c in &self.cases {
            c.write_block(&mut h);
        }
        Digest::from_bytes(h.finish())
    }
}

/// SHA-256 of the timing case stream.
pub fn timing_digest(seed: u64, case: &BenchCase) -> Digest {
    let mut h = Sha256::new();
    h.update(TIMING_FORMAT.as_bytes());
    h.update(&seed.to_le_bytes());
    case.write_block(&mut h);
    Digest::from_bytes(h.finish())
}

// ------------------------------------------------------------------ draws

struct Draw {
    cur: Cursor,
    case: u32,
}

impl Draw {
    fn new(seed: u64, case: u32, purpose: u64) -> Draw {
        let stream = 1000 + 8 * u64::from(case) + purpose;
        Draw { cur: Cursor::new(Address { seed, stream }, 0), case }
    }

    fn u(&mut self) -> f64 {
        self.cur.uniform_f64()
    }

    fn lerp(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.u()
    }

    fn below(&mut self, n: u64) -> Result<u64, BenchError> {
        let case = self.case;
        self.cur.below(n).map_err(|error| BenchError::Numeric { case, error })
    }
}

fn num(case: u32) -> impl Fn(NumError) -> BenchError {
    move |error| BenchError::Numeric { case, error }
}

// ------------------------------------------------------------------ meshes

fn coord(h: f64, i: u32, m: u32) -> f64 {
    (h * f64::from(2 * i as i32 - m as i32)) / f64::from(m)
}

fn prismatic(d: &mut Draw) -> (Vec<V3>, Vec<[u32; 3]>) {
    let lens = [d.lerp(0.04, 0.2), d.lerp(0.04, 0.2), d.lerp(0.04, 0.2)];
    let half = [lens[0] * 0.5, lens[1] * 0.5, lens[2] * 0.5];
    let m = PRISM_CELLS;
    let mut index: BTreeMap<[u32; 3], u32> = BTreeMap::new();
    let mut verts: Vec<V3> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let mut vid = |key: [u32; 3], verts: &mut Vec<V3>| -> u32 {
        if let Some(&v) = index.get(&key) {
            return v;
        }
        let v = verts.len() as u32;
        index.insert(key, v);
        verts.push([coord(half[0], key[0], m), coord(half[1], key[1], m), coord(half[2], key[2], m)]);
        v
    };
    for a in 0..3usize {
        let b = (a + 1) % 3;
        let c = (a + 2) % 3;
        for side in 0..2u32 {
            let fixed = if side == 0 { 0 } else { m };
            for j in 0..m {
                for i in 0..m {
                    let key = |ii: u32, jj: u32| {
                        let mut k = [0u32; 3];
                        k[a] = fixed;
                        k[b] = ii;
                        k[c] = jj;
                        k
                    };
                    let (k00, k10, k11, k01) = (key(i, j), key(i + 1, j), key(i + 1, j + 1), key(i, j + 1));
                    let order =
                        if side == 1 { [[k00, k10, k11], [k00, k11, k01]] } else { [[k00, k11, k10], [k00, k01, k11]] };
                    for t in order {
                        let tri = [vid(t[0], &mut verts), vid(t[1], &mut verts), vid(t[2], &mut verts)];
                        tris.push(tri);
                    }
                }
            }
        }
    }
    (verts, tris)
}

fn freeform(d: &mut Draw, nx: u32, ny: u32) -> (Vec<V3>, Vec<[u32; 3]>) {
    let a = d.lerp(0.05, 0.15);
    let b = d.lerp(0.05, 0.15);
    let amp = d.lerp(0.01, 0.04);
    let mut c = [0.0f64; 7];
    for ci in c.iter_mut() {
        *ci = d.lerp(-1.0, 1.0);
    }
    let mut verts = Vec::with_capacity(((nx + 1) * (ny + 1)) as usize);
    for j in 0..=ny {
        let y = f64::from(2 * j as i32 - ny as i32) / f64::from(ny);
        for i in 0..=nx {
            let x = f64::from(2 * i as i32 - nx as i32) / f64::from(nx);
            let mut h = c[0] * x * x;
            h += c[1] * x * y;
            h += c[2] * y * y;
            h += c[3] * x * x * x;
            h += c[4] * x * x * y;
            h += c[5] * x * y * y;
            h += c[6] * y * y * y;
            verts.push([a * x, b * y, amp * h]);
        }
    }
    let w = nx + 1;
    let mut tris = Vec::with_capacity((2 * nx * ny) as usize);
    for j in 0..ny {
        for i in 0..nx {
            let v00 = j * w + i;
            let v10 = v00 + 1;
            let v01 = v00 + w;
            let v11 = v01 + 1;
            tris.push([v00, v10, v11]);
            tris.push([v00, v11, v01]);
        }
    }
    (verts, tris)
}

fn cylinder(d: &mut Draw) -> (Vec<V3>, Vec<[u32; 3]>) {
    let r = d.lerp(0.015, 0.05);
    let length = d.lerp(0.06, 0.2);
    let tmax = d.lerp(2.0, 3.0);
    let (n_arc, n_len) = (ARC_SEGMENTS, LENGTH_SEGMENTS);
    let hl = length * 0.5;
    let mut prof = Vec::with_capacity((n_arc + 1) as usize);
    for k in 0..=n_arc {
        let t = (tmax * f64::from(2 * k as i32 - n_arc as i32)) / f64::from(n_arc);
        let dd = 1.0 + t * t;
        prof.push([(r * (1.0 - t * t)) / dd, (r * (2.0 * t)) / dd]);
    }
    let mut verts = Vec::new();
    for l in 0..=n_len {
        let z = coord(hl, l, n_len);
        for p in &prof {
            verts.push([p[0], p[1], z]);
        }
    }
    let np = n_arc + 1;
    let cb = verts.len() as u32;
    verts.push([0.0, 0.0, -hl]);
    let ct = verts.len() as u32;
    verts.push([0.0, 0.0, hl]);
    let mut tris = Vec::new();
    for l in 0..n_len {
        for k in 0..np {
            let k2 = (k + 1) % np;
            let v00 = l * np + k;
            let v10 = l * np + k2;
            let v11 = (l + 1) * np + k2;
            let v01 = (l + 1) * np + k;
            tris.push([v00, v10, v11]);
            tris.push([v00, v11, v01]);
        }
    }
    for k in 0..np {
        tris.push([cb, (k + 1) % np, k]);
    }
    let top = n_len * np;
    for k in 0..np {
        tris.push([ct, top + k, top + (k + 1) % np]);
    }
    (verts, tris)
}

// ------------------------------------------------------------------ transform

/// The bounding-box diagonal of `verts` (total order; inputs are finite).
fn diagonal(case: u32, verts: &[V3]) -> Result<f64, BenchError> {
    let first = *verts.first().ok_or(BenchError::TooLarge { case, what: "empty_mesh" })?;
    let (mut lo, mut hi) = (first, first);
    for v in verts {
        for ax in 0..3 {
            if v[ax] < lo[ax] {
                lo[ax] = v[ax];
            }
            if v[ax] > hi[ax] {
                hi[ax] = v[ax];
            }
        }
    }
    let e = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    fid_num::f::sqrt((e[0] * e[0] + e[1] * e[1]) + e[2] * e[2]).map_err(num(case))
}

fn transform(d: &mut Draw, diag: f64) -> Result<Pose, BenchError> {
    let case = d.case;
    let span = (2 * QUAT_K + 1) as u64;
    let mut q = None;
    for _ in 0..MAX_TRIES {
        let x = d.below(span)? as i64 - QUAT_K;
        let y = d.below(span)? as i64 - QUAT_K;
        let z = d.below(span)? as i64 - QUAT_K;
        if x * x + y * y + z * z <= QUAT_K * QUAT_K {
            q = Some((x, y, z));
            break;
        }
    }
    let (x, y, z) = q.ok_or(BenchError::DrawExhausted { case, what: "rotation" })?;
    let w = QUAT_W;
    let n = (w * w + x * x + y * y + z * z) as f64;
    let numer = [
        [w * w + x * x - y * y - z * z, 2 * (x * y - w * z), 2 * (x * z + w * y)],
        [2 * (x * y + w * z), w * w - x * x + y * y - z * z, 2 * (y * z - w * x)],
        [2 * (x * z - w * y), 2 * (y * z + w * x), w * w - x * x - y * y + z * z],
    ];
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for k in 0..3 {
            // Every numerator is below 2^35, so the conversion is exact: one rounding.
            r[i][k] = numer[i][k] as f64 / n;
        }
    }
    let scale = 0.01 * diag;
    let mut u = None;
    for _ in 0..MAX_TRIES {
        let c = [2.0 * d.u() - 1.0, 2.0 * d.u() - 1.0, 2.0 * d.u() - 1.0];
        if (c[0] * c[0] + c[1] * c[1]) + c[2] * c[2] <= TRANSLATION_BALL {
            u = Some(c);
            break;
        }
    }
    let u = u.ok_or(BenchError::DrawExhausted { case, what: "translation" })?;
    Ok(Pose { r, t: [u[0] * scale, u[1] * scale, u[2] * scale] })
}

/// `m = R^T (p - t)`, the measured coordinates of reference point `p`.
fn to_measured(pose: &Pose, p: &V3) -> V3 {
    let r = &pose.r;
    let q = [p[0] - pose.t[0], p[1] - pose.t[1], p[2] - pose.t[2]];
    [
        (r[0][0] * q[0] + r[1][0] * q[1]) + r[2][0] * q[2],
        (r[0][1] * q[0] + r[1][1] * q[1]) + r[2][1] * q[2],
        (r[0][2] * q[0] + r[1][2] * q[1]) + r[2][2] * q[2],
    ]
}

// ------------------------------------------------------------------ sampling and noise

struct TriGeom {
    normals: Vec<V3>,
    cum: Vec<f64>,
}

fn tri_geometry(case: u32, verts: &[V3], tris: &[[u32; 3]]) -> Result<TriGeom, BenchError> {
    let mut normals = Vec::with_capacity(tris.len());
    let mut cum = Vec::with_capacity(tris.len());
    let mut acc = 0.0;
    for (ti, t) in tris.iter().enumerate() {
        let (a, b, c) = (verts[t[0] as usize], verts[t[1] as usize], verts[t[2] as usize]);
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let w = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let a2 = fid_num::f::sqrt((w[0] * w[0] + w[1] * w[1]) + w[2] * w[2]).map_err(num(case))?;
        if a2 <= 0.0 {
            return Err(BenchError::ZeroArea { case, triangle: ti });
        }
        normals.push([w[0] / a2, w[1] / a2, w[2] / a2]);
        acc += a2;
        cum.push(acc);
    }
    Ok(TriGeom { normals, cum })
}

/// Area-weighted samples: (point, triangle index).
fn sample(
    d: &mut Draw,
    verts: &[V3],
    tris: &[[u32; 3]],
    cum: &[f64],
    n: usize,
) -> Result<Vec<(V3, usize)>, BenchError> {
    let nt = cum.len();
    let total = *cum.last().ok_or(BenchError::TooLarge { case: d.case, what: "empty_mesh" })?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let target = d.u() * total;
        let (mut lo, mut hi) = (0usize, nt);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if cum[mid] > target {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        if lo == nt {
            lo = nt - 1;
        }
        let r1 = d.u();
        let r2 = d.u();
        let s = fid_num::f::sqrt(r1).map_err(num(d.case))?;
        let (wa, wb, wc) = (1.0 - s, s * (1.0 - r2), s * r2);
        let t = tris[lo];
        let (a, b, c) = (verts[t[0] as usize], verts[t[1] as usize], verts[t[2] as usize]);
        let mut p = [0.0; 3];
        for ax in 0..3 {
            p[ax] = (wa * a[ax] + wb * b[ax]) + wc * c[ax];
        }
        out.push((p, lo));
    }
    Ok(out)
}

/// `n` standard normal deviates (n even) by the polar method.
fn gaussians(d: &mut Draw, n: usize) -> Result<Vec<f64>, BenchError> {
    let mut out = Vec::with_capacity(n);
    for _ in 0..n / 2 {
        let mut pair = None;
        for _ in 0..MAX_TRIES {
            let u = 2.0 * d.u() - 1.0;
            let v = 2.0 * d.u() - 1.0;
            let s = u * u + v * v;
            if s < 1.0 && s != 0.0 {
                pair = Some((u, v, s));
                break;
            }
        }
        let (u, v, s) = pair.ok_or(BenchError::DrawExhausted { case: d.case, what: "gaussian" })?;
        let l = fid_num::f::ln(s).map_err(num(d.case))?;
        let f = fid_num::f::sqrt((-2.0 * l) / s).map_err(num(d.case))?;
        out.push(u * f);
        out.push(v * f);
    }
    Ok(out)
}

fn mesh_of(case: u32, verts: &[V3], tris: &[[u32; 3]]) -> Result<Mesh, BenchError> {
    let t64: Vec<[u64; 3]> = tris.iter().map(|t| [u64::from(t[0]), u64::from(t[1]), u64::from(t[2])]).collect();
    Mesh::from_points(FRAME, verts, &t64).map_err(|error| BenchError::Mesh { case, error })
}

fn check_counts(case: u32, verts: &[V3], tris: &[[u32; 3]]) -> Result<(), BenchError> {
    if u32::try_from(verts.len()).is_err() {
        return Err(BenchError::TooLarge { case, what: "vertices" });
    }
    if u32::try_from(tris.len()).is_err() {
        return Err(BenchError::TooLarge { case, what: "triangles" });
    }
    Ok(())
}

/// One corpus case (`case` in `0..12`).
fn corpus_case(seed: u64, case: u32) -> Result<BenchCase, BenchError> {
    let family = Family::ALL[(case / PER_FAMILY) as usize];
    let j = case % PER_FAMILY;
    let mut shape = Draw::new(seed, case, 0);
    let (verts, tris) = match family {
        Family::Prismatic => prismatic(&mut shape),
        Family::Freeform => freeform(&mut shape, FREEFORM_CELLS, FREEFORM_CELLS),
        Family::Cylinder => cylinder(&mut shape),
    };
    check_counts(case, &verts, &tris)?;
    let diag = diagonal(case, &verts)?;
    let pose = transform(&mut Draw::new(seed, case, 1), diag)?;
    let geom = tri_geometry(case, &verts, &tris)?;
    let samples = sample(&mut Draw::new(seed, case, 2), &verts, &tris, &geom.cum, CLOUD_POINTS)?;
    let zs = gaussians(&mut Draw::new(seed, case, 3), CLOUD_POINTS)?;
    let mut measured = Vec::with_capacity(CLOUD_POINTS);
    let mut noisy = Vec::with_capacity(CLOUD_POINTS);
    for ((p, ti), z) in samples.iter().zip(zs.iter()) {
        measured.push(to_measured(&pose, p));
        let dist = z * NOISE_SIGMA_M;
        let n = geom.normals[*ti];
        let q = [p[0] + dist * n[0], p[1] + dist * n[1], p[2] + dist * n[2]];
        noisy.push(to_measured(&pose, &q));
    }
    let reference = mesh_of(case, &verts, &tris)?;
    Ok(BenchCase {
        id: format!("{}-{}", family.name(), j),
        family,
        j,
        vertices: verts,
        triangles: tris,
        reference,
        measured,
        noisy,
        true_pose: pose,
        diagonal: diag,
    })
}

/// The 12-case corpus from `seed` (REQ-001, REQ-002).
pub fn generate(seed: u64) -> Result<Corpus, BenchError> {
    let mut cases = Vec::with_capacity(CASES as usize);
    for case in 0..CASES {
        cases.push(corpus_case(seed, case)?);
    }
    Ok(Corpus { seed, cases })
}

/// The timing case: a 1,000,000-triangle freeform reference and its 1,000,000 triangle
/// centroids as the measured cloud, displaced by a pose drawn like the corpus poses (REQ-005).
pub fn generate_timing(seed: u64) -> Result<BenchCase, BenchError> {
    let case = TIMING_CASE;
    let (verts, tris) = freeform(&mut Draw::new(seed, case, 0), TIMING_NX, TIMING_NY);
    check_counts(case, &verts, &tris)?;
    let diag = diagonal(case, &verts)?;
    let pose = transform(&mut Draw::new(seed, case, 1), diag)?;
    let mut measured = Vec::with_capacity(tris.len());
    for t in &tris {
        let (a, b, c) = (verts[t[0] as usize], verts[t[1] as usize], verts[t[2] as usize]);
        let centroid = [((a[0] + b[0]) + c[0]) / 3.0, ((a[1] + b[1]) + c[1]) / 3.0, ((a[2] + b[2]) + c[2]) / 3.0];
        measured.push(to_measured(&pose, &centroid));
    }
    let reference = mesh_of(case, &verts, &tris)?;
    Ok(BenchCase {
        id: "timing".to_string(),
        family: Family::Freeform,
        j: 0,
        vertices: verts,
        triangles: tris,
        reference,
        measured,
        noisy: Vec::new(),
        true_pose: pose,
        diagonal: diag,
    })
}
