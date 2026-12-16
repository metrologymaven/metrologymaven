//! Case-to-call mapping, versioned pass criteria, artifact execution, representation
//! normalisation and canonical `RunResults` aggregation (spec node `KRN.MAN.VAL.RUN`).
//!
//! - REQ-001: Maps every case in a frozen RDL release to a registered algorithm and runs it
//!   through the artifact runner.
//! - REQ-002: Reads pass criteria exclusively from versioned data files
//!   `criteria/<set>-<version>.toml`; fails with [`ValError::MissingCriteria`] if any set in
//!   the release lacks a criteria file. No criterion threshold appears in Rust source.
//! - REQ-003: Records per `(algorithm, primitive)` passed, failed, not-run counts (with typed
//!   reasons `no_mapping` or `kernel_error{code}`) and worst absolute deviation per parameter.
//! - REQ-004: Normalises representations (direction sign, axis point along axis, plane point
//!   along plane) before measuring deviations, driven by rules in the mapping data.
//! - REQ-005: Deterministic D0 canonical JSON encoding (`val-run-results/v1`), byte-identical
//!   across hosts via `fid-num::f` transcendentals and `fid-canon`.

use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, CanonError};
use fid_kci::kci::Sha256;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::call::{kernel_answer, kernel_call, value_at, Answer};

/// Schema identifier of canonical [`RunResults`] output.
pub const RUN_RESULTS_SCHEMA: &str = "val-run-results/v1";
/// Maximum TOML mapping or criteria file size (1 MiB).
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;
/// Maximum size of a release that has the cases in it (16 MiB).
pub const MAX_RELEASE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum JSON nesting depth for release/output parsing.
pub const MAX_JSON_DEPTH: usize = 32;
/// Maximum stdout bytes accepted from one artifact call (16 MiB).
pub const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

// ------------------------------------------------------------------ errors

/// Typed errors of the validation harness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValError {
    /// A reference set present in the release has no pass-criteria file (REQ-002, AC-3).
    MissingCriteria { set: String },
    /// Mapping file or criteria file is missing, unreadable or malformed.
    MappingInvalid(String),
    /// Release manifest or RDL record is unreadable or malformed.
    ReleaseInvalid(String),
    /// Artifact runner failed to spawn, timed out, wrote stderr, or returned non-protocol output.
    RunnerError(String),
    /// An algorithm in the results has no spec card.
    CardMissing { algorithm: String },
    /// Committed report or evidence files differ from the regenerated ones.
    RegenerationMismatch { paths: Vec<String> },
    /// The report cannot be made from what was given.
    ReportInvalid(String),
    /// A file of the report cannot be read or written.
    Io(String),
    /// Internal canonical encoding error.
    Internal(&'static str),
}

impl ValError {
    pub const fn code(&self) -> &'static str {
        match self {
            ValError::MissingCriteria { .. } => "missing_criteria",
            ValError::MappingInvalid(_) => "mapping_invalid",
            ValError::ReleaseInvalid(_) => "release_invalid",
            ValError::RunnerError(_) => "runner_error",
            ValError::CardMissing { .. } => "card_missing",
            ValError::RegenerationMismatch { .. } => "regeneration_mismatch",
            ValError::ReportInvalid(_) => "report_invalid",
            ValError::Io(_) => "io",
            ValError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for ValError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValError::MissingCriteria { set } => write!(f, "MissingCriteria{{{set}}}"),
            ValError::MappingInvalid(s) => write!(f, "mapping_invalid: {s}"),
            ValError::ReleaseInvalid(s) => write!(f, "release_invalid: {s}"),
            ValError::RunnerError(s) => write!(f, "runner_error: {s}"),
            ValError::CardMissing { algorithm } => write!(f, "CardMissing{{{algorithm}}}"),
            ValError::RegenerationMismatch { paths } => write!(f, "RegenerationMismatch{{{}}}", paths.join(", ")),
            ValError::ReportInvalid(s) => write!(f, "report_invalid: {s}"),
            ValError::Io(s) => write!(f, "io: {s}"),
            ValError::Internal(s) => write!(f, "internal: {s}"),
        }
    }
}

impl std::error::Error for ValError {}

pub(crate) fn read_bounded(
    path: &Path,
    limit: usize,
    err_fn: impl Fn(String) -> ValError,
) -> Result<Vec<u8>, ValError> {
    let f = File::open(path).map_err(|e| err_fn(format!("cannot open {}: {e}", path.display())))?;
    let mut buf = Vec::new();
    let mut limited = f.take((limit as u64).saturating_add(1));
    limited.read_to_end(&mut buf).map_err(|e| err_fn(format!("cannot read {}: {e}", path.display())))?;
    if buf.len() > limit {
        return Err(err_fn(format!("{} exceeds byte limit {limit}", path.display())));
    }
    Ok(buf)
}

fn plus_zero(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

fn abs_f64(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & !(1u64 << 63))
}

// ------------------------------------------------------------------ mapping data

/// Normalisation & comparison rule declared per parameter in the versioned mapping data
/// (REQ-004).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompareRule {
    /// Absolute scalar difference `|actual - reference|` (radius, form, etc.).
    Scalar { param: String },
    /// Angle between two directions in radians, `atan2(|u x v|, u . v)` with KNP-1 functions.
    /// `acos(u . v)` would not do: its smallest value above 0 is 1.5e-8 rad, more than the limit of
    /// 1e-8 rad, and the rounding of the product moves it by several such steps. When
    /// `sign_invariant` is true, uses `|u . v|` so `n` and `-n` have 0 deviation.
    Direction { param: String, sign_invariant: bool },
    /// 3D point Euclidean distance `||p - p_ref||`.
    Point3D { param: String },
    /// Perpendicular distance from actual point to reference line `(point_param, dir_param)`:
    /// invariant to sliding the point along the axis and to flipping `dir`.
    AxisPoint { param: String, dir_param: String },
    /// Normal distance from actual plane point to reference plane `(point_param, normal_param)`:
    /// `|(p - p_ref) · n_ref|`, invariant to sliding in the plane and to flipping `n`.
    PlaneOffset { param: String, normal_param: String },
    /// Difference of two radii of a cone at the reference point `point_param`: the reference is a
    /// radius there, and that of the fit follows from its apex (its value for `point_param`), its
    /// direction `dir_param` from the apex into the cone and its half angle `angle_param`.
    ConeRadius { param: String, point_param: String, dir_param: String, angle_param: String },
}

impl CompareRule {
    pub fn param_name(&self) -> &str {
        match self {
            CompareRule::Scalar { param }
            | CompareRule::Direction { param, .. }
            | CompareRule::Point3D { param }
            | CompareRule::AxisPoint { param, .. }
            | CompareRule::PlaneOffset { param, .. }
            | CompareRule::ConeRadius { param, .. } => param,
        }
    }

