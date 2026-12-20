//! The report/web namedviews.json boundary. Never interpret display names as markup.
use super::{digest, valid_id, validate_name, Error, NamedView, Payload};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue as V};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_VIEWS: usize = 10_000;

#[derive(Debug, Default)]
pub struct Imported {
    pub views: BTreeMap<Uuid, NamedView>,
    pub rejected: BTreeMap<Uuid, Error>,
}

pub fn write(views: &BTreeMap<Uuid, NamedView>) -> Result<Vec<u8>, Error> {
    if views.len() > MAX_VIEWS {
        return Err(Error::LimitExceeded);
    }
    let mut bytes = 0;
    let mut rows = Vec::new();
    for (id, view) in views {
        bytes += view.payload.len();
        if bytes > MAX_BYTES {
            return Err(Error::LimitExceeded);
        }
        if *id != view.id || !valid_id(*id) {
            return Err(Error::Malformed);
        }
        validate_name(&view.name)?;
        if digest(&view.payload) != view.digest {
            return Err(Error::DigestMismatch);
        }
        Payload::decode(&view.payload)?;
        let state = parse_with_limits(&view.payload, MAX_BYTES, 20).map_err(|_| Error::Malformed)?;
        rows.push(V::Obj(BTreeMap::from([
            ("id".into(), V::Str(id.to_string())),
            ("name".into(), V::Str(view.name.clone())),
            ("digest".into(), V::Str(view.digest.to_string())),
            ("state".into(), state),
        ])));
    }
    let root = V::Obj(BTreeMap::from([
        ("format".into(), V::Str("fid.namedviews".into())),
        ("version".into(), V::Num(1.0)),
        ("views".into(), V::Arr(rows)),
    ]));
    let out = to_canonical_bytes(&root).map_err(|_| Error::Malformed)?;
    if out.len() > MAX_BYTES {
        return Err(Error::LimitExceeded);
    }
    Ok(out)
}

pub fn read(bytes: &[u8]) -> Result<Imported, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::LimitExceeded);
    }
    let V::Obj(mut root) = parse_with_limits(bytes, MAX_BYTES, 24).map_err(|_| Error::Malformed)? else {
        return Err(Error::Malformed);
    };
    if root.len() != 3 || root.remove("format") != Some(V::Str("fid.namedviews".into())) {
        return Err(Error::Malformed);
    }
    if root.remove("version") != Some(V::Num(1.0)) {
        return Err(Error::UnsupportedVersion);
    }
    let Some(V::Arr(rows)) = root.remove("views") else {
        return Err(Error::Malformed);
    };
    if rows.len() > MAX_VIEWS {
        return Err(Error::LimitExceeded);
    }
    let mut result = Imported::default();
    for row in rows {
        let V::Obj(mut obj) = row else {
            return Err(Error::Malformed);
        };
        let (Some(V::Str(id)), Some(V::Str(name)), Some(V::Str(hash)), Some(state)) =
            (obj.remove("id"), obj.remove("name"), obj.remove("digest"), obj.remove("state"))
        else {
            return Err(Error::Malformed);
        };
        let id = Uuid::parse(&id).map_err(|_| Error::Malformed)?;
        if !valid_id(id) || !obj.is_empty() || result.views.contains_key(&id) || result.rejected.contains_key(&id) {
            return Err(Error::Malformed);
        }
        validate_name(&name)?;
        let hash = Digest::parse(&hash).map_err(|_| Error::Malformed)?;
        let payload = to_canonical_bytes(&state).map_err(|_| Error::Malformed)?;
        if digest(&payload) != hash {
            result.rejected.insert(id, Error::DigestMismatch);
            continue;
        }
        Payload::decode(&payload)?;
        result.views.insert(id, NamedView { id, name, digest: hash, payload, created: None, thumbnail: None });
    }
    Ok(result)
}
