//! Shared status fields for the app export and suite composition.

use crate::Gap;
use fid_canon::CValue;

pub(super) fn object<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

pub(super) fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

pub(super) fn gap(g: &Gap) -> CValue {
    match g {
        Gap::Seed(seed) => object([("seed", text(seed))]),
        Gap::Text { text: value, node } => object([("text", text(value)), ("node", text(node))]),
    }
}
