//! Units of measurement as tables write them, and what the headings of a table say of them (REQ-IO.RES.CSV.IN-031).
//!
//! Nothing is converted, so a value and its limits are compared as numbers. A heading `Upper limit [mm]` above the
//! limits of a value in dm would make a wrong decision of it. To see that, a unit is taken apart into prefix, symbol
//! and power: `cNm`, `N/mm` and `1/100 mm` are then known without a list of them.

use super::headings::{any_unit_in, canonical, lengths_in, unit_as_read, unit_in};
use super::map::Field;
use super::r#in::Row;

/// Length, mass, time, current, temperature, angle.
type Dimension = [i8; 6];
const LENGTH: Dimension = [1, 0, 0, 0, 0, 0];
const ANGLE: Dimension = [0, 0, 0, 0, 0, 1];

/// What a unit measures and how large it is in SI units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Size {
    of: Dimension,
    scale: f64,
    /// Turns, which have no dimension: `mm/U` is no length.
    turns: i8,
}

impl Size {
    fn times(self, other: Size, power: i8) -> Option<Size> {
        let mut of = self.of;
        for (a, b) in of.iter_mut().zip(other.of) {
            *a = a.checked_add(b.checked_mul(power)?)?;
        }
        let scale = self.scale * other.scale.powi(power.into());
        let turns = self.turns.checked_add(other.turns.checked_mul(power)?)?;
        (scale.is_finite() && scale > 0.0).then_some(Size { of, scale, turns })
    }

    fn same(self, other: Size) -> bool {
        // `1/min` is `U/min`.
        let turns = self.turns == other.turns || self.of == [0, 0, -1, 0, 0, 0];
        self.of == other.of && turns && (self.scale / other.scale - 1.0).abs() < 1e-7
    }
}

const NOTHING: Size = Size { of: [0; 6], scale: 1.0, turns: 0 };

#[derive(Debug, Clone, PartialEq)]
enum Unit {
    Size(Size),
    /// One that is no size, such as a hardness or a number of pieces.
    Word(String),
}

fn is_one_of(word: &str, list: &str) -> bool {
    list.split('|').any(|one| one == word)
}

