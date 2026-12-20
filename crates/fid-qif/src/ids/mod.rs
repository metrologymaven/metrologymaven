//! Identity binding for QIF readers. The XML adapter operates only on events
//! from fid-xml, so extension text never becomes a second parser or resolver.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::unreachable
)]
pub mod ext;
pub mod map;
pub mod xref;

use ext::{ExtensionBag, Schema};
use fid_io_reg::Position;
use fid_project::Uuid;
use fid_types::Digest;
use fid_xml::{Element, EventKind, XmlEvent};
use map::IdMap;
use sha2::{Digest as _, Sha256};
use xref::XRef;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Duplicate { value: String, first: Position, second: Position },
    Exhausted,
    Invalid(&'static str),
    Limit(&'static str),
    Xml(&'static str),
}
impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Duplicate { .. } => "qif_duplicate_id",
            Self::Exhausted => "qif_id_exhausted",
            Self::Invalid(_) => "qif_identity_invalid",
            Self::Limit(_) => "limit_exceeded",
            Self::Xml(code) => code,
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {self:?}", self.code())
    }
}
impl std::error::Error for Error {}

fn attr<'a>(e: &'a Element, name: &str) -> Option<&'a str> {
    e.attrs.iter().find(|a| a.name.ns.is_none() && a.name.local == name).map(|a| a.value.raw())
}
fn uuid(s: &str) -> Result<Uuid, Error> {
    let u = Uuid::parse(s.trim()).map_err(|_| Error::Invalid("QPId"))?;
    if u == Uuid::NIL || u == Uuid::MAX {
        Err(Error::Invalid("reserved QPId"))
    } else {
        Ok(u)
    }
}
fn integer(s: &str) -> Result<u32, Error> {
    s.trim().parse().map_err(|_| Error::Invalid("id"))
}
/// Bind only the element's own unqualified attribute or immediate schema child.
/// Never take an identity from a vendor namespace, even if its local name agrees.
fn qpid(parent: &Element, events: &[XmlEvent], base: usize) -> Result<Option<Uuid>, Error> {
    let mut depth = 0usize;
    let mut result = match (attr(parent, "QPId"), attr(parent, "qpid")) {
        (Some(_), Some(_)) => return Err(Error::Invalid("duplicate QPId field")),
        (Some(value), None) | (None, Some(value)) => Some(uuid(value)?),
        _ => None,
    };
    let mut text = None;
    for ev in events.iter().skip(base + 1) {
        match &ev.kind {
            EventKind::Start(e) => {
                if text.is_some() {
                    return Err(Error::Invalid("nested QPId field"));
                }
                if depth == 0 && e.name.ns == parent.name.ns && e.name.local == "QPId" {
                    text = Some(String::new())
                }
                depth += 1;
            }
            EventKind::Text(s) | EventKind::CData(s) if depth == 1 => {
                if let Some(t) = &mut text {
                    t.push_str(s.raw());
                    if t.len() > 128 {
                        return Err(Error::Invalid("QPId"));
                    }
                }
            }
            EventKind::End { .. } => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
                if depth == 0 {
                    if let Some(t) = text.take() {
                        if result.replace(uuid(&t)?).is_some() {
                            return Err(Error::Invalid("duplicate QPId field"));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(result)
}

pub struct Bindings {
    pub ids: IdMap,
    pub references: Vec<XRef>,
    pub bags: Vec<ExtensionBag>,
}
impl Bindings {
    /// Collect entity IDs, references and extension hooks without interpreting
    /// vendor elements as entities. A generated reader can also feed IdMap directly.
    pub fn read(xml: &[u8], schema: &Schema) -> Result<Self, Error> {
        let budget = crate::norm::default_budget().map_err(|_| Error::Limit("XML budget"))?;
        let events = fid_xml::read_slice(xml, budget).map_err(|e| Error::Xml(e.code()))?;
        let (root, root_element) = events
            .iter()
            .enumerate()
            .find_map(|(i, e)| if let EventKind::Start(el) = &e.kind { Some((i, el)) } else { None })
            .ok_or(Error::Invalid("missing document"))?;
        let doc = qpid(root_element, &events, root)?;
        let mut ids = IdMap::new(doc, &Digest::from_bytes(Sha256::digest(xml).into()))?;
        let mut hosts: Vec<Option<Uuid>> = Vec::new();
        let mut references = vec![];
        let mut bags = vec![];
        let mut i = root;
        while let Some(ev) = events.get(i) {
            match &ev.kind {
                EventKind::Start(e) => {
                    let mut host = hosts.last().copied().flatten();
                    if e.name.ns == root_element.name.ns
                        && matches!(e.name.local.as_str(), "UserDataXML" | "Attributes" | "AttributeUser")
                    {
                        let owner = host.or(doc).ok_or(Error::Invalid("extension host"))?;
                        let (bag, last) = ExtensionBag::capture(owner, xml, &events, i, schema)?;
                        bags.push(bag);
                        i = last + 1;
                        continue;
                    }
                    if e.name.ns == root_element.name.ns {
                        if let Some(s) = attr(e, "id") {
                            let id = integer(s)?;
                            let qp = qpid(e, &events, i)?;
                            host = Some(ids.import(id, qp, ev.pos)?);
                        }
                        if let Some(s) = attr(e, "xId") {
                            let target = attr(e, "targetDoc")
                                .or_else(|| attr(e, "documentQPId"))
                                .or_else(|| attr(e, "docQPId"))
                                .ok_or(Error::Invalid("missing xId target"))?;
                            references.push(XRef { target_doc: uuid(target)?, xid: integer(s)? });
                        }
                    }
                    hosts.push(host);
                }
                EventKind::End { .. } => {
                    hosts.pop();
                }
                _ => {}
            }
            i += 1
        }
        Ok(Self { ids, references, bags })
    }
}
