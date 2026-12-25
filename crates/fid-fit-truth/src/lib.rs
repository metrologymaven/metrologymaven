//! How far the kernel's least-squares fits are from references that were computed another way.
//! Spec node `KRN.MAN.VAL.TRUTH`.
//!
//! [`cases`] takes the cases of the reference generators (`fid-rdl-gen`), which construct points
//! for a known optimum and refine it with about 60 digits. [`compare`] sends the points to the
//! kernel through `fid_kci::evaluate`, as every caller does, and measures the deviation of each
//! parameter from the reference.
//!
//! This runs in the native build, for each change. The evidence of a release comes from the sealed
//! module through `KRN.MAN.VAL.RUN`.

use std::collections::BTreeMap;
use std::fmt;

use fid_canon::CValue;
use fid_fit::contract::{FitParams, PointsView};
use fid_kci::{evaluate, AlgorithmTable, KernelError};
use fid_kernel::fits::{call, FITS};
use fid_num::f::{atan2, sqrt, tan};
use fid_rdl_gen::ls::{self, Family, FamilyParams, GeneratedCase};
use fid_rdl_gen::{geom, stress};

/// Seed of the fits that draw random starts. Not that of the cases.
pub const FIT_SEED: u64 = 1;
const LIMITS: &str = include_str!("../limits.toml");
const OUTPUT_BYTES: usize = 1 << 26;
const OUTPUT_DEPTH: usize = 32;

type V3 = [f64; 3];

/// A fault of the comparison itself. That the kernel has no answer is an [`Answer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TruthError {
    /// The generator has no case for this input.
    Generator(String),
    /// No registered fit has the case's algorithm.
    NoFit(String),
    /// The kernel refused the call and not the points.
    Call(KernelError),
    /// The reference or the answer does not have what the comparison needs.
    Member(&'static str),
}

impl fmt::Display for TruthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TruthError::Generator(why) => write!(f, "generator: {why}"),
            TruthError::NoFit(aim) => write!(f, "no registered fit for {aim}"),
            TruthError::Call(e) => write!(f, "kernel call: {e}"),
            TruthError::Member(name) => write!(f, "no usable {name}"),
        }
    }
}

impl std::error::Error for TruthError {}

/// What is compared. Lengths in metres, angles in radians.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Parameter {
    /// Distance from the reference: of a centre, of the point that the fit gives for a plane or an
    /// axis, which the contract of the fits fixes, or of the reference point from the axis of a cone.
    Position,
    Radius,
    /// Angle between the two directions. Only that of a cone has a sense: from the apex into it.
    Direction,
    HalfAngle,
    /// Root mean square of the residuals.
    Rms,
}

impl Parameter {
    pub const ALL: [Parameter; 5] =
        [Parameter::Position, Parameter::Radius, Parameter::Direction, Parameter::HalfAngle, Parameter::Rms];

    pub fn name(self) -> &'static str {
        match self {
            Parameter::Position => "position",
            Parameter::Radius => "radius",
            Parameter::Direction => "direction",
            Parameter::HalfAngle => "half_angle",
            Parameter::Rms => "rms",
        }
    }
}

/// The limits of `limits.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits(BTreeMap<Parameter, f64>);

impl Limits {
    /// The internal limits `rdl-mpe@1`.
    pub fn load() -> Result<Limits, TruthError> {
        Limits::parse(LIMITS)
    }

    /// Lines of the form `<parameter> = <number>`, one for each parameter, and comments.
    pub fn parse(text: &str) -> Result<Limits, TruthError> {
        let mut limits = BTreeMap::new();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let entry = line.split_once(" = ").and_then(|(name, value)| {
                let parameter = Parameter::ALL.into_iter().find(|p| p.name() == name)?;
                Some((parameter, value.parse().ok().filter(|v: &f64| v.is_finite() && *v > 0.0)?))
            });
            let (parameter, value) = entry.ok_or(TruthError::Member("limit"))?;
            limits.insert(parameter, value);
        }
        if limits.len() != Parameter::ALL.len() {
            return Err(TruthError::Member("limit"));
        }
        Ok(Limits(limits))
    }

    /// Whether deviation and uncertainty are together within the limit. Never for a NaN.
    pub fn hold(&self, d: &Deviation) -> bool {
        self.0.get(&d.parameter).is_some_and(|limit| d.value + d.uncertainty <= *limit)
    }
}

