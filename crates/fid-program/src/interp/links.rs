//! Links from recorded element IDs to the steps that made them (decision D-080).
//!
//! A recorded step stores its arguments exactly as they were journaled, so a later step names an
//! element by the ID an earlier step gave it in the recording. A new run makes new elements with
//! new IDs. The program's `meta` may therefore hold
//!
//! ```text
//! "recorded_elements": {"<step_id>": {"field": "<result field>", "id": "<recorded ID>"}}
//! ```
//!
//! which says that the result field `field` of that step was `id` when the step was recorded.
//! After the step runs, every string equal to `id` in a **literal** argument of a later step is
//! sent as the value the field has now, at any nesting. Nothing else is replaced: not object
//! keys, not parts of strings, not expression arguments. In an exact replay the field has the
//! recorded value again, so the arguments are the recorded ones byte for byte. If a step ran more
//! than once, the latest value counts. A link whose step has not run leaves the recorded ID,
//! which names the recorded element itself.

use crate::fmt::{Opaque, Uuid7};
use fid_canon::CValue;
use std::collections::BTreeMap;

/// The `meta` key of the links.
pub const RECORDED_ELEMENTS: &str = "recorded_elements";
/// Most links of one program.
pub const MAX_LINKS: usize = crate::fmt::MAX_STEPS;

/// The result field a step's element comes back in, and the ID it had when recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub field: String,
    pub id: String,
}

/// The links of a program's `meta`; none when the key is absent. `Err` when it is malformed.
pub fn links(meta: &Opaque) -> Result<BTreeMap<Uuid7, Link>, &'static str> {
    const BAD: &str = "meta.recorded_elements is malformed";
    let Some(v) = meta.get(RECORDED_ELEMENTS) else { return Ok(BTreeMap::new()) };
    let CValue::Obj(m) = v else { return Err(BAD) };
    if m.len() > MAX_LINKS {
        return Err(BAD);
    }
    m.iter()
        .map(|(step, link)| {
            let step = Uuid7::parse(step).ok_or(BAD)?;
            match link {
                CValue::Obj(l) if l.len() == 2 => match (l.get("field"), l.get("id")) {
                    (Some(CValue::Str(field)), Some(CValue::Str(id))) if !id.is_empty() => {
                        Ok((step, Link { field: field.clone(), id: id.clone() }))
                    }
                    _ => Err(BAD),
                },
                _ => Err(BAD),
            }
        })
        .collect()
}

/// The `meta` value of `links`.
pub fn links_value(links: &BTreeMap<Uuid7, Link>) -> CValue {
    let one = |l: &Link| super::call::obj([("field", CValue::Str(l.field.clone())), ("id", CValue::Str(l.id.clone()))]);
    CValue::Obj(links.iter().map(|(s, l)| (s.to_string(), one(l))).collect())
}

/// `v` with every string that is a key of `now` replaced by its value (module docs).
pub fn relink(v: &CValue, now: &BTreeMap<String, String>) -> CValue {
    match v {
        CValue::Str(s) => CValue::Str(now.get(s).unwrap_or(s).clone()),
        CValue::Arr(xs) => CValue::Arr(xs.iter().map(|x| relink(x, now)).collect()),
        CValue::Obj(m) => CValue::Obj(m.iter().map(|(k, x)| (k.clone(), relink(x, now))).collect()),
        other => other.clone(),
    }
}
