// qif-gen 0.0.1 sha256:1e0fa490fafe5df5d7f75843d69543d4bc2556279ddab4421254b7cbd8b592bf
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
//! Checked typed views over XML events. The original events keep namespace bindings,
//! positions, text boundaries, comments and explicit empty tags intact.
use fid_qif_ir::shape;
pub use fid_qif_ir::{IrQName, SchemaIr};
use fid_xml::{EventKind, XmlEvent};
use std::sync::OnceLock;

pub fn schema() -> Result<&'static SchemaIr, &'static str> {
    static IR: OnceLock<Result<SchemaIr, &'static str>> = OnceLock::new();
    IR.get_or_init(|| SchemaIr::from_json(include_bytes!("../qif-ir.json")).map_err(|_| "invalid_schema"))
        .as_ref()
        .map_err(|e| *e)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetViolation {
    pub r#type: &'static str,
    pub facet: &'static str,
}
impl FacetViolation {
    pub fn code(&self) -> &'static str {
        "facet_violation"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lexical(String);
impl Lexical {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn convert<T: std::str::FromStr>(&self) -> Result<T, T::Err> {
        self.0.parse()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionBag(pub Vec<Vec<XmlEvent>>);
pub type ExtSlot = Option<Box<ExtensionBag>>;
pub trait FromXmlEvents: Sized {
    fn from_xml_events(events: Vec<XmlEvent>) -> Result<Self, FacetViolation>;
}
pub trait ToXmlEvents {
    fn to_xml_events(&self) -> Vec<XmlEvent>;
}
pub trait Visit {
    fn event(&mut self, event: &XmlEvent);
}
pub trait VisitMut {
    fn event(&mut self, event: &mut XmlEvent);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    events: Vec<XmlEvent>,
    lexical: Lexical,
    pub extensions: ExtSlot,
}
impl Content {
    pub fn lexical(&self) -> &Lexical {
        &self.lexical
    }
    pub fn visit(&self, visitor: &mut impl Visit) {
        for ev in &self.events {
            visitor.event(ev);
        }
    }
    fn checked(key: &'static str, events: Vec<XmlEvent>) -> Result<Self, FacetViolation> {
        let error = |facet| FacetViolation { r#type: key, facet };
        let ir = schema().map_err(error)?;
        let ty = ir.types.get(key).ok_or_else(|| error("type"))?;
        let shape = shape::Shape::new(ir, ty);
        let mut value = String::new();
        let mut depth = 0_usize;
        let mut roots = 0;
        let mut extensions = Vec::new();
        let mut start = None;
        for (i, e) in events.iter().enumerate() {
            match &e.kind {
                EventKind::Start(s) => {
                    if depth == 0 {
                        roots += 1;
                        for a in &ty.attributes {
                            if let Some(v) = s.attrs.iter().find(|v| v.name.local == a.name.local) {
                                shape::facet(ir, &a.ty, v.value.raw()).map_err(error)?;
                            } else if a.use_kind == fid_qif_ir::IrAttributeUse::Required {
                                return Err(error("attribute"));
                            }
                        }
                    } else if depth == 1
                        && !shape
                            .children
                            .iter()
                            .any(|c| c.name.local == s.name.local && c.name.ns.as_deref() == s.name.ns.as_deref())
                    {
                        if !shape.extension {
                            return Err(error("content"));
                        }
                        start = Some(i);
                    }
                    depth += 1;
                    if depth > 64 {
                        return Err(error("depth"));
                    }
                }
                EventKind::End { .. } => {
                    depth = depth.checked_sub(1).ok_or_else(|| error("content"))?;
                    if depth == 1 {
                        if let Some(first) = start.take() {
                            extensions.push(events.get(first..=i).ok_or_else(|| error("content"))?.to_vec());
                        }
                    }
                }
                EventKind::Text(t) | EventKind::CData(t) if depth == 1 => value.push_str(t.raw()),
                _ => {}
            }
        }
        if roots != 1 || depth != 0 {
            return Err(error("content"));
        }
        shape::facet(ir, &ty.name, &value).map_err(error)?;
        Ok(Self {
            events,
            lexical: Lexical(value),
            extensions: (!extensions.is_empty()).then(|| Box::new(ExtensionBag(extensions))),
        })
    }
}

macro_rules! model {
    ($id:ident, $key:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $id(Content);
        impl $id {
            pub fn content(&self) -> &Content {
                &self.0
            }
            pub fn visit_mut(&mut self, visitor: &mut impl VisitMut) -> Result<(), FacetViolation> {
                let mut events = self.to_xml_events();
                for ev in &mut events {
                    visitor.event(ev);
                }
                *self = Self::from_xml_events(events)?;
                Ok(())
            }
        }
        impl FromXmlEvents for $id {
            fn from_xml_events(events: Vec<XmlEvent>) -> Result<Self, FacetViolation> {
                Content::checked($key, events).map(Self)
            }
        }
        impl ToXmlEvents for $id {
            fn to_xml_events(&self) -> Vec<XmlEvent> {
                self.0.events.clone()
            }
        }
    };
}
#[allow(unused_macros)]
macro_rules! simple {
    ($id:ident, $key:literal) => {
        model!($id, $key);
        impl $id {
            pub fn new(text: &str) -> Result<Self, FacetViolation> {
                let error = |facet| FacetViolation { r#type: $key, facet };
                let ir = schema().map_err(error)?;
                let ty = ir.types.get($key).ok_or_else(|| error("type"))?;
                shape::facet(ir, &ty.name, text).map_err(error)?;
                let name = fid_xml::QName {
                    prefix: None,
                    local: ty.name.local.clone(),
                    ns: ty.name.ns.as_deref().map(Into::into),
                };
                let pos = fid_io_reg::Position::byte(0);
                let event = |kind| XmlEvent { kind, span: 0..0, pos };
                let element = fid_xml::Element {
                    name: name.clone(),
                    attrs: vec![],
                    ns_declared: vec![],
                    ns_scope: vec![].into(),
                    empty: false,
                };
                Self::from_xml_events(vec![
                    event(EventKind::Start(element)),
                    event(EventKind::Text(fid_xml::XmlText::new(text))),
                    event(EventKind::End { name, element: 0..0 }),
                ])
            }
        }
    };
}

#[cfg(feature = "mini")]
#[rustfmt::skip]
pub mod mini;
#[cfg(feature = "mini")]
pub use mini::*;

#[rustfmt::skip]
#[cfg(all(test, feature = "mini"))]
#[test]
fn emitted_count() {
let names = [
stringify!(ItemType),
stringify!(ItemsType),
stringify!(MeasureType),
stringify!(RefType),
stringify!(SpecialType),
];
assert_eq!(schema().map(|s|s.types.len()), Ok(names.len()));
}
