//! Predeclared comparison studies. Stored by ID, with no in-place edit path.
use fid_bus::{
    policy::fs::{self, FileHandle, Roots},
    principal::Principal,
};
use fid_canon::CValue as V;
use fid_geo_frame::{AuthoredQuantity, Unit};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

pub const COMMAND: &str = "correlate.declare_study@1";
pub const VERSION: &str = "1.0.0";
pub const PROTOCOL: &str = include_str!("../../../../docs/study/correlation-protocol.md");
const LIMIT: usize = 1024 * 1024;
const REQUIRED: [&str; 11] = [
    "schema",
    "study_id",
    "protocol_version",
    "comparator",
    "parts",
    "datasets",
    "char_types",
    "flag_threshold",
    "statistics",
    "thresholds",
    "publication_intent",
];
type Fields = BTreeMap<String, V>;
type R<T> = Result<T, DeclarationError>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclarationError {
    Incomplete(Vec<String>),
    DatasetMismatch(String),
    ThresholdInvalid(String),
    AlreadyDeclared,
    Import,
    Replay,
}
impl DeclarationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Incomplete(_) => "declaration_incomplete",
            Self::DatasetMismatch(_) => "declaration_dataset_mismatch",
            Self::ThresholdInvalid(_) => "declaration_threshold_invalid",
            Self::AlreadyDeclared => "study_already_declared",
            Self::Import => "import_handle_required",
            Self::Replay => "replay_mismatch",
        }
    }
}
use DeclarationError as Error;
fn missing(key: &str) -> Error {
    Error::Incomplete(vec![key.into()])
}
pub fn command_def() -> Result<CommandDef, DefError> {
    CommandDef::from_json(include_bytes!("proto.json"))
}
#[derive(Debug, Clone, PartialEq)]
pub enum Comparator {
    Incumbent { product: String, version: String, settings: Fields },
    ReferenceData { provenance: String },
}
#[derive(Debug, Clone, PartialEq)]
pub enum Threshold {
    Quantity(AuthoredQuantity),
    Fraction(f64),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StatisticId {
    Mean,
    Sd,
    Lower,
    Upper,
    Agreement,
}
#[derive(Debug, Clone, PartialEq)]
pub struct StudyDeclaration {
    pub study_id: String,
    pub protocol_version: String,
    pub comparator: Comparator,
    pub parts: Vec<String>,
    pub datasets: BTreeMap<String, Digest>,
    pub char_types: Vec<String>,
    pub flag_threshold: f64,
    pub statistics: Vec<StatisticId>,
    pub thresholds: BTreeMap<String, Threshold>,
    pub publication_intent: String,
    pub amends: Option<String>,
    pub digest: Digest,
    canonical: Vec<u8>,
}
impl StudyDeclaration {
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical
    }
}
fn string(v: Option<&V>) -> Option<&str> {
    if let Some(V::Str(s)) = v {
        if !s.trim().is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control) {
            return Some(s);
        }
    }
    None
}
fn get(o: &Fields, k: &str) -> R<String> {
    string(o.get(k)).map(str::to_owned).ok_or_else(|| missing(k))
}
fn numeric(v: Option<&V>) -> Option<f64> {
    if let Some(V::Num(x)) = v {
        x.is_finite().then_some(*x)
    } else {
        None
    }
}
fn array<'a>(o: &'a Fields, k: &str) -> R<&'a [V]> {
    if let Some(V::Arr(a)) = o.get(k) {
        if !a.is_empty() {
            return Ok(a);
        }
    }
    Err(missing(k))
}
fn list(o: &Fields, k: &str) -> R<Vec<String>> {
    let mut seen = BTreeSet::new();
    array(o, k)?
        .iter()
        .map(|v| string(Some(v)).filter(|s| seen.insert(*s)).map(str::to_owned).ok_or_else(|| missing(k)))
        .collect()
}
fn catalogue() -> R<BTreeMap<String, Digest>> {
    let bad = || Error::DatasetMismatch("catalogue".into());
    let doc = include_str!("../../../../datasets.toml").parse::<toml::Value>().map_err(|_| bad())?;
    let mut map = BTreeMap::new();
    for row in doc.get("dataset").and_then(toml::Value::as_array).ok_or_else(bad)? {
        let id = row.get("id").and_then(toml::Value::as_str).ok_or_else(bad)?;
        let hash = row.get("sha256").and_then(toml::Value::as_str).ok_or_else(bad)?;
        let d = Digest::parse(&format!("sha256:{hash}")).map_err(|_| bad())?;
        if map.insert(id.to_owned(), d).is_some() {
            return Err(bad());
        }
    }
    Ok(map)
}
fn threshold(v: Option<&V>) -> Option<Threshold> {
    let V::Obj(o) = v? else { return None };
    if o.len() == 1 {
        return numeric(o.get("fraction_of_tolerance")).filter(|x| *x > 0. && *x <= 1.).map(Threshold::Fraction);
    }
    if o.len() != 2 {
        return None;
    }
    let unit = Unit::from_symbol(string(o.get("unit"))?)?;
    let amount = match o.get("value")? {
        V::Num(x) => x.to_string(),
        V::Str(x) => x.clone(),
        _ => return None,
    };
    let q = AuthoredQuantity::parse(&amount, unit).ok()?;
    (q.si() > 0.).then_some(Threshold::Quantity(q))
}
fn parse(bytes: &[u8]) -> R<StudyDeclaration> {
    let v = fid_canon::parse_with_limits(bytes, LIMIT, 32).map_err(|_| missing("declaration"))?;
    let V::Obj(o) = &v else { return Err(missing("declaration")) };
    let mut absent = Vec::new();
    for k in REQUIRED {
        if k == "thresholds" {
            continue;
        }
        if match o.get(k) {
            None | Some(V::Null) => true,
            Some(V::Arr(a)) => a.is_empty(),
            Some(V::Str(s)) => s.trim().is_empty(),
            _ => false,
        } {
            absent.push(k.into());
        }
    }
    for k in o.keys() {
        if !REQUIRED.contains(&k.as_str()) && k != "amends" {
            absent.push(k.clone());
        }
    }
    let mut kind = None;
    if let Some(V::Obj(c)) = o.get("comparator") {
        kind = string(c.get("kind"));
        let keys: &[&str] = match kind {
            Some("INCUMBENT") => &["product", "version", "settings"],
            Some("REFERENCE_DATA") => &["provenance"],
            _ => &["kind"],
        };
        for &key in keys {
            let ok = if key == "settings" {
                matches!(c.get(key),Some(V::Obj(x)) if !x.is_empty())
            } else {
                string(c.get(key)).is_some()
            };
            if !ok {
                absent.push(format!("comparator.{key}"));
            }
        }
        for k in c.keys() {
            if k != "kind" && !keys.contains(&k.as_str()) {
                absent.push(format!("comparator.{k}"));
            }
        }
    }
    if !absent.is_empty() {
        return Err(Error::Incomplete(absent));
    }
    if string(o.get("schema")) != Some("mig-study-decl@1") {
        return Err(missing("schema"));
    }
    if string(o.get("protocol_version")) != Some(VERSION) {
        return Err(missing("protocol_version"));
    }
    let Some(V::Obj(c)) = o.get("comparator") else { return Err(missing("comparator")) };
    let comparator = match kind {
        Some("INCUMBENT") => {
            let Some(V::Obj(settings)) = c.get("settings") else { return Err(missing("comparator.settings")) };
            Comparator::Incumbent {
                product: get(c, "product")?,
                version: get(c, "version")?,
                settings: settings.clone(),
            }
        }
        Some("REFERENCE_DATA") => Comparator::ReferenceData { provenance: get(c, "provenance")? },
        _ => return Err(missing("comparator.kind")),
    };
    let catalogue = catalogue()?;
    let mut datasets = BTreeMap::new();
    for dataset in array(o, "datasets")? {
        let V::Obj(row) = dataset else { return Err(missing("datasets")) };
        let id = get(row, "catalogue_id")?;
        let mismatch = || Error::DatasetMismatch(id.clone());
        let d = Digest::parse(&get(row, "sha256")?).map_err(|_| mismatch())?;
        if row.len() != 2 || catalogue.get(&id) != Some(&d) || datasets.insert(id.clone(), d).is_some() {
            return Err(mismatch());
        }
    }
    let char_types = list(o, "char_types")?;
    let mut thresholds = BTreeMap::new();
    let Some(V::Obj(limits)) = o.get("thresholds") else { return Err(Error::ThresholdInvalid("thresholds".into())) };
    for ty in &char_types {
        let t = threshold(limits.get(ty)).ok_or_else(|| Error::ThresholdInvalid(ty.clone()))?;
        thresholds.insert(ty.clone(), t);
    }
    if thresholds.len() != limits.len() {
        return Err(Error::ThresholdInvalid("thresholds".into()));
    }
    let flag_threshold = numeric(o.get("flag_threshold"))
        .filter(|x| *x >= 0.)
        .ok_or_else(|| Error::ThresholdInvalid("flag_threshold".into()))?;
    let statistics = list(o, "statistics")?
        .iter()
        .map(|s| match s.as_str() {
            "mean" => Ok(StatisticId::Mean),
            "sd" => Ok(StatisticId::Sd),
            "lower" => Ok(StatisticId::Lower),
            "upper" => Ok(StatisticId::Upper),
            "agreement" => Ok(StatisticId::Agreement),
            _ => Err(missing("statistics")),
        })
        .collect::<R<Vec<_>>>()?;
    let canonical = fid_canon::to_canonical_bytes(&v).map_err(|_| missing("declaration"))?;
    let digest = Digest::from_bytes(fid_canon::digest_bytes(&canonical).0);
    Ok(StudyDeclaration {
        study_id: get(o, "study_id")?,
        protocol_version: VERSION.into(),
        comparator,
        parts: list(o, "parts")?,
        datasets,
        char_types,
        flag_threshold,
        statistics,
        thresholds,
        publication_intent: get(o, "publication_intent")?,
        amends: o.get("amends").map(|_| get(o, "amends")).transpose()?,
        digest,
        canonical,
    })
}
#[derive(Default)]
pub struct StudyStore {
    declarations: BTreeMap<String, StudyDeclaration>,
    journal: Vec<Vec<u8>>,
}
impl StudyStore {
    pub fn get(&self, id: &str) -> Option<&StudyDeclaration> {
        self.declarations.get(id)
    }
    pub fn journal(&self) -> &[Vec<u8>] {
        &self.journal
    }
    /// The host has already authenticated the principal. Refuse raw paths
    /// even for humans before applying the bus's approved-root policy.
    pub fn declare(&mut self, principal: &Principal, roots: &Roots, params: &V) -> R<V> {
        let bytes = Self::read(principal, roots, params)?;
        self.accept(&bytes, None)
    }

