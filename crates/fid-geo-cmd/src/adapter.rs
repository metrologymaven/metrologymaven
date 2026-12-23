//! Bounded input, canonical output and CORE.REG schemas shared by geometry commands.
pub(crate) use crate::sel_cmds::build_cmd;
pub(crate) use fid_canon::CValue as V;
pub(crate) use fid_registry::{CommandDef, DefError};
pub(crate) use fid_uuid::Uuid;
use std::collections::BTreeMap;

pub(crate) type Fields = BTreeMap<String, V>;
pub(crate) type Result<T> = std::result::Result<T, CommandError>;

/// Domain refusal. Index counts from zero and identifies a control, knot or query.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandError {
    pub code: &'static str,
    pub index: Option<usize>,
    pub detail: String,
    pub items: Vec<V>,
}

impl CommandError {
    pub fn code(&self) -> &'static str {
        self.code
    }
    pub(crate) fn at(mut self, i: usize) -> Self {
        self.index.get_or_insert(i);
        self
    }
    pub(crate) fn with_items(mut self, items: Vec<V>) -> Self {
        self.items = items;
        self
    }
}
impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)?;
        if let Some(i) = self.index {
            write!(f, " at index {i}")?;
        }
        write!(f, ": {}", self.detail)
    }
}
impl std::error::Error for CommandError {}
impl From<crate::GeoCmdError> for CommandError {
    fn from(e: crate::GeoCmdError) -> Self {
        error(e.code(), e)
    }
}
pub(crate) fn error(code: &'static str, detail: impl ToString) -> CommandError {
    CommandError { code, index: None, detail: detail.to_string(), items: vec![] }
}
pub(crate) fn bad(detail: impl ToString) -> CommandError {
    error("bad_parameter", detail)
}
pub(crate) fn obj<const N: usize>(pairs: [(&str, V); N]) -> V {
    V::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
pub(crate) fn text(value: impl ToString) -> V {
    V::Str(value.to_string())
}
pub(crate) fn strings(items: &[&str]) -> V {
    V::Arr(items.iter().map(text).collect())
}
/// Numeric schema fields must carry the registry's canonical quantity and unit.
pub(crate) fn length_schema() -> V {
    obj([("type", text("number")), ("x-quantity", text("length")), ("x-unit", text("m"))])
}

pub(crate) fn scalar_schema() -> V {
    obj([("type", text("number")), ("x-quantity", text("dimensionless")), ("x-unit", text("1"))])
}

pub(crate) fn ty(name: &str) -> V {
    obj([("type", text(name))])
}
/// The ID of any entity of the project (D-123).
pub(crate) fn entity() -> V {
    obj([("type", text("string")), ("pattern", text(fid_project::container::ID_PATTERN)), ("x-ref", text("entity"))])
}
pub(crate) fn array_of(item: V) -> V {
    obj([("type", text("array")), ("items", item)])
}
/// An object whose members `numbers` are lengths and whose members `lists` are lists of lengths, in
/// metres. Its `others` are none.
pub(crate) fn lengths(numbers: &[&str], lists: &[&str], others: V) -> V {
    let or_null = || obj([("oneOf", V::Arr(vec![length_schema(), ty("null")]))]);
    let one = numbers.iter().map(|k| ((*k).to_string(), or_null()));
    let many = lists.iter().map(|k| ((*k).to_string(), array_of(length_schema())));
    let mut all: Fields = one.chain(many).collect();
    if let V::Obj(others) = others {
        all.extend(others);
    }
    obj([("type", text("object")), ("properties", V::Obj(all)), ("additionalProperties", V::Bool(false))])
}

pub(crate) fn schema(required: &[&str], fields: V) -> V {
    obj([
        ("type", text("object")),
        ("required", strings(required)),
        ("properties", fields),
        ("additionalProperties", V::Bool(false)),
    ])
}
pub(crate) fn object(v: &V) -> Result<&Fields> {
    match v {
        V::Obj(map) => Ok(map),
        _ => Err(bad("expected an object")),
    }
}
pub(crate) fn only<'a>(v: &'a V, keys: &[&str]) -> Result<&'a Fields> {
    let m = object(v)?;
    if let Some(k) = m.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(bad(format!("unknown field {}", crate::error::kept(k))));
    }
    Ok(m)
}
pub(crate) fn get<'a>(m: &'a Fields, k: &str) -> Result<&'a V> {
    m.get(k).ok_or_else(|| bad(format!("missing {k}")))
}
pub(crate) fn string(v: &V) -> Result<&str> {
    match v {
        V::Str(s) => Ok(s),
        _ => Err(bad("expected a string")),
    }
}
pub(crate) fn uuid(v: &V) -> Result<Uuid> {
    Uuid::parse(string(v)?).map_err(|_| bad("expected a UUID"))
}
pub(crate) fn array(v: &V) -> Result<&[V]> {
    match v {
        V::Arr(a) => Ok(a),
        _ => Err(bad("expected an array")),
    }
}
pub(crate) fn flag(v: &V) -> Result<bool> {
    match v {
        V::Bool(b) => Ok(*b),
        _ => Err(bad("expected a boolean")),
    }
}
pub(crate) fn uint(v: &V) -> Result<u64> {
    match v {
        V::Num(n) if (0.0..=9_007_199_254_740_991.0).contains(n) && n.fract() == 0.0 => Ok(*n as u64),
        _ => Err(bad("expected a nonnegative safe integer")),
    }
}
pub(crate) fn number(v: &V) -> Result<f64> {
    match v {
        V::Num(n) if n.is_finite() => Ok(*n),
        _ => Err(bad("expected a finite number")),
    }
}
pub(crate) fn xyz(v: &V) -> Result<[f64; 3]> {
    match array(v)? {
        [x, y, z] => Ok([number(x)?, number(y)?, number(z)?]),
        _ => Err(bad("expected three coordinates")),
    }
}
pub(crate) fn length(v: &V) -> Result<crate::AuthoredLength> {
    crate::AuthoredLength::from_value(v).map_err(|e| error("bad_quantity", e))
}
pub(crate) fn json(v: &V) -> Result<Vec<u8>> {
    fid_canon::to_canonical_bytes(v).map_err(bad)
}
pub(crate) fn parse(bytes: &[u8]) -> Result<V> {
    fid_canon::parse_with_limits(bytes, 16 * 1024 * 1024, 32).map_err(bad)
}