    /// The names of the values that the rule needs from the fit.
    fn needs(&self) -> Vec<&str> {
        match self {
            CompareRule::ConeRadius { point_param, dir_param, angle_param, .. } => {
                vec![point_param, dir_param, angle_param]
            }
            other => vec![other.param_name()],
        }
    }
}

/// One row of the versioned case-to-call mapping table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    pub set: String,
    pub primitive: String,
    pub case_type: String,
    pub algorithm: String,
    /// The parameters as the algorithm reads them: canonical JSON, such as `fit-params@1`.
    pub params: String,
    /// The seed of an algorithm that draws random numbers. Others refuse one.
    pub seed: Option<u64>,
    /// Where the output of the algorithm has the values that are compared, by name of the value.
    pub output: BTreeMap<String, String>,
    pub compare_rules: Vec<CompareRule>,
    /// Reference values that are not compared. Every other one needs a rule.
    pub not_compared: BTreeSet<String>,
}

impl Mapping {
    /// Every reference value of the case has to be compared or be named as one that is not, so that
    /// a rule that was forgotten cannot look like a pass.
    fn covers(&self, case: &ReleaseCase) -> Result<(), ValError> {
        let ruled: BTreeSet<&str> = self.compare_rules.iter().map(CompareRule::param_name).collect();
        let extra = case.reference.keys().find(|k| !ruled.contains(k.as_str()) && !self.not_compared.contains(*k));
        match (extra, ruled.into_iter().find(|name| !case.reference.contains_key(*name))) {
            (Some(name), _) => {
                Err(ValError::MappingInvalid(format!("{}: no rule compares '{name}' of the reference", case.case_id)))
            }
            (_, Some(name)) => {
                Err(ValError::ReleaseInvalid(format!("{}: the reference has no '{name}' to compare", case.case_id)))
            }
            _ => Ok(()),
        }
    }
}

/// Versioned table mapping `(set, primitive, case_type)` to the rest of a [`Mapping`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappingTable {
    pub version: String,
    entries: BTreeMap<(String, String, String), Mapping>,
}

impl MappingTable {
    pub fn lookup(&self, set: &str, primitive: &str, case_type: &str) -> Option<&Mapping> {
        self.entries.get(&(set.to_string(), primitive.to_string(), case_type.to_string()))
    }

    /// Whether there is a mapping for any shape of `set`.
    pub fn knows(&self, set: &str) -> bool {
        self.entries.keys().any(|(of, _, _)| of == set)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn toml_str<'a>(t: &'a toml::value::Table, key: &str, ctx: &str) -> Result<&'a str, ValError> {
    t.get(key)
        .and_then(toml::Value::as_str)
        .ok_or_else(|| ValError::MappingInvalid(format!("{ctx}: missing or non-string '{key}'")))
}

/// Refuses members of `t` that nothing reads, such as a misspelt one.
fn only_keys(t: &toml::value::Table, known: &[&str], ctx: &str) -> Result<(), ValError> {
    match t.keys().find(|k| !known.contains(&k.as_str())) {
        Some(key) => Err(ValError::MappingInvalid(format!("{ctx}: unknown key '{key}'"))),
        None => Ok(()),
    }
}

/// Loads a versioned mapping table TOML file (`mappings.toml`).
pub fn load_mapping_table(path: &Path) -> Result<MappingTable, ValError> {
    let raw = read_bounded(path, MAX_CONFIG_BYTES, ValError::MappingInvalid)?;
    let text = core::str::from_utf8(&raw).map_err(|_| ValError::MappingInvalid("mapping file is not UTF-8".into()))?;
    parse_mapping_table(text)
}

