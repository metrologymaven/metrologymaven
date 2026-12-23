//! What was measured in the project itself, as a report shows it: the distances and angles of
//! `construct.relate_elements@1` with their nominal and limits.
//!
//! The number is one of metres or radians and has no digits of its own. It gets as many as its nominal and
//! limits have, at least those that reports use for the unit, and more only where a rounded number would seem
//! to be within a limit that the value is beyond. The table of results of a template is made by the same
//! formatter from the same numbers, so both say the same.

use super::data::{difference, negated, Place, Unit};
use crate::interop::{fields, get, text, Fields};
use fid_bus::error::BusError;
use fid_canon::CValue::{self, Arr, Num, Obj, Str};
use fid_io_res::trans::model::decimal_places;
use fid_num::fmt::{format, FormatSpec, Limits, Precision, SideOutcome, MAX_DECIMALS};
use fid_num::kdec::Decimal;
use fid_project::{Tree, Uuid};
use fid_report::fmt::DefaultDecimals;

/// A number as a person wrote it, in the unit in which the report shows it.
type Written = Option<String>;

/// The value of a relation. Numbers are in [`Relation::unit`].
pub(super) struct Relation {
    pub unit: &'static str,
    pub nominal: Written,
    pub lower: Written,
    pub upper: Written,
    pub decimals: usize,
    /// In metres or radians.
    pub si: f64,
    pub value: String,
    pub deviation: Written,
    pub place: Place,
    /// Nominal and deviations in their own units, if these cannot be written exactly in one unit.
    pub asked: Option<String>,
    /// How it was measured: what, and between which elements.
    pub what: String,
    pub between: Vec<Uuid>,
    pub algorithm: String,
}

/// What a unit is in the smallest one of its kind, nanometres or seconds of arc, and the unit in which reports
/// show it.
fn steps(unit: &str) -> Option<(u128, &'static str)> {
    Some(match unit {
        "nm" => (1, "um"),
        "um" => (1_000, "um"),
        "mm" => (1_000_000, "mm"),
        "cm" => (10_000_000, "mm"),
        "m" => (1_000_000_000, "m"),
        "thou" => (25_400, "in"),
        "in" => (25_400_000, "in"),
        "ft" => (304_800_000, "in"),
        "arcsec" => (1, "deg"),
        "arcmin" => (60, "deg"),
        "gon" => (3_240, "deg"),
        "deg" => (3_600, "deg"),
        _ => return None,
    })
}

/// `12.500 mm` as its number and its unit.
fn apart(written: &str) -> (&str, &str) {
    let end = written.find(|c: char| !(c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))).unwrap_or(written.len());
    let (number, unit) = written.split_at_checked(end).unwrap_or((written, ""));
    (number.strip_prefix('+').unwrap_or(number), unit.trim())
}

/// `number` as digits with a point, with all its places.
fn plain(number: &Decimal) -> Option<String> {
    let sign = if number.is_negative() && !number.is_zero() { "-" } else { "" };
    let places = usize::try_from(-number.exp10()).unwrap_or(0);
    let zeros = usize::try_from(number.exp10()).unwrap_or(0);
    let digits = format!("{}{}", number.coeff(), "0".repeat(zeros.min(40)));
    let digits = format!("{digits:0>width$}", width = places + 1);
    let (before, after) = digits.split_at_checked(digits.len() - places)?;
    Some(if places == 0 { format!("{sign}{before}") } else { format!("{sign}{before}.{after}") })
}

/// `written` in the unit `to`, if it can be written exactly there.
fn exactly(written: &str, to: &str) -> Written {
    /// Decimals that a quotient may need more than the number has.
    const MORE: u32 = 12;
    let (number, unit) = apart(written);
    if unit == to {
        return Some(number.to_owned());
    }
    let ((of, one), (per, other)) = (steps(unit)?, steps(to)?);
    if (one == "deg") != (other == "deg") {
        return None;
    }
    let number = Decimal::parse(number).ok()?;
    let whole = number.coeff().checked_mul(of)?.checked_mul(10_u128.pow(MORE))?;
    if whole % per != 0 {
        return None;
    }
    let (mut digits, mut power) = (whole / per, number.exp10() - i32::try_from(MORE).ok()?);
    // Without the zeros that only the division needed.
    while digits % 10 == 0 && digits != 0 && power < 0 {
        (digits, power) = (digits / 10, power + 1);
    }
    plain(&Decimal::new(number.is_negative(), digits, if digits == 0 { 0 } else { power }).ok()?)
}

