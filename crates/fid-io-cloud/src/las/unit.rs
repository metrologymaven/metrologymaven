//! The length unit of a LAS file, from what it says about its coordinate system. The text is
//! untrusted and is read for nothing else. Which encodings real files use is \[unverified\].
//!
//! Only a file that says nothing leaves the unit to the caller. What it does say is never dropped:
//! a unit that is not understood is named, and two units in one file are refused.

use fid_geo_frame::LengthUnit;
use fid_io_las::{Vlr, VlrKind};

/// A unit that LAS files use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileUnit {
    Known(LengthUnit),
    /// 1200/3937 m. It is 2 parts in a million longer than the foot: a metre in 500 km.
    SurveyFoot,
}
impl FileUnit {
    pub fn metres(self, v: f64) -> f64 {
        match self.ratio() {
            (1, 1) => v,
            (num, den) => v * f64::from(num) / f64::from(den),
        }
    }
    fn ratio(self) -> (u32, u32) {
        match self {
            FileUnit::Known(unit) => unit.ratio(),
            FileUnit::SurveyFoot => (1200, 3937),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            FileUnit::Known(unit) => unit.symbol(),
            FileUnit::SurveyFoot => "US survey foot",
        }
    }
    /// The unit of that many metres. Files write the factor with 7 digits or more, and the two feet
    /// differ in the sixth.
    fn of(metres: f64) -> Option<FileUnit> {
        let all = LengthUnit::ALL.into_iter().map(FileUnit::Known).chain([FileUnit::SurveyFoot]);
        all.into_iter().find(|u| {
            let (num, den) = u.ratio();
            let exact = f64::from(num) / f64::from(den);
            (metres - exact).abs() <= 1e-7 * exact
        })
    }
}

/// What the coordinate system says about lengths. The texts are for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declared {
    /// Every length is in this unit; the text is what had to be assumed for that.
    Unit(FileUnit, Option<String>),
    /// The coordinates are angles on the earth.
    Angles,
    /// More than one unit.
    Mixed(String),
    /// One unit with a known length that this program does not have.
    Unsupported(String),
    /// Something that this program does not understand.
    Unread(String),
    Nothing,
}

pub fn declared(records: &[&Vlr]) -> Declared {
    let read = |kind, of: fn(&[u8]) -> Declared| {
        records.iter().find(|v| v.kind() == kind).map(|v| match v.payload.bytes() {
            Some(bytes) => of(bytes.as_bytes()),
            None => Declared::Unread("a coordinate system record that is too large".into()),
        })
    };
    let keys = read(VlrKind::GeoKeyDirectory, of_keys);
    match (read(VlrKind::WktCrs, |b| of_wkt(&wkt_text(b))), keys) {
        (Some(Declared::Unit(a, _)), Some(Declared::Unit(b, _))) if a != b => {
            Declared::Mixed(format!("{} in one record, {} in another", a.name(), b.name()))
        }
        (Some(Declared::Nothing | Declared::Unread(_)) | None, Some(keys)) => keys,
        (Some(wkt), _) => wkt,
        (None, None) => Declared::Nothing,
    }
}

/// A coordinate system as text, without the padding.
pub fn wkt_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string()
}

fn short(text: &str) -> String {
    text.chars().take(80).collect()
}

