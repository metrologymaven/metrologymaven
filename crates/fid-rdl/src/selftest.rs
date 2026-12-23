//! The self-test (`UNC.RDL.AST`): does this kernel still compute what the reference data says?
//!
//! `rdl.run_selftest@1` (W2) runs the cases of a release, or of a selection of it, and records what
//! came out. The kernel is reached through [`SelfTestKernel`], the releases through
//! [`ReleaseFiles`]; the host gives both. Every file is checked against its digest before it is
//! used.
//!
//! **A case** passes only if every output passes, and an output passes only if
//! `|d| + U_d <= MPE`: the deviation from the reference, plus the uncertainty of the reference, is
//! within the limit for its kind. The left side is rounded up and compared with the decimal limit
//! exactly, so rounding never lets a case pass. The run passes only if every case does. A case whose
//! aim the kernel does not have is `not_applicable`: it is counted on its own and is not a pass.
//!
//! **Stated refusals** `rdl-refusals@1` ([`STATED_REFUSALS`]) are cases that a version of a fit is
//! specified to refuse, each with the exact reason. If it refuses such a case with that reason, the
//! case is `refused_as_stated`: neither passed nor failed, and counted on its own. Every other refusal
//! fails. An answer to such a case is the error [`ANSWERED`], however good it is, because then the fit
//! has lost the check that makes it refuse. A run with stated refusals has the outcome
//! `passed_except_stated_refusals` and not `passed`.
//!
//! **The deviations** ([`deviations`]) are those of the geometry and not of its description:
//!
//! | Output | Deviation | Limit |
//! |---|---|---|
//! | `centre` | distance of the points | position |
//! | `point` of a line, cylinder or cone | distance of the computed point from the reference axis | position |
//! | `point` of a plane | distance of the computed point from the reference plane | position |
//! | `radius` | difference; for a cone, of the radii at the reference point | position |
//! | `dir`, `normal` | angle of the lines, without sign | orientation |
//! | `dir` of a cone | angle with sign: it points from the apex into the cone | orientation |
//! | `half_angle` | difference | orientation |
//! | `rms` | difference | form |
//!
//! `U_d` of a vector is the root of the sum of squares of its components.
//!
//! **The limits** `rdl-mpe@1` ([`MPE_TABLE`]) are 0.01 µm for position, 0.01 µrad for orientation
//! and 0.001 µm for form: a tenth of the default limits of TraCIM [unverified].
//!
//! The record names the kernel by the digest of its release manifest. A build that is no release
//! has none, and its record says so (`null`): it shows what was computed, not by which release.

use crate::points::{parse_points, MAX_POINTS_BYTES};
use crate::record::{RdlDataset, RefOutput, Unit, MAX_RECORD_BYTES};
use crate::release::{check_input, input_path, parse_selection, record_path, RdlRelease, RELEASE_FILE};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_num::f::{atan2, sqrt, tan};
use fid_num::kdec::{cmp, Decimal};
use fid_registry::{fid_command, fid_commands, FidSchema};
use fid_types::Digest;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// `rdl.run_selftest@1`.
pub const RUN_SELFTEST: &str = "rdl.run_selftest@1";
/// The limits of [`Limit`].
pub const MPE_TABLE: &str = "rdl-mpe@1";
/// `schema` of a run record.
pub const RECORD_SCHEMA: &str = "rdl-selftest-run/v2";
/// Version of [`STATED_REFUSALS`].
pub const REFUSALS_TABLE: &str = "rdl-refusals@2";
/// A case that a fit is specified to refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatedRefusal {
    /// The data set.
    pub id: &'static str,
    /// The version of the fit. Another version is judged without this.
    pub version: &'static str,
    /// The exact reason.
    pub reason: &'static str,
}

const fn uncovered(id: &'static str) -> StatedRefusal {
    StatedRefusal { id, version: "1.0.0", reason: "insufficient_coverage" }
}

