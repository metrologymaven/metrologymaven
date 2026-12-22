//! Alignments whose solution is known exactly: 3-2-1, reference points and point pairs
//! (`UNC.ORS.ALN.EXACT`).
//!
//! A case starts from a transform that is chosen, and from nominal points. The measured points are
//! the nominal ones moved back by it, so moving them by the solution gives the nominal points again.
//! The points are rounded to 16 digits, as a file has to have them, and the solution is computed
//! again for the rounded points. That is the expected transform. It differs from the chosen one by
//! about the rounding.
//!
//! The input of a case (`ors-align-input/v1`) has the points and, for each, the directions in which
//! it is held:
//!
//! | Command | What fixes the transform |
//! |---|---|
//! | `align.run_321@1` | the plane through three points becomes Z = 0, with the normal by the order of the points along +Z; the line through two points becomes Y = 0, with its direction, seen along Z, along +X; one point gets X = 0 |
//! | `align.run_321_iterative@1` | three points are held along Z, two along Y, one along X |
//! | `align.run_rps@1` | the first point is held along X, Y and Z, the second along Y and Z, the third along Z |
//! | `align.run_rps_vector@1` | each of six points is held along its own direction |
//! | `align.run_point_pairs@1` | the smallest sum of squared distances of all pairs |
//!
//! **A start.** Points that are held in one direction only can fit in more than one pose, for example
//! with the part turned over. The iterative commands get a start near the solution that is meant,
//! and the expected transform is the solution next to it.
//!
//! **A free direction.** In the cases tagged `unlocked_offset` the measured points are up to 1 mm away
//! from the nominal ones, but only in directions in which they are not held. The expected transform
//! is the same as without that. A solver that looks at these directions gets another one.

use crate::rigid::{add, dot, norm, scale, solve, Equation, Rigid, SolveError, V3};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_num::rng::Cursor;
use fid_ors::check::check_suite;
use fid_ors::suite::{OrsError, Suite};
use fid_rdl::{input_path, record_path, HexF64, RdlDataset, RdlError};
use fid_rdl_gen::make::{read_file, write_files, MakeError};
use fid_rdl_gen::{
    finalize_rdl_datasets, geometry_rng, hp_uniform, round16, Hp, HpError, OracleResultFile, XCheckError,
    MAX_ORACLE_FILE_BYTES,
};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

/// The seed of the published cases, `ALN1`.
pub const SEED: u64 = 0x414C_4E31;
/// Version of this generator. It changes with every change of what it writes.
pub const GENERATOR_VERSION: &str = "1.0.0";
/// The generator in the records.
pub const GENERATOR_ID: &str = "fid-ors-gen.aln-exact";
/// The handle of the suite.
pub const SUITE: (&str, &str) = ("ors-aln", "0.1.0");
/// The program that solves every case again.
pub const ORACLE_ID: &str = "ors-oracle.align-decimal";
const ORACLE_CODE: &[u8] = include_bytes!("../../../tools/rdl/align_oracle.py");
/// Tolerance of every component, in m or rad.
pub const TOLERANCE: f64 = 1e-9;
/// Largest difference between the chosen and the expected transform, in m or rad.
pub const MAX_SHIFT: &str = "1e-12";
/// Largest difference between the expected transform and that of the oracle, in m or rad.
pub const MAX_DEVIATION: &str = "1e-50";
/// `schema` of an input.
pub const INPUT_SCHEMA: &str = "ors-align-input/v1";
/// Digits of a reference value, and those that are claimed.
const DIGITS: (usize, f64) = (55, 50.0);

/// Why there are no cases.
#[derive(Debug)]
pub enum GenError {
    Number(HpError),
    /// The equations of a case do not fix the transform.
    Solve {
        case: String,
        error: SolveError,
    },
    /// The expected transform is not the chosen one.
    NotExact {
        case: String,
    },
    Record(RdlError),
    /// The oracle disagrees, has no result for a case, or its file is invalid.
    CrossCheck(XCheckError),
    /// The results are not those of this version of the oracle, or are for other cases.
    OtherOracle,
    /// The oracle agrees within the test uncertainty, but not to [`MAX_DEVIATION`].
    Deviation {
        ids: Vec<String>,
    },
    Suite(OrsError),
    /// The checker of the suites has something to say.
    Findings(Vec<String>),
    Files(MakeError),
    /// A value of this program has no canonical form (a bug).
    Internal,
}

