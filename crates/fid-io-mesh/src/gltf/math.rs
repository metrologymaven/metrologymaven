//! Deterministic `f64` 4x4 column-major affine matrix and normal-transform helpers
//! for glTF 2.0 node hierarchies (Khronos glTF 2.0 §3.7.3, §3.7.4).

use fid_io_reg::{IoError, Position};

/// 4x4 column-major matrix (`m[col * 4 + row]`).
pub(crate) type Mat4 = [f64; 16];

/// Identity 4x4 matrix.
pub(crate) const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Validates a glTF column-major affine 4x4 matrix (finite, bottom row `[0, 0, 0, 1]`
/// within `1e-6`) and canonicalizes the bottom row to exact `[0.0, 0.0, 0.0, 1.0]` so
/// composed transforms remain strictly closed in `Aff(3)` (glTF 2.0 §3.7.3.1).
pub(crate) fn validate_affine_matrix(m: Mat4, at: Position) -> Result<Mat4, IoError> {
    if !m.iter().all(|v| v.is_finite()) {
        return Err(IoError::Malformed { at, reason: "invalid_node_matrix" });
    }
    let [m00, m10, m20, r30, m01, m11, m21, r31, m02, m12, m22, r32, m03, m13, m23, r33] = m;
    if r30.abs() > 1e-6 || r31.abs() > 1e-6 || r32.abs() > 1e-6 || (r33 - 1.0).abs() > 1e-6 {
        return Err(IoError::Malformed { at, reason: "non_affine_node_matrix" });
    }
    Ok([m00, m10, m20, 0.0, m01, m11, m21, 0.0, m02, m12, m22, 0.0, m03, m13, m23, 1.0])
}

/// Composes `M = T * R * S` in `f64` from glTF TRS properties.
///
/// Validates that `rotation = [qx, qy, qz, qw]` is finite, non-zero, and unit-length
/// within `1e-3`, then renormalizes to `f64` unit length.
pub(crate) fn trs_to_mat4(t: [f64; 3], q: [f64; 4], s: [f64; 3], at: Position) -> Result<Mat4, IoError> {
    let [tx, ty, tz] = t;
    let [qx, qy, qz, qw] = q;
    let [sx, sy, sz] = s;
    let norm_sq = qx * qx + qy * qy + qz * qz + qw * qw;
    if !norm_sq.is_finite() || norm_sq <= 1e-24 {
        return Err(IoError::Malformed { at, reason: "invalid_node_rotation" });
    }
    let norm = norm_sq.sqrt();
    if !norm.is_finite() || (norm - 1.0).abs() > 1e-3 {
        return Err(IoError::Malformed { at, reason: "invalid_node_rotation" });
    }
    let x = qx / norm;
    let y = qy / norm;
    let z = qz / norm;
    let w = qw / norm;

    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;

    let r00 = 1.0 - 2.0 * (yy + zz);
    let r10 = 2.0 * (xy + wz);
    let r20 = 2.0 * (xz - wy);

    let r01 = 2.0 * (xy - wz);
    let r11 = 1.0 - 2.0 * (xx + zz);
    let r21 = 2.0 * (yz + wx);

    let r02 = 2.0 * (xz + wy);
    let r12 = 2.0 * (yz - wx);
    let r22 = 1.0 - 2.0 * (xx + yy);

    let out = [
        r00 * sx,
        r10 * sx,
        r20 * sx,
        0.0,
        r01 * sy,
        r11 * sy,
        r21 * sy,
        0.0,
        r02 * sz,
        r12 * sz,
        r22 * sz,
        0.0,
        tx,
        ty,
        tz,
        1.0,
    ];
    if !out.iter().all(|v| v.is_finite()) {
        return Err(IoError::Malformed { at, reason: "invalid_node_transform" });
    }
    Ok(out)
}

/// Multiplies two column-major 4x4 matrices `a * b` in fixed index order (`D0`).
pub(crate) fn mul_mat4(a: &Mat4, b: &Mat4, at: Position) -> Result<Mat4, IoError> {
    let [a00, a10, a20, a30, a01, a11, a21, a31, a02, a12, a22, a32, a03, a13, a23, a33] = *a;
    let [b00, b10, b20, b30, b01, b11, b21, b31, b02, b12, b22, b32, b03, b13, b23, b33] = *b;

    let out = [
        a00 * b00 + a01 * b10 + a02 * b20 + a03 * b30,
        a10 * b00 + a11 * b10 + a12 * b20 + a13 * b30,
        a20 * b00 + a21 * b10 + a22 * b20 + a23 * b30,
        a30 * b00 + a31 * b10 + a32 * b20 + a33 * b30,
        a00 * b01 + a01 * b11 + a02 * b21 + a03 * b31,
        a10 * b01 + a11 * b11 + a12 * b21 + a13 * b31,
        a20 * b01 + a21 * b11 + a22 * b21 + a23 * b31,
        a30 * b01 + a31 * b11 + a32 * b21 + a33 * b31,
        a00 * b02 + a01 * b12 + a02 * b22 + a03 * b32,
        a10 * b02 + a11 * b12 + a12 * b22 + a13 * b32,
        a20 * b02 + a21 * b12 + a22 * b22 + a23 * b32,
        a30 * b02 + a31 * b12 + a32 * b22 + a33 * b32,
        a00 * b03 + a01 * b13 + a02 * b23 + a03 * b33,
        a10 * b03 + a11 * b13 + a12 * b23 + a13 * b33,
        a20 * b03 + a21 * b13 + a22 * b23 + a23 * b33,
        a30 * b03 + a31 * b13 + a32 * b23 + a33 * b33,
    ];
    if !out.iter().all(|v| v.is_finite()) {
        return Err(IoError::Malformed { at, reason: "invalid_node_transform" });
    }
    Ok(out)
}

/// Applies column-major affine matrix `m` to 3D point `p`.
pub(crate) fn transform_point(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    let [m00, m10, m20, _, m01, m11, m21, _, m02, m12, m22, _, m03, m13, m23, _] = *m;
    let [x, y, z] = p;
    [m00 * x + m01 * y + m02 * z + m03, m10 * x + m11 * y + m12 * z + m13, m20 * x + m21 * y + m22 * z + m23]
}

/// Scale-invariant relative pivot threshold (`min_piv <= 1e-14 * max_piv`) below which
/// the two-sided equilibrated upper 3x3 block is treated as singular rather than finite
/// floating-point rounding noise.
const LINEAR_PIVOT_TOL: f64 = 1e-14;

/// Veltkamp-Dekker splitting constant (`2^27 + 1`) for pure IEEE-754 double-double
/// multiplication without FMA (`D0` deterministic across all platforms).
const DEKKER_SPLIT: f64 = 134_217_729.0;

/// Exact binary exponent `e` for a finite positive `f64` `v > 0.0` such that
/// `scale_pow2(v, -e)` lies in `[0.5, 1.0)` with zero rounding error, including
/// IEEE-754 subnormals.
fn bin_exp_pos(v: f64) -> i32 {
    const TWO_54: f64 = f64::from_bits(((1023_i32 + 54) as u64) << 52);
    let biased = ((v.to_bits() >> 52) & 0x7FF) as i32;
    if biased == 0 {
        let normalized = v * TWO_54;
        let norm_biased = ((normalized.to_bits() >> 52) & 0x7FF) as i32;
        norm_biased - 1022 - 54
    } else {
        biased - 1022
    }
}

/// Exact power-of-2 scaling `v * 2^exp` stepped in exact `±512` binary exponent chunks
/// so extreme subnormals (`f64::MIN_POSITIVE * 1e-10`), `1e-300`, `1e300`, and wide
/// anisotropic spans (`[1e-200, 1e200, 1.0]`) never spuriously overflow or underflow.
fn scale_pow2(mut v: f64, mut exp: i32) -> f64 {
    if v == 0.0 || !v.is_finite() || exp == 0 {
        return v;
    }
    const POW2_POS_512: f64 = f64::from_bits(((1023_i32 + 512) as u64) << 52);
    const POW2_NEG_512: f64 = f64::from_bits(((1023_i32 - 512) as u64) << 52);
    while exp > 512 {
        v *= POW2_POS_512;
        if !v.is_finite() {
            return v;
        }
        exp -= 512;
    }
    while exp < -512 {
        v *= POW2_NEG_512;
        if v == 0.0 {
            return v;
        }
        exp += 512;
    }
    let factor = f64::from_bits(((1023_i32 + exp) as u64) << 52);
    v * factor
}

/// Returns `Some(bin_exp_pos(|v|))` for non-zero finite `v`, or `None` for zero.
fn entry_exp(v: f64) -> Option<i32> {
    if v == 0.0 {
        None
    } else {
        Some(bin_exp_pos(v.abs()))
    }
}

/// Returns the maximum of up to three optional `i32` exponents, or `None` if all are `None`.
fn max_opt3(a: Option<i32>, b: Option<i32>, c: Option<i32>) -> Option<i32> {
    let mut best = a;
    if let Some(v) = b {
        best = Some(match best {
            Some(cur) => cur.max(v),
            None => v,
        });
    }
    if let Some(v) = c {
        best = Some(match best {
            Some(cur) => cur.max(v),
            None => v,
        });
    }
    best
}

/// Scales a single matrix or vector entry by an exact power of 2 (mapping `±0.0` to `+0.0`).
fn scale_entry(v: f64, shift: i32) -> f64 {
    if v == 0.0 {
        0.0
    } else {
        scale_pow2(v, shift)
    }
}

#[derive(Clone, Copy)]
struct Int3(i32, i32, i32);

impl Int3 {
    fn get(self, idx: usize) -> i32 {
        match idx {
            0 => self.0,
            1 => self.1,
            _ => self.2,
        }
    }

    fn set(&mut self, idx: usize, v: i32) {
        match idx {
            0 => self.0 = v,
            1 => self.1 = v,
            _ => self.2 = v,
        }
    }
}

#[derive(Clone, Copy)]
struct OptExpRow(Option<i32>, Option<i32>, Option<i32>);

impl OptExpRow {
    fn get(self, c: usize) -> Option<i32> {
        match c {
            0 => self.0,
            1 => self.1,
            _ => self.2,
        }
    }
}

#[derive(Clone, Copy)]
struct OptExp3x3(OptExpRow, OptExpRow, OptExpRow);

impl OptExp3x3 {
    fn get(self, r: usize, c: usize) -> Option<i32> {
        match r {
            0 => self.0.get(c),
            1 => self.1.get(c),
            _ => self.2.get(c),
        }
    }
}

/// Factors the upper 3x3 linear block of column-major matrix `m` as `A = 2^R * B * 2^C`
/// via exact 3x3 maximum-weight transversal (Olschowka-Neumaier / MC64 dual) in exact
/// `i32` binary exponent space, returning the three columns of `B` (which become the
/// three rows of `B^T`).
///
/// Guarantees:
/// - `E[i][j] - r_i - c_j <= 0` for every non-zero entry (`|B_ij| < 1.0` always),
/// - `|B[i][pi(i)]| ∈ [0.5, 1.0)` on the optimal transversal `pi` (so every row and every
///   column has infinity norm in `[0.5, 1.0)`),
/// - Exact transpose symmetry and invariance under arbitrary diagonal scaling `D1 * M * D2`,
/// - Zero mantissa rounding error on transversal entries `B[i][pi(i)]` and all entries
///   within 1022 bits of the dual bound; far-off-transversal entries
///   (`E[i][j] - r_i - c_j < -1021`) underflow benignly in `B` without affecting `det`
///   sign or `LINEAR_PIVOT_TOL = 1e-14`.
///
/// Returns `None` if any entry is non-finite or no non-zero transversal exists
/// (structurally singular).
fn equilibrate_upper3x3(m: &Mat4) -> Option<[[f64; 3]; 3]> {
    const PERMS3: [(usize, usize, usize); 6] = [(0, 1, 2), (0, 2, 1), (1, 0, 2), (1, 2, 0), (2, 0, 1), (2, 1, 0)];

    let [a00, a10, a20, _, a01, a11, a21, _, a02, a12, a22, _, _, _, _, _] = *m;
    if !a00.is_finite()
        || !a10.is_finite()
        || !a20.is_finite()
        || !a01.is_finite()
        || !a11.is_finite()
        || !a21.is_finite()
        || !a02.is_finite()
        || !a12.is_finite()
        || !a22.is_finite()
    {
        return None;
    }

    let exp = OptExp3x3(
        OptExpRow(entry_exp(a00), entry_exp(a01), entry_exp(a02)),
        OptExpRow(entry_exp(a10), entry_exp(a11), entry_exp(a12)),
        OptExpRow(entry_exp(a20), entry_exp(a21), entry_exp(a22)),
    );

    // Step 1: exact maximum-weight transversal over all 6 permutations of {0, 1, 2}.
    let mut best_p: Option<(usize, usize, usize)> = None;
    let mut best_w = i32::MIN;
    for (p0, p1, p2) in PERMS3 {
        if let (Some(w0), Some(w1), Some(w2)) = (exp.get(0, p0), exp.get(1, p1), exp.get(2, p2)) {
            let w = w0 + w1 + w2;
            if best_p.is_none() || w > best_w {
                best_w = w;
                best_p = Some((p0, p1, p2));
            }
        }
    }
    let (p0, p1, p2) = best_p?;
    let (Some(ep0), Some(ep1), Some(ep2)) = (exp.get(0, p0), exp.get(1, p1), exp.get(2, p2)) else {
        return None;
    };

    // Step 2: 2-pass exact Bellman-Ford dual potentials `r_i >= r_k + (E[i][pi(k)] - E[k][pi(k)])`.
    // Because `pi` maximizes transversal weight, no positive cycle exists and 2 passes are exact.
    let mut r = Int3(0, 0, 0);
    for _ in 0..2 {
        for i in 0..3 {
            let mut ri = r.get(i);
            for (k, pk, epk) in [(0, p0, ep0), (1, p1, ep1), (2, p2, ep2)] {
                if let Some(e_ik) = exp.get(i, pk) {
                    let cand = r.get(k) + (e_ik - epk);
                    if cand > ri {
                        ri = cand;
                    }
                }
            }
            r.set(i, ri);
        }
    }
    let mut c = Int3(0, 0, 0);
    c.set(p0, ep0 - r.0);
    c.set(p1, ep1 - r.1);
    c.set(p2, ep2 - r.2);

    // Step 3: single exact combined power-of-2 shift `B[i][j] = A[i][j] * 2^(-r_i - c_j)`.
    let Int3(r0, r1, r2) = r;
    let Int3(c0, c1, c2) = c;
    let b00 = scale_entry(a00, -r0 - c0);
    let b10 = scale_entry(a10, -r1 - c0);
    let b20 = scale_entry(a20, -r2 - c0);
    let b01 = scale_entry(a01, -r0 - c1);
    let b11 = scale_entry(a11, -r1 - c1);
    let b21 = scale_entry(a21, -r2 - c1);
    let b02 = scale_entry(a02, -r0 - c2);
    let b12 = scale_entry(a12, -r1 - c2);
    let b22 = scale_entry(a22, -r2 - c2);

    if !b00.is_finite()
        || !b10.is_finite()
        || !b20.is_finite()
        || !b01.is_finite()
        || !b11.is_finite()
        || !b21.is_finite()
        || !b02.is_finite()
        || !b12.is_finite()
        || !b22.is_finite()
    {
        return None;
    }

    Some([[b00, b10, b20], [b01, b11, b21], [b02, b12, b22]])
}

/// Pure IEEE-754 Dekker double-double (`hi + lo`, ~106 bits of precision, zero FMA).
#[derive(Clone, Copy)]
struct Dd {
    hi: f64,
    lo: f64,
}

impl Dd {
    const ZERO: Self = Self { hi: 0.0, lo: 0.0 };

    const fn from_f64(hi: f64) -> Self {
        Self { hi, lo: 0.0 }
    }

    fn is_finite(self) -> bool {
        self.hi.is_finite() && self.lo.is_finite()
    }
}

/// Knuth error-free sum (`a + b == s.hi + s.lo`).
fn two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let bb = s - a;
    let e = (a - (s - bb)) + (b - bb);
    Dd { hi: s, lo: e }
}

