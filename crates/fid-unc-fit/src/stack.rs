//! `unc.compute_stack@1`: a chain of dimensions with tolerances, added up by worst case, root sum of squares and trials.
//! Spec node `UNC.PROP.STACK`; the numbers are in `fid_kunc::stack`.

use crate::{internal, member, schema};
use fid_bus::error::BusError;
use fid_bus::handler::HandlerError;
use fid_canon::CValue;
use fid_fit_cmd::{num, nums, obj, text};
use fid_kunc::stack::{outside, range, range_scatter, sums, trials, Dimension, Range, Shape, StackError};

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

    /// With so many decimals.
    fn show(&self, metres: f64, decimals: usize) -> String {
        let s = format!("{:.decimals$}", metres / self.times * self.over);
        // No minus before a zero.
        if s.bytes().all(|b| matches!(b, b'-' | b'0' | b'.')) {
            s.trim_start_matches('-').to_owned()
        } else {
            s
        }
    }

    /// Decimals that show three digits of the smallest tolerance and every digit that was `written`, at least three and at
    /// most twelve.
    fn decimals(&self, chain: &[Dimension], written: usize) -> usize {
        let halves = chain.iter().map(|d| d.half() / self.times * self.over);
        let places = halves.filter_map(|h| format!("{h:.2e}").split_once('e').and_then(|(_, e)| e.parse::<i32>().ok()));
        let least = places.min().unwrap_or(0);
        usize::try_from(2 - least).unwrap_or(0).max(written).clamp(3, 12)
    }
}

/// The largest number of decimals of the numbers in a text.
fn written_decimals(s: &str) -> usize {
    let numbers = s.split([' ', '\t', '\n', '\r', ';', '+', '-', '\u{b1}']).filter(|w| decimal(w).is_some());
    numbers.filter_map(|w| w.split_once('.')).map(|(_, d)| d.len()).max().unwrap_or(0)
}

/// A decimal with an optional sign, without exponent or comma.
fn decimal(s: &str) -> Option<f64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    let plain = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') && digits.bytes().any(|b| b.is_ascii_digit());
    s.parse().ok().filter(|x: &f64| plain && x.is_finite() && x.abs() <= 1e9)
}

