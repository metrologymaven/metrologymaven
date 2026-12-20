//! Bounded loader and taxonomy closure for MIG.PROJ.PROFILE.
//! A selector identifies one reader-provided value, never an executable expression.
use super::{object, text, Object};
use crate::{
    cover::taxo::{is_valid_construct_id, is_valid_format_id, SemVer, Taxonomy},
    src::{gate::source_gate, reg::SourceRegister},
};
use fid_canon::CValue;
use fid_gdt::chars::model::QifKind;
use fid_types::Digest;
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 256 * 1024;
pub const SCHEMA: &str = "mig-profile@1";
pub const INVALID: &str = "profile_schema";
pub const NOT_ADMITTED: &str = "profile_source_not_admitted";
pub const CONSTRUCT: &str = "PROFILE-CONSTRUCT";

/// These profiles still need an admitted register entry at load time.
pub const BUILTINS: [(&str, &[u8]); 3] = [
    ("qif-generic", include_bytes!("../../data/profiles/qif-generic.json")),
    ("dmis-output-generic", include_bytes!("../../data/profiles/dmis-output-generic.json")),
    ("csv-points-generic", include_bytes!("../../data/profiles/csv-points-generic.json")),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    FromFile,
    Fixed(String),
    Caller,
}

impl Rule {
    fn parse(v: &CValue) -> Option<Self> {
        match v {
            CValue::Str(s) if s == "from_file" => Some(Self::FromFile),
            CValue::Str(s) if s == "caller" => Some(Self::Caller),
            CValue::Obj(o) if o.len() == 1 => Some(Self::Fixed(token(o, "fixed")?)),
            _ => None,
        }
    }
    pub fn resolve<'a>(&'a self, file: Option<&'a str>, caller: Option<&'a str>) -> Option<&'a str> {
        match self {
            Self::FromFile => file,
            Self::Fixed(s) => Some(s),
            Self::Caller => caller,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    Name(String),
    Column(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordMapping {
    pub record_type: String,
    pub construct_id: String,
    pub fields: BTreeMap<String, Selector>,
    pub unit: Rule,
    pub frame: Rule,
    pub kind_table: BTreeMap<String, QifKind>,
}

/// Object keys are the column names, element paths or statement fields supplied
/// by the reader. A headerless CSV record is an array, indexed from zero.
impl RecordMapping {
    pub fn select<'a>(&self, record: &'a CValue, field: &str) -> Option<&'a CValue> {
        match (self.fields.get(field)?, record) {
            (Selector::Name(key), CValue::Obj(o)) => o.get(key),
            (Selector::Column(n), CValue::Arr(a)) => a.get(*n as usize),
            _ => None,
        }
    }
    pub fn string<'a>(&self, record: &'a CValue, field: &str) -> Option<&'a str> {
        if let Some(CValue::Str(s)) = self.select(record, field) {
            Some(s)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappingProfile {
    pub id: String,
    pub version: SemVer,
    pub source_entry: String,
    pub format_id: String,
    pub namespace: String,
    pub record_types: BTreeMap<String, RecordMapping>,
    pub digest: Digest,
}

fn token(o: &Object, key: &str) -> Option<String> {
    let s = text(o, key)?;
    (s.len() <= 256 && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

fn mapping(v: &CValue) -> Option<RecordMapping> {
    let o = object(v)?;
    if o.keys()
        .any(|k| !matches!(k.as_str(), "record_type" | "construct_id" | "unit" | "frame" | "fields" | "kind_table"))
    {
        return None;
    }
    let record_type = token(o, "record_type")?;
    let construct_id = token(o, "construct_id")?;
    let unit = Rule::parse(o.get("unit")?)?;
    if matches!(&unit, Rule::Fixed(symbol) if fid_geo_frame::Unit::from_symbol(symbol).is_none()) {
        return None;
    }
    let frame = Rule::parse(o.get("frame")?)?;
    let mut fields = BTreeMap::new();
    for (target, source) in object(o.get("fields")?)? {
        if target.is_empty() || target.len() > 128 {
            return None;
        }
        let selector = match source {
            CValue::Str(s) if !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control) => {
                Selector::Name(s.clone())
            }
            CValue::Num(n) if n.fract() == 0.0 && (0.0..=65535.0).contains(n) => Selector::Column(*n as u32),
            _ => return None,
        };
        fields.insert(target.clone(), selector);
    }
    if fields.is_empty() || !is_valid_construct_id(&construct_id) {
        return None;
    }
    let mut kind_table = BTreeMap::new();
    if let Some(table) = o.get("kind_table") {
        for (label, kind) in object(table)? {
            let CValue::Str(kind) = kind else {
                return None;
            };
            if label.is_empty() || label.len() > 256 {
                return None;
            }
            kind_table.insert(label.clone(), *QifKind::ALL.iter().find(|k| k.as_str() == kind)?);
        }
    }
    Some(RecordMapping { record_type, construct_id, fields, unit, frame, kind_table })
}

pub fn load(bytes: &[u8], register: &SourceRegister) -> Result<MappingProfile, &'static str> {
    let v = fid_canon::parse_with_limits(bytes, MAX_BYTES, 8).map_err(|_| INVALID)?;
    let o = object(&v).filter(|o| o.len() == 7 && text(o, "schema") == Some(SCHEMA)).ok_or(INVALID)?;
    let id = token(o, "id").filter(|s| is_valid_format_id(s)).ok_or(INVALID)?;
    let version = text(o, "version").and_then(SemVer::parse).ok_or(INVALID)?;
    let source_entry = token(o, "source_entry").ok_or(INVALID)?;
    let format_id = token(o, "format_id").ok_or(INVALID)?;
    let namespace = token(o, "namespace").ok_or(INVALID)?;
    let Some(CValue::Arr(records)) = o.get("record_types") else {
        return Err(INVALID);
    };
    if records.is_empty() {
        return Err(INVALID);
    }
    let mut record_types = BTreeMap::new();
    for v in records {
        let m = mapping(v).ok_or(INVALID)?;
        if record_types.insert(m.record_type.clone(), m).is_some() {
            return Err(INVALID);
        }
    }
    source_gate(register, &format_id, Some(&source_entry)).map_err(|_| NOT_ADMITTED)?;
    let digest = Digest::from_bytes(fid_canon::digest(&v).map_err(|_| INVALID)?.0);
    Ok(MappingProfile { id, version, source_entry, format_id, namespace, record_types, digest })
}

pub fn check(profile: &MappingProfile, taxonomy: &Taxonomy) -> Result<(), String> {
    let ids = taxonomy.construct_ids();
    for m in profile.record_types.values() {
        if taxonomy.format_id != profile.format_id || !ids.contains(&m.construct_id) {
            return Err(format!("{CONSTRUCT} {} {} {}", profile.id, profile.format_id, m.construct_id));
        }
    }
    Ok(())
}
