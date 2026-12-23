//! One argument description for CLI flags, MCP, and registry schemas.
use super::*;
use fid_geo_cmd::{
    scan_def::{definition, schema},
    AuthoredLength,
};
use fid_geo_frame::{AngleUnit, AuthoredQuantity, Unit};
use fid_num::kdec::Decimal;
pub struct Spec {
    pub id: &'static str,
    pub title: &'static str,
    pub fields: &'static [(&'static str, &'static str)],
}
impl Spec {
    /// Whether the command only reads (side-effect class R1).
    pub fn reads(&self) -> bool {
        matches!(self.id, "compare.surface_bin" | "compare.show_limits" | "mesh.check_defects")
    }
    pub fn definition(&self) -> std::result::Result<CommandDef, DefError> {
        let read = self.reads();
        let mut params = schema(self.fields);
        params::describe(self.id, &mut params);
        if let (CValue::Obj(schema), Some(example)) = (&mut params, help::example(self)) {
            schema.insert("examples".to_owned(), CValue::Arr(vec![example]));
        }
        let mut def = definition(
            self.id,
            self.title,
            if read { "R1" } else { "W2" },
            if self.id == "cloud.subsample_random" { "D2" } else { "D0" },
            params,
            quantities::result_schema(self.id, read),
        )?;
        def.description = help::help(self).to_owned();
        if limits::SPECS.iter().any(|s| s.id == self.id) {
            let id = limits::ALGORITHM;
            def.algorithms = vec![fid_kci::AlgorithmId::parse(id).map_err(|_| DefError::BadAlgorithm(id.into()))?];
        }
        Ok(def)
    }
    fn kind(&self, key: &str) -> Result<&str> {
        self.fields.iter().find(|(k, _)| k.trim_end_matches('?') == key).map(|(_, kind)| *kind).ok_or_else(bad)
    }
}
/// The name of a parameter as people type it.
fn flag(key: &str) -> String {
    format!("--{}", key.replace('_', "-"))
}
/// What a parameter of this kind takes.
fn expected(kind: &str) -> String {
    match kind {
        "id" => "the ID of an element".into(),
        "ids" => "a list of IDs".into(),
        "integer" => "a whole number of at least 0".into(),
        "number" => "a finite number".into(),
        "numbers" => "a list of numbers".into(),
        "boolean" => "true or false".into(),
        "string" => "a text".into(),
        "alignment|active" | "alignment|none" => "the ID of an alignment or none".into(),
        choice => format!("one of {}", choice.replace('|', ", ")),
    }
}
pub struct Args<'a>(&'a BTreeMap<String, CValue>);
impl<'a> Args<'a> {
    pub fn new(spec: &Spec, v: &'a CValue) -> Result<Self> {
        let CValue::Obj(map) = v else { return Err(wrong("the parameters have to be an object")) };
        for (k, x) in map {
            let kind = spec.kind(k).map_err(|_| wrong(format!("{} has no parameter {k}", spec.id)))?;
            let refused = || wrong(format!("{} is not {}", flag(k), expected(kind)));
            match (kind, x) {
                ("alignment|active" | "alignment|none", CValue::Str(s)) if s == "none" => {}
                ("id" | "alignment|active" | "alignment|none", CValue::Str(s)) => {
                    Uuid::parse(s).map_err(|_| refused())?;
                }
                ("integer", CValue::Num(n)) if (0.0..=9007199254740991.).contains(n) && n.fract() == 0. => {}
                ("number", CValue::Num(n)) if n.is_finite() => {}
                ("boolean", CValue::Bool(_)) | ("numbers" | "ids", CValue::Arr(_)) | ("string", CValue::Str(_)) => {}
                (s, CValue::Str(v)) if s.contains('|') && s.split('|').any(|x| x == v) => {}
                _ => return Err(refused()),
            }
        }
        if let Some((k, _)) = spec.fields.iter().find(|(k, _)| !k.ends_with('?') && !map.contains_key(*k)) {
            return Err(wrong(format!("{} is missing", flag(k))));
        }
        Ok(Self(map))
    }
    pub fn has(&self, k: &str) -> bool {
        self.0.contains_key(k)
    }
    pub fn get(&self, k: &str) -> Result<&CValue> {
        self.0.get(k).ok_or_else(|| wrong(format!("{} is missing", flag(k))))
    }
    pub fn string(&self, k: &str) -> Result<&str> {
        match self.get(k)? {
            CValue::Str(s) => Ok(s),
            _ => Err(bad()),
        }
    }
    pub fn id(&self, k: &str) -> Result<Uuid> {
        Uuid::parse(self.string(k)?).map_err(|_| bad())
    }
    /// The alignment, unless there is none or `none` is given.
    pub fn alignment(&self) -> Result<Option<Uuid>> {
        match self.0.get("alignment") {
            None => Ok(None),
            Some(v) if *v == text("none") => Ok(None),
            Some(_) => self.id("alignment").map(Some),
        }
    }
    pub fn ids(&self, k: &str) -> Result<Vec<Uuid>> {
        let CValue::Arr(arr) = self.get(k)? else { return Err(bad()) };
        arr.iter()
            .map(|v| match v {
                CValue::Str(s) => Uuid::parse(s).map_err(|_| bad()),
                _ => Err(bad()),
            })
            .collect()
    }
    pub fn numbers(&self, k: &str) -> Result<Vec<f64>> {
        let CValue::Arr(arr) = self.get(k)? else { return Err(bad()) };
        arr.iter()
            .map(|v| match v {
                CValue::Num(x) if x.is_finite() => Ok(*x),
                _ => Err(bad()),
            })
            .collect()
    }
    pub fn num(&self, k: &str) -> Result<f64> {
        match self.get(k)? {
            CValue::Num(n) => Ok(*n),
            _ => Err(bad()),
        }
    }
    pub fn int(&self, k: &str) -> Result<u64> {
        Ok(self.num(k)? as u64)
    }
    pub fn size(&self, k: &str) -> Result<usize> {
        usize::try_from(self.int(k)?).map_err(|_| bad())
    }
    pub fn flag(&self, k: &str) -> bool {
        self.0.get(k) == Some(&CValue::Bool(true))
    }
    pub fn inputs(&self, primary: Uuid) -> Result<Vec<Uuid>> {
        let mut ids = vec![primary];
        for k in ["selection", "boundary_edge", "actual_selection", "nominal_selection"] {
            if self.has(k) {
                ids.push(self.id(k)?);
            }
        }
        Ok(ids)
    }
}
/// An area as it is written, `2mm2` or `0.1 in2`, in square metres. A number alone is in square metres already.
pub fn area(s: &str) -> Result<f64> {
    const SQUARE_METRES: [(&str, &str); 6] = [
        ("cm2", "0.0001"),
        ("mm2", "0.000001"),
        ("um2", "0.000000000001"),
        ("in2", "0.00064516"),
        ("ft2", "0.09290304"),
        ("m2", "1"),
    ];
    let s = &s.trim().replace(['\u{b5}', '\u{3bc}'], "u").replace('\u{b2}', "2");
    if let Ok(x) = s.parse::<f64>() {
        return Ok(x);
    }
    let split = SQUARE_METRES.iter().find_map(|(unit, factor)| Some((s.strip_suffix(unit)?.trim_end(), factor)));
    let (value, factor) = split.ok_or_else(bad)?;
    let exact = |x: &str| Decimal::parse(x).map_err(|_| bad());
    exact(value)?.mul(&exact(factor)?).and_then(|x| x.to_f64()).map_err(|_| bad())
}
pub fn quantity(key: &str, s: &str) -> Result<f64> {
    if let Ok(x) = s.parse::<f64>() {
        return Ok(x);
    }
    if matches!(key, "max_angle" | "max_dihedral" | "rotation_tol" | "theta") {
        for u in AngleUnit::ALL {
            if let Some(n) = s.strip_suffix(u.symbol()) {
                return Ok(AuthoredQuantity::parse(n.trim(), Unit::Angle(u)).map_err(|_| bad())?.si());
            }
        }
    }
    if matches!(key, "upper" | "lower") {
        // Tolerances can be zero or below.
        let digits = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let Some(unit @ Unit::Length(_)) = Unit::from_symbol(s.get(digits.len()..).unwrap_or("")) else {
            return Err(bad());
        };
        return Ok(AuthoredQuantity::parse(digits.trim(), unit).map_err(|_| bad())?.si());
    }
    if matches!(
        key,
        "resolution"
            | "cell"
            | "max_offset"
            | "translation"
            | "polyline"
            | "search"
            | "slab_half_width"
            | "translation_tol"
            | "max_gap"
            | "max_deviation"
            | "max_distance"
            | "spacing"
            | "min_spacing"
            | "max_spacing"
            | "radius"
            | "threshold"
            | "max_displacement"
            | "max_perimeter"
            | "max_edge_length"
            | "overlap_distance"
            | "max_corr_distance"
            | "thickness"
            | "slab_thickness"
            | "chordal_tolerance"
            | "max_thickness"
            | "epsilon"
            | "separation"
            | "point"
            | "half_extents"
            | "distance"
            | "eye"
            | "max_edge"
            | "direction"
            | "weld_tolerance"
            | "at"
            | "snap"
            | "corridor"
            | "min"
            | "max"
            | "search_radius"
    ) {
        return Ok(AuthoredLength::parse_str(s).map_err(|_| bad())?.metres);
    }
    Err(bad())
}