/// Dekker fast error-free sum requiring `|a| >= |b|` (or `a == 0.0`).
fn quick_two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let e = b - (s - a);
    Dd { hi: s, lo: e }
}

/// Veltkamp-Dekker split of `a` into two non-overlapping 26-bit significands (zero FMA).
fn dekker_split(a: f64) -> (f64, f64) {
    let c = DEKKER_SPLIT * a;
    let a_hi = c - (c - a);
    let a_lo = a - a_hi;
    (a_hi, a_lo)
}

/// Veltkamp-Dekker error-free product (`a * b == p.hi + p.lo`, zero FMA).
fn two_prod(a: f64, b: f64) -> Dd {
    let p = a * b;
    let (a_hi, a_lo) = dekker_split(a);
    let (b_hi, b_lo) = dekker_split(b);
    let err = ((a_hi * b_hi - p) + a_hi * b_lo + a_lo * b_hi) + a_lo * b_lo;
    Dd { hi: p, lo: err }
}

/// Full IEEE-accurate double-double addition (symmetric, handles exact cancellation).
fn dd_add(a: Dd, b: Dd) -> Dd {
    let s = two_sum(a.hi, b.hi);
    let t = two_sum(a.lo, b.lo);
    let c = s.lo + t.hi;
    let v = two_sum(s.hi, c);
    let w = t.lo + v.lo;
    two_sum(v.hi, w)
}