/// Every linear unit of the text must be the same one: a file may give heights in another unit.
fn of_wkt(text: &str) -> Declared {
    // The body and the length in metres of each linear unit.
    let mut found: Vec<(String, Option<f64>)> = Vec::new();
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
                    return Declared::Unread("a coordinate system with too many levels".into());
                }
                open.push(name);
                let is = |list: &[&str]| list.iter().any(|n| name.eq_ignore_ascii_case(n));
                projected |= is(&["PROJCS", "PROJCRS", "PROJECTEDCRS", "LOCAL_CS", "ENGCRS", "ENGINEERINGCRS"]);
                angles |= is(&["GEOGCS", "GEOGCRS", "GEODCRS", "GEOGRAPHICCRS"]);
                // The units of a base system and of a parameter or an extent are of that alone.
                let other = [
                    "GEOGCS",
                    "BASEGEOGCRS",
                    "BASEGEODCRS",
                    "GEOGCRS",
                    "GEODCRS",
                    "PRIMEM",
                    "ELLIPSOID",
                    "PARAMETER",
                    "VERTICALEXTENT",
                ];
                let of_other = open.iter().any(|n| other.iter().any(|b| n.eq_ignore_ascii_case(b)));
                if is(&["UNIT", "LENGTHUNIT"]) && !of_other {
                    let body = text.get(i + 1..).unwrap_or_default();
                    let shown = short(body.split([']', ')']).next().unwrap_or_default());
                    let length = factor(body);
                    if !found.iter().any(|(s, l)| *s == shown && *l == length) && found.len() < 8 {
                        found.push((shown, length));
                    }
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
    if angles && !projected {
        return Declared::Angles;
    }
    let all = || found.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>().join("; ");
    let units: Vec<Option<FileUnit>> = found.iter().map(|(_, l)| l.and_then(FileUnit::of)).collect();
    match (units.as_slice(), found.as_slice()) {
        ([], _) if text.trim().is_empty() => Declared::Nothing,
        ([], _) => Declared::Unread(format!("a coordinate system without a unit: {}", short(text))),
        ([Some(first), rest @ ..], _) if rest.iter().all(|u| *u == Some(*first)) => Declared::Unit(*first, None),
        ([None], [(_, Some(_))]) => Declared::Unsupported(all()),
        ([None], _) => Declared::Unread(all()),
        _ => Declared::Mixed(all()),
    }
}

/// The number after the name in `"metre",1,...]`.
fn factor(body: &str) -> Option<f64> {
    let (_, after) = body.trim_start().strip_prefix('"')?.split_once('"')?;
    let number = after.trim_start().strip_prefix(',')?;
    let end = number.find([',', ']', ')']).unwrap_or(number.len());
    number.get(..end)?.trim().parse().ok().filter(|v: &f64| v.is_finite() && *v > 0.0)
}

const MODEL_TYPE: u16 = 1024;
const GEOCENTRIC_UNITS: u16 = 2052;
const PROJECTED_SYSTEM: u16 = 3072;
const LINEAR_UNITS: u16 = 3076;
const VERTICAL_SYSTEM: u16 = 4096;
const VERTICAL_UNITS: u16 = 4099;
const METRE: u16 = 9001;
const FOOT: u16 = 9002;
const SURVEY_FOOT: u16 = 9003;
const USER_DEFINED: u16 = 32767;

/// A GeoTIFF key directory: four numbers per key, after a head of four.
fn of_keys(bytes: &[u8]) -> Declared {
    let words: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    // A value is in the entry itself when its place is 0.
    let value = |key| {
        let entry = words.chunks_exact(4).skip(1).find(|e| e[0] == key && e[1] == 0);
        entry.map(|e| e[3]).filter(|v| *v != 0)
    };
    if value(MODEL_TYPE) == Some(2) {
        return Declared::Angles;
    }
    let unit = |code| match code {
        METRE => Some(FileUnit::Known(LengthUnit::M)),
        FOOT => Some(FileUnit::Known(LengthUnit::Ft)),
        SURVEY_FOOT => Some(FileUnit::SurveyFoot),
        _ => None,
    };
    let name = |code| match unit(code) {
        Some(u) => u.name().to_string(),
        None if code == USER_DEFINED => "a unit of its own".into(),
        None => format!("EPSG unit {code}"),
    };
    let system = |key| value(key).filter(|v| *v != USER_DEFINED);
    match (value(LINEAR_UNITS).or(value(GEOCENTRIC_UNITS)), value(VERTICAL_UNITS)) {
        (Some(a), Some(b)) if a != b => Declared::Mixed(format!("{} across and {} up", name(a), name(b))),
        (Some(a), up) => match unit(a) {
            None => Declared::Unread(name(a)),
            Some(u) => {
                let doubt = system(VERTICAL_SYSTEM).filter(|_| up.is_none());
                Declared::Unit(
                    u,
                    doubt.map(|c| format!("heights are in EPSG:{c} without a unit: read as {}", u.name())),
                )
            }
        },
        (None, Some(b)) => Declared::Unread(format!("{} up, and nothing about the other directions", name(b))),
        (None, None) => match system(PROJECTED_SYSTEM) {
            Some(c) => Declared::Unread(format!("coordinate system EPSG:{c}, without its unit")),
            None => Declared::Nothing,
        },
    }
}

