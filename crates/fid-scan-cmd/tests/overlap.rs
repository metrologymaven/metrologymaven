//! Two scans that cover only partly the same: how far the pose of `cloud.register_pair@1` is from the truth, and
//! whether the result says so.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_frame::{Rigid, Transform};
use fid_scan_cmd::Project;
use synth::*;

type V3 = [f64; 3];
/// Points with their normals.
type Scan = (Vec<V3>, Vec<V3>);

/// The length of a scan, its width, and the distance between points, in metres.
const LONG: f64 = 0.06;
const WIDE: f64 = 0.03;
const STEP: f64 = 0.0003;

/// The parts that are scanned, all in the direction z and as far along x as wanted.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    /// A flat face with square bosses that have upright walls.
    Flat,
    Curved,
    /// A plate 1 mm thick: its top and its two long edges, and the bottom.
    Thin,
}
const PARTS: [Part; 3] = [Part::Flat, Part::Curved, Part::Thin];

/// What a scanner sees of a part from `x0` over the length of a scan, with its own points.
fn scan(part: Part, x0: f64, rng: &mut Rng) -> Scan {
    let mut out = (Vec::new(), Vec::new());
    // A face over `u` and `v`, each from 0 to a length, and the function that puts it into space.
    let mut face = |long: [f64; 2], put: &dyn Fn(f64, f64) -> Option<(V3, V3)>| {
        let n = long.map(|l| (l / STEP).round() as usize);
        for (i, j) in (0..n[0]).flat_map(|i| (0..n[1]).map(move |j| (i as f64, j as f64))) {
            let at = |k: f64, l: f64, r: f64| (k + 0.5 + 0.8 * (r - 0.5)) * STEP.min(l);
            if let Some((p, n)) = put(at(i, long[0], rng.uniform()), at(j, long[1], rng.uniform())) {
                if (x0..x0 + LONG).contains(&p[0]) {
                    out.0.push(p);
                    out.1.push(n);
                }
            }
        }
    };
    match part {
        Part::Curved => face([LONG, WIDE], &|u, y| {
            let (a, x) = (0.004, x0 + u);
            let (u, v) = (x / 0.009, y / 0.007);
            let slope = [a / 0.009 * u.cos() * v.cos(), -a / 0.007 * u.sin() * v.sin()];
            let len = (slope[0] * slope[0] + slope[1] * slope[1] + 1.).sqrt();
            Some(([x, y, a * u.sin() * v.cos()], [-slope[0] / len, -slope[1] / len, 1. / len]))
        }),
        Part::Flat => {
            // Bosses of 5 mm, 3 mm high, each 13 mm along x and 11 mm along y.
            let boss = |x: f64, y: f64| x.rem_euclid(0.013) < 0.005 && (y - 0.004).rem_euclid(0.011) < 0.005;
            face([LONG, WIDE], &|u, y| Some(([x0 + u, y, if boss(x0 + u, y) { 0.003 } else { 0. }], [0., 0., 1.])));
            let first = (x0 / 0.013).floor() as i32 - 1;
            for (i, j) in (first..first + 8).flat_map(|i| (0..3).map(move |j| (i, j))) {
                let (x, y) = (0.013 * f64::from(i), 0.004 + 0.011 * f64::from(j));
                if y + 0.005 > WIDE {
                    continue;
                }
                for (side, n) in [(0., -1.), (0.005, 1.)] {
                    face([0.005, 0.003], &|u, z| Some(([x + side, y + u, z], [n, 0., 0.])));
                    face([0.005, 0.003], &|u, z| Some(([x + u, y + side, z], [0., n, 0.])));
                }
            }
        }
        Part::Thin => {
            // The sides wave a little, so that something holds it along x.
            let side = |x: f64| 0.0015 * (x / 0.005).sin();
            for (z, n) in [(0., 1.), (-0.001, -1.)] {
                face([LONG, WIDE + 0.004], &|u, v| {
                    let (x, y) = (x0 + u, v - 0.002);
                    (y > side(x) && y < WIDE + side(x)).then_some(([x, y, z], [0., 0., n]))
                });
            }
            for (y, n) in [(0., -1.), (WIDE, 1.)] {
                face([LONG, 0.001], &|u, v| {
                    let x = x0 + u;
                    let slope = 0.3 * (x / 0.005).cos();
                    let len = (1. + slope * slope).sqrt();
                    Some(([x, y + side(x), -v], [-n * slope / len, n / len, 0.]))
                });
            }
        }
    }
    out
}

/// A turn by `angle` about the unit axis through `centre`, then a shift.
fn motion([x, y, z]: V3, angle: f64, centre: V3, shift: V3) -> Rigid {
    let (s, c) = angle.sin_cos();
    let k = 1. - c;
    let r = [
        [c + k * x * x, k * x * y - s * z, k * x * z + s * y],
        [k * x * y + s * z, c + k * y * y, k * y * z - s * x],
        [k * x * z - s * y, k * y * z + s * x, c + k * z * z],
    ];
    let t = std::array::from_fn(|i| centre[i] + shift[i] - (0..3).map(|j| r[i][j] * centre[j]).sum::<f64>());
    Rigid::new(r, t).unwrap()
}