/// Nominal, lower and upper limit in one unit.
fn target(target: &Fields, unit: &str) -> Option<[Written; 3]> {
    let given = |key: &str| match target.get(key) {
        Some(Str(written)) => exactly(written, unit).map(Some),
        _ => Some(None),
    };
    let nominal = given("nominal")?;
    let limit = |key: &str| match (given(key)?, &nominal) {
        (Some(deviation), Some(nominal)) => difference(nominal, &negated(&deviation)).map(Some),
        _ => Some(None),
    };
    let (lower, upper) = (limit("lower_deviation")?, limit("upper_deviation")?);
    Some([nominal, lower, upper])
}

/// The variant of an algorithm in words: `distance, plane to plane`.
fn words(algorithm: &str) -> String {
    let name = algorithm.split('@').next().unwrap_or(algorithm).trim_start_matches("construct.relate.");
    if name == "deviation_along" {
        return "distance in one direction, centre to centre".to_owned();
    }
    let (what, pair) = match name.strip_suffix("_angle") {
        Some(pair) => ("angle", pair),
        None => ("distance", name.strip_suffix("_distance").unwrap_or(name)),
    };
    match pair.split_once('_') {
        Some((one, other)) => format!("{what}, {one} to {other}"),
        None => algorithm.to_owned(),
    }
}

impl Relation {
    /// Reads the value of a `relation.length` or `relation.angle`. `None` if this version cannot show it.
    pub fn read(value: &CValue) -> Result<Option<Relation>, BusError> {
        let value = fields(value)?;
        let (si, usual) = match (value.get("length"), value.get("angle")) {
            (Some(Num(length)), _) => (*length, "mm"),
            (_, Some(Num(angle))) => (*angle, "deg"),
            _ => return Ok(None),
        };
        let asked = value.get("target").and_then(|t| if let Obj(t) = t { Some(t) } else { None });
        let unit = asked
            .and_then(|t| if let Some(Str(nominal)) = t.get("nominal") { Some(apart(nominal).1) } else { None })
            .map(|unit| if unit == "rad" { "rad" } else { steps(unit).map_or(usual, |(_, shown)| shown) })
            .unwrap_or(usual);
        let read = match asked {
            Some(asked) => target(asked, unit),
            None => Some([None, None, None]),
        };
        let as_written = || {
            let of = |key| asked.and_then(|t| if let Some(Str(s)) = t.get(key) { Some(s.as_str()) } else { None });
            let parts = [("nominal", "nominal"), ("lower_deviation", "lower"), ("upper_deviation", "upper")];
            parts.into_iter().filter_map(|(key, word)| Some(format!("{word} {}", of(key)?))).collect::<Vec<_>>()
        };
        let not_exact = read.is_none().then(|| as_written().join(", "));
        let [nominal, lower, upper] = read.unwrap_or_default();
        let algorithm = text(value, "algorithm")?.to_owned();
        let Arr(inputs) = get(value, "inputs")? else { return Ok(None) };
        let between = inputs.iter().filter_map(|i| Uuid::parse(text(fields(i).ok()?, "element").ok()?).ok()).collect();

        let Some(of_unit) = Unit::of(unit) else { return Ok(None) };
        let places = [&nominal, &lower, &upper].into_iter().flatten().filter_map(|n| decimal_places(n)).max();
        let usual = DefaultDecimals::initial().get(of_unit.shown).unwrap_or(0);
        let decimals = places.unwrap_or(0).max(usize::from(usual)).min(usize::from(MAX_DECIMALS));
        let number = |si: f64, limits: Option<Limits>| {
            let spec = FormatSpec {
                formatter: of_unit.kind.formatter(),
                unit: of_unit.shown,
                precision: Precision::Decimals(u8::try_from(decimals).unwrap_or(MAX_DECIMALS)),
                limits,
            };
            format(si, &spec).ok()
        };
        // A value whose binary number is the one nearest to the limit is on it, and inside.
        let beside =
            |limit: &Written| limit.as_deref().filter(|n| of_unit.si(n) != Some(si)).and_then(|n| of_unit.scaled(n));
        let limits = Limits { lower: beside(&lower), upper: beside(&upper) };
        let limits = (limits.lower.is_some() || limits.upper.is_some()).then_some(limits);
        let Some(shown) = number(si, limits) else { return Ok(None) };
        let place = match shown.side {
            _ if not_exact.is_some() => Place::Unknown,
            SideOutcome::AboveUpper => Place::Above,
            SideOutcome::BelowLower => Place::Below,
            SideOutcome::Undecidable => Place::Unknown,
            _ if lower.is_none() && upper.is_none() => Place::NoLimits,
            _ => Place::Inside,
        };
        // Of the number that the report shows, so that a person can check it.
        let deviation = nominal.as_deref().and_then(|nominal| difference(&shown.value, nominal));
        Ok(Some(Relation {
            unit,
            nominal,
            lower,
            upper,
            decimals,
            si,
            value: shown.value,
            deviation,
            place,
            asked: not_exact,
            what: words(&algorithm),
            between,
            algorithm,
        }))
    }
}

