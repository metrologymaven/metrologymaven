//! JSON Schema 2020-12 emitter for the lossless QIF projection.
use fid_canon::{
    to_canonical_bytes,
    CValue::{self, Arr, Bool, Num, Obj, Str},
};
use fid_qif_ir::{
    shape::{self, Shape},
    *,
};
use std::collections::{BTreeMap, BTreeSet};
pub const RULES: &str = include_str!("../../fid-qif/qif-json-projection@1.toml");
pub const META: &str = "https://json-schema.org/draft/2020-12/schema";
fn s(t: &str) -> CValue {
    Str(t.into())
}
fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    Obj(items.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn kind(name: &str) -> CValue {
    obj([("type", s(name))])
}
fn array(item: CValue) -> CValue {
    bounded_array(item, 0, None)
}
fn bounded_array(item: CValue, min: u64, max: Option<u64>) -> CValue {
    let mut props = BTreeMap::from([("type".into(), s("array")), ("items".into(), item)]);
    if min > 0 {
        props.insert("minItems".into(), Num(min as f64));
    }
    if let Some(n) = max {
        props.insert("maxItems".into(), Num(n as f64));
    }
    Obj(props)
}
fn closed(props: BTreeMap<String, CValue>, required: BTreeSet<String>) -> CValue {
    obj([
        ("type", s("object")),
        ("properties", Obj(props)),
        ("additionalProperties", Bool(false)),
        ("required", Arr(required.into_iter().map(Str).collect())),
    ])
}
fn simple(ir: &SchemaIr, name: &IrQName) -> CValue {
    let p = shape::primitive(ir, name);
    if shape::json_integer(p) {
        let (min, max) = match p {
            "unsignedInt" => (0., 4294967295.),
            "unsignedShort" => (0., 65535.),
            "unsignedByte" => (0., 255.),
            "short" => (-32768., 32767.),
            "byte" => (-128., 127.),
            _ => (-2147483648., 2147483647.),
        };
        return obj([("type", s("integer")), ("minimum", Num(min)), ("maximum", Num(max))]);
    }
    let mut out = BTreeMap::from([("type".into(), s("string"))]);
    if let Some(pattern) = shape::pattern(p) {
        out.insert("pattern".into(), s(pattern));
    }
    let mut members = BTreeSet::new();
    if let Some(t) = shape::ty(ir, name) {
        for f in &t.facets {
            match f {
                IrFacet::Enumeration(v) => {
                    members.insert(v.clone());
                }
                IrFacet::Pattern(v) => {
                    let pattern =
                        if p == "string" { format!("^({v})$") } else { format!(r"^[ \t\r\n]*({v})[ \t\r\n]*$") };
                    out.insert("pattern".into(), Str(pattern));
                }
                IrFacet::MaxLength(v) if t.kind != TypeKind::List => {
                    out.insert("maxLength".into(), Num(*v as f64));
                }
                _ => {}
            }
        }
    }
    if !members.is_empty() {
        out.insert("enum".into(), Arr(members.into_iter().map(Str).collect()));
    }
    Obj(out)
}
// Index only transitive complex derivations. A closed base schema cannot be
// extended via allOf. Each alternative references the full flattened type,
// with an explicit discriminator required for derived alternatives.
type Derived = BTreeMap<String, Vec<String>>;
fn derivations(ir: &SchemaIr) -> Derived {
    let mut derived = Derived::new();
    for (key, actual) in &ir.types {
        if actual.kind != TypeKind::Complex {
            continue;
        }
        let Some(name) = ir.names.get(key) else { continue };
        let mut next = actual.base.as_ref();
        for _ in 0..64 {
            let Some(base) = next.and_then(|n| shape::ty(ir, n)) else { break };
            if base.kind != TypeKind::Complex {
                break;
            }
            derived.entry(base.name.canonical_key()).or_default().push(name.clone());
            next = base.base.as_ref();
        }
    }
    derived
}
fn reference(ir: &SchemaIr, name: &IrQName, derived: &Derived) -> CValue {
    let key = name.canonical_key();
    let Some(def) = ir.names.get(&key) else { return simple(ir, name) };
    let link = |name: &str| s(&format!("#/$defs/{name}"));
    let base = obj([("$ref", link(def))]);
    let Some(options) = derived.get(&key) else { return base };
    let mut choices = vec![base];
    for child in options {
        choices.push(obj([("$ref", link(child)), ("required", Arr(vec![s("$type")]))]));
    }
    obj([("anyOf", Arr(choices))])
}
fn definition(ir: &SchemaIr, t: &TypeDef, derived: &Derived) -> CValue {
    if t.kind != TypeKind::Complex {
        return simple(ir, &t.name);
    }
    let mut props = BTreeMap::from([("$type".into(), obj([("enum", Arr(vec![s(&t.name.local)]))]))]);
    let mut required = BTreeSet::new();
    let shape = Shape::new(ir, t);
    for a in &t.attributes {
        let key = format!("@{}", a.name.local);
        if a.use_kind == IrAttributeUse::Required {
            required.insert(key.clone());
        }
        props.insert(key, reference(ir, &a.ty, derived));
    }
    if t.simple_base.is_some() {
        props.insert("$value".into(), simple(ir, &t.name));
        required.insert("$value".into());
    }
    let mut ordered = BTreeMap::new();
    for c in shape.children {
        let name = c.name.local;
        let val = reference(ir, &c.ty, derived);
        if c.ordered {
            ordered.insert(name, val);
        } else {
            if c.required {
                required.insert(name.clone());
            }
            props.insert(name, if c.repeated { bounded_array(val, u64::from(c.required), None) } else { val });
        }
    }
    if !ordered.is_empty() {
        if shape.ordered_min > 0 {
            required.insert("$el".into());
        }
        props.insert(
            "$el".into(),
            bounded_array(
                obj([
                    ("type", s("object")),
                    ("properties", Obj(ordered)),
                    ("additionalProperties", Bool(false)),
                    ("minProperties", Num(1.)),
                    ("maxProperties", Num(1.)),
                ]),
                shape.ordered_min,
                shape.ordered_max,
            ),
        );
    }
    if shape.extension {
        props.insert("$ext".into(), array(kind("object")));
    }
    if t.name.local.contains("PointSet") {
        let fields = BTreeMap::from([
            ("sha256".into(), obj([("type", s("string")), ("pattern", s("^sha256:[0-9a-f]{64}$"))])),
            ("bytes".into(), obj([("type", s("string")), ("pattern", s("^[0-9]+$"))])),
            ("media_type".into(), kind("string")),
        ]);
        props.insert("$blob".into(), closed(fields.clone(), fields.into_keys().collect()));
        required.retain(|key| key.starts_with('@'));
    }
    closed(props, required)
}
pub fn emit(ir: &SchemaIr, rules: &str) -> Result<(Vec<u8>, String), &'static str> {
    let unsupported = "projection_rules_unsupported";
    let parsed = rules.parse::<toml::Table>().map_err(|_| unsupported)?;
    if parsed.get("version").and_then(toml::Value::as_str) != Some("qif-json-projection@1") {
        return Err(unsupported);
    }
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(rules.replace("\r\n", "\n").as_bytes()).0);
    if digest.as_str() != include_str!("../../fid-qif/qif-json-projection.lock").trim() {
        return Err("projection_version_not_bumped");
    }
    let derived = derivations(ir);
    let mut defs = BTreeMap::new();
    let mut docs=String::from("# QIF type reference\n\nGenerated from the pinned DMSC schema. Each row gives a type, its structure and source location.\n\n| Type | Kind | Attributes | Children | Source |\n|---|---|---|---|---|\n");
    for (key, t) in &ir.types {
        let name = ir.names.get(key).ok_or("missing_emit_name")?;
        let attrs = t.attributes.iter().map(|a| a.name.local.as_str()).collect::<Vec<_>>().join(", ");
        let children = Shape::new(ir, t).children.into_iter().map(|c| c.name.local).collect::<Vec<_>>().join(", ");
        docs.push_str(&format!(
            "| {name} | {} | {attrs} | {children} | {}#L{} |\n",
            t.kind.as_str(),
            t.source.file,
            t.source.line
        ));
        defs.insert(name.clone(), definition(ir, t, &derived));
    }
    if defs.len() != ir.types.len() {
        return Err("schema_type_count");
    }
    let mut roots = BTreeMap::from([("$form".into(), obj([("enum", Arr(vec![s("qif-json/lossless@1")]))]))]);
    for e in ir.elements.values().filter(|e| e.instantiable) {
        roots.insert(e.name.local.clone(), reference(ir, &e.ty, &derived));
    }
    let schema = obj([
        ("$schema", s(META)),
        ("$defs", Obj(defs)),
        ("type", s("object")),
        ("required", Arr(vec![s("$form")])),
        ("properties", Obj(roots)),
        ("additionalProperties", Bool(false)),
        ("minProperties", Num(2.)),
        ("maxProperties", Num(2.)),
    ]);
    Ok((to_canonical_bytes(&schema).map_err(|_| "schema_encoding")?, docs))
}
