//! Whether the file of a run is of the part that the run was started for (decision D-125, 12).
//!
//! An AQDEF file can name the single piece (`K0014`) and the kind of part (`K1001`) [unverified: from memory of
//! the format], and other files have one name that may be either. So a name is held against the serial only if it
//! can be one: it is that of a piece; or an earlier run had its serial in the same place; or the project knows other
//! parts and none of this name. A kind of part that every piece shares says nothing, and a warning about it on
//! every run would hide the one that matters.

use crate::interop::records::named;
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_project::{Tree, Uuid};
use fid_run::RunRecord;
use std::collections::BTreeSet;

/// What the results in one stage say of their part.
#[derive(Default)]
pub(crate) struct Named {
    pub parts: BTreeSet<String>,
    /// The names of single pieces.
    pub pieces: BTreeSet<String>,
}

/// The names in `found` that are not `serial`, in a sentence.
fn others(found: &BTreeSet<String>, serial: &str, what: &str) -> Option<String> {
    let other: Vec<&str> = found.iter().map(|n| n.trim()).filter(|n| !n.is_empty() && *n != serial.trim()).collect();
    let first = other.first()?;
    if other.len() == 1 && first.eq_ignore_ascii_case(serial.trim()) {
        return Some(format!("The file writes the {what} as {first} and the run as {serial}: is it the same one?"));
    }
    let more = other.len().saturating_sub(1);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    let ask = "Find out whose values these are before you use them.";
    Some(format!("The file names the {what} {first}{more}, and the run was started for serial {serial}. {ask}"))
}

/// What the file of the run `record`, whose results are in `stage`, says against its serial.
pub(crate) fn other_part(
    tree: &Tree,
    view: &dyn StateView,
    stage: &Uuid,
    record: &RunRecord,
) -> Result<Option<String>, BusError> {
    let Some(serial) = record.serial() else { return Ok(None) };
    let own = named(tree, view, stage)?;
    if !own.pieces.is_empty() {
        return Ok(others(&own.pieces, serial, "piece"));
    }
    if own.parts.is_empty() {
        return Ok(None);
    }
    if record.serial_names() {
        return Ok(others(&own.parts, serial, "part"));
    }
    let mut known = BTreeSet::new();
    for other in tree.live_stages().iter().filter(|other| *other != stage) {
        known.extend(named(tree, view, other)?.parts);
    }
    let new: BTreeSet<String> = own.parts.difference(&known).cloned().collect();
    Ok(if known.is_empty() { None } else { others(&new, serial, "part") })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_compared_without_its_blanks_and_shown_if_only_its_case_differs() {
        let say = |names: &[&str]| others(&names.iter().map(|n| (*n).to_owned()).collect(), "SN-2", "piece");
        assert_eq!(say(&["SN-2 "]), None);
        assert_eq!(say(&[" "]), None);
        assert!(say(&["sn-2"]).unwrap().contains("as sn-2 and the run as SN-2"));
        assert!(say(&["SN-2", "SN-3", "SN-4"]).unwrap().contains("the piece SN-3 and 1 more, and the run"));
    }
}