/// One parameter of one case.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Deviation {
    pub parameter: Parameter,
    /// Not negative.
    pub value: f64,
    /// The generator's test uncertainty, for a vector the norm of its components': how far the
    /// rounding of the points has moved the optimum from the one they were constructed for. The
    /// reference is the optimum of the rounded points, so adding this is on the safe side.
    pub uncertainty: f64,
}

/// What the kernel had to say to a case.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Compared(Vec<Deviation>),
    /// The code with which the fit refused the points.
    Refused(&'static str),
}

/// A case and the group that it is counted in.
#[derive(Debug, Clone)]
pub struct Case {
    /// The family and, if it has a grid, the point: `ls.circle.partial/30`.
    pub group: String,
    pub case: GeneratedCase,
}

/// What to generate.
#[derive(Debug, Clone, Copy)]
pub struct Plan<'a> {
    /// Cases for each family or point of its grid.
    pub cases: u32,
    pub seed: u64,
    /// Size of the shapes in metres.
    pub extent: f64,
    /// Only families whose name starts so.
    pub family: &'a str,
}

/// The cases of all least-squares families, in a fixed order. A case that the generator leaves out
/// because it is ill-posed is an error, so that none is missing without notice.
pub fn cases(plan: &Plan<'_>) -> Result<Vec<Case>, TruthError> {
    let failed = |name: &str| {
        let name = name.to_owned();
        move |e: ls::LsError| TruthError::Generator(format!("{name}: {e}"))
    };
    let wanted = |name: &str| name.starts_with(plan.family);
    let mut out = Vec::new();
    for family in Family::ALL.into_iter().filter(|f| wanted(f.name())) {
        let params = FamilyParams { extent: plan.extent, ..family.default_params() };
        let made = ls::generate(family, &params, plan.seed, plan.cases).map_err(failed(family.name()))?;
        out.extend(made.into_iter().map(|case| Case { group: family.name().to_owned(), case }));
    }
    for family in geom::GeomFamily::ALL.into_iter().filter(|f| wanted(f.name())) {
        let params = FamilyParams { extent: plan.extent, ..family.default_params() };
        let made = geom::generate(family, &params, plan.seed, plan.cases).map_err(failed(family.name()))?;
        if let Some(skipped) = made.skipped_ill_posed().first() {
            return Err(TruthError::Generator(format!("{}/{} is ill-posed", family.name(), skipped.grid_value())));
        }
        for c in made.cases() {
            out.push(Case { group: format!("{}/{}", family.name(), c.grid_value()), case: c.case().clone() });
        }
    }
    for family in stress::StressFamily::ALL.into_iter().filter(|f| wanted(f.name())) {
        let params = stress::StressParams { extent: plan.extent, ..family.default_params() };
        let made = stress::generate(family, &params, plan.seed, plan.cases).map_err(failed(family.name()))?;
        for c in made.cases() {
            out.push(Case { group: format!("{}/{}", family.name(), c.spec().tag()), case: c.case().clone() });
        }
    }
    Ok(out)
}

/// Fits the points of `case` with the kernel and compares the answer with the reference.
pub fn compare(table: &AlgorithmTable, case: &GeneratedCase) -> Result<Answer, TruthError> {
    match ask(table, case)? {
        Ok(answer) => deviations(case.family().aim(), &Reference::of(case), &answer).map(Answer::Compared),
        Err(code) => Ok(Answer::Refused(code)),
    }
}

