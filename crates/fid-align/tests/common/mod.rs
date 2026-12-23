use fid_canon::{parse, to_canonical_bytes, CValue as V};

/// `event` without the name of the alignment and the doubts about the fit, which is all that it has more than one of an
/// earlier version.
pub fn unnamed(event: &[u8]) -> Vec<u8> {
    let V::Obj(mut o) = parse(event).unwrap() else { panic!() };
    assert!(matches!(o.remove("name"), Some(V::Str(_))));
    o.remove("doubts");
    to_canonical_bytes(&V::Obj(o)).unwrap()
}
