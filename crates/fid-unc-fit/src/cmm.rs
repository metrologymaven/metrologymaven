//! `unc.derive_cmm_model@1`: from the length error in the datasheet of a CMM to an Uncertainty Model of a length or a
//! diameter. Spec node `UNC.INST.MPE.CMM.MODEL`.
//!
//! `y = v + e (a + v/d) [+ s p]`: the length error `a + L/d` grows with the measured value `v` and not with a length that
//! somebody typed once, so one model serves every length. `e` and `s` say where within its limit an error lies. That is
//! a claim of the maker and an assumption of this table, and the answer says both.

use crate::pair::{needed, numeric, uncertainty, Answer};
use crate::{internal, member, schema, DEFAULT_SEMVER};
use fid_bus::error::BusError;
use fid_canon::{to_canonical_bytes, CValue};
use fid_fit_cmd::{num, obj, text};
use fid_kci::kci::json::Json;
use fid_kunc::contrib::linear::{self, LinearParams, Term};
use fid_kunc::contrib::product::{self, Power, ProductParams};
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::model::{
    Edge, Endpoint, InPort, InputNode, InputSourceKind, ModelParts, OperatorNode, OutPort, OutputNode, SourceRef,
    UncertaintyModel,
};
use fid_kunc::plain::{mm, SHOWN_AT};
use fid_num::{f, red};

/// The command.
pub const DERIVE_CMM_MODEL: &str = "unc.derive_cmm_model@1";
/// The mapping table that has the same terms (`UNC.INST.MPE.CMM.TABLE`).
pub const TABLE: &str = "mpe-map/cmm-tactile@0.1.0";
/// The length error: its symbol, and its clause as the table writes it and as a person reads it.
pub const LENGTH_TERM: [&str; 3] = ["E0,MPE", "2_2009.3.6", "ISO 10360-2:2009, 3.6"];
/// The size error of the single-stylus test.
pub const SIZE_TERM: [&str; 3] = ["P_Size.SS,MPE", "5_2020.3.24", "ISO 10360-5:2020, 3.24"];

/// The second length that the limit is shown for, in metres.
const FAR: f64 = 1.0;
const INDICATION: &str = "indication";
/// The kind of the indication: a value below zero is refused for it (`fid_unc::inputs::UNSIGNED_LENGTH`), because the
/// limit would shrink.
pub const UNSIGNED: &str = "unsigned_length";
/// The kind of an error as a part of its limit: its factor is the limit and no size of the part, so an evaluation gives no
/// advice about it (`fid_unc::inputs::IN_LIMIT`).
pub const IN_LIMIT: &str = "part_of_limit";
const LENGTH_ERROR: &str = "length_error";
const SIZE_ERROR: &str = "size_error";
const GROWTH: &str = "growth";
const TOTAL: &str = "total";
/// Largest constant part, in micrometres, and largest growth, in metres for each metre. Beyond is another instrument, or
/// a slip in the unit.
const MOST: [f64; 2] = [1000.0, 1e-4];
/// Smallest constant part, in micrometres. Less is a datasheet written in millimetres.
const LEAST: f64 = 0.1;
/// Smallest limit at [`SHOWN_AT`] and smallest size error, in metres, that raise no doubt [unverified].
const BEST: f64 = 3e-7;
const LEAST_SIZE: f64 = 2e-7;
/// Smallest growth, in metres for each metre, that raises no doubt: a part of the expansion of a scale for one hundredth
/// of a degree [unverified].
const LEAST_GROWTH: f64 = 1e-7;
/// Largest repeatability and size error, in metres, that raise no doubt [unverified].
const POOR: f64 = 5e-5;

const CLAIM: &str = "The limits are those of the datasheet and the machine is taken to keep them. That is a claim of the maker and no measurement; a report of the last check of this machine says more.";
const EVEN: &str =
    "An error is taken to lie anywhere within its limit alike (rectangular). No expert has reviewed this assumption.";