/// `<+ or -> <name> <nominal> <deviations> [normal|rectangular]`.
fn line(s: &str, unit: &Unit, shape: Shape) -> Option<(String, Dimension)> {
    // The two deviations with a stroke between them, and a sign for both sides with a blank behind it.
    let s = s
        .replace("+/-", "+-")
        .replace("/-", " -")
        .replace("/+", " +")
        .replace("\u{b1} ", "\u{b1}")
        .replace("+- ", "+-");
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
    // A name without a letter is a number with a blank in it, such as 1 500, and one with a digit in front or a sign
    // for a product is a factor, which there is none.
    let factor = name.starts_with(|c: char| c.is_ascii_digit())
        || name.contains(['*', '/', '=', '\u{d7}', '\u{b7}', '\u{22c5}']);
    if name.starts_with(['+', '-']) || factor || name.chars().count() > 40 || !name.chars().any(char::is_alphabetic) {
        return None;
    }
    let signed = |s: &str| if s.starts_with(['+', '-']) || s == "0" { decimal(s) } else { None };
    let (upper, lower) = match deviations {
        [one] => {
            let t = one.strip_prefix("+-").or_else(|| one.strip_prefix('\u{b1}'))?;
            let t = decimal(t).filter(|_| !t.starts_with(['+', '-']))?;
            (t, -t)
        }
        // In either order if one is above zero and the other one below.
        [a, b] => match (signed(a)?, signed(b)?) {
            (lower, upper) if lower <= 0.0 && upper >= 0.0 && lower < upper => (upper, lower),
            ends => ends,
        },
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
        let x = decimal(s.trim()).ok_or_else(|| {
            schema(&format!("bad_limits: {key} is a number in {}, at most 1e9, with a decimal point", unit.name))
        })?;
        Ok(Some(unit.metres(x)))
    };
    let (lower, upper) = (limit("lower")?, limit("upper")?);
    if lower.zip(upper).is_some_and(|(l, u)| l >= u) {
        return Err(schema("bad_limits: lower must be below upper").into());
    }

    let written = said("chain")?.ok_or_else(|| schema("chain must be given"))?;
    let (mut names, mut chain): (Vec<String>, Vec<Dimension>) = (Vec::new(), Vec::new());
    // With several lines the number in a refusal is that of the line, as in a file, and else that of the dimension.
    let in_lines = written.trim_end().contains('\n');
    let pieces = written.split('\n').enumerate().flat_map(|(i, l)| l.split(';').map(move |d| (i, d.trim())));
    for (n, (i, l)) in pieces.filter(|(_, l)| !l.is_empty()).enumerate() {
        let i = if in_lines { i } else { n };
        if chain.len() == MAX_DIMENSIONS {
            return Err(schema(&format!("too_many: a chain has at most {MAX_DIMENSIONS} dimensions")).into());
        }
        let (name, dimension) = line(l, &unit, shape).ok_or_else(|| {
            schema(&format!(
                "bad_line {}: write + or -, a name that starts with a letter, the nominal value and the deviations with a decimal point and without a unit, the larger \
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
    let within = |[low, high]: Range| {
        lower.is_none_or(|l| low >= l - s.rounding) && upper.is_none_or(|u| high <= u + s.rounding)
    };
    // The ends of the trials scatter with the seed. Within is said if they are at their widest, and beyond if they are
    // not even at their narrowest.
    let [low_end, high_end] = range_scatter(&sorted).ok_or_else(|| internal("no trials"))?;
    let of_trials = match (within([low_end[0], high_end[1]]), within([low_end[1], high_end[0]])) {
        (true, _) => Some(true),
        (_, false) => Some(false),
        _ => None,
    };

    let ways =
        [("worst_case", "worst case", s.worst), ("rss", "root sum of squares", s.rss), ("trials", "trials", spread)];
    let limits = [("lower", lower), ("upper", upper)];
    let mut digits = written_decimals(written);
    for (key, _) in limits {
        digits = digits.max(said(key)?.map_or(0, written_decimals));
    }
    let mut places = unit.decimals(&chain, digits);
    // What is beyond a limit may not look like the limit.
    let alike = |places: usize| {
        let mut ends = ways.iter().flat_map(|(_, _, [low, high])| [(lower, *low), (upper, *high)]);
        ends.any(|(limit, end)| {
            limit.is_some_and(|l| {
                let apart = l - end;
                !(-s.rounding..=s.rounding).contains(&apart) && unit.show(l, places) == unit.show(end, places)
            })
        })
    };
    while places < 12 && alike(places) {
        places += 1;
    }
    let show = |x| unit.show(x, places);
    let mut table = vec![
        format!("nominal {} {}, middle of the tolerances {}", show(s.nominal), unit.name, show(s.middle)),
        format!("{:<20} {:>12} {:>12}", unit.name, "lowest", "highest"),
    ];
    if limited {
        let [low, high] = limits.map(|(_, x)| x.map_or("none".to_owned(), show));
        table.push(format!("{:<20} {low:>12} {high:>12}", "limits"));
    }
    let mut out = std::collections::BTreeMap::new();
    for (key, name, [low, high]) in ways {
        let mut row = std::collections::BTreeMap::from([("high".to_owned(), num(high)), ("low".to_owned(), num(low))]);
        let mut said = String::new();
        if limited {
            let verdict = if key == "trials" { of_trials } else { Some(within([low, high])) };
            row.extend(verdict.map(|v| ("within_limits".to_owned(), CValue::Bool(v))));
            said = match verdict {
                Some(true) => "  within the limits",
                Some(false) => "  beyond the limits",
                None => "  too close to a limit for this number of trials",
            }
            .to_owned();
        }
        table.push(format!("{name:<20} {:>12} {:>12}{said}", show(low), show(high)));
        out.insert(key.to_owned(), CValue::Obj(row));
    }
    if limited {
        let bad = outside(&sorted, lower, upper);
        let sentence = if bad == 0 {
            // Three events are what a mean of three leaves out in 5 % of the cases.
            let bound = 3.0 / count as f64;
            out.insert("outside_at_most".to_owned(), num(bound));
            // Rounded up.
            format!("none of {count} trials is outside the limits: at most {:.2e} of the sums (95 %)", bound * 1.005)
        } else if bad == count as usize {
            // The same bound from the other side.
            let bound = 1.0 - 3.0 / count as f64;
            out.insert("outside".to_owned(), num(1.0));
            out.insert("outside_at_least".to_owned(), num(bound));
            format!(
                "all of {count} trials are outside the limits: at least {:.2} % of the sums (95 %)",
                bound * 100.0 - 0.0049
            )
        } else {
            let part = bad as f64 / count as f64;
            out.insert("outside".to_owned(), num(part));
            let scatter = fid_num::f::sqrt(part * (1.0 - part) / count as f64).map_err(|_| internal("the scatter"))?;
            out.insert("outside_u".to_owned(), num(scatter));
            let percent = |x: f64| {
                if x > 0.999995 {
                    // Not all of them.
                    "more than 99.999".to_owned()
                } else if x < 1e-4 {
                    format!("{:.1e}", x * 100.0)
                } else {
                    format!("{:.3}", x * 100.0)
                }
            };
            format!(
                "{bad} of {count} trials are outside the limits: {} % with a standard uncertainty of {} %",
                percent(part),
                percent(scatter)
            )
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

    fn printed(v: &CValue) -> String {
        let Some(CValue::Arr(lines)) = member(v, &["printout"]) else { return String::new() };
        lines.iter().filter_map(|l| if let CValue::Str(s) = l { Some(format!("{s}\n")) } else { None }).collect()
    }

    /// A limit that is the end of the worst case is met, in every unit and for every decimal.
    #[test]
    fn a_limit_at_the_worst_case_is_met() {
        let chain = "+ housing 50 +0.2 -0; - ring 20 +-0.1; - shaft 29.5 +-0.1";
        let inside = |v: &CValue, way: &str| member(v, &[way, "within_limits"]).cloned();
        for unit in ["mm", "um", "m", "in"] {
            let at = |l: &str, u: &str| {
                let more = [("lower", text(l)), ("upper", text(u)), ("unit", text(unit))];
                inside(&ask(chain, &more).unwrap(), "worst_case")
            };
            assert_eq!(at("0.3", "0.9"), Some(CValue::Bool(true)), "{unit}");
            assert_eq!(at("0.3000001", "0.9"), Some(CValue::Bool(false)), "{unit}");
        }
        for i in 1..400 {
            let (nominal, t) = (f64::from(i) * 0.37, f64::from(i % 17 + 1) * 0.013);
            let line = format!("+ a {nominal:.2} +-{t:.3}");
            let of = |sign: f64| {
                let whole = (nominal * 100.0).round() * 10.0 + sign * (t * 1000.0).round();
                text(&format!("{:.3}", whole / 1000.0))
            };
            let made = ask(&line, &[("lower", of(-1.0)), ("upper", of(1.0))]).unwrap();
            assert_eq!(inside(&made, "worst_case"), Some(CValue::Bool(true)), "{line}");
        }
    }

    /// What is small is shown, what is close is not decided by the seed, and nothing is zero that is not.
    #[test]
    fn the_table_does_not_mislead() {
        let small = "+ a 0.05 +0.00002 -0.00002; - b 0.04999 +-0.00002";
        let made = printed(&ask(small, &[("unit", text("m"))]).unwrap());
        assert!(made.contains("nominal 0.0000100 m") && made.contains("-0.0000300    0.0000500"), "{made}");
        let four = "+ a 1 +-0.1; - b 1 +-0.1; + c 1 +-0.1; - d 1 +-0.1";
        for seed in 1..6 {
            let made = ask(four, &[("upper", text("0.2")), ("seed", num(f64::from(seed)))]).unwrap();
            assert_eq!(member(&made, &["trials", "within_limits"]), None);
            assert!(printed(&made).contains("too close to a limit"));
        }
        let rare = ask(four, &[("upper", text("0.3")), ("trials", num(1e6))]).unwrap();
        let said = printed(&rare);
        assert!(member(&rare, &["outside"]).is_some() && !said.contains(" 0.000 %"), "{said}");
        let none = printed(&ask("+ a 1 +-0.1", &[("upper", text("2")), ("trials", num(21e3))]).unwrap());
        assert!(none.contains("at most 1.44e-4"), "{none}");
        let all = ask("+ a 10 +-0.1", &[("upper", text("5"))]).unwrap();
        assert!(printed(&all).contains("at least 99.97 %"), "{}", printed(&all));
        assert!(member(&all, &["outside_at_least"]).is_some() && member(&all, &["outside_u"]).is_none());
        let most = ask("+ a 1 +-0.1", &[("lower", text("1.15")), ("trials", num(1e6))]).unwrap();
        assert!(printed(&most).contains(" outside the limits: more than 99.999 %"), "{}", printed(&most));
        // What decides stands in the table, with the limit beside it.
        let more = [("lower", text("9.6234")), ("upper", text("10.6234"))];
        let near = printed(&ask("+ a 10.12345 +-0.5", &more).unwrap());
        assert!(near.contains("10.62340") && near.contains("10.62345  beyond"), "{near}");
        assert_eq!(written_decimals("+ a.b 10.12 +-0.125; - c 1 +0.2 -0"), 3);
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
            ("+ a 1 +-0.1\n\n+ b 2", "bad_line 3"),
            ("+ a 1 +-0.1;\n- b 5 +-0.1;\n+ c 2,5 +-0.1;\n", "bad_line 3"),
            ("+ a 1 +-0.1; - b 5 +-0.1\n+ c 2,5 +-0.1", "bad_line 2"),
            ("+ a 1 +-0.1; + b 2;\n", "bad_line 2"),
            ("+ a 1 +-0.1;;; + b 2", "bad_line 2"),
            ("+ a 1 +0.1 +0.2", "bad_line 1"),
            ("+ a 1 0.2 0.1", "bad_line 1"),
            ("+ a 1 +-0", "bad_line 1"),
            ("+ 1 500 +-0.1", "bad_line 1"),
            ("+ 2*a 10 +-0.1", "bad_line 1"),
            ("+ 2a 10 +-0.1", "bad_line 1"),
            ("+ a*2 10 +-0.1", "bad_line 1"),
            ("+ a 10mm +-0.1", "without a unit"),
            ("+ a 10 -0.1 -0.2 -0.3", "bad_line 1"),
            ("+ 25,4 12 +-0.1", "bad_line 1"),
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

    /// The numbers against those worked out by hand: units, columns, shapes and the scatter of a fraction.
    #[test]
    fn every_number_is_its_own() {
        let x = |v: &CValue, path: &[&str]| {
            let Some(CValue::Num(x)) = member(v, path) else { return f64::NAN };
            *x
        };
        let near = |got: f64, want: f64, within: f64| assert!((got / want - 1.0).abs() < within, "{got} {want}");
        for (unit, metres) in [("mm", 1e-3), ("um", 1e-6), ("m", 1.0), ("in", 0.0254)] {
            let made = ask("+ a 3 +-0.5; - b 1 +-0.1", &[("unit", text(unit))]).unwrap();
            near(x(&made, &["nominal"]), 2.0 * metres, 1e-14);
            near(x(&made, &["worst_case", "high"]), 2.6 * metres, 1e-14);
            near(x(&made, &["rss", "high"]), (2.0 + 0.26_f64.sqrt()) * metres, 1e-14);
        }
        // 0.5 of 0.6 of the worst case, and 0.25 of 0.26 of the variance.
        let made = ask("+ a 3 +-0.5; - b 1 +-0.1", &[]).unwrap();
        let parts = match member(&made, &["dimensions"]) {
            Some(CValue::Arr(parts)) => parts.clone(),
            _ => Vec::new(),
        };
        near(x(&parts[0], &["worst_case_part"]), 0.5 / 0.6, 1e-12);
        near(x(&parts[0], &["variance_part"]), 0.25 / 0.26, 1e-12);
        let line = printed(&made).lines().find(|l| l.starts_with("a ")).unwrap().to_owned();
        assert!(line.find("83.3 %").unwrap() < line.find("96.2 %").unwrap(), "{line}");
        // The 99.73 % of a rectangle are nearly all of it, and those of a normal distribution about its tolerance.
        let width = |chain: &str, more: &[(&str, CValue)]| {
            let made = ask(chain, &[&[("trials", num(1e6))], more].concat()).unwrap();
            x(&made, &["trials", "high"]) - x(&made, &["trials", "low"])
        };
        let sum = "+ a 1 +-0.1; + b 1 +-0.1";
        let rectangles = "+ a 1 +-0.1 rectangular; + b 1 +-0.1 rectangular";
        // Two equal rectangles are a triangle: 0.27 % outside leaves 1 - sqrt(0.0027) of the half width.
        for wide in [width(rectangles, &[]), width(sum, &[("distribution", text("rectangular"))])] {
            near(wide, 0.4e-3 * (1.0 - 0.0027_f64.sqrt()), 0.005);
        }
        near(width(sum, &[]), 0.2e-3 * 2f64.sqrt(), 0.01);
        // Worked out from the distribution function of the sum.
        near(width("+ a 1 +-0.1 rectangular; + b 1 +-0.1 normal", &[]), 0.334502e-3, 0.01);
        let made = ask("+ a 1 +-0.1", &[("upper", text("1")), ("trials", num(4e4))]).unwrap();
        near(x(&made, &["outside"]), 0.5, 0.02);
        near(x(&made, &["outside_u"]), 0.0025, 0.001);
    }

    /// Spellings that people use, and what is beyond a limit does not look like it.
    #[test]
    fn deviations_as_people_write_them() {
        let low = |chain: &str| member(&ask(chain, &[]).unwrap(), &["worst_case", "low"]).cloned();
        for chain in ["+ a 10 +0.2 -0.1", "+ a 10 +0.2/-0.1", "+ a 10 -0.1 +0.2", "+ a 10 -0.1/+0.2"] {
            assert_eq!(low(chain), low("+ a 10 +0.2 -0.1"), "{chain}");
        }
        assert_eq!(low("+ a 10 \u{b1} 0.1"), low("+ a 10 +-0.1"));
        assert_eq!(low("+ a 10 +- 0.1"), low("+ a 10 +-0.1"));
        assert_eq!(low("+ a 10 +/-0.1"), low("+ a 10 +-0.1"));
        assert_eq!(low("+ a 10 -0.2 0"), low("+ a 10 0 -0.2"));
        assert_eq!(low("+ a 10 -0/+0.2"), low("+ a 10 +0.2 -0"));
        assert!(ask("+ a\u{b7}2 10 +-0.1", &[]).is_err() && ask("+ a\u{22c5}2 10 +-0.1", &[]).is_err());
        let chain = "+ housing 50 +0.2 -0; - ring 20 +-0.1; - shaft 29.5 +-0.1";
        let made = printed(&ask(chain, &[("upper", text("0.7732"))]).unwrap());
        let line = made.lines().find(|l| l.starts_with("root")).unwrap();
        assert!(line.contains("0.77321") && line.contains("beyond") && made.contains("0.77320"), "{made}");
    }
}
