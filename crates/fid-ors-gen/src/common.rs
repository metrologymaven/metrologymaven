//! What the families of alignment cases share: numbers, records, cases and the files of a suite.

use crate::rigid::{norm, Rigid, SolveError, V3};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_num::rng::Cursor;
use fid_ors::check::check_suite;
use fid_ors::suite::{OrsError, Suite};
use fid_rdl::{input_path, record_path, HexF64, RdlDataset, RdlError};
use fid_rdl_gen::make::{write_files, MakeError};
use fid_rdl_gen::{finalize_rdl_datasets, hp_uniform, round16, Hp, HpError, OracleResultFile, XCheckError};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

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
    /// A case does not have a property that its construction has to give it.
    Construction {
        case: String,
        what: &'static str,
    },
    Record(RdlError),
    /// The oracle disagrees, has no result for a case, or its file is invalid.
    CrossCheck(XCheckError),
    /// The results are not those of this version of the oracle, or are for other cases.
    OtherOracle,
    /// The oracle agrees within the test uncertainty, but not as closely as it has to.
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
            GenError::Construction { case, what } => write!(f, "{case}: {what}"),
            GenError::Record(e) => e.fmt(f),
            GenError::CrossCheck(e) => e.fmt(f),
            GenError::OtherOracle => f.write_str("not the results of this version of the oracle for these cases"),
            GenError::Deviation { ids } => write!(f, "too far from the results of the oracle: [{}]", ids.join(", ")),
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

// ------------------------------------------------------------------ numbers

/// The random numbers of a case.
pub(crate) struct Draw(pub(crate) Cursor);

impl Draw {
    /// Uniform between `lo` and `hi`.
    pub(crate) fn between(&mut self, lo: Hp, hi: Hp) -> Hp {
        lo + (hi - lo) * hp_uniform(&mut self.0)
    }

    /// Uniform within `by` of `at`.
    pub(crate) fn near(&mut self, at: [&str; 3], by: [&str; 3]) -> Result<V3, HpError> {
        let mut out = [Hp::ZERO; 3];
        for ((x, at), by) in out.iter_mut().zip(at).zip(by) {
            let (at, by) = (dec(at)?, dec(by)?);
            *x = self.between(at - by, at + by);
        }
        Ok(out)
    }

    /// A direction, uniform on the sphere up to the few that are drawn again.
    pub(crate) fn direction(&mut self) -> Result<V3, HpError> {
        loop {
            let v = [0; 3].map(|_| self.between(-Hp::ONE, Hp::ONE));
            let n = norm(v)?;
            if n <= Hp::ONE && n > dec("0.1")? {
                return Ok([(v[0] / n)?, (v[1] / n)?, (v[2] / n)?]);
            }
        }
    }
}

pub(crate) fn dec(text: &str) -> Result<Hp, HpError> {
    Hp::parse_decimal(text)
}

/// Rounds to 16 digits: the text for the file, and the number that a reader gets from it.
pub(crate) fn rounded1(x: Hp) -> Result<(String, Hp), HpError> {
    let text = if x.is_zero() { "0".to_owned() } else { round16(&x)?.decimal };
    let number = dec(&text)?;
    Ok((text, number))
}

/// [`rounded1`] for a vector.
pub(crate) fn rounded(v: V3) -> Result<([String; 3], V3), HpError> {
    let mut text: [String; 3] = Default::default();
    let mut out = [Hp::ZERO; 3];
    for ((x, t), o) in v.iter().zip(&mut text).zip(&mut out) {
        (*t, *o) = rounded1(*x)?;
    }
    Ok((text, out))
}

pub(crate) fn axis(i: usize) -> V3 {
    let mut v = [Hp::ZERO; 3];
    if let Some(x) = v.get_mut(i) {
        *x = Hp::ONE;
    }
    v
}

// ------------------------------------------------------------------ JSON

pub(crate) fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

pub(crate) fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub(crate) fn texts(v: &[String]) -> CValue {
    CValue::Arr(v.iter().map(|s| text(s)).collect())
}

pub(crate) fn canonical(v: &CValue) -> Result<Vec<u8>, GenError> {
    to_canonical_bytes(v).map_err(|_| GenError::Internal)
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

fn hex(x: f64) -> Result<CValue, GenError> {
    Ok(CValue::Str(HexF64::from_f64(x).ok_or(GenError::Internal)?.to_wire()))
}

/// A transform near the solution, for a command that searches from a start.
pub(crate) fn start_near(truth: &Rigid, draw: &mut Draw, turn: [&str; 2], shift: &str) -> Result<CValue, HpError> {
    let turn = crate::rigid::scale(draw.direction()?, draw.between(dec(turn[0])?, dec(turn[1])?));
    let near = truth.then(turn, draw.near(["0", "0", "0"], [shift; 3])?)?;
    let mut o = BTreeMap::new();
    for (k, v) in [("rotation_vector", near.rotation()?), ("translation", near.translation())] {
        o.insert(k.to_owned(), texts(&rounded(v)?.0));
    }
    Ok(CValue::Obj(o))
}

// ------------------------------------------------------------------ one case

/// One component of an expected result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Component {
    pub name: &'static str,
    pub kind: &'static str,
    pub unit: &'static str,
    /// The tolerance of a case for it, in `unit`.
    pub tolerance: f64,
}