/// The answer of the kernel, or the code with which the fit refused the points.
fn ask(table: &AlgorithmTable, case: &GeneratedCase) -> Result<Result<CValue, &'static str>, TruthError> {
    let aim = case.family().aim();
    let fit = FITS.iter().find(|f| f.fit().algorithm_id().to_string().split('@').next() == Some(aim));
    let fit = fit.ok_or_else(|| TruthError::NoFit(aim.to_owned()))?;
    let points = case.points().iter().flatten().map(|s| s.parse()).collect::<Result<Vec<f64>, _>>();
    let points = points.map_err(|_| TruthError::Member("point"))?;
    let view = PointsView::new(&points, None).map_err(|_| TruthError::Member("point"))?;
    let seed = fit.seeded().then_some(FIT_SEED);
    let call = call(&fit.fit().algorithm_id(), &view, &FitParams::new(fit.method()), seed).map_err(TruthError::Call)?;
    let answer = match evaluate(table, &call) {
        Ok(result) => fid_canon::parse_with_limits(result.output(), OUTPUT_BYTES, OUTPUT_DEPTH),
        Err(KernelError::Algorithm(why)) => return Ok(Err(why.code)),
        Err(e) => return Err(TruthError::Call(e)),
    };
    answer.map(Ok).map_err(|_| TruthError::Member("answer"))
}

/// Values and uncertainties of the reference outputs, by name.
struct Reference(BTreeMap<String, (f64, f64)>);

impl Reference {
    fn of(case: &GeneratedCase) -> Reference {
        let outputs = &case.record().reference().outputs;
        let pair = |o: &fid_rdl::RefOutput| (o.value_hex.value(), o.test_uncertainty_hex.value());
        Reference(outputs.iter().map(|o| (o.name.clone(), pair(o))).collect())
    }

    fn scalar(&self, name: &'static str) -> Result<(f64, f64), TruthError> {
        self.0.get(name).copied().ok_or(TruthError::Member(name))
    }

    fn vector(&self, name: &'static str) -> Result<(V3, f64), TruthError> {
        let (mut v, mut u) = ([0.0; 3], [0.0; 3]);
        for (k, axis) in ["x", "y", "z"].iter().enumerate() {
            let of = self.0.get(&format!("{name}_{axis}")).ok_or(TruthError::Member(name))?;
            (v[k], u[k]) = *of;
        }
        Ok((v, norm(u)))
    }
}

fn member<'a>(of: &'a CValue, name: &'static str) -> Result<&'a CValue, TruthError> {
    match of {
        CValue::Obj(o) => o.get(name).ok_or(TruthError::Member(name)),
        _ => Err(TruthError::Member(name)),
    }
}

/// A double, which the kernel writes as the 16 hex digits of its bits.
fn number(v: &CValue) -> Option<f64> {
    let CValue::Str(s) = v else { return None };
    (s.len() == 16).then(|| u64::from_str_radix(s, 16).ok().map(f64::from_bits)).flatten()
}

fn scalar(of: &CValue, name: &'static str) -> Result<f64, TruthError> {
    number(member(of, name)?).ok_or(TruthError::Member(name))
}

fn vector(of: &CValue, name: &'static str) -> Result<V3, TruthError> {
    let CValue::Arr(a) = member(of, name)? else { return Err(TruthError::Member(name)) };
    match a.iter().map(number).collect::<Option<Vec<f64>>>().as_deref() {
        Some(&[x, y, z]) => Ok([x, y, z]),
        _ => Err(TruthError::Member(name)),
    }
}

