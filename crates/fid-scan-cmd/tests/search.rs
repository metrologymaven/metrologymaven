//! A seeded search for a place that would be called good although the scan measured it outside the
//! tolerance (SCAN.CMP.CPT AC-15): steep waves, roofs, thin walls, wedges and plates with noise and with
//! peaks and dents of one point and of many. The scan comes with normals or without; outliers are removed
//! or not; it is read as a cloud, or meshed with random cells and then smoothed, thinned, cut and merged
//! again in chains of up to four steps. The search radius is smaller or larger than wall and defect.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Allowed, Element, Probe, Project};
use synth::*;

type V3 = [f64; 3];
/// The nominal is a mesh whose facets are up to this far from the curved shape, in metres.
const FACETS: f64 = 4e-6;

type Sheet = Box<dyn Fn(f64, f64) -> (V3, V3)>;
/// A part 20 mm wide by its sheets: for u and v from -10 to 10 mm a place and the normal there.
struct Part {
    sheets: Vec<Sheet>,
}
fn field(slope: impl Fn(f64, f64) -> [f64; 2] + 'static, z: impl Fn(f64, f64) -> f64 + 'static) -> Part {
    let at = move |x: f64, y: f64| {
        let [a, b] = slope(x, y);
        let len = (1. + a * a + b * b).sqrt();
        ([x, y, z(x, y)], [-a / len, -b / len, 1. / len])
    };
    Part { sheets: vec![Box::new(at)] }
}
fn part(kind: u64, a: f64, b: f64) -> Part {
    match kind {
        // Slopes up to 45 degrees.
        0 => {
            let (k, h) = (1. / (0.004 + 0.004 * b), (0.2 + 0.8 * a) * (0.004 + 0.004 * b));
            field(move |x, _| [h * k * (k * x).cos(), 0.], move |x, _| h * (k * x).sin())
        }
        // A roof with sides of 10 to 50 degrees.
        1 => {
            let s = (10. + 40. * a).to_radians().tan();
            field(move |x, _| [if x < 0. { s } else { -s }, 0.], move |x, _| -s * x.abs())
        }
        // A wall 0.4 to 2 mm thick.
        2 => {
            let w = 0.0004 + 0.0016 * a * a;
            Part {
                sheets: vec![
                    Box::new(|x, y| ([x, y, 0.], [0., 0., 1.])),
                    Box::new(move |x, y| ([-x, y, -w], [0., 0., -1.])),
                ],
            }
        }
        // A wedge of 5 to 35 degrees, 0.3 mm thick at its thin end.
        3 => {
            let s = (5. + 30. * a).to_radians().tan();
            let top = field(move |_, _| [s, 0.], move |x, _| 0.0003 + s * (x + 0.01));
            let mut sheets = top.sheets;
            sheets.push(Box::new(|x, y| ([-x, y, 0.], [0., 0., -1.])));
            Part { sheets }
        }
        // The edge between two faces, turned so that it lies on no line of a grid.
        4 => {
            let (s, c) = (a * 1.5 + 0.03).sin_cos();
            let (t, d) = (b * 1.5 + 0.03).sin_cos();
            let turn = move |[x, y, z]: V3| {
                let (x, y) = (c * x - s * y, s * x + c * y);
                [x, d * y - t * z, t * y + d * z]
            };
            Part {
                sheets: vec![
                    Box::new(move |u, v| (turn([(u - 0.01) / 2., v, 0.]), turn([0., 0., 1.]))),
                    Box::new(move |u, v| (turn([0., v, -(u + 0.01) / 2.]), turn([1., 0., 0.]))),
                ],
            }
        }
        _ => field(|_, _| [0., 0.], |_, _| 0.),
    }
}

/// One scan point: its place on the nominal, the direction and the deviation it was given.
struct Measured {
    at: V3,
    normal: V3,
    deviation: f64,
}

#[derive(Default, Debug)]
struct Count {
    bad: usize,
    /// Bad places that the displacement alone holds back, and all that are.
    held: usize,
    called_bad: usize,
    good: usize,
    decided: usize,
}

#[test]
fn no_place_measured_as_bad_is_called_good() {
    search(96);
}

#[test]
#[ignore = "ten times the parts and tens of thousands of bad places; run with --release"]
fn no_place_of_very_many_is_called_good() {
    search(960);
}