/// The translation and the rotation vector of a transform, all with the same tolerance.
pub(crate) const fn transform_components(tolerance: f64) -> [Component; 6] {
    const fn one(name: &'static str, kind: &'static str, unit: &'static str, tolerance: f64) -> Component {
        Component { name, kind, unit, tolerance }
    }
    [
        one("t_x", "length", "m", tolerance),
        one("t_y", "length", "m", tolerance),
        one("t_z", "length", "m", tolerance),
        one("r_x", "angle", "rad", tolerance),
        one("r_y", "angle", "rad", tolerance),
        one("r_z", "angle", "rad", tolerance),
    ]
}

pub(crate) fn six(t: &Rigid) -> Result<[Hp; 6], HpError> {
    let ([a, b, c], [d, e, f]) = (t.translation(), t.rotation()?);
    Ok([a, b, c, d, e, f])
}

/// One case.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    pub(crate) name: String,
    pub(crate) tags: Vec<&'static str>,
    pub(crate) note: String,
    pub(crate) input: Vec<u8>,
    pub(crate) components: Vec<Component>,
    pub(crate) record: RdlDataset,
}

impl Case {
    /// `run_321.generic`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The record, without a cross-check until [`suite_files`] enters it.
    pub fn record(&self) -> &RdlDataset {
        &self.record
    }

    /// The input of the command.
    pub fn input(&self) -> &[u8] {
        &self.input
    }
}

/// What the record of a case says besides its numbers.
pub(crate) struct Origin<'a> {
    /// `align.run_321.exact`.
    pub aim: &'a str,
    /// `generic`.
    pub case: &'a str,
    pub generator: (&'a str, &'a str),
    pub seed: u64,
    pub method: String,
    pub source: &'a str,
}

/// The record of a case. `values` are, for each component, the expected value and how far it is from
/// the one that was chosen, which is what rounding the points did.
pub(crate) fn record(
    origin: &Origin<'_>,
    input: &[u8],
    components: &[Component],
    values: &[(Hp, Hp)],
) -> Result<RdlDataset, GenError> {
    let mut outputs = Vec::new();
    for (component, (value, shift)) in components.iter().zip(values) {
        let nearest = value.to_f64();
        // And what rounding the value to a binary number does.
        let uncertainty = if value.is_zero() && shift.is_zero() {
            // A value that is 0 because it is locked.
            0.0
        } else {
            (shift.to_f64() + (nearest.abs().next_up() - nearest.abs())).next_up()
        };
        outputs.push(obj([
            ("kind", text(component.kind)),
            ("name", text(component.name)),
            ("test_uncertainty_hex", hex(uncertainty)?),
            ("value_dec", CValue::Str(value.to_decimal_sig(DIGITS.0)?)),
            ("value_hex", hex(nearest)?),
        ]));
    }
    let dataset = obj([
        ("aim", text(origin.aim)),
        ("cross_check", CValue::Arr(Vec::new())),
        (
            "generator",
            obj([
                ("id", text(origin.generator.0)),
                ("seed", CValue::Str(origin.seed.to_string())),
                ("version", text(origin.generator.1)),
            ]),
        ),
        ("id", CValue::Str(format!("rdl:O/{}/{}/0001", origin.aim, origin.case))),
        (
            "inputs",
            CValue::Arr(vec![obj([
                ("digest", text(sha256(input).as_str())),
                ("role", text("alignment")),
                ("unit", text("m")),
            ])]),
        ),
        ("licence", text("CC-BY-4.0")),
        ("provenance", obj([("method", text(&origin.method)), ("source", text(origin.source))])),
        ("reference", obj([("outputs", CValue::Arr(outputs)), ("precision_digits", CValue::Num(DIGITS.1))])),
        ("schema", text("rdl-dataset/v1")),
        ("tier", text("O")),
        ("visibility", text("public")),
    ]);
    Ok(RdlDataset::from_value(&dataset)?)
}

// ------------------------------------------------------------------ files

/// Writes the records and inputs for the oracle.
pub fn write_draft(dir: &Path, cases: &[Case]) -> Result<(), GenError> {
    let mut files = BTreeMap::new();
    for case in cases {
        files.insert(record_path(&case.record.digest()), case.record.canonical_bytes()?);
        files.insert(input_path(&sha256(&case.input)), case.input.clone());
    }
    Ok(write_files(dir, files.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())))?)
}

