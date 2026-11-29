//! Feature geometry for the null-space families: 3-vectors in [`Hp`], the perpendicular frame,
//! the local parameterisation about the constructed solution, and the orthogonal-distance
//! residuals with their exact Jacobians.
//!
//! Residual components per point:
//! - `ls.line`: the 3 global components of the perpendicular vector `w` from the line to the
//!   point (`|w|` is the orthogonal distance);
//! - `ls.circle`: the in-plane radial deviation `e = |w| - r` and the height `h` over the plane
//!   (`e^2 + h^2` is the squared 3D distance to the circle);
//! - every surface: the signed orthogonal distance (the cone's is measured in the meridian
//!   plane).
//!
//! Every residual is a smooth function of the local parameters near the constructed solution,
//! and its Jacobian is the exact derivative, so `J^T r` is the exact gradient of half the sum of
//! squared distances.

use crate::hp::{Hp, HpError};

use super::Family;

/// A 3-vector of [`Hp`].
pub(crate) type V3 = [Hp; 3];

/// Residuals and Jacobian rows (the shape `hp_refine` evaluates).
pub(crate) type Eval = (Vec<Hp>, Vec<Vec<Hp>>);

pub(crate) const ZERO3: V3 = [Hp::ZERO, Hp::ZERO, Hp::ZERO];

pub(crate) fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn scale(a: V3, s: Hp) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// `acc + s * a`.
pub(crate) fn axpy(acc: V3, s: Hp, a: V3) -> V3 {
    add(acc, scale(a, s))
}

pub(crate) fn dot(a: V3, b: V3) -> Hp {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(crate) fn norm(a: V3) -> Result<Hp, HpError> {
    dot(a, a).sqrt()
}

/// `a / |a|`; refuses a zero vector.
pub(crate) fn unit(a: V3) -> Result<V3, HpError> {
    let n = norm(a)?;
    if n.is_zero() {
        return Err(HpError::Domain("zero vector has no direction"));
    }
    Ok([(a[0] / n)?, (a[1] / n)?, (a[2] / n)?])
}

/// Divides every component by `s`.
fn div3(a: V3, s: Hp) -> Result<V3, HpError> {
    Ok([(a[0] / s)?, (a[1] / s)?, (a[2] / s)?])
}

/// Unit vectors `e1, e2` with `(e1, e2, d)` right-handed and orthonormal, for a unit `d`.
///
/// `e1` is the coordinate axis with the smallest `|d_k|` (the lowest index on a tie) made
/// perpendicular to `d`; `e2 = d x e1`.
pub(crate) fn perp_frame(d: V3) -> Result<(V3, V3), HpError> {
    let mut k = 0usize;
    let mut best = d[0].abs();
    for (i, v) in d.iter().enumerate().skip(1) {
        if v.abs() < best {
            best = v.abs();
            k = i;
        }
    }
    let mut axis = ZERO3;
    let mut dk = Hp::OVERFLOW;
    if let (Some(slot), Some(&v)) = (axis.get_mut(k), d.get(k)) {
        *slot = Hp::ONE;
        dk = v;
    }
    let e1 = unit(sub(axis, scale(d, dk)))?;
    let e2 = cross(d, e1);
    Ok((e1, e2))
}

/// The chosen (constructed) solution and its fixed frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Solution {
    pub(crate) family: Family,
    /// Point on the line or axis, plane point, or centre.
    pub(crate) c: V3,
    /// Unit direction or normal (unused for the sphere).
    pub(crate) d: V3,
    pub(crate) e1: V3,
    pub(crate) e2: V3,
    /// Radius (circle, sphere, cylinder; the cone's radius at `c`).
    pub(crate) r: Hp,
    /// Cone half-angle in radians.
    pub(crate) alpha: Hp,
}

/// The feature at local parameters `q` and the derivatives of its parts with respect to `q`.
#[derive(Debug, Clone)]
pub(crate) struct Feature {
    pub(crate) c: V3,
    pub(crate) d: V3,
    pub(crate) r: Hp,
    pub(crate) alpha: Hp,
    dc: Vec<V3>,
    dd: Vec<V3>,
    dr: Vec<Hp>,
    dal: Vec<Hp>,
}

/// Number of local parameters (the feature's degrees of freedom).
pub(crate) fn n_params(family: Family) -> usize {
    match family {
        Family::Line => 4,
        Family::Plane => 3,
        Family::Circle => 6,
        Family::Sphere => 4,
        Family::Cylinder => 5,
        Family::Cone => 6,
    }
}

/// Residual components per point.
pub(crate) fn n_comps(family: Family) -> usize {
    match family {
        Family::Line => 3,
        Family::Circle => 2,
        _ => 1,
    }
}

