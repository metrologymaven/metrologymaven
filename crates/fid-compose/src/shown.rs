//! What `project.show_value@1` says beside a value (`CORE.PRJ.TREE.VALUE`): the file and the row of an
//! imported one, and the scale of the frame that its coordinates are in.

use std::sync::Arc;

use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{EntityId, StateView};
use fid_canon::{to_canonical_bytes, CValue};
use fid_geo_cmd::geometry::bus::GeometryHost;
use fid_project::Uuid;
use fid_project_cmd::value::Beside;

use crate::compose::invariant;
use crate::interop::IMPORT_RECORD;

/// The largest imported value that is shown: a reply is at most 1 MiB, and it has more in it.
const MAX_SHOWN_BYTES: usize = 900 * 1024;

pub(crate) struct Origin(pub(crate) Arc<dyn GeometryHost>);

fn at<'v>(v: &'v CValue, path: &[&str]) -> Option<&'v CValue> {
    path.iter().try_fold(v, |v, key| if let CValue::Obj(o) = v { o.get(*key) } else { None })
}

impl Origin {
    /// The factor to metres for a value in a frame. An outdated value may have been made when the
    /// frame had another scale, so today's one says nothing about it.
    fn scale(&self, view: &dyn StateView, value: &CValue, state: &str) -> Result<Option<CValue>, BusError> {
        let Some(CValue::Str(frame)) = at(value, &["frame"]) else { return Ok(None) };
        let frame = Uuid::parse(frame).map_err(|_| invariant("the frame of a value is not an ID"))?;
        if frame == Uuid::NIL {
            return Ok(None);
        }
        if state != "current" {
            return Ok(Some(CValue::Null));
        }
        let metres = fid_geo_cmd::document::metres_per_unit(&*self.0.snapshot(view)?, &frame)?;
        if metres == 1.0 {
            return Ok(None);
        }
        let digits = to_canonical_bytes(&CValue::Num(metres)).map_err(|e| invariant(e.code()))?;
        Ok(Some(CValue::Str(String::from_utf8_lossy(&digits).into_owned())))
    }
}

/// The file that `element` was imported from; `None` for one that was not.
fn source(view: &dyn StateView, element: &CValue, value: &CValue) -> Result<Option<CValue>, BusError> {
    let Some(CValue::Str(digest)) = at(element, &["meta", "provenance", "provenance_sha256"]) else { return Ok(None) };
    let Some(record) = view.entity(&EntityId::new(digest)?).filter(|e| e.kind == IMPORT_RECORD) else {
        return Ok(None);
    };
    let bytes = to_canonical_bytes(value).map_err(|e| invariant(e.code()))?.len();
    if bytes > MAX_SHOWN_BYTES {
        let m = format!("the value has {bytes} bytes; at most {MAX_SHOWN_BYTES} are shown. The project holds it whole");
        return Err(BusError::Precondition(PreconditionReason::False, Detail::new(&m)));
    }
    let part = |key: &str| at(record.body, &["provenance", key]).cloned().unwrap_or(CValue::Null);
    let file = match part("source_name") {
        CValue::Str(name) => {
            CValue::Obj([("text".to_string(), CValue::Str(name)), ("untrusted".to_string(), CValue::Bool(true))].into())
        }
        _ => CValue::Null,
    };
    let mut out = vec![("file", file), ("format", part("format")), ("sha256", part("sha256"))];
    let sheet = matches!(at(record.body, &["provenance", "source_name"]), Some(CValue::Str(n)) if n.to_lowercase().ends_with(".xlsx"));
    out.extend(place(value, sheet));
    Ok(Some(CValue::Obj(out.into_iter().map(|(k, v)| (k.to_string(), v)).collect())))
}

/// Where in the file a result stands: its row in a sheet or its line in a text file, if the import kept
/// it, else which reading it was. A quoted field can hold a line break, so a line is no row.
/// `source_row` counts what was taken from the file, so it is no row when some rows were left out.
fn place(value: &CValue, sheet: bool) -> Option<(&'static str, CValue)> {
    let count = |key: &str| match at(value, &[key]) {
        Some(CValue::U64(n)) => Some(*n),
        Some(CValue::Str(n)) => n.parse().ok(),
        Some(CValue::Num(n)) if *n >= 0.0 && n.fract() == 0.0 => Some(*n as u64),
        _ => None,
    };
    let place = if sheet { "row" } else { "line" };
    let row = count("source_line").map(|n| (place, CValue::Num(n as f64)));
    row.or_else(|| count("source_row").map(|n| ("reading", CValue::Num(n.saturating_add(1) as f64))))
}

impl Beside for Origin {
    fn of(
        &self,
        view: &dyn StateView,
        element: &CValue,
        value: &CValue,
        state: &str,
    ) -> Result<Vec<(&'static str, CValue)>, BusError> {
        if at(value, &["kind"]) == Some(&CValue::Str("mesh".to_string())) {
            let m = "the value is how a mesh was placed in a frame, not a document; a mesh cannot be shown here";
            return Err(BusError::Precondition(PreconditionReason::False, Detail::new(m)));
        }
        let scale = self.scale(view, value, state)?.map(|m| ("metres_per_unit", m));
        let source = source(view, element, value)?.map(|s| ("source", s));
        Ok(scale.into_iter().chain(source).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_is_not_called_a_row() {
        let of = |members: &[(&str, CValue)], sheet: bool| {
            place(&CValue::Obj(members.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect()), sheet)
        };
        let (second, seventh) = (CValue::Str("1".into()), CValue::U64(7));
        assert_eq!(of(&[("source_row", second.clone())], true), Some(("reading", CValue::Num(2.0))));
        let both = [("source_row", second), ("source_line", seventh)];
        assert_eq!(of(&both, true), Some(("row", CValue::Num(7.0))));
        assert_eq!(of(&both, false), Some(("line", CValue::Num(7.0))));
        assert_eq!(of(&[("source_line", CValue::Str("x".into()))], true), None);
        assert_eq!(of(&[], false), None);
    }
}
