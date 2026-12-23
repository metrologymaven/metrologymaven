//! `KRN.LSQ.AXIS.CYL`: whatever the points are of, an answer without a word is the cylinder that they were made from.
//! The generator knows nothing of the kinds of points that the rule was made for: arc, length, number, order, form and
//! stray points are drawn at random.
#![allow(clippy::unwrap_used, clippy::panic, clippy::result_large_err)]

use core::f64::consts::TAU;
use fid_fit::contract::{Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, V3};
use fid_fit::ls_cyl::{radius_hold, CylinderLs};

struct Rng(u64);

impl Rng {
    /// 0 to 1.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Evenly over the logarithm.
    fn between(&mut self, a: f64, b: f64) -> f64 {
        a * (b / a).powf(self.next())
    }
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: V3) -> V3 {
    a.map(|x| x / dot(a, a).sqrt())
}

const KINDS: [&str; 6] = ["scatter", "rings", "sweep", "helix", "slanted cut", "clusters"];
const ARCS: [f64; 6] = [15.0, 45.0, 90.0, 180.0, 359.9, 360.1];

/// Points of a cylinder; metres and radians.
struct Set {
    points: Vec<V3>,
    d: V3,
    r: f64,
    arc: f64,
    length: f64,
    form: f64,
    stray: f64,
    kind: usize,
    /// The standard deviations of radius and direction that form and stray point give in this arrangement.
    spread: Option<[f64; 2]>,
    /// The points in the frame of the axis.
    local: Vec<V3>,
}

