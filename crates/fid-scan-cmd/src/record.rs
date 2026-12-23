//! Small derived elements whose content is one canonical value: a slice fit, thickness statistics,
//! extremes, labels, comparison points and their results. The digest covers the kind, the source and
//! the value, so two records are the same exactly when their digests are.
use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// What it is, for example `slice_fit`.
    pub kind: &'static str,
    /// The element it was read from.
    pub source: Uuid,
    pub value: CValue,
    digest: Digest,
}

impl Record {
    pub(crate) fn element(kind: &'static str, source: Uuid, value: CValue) -> Result<Element> {
        let digest =
            hash(&obj([("kind", text(kind)), ("source", text(&source.to_string())), ("value", value.clone())]))?;
        Ok(Element::Record(Box::new(Record { kind, source, value, digest })))
    }
    pub fn digest(&self) -> Digest {
        self.digest
    }
    /// A member of the value.
    pub fn get(&self, key: &str) -> Option<&CValue> {
        if let CValue::Obj(o) = &self.value {
            o.get(key)
        } else {
            None
        }
    }
}

impl Project {
    pub fn record(&self, id: Uuid, kind: &str) -> Option<&Record> {
        match self.elements.get(&id) {
            Some(Element::Record(r)) if r.kind == kind => Some(r),
            _ => None,
        }
    }
}
