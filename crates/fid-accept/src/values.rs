//! Canonical field access shared by the acceptance commands.
use fid_canon::CValue as V;
use fid_types::Digest;
use std::collections::BTreeMap;
pub type Fields = BTreeMap<String, V>;
pub fn obj<const N: usize>(pairs: [(&str, V); N]) -> V {
    V::Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
pub fn s(value: &str) -> V {
    V::Str(value.into())
}
pub fn fields(v: &V) -> Option<&Fields> {
    if let V::Obj(o) = v {
        Some(o)
    } else {
        None
    }
}
pub fn text(v: &V) -> Option<&str> {
    if let V::Str(s) = v {
        Some(s)
    } else {
        None
    }
}
pub fn number(v: &V) -> Option<f64> {
    if let V::Num(n) = v {
        n.is_finite().then_some(*n)
    } else {
        None
    }
}
pub fn array(v: &V) -> Option<&[V]> {
    if let V::Arr(a) = v {
        Some(a)
    } else {
        None
    }
}
pub fn digest(v: &V) -> Option<Digest> {
    Some(Digest::from_bytes(fid_canon::digest(v).ok()?.0))
}
pub fn signed_value(v: V) -> Option<V> {
    let hash = digest(&v)?;
    let V::Obj(mut o) = v else { return None };
    o.insert("digest".into(), s(hash.as_str()));
    Some(V::Obj(o))
}
