//! `unc.compute_stack@1`: a chain of dimensions with tolerances, added up by worst case, root sum of squares and trials.
//! Spec node `UNC.PROP.STACK`; the numbers are in `fid_kunc::stack`.

use crate::{internal, member, schema};
use fid_bus::error::BusError;
use fid_bus::handler::HandlerError;
use fid_canon::CValue;
use fid_fit_cmd::{num, nums, obj, text};
use fid_kunc::stack::{outside, range, sums, trials, Dimension, Range, Shape, StackError};

/// The command.
pub const COMPUTE_STACK: &str = "unc.compute_stack@1";
/// Most dimensions.
pub const MAX_DIMENSIONS: usize = 50;
/// The number of trials if the call gives none.
pub const DEFAULT_TRIALS: u64 = 100_000;

const WORST: &str = "Worst case: holds whatever the distributions are, as long as every part is within its tolerance.";
const ROOT: &str = "Root sum of squares: needs independent dimensions whose means are in the middle of their tolerances, and as many standard deviations in each tolerance as in the result. A production that is off centre exceeds it.";
const TRIALS: &str = "Trials: need the same, and the distributions that are named for each dimension. Normal means that the half width is three standard deviations; parts outside the tolerance are not sorted out. The range holds 99.73 % of the sums.";

/// The units and their factor to metres: a multiplication or a division, so that a decimal is rounded once.
const UNITS: [(&str, f64, f64); 4] = [("mm", 1.0, 1e3), ("um", 1.0, 1e6), ("m", 1.0, 1.0), ("in", 0.0254, 1.0)];

struct Unit {
    name: &'static str,
    times: f64,
    over: f64,
}

impl Unit {
    fn find(s: &str) -> Option<Unit> {
        let found = UNITS.iter().find(|(name, ..)| *name == s);
        found.map(|(name, times, over)| Unit { name, times: *times, over: *over })
    }

    fn metres(&self, x: f64) -> f64 {
        x * self.times / self.over
    }

    fn show(&self, metres: f64) -> String {
        format!("{:.4}", metres / self.times * self.over)
    }
}

/// A decimal with an optional sign, without exponent or comma.
fn decimal(s: &str) -> Option<f64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    let plain = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') && digits.bytes().any(|b| b.is_ascii_digit());
    s.parse().ok().filter(|x: &f64| plain && x.is_finite() && x.abs() <= 1e9)
}

/// `<+ or -> <name> <nominal> <deviations> [normal|rectangular]`.
fn line(s: &str, unit: &Unit, shape: Shape) -> Option<(String, Dimension)> {
    let mut words: Vec<&str> = s.split_whitespace().collect();
    let shape = match words.last() {
        Some(&"normal") => Shape::Normal,
        Some(&"rectangular") => Shape::Rectangular,
        _ => shape,
    };
    if matches!(words.last(), Some(&"normal" | &"rectangular")) {
        words.pop();
    }
    let (minus, name, nominal, deviations) = match words.as_slice() {
        [sign @ ("+" | "-"), name, nominal, deviations @ ..] => (*sign == "-", *name, *nominal, deviations),
        _ => return None,
    };
    // Two lines run together would read as one with the deviation of the other.
    if name.starts_with(['+', '-']) || name.chars().count() > 40 {
        return None;
    }
    let signed = |s: &str| if s.starts_with(['+', '-']) || s == "0" { decimal(s) } else { None };
    let (upper, lower) = match deviations {
        [one] => {
            let t = one.strip_prefix("+-").or_else(|| one.strip_prefix('\u{b1}'))?;
            let t = decimal(t).filter(|_| !t.starts_with(['+', '-']))?;
            (t, -t)
        }
        [upper, lower] => (signed(upper)?, signed(lower)?),
        _ => return None,
    };
    let of = |x| unit.metres(x);
    let made = Dimension { minus, nominal: of(decimal(nominal)?), lower: of(lower), upper: of(upper), shape };
    (upper > lower).then(|| (name.to_owned(), made))
}