fn deviations(aim: &str, reference: &Reference, answer: &CValue) -> Result<Vec<Deviation>, TruthError> {
    let feature = member(answer, "feature")?;
    let mut out = Vec::new();
    let mut add = |parameter, value: f64, uncertainty| out.push(Deviation { parameter, value, uncertainty });
    let (rms, u) = reference.scalar("rms")?;
    add(Parameter::Rms, (scalar(member(answer, "stats")?, "rms")? - rms).abs(), u);
    let radius = |found: f64| -> Result<(f64, f64), TruthError> {
        let (r, u) = reference.scalar("radius")?;
        Ok(((found - r).abs(), u))
    };
    match aim {
        "fit.line3.ls" | "fit.cylinder.ls" => {
            let ((q, u_q), (dir, u_dir)) = (reference.vector("point")?, reference.vector("dir")?);
            let d = vector(feature, "d")?;
            add(Parameter::Direction, angle(d, dir), u_dir);
            add(Parameter::Position, norm(sub(vector(feature, "p")?, q)), u_q);
            if aim == "fit.cylinder.ls" {
                let (value, u) = radius(scalar(feature, "r")?)?;
                add(Parameter::Radius, value, u);
            }
        }
        "fit.plane.ls" => {
            let ((q, u_q), (normal, u_n)) = (reference.vector("point")?, reference.vector("normal")?);
            add(Parameter::Direction, angle(vector(feature, "n")?, normal), u_n);
            add(Parameter::Position, norm(sub(vector(feature, "p")?, q)), u_q);
        }
        "fit.circle3.ls" | "fit.sphere.ls" => {
            if aim == "fit.circle3.ls" {
                let (normal, u) = reference.vector("normal")?;
                add(Parameter::Direction, angle(vector(feature, "n")?, normal), u);
            }
            let (centre, u) = reference.vector("centre")?;
            add(Parameter::Position, norm(sub(vector(feature, "c")?, centre)), u);
            let (value, u) = radius(scalar(feature, "r")?)?;
            add(Parameter::Radius, value, u);
        }
        "fit.cone.ls" => {
            let ((q, u_q), (dir, u_dir)) = (reference.vector("point")?, reference.vector("dir")?);
            let (apex, d, half) = (vector(feature, "apex")?, vector(feature, "d")?, scalar(feature, "half_angle")?);
            add(Parameter::Direction, turn(d, dir), u_dir);
            add(Parameter::Position, from_axis(q, apex, d), u_q);
            let (want, u) = reference.scalar("half_angle")?;
            add(Parameter::HalfAngle, (half - want).abs(), u);
            // The reference gives the radius at its point of the axis. On the other side of the apex
            // there is no cone, and this is negative.
            let there = dot(sub(q, apex), d) * tan(half).unwrap_or(f64::NAN);
            let (value, u) = radius(there)?;
            add(Parameter::Radius, value, u);
        }
        _ => return Err(TruthError::NoFit(aim.to_owned())),
    }
    Ok(out)
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: V3) -> f64 {
    sqrt(dot(a, a)).unwrap_or(f64::NAN)
}

/// Angle between two lines.
fn angle(a: V3, b: V3) -> f64 {
    atan2(norm(cross(a, b)), dot(a, b).abs()).unwrap_or(f64::NAN)
}

/// Angle between two directions. Not the arc cosine, which has no value between 0 and 1.5e-8.
fn turn(a: V3, b: V3) -> f64 {
    atan2(norm(cross(a, b)), dot(a, b)).unwrap_or(f64::NAN)
}

/// Distance of `q` from the line through `p` along `d`.
fn from_axis(q: V3, p: V3, d: V3) -> f64 {
    norm(cross(sub(q, p), d)) / norm(d)
}

#[derive(Debug, Default)]
struct Row {
    compared: u32,
    worst: BTreeMap<Parameter, (f64, bool)>,
    refused: BTreeMap<&'static str, u32>,
}

/// The largest deviation of each parameter, by group of cases.
#[derive(Debug)]
pub struct Table {
    limits: Limits,
    rows: BTreeMap<String, Row>,
}

impl Table {
    pub fn new(limits: Limits) -> Table {
        Table { limits, rows: BTreeMap::new() }
    }

    pub fn add(&mut self, group: &str, answer: Answer) {
        let row = self.rows.entry(group.to_owned()).or_default();
        let found = match answer {
            Answer::Refused(code) => return *row.refused.entry(code).or_default() += 1,
            Answer::Compared(found) => found,
        };
        row.compared += 1;
        for d in found {
            let worst = row.worst.entry(d.parameter).or_insert((0.0, true));
            // So that a NaN shows and stays.
            if d.value > worst.0 || d.value.is_nan() {
                worst.0 = d.value;
            }
            worst.1 &= self.limits.hold(&d);
        }
    }

