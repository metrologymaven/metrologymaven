//! JSON documents to typed expression values and back, for the interpreter.
//!
//! **In** ([`from_json`]). A document is read against its static [`Type`] and, when there is one,
//! its JSON Schema. A quantity is either an authored literal `{"unit", "value"}`, kept as the
//! exact decimal in its unit, or a JSON number in the schema's `x-unit` (the kind's canonical
//! unit when it names none): a number already in the canonical unit keeps its bits, any other is
//! converted with the one rounding of `CORE.BUS.UNIT`. A number typed `decimal` that is an
//! integer below 2^53 becomes an exact decimal, any other a real. A result field whose schema
//! has no static type is left out of the record, as the type checker leaves it unusable.
//!
//! **Out** ([`to_json`]). The document an argument is sent as. A quantity is always an authored
//! literal: an exact decimal keeps its text and unit, a real is written in the kind's canonical
//! unit with the shortest text that reads back to the same bits. An `int` beyond 2^53 has no
//! JSON number that keeps it and is refused.

use crate::expr::eval::{Value, V};
use crate::expr::types::infer::Kinds;
use crate::expr::types::{Kind, Type, MAX_TYPE_DEPTH};
use fid_bus::unit::{normalise, AuthoredLiteral};
use fid_canon::CValue;
use fid_registry::QuantityCatalogue;
use std::collections::BTreeMap;

/// Largest integer magnitude every smaller integer of which is a JSON number (2^53).
const MAX_SAFE: f64 = 9_007_199_254_740_992.0;

/// Why a document is not a value of its type, or a value has no document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadValue(pub &'static str);

impl std::fmt::Display for BadValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for BadValue {}

fn field<'a>(schema: Option<&'a CValue>, key: &str) -> Option<&'a CValue> {
    match schema {
        Some(CValue::Obj(m)) => m.get(key),
        _ => None,
    }
}

fn safe_int(x: f64) -> Option<i64> {
    (x.is_finite() && x.fract() == 0.0 && x.abs() < MAX_SAFE).then_some(x as i64)
}

/// The number of a JSON number in any canonical form.
fn number(v: &CValue) -> Option<f64> {
    match v {
        CValue::Num(x) | CValue::F64Bits(x) => Some(*x),
        CValue::I64(i) if i.unsigned_abs() < (1 << 53) => Some(*i as f64),
        CValue::U64(u) if *u < (1 << 53) => Some(*u as f64),
        _ => None,
    }
}

fn bad<E>(what: &'static str) -> impl Fn(E) -> BadValue {
    move |_| BadValue(what)
}

/// Reads `doc` as a value of `ty` (module docs).
pub fn from_json(
    doc: &CValue,
    ty: &Type,
    schema: Option<&CValue>,
    cat: &dyn QuantityCatalogue,
) -> Result<Value, BadValue> {
    let kinds = Kinds::new(cat).map_err(bad("catalogue"))?;
    read(doc, ty, schema, &kinds, cat, 0)
}

pub(crate) fn read(
    doc: &CValue,
    ty: &Type,
    schema: Option<&CValue>,
    kinds: &Kinds,
    cat: &dyn QuantityCatalogue,
    depth: usize,
) -> Result<Value, BadValue> {
    if depth > MAX_TYPE_DEPTH {
        return Err(BadValue("too deep"));
    }
    let next = depth.saturating_add(1);
    match (ty, doc) {
        (Type::Bool, CValue::Bool(b)) => Ok(Value::bool(*b)),
        (Type::Int, CValue::I64(i)) => Ok(Value::int(*i)),
        (Type::Int, v) => number(v).and_then(safe_int).map(Value::int).ok_or(BadValue("not an integer")),
        (Type::Decimal, v) => {
            let x = number(v).ok_or(BadValue("not a number"))?;
            match safe_int(x) {
                Some(i) => Value::dec(&i.to_string(), None).map_err(bad("not a decimal")),
                None => Value::real(x, None).map_err(bad("not a finite number")),
            }
        }
        (Type::Str, CValue::Str(s)) => Ok(Value::str(s)),
        (Type::Element(_), CValue::Str(s)) => Ok(Value::element(s)),
        (Type::Enum(set), CValue::Str(s)) if set.contains(s) => Ok(Value::enum_member(s)),
        (Type::Quantity(kind), v) => quantity(v, kind, schema, kinds, cat),
        (Type::List(item), CValue::Arr(xs)) => {
            let items = field(schema, "items");
            let out = xs.iter().map(|x| read(x, item, items, kinds, cat, next)).collect::<Result<Vec<_>, _>>()?;
            Value::list(out).map_err(bad("too deep"))
        }
        (Type::Record(r), CValue::Obj(m)) => {
            let props = field(schema, "properties");
            let mut out = BTreeMap::new();
            for (name, ft) in &r.fields {
                let Some(ft) = ft else { continue };
                let v = m.get(name).ok_or(BadValue("a typed field is missing"))?;
                out.insert(name.clone(), read(v, ft, field(props, name), kinds, cat, next)?);
            }
            Value::record(out).map_err(bad("too deep"))
        }
        _ => Err(BadValue("the document does not have the declared type")),
    }
}

