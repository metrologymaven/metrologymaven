//! Best fits with locked degrees of freedom or weights, whose solution is known although the points do
//! not fit exactly (`UNC.ORS.ALN.CONSTR`).
//!
//! The construction is that of [`crate::aln_best`], but the deviations are made orthogonal only to what
//! the free parameters can do. Along the locked ones the points pull: without the locks the part
//! would move by about 0.2 mm or 0.2 mrad. So a lock that is ignored is noticed.
//!
//! **The input** `ors-constrained-bestfit-input/v1` has the faces and the start of `ors-bestfit-input/v1`,
//! a `weight` for each face, the `lock_frame` and the list `locks`. The pose is `F P F^-1 S` with the start
//! `S`, the lock frame `F` and the motion `P` in the lock frame: a turn by `rx` about X, then by `ry` about
//! Y, then by `rz` about Z, then a shift by `(tx, ty, tz)`. A locked parameter is 0. These are the
//! parameters of `ALN.BFIT.CONSTR`. The start is part of the problem here, and not only near the solution.
//!
//! What is minimised is the sum of weight times squared distance. A face with weight 0 does not count.
//!
//! **Expected** are the transform, the six parameters as `d_tx` to `d_rz`, and `rms`, the root of the
//! weighted mean square. A locked parameter has to be 0 exactly, with the tolerance 0.

use crate::aln_best::{largest, solved, unit, Shape, Sums};
use crate::common::{
    axis, canonical, dec, obj, record, rounded, rounded1, six, suite_files as files_of, text, texts,
    transform_components, write_suite_files, Component, Draw, Oracle, Origin,
};
pub use crate::common::{write_draft, Case, GenError};
use crate::rigid::{add, cross, dot, scale, Rigid, SolveError, V3};
use crate::{aln_best, aln_exact};
use fid_canon::CValue;
use fid_rdl_gen::make::read_file;
use fid_rdl_gen::{geometry_rng, Hp, HpError, MAX_ORACLE_FILE_BYTES};
use std::collections::BTreeMap;
use std::path::Path;

/// The seed of the published cases, `ALN3`.
pub const SEED: u64 = 0x414C_4E33;
/// Version of this generator. It changes with every change of what it writes.
pub const GENERATOR_VERSION: &str = "1.0.0";
/// The generator in the records.
pub const GENERATOR_ID: &str = "fid-ors-gen.aln-constr";
/// The version of the suite `ors-aln` that has these cases, the best fits and the exact ones.
pub const SUITE_VERSION: &str = "0.3.0";
/// The program that solves every case again.
pub const ORACLE_ID: &str = "ors-oracle.constrained-decimal";
/// `schema` of the input.
pub const INPUT_SCHEMA: &str = "ors-constrained-bestfit-input/v1";
/// Smallest derivative of half the sum of squares along a locked parameter at the solution, in m^2 per m
/// or per rad. At the solution it is below 1e-50 along a free one.
pub const MIN_PULL: &str = "1e-6";

const ORACLE: Oracle = Oracle {
    id: ORACLE_ID,
    code: &[
        include_bytes!("../../../tools/rdl/constr_oracle.py"),
        include_bytes!("../../../tools/rdl/bestfit_oracle.py"),
        include_bytes!("../../../tools/rdl/align_oracle.py"),
    ],
    max_deviation: aln_best::MAX_DEVIATION,
};
/// The results of the oracle for the best fits, which are in the suite as well.
const BEST_RESULTS: &[u8] = include_bytes!("../../../fixtures/ors/aln/best/oracle.json");

/// The parameters, in the order of [`Motion`].
const NAMES: [&str; 6] = ["tx", "ty", "tz", "rx", "ry", "rz"];
const OUTPUTS: [&str; 6] = ["d_tx", "d_ty", "d_tz", "d_rx", "d_ry", "d_rz"];
/// `tx, ty, tz` in m and `rx, ry, rz` in rad.
type Motion = [Hp; 6];