fn dd_sub(a: Dd, b: Dd) -> Dd {
    dd_add(a, Dd { hi: -b.hi, lo: -b.lo })
}

fn dd_mul(a: Dd, b: Dd) -> Dd {
    let p = two_prod(a.hi, b.hi);
    let lo = p.lo + (a.hi * b.lo + a.lo * b.hi);
    quick_two_sum(p.hi, lo)
}

/// Accurate 3-term Dekker double-double division (`a / b`).
fn dd_div(a: Dd, b: Dd) -> Dd {
    let q1 = a.hi / b.hi;
    let r1 = dd_sub(a, dd_mul(b, Dd::from_f64(q1)));
    let q2 = r1.hi / b.hi;
    let r2 = dd_sub(r1, dd_mul(b, Dd::from_f64(q2)));
    let q3 = r2.hi / b.hi;
    let s = two_sum(q1, q2);
    dd_add(s, Dd::from_f64(q3))
}

#[derive(Clone, Copy)]
struct Vec3Dd {
    c0: Dd,
    c1: Dd,
    c2: Dd,
}

impl Vec3Dd {
    const fn from_f64s(v: [f64; 3]) -> Self {
        let [v0, v1, v2] = v;
        Self { c0: Dd::from_f64(v0), c1: Dd::from_f64(v1), c2: Dd::from_f64(v2) }
    }