/// One sign for those that look the same: `（ｍｍ）`, `㎜`, `μ` and `µ`.
fn plain_signs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.trim().chars() {
        match c {
            '\u{ff01}'..='\u{ff5e}' => out.extend(char::from_u32(c as u32 - 0xfee0)),
            '\u{339c}' => out.push_str("mm"),
            '\u{339d}' => out.push_str("cm"),
            '\u{339e}' => out.push_str("km"),
            '\u{339b}' => out.push_str("\u{b5}m"),
            '\u{339a}' => out.push_str("nm"),
            '\u{2103}' => out.push_str("\u{b0}C"),
            '\u{2109}' => out.push_str("\u{b0}F"),
            '\u{3bc}' => out.push('\u{b5}'),
            '\u{2126}' => out.push('\u{3a9}'),
            '\u{212b}' => out.push('\u{c5}'),
            '\u{2212}' | '\u{2010}' | '\u{2011}' => out.push('-'),
            '\u{201c}' | '\u{201d}' => out.push('"'),
            '\u{2019}' => out.push('\''),
            '\u{22c5}' | '\u{d7}' | '*' => out.push('\u{b7}'),
            '\u{2215}' | '\u{2044}' => out.push('/'),
            '\u{207b}' => out.push('-'),
            '\u{b9}' => out.push('1'),
            '\u{b2}' => out.push('2'),
            '\u{b3}' => out.push('3'),
            '\u{2074}' => out.push('4'),
            c if c.is_whitespace() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// `mm` out of `[mm]` and `(mm)`.
fn bare(text: &str) -> &str {
    let text = text.trim();
    let inside = [('[', ']'), ('(', ')')].iter().find_map(|(a, b)| text.strip_prefix(*a)?.strip_suffix(*b));
    inside.unwrap_or(text).trim()
}

/// A symbol without a prefix, and whether it can have one.
fn symbol(text: &str) -> Option<(Size, bool)> {
    let size = |of, scale| Some((Size { of, scale, turns: 0 }, true));
    let alone = |of, scale| Some((Size { of, scale, turns: 0 }, false));
    const FORCE: Dimension = [1, 1, -2, 0, 0, 0];
    const PRESSURE: Dimension = [-1, 1, -2, 0, 0, 0];
    const TIME: Dimension = [0, 0, 1, 0, 0, 0];
    const POUND: f64 = 4.448_221_615_260_5;
    const DEGREE: f64 = std::f64::consts::PI / 180.0;
    match text {
        "m" => size(LENGTH, 1.0),
        "g" => size([0, 1, 0, 0, 0, 0], 1e-3),
        "s" => size(TIME, 1.0),
        "A" => size([0, 0, 0, 1, 0, 0], 1.0),
        "N" | "Newton" => size(FORCE, 1.0),
        "Pa" => size(PRESSURE, 1.0),
        "bar" => size(PRESSURE, 1e5),
        "J" => size([2, 1, -2, 0, 0, 0], 1.0),
        "W" => size([2, 1, -3, 0, 0, 0], 1.0),
        "V" | "Volt" | "VDC" | "VAC" => size([2, 1, -3, -1, 0, 0], 1.0),
        "\u{3a9}" | "Ohm" | "ohm" => size([2, 1, -3, -2, 0, 0], 1.0),
        "F" => size([-2, -1, 4, 2, 0, 0], 1.0),
        "H" => size([2, 1, -2, -2, 0, 0], 1.0),
        "T" => size([0, 1, -2, -1, 0, 0], 1.0),
        "S" => size([-2, -1, 3, 2, 0, 0], 1.0),
        "Hz" => size([0, 0, -1, 0, 0, 0], 1.0),
        "l" | "L" => size([3, 0, 0, 0, 0, 0], 1e-3),
        "rad" => size(ANGLE, 1.0),
        "St" => size([2, 0, -1, 0, 0, 0], 1e-4),
        "\u{c5}" => alone(LENGTH, 1e-10),
        "in" | "inch" | "inches" | "Inch" | "zoll" | "Zoll" | "\"" | "''" => alone(LENGTH, 0.0254),
        "ft" | "foot" | "feet" => alone(LENGTH, 0.3048),
        "yd" => alone(LENGTH, 0.9144),
        "mil" | "mils" | "thou" => alone(LENGTH, 2.54e-5),
        "uin" | "\u{b5}in" | "\u{b5}inch" | "uinch" | "microinch" | "microinches" => alone(LENGTH, 2.54e-8),
        "micron" | "microns" | "um" => alone(LENGTH, 1e-6),
        "min" => alone(TIME, 60.0),
        "sec" => alone(TIME, 1.0),
        "h" | "Std" => alone(TIME, 3600.0),
        // Two scales with another zero are never one.
        "K" => size([0, 0, 0, 0, 1, 0], 1.0),
        "\u{b0}K" => alone([0, 0, 0, 0, 1, 0], 1.0),
        "ccm" => alone([3, 0, 0, 0, 0, 0], 1e-6),
        "barg" => alone(PRESSURE, 1e5),
        "\u{b0}C" | "degC" | "deg C" => alone([0, 0, 0, 0, 1, 0], 1.001),
        "\u{b0}F" | "degF" | "deg F" => alone([0, 0, 0, 0, 1, 0], 0.55),
        "deg" | "degs" | "degree" | "degrees" | "\u{b0}" | "Grad" | "grad" | "Grd" => alone(ANGLE, DEGREE),
        "gon" => alone(ANGLE, DEGREE * 0.9),
        "arcmin" | "arcminute" | "arcminutes" | "arc min" | "\u{2032}" => alone(ANGLE, DEGREE / 60.0),
        "arcsec" | "arcsecond" | "arcseconds" | "arc sec" | "\u{2033}" => alone(ANGLE, DEGREE / 3600.0),
        "mdeg" => alone(ANGLE, DEGREE / 1e3),
        "t" => alone([0, 1, 0, 0, 0, 0], 1e3),
        // In tables a pound is a force, also in `ft-lb`.
        "lb" | "lbs" | "lbf" => alone(FORCE, POUND),
        "oz" | "ozf" => alone(FORCE, POUND / 16.0),
        "kgf" | "kp" => alone(FORCE, 9.806_65),
        "psi" => alone(PRESSURE, 6_894.757_293_168),
        "ksi" => alone(PRESSURE, 6_894_757.293_168),
        "Torr" | "mmHg" | "mm Hg" => alone(PRESSURE, 133.322_368),
        "%" => alone([0; 6], 1e-2),
        "\u{2030}" => alone([0; 6], 1e-3),
        "ppm" => alone([0; 6], 1e-6),
        "ppb" => alone([0; 6], 1e-9),
        "U" | "rev" | "Umdr" => Some((Size { turns: 1, ..NOTHING }, false)),
        "rpm" => alone([0, 0, -1, 0, 0, 0], 1.0 / 60.0),
        _ => None,
    }
}

/// The names of the metre: `Millimeter`, `micrometres`.
fn metre(text: &str) -> Option<Size> {
    let text = text.to_lowercase();
    let stem = ["meters", "metres", "meter", "metre", "m\u{e8}tres", "m\u{e8}tre"]
        .iter()
        .find_map(|m| text.strip_suffix(m))?;
    let scale = match stem {
        "" => 1.0,
        "milli" => 1e-3,
        "centi" | "zenti" => 1e-2,
        "deci" | "dezi" => 1e-1,
        "micro" | "mikro" => 1e-6,
        "nano" => 1e-9,
        "kilo" => 1e3,
        _ => return None,
    };
    Some(Size { of: LENGTH, scale, turns: 0 })
}

/// One symbol with its prefix, in the case that it has, or two of them such as `Nm`.
fn atom(text: &str) -> Option<Size> {
    single(text).or_else(|| product(text))
}

fn single(text: &str) -> Option<Size> {
    if let Some((size, _)) = symbol(text) {
        return Some(size);
    }
    const PREFIXES: [(&str, f64); 12] = [
        ("da", 1e1),
        ("p", 1e-12),
        ("n", 1e-9),
        ("\u{b5}", 1e-6),
        ("u", 1e-6),
        ("m", 1e-3),
        ("c", 1e-2),
        ("d", 1e-1),
        ("h", 1e2),
        ("k", 1e3),
        ("M", 1e6),
        ("G", 1e9),
    ];
    let with = PREFIXES.iter().find_map(|(prefix, by)| match symbol(text.strip_prefix(prefix)?)? {
        // `daN` is one, and `das` is a word.
        (size, true) if *prefix != "da" || text == "daN" => Some(Size { scale: size.scale * by, ..size }),
        _ => None,
    });
    with.or_else(|| metre(text))
}

/// `Nm`, `cNm`, `gmm`, `inlb`, `kWh`: a force or a mass with a length, or a power with a time, without a sign between.
fn product(text: &str) -> Option<Size> {
    if text.len() > 8 {
        return None;
    }
    let ends = text.char_indices().map(|(i, _)| i).skip(1);
    ends.filter_map(|i| text.split_at_checked(i)).find_map(|(left, right)| {
        let heavy = |t: &str| ["N", "g", "lbf", "lb", "ozf", "kgf", "kp"].iter().any(|s| t.ends_with(s));
        let time = right == "h" && left.ends_with(['W', 'A']);
        if !(heavy(left) || time || is_one_of(right, "lb|lbf|ozf|lbs")) {
            return None;
        }
        let (a, b) = (single(left)?, single(right)?);
        (time || heavy(left) && b.of == LENGTH || a.of == LENGTH).then(|| a.times(b, 1)).flatten()
    })
}

/// A symbol in another case: `MM`, `KN`, `HZ`. Not `NM`, which can be a torque or a billionth of a metre.
fn in_other_case(text: &str) -> Option<Size> {
    const RIGHT: &str =
        "mm|cm|dm|km|\u{b5}m|um|in|inch|inches|zoll|ft|mil|mils|thou|micron|microns|deg|degree|degrees|rad|\
                         N|kN|Pa|kPa|MPa|bar|mbar|psi|Hz|kHz|kg|g|min|sec|ohm";
    let lower = text.to_lowercase();
    RIGHT.split('|').find(|right| right.to_lowercase() == lower).and_then(atom)
}

/// A number in front, as in `0.01 mm`, `1/100 mm` or `x0.01mm`, and what follows it.
fn factor(text: &str) -> (f64, &str) {
    let text = text.trim();
    let start = text.strip_prefix(['x', '\u{b7}']).unwrap_or(text).trim_start();
    let digits = |t: &str| t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).unwrap_or(t.len());
    let number = |t: &str| t.replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0);
    let Some((first, rest)) = start.split_at_checked(digits(start)) else { return (1.0, text) };
    let Some(first) = number(first) else {
        const WORDS: [(&str, f64); 6] = [
            ("hundertstel", 1e-2),
            ("tausendstel", 1e-3),
            ("zehntel", 1e-1),
            ("hundredth", 1e-2),
            ("thousandth", 1e-3),
            ("tenth", 1e-1),
        ];
        let lower = text.to_lowercase();
        let word =
            WORDS.iter().find(|(w, _)| lower.starts_with(w)).and_then(|(w, by)| Some((*by, text.get(w.len()..)?)));
        let word = word.map(|(by, rest)| (by, rest.strip_prefix('s').unwrap_or(rest).trim_start()));
        return word.map_or((1.0, text), |(by, rest)| (by, rest.strip_prefix("of ").unwrap_or(rest).trim()));
    };
    // `10^-3 mm` and `10-3 mm` from superscripts, `1e-3 mm`.
    let power = rest.strip_prefix("^-").or_else(|| rest.strip_prefix('-')).filter(|_| first == 10.0);
    let power = power.or_else(|| rest.strip_prefix("e-").or_else(|| rest.strip_prefix("E-")));
    if let Some((power, rest)) = power.and_then(|r| r.split_at_checked(1)) {
        if let Ok(power) = power.parse::<i32>() {
            let by = 10f64.powi(-power);
            return (if first == 10.0 { by } else { first * by }, rest.trim());
        }
    }
    if let Some(below) = rest.trim_start().strip_prefix('/') {
        if let Some((second, rest)) = below.split_at_checked(digits(below)) {
            if let Some(second) = number(second) {
                return (first / second, rest.trim());
            }
        }
    }
    (first, rest.trim())
}

