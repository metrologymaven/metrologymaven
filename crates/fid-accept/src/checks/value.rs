//! Value and result checks over authenticated, read-only bus results.
//! Package truth is resolved by the package loader, never by these checks.
//! A read plan pairs each check with its domain command and typed arguments.
use crate::{
    package::{param_specs, CheckSpec},
    values::{array, digest, fields, number, text},
};
use fid_bus::{Bus, Call, CommandResult, Invocation};
use fid_canon::CValue as V;
use fid_geo_frame::{AuthoredQuantity, Unit};
use fid_types::{CommandId, Digest, PrincipalKind};
use std::collections::BTreeMap;
pub const MISSING: &str = "CHK-MISSING-COMMAND";
pub const TRUTH: &str = "CHK-TRUTH";
pub const PARAM: &str = "CHK-PARAM";
pub const KINDS: [&str; 17] = [
    "all_characteristics_resolved",
    "value_within_u",
    "decision_equals",
    "result_count",
    "operator_decision_equals",
    "ors_case",
    "thickness_extrema",
    "lexical_identical",
    "basis_present",
    "lint_findings_equal",
    "no_manual_entry",
    "requirements_equal",
    "sheet_cells_equal",
    "index_equals",
    "verify_verdict",
    "records_equal",
    "file_digest",
];
pub struct BoundRead {
    pub command: CommandId,
    pub params: V,
}
pub trait ScriptReads {
    fn read_r0(&self, read: &BoundRead) -> Result<V, &'static str>;
}
pub struct ScriptBus<'a> {
    pub bus: &'a Bus,
    pub call: Call<'a>,
}
impl ScriptReads for ScriptBus<'_> {
    fn read_r0(&self, read: &BoundRead) -> Result<V, &'static str> {
        let actor = self.call.sessions.derive_principal(self.call.channel).map_err(|_| PARAM)?;
        if actor.kind() != PrincipalKind::Script {
            return Err(PARAM);
        }
        if !self.bus.is_r0(&read.command) {
            return Err(MISSING);
        }
        match self.bus.execute(&self.call, &Invocation::new(read.command.clone(), read.params.clone())) {
            Ok(CommandResult::Done { result: Some(v), entry: None, .. }) => Ok(v),
            _ => Err(MISSING),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Used {
    pub command: CommandId,
    pub result_digest: Digest,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub item: String,
    pub detail: &'static str,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Error,
}
impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Error => "error",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckOutcome {
    pub id: String,
    pub status: Status,
    pub items: Vec<Item>,
    pub used: Vec<Used>,
}
/// Item key to reference value (or quantity with authored text and unit).
pub type Truth = BTreeMap<String, V>;
pub trait Check {
    fn evaluate(&self, bus: &dyn ScriptReads, reads: &BTreeMap<String, BoundRead>, truth: &Truth) -> CheckOutcome;
}
fn si(v: &V) -> Option<(f64, Option<Unit>)> {
    if let Some(n) = number(v) {
        return Some((n, None));
    }
    let o = fields(v)?;
    let u = Unit::from_symbol(text(o.get("unit")?)?)?;
    let value = o.get("value")?;
    let authored = match value {
        V::Str(s) => s.clone(),
        V::Num(n) => n.to_string(),
        _ => return None,
    };
    Some((AuthoredQuantity::parse(&authored, u).ok()?.si(), Some(u)))
}
fn strings(v: &V) -> bool {
    match v {
        V::Str(_) => true,
        V::Obj(o) => !o.is_empty() && o.values().all(strings),
        V::Arr(a) => !a.is_empty() && a.iter().all(strings),
        _ => false,
    }
}
fn comparison(actual: &V, wanted: &V) -> Option<&'static str> {
    (actual != wanted).then_some("mismatch")
}
fn matches_kind(spec: &CheckSpec, actual: &V, truth: Option<&V>) -> Result<Option<&'static str>, &'static str> {
    let get = |name: &str| fields(actual).and_then(|o| o.get(name));
    let require = || truth.filter(|v| !matches!(v, V::Null)).ok_or(TRUTH);
    let field = |name: &str| get(name).filter(|v| !matches!(v, V::Null)).ok_or(PARAM);
    let compare = |name: &str| Ok(comparison(field(name)?, require()?));
    let expected = |k: &str| spec.params.get(k).ok_or(PARAM);
    Ok(match spec.kind.as_str() {
        "all_characteristics_resolved" => {
            let a = array(field("characteristics")?).ok_or(PARAM)?;
            if a.is_empty() {
                return Err(PARAM);
            }
            (!a.iter().all(|x| fields(x).and_then(|o| o.get("resolved")) == Some(&V::Bool(true))))
                .then_some("unresolved")
        }
        "value_within_u" => {
            let reference = require()?;
            if get("uec").and_then(text).is_some_and(|v| matches!(v, "UEC-0" | "uec_0" | "uec0"))
                || get("uec").and_then(number) == Some(0.)
            {
                return Ok(Some("no_uncertainty"));
            }
            let measured = number(field("value_si")?).ok_or(PARAM)?;
            let u = get("expanded_u_si").or_else(|| get("expanded_uncertainty_si")).and_then(number);
            let Some(u) = u.filter(|v| *v >= 0.) else { return Ok(Some("no_uncertainty")) };
            let (value, unit) = si(reference).ok_or(TRUTH)?;
            if let Some(u) = unit {
                let kind = match u {
                    Unit::Length(_) => "length",
                    Unit::Angle(_) => "angle",
                };
                if get("quantity_kind").and_then(text).is_some_and(|actual| actual != kind) {
                    return Err(TRUTH);
                }
            }
            ((measured - value).abs() > u).then_some("outside_uncertainty")
        }
        "decision_equals" => return compare("decision"),
        "operator_decision_equals" => return compare("operator_decision"),
        "result_count" => {
            let count = if let Some(rows) = get("results").and_then(array) {
                rows.len() as f64
            } else {
                number(field("count")?).ok_or(PARAM)?
            };
            let target = number(expected("count")?).ok_or(PARAM)?;
            if count.fract() != 0. || target.fract() != 0. || target < 0. || count < 0. {
                return Err(PARAM);
            }
            (count != target).then_some("result_count")
        }
        "ors_case" => {
            let case = text(field("case")?).ok_or(PARAM)?;
            let cases = array(expected("cases")?).ok_or(PARAM)?;
            if cases.is_empty() || !cases.iter().all(|v| text(v).is_some()) {
                return Err(PARAM);
            }
            (!cases.iter().any(|v| text(v) == Some(case))).then_some("ors_case")
        }
        "thickness_extrema" => {
            let reference = fields(require()?).ok_or(TRUTH)?;
            let mut mismatch = false;
            for k in ["min_si", "max_si"] {
                let x = number(field(k)?).ok_or(PARAM)?;
                let (want, _) = si(reference.get(k).ok_or(TRUTH)?).ok_or(TRUTH)?;
                mismatch |= x != want;
            }
            mismatch.then_some("thickness_extrema")
        }
        "lexical_identical" | "sheet_cells_equal" | "index_equals" => {
            let key = match spec.kind.as_str() {
                "lexical_identical" => "source_text",
                "sheet_cells_equal" => "formatted_cells",
                _ => "formatted_index",
            };
            let observed = field(key)?;
            let reference = require()?;
            if !strings(reference) {
                return Err(TRUTH);
            }
            if !strings(observed) {
                return Err(PARAM);
            }
            // CValue's string equality compares bytes without parsing or normalisation.
            comparison(observed, reference)
        }
        "basis_present" => {
            let ok = match get("basis") {
                Some(V::Str(s)) => !s.trim().is_empty(),
                Some(V::Obj(o)) => !o.is_empty(),
                _ => false,
            };
            (!ok).then_some("missing_basis")
        }
        "lint_findings_equal" => return compare("findings"),
        "no_manual_entry" => {
            let V::Bool(b) = field("manual_entry")? else { return Err(PARAM) };
            b.then_some("manual_entry")
        }
        "requirements_equal" => return compare("requirements"),
        "verify_verdict" => comparison(field("verdict")?, expected("expected")?),
        "records_equal" => return compare("records"),
        "file_digest" => {
            let want = spec.params.get("sha256").or(truth).and_then(text).ok_or(TRUTH)?;
            let actual = text(field("sha256")?).ok_or(PARAM)?;
            if Digest::parse(want).is_err() {
                return Err(TRUTH);
            }
            if Digest::parse(actual).is_err() {
                return Err(PARAM);
            }
            (actual != want).then_some("digest_mismatch")
        }
        _ => return Err(PARAM),
    })
}
impl Check for CheckSpec {
    fn evaluate(&self, bus: &dyn ScriptReads, reads: &BTreeMap<String, BoundRead>, truth: &Truth) -> CheckOutcome {
        let mut out = CheckOutcome { id: self.id.clone(), status: Status::Error, items: vec![], used: vec![] };
        if !KINDS.contains(&self.kind.as_str()) || param_specs(&self.kind).is_none() || reads.is_empty() {
            out.items.push(Item { item: self.id.clone(), detail: if reads.is_empty() { MISSING } else { PARAM } });
            return out;
        }
        let mut error = false;
        let requested = self.params.get("items");
        let selected: Vec<_> = if let Some(v) = requested {
            let Some(names) =
                array(v).and_then(|a| a.iter().map(text).collect::<Option<Vec<_>>>()).filter(|v| !v.is_empty())
            else {
                out.items.push(Item { item: self.id.clone(), detail: PARAM });
                return out;
            };
            names
        } else {
            let mut keys: Vec<_> = reads.keys().chain(truth.keys()).map(String::as_str).collect();
            keys.sort_unstable();
            keys.dedup();
            keys
        };
        for item in selected {
            let mut inspect = || {
                let read = reads.get(item).ok_or(MISSING)?;
                let actual = bus.read_r0(read)?;
                let result_digest = digest(&actual).ok_or(PARAM)?;
                out.used.push(Used { command: read.command.clone(), result_digest });
                matches_kind(self, &actual, truth.get(item))
            };
            let detail = match inspect() {
                Ok(None) => continue,
                Ok(Some(d)) => d,
                Err(code) => {
                    error = true;
                    code
                }
            };
            out.items.push(Item { item: item.into(), detail });
        }
        out.status = if error {
            Status::Error
        } else if out.items.is_empty() {
            Status::Pass
        } else {
            Status::Fail
        };
        out
    }
}
