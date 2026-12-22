//! The length unit of a LAS file, from what it says about its coordinate system. The text is
//! untrusted and is read for nothing else. Which encodings real files use is \[unverified\].

use fid_geo_frame::LengthUnit;
use fid_io_las::{Vlr, VlrKind};

/// What the coordinate system says about lengths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Declared {
    /// Every length is in this unit.
    Unit(LengthUnit),
    /// The coordinates are angles on the earth.
    Angles,
    /// Nothing, or a unit that this program does not know.
    Unknown,
}

pub fn declared(records: &[&Vlr]) -> Declared {
    let payload = |kind| records.iter().find(|v| v.kind() == kind).and_then(|v| v.payload.bytes());
    if let Some(wkt) = payload(VlrKind::WktCrs) {
        return of_wkt(&wkt_text(wkt.as_bytes()));
    }
    payload(VlrKind::GeoKeyDirectory).map_or(Declared::Unknown, |keys| of_keys(keys.as_bytes()))
}

/// A coordinate system as text, without the padding.
pub fn wkt_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string()
}

/// Metres in the unit, as a file writes it.
fn by_factor(metres: f64) -> Option<LengthUnit> {
    LengthUnit::ALL.into_iter().find(|u| {
        let (num, den) = u.ratio();
        f64::from(num) / f64::from(den) == metres
    })
}

/// Every linear unit of the text must be the same one: a file may give heights in another unit.
fn of_wkt(text: &str) -> Declared {
    let mut found: Option<LengthUnit> = None;
    // The names of the open brackets.
    let mut open: Vec<&str> = Vec::new();
    let (mut word, mut quoted, mut angles, mut projected) = (0, false, false, false);
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '[' | '(' => {
                let name = text.get(word..i).unwrap_or_default().trim();
                word = i + 1;
                if open.len() == 64 {
                    return Declared::Unknown;
                }
                open.push(name);
                let is = |list: &[&str]| list.iter().any(|n| name.eq_ignore_ascii_case(n));
                projected |= is(&["PROJCS", "PROJCRS", "PROJECTEDCRS", "LOCAL_CS", "ENGCRS", "ENGINEERINGCRS"]);
                angles |= is(&["GEOGCS", "GEOGCRS", "GEODCRS", "GEOGRAPHICCRS"]);
                let parent = open.len().checked_sub(2).and_then(|i| open.get(i)).copied().unwrap_or_default();
                let base = ["GEOGCS", "BASEGEOGCRS", "BASEGEODCRS", "GEOGCRS", "GEODCRS", "PRIMEM", "ELLIPSOID"];
                let of_base = open.iter().any(|n| base.iter().any(|b| n.eq_ignore_ascii_case(b)));
                // Inside a parameter a unit is of that parameter alone.
                if (is(&["UNIT"]) || is(&["LENGTHUNIT"])) && !of_base && !parent.eq_ignore_ascii_case("PARAMETER") {
                    let body = text.get(i + 1..).unwrap_or_default();
                    let Some(unit) = factor(body).and_then(by_factor) else { return Declared::Unknown };
                    if found.is_some_and(|f| f != unit) {
                        return Declared::Unknown;
                    }
                    found = Some(unit);
                }
            }
            ']' | ')' => {
                open.pop();
                word = i + 1;
            }
            ',' => word = i + 1,
            _ => {}
        }
    }
    match found {
        Some(_) if angles && !projected => Declared::Angles,
        Some(unit) => Declared::Unit(unit),
        None if angles && !projected => Declared::Angles,
        None => Declared::Unknown,
    }
}

/// The number after the name in `"metre",1,...]`.
fn factor(body: &str) -> Option<f64> {
    let (_, after) = body.trim_start().strip_prefix('"')?.split_once('"')?;
    let number = after.trim_start().strip_prefix(',')?;
    let end = number.find([',', ']', ')']).unwrap_or(number.len());
    number.get(..end)?.trim().parse().ok()
}

const MODEL_TYPE: u16 = 1024;
const LINEAR_UNITS: u16 = 3076;
const VERTICAL_UNITS: u16 = 4099;
const METRE: u16 = 9001;
const FOOT: u16 = 9002;

/// A GeoTIFF key directory: four numbers per key, after a head of four.
fn of_keys(bytes: &[u8]) -> Declared {
    let words: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    // A value is in the entry itself when its place is 0.
    let value = |key| words.chunks_exact(4).skip(1).find(|e| e[0] == key && e[1] == 0).map(|e| e[3]);
    if value(MODEL_TYPE) == Some(2) {
        return Declared::Angles;
    }
    let unit = |code| match code {
        METRE => Some(LengthUnit::M),
        FOOT => Some(LengthUnit::Ft),
        _ => None,
    };
    match (value(LINEAR_UNITS).map(unit), value(VERTICAL_UNITS).map(unit)) {
        (Some(Some(a)), None) => Declared::Unit(a),
        (Some(Some(a)), Some(Some(b))) if a == b => Declared::Unit(a),
        _ => Declared::Unknown,
    }
}

/// The directory of a file whose coordinates are metres in a system of its own.
pub fn metre_keys() -> Vec<u8> {
    let own = 32767;
    [[1, 1, 0, 4], [MODEL_TYPE, 0, 1, 1], [3072, 0, 1, own], [LINEAR_UNITS, 0, 1, METRE], [VERTICAL_UNITS, 0, 1, METRE]]
        .into_iter()
        .flatten()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_of_a_coordinate_system() {
        let projected =
            r#"PROJCS["a, UNIT[b",GEOGCS["g",UNIT["degree",0.0174532925199433]],PARAMETER["k",1],UNIT["metre",1]]"#;
        assert_eq!(of_wkt(projected), Declared::Unit(LengthUnit::M));
        let feet = r#"PROJCS["a",GEOGCS["g",UNIT["degree",0.0174532925199433]],UNIT["foot",0.3048]]"#;
        assert_eq!(of_wkt(feet), Declared::Unit(LengthUnit::Ft));
        // Survey feet are not international feet.
        assert_eq!(of_wkt(&feet.replace("0.3048]", "0.304800609601219]")), Declared::Unknown);
        let mixed = format!(r#"COMPD_CS["c",{feet},VERT_CS["v",UNIT["metre",1]]]"#);
        assert_eq!(of_wkt(&mixed), Declared::Unknown);
        assert_eq!(of_wkt(r#"GEOGCS["g",UNIT["degree",0.0174532925199433]]"#), Declared::Angles);
        assert_eq!(of_wkt("no brackets"), Declared::Unknown);
        assert_eq!(of_wkt(r#"ENGCRS["e",CS[Cartesian,3],LENGTHUNIT["metre",1]]"#), Declared::Unit(LengthUnit::M));
        assert_eq!(of_keys(&metre_keys()), Declared::Unit(LengthUnit::M));
        assert_eq!(of_keys(&[1, 0, 1]), Declared::Unknown);
    }
}