/// Symbols with powers and products between them: `mm²`, `kg·m^2`, `s-1`, `in-lb`, `N m`.
fn group(text: &str) -> Option<Size> {
    let whole = text.trim().trim_end_matches('.');
    if let Some(size) = atom(whole) {
        return Some(size);
    }
    let mut out = NOTHING;
    let mut parts = 0;
    let sign = |c: char| matches!(c, '\u{b7}' | ' ' | '.');
    // A minus between letters is a product, one before a digit is a power.
    let mut text = String::new();
    let mut signs = whole.chars().peekable();
    while let Some(c) = signs.next() {
        text.push(if c == '-' && signs.peek().is_some_and(|c| c.is_alphabetic()) { '\u{b7}' } else { c });
    }
    for part in text.split(sign).filter(|p| !p.is_empty()) {
        let (part, power) = power(part);
        out = out.times(atom(part).or_else(|| in_other_case(part))?, power)?;
        parts += 1;
    }
    (parts > 0 && parts < 5).then_some(out)
}

fn power(text: &str) -> (&str, i8) {
    const POWERS: [(&str, i8); 10] = [
        ("^-1", -1),
        ("-1", -1),
        ("^-2", -2),
        ("-2", -2),
        ("^2", 2),
        ("^3", 3),
        ("^4", 4),
        ("2", 2),
        ("3", 3),
        ("4", 4),
    ];
    let found = POWERS.iter().find_map(|(end, n)| Some((text.strip_suffix(end)?, *n)));
    // `T2`, `A2` and `H4` are names. Lengths and times have powers.
    let has = |base: &str| {
        base.ends_with(['m', 's'])
            || is_one_of(base, "in|ft|yd|min|inch|K|h") && text.contains(['^', '-'])
            || is_one_of(base, "in|ft|yd|inch")
    };
    found.filter(|(rest, _)| has(rest) || text.contains('^') && !rest.is_empty()).unwrap_or((text, 1))
}

/// The size of a unit, whether or not a number stands in front.
fn size(text: &str) -> Option<Size> {
    let (by, rest) = factor(text);
    let mut parts = rest.split('/');
    let first = parts.next().unwrap_or_default().trim();
    // `1/min`: the number was the part above the line.
    let mut out = if first.is_empty() { NOTHING } else { group(first)? };
    let mut below = 0;
    for part in parts {
        let (by, part) = factor(part);
        let part = if part.is_empty() && by != 1.0 { NOTHING } else { group(part)? };
        let part = Size { scale: part.scale * by, ..part };
        out = out.times(part, -1)?;
        below += 1;
    }
    let is_unit = !first.is_empty() || below > 0;
    (is_unit && below < 3).then_some(Size { scale: out.scale * by, ..out })
}