/// The stated refusals. The fits of circle and sphere refuse points on less than 20 degrees with their
/// default parameters, because such a result would be unreliable (`KRN.MAN.VAL.TRUTH`). That of the cylinder refuses 5
/// degrees: with the form of a real part so short an arc lies on cylinders of very different radii (`KRN.ENV.MCC.CYL`,
/// since version 2 of this table). They are kept here and not in a release, because they are about the fits and not about the data.
pub const STATED_REFUSALS: [StatedRefusal; 5] = [
    uncovered("rdl:G/fit.circle3.ls/seed20261222-cov10/0001"),
    uncovered("rdl:G/fit.circle3.ls/seed20261222-cov5/0001"),
    StatedRefusal { id: "rdl:G/fit.cylinder.ls/seed20261222-cov5/0001", version: "1.0.0", reason: "axis_ambiguous" },
    uncovered("rdl:G/fit.sphere.ls/seed20261222-cov10/0001"),
    uncovered("rdl:G/fit.sphere.ls/seed20261222-cov5/0001"),
];

/// The error of a case that a version of a fit answers although it is stated to refuse it.
pub const ANSWERED: &str = "answered_although_a_refusal_is_stated";

/// Whether it is stated that version `version` of the fit refuses the case `id` with the code `code` of
/// the kernel, whose last part is the reason.
pub fn refusal_is_stated(id: &str, version: &str, code: &str) -> bool {
    let reason = code.rsplit(": ").next();
    STATED_REFUSALS.iter().any(|s| s.id == id && s.version == version && Some(s.reason) == reason)
}

/// Whether it is stated that version `version` of the fit refuses the case `id`, for whatever reason.
fn must_refuse(id: &str, version: &str) -> bool {
    STATED_REFUSALS.iter().any(|s| s.id == id && s.version == version)
}

/// Most cases of one run.
pub const MAX_CASES: usize = 10_000;

type Vec3 = [f64; 3];

// ------------------------------------------------------------------ limits and errors

/// The kinds of limit of `rdl-mpe@1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// Position and radius, in m.
    Position,
    /// Orientation, in rad.
    Orientation,
    /// Form, in m.
    Form,
}

impl Limit {
    /// The limit as a decimal.
    pub fn text(self) -> &'static str {
        match self {
            Limit::Position | Limit::Orientation => "1e-8",
            Limit::Form => "1e-9",
        }
    }
}

/// Why there is no run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfTestError {
    /// The host has no release of this name.
    ReleaseNotFound,
    /// A file of the release is missing or not the one the release names.
    ReleaseInvalid(String),
    /// The selection cannot be read, is empty or names a case the release does not have.
    SubsetInvalid(String),
    /// The limits are not a table of this program.
    UnknownMpeTable,
    /// The run was stopped. There is no record of a part of it.
    Cancelled,
    /// The journal did not take the record.
    Journal(String),
    /// A broken invariant (a bug).
    Internal(&'static str),
}

impl SelfTestError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            SelfTestError::ReleaseNotFound => "release_not_found",
            SelfTestError::ReleaseInvalid(_) => "release_invalid",
            SelfTestError::SubsetInvalid(_) => "subset_invalid",
            SelfTestError::UnknownMpeTable => "unknown_mpe_table",
            SelfTestError::Cancelled => "cancelled",
            SelfTestError::Journal(_) => "journal_failed",
            SelfTestError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for SelfTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SelfTestError::ReleaseInvalid(x) | SelfTestError::SubsetInvalid(x) | SelfTestError::Journal(x) => {
                write!(f, "{}: {x}", self.code())
            }
            SelfTestError::Internal(x) => write!(f, "{}: {x}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for SelfTestError {}

// ------------------------------------------------------------------ what the host gives

/// The files of one release: [`RELEASE_FILE`], `records/` and `inputs/`.
pub trait ReleaseFiles {
    /// The bytes of the file at `path`, at most `limit` of them (more is an error).
    fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, String>;
}

/// What the kernel answers to a case.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// It has no algorithm for the aim.
    NotProvided,
    /// It could not compute the case. The code of the kernel.
    Refused(String),
    /// The output: `{"feature": {...}, "stats": {...}}`, each number as the 16 hex digits of its bits.
    Output(CValue),
}

/// The kernel under test.
pub trait SelfTestKernel {
    /// Digest of its release manifest. `None` for a build that is no release.
    fn manifest_digest(&self) -> Option<Digest>;
    /// Digest of its artifact, if it runs as one.
    fn artifact_digest(&self) -> Option<Digest>;
    /// Runs the algorithm of `aim` (`fit.<feature>.ls`) with its default parameters on points in m.
    fn evaluate(&self, aim: &str, points: &[Vec3]) -> Result<Answer, String>;
    /// The version of the algorithm of `aim`.
    fn version(&self, aim: &str) -> String;
    /// Whether the run shall stop. It is asked before each case.
    fn cancelled(&self) -> bool {
        false
    }
}