/// What a registration gave: the largest distance of a point from its true place, the stated figure and the warnings.
#[derive(Debug)]
struct Seen {
    off: f64,
    stated: f64,
    warnings: Vec<String>,
    report: fid_canon::CValue,
}

fn register(part: Part, overlap: f64, noise: f64, away: bool, seed: u64) -> Seen {
    let mut rng = Rng(seed);
    let mut p = Project::default();
    let mut truth = Vec::new();
    let start = 0.004 * rng.uniform();
    let off = if away {
        let d: V3 = std::array::from_fn(|_| rng.normal());
        let a: V3 = std::array::from_fn(|_| rng.normal());
        let unit = |v: V3| v.map(|x| x / v.iter().map(|x| x * x).sum::<f64>().sqrt());
        let centre = [start + LONG * (1. - overlap) + LONG / 2., WIDE / 2., 0.];
        motion(unit(a), 1f64.to_radians(), centre, unit(d).map(|x| x * 0.001))
    } else {
        Rigid::IDENTITY
    };
    for (k, x0) in [(1, start), (2, start + LONG * (1. - overlap))] {
        let (points, normals) = scan(part, x0, &mut rng);
        let noisy: Vec<V3> = points
            .iter()
            .zip(&normals)
            .map(|(q, n)| {
                let e = noise * rng.normal();
                std::array::from_fn(|i| q[i] + e * n[i])
            })
            .collect();
        let m = Transform::Rigid(if k == 2 { off } else { Rigid::IDENTITY });
        let moved: Vec<V3> = noisy.iter().map(|q| m.apply_point(q).unwrap()).collect();
        let turned: Vec<V3> = normals.iter().map(|n| m.apply_dir(n).unwrap()).collect();
        p.elements.insert(id(k), oriented(&moved, &turned));
        truth = noisy;
    }
    let line = format!("cloud register-pair --moving {} --fixed {} --accept-not-converged", id(2), id(1));
    let (made, report) = cli(&mut p, &line).unwrap();
    let c = p.cloud(made[0]).unwrap();
    let far = |i: usize| {
        let q = c.data.point(i as u64).unwrap();
        (0..3).map(|k| (q[k] - truth[i][k]).powi(2)).sum::<f64>().sqrt()
    };
    let stated = match field(&report, "pose_uncertainty_at_least") {
        fid_canon::CValue::Num(x) => *x,
        _ => f64::INFINITY,
    };
    Seen {
        off: (0..truth.len()).map(far).fold(0., f64::max),
        stated,
        warnings: list(field(&report, "warnings")).iter().map(|w| string(w).to_owned()).collect(),
        report,
    }
}

/// The points outside the fixed scan do not pull: the pose is as good as the noise allows, from the truth and from
/// 1 mm and a degree beside it. The stated figure is a lower bound, and the truth is within four times of it.
#[test]
fn points_beyond_the_border_do_not_pull() {
    for (part, overlap, most) in [(Part::Flat, 0.4, 1e-5), (Part::Curved, 0.4, 1e-5), (Part::Thin, 0.6, 2e-5)] {
        for away in [false, true] {
            let seen = register(part, overlap, 5e-6, away, 100);
            let (off, stated) = (seen.off, seen.stated);
            assert!(off < most && off < 4. * stated, "{part:?} {away}: {off} of {stated}");
            assert!(!seen.warnings.iter().any(|w| w == "weak_pose"), "{:?}", seen.warnings);
            // The report says how many points took part and how many had only the border nearby.
            let said = format!("{:?}", seen.report);
            assert!(said.contains("rejected"), "{said}");
        }
    }
}

/// Every part, overlap, noise and start. `OVERLAP_SEEDS` seeds, 3 if it is not given; `OVERLAP_PART` for one part.
#[test]
#[ignore = "minutes: a table of all cases"]
fn the_table_of_all_cases() {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let (seeds, only) = (var("OVERLAP_SEEDS").parse().unwrap_or(3), var("OVERLAP_PART"));
    let mut cases = Vec::new();
    for part in PARTS.into_iter().filter(|p| format!("{p:?}").contains(&only)) {
        for overlap in [0.2, 0.4, 0.6, 0.8] {
            for noise in [5e-6, 2e-5, 5e-5] {
                cases.extend([false, true].map(|away| (part, overlap, noise, away)));
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let lines = std::sync::Mutex::new(std::collections::BTreeMap::new());
    let work = || {
        while let Some((k, &(part, overlap, noise, away))) = {
            let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            cases.get(k).map(|c| (k, c))
        } {
            let mut seen: Vec<Seen> = (0..seeds).map(|s| register(part, overlap, noise, away, 100 + s)).collect();
            seen.sort_by(|a, b| a.off.total_cmp(&b.off));
            let (middle, worst) = (seen[seen.len() / 2].off, seen.last().unwrap());
            let line = format!(
                "{part:?} {overlap} {:.0} {away} | {:.2} {:.2} | {:.2} | {:?}",
                noise * 1e6,
                middle * 1e6,
                worst.off * 1e6,
                worst.stated * 1e6,
                worst.warnings,
            );
            lines.lock().unwrap().insert(k, line);
        }
    };
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(work);
        }
    });
    println!("part overlap noise away | off um: median worst | stated um | warnings");
    for line in lines.into_inner().unwrap().values() {
        println!("{line}");
    }
}