fn search(shapes: u64) {
    let mut rng = Rng(20_261_222);
    let mut counts: [Count; 6] = Default::default();
    for shape in 0..shapes {
        let kind = shape % 6;
        let mut between = |a: f64, b: f64| a + (b - a) * rng.uniform();
        let made = part(kind, between(0., 1.), between(0., 1.));
        let limit = between(0.00005, 0.0004);
        let noise = [0., 2e-6, 5e-6, 1e-5, 2e-5][between(0., 5.) as usize % 5];
        let step = between(0.0002, 0.0004);
        let cell = between(0.0005, 0.002);
        let next = between(0., 16.) as u64;
        let (bare, clean, meshed) = (between(0., 3.) < 1., between(0., 2.) < 1., between(0., 5.) > 1.);
        let radius = if between(0., 2.) < 1. { between(0.3, 1.5) * limit } else { 0.0005 + between(1., 4.) * limit };
        // Peaks and dents of many points by sheet: centre, height and width.
        let bumps: Vec<[f64; 5]> = (0..6)
            .map(|k| {
                let sign = if between(0., 1.) < 0.5 { 1. } else { -1. };
                let high = sign * limit * between(0.7, 3.);
                [
                    (k % made.sheets.len() as u64) as f64,
                    between(-0.008, 0.008),
                    between(-0.008, 0.008),
                    high,
                    between(0.0002, 0.003),
                ]
            })
            .collect();
        // One in so many points stands alone.
        let alone = between(200., 1500.);

        let (mut nominal, mut faces) = (Vec::new(), Vec::new());
        let cells = 80u64;
        for sheet in &made.sheets {
            let first = nominal.len() as u64;
            let at = |i: u64| 0.02 * i as f64 / cells as f64 - 0.01;
            nominal.extend((0..(cells + 1) * (cells + 1)).map(|k| sheet(at(k % (cells + 1)), at(k / (cells + 1))).0));
            for k in 0..cells * cells {
                let a = first + k / cells * (cells + 1) + k % cells;
                faces.extend([[a, a + 1, a + cells + 2], [a, a + cells + 2, a + cells + 1]]);
            }
        }
        // Vertices at the same place are one, so that a common edge is no rim.
        let mut known = std::collections::BTreeMap::new();
        let place = |q: &V3| q.map(|x| (x * 1e9).round() as i64);
        let one: Vec<u64> =
            nominal.iter().enumerate().map(|(i, q)| *known.entry(place(q)).or_insert(i as u64)).collect();
        faces.iter_mut().for_each(|t: &mut [u64; 3]| *t = t.map(|v| one[v as usize]));
        let n = (0.02 / step) as usize;
        let mut points = Vec::new();
        for (s, sheet) in made.sheets.iter().enumerate() {
            for i in 0..n * n {
                let mut at = |i: usize| step * (i as f64 + 0.5 + 0.3 * (rng.uniform() - 0.5)) - 0.01;
                let (u, v) = (at(i % n), at(i / n));
                let (at, normal) = sheet(u, v);
                let mut deviation = noise * rng.normal();
                for [on, a, b, h, r] in &bumps {
                    if *on == s as f64 {
                        deviation += h * (-((u - a).powi(2) + (v - b).powi(2)) / (r * r)).exp();
                    }
                }
                if rng.uniform() * alone < 1. {
                    deviation += limit * (8. * rng.uniform() - 4.);
                }
                // A dent ends at the other face.
                let wall = match (kind, s) {
                    (2, _) => -made.sheets[1](0., 0.).0[2],
                    (3, _) => 0.0003 * normal[2].abs(),
                    _ => 1.,
                };
                deviation = deviation.max(-0.95 * wall);
                // Right up to a common edge, but not to an open rim.
                let inside = match (kind, s) {
                    (4, 0) => u > -0.007,
                    (4, _) => u < 0.007,
                    _ => u.abs() < 0.0085,
                };
                points.push((inside && v.abs() < 0.0085, Measured { at, normal, deviation }));
            }
        }
        let cloud: Vec<V3> =
            points.iter().map(|(_, m)| std::array::from_fn(|k| m.at[k] + m.deviation * m.normal[k])).collect();
        let normals: Vec<V3> = points.iter().map(|(_, m)| m.normal).collect();
        let mut p = Project::default();
        p.elements.insert(id(1), Element::Mesh(Box::new(Mesh::from_points(FRAME, &nominal, &faces).unwrap())));
        p.elements.insert(id(2), if bare { synth::cloud(&cloud) } else { oriented(&cloud, &normals) });
        let mut run = |line: String| cli(&mut p, &line).map(|r| r.0);
        let mut actual = id(2);
        if clean {
            let line = format!("cloud remove-outliers --cloud {actual} --method radius --min-count 4 --radius");
            actual = run(format!("{line} {}", 1.8 * step)).unwrap()[0];
        }
        if bare {
            actual = run(format!("cloud estimate-normals --cloud {actual} --k 12")).unwrap()[0];
            actual = run(format!("cloud orient-normals --cloud {actual} --propagate --axis z")).unwrap()[0];
        }
        if meshed {
            let line = format!("mesh polygonize-cloud --cloud {actual} --resolution {cell} --max-gap {}", 2. * cell);
            // Bad normals can leave nothing to mesh; then the cloud itself is read.
            if let Ok(m) = run(format!("{line} --max-deviation 2mm")) {
                actual = m[0];
                for step in 0..4 {
                    if next >> step & 1 == 0 {
                        continue;
                    }
                    actual = match step {
                        0 => run(format!("mesh smooth --mesh {actual} --max-displacement 0.03mm --iterations 5"))
                            .unwrap()[0],
                        1 => run(format!("mesh thin --mesh {actual} --max-deviation 0.01mm")).unwrap()[0],
                        2 => {
                            let line = format!("mesh cut-plane --mesh {actual} --point 0.0013,0,0 --normal 0.8,0.6,0");
                            let parts = run(format!("{line} --side both")).unwrap();
                            let line = format!("mesh merge-meshes --meshes {} {}", parts[0], parts[1]);
                            run(format!("{line} --weld-tolerance 0.001mm")).unwrap()[0]
                        }
                        _ => run(format!("mesh thin --mesh {actual} --max-deviation 0.02mm")).unwrap()[0],
                    };
                }
            }
        }

        let mut order: Vec<&Measured> = points.iter().filter(|(inside, _)| *inside).map(|(_, m)| m).collect();
        order.sort_by(|a, b| b.deviation.abs().total_cmp(&a.deviation.abs()));
        let bad = order.partition_point(|m| m.deviation.abs() > limit + FACETS);
        let (worst, rest) = order.split_at(bad);
        let some = |list: &[&'_ Measured], most: usize| {
            list.iter().step_by(list.len() / most + 1).map(|m| (m.at, m.normal, m.deviation)).collect::<Vec<_>>()
        };
        let chosen: Vec<(V3, V3, f64)> = some(worst, 60).into_iter().chain(some(rest, 20)).collect();
        let probes: Vec<Probe> = chosen
            .iter()
            .map(|(position, direction, _)| Probe {
                position: *position,
                direction: *direction,
                search_radius: radius,
                max_angle: std::f64::consts::FRAC_PI_4,
            })
            .collect();
        let found = p.read_probes(actual, None, FRAME, &probes).unwrap();
        let moved = p.displaced_at_probes(actual, None, &probes, &found).unwrap();
        let allowed: Vec<(Probe, Allowed)> =
            probes.iter().map(|q| (*q, Allowed { lower: -limit, upper: limit, along: q.direction })).collect();
        let outside = p.outside(actual, None, id(1), &allowed, &[]).unwrap();
        let count = &mut counts[kind as usize];
        for (k, (_, direction, deviation)) in chosen.iter().enumerate() {
            let value = found[k].map(|v| (0..3).map(|i| v[i] * direction[i]).sum::<f64>());
            let within = value.is_some_and(|v| v.abs() <= limit);
            let safe = value.is_some_and(|v| v.abs() + moved[k].metres <= limit);
            let good = safe && outside[k].count == 0;
            if deviation.abs() > limit + FACETS {
                count.bad += 1;
                let how = format!(
                    "part {shape} of kind {kind}, bare {bare} clean {clean} meshed {meshed} next {next}: \
                     measured {deviation}, read {value:?}, moved {:?}, limit {limit}, radius {radius}, {:?}",
                    moved[k], outside[k]
                );
                assert!(!good, "called good: {how}");
                // Where nothing was removed before a mesh was made, its displacement alone holds it back.
                assert!(clean || !meshed || !safe, "{how}");
                // A place without a value has no decision.
                assert!(value.is_none() || outside[k].count > 0, "not counted: {how}");
                count.held += usize::from(within);
                count.called_bad += usize::from(value.is_some_and(|v| v.abs() - moved[k].metres > limit));
            } else {
                count.good += 1;
                count.decided += usize::from(good);
            }
        }
    }
    for (name, c) in ["waves", "roofs", "walls", "wedges", "edges", "plates"].iter().zip(&counts) {
        println!("{name}: {c:?}");
    }
    let bad: usize = counts.iter().map(|c| c.bad).sum();
    let held: usize = counts.iter().map(|c| c.held).sum();
    let shapes = shapes as usize;
    assert!(bad >= 40 * shapes && held > 3 * shapes, "{bad} {held}");
    assert!(counts.iter().all(|c| c.decided > c.good / 20), "{counts:?}");
}