/// A hardness, a number of pieces or another scale that is no size.
fn word(text: &str) -> Option<String> {
    let bare: String = text.to_lowercase().chars().filter(|c| !matches!(c, ' ' | '.' | '-' | '(' | ')')).collect();
    let number = |rest: &str| rest.chars().all(|c| c.is_ascii_digit() || matches!(c, '/' | ',' | 'w' | 's'));
    for name in ["hrc", "hrb", "hra", "hrd", "hre", "hrf", "hv", "hb", "hk", "hld", "hl"] {
        if bare.strip_prefix(name).is_some_and(number) {
            return Some(bare);
        }
    }
    if let Some(rest) = bare.strip_prefix("hr") {
        // `HR15N`, `HR30T`.
        if rest.len() == 3 && rest.starts_with(|c: char| c.is_ascii_digit()) && rest.ends_with(['n', 't']) {
            return Some(bare);
        }
    }
    let same: [(&str, &str); 6] = [
        ("shorea", "shorea|sha|asha|shorea\u{b0}"),
        ("shored", "shored|shd|dshd"),
        ("shore", "shore|sh"),
        ("pcs", "pcs|pc|piece|pieces|st|stk|st\u{fc}ck|stueck|anzahl|ea|each|count|cycles|1"),
        ("dba", "dba"),
        ("dms", "dms|\u{b0}'\"|\u{b0}\u{2032}\u{2033}"),
    ];
    let known = same.iter().find(|(_, list)| is_one_of(&bare, list)).map(|(name, _)| *name);
    let others = "db|gu|cd|lx|lm|mol|%rh|%iacs|tpi|ph|va|kva|n\u{b5}|poise|cp";
    known.map(str::to_owned).or_else(|| is_one_of(&bare, others).then_some(bare))
}

/// `None` for a text that is no known unit.
fn read(text: &str) -> Option<Unit> {
    let text = plain_signs(text);
    let text = bare(&text);
    if text.len() > 40 {
        return None;
    }
    word(text).map(Unit::Word).or_else(|| size(text).or_else(|| in_other_case(text)).map(Unit::Size))
}

/// A word such as `none` or `-` in a column of units.
fn says_none(text: &str) -> bool {
    let text = plain_signs(text).to_lowercase();
    const NONE: &str =
        "none|n/a|na|n.a.|-|--|\u{2013}|\u{2014}|/|.|keine|kein|keine einheit|ohne|ohne einheit|no unit|\
                        unitless|dimensionless|dimensionslos|einheitenlos";
    text.is_empty() || is_one_of(&text, NONE) || is_one_of(bare(&text), NONE)
}

/// Whether a text is a unit that this program knows, or says that there is none. Of a value in any other one nobody
/// can say how large it is, so it is held against no limit.
pub fn is_known_unit(text: &str) -> bool {
    says_none(text) || read(text).is_some()
}

/// How sure it is that a text of a heading is its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sure {
    /// `USL [mm]`, `USL µm abs`: the rows have to go with it.
    Yes,
    /// `Nominal (N)`, `Limit (min)`, `LSL in`: it is one if the rows have one of its kind.
    Likely,
    /// `Bar length`, `Bore 5 mm`: a word that can be a unit. It is named, and refuses nothing.
    Perhaps,
}

/// A unit in a heading. Without a unit it is a part of one that is not named, such as `[Hundertstel]`.
#[derive(Debug, Clone)]
struct Said {
    text: String,
    unit: Option<Unit>,
    sure: Sure,
}

fn one(a: &Unit, b: &Unit) -> bool {
    match (a, b) {
        (Unit::Size(a), Unit::Size(b)) => a.same(*b),
        (a, b) => a == b,
    }
}

/// Whether two units measure the same, so that they can be taken for each other.
fn one_kind(a: &Unit, b: &Unit) -> bool {
    matches!((a, b), (Unit::Size(a), Unit::Size(b)) if a.of == b.of)
}

fn is_length(unit: &Unit) -> bool {
    matches!(unit, Unit::Size(a) if a.of == LENGTH && a.turns == 0)
}

/// How the numbers under a heading go with the unit of their row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Goes {
    Well,
    /// It cannot be said, so it is named.
    Unclear,
    Not,
}

/// What stands in one heading. Several units are alternatives, as in `USL [mm|°]`.
#[derive(Debug, Clone, Default)]
struct Heading {
    said: Vec<Said>,
    /// Words in square brackets that nobody knows.
    unknown: Vec<String>,
}

impl Heading {
    /// `None` for a row with a unit that nobody knows.
    fn goes(&self, row: Option<&Unit>) -> (Goes, Option<&Said>) {
        if let Some(part) = self.said.iter().find(|s| s.unit.is_none()) {
            return (Goes::Not, Some(part));
        }
        let units = || self.said.iter().filter_map(|s| Some((s, s.unit.as_ref()?)));
        let Some(row) = row else {
            let sure = self.said.iter().find(|s| s.sure == Sure::Yes);
            return (if sure.is_some() { Goes::Not } else { Goes::Well }, sure);
        };
        if units().any(|(_, unit)| one(unit, row)) {
            // `USL [mm] (inch)` names two, and one of them is wrong.
            let other = units().find(|(s, unit)| s.sure == Sure::Yes && one_kind(unit, row) && !one(unit, row));
            return other.map_or((Goes::Well, None), |(other, _)| (Goes::Unclear, Some(other)));
        }
        let refused = units().find(|(s, unit)| match s.sure {
            // A row in degrees or newtons below `Actual [mm]` has a unit of its own, because such a heading is for the
            // lengths of the table. No other heading is for more than its own unit.
            Sure::Yes => one_kind(unit, row) || !is_length(unit),
            Sure::Likely => one_kind(unit, row),
            Sure::Perhaps => false,
        });
        if let Some((said, _)) = refused {
            // A length beside it is for this row all the same: `USL [mm|°]` over newtons.
            if one_kind_among(units().map(|(_, u)| u), row)
                || !units().any(|(s, u)| s.sure == Sure::Yes && is_length(u))
            {
                return (Goes::Not, Some(said));
            }
        }
        let unclear = units().find(|(s, _)| s.sure != Sure::Yes);
        unclear.map_or((Goes::Well, None), |(said, _)| (Goes::Unclear, Some(said)))
    }

