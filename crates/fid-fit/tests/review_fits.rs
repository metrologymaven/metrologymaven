//! Inputs of an independent review (2026-12-22) on which a fit gave a wrong or an overstated answer, and
//! families of the same kind against brute force.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{Constraint, Fit, FitParams, FittedFeature, Method, PointsView};
use fid_fit::mcc_cyl::{self, fit_mcc_cylinder, MccCylinderFit};
use fid_fit::mz_circ::Circle2Mz;
use fid_fit::tan_line::{fit_tan_line, TanLineParams};
use fid_fit::tan_rock::TanVariant;
use std::f64::consts::TAU;

fn random(mut s: u64) -> impl FnMut() -> f64 {
    move || {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (s >> 11) as f64 / 2f64.powi(53)
    }
}

fn flat(method: Method) -> FitParams {
    let mut p = FitParams::new(method);
    p.constraints.push(Constraint::ProjectionPlane { p: [0.0; 3], n: [0.0, 0.0, 1.0] });
    p
}

fn line(q: &[f64], variant: TanVariant, out: [f64; 2]) -> fid_fit::tan_line::TanLineResult {
    let tp = TanLineParams { variant: Some(variant), outward: [out[0], out[1], 0.0], side_tol: 1e-12, rock_tol: 1e-9 };
    fit_tan_line(&PointsView::new(q, None).unwrap(), &flat(Method::Tangential), &tp)
        .unwrap_or_else(|e| panic!("{variant:?}: {e}"))
}

/// The smallest largest depth over the lines through two points, over every pair.
fn least_depth(q: &[f64], out: [f64; 2]) -> f64 {
    let p: Vec<[f64; 2]> = q.chunks(3).map(|x| [x[0], x[1]]).collect();
    let mut best = f64::INFINITY;
    for a in &p {
        for b in &p {
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len <= 1e-12 {
                continue;
            }
            for s in [1.0, -1.0] {
                let n = [s * (b[1] - a[1]) / len, s * (a[0] - b[0]) / len];
                if n[0] * out[0] + n[1] * out[1] <= 0.0 {
                    continue;
                }
                let h = p.iter().map(|x| n[0] * x[0] + n[1] * x[1]);
                let (hi, lo) = h.fold((f64::NEG_INFINITY, f64::INFINITY), |(a, b), x| (a.max(x), b.min(x)));
                best = best.min(hi - lo);
            }
        }
    }
    best
}

/// Clusters of points at the ends of an edge: ties of the corner opposite to a side.
#[test]
fn a_line_lies_along_a_probed_edge_and_not_across_it() {
    let q = [
        -0.015768834,
        -0.012302197,
        0.0,
        -0.01576514,
        -0.012306925,
        0.0,
        -0.015763293,
        -0.012309289,
        0.0,
        0.015752211,
        0.012323474,
        0.0,
        0.015758984,
        0.012314806,
        0.0,
        0.01575098,
        0.01232505,
        0.0,
    ];
    let out = [-0.6156614753256583, 0.7880107536067219];
    let r = line(&q, TanVariant::ExternalMinimax, out);
    let want = least_depth(&q, out);
    assert!((r.objective - want).abs() < 1e-15 && want < 2e-5, "{:e} against {want:e}", r.objective);
    let mut u = random(11);
    for k in 0..3000 {
        let t = TAU * u();
        let (d, n) = ([t.cos(), t.sin()], [-t.sin(), t.cos()]);
        let (noise, step) = (10f64.powf(-9.0 + 5.0 * u()), if k % 2 == 0 { 0.0 } else { 1e-6 });
        let mut q = Vec::new();
        for i in 0..4 + k % 9 {
            let x = if i % 2 == 0 { -0.02 } else { 0.02 };
            let (x, y) = (x + step * (4.0 * u()).floor(), noise * (u() - 0.5));
            q.extend([x * d[0] + y * n[0], x * d[1] + y * n[1], 0.0]);
        }
        let r = line(&q, TanVariant::ExternalMinimax, n);
        let want = least_depth(&q, n);
        assert!((r.objective - want).abs() < 1e-12, "{k}: {:e} against {want:e}", r.objective);
    }
}

/// Two points, and points that are exactly straight, have a line of every variant.
#[test]
fn exactly_straight_points() {
    for n in [2usize, 3, 7] {
        for slope in [0.0, 0.5] {
            let q: Vec<f64> = (0..n).flat_map(|i| [0.25 * i as f64, 0.25 * slope * i as f64, 0.0]).collect();
            for v in TanVariant::ALL {
                let r = line(&q, *v, [0.0, 1.0]);
                assert!(r.objective <= 1e-30 && r.max_violation <= 1e-16, "{n} {v:?}: {:e}", r.objective);
                assert_eq!(r.contacts, [0, n as u32 - 1], "{n} {v:?}");
            }
        }
    }
}

