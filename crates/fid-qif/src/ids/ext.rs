//! Keep vendor data opaque. Only explicitly registered namespace, name and
//! version triples opt in to typed interpretation.
use super::{attr, uuid, Error};
use fid_project::Uuid;
use fid_xml::{EventKind, NsScope, XmlEvent};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

pub const MAX_BAG_BYTES: usize = 16 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Text,
    Identifier,
    Unsigned,
}
/// Supplied by the extension catalogue, not inferred from a prefix.
#[derive(Default)]
pub struct Schema(BTreeMap<(String, String), BTreeMap<u32, ValueKind>>);
impl Schema {
    pub fn register(&mut self, namespace: &str, name: &str, version: u32, kind: ValueKind) -> Result<(), Error> {
        let versions = self.0.entry((namespace.into(), name.into())).or_default();
        if versions.contains_key(&version) {
            return Err(Error::Invalid("duplicate extension schema"));
        }
        versions.insert(version, kind);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FxValue {
    Text(String),
    Identifier(Uuid),
    Unsigned(u64),
}
#[derive(Debug, Clone)]
pub struct Typed {
    pub version: u32,
    pub name: String,
    value: FxValue,
    // Original text is retained for lexically significant values and prefixes.
    range: Range<usize>,
}
impl Typed {
    pub fn value(&self) -> &FxValue {
        &self.value
    }
}
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Warning {
    FxVersionUnknown { host: Uuid, version: u32 },
    ExtensionDroppedWithHost { host: Uuid },
    DanglingExtensionRef { host: Uuid, qpid: Uuid },
}
impl Warning {
    pub fn code(&self) -> &'static str {
        match self {
            Self::FxVersionUnknown { .. } => "fx_version_unknown",
            Self::ExtensionDroppedWithHost { .. } => "extension_dropped_with_host",
            Self::DanglingExtensionRef { .. } => "dangling_extension_ref",
        }
    }
}
#[derive(Debug, Clone)]
pub struct ExtensionBag {
    pub host: Uuid,
    pub namespaces: NsScope,
    bytes: Vec<u8>,
    typed: Vec<Typed>,
    unknown: Vec<u32>,
    references: BTreeSet<Uuid>,
}
fn refs(text: &str, set: &mut BTreeSet<Uuid>) {
    for bytes in text.as_bytes().windows(36) {
        if bytes.get(8) != Some(&b'-') || bytes.get(13) != Some(&b'-') {
            continue;
        }
        if let Some(id) = std::str::from_utf8(bytes).ok().and_then(|s| Uuid::parse(s).ok()) {
            set.insert(id);
        }
    }
}
fn offset(n: u64) -> Result<usize, Error> {
    usize::try_from(n).map_err(|_| Error::Limit("extension bytes"))
}
impl ExtensionBag {
    pub fn typed(&self) -> &[Typed] {
        &self.typed
    }
    pub fn import_warnings(&self) -> Vec<Warning> {
        self.unknown.iter().map(|&version| Warning::FxVersionUnknown { host: self.host, version }).collect()
    }
    pub(super) fn capture(
        host: Uuid,
        xml: &[u8],
        events: &[XmlEvent],
        start: usize,
        schema: &Schema,
    ) -> Result<(Self, usize), Error> {
        let Some(XmlEvent { kind: EventKind::Start(hook), span, .. }) = events.get(start) else {
            return Err(Error::Invalid("extension hook"));
        };
        let base = offset(span.start)?;
        let mut typed = vec![];
        let mut unknown = vec![];
        let mut references = BTreeSet::new();
        let mut depth = 0usize;
        let mut active = None;
        for (i, event) in events.iter().enumerate().skip(start) {
            let end = offset(event.span.end)?;
            if end.saturating_sub(base) > MAX_BAG_BYTES {
                return Err(Error::Limit("extension bytes"));
            }
            match &event.kind {
                EventKind::Start(e) => {
                    if active.is_some() {
                        return Err(Error::Invalid("unexpected fx child"));
                    }
                    for a in &e.attrs {
                        refs(a.value.raw(), &mut references)
                    }
                    if depth == 1 {
                        let key = (e.name.ns.as_deref().unwrap_or("").to_string(), e.name.local.clone());
                        if let Some(table) = schema.0.get(&key) {
                            let version = attr(e, "version")
                                .unwrap_or("1")
                                .parse::<u32>()
                                .map_err(|_| Error::Invalid("fx version"))?;
                            if let Some(&kind) = table.get(&version) {
                                if e.empty {
                                    return Err(Error::Invalid("empty typed fx element"));
                                }
                                active = Some((key.1, version, kind, end - base, String::new()))
                            } else {
                                unknown.push(version)
                            }
                        }
                    }
                    depth += 1;
                }
                EventKind::Text(s) | EventKind::CData(s) => {
                    refs(s.raw(), &mut references);
                    if let Some((_, _, _, _, text)) = &mut active {
                        text.push_str(s.raw())
                    }
                }
                EventKind::End { .. } => {
                    depth = depth.checked_sub(1).ok_or(Error::Invalid("extension depth"))?;
                    if let Some((name, version, kind, from, text)) = active.take() {
                        let value = match kind {
                            ValueKind::Text => FxValue::Text(text),
                            ValueKind::Unsigned => {
                                FxValue::Unsigned(text.trim().parse().map_err(|_| Error::Invalid("fx unsigned"))?)
                            }
                            ValueKind::Identifier => FxValue::Identifier(uuid(&text)?),
                        };
                        typed.push(Typed { version, name, value, range: from..offset(event.span.start)? - base })
                    }
                    if depth == 0 {
                        let bytes = xml.get(base..end).ok_or(Error::Invalid("extension span"))?.to_vec();
                        return Ok((
                            Self { host, namespaces: hook.ns_scope.clone(), bytes, typed, unknown, references },
                            i,
                        ));
                    }
                }
                _ => {}
            }
        }
        Err(Error::Invalid("unterminated hook"))
    }
    /// Rebuild typed text leaving all XML markup, namespace context and
    /// unsupported content untouched. Unknown integer references are opaque.
    pub fn export(&self, deleted: &BTreeSet<Uuid>) -> Result<(Option<Vec<u8>>, Vec<Warning>), Error> {
        if deleted.contains(&self.host) {
            return Ok((None, vec![Warning::ExtensionDroppedWithHost { host: self.host }]));
        }
        let warnings = self
            .references
            .intersection(deleted)
            .map(|&qpid| Warning::DanglingExtensionRef { host: self.host, qpid })
            .collect();
        let mut result = vec![];
        let mut cursor = 0;
        for entry in &self.typed {
            result
                .extend_from_slice(self.bytes.get(cursor..entry.range.start).ok_or(Error::Invalid("extension range"))?);
            let value = match &entry.value {
                FxValue::Text(t) => {
                    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\r', "&#13;")
                }
                FxValue::Identifier(u) => u.to_string(),
                FxValue::Unsigned(n) => n.to_string(),
            };
            result.extend_from_slice(value.as_bytes());
            cursor = entry.range.end;
        }
        result.extend_from_slice(self.bytes.get(cursor..).ok_or(Error::Invalid("extension tail"))?);
        if result.len() > MAX_BAG_BYTES {
            return Err(Error::Limit("extension bytes"));
        }
        Ok((Some(result), warnings))
    }
}