impl fmt::Display for GenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GenError::Number(e) => e.fmt(f),
            GenError::Solve { case, error } => write!(f, "{case}: {error}"),
            GenError::NotExact { case } => write!(f, "{case}: the solution is not the chosen transform"),
            GenError::Record(e) => e.fmt(f),
            GenError::CrossCheck(e) => e.fmt(f),
            GenError::OtherOracle => write!(f, "not the results of {ORACLE_ID} {} for these cases", oracle_version()),
            GenError::Deviation { ids } => write!(f, "differ by more than {MAX_DEVIATION}: [{}]", ids.join(", ")),
            GenError::Suite(e) => e.fmt(f),
            GenError::Findings(list) => write!(f, "the suite is not in order: {}", list.join(", ")),
            GenError::Files(e) => e.fmt(f),
            GenError::Internal => f.write_str("canonical encoding"),
        }
    }
}

impl std::error::Error for GenError {}

impl From<HpError> for GenError {
    fn from(e: HpError) -> Self {
        GenError::Number(e)
    }
}

impl From<RdlError> for GenError {
    fn from(e: RdlError) -> Self {
        GenError::Record(e)
    }
}

impl From<MakeError> for GenError {
    fn from(e: MakeError) -> Self {
        GenError::Files(e)
    }
}

// ------------------------------------------------------------------ what there is

/// The commands that the cases are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aim {
    Classic,
    Iterative,
    Rps,
    Vector,
    Pairs,
}

impl Aim {
    /// All, in the order of the cases.
    pub const ALL: [Aim; 5] = [Aim::Classic, Aim::Iterative, Aim::Rps, Aim::Vector, Aim::Pairs];

    /// The registry command.
    pub fn command(self) -> &'static str {
        match self {
            Aim::Classic => "align.run_321@1",
            Aim::Iterative => "align.run_321_iterative@1",
            Aim::Rps => "align.run_rps@1",
            Aim::Vector => "align.run_rps_vector@1",
            Aim::Pairs => "align.run_point_pairs@1",
        }
    }

    /// `run_321` of `align.run_321@1`.
    fn name(self) -> &'static str {
        self.command().trim_start_matches("align.").trim_end_matches("@1")
    }

    /// Used to check an implementation of transforms as well (REQ-003).
    fn is_transform_reference(self) -> bool {
        matches!(self, Aim::Classic | Aim::Pairs)
    }

    /// Whether the command searches from a start.
    fn has_start(self) -> bool {
        matches!(self, Aim::Iterative | Aim::Rps | Aim::Vector)
    }
}

/// How the chosen transform is drawn, and what is special about the points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pose {
    Generic,
    NearIdentity,
    LargeRotation,
    /// A generic pose, with points that are off in free directions.
    UnlockedOffset,
}

impl Pose {
    fn name(self) -> &'static str {
        match self {
            Pose::Generic => "generic",
            Pose::NearIdentity => "near_identity",
            Pose::LargeRotation => "large_rotation",
            Pose::UnlockedOffset => "unlocked_offset",
        }
    }

    /// The poses for an aim. Point pairs have no free direction.
    fn of(aim: Aim) -> &'static [Pose] {
        let all = &[Pose::Generic, Pose::NearIdentity, Pose::LargeRotation, Pose::UnlockedOffset];
        if aim == Aim::Pairs {
            &all[..3]
        } else {
            all
        }
    }
}

/// A point of a case before it is measured.
struct Nominal {
    group: Option<&'static str>,
    at: V3,
    held: Vec<V3>,
}

/// One case.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    name: String,
    aim: Aim,
    tags: Vec<&'static str>,
    note: String,
    input: Vec<u8>,
    record: RdlDataset,
}

impl Case {
    /// The record, without a cross-check until [`suite_files`] enters it.
    pub fn record(&self) -> &RdlDataset {
        &self.record
    }

