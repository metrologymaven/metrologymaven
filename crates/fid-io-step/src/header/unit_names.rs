//! The length that the name of a unit says, in the languages of the CAD systems and people that
//! write STEP files (REQ-IO.CAD.STEP.HDR-006, REQ-IO.CAD.STEP.HDR-007).
//!
//! It is used only to find a name and a factor that contradict each other. A name that is not
//! known here says nothing.

/// Names of whole units with their length in metres, in the form [`plain`] gives them.
const NAMES: &[(&str, f64)] = &[
    // Inch: English, German, French, Italian, Spanish, Portuguese, Swedish, Dutch, Japanese, Chinese.
    ("INCH", 0.0254),
    ("INCHES", 0.0254),
    ("INCHS", 0.0254),
    ("IN", 0.0254),
    ("INS", 0.0254),
    ("ZOLL", 0.0254),
    ("POUCE", 0.0254),
    ("POUCES", 0.0254),
    ("POLLICE", 0.0254),
    ("POLLICI", 0.0254),
    ("PULGADA", 0.0254),
    ("PULGADAS", 0.0254),
    ("POLEGADA", 0.0254),
    ("POLEGADAS", 0.0254),
    ("TUM", 0.0254),
    ("DUIM", 0.0254),
    ("INCHI", 0.0254),
    ("YINGCUN", 0.0254),
    // Foot.
    ("FOOT", 0.3048),
    ("FEET", 0.3048),
    ("FT", 0.3048),
    ("FUSS", 0.3048),
    ("PIED", 0.3048),
    ("PIEDS", 0.3048),
    ("PIEDE", 0.3048),
    ("PIEDI", 0.3048),
    ("PIE", 0.3048),
    ("PIES", 0.3048),
    ("PE", 0.3048),
    ("PES", 0.3048),
    ("FUITO", 0.3048),
    ("YINGCHI", 0.3048),
    // No units of this program, but their names say a length.
    ("YARD", 0.9144),
    ("YARDS", 0.9144),
    ("YD", 0.9144),
    ("MILE", 1609.344),
    ("MILES", 1609.344),
    ("MIL", 0.000_025_4),
    ("MILS", 0.000_025_4),
    ("THOU", 0.000_025_4),
    ("MICROINCH", 0.000_000_025_4),
    ("MICROINCHES", 0.000_000_025_4),
    // Symbols and short forms of the metre and its parts.
    ("M", 1.0),
    ("KM", 1000.0),
    ("DM", 0.1),
    ("CM", 0.01),
    ("MM", 0.001),
    ("MMS", 0.001),
    ("UM", 0.000_001),
    ("MICRON", 0.000_001),
    ("MICRONS", 0.000_001),
    ("MIKRON", 0.000_001),
    ("MICRONE", 0.000_001),
    ("MICRA", 0.000_001),
    ("NM", 0.000_000_001),
    // Chinese without tones, and the short forms of Japanese.
    ("MI", 1.0),
    ("LIMI", 0.01),
    ("HAOMI", 0.001),
    ("WEIMI", 0.000_001),
    ("NAMI", 0.000_000_001),
    ("SENCHI", 0.01),
    ("MIRI", 0.001),
];

/// What stands before the metre, in the spellings of these languages.
const PREFIXES: &[(&str, f64)] = &[
    ("KILO", 1000.0),
    ("CHILO", 1000.0),
    ("QUILO", 1000.0),
    ("KIRO", 1000.0),
    ("DECI", 0.1),
    ("DEZI", 0.1),
    ("CENTI", 0.01),
    ("ZENTI", 0.01),
    ("SENTI", 0.01),
    ("SENCHI", 0.01),
    ("MILLI", 0.001),
    ("MILI", 0.001),
    ("MIRI", 0.001),
    ("MICRO", 0.000_001),
    ("MIKRO", 0.000_001),
    ("MAIKURO", 0.000_001),
    ("NANO", 0.000_000_001),
];

/// The metre: English, French, German, Italian, Spanish, Portuguese, Swedish, Polish, Japanese.
const METRES: &[&str] = &[
    "METRE", "METRES", "METER", "METERS", "METERN", "METRO", "METROS", "METRI", "METR", "METRY", "METORU", "MEETORU",
    "MEETER",
];

/// Longest name that is looked up; every known one is shorter.
const MAX_NAME_CHARS: usize = 64;

/// The name in capitals without spaces, points, hyphens and underscores, and the accents of the
/// languages above taken off. `None` for a name longer than any known one.
fn plain(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_whitespace() || matches!(c, '.' | '-' | '_') {
            continue;
        }
        match c {
            'è' | 'é' | 'È' | 'É' => out.push('E'),
            'í' | 'Í' => out.push('I'),
            'ó' | 'Ó' => out.push('O'),
            'ß' => out.push_str("SS"),
            // Micro sign and Greek mu.
            '\u{b5}' | '\u{3bc}' => out.push('U'),
            c => out.push(c.to_ascii_uppercase()),
        }
        if out.len() > MAX_NAME_CHARS {
            return None;
        }
    }
    Some(out)
}

/// The length in metres that a name says, if it says one.
pub(super) fn metres(name: &str) -> Option<f64> {
    match name.trim() {
        "\"" => return Some(0.0254),
        "'" => return Some(0.3048),
        _ => {}
    }
    let name = plain(name)?;
    if let Some((_, m)) = NAMES.iter().find(|(n, _)| *n == name) {
        return Some(*m);
    }
    if METRES.contains(&name.as_str()) {
        return Some(1.0);
    }
    PREFIXES.iter().find(|(p, _)| name.strip_prefix(p).is_some_and(|rest| METRES.contains(&rest))).map(|(_, m)| *m)
}