fn case_document(case: &Case, record: &RdlDataset) -> Result<CValue, GenError> {
    let (mut expected, mut tolerance) = (Vec::new(), Vec::new());
    for (component, output) in case.components.iter().zip(&record.reference().outputs) {
        let row =
            |value: CValue| obj([("name", text(component.name)), ("unit", text(component.unit)), ("value_hex", value)]);
        expected.push(row(CValue::Str(output.value_hex.to_wire())));
        tolerance.push(row(hex(component.tolerance)?));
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

/// The program that solves the cases of a family again.
pub(crate) struct Oracle {
    pub id: &'static str,
    /// The files of its code.
    pub code: &'static [&'static [u8]],
    /// Largest difference between the expected value of a component and that of the oracle.
    pub max_deviation: &'static str,
}

impl Oracle {
    /// The start of the digest of its code.
    pub(crate) fn version(&self) -> String {
        sha256(&self.code.concat()).as_str().trim_start_matches("sha256:").chars().take(32).collect()
    }

    /// The records of `cases` with the results of the oracle in `results` entered.
    pub(crate) fn enter(&self, cases: &[Case], results: &[u8]) -> Result<Vec<RdlDataset>, GenError> {
        let results = OracleResultFile::from_json(results).map_err(GenError::CrossCheck)?;
        let mut records: Vec<RdlDataset> = cases.iter().map(|c| c.record.clone()).collect();
        let known = |d: &Digest| records.iter().any(|r| r.digest() == *d);
        if results.oracle_id != self.id
            || results.oracle_version != self.version()
            || !results.entries.keys().all(known)
        {
            return Err(GenError::OtherOracle);
        }
        let checks = finalize_rdl_datasets(&mut records, &results, true).map_err(GenError::CrossCheck)?;
        let limit = dec(self.max_deviation)?;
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
        Ok(records)
    }
}

/// The name of the suite of alignment cases.
pub(crate) const SUITE: &str = "ors-aln";
/// Its versions, each with what it added.
const VERSIONS: [(&str, &str); 3] = [
    ("0.1.0", "First cases: alignments with an exact solution."),
    ("0.2.0", "Best-fit cases, with residuals that do not move the solution."),
    ("0.3.0", "Best-fit cases with locked degrees of freedom or weights."),
];

/// What the inputs mean, for whoever has only the suite. It came with version 0.2.0.
const FORMATS: &str = include_str!("../../../fixtures/ors/aln/FORMATS.md");

/// The files of version `version` of the suite: the cases, their inputs, and `suite.json`, by path.
/// The suite has passed `check_suite` without a finding.
pub(crate) fn suite_files(version: &str, cases: &[(&Case, RdlDataset)]) -> Result<BTreeMap<String, Vec<u8>>, GenError> {
    let mut files = BTreeMap::new();
    let mut documents = BTreeMap::new();
    for (case, record) in cases {
        let document = case_document(case, record)?;
        files.insert(format!("cases/{}.json", case.name), canonical(&document)?);
        files.insert(input_path(&sha256(&case.input)), case.input.clone());
        documents.insert(format!("ors:aln/{}", case.name), document);
    }
    // No case cites a row of a decision table, so the suite is pinned to one without rows.
    let no_rows =
        obj([("rows", CValue::Arr(Vec::new())), ("schema", text("fid.dmt-table/1")), ("version", text("0.0.0"))]);
    let last = VERSIONS.iter().position(|(v, _)| *v == version).ok_or(GenError::Internal)?;
    let entry = |(version, reason): &(&str, &str)| {
        obj([("cases", CValue::Arr(Vec::new())), ("reason", text(reason)), ("version", text(version))])
    };
    let manifest = obj([
        ("cases", CValue::Arr(documents.keys().map(|id| text(id)).collect())),
        ("changelog", CValue::Arr(VERSIONS.iter().take(last + 1).map(entry).collect())),
        ("dmt_digest", text(sha256(&canonical(&no_rows)?).as_str())),
        ("licence", text("CC-BY-4.0")),
        ("name", text(SUITE)),
        ("schema", text("ors-suite/v1")),
        ("version", text(version)),
    ]);
    let documents: Vec<CValue> = documents.into_values().collect();
    let suite = Suite::from_values(&manifest, &documents).map_err(GenError::Suite)?;
    let report = check_suite(&suite, None, None).map_err(GenError::Suite)?;
    if !report.passed() {
        let one =
            |f: &fid_ors::check::Finding| format!("{} {} {}", f.case_id.as_deref().unwrap_or("suite"), f.code, f.field);
        return Err(GenError::Findings(report.findings.iter().map(one).collect()));
    }
    if last > 0 {
        files.insert("FORMATS.md".to_owned(), FORMATS.as_bytes().to_vec());
    }
    files.insert("suite.json".to_owned(), canonical(&manifest)?);
    Ok(files)
}

/// Writes the files of a suite to `dir`, which must be empty or missing. `suite.json` is the last by
/// name and written last, so a directory without it is not complete.
pub(crate) fn write_suite_files(dir: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<(), GenError> {
    Ok(write_files(dir, files.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())))?)
}
