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
    /// The file describes its coordinates twice, and not the same. With the units that it names, `None`
    /// for one that this program does not know.
    Contradictory(String, Vec<Option<FileUnit>>),
    /// One unit with a known length that this program does not have.
    Unsupported(String),
    /// Something that this program does not understand.
    Unread(String),
    Nothing,
}

/// What one record says about heights in particular.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Heights {
    /// Their unit.
    Stated,
    /// That they are in a system of their own, but not their unit. The text names the system.
    Unclear(String),
    Unsaid,
}

/// What one record says.
#[derive(Debug, Clone)]
struct Said {
    what: Declared,
    /// Every unit that it names, `None` for one that is not known here.
    units: Vec<Option<FileUnit>>,
    heights: Heights,
}
impl Said {
    fn unread(text: String) -> Said {
        Said { what: Declared::Unread(text), units: Vec::new(), heights: Heights::Unsaid }
    }
    fn describe(&self) -> String {
        match &self.what {
            Declared::Unit(u, _) => u.name().into(),
            Declared::Angles => "longitude and latitude".into(),
            Declared::Mixed(t) | Declared::Unsupported(t) | Declared::Unread(t) | Declared::Contradictory(t, _) => {
                t.clone()
            }
            Declared::Nothing => "nothing".into(),
        }
    }
    /// With the doubt about heights, if `other` does not remove it.
    fn alone(self, other: &Heights) -> Declared {
        let unclear = match (&self.heights, other) {
            (Heights::Stated, _) | (_, Heights::Stated) => None,
            (Heights::Unclear(system), _) | (_, Heights::Unclear(system)) => Some(system),
            _ => None,
        };
        match (self.what, unclear) {
            (Declared::Unit(u, _), Some(system)) => {
                Declared::Unit(u, Some(format!("heights are in {system} without a unit: read as {}", u.name())))
            }
            (what, _) => what,
        }
    }
}

pub fn declared(records: &[&Vlr]) -> Declared {
    let read = |kind, of: fn(&[u8]) -> Said| {
        records.iter().find(|v| v.kind() == kind).map(|v| match v.payload.bytes() {
            Some(bytes) => of(bytes.as_bytes()),
            None => Said::unread("a coordinate system record that is too large".into()),
        })
    };
    let said = |s: &Said| s.what != Declared::Nothing;
    let wkt = read(VlrKind::WktCrs, |b| wkt(&wkt_text(b))).filter(said);
    match (wkt, read(VlrKind::GeoKeyDirectory, keys).filter(said)) {
        (Some(wkt), Some(keys)) => both(wkt, keys),
        (Some(one), None) | (None, Some(one)) => one.alone(&Heights::Unsaid),
        (None, None) => Declared::Nothing,
    }
}

/// What the two records say together. LAS allows both kinds, and nothing makes them agree.
fn both(wkt: Said, keys: Said) -> Declared {
    let angles = |s: &Said| s.what == Declared::Angles;
    let mut units: Vec<Option<FileUnit>> = Vec::new();
    for unit in wkt.units.iter().chain(&keys.units) {
        if !units.contains(unit) {
            units.push(*unit);
        }
    }
    // A record with two units in itself cannot be saved by the other one.
    if matches!(wkt.what, Declared::Mixed(_)) {
        return wkt.what;
    }
    if units.len() > 1 && wkt.units.is_empty() && !angles(&wkt) {
        return keys.what;
    }
    if units.len() > 1 || (angles(&wkt) || angles(&keys)) && !units.is_empty() {
        let text = format!("{} in the WKT record, but {} in the GeoKeys", wkt.describe(), keys.describe());
        return Declared::Contradictory(text, units);
    }
    // They agree, or one of them names no unit.
    let better = |s: &Said| angles(s) || matches!(s.what, Declared::Unit(..));
    if !better(&wkt) && (better(&keys) || wkt.units.is_empty()) {
        return keys.alone(&wkt.heights);
    }
    wkt.alone(&keys.heights)
}

/// A coordinate system as text, without the padding.
pub fn wkt_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string()
}

fn short(text: &str) -> String {
    text.chars().take(80).collect()
}