/// What a case is about.
struct Plan {
    name: &'static str,
    locked: &'static [usize],
    /// The weight of each of the four faces.
    weights: [&'static str; 4],
}

const EVEN: [&str; 4] = ["1"; 4];
const PLANS: [Plan; 5] = [
    Plan { name: "all_rotations", locked: &[3, 4, 5], weights: EVEN },
    Plan { name: "one_rotation", locked: &[5], weights: EVEN },
    Plan { name: "one_translation", locked: &[2], weights: EVEN },
    Plan { name: "translation_plane", locked: &[0, 1], weights: EVEN },
    Plan { name: "weighted_regions", locked: &[], weights: ["4", "1", "0.3", "0"] },
];

/// The start and the lock frame.
struct Setting {
    start: Rigid,
    frame: Rigid,
    frame_vector: V3,
}

impl Setting {
    /// The pose `F P F^-1 S`.
    fn pose(&self, m: &Motion) -> Result<Rigid, HpError> {
        let none = [Hp::ZERO; 3];
        self.start
            .then(self.frame_vector.map(|x| -x), self.frame.undo(none))?
            .then(scale(axis(0), m[3]), none)?
            .then(scale(axis(1), m[4]), none)?
            .then(scale(axis(2), m[5]), [m[0], m[1], m[2]])?
            .then(self.frame_vector, self.frame.translation())
    }