    /// The input, `ors-align-input/v1`.
    pub fn input(&self) -> &[u8] {
        &self.input
    }
}

// ------------------------------------------------------------------ numbers

/// The random numbers of a case.
struct Draw(Cursor);

impl Draw {
    /// Uniform between `lo` and `hi`.
    fn between(&mut self, lo: Hp, hi: Hp) -> Hp {
        lo + (hi - lo) * hp_uniform(&mut self.0)
    }

    /// Uniform within `by` of `at`.
    fn near(&mut self, at: [&str; 3], by: [&str; 3]) -> Result<V3, HpError> {
        let mut out = [Hp::ZERO; 3];
        for ((x, at), by) in out.iter_mut().zip(at).zip(by) {
            let (at, by) = (dec(at)?, dec(by)?);
            *x = self.between(at - by, at + by);
        }
        Ok(out)
    }

    /// A direction, uniform on the sphere up to the few that are drawn again.
    fn direction(&mut self) -> Result<V3, HpError> {
        loop {
            let v = [0; 3].map(|_| self.between(-Hp::ONE, Hp::ONE));
            let n = norm(v)?;
            if n <= Hp::ONE && n > dec("0.1")? {
                return Ok([(v[0] / n)?, (v[1] / n)?, (v[2] / n)?]);
            }
        }
    }
}

fn dec(text: &str) -> Result<Hp, HpError> {
    Hp::parse_decimal(text)
}

/// Rounds to 16 digits: the text for the file, and the number that a reader gets from it.
fn rounded(v: V3) -> Result<([String; 3], V3), HpError> {
    let mut text: [String; 3] = Default::default();
    let mut out = [Hp::ZERO; 3];
    for ((x, t), o) in v.iter().zip(&mut text).zip(&mut out) {
        *t = if x.is_zero() { "0".to_owned() } else { round16(x)?.decimal };
        *o = dec(t)?;
    }
    Ok((text, out))
}

fn axis(i: usize) -> V3 {
    let mut v = [Hp::ZERO; 3];
    if let Some(x) = v.get_mut(i) {
        *x = Hp::ONE;
    }
    v
}

const X: usize = 0;
const Y: usize = 1;
const Z: usize = 2;

