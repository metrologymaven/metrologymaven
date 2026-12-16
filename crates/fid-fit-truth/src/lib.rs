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
    /// Distance of a centre from the reference, or of a plane or an axis from the reference point.
    Position,
    Radius,
    /// Angle between the two lines, without their sense.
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
    pub fn load() -> Result<Limits, TruthError> {
        let mut limits = BTreeMap::new();
        for line in LIMITS.lines().filter(|l| !l.starts_with('#')) {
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

    /// Whether deviation and uncertainty of the reference are together within the limit. Never for
    /// a NaN.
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
    /// Test uncertainty of the reference, for a vector the norm of its components'.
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

/// The cases of all least-squares families, in a fixed order.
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
            add(Parameter::Position, from_axis(q, vector(feature, "p")?, d), u_q);
            if aim == "fit.cylinder.ls" {
                let (value, u) = radius(scalar(feature, "r")?)?;
                add(Parameter::Radius, value, u);
            }
        }
        "fit.plane.ls" => {
            let ((q, u_q), (normal, u_n)) = (reference.vector("point")?, reference.vector("normal")?);
            let n = vector(feature, "n")?;
            add(Parameter::Direction, angle(n, normal), u_n);
            add(Parameter::Position, dot(sub(q, vector(feature, "p")?), n).abs(), u_q);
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
            add(Parameter::Direction, angle(d, dir), u_dir);
            add(Parameter::Position, from_axis(q, apex, d), u_q);
            let (want, u) = reference.scalar("half_angle")?;
            add(Parameter::HalfAngle, (half - want).abs(), u);
            // The reference gives the radius at its point of the axis.
            let there = dot(sub(q, apex), d).abs() * tan(half).unwrap_or(f64::NAN);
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

/// Angle between two lines. Not the arc cosine, which cannot tell angles below 1e-8 apart.
fn angle(a: V3, b: V3) -> f64 {
    atan2(norm(cross(a, b)), dot(a, b).abs()).unwrap_or(f64::NAN)
}

/// Distance of `q` from the line through `p` along `d`.
fn from_axis(q: V3, p: V3, d: V3) -> f64 {
    norm(cross(sub(q, p), d)) / norm(d)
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
        assert_eq!(angle([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), std::f64::consts::FRAC_PI_2);
        assert_eq!(from_axis([3.0, 4.0, 9.0], [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]), 5.0);
    }

    /// A reference that is wrong by twice the limit is noticed, for every output of every shape.
    /// Of a vector it is enough that one component is: the axis can be shifted along itself.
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
            let mut noticed: BTreeMap<&str, bool> = BTreeMap::new();
            // The generator also writes how far its rounding of the points has moved the optimum.
            for name in right.0.keys().filter(|n| !n.contains("_shift")) {
                let mut wrong = Reference(right.0.clone());
                wrong.0.get_mut(name).unwrap().0 += if name == "rms" { 2e-9 } else { 2e-8 };
                let of = name.trim_end_matches("_x").trim_end_matches("_y").trim_end_matches("_z");
                *noticed.entry(of).or_default() |= !within(&wrong);
            }
            assert!(noticed.len() >= 3 && noticed.values().all(|n| *n), "{aim}: {noticed:?}");
        }
    }

    #[test]
    fn limits_include_the_uncertainty_and_refuse_a_nan() {
        let limits = Limits::load().unwrap();
        let rms = |value, uncertainty| limits.hold(&Deviation { parameter: Parameter::Rms, value, uncertainty });
        assert!(rms(1e-9, 0.0) && rms(0.5e-9, 0.5e-9));
        assert!(!rms(1.000_001e-9, 0.0) && !rms(0.6e-9, 0.5e-9) && !rms(f64::NAN, 0.0));
        let at = |parameter| Deviation { parameter, value: 1e-8, uncertainty: 0.0 };
        assert!(Parameter::ALL.iter().all(|p| limits.hold(&at(*p)) == (*p != Parameter::Rms)));
    }
}