fn q_at(q: &[Hp], i: usize) -> Result<Hp, HpError> {
    q.get(i).copied().ok_or(HpError::Domain("parameter vector too short"))
}

fn set3(v: &mut [V3], i: usize, x: V3) {
    if let Some(s) = v.get_mut(i) {
        *s = x;
    }
}

fn set1(v: &mut [Hp], i: usize, x: Hp) {
    if let Some(s) = v.get_mut(i) {
        *s = x;
    }
}

/// The feature at local parameters `q` about `sol`.
///
/// Layout of `q` (offsets from the constructed solution):
/// - line `[a, b, s, t]`: point `c + a e1 + b e2`, direction `unit(d + s e1 + t e2)`;
/// - plane `[h, s, t]`: point `c + h d`, normal `unit(d + s e1 + t e2)`;
/// - circle `[a1, a2, a3, s, t, dr]`: centre `c + a1 e1 + a2 e2 + a3 d`, normal as the plane's,
///   radius `r + dr`;
/// - sphere `[ax, ay, az, dr]`: centre `c + (ax, ay, az)`, radius `r + dr`;
/// - cylinder `[a, b, s, t, dr]` and cone `[a, b, s, t, dr, da]`: axis as the line's, radius
///   `r + dr` (the cone's at the axis point), cone half-angle `alpha + da`.
pub(crate) fn feature_at(sol: &Solution, q: &[Hp]) -> Result<Feature, HpError> {
    let k = n_params(sol.family);
    if q.len() != k {
        return Err(HpError::Domain("parameter vector has the wrong length"));
    }
    let mut f = Feature {
        c: sol.c,
        d: sol.d,
        r: sol.r,
        alpha: sol.alpha,
        dc: vec![ZERO3; k],
        dd: vec![ZERO3; k],
        dr: vec![Hp::ZERO; k],
        dal: vec![Hp::ZERO; k],
    };
    let x = [Hp::ONE, Hp::ZERO, Hp::ZERO];
    let y = [Hp::ZERO, Hp::ONE, Hp::ZERO];
    let z = [Hp::ZERO, Hp::ZERO, Hp::ONE];
    let (shifts, tilt, radius, angle) = match sol.family {
        Family::Line => (vec![sol.e1, sol.e2], Some(2), None, None),
        Family::Plane => (vec![sol.d], Some(1), None, None),
        Family::Circle => (vec![sol.e1, sol.e2, sol.d], Some(3), Some(5), None),
        Family::Sphere => (vec![x, y, z], None, Some(3), None),
        Family::Cylinder => (vec![sol.e1, sol.e2], Some(2), Some(4), None),
        Family::Cone => (vec![sol.e1, sol.e2], Some(2), Some(4), Some(5)),
    };
    for (i, dir) in shifts.into_iter().enumerate() {
        f.c = axpy(f.c, q_at(q, i)?, dir);
        set3(&mut f.dc, i, dir);
    }
    if let Some(t) = tilt {
        let w = axpy(axpy(sol.d, q_at(q, t)?, sol.e1), q_at(q, t + 1)?, sol.e2);
        let nw = norm(w)?;
        if nw.is_zero() {
            return Err(HpError::Domain("tilted direction vanished"));
        }
        f.d = div3(w, nw)?;
        let d1 = div3(sub(sol.e1, scale(f.d, dot(f.d, sol.e1))), nw)?;
        let d2 = div3(sub(sol.e2, scale(f.d, dot(f.d, sol.e2))), nw)?;
        set3(&mut f.dd, t, d1);
        set3(&mut f.dd, t + 1, d2);
    }
    if let Some(i) = radius {
        f.r = sol.r + q_at(q, i)?;
        set1(&mut f.dr, i, Hp::ONE);
    }
    if let Some(i) = angle {
        f.alpha = sol.alpha + q_at(q, i)?;
        set1(&mut f.dal, i, Hp::ONE);
    }
    Ok(f)
}

/// Perpendicular part of `x - c` to the axis `(c, d)` and its derivatives:
/// `(u, du, w, dw)` with `u = (x - c).d` and `w = (x - c) - u d`.
fn axis_terms(f: &Feature, x: V3) -> (Hp, Vec<Hp>, V3, Vec<V3>) {
    let v = sub(x, f.c);
    let u = dot(v, f.d);
    let w = sub(v, scale(f.d, u));
    let mut du = Vec::with_capacity(f.dc.len());
    let mut dw = Vec::with_capacity(f.dc.len());
    for (dc, dd) in f.dc.iter().zip(f.dd.iter()) {
        let dv = scale(*dc, -Hp::ONE);
        let dui = dot(dv, f.d) + dot(v, *dd);
        let dwi = sub(sub(dv, scale(f.d, dui)), scale(*dd, u));
        du.push(dui);
        dw.push(dwi);
    }
    (u, du, w, dw)
}