    /// Whether every deviation is within its limit.
    pub fn holds(&self) -> bool {
        self.rows.values().flat_map(|r| r.worst.values()).all(|(_, ok)| *ok)
    }
}

impl fmt::Display for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (group, row) in &self.rows {
            write!(f, "{group:30} {:4}", row.compared)?;
            for (parameter, (value, ok)) in &row.worst {
                write!(f, " {}={value:.1e}{}", parameter.name(), if *ok { "" } else { "!" })?;
            }
            for (code, n) in &row.refused {
                write!(f, " {n} refused ({code})")?;
            }
            f.write_str("\n")?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn distances_and_angles() {
        let tilted = [1.0, 1e-12, 0.0];
        assert!((angle([1.0, 0.0, 0.0], tilted) - 1e-12).abs() < 1e-20);
        assert!((angle([-1.0, 0.0, 0.0], tilted) - 1e-12).abs() < 1e-20);
        assert_eq!(angle([0.0, 0.0, 2.0], [0.0, 0.0, -3.0]), 0.0);
        assert_eq!(turn([0.0, 0.0, 2.0], [0.0, 0.0, -3.0]), std::f64::consts::PI);
        assert!((turn([1.0, 0.0, 0.0], tilted) - 1e-12).abs() < 1e-20);
        assert_eq!(angle([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), std::f64::consts::FRAC_PI_2);
        assert_eq!(from_axis([3.0, 4.0, 9.0], [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]), 5.0);
    }

    /// A reference that is wrong by twice the limit is noticed, for every number of every shape.
    #[test]
    fn a_wrong_reference_is_noticed() {
        let table = fid_kernel::table().unwrap();
        let limits = Limits::load().unwrap();
        for family in Family::ALL {
            let case = ls::generate(family, &family.default_params(), 5, 1).unwrap().remove(0);
            let aim = case.family().aim();
            let answer = ask(&table, &case).unwrap().unwrap();
            let within = |r: &Reference| deviations(aim, r, &answer).unwrap().iter().all(|d| limits.hold(d));
            let right = Reference::of(&case);
            assert!(within(&right), "{aim}");
            let shifted = |name: &str, by: f64| {
                let mut wrong = Reference(right.0.clone());
                wrong.0.get_mut(name).unwrap().0 += by;
                !within(&wrong)
            };
            // The generator also writes how far its rounding of the points has moved the optimum.
            let names: Vec<&String> = right.0.keys().filter(|n| !n.contains("_shift")).collect();
            assert!(names.len() >= 5, "{names:?}");
            for name in names {
                let by = if name == "rms" { 2e-9 } else { 2e-8 };
                let Some(axis) = name.strip_prefix("dir_").or(name.strip_prefix("normal_")) else {
                    // Along the axis of a cone a shift shows in the radius only, and so less.
                    let by = if aim == "fit.cone.ls" && name.starts_with("point") { 10.0 * by } else { by };
                    assert!(shifted(name, by), "{aim} {name}");
                    continue;
                };
                // A component changes the direction only as far as the direction is across it.
                let whole = if name.starts_with("dir_") { "dir" } else { "normal" };
                let along = right.0[&format!("{whole}_{axis}")].0;
                assert!(shifted(name, by / (1.0 - along * along).sqrt()), "{aim} {name}");
            }
        }
    }

    /// The opposite direction is the same line, plane or circle, but another cone. So is the point
    /// that a fit gives for an axis or a plane, moved along it.
    #[test]
    fn a_wrong_answer_is_noticed() {
        let table = fid_kernel::table().unwrap();
        let limits = Limits::load().unwrap();
        for family in Family::ALL {
            let case = ls::generate(family, &family.default_params(), 5, 1).unwrap().remove(0);
            let (aim, reference) = (case.family().aim(), Reference::of(&case));
            let answer = ask(&table, &case).unwrap().unwrap();
            let within = |answer: &CValue| {
                let found = deviations(aim, &reference, answer).unwrap();
                found.iter().all(|d| limits.hold(d))
            };
            let changed = |name: &str, change: &dyn Fn(V3) -> V3| {
                let mut wrong = answer.clone();
                let CValue::Obj(members) = &mut wrong else { return None };
                let Some(CValue::Obj(feature)) = members.get_mut("feature") else { return None };
                let old = vector(&CValue::Obj(feature.clone()), if name == "d" { "d" } else { "p" });
                let new = match (name, old) {
                    ("d" | "p", Ok(old)) => change(old),
                    ("apex", _) => change(vector(&CValue::Obj(feature.clone()), "apex").ok()?),
                    ("n", _) => change(vector(&CValue::Obj(feature.clone()), "n").ok()?),
                    _ => return None,
                };
                let bits = |x: f64| CValue::Str(format!("{:016x}", x.to_bits()));
                feature.insert(name.to_owned(), CValue::Arr(new.map(bits).to_vec()));
                Some(within(&wrong))
            };
            assert!(within(&answer), "{aim}");
            let opposite = |v: V3| v.map(|x| -x);
            let cone = aim == "fit.cone.ls";
            assert_eq!(changed("d", &opposite).unwrap_or(true), !cone, "{aim}");
            assert!(changed("n", &opposite).unwrap_or(true), "{aim}");
            // 1 mm along the axis, or across the normal.
            let feature = member(&answer, "feature").unwrap();
            let along = vector(feature, "d").or_else(|_| {
                vector(feature, "n").map(|n| cross(n, if n[0].abs() < 0.5 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }))
            });
            let Ok(along) = along else { continue };
            let moved = |v: V3| [0, 1, 2].map(|k| v[k] + 1e-3 * along[k]);
            assert!(!changed("p", &moved).unwrap_or(false), "{aim}");
            // The apex mirrored at the reference point.
            if cone {
                let (q, _) = reference.vector("point").unwrap();
                assert_eq!(changed("apex", &|a| [0, 1, 2].map(|k| 2.0 * q[k] - a[k])), Some(false));
            }
        }
    }

