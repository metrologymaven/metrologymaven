//! What a table says of its units beside the unit of a row, held against that unit.
//!
//! Nothing is converted, so a value and its limits are compared as numbers. A heading `Upper limit [mm]` above the
//! limits of a value in dm would make a wrong decision of it.

use super::map::Field;

fn is_one_of(word: &str, list: &str) -> bool {
    list.split('|').any(|one| one == word)
}

/// One name for the units that people write in several ways, and whether it is one of length.
fn canonical(unit: &str) -> (String, bool) {
    const LENGTHS: [(&str, &str); 10] = [
        ("mm", "millimeter|millimetre|millimeters|millimetres"),
        ("in", "inch|inches|zoll|\"|''"),
        ("um", "\u{b5}m|\u{3bc}m|micron|microns|micrometer|micrometre|micrometers|micrometres|mikrometer"),
        ("cm", "centimeter|centimetre|centimeters|centimetres"),
        ("m", "meter|metre|meters|metres"),
        ("ft", "foot|feet"),
        ("mil", "mils|thou"),
        ("dm", "decimeter|decimetre|dezimeter"),
        ("km", "kilometer|kilometre"),
        ("uin", "\u{b5}in|\u{3bc}in|microinch|microinches|\u{b5}inch|\u{3bc}inch"),
    ];
    let unit = unit.trim().trim_end_matches('.');
    // `Nm` is a torque.
    if unit == "nm" {
        return (unit.to_owned(), true);
    }
    let unit = unit.to_lowercase();
    match LENGTHS.iter().find(|(name, others)| unit == *name || is_one_of(&unit, others)) {
        Some((name, _)) => ((*name).to_owned(), true),
        None => (unit, false),
    }
}

/// Whether a cell is a unit of length or angle, as people write them.
fn is_unit(cell: &str) -> bool {
    const UNITS: [&str; 46] = [
        "m",
        "dm",
        "cm",
        "mm",
        "um",
        "\u{b5}m",
        "\u{3bc}m",
        "nm",
        "in",
        "inch",
        "inches",
        "\"",
        "''",
        "ft",
        "foot",
        "feet",
        "thou",
        "mil",
        "mils",
        "zoll",
        "deg",
        "degs",
        "\u{b0}",
        "grad",
        "rad",
        "degree",
        "degrees",
        "meter",
        "metre",
        "meters",
        "metres",
        "millimeter",
        "millimetre",
        "millimeters",
        "millimetres",
        "centimeter",
        "centimetre",
        "centimeters",
        "centimetres",
        "micrometer",
        "micrometre",
        "micrometers",
        "micrometres",
        "mikrometer",
        "micron",
        "microns",
    ];
    let cell = cell.trim().to_lowercase();
    UNITS.contains(&cell.strip_suffix('.').unwrap_or(&cell))
}

/// Units that are no lengths, or are in no table of this program.
const OTHERS: &str = "nm|dm|km|mrad|rad|grad|gon|arcmin|arcsec|sec|min|s|ms|h|g|kg|mg|t|n|kn|mn|nmm|ncm|knm|mnm|\u{b5}nm|\u{3bc}nm|mn\u{b7}m|\u{b5}m\u{b2}|um2|in\u{b2}|in2|inch\u{b2}|in\u{b3}|in3|mm\u{2074}|mm4|m/m|n\u{b7}m|n*m|n.m|\
        kn\u{b7}m|kgf|pa|kpa|mpa|gpa|bar|mbar|psi|n/mm\u{b2}|n/mm2|mm\u{b2}|mm2|mm^2|cm\u{b2}|cm2|m\u{b2}|m2|mm\u{b3}|mm3|\
        cm\u{b3}|cm3|l|ml|%|\u{2030}|ppm|\u{b0}c|\u{b0}f|k|c|deg c|deg f|hrc|hrb|hra|hrbw|hb|hbw|hv|hv1|hv10|hv30|shore a|\
        shore d|sha|shd|db|db(a)|v|mv|a|ma|w|kw|ohm|\u{3c9}|\u{2126}|hz|khz|rpm|1/min|j|pcs|pc|st|stk|ea|count|1|m/s|mm/s|\
        m/s\u{b2}|mm/m|\u{b5}m/m|\u{3bc}m/m|um/m|lb|lbs|lbf|oz|in-lb|ft-lb|in-lbs|ft-lbs|\u{b5}in|\u{3bc}in|uin";

/// A word such as `none` or `-` in a column of units.
fn says_none(text: &str) -> bool {
    let text = text.trim().to_lowercase();
    text.is_empty() || is_one_of(&text, "none|n/a|na|-|--|\u{2013}|\u{2014}|keine|kein|no unit|ohne")
}

/// `mm` out of `[mm]` and `(mm)`.
fn bare(text: &str) -> &str {
    let text = text.trim();
    let inside = [('[', ']'), ('(', ')')].iter().find_map(|(a, b)| text.strip_prefix(*a)?.strip_suffix(*b));
    inside.unwrap_or(text).trim()
}

/// Of what a unit is one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Length,
    Angle,
    Else,
}

/// `None` for a word that is no known unit.
fn of(unit: &str) -> Option<Of> {
    const ANGLES: &str = "deg|degs|degree|degrees|\u{b0}|grad|gon|rad|mrad|arcmin|arcsec|min|sec";
    let unit = bare(unit);
    let word = unit.trim_end_matches('.').to_lowercase();
    if canonical(unit).1 {
        Some(Of::Length)
    } else if is_one_of(&word, ANGLES) {
        Some(Of::Angle)
    } else {
        is_one_of(&word, OTHERS).then_some(Of::Else)
    }
}