/// Parses a versioned mapping table from TOML text.
pub fn parse_mapping_table(toml_text: &str) -> Result<MappingTable, ValError> {
    let root: toml::Value =
        toml::from_str(toml_text).map_err(|e| ValError::MappingInvalid(format!("invalid TOML: {e}")))?;
    let table = root.as_table().ok_or_else(|| ValError::MappingInvalid("root must be a TOML table".into()))?;
    only_keys(table, &["version", "mapping"], "mappings")?;
    let version = toml_str(table, "version", "mappings")?.to_string();
    let arr = table
        .get("mapping")
        .and_then(toml::Value::as_array)
        .ok_or_else(|| ValError::MappingInvalid("missing [[mapping]] array".into()))?;
    let mut entries = BTreeMap::new();
    for (idx, item) in arr.iter().enumerate() {
        let ctx = format!("mapping[{idx}]");
        let mt = item.as_table().ok_or_else(|| ValError::MappingInvalid(format!("{ctx}: expected table")))?;
        let known = ["set", "primitive", "case_type", "algorithm", "params", "seed", "output"];
        only_keys(mt, &[&known[..], &["compare_rules", "not_compared"]].concat(), &ctx)?;
        let set = toml_str(mt, "set", &ctx)?.to_string();
        let primitive = toml_str(mt, "primitive", &ctx)?.to_string();
        let case_type = toml_str(mt, "case_type", &ctx)?.to_string();
        let algorithm = toml_str(mt, "algorithm", &ctx)?.to_string();

        let params = toml_str(mt, "params", &ctx)?.to_string();
        let canonical = parse_with_limits(params.as_bytes(), MAX_CONFIG_BYTES, MAX_JSON_DEPTH)
            .and_then(|v| to_canonical_bytes(&v))
            .is_ok_and(|bytes| bytes == params.as_bytes());
        if !canonical {
            return Err(ValError::MappingInvalid(format!("{ctx}: 'params' is not canonical JSON")));
        }
        let seed = match mt.get("seed") {
            None => None,
            Some(v) => match v.as_integer().and_then(|i| u64::try_from(i).ok()) {
                Some(seed) => Some(seed),
                None => return Err(ValError::MappingInvalid(format!("{ctx}: 'seed' is not a whole number >= 0"))),
            },
        };
        let mut output = BTreeMap::new();
        for (name, path) in mt.get("output").and_then(toml::Value::as_table).into_iter().flatten() {
            let path = path.as_str().filter(|p| !p.is_empty());
            let path = path.ok_or_else(|| ValError::MappingInvalid(format!("{ctx}.output.{name}: expected a path")))?;
            output.insert(name.clone(), path.to_string());
        }

        let rules_arr = mt
            .get("compare_rules")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| ValError::MappingInvalid(format!("{ctx}: missing compare_rules array")))?;
        let mut compare_rules = Vec::with_capacity(rules_arr.len());
        let mut seen_params = BTreeSet::new();
        for (ri, ritem) in rules_arr.iter().enumerate() {
            let rctx = format!("{ctx}.compare_rules[{ri}]");
            let rt = ritem.as_table().ok_or_else(|| ValError::MappingInvalid(format!("{rctx}: expected table")))?;
            let param = toml_str(rt, "param", &rctx)?.to_string();
            if !seen_params.insert(param.clone()) {
                return Err(ValError::MappingInvalid(format!("{rctx}: duplicate compare rule for '{param}'")));
            }
            let kind = toml_str(rt, "kind", &rctx)?;
            let own: &[&str] = match kind {
                "direction" => &["param", "kind", "sign_invariant"],
                "axis_point" => &["param", "kind", "dir_param"],
                "plane_offset" => &["param", "kind", "normal_param"],
                "cone_radius" => &["param", "kind", "point_param", "dir_param", "angle_param"],
                _ => &["param", "kind"],
            };
            only_keys(rt, own, &rctx)?;
            let rule = match kind {
                "scalar" => CompareRule::Scalar { param },
                "direction" => {
                    let sign_invariant = rt.get("sign_invariant").and_then(toml::Value::as_bool);
                    let missing = || ValError::MappingInvalid(format!("{rctx}: 'sign_invariant' is not true or false"));
                    CompareRule::Direction { param, sign_invariant: sign_invariant.ok_or_else(missing)? }
                }
                "point3d" => CompareRule::Point3D { param },
                "axis_point" => {
                    let dir_param = toml_str(rt, "dir_param", &rctx)?.to_string();
                    CompareRule::AxisPoint { param, dir_param }
                }
                "plane_offset" => {
                    let normal_param = toml_str(rt, "normal_param", &rctx)?.to_string();
                    CompareRule::PlaneOffset { param, normal_param }
                }
                "cone_radius" => CompareRule::ConeRadius {
                    param,
                    point_param: toml_str(rt, "point_param", &rctx)?.to_string(),
                    dir_param: toml_str(rt, "dir_param", &rctx)?.to_string(),
                    angle_param: toml_str(rt, "angle_param", &rctx)?.to_string(),
                },
                other => return Err(ValError::MappingInvalid(format!("{rctx}: unknown rule kind '{other}'"))),
            };
            if let Some(name) = rule.needs().into_iter().find(|n| !output.contains_key(*n)) {
                return Err(ValError::MappingInvalid(format!("{rctx}: '{name}' has no path in {ctx}.output")));
            }
            compare_rules.push(rule);
        }

        if compare_rules.is_empty() {
            return Err(ValError::MappingInvalid(format!("{ctx}: no compare rule, so every answer would pass")));
        }
        let mut not_compared = BTreeSet::new();
        if let Some(names) = mt.get("not_compared") {
            let names = names.as_array().map(Vec::as_slice).unwrap_or_default();
            for name in names.iter().map(toml::Value::as_str) {
                match name {
                    Some(name) if !seen_params.contains(name) => not_compared.insert(name.to_string()),
                    _ => return Err(ValError::MappingInvalid(format!("{ctx}: a name in 'not_compared' is wrong"))),
                };
            }
            if not_compared.is_empty() {
                return Err(ValError::MappingInvalid(format!("{ctx}: 'not_compared' is not a list of names")));
            }
        }

        let key = (set.clone(), primitive.clone(), case_type.clone());
        if entries.contains_key(&key) {
            return Err(ValError::MappingInvalid(format!("{ctx}: duplicate mapping for {key:?}")));
        }
        let mapping =
            Mapping { set, primitive, case_type, algorithm, params, seed, output, compare_rules, not_compared };
        entries.insert(key, mapping);
    }
    Ok(MappingTable { version, entries })
}

// ------------------------------------------------------------------ criteria data (REQ-002)

/// Pass criteria for one `(set, version)` loaded from `criteria/<set>-<version>.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct Criteria {
    pub set: String,
    pub version: String,
    pub per_parameter_limits: BTreeMap<String, f64>,
}

/// Collection of loaded criteria files keyed by `(set, version)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CriteriaSet {
    by_set_version: BTreeMap<(String, String), Criteria>,
}

impl CriteriaSet {
    pub fn get(&self, set: &str, version: &str) -> Option<&Criteria> {
        self.by_set_version.get(&(set.to_string(), version.to_string()))
    }

    pub fn insert(&mut self, c: Criteria) -> Result<(), ValError> {
        let key = (c.set.clone(), c.version.clone());
        if self.by_set_version.contains_key(&key) {
            return Err(ValError::MappingInvalid(format!("duplicate criteria for {key:?}")));
        }
        self.by_set_version.insert(key, c);
        Ok(())
    }
}

/// Parses one criteria TOML file (`criteria/<set>-<version>.toml`).
pub fn parse_criteria_toml(toml_text: &str) -> Result<Criteria, ValError> {
    let root: toml::Value =
        toml::from_str(toml_text).map_err(|e| ValError::MappingInvalid(format!("invalid criteria TOML: {e}")))?;
    let tbl = root.as_table().ok_or_else(|| ValError::MappingInvalid("criteria root must be a table".into()))?;
    only_keys(tbl, &["set", "version", "limits"], "criteria")?;
    let set = toml_str(tbl, "set", "criteria")?.to_string();
    let version = toml_str(tbl, "version", "criteria")?.to_string();
    let limits_tbl = tbl
        .get("limits")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| ValError::MappingInvalid("criteria missing [limits] table".into()))?;
    if limits_tbl.is_empty() {
        return Err(ValError::MappingInvalid("criteria [limits] table must not be empty".into()));
    }
    let mut per_parameter_limits = BTreeMap::new();
    for (param, val) in limits_tbl {
        let limit = match val {
            toml::Value::Float(f) => *f,
            toml::Value::Integer(i) => *i as f64,
            _ => return Err(ValError::MappingInvalid(format!("criteria limit '{param}' must be numeric"))),
        };
        if !limit.is_finite() || limit < 0.0 {
            return Err(ValError::MappingInvalid(format!("criteria limit '{param}' must be finite and >= 0")));
        }
        per_parameter_limits.insert(param.clone(), plus_zero(limit));
    }
    Ok(Criteria { set, version, per_parameter_limits })
}

/// Loads all `*.toml` criteria files from `criteria_dir`, verifying each filename matches
/// `<set>-<version>.toml`.
pub fn load_criteria_dir(criteria_dir: &Path) -> Result<CriteriaSet, ValError> {
    let rd = std::fs::read_dir(criteria_dir)
        .map_err(|e| ValError::MappingInvalid(format!("cannot read criteria dir {}: {e}", criteria_dir.display())))?;
    let mut paths = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| ValError::MappingInvalid(format!("dir entry error: {e}")))?;
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) == Some("toml") {
            paths.push(p);
        }
    }
    paths.sort();
    let mut set = CriteriaSet::default();
    for p in paths {
        let raw = read_bounded(&p, MAX_CONFIG_BYTES, ValError::MappingInvalid)?;
        let txt = core::str::from_utf8(&raw)
            .map_err(|_| ValError::MappingInvalid(format!("{} is not UTF-8", p.display())))?;
        let c = parse_criteria_toml(txt)?;
        let expected_name = format!("{}-{}.toml", c.set, c.version);
        let actual_name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if actual_name != expected_name {
            return Err(ValError::MappingInvalid(format!(
                "criteria file {actual_name:?} does not match expected {expected_name:?}"
            )));
        }
        set.insert(c)?;
    }
    Ok(set)
}

