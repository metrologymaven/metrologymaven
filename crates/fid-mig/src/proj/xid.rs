//! Stable, source-scoped identities (MIG.PROJ.XID). Canonical bytes are independent
//! of how an untrusted identifier is escaped for display.

use super::{object, text};
use crate::src::reg::{obj, s};
use fid_gdt::chars::qpid::{QifIdentityView, QifStrAttribute};
use fid_io_reg::UntrustedText;
use fid_types::Digest;
use fid_uuid::{uuid_v5, Uuid};
use std::collections::BTreeMap;
use unicode_normalization::UnicodeNormalization;

pub const INVALID: &str = "xid_invalid";
pub const QIF_ATTRIBUTE: &str = "fx:mig-external-id";

/// UUIDv5 in the URL namespace, name "fid-mig-xid".
pub fn namespace() -> Uuid {
    uuid_v5(&Uuid::from_u128(0x6ba7b811_9dad_11d1_80b4_00c04fd430c8), b"fid-mig-xid")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Feature,
    PointSet,
    Alignment,
    Characteristic,
    Datum,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::PointSet => "point_set",
            Self::Alignment => "alignment",
            Self::Characteristic => "characteristic",
            Self::Datum => "datum",
        }
    }
}

pub(crate) fn normalize(raw: &str) -> Result<String, &'static str> {
    // Bound work before normalisation as well as bounding the resulting UTF-8 bytes.
    if raw.is_empty() || raw.len() > 4096 {
        return Err(INVALID);
    }
    let result: String = raw.nfc().collect();
    if result.len() > 256 {
        return Err(INVALID);
    }
    Ok(result)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalId {
    namespace: String,
    kind: Kind,
    incumbent_id: UntrustedText,
    source_sha256: Digest,
    wire: String,
    entity: Uuid,
}

impl ExternalId {
    pub fn new(ns: &str, kind: Kind, raw: &str, source_sha256: Digest) -> Result<Self, &'static str> {
        if ns.is_empty() || ns.len() > 256 || ns.chars().any(char::is_control) {
            return Err(INVALID);
        }
        let id = normalize(raw)?;
        let value = obj([
            ("namespace", s(ns)),
            ("kind", s(kind.as_str())),
            ("incumbent_id", s(&id)),
            ("source_sha256", s(source_sha256.as_str())),
        ]);
        let bytes = fid_canon::to_canonical_bytes(&value).map_err(|_| INVALID)?;
        let entity = uuid_v5(&namespace(), &bytes);
        Ok(Self {
            namespace: ns.to_owned(),
            kind,
            incumbent_id: UntrustedText::from_string(id),
            source_sha256,
            wire: String::from_utf8(bytes).map_err(|_| INVALID)?,
            entity,
        })
    }

    pub fn entity_id(&self) -> Uuid {
        self.entity
    }
    pub fn namespace(&self) -> &str {
        &self.namespace
    }
    pub fn incumbent_id(&self) -> &UntrustedText {
        &self.incumbent_id
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn source_sha256(&self) -> Digest {
        self.source_sha256
    }

    /// Preserve other attributes and refuse to overwrite an unrelated identity.
    pub fn attach(&self, view: &mut QifIdentityView) -> Result<(), &'static str> {
        if let Some(existing) = Self::from_qif(view)? {
            if existing != *self {
                return Err(INVALID);
            }
        } else {
            view.attributes.push(QifStrAttribute { name: QIF_ATTRIBUTE.to_owned(), value: self.wire.clone() });
        }
        Ok(())
    }

    pub fn from_qif(view: &QifIdentityView) -> Result<Option<Self>, &'static str> {
        let mut ids = view.attributes.iter().filter(|a| a.name == QIF_ATTRIBUTE);
        let Some(attr) = ids.next() else {
            return Ok(None);
        };
        if ids.next().is_some() {
            return Err(INVALID);
        }
        let v = fid_canon::parse_with_limits(attr.value.as_bytes(), 4096, 2).map_err(|_| INVALID)?;
        let o = object(&v).filter(|o| o.len() == 4).ok_or(INVALID)?;
        let kind = [Kind::Feature, Kind::PointSet, Kind::Alignment, Kind::Characteristic, Kind::Datum]
            .into_iter()
            .find(|k| Some(k.as_str()) == text(o, "kind"))
            .ok_or(INVALID)?;
        let digest = Digest::parse(text(o, "source_sha256").ok_or(INVALID)?).map_err(|_| INVALID)?;
        Self::new(text(o, "namespace").ok_or(INVALID)?, kind, text(o, "incumbent_id").ok_or(INVALID)?, digest).map(Some)
    }
}

type Key = (String, Kind, UntrustedText);

#[derive(Debug, Default)]
pub struct XidIndex {
    by_source: BTreeMap<Key, BTreeMap<Digest, Uuid>>,
    reverse: BTreeMap<Uuid, ExternalId>,
}

impl XidIndex {
    pub fn insert(&mut self, xid: ExternalId) -> Uuid {
        let id = xid.entity;
        let key = (xid.namespace.clone(), xid.kind, xid.incumbent_id.clone());
        self.by_source.entry(key).or_default().insert(xid.source_sha256, id);
        self.reverse.insert(id, xid);
        id
    }

    pub fn lookup(&self, ns: &str, kind: Kind, id: &str) -> Vec<Uuid> {
        let Ok(id) = normalize(id) else {
            return Vec::new();
        };
        self.by_source
            .get(&(ns.to_owned(), kind, UntrustedText::from_string(id)))
            .into_iter()
            .flat_map(|by_digest| by_digest.values().copied())
            .collect()
    }

    /// Feature and datum resolution must stay within the current import.
    pub fn resolve(&self, ns: &str, kind: Kind, id: &str, source: Digest) -> Option<Uuid> {
        self.by_source
            .get(&(ns.to_owned(), kind, UntrustedText::from_string(normalize(id).ok()?)))?
            .get(&source)
            .copied()
    }

    pub fn reverse(&self, id: Uuid) -> Option<&ExternalId> {
        self.reverse.get(&id)
    }
}