/// Every linear unit of the text must be the same one: a file may give heights in another unit.
fn wkt(text: &str) -> Said {
    // The body and the length in metres of each linear unit.
    let mut found: Vec<(String, Option<f64>)> = Vec::new();
    let (mut vertical, mut up) = (None, false);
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
                    return Said::unread("a coordinate system with too many levels".into());
                }
                open.push(name);
                let is = |list: &[&str]| list.iter().any(|n| name.eq_ignore_ascii_case(n));
                projected |= is(&["PROJCS", "PROJCRS", "PROJECTEDCRS", "LOCAL_CS", "ENGCRS", "ENGINEERINGCRS"]);
                angles |= is(&["GEOGCS", "GEOGCRS", "GEODCRS", "GEOGRAPHICCRS"]);
                const VERTICAL: [&str; 4] = ["VERT_CS", "VERTCRS", "VERTICALCRS", "BASEVERTCRS"];
                let body = text.get(i + 1..).unwrap_or_default();
                if is(&VERTICAL) {
                    let name = body.split(',').next().unwrap_or_default().trim();
                    vertical.get_or_insert_with(|| short(name));
                }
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
                    up |= open.iter().any(|n| VERTICAL.iter().any(|v| n.eq_ignore_ascii_case(v)));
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
        return Said { what: Declared::Angles, units: Vec::new(), heights: Heights::Unsaid };
    }
    let all = || found.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>().join("; ");
    let units: Vec<Option<FileUnit>> = found.iter().map(|(_, l)| l.and_then(FileUnit::of)).collect();
    let heights = match vertical {
        _ if up => Heights::Stated,
        Some(name) => Heights::Unclear(name),
        None => Heights::Unsaid,
    };
    let what = match (units.as_slice(), found.as_slice()) {
        ([], _) if text.trim().is_empty() => Declared::Nothing,
        ([], _) => Declared::Unread(format!("a coordinate system without a unit: {}", short(text))),
        ([Some(first), rest @ ..], _) if rest.iter().all(|u| *u == Some(*first)) => Declared::Unit(*first, None),
        ([None], [(_, Some(_))]) => Declared::Unsupported(all()),
        ([None], _) => Declared::Unread(all()),
        _ => Declared::Mixed(all()),
    };
    Said { what, units, heights }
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
fn keys(bytes: &[u8]) -> Said {
    let words: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    // A value is in the entry itself when its place is 0.
    let value = |key| {
        let entry = words.chunks_exact(4).skip(1).find(|e| e[0] == key && e[1] == 0);
        entry.map(|e| e[3]).filter(|v| *v != 0)
    };
    if value(MODEL_TYPE) == Some(2) {
        return Said { what: Declared::Angles, units: Vec::new(), heights: Heights::Unsaid };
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
    let (across, up) = (value(LINEAR_UNITS).or(value(GEOCENTRIC_UNITS)), value(VERTICAL_UNITS));
    let what = match (across, up) {
        (Some(a), Some(b)) if a != b => Declared::Mixed(format!("{} across and {} up", name(a), name(b))),
        (Some(a), _) => unit(a).map_or_else(|| Declared::Unread(name(a)), |u| Declared::Unit(u, None)),
        (None, Some(b)) => Declared::Unread(format!("{} up, and nothing about the other directions", name(b))),
        (None, None) => match system(PROJECTED_SYSTEM) {
            Some(c) => Declared::Unread(format!("coordinate system EPSG:{c}, without its unit")),
            None => Declared::Nothing,
        },
    };
    let heights = match (up, system(VERTICAL_SYSTEM)) {
        (Some(_), _) => Heights::Stated,
        (None, Some(c)) => Heights::Unclear(format!("EPSG:{c}")),
        (None, None) => Heights::Unsaid,
    };
    Said { what, units: across.into_iter().chain(up).map(unit).collect(), heights }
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
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn of_wkt(text: &str) -> Declared {
        wkt(text).alone(&Heights::Unsaid)
    }
    fn of_keys(bytes: &[u8]) -> Declared {
        super::keys(bytes).alone(&Heights::Unsaid)
    }
    fn directory(list: &[(u16, u16)]) -> Vec<u8> {
        let all = [[1, 1, 0, 4]].into_iter().chain(list.iter().map(|(k, v)| [*k, 0, 1, *v]));
        all.flatten().flat_map(u16::to_le_bytes).collect()
    }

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
        let keys = |list: &[(u16, u16)]| of_keys(&directory(list));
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

    /// LAS 1.4 files can hold both records, and converters leave an old one behind.
    #[test]
    fn two_records_that_do_not_agree() {
        let two = |wkt: &str, list: &[(u16, u16)]| both(super::wkt(wkt), super::keys(&directory(list)));
        let metre = r#"PROJCS["a",GEOGCS["g",UNIT["degree",0.0174532925199433]],UNIT["metre",1]]"#;
        let own = metre.replace("metre\",1", "cubit\",0.5");
        let named = |d: Declared| match d {
            Declared::Contradictory(text, units) => (text, units),
            other => panic!("{other:?}"),
        };
        let m = Some(FileUnit::Known(LengthUnit::M));
        let ft = Some(FileUnit::Known(LengthUnit::Ft));
        // Heights in feet, said with and without the other directions.
        let (text, units) = named(two(metre, &[(LINEAR_UNITS, METRE), (VERTICAL_UNITS, FOOT)]));
        assert_eq!((text.as_str(), units), ("m in the WKT record, but m across and ft up in the GeoKeys", vec![m, ft]));
        assert_eq!(named(two(metre, &[(VERTICAL_UNITS, FOOT)])).1, [m, ft]);
        assert_eq!(named(two(metre, &[(LINEAR_UNITS, FOOT)])).1, [m, ft]);
        assert_eq!(named(two(metre, &[(LINEAR_UNITS, 9005)])).1, [m, None]);
        assert_eq!(named(two(&own, &[(LINEAR_UNITS, METRE)])).1, [None, m]);
        assert_eq!(named(two(metre, &[(MODEL_TYPE, 2)])).1, [m]);
        // No contradiction: the same unit, or none.
        assert_eq!(two(metre, &[(LINEAR_UNITS, METRE), (VERTICAL_UNITS, METRE)]), M);
        assert_eq!(two(metre, &[(VERTICAL_UNITS, METRE)]), M);
        assert_eq!(two(metre, &[(PROJECTED_SYSTEM, 2225)]), M);
        assert_eq!(two("no brackets", &[(LINEAR_UNITS, METRE)]), M);
        assert!(matches!(two("no brackets", &[(LINEAR_UNITS, METRE), (VERTICAL_UNITS, FOOT)]), Declared::Mixed(_)));
    }

    #[test]
    fn heights_in_a_system_without_a_unit() {
        let metre = r#"PROJCS["a",GEOGCS["g",UNIT["degree",0.0174532925199433]],UNIT["metre",1]]"#;
        let with = |vertical: &str| format!(r#"COMPD_CS["c",{metre},{vertical}]"#);
        let bare = with(r#"VERT_CS["NAVD88",VERT_DATUM["d",2005]]"#);
        let full = with(r#"VERT_CS["NAVD88",VERT_DATUM["d",2005],UNIT["metre",1]]"#);
        let doubt = |d: Declared| match d {
            Declared::Unit(FileUnit::Known(LengthUnit::M), doubt) => doubt,
            other => panic!("{other:?}"),
        };
        assert_eq!(doubt(of_wkt(&bare)).unwrap(), "heights are in \"NAVD88\" without a unit: read as m");
        assert_eq!(doubt(of_wkt(&full)), None);
        assert_eq!(doubt(of_wkt(metre)), None);
        // The other record may raise the doubt, or remove it.
        let two = |wkt: &str, list: &[(u16, u16)]| doubt(both(super::wkt(wkt), super::keys(&directory(list))));
        let system = [(LINEAR_UNITS, METRE), (VERTICAL_SYSTEM, 5703)];
        assert!(two(metre, &system).unwrap().contains("EPSG:5703"));
        assert!(two(&bare, &system).is_some());
        assert_eq!(two(&full, &system), None);
        assert_eq!(two(&bare, &[(LINEAR_UNITS, METRE), (VERTICAL_UNITS, METRE)]), None);
    }
}