// ------------------------------------------------------------------ release & reference values

/// A numeric parameter value (scalar or 3-vector) in reference or artifact output.
#[derive(Debug, Clone, PartialEq)]
pub enum ParamValue {
    Scalar(f64),
    Vec3([f64; 3]),
}

impl ParamValue {
    fn from_cvalue(v: &CValue, ctx: &str) -> Result<ParamValue, ValError> {
        match v {
            CValue::Num(x) if x.is_finite() => Ok(ParamValue::Scalar(plus_zero(*x))),
            CValue::Str(s) => Ok(ParamValue::Scalar(parse_hex_or_dec_f64(s, ctx)?)),
            CValue::Arr(arr) if arr.len() == 3 => {
                let mut out = [0.0; 3];
                for (i, item) in arr.iter().enumerate() {
                    let x = match item {
                        CValue::Num(n) if n.is_finite() => plus_zero(*n),
                        CValue::Str(s) => parse_hex_or_dec_f64(s, ctx)?,
                        _ => return Err(ValError::ReleaseInvalid(format!("{ctx}[{i}]: expected finite number"))),
                    };
                    out[i] = x;
                }
                Ok(ParamValue::Vec3(out))
            }
            _ => Err(ValError::ReleaseInvalid(format!("{ctx}: expected scalar or 3-vector"))),
        }
    }
}

fn parse_hex_or_dec_f64(s: &str, ctx: &str) -> Result<f64, ValError> {
    if let Some(hex) = s.strip_prefix("0x") {
        if hex.len() != 16 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(ValError::ReleaseInvalid(format!("{ctx}: malformed hex f64 {s:?}")));
        }
        let bits =
            u64::from_str_radix(hex, 16).map_err(|_| ValError::ReleaseInvalid(format!("{ctx}: invalid hex f64")))?;
        let f = f64::from_bits(bits);
        if !f.is_finite() {
            return Err(ValError::ReleaseInvalid(format!("{ctx}: non-finite f64")));
        }
        return Ok(plus_zero(f));
    }
    let f: f64 = s.parse().map_err(|_| ValError::ReleaseInvalid(format!("{ctx}: invalid float {s:?}")))?;
    if !f.is_finite() {
        return Err(ValError::ReleaseInvalid(format!("{ctx}: non-finite float")));
    }
    Ok(plus_zero(f))
}

/// One reference parameter with optional expanded uncertainty `U_d` (defaults to `0.0`).
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceParam {
    pub value: ParamValue,
    pub uncertainty: f64,
}

/// One reference test case in a frozen RDL release.
#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseCase {
    pub case_id: String,
    pub set: String,
    pub set_version: String,
    pub primitive: String,
    pub case_type: String,
    /// Input points (`[[x, y, z], ...]`) passed to the kernel artifact.
    pub points: Vec<[f64; 3]>,
    /// Reference parameter map (name -> value + uncertainty).
    pub reference: BTreeMap<String, ReferenceParam>,
}

/// A release with its cases.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub release_id: String,
    pub suite_digest: Digest,
    pub cases: Vec<ReleaseCase>,
}

impl Release {
    /// Whether the cases come from a frozen release. [`parse_release_json`] refuses its name.
    pub fn is_frozen(&self) -> bool {
        self.release_id.starts_with(fid_rdl::RELEASE_NAME_PREFIX)
    }
}

/// Loads a release from `path`: a frozen one (`rdl-release/v1`) with the records and inputs next to
/// it, or a file that has the cases in it, as the fixtures do.
pub fn load_release(path: &Path) -> Result<Release, ValError> {
    let raw = read_bounded(path, fid_rdl::MAX_RELEASE_BYTES, ValError::ReleaseInvalid)?;
    let schema = parse_with_limits(&raw, fid_rdl::MAX_RELEASE_BYTES, MAX_JSON_DEPTH).ok();
    let schema = schema.and_then(|v| match v {
        CValue::Obj(mut o) => o.remove("schema"),
        _ => None,
    });
    if schema == Some(CValue::Str(fid_rdl::RELEASE_SCHEMA.to_string())) {
        return crate::frozen::load(&raw, path.parent().unwrap_or_else(|| Path::new(".")));
    }
    parse_release_json(&raw)
}

/// Format tag of a release that has the cases in it.
pub const INLINE_SCHEMA: &str = "val-release/v1";