fn made(u: &mut Rng) -> Set {
    let r = u.between(5e-4, 0.15);
    let arc = if u.next() < 0.4 { TAU } else { u.between(5.0, 360.0).to_radians() };
    let length = 2.0 * r * u.between(0.05, 200.0);
    let n = if u.next() < 0.7 { u.between(6.0, 60.0) } else { u.between(60.0, 2000.0) } as usize;
    let form = if u.next() < 0.5 { 2e-6 } else { 20e-6 } * u.next();
    let (lobes, phase, smooth) = ((2.0 + 4.0 * u.next()).floor(), TAU * u.next(), u.next());
    let kind = (6.0 * u.next()) as usize;
    let first = TAU * u.next();
    let rings = 2 + (4.0 * u.next()) as usize;
    let (turns, slope, turn) = (5.0 * u.next(), u.next(), u.next());
    let clusters: Vec<[f64; 2]> = (0..5 + (8.0 * u.next()) as usize).map(|_| [u.next(), u.next()]).collect();
    let (mut local, mut squares) = (Vec::new(), 0.0);
    for i in 0..n {
        let f = i as f64 / (n - 1) as f64;
        // Parts of the arc and of the length.
        let [a, z] = match kind {
            0 => [u.next(), u.next()],
            1 => {
                let per = n.div_ceil(rings);
                let across = (per as f64 - if arc < 6.0 { 1.0 } else { 0.0 }).max(1.0);
                let ring = (i / per) as f64;
                [((i % per) as f64 + turn * ring) / across, ring / ((n - 1) / per).max(1) as f64]
            }
            2 => [f, slope * f],
            3 => [(f * turns) % 1.0, f],
            4 => [f, 0.5 + 0.5 * slope * (TAU * f).cos()],
            _ => clusters[i % clusters.len()].map(|x| x + 0.01 * (u.next() - 0.5)),
        };
        let t = first + arc * a;
        let e = form * (0.5 * smooth * (lobes * t + phase).cos() + (1.0 - smooth) * (u.next() - 0.5));
        squares += e * e;
        local.push([(r + e) * t.cos(), (r + e) * t.sin(), length * z]);
    }
    let mut stray = 0.0;
    if u.next() < 0.25 {
        stray = 2e-5 + 4.8e-4 * u.next();
        let by = if u.next() < 0.5 { -stray } else { stray };
        let at = (n as f64 * u.next()) as usize;
        local[at][0] *= 1.0 + by / r;
        local[at][1] *= 1.0 + by / r;
        squares += stray * stray;
    }
    // A smooth form is no new accident at each point.
    let spread = spread(&local, r).map(|s| s.map(|x| x * (squares / n.min(25) as f64).sqrt()));
    let d = loop {
        let v = [(); 3].map(|()| u.next() - 0.5);
        if (0.01..0.25).contains(&dot(v, v)) {
            break unit(v);
        }
    };
    let e1 = unit(cross(d, if d[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let e2 = cross(d, e1);
    let at = [(); 3].map(|()| 0.2 * u.next());
    let points = local.iter().map(|q| [0, 1, 2].map(|k| at[k] + q[0] * e1[k] + q[1] * e2[k] + q[2] * d[k])).collect();
    Set { points, d, r, arc, length, form, stray, kind, spread, local }
}

/// The standard deviations of radius and direction for a distance error of 1 at each point, from the covariance at the
/// cylinder that the points were made from.
fn spread(local: &[V3], r: f64) -> Option<[f64; 2]> {
    let middle = local.iter().map(|q| q[2]).sum::<f64>() / local.len() as f64;
    let mut a = [[0.0; 10]; 5];
    for q in local {
        let (rho, z) = (q[0].hypot(q[1]), (q[2] - middle) / r);
        let (x, y) = (q[0] / rho, q[1] / rho);
        let j = [1.0, x, y, z * x, z * y];
        for i in 0..5 {
            for k in 0..5 {
                a[i][k] += j[i] * j[k];
            }
        }
    }
    let by: [f64; 5] = [0, 1, 2, 3, 4].map(|i| a[i][i].sqrt());
    for i in 0..5 {
        for k in 0..5 {
            a[i][k] /= by[i] * by[k];
        }
        a[i][5 + i] = 1.0;
    }
    for i in 0..5 {
        let most = (i..5).max_by(|x, y| a[*x][i].abs().total_cmp(&a[*y][i].abs()))?;
        a.swap(i, most);
        if a[i][i].abs() < 1e-12 {
            return None;
        }
        let row = a[i].map(|x| x / a[i][i]);
        a[i] = row;
        for l in (0..5).filter(|l| *l != i) {
            let part = a[l][i];
            for k in 0..10 {
                a[l][k] -= part * row[k];
            }
        }
    }
    let of = |i: usize| a[i][5 + i].max(0.0).sqrt() / by[i];
    Some([of(0), of(3).hypot(of(4)) / r])
}

/// Axis, radius, and whether the answer carries a doubt.
fn ls(points: &[V3], near: Option<V3>) -> Result<(V3, f64, bool), FitError> {
    let xyz: Vec<f64> = points.iter().flatten().copied().collect();
    let mut params = FitParams::new(Method::LeastSquares);
    params.constraints.extend(near.map(Constraint::NearAxisDirection));
    let (made, doubt) = CylinderLs.fit_flagged(&PointsView::new(&xyz, None).unwrap(), &params, Some(0))?;
    let FittedFeature::Cylinder { d, r, .. } = made.feature else { panic!() };
    Ok((d, r, doubt))
}

/// What came of one set with or without a direction.
struct Answer {
    arc: f64,
    kind: usize,
    /// `None` for an answer.
    refused: Option<&'static str>,
    /// Grossly wrong: more than 3 % or 30 degrees off.
    wrong: Option<String>,
    /// More than five standard deviations off.
    far: Option<String>,
    /// Six points with a stray one and a known direction: nothing is left over that could show it.
    blind: bool,
    seconds: f64,
}

fn one(seed: usize) -> [Answer; 2] {
    let mut u = Rng(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed as u64 + 1) | 1);
    for _ in 0..20 {
        u.next();
    }
    let set = made(&mut u);
    // Up to 20 degrees off.
    let off = [(); 3].map(|()| u.next() - 0.5);
    let along = dot(off, set.d);
    let off = unit([0, 1, 2].map(|k| off[k] - along * set.d[k]));
    let lean = 0.35 * u.next();
    let near = [0, 1, 2].map(|k| lean.cos() * set.d[k] + lean.sin() * off[k]);
    [None, Some(near)].map(|near| {
        let before = std::time::Instant::now();
        let made = ls(&set.points, near);
        let seconds = before.elapsed().as_secs_f64();
        let blind = near.is_some() && set.points.len() == 6 && set.stray > 0.0;
        let mut a =
            Answer { arc: set.arc, kind: set.kind, refused: None, wrong: None, far: None, blind, seconds };
        match made {
            Err(e) => {
                a.refused = Some(e.code());
                if std::env::var_os("SAY").is_some() {
                    println!("SAY #{seed} near {} {} n{} D{:.3} L/D {:.2} arc {:.0} form {:.1} stray {:.0}: {} {e}", near.is_some(), KINDS[set.kind], set.points.len(), 2e3 * set.r, 0.5 * set.length / set.r, set.arc.to_degrees(), 1e6 * set.form, 1e6 * set.stray, e.code());
                }
            }
            Ok((_, _, true)) => a.refused = Some("a doubt"),
            Ok((d, r, false)) => {
                let (by, cos) = ((r - set.r).abs(), dot(d, set.d).abs().min(1.0));
                let turned = (1.0 - cos * cos).sqrt();
                let [sr, sd] = set.spread.unwrap_or([f64::INFINITY; 2]);
                let says = format!(
                    "#{seed} near {}: {} of {}, D{:.3} mm, L/D {:.2}, arc {:.0}, form {:.1} um, stray {:.0} um: D{:.3} ({:.1} s), {:.4} degrees ({:.1} s)",
                    near.is_some(), set.points.len(), KINDS[set.kind], 2e3 * set.r, 0.5 * set.length / set.r,
                    set.arc.to_degrees(), 1e6 * set.form, 1e6 * set.stray, 2e3 * r, by / sr,
                    turned.asin().to_degrees(), turned / sd
                );
                if by > 0.03 * set.r + 6.0 * set.stray || cos < 0.866 {
                    a.wrong = Some(says);
                } else if by > 5.0 * sr || turned > 5.0 * sd {
                    a.far = Some(says);
                }
            }
        }
        a
    })
}

fn run(seeds: core::ops::Range<usize>) -> Vec<[Answer; 2]> {
    if cfg!(target_family = "wasm") {
        // It has no threads.
        return seeds.map(one).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(seeds.start);
    let all = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if seed >= seeds.end {
                    break;
                }
                let made = one(seed);
                all.lock().unwrap().push(made);
            });
        }
    });
    all.into_inner().unwrap()
}