pub fn cli(spec: &Spec, flags: &[&str]) -> Result<CValue> {
    if flags.len() > 2048 || flags.iter().any(|s| s.len() > 65536) {
        return Err(bad());
    }
    let mut map = BTreeMap::new();
    let mut iter = flags.iter().copied().filter(|f| *f != "--json").peekable();
    while let Some(flag) = iter.next() {
        let mut key = flag.strip_prefix("--").ok_or_else(bad)?.replace('-', "_");
        let alias = match key.as_str() {
            "loop" => Some("loop_id"),
            "edge" => Some("boundary_edge"),
            "sensor_origin" => Some("origin"),
            "no_sharp_edges" => Some("sharp_edges"),
            "propagate" | "keep" | "remove" => Some("mode"),
            "def" => Some("definition"),
            "weld" => Some("weld_tolerance"),
            // Only where the command has no parameter of the short name itself.
            "seed" if spec.kind("seed").is_err() => Some("seed_triangle"),
            "angle" => Some("max_dihedral"),
            "target" if spec.kind("target").is_err() => Some("target_triangles"),
            _ => None,
        };
        if let Some(k) = alias {
            key = k.into();
        }
        // `--no-<flag>` turns a flag off.
        let mut on = flag != "--no-sharp-edges";
        if let Some(name) = key.strip_prefix("no_").filter(|k| spec.kind(k) == Ok("boolean")) {
            on = false;
            key = name.into();
        }
        let kind = spec.kind(&key)?;
        let value = match kind {
            "boolean" => CValue::Bool(on),
            "ids" => {
                let mut ids = vec![];
                while iter.peek().is_some_and(|s| !s.starts_with("--")) {
                    ids.push(text(iter.next().ok_or_else(bad)?));
                }
                CValue::Arr(ids)
            }
            _ if matches!(flag, "--propagate" | "--keep" | "--remove") => text(&flag[2..]),
            _ => {
                let s = iter.next().ok_or_else(bad)?;
                match kind {
                    "number" | "integer" => CValue::Num(quantity(&key, s)?),
                    "numbers" => {
                        CValue::Arr(s.split(',').map(|x| quantity(&key, x).map(CValue::Num)).collect::<Result<_>>()?)
                    }
                    _ => text(s),
                }
            }
        };
        if map.insert(key, value).is_some() {
            return Err(bad());
        }
    }
    Ok(CValue::Obj(map))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::area;

    #[test]
    fn an_area_has_its_unit_or_is_in_square_metres() {
        for (text, metres) in [
            ("2mm2", 2e-6),
            ("2", 2.0),
            ("1e-6", 1e-6),
            (" 1 cm2 ", 1e-4),
            ("1in2", 0.00064516),
            ("3m2", 3.0),
            ("2mm\u{b2}", 2e-6),
        ] {
            assert_eq!(area(text).unwrap(), metres, "{text}");
        }
        for bad in ["", "mm2", "2mm", "2 mm 2", "2deg", "2,5mm2", "x"] {
            assert!(area(bad).is_err(), "{bad}");
        }
    }
}