const LEFT_OUT: &str = "The temperature and the expansion of the part, the form of the part between the points, stylus offsets, extensions and probe changes are not in this model.";
const WHOLE: &str = "The measured value has to be the whole length or diameter. For a deviation from the nominal length the limit would be that of a very short length, and too small.";
const REPEATED: &str = "The repeatability is added although the length error of the datasheet contains one, seen on an ideal length. On a real part it can be larger, so this is on the safe side.";
const TWICE: &str = "The size error of the probe is added to the length error although a part of it is in there already, which is on the safe side.";

/// Largest repeatability and size error, in metres: beyond is a slip in the unit.
const MOST_METRES: f64 = 1e-3;

/// The length error of a datasheet, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LengthError {
    /// The constant part.
    pub a: f64,
    /// The growth with the length, zero for none.
    pub slope: f64,
}

/// A decimal above zero without sign, exponent or comma.
fn decimal(s: &str) -> Option<f64> {
    let plain = s.bytes().all(|b| b.is_ascii_digit() || b == b'.') && s.bytes().any(|b| b.is_ascii_digit());
    s.parse().ok().filter(|x: &f64| plain && *x > 0.0 && x.is_finite())
}

/// A text without the unit behind it, and the micrometres of that unit.
fn unit_behind(s: &str) -> (&str, Option<f64>) {
    const UNITS: [(&str, f64); 4] = [("um", 1.0), ("\u{b5}m", 1.0), ("\u{3bc}m", 1.0), ("mm", 1e3)];
    let found = UNITS.iter().find_map(|(unit, times)| Some((s.strip_suffix(unit)?, *times)));
    found.map_or((s, None), |(s, times)| (s, Some(times)))
}

impl LengthError {
    /// Reads `A`, `A + L/K`, `A + B L/K` or `A + C L`, in either order, with um or mm behind the constant part or behind
    /// all of it, and L in mm; also with a name in front, in brackets and with a sign for both sides. Without a unit it
    /// is refused, because datasheets are written in both. What is wrong is said.
    pub fn parse(written: &str) -> Result<LengthError, &'static str> {
        const FORM: &str = "write it as the datasheet has it, with L in mm";
        // A blank inside a number could be a lost decimal point, or a separator of thousands.
        let numeric = |w: &str, end: bool| {
            let c = if end { w.chars().next_back() } else { w.chars().next() };
            c.is_some_and(|c| c.is_ascii_digit() || c == '.')
        };
        let s = written.replace(['\u{b7}', '\u{d7}'], "*");
        let words: Vec<&str> = s.split_whitespace().collect();
        if words.windows(2).any(|w| matches!(w, [a, b] if numeric(a, true) && numeric(b, false))) {
            return Err("there is a blank inside a number");
        }
        let s = words.concat();
        let s =
            match s.split_once('=') {
                // The same test with a stylus that reaches out has a limit of its own.
                Some((name, _)) if name.contains("150") => return Err(
                    "this is the error with a stylus offset of 150 mm; the model is for an offset of 0 (E0), and a \
                            stylus that reaches out has a larger one that is not in it",
                ),
                Some((_, value)) => value,
                None => &s,
            };
        if s.starts_with("max") || s.starts_with("MAX") {
            return Err("of two limits give the one that is larger at your length");
        }
        if s.contains(',') && !s.contains("Linmm") {
            return Err("write a decimal point and no comma");
        }
        let s = ["(Linmm)", "(LINMM)", "[Linmm]", ",Linmm", ";Linmm"]
            .iter()
            .find_map(|remark| s.strip_suffix(remark))
            .unwrap_or(s);
        // Said before a missing unit, which would be the wrong cause.
        let small = s.to_lowercase();
        if ["linm", "linm)", "linm]", "/m"].iter().any(|end| small.ends_with(end)) {
            return Err("give the growth for L in mm: 3 um for each metre are L/333, or 3L/1000");
        }
        if ["um", "mm"].iter().any(|u| small.ends_with(u) && !s.ends_with(u)) {
            return Err("write the unit in small letters, um or mm");
        }
        let (s, behind) = unit_behind(s);
        let s = ["\u{b1}", "+-", "+/-"].iter().find_map(|sign| s.strip_prefix(sign)).unwrap_or(s);
        let s = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(s);
        let (a, growth) = match s.split_once('+') {
            None => (s, None),
            Some((growth, a)) if growth.contains('L') => (a, Some(growth)),
            Some((a, growth)) => (a, Some(growth)),
        };
        let (a, at_constant) = unit_behind(a);
        let times = match (behind, at_constant) {
            (Some(one), Some(other)) if one != other => return Err("it has two units"),
            (Some(times), _) | (None, Some(times)) => times,
            (None, None) => {
                return Err("the unit is missing, and datasheets are written in um or in mm: write the one of the \
                            datasheet behind it")
            }
        };
        let slope = match growth {
            None => 0.0,
            Some(g) => {
                let (b, k) = g.split_once('L').ok_or(FORM)?;
                let b = if b.is_empty() { 1.0 } else { decimal(b.strip_suffix('*').unwrap_or(b)).ok_or(FORM)? };
                let k = if k.is_empty() { 1.0 } else { k.strip_prefix('/').and_then(decimal).ok_or(FORM)? };
                // um for each mm are thousandths.
                b / (k * 1e3) * times
            }
        };
        let a = decimal(a).ok_or(FORM)? * times;
        if a < LEAST {
            return Err(
                "the constant part is below 0.1 um, which no such machine has; if the datasheet is in mm, write mm \
                        behind it, such as 0.0015 + L/333000 mm",
            );
        }
        if a > MOST[0] {
            return Err("the constant part is above 1 mm, which is no coordinate measuring machine");
        }
        if slope > MOST[1] {
            return Err("it grows by more than 100 um for each metre; L is in mm, so L/333 are 3 um for each metre");
        }
        Ok(LengthError { a: a / 1e6, slope })
    }

    /// The limit at a length.
    pub fn at(&self, length: f64) -> f64 {
        self.a + length * self.slope
    }
}