    fn get(self, idx: usize) -> Dd {
        match idx {
            0 => self.c0,
            1 => self.c1,
            _ => self.c2,
        }
    }

    fn set(&mut self, idx: usize, v: Dd) {
        match idx {
            0 => self.c0 = v,
            1 => self.c1 = v,
            _ => self.c2 = v,
        }
    }

    fn swap(&mut self, i: usize, j: usize) {
        if i != j {
            let a = self.get(i);
            let b = self.get(j);
            self.set(i, b);
            self.set(j, a);
        }
    }
}

#[derive(Clone, Copy)]
struct Mat3Dd {
    r0: Vec3Dd,
    r1: Vec3Dd,
    r2: Vec3Dd,
}

impl Mat3Dd {
    fn row(self, r: usize) -> Vec3Dd {
        match r {
            0 => self.r0,
            1 => self.r1,
            _ => self.r2,
        }
    }

    fn set_row(&mut self, r: usize, v: Vec3Dd) {
        match r {
            0 => self.r0 = v,
            1 => self.r1 = v,
            _ => self.r2 = v,
        }
    }

    fn get(self, r: usize, c: usize) -> Dd {
        self.row(r).get(c)
    }

    fn set(&mut self, r: usize, c: usize, v: Dd) {
        match r {
            0 => self.r0.set(c, v),
            1 => self.r1.set(c, v),
            _ => self.r2.set(c, v),
        }
    }