// ------------------------------------------------------------------ comparison

/// The computed or the reference value of an output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    /// A number.
    Scalar(f64),
    /// A point or a direction.
    Vector(Vec3),
}

/// The values of a fit by name.
pub type Values = BTreeMap<String, Value>;

/// Where the output of the kernel for each aim has the values the references name. The point of a
/// cone is its apex.
fn paths(aim: &str) -> Option<&'static [(&'static str, &'static str)]> {
    Some(match aim {
        "fit.line3.ls" => &[("point", "feature.p"), ("dir", "feature.d"), ("rms", "stats.rms")],
        "fit.plane.ls" => &[("point", "feature.p"), ("normal", "feature.n"), ("rms", "stats.rms")],
        "fit.circle3.ls" => {
            &[("centre", "feature.c"), ("normal", "feature.n"), ("radius", "feature.r"), ("rms", "stats.rms")]
        }
        "fit.sphere.ls" => &[("centre", "feature.c"), ("radius", "feature.r"), ("rms", "stats.rms")],
        "fit.cylinder.ls" => {
            &[("point", "feature.p"), ("dir", "feature.d"), ("radius", "feature.r"), ("rms", "stats.rms")]
        }
        "fit.cone.ls" => &[
            ("point", "feature.apex"),
            ("dir", "feature.d"),
            ("half_angle", "feature.half_angle"),
            ("rms", "stats.rms"),
        ],
        _ => return None,
    })
}

fn number(v: &CValue) -> Option<f64> {
    let CValue::Str(s) = v else { return None };
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    Some(f64::from_bits(u64::from_str_radix(s, 16).ok()?)).filter(|x| x.is_finite())
}

/// The values of `output` that the references of `aim` name.
pub fn values_of(aim: &str, output: &CValue) -> Option<Values> {
    let at = |path: &str| {
        let v = path.split('.').try_fold(output, |v, k| match v {
            CValue::Obj(o) => o.get(k),
            _ => None,
        })?;
        match v {
            CValue::Arr(a) => match a.iter().map(number).collect::<Option<Vec<_>>>()?.as_slice() {
                [x, y, z] => Some(Value::Vector([*x, *y, *z])),
                _ => None,
            },
            v => number(v).map(Value::Scalar),
        }
    };
    paths(aim)?.iter().map(|(name, path)| Some(((*name).to_owned(), at(path)?))).collect()
}

