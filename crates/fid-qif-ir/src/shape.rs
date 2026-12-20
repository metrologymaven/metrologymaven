//! Shared projection and lexical constraints for the generated model and XML validator.
use super::*;
use std::cmp::Ordering;
pub const XSD: &str = "http://www.w3.org/2001/XMLSchema";
pub const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
pub const DECIMAL: &str = r"^[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)$";
pub const FLOAT: &str = r"^([+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)([eE][+-]?[0-9]+)?|INF|-INF|NaN)$";
pub const INTEGER: &str = r"^[+-]?[0-9]+$";
pub fn pattern(name: &str) -> Option<&'static str> {
    match name {
        "decimal" => Some(DECIMAL),
        "double" | "float" => Some(FLOAT),
        "integer" | "positiveInteger" | "negativeInteger" | "nonNegativeInteger" | "nonPositiveInteger" | "long"
        | "unsignedLong" => Some(INTEGER),
        _ => None,
    }
}
pub fn json_integer(name: &str) -> bool {
    matches!(name, "int" | "unsignedInt" | "short" | "unsignedShort" | "byte" | "unsignedByte")
}
pub fn ty<'a>(ir: &'a SchemaIr, name: &IrQName) -> Option<&'a TypeDef> {
    ir.types.get(&name.canonical_key())
}
pub fn primitive<'a>(ir: &'a SchemaIr, mut name: &'a IrQName) -> &'a str {
    for _ in 0..64 {
        let Some(t) = ty(ir, name) else { break };
        let Some(base) = t.simple_base.as_ref().or(t.base.as_ref()) else { break };
        name = base;
    }
    &name.local
}
pub fn derives(ir: &SchemaIr, actual: &IrQName, expected: &IrQName) -> bool {
    let mut name = actual;
    for _ in 0..64 {
        if name == expected {
            return true;
        }
        let Some(base) = ty(ir, name).and_then(|t| t.base.as_ref().or(t.simple_base.as_ref())) else { break };
        name = base;
    }
    false
}
pub fn substitute(ir: &SchemaIr, head: &IrQName, member: &IrQName) -> bool {
    head == member || ir.substitution.get(&head.canonical_key()).is_some_and(|ms| ms.contains(member))
}
#[derive(Clone, Debug)]
pub struct Child {
    pub name: IrQName,
    pub ty: IrQName,
    pub ordered: bool,
    pub repeated: bool,
    pub required: bool,
    pub substitution: bool,
    pub fixed: Option<String>,
}
#[derive(Default, Debug)]
pub struct Shape {
    pub children: Vec<Child>,
    pub extension: bool,
}
impl Shape {
    pub fn new(ir: &SchemaIr, t: &TypeDef) -> Self {
        let mut out = Self::default();
        out.walk(ir, &t.particles, false, false, true);
        out
    }
    fn walk(&mut self, ir: &SchemaIr, particles: &[IrParticle], ordered: bool, repeated: bool, required: bool) {
        use IrParticle::*;
        for p in particles {
            match p {
                Sequence { occurs, items } | All { occurs, items } | Choice { occurs, items } => {
                    let choice = matches!(p, Choice { .. });
                    self.walk(
                        ir,
                        items,
                        ordered || choice && (repeated || occurs.is_repeated()),
                        repeated || occurs.is_repeated(),
                        required && occurs.min > 0 && !choice,
                    )
                }
                Element { name, ty, occurs, fixed, .. } => self.children.push(Child {
                    name: name.clone(),
                    ty: ty.clone(),
                    ordered,
                    repeated: repeated || occurs.is_repeated(),
                    required: required && occurs.min > 0,
                    substitution: false,
                    fixed: fixed.clone(),
                }),
                ElementRef { target, occurs } => {
                    let members = ir.substitution.get(&target.canonical_key());
                    for name in std::iter::once(target).chain(members.into_iter().flatten()) {
                        if let Some(e) = ir.elements.get(&name.canonical_key()).filter(|e| e.instantiable) {
                            self.children.push(Child {
                                name: name.clone(),
                                ty: e.ty.clone(),
                                ordered: ordered || members.is_some() && (repeated || occurs.is_repeated()),
                                repeated: repeated || occurs.is_repeated(),
                                required: required && occurs.min > 0 && members.is_none(),
                                substitution: name != target,
                                fixed: e.fixed.clone(),
                            });
                        }
                    }
                }
                Any { .. } => self.extension = true,
            }
        }
    }
}
fn lexical_cmp(a: &str, b: &str) -> Option<Ordering> {
    // Compare finite decimal mantissas by adjusted exponent then zero-extended digits.
    fn split(v: &str) -> Option<(bool, i64, String)> {
        let (mantissa, exponent) = v.split_once(['e', 'E']).unwrap_or((v, "0"));
        let e = exponent.parse::<i64>().ok()?;
        let text = mantissa.strip_prefix(['+', '-']).unwrap_or(mantissa);
        let (l, r) = text.split_once('.').unwrap_or((text, ""));
        if l.is_empty() && r.is_empty() || !l.bytes().chain(r.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let all = format!("{l}{r}");
        let digits = all.trim_start_matches('0');
        if digits.is_empty() {
            return Some((false, i64::MIN, String::new()));
        }
        Some((
            v.starts_with('-'),
            e.checked_add(digits.len() as i64 - r.len() as i64)?,
            digits.trim_end_matches('0').into(),
        ))
    }
    let (na, ea, da) = split(a)?;
    let (nb, eb, db) = split(b)?;
    if na != nb {
        return Some(nb.cmp(&na));
    }
    let cmp = ea.cmp(&eb).then(da.cmp(&db));
    Some(if na { cmp.reverse() } else { cmp })
}
fn matches(re: &str, value: &str) -> bool {
    regex::RegexBuilder::new(re).size_limit(1 << 20).build().is_ok_and(|r| r.is_match(value))
}
fn builtin(name: &str, v: &str) -> bool {
    match name {
        "boolean" => matches!(v, "true" | "false" | "1" | "0"),
        "int" => v.parse::<i32>().is_ok(),
        "unsignedInt" => v.parse::<u32>().is_ok(),
        "short" => v.parse::<i16>().is_ok(),
        "unsignedShort" => v.parse::<u16>().is_ok(),
        "byte" => v.parse::<i8>().is_ok(),
        "unsignedByte" => v.parse::<u8>().is_ok(),
        "long" => v.parse::<i64>().is_ok(),
        "unsignedLong" => v.parse::<u64>().is_ok(),
        "positiveInteger" | "negativeInteger" | "nonPositiveInteger" | "nonNegativeInteger" => {
            matches(INTEGER, v)
                && lexical_cmp(v, "0").is_some_and(|o| match name {
                    "positiveInteger" => o.is_gt(),
                    "negativeInteger" => o.is_lt(),
                    "nonPositiveInteger" => !o.is_gt(),
                    _ => !o.is_lt(),
                })
        }
        "base64Binary" => {
            let t: String = v.split_ascii_whitespace().collect();
            t.len() % 4 == 0
                && t.trim_end_matches('=').bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
                && t.len() - t.trim_end_matches('=').len() <= 2
        }
        "hexBinary" => v.len() % 2 == 0 && v.bytes().all(|b| b.is_ascii_hexdigit()),
        "NMTOKEN" => !v.is_empty() && !v.contains(char::is_whitespace),
        _ => pattern(name).is_none_or(|p| matches(p, v)),
    }
}
pub fn facet(ir: &SchemaIr, name: &IrQName, value: &str) -> Result<(), &'static str> {
    checked(ir, name, value, 0)
}
fn checked(ir: &SchemaIr, name: &IrQName, value: &str, depth: u8) -> Result<(), &'static str> {
    if depth > 32 {
        return Err("base_depth");
    }
    let base = primitive(ir, name);
    let value = if base == "string" { value } else { value.trim_matches([' ', '\t', '\n', '\r']) };
    let Some(t) = ty(ir, name) else { return if builtin(base, value) { Ok(()) } else { Err("lexical") } };
    let mut length = value.chars().count() as u64;
    if let Some(item) = &t.item_type {
        length = 0;
        for part in value.split_ascii_whitespace() {
            checked(ir, item, part, depth + 1)?;
            length += 1
        }
    } else if !t.member_types.is_empty() {
        if !t.member_types.iter().any(|m| checked(ir, m, value, depth + 1).is_ok()) {
            return Err("union");
        }
    } else if let Some(parent) = t.simple_base.as_ref().or(t.base.as_ref()) {
        checked(ir, parent, value, depth + 1)?;
        if ty(ir, parent).is_some_and(|b| b.kind == TypeKind::List) {
            length = value.split_ascii_whitespace().count() as u64
        }
    }
    let mut enumeration = false;
    let mut accepted = false;
    for f in &t.facets {
        use IrFacet::*;
        match f {
            Enumeration(v) => {
                enumeration = true;
                accepted |= v == value
            }
            Pattern(p) if !matches(&format!("^({p})$"), value) => return Err("pattern"),
            Length(n) if length != *n => return Err("length"),
            MinLength(n) if length < *n => return Err("minLength"),
            MaxLength(n) if length > *n => return Err("maxLength"),
            MinInclusive(n) if !lexical_cmp(value, n).is_some_and(|o| !o.is_lt()) => return Err("minInclusive"),
            MinExclusive(n) if !lexical_cmp(value, n).is_some_and(Ordering::is_gt) => return Err("minExclusive"),
            MaxInclusive(n) if !lexical_cmp(value, n).is_some_and(|o| !o.is_gt()) => return Err("maxInclusive"),
            MaxExclusive(n) if !lexical_cmp(value, n).is_some_and(Ordering::is_lt) => return Err("maxExclusive"),
            FractionDigits(n)
                if value.split_once('.').is_some_and(|(_, r)| r.trim_end_matches('0').len() as u64 > *n) =>
            {
                return Err("fractionDigits")
            }
            TotalDigits(n)
                if value.trim_start_matches(['+', '-', '0']).bytes().filter(u8::is_ascii_digit).count() as u64 > *n =>
            {
                return Err("totalDigits")
            }
            _ => {}
        }
    }
    if enumeration && !accepted {
        return Err("enumeration");
    }
    Ok(())
}