impl std::fmt::Display for LengthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} um", tidy(self.a * 1e6))?;
        if self.slope > 0.0 {
            write!(f, " + {} um for each metre", tidy(self.slope * 1e6))?;
        }
        Ok(())
    }
}

/// Six significant digits without zeros at the end.
fn tidy(x: f64) -> f64 {
    format!("{x:.5e}").parse().unwrap_or(x)
}

struct Built<'a> {
    name: &'a str,
    semver: &'a str,
    source: SourceRef,
    e0: LengthError,
    size: Option<f64>,
    u_repeat: f64,
}

impl Built<'_> {
    fn model(self) -> Result<UncertaintyModel, BusError> {
        let (m, one) = (UnitCode::Metre, UnitCode::One);
        let kind = |unit| if unit == m { "length" } else { "ratio" }.to_owned();
        let named = |id: &str, unit| match id {
            INDICATION if self.e0.slope > 0.0 => UNSIGNED.to_owned(),
            LENGTH_ERROR | SIZE_ERROR => IN_LIMIT.to_owned(),
            _ => kind(unit),
        };
        let at = |node: &str, port: &str| Endpoint { node: node.into(), port: port.into() };
        let within = || {
            let end = |value| Quantity { value, unit: one };
            Distribution::rect(end(-1.0), end(1.0)).map_err(|_| internal("the distribution"))
        };
        let q = |value| Quantity { value, unit: m };
        let repeat = Distribution::normal(q(0.0), q(self.u_repeat));
        let repeat = repeat.map_err(|_| schema("bad_uncertainty: u_repeat is out of range"))?;

        let mut rows = vec![(INDICATION, m, repeat, 1.0), (LENGTH_ERROR, one, within()?, self.e0.a)];
        if let Some(p) = self.size {
            rows.push((SIZE_ERROR, one, within()?, p));
        }
        let (mut inputs, mut edges, mut ports, mut terms) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let port = |name: &str, unit| InPort { name: name.into(), quantity_kind: named(name, unit), unit, arity: 1 };
        for (id, unit, distribution, factor) in rows {
            let source = Some(self.source.clone());
            inputs.push(InputNode { id: id.into(), quantity_kind: named(id, unit), unit, distribution, source });
            edges.push(Edge { from: at(id, "value"), to: at(TOTAL, id) });
            ports.push(port(id, unit));
            terms.push(Term { port: id.into(), unit, factor });
        }
        let operator = |id: &str, algorithm: &str, params: Json, ports_in, out: &str| {
            let (name, version) = algorithm.split_once('@').unwrap_or_default();
            OperatorNode {
                id: id.into(),
                algorithm_id: name.into(),
                algorithm_version: version.into(),
                params,
                ports_in,
                ports_out: vec![OutPort { name: out.into(), quantity_kind: kind(m), unit: m }],
            }
        };
        let mut operators = Vec::new();
        if self.e0.slope > 0.0 {
            let power = |port: &str, unit| Power { port: port.into(), unit, power: 1 };
            let powers = vec![power(INDICATION, m), power(LENGTH_ERROR, one)];
            let params = ProductParams::new(self.e0.slope, powers, m).map_err(|e| internal(e.code()))?;
            let ins = vec![port(INDICATION, m), port(LENGTH_ERROR, one)];
            operators.push(operator(GROWTH, product::ALGORITHM_ID, params.to_json(), ins, product::OUTPUT_PORT));
            edges.extend([INDICATION, LENGTH_ERROR].map(|id| Edge { from: at(id, "value"), to: at(GROWTH, id) }));
            edges.push(Edge { from: at(GROWTH, product::OUTPUT_PORT), to: at(TOTAL, GROWTH) });
            ports.push(port(GROWTH, m));
            terms.push(Term { port: GROWTH.into(), unit: m, factor: 1.0 });
        }
        let params = LinearParams::new(terms, m).map_err(|e| internal(e.code()))?;
        operators.push(operator(TOTAL, linear::ALGORITHM_ID, params.to_json(), ports, linear::OUTPUT_PORT));
        edges.push(Edge { from: at(TOTAL, linear::OUTPUT_PORT), to: at("result", "value") });
        let parts = ModelParts {
            name: self.name.to_owned(),
            semver: self.semver.to_owned(),
            inputs,
            operators,
            outputs: vec![OutputNode { id: "result".into(), quantity_kind: kind(m), unit: m, characteristic: None }],
            edges,
            correlations: Vec::new(),
        };
        UncertaintyModel::new(parts).map_err(|e| schema(&format!("the model: {e}")))
    }
}

