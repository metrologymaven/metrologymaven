//! Whether a project cannot be read because a newer version of the program wrote in it
//! (`CORE.JRN.ENTRY` REQ-022).

use crate::compose::RECORD_STREAM;
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_canon::{parse_with_limits, MAX_DEPTH};
use fid_journal::verify::damage_beside_newer;
use fid_journal::{verify_header_value, EntryError, MAX_HEADER_BYTES};
use fid_store::Store;

/// What to say of `e`, which came up while the project in `store` was read. What a newer program wrote can
/// fail in many ways, as with an event that nobody knows here, before its header is looked at. Only such a
/// failure costs this second look, which reads each header once at most. If there is an entry of a newer
/// program, then the journal is checked up to it: what is damaged before it is named and not hidden by it.
pub(crate) fn or(store: &Store, e: BusError) -> BusError {
    if !matches!(e, BusError::Internal(..) | BusError::Precondition(PreconditionReason::False, _)) {
        return e;
    }
    about(store).unwrap_or(e)
}

/// What to say of the project in `store` if a newer version of the program wrote in it.
pub(crate) fn about(store: &Store) -> Option<BusError> {
    let newer = said(store)?;
    Some(match damage_beside_newer(store, RECORD_STREAM) {
        None => BusError::Precondition(PreconditionReason::False, Detail::new(&newer)),
        Some(both) => BusError::Internal(InternalReason::InvariantViolated, Detail::new(&both)),
    })
}

/// What to say of the last entry that a newer version of the program wrote, if there is one.
pub(crate) fn said(store: &Store) -> Option<String> {
    let found = store.read(|conn| {
        let mut st = conn.prepare("SELECT header FROM entries ORDER BY seq DESC")?;
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            // A cell that is no blob is damage, and not looked for here.
            let newer = row.get::<_, Vec<u8>>(0).ok().and_then(|bytes| of_header(&bytes));
            if newer.is_some() {
                return Ok(newer);
            }
        }
        Ok(None)
    });
    found.ok().flatten()
}

/// What to say of the entry with this header, if a newer version of the program wrote it.
pub(crate) fn of_header(bytes: &[u8]) -> Option<String> {
    let header = parse_with_limits(bytes, MAX_HEADER_BYTES, MAX_DEPTH).ok()?;
    match verify_header_value(&header) {
        Err(e @ EntryError::Newer(_)) => Some(e.to_string()),
        _ => None,
    }
}