/// The reference values of a record with their uncertainties: `dir_x`, `dir_y` and `dir_z` become
/// `dir`. The `*_shift` outputs say how far noise moved the feature and are no reference.
fn reference_of(outputs: &[RefOutput]) -> Option<BTreeMap<String, (Value, f64)>> {
    let of: BTreeMap<&str, (f64, f64)> = outputs
        .iter()
        .filter(|o| !o.name.contains("_shift"))
        .map(|o| (o.name.as_str(), (o.value_hex.value(), o.test_uncertainty_hex.value())))
        .collect();
    let mut out = BTreeMap::new();
    for (name, (value, u)) in &of {
        let Some(base) = ["_x", "_y", "_z"].iter().find_map(|end| name.strip_suffix(end)) else {
            out.insert((*name).to_owned(), (Value::Scalar(*value), *u));
            continue;
        };
        let part = |end: &str| of.get(format!("{base}{end}").as_str());
        let ((x, ux), (y, uy), (z, uz)) = (part("_x")?, part("_y")?, part("_z")?);
        out.insert(base.to_owned(), (Value::Vector([*x, *y, *z]), sqrt(ux * ux + uy * uy + uz * uz).ok()?));
    }
    Some(out)
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    let ([a, b, c], [x, y, z]) = (a, b);
    a * x + b * y + c * z
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    let ([a, b, c], [x, y, z]) = (a, b);
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

fn minus(a: Vec3, b: Vec3) -> Vec3 {
    let ([a, b, c], [x, y, z]) = (a, b);
    [a - x, b - y, c - z]
}

fn length(a: Vec3) -> Option<f64> {
    sqrt(dot(a, a)).ok()
}

/// The angle of two directions; without sign, that of the lines.
fn angle(a: Vec3, b: Vec3, signed: bool) -> Option<f64> {
    let c = dot(a, b);
    atan2(length(cross(a, b))?, if signed { c } else { c.abs() }).ok()
}

/// One compared output: its name, the deviation and the kind of its limit.
pub type Deviation = (&'static str, f64, Limit);

/// The deviations of the computed values from the reference values of `aim`, in the order of the
/// names of [`paths`] (see the module docs). `None`: a value that the comparison needs is missing.
pub fn deviations(aim: &str, computed: &Values, reference: &Values) -> Option<Vec<Deviation>> {
    let scalar = |v: &Values, k: &str| match v.get(k) {
        Some(Value::Scalar(x)) => Some(*x),
        _ => None,
    };
    let vector = |v: &Values, k: &str| match v.get(k) {
        Some(Value::Vector(x)) => Some(*x),
        _ => None,
    };
    let is_cone = aim == "fit.cone.ls";
    let mut names: Vec<&'static str> = paths(aim)?.iter().map(|(name, _)| *name).collect();
    if is_cone {
        names.push("radius");
    }
    // A reference for something that is not compared would look checked.
    if reference.keys().any(|k| !names.contains(&k.as_str())) {
        return None;
    }
    let mut out = Vec::new();
    for name in names {
        out.push(match name {
            "centre" => (name, length(minus(vector(computed, name)?, vector(reference, name)?))?, Limit::Position),
            "point" => {
                let off = minus(vector(computed, name)?, vector(reference, name)?);
                let d = match vector(reference, "normal") {
                    Some(n) => dot(off, n).abs() / length(n)?,
                    None => {
                        let axis = vector(reference, "dir")?;
                        length(cross(off, axis))? / length(axis)?
                    }
                };
                (name, d, Limit::Position)
            }
            "dir" | "normal" => {
                (name, angle(vector(computed, name)?, vector(reference, name)?, is_cone)?, Limit::Orientation)
            }
            "half_angle" => (name, (scalar(computed, name)? - scalar(reference, name)?).abs(), Limit::Orientation),
            "radius" if is_cone => {
                let along = minus(vector(reference, "point")?, vector(computed, "point")?);
                let d = vector(computed, "dir")?;
                let r = dot(along, d) / length(d)? * tan(scalar(computed, "half_angle")?).ok()?;
                (name, (r - scalar(reference, name)?).abs(), Limit::Position)
            }
            "rms" => (name, (scalar(computed, name)? - scalar(reference, name)?).abs(), Limit::Form),
            _ => (name, (scalar(computed, name)? - scalar(reference, name)?).abs(), Limit::Position),
        });
    }
    Some(out)
}

// ------------------------------------------------------------------ the record

/// One output of a case.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputResult {
    /// The output.
    pub name: &'static str,
    /// `|d| + U_d`, rounded up.
    pub total: f64,
    /// The limit.
    pub limit: Limit,
    /// Whether the total is within it.
    pub pass: bool,
}

/// The verdict of a case.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Every output passes.
    Passed,
    /// An output does not.
    Failed,
    /// The kernel has no algorithm for the aim, or this test no comparison.
    NotApplicable,
    /// The kernel refused it for the reason that is stated for it. Neither a pass nor a failure.
    RefusedAsStated(String),
    /// There is no result to compare. This fails the run.
    Error(String),
}

/// One case.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseResult {
    /// The dataset ID.
    pub id: String,
    /// Its outputs.
    pub outputs: Vec<OutputResult>,
    /// The verdict.
    pub verdict: Verdict,
}

/// What a record says in words that names no kernel manifest, in its member [`KERNEL_NOTE`]. A digest that is missing
/// tells a person nothing.
pub const NOT_RELEASED: &str = "no released version was tested: this record names no kernel manifest";
/// The member of a record for [`NOT_RELEASED`]. A record that names a manifest does not have it.
pub const KERNEL_NOTE: &str = "kernel_note";

/// `record` with [`NOT_RELEASED`] if it names no manifest.
pub fn noted(mut record: CValue, manifest: Option<&Digest>) -> CValue {
    if let (CValue::Obj(o), None) = (&mut record, manifest) {
        o.insert(KERNEL_NOTE.to_owned(), text(NOT_RELEASED));
    }
    record
}

