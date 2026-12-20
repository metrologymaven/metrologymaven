//! Streaming validation driven by the pinned IR, with first-100 diagnostics in source order.
mod content;
mod identity;
use content::State;
use fid_io_reg::{Budget, IoError, Position};
use fid_qif_ir::{shape, *};
use fid_xml::{Element, EventKind, XmlEvent};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub at: Position,
    pub rule: &'static str,
    pub detail: String,
}
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub total: usize,
    pub listed: Vec<Violation>,
}
impl Report {
    fn push(&mut self, at: Position, rule: &'static str, detail: &str) {
        self.total += 1;
        let i = self.listed.partition_point(|v| v.at.byte <= at.byte);
        if i < 100 {
            self.listed.insert(i, Violation { at, rule, detail: detail.chars().take(512).collect() });
            self.listed.truncate(100)
        }
    }
}
struct Frame<'a> {
    name: IrQName,
    ty: Option<IrQName>,
    at: Position,
    attrs: BTreeMap<String, String>,
    text: String,
    content: State<'a>,
    fixed: Option<&'a str>,
    selected: Vec<(usize, BTreeSet<usize>)>,
    child_text: BTreeMap<String, (String, Option<IrQName>)>,
    count: Option<&'a CountRule>,
    children: u64,
    sizes: BTreeMap<Vec<String>, u64>,
    bad_content: bool,
    nil: bool,
}
impl Frame<'_> {
    fn child(&mut self, ir: &SchemaIr, f: &Frame<'_>, budget: &mut Budget) -> Result<(), IoError> {
        if !self.selected.is_empty()
            && self.selected.iter().any(|(_, set)| {
                set.iter()
                    .filter_map(|&i| ir.identity.get(i))
                    .any(|t| t.fields.iter().any(|s| s.rsplit(':').next() == Some(f.name.local.as_str())))
            })
        {
            budget.charge_alloc(f.text.len() as u64 + 64, f.at)?;
            self.child_text.insert(f.name.local.clone(), (f.text.clone(), f.ty.clone()));
        }
        if let Some(rule) = self.count {
            let matches = |n: &IrQName| shape::substitute(ir, n, &f.name);
            match &rule.target {
                CountTarget::Element(n) if matches(n) => self.children += 1,
                CountTarget::Choice(ns) | CountTarget::Children(ns) if ns.iter().any(matches) => self.children += 1,
                CountTarget::Sizes(sizes) => {
                    for size in sizes {
                        if size.path.first() != Some(&f.name) {
                            continue;
                        }
                        let key = size.path.iter().map(|q| q.local.clone()).collect::<Vec<_>>();
                        let amount = if let Some(next) = size.path.get(1) {
                            f.sizes.get(&vec![next.local.clone()]).copied()
                        } else if let Some(attr) = &size.attribute {
                            f.attrs.get(&attr.local).and_then(|v| shape::xml_trim(v).parse().ok())
                        } else {
                            Some(f.text.split_ascii_whitespace().count() as u64)
                        };
                        if let Some(n) = amount {
                            self.sizes.insert(key, n);
                        }
                    }
                }
                _ => {}
            }
        }
        if f.ty.is_some() && self.ty.is_some() && !f.text.is_empty() {
            self.sizes.insert(vec![f.name.local.clone()], f.text.split_ascii_whitespace().count() as u64);
        }
        Ok(())
    }
    fn finish(&self, ir: &SchemaIr, out: &mut Report) {
        let Some(ty) = self.ty.as_ref() else { return };
        let def = shape::ty(ir, ty);
        if !self.bad_content && !self.nil && !self.content.nullable() {
            out.push(self.at, "xsd:content", &self.name.local)
        }
        if self.nil {
            if !self.text.is_empty() {
                out.push(self.at, "xsd:nil", &self.name.local)
            }
            return;
        }
        if def.is_some_and(|t| t.kind == TypeKind::Complex && t.simple_base.is_none() && !t.mixed) {
            if !self.text.trim().is_empty() {
                out.push(self.at, "xsd:content", &self.name.local)
            }
        } else if let Err(reason) = shape::facet(ir, ty, &self.text) {
            out.push(self.at, "xsd:facet", reason)
        }
        if self.fixed.is_some_and(|s| s != self.text) {
            out.push(self.at, "xsd:fixed", &self.name.local)
        }
        let Some(rule) = self.count else { return };
        let Some(declared) = self.attrs.get(&rule.attribute.local).and_then(|s| shape::xml_trim(s).parse::<u64>().ok())
        else {
            return;
        };
        let mut check = |n: u64, per: u64| {
            if Some(n) != declared.checked_mul(per) {
                out.push(self.at, "qif:count", &format!("declared {declared}, observed {n} entries at {per} per item"))
            }
        };
        match &rule.target {
            CountTarget::Sizes(sizes) => {
                for size in sizes {
                    let path = size.path.iter().map(|q| q.local.clone()).collect::<Vec<_>>();
                    if let Some(n) = self.sizes.get(&path) {
                        check(*n, size.per)
                    }
                }
            }
            CountTarget::Text { per } => check(self.text.split_ascii_whitespace().count() as u64, *per),
            CountTarget::Bytes { size_attribute } => {
                let bytes = self.text.bytes().filter(|b| !b.is_ascii_whitespace()).count() as u64;
                let pad = self.text.trim_end().bytes().rev().take_while(|b| *b == b'=').count() as u64;
                let size = size_attribute
                    .as_ref()
                    .and_then(|a| self.attrs.get(&a.local))
                    .and_then(|s| shape::xml_trim(s).parse().ok())
                    .unwrap_or(1);
                check((bytes / 4 * 3).saturating_sub(pad), size)
            }
            _ => check(self.children, 1),
        }
    }
}
fn resolve(e: &Element, ir: &SchemaIr, expected: &IrQName, at: Position, out: &mut Report) -> IrQName {
    let explicit = e.attrs.iter().find(|a| a.name.local == "type" && a.name.ns.as_deref() == Some(shape::XSI));
    if let Some(a) = explicit {
        let text = a.value.raw();
        let (prefix, local) = text.split_once(':').map_or((None, text), |(p, l)| (Some(p), l));
        let ns = e.ns_scope.iter().find(|n| n.prefix.as_deref() == prefix).map(|n| n.uri.to_string());
        let ty = IrQName::new(ns, local);
        if shape::derives(ir, &ty, expected) && shape::ty(ir, &ty).is_some_and(|t| !t.is_abstract) {
            return ty;
        }
        out.push(at, "xsd:type", local);
    } else if shape::ty(ir, expected).is_some_and(|t| t.is_abstract) {
        out.push(at, "xsd:type", &expected.local)
    }
    expected.clone()
}
/// Events come from fid-xml, which enforces well-formedness, namespace and depth limits.
pub fn validate_qif_xml<'a>(
    ir: &'a SchemaIr,
    events: impl IntoIterator<Item = &'a XmlEvent>,
    budget: &mut Budget,
) -> Result<Report, IoError> {
    let mut stack = Vec::<Frame<'a>>::new();
    let mut path = vec![];
    let index = identity::Index::new(ir);
    let mut scopes: Vec<identity::Scope> = vec![];
    let mut out = Report::default();
    for ev in events {
        let at = ev.pos;
        budget.charge_elements(1, at)?;
        match &ev.kind {
            EventKind::Start(e) => {
                if stack.len() >= 64 {
                    return Err(IoError::Malformed { at, reason: "depth" });
                }
                let name = IrQName::new(e.name.ns.as_deref().map(str::to_owned), &e.name.local);
                let global = ir.elements.get(&name.canonical_key()).filter(|e| e.instantiable);
                let mut fixed = global.and_then(|e| e.fixed.as_deref());
                let mut nillable = global.is_some_and(|e| e.nillable);
                let expected = if let Some(parent) = stack.last_mut() {
                    if parent.ty.is_none() {
                        None
                    } else {
                        match parent.content.step(ir, &name) {
                            Some(IrParticle::Element { ty, fixed: f, nillable: n, .. }) => {
                                fixed = f.as_deref();
                                nillable = *n;
                                Some(ty)
                            }
                            Some(IrParticle::ElementRef { .. }) => global.map(|g| &g.ty),
                            Some(IrParticle::Any { process_contents, .. }) => {
                                if global.is_none() && *process_contents == IrProcessContents::Strict {
                                    out.push(at, "xsd:element", &name.local)
                                }
                                global.filter(|_| *process_contents != IrProcessContents::Skip).map(|g| &g.ty)
                            }
                            _ => {
                                parent.bad_content = true;
                                out.push(at, "xsd:content", &name.local);
                                None
                            }
                        }
                    }
                } else {
                    if global.is_none() {
                        out.push(at, "xsd:element", &name.local)
                    }
                    global.map(|g| &g.ty)
                };
                let ty = expected.map(|t| resolve(e, ir, t, at, &mut out));
                let def = ty.as_ref().and_then(|t| shape::ty(ir, t));
                let mut attrs = BTreeMap::new();
                let mut nil = false;
                for a in &e.attrs {
                    if a.name.ns.as_deref() == Some(shape::XSI) {
                        match a.name.local.as_str() {
                            "nil" => {
                                nil = matches!(a.value.raw(), "true" | "1");
                                if nil && !nillable || !matches!(a.value.raw(), "true" | "1" | "false" | "0") {
                                    out.push(at, "xsd:nil", &name.local)
                                }
                            }
                            "type" | "schemaLocation" | "noNamespaceSchemaLocation" => {}
                            _ => out.push(at, "xsd:attribute", &a.name.local),
                        }
                        continue;
                    }
                    if ty.is_some() {
                        if let Some(spec) = def.and_then(|t| {
                            t.attributes
                                .iter()
                                .find(|s| s.name.local == a.name.local && s.name.ns.as_deref() == a.name.ns.as_deref())
                        }) {
                            if shape::facet(ir, &spec.ty, a.value.raw()).is_err() {
                                out.push(at, "xsd:facet", &a.name.local)
                            }
                            if spec.fixed.as_deref().is_some_and(|f| f != a.value.raw()) {
                                out.push(at, "xsd:fixed", &a.name.local)
                            }
                        } else {
                            out.push(at, "xsd:attribute", &a.name.local)
                        }
                    }
                    budget.charge_alloc(a.value.len() as u64 + 64, at)?;
                    attrs.insert(a.name.local.clone(), a.value.raw().to_string());
                }
                if let Some(t) = def {
                    for attr in &t.attributes {
                        if attr.use_kind == IrAttributeUse::Required && !attrs.contains_key(&attr.name.local) {
                            out.push(at, "xsd:attribute", &attr.name.local)
                        }
                    }
                }
                path.push(name.local.clone());
                if let Some(scope) = index.open(&name, stack.last().and_then(|f| f.ty.as_ref()), path.len()) {
                    scopes.push(scope)
                }
                let selected = scopes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        let set = index.select(s, &path);
                        (!set.is_empty()).then_some((i, set))
                    })
                    .collect();
                let content =
                    if nil { State::Empty } else { def.map_or(State::Empty, |t| State::sequence(&t.particles)) };
                let count = ir.count_rules.iter().find(|r| Some(&r.owner_type) == ty.as_ref());
                stack.push(Frame {
                    name,
                    ty,
                    at,
                    attrs,
                    content,
                    fixed,
                    selected,
                    count,
                    text: String::new(),
                    child_text: BTreeMap::new(),
                    children: 0,
                    sizes: BTreeMap::new(),
                    bad_content: false,
                    nil,
                });
            }
            EventKind::Text(t) | EventKind::CData(t) => {
                if let Some(f) = stack.last_mut() {
                    budget.charge_alloc(t.len() as u64, at)?;
                    f.text.push_str(t.raw())
                }
            }
            EventKind::End { .. } => {
                let f = stack.pop().ok_or(IoError::Malformed { at, reason: "unexpected_end" })?;
                f.finish(ir, &mut out);
                if let Some(parent) = stack.last_mut() {
                    parent.child(ir, &f, budget)?
                }
                for (i, selected) in &f.selected {
                    if let Some(scope) = scopes.get_mut(*i) {
                        scope.capture(ir, selected, &f, budget, &mut out)?
                    }
                }
                if scopes.last().is_some_and(|s| s.depth == path.len()) {
                    if let Some(scope) = scopes.pop() {
                        scope.finish(ir, &mut out)
                    }
                }
                path.pop();
            }
            _ => {}
        }
    }
    if let Some(f) = stack.last() {
        return Err(IoError::Malformed { at: f.at, reason: "unclosed_element" });
    }
    Ok(out)
}