/// The nominal points of an aim, moved a little by `draw` so that no two cases have the same.
fn nominal_points(aim: Aim, draw: &mut Draw) -> Result<Vec<Nominal>, HpError> {
    let some = ["0.02", "0.02", "0.02"];
    let mut at = |p: [&str; 3], by: [&str; 3]| draw.near(p, by);
    let one = |group, at, held: &[usize]| Nominal { group, at, held: held.iter().map(|&i| axis(i)).collect() };
    Ok(match aim {
        Aim::Classic => {
            let (on_z, on_y, on_x) = (["0.02", "0.02", "0"], ["0.02", "0", "0.02"], ["0", "0.02", "0.02"]);
            vec![
                one(Some("primary"), at(["0.05", "0.05", "0"], on_z)?, &[Z]),
                one(Some("primary"), at(["0.45", "0.08", "0"], on_z)?, &[Z]),
                one(Some("primary"), at(["0.2", "0.35", "0"], on_z)?, &[Z]),
                one(Some("secondary"), at(["0.08", "0", "0.05"], on_y)?, &[Y]),
                one(Some("secondary"), at(["0.42", "0", "0.12"], on_y)?, &[Y]),
                one(Some("tertiary"), at(["0", "0.2", "0.07"], on_x)?, &[X]),
            ]
        }
        Aim::Iterative => vec![
            one(Some("primary"), at(["0.06", "0.05", "0.1"], some)?, &[Z]),
            one(Some("primary"), at(["0.46", "0.09", "0.12"], some)?, &[Z]),
            one(Some("primary"), at(["0.22", "0.36", "0.08"], some)?, &[Z]),
            one(Some("secondary"), at(["0.09", "0.03", "0.05"], some)?, &[Y]),
            one(Some("secondary"), at(["0.41", "0.04", "0.06"], some)?, &[Y]),
            one(Some("tertiary"), at(["0.03", "0.21", "0.07"], some)?, &[X]),
        ],
        Aim::Rps => vec![
            one(None, at(["0.05", "0.06", "0.1"], some)?, &[X, Y, Z]),
            one(None, at(["0.85", "0.1", "0.14"], some)?, &[Y, Z]),
            one(None, at(["0.4", "0.55", "0.08"], some)?, &[Z]),
        ],
        Aim::Vector => {
            let places = [
                (["0.08", "0.07", "0.1"], Z),
                (["0.75", "0.1", "0.13"], Z),
                (["0.35", "0.5", "0.06"], Z),
                (["0.12", "0.02", "0.05"], Y),
                (["0.7", "0.03", "0.07"], Y),
                (["0.02", "0.3", "0.04"], X),
            ];
            let mut out = Vec::new();
            for (place, main) in places {
                let point = at(place, some)?;
                // Up to about 20 degrees away from the axis.
                let tilt = at(["0", "0", "0"], ["0.25", "0.25", "0.25"])?;
                let direction = add(axis(main), tilt);
                let n = norm(direction)?;
                out.push(Nominal { group: None, at: point, held: vec![scale(direction, (Hp::ONE / n)?)] });
            }
            out
        }
        Aim::Pairs => vec![
            one(None, at(["0.05", "0.06", "0.02"], some)?, &[X, Y, Z]),
            one(None, at(["0.6", "0.08", "0.05"], some)?, &[X, Y, Z]),
            one(None, at(["0.3", "0.45", "0.04"], some)?, &[X, Y, Z]),
            one(None, at(["0.25", "0.2", "0.3"], some)?, &[X, Y, Z]),
            one(None, at(["0.5", "0.4", "0.22"], some)?, &[X, Y, Z]),
        ],
    })
}

/// The chosen transform.
fn chosen(pose: Pose, draw: &mut Draw) -> Result<Rigid, HpError> {
    let direction = draw.direction()?;
    let (angle, shift) = match pose {
        Pose::Generic | Pose::UnlockedOffset => (draw.between(dec("0.3")?, dec("2.5")?), "0.8"),
        Pose::NearIdentity => (draw.between(dec("1e-6")?, dec("1e-4")?), "1e-4"),
        Pose::LargeRotation => ((Hp::pi() * dec("170")? / dec("180")?)?, "0.8"),
    };
    Rigid::new(scale(direction, angle), draw.near(["0", "0", "0"], [shift; 3])?)
}