/// Parses a release that has the cases in it. It is for tests of the harness: nothing ties its cases
/// to records, so it cannot have the name of a frozen release, and its digest has to be that of the
/// cases, in canonical JSON.
pub fn parse_release_json(bytes: &[u8]) -> Result<Release, ValError> {
    let val = parse_with_limits(bytes, MAX_RELEASE_BYTES, MAX_JSON_DEPTH).map_err(|e| match e {
        CanonError::InputLimit => ValError::ReleaseInvalid("release exceeds size/depth limit".into()),
        other => ValError::ReleaseInvalid(format!("invalid release JSON: {other}")),
    })?;
    let CValue::Obj(o) = val else {
        return Err(ValError::ReleaseInvalid("release root must be a JSON object".into()));
    };
    if o.get("schema") != Some(&CValue::Str(INLINE_SCHEMA.into())) {
        let known = format!("schema is neither {} nor {INLINE_SCHEMA}", fid_rdl::RELEASE_SCHEMA);
        return Err(ValError::ReleaseInvalid(known));
    }
    let release_id = match o.get("release_id") {
        Some(CValue::Str(s)) if s.starts_with(fid_rdl::RELEASE_NAME_PREFIX) => {
            return Err(ValError::ReleaseInvalid(format!("{INLINE_SCHEMA} cannot have the name of a frozen release")));
        }
        Some(CValue::Str(s)) if !s.is_empty() => s.clone(),
        _ => return Err(ValError::ReleaseInvalid("missing or empty release_id".into())),
    };
    let Some(cases @ CValue::Arr(case_vals)) = o.get("cases") else {
        return Err(ValError::ReleaseInvalid("missing cases array".into()));
    };
    let canonical = to_canonical_bytes(cases).map_err(|e| ValError::ReleaseInvalid(format!("cases: {e}")))?;
    let suite_digest = crate::call::digest(&canonical);
    if o.get("suite_digest") != Some(&CValue::Str(suite_digest.as_str().into())) {
        return Err(ValError::ReleaseInvalid("suite_digest is not that of the cases".into()));
    }

    let mut cases = Vec::with_capacity(case_vals.len());
    for (idx, cv) in case_vals.iter().enumerate() {
        let ctx = format!("cases[{idx}]");
        let CValue::Obj(co) = cv else {
            return Err(ValError::ReleaseInvalid(format!("{ctx}: expected object")));
        };
        let get_s = |k: &str| -> Result<String, ValError> {
            match co.get(k) {
                Some(CValue::Str(s)) if !s.is_empty() => Ok(s.clone()),
                _ => Err(ValError::ReleaseInvalid(format!("{ctx}: missing or empty '{k}'"))),
            }
        };
        let case_id = get_s("case_id")?;
        let set = get_s("set")?;
        let set_version = get_s("set_version")?;
        let primitive = get_s("primitive")?;
        let case_type = get_s("case_type")?;

        let Some(CValue::Arr(pts_arr)) = co.get("points") else {
            return Err(ValError::ReleaseInvalid(format!("{ctx}: missing points array")));
        };
        let mut points = Vec::with_capacity(pts_arr.len());
        for (pi, pv) in pts_arr.iter().enumerate() {
            let ParamValue::Vec3(p) = ParamValue::from_cvalue(pv, &format!("{ctx}.points[{pi}]"))? else {
                return Err(ValError::ReleaseInvalid(format!("{ctx}.points[{pi}]: expected [x, y, z]")));
            };
            points.push(p);
        }

        let Some(CValue::Obj(ref_obj)) = co.get("reference") else {
            return Err(ValError::ReleaseInvalid(format!("{ctx}: missing reference object")));
        };
        let mut reference = BTreeMap::new();
        for (pname, rval) in ref_obj {
            let pctx = format!("{ctx}.reference.{pname}");
            let rp = match rval {
                CValue::Obj(ro) => {
                    let v =
                        ro.get("value").ok_or_else(|| ValError::ReleaseInvalid(format!("{pctx}: missing 'value'")))?;
                    let value = ParamValue::from_cvalue(v, &pctx)?;
                    let uncertainty = match ro.get("uncertainty") {
                        None => 0.0,
                        Some(CValue::Num(u)) if u.is_finite() && *u >= 0.0 => plus_zero(*u),
                        Some(CValue::Str(s)) => {
                            let u = parse_hex_or_dec_f64(s, &pctx)?;
                            if u < 0.0 {
                                return Err(ValError::ReleaseInvalid(format!("{pctx}.uncertainty: negative")));
                            }
                            u
                        }
                        _ => return Err(ValError::ReleaseInvalid(format!("{pctx}.uncertainty: invalid"))),
                    };
                    ReferenceParam { value, uncertainty }
                }
                other => ReferenceParam { value: ParamValue::from_cvalue(other, &pctx)?, uncertainty: 0.0 },
            };
            reference.insert(pname.clone(), rp);
        }

        cases.push(ReleaseCase { case_id, set, set_version, primitive, case_type, points, reference });
    }
    Ok(Release { release_id, suite_digest, cases })
}

// ------------------------------------------------------------------ artifact runner (KRN.MAN.XART protocol)

/// Raw outcome of running one canonical kernel call through an artifact process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactAnswer {
    pub exit: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Executes one canonical kernel call against the WASM reference artifact (or native/toy build).
pub trait ArtifactRunner {
    fn invoke(&mut self, call_json: &[u8]) -> Result<ArtifactAnswer, ValError>;
}

/// Subprocess artifact runner speaking the `fid-kernel-wasm` / `fid-xart` stdin/stdout protocol
/// with bounded stdout and a per-call wall-clock deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandArtifactRunner {
    pub program: String,
    pub args: Vec<String>,
    pub timeout: Duration,
}

fn spawn_pipe_reader<R: Read + Send + 'static>(pipe: R) -> JoinHandle<std::io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        pipe.take((MAX_ANSWER_BYTES as u64).saturating_add(1)).read_to_end(&mut buf).map(|_| buf)
    })
}

impl ArtifactRunner for CommandArtifactRunner {
    fn invoke(&mut self, call_json: &[u8]) -> Result<ArtifactAnswer, ValError> {
        let deadline = Instant::now() + self.timeout;
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| ValError::RunnerError(format!("cannot start {}: {e}", self.program)))?;
        let mut stdin = child.stdin.take().ok_or_else(|| ValError::RunnerError("no stdin".into()))?;
        let payload = call_json.to_vec();
        let feeder = std::thread::spawn(move || {
            let _ = stdin.write_all(&payload);
        });
        let out_r = spawn_pipe_reader(child.stdout.take().ok_or_else(|| ValError::RunnerError("no stdout".into()))?);
        let err_r = spawn_pipe_reader(child.stderr.take().ok_or_else(|| ValError::RunnerError("no stderr".into()))?);

        let mut pause = Duration::from_millis(1);
        let status = loop {
            if let Some(st) = child.try_wait().map_err(|e| ValError::RunnerError(format!("wait: {e}")))? {
                break st;
            }
            let now = Instant::now();
            if now >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ValError::RunnerError(format!("artifact timed out after {} ms", self.timeout.as_millis())));
            }
            std::thread::sleep(pause.min(deadline - now));
            pause = (pause * 2).min(Duration::from_millis(20));
        };
        if feeder.join().is_err() {
            return Err(ValError::RunnerError("stdin feeder thread failed".into()));
        }
        let stdout = match out_r.join() {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return Err(ValError::RunnerError(format!("stdout read: {e}"))),
            Err(_) => return Err(ValError::RunnerError("stdout thread failed".into())),
        };
        let stderr = match err_r.join() {
            Ok(Ok(b)) => b,
            _ => b"<stderr unreadable>".to_vec(),
        };
        if stdout.len() > MAX_ANSWER_BYTES {
            return Err(ValError::RunnerError("artifact stdout exceeded limit".into()));
        }
        Ok(ArtifactAnswer { exit: status.code(), stdout, stderr })
    }
}

// ------------------------------------------------------------------ deterministic normalisation & comparison (REQ-004)

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn norm3(v: [f64; 3]) -> Result<f64, ValError> {
    fid_num::f::sqrt(dot3(v, v)).map_err(|_| ValError::RunnerError("non-finite vector norm".into()))
}

fn unit3(v: [f64; 3], ctx: &str) -> Result<[f64; 3], ValError> {
    let n = norm3(v)?;
    if !n.is_finite() || n == 0.0 {
        return Err(ValError::RunnerError(format!("{ctx}: zero-length direction vector")));
    }
    Ok([v[0] / n, v[1] / n, v[2] / n])
}

