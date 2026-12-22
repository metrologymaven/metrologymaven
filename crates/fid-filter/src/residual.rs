//! The signed residuals of any points from a fitted feature, with the signs that the fits of `fid-fit`
//! give theirs (`KRN.OUT.RUN` REQ-002: each round judges every input point, also those that the round
//! before had left out). Tests compare them with the residuals of the fits themselves.

use fid_fit::contract::{FittedFeature, PointsView, V2, V3};
use fid_fit::ls_ell::{foot_point, FOOT_TOL_M};
use fid_num::{f, red, NumError};

fn sub(a: &[f64], b: &V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Distance from the axis through `p` along the unit `d`, and height along it.
fn about(x: V3, d: &V3) -> Result<(f64, f64), NumError> {
    let h = red::dot(&x, d)?;
    let c = [x[1] * d[2] - x[2] * d[1], x[2] * d[0] - x[0] * d[2], x[0] * d[1] - x[1] * d[0]];
    Ok((red::norm2(&c)?, h))
}

/// The residual of every point; `None` for a feature whose residuals it does not say (a slot and a
/// rectangle lack their corners, a curve its foot points). The frame is that of the projection plane of the
/// fit (`fid_fit::ls_lin::projection_frame`).
pub(crate) fn residuals(
    feature: &FittedFeature,
    pts: &PointsView<'_>,
    (p0, e1, e2): (V3, V3, V3),
) -> Result<Option<Vec<f64>>, NumError> {
    use FittedFeature as F;
    let flat = |x: &[f64]| -> Result<V2, NumError> {
        let q = sub(x, &p0);
        Ok([red::dot(&q, &e1)?, red::dot(&q, &e2)?])
    };
    let one = |x: &[f64]| -> Result<Option<f64>, NumError> {
        Ok(Some(match feature {
            F::Point { c } => red::norm2(&sub(x, c))?,
            F::Line2 { p, d } => {
                let q = flat(x)?;
                d[0] * (q[1] - p[1]) - d[1] * (q[0] - p[0])
            }
            F::Line3 { p, d } => about(sub(x, p), d)?.0,
            F::Plane { p, n } => red::dot(&sub(x, p), n)?,
            F::Circle2 { c, r } => {
                let q = flat(x)?;
                f::hypot(q[0] - c[0], q[1] - c[1])? - r
            }
            F::Circle3 { c, n, r } => {
                let (rho, h) = about(sub(x, c), n)?;
                let d = f::hypot(rho - r, h)?;
                if rho < *r {
                    -d
                } else {
                    d
                }
            }
            F::Sphere { c, r } => red::norm2(&sub(x, c))? - r,
            F::Cylinder { p, d, r } => about(sub(x, p), d)?.0 - r,
            F::Cone { apex, d, half_angle } => {
                let (rho, h) = about(sub(x, apex), d)?;
                rho * f::cos(*half_angle)? - h * f::sin(*half_angle)?
            }
            F::Ellipse { c, n, d, a, b } => {
                let q = sub(x, c);
                let across = [n[1] * d[2] - n[2] * d[1], n[2] * d[0] - n[0] * d[2], n[0] * d[1] - n[1] * d[0]];
                foot_point(*a, *b, red::dot(&q, d)?, red::dot(&q, &across)?, FOOT_TOL_M)?.distance
            }
            _ => return Ok(None),
        }))
    };
    let mut out = Vec::with_capacity(pts.len());
    for x in pts.xyz().chunks_exact(3) {
        let Some(r) = one(x)? else { return Ok(None) };
        out.push(r);
    }
    Ok(Some(out))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_fit::contract::{Constraint, Fit, FitParams, Method};
    use fid_fit::ls_lin::projection_frame;
    use fid_fit::{ls_cone, ls_cyl, ls_ell, ls_lin, ls_rnd};

    /// A band of points on a rough cone, circle or ellipse: every fit has residuals of both signs, or
    /// distances, on it.
    fn points(radius: impl Fn(f64) -> (f64, f64), rows: u32) -> Vec<f64> {
        let mut out = Vec::new();
        for k in 0..rows {
            for i in 0..24 {
                let (a, h) = (0.2618 * f64::from(i), 0.01 * f64::from(k));
                let e = 1e-5 * f64::from((i * 7 + k * 5) % 11) - 5e-5;
                let (x, y) = radius(h);
                out.extend([0.3 + (x + e) * a.cos() + 0.1 * h, -0.2 + (y + e) * a.sin(), 0.1 + h]);
            }
        }
        out
    }

    #[test]
    fn residuals_are_those_of_the_fits() {
        let tube = points(|_| (0.02, 0.02), 4);
        let horn = points(|h| (0.02 + 0.5 * h, 0.02 + 0.5 * h), 4);
        let cap = |h: f64| (4e-4 - (h - 0.01) * (h - 0.01)).sqrt();
        let ball = points(|h| (cap(h), cap(h)), 3);
        let ring = points(|_| (0.02, 0.02), 1);
        let oval = points(|_| (0.03, 0.02), 1);
        let mut rough = ring.clone();
        for (i, z) in rough.iter_mut().skip(2).step_by(3).enumerate() {
            *z += 1e-5 * f64::from(i as u32 % 5);
        }
        let mut strip: Vec<f64> = Vec::new();
        for i in 0..20 {
            strip.extend([0.1 + 0.01 * f64::from(i), 0.2 - 0.003 * f64::from(i) + 1e-5 * f64::from(i * i % 7), 0.0]);
        }
        let table: Vec<f64> = tube.chunks(3).flat_map(|p| [p[0], 1e-3 * p[2] * p[0], p[1]]).collect();
        let plain = FitParams::new(Method::LeastSquares);
        let round = ls_rnd::default_params();
        let mut flat = plain.clone();
        flat.constraints.push(Constraint::ProjectionPlane { p: [0.1, 0.0, 0.2], n: [0.0, 0.1, -1.0] });
        let mut flat_round = round.clone();
        flat_round.constraints.clone_from(&flat.constraints);
        let cases: [(&dyn Fit, &[f64], &FitParams); 10] = [
            (&ls_lin::PointLs, &tube, &plain),
            (&ls_lin::Line2Ls, &strip, &flat),
            (&ls_lin::Line3Ls, &strip, &plain),
            (&ls_lin::PlaneLs, &table, &plain),
            (&ls_rnd::Circle2Ls, &ring, &flat_round),
            (&ls_rnd::Circle3Ls, &rough, &round),
            (&ls_rnd::SphereLs, &ball, &round),
            (&ls_cyl::CylinderLs, &tube, &plain),
            (&ls_cone::ConeLs, &horn, &plain),
            (&ls_ell::EllipseLs, &oval, &flat),
        ];
        for (fit, xyz, params) in cases {
            let pts = PointsView::new(xyz, None).unwrap();
            let r = fit.fit(&pts, params, None).unwrap_or_else(|e| panic!("{}: {e}", fit.algorithm_id()));
            let got = residuals(&r.feature, &pts, projection_frame(params).unwrap()).unwrap().unwrap();
            assert_eq!(got.len(), r.residuals.len());
            for (a, b) in got.iter().zip(&r.residuals) {
                assert!((a - b).abs() < 2e-15, "{}: {a:e} {b:e}", fit.algorithm_id());
            }
            assert!(r.stats.max > 1e-6, "{}", fit.algorithm_id());
        }
    }

    #[test]
    fn a_feature_with_corners_has_no_rule() {
        let c = [0.0; 3];
        let f = FittedFeature::Rectangle { c, n: [0.0, 0.0, 1.0], d: [1.0, 0.0, 0.0], length: 2.0, width: 1.0 };
        let pts = PointsView::new(&[0.0; 3], None).unwrap();
        assert_eq!(residuals(&f, &pts, (c, c, c)).unwrap(), None);
    }
}