fn quantity(
    doc: &CValue,
    kind: &Kind,
    schema: Option<&CValue>,
    kinds: &Kinds,
    cat: &dyn QuantityCatalogue,
) -> Result<Value, BadValue> {
    let Kind::Named(name) = kind else { return Err(BadValue("a derived kind has no document")) };
    if let CValue::Obj(_) = doc {
        let lit = AuthoredLiteral::from_value(doc).map_err(bad("not a quantity literal"))?;
        if kinds.unit(lit.unit().as_str()) != Some(name.as_str()) {
            return Err(BadValue("a unit of another kind"));
        }
        let text = lit.value().as_str();
        if let Ok(v) = Value::dec(text.strip_prefix('+').unwrap_or(text), Some(lit.unit().as_str())) {
            return Ok(v);
        }
        // More digits or a wider exponent than an exact decimal holds: one rounding into SI.
        let si = normalise(&lit, name, cat).map_err(bad("quantity out of range"))?.si();
        return Value::real(si, Some(kind.clone())).map_err(bad("quantity out of range"));
    }
    let x = number(doc).filter(|x| x.is_finite()).ok_or(BadValue("not a quantity"))?;
    let canonical = cat.kind(name).map(|k| k.canonical.as_str()).ok_or(BadValue("unknown kind"))?;
    let unit = match field(schema, "x-unit") {
        Some(CValue::Str(u)) => u.as_str(),
        _ => canonical,
    };
    let si = if unit == canonical {
        x
    } else {
        let lit = AuthoredLiteral::new(&shortest(x), unit).map_err(bad("quantity out of range"))?;
        normalise(&lit, name, cat).map_err(bad("quantity out of range"))?.si()
    };
    Value::real(si, Some(kind.clone())).map_err(bad("quantity out of range"))
}

/// The shortest decimal text that reads back to exactly `x`.
fn shortest(x: f64) -> String {
    format!("{x:e}")
}

/// The document `v` is sent as (module docs).
pub fn to_json(v: &Value, cat: &dyn QuantityCatalogue) -> Result<CValue, BadValue> {
    Ok(match v.v() {
        V::Bool(b) => CValue::Bool(*b),
        V::Int(i) => {
            if i.unsigned_abs() >= (1 << 53) {
                return Err(BadValue("an integer beyond 2^53 has no JSON number"));
            }
            CValue::Num(*i as f64)
        }
        V::Dec(d, None) => CValue::Num(d.text().parse().map_err(bad("not a decimal"))?),
        V::Dec(d, Some(u)) => literal(d.text(), u),
        V::Real(x, None) => CValue::Num(*x),
        V::Real(x, Some(Kind::Named(k))) => {
            let unit = cat.kind(k).map(|k| k.canonical.clone()).ok_or(BadValue("unknown kind"))?;
            literal(shortest(*x), &unit)
        }
        V::Real(_, Some(Kind::Derived(_))) => return Err(BadValue("a derived kind has no document")),
        V::Str(s) | V::Enum(s) | V::Element(s) => CValue::Str(s.clone()),
        V::List(xs) => CValue::Arr(xs.iter().map(|x| to_json(x, cat)).collect::<Result<_, _>>()?),
        V::Record(m) => {
            CValue::Obj(m.iter().map(|(k, x)| Ok((k.clone(), to_json(x, cat)?))).collect::<Result<_, BadValue>>()?)
        }
    })
}

fn literal(value: String, unit: &str) -> CValue {
    CValue::Obj(BTreeMap::from([
        ("unit".to_string(), CValue::Str(unit.to_string())),
        ("value".to_string(), CValue::Str(value)),
    ]))
}