fn compute_deviation(
    rule: &CompareRule,
    actual: &BTreeMap<String, ParamValue>,
    reference: &BTreeMap<String, ReferenceParam>,
) -> Result<(f64, f64), ValError> {
    let pname = rule.param_name();
    let ref_p = reference
        .get(pname)
        .ok_or_else(|| ValError::ReleaseInvalid(format!("missing reference parameter '{pname}'")))?;
    let fitted = |name: &str| {
        actual.get(name).ok_or_else(|| ValError::RunnerError(format!("artifact output missing parameter '{name}'")))
    };
    let dev = match rule {
        CompareRule::Scalar { .. } => match (fitted(pname)?, &ref_p.value) {
            (ParamValue::Scalar(a), ParamValue::Scalar(r)) => abs_f64(a - r),
            _ => return Err(ValError::RunnerError(format!("parameter '{pname}' type mismatch (expected scalar)"))),
        },
        CompareRule::Direction { sign_invariant, .. } => match (fitted(pname)?, &ref_p.value) {
            (ParamValue::Vec3(a), ParamValue::Vec3(r)) => {
                let ua = unit3(*a, pname)?;
                let ur = unit3(*r, pname)?;
                let mut along = dot3(ua, ur);
                if *sign_invariant {
                    along = abs_f64(along);
                }
                let across = norm3(cross3(ua, ur))?;
                fid_num::f::atan2(across, along)
                    .map_err(|_| ValError::RunnerError(format!("no angle for '{pname}'")))?
            }
            _ => return Err(ValError::RunnerError(format!("parameter '{pname}' type mismatch (expected vec3)"))),
        },
        CompareRule::Point3D { .. } => match (fitted(pname)?, &ref_p.value) {
            (ParamValue::Vec3(a), ParamValue::Vec3(r)) => norm3(sub3(*a, *r))?,
            _ => return Err(ValError::RunnerError(format!("parameter '{pname}' type mismatch (expected vec3)"))),
        },
        CompareRule::AxisPoint { dir_param, .. } => {
            let ref_dir_p = reference
                .get(dir_param)
                .ok_or_else(|| ValError::ReleaseInvalid(format!("missing reference dir_param '{dir_param}'")))?;
            match (fitted(pname)?, &ref_p.value, &ref_dir_p.value) {
                (ParamValue::Vec3(a), ParamValue::Vec3(r), ParamValue::Vec3(d)) => {
                    let ud = unit3(*d, dir_param)?;
                    let delta = sub3(*a, *r);
                    let along = dot3(delta, ud);
                    let perp = [delta[0] - along * ud[0], delta[1] - along * ud[1], delta[2] - along * ud[2]];
                    norm3(perp)?
                }
                _ => {
                    return Err(ValError::RunnerError(format!(
                        "parameter '{pname}' / '{dir_param}' type mismatch (expected vec3)"
                    )))
                }
            }
        }
        CompareRule::PlaneOffset { normal_param, .. } => {
            let ref_n_p = reference
                .get(normal_param)
                .ok_or_else(|| ValError::ReleaseInvalid(format!("missing reference normal_param '{normal_param}'")))?;
            match (fitted(pname)?, &ref_p.value, &ref_n_p.value) {
                (ParamValue::Vec3(a), ParamValue::Vec3(r), ParamValue::Vec3(n)) => {
                    let un = unit3(*n, normal_param)?;
                    let delta = sub3(*a, *r);
                    abs_f64(dot3(delta, un))
                }
                _ => {
                    return Err(ValError::RunnerError(format!(
                        "parameter '{pname}' / '{normal_param}' type mismatch (expected vec3)"
                    )))
                }
            }
        }
        CompareRule::ConeRadius { point_param, dir_param, angle_param, .. } => {
            let point = reference.get(point_param).map(|p| &p.value);
            let (Some(ParamValue::Vec3(q)), ParamValue::Scalar(r)) = (point, &ref_p.value) else {
                return Err(ValError::ReleaseInvalid(format!("'{pname}' needs a radius and a point '{point_param}'")));
            };
            match (fitted(point_param)?, fitted(dir_param)?, fitted(angle_param)?) {
                (ParamValue::Vec3(apex), ParamValue::Vec3(dir), ParamValue::Scalar(half)) => {
                    // Negative on the other side of the apex, where there is no cone.
                    let away = dot3(sub3(*q, *apex), unit3(*dir, dir_param)?);
                    let slope = fid_num::f::tan(*half)
                        .map_err(|_| ValError::RunnerError(format!("no tangent of '{angle_param}'")))?;
                    abs_f64(away * slope - r)
                }
                _ => return Err(ValError::RunnerError(format!("the values for '{pname}' are not those of a cone"))),
            }
        }
    };
    Ok((plus_zero(dev), plus_zero(ref_p.uncertainty)))
}

// ------------------------------------------------------------------ RunResults

/// Why a case was not run (REQ-003).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum NotRunReason {
    NoMapping,
    /// The kernel refused the call: its code, with the reason behind a slash if it gave one.
    KernelError {
        code: String,
    },
}

impl NotRunReason {
    pub fn as_tag(&self) -> String {
        match self {
            NotRunReason::NoMapping => "no_mapping".into(),
            NotRunReason::KernelError { code } => format!("kernel_error{{{code}}}"),
        }
    }
}

/// Outcome of one case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CaseOutcome {
    Passed,
    Failed,
    NotRun,
}

impl CaseOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            CaseOutcome::Passed => "passed",
            CaseOutcome::Failed => "failed",
            CaseOutcome::NotRun => "not_run",
        }
    }
}

/// Per-case result row, sorted by `(algorithm, set, case_id)`.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseResult {
    pub case_id: String,
    pub set: String,
    pub set_version: String,
    pub primitive: String,
    pub case_type: String,
    pub algorithm: String,
    pub outcome: CaseOutcome,
    pub reason: Option<NotRunReason>,
    pub deviations: BTreeMap<String, f64>,
    pub uncertainties: BTreeMap<String, f64>,
}

/// Aggregated counts and worst absolute deviation per `(algorithm, primitive)` (REQ-003).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupSummary {
    pub algorithm: String,
    pub primitive: String,
    pub passed: u64,
    pub failed: u64,
    pub not_run: u64,
    pub not_run_reasons: BTreeMap<String, u64>,
    pub worst_deviation: BTreeMap<String, f64>,
}

/// Full deterministic validation run results (`val-run-results/v1`).
#[derive(Debug, Clone, PartialEq)]
pub struct RunResults {
    pub release_id: String,
    pub suite_digest: Digest,
    pub mapping_version: String,
    pub cases: Vec<CaseResult>,
    pub summaries: Vec<GroupSummary>,
}