    /// The units of two headings that cannot both be right, whatever the rows say.
    fn against<'a>(&'a self, other: &'a Heading) -> Option<(&'a Said, &'a Said)> {
        let pairs = || self.said.iter().flat_map(|a| other.said.iter().map(move |b| (a, b)));
        let sure = |a: &Said, b: &Said| a.sure != Sure::Perhaps && b.sure != Sure::Perhaps;
        let equal = |(a, b): (&Said, &Said)| match (&a.unit, &b.unit) {
            (Some(a), Some(b)) => one(a, b),
            (None, None) => a.text.to_lowercase() == b.text.to_lowercase(),
            _ => false,
        };
        if pairs().any(equal) {
            return None;
        }
        pairs().filter(|(a, b)| sure(a, b)).find(|(a, b)| match (&a.unit, &b.unit) {
            (Some(x), Some(y)) => one_kind(x, y) || a.sure == Sure::Yes && b.sure == Sure::Yes,
            _ => true,
        })
    }
}

fn one_kind_among<'a>(mut units: impl Iterator<Item = &'a Unit>, row: &Unit) -> bool {
    units.any(|unit| one_kind(unit, row))
}

/// The first words of a bracket that say that a unit follows: `Einheit: µm`, `all in inch`.
fn without_words(text: &str) -> &str {
    const WORDS: &str = "einheit|einheiten|unit|units|angabe|angaben|alle|alles|werte|values|all|dimensions|ma\u{df}e|in|value|wert|=|:";
    let mut rest = text.trim_matches(|c: char| c.is_whitespace() || "=<>\u{b1}:;,([{)]}".contains(c));
    for _ in 0..4 {
        let Some((word, after)) = rest.split_once([' ', ':', '=']) else { break };
        if !(is_one_of(&word.to_lowercase(), WORDS) || word.is_empty()) {
            break;
        }
        rest = after.trim_start_matches([' ', ':', '=']);
    }
    rest.trim()
}

/// `Hundertstel`, `1/100`, `µ`: how a length is counted, without the length.
fn is_part(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["hundertstel", "tausendstel", "zehntel", "hundredth", "thousandth", "tenth"].iter().any(|w| lower.starts_with(w))
        || is_one_of(
            &lower,
            "\u{b5}|my|m\u{fc}|1/10|1/100|1/1000|0.1|0.01|0.001|0,1|0,01|0,001|x0.1|x0.01|x0.001|x0,01",
        )
}

/// A temperature, a time or a percentage with a number in front is a condition: `20 °C`, `30 min`, `100 %`.
fn is_condition(text: &str) -> bool {
    let (by, rest) = factor(text);
    let number = text.starts_with(|c: char| c.is_ascii_digit()) && by >= 1.0;
    number && matches!(read(rest), Some(Unit::Size(a)) if a.of[0] == 0 && a.of != ANGLE)
}

/// Words, names of columns and signs that are far more often something else than a unit.
fn is_ordinary(word: &str) -> bool {
    const WORDS: &str =
        "min|max|at|as|am|das|st|sh|pc|pcs|rev|cp|ea|hl|hk|je|pro|count|piece|pieces|each|rad|bar|foot|feet|grad|sec|\
                         mol|lot|std|db|cd|lm|lx|ma|pa|hb|hv|va|gu|ph";
    word.chars().count() < 2 && !"\u{b0}%\"".contains(word)
        || is_one_of(word.trim_end_matches('.').to_lowercase().as_str(), WORDS)
}

/// A unit in brackets, which says more than a word of the heading: `(mm)`, `[N]`, `(Min.)`.
fn in_bracket(text: &str) -> Option<Said> {
    let unit = read(text)?;
    let exact = is_one_of(text, "Pa|mA|dB|bar|rad|grad|sec|foot|feet|lx|lm|mol|pcs|pieces|kN|Hz");
    let sure = if is_ordinary(text) && !exact { Sure::Likely } else { Sure::Yes };
    Some(Said { text: text.to_owned(), unit: Some(unit), sure })
}

/// `mm/°` and `mm/inch` are for two kinds of rows, or name two units.
fn pair(text: &str) -> Option<[Said; 2]> {
    let (a, b) = text.split_once('/').map(|(a, b)| (a.trim(), b.trim()))?;
    if !is_certain(a) || !is_one_of(&b.to_lowercase(), "\u{b0}|deg|grad|inch|in|zoll|\"") {
        return None;
    }
    let said = |text: &str| Some(Said { text: text.to_owned(), unit: Some(read(text)?), sure: Sure::Yes });
    Some([said(a)?, said(b)?])
}

/// Units that no word of a heading is mistaken for.
fn is_certain(word: &str) -> bool {
    const ANY_CASE: &str =
        "mm|\u{b5}m|cm|inch|inches|zoll|mil|mils|micron|microns|thou|deg|\u{b0}|%|mpa|psi|\u{b0}c|\u{b0}f";
    const EXACT: &str = "nm|dm|Nm|kN|cN|mN|daN|Nmm|Ncm|cNm|kNm|GPa|kPa|mbar|mA|mV|kV|\u{b5}A|\u{b5}V|mW|kW|kHz|MHz|Hz|kg|mm2|cm2|mm3|cm3";
    is_one_of(&word.to_lowercase(), ANY_CASE) || is_one_of(word, EXACT) || metre(word).is_some()
}

