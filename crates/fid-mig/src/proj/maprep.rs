//! Canonical mapping reports (MIG.PROJ.MAPREP), also consumed by MIG.COVER.GEN.
use super::profile::MappingProfile;
use crate::{
    cover::{r#gen::MAPREPORT_SCHEMA, taxo::is_valid_construct_id},
    src::reg::{obj, s},
};
use fid_canon::CValue;
use fid_io_reg::UntrustedText;
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeMap;

pub const INVALID: &str = "maprep_invalid";
pub const MAX_ITEMS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Mapped,
    Partial,
    Unsupported,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mapped => "MAPPED",
            Self::Partial => "PARTIAL",
            Self::Unsupported => "UNSUPPORTED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    UnsupportedConstruct,
    MissingField,
    UnitUnknown,
    FrameUnknown,
    DialectUnset,
    DatumUnresolved,
    XidInvalid,
    ValueOutOfRange,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedConstruct => "unsupported_construct",
            Self::MissingField => "missing_field",
            Self::UnitUnknown => "unit_unknown",
            Self::FrameUnknown => "frame_unknown",
            Self::DialectUnset => "dialect_unset",
            Self::DatumUnresolved => "datum_unresolved",
            Self::XidInvalid => "xid_invalid",
            Self::ValueOutOfRange => "value_out_of_range",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Locator {
    Row(u32),
    Path(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapItem {
    pub locator: Locator,
    pub construct_id: String,
    pub status: Status,
    pub reason: Option<Reason>,
    pub entity: Option<Uuid>,
    pub detail: Option<UntrustedText>,
}

impl MapItem {
    pub fn unmapped(locator: Locator, construct_id: &str) -> Self {
        Self {
            locator,
            construct_id: construct_id.to_owned(),
            status: Status::Unsupported,
            reason: Some(Reason::UnsupportedConstruct),
            entity: None,
            detail: None,
        }
    }

    pub(crate) fn record(&mut self, id: Option<Uuid>, reason: Option<Reason>) {
        self.entity = id;
        self.reason = reason;
        self.status = match reason {
            None => Status::Mapped,
            Some(Reason::UnsupportedConstruct | Reason::XidInvalid | Reason::ValueOutOfRange) => Status::Unsupported,
            Some(_) => Status::Partial,
        };
    }

    fn value(&self) -> CValue {
        let locator = match &self.locator {
            Locator::Row(n) => CValue::Num(f64::from(*n)),
            Locator::Path(p) => s(p),
        };
        let mut o = BTreeMap::from([
            ("locator".to_owned(), locator),
            ("construct_id".to_owned(), s(&self.construct_id)),
            ("status".to_owned(), s(self.status.as_str())),
        ]);
        if let Some(r) = self.reason {
            o.insert("reason".into(), s(r.as_str()));
        }
        if let Some(id) = self.entity {
            o.insert("entity".into(), s(&id.to_string()));
        }
        if let Some(ref detail) = self.detail {
            o.insert("detail".into(), s(&detail.as_display().to_string()));
        }
        CValue::Obj(o)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub mapped: u32,
    pub partial: u32,
    pub unsupported: u32,
}
impl Counts {
    fn add(&mut self, status: Status) {
        match status {
            Status::Mapped => self.mapped += 1,
            Status::Partial => self.partial += 1,
            Status::Unsupported => self.unsupported += 1,
        }
    }
    fn value(&self) -> CValue {
        obj([
            ("MAPPED", CValue::Num(self.mapped.into())),
            ("PARTIAL", CValue::Num(self.partial.into())),
            ("UNSUPPORTED", CValue::Num(self.unsupported.into())),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub profile_id: String,
    pub profile_version: String,
    pub profile_digest: Digest,
    pub source_sha256: Digest,
    pub format_id: String,
    pub importer_version: String,
}

impl Header {
    pub fn new(profile: &MappingProfile, source_sha256: Digest, importer_version: &str) -> Self {
        Self {
            profile_id: profile.id.clone(),
            profile_version: profile.version.to_string(),
            profile_digest: profile.digest,
            source_sha256,
            format_id: profile.format_id.clone(),
            importer_version: importer_version.to_owned(),
        }
    }
    fn value(&self) -> CValue {
        obj([
            ("profile_id", s(&self.profile_id)),
            ("profile_version", s(&self.profile_version)),
            ("profile_digest", s(self.profile_digest.as_str())),
            ("source_sha256", s(self.source_sha256.as_str())),
            ("format_id", s(&self.format_id)),
            ("importer_version", s(&self.importer_version)),
        ])
    }
}

#[derive(Debug)]
pub struct MappingReport {
    pub header: Header,
    pub items: Vec<MapItem>,
    pub counts: Counts,
    pub by_construct: BTreeMap<String, Counts>,
    pub canonical: Vec<u8>,
    pub digest: Digest,
}

pub struct Builder {
    header: Header,
    items: Vec<MapItem>,
    bytes: usize,
    invalid: bool,
}

impl Builder {
    pub fn new(header: Header) -> Self {
        Self { header, items: Vec::new(), bytes: 0, invalid: false }
    }

    pub fn push(&mut self, item: MapItem) {
        let path_size = match &item.locator {
            Locator::Path(p) if p.is_empty() => usize::MAX,
            Locator::Path(p) => p.len(),
            _ => 0,
        };
        self.bytes =
            self.bytes.saturating_add(path_size).saturating_add(item.detail.as_ref().map_or(0, UntrustedText::len));
        if self.items.len() >= MAX_ITEMS
            || self.bytes > 16 * 1024 * 1024
            || path_size > 4096
            || !is_valid_construct_id(&item.construct_id)
            || (item.status == Status::Mapped) != item.reason.is_none()
        {
            self.invalid = true;
        } else {
            self.items.push(item);
        }
    }

    pub fn finish(mut self) -> Result<MappingReport, &'static str> {
        if self.invalid
            || [
                &self.header.profile_id,
                &self.header.profile_version,
                &self.header.format_id,
                &self.header.importer_version,
            ]
            .iter()
            .any(|s| s.is_empty() || s.len() > 256)
        {
            return Err(INVALID);
        }
        self.items.sort_by(|a, b| a.locator.cmp(&b.locator));
        if self.items.windows(2).any(|w| w[0].locator == w[1].locator) {
            return Err(INVALID);
        }
        let mut counts = Counts::default();
        let mut by_construct = BTreeMap::<String, Counts>::new();
        for item in &self.items {
            counts.add(item.status);
            by_construct.entry(item.construct_id.clone()).or_default().add(item.status);
        }
        let summary = obj([
            ("counts", counts.value()),
            ("by_construct", CValue::Obj(by_construct.iter().map(|(k, v)| (k.clone(), v.value())).collect())),
        ]);
        let value = obj([
            ("schema", s(MAPREPORT_SCHEMA)),
            ("header", self.header.value()),
            ("items", CValue::Arr(self.items.iter().map(MapItem::value).collect())),
            ("summary", summary),
        ]);
        let canonical = fid_canon::to_canonical_bytes(&value).map_err(|_| INVALID)?;
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&canonical).0);
        Ok(MappingReport { header: self.header, items: self.items, counts, by_construct, canonical, digest })
    }
}