impl RunResults {
    pub fn to_value(&self) -> CValue {
        let mut case_arr = Vec::with_capacity(self.cases.len());
        for c in &self.cases {
            let mut devs = BTreeMap::new();
            for (k, v) in &c.deviations {
                devs.insert(k.clone(), CValue::F64Bits(plus_zero(*v)));
            }
            let mut uncs = BTreeMap::new();
            for (k, v) in &c.uncertainties {
                uncs.insert(k.clone(), CValue::F64Bits(plus_zero(*v)));
            }
            let mut co = BTreeMap::new();
            co.insert("algorithm".into(), CValue::Str(c.algorithm.clone()));
            co.insert("case_id".into(), CValue::Str(c.case_id.clone()));
            co.insert("case_type".into(), CValue::Str(c.case_type.clone()));
            co.insert("deviations".into(), CValue::Obj(devs));
            co.insert("outcome".into(), CValue::Str(c.outcome.as_str().into()));
            co.insert("primitive".into(), CValue::Str(c.primitive.clone()));
            co.insert("reason".into(), c.reason.as_ref().map_or(CValue::Null, |r| CValue::Str(r.as_tag())));
            co.insert("set".into(), CValue::Str(c.set.clone()));
            co.insert("set_version".into(), CValue::Str(c.set_version.clone()));
            co.insert("uncertainties".into(), CValue::Obj(uncs));
            case_arr.push(CValue::Obj(co));
        }

        let mut sum_arr = Vec::with_capacity(self.summaries.len());
        for s in &self.summaries {
            let mut worst = BTreeMap::new();
            for (k, v) in &s.worst_deviation {
                worst.insert(k.clone(), CValue::F64Bits(plus_zero(*v)));
            }
            let mut reasons = BTreeMap::new();
            for (k, n) in &s.not_run_reasons {
                reasons.insert(k.clone(), CValue::U64(*n));
            }
            let mut so = BTreeMap::new();
            so.insert("algorithm".into(), CValue::Str(s.algorithm.clone()));
            so.insert("failed".into(), CValue::U64(s.failed));
            so.insert("not_run".into(), CValue::U64(s.not_run));
            so.insert("not_run_reasons".into(), CValue::Obj(reasons));
            so.insert("passed".into(), CValue::U64(s.passed));
            so.insert("primitive".into(), CValue::Str(s.primitive.clone()));
            so.insert("worst_deviation".into(), CValue::Obj(worst));
            sum_arr.push(CValue::Obj(so));
        }

        let mut root = BTreeMap::new();
        root.insert("cases".into(), CValue::Arr(case_arr));
        root.insert("mapping_version".into(), CValue::Str(self.mapping_version.clone()));
        root.insert("release_id".into(), CValue::Str(self.release_id.clone()));
        root.insert("schema".into(), CValue::Str(RUN_RESULTS_SCHEMA.into()));
        root.insert("suite_digest".into(), CValue::Str(self.suite_digest.as_str().into()));
        root.insert("summaries".into(), CValue::Arr(sum_arr));
        CValue::Obj(root)
    }

    /// Canonical RFC 8785 JSON bytes (D0, byte-identical across hosts, REQ-005).
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, ValError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| ValError::Internal("canonical json"))
    }

    /// SHA-256 digest of [`Self::to_canonical_json`].
    pub fn digest(&self) -> Result<Digest, ValError> {
        let bytes = self.to_canonical_json()?;
        let mut h = Sha256::new();
        h.update(&bytes);
        Ok(Digest::from_bytes(h.finish()))
    }
}