    fn swap_rows(&mut self, i: usize, j: usize) {
        if i != j {
            let a = self.row(i);
            let b = self.row(j);
            self.set_row(i, b);
            self.set_row(j, a);
        }
    }

    fn swap_cols(&mut self, i: usize, j: usize) {
        if i != j {
            self.r0.swap(i, j);
            self.r1.swap(i, j);
            self.r2.swap(i, j);
        }
    }
}

/// Complete-pivoting LU elimination on `M = B^T` in pure-`f64` Dekker double-double.
///
/// Row `j` of `M` is column `j` of the two-sided equilibrated factor `B` in
/// `A = 2^R * B * 2^C`, so `det(M) == det(B)` has identical sign to `det(A)` (all row and
/// column power-of-2 factors are strictly positive).
///
/// Returns `None` if `B^T` is singular (`pivot <= LINEAR_PIVOT_TOL * max_piv`) or if any
/// intermediate value is non-finite.
fn eliminate_bt_dd(b_cols: [[f64; 3]; 3]) -> Option<i8> {
    let [b0, b1, b2] = b_cols;
    let mut mat = Mat3Dd { r0: Vec3Dd::from_f64s(b0), r1: Vec3Dd::from_f64s(b1), r2: Vec3Dd::from_f64s(b2) };
    let mut det_sign: i8 = 1;
    let mut max_piv = 0.0_f64;

    for k in 0..3 {
        let mut best_val = -1.0_f64;
        let mut piv_r = k;
        let mut piv_c = k;
        for r in k..3 {
            for c in k..3 {
                let v = mat.get(r, c).hi.abs();
                if !v.is_finite() {
                    return None;
                }
                if v > best_val {
                    best_val = v;
                    piv_r = r;
                    piv_c = c;
                }
            }
        }
        if k == 0 {
            max_piv = best_val;
        }
        if !best_val.is_finite() || max_piv == 0.0 || best_val <= LINEAR_PIVOT_TOL * max_piv {
            return None;
        }
        if piv_r != k {
            mat.swap_rows(k, piv_r);
            det_sign = -det_sign;
        }
        if piv_c != k {
            mat.swap_cols(k, piv_c);
            det_sign = -det_sign;
        }
        let piv = mat.get(k, k);
        if !piv.is_finite() {
            return None;
        }
        if piv.hi < 0.0 {
            det_sign = -det_sign;
        }
        for r in (k + 1)..3 {
            let factor = dd_div(mat.get(r, k), piv);
            if !factor.is_finite() {
                return None;
            }
            mat.set(r, k, Dd::ZERO);
            for c in (k + 1)..3 {
                let updated = dd_sub(mat.get(r, c), dd_mul(factor, mat.get(k, c)));
                if !updated.is_finite() {
                    return None;
                }
                mat.set(r, c, updated);
            }
        }
    }

    Some(det_sign)
}