fn read_heading(heading: &str) -> Heading {
    let text = plain_signs(heading);
    let mut out = Heading::default();
    let mut outside = String::new();
    let mut rest = text.as_str();
    // Each bracket once, from left to right.
    while let Some(at) = rest.find(['[', '(', '{']) {
        let (before, from) = rest.split_at(at);
        outside.push_str(before);
        outside.push(' ');
        let square = from.starts_with('[');
        let close = if square {
            ']'
        } else if from.starts_with('(') {
            ')'
        } else {
            '}'
        };
        let from = from.get(1..).unwrap_or_default();
        let (inside, after) = from.split_once(close).unwrap_or((from, ""));
        rest = after;
        for part in inside.split(['|', ';']).flat_map(|p| p.split(", ")).flat_map(|p| p.split(" / ")) {
            bracket(without_words(part), square, &mut out);
        }
    }
    outside.push_str(rest);
    let under = text.trim_end().to_lowercase().ends_with("_in");
    words(&outside, under, &mut out.said);
    out
}

fn bracket(text: &str, square: bool, out: &mut Heading) {
    if text.is_empty() || says_none(text) || is_condition(text) || text.bytes().all(|b| b.is_ascii_digit()) {
        return;
    }
    // `[3s]` is a spread and no time.
    if text.len() == 2 && text.starts_with(|c: char| c.is_ascii_digit()) {
        out.unknown.extend(square.then(|| text.to_owned()));
        return;
    }
    if let Some(pair) = pair(text) {
        out.said.extend(pair);
        return;
    }
    if let Some(said) = in_bracket(text) {
        out.said.push(said);
        return;
    }
    let before = out.said.len();
    if is_part(text) {
        out.said.push(Said { text: text.to_owned(), unit: None, sure: Sure::Yes });
    } else {
        words(text, false, &mut out.said);
    }
    if out.said.len() == before && (square || text.to_lowercase() == "nm") {
        out.unknown.push(text.to_owned());
    }
}

/// The units among words: `Actual mm`, `USL µm abs`, `USL 1/100 mm`, `LSL_in`, `LSLmm`, `LSL N/mm²`.
fn words(text: &str, under: bool, out: &mut Vec<Said>) {
    // A comma between digits is that of a number.
    let mut plain = String::with_capacity(text.len());
    let mut signs = text.chars().peekable();
    while let Some(c) = signs.next() {
        let of_number =
            c == ',' && plain.ends_with(|c: char| c.is_ascii_digit()) && signs.peek().is_some_and(char::is_ascii_digit);
        plain.push(if of_number { '.' } else { c });
    }
    let text = plain.as_str();
    let sign = |c: char| c.is_whitespace() || "_,;:|=<>\u{b1}\"'()[]{}!?".contains(c);
    let all: Vec<&str> = text.split(sign).filter(|w| !w.is_empty()).collect();
    let number = |w: &str| w.trim_start_matches(['x', '\u{b7}']).starts_with(|c: char| c.is_ascii_digit());
    let mut push = |text: &str, unit: Option<Unit>, sure: Sure| out.push(Said { text: text.to_owned(), unit, sure });
    let mut i = 0;
    while let Some(word) = all.get(i).copied() {
        let last = i + 1 == all.len();
        i += 1;
        // A number or `Hundertstel` with the unit behind it is one.
        if number(word) || is_part(word) {
            let next = all.get(i).copied().unwrap_or_default();
            let joined = format!("{word} {next}");
            let goes_on = !next.is_empty() && !is_ordinary(next);
            let with = goes_on.then_some(joined.as_str()).filter(|j| read(j).is_some());
            i += usize::from(with.is_some());
            let whole = with.unwrap_or(word);
            let (by, rest) = factor(whole);
            let times = whole.starts_with(['x', '\u{b7}']);
            if is_condition(whole) {
                continue;
            }
            match read(whole).filter(|_| !rest.is_empty()) {
                Some(unit) if by < 1.0 || times => push(whole, Some(unit), Sure::Yes),
                Some(_) => push(rest, read(rest), Sure::Perhaps),
                None if is_part(word) || times && whole.len() > 1 => push(whole, None, Sure::Yes),
                None => {}
            }
            continue;
        }
        // `mm x 100`.
        if let Some(by) = all.get(i).filter(|w| is_one_of(word, "x|\u{b7}") && number(w)) {
            push(&format!("{word} {by}"), None, Sure::Yes);
            i += 1;
            continue;
        }
        if let Some(pair) = pair(word) {
            pair.into_iter().for_each(|s| push(&s.text, s.unit, s.sure));
            continue;
        }
        let lower = word.to_lowercase();
        let sure = match lower.as_str() {
            "in" if last && all.len() > 1 => Some(if under { Sure::Yes } else { Sure::Likely }),
            "in" => None,
            // `Abstand um 5` and `um Mitte` are sentences.
            "um" if all.len() < 3 || last => Some(Sure::Likely),
            "um" if all.get(i).is_some_and(|w| is_one_of(&w.to_lowercase(), "abs|iso|rel")) => Some(Sure::Likely),
            "um" => Some(Sure::Perhaps),
            "n" | "v" if last && word == word.to_uppercase() && all.len() > 1 => Some(Sure::Likely),
            _ if is_certain(word) => Some(Sure::Yes),
            _ if is_part(word) => Some(Sure::Yes),
            // A sign of a quotient or a number below the line is in no word: `N/mm2`, `mm/100`.
            _ if word.contains('/') && read(word).is_some() => Some(Sure::Yes),
            "bar" | "rad" | "pa" | "ma" | "db" if last && all.len() > 1 => Some(Sure::Perhaps),
            _ if is_ordinary(word) => None,
            _ => Some(Sure::Perhaps),
        };
        if let (Some(sure), Some(unit)) = (sure, read(word)) {
            push(word, Some(unit), sure);
            continue;
        }
        // `LSL-mm`, `LSL.mm`, `UT/mm`.
        let tail = word.rsplit(['-', '.', '/']).next().filter(|t| t.len() < word.len() && is_certain(t));
        // `LSLmm`, `Uppermm`, and not `Programm`.
        let glued = ["mm", "\u{b5}m", "cm", "inch", "um", "in"].iter().find_map(|unit| {
            let before = word.strip_suffix(*unit).filter(|w| w.len() > 1)?.chars().last()?;
            let clear = before.is_ascii_uppercase();
            let sure = if clear { Sure::Yes } else { Sure::Perhaps };
            (clear || !"aeiou\u{e4}\u{f6}\u{fc}m".contains(before) && !is_one_of(unit, "um|in|inch"))
                .then_some((*unit, sure))
        });
        if let Some((text, sure)) = tail.map(|t| (t, Sure::Yes)).or(glued) {
            push(text, read(text), sure);
        }
    }
}