/// Runs the validation harness over `release` using `mappings`, `criteria`, and `runner`.
///
/// Fails closed BEFORE running any case if any `(set, set_version)` referenced in `release`
/// lacks a criteria file (`ValError::MissingCriteria`, REQ-002, AC-3).
pub fn run_validation(
    release: &Release,
    mappings: &MappingTable,
    criteria: &CriteriaSet,
    runner: &mut dyn ArtifactRunner,
) -> Result<RunResults, ValError> {
    // 1. REQ-002: verify every set present in the release has a loaded criteria file first.
    let mut required_sets: BTreeSet<(String, String)> = BTreeSet::new();
    for case in &release.cases {
        required_sets.insert((case.set.clone(), case.set_version.clone()));
    }
    for (set, ver) in &required_sets {
        if criteria.get(set, ver).is_none() {
            return Err(ValError::MissingCriteria { set: format!("{set}-{ver}") });
        }
    }

    // Also before any case is run: what would be compared, and that no case is there twice.
    let mut ids = BTreeSet::new();
    for case in &release.cases {
        if !ids.insert(case.case_id.as_str()) {
            return Err(ValError::ReleaseInvalid(format!("case {} is there twice", case.case_id)));
        }
        if let Some(mapping) = mappings.lookup(&case.set, &case.primitive, &case.case_type) {
            mapping.covers(case)?;
        } else if release.is_frozen() && mappings.knows(&case.set) {
            // The set is one that should be compared, so its record or the table is wrong.
            let shape = format!("{} {}", case.primitive, case.case_type);
            let why = format!("{}: the mapping table has no {shape} in the set {}", case.case_id, case.set);
            return Err(ValError::MappingInvalid(why));
        }
    }

    // 2. Sort input cases deterministically by (mapped_algorithm_or_empty, set, case_id).
    let mut ordered: Vec<(&ReleaseCase, Option<&Mapping>)> =
        release.cases.iter().map(|c| (c, mappings.lookup(&c.set, &c.primitive, &c.case_type))).collect();
    ordered.sort_by(|(ca, ma), (cb, mb)| {
        let aa = ma.map_or("", |m| m.algorithm.as_str());
        let ab = mb.map_or("", |m| m.algorithm.as_str());
        (aa, ca.set.as_str(), ca.case_id.as_str()).cmp(&(ab, cb.set.as_str(), cb.case_id.as_str()))
    });

    // 3. Execute mapped cases through the artifact runner and evaluate pass criteria.
    let mut results = Vec::with_capacity(ordered.len());
    let mut groups: BTreeMap<(String, String), GroupSummary> = BTreeMap::new();

    for (case, mapping_opt) in ordered {
        let Some(mapping) = mapping_opt else {
            let reason = NotRunReason::NoMapping;
            let key = (String::new(), case.primitive.clone());
            let g = groups.entry(key).or_insert_with(|| GroupSummary {
                algorithm: String::new(),
                primitive: case.primitive.clone(),
                passed: 0,
                failed: 0,
                not_run: 0,
                not_run_reasons: BTreeMap::new(),
                worst_deviation: BTreeMap::new(),
            });
            g.not_run += 1;
            *g.not_run_reasons.entry(reason.as_tag()).or_insert(0) += 1;
            results.push(CaseResult {
                case_id: case.case_id.clone(),
                set: case.set.clone(),
                set_version: case.set_version.clone(),
                primitive: case.primitive.clone(),
                case_type: case.case_type.clone(),
                algorithm: String::new(),
                outcome: CaseOutcome::NotRun,
                reason: Some(reason),
                deviations: BTreeMap::new(),
                uncertainties: BTreeMap::new(),
            });
            continue;
        };

        let crit = criteria
            .get(&case.set, &case.set_version)
            .ok_or_else(|| ValError::MissingCriteria { set: format!("{}-{}", case.set, case.set_version) })?;

        let (call, expected) = kernel_call(&mapping.algorithm, &case.points, mapping.params.as_bytes(), mapping.seed)?;
        let answer = kernel_answer(&runner.invoke(&call)?, &expected)?;

        let g = groups.entry((mapping.algorithm.clone(), case.primitive.clone())).or_insert_with(|| GroupSummary {
            algorithm: mapping.algorithm.clone(),
            primitive: case.primitive.clone(),
            passed: 0,
            failed: 0,
            not_run: 0,
            not_run_reasons: BTreeMap::new(),
            worst_deviation: BTreeMap::new(),
        });

        match answer {
            Answer::Refused(code) => {
                let reason = NotRunReason::KernelError { code };
                g.not_run += 1;
                *g.not_run_reasons.entry(reason.as_tag()).or_insert(0) += 1;
                results.push(CaseResult {
                    case_id: case.case_id.clone(),
                    set: case.set.clone(),
                    set_version: case.set_version.clone(),
                    primitive: case.primitive.clone(),
                    case_type: case.case_type.clone(),
                    algorithm: mapping.algorithm.clone(),
                    outcome: CaseOutcome::NotRun,
                    reason: Some(reason),
                    deviations: BTreeMap::new(),
                    uncertainties: BTreeMap::new(),
                });
            }
            Answer::Output(output) => {
                let mut actual = BTreeMap::new();
                for (name, path) in &mapping.output {
                    actual.insert(name.clone(), value_at(&output, path)?);
                }
                let mut deviations = BTreeMap::new();
                let mut uncertainties = BTreeMap::new();
                let mut all_pass = true;
                for rule in &mapping.compare_rules {
                    let pname = rule.param_name();
                    let limit = *crit.per_parameter_limits.get(pname).ok_or_else(|| {
                        ValError::MappingInvalid(format!(
                            "criteria {}-{} missing limit for parameter '{pname}'",
                            crit.set, crit.version
                        ))
                    })?;
                    let (dev, unc) = compute_deviation(rule, &actual, &case.reference)?;
                    if !dev.is_finite() || (dev + unc) > limit {
                        all_pass = false;
                    }
                    deviations.insert(pname.to_string(), dev);
                    uncertainties.insert(pname.to_string(), unc);
                    let entry = g.worst_deviation.entry(pname.to_string()).or_insert(0.0);
                    if dev > *entry {
                        *entry = dev;
                    }
                }
                let outcome = if all_pass {
                    g.passed += 1;
                    CaseOutcome::Passed
                } else {
                    g.failed += 1;
                    CaseOutcome::Failed
                };
                results.push(CaseResult {
                    case_id: case.case_id.clone(),
                    set: case.set.clone(),
                    set_version: case.set_version.clone(),
                    primitive: case.primitive.clone(),
                    case_type: case.case_type.clone(),
                    algorithm: mapping.algorithm.clone(),
                    outcome,
                    reason: None,
                    deviations,
                    uncertainties,
                });
            }
        }
    }

    let summaries: Vec<GroupSummary> = groups.into_values().collect();
    Ok(RunResults {
        release_id: release.release_id.clone(),
        suite_digest: release.suite_digest,
        mapping_version: mappings.version.clone(),
        cases: results,
        summaries,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The deviation that the harness finds between two directions.
    fn angle(found: [f64; 3], reference: [f64; 3], sign_invariant: bool) -> f64 {
        let rule = CompareRule::Direction { param: "n".into(), sign_invariant };
        let found = BTreeMap::from([("n".to_string(), ParamValue::Vec3(found))]);
        let reference = ReferenceParam { value: ParamValue::Vec3(reference), uncertainty: 0.0 };
        compute_deviation(&rule, &found, &BTreeMap::from([("n".to_string(), reference)])).unwrap().0
    }

    /// Directions all over the sphere, and for each a unit vector across it.
    fn directions() -> impl Iterator<Item = ([f64; 3], [f64; 3])> {
        (0..4000).map(|k| {
            let v = [f64::from(k % 17) - 8.3, f64::from(k % 23) - 11.1, f64::from(k % 29) - 13.7];
            let n = unit3(v, "n").unwrap();
            (n, unit3(cross3(n, [0.3, -0.5, 0.8]), "across").unwrap())
        })
    }

    /// The direction of a fitted cone counts by its direction, not by its length.
    #[test]
    fn the_radius_of_a_cone_with_a_long_direction() {
        let names = |n: &str| n.to_string();
        let rule = CompareRule::ConeRadius {
            param: names("radius"),
            point_param: names("point"),
            dir_param: names("dir"),
            angle_param: names("half"),
        };
        let reference = |value| ReferenceParam { value, uncertainty: 0.0 };
        let reference = BTreeMap::from([
            (names("radius"), reference(ParamValue::Scalar(1.5))),
            (names("point"), reference(ParamValue::Vec3([0.0, 0.0, 3.0]))),
        ]);
        for length in [1.0, 5.0] {
            let found = BTreeMap::from([
                (names("point"), ParamValue::Vec3([0.0; 3])),
                (names("dir"), ParamValue::Vec3([0.0, 0.0, length])),
                (names("half"), ParamValue::Scalar(0.4636476090008061)),
            ]);
            assert!(compute_deviation(&rule, &found, &reference).unwrap().0 < 1e-15);
        }
    }

    /// A limit of 1e-8 rad means something only if smaller angles can be told apart. An arc cosine
    /// gives 0 or 1.5e-8 and more for them, also for a direction compared with itself.
    #[test]
    fn small_angles_are_measured() {
        for (n, across) in directions() {
            assert!(angle(n, n, true) < 1e-15);
            for tilt in [1e-12, 5e-9, 2e-8, 1e-3] {
                let tilted = [0, 1, 2].map(|i| n[i] + tilt * across[i]);
                // The tangent of the angle is the tilt.
                let want = tilt - tilt * tilt * tilt / 3.0;
                for (found, sign_invariant) in [(tilted, false), (tilted, true), (tilted.map(|c| -c), true)] {
                    let got = angle(found, n, sign_invariant);
                    assert!((got - want).abs() < 5e-16 + 1e-12 * want, "{n:?} {tilt} {got:e}");
                }
            }
        }
    }

    #[test]
    fn large_angles_and_the_sense() {
        let (x, pi) = ([1.0, 0.0, 0.0], std::f64::consts::PI);
        let obtuse = [-1.0, 1.0, 0.0];
        for (found, with_sense, without) in [
            ([-2.0, 0.0, 0.0], pi, 0.0),
            ([0.0, 0.0, 3.0], pi / 2.0, pi / 2.0),
            (obtuse, 3.0 * pi / 4.0, pi / 4.0),
            ([5.0, 0.0, 0.0], 0.0, 0.0),
        ] {
            assert!((angle(found, x, false) - with_sense).abs() < 1e-15);
            assert!((angle(found, x, true) - without).abs() < 1e-15);
        }
    }
}