/// Whether a text is a unit that this program knows, or says that there is none. Of a value in any other one nobody
/// can say how large it is, so it is held against no limit.
pub fn is_known_unit(text: &str) -> bool {
    says_none(text) || of(text).is_some()
}

/// One spelling: `N·m`, `N*m` and `Nm`, `mm²` and `mm2`.
fn plain(unit: &str) -> String {
    let sign = |c| match c {
        '\u{b2}' => Some('2'),
        '\u{b3}' => Some('3'),
        '\u{2074}' => Some('4'),
        '\u{3bc}' => Some('\u{b5}'),
        '\u{b7}' | '*' | '.' | '^' | ' ' => None,
        c => Some(c),
    };
    bare(unit).to_lowercase().chars().filter_map(sign).collect()
}

fn same(a: &str, b: &str) -> bool {
    match (canonical(bare(a)), canonical(bare(b))) {
        ((a, true), (b, true)) => a == b,
        ((_, false), (_, false)) => {
            let name = |unit: &str| match plain(unit) {
                word if is_one_of(&word, "deg|degs|degree|degrees|\u{b0}") => "deg".to_owned(),
                word => word,
            };
            name(a) == name(b)
        }
        _ => false,
    }
}

/// Whether a number under a heading with the first unit cannot stand in a row with the second one. A row in degrees
/// or newtons below `Actual [mm]` has a unit of its own, because such a heading is for the lengths of the table. No
/// other heading is for more than its own unit.
fn apart(heading: &str, row: &str) -> bool {
    if same(heading, row) {
        return false;
    }
    let of_lengths = of(heading) == Some(Of::Length);
    !(of_lengths && matches!(of(row), Some(Of::Angle | Of::Else)))
}

/// Words for a part of a length that no table of units has. In brackets behind a limit they say how it is counted.
const PARTS: &str =
    "hundertstel|1/100|1/100 mm|0.01 mm|0,01 mm|tausendstel|1/1000|1/1000 mm|zehntel|1/10|1/10 mm|hundredths|\
                     thousandths|tenths|\u{b5}|my|m\u{fc}|10^-3 mm|e-3 mm";

/// The unit that a heading names: a known one in brackets anywhere in it, or as a word of its own as in `Actual mm` or
/// `USL \u{b5}m abs`. A bracket can also say something else, as in `Limit (min)` or `Actual [Channel 1]`.
fn of_heading(heading: &str) -> Option<String> {
    // They are no units there, or so short that a round bracket with them is more often something else.
    const NEVER: &str = "min|1|count";
    const IN_ROUND: &str = "a|c|g|h|j|k|l|ma|ms|mv|s|sec|st|t|v|w|pc|ea";
    let text = heading.trim().replace('_', " ");
    for (open, close) in [('[', ']'), ('(', ')')] {
        for inside in
            text.split(open).skip(1).filter_map(|rest| rest.split_once(close)).map(|(inside, _)| inside.trim())
        {
            let inside = inside.strip_prefix("in ").unwrap_or(inside);
            let word = inside.to_lowercase();
            let other = is_one_of(&word, NEVER) || open == '(' && is_one_of(&word, IN_ROUND);
            if is_one_of(&word, PARTS) || of(inside).is_some() && !other {
                return Some(inside.to_owned());
            }
        }
    }
    const WORDS: &str = "mm|\u{b5}m|\u{3bc}m|cm|inch|inches|zoll|micron|microns|millimeter|millimetre|millimeters|\
                         millimetres|mikrometer|micrometer|micrometre";
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || "/,;:()[]".contains(c)).collect();
    let last = words.last().filter(|_| words.len() > 1).filter(|w| is_unit(w) && w.to_lowercase() != "in");
    let word = words.iter().find(|w| words.len() > 1 && is_one_of(&w.to_lowercase(), WORDS));
    word.or(last).map(|w| (*w).to_owned())
}

/// The units that the headings of the numbers name, each with its heading.
pub(super) struct Named(Vec<(Field, String, String)>);

const WAY_OUT: &str =
    "Nothing is converted. Write the values, the nominals and the limits in one unit in the file, or \
                       let the map read columns that are in one";

impl Named {
    /// Of the columns that are read as numbers.
    pub(super) fn new<'a>(columns: impl Iterator<Item = (Field, &'a str)>) -> Named {
        let shown = |heading: &str| heading.trim().chars().take(60).collect::<String>();
        // A deviation is read and not kept, so its unit is that of nothing.
        let kept = columns.filter(|(field, _)| *field != Field::Deviation);
        Named(kept.filter_map(|(field, h)| Some((field, shown(h), of_heading(h)?))).collect())
    }

    /// Two headings with different units.
    pub(super) fn contradiction(&self) -> Option<String> {
        let (_, first, unit) = self.0.first()?;
        let (_, other, second) = self.0.iter().find(|(_, _, u)| !same(unit, u))?;
        Some(format!("{first:?} and {other:?} name different units, {unit} and {second}. {WAY_OUT}"))
    }

    /// Why the numbers of a row with this unit do not go with the headings.
    pub(super) fn against(&self, unit: &str, has: impl Fn(Field) -> bool) -> Option<String> {
        let mut named = self.0.iter().filter(|(field, ..)| has(*field) && !says_none(unit));
        let (_, heading, named) = named.find(|(.., named)| apart(named, unit))?;
        let unit: String = unit.trim().chars().take(30).collect();
        Some(format!("{heading:?} names the unit {named}, and the unit of the row is {unit}. {WAY_OUT}"))
    }
}