/// Up to 1 mm in each direction in which the point is not held.
fn free_offset(held: &[V3], draw: &mut Draw) -> Result<V3, HpError> {
    let mut v = draw.near(["0", "0", "0"], ["0.001", "0.001", "0.001"])?;
    // The held directions of a point here are one unit vector, or axes, so they are orthogonal.
    for d in held {
        v = add(v, scale(*d, -dot(v, *d)));
    }
    Ok(v)
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn texts(v: &[String]) -> CValue {
    CValue::Arr(v.iter().map(|s| text(s)).collect())
}

fn canonical(v: &CValue) -> Result<Vec<u8>, GenError> {
    to_canonical_bytes(v).map_err(|_| GenError::Internal)
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

fn hex(x: f64) -> Result<CValue, GenError> {
    Ok(CValue::Str(HexF64::from_f64(x).ok_or(GenError::Internal)?.to_wire()))
}

// ------------------------------------------------------------------ one case

const COMPONENTS: [(&str, &str, &str); 6] = [
    ("t_x", "length", "m"),
    ("t_y", "length", "m"),
    ("t_z", "length", "m"),
    ("r_x", "angle", "rad"),
    ("r_y", "angle", "rad"),
    ("r_z", "angle", "rad"),
];

fn six(t: &Rigid) -> Result<[Hp; 6], HpError> {
    let ([a, b, c], [d, e, f]) = (t.translation(), t.rotation()?);
    Ok([a, b, c, d, e, f])
}

fn make(aim: Aim, pose: Pose, seed: u64, stream: u64) -> Result<Case, GenError> {
    let name = format!("{}.{}", aim.name(), pose.name());
    let mut draw = Draw(geometry_rng(seed, stream));
    let truth = chosen(pose, &mut draw)?;
    let mut points = Vec::new();
    let mut equations = Vec::new();
    for (i, p) in nominal_points(aim, &mut draw)?.into_iter().enumerate() {
        let (nominal_text, nominal) = rounded(p.at)?;
        let mut held_text = Vec::new();
        let mut held = Vec::new();
        for d in p.held {
            let (t, d) = rounded(d)?;
            held_text.push(texts(&t));
            held.push(d);
        }
        let target = match pose {
            Pose::UnlockedOffset => add(nominal, free_offset(&held, &mut draw)?),
            Pose::Generic | Pose::NearIdentity | Pose::LargeRotation => nominal,
        };
        let (measured_text, measured) = rounded(truth.undo(target))?;
        equations.extend(held.iter().map(|&direction| Equation { measured, nominal, direction }));
        let mut o = BTreeMap::from([
            ("held".to_owned(), CValue::Arr(held_text)),
            ("label".to_owned(), CValue::Str(format!("P{}", i + 1))),
            ("measured".to_owned(), texts(&measured_text)),
            ("nominal".to_owned(), texts(&nominal_text)),
        ]);
        if let Some(group) = p.group {
            o.insert("group".to_owned(), text(group));
        }
        points.push(CValue::Obj(o));
    }

    // The solution for the points as they are in the file.
    let expected = solve(&equations, truth).map_err(|error| GenError::Solve { case: name.clone(), error })?;
    let (found, wanted) = (six(&expected)?, six(&truth)?);
    let limit = dec(MAX_SHIFT)?;
    let shifts: Vec<Hp> = found.iter().zip(&wanted).map(|(a, b)| (*a - *b).abs()).collect();
    if shifts.iter().any(|s| *s > limit) {
        return Err(GenError::NotExact { case: name });
    }

    let mut input = BTreeMap::from([
        ("command".to_owned(), text(aim.command())),
        ("points".to_owned(), CValue::Arr(points)),
        ("schema".to_owned(), text(INPUT_SCHEMA)),
        ("transform".to_owned(), text("measured_to_nominal")),
        ("unit".to_owned(), text("m")),
    ]);
    if aim == Aim::Classic {
        input.insert("primary_axis".to_owned(), text("+Z"));
        input.insert("secondary_axis".to_owned(), text("+X"));
    }
    if aim.has_start() {
        // Turned by up to 5 degrees about the origin and then shifted by up to 5 mm. The turn moves the
        // points and the translation by up to a few centimetres.
        let turn = scale(draw.direction()?, draw.between(dec("0.02")?, dec("0.08")?));
        let near = truth.then(turn, draw.near(["0", "0", "0"], ["0.005", "0.005", "0.005"])?)?;
        let start = [("rotation_vector", near.rotation()?), ("translation", near.translation())];
        let mut o = BTreeMap::new();
        for (k, v) in start {
            o.insert(k.to_owned(), texts(&rounded(v)?.0));
        }
        input.insert("start".to_owned(), CValue::Obj(o));
    }
    let input = canonical(&CValue::Obj(input))?;

    let mut outputs = Vec::new();
    for (((name, kind, _), value), shift) in COMPONENTS.iter().zip(&found).zip(&shifts) {
        let nearest = value.to_f64();
        // What rounding the points did, and what rounding the value to a binary number does.
        let uncertainty = (shift.to_f64() + (nearest.abs().next_up() - nearest.abs())).next_up();
        outputs.push(obj([
            ("kind", text(kind)),
            ("name", text(name)),
            ("test_uncertainty_hex", hex(uncertainty)?),
            ("value_dec", CValue::Str(value.to_decimal_sig(DIGITS.0)?)),
            ("value_hex", hex(nearest)?),
        ]));
    }
    let method = format!(
        "{} {}: nominal points moved back by a chosen transform and rounded to 16 digits; solution for the rounded points in 256-bit arithmetic",
        aim.name(),
        pose.name()
    );
    let dataset = obj([
        ("aim", CValue::Str(format!("align.{}.exact", aim.name()))),
        ("cross_check", CValue::Arr(Vec::new())),
        (
            "generator",
            obj([
                ("id", text(GENERATOR_ID)),
                ("seed", CValue::Str(seed.to_string())),
                ("version", text(GENERATOR_VERSION)),
            ]),
        ),
        ("id", CValue::Str(format!("rdl:O/align.{}.exact/{}/0001", aim.name(), pose.name()))),
        (
            "inputs",
            CValue::Arr(vec![obj([
                ("digest", text(sha256(&input).as_str())),
                ("role", text("alignment")),
                ("unit", text("m")),
            ])]),
        ),
        ("licence", text("CC-BY-4.0")),
        (
            "provenance",
            obj([
                ("method", CValue::Str(method)),
                ("source", text("Metrology Maven fid-ors-gen, exact alignment cases (UNC.ORS.ALN.EXACT)")),
            ]),
        ),
        ("reference", obj([("outputs", CValue::Arr(outputs)), ("precision_digits", CValue::Num(DIGITS.1))])),
        ("schema", text("rdl-dataset/v1")),
        ("tier", text("O")),
        ("visibility", text("public")),
    ]);
    let mut tags = Vec::new();
    if pose != Pose::Generic {
        tags.push(pose.name());
    }
    if aim.is_transform_reference() {
        tags.push("xfm_reference");
    }
    let note = match (aim.has_start(), pose) {
        (false, Pose::UnlockedOffset) => {
            "The measured points are off by up to 1 mm in the directions in which they are not held. There is only one solution."
        }
        (true, Pose::UnlockedOffset) => {
            "The measured points are off by up to 1 mm in the directions in which they are not held. The solution is the one next to the start."
        }
        (true, _) => "The solution is the one next to the start.",
        (false, _) => "There is only one solution.",
    };
    Ok(Case { name, aim, tags, note: note.to_owned(), input, record: RdlDataset::from_value(&dataset)? })
}

/// All cases for a seed.
pub fn generate(seed: u64) -> Result<Vec<Case>, GenError> {
    let mut out = Vec::new();
    for (i, aim) in (0_u64..).zip(Aim::ALL) {
        for (j, pose) in (0_u64..).zip(Pose::of(aim)) {
            out.push(make(aim, *pose, seed, 16 * i + j)?);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ files

/// Writes the records and inputs for the oracle, `tools/rdl/align_oracle.py`.
pub fn write_draft(dir: &Path, cases: &[Case]) -> Result<(), GenError> {
    let mut files = BTreeMap::new();
    for case in cases {
        files.insert(record_path(&case.record.digest()), case.record.canonical_bytes()?);
        files.insert(input_path(&sha256(&case.input)), case.input.clone());
    }
    Ok(write_files(dir, files.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())))?)
}

/// The version of the oracle: the start of the digest of its code.
pub fn oracle_version() -> String {
    sha256(ORACLE_CODE).as_str().trim_start_matches("sha256:").chars().take(32).collect()
}

fn case_document(case: &Case, record: &RdlDataset) -> Result<CValue, GenError> {
    let (mut expected, mut tolerance) = (Vec::new(), Vec::new());
    for ((name, _, unit), output) in COMPONENTS.iter().zip(&record.reference().outputs) {
        let row = |value: CValue| obj([("name", text(name)), ("unit", text(unit)), ("value_hex", value)]);
        expected.push(row(CValue::Str(output.value_hex.to_wire())));
        tolerance.push(row(hex(TOLERANCE)?));
    }
    let mut o = BTreeMap::from([
        ("acceptance_tolerance".to_owned(), CValue::Arr(tolerance)),
        ("basis".to_owned(), text("closed_form_math")),
        ("case".to_owned(), CValue::Str(format!("ors:aln/{}", case.name))),
        ("citations".to_owned(), text("none")),
        ("dataset".to_owned(), record.to_value()),
        ("dialect".to_owned(), text("none")),
        ("expected".to_owned(), CValue::Arr(expected)),
        ("note".to_owned(), text(&case.note)),
        (
            "review".to_owned(),
            obj([
                ("authors", CValue::Arr(vec![text("fid-ors-gen")])),
                ("reviewers", CValue::Arr(Vec::new())),
                ("status", text("draft")),
            ]),
        ),
        ("schema".to_owned(), text("ors-case/v1")),
    ]);
    if !case.tags.is_empty() {
        o.insert("tags".to_owned(), CValue::Arr(case.tags.iter().map(|t| text(t)).collect()));
    }
    Ok(CValue::Obj(o))
}

/// The files of the suite: the cases with the results of the oracle in `oracle` entered, the inputs,
/// and `suite.json`, by path. The suite has passed `check_suite` without a finding.
pub fn suite_files(cases: &[Case], oracle: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, GenError> {
    let oracle = OracleResultFile::from_json(oracle).map_err(GenError::CrossCheck)?;
    let mut records: Vec<RdlDataset> = cases.iter().map(|c| c.record.clone()).collect();
    let known = |d: &Digest| records.iter().any(|r| r.digest() == *d);
    if oracle.oracle_id != ORACLE_ID || oracle.oracle_version != oracle_version() || !oracle.entries.keys().all(known) {
        return Err(GenError::OtherOracle);
    }
    let checks = finalize_rdl_datasets(&mut records, &oracle, true).map_err(GenError::CrossCheck)?;
    let limit = dec(MAX_DEVIATION)?;
    let mut ids = Vec::new();
    for (record, check) in records.iter().zip(&checks) {
        let deviation = check.max_dev_decimal.as_deref().ok_or(GenError::Internal)?;
        if dec(deviation)? > limit {
            ids.push(record.id().to_owned());
        }
    }
    if !ids.is_empty() {
        return Err(GenError::Deviation { ids });
    }

    let mut files = BTreeMap::new();
    let mut documents = BTreeMap::new();
    for (case, record) in cases.iter().zip(&records) {
        let document = case_document(case, record)?;
        files.insert(format!("cases/{}.json", case.name), canonical(&document)?);
        files.insert(input_path(&sha256(&case.input)), case.input.clone());
        documents.insert(format!("ors:aln/{}", case.name), document);
    }
    // No case cites a row of a decision table, so the suite is pinned to one without rows.
    let no_rows =
        obj([("rows", CValue::Arr(Vec::new())), ("schema", text("fid.dmt-table/1")), ("version", text("0.0.0"))]);
    let manifest = obj([
        ("cases", CValue::Arr(documents.keys().map(|id| text(id)).collect())),
        (
            "changelog",
            CValue::Arr(vec![obj([
                ("cases", CValue::Arr(Vec::new())),
                ("reason", text("First cases: alignments with an exact solution.")),
                ("version", text(SUITE.1)),
            ])]),
        ),
        ("dmt_digest", text(sha256(&canonical(&no_rows)?).as_str())),
        ("licence", text("CC-BY-4.0")),
        ("name", text(SUITE.0)),
        ("schema", text("ors-suite/v1")),
        ("version", text(SUITE.1)),
    ]);
    let documents: Vec<CValue> = documents.into_values().collect();
    let suite = Suite::from_values(&manifest, &documents).map_err(GenError::Suite)?;
    let report = check_suite(&suite, None, None).map_err(GenError::Suite)?;
    if !report.passed() {
        let one =
            |f: &fid_ors::check::Finding| format!("{} {} {}", f.case_id.as_deref().unwrap_or("suite"), f.code, f.field);
        return Err(GenError::Findings(report.findings.iter().map(one).collect()));
    }
    files.insert("suite.json".to_owned(), canonical(&manifest)?);
    Ok(files)
}

/// Writes the suite to `dir`, which must be empty or missing. `suite.json` is written last, so a
/// directory without it is not complete.
pub fn write_suite(dir: &Path, cases: &[Case], oracle: &Path) -> Result<usize, GenError> {
    let files = suite_files(cases, &read_file(oracle, MAX_ORACLE_FILE_BYTES)?)?;
    write_files(dir, files.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())))?;
    Ok(cases.len())
}