/// The record of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    /// The release.
    pub release: String,
    /// Digest of its members, or of the members that were selected.
    pub set_digest: Digest,
    /// Whether only a selection was run.
    pub subset: bool,
    /// Digest of the release manifest of the kernel.
    pub kernel_manifest_digest: Option<Digest>,
    /// Digest of the artifact of the kernel.
    pub artifact_digest: Option<Digest>,
    /// The cases, by ID.
    pub cases: Vec<CaseResult>,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

impl RunRecord {
    fn count(&self, of: fn(&Verdict) -> bool) -> u64 {
        self.cases.iter().filter(|c| of(&c.verdict)).count() as u64
    }

    /// The cases that passed.
    pub fn passed_cases(&self) -> u64 {
        self.count(|v| *v == Verdict::Passed)
    }

    /// The cases that failed, with those without a result.
    pub fn failed_cases(&self) -> u64 {
        self.count(|v| matches!(v, Verdict::Failed | Verdict::Error(_)))
    }

    /// The cases the kernel has no algorithm for.
    pub fn not_applicable_cases(&self) -> u64 {
        self.count(|v| *v == Verdict::NotApplicable)
    }

    /// The cases that the kernel refused as stated.
    pub fn refused_as_stated_cases(&self) -> u64 {
        self.count(|v| matches!(v, Verdict::RefusedAsStated(_)))
    }

    /// The outcome of the run: `failed` with any case that failed, else `incomplete` with any that the
    /// kernel has no algorithm for or if none passed, else `passed_except_stated_refusals`, or `passed` if every case did.
    pub fn outcome(&self) -> &'static str {
        if self.failed_cases() > 0 {
            "failed"
        } else if self.not_applicable_cases() > 0 || self.passed_cases() == 0 {
            "incomplete"
        } else if self.refused_as_stated_cases() > 0 {
            "passed_except_stated_refusals"
        } else {
            "passed"
        }
    }

    /// Whether every case passed. A stated refusal is no pass.
    pub fn passed(&self) -> bool {
        self.cases.iter().all(|c| c.verdict == Verdict::Passed)
    }

    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let digest = |d: &Option<Digest>| d.as_ref().map_or(CValue::Null, |d| text(d.as_str()));
        let hex = |x: f64| text(&format!("0x{:016x}", x.to_bits()));
        let num = |n: u64| CValue::Num(n as f64);
        let cases = self.cases.iter().map(|c| {
            let outputs = c.outputs.iter().map(|o| {
                obj([
                    ("abs_d_plus_ud_hex", hex(o.total)),
                    ("mpe", text(o.limit.text())),
                    ("name", text(o.name)),
                    ("pass", CValue::Bool(o.pass)),
                ])
            });
            let (verdict, detail) = match &c.verdict {
                Verdict::Passed => ("passed", None),
                Verdict::Failed => ("failed", None),
                Verdict::NotApplicable => ("not_applicable", None),
                Verdict::RefusedAsStated(e) => ("refused_as_stated", Some(e)),
                Verdict::Error(e) => ("error", Some(e)),
            };
            let mut o = BTreeMap::from([
                ("id".to_owned(), text(&c.id)),
                ("outputs".to_owned(), CValue::Arr(outputs.collect())),
                ("verdict".to_owned(), text(verdict)),
            ]);
            if let Some(d) = detail {
                o.insert("detail".to_owned(), text(d));
            }
            CValue::Obj(o)
        });
        let record = obj([
            ("artifact_digest", digest(&self.artifact_digest)),
            ("cases", CValue::Arr(cases.collect())),
            ("kernel_manifest_digest", digest(&self.kernel_manifest_digest)),
            ("mpe_table", text(MPE_TABLE)),
            ("outcome", text(self.outcome())),
            ("passed", CValue::Bool(self.passed())),
            ("refusals_table", text(REFUSALS_TABLE)),
            ("release", text(&self.release)),
            ("schema", text(RECORD_SCHEMA)),
            ("set_digest", text(self.set_digest.as_str())),
            ("subset", CValue::Bool(self.subset)),
            (
                "summary",
                obj([
                    ("failed", num(self.failed_cases())),
                    ("not_applicable", num(self.not_applicable_cases())),
                    ("passed", num(self.passed_cases())),
                    ("refused_as_stated", num(self.refused_as_stated_cases())),
                ]),
            ),
        ]);
        noted(record, self.kernel_manifest_digest.as_ref())
    }

    /// Canonical JSON bytes: what the journal holds.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, SelfTestError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| SelfTestError::Internal("no canonical form"))
    }

    /// SHA-256 of the canonical bytes.
    pub fn digest(&self) -> Result<Digest, SelfTestError> {
        Ok(Digest::from_bytes(digest_bytes(&self.to_canonical_bytes()?).0))
    }
}