    #[test]
    fn the_table_keeps_the_worst() {
        let d = |value| Deviation { parameter: Parameter::Radius, value, uncertainty: 0.0 };
        let mut table = Table::new(Limits::load().unwrap());
        table.add("a", Answer::Compared(vec![d(2e-9)]));
        table.add("a", Answer::Compared(vec![d(1e-9)]));
        table.add("a", Answer::Refused("too_few_points"));
        assert!(table.holds());
        assert_eq!(table.to_string(), format!("{:30} {:4} radius=2.0e-9 1 refused (too_few_points)\n", "a", 2));
        table.add("b", Answer::Compared(vec![d(2e-8)]));
        table.add("b", Answer::Compared(vec![d(1e-9)]));
        assert!(!table.holds() && table.to_string().ends_with(" radius=2.0e-8!\n"), "{table}");
        let mut nan = Table::new(Limits::load().unwrap());
        nan.add("c", Answer::Compared(vec![d(f64::NAN), d(1.0)]));
        assert!(!nan.holds() && nan.to_string().contains("radius=NaN!"), "{nan}");
    }

    #[test]
    fn limits_include_the_uncertainty_and_refuse_a_nan() {
        let limits = Limits::load().unwrap();
        for wrong in ["", "rms = 1", &format!("{LIMITS}x = 1"), &LIMITS.replace("rms = ", "rms = -")] {
            assert_eq!(Limits::parse(wrong), Err(TruthError::Member("limit")), "{wrong}");
        }
        let rms = |value, uncertainty| limits.hold(&Deviation { parameter: Parameter::Rms, value, uncertainty });
        assert!(rms(1e-9, 0.0) && rms(0.5e-9, 0.5e-9));
        assert!(!rms(1.000_001e-9, 0.0) && !rms(0.6e-9, 0.5e-9) && !rms(f64::NAN, 0.0));
        let at = |parameter| Deviation { parameter, value: 1e-8, uncertainty: 0.0 };
        assert!(Parameter::ALL.iter().all(|p| limits.hold(&at(*p)) == (*p != Parameter::Rms)));
    }
}