/// The units that the headings of the numbers name.
pub(super) struct Named(Vec<(Field, String, Heading)>);

const WAY_OUT: &str =
    "Nothing is converted. Write the values, the nominals and the limits in one unit in the file, or \
                       let the map read columns that are in one";

impl Named {
    /// Of the columns that are read as numbers.
    pub(super) fn new<'a>(columns: impl Iterator<Item = (Field, &'a str)>) -> Named {
        // A deviation is read and not kept, so its unit is that of nothing.
        let kept = columns.filter(|(field, _)| *field != Field::Deviation);
        let one = |(field, heading): (Field, &str)| {
            let shown: String = heading.trim().chars().take(60).collect();
            // Whatever a hostile file has for a heading.
            let cut: String = heading.chars().take(400).collect();
            (field, shown, read_heading(&cut))
        };
        Named(kept.map(one).collect())
    }

    /// Two headings with different units.
    pub(super) fn contradiction(&self) -> Option<String> {
        self.0.iter().enumerate().find_map(|(i, (_, first, a))| {
            self.0.iter().skip(i + 1).find_map(|(_, second, b)| {
                let (x, y) = a.against(b)?;
                let (x, y) = (cut_text(&x.text), cut_text(&y.text));
                Some(format!("{first:?} and {second:?} name different units, {x} and {y}. {WAY_OUT}"))
            })
        })
    }

    /// The first heading that goes with a row with this unit as asked.
    fn first(&self, unit: &str, has: impl Fn(Field) -> bool, wanted: Goes) -> Option<(&str, &str)> {
        if says_none(unit) {
            return None;
        }
        let row = read(unit);
        self.0.iter().filter(|(field, ..)| has(*field)).find_map(|(_, shown, heading)| {
            let (goes, said) = heading.goes(row.as_ref());
            said.filter(|_| goes == wanted).map(|said| (shown.as_str(), said.text.as_str()))
        })
    }

    /// Why the numbers of a row with this unit do not go with the headings.
    pub(super) fn against(&self, unit: &str, has: impl Fn(Field) -> bool) -> Option<String> {
        let (heading, named) = self.first(unit, has, Goes::Not)?;
        let (named, unit) = (cut_text(named), cut_text(unit));
        Some(format!("{heading:?} names the unit {named}, and the unit of the row is {unit}. {WAY_OUT}"))
    }

    /// What was not taken for the unit of the numbers, and can be it: `USL [N]` over mm.
    pub(super) fn doubt(&self, unit: &str, has: impl Fn(Field) -> bool) -> Option<String> {
        let (heading, named) = self.first(unit, has, Goes::Unclear)?;
        let (named, unit) = (cut_text(named), cut_text(unit));
        Some(format!("{named} in {heading:?} can be a unit, and the rows have {unit}, which was taken. Check it"))
    }

    /// The words in square brackets that nobody knows as units, for the answer.
    pub(super) fn unknown(&self) -> Option<String> {
        let all = self.0.iter().flat_map(|(_, shown, h)| h.unknown.iter().map(move |text| (shown, text)));
        let all: Vec<String> = all.take(4).map(|(shown, text)| format!("{} in {shown:?}", cut_text(text))).collect();
        let text = "no unit that is known, so it was not held against the units of the rows. Check them";
        (!all.is_empty()).then(|| format!("{}: {text}", all.join(", ")))
    }
}

fn cut_text(text: &str) -> String {
    text.trim().chars().take(30).collect()
}

/// How many metres a unit of length has. `None` for any other one.
pub fn metres(text: &str) -> Option<f64> {
    match read(text)? {
        Unit::Size(size) if size.of == LENGTH && size.turns == 0 => Some(size.scale),
        _ => None,
    }
}

/// Whether two texts are one unit.
fn same(a: &str, b: &str) -> bool {
    matches!((read(a), read(b)), (Some(a), Some(b)) if one(&a, &b))
}

impl Named {
    /// The unit in the heading of the measured values, if it names one and no other.
    pub(super) fn of_values(&self) -> Option<String> {
        let (_, _, heading) = self.0.iter().find(|(field, ..)| *field == Field::Actual)?;
        match heading.said.as_slice() {
            [one] if one.sure == Sure::Yes => unit_as_read(&one.text),
            _ => None,
        }
    }