/// Returns the determinant sign of the upper 3x3 linear part of column-major matrix `m`:
/// `-1` for strictly negative determinant, `+1` for strictly positive determinant, and `0`
/// if any entry is non-finite or the two-sided equilibrated upper 3x3 block is singular
/// (complete-pivoting relative pivot ratio `<= 1e-14`).
///
/// Exact two-sided power-of-2 equilibration (`A = 2^R * B * 2^C`) preserves exact sign
/// across extreme uniform, subnormal, `S * R`, `R * S`, `S1 * R * S2`, triangular, and
/// rotated anisotropic transforms while classifying rank-deficient projections as `0`
/// rather than FP rounding noise.
pub(crate) fn upper3x3_det_sign(m: &Mat4) -> i8 {
    let Some(b_cols) = equilibrate_upper3x3(m) else {
        return 0;
    };
    eliminate_bt_dd(b_cols).unwrap_or(0)
}

/// Exact 4-limb normalized representation of a signed triple product `± a * b * c`
/// (`(q0 + q1 + q2 + q3) * 2^exp`) with `|q0| ∈ [0.5, 1.0)` and zero rounding error.
#[derive(Clone, Copy)]
struct CofTerm {
    exp: i32,
    q0: f64,
    q1: f64,
    q2: f64,
    q3: f64,
}

/// Forms the exact 4-limb triple product `(if negate { -1 } else { +1 }) * a * b * c`
/// in pure IEEE-754 Veltkamp-Dekker arithmetic (zero FMA, zero division, zero overflow/underflow,
/// handles all finite `f64` values including subnormals down to `±5e-324`).
fn make_cof_term(negate: bool, a: f64, b: f64, c: f64) -> Option<CofTerm> {
    if a == 0.0 || b == 0.0 || c == 0.0 {
        return None;
    }
    let ea = bin_exp_pos(a.abs());
    let eb = bin_exp_pos(b.abs());
    let ec = bin_exp_pos(c.abs());
    let am = scale_pow2(a, -ea);
    let bm = scale_pow2(b, -eb);
    let cm = scale_pow2(c, -ec);

    let p = two_prod(am, bm);
    let q_hi = two_prod(p.hi, cm);
    let q_lo = two_prod(p.lo, cm);
    let (mut q0, mut q1, mut q2, mut q3) = (q_hi.hi, q_hi.lo, q_lo.hi, q_lo.lo);
    if negate {
        q0 = -q0;
        q1 = -q1;
        q2 = -q2;
        q3 = -q3;
    }

    let shift = bin_exp_pos(q0.abs());
    let exp = ea + eb + ec + shift;
    Some(CofTerm {
        exp,
        q0: scale_pow2(q0, -shift),
        q1: scale_pow2(q1, -shift),
        q2: scale_pow2(q2, -shift),
        q3: scale_pow2(q3, -shift),
    })
}

fn opt_term_exp(t: &Option<CofTerm>) -> i32 {
    match t {
        Some(term) => term.exp,
        None => i32::MIN,
    }
}

fn sort_opt_desc(a: &mut Option<CofTerm>, b: &mut Option<CofTerm>) {
    if opt_term_exp(b) > opt_term_exp(a) {
        core::mem::swap(a, b);
    }
}

/// Fixed-capacity stack-only non-overlapping Shewchuk floating-point expansion with
/// shared `i32` binary exponent (`value == (sum_{i < len} limbs[i]) * 2^base_exp`).
///
/// Maximum possible `grow` count per cofactor row is `6 terms * 4 limbs = 24 < 32`,
/// guaranteeing zero overflow without heap allocation.
struct Exp32 {
    limbs: [f64; 32],
    len: usize,
    base_exp: i32,
}

impl Exp32 {
    const fn empty() -> Self {
        Self { limbs: [0.0; 32], len: 0, base_exp: 0 }
    }

    fn get(&self, idx: usize) -> f64 {
        self.limbs.get(idx).copied().unwrap_or(0.0)
    }

    fn top(&self) -> f64 {
        if self.len == 0 {
            0.0
        } else {
            self.get(self.len - 1)
        }
    }

    fn scale_all(&mut self, shift: i32) {
        if shift == 0 {
            return;
        }
        for i in 0..self.len {
            if let Some(slot) = self.limbs.get_mut(i) {
                *slot = scale_pow2(*slot, shift);
            }
        }
    }

    fn recenter(&mut self) {
        if self.len == 0 {
            return;
        }
        let top = self.top();
        if top == 0.0 {
            return;
        }
        let shift = bin_exp_pos(top.abs());
        if shift != 0 {
            self.base_exp += shift;
            self.scale_all(-shift);
        }
    }