/// The narrowest ring of all, by trying every vertex: two points on each circle, or three and one.
fn narrowest_ring(q: &[f64], centre: [f64; 2], reach: f64) -> f64 {
    let p: Vec<[f64; 2]> = q.chunks(3).map(|x| [100.0 * x[0], 100.0 * x[1]]).collect();
    let mut best = f64::INFINITY;
    let n = p.len();
    for ids in (0u32..1 << n).filter(|m| m.count_ones() == 4) {
        let set: Vec<usize> = (0..n).filter(|i| ids >> i & 1 == 1).collect();
        for sides in 1u32..8 {
            // |x|^2 - 2 x.c is one number on either circle.
            let mut a = [[0.0; 5]; 4];
            for (k, &i) in set.iter().enumerate() {
                a[k][..2].copy_from_slice(&[2.0 * p[i][0], 2.0 * p[i][1]]);
                a[k][if sides >> k & 1 == 1 { 2 } else { 3 }] = 1.0;
                a[k][4] = p[i][0] * p[i][0] + p[i][1] * p[i][1];
            }
            let mut flat = false;
            for c in 0..4 {
                let r = (c..4).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())).unwrap();
                a.swap(c, r);
                if a[c][c].abs() < 1e-12 {
                    flat = true;
                    break;
                }
                for r in (0..4).filter(|r| *r != c) {
                    let k = a[r][c] / a[c][c];
                    for j in c..5 {
                        a[r][j] -= k * a[c][j];
                    }
                }
            }
            if flat {
                continue;
            }
            let c = [a[0][4] / a[0][0], a[1][4] / a[1][1]];
            if (c[0] / 100.0 - centre[0]).hypot(c[1] / 100.0 - centre[1]) > reach {
                continue;
            }
            let r = p.iter().map(|x| (x[0] - c[0]).hypot(x[1] - c[1]));
            let (hi, lo) = r.fold((0.0, f64::INFINITY), |(a, b), x| (f64::max(a, x), f64::min(b, x)));
            best = f64::min(best, (hi - lo) / 100.0);
        }
    }
    best
}

/// Agreeing starts are no proof: short arcs with much form.
#[test]
fn a_clean_minimum_zone_circle_is_the_global_one() {
    let reviewed = vec![
        0.05770002921631653,
        0.014608381498300169,
        0.0,
        0.05868301166946332,
        0.02607991022532109,
        0.0,
        0.0591751244468032,
        0.025308209809876997,
        0.0,
        0.05808226026488008,
        0.015200305321091703,
        0.0,
        0.059528954368582514,
        0.015356829893114807,
        0.0,
        0.058728062750507536,
        0.013984942176237799,
        0.0,
    ];
    let mut sets = vec![reviewed];
    let mut u = random(7);
    for k in 0..1500 {
        let (n, arc) = (5 + k % 5, [1.0, 1.5, 3.0, TAU][k % 4]);
        let form = [0.2, 0.05, 1e-3][k % 3];
        let mut q = Vec::new();
        for _ in 0..n {
            let (a, r) = (arc * u(), 0.01 * (1.0 + form * (u() - 0.5)));
            q.extend([r * a.cos() + 0.05, r * a.sin(), 0.0]);
        }
        sets.push(q);
    }
    let (mut clean, mut flagged) = (0, 0);
    for (k, q) in sets.iter().enumerate() {
        let Ok((r, flag)) =
            Circle2Mz.fit_flagged(&PointsView::new(q, None).unwrap(), &flat(Method::MinimumZone), Some(1))
        else {
            assert!(k > 0);
            continue;
        };
        if flag {
            flagged += 1;
            continue;
        }
        clean += 1;
        let FittedFeature::Circle2 { c, r: radius } = r.feature else { panic!() };
        let (origin, e1, e2) = fid_fit::ls_lin::projection_frame(&flat(Method::MinimumZone)).unwrap();
        let at = [0, 1].map(|j| origin[j] + c[0] * e1[j] + c[1] * e2[j]);
        let width = r.stats.max - r.stats.min;
        let best = narrowest_ring(q, at, 2.0 * radius);
        assert!(width <= best + 1e-12, "{k}: {width:e} against {best:e}");
    }
    println!("{clean} clean, {flagged} flagged");
    assert!(clean > 1000 && flagged < 15, "{clean} {flagged}");
}

/// The gap of the contract is the one that was proven, not the rounding of a local vertex.
#[test]
fn a_circumscribed_cylinder_states_the_gap_that_was_proven() {
    let q = [
        0.003617078454153884,
        0.10785630081971091,
        0.043079092539331364,
        0.015451202935718571,
        0.10844680960085001,
        0.053791700619858,
        0.019637967714360396,
        0.11825224110803388,
        0.04136041144227014,
        0.0044344052634262155,
        0.11039750888733126,
        0.03959242038646288,
        0.016087299911758175,
        0.1183397226227703,
        0.037698884141172444,
        0.014450213931762084,
        0.1079447784401625,
        0.053649744261259874,
        -0.005247339356404562,
        0.12241166382596835,
        0.053687689885591895,
        -0.0009340447369365155,
        0.12080596945331683,
        0.06067017414755352,
        0.0038616027017709213,
        0.1225194025743387,
        0.06251956397668323,
        0.004522804398214746,
        0.13278916290959733,
        0.045814594393629414,
        0.000621891981064074,
        0.13100201780567702,
        0.044975210173635656,
        0.000020940074026670752,
        0.12129212493494826,
        0.06079344100131194,
    ];
    let pts = PointsView::new(&q, None).unwrap();
    let params = FitParams::new(Method::MinimumCircumscribed);
    let full = fit_mcc_cylinder(&pts, &params, Some(5)).unwrap();
    // So few points also lie on a cylinder across this one; the direction says which is meant.
    let mut known = params.clone();
    known.constraints.push(Constraint::NearAxisDirection([-0.465, 0.76, 0.454]));
    let got = MccCylinderFit.fit(&pts, &known, Some(5)).unwrap();
    assert_eq!(got.certificate.unwrap().gap, full.gap);
    assert!(full.gap >= mcc_cyl::CROSS_TOL * 0.01, "{:e}", full.gap);
}