/// The directory of a file whose coordinates are metres in a system of its own.
pub fn metre_keys() -> Vec<u8> {
    let own = USER_DEFINED;
    [[1, 1, 0, 4], [MODEL_TYPE, 0, 1, 1], [3072, 0, 1, own], [LINEAR_UNITS, 0, 1, METRE], [VERTICAL_UNITS, 0, 1, METRE]]
        .into_iter()
        .flatten()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Declared = Declared::Unit(FileUnit::Known(LengthUnit::M), None);
    const FT: Declared = Declared::Unit(FileUnit::Known(LengthUnit::Ft), None);

    #[test]
    fn units_of_a_coordinate_system() {
        let projected =
            r#"PROJCS["a, UNIT[b",GEOGCS["g",UNIT["degree",0.0174532925199433]],PARAMETER["k",1],UNIT["metre",1]]"#;
        assert_eq!(of_wkt(projected), M);
        let feet = r#"PROJCS["a",GEOGCS["g",UNIT["degree",0.0174532925199433]],UNIT["foot",0.3048]]"#;
        assert_eq!(of_wkt(feet), FT);
        // Survey feet are not international feet, however many digits the file gives.
        for digits in ["0.304800609601219", "0.3048006096012192", "0.30480061"] {
            let survey = feet.replace("0.3048]", &format!("{digits}]"));
            assert_eq!(of_wkt(&survey), Declared::Unit(FileUnit::SurveyFoot, None), "{digits}");
        }
        let mixed = format!(r#"COMPD_CS["c",{feet},VERT_CS["v",UNIT["metre",1]]]"#);
        assert_eq!(of_wkt(&mixed), Declared::Mixed(r#""foot",0.3048; "metre",1"#.into()));
        let clarke = feet.replace(r#""foot",0.3048"#, r#""Clarke's foot",0.3047972654"#);
        assert_eq!(of_wkt(&clarke), Declared::Unsupported(r#""Clarke's foot",0.3047972654"#.into()));
        let odd = feet.replace(r#""foot",0.3048"#, r#""cubit""#);
        assert_eq!(of_wkt(&odd), Declared::Unread(r#""cubit""#.into()));
        assert_eq!(of_wkt(r#"GEOGCS["g",UNIT["degree",0.0174532925199433]]"#), Declared::Angles);
        assert!(matches!(of_wkt("no brackets"), Declared::Unread(_)));
        assert_eq!(of_wkt(""), Declared::Nothing);
        assert_eq!(of_wkt(r#"ENGCRS["e",CS[Cartesian,3],LENGTHUNIT["metre",1]]"#), M);
    }

    #[test]
    fn units_of_a_key_directory() {
        let keys = |list: &[(u16, u16)]| {
            let all = [[1, 1, 0, 4]].into_iter().chain(list.iter().map(|(k, v)| [*k, 0, 1, *v]));
            of_keys(&all.flatten().flat_map(u16::to_le_bytes).collect::<Vec<_>>())
        };
        assert_eq!(of_keys(&metre_keys()), M);
        assert_eq!(of_keys(&[1, 0, 1]), Declared::Nothing);
        assert_eq!(keys(&[(LINEAR_UNITS, FOOT)]), FT);
        assert_eq!(keys(&[(LINEAR_UNITS, SURVEY_FOOT)]), Declared::Unit(FileUnit::SurveyFoot, None));
        assert!(matches!(keys(&[(LINEAR_UNITS, FOOT), (VERTICAL_UNITS, METRE)]), Declared::Mixed(_)));
        assert!(matches!(keys(&[(LINEAR_UNITS, FOOT), (VERTICAL_SYSTEM, 5703)]), Declared::Unit(_, Some(_))));
        assert!(matches!(keys(&[(LINEAR_UNITS, 9005)]), Declared::Unread(s) if s == "EPSG unit 9005"));
        assert!(matches!(keys(&[(PROJECTED_SYSTEM, 2225)]), Declared::Unread(s) if s.contains("EPSG:2225")));
        assert!(matches!(keys(&[(VERTICAL_UNITS, METRE)]), Declared::Unread(_)));
        assert_eq!(keys(&[(MODEL_TYPE, 2)]), Declared::Angles);
    }
}