/// `(|w|, d|w|)` for the perpendicular vector `w`; refuses a point on the axis.
fn radial(w: V3, dw: &[V3]) -> Result<(Hp, Vec<Hp>), HpError> {
    let rho = norm(w)?;
    if rho.is_zero() {
        return Err(HpError::Domain("point lies on the axis"));
    }
    let mut out = Vec::with_capacity(dw.len());
    for dwi in dw {
        out.push((dot(w, *dwi) / rho)?);
    }
    Ok((rho, out))
}

/// Residual components of one point and their Jacobian rows. `sc` is `(sin alpha, cos alpha)`
/// of the feature (used by the cone only).
fn point_terms(family: Family, f: &Feature, x: V3, sc: (Hp, Hp)) -> Result<Eval, HpError> {
    match family {
        Family::Line => {
            let (_, _, w, dw) = axis_terms(f, x);
            let rows = (0..3).map(|i| dw.iter().map(|g| g.get(i).copied().unwrap_or(Hp::OVERFLOW)).collect());
            Ok((w.to_vec(), rows.collect()))
        }
        Family::Plane => {
            let v = sub(x, f.c);
            let row = f.dc.iter().zip(f.dd.iter()).map(|(dc, dd)| dot(*dd, v) - dot(*dc, f.d)).collect();
            Ok((vec![dot(v, f.d)], vec![row]))
        }
        Family::Circle => {
            let v = sub(x, f.c);
            let h = dot(v, f.d);
            let w = sub(v, scale(f.d, h));
            let mut dh = Vec::with_capacity(f.dc.len());
            let mut dw = Vec::with_capacity(f.dc.len());
            for (dc, dd) in f.dc.iter().zip(f.dd.iter()) {
                let dhi = dot(*dd, v) - dot(*dc, f.d);
                dw.push(sub(sub(scale(*dc, -Hp::ONE), scale(f.d, dhi)), scale(*dd, h)));
                dh.push(dhi);
            }
            let (rho, drho) = radial(w, &dw)?;
            let de = drho.iter().zip(f.dr.iter()).map(|(a, b)| *a - *b).collect();
            Ok((vec![rho - f.r, h], vec![de, dh]))
        }
        Family::Sphere => {
            let v = sub(x, f.c);
            let rho = norm(v)?;
            if rho.is_zero() {
                return Err(HpError::Domain("point lies at the centre"));
            }
            let mut row = Vec::with_capacity(f.dc.len());
            for (dc, dr) in f.dc.iter().zip(f.dr.iter()) {
                row.push((-dot(v, *dc) / rho)? - *dr);
            }
            Ok((vec![rho - f.r], vec![row]))
        }
        Family::Cylinder => {
            let (_, _, w, dw) = axis_terms(f, x);
            let (rho, drho) = radial(w, &dw)?;
            let row = drho.iter().zip(f.dr.iter()).map(|(a, b)| *a - *b).collect();
            Ok((vec![rho - f.r], vec![row]))
        }
        Family::Cone => {
            let (sa, ca) = sc;
            let (u, du, w, dw) = axis_terms(f, x);
            let (rho, drho) = radial(w, &dw)?;
            let dev = rho - f.r;
            let dalpha_coef = -(dev * sa) - u * ca;
            let mut row = Vec::with_capacity(drho.len());
            for (((drh, dr), dui), dal) in drho.iter().zip(f.dr.iter()).zip(du.iter()).zip(f.dal.iter()) {
                row.push((*drh - *dr) * ca - *dui * sa + dalpha_coef * *dal);
            }
            Ok((vec![dev * ca - u * sa], vec![row]))
        }
    }
}

/// Residuals and Jacobian of all `points` at local parameters `q` (rows in point order, the
/// components of each point together).
pub(crate) fn eval_all(sol: &Solution, points: &[V3], q: &[Hp]) -> Result<Eval, HpError> {
    let f = feature_at(sol, q)?;
    let sc = if sol.family == Family::Cone { f.alpha.try_sin_cos()? } else { (Hp::ZERO, Hp::ONE) };
    let m = points.len() * n_comps(sol.family);
    let mut res = Vec::with_capacity(m);
    let mut jac = Vec::with_capacity(m);
    for &x in points {
        let (r, j) = point_terms(sol.family, &f, x, sc)?;
        res.extend(r);
        jac.extend(j);
    }
    Ok((res, jac))
}

/// Sum of squared residual components (the sum of squared orthogonal distances).
pub(crate) fn sum_sq(res: &[Hp]) -> Hp {
    let mut s = Hp::ZERO;
    for &r in res {
        s = s + r * r;
    }
    s
}