fn nothing_wrong_without_a_word(seeds: core::ops::Range<usize>) {
    let all = run(seeds);
    for (w, says) in ["no direction", "a direction"].into_iter().enumerate() {
        let part = |of: &dyn Fn(&&Answer) -> bool| {
            let (mut n, mut refused) = (0, 0);
            for a in all.iter().map(|a| &a[w]).filter(of) {
                n += 1;
                refused += i32::from(a.refused.is_some());
            }
            format!("{:5.1} of {n:5}", 100.0 * f64::from(refused) / f64::from(n.max(1)))
        };
        println!("refused with {says}, %, by arc up to {ARCS:?} degrees:");
        let bin = |a: &&Answer| ARCS.iter().position(|x| a.arc.to_degrees() <= *x);
        println!("  all          {}", [0, 1, 2, 3, 4, 5].map(|i| part(&|a| bin(a) == Some(i))).join(" | "));
        for (k, kind) in KINDS.iter().enumerate() {
            let of = [0, 1, 2, 3, 4, 5].map(|i| part(&|a| bin(a) == Some(i) && a.kind == k));
            println!("  {kind:12} {}", of.join(" | "));
        }
        let mut codes = std::collections::BTreeMap::new();
        for a in &all {
            *codes.entry(a[w].refused.unwrap_or("answered")).or_insert(0) += 1;
        }
        println!("  {codes:?}");
        let of: Vec<&String> = all.iter().filter_map(|a| a[w].far.as_ref()).collect();
        println!("  further off than five standard deviations: {}", of.len());
        for a in of.iter().take(40) {
            println!("    {a}");
        }
        let took: Vec<f64> = all.iter().map(|a| a[w].seconds).collect();
        let most = took.iter().copied().fold(0.0, f64::max);
        println!(
            "  {:.1} ms each, {:.0} ms at the most",
            1e3 * took.iter().sum::<f64>() / took.len() as f64,
            1e3 * most
        );
    }
    let answers = || all.iter().flatten();
    let blind: Vec<&String> = answers().filter(|a| a.blind).filter_map(|a| a.wrong.as_ref()).collect();
    println!(
        "six points, a stray one and a direction: {} of {} wrong",
        blind.len(),
        answers().filter(|a| a.blind).count()
    );
    let wrong: Vec<&String> = answers().filter(|a| !a.blind).filter_map(|a| a.wrong.as_ref()).collect();
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

#[test]
fn no_set_gets_another_cylinder_without_a_word() {
    nothing_wrong_without_a_word(0..if cfg!(debug_assertions) { 150 } else { 2000 });
}

/// As the test before, with `SETS` of them (30 000).
#[test]
#[ignore = "takes minutes; run by hand in a release build after a change of the limits"]
fn no_set_of_many_gets_another_cylinder_without_a_word() {
    let sets = std::env::var("SETS").ok().and_then(|x| x.parse().ok()).unwrap_or(30_000);
    nothing_wrong_without_a_word(0..sets);
}

/// The deviation of the radius is that of the covariance, worked out here in the coordinates of the cylinder itself.
#[test]
fn the_deviation_is_that_of_the_covariance() {
    let mut compared = 0;
    for seed in 0..300 {
        let mut u = Rng(77 + 1_000_003 * seed);
        for _ in 0..20 {
            u.next();
        }
        let set = made(&mut u);
        let (n, xyz) = (set.points.len(), set.points.concat());
        let pts = PointsView::new(&xyz, None).unwrap();
        let params = FitParams::new(Method::LeastSquares);
        // A wrong one has another arrangement.
        let Ok((fit, false)) = CylinderLs.fit_flagged(&pts, &params, Some(0)) else { continue };
        // The axis of a very short one turns so far with its form that the arrangement is another.
        if n < 12 || set.stray > 0.0 || set.length < 0.2 * set.r {
            continue;
        }
        let rms = (fit.residuals.iter().map(|x| x * x).sum::<f64>() / (n - 5) as f64).sqrt();
        let [want, _] = spread(&set.local, set.r).unwrap();
        let got = radius_hold(&pts, &params, &fit, false).unwrap().deviation.unwrap();
        assert!((got / (want * rms) - 1.0).abs() < 0.03, "{seed}: {got:e} {:e}", want * rms);
        compared += 1;
    }
    assert!(compared > 50, "{compared}");
}

/// A sweep over 60 degrees of a hole of 50 mm, along which the probe moves by 150 mm: a cylinder of 300 mm with an axis
/// 15 degrees off is as near.
#[test]
fn a_slanted_sweep_is_two_cylinders() {
    let across = [
        (25.0, 0.0),
        (24.948, 1.635),
        (24.786, 3.263),
        (24.518, 4.877),
        (24.148, 6.470),
        (23.674, 8.036),
        (23.096, 9.567),
        (22.423, 11.058),
        (21.651, 12.5),
        (20.788, 13.890),
        (19.833, 15.218),
        (18.797, 16.484),
        (17.676, 17.676),
        (16.482, 18.794),
        (15.219, 19.834),
        (13.889, 20.787),
        (12.5, 21.651),
    ];
    let points: Vec<V3> =
        across.iter().enumerate().map(|(k, (x, y))| [1e-3 * x, 1e-3 * y, 9.375e-3 * k as f64]).collect();
    for near in [None, Some([0.0, 0.0, 1.0])] {
        let e = ls(&points, near).unwrap_err();
        let FitError::AxisAmbiguous { radii, .. } = e else { panic!("{e}") };
        assert!(radii[0] < 0.0275 && radii[1] > 0.14, "{e}");
    }
}

/// Two rings of 32 points over 36 degrees. The points lie as well on a cylinder across them.
#[test]
fn many_points_on_two_short_rings_prove_nothing() {
    let mut u = Rng(88_172_645_463_325_252);
    let points: Vec<V3> = (0..64)
        .map(|i| {
            let t = 36.0_f64.to_radians() * f64::from(i % 32) / 31.0;
            let r = 0.025_29 + 3e-6 * (u.next() - 0.5);
            [r * t.cos(), r * t.sin(), if i < 32 { 0.0 } else { 0.025 }]
        })
        .collect();
    let e = ls(&points, None).unwrap_err();
    assert_eq!(e.code(), "axis_ambiguous", "{e}");
    let (d, r, _) = ls(&points, Some([0.0, 0.1, 1.0])).unwrap();
    assert!(d[2].abs() > 0.999 && (r - 0.025_29).abs() < 5e-5, "{r} {d:?}");
}

/// Two rings of four on a pin of 4.68 mm, 95 mm apart.
#[test]
fn a_long_pin_keeps_its_diameter() {
    let points = [
        [0.694_07, -2.233_36, 0.016_31],
        [-1.6532, -0.525_24, -1.569_79],
        [-0.694_25, 2.233_93, -0.016_32],
        [1.654_57, 0.525_68, 1.571_09],
        [59.7245, 16.0545, -70.297_77],
        [58.372_79, 19.049_61, -70.684_29],
        [60.518_21, 20.299_51, -68.498_27],
        [61.870_17, 17.305, -68.111_38],
    ]
    .map(|q: V3| q.map(|x| 1e-3 * x));
    match ls(&points, None) {
        Ok((_, r, _)) => assert!((r - 2.34e-3).abs() < 1e-5, "{r}"),
        Err(e) => assert_eq!(e.code(), "axis_ambiguous", "{e}"),
    }
}
