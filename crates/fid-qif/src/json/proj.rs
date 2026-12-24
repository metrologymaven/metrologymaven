//! Lossless, type-directed projection. Lexical values are never parsed through f64.
use super::*;
use fid_xml::{Element, EventKind, XmlEvent};
pub const RULES: &str = include_str!("../../qif-json-projection@1.toml");
pub fn check_version(rules: &str) -> Result<()> {
    let sha = Digest::from_bytes(fid_canon::digest_bytes(rules.replace("\r\n", "\n").as_bytes()).0);
    if sha.as_str() != include_str!("../../qif-json-projection.lock").trim() {
        return Err("projection_version_not_bumped".into());
    }
    Ok(())
}
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub root: Node,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub sha256: Digest,
    pub bytes: u64,
    pub media_type: String,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    pub ty: IrQName,
    pub explicit: bool,
    pub attrs: BTreeMap<String, String>,
    pub text: String,
    pub children: Vec<Node>,
    pub extensions: Vec<CValue>,
    pub blob: Option<Blob>,
}
impl Node {
    pub fn new(name: &str, ty: IrQName) -> Self {
        Self {
            name: name.into(),
            ty,
            explicit: false,
            attrs: BTreeMap::new(),
            text: String::new(),
            children: vec![],
            extensions: vec![],
            blob: None,
        }
    }
}
fn scalar(ir: &SchemaIr, ty: &IrQName, text: &str, path: &str) -> Result<CValue> {
    shape::facet(ir, ty, text).map_err(|_| invalid(path))?;
    if shape::json_integer(shape::primitive(ir, ty)) {
        return Ok(Num(text.trim().parse::<i64>().map_err(|_| invalid(path))? as f64));
    }
    Ok(s(text))
}
fn text(ir: &SchemaIr, ty: &IrQName, v: &CValue, path: &str) -> Result<String> {
    let raw = match (shape::json_integer(shape::primitive(ir, ty)), v) {
        (true, Num(n)) if n.is_finite() && n.fract() == 0. && *n >= i32::MIN as f64 && *n <= u32::MAX as f64 => {
            (*n as i64).to_string()
        }
        (false, Str(s)) => s.clone(),
        _ => return Err(invalid(path)),
    };
    shape::facet(ir, ty, &raw).map_err(|_| invalid(path))?;
    Ok(raw)
}
fn array(o: &mut BTreeMap<String, CValue>, key: &str, v: CValue) -> Result<()> {
    let Arr(a) = o.entry(key.into()).or_insert_with(|| Arr(vec![])) else { return Err(invalid(key)) };
    a.push(v);
    Ok(())
}
fn encode(ir: &SchemaIr, node: &Node, depth: u8) -> Result<CValue> {
    if depth > 64 {
        return Err(invalid(""));
    }
    let ty = &node.ty;
    let t = shape::ty(ir, ty);
    let simple = t.is_none_or(|t| t.kind != TypeKind::Complex);
    if simple && !node.explicit {
        return scalar(ir, ty, &node.text, &node.name);
    }
    let mut out = BTreeMap::new();
    if node.explicit {
        out.insert("$type".into(), s(&ty.local));
    }
    if simple || t.is_some_and(|t| t.simple_base.is_some()) {
        out.insert("$value".into(), scalar(ir, ty, &node.text, &node.name)?);
    }
    if let Some(t) = t {
        for (k, v) in &node.attrs {
            let a = t.attributes.iter().find(|a| a.name.local == *k).ok_or_else(|| invalid(k))?;
            out.insert(format!("@{k}"), scalar(ir, &a.ty, v, k)?);
        }
        let sh = Shape::new(ir, t);
        if let Some(blob) = &node.blob {
            if !ty.local.contains("PointSet") || !node.children.is_empty() {
                return Err(invalid("/$blob"));
            }
            out.insert(
                "$blob".into(),
                obj([
                    ("sha256", s(blob.sha256.as_str())),
                    ("bytes", s(&blob.bytes.to_string())),
                    ("media_type", s(&blob.media_type)),
                ]),
            );
        }
        if !node.extensions.is_empty() {
            if !sh.extension {
                return Err(invalid("/$ext"));
            }
            out.insert("$ext".into(), Arr(node.extensions.clone()));
        }
        for child in &node.children {
            let field = sh.children.iter().find(|c| c.name.local == child.name).ok_or_else(|| invalid(&child.name))?;
            let val = encode(ir, child, depth + 1)?;
            if field.ordered {
                array(&mut out, "$el", obj([(&child.name, val)]))?
            } else if field.repeated {
                array(&mut out, &child.name, val)?
            } else if out.insert(child.name.clone(), val).is_some() {
                return Err(invalid(&child.name));
            }
        }
    }
    Ok(Obj(out))
}
pub fn to_json(model: &Model) -> Result<CValue> {
    to_json_with(fid_qif_model::schema()?, model)
}
pub fn to_json_with(ir: &SchemaIr, model: &Model) -> Result<CValue> {
    Ok(obj([("$form", s(LOSSLESS)), (&model.root.name, encode(ir, &model.root, 0)?)]))
}
fn type_name(ir: &SchemaIr, expected: &IrQName, name: &str) -> Result<IrQName> {
    let ty = IrQName::new(expected.ns.clone(), name);
    if shape::ty(ir, &ty).is_none_or(|t| t.is_abstract) || !shape::derives(ir, &ty, expected) {
        return Err(invalid("/$type"));
    }
    Ok(ty)
}
fn parse_blob(o: &BTreeMap<String, CValue>) -> Option<Blob> {
    let Str(d) = o.get("sha256")? else { return None };
    let Str(n) = o.get("bytes")? else { return None };
    let Str(media_type) = o.get("media_type")? else { return None };
    if o.len() != 3 || media_type.is_empty() {
        return None;
    }
    Some(Blob { sha256: Digest::parse(d).ok()?, bytes: n.parse().ok()?, media_type: media_type.clone() })
}
fn decode(ir: &SchemaIr, name: &str, expected: &IrQName, v: &CValue, path: &str, depth: u8) -> Result<Node> {
    if depth > 64 {
        return Err(invalid(path));
    }
    let mut node = Node::new(name, expected.clone());
    let Obj(fields) = v else {
        if shape::ty(ir, expected).is_some_and(|t| t.kind == TypeKind::Complex) {
            return Err(invalid(path));
        }
        node.text = text(ir, expected, v, path)?;
        return Ok(node);
    };
    if let Some(sub) = fields.get("$type") {
        let Str(ty) = sub else { return Err(invalid(&pointer(path, "$type"))) };
        node.ty = type_name(ir, expected, ty).map_err(|_| invalid(&pointer(path, "$type")))?;
        node.explicit = true;
    }
    let t = shape::ty(ir, &node.ty).ok_or_else(|| invalid(path))?;
    let sh = Shape::new(ir, t);
    if t.is_abstract {
        return Err(invalid(path));
    }
    for (key, v) in fields {
        let p = pointer(path, key);
        match (key.as_str(), v) {
            ("$type", _) => {}
            ("$value", _) if t.simple_base.is_some() || t.kind != TypeKind::Complex => {
                node.text = text(ir, &node.ty, v, &p)?
            }
            ("$blob", Obj(o)) if t.name.local.contains("PointSet") => {
                node.blob = Some(parse_blob(o).ok_or_else(|| invalid(&p))?)
            }
            ("$ext", Arr(items)) if sh.extension => {
                for x in items {
                    if !matches!(x,Obj(o) if o.len()==2&&matches!(o.get("xml"),Some(Str(_)))&&matches!(o.get("ns"),Some(Obj(_)))||o.len()==1&&matches!(o.get("fx"),Some(Obj(_))))
                    {
                        return Err(invalid(&p));
                    }
                }
                node.extensions = items.clone()
            }
            ("$el", Arr(items)) if sh.children.iter().any(|c| c.ordered) => {
                for (i, item) in items.iter().enumerate() {
                    let Obj(o) = item else { return Err(invalid(&p)) };
                    if o.len() != 1 {
                        return Err(invalid(&p));
                    }
                    let (k, v) = o.first_key_value().ok_or_else(|| invalid(&p))?;
                    let sub = pointer(&format!("{p}/{i}"), k);
                    let child =
                        sh.children.iter().find(|c| c.ordered && c.name.local == *k).ok_or_else(|| invalid(&sub))?;
                    node.children.push(decode(ir, k, &child.ty, v, &sub, depth + 1)?)
                }
            }
            _ if key.starts_with('@') => {
                let a = t
                    .attributes
                    .iter()
                    .find(|a| Some(a.name.local.as_str()) == key.strip_prefix('@'))
                    .ok_or_else(|| invalid(&p))?;
                let value = text(ir, &a.ty, v, &p)?;
                if a.fixed.as_ref().is_some_and(|s| *s != value) {
                    return Err(invalid(&p));
                }
                node.attrs.insert(a.name.local.clone(), value);
            }
            _ if sh.children.iter().any(|c| !c.ordered && c.name.local == *key) => {}
            _ => return Err(invalid(&p)),
        }
    }
    for a in &t.attributes {
        if a.use_kind == IrAttributeUse::Required && !node.attrs.contains_key(&a.name.local) {
            return Err(invalid(&pointer(path, &format!("@{}", a.name.local))));
        }
    }
    let ordered = node.children.len() as u64;
    if node.blob.is_none() && (ordered < sh.ordered_min || sh.ordered_max.is_some_and(|max| ordered > max)) {
        return Err(invalid(&pointer(path, "$el")));
    }
    let mut seen_children = std::collections::BTreeSet::new();
    for c in sh.children.iter().filter(|c| !c.ordered) {
        let key = &c.name.local;
        if !seen_children.insert(key.as_str()) {
            continue;
        }
        let p = pointer(path, key);
        let Some(value) = fields.get(key) else {
            if c.required && node.blob.is_none() {
                return Err(invalid(&p));
            }
            continue;
        };
        if c.repeated {
            let Arr(items) = value else { return Err(invalid(&p)) };
            if c.required && items.is_empty() {
                return Err(invalid(&p));
            }
            for (i, v) in items.iter().enumerate() {
                node.children.push(decode(ir, key, &c.ty, v, &format!("{p}/{i}"), depth + 1)?)
            }
        } else {
            node.children.push(decode(ir, key, &c.ty, value, &p, depth + 1)?)
        }
    }
    if node.blob.is_some() && !node.children.is_empty() {
        return Err(invalid(path));
    }
    let order = |n: &Node| {
        sh.children.iter().position(|c| {
            c.name.local == n.name || c.ordered && sh.children.iter().any(|d| d.ordered && d.name.local == n.name)
        })
    };
    node.children.sort_by_cached_key(order);
    Ok(node)
}
pub fn from_json(value: &CValue) -> Result<Model> {
    from_json_with(fid_qif_model::schema()?, value)
}
pub fn from_json_with(ir: &SchemaIr, value: &CValue) -> Result<Model> {
    let Obj(o) = value else { return Err(invalid("")) };
    if o.get("$form") != Some(&s(LOSSLESS)) {
        return Err(invalid("/$form"));
    }
    if o.len() != 2 {
        return Err(invalid(""));
    }
    let (key, v) = o.iter().find(|(k, _)| k.as_str() != "$form").ok_or_else(|| invalid(""))?;
    let path = pointer("", key);
    let e = ir.elements.values().find(|e| e.instantiable && e.name.local == *key).ok_or_else(|| invalid(&path))?;
    Ok(Model { root: decode(ir, key, &e.ty, v, &path, 0)? })
}
fn read_node(
    ir: &SchemaIr,
    xml: &[u8],
    events: &mut std::slice::Iter<'_, XmlEvent>,
    start: &Element,
    expected: &IrQName,
    substitution: bool,
) -> Result<Node> {
    let mut node = Node::new(&start.name.local, expected.clone());
    node.explicit = substitution;
    for attr in &start.attrs {
        if attr.name.ns.as_deref() == Some(shape::XSI) && attr.name.local == "type" {
            let name = attr.value.raw().rsplit(':').next().ok_or("xsd:type")?;
            node.ty = type_name(ir, expected, name)?;
            node.explicit = true;
        } else if attr.name.ns.is_none() {
            node.attrs.insert(attr.name.local.clone(), attr.value.raw().into());
        } else {
            return Err("xsd:attribute".into());
        }
    }
    let ty = shape::ty(ir, &node.ty);
    let sh = ty.map(|t| Shape::new(ir, t)).unwrap_or_default();
    while let Some(event) = events.next() {
        match &event.kind {
            EventKind::Text(t) | EventKind::CData(t) => {
                if ty.is_none_or(|t| t.kind != TypeKind::Complex || t.simple_base.is_some()) {
                    node.text.push_str(t.raw())
                } else if !t.raw().trim().is_empty() {
                    return Err("xsd:content".into());
                }
            }
            EventKind::Start(child) => {
                if let Some(field) = sh
                    .children
                    .iter()
                    .find(|c| c.name.local == child.name.local && c.name.ns.as_deref() == child.name.ns.as_deref())
                {
                    node.children.push(read_node(ir, xml, events, child, &field.ty, field.substitution)?);
                } else if sh.extension {
                    let end = events
                        .find_map(|e| match &e.kind {
                            EventKind::End { element, .. } if element.start == event.span.start => Some(element.end),
                            _ => None,
                        })
                        .ok_or("xsd:extension")?;
                    let raw =
                        std::str::from_utf8(xml.get(event.span.start as usize..end as usize).ok_or("xsd:extension")?)
                            .map_err(|_| "xsd:extension")?;
                    let ns = child.ns_scope.iter().map(|n| (n.prefix.clone().unwrap_or_default(), s(&n.uri))).collect();
                    node.extensions.push(obj([("xml", s(raw)), ("ns", Obj(ns))]));
                } else {
                    return Err("xsd:content".into());
                }
            }
            EventKind::End { .. } => return Ok(node),
            _ => {}
        }
    }
    Err("truncated_file".into())
}
pub fn from_xml(bytes: &[u8]) -> Result<Model> {
    from_xml_with(fid_qif_model::schema()?, bytes)
}
pub fn from_xml_with(ir: &SchemaIr, bytes: &[u8]) -> Result<Model> {
    let budget = fid_io_reg::Budget::new(fid_io_reg::Principal::Script, &Default::default()).map_err(|e| e.code())?;
    let events = fid_xml::read_slice(bytes, budget).map_err(|e| e.code())?;
    let mut iter = events.iter();
    let root = iter
        .find_map(|e| match &e.kind {
            EventKind::Start(e) => Some(e),
            _ => None,
        })
        .ok_or("missing_root")?;
    let ty = &ir
        .elements
        .get(&IrQName::new(root.name.ns.as_deref().map(str::to_owned), &root.name.local).canonical_key())
        .filter(|e| e.instantiable)
        .ok_or("xsd:element")?
        .ty;
    Ok(Model { root: read_node(ir, bytes, &mut iter, root, ty, false)? })
}