/// The answer to `params`. `go_on` is asked between the blocks of trials.
pub fn compute_stack(params: &CValue, go_on: &dyn Fn() -> bool) -> Result<CValue, HandlerError> {
    let said = |key: &str| match member(params, &[key]) {
        Some(CValue::Str(s)) => Ok(Some(s.as_str())),
        None | Some(CValue::Null) => Ok(None),
        Some(_) => Err(schema(&format!("{key} must be a text"))),
    };
    let whole = |key: &str, by_default: u64| match member(params, &[key]) {
        None | Some(CValue::Null) => Ok(by_default),
        Some(CValue::Num(x)) if *x >= 0.0 && x.fract() == 0.0 && *x <= 4_294_967_295.0 => Ok(*x as u64),
        Some(_) => Err(schema(&format!("{key} must be a whole number"))),
    };
    let unit = said("unit")?.and_then(Unit::find).ok_or_else(|| schema("unit is mm, um, m or in"))?;
    let shape = match said("distribution")? {
        None | Some("normal") => Shape::Normal,
        Some("rectangular") => Shape::Rectangular,
        Some(_) => return Err(schema("distribution is normal or rectangular").into()),
    };
    let (seed, count) = (whole("seed", 1)?, whole("trials", DEFAULT_TRIALS)?);
    if !(10_000..=1_000_000).contains(&count) {
        return Err(schema("trials: from 10000 to 1000000").into());
    }
    let limit = |key: &str| -> Result<Option<f64>, BusError> {
        let Some(s) = said(key)? else { return Ok(None) };
        let x = decimal(s.trim()).ok_or_else(|| schema(&format!("bad_limits: {key} is a number in {}", unit.name)))?;
        Ok(Some(unit.metres(x)))
    };
    let (lower, upper) = (limit("lower")?, limit("upper")?);
    if lower.zip(upper).is_some_and(|(l, u)| l >= u) {
        return Err(schema("bad_limits: lower must be below upper").into());
    }

    let written = said("chain")?.ok_or_else(|| schema("chain must be given"))?;
    let (mut names, mut chain): (Vec<String>, Vec<Dimension>) = (Vec::new(), Vec::new());
    let lines = written.split(['\n', ';']).map(str::trim).filter(|l| !l.is_empty());
    for (i, l) in lines.enumerate() {
        if i == MAX_DIMENSIONS {
            return Err(schema(&format!("too_many: a chain has at most {MAX_DIMENSIONS} dimensions")).into());
        }
        let (name, dimension) = line(l, &unit, shape).ok_or_else(|| {
            schema(&format!(
                "bad_line {}: write a sign, a name, the nominal value and the deviations with a decimal point, the larger \
                 first, for example: + housing 50 +0.2 -0; - ring 20 +-0.1",
                i + 1
            ))
        })?;
        if names.contains(&name) {
            return Err(schema(&format!("name_twice {}: {name}", i + 1)).into());
        }
        names.push(name);
        chain.push(dimension);
    }
    if chain.is_empty() {
        return Err(schema("chain must have a dimension").into());
    }

    let failed = |e: StackError| match e {
        StackError::Cancelled => HandlerError::Cancelled,
        StackError::Dist(e) => schema(&format!("the chain cannot be added up: {}", e.code())).into(),
    };
    let s = sums(&chain).map_err(failed)?;
    let sorted = trials(&chain, seed, count, go_on).map_err(failed)?;
    let spread = range(&sorted).ok_or_else(|| internal("no trials"))?;
    let limited = lower.is_some() || upper.is_some();
    let within = |[low, high]: Range| lower.is_none_or(|l| low >= l) && upper.is_none_or(|u| high <= u);

    let ways =
        [("worst_case", "worst case", s.worst), ("rss", "root sum of squares", s.rss), ("trials", "trials", spread)];
    let mut table = vec![
        format!("nominal {} {}, middle of the tolerances {}", unit.show(s.nominal), unit.name, unit.show(s.middle)),
        format!("{:<20} {:>12} {:>12}", unit.name, "lowest", "highest"),
    ];
    let mut out = std::collections::BTreeMap::new();
    for (key, name, [low, high]) in ways {
        let mut row = std::collections::BTreeMap::from([("high".to_owned(), num(high)), ("low".to_owned(), num(low))]);
        let mut said = String::new();
        if limited {
            row.insert("within_limits".to_owned(), CValue::Bool(within([low, high])));
            said = if within([low, high]) { "  within the limits" } else { "  beyond the limits" }.to_owned();
        }
        table.push(format!("{name:<20} {:>12} {:>12}{said}", unit.show(low), unit.show(high)));
        out.insert(key.to_owned(), CValue::Obj(row));
    }
    if limited {
        let bad = outside(&sorted, lower, upper);
        let sentence = if bad == 0 {
            // Three events are what a mean of three leaves out in 5 % of the cases.
            let bound = 3.0 / count as f64;
            out.insert("outside_at_most".to_owned(), num(bound));
            format!("none of {count} trials is outside the limits: at most {bound:.0e} of the sums (95 %)")
        } else {
            let part = bad as f64 / count as f64;
            out.insert("outside".to_owned(), num(part));
            format!("{bad} of {count} trials are outside the limits: {:.3} %", part * 100.0)
        };
        table.push(sentence);
    }
    table.push(format!("{:<20} {:>12} {:>12}", "part of", "worst case", "variance"));
    let mut rows = Vec::new();
    for ((name, w), v) in names.iter().zip(&s.worst_parts).zip(&s.variance_parts) {
        table.push(format!("{name:<20} {:>10.1} % {:>10.1} %", w * 100.0, v * 100.0));
        rows.push(obj([("name", text(name)), ("variance_part", num(*v)), ("worst_case_part", num(*w))]));
    }
    let assumptions = [WORST, ROOT, TRIALS];
    table.extend(assumptions.iter().map(|a| (*a).to_owned()));
    let list = |all: &[&str]| CValue::Arr(all.iter().map(|t| text(t)).collect());
    out.extend([
        ("assumptions".to_owned(), list(&assumptions)),
        ("dimensions".to_owned(), CValue::Arr(rows)),
        ("interpretation".to_owned(), text("provisional")),
        ("limits".to_owned(), nums(&[lower, upper].into_iter().flatten().collect::<Vec<_>>())),
        ("middle".to_owned(), num(s.middle)),
        ("nominal".to_owned(), num(s.nominal)),
        ("printout".to_owned(), CValue::Arr(table.iter().map(|t| text(t)).collect())),
        ("seed".to_owned(), num(seed as f64)),
        ("trials_made".to_owned(), num(count as f64)),
    ]);
    Ok(CValue::Obj(out))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn ask(chain: &str, more: &[(&str, CValue)]) -> Result<CValue, HandlerError> {
        let mut all = vec![("chain", text(chain)), ("unit", text("mm")), ("trials", num(1e4))];
        all.extend(more.iter().cloned());
        let params = CValue::Obj(all.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        compute_stack(&params, &|| true)
    }

    #[test]
    fn lines_are_read_or_named() {
        let good = "+ housing 50 +0.2 -0; - ring 20 +-0.1\n - shaft 29.5 \u{b1}0.1 rectangular;";
        let made = ask(good, &[("lower", text("0.2")), ("upper", text("1"))]).unwrap();
        assert!(
            (member(&made, &["worst_case", "low"]) == Some(&num(0.0003))) || {
                matches!(member(&made, &["worst_case", "low"]), Some(CValue::Num(x)) if (x - 0.0003).abs() < 1e-17)
            }
        );
        assert_eq!(member(&made, &["worst_case", "within_limits"]), Some(&CValue::Bool(true)));
        assert!(member(&made, &["outside"]).is_none());
        assert_eq!(member(&made, &["outside_at_most"]), Some(&num(3e-4)));
        for (chain, code) in [
            ("+ a 1,5 +-0.1", "bad_line 1"),
            ("+ a 1 +-0.1; + b 2", "bad_line 2"),
            ("+ a 1 +0.1 +0.2", "bad_line 1"),
            ("+ a 1 0.2 0.1", "bad_line 1"),
            ("+ a 1 +-0", "bad_line 1"),
            ("+ a 1 +--0.1", "bad_line 1"),
            ("a 1 +-0.1", "bad_line 1"),
            ("+ a 1 +-0.1; - a 2 +-0.1", "name_twice 2"),
            (" ; ", "chain must have"),
        ] {
            assert!(format!("{:?}", ask(chain, &[]).unwrap_err()).contains(code), "{chain}");
        }
        let many: String = (0..51).map(|i| format!("+ d{i} 1 +-0.1;")).collect();
        assert!(format!("{:?}", ask(&many, &[]).unwrap_err()).contains("too_many"));
        let wrong = [("lower", text("2")), ("upper", text("1"))];
        assert!(format!("{:?}", ask("+ a 1 +-0.1", &wrong).unwrap_err()).contains("bad_limits"));
    }
}