    /// A heading with another unit than the one that the caller gives for the rows without one.
    pub(super) fn against_given(&self, given: &str) -> Option<String> {
        let given_unit = read(given);
        let other = |said: &&Said| !matches!((&said.unit, &given_unit), (Some(a), Some(b)) if one(a, b));
        let (heading, named) = self.0.iter().find_map(|(_, shown, heading)| {
            let sure = || heading.said.iter().filter(|s| s.sure == Sure::Yes);
            // One of several that goes with it is enough.
            (sure().count() > 0 && sure().all(|s| other(&s))).then(|| (shown, sure().next()))
        })?;
        let named = cut_text(&named?.text);
        Some(format!(
            "{heading:?} names the unit {named}, and {given} was given.\nLeave out the unit, or correct the heading"
        ))
    }
}

/// Why the lines above the headings do not go with the unit that a reading states for the whole table. A person has
/// seen a reading for this file, `seen`, with its lines; one for every table with these headings nobody has.
pub(super) fn above(rows: &[Row], all: Option<&str>, seen: bool) -> Option<String> {
    let units = |row: &Row| match if seen { unit_in(row).filter(|u| canonical(u).1) } else { any_unit_in(row) } {
        Some(unit) => vec![unit],
        None if seen => Vec::new(),
        None => row.cells.values().flat_map(|c| lengths_in(c)).collect(),
    };
    let named: Vec<(usize, String)> = rows.iter().flat_map(|r| units(r).into_iter().map(|u| (r.line, u))).collect();
    let goes = |unit: &String| all.is_some_and(|all| same(all, unit));
    let one_goes = named.iter().any(|(_, unit)| goes(unit));
    // `Units: mm` and `Units: deg` go together, two lengths do not.
    let (line, unit) = named.iter().find(|(_, unit)| !goes(unit) && !(one_goes && (seen || !canonical(unit).1)))?;
    let all = all.map_or_else(|| "none".to_owned(), |all| format!("all={all}"));
    Some(format!(
        "line {line} names the unit {unit}, and the reading has {all}.\nImport the table without a reading to get the one \
         for it, or correct the line"
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn units_are_taken_apart() {
        let same = [
            "mm|MM|Millimeter|\u{339c}|\u{ff4d}\u{ff4d}|(mm)|mm.",
            "\u{b5}m|\u{3bc}m|um|micron|Mikrometer|0.001 mm|1/1000mm|10^-3 mm|x0.001mm",
            "in|inch|INCH|Zoll|\"",
            "mil|thou|1/1000 inch|0.001\"",
            "1/100 mm|0.01mm|0,01 mm|Hundertstel mm|hundredths of mm",
            "Nm|N\u{b7}m|N m|N*m|N.m|N-m",
            "cNm|N\u{b7}cm|Ncm|0.01 Nm",
            "ft-lb|lbf-ft|ft lb|lbf\u{b7}ft",
            "mm\u{b2}|mm2|mm^2",
            "N/mm\u{b2}|MPa|N/mm2|MPA",
            "1/min|rpm|min-1|U/min|min^-1",
            "\u{2030}|mm/m",
            "l/min|L/min",
            "\u{b0}|deg|Grad|degrees",
            "\u{2032}|arcmin",
            "k\u{3a9}|kOhm|kohm",
            "g/cm\u{b3}|kg/dm\u{b3}|g/cm3",
            "St\u{fc}ck|pcs|Stk|1|Anzahl",
            "Shore A|ShA|Sh A",
            "HV10|HV 10",
        ];
        let equal = |a: &Unit, b: &Unit| match (a, b) {
            (Unit::Size(a), Unit::Size(b)) => a.same(*b),
            (a, b) => a == b,
        };
        let groups: Vec<Vec<(&str, Option<Unit>)>> =
            same.iter().map(|g| g.split('|').map(|u| (u, read(u))).collect()).collect();
        let mut wrong = Vec::new();
        for (i, group) in groups.iter().enumerate() {
            for (text, unit) in group {
                let Some(unit) = unit else {
                    wrong.push(format!("{text} is not known"));
                    continue;
                };
                for (j, (other, second)) in groups.iter().enumerate().filter_map(|(j, g)| Some((j, g.first()?))) {
                    if second.as_ref().is_some_and(|second| equal(unit, second) != (i == j)) {
                        wrong.push(format!("{text} and {other}: {:?} {second:?}", unit));
                    }
                }
            }
        }
        for known in [
            "N/m|kN/mm|cN|daN|N\u{b7}cm|kgf\u{b7}cm|g\u{b7}mm|gmm|kgm\u{b2}|HV0.5|HBW10/3000|HBW 2.5/187.5|HR15N|HRC|kV|mV|\u{b5}A",
            "mW|m\u{3a9}|M\u{3a9}|nF|\u{b5}F|pF|\u{b5}H|mH|MHz|MS/m|mT|m\u{b3}/h|mm/min|mm/s\u{b2}|mPa\u{b7}s|cSt|\u{b5}g|\u{b5}s|hPa|ksi",
            "kp/cm\u{b2}|J/cm\u{b2}|\u{b5}m/mm|\u{b0}/m|\u{b0}C|\u{2103}|\u{c5}|pm|cm\u{2074}|dm\u{b3}|mrad|%RH|ppb|mm/100mm|dB(A)|m/s\u{b2}|N/A\u{b7}m",
        ] {
            wrong.extend(known.split('|').filter(|u| read(u).is_none()).map(|u| format!("{u} is not known")));
        }
        for unknown in
            ["Hundertstel", "widgets", "mmm", "m\u{200b}m", "NM", "spec", "DIN 7168", "Kanal 1", "Ra", "T1", ""]
        {
            if read(unknown).is_some() {
                wrong.push(format!("{unknown:?} is read as {:?}", read(unknown)));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
