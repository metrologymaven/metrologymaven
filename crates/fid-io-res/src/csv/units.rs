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
}

impl Size {
    fn times(self, other: Size, power: i8) -> Option<Size> {
        let mut of = self.of;
        for (a, b) in of.iter_mut().zip(other.of) {
            *a = a.checked_add(b.checked_mul(power)?)?;
        }
        let scale = self.scale * other.scale.powi(power.into());
        (scale.is_finite() && scale > 0.0).then_some(Size { of, scale })
    }

    fn same(self, other: Size) -> bool {
        self.of == other.of && (self.scale / other.scale - 1.0).abs() < 1e-7
    }
}

const NOTHING: Size = Size { of: [0; 6], scale: 1.0 };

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
    let size = |of, scale| Some((Size { of, scale }, true));
    let alone = |of, scale| Some((Size { of, scale }, false));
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
        "N" => size(FORCE, 1.0),
        "Pa" => size(PRESSURE, 1.0),
        "bar" => size(PRESSURE, 1e5),
        "J" => size([2, 1, -2, 0, 0, 0], 1.0),
        "W" => size([2, 1, -3, 0, 0, 0], 1.0),
        "V" => size([2, 1, -3, -1, 0, 0], 1.0),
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
        "h" => alone(TIME, 3600.0),
        // Two scales with another zero are never one.
        "K" => size([0, 0, 0, 0, 1, 0], 1.0),
        "\u{b0}C" | "degC" | "deg C" => alone([0, 0, 0, 0, 1, 0], 1.001),
        "\u{b0}F" | "degF" | "deg F" => alone([0, 0, 0, 0, 1, 0], 0.55),
        "deg" | "degs" | "degree" | "degrees" | "\u{b0}" | "Grad" | "grad" => alone(ANGLE, DEGREE),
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
        "Torr" | "mmHg" => alone(PRESSURE, 133.322_368),
        "%" => alone([0; 6], 1e-2),
        "\u{2030}" => alone([0; 6], 1e-3),
        "ppm" => alone([0; 6], 1e-6),
        "ppb" => alone([0; 6], 1e-9),
        "U" | "rev" | "Umdr" => alone([0; 6], 1.0),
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
    Some(Size { of: LENGTH, scale })
}

/// One symbol with its prefix, in the case that it has.
fn atom(text: &str) -> Option<Size> {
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
        (size, true) => Some(Size { scale: size.scale * by, ..size }),
        _ => None,
    });
    with.or_else(|| metre(text)).or_else(|| product(text))
}