// ------------------------------------------------------------------ the run

/// A length in the unit of the record as metres, rounded once. `None` for an angle.
fn metres(x: f64, unit: Unit) -> Option<f64> {
    match unit {
        Unit::M => Some(x),
        Unit::Mm => Some(x / 1e3),
        Unit::Um => Some(x / 1e6),
        Unit::Rad | Unit::Deg => None,
    }
}

/// Runs one case. `points` reads the one input of the record.
fn run_case(
    kernel: &dyn SelfTestKernel,
    record: &RdlDataset,
    points: impl FnOnce(&str) -> Result<Vec<u8>, SelfTestError>,
) -> Result<CaseResult, SelfTestError> {
    let id = record.id().to_owned();
    let without = |verdict| Ok(CaseResult { id: record.id().to_owned(), outputs: Vec::new(), verdict });
    let error = |e: &str| Verdict::Error(e.to_owned());
    if paths(record.aim()).is_none() {
        return without(Verdict::NotApplicable);
    }
    let [input] = record.inputs() else { return without(error("inputs")) };
    if input.role != "points" {
        return without(error("inputs"));
    }
    let bytes = points(&input_path(&input.digest))?;
    let invalid = |e: String| SelfTestError::ReleaseInvalid(format!("{id}: {e}"));
    check_input(input, &bytes).map_err(|e| invalid(e.to_string()))?;
    let raw = parse_points(&bytes).map_err(|e| invalid(e.to_string()))?;
    let si: Option<Vec<Vec3>> = raw
        .iter()
        .map(|[x, y, z]| Some([metres(*x, input.unit)?, metres(*y, input.unit)?, metres(*z, input.unit)?]))
        .collect();
    let Some(si) = si else { return without(error("input_unit")) };
    let output = match kernel.evaluate(record.aim(), &si) {
        Ok(Answer::NotProvided) => return without(Verdict::NotApplicable),
        Ok(Answer::Refused(code)) if refusal_is_stated(&id, &kernel.version(record.aim()), &code) => {
            return without(Verdict::RefusedAsStated(code))
        }
        Ok(Answer::Refused(code)) => return without(Verdict::Error(code)),
        Err(e) => return without(Verdict::Error(e)),
        Ok(Answer::Output(_)) if must_refuse(&id, &kernel.version(record.aim())) => return without(error(ANSWERED)),
        Ok(Answer::Output(output)) => output,
    };
    let Some(reference) = reference_of(&record.reference().outputs) else { return without(error("reference")) };
    let Some(computed) = values_of(record.aim(), &output) else { return without(error("kernel_output")) };
    let expected = reference.iter().map(|(k, (v, _))| (k.clone(), *v)).collect();
    let Some(deviations) = deviations(record.aim(), &computed, &expected) else { return without(error("comparison")) };
    let mut outputs = Vec::with_capacity(deviations.len());
    for (name, d, limit) in deviations {
        let Some((_, u)) = reference.get(name) else { return without(error("reference")) };
        let total = if d == 0.0 && *u == 0.0 { 0.0 } else { (d + u).next_up() };
        let mpe = Decimal::parse(limit.text()).map_err(|_| SelfTestError::Internal("limit"))?;
        // A deviation that is no number passes nothing.
        let pass = cmp(total, &mpe).is_ok_and(|o| o != Ordering::Greater);
        outputs.push(OutputResult { name, total, limit, pass });
    }
    let verdict = if outputs.iter().all(|o| o.pass) { Verdict::Passed } else { Verdict::Failed };
    Ok(CaseResult { id, outputs, verdict })
}