    /// For each parameter, how a point `x` of the moved part moves with it: by `w x x + v`.
    fn motions(&self, m: &Motion) -> Result<[(V3, V3); 6], HpError> {
        let none = [Hp::ZERO; 3];
        let turn_z = Rigid::new(scale(axis(2), m[5]), none)?;
        let turn_y = Rigid::new(scale(axis(1), m[4]), none)?;
        let about = [turn_z.turn(turn_y.turn(axis(0))), turn_z.turn(axis(1)), axis(2)];
        // The turns are about the shifted origin of the lock frame.
        let centre = self.frame.apply([m[0], m[1], m[2]]);
        let mut out = [(none, none); 6];
        let (shifts, turns) = out.split_at_mut(3);
        for (i, o) in shifts.iter_mut().enumerate() {
            o.1 = self.frame.turn(axis(i));
        }
        for (o, w) in turns.iter_mut().zip(about) {
            let w = self.frame.turn(w);
            *o = (w, cross(centre, w));
        }
        Ok(out)
    }
}

/// A face with its weight and its points.
type Face = (Shape, Hp, Vec<V3>);

/// The sums over the faces for a pose. The derivatives along locked parameters are in `pull` and are
/// zero in the gradient.
fn sums(faces: &[Face], setting: &Setting, m: &Motion, locked: &[usize]) -> Result<(Sums, Motion), SolveError> {
    let (pose, motions) = (setting.pose(m)?, setting.motions(m)?);
    let mut sums = Sums::new();
    for (shape, weight, points) in faces {
        let root = weight.sqrt()?;
        for q in points {
            let p = pose.apply(*q);
            let (d, n, _) = shape.nearest(p)?;
            sums.add(&(d * root, column(p, n, root, &motions)), false);
        }
    }
    let pull = sums.gradient;
    for (i, g) in sums.gradient.iter_mut().enumerate() {
        if locked.contains(&i) {
            *g = Hp::ZERO;
        }
    }
    Ok((sums, pull))
}

/// How `root` times the distance of the point `p` in the direction `n` changes with each parameter.
fn column(p: V3, n: V3, root: Hp, motions: &[(V3, V3); 6]) -> Motion {
    let turn = cross(p, n);
    motions.map(|(w, v)| (dot(turn, w) + dot(n, v)) * root)
}

/// The parameters where the gradient along the free ones is zero, next to `near`, by Newton steps with
/// the derivative of the gradient from differences.
fn solve(faces: &[Face], setting: &Setting, near: &Motion, locked: &[usize]) -> Result<Motion, SolveError> {
    let step = dec("1e-26")?;
    let done = Hp::ONE.try_scale_pow2(-200)?;
    let (first, _) = sums(faces, setting, near, locked)?;
    let mut slope = [[Hp::ZERO; 6]; 6];
    for i in 0..6 {
        let mut there = *near;
        if let Some(x) = there.get_mut(i) {
            *x = *x + step;
        }
        let (there, _) = sums(faces, setting, &there, locked)?;
        for (j, line) in slope.iter_mut().enumerate() {
            let change = match (there.gradient.get(j), first.gradient.get(j)) {
                _ if locked.contains(&i) || locked.contains(&j) => {
                    if i == j {
                        Hp::ONE
                    } else {
                        Hp::ZERO
                    }
                }
                (Some(a), Some(b)) => ((*a - *b) / step)?,
                _ => Hp::ZERO,
            };
            if let Some(x) = line.get_mut(i) {
                *x = change;
            }
        }
    }
    let (mut at, mut gradient) = (*near, first.gradient);
    for _ in 0..12 {
        let x = solved(&slope, &gradient)?;
        for (i, (a, x)) in at.iter_mut().zip(&x).enumerate() {
            if !locked.contains(&i) {
                *a = *a - *x;
            }
        }
        gradient = sums(faces, setting, &at, locked)?.0.gradient;
        if largest(&x) < done {
            return Ok(at);
        }
    }
    Err(SolveError::NotConverged)
}

/// Three planes and a cylinder. The last one has the weight 0 in the case with weights.
fn faces(draw: &mut Draw) -> Result<Vec<(Shape, usize)>, HpError> {
    let mut tilted = |i| unit(add(axis(i), draw.near(["0"; 3], ["0.05"; 3])?));
    let (top, front, side, along) = (tilted(2)?, tilted(1)?, tilted(0)?, tilted(2)?);
    let mut at = |p| draw.near(p, ["0.005"; 3]);
    let radius = dec("0.04")?;
    Ok(vec![
        (Shape::Plane { centre: at(["0.1", "0.08", "0.2"])?, normal: top, radius }, 40),
        (Shape::Plane { centre: at(["0.1", "-0.12", "0.05"])?, normal: front, radius }, 30),
        (
            Shape::Cylinder {
                centre: at(["0.3", "0.08", "0.05"])?,
                axis: along,
                radius: dec("0.03")?,
                half_length: dec("0.05")?,
            },
            40,
        ),
        (Shape::Plane { centre: at(["0.45", "0.1", "0.05"])?, normal: side, radius }, 30),
    ])
}

fn rigid_json(vector: V3, shift: V3) -> Result<(CValue, V3, V3), HpError> {
    let ((rt, vector), (tt, shift)) = (rounded(vector)?, rounded(shift)?);
    Ok((obj([("rotation_vector", texts(&rt)), ("translation", texts(&tt))]), vector, shift))
}

fn make(plan: &Plan, seed: u64, stream: u64) -> Result<Case, GenError> {
    let name = format!("run_bestfit_constrained.{}", plan.name);
    let failed = |error| GenError::Solve { case: name.clone(), error };
    let wrong = |what| GenError::Construction { case: name.clone(), what };
    let mut draw = Draw(geometry_rng(seed, stream));
    // The start is anywhere, and the lock frame is on the part and turned against its axes.
    let turned = |draw: &mut Draw, lo, hi| -> Result<V3, HpError> {
        Ok(scale(draw.direction()?, draw.between(dec(lo)?, dec(hi)?)))
    };
    let vector = turned(&mut draw, "0.3", "2.5")?;
    let (start_json, vector, shift) = rigid_json(vector, draw.near(["0"; 3], ["0.8"; 3])?)?;
    let start = Rigid::new(vector, shift)?;
    let vector = turned(&mut draw, "0.3", "1")?;
    let (frame_json, frame_vector, shift) = rigid_json(vector, draw.near(["0.2", "0.05", "0.1"], ["0.05"; 3])?)?;
    let setting = Setting { start, frame: Rigid::new(frame_vector, shift)?, frame_vector };

    // Up to 2 mm and 2 degrees along the free parameters.
    let mut truth: Motion = [Hp::ZERO; 6];
    for (i, x) in truth.iter_mut().enumerate() {
        let size = dec(if i < 3 { "0.002" } else { "0.035" })?;
        let sign = if draw.between(-Hp::ONE, Hp::ONE).is_negative() { -Hp::ONE } else { Hp::ONE };
        let value = sign * draw.between(size * Hp::HALF, size);
        if !plan.locked.contains(&i) {
            *x = value;
        }
    }
    let (pose, motions) = (setting.pose(&truth)?, setting.motions(&truth)?);

    let mut shapes = Vec::new();
    let mut at = Vec::new();
    for ((shape, count), weight_text) in faces(&mut draw)?.into_iter().zip(plan.weights) {
        let (json, shape) = shape.rounded()?;
        let weight = rounded1(dec(weight_text)?)?.1;
        for _ in 0..count {
            let (_, n, q) = shape.nearest(shape.sample(&mut draw)?).map_err(failed)?;
            at.push((q, n, weight));
        }
        shapes.push((json, shape, weight, weight_text, count));
    }
    let size = dec("1e-5")?;
    let pulled = dec("2e-4")?;
    let columns: Vec<Motion> = at.iter().map(|(q, n, _)| column(*q, *n, Hp::ONE, &motions)).collect();
    let roots = at.iter().map(|(_, _, w)| w.sqrt()).collect::<Result<Vec<_>, _>>()?;
    // Random, and what the faces would show if the part had moved along the locked parameters.
    let mut r: Vec<Hp> = columns
        .iter()
        .map(|c| {
            let start = draw.between(-size, size);
            plan.locked.iter().filter_map(|&i| c.get(i)).fold(start, |r, x| r + *x * pulled)
        })
        .collect();
    // Points that do not count are far off, so that a solver that counts them is found.
    for (r, root) in r.iter_mut().zip(&roots) {
        if root.is_zero() {
            *r = draw.between(dec("0.0002")?, dec("0.0006")?);
        }
    }
    // Twice, because once leaves the rounding of the first solution.
    for _ in 0..2 {
        let mut all = Sums::new();
        for ((r, root), c) in r.iter().zip(&roots).zip(&columns) {
            let mut c = c.map(|x| x * *root);
            plan.locked.iter().for_each(|&i| c.iter_mut().skip(i).take(1).for_each(|x| *x = Hp::ZERO));
            all.add(&(*r * *root, c), true);
        }
        for &i in plan.locked {
            if let Some(x) = all.normal.get_mut(i).and_then(|line| line.get_mut(i)) {
                *x = Hp::ONE;
            }
        }
        let x = solved(&all.normal, &all.gradient).map_err(failed)?;
        for ((r, root), c) in r.iter_mut().zip(&roots).zip(&columns) {
            if !root.is_zero() {
                *r = (0..6).zip(c.iter().zip(&x)).fold(
                    *r,
                    |r, (i, (a, b))| {
                        if plan.locked.contains(&i) {
                            r
                        } else {
                            r - *a * *b
                        }
                    },
                );
            }
        }
    }

    let mut placed = at.iter().zip(&r).map(|((q, n, _), r)| pose.undo(add(*q, scale(*n, *r))));
    let (mut data, mut json) = (Vec::new(), Vec::new());
    for (shape_json, shape, weight, weight_text, count) in shapes {
        let (mut points, mut points_json) = (Vec::with_capacity(count), Vec::with_capacity(count));
        for p in placed.by_ref().take(count) {
            let (t, p) = rounded(p)?;
            points.push(p);
            points_json.push(texts(&t));
        }
        data.push((shape, weight, points));
        json.push(obj([("points", CValue::Arr(points_json)), ("shape", shape_json), ("weight", text(weight_text))]));
    }

    let found = solve(&data, &setting, &truth, plan.locked).map_err(failed)?;
    let expected = setting.pose(&found)?;
    let (all, pull) = sums(&data, &setting, &found, plan.locked).map_err(failed)?;
    let least = dec(MIN_PULL)?;
    if plan.locked.iter().filter_map(|&i| pull.get(i)).any(|g| g.abs() < least) {
        return Err(wrong("a lock changes nothing"));
    }
    let plain: Vec<(Shape, Vec<V3>)> = data.iter().map(|(s, _, p)| (*s, p.clone())).collect();
    if !aln_best::check_faces(&plain, &expected).map_err(failed)? {
        return Err(wrong("a point is not nearest to its own face"));
    }
    let total = roots.iter().fold(Hp::ZERO, |a, w| a + *w * *w);
    let rms = |squares: Hp| (squares / total)?.sqrt();
    let wanted_rms = rms(r.iter().zip(&roots).fold(Hp::ZERO, |a, (r, w)| a + *r * *w * *r * *w))?;

    let found_all = six(&expected)?.into_iter().chain(found).chain([rms(all.squares)?]);
    let wanted_all = six(&pose)?.into_iter().chain(truth).chain([wanted_rms]);
    let limit = dec(aln_best::MAX_SHIFT)?;
    let mut values = Vec::new();
    for (a, b) in found_all.zip(wanted_all) {
        let shift = (a - b).abs();
        if shift > limit {
            return Err(GenError::NotExact { case: name });
        }
        values.push((a, shift));
    }
    let mut components = transform_components(aln_best::TOLERANCE.0).to_vec();
    for (i, name) in OUTPUTS.into_iter().enumerate() {
        let (kind, unit) = if i < 3 { ("length", "m") } else { ("angle", "rad") };
        let tolerance = if plan.locked.contains(&i) { 0.0 } else { aln_best::TOLERANCE.0 };
        components.push(Component { name, kind, unit, tolerance });
    }
    components.push(Component { name: "rms", kind: "length", unit: "m", tolerance: aln_best::TOLERANCE.1 });

    let locks = plan.locked.iter().filter_map(|&i| NAMES.get(i)).map(|n| text(n)).collect();
    let input = canonical(&obj([
        ("command", text("align.run_bestfit@1")),
        ("faces", CValue::Arr(json)),
        ("lock_frame", frame_json),
        ("locks", CValue::Arr(locks)),
        ("schema", text(INPUT_SCHEMA)),
        ("start", start_json),
        ("transform", text("measured_to_nominal")),
        ("unit", text("m")),
    ]))?;
    let origin = Origin {
        aim: "align.run_bestfit.constrained",
        case: plan.name,
        generator: (GENERATOR_ID, GENERATOR_VERSION),
        seed,
        method: format!(
            "run_bestfit constrained {}: weighted residuals orthogonal to the free columns of the Jacobian at a chosen motion, data rounded to 16 digits; solution for the rounded data in 256-bit arithmetic",
            plan.name
        ),
        source: "Metrology Maven fid-ors-gen, constrained best-fit alignment cases (UNC.ORS.ALN.CONSTR)",
    };
    let record = record(&origin, &input, &components, &values)?;
    let (tag, note) = if plan.locked.is_empty() {
        ("weights", "The faces have weights, and one does not count. The solution is the smallest weighted sum of squares next to the start.")
    } else {
        ("locks", "The locked parameters are relative to the start, in the lock frame, and have to be 0 exactly. The solution is the smallest sum of squares that they allow.")
    };
    Ok(Case { name, tags: vec![tag], note: note.to_owned(), input, components, record })
}

/// All cases for a seed.
pub fn generate(seed: u64) -> Result<Vec<Case>, GenError> {
    (0_u64..).zip(&PLANS).map(|(stream, plan)| make(plan, seed, stream)).collect()
}

// ------------------------------------------------------------------ files

/// The version of the oracle: the start of the digest of its code.
pub fn oracle_version() -> String {
    ORACLE.version()
}

/// The files of the suite: these cases with the results of the oracle in `oracle` entered, `best` and the
/// exact cases with theirs, the inputs, and `suite.json`, by path. The suite has passed `check_suite`
/// without a finding. `best` are the cases of [`aln_best::generate`].
pub fn suite_files(cases: &[Case], best: &[Case], oracle: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, GenError> {
    let records = ORACLE.enter(cases, oracle)?;
    let best_records = aln_best::ORACLE.enter(best, BEST_RESULTS)?;
    let exact = aln_exact::generate(aln_exact::SEED)?;
    let exact_records = aln_exact::ORACLE.enter(&exact, aln_best::EXACT_RESULTS)?;
    let all = cases.iter().zip(records).chain(best.iter().zip(best_records)).chain(exact.iter().zip(exact_records));
    files_of(SUITE_VERSION, &all.collect::<Vec<_>>())
}

/// Writes the suite to `dir`, which must be empty or missing.
pub fn write_suite(dir: &Path, cases: &[Case], oracle: &Path) -> Result<usize, GenError> {
    let best = aln_best::generate(aln_best::SEED)?;
    let files = suite_files(cases, &best, &read_file(oracle, MAX_ORACLE_FILE_BYTES)?)?;
    write_suite_files(dir, &files)?;
    Ok(files.keys().filter(|name| name.starts_with("cases/")).count())
}