/// `Nm`, `cNm`, `Ncm`, `gmm`: a force or a mass times a length without a sign between them.
fn product(text: &str) -> Option<Size> {
    let ends = text.char_indices().map(|(i, _)| i).skip(1);
    ends.filter_map(|i| text.split_at_checked(i)).find_map(|(left, right)| {
        let heavy = ["N", "g", "lbf", "lb", "ozf", "kgf", "kp"].iter().any(|s| left.ends_with(s));
        let left = if heavy && left.len() < 5 { atom(left)? } else { return None };
        let right = atom(right).filter(|r| r.of == LENGTH)?;
        left.times(right, 1)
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
    // `10^-3 mm`.
    if let Some((power, rest)) = rest.strip_prefix("^-").and_then(|r| r.split_at_checked(1)).filter(|_| first == 10.0) {
        if let Ok(power) = power.parse::<i32>() {
            return (10f64.powi(-power), rest.trim());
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
    const POWERS: [(&str, i8); 14] = [
        ("^-1", -1),
        ("\u{207b}\u{b9}", -1),
        ("-1", -1),
        ("^-2", -2),
        ("\u{207b}\u{b2}", -2),
        ("^2", 2),
        ("^3", 3),
        ("^4", 4),
        ("\u{b2}", 2),
        ("\u{b3}", 3),
        ("\u{2074}", 4),
        ("2", 2),
        ("3", 3),
        ("4", 4),
    ];
    let found = POWERS.iter().find_map(|(end, n)| Some((text.strip_suffix(end)?, *n)));
    found.filter(|(rest, _)| !rest.is_empty()).unwrap_or((text, 1))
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
        let part = Size { scale: 1.0, ..group(part)? }.times(Size { of: [0; 6], scale: group(part)?.scale * by }, 1)?;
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

/// What a heading says of a unit.
#[derive(Debug, Clone, PartialEq)]
enum Said {
    Unit(Unit),
    /// One letter, or `min`, that is a unit only if the row has one of its kind: `Nominal (N)`, `Limit (min)`.
    Perhaps(Unit),
    /// A part of a unit that is not named, such as `[Hundertstel]`.
    Part,
}

/// How a number under a heading goes with the unit of its row.
fn goes(said: &Said, row: Option<&Unit>) -> bool {
    match (said, row) {
        (Said::Part, _) => false,
        (Said::Perhaps(_), None) => true,
        (Said::Unit(_), None) => false,
        (Said::Unit(Unit::Size(a)) | Said::Perhaps(Unit::Size(a)), Some(Unit::Size(b))) => {
            // A row in degrees or newtons below `Actual [mm]` has a unit of its own, because such a heading is for the
            // lengths of the table. No other heading is for more than its own unit.
            let other_kind = matches!(said, Said::Perhaps(_)) || a.of == LENGTH;
            a.same(*b) || a.of != b.of && other_kind
        }
        (Said::Perhaps(_), Some(_)) => true,
        (Said::Unit(a), Some(b)) => a == b || matches!(a, Unit::Size(a) if a.of == LENGTH),
    }
}

/// The units that a heading names, with their text, and words in square brackets that nobody knows.
fn of_heading(heading: &str) -> (Vec<(String, Said)>, Vec<String>) {
    let text = plain_signs(heading);
    let (mut out, mut unknown): (Vec<(String, Said)>, Vec<String>) = (Vec::new(), Vec::new());
    let perhaps =
        |inside: &str| inside.chars().count() == 1 && !matches!(inside, "\u{b0}" | "%" | "\"") || inside == "min";
    let part = |inside: &str| {
        let lower = inside.to_lowercase();
        ["hundertstel", "tausendstel", "zehntel", "hundredth", "thousandth", "tenth"]
            .iter()
            .any(|w| lower.starts_with(w))
            || is_one_of(&lower, "\u{b5}|my|m\u{fc}|1/10|1/100|1/1000")
    };
    let mut outside = String::new();
    let mut rest = text.as_str();
    // Each bracket once. A heading has few, and a hostile one is read from left to right.
    while let Some(at) = rest.find(['[', '(', '{']) {
        let (before, from) = rest.split_at(at);
        outside.push_str(before);
        outside.push(' ');
        let mut signs = from.chars();
        let close = match signs.next() {
            Some('[') => ']',
            Some('(') => ')',
            _ => '}',
        };
        let Some((inside, after)) = signs.as_str().split_once(close) else {
            outside.push_str(signs.as_str());
            rest = "";
            break;
        };
        rest = after;
        for inside in inside.split('|').map(str::trim).filter(|i| !i.is_empty()) {
            let inside = inside.strip_prefix("in ").unwrap_or(inside);
            // `[1]`, and `[3s]`, which is a spread and no time.
            let number = inside.starts_with(|c: char| c.is_ascii_digit());
            let short = number && !part(inside) && factor(inside).1.chars().count() < 2 && !inside.ends_with('"');
            match read(inside).filter(|_| !short && !says_none(inside)) {
                Some(unit) if perhaps(inside) => out.push((inside.to_owned(), Said::Perhaps(unit))),
                Some(unit) => out.push((inside.to_owned(), Said::Unit(unit))),
                None if part(inside) => out.push((inside.to_owned(), Said::Part)),
                None if close == ']' && !says_none(inside) && inside != "1" => unknown.push(inside.to_owned()),
                None => {}
            }
        }
    }
    outside.push_str(rest);
    outside_brackets(&outside, &mut out);
    (out, unknown)
}

/// `Actual mm`, `USL µm abs`, `LSL_in`, `LSLmm`, `LSL N/mm²`: a unit as a word of its own beside others.
fn outside_brackets(text: &str, out: &mut Vec<(String, Said)>) {
    let words: Vec<&str> =
        text.split(|c: char| c.is_whitespace() || "_,;:|".contains(c)).filter(|w| !w.is_empty()).collect();
    let under = text.trim().ends_with("_in") || text.trim().ends_with("_IN");
    for (i, whole) in words.iter().enumerate().filter(|_| words.len() > 1 || words.first().is_some_and(|w| w.len() > 2))
    {
        let (first, last) = (i == 0, i + 1 == words.len());
        // `LSL-mm`, `LSL.mm`, `UT/mm`: the last part, if the whole is no unit.
        let tail = whole.rsplit(['-', '.', '/']).next().filter(|t| t.len() < whole.len());
        // `LSLmm`.
        let glued = ["mm", "\u{b5}m", "um", "inch"].iter().find(|u| {
            whole
                .strip_suffix(**u)
                .is_some_and(|name| name.ends_with(|c: char| c.is_ascii_uppercase()) && name.len() > 1)
        });
        let whole = (words.len() > 1).then_some(*whole);
        for word in whole.into_iter().chain(tail).chain(glued.copied()) {
            let lower = word.to_lowercase();
            // Words of English and German too: `in`, `um`, `min`, `at`.
            let ordinary = match lower.as_str() {
                "in" => !(last && under),
                // `Abstand um 5` is a sentence.
                "um" => {
                    !(first
                        || last
                        || words.get(i + 1).is_some_and(|w| is_one_of(&w.to_lowercase(), "abs|iso|rel|max|min")))
                }
                "min" | "max" | "st" | "sh" | "count" | "1" | "h" | "s" | "sec" | "grad" | "piece" | "pieces"
                | "each" => true,
                _ => word.chars().count() < 2 && !(last && !first),
            };
            let number = word.starts_with(|c: char| c.is_ascii_digit());
            let Some(unit) = read(word).filter(|_| !ordinary && !number) else { continue };
            let one = word.chars().count() == 1 && !matches!(word, "\u{b0}" | "%" | "\"");
            // `PA`, `MA`, `HB`, `CP`: capitals are names of columns more often than units in another case.
            let named =
                word.chars().all(|c| c.is_ascii_uppercase()) && !is_one_of(&lower, "mm|cm|inch|zoll|mpa|bar|psi");
            let said = if one || named { Said::Perhaps(unit) } else { Said::Unit(unit) };
            out.push((word.to_owned(), said));
            break;
        }
    }
}

/// The units that the headings of the numbers name, each with its heading.
pub(super) struct Named {
    units: Vec<(Field, String, String, Said)>,
    unknown: Vec<(String, String)>,
}

const WAY_OUT: &str =
    "Nothing is converted. Write the values, the nominals and the limits in one unit in the file, or \
                       let the map read columns that are in one";

impl Named {
    /// Of the columns that are read as numbers.
    pub(super) fn new<'a>(columns: impl Iterator<Item = (Field, &'a str)>) -> Named {
        let mut named = Named { units: Vec::new(), unknown: Vec::new() };
        // A deviation is read and not kept, so its unit is that of nothing.
        for (field, heading) in columns.filter(|(field, _)| *field != Field::Deviation) {
            let shown: String = heading.trim().chars().take(60).collect();
            // Whatever a hostile file has for a heading.
            let cut: String = heading.chars().take(400).collect();
            let (units, unknown) = of_heading(&cut);
            named.units.extend(units.into_iter().map(|(text, said)| (field, shown.clone(), cut_text(&text), said)));
            named.unknown.extend(unknown.into_iter().map(|text| (shown.clone(), cut_text(&text))));
        }
        named
    }

    /// Two headings with different units.
    pub(super) fn contradiction(&self) -> Option<String> {
        let mut certain = self.units.iter().filter(|(.., said)| !matches!(said, Said::Perhaps(_)));
        let (_, first, unit, said) = certain.next()?;
        let other = |(_, _, text, other): &&(Field, String, String, Said)| match (said, other) {
            (Said::Unit(Unit::Size(a)), Said::Unit(Unit::Size(b))) => !a.same(*b),
            (Said::Unit(a), Said::Unit(b)) => a != b,
            _ => text.to_lowercase() != unit.to_lowercase(),
        };
        let (_, second, name, _) = certain.find(other)?;
        Some(format!("{first:?} and {second:?} name different units, {unit} and {name}. {WAY_OUT}"))
    }

    /// Why the numbers of a row with this unit do not go with the headings.
    pub(super) fn against(&self, unit: &str, has: impl Fn(Field) -> bool) -> Option<String> {
        if says_none(unit) {
            return None;
        }
        let row = read(unit);
        let mut named = self.units.iter().filter(|(field, ..)| has(*field));
        let (_, heading, named, _) = named.find(|(.., said)| !goes(said, row.as_ref()))?;
        Some(format!("{heading:?} names the unit {named}, and the unit of the row is {}. {WAY_OUT}", cut_text(unit)))
    }

    /// What reads a heading in another way than as the unit of the row, where it can be one: `USL [N]` over mm.
    pub(super) fn doubt(&self, unit: &str, has: impl Fn(Field) -> bool) -> Option<String> {
        let row = read(unit)?;
        let other = |said: &Said| match (said, &row) {
            (Said::Perhaps(Unit::Size(a)), Unit::Size(b)) => a.of != b.of,
            (Said::Perhaps(_), _) => true,
            _ => false,
        };
        let (_, heading, named, _) = self.units.iter().filter(|(f, ..)| has(*f)).find(|(.., said)| other(said))?;
        Some(format!(
            "{named} in {heading:?} was not taken for a unit, because the rows have {}. Check it",
            cut_text(unit)
        ))
    }

    /// The words in square brackets that nobody knows as units, for the answer.
    pub(super) fn unknown(&self) -> Option<String> {
        let all: Vec<String> =
            self.unknown.iter().take(4).map(|(heading, text)| format!("{text} in {heading:?}")).collect();
        let text = "no unit that is known, so it was not held against the units of the rows. Check them";
        (!all.is_empty()).then(|| format!("{}: {text}", all.join(", ")))
    }
}

fn cut_text(text: &str) -> String {
    text.trim().chars().take(30).collect()
}

/// Whether two texts are one unit.
fn same(a: &str, b: &str) -> bool {
    match (read(a), read(b)) {
        (Some(Unit::Size(a)), Some(Unit::Size(b))) => a.same(b),
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

impl Named {
    /// The unit in the heading of the measured values.
    pub(super) fn of_values(&self) -> Option<String> {
        let certain = |(field, _, _, said): &&(Field, String, String, Said)| {
            *field == Field::Actual && matches!(said, Said::Unit(_))
        };
        self.units.iter().find(certain).and_then(|(_, _, unit, _)| unit_as_read(unit))
    }

    /// A heading with another unit than the one that the caller gives for the rows without one.
    pub(super) fn against_given(&self, given: &str) -> Option<String> {
        let row = read(given);
        let certain = self.units.iter().filter(|(.., said)| !matches!(said, Said::Perhaps(_)));
        let other = |said: &Said| match (said, &row) {
            (Said::Unit(Unit::Size(a)), Some(Unit::Size(b))) => !a.same(*b),
            _ => true,
        };
        let (_, heading, unit, _) = certain.into_iter().find(|(.., said)| other(said))?;
        Some(format!(
            "{heading:?} names the unit {unit}, and {given} was given.\nLeave out the unit, or correct the heading"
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