/// Reads and checks a release.
pub fn open_release(name: &str, files: &dyn ReleaseFiles) -> Result<RdlRelease, SelfTestError> {
    let invalid = SelfTestError::ReleaseInvalid;
    let bytes = files.read(RELEASE_FILE, crate::release::MAX_RELEASE_BYTES).map_err(invalid)?;
    let release = RdlRelease::from_json(&bytes).map_err(|e| invalid(e.to_string()))?;
    if release.name() != name {
        return Err(invalid("the release has another name".to_owned()));
    }
    Ok(release)
}

/// The record of the member `id`, checked against its digest.
pub fn open_member(
    release: &RdlRelease,
    files: &dyn ReleaseFiles,
    id: &str,
    digest: &Digest,
) -> Result<RdlDataset, SelfTestError> {
    let invalid = |e: String| SelfTestError::ReleaseInvalid(format!("{id}: {e}"));
    let bytes = files.read(&record_path(digest), MAX_RECORD_BYTES).map_err(invalid)?;
    release.open_record(id, &bytes).map_err(|e| invalid(e.to_string()))
}

/// Runs the cases of the release `name`, or those the selection names (one ID a line).
pub fn run(
    kernel: &dyn SelfTestKernel,
    name: &str,
    files: &dyn ReleaseFiles,
    selection: Option<&[u8]>,
) -> Result<RunRecord, SelfTestError> {
    let release = open_release(name, files)?;
    let chosen: Option<BTreeSet<String>> = match selection {
        None => None,
        Some(bytes) => {
            let bad = |e: &str| SelfTestError::SubsetInvalid(e.to_owned());
            let ids: BTreeSet<String> = parse_selection(bytes).map_err(|e| bad(&e.to_string()))?.into_iter().collect();
            if ids.is_empty() {
                return Err(bad("no case is selected"));
            }
            let members: BTreeSet<&str> = release.members().map(|(id, _)| id).collect();
            if let Some(other) = ids.iter().find(|id| !members.contains(id.as_str())) {
                return Err(bad(&format!("the release has no case {other}")));
            }
            Some(ids)
        }
    };
    let mut members: Vec<(&str, &Digest)> =
        release.members().filter(|(id, _)| chosen.as_ref().is_none_or(|c| c.contains(*id))).collect();
    members.sort_unstable();
    if members.len() > MAX_CASES {
        return Err(SelfTestError::SubsetInvalid(format!("more than {MAX_CASES} cases")));
    }
    let mut cases = Vec::with_capacity(members.len());
    for (id, digest) in &members {
        if kernel.cancelled() {
            return Err(SelfTestError::Cancelled);
        }
        let record = open_member(&release, files, id, digest)?;
        cases.push(run_case(kernel, &record, |path| {
            files.read(path, MAX_POINTS_BYTES).map_err(|e| SelfTestError::ReleaseInvalid(format!("{id}: {e}")))
        })?);
    }
    let set_digest = match chosen {
        None => *release.suite_digest(),
        Some(_) => {
            let rows = members.iter().map(|(id, d)| obj([("digest", text(d.as_str())), ("id", text(id))]));
            let bytes = to_canonical_bytes(&CValue::Arr(rows.collect()))
                .map_err(|_| SelfTestError::Internal("no canonical form"))?;
            Digest::from_bytes(digest_bytes(&bytes).0)
        }
    };
    Ok(RunRecord {
        release: name.to_owned(),
        set_digest,
        subset: selection.is_some(),
        kernel_manifest_digest: kernel.manifest_digest(),
        artifact_digest: kernel.artifact_digest(),
        cases,
    })
}

// ------------------------------------------------------------------ the command

/// Commits the record of a run. `Err` means that nothing was committed.
pub trait SelfTestJournal {
    /// Commits one event.
    fn commit(&mut self, record: &RunRecord) -> Result<(), String>;
}

/// What the command gets.
pub struct SelfTestCtx<'a> {
    /// The kernel under test.
    pub kernel: &'a dyn SelfTestKernel,
    /// The files of the release the call names, if the host has it.
    pub release: Option<&'a dyn ReleaseFiles>,
    /// The content of the selection the call names.
    pub selection: Option<Vec<u8>>,
    /// The journal seam.
    pub journal: &'a mut dyn SelfTestJournal,
    /// The call is a dry run of the bus.
    pub dry_run: bool,
}