    /// Shewchuk `grow_expansion` using Knuth `two_sum` (exact, non-overlapping, drops `0.0`s).
    fn grow(&mut self, b: f64) {
        if b == 0.0 {
            return;
        }
        let mut q = b;
        let mut out = [0.0_f64; 32];
        let mut out_len = 0_usize;
        for i in 0..self.len {
            let s = two_sum(q, self.get(i));
            q = s.hi;
            if s.lo != 0.0 {
                if let Some(slot) = out.get_mut(out_len) {
                    *slot = s.lo;
                    out_len += 1;
                }
            }
        }
        if q != 0.0 {
            if let Some(slot) = out.get_mut(out_len) {
                *slot = q;
                out_len += 1;
            }
        }
        self.limbs = out;
        self.len = out_len;
    }

    /// Two-pass Shewchuk `compress` (top-down then bottom-up using unconditional Knuth
    /// `two_sum`), collapsing overlapping/cancelling limbs and dropping exact `0.0`s.
    fn compress(&mut self) {
        if self.len <= 1 {
            if self.len == 1 && self.get(0) == 0.0 {
                self.len = 0;
            }
            return;
        }
        let m = self.len;
        let mut tmp = [0.0_f64; 32];
        let mut bottom = m - 1;
        let mut q = self.get(bottom);
        let mut i = bottom;
        while i > 0 {
            i -= 1;
            let s = two_sum(q, self.get(i));
            if s.lo != 0.0 {
                if let Some(slot) = tmp.get_mut(bottom) {
                    *slot = s.hi;
                }
                bottom -= 1;
                q = s.lo;
            } else {
                q = s.hi;
            }
        }
        if let Some(slot) = tmp.get_mut(bottom) {
            *slot = q;
        }

        let mut out = [0.0_f64; 32];
        let mut top = 0_usize;
        let mut q2 = tmp.get(bottom).copied().unwrap_or(0.0);
        for j in (bottom + 1)..m {
            let hj = tmp.get(j).copied().unwrap_or(0.0);
            let s = two_sum(hj, q2);
            if s.lo != 0.0 {
                if let Some(slot) = out.get_mut(top) {
                    *slot = s.lo;
                    top += 1;
                }
            }
            q2 = s.hi;
        }
        if q2 != 0.0 {
            if let Some(slot) = out.get_mut(top) {
                *slot = q2;
                top += 1;
            }
        }
        self.limbs = out;
        self.len = top;
    }
}

/// Evaluates `det_sign * (cof(A) * n)_i` as an exact normalized `(mantissa, exp)` pair
/// with `|mantissa| ∈ [0.5, 1.0)` (within 0.5 ULP of the exact rational), or `None` if
/// the exact rational row sum is zero.
///
/// Uses a fixed 12-comparator descending sorting network and re-centered stack-only
/// Shewchuk expansion arithmetic (zero division, zero FMA, zero heap allocation).
fn eval_cofactor_row(n: [f64; 3], row_p: [f64; 3], row_q: [f64; 3], det_sign: i8) -> Option<(f64, i32)> {
    const TAIL_CUTOFF_BITS: i32 = -350;

    let [n0, n1, n2] = n;
    let [p0, p1, p2] = row_p;
    let [q0, q1, q2] = row_q;

    let mut t0 = make_cof_term(false, n0, p1, q2);
    let mut t1 = make_cof_term(true, n0, p2, q1);
    let mut t2 = make_cof_term(false, n1, p2, q0);
    let mut t3 = make_cof_term(true, n1, p0, q2);
    let mut t4 = make_cof_term(false, n2, p0, q1);
    let mut t5 = make_cof_term(true, n2, p1, q0);

    // Optimal 12-comparator Knuth sorting network (descending `exp`, `None` last).
    sort_opt_desc(&mut t1, &mut t2);
    sort_opt_desc(&mut t4, &mut t5);
    sort_opt_desc(&mut t0, &mut t2);
    sort_opt_desc(&mut t3, &mut t5);
    sort_opt_desc(&mut t0, &mut t1);
    sort_opt_desc(&mut t3, &mut t4);
    sort_opt_desc(&mut t2, &mut t5);
    sort_opt_desc(&mut t0, &mut t3);
    sort_opt_desc(&mut t1, &mut t4);
    sort_opt_desc(&mut t2, &mut t4);
    sort_opt_desc(&mut t1, &mut t3);
    sort_opt_desc(&mut t2, &mut t3);

    let mut acc = Exp32::empty();
    for term_opt in [t0, t1, t2, t3, t4, t5] {
        let Some(term) = term_opt else {
            break;
        };
        if acc.len == 0 {
            acc.base_exp = term.exp;
            for limb in [term.q3, term.q2, term.q1, term.q0] {
                acc.grow(limb);
            }
            acc.compress();
        } else {
            acc.recenter();
            let delta = term.exp - acc.base_exp;
            if delta < TAIL_CUTOFF_BITS {
                // All remaining terms are <= 2^-350 below the compressed leading limb;
                // at most 5 terms remain (< 5 * 2^-349), so they cannot cancel `acc`
                // or affect the leading IEEE-754 f64 significand.
                break;
            }
            if delta > 0 {
                // Earlier larger terms partially cancelled down below `term.exp`; shift `acc`
                // down to `term.exp` (at most 159 bits since every earlier limb is a multiple
                // of `2^(term.exp - 159)`) so every limb stays strictly normal (`>= 2^-515`).
                acc.scale_all(-delta);
                acc.base_exp = term.exp;
                for limb in [term.q3, term.q2, term.q1, term.q0] {
                    acc.grow(limb);
                }
            } else {
                for limb in [term.q3, term.q2, term.q1, term.q0] {
                    acc.grow(scale_pow2(limb, delta));
                }
            }
            acc.compress();
        }
    }

    if acc.len == 0 {
        return None;
    }
    acc.compress();
    if acc.len == 0 {
        return None;
    }
    acc.recenter();

    let mut val = 0.0_f64;
    for i in 0..acc.len {
        val += acc.get(i);
    }
    if !val.is_finite() || val == 0.0 {
        return None;
    }
    let shift = bin_exp_pos(val.abs());
    let norm_val = scale_pow2(val, -shift);
    let final_exp = acc.base_exp + shift;
    let signed_val = if det_sign < 0 { -norm_val } else { norm_val };
    Some((signed_val, final_exp))
}