/// The name of an element as a sentence can use it.
pub(super) fn name(tree: &Tree, id: &Uuid) -> String {
    match tree.element(id).map(|e| e.name().as_untrusted_str().trim()) {
        None => "not in the project any more".to_owned(),
        Some("") => format!("without a name ({id})"),
        Some(name) => name.to_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn relation(kind: &str, si: f64, asked: [Option<&str>; 3]) -> Relation {
        let member =
            |key: &str, value: Option<&str>| (key.to_owned(), value.map_or(CValue::Null, |v| Str(v.to_owned())));
        let [nominal, lower, upper] = asked;
        let target = Obj([
            member("nominal", nominal),
            member("lower_deviation", lower),
            member("upper_deviation", upper),
        ]
        .into());
        let target = if nominal.is_some() { target } else { CValue::Null };
        let value = Obj([
            (kind.to_owned(), Num(si)),
            ("algorithm".to_owned(), Str("construct.relate.plane_plane_distance@1.0.0".to_owned())),
            ("inputs".to_owned(), Arr(vec![])),
            ("target".to_owned(), target),
        ]
        .into());
        Relation::read(&value).unwrap().unwrap()
    }

    /// Limits are the exact sums, a value on a limit is inside, and one beyond it is never rounded onto it.
    #[test]
    fn a_length_is_compared_with_the_exact_limits() {
        for (si, asked, value, deviation, limits, place) in [
            (0.02001, ["20 mm", "-0.05 mm", "0.05 mm"], "20.010", "0.010", ["19.95", "20.05"], Place::Inside),
            (0.02005, ["20 mm", "-0.05 mm", "0.05 mm"], "20.050", "0.050", ["19.95", "20.05"], Place::Inside),
            (0.0200503, ["20 mm", "-0.05 mm", "0.05 mm"], "20.0503", "0.0503", ["19.95", "20.05"], Place::Above),
            (0.0199, ["20.0000 mm", "-50 um", "+50 um"], "19.9000", "-0.1000", ["19.9500", "20.0500"], Place::Below),
            (0.0254, ["1 in", "-1 thou", "0.001 in"], "1.0000", "0.0000", ["0.999", "1.001"], Place::Inside),
            (0.1, ["10 cm", "-1 mm", "1 mm"], "100.000", "0.000", ["99", "101"], Place::Inside),
        ] {
            let r = relation("length", si, asked.map(Some));
            assert_eq!((r.value.as_str(), r.deviation.as_deref()), (value, Some(deviation)), "{asked:?}");
            assert_eq!([r.lower.as_deref(), r.upper.as_deref()], limits.map(Some), "{asked:?}");
            assert!(r.place == place && r.asked.is_none(), "{asked:?}");
        }
        let r = relation("length", 0.02001, [None; 3]);
        assert!(r.value == "20.010" && r.unit == "mm" && r.place == Place::NoLimits && r.deviation.is_none());
        let r = relation("length", 0.02001, [Some("20 mm"), None, Some("0 mm")]);
        assert!(r.lower.is_none() && r.upper.as_deref() == Some("20") && r.place == Place::Above);
    }

    #[test]
    fn an_angle_is_compared_in_degrees() {
        let right = core::f64::consts::FRAC_PI_2;
        let r = relation("angle", right, [Some("90 deg"), Some("-30 arcmin"), Some("0 deg")]);
        assert_eq!((r.value.as_str(), r.unit), ("90.0000", "deg"));
        assert_eq!([r.lower.as_deref(), r.upper.as_deref()], [Some("89.5"), Some("90")]);
        assert!(r.place == Place::Inside);
        // A third of a degree has no end in decimals: the limits stand there as they were written.
        let r = relation("angle", right, [Some("90 deg"), Some("-20 arcmin"), None]);
        assert!(r.place == Place::Unknown && r.lower.is_none());
        assert_eq!(r.asked.as_deref(), Some("nominal 90 deg, lower -20 arcmin"));
    }

    #[test]
    fn a_relation_is_told_in_words() {
        for (algorithm, said) in [
            ("construct.relate.plane_plane_distance@1.0.0", "distance, plane to plane"),
            ("construct.relate.line_plane_angle@1.0.0", "angle, line to plane"),
            ("construct.relate.point_circle@1.0.0", "distance, point to circle"),
            ("construct.relate.deviation_along@1.0.0", "distance in one direction, centre to centre"),
        ] {
            assert_eq!(words(algorithm), said);
        }
    }
}