/// Parameters of `rdl.run_selftest@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct SelfTestParams {
    #[fid(
        description = "The release of reference data, for example rdl-release-1.0.0. Without it, the one that comes with the program.",
        min_length = 1,
        max_length = 128
    )]
    pub release: Option<String>,
    #[fid(description = "A text file with the IDs of the cases to run, one a line. Without it, all.", path_like, extensions = ["txt"])]
    pub subset: Option<String>,
    #[fid(description = "The table of limits. Without it, rdl-mpe@1.", min_length = 1, max_length = 64)]
    pub mpe_table: Option<String>,
}

/// Result of `rdl.run_selftest@1`: the run record.
#[derive(Debug, Clone, PartialEq)]
pub struct SelfTestResult(pub RunRecord);

impl FidSchema for SelfTestResult {
    fn schema() -> CValue {
        obj([
            ("description", text("The run record, rdl-selftest-run/v2: the kernel, the release, the limits and per case |d| + U_d of each output with its limit and verdict. outcome is passed, passed_except_stated_refusals, incomplete or failed.")),
            ("type", text("object")),
        ])
    }
}

#[fid_command(
    id = "rdl.run_selftest",
    major = 1,
    title = "Run self-test",
    description = "Checks the fits of this program against reference data: every case of a release is computed again and compared with its reference. A case passes if the deviation plus the uncertainty of the reference is within a tenth of the usual test limits. A case that a fit is specified to refuse is counted on its own, neither as passed nor as failed. The journal keeps the record with the digests of the kernel and of the data.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D1,
    idempotency = None,
    fs_effect = ReadRoot,
    undo = NotUndoable,
    preconditions = [],
    effects = [RUN_SELFTEST],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn run_selftest(ctx: &mut SelfTestCtx<'_>, params: SelfTestParams) -> Result<SelfTestResult, SelfTestError> {
    if params.mpe_table.is_some_and(|t| t != MPE_TABLE) {
        return Err(SelfTestError::UnknownMpeTable);
    }
    let name = params.release.ok_or(SelfTestError::ReleaseNotFound)?;
    let files = ctx.release.ok_or(SelfTestError::ReleaseNotFound)?;
    let record = run(ctx.kernel, &name, files, ctx.selection.as_deref())?;
    if !ctx.dry_run {
        ctx.journal.commit(&record).map_err(SelfTestError::Journal)?;
    }
    Ok(SelfTestResult(record))
}

fid_commands![run_selftest];

/// Exact replay of a recorded run: the same cases again, and the same bytes.
pub fn replay(
    recorded: &[u8],
    kernel: &dyn SelfTestKernel,
    name: &str,
    files: &dyn ReleaseFiles,
    selection: Option<&[u8]>,
) -> fid_replay::ReplayOutcome {
    use fid_replay::ReplayOutcome::{Divergent, Identical, NotReplayable};
    match run(kernel, name, files, selection).and_then(|r| r.to_canonical_bytes()) {
        Ok(bytes) if bytes == recorded => Identical,
        Ok(_) => Divergent,
        Err(_) => NotReplayable,
    }
}

// ------------------------------------------------------------------ the set that comes along

/// Name of the release this crate carries. It is a candidate: no maintainer has frozen it.
pub const BUILTIN_RELEASE: &str = "rdl-release-0.0.0-candidate.1";
const BUILTIN: &[u8] = include_bytes!("../builtin/selftest.json");

/// The files of [`BUILTIN_RELEASE`]: twelve least-squares fits of planes, spheres and cylinders,
/// made by the project's generator and agreed on by its independent oracle.
#[derive(Debug, Clone)]
pub struct Builtin(BTreeMap<String, CValue>);

impl Builtin {
    /// Unpacks the files. Their digests are checked when they are used.
    pub fn open() -> Result<Builtin, SelfTestError> {
        match fid_canon::parse_with_limits(BUILTIN, BUILTIN.len(), 2) {
            Ok(CValue::Obj(files)) => Ok(Builtin(files)),
            _ => Err(SelfTestError::Internal("built-in release")),
        }
    }
}

impl ReleaseFiles for Builtin {
    fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        match self.0.get(path) {
            Some(CValue::Str(s)) if s.len() <= limit => Ok(s.as_bytes().to_vec()),
            Some(CValue::Str(_)) => Err(format!("{path} is too large")),
            _ => Err(format!("{path} is missing")),
        }
    }
}