/// Transforms a vertex normal by `(A^-1)^T` via exact `upper3x3_det_sign` singularity
/// validation followed by exact division-free stack-only re-centered Shewchuk floating-point
/// expansion cofactors `det_sign * cof(A) * n`, a single shared power-of-2 alignment, and
/// `f64` unit normalization (`| ||n|| - 1 | < 1e-15 << 1e-9`).
///
/// Preserves exact `<= 1e-14` accuracy (typically `<= 2.22e-16`) across arbitrary finite
/// non-singular glTF transforms — including extreme scale spreads, subnormals, `S * R`,
/// `R * S`, `S1 * R * S2`, triangular staircases, subspace cancellation, and reflections —
/// while remaining 100% consistent with `upper3x3_det_sign` on rank-deficient transforms
/// (relative equilibrated pivot `<= 1e-14`).
pub(crate) fn transform_normal(m: &Mat4, n: [f64; 3], at: Position) -> Result<[f64; 3], IoError> {
    let [nx, ny, nz] = n;
    if !nx.is_finite() || !ny.is_finite() || !nz.is_finite() {
        return Err(IoError::Malformed { at, reason: "invalid_normal" });
    }
    let in_len_sq = nx * nx + ny * ny + nz * nz;
    if !in_len_sq.is_finite() || in_len_sq <= 1e-24 {
        return Err(IoError::Malformed { at, reason: "invalid_normal" });
    }

    let det_sign = upper3x3_det_sign(m);
    if det_sign == 0 {
        return Err(IoError::Malformed { at, reason: "degenerate_normal_transform" });
    }

    let [a00, a10, a20, _, a01, a11, a21, _, a02, a12, a22, _, _, _, _, _] = *m;
    let row0 = [a00, a01, a02];
    let row1 = [a10, a11, a12];
    let row2 = [a20, a21, a22];

    let c0 = eval_cofactor_row(n, row1, row2, det_sign);
    let c1 = eval_cofactor_row(n, row2, row0, det_sign);
    let c2 = eval_cofactor_row(n, row0, row1, det_sign);

    let Some(g_max) = max_opt3(c0.map(|(_, e)| e), c1.map(|(_, e)| e), c2.map(|(_, e)| e)) else {
        return Err(IoError::Malformed { at, reason: "degenerate_normal_transform" });
    };

    let scale_comp = |comp: Option<(f64, i32)>| -> f64 {
        match comp {
            Some((v, e)) => {
                let s = scale_pow2(v, e - g_max);
                if s == 0.0 {
                    0.0
                } else {
                    s
                }
            }
            None => 0.0,
        }
    };
    let rx = scale_comp(c0);
    let ry = scale_comp(c1);
    let rz = scale_comp(c2);

    let len = (rx * rx + ry * ry + rz * rz).sqrt();
    if !len.is_finite() || len == 0.0 {
        return Err(IoError::Malformed { at, reason: "degenerate_normal_transform" });
    }
    let norm_axis = |v: f64| -> f64 {
        let q = v / len;
        if q == 0.0 {
            0.0
        } else {
            q
        }
    };
    let out = [norm_axis(rx), norm_axis(ry), norm_axis(rz)];
    if !out.iter().all(|v| v.is_finite()) {
        return Err(IoError::Malformed { at, reason: "degenerate_normal_transform" });
    }
    Ok(out)
}