    /// The bytes of the declaration that `params` names, for a caller that records what it reads and
    /// then [declares](StudyStore::declare_bytes) the same bytes.
    pub fn read(principal: &Principal, roots: &Roots, params: &V) -> R<Vec<u8>> {
        let V::Obj(p) = params else { return Err(Error::Import) };
        if p.len() != 1 {
            return Err(Error::Import);
        }
        let h = string(p.get("declaration")).ok_or(Error::Import)?;
        FileHandle::parse(h).map_err(|_| Error::Import)?;
        let def = command_def().map_err(|_| Error::Import)?;
        let path = fs::resolve(principal, &def, "declaration", h, roots).map_err(|_| Error::Import)?;
        let file = path.open_read().map_err(|_| Error::Import)?;
        let mut bytes = Vec::new();
        file.take((LIMIT + 1) as u64).read_to_end(&mut bytes).map_err(|_| Error::Import)?;
        Ok(bytes)
    }

    /// Declares the study in `bytes`, which are those of [`StudyStore::read`].
    pub fn declare_bytes(&mut self, bytes: &[u8]) -> R<V> {
        self.accept(bytes, None)
    }
    pub fn replay(&mut self, canonical: &[u8], event: &[u8]) -> R<V> {
        self.accept(canonical, Some(event))
    }
    fn accept(&mut self, bytes: &[u8], expected: Option<&[u8]>) -> R<V> {
        let item = parse(bytes)?;
        if self.get(&item.study_id).is_some() {
            return Err(Error::AlreadyDeclared);
        }
        if item.amends.as_deref().is_some_and(|a| self.get(a).is_none()) {
            return Err(missing("amends"));
        }
        let result = V::Obj(BTreeMap::from([
            ("study_id".into(), V::Str(item.study_id.clone())),
            ("declaration_digest".into(), V::Str(item.digest.as_str().into())),
        ]));
        let event =
            V::Obj(BTreeMap::from([("command".into(), V::Str(COMMAND.into())), ("result".into(), result.clone())]));
        let encoded = fid_canon::to_canonical_bytes(&event).map_err(|_| Error::Replay)?;
        if expected.is_some_and(|v| v != encoded) {
            return Err(Error::Replay);
        }
        self.declarations.insert(item.study_id.clone(), item);
        self.journal.push(encoded);
        Ok(result)
    }
}
