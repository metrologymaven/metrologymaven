//! Mapping admitted project exports. Mapping operates on records selected by a profile.
//! Readers retain responsibility for file syntax and IO limits.

use fid_canon::CValue;
use std::collections::BTreeMap;

pub mod align;
pub mod char;
pub mod maprep;
pub mod profile;
pub mod xid;

pub(crate) type Object = BTreeMap<String, CValue>;

pub(crate) fn object(v: &CValue) -> Option<&Object> {
    if let CValue::Obj(o) = v {
        Some(o)
    } else {
        None
    }
}

pub(crate) fn text<'a>(o: &'a Object, key: &str) -> Option<&'a str> {
    match o.get(key)? {
        CValue::Str(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}