/// The model for what `params` names, made for a caller of the kind `author`, with the lines about its terms.
pub fn derive_cmm_model(params: &CValue, author: &str) -> Result<(Answer, Vec<String>), BusError> {
    let said = |key: &str| match member(params, &[key]) {
        Some(CValue::Str(s)) => Ok(Some(s.as_str())),
        None | Some(CValue::Null) => Ok(None),
        Some(_) => Err(schema(&format!("{key} must be a text"))),
    };
    let must = |key: &str| said(key)?.ok_or_else(|| schema(&format!("{key} must be given")));
    let written = must("e0")?;
    let e0 = LengthError::parse(written).map_err(|why| {
        schema(&format!(
            "bad_e0: {why}. For example 1.5 um, 1.5 + L/333 um or 0.0015 + L/333000 mm, always with L in mm"
        ))
    })?;
    let u_repeat = needed(params, "u_repeat")?;
    let size = uncertainty(params, "p_size")?;
    for (key, u) in [("u_repeat", Some(u_repeat)), ("p_size", size)] {
        if u.is_some_and(|u| u > MOST_METRES) {
            return Err(schema(&format!(
                "bad_uncertainty: {key} is a length in metres and more than 1 mm; 0.2 um is 0.0000002, or 0.2um on the command line"
            )));
        }
    }
    match (must("task")?, size) {
        ("length", None) | ("diameter", Some(_)) => {}
        ("length", Some(_)) => {
            return Err(schema(
                "size_error_not_for_a_length: p_size is for diameters; the length error has it for lengths",
            ))
        }
        ("diameter", None) => {
            return Err(schema(
                "size_error_needed: a diameter needs p_size, the size error of the single-stylus test in the datasheet",
            ))
        }
        _ => return Err(schema("task is length or diameter")),
    }
    let shown = uncertainty(params, "at")?;

    let term = |[symbol, _, clause]: [&str; 3], limit: &str| {
        format!("{symbol} ({clause}) = {limit}: rectangular within the limit, provisional")
    };
    let at = e0.at(SHOWN_AT);
    let far = if e0.slope > 0.0 { format!(" and at {} +-{}", mm(FAR), mm(e0.at(FAR))) } else { String::new() };
    let mut terms = vec![
        format!("at {} the length error is +-{}{}; compare that with the datasheet", mm(SHOWN_AT), mm(at), far),
        term(LENGTH_TERM, &e0.to_string()),
    ];
    terms.extend(size.map(|p| term(SIZE_TERM, &mm(p))));

    terms.push(format!("repeatability: a standard uncertainty of {} as stated", mm(u_repeat)));

    let semver = said("semver")?.unwrap_or(DEFAULT_SEMVER);
    let source = obj([
        ("command", text(DERIVE_CMM_MODEL)),
        ("datasheet", text(said("source")?.unwrap_or_default())),
        ("e0", text(written)),
        ("p_size", size.map_or(CValue::Null, num)),
        ("table", text(TABLE)),
        ("u_repeat", num(u_repeat)),
    ]);
    let bytes = to_canonical_bytes(&source).map_err(|e| internal(&e.to_string()))?;
    let source =
        SourceRef { kind: InputSourceKind::Declared, digest: fid_project::value_digest(&bytes), author: author.into() };
    let model = Built { name: must("name")?, semver, source, e0, size, u_repeat }.model()?;

    let mut numbers = Vec::new();
    if let Some(length) = shown {
        let root = f::sqrt(3.0).map_err(numeric)?;
        let u = red::norm2(&[u_repeat, e0.at(length) / root, size.unwrap_or(0.0) / root]).map_err(numeric)?;
        numbers = vec![("at", length), ("limit", e0.at(length)), ("u", u)];
    }
    let mut map = vec![format!("{INDICATION}:value"), format!("{LENGTH_ERROR}:model")];
    map.extend(size.map(|_| format!("{SIZE_ERROR}:model")));
    let mut assumptions = vec![CLAIM, EVEN, LEFT_OUT, REPEATED];
    assumptions.extend(size.map(|_| TWICE));
    // A limit that is the same at every length is right for a deviation as well.
    if e0.slope > 0.0 {
        assumptions.push(WHOLE);
    }
    let assumptions = assumptions.into_iter().map(str::to_owned).collect();
    let mut doubts = Vec::new();
    for (what, limit, least) in [("length error", Some(at), BEST), ("size error", size, LEAST_SIZE)] {
        if let Some(limit) = limit.filter(|limit| *limit < least) {
            doubts.push(format!(
                "A {what} of {} is smaller than all but the best machines in a laboratory have. Check the unit of the datasheet, mm or um",
                mm(limit)
            ));
        }
    }
    if e0.slope > 0.0 && e0.slope < LEAST_GROWTH {
        doubts.push(format!(
            "The length error grows by only {} for each metre, which no such machine reaches. Check the L part of the datasheet: L is in mm, so 0.003 mm for each metre are L/333 um or L/333000 mm",
            mm(e0.slope)
        ));
    }
    for (what, u) in [("repeatability", Some(u_repeat)), ("size error", size)] {
        if let Some(u) = u.filter(|u| *u > POOR) {
            doubts.push(format!(
                "A {what} of {} is a lot for a coordinate measuring machine. Check its unit: a number without one is in metres",
                mm(u)
            ));
        }
    }
    Ok((Answer { model, map, assumptions, doubts, numbers }, terms))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_length_error_is_read_as_datasheets_write_it() {
        for (s, a, k) in [
            ("1.5 + L/333 um", 1.5, 1.0 / 333.0),
            (" 1.5+3L/1000 um", 1.5, 0.003),
            ("2.5 + L / 300 um", 2.5, 1.0 / 300.0),
            ("2.5 + 4 * L/1000 \u{b5}m", 2.5, 0.004),
            ("1.9 um", 1.9, 0.0),
            ("0.0015 + L/333000 mm", 1.5, 1.0 / 333.0),
            ("0.0019mm", 1.9, 0.0),
            ("MPE_E0 = 1.5 + L/333 um", 1.5, 1.0 / 333.0),
            ("E0,MPE = +-(1.5 + L/333) um", 1.5, 1.0 / 333.0),
            ("1.5 + L/333 um (L in mm)", 1.5, 1.0 / 333.0),
            ("1.5 + L/333 um, L in mm", 1.5, 1.0 / 333.0),
            ("1.5 + L/333 um (L IN MM)", 1.5, 1.0 / 333.0),
            ("1.5 + L/333 um [L in mm]", 1.5, 1.0 / 333.0),
            ("L/333 + 1.5 um", 1.5, 1.0 / 333.0),
            ("1.5 um + L/333", 1.5, 1.0 / 333.0),
            ("0.02 + L/50000 mm", 20.0, 0.02),
            ("0.02 mm + L/50000", 20.0, 0.02),
            ("0.02 mm + L/50000 mm", 20.0, 0.02),
            ("1.5 + 0.003L um", 1.5, 0.003),
            ("1.5\t+ 3\u{b7}L/1000 um", 1.5, 0.003),
            ("1.5 + 3 \u{d7} L/1000 um", 1.5, 0.003),
            ("\u{b1}(1.5 + L/333) um", 1.5, 1.0 / 333.0),
            ("+-1.5 + L / 333 um", 1.5, 1.0 / 333.0),
        ] {
            let read = LengthError::parse(s).unwrap();
            assert!((read.a / (a * 1e-6) - 1.0).abs() < 1e-15 && (read.slope - k * 1e-3).abs() < 1e-18, "{s} {read:?}");
        }
        for s in [
            "",
            "1,5 + L/333 um",
            "1.5 + L um",
            "1.5 + L/0 um",
            "0 + L/333 um",
            "-1.5 um",
            "1.5 + 333/L um",
            "1.5 - L/333 um",
            "1e3 um",
            "L/333 um",
            "1.5 + L/333 mm",
            "1.5 + L/333 + 1 um",
            "5000 um",
            "1.5 + 100L/3 um",
            "1.5.2 um",
            "inf um",
            "1 5 + L/333 um",
            "1.5 + L/3 33 um",
            "1. 5 um",
            "(1.5 + L/333 um",
            "1.5 + L/1 000 um",
            // Millimetres, and L in metres.
            "0.0015 + L/333000 um",
            "1.5 + L/0.333 um",
            "1.500 + L/3.000 um",
            "0.02 + L/50000 um",
            "1.5 + L/1 um",
            ". um",
            // Two units.
            "0.5 um + L/333 mm",
            "0.002 mm + L/333 um",
        ] {
            assert!(LengthError::parse(s).is_err(), "{s}");
        }
        for (s, why) in [
            ("1,5 + L/333 um", "decimal point"),
            ("0.0015 + L/333000 um", "mm behind it"),
            ("1.5 + L/3 um", "L is in mm"),
            ("MPE_E150 = 2.5 + L/300", "150 mm"),
            ("max(1.5; 1.0 + L/300)", "of two limits"),
            ("5000 um", "above 1 mm"),
            // A datasheet in mm was read as um: 0.2 um at 100 mm and not 22 um.
            ("0.2 + L/50000", "the unit is missing"),
            ("1.5 + L/333", "the unit is missing"),
            ("1.5 + L/333 (L in mm)", "the unit is missing"),
            ("0.5 um + L/333 mm", "two units"),
            ("1.5 + L/333 um (L in m)", "for L in mm"),
            ("1.5 um + 3 um/m", "for L in mm"),
            ("1.5 + L/333 UM", "small letters"),
            ("1.5 + L/333 Um", "small letters"),
            ("1.5 + L/333 um [L in m]", "for L in mm"),
            ("1.5 + L/333 um; L in m", "for L in mm"),
        ] {
            assert!(LengthError::parse(s).unwrap_err().contains(why), "{s}");
        }
    }
}
