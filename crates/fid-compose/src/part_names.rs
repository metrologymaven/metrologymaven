//! Whether the file of a run is of the part that the run was started for (decision D-125, 12).
//!
//! An AQDEF file can name the single piece (`K0014`) and the kind of part (`K1001`) [unverified: from memory of
//! the format], and other files have one name that may be either. The name of a piece is held against the serial.
//! Another name is the kind of part if earlier runs of the program had it for other serials, and then every run has
//! to have it: a file of another kind means another part or the wrong program. It is held against the serial only if
//! an earlier run had its serial there, or if the project knows other parts and none of this name. A warning about
//! the kind of part on every run would hide the one that matters.
//!
//! A file can also have no name of a part. If it has none of the characteristics that the project has values of, it
//! is the file of another part, or of another measurement of it.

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

/// The first of `names`, short enough for a sentence, with how many more there are.
fn some(names: &BTreeSet<String>) -> String {
    let first: String = names.iter().next().map(|n| n.trim().chars().take(80).collect()).unwrap_or_default();
    match names.len() {
        0 | 1 => first,
        n => format!("{first} and {} more", n.saturating_sub(1)),
    }
}

/// What the file of the run `record`, whose results are in `stage`, says against its serial and against the part
/// that the program was made for.
pub(crate) fn other_part(
    tree: &Tree,
    view: &dyn StateView,
    stage: &Uuid,
    record: &RunRecord,
) -> Result<Option<String>, BusError> {
    let own = named(tree, view, stage)?;
    let known = || -> Result<BTreeSet<String>, BusError> {
        let mut known = BTreeSet::new();
        for other in tree.live_stages().iter().filter(|other| *other != stage) {
            known.extend(named(tree, view, other)?.parts);
        }
        Ok(known)
    };
    if let Some(serial) = record.serial() {
        if let Some(against) = others(&own.pieces, serial, "piece") {
            return Ok(Some(against));
        }
    }
    if let Some(against) = kind(&own, record, &known)? {
        return Ok(Some(against));
    }
    characteristics(tree, view, stage)
}

/// What the names of parts in `own` say.
fn kind(
    own: &Named,
    record: &RunRecord,
    known: &dyn Fn() -> Result<BTreeSet<String>, BusError>,
) -> Result<Option<String>, BusError> {
    let before = record.names_before();
    if own.parts.is_empty() {
        return Ok(None);
    }
    let new: BTreeSet<String> = own.parts.difference(&before.seen).cloned().collect();
    let serial = record.serial().filter(|_| own.pieces.is_empty());
    if let Some(against) = serial.filter(|_| before.serials).and_then(|s| others(&new, s, "part")) {
        return Ok(Some(against));
    }
    let is_serial = |name: &String| record.serial().is_some_and(|s| s.trim() == name.trim());
    if own.parts.iter().any(is_serial) || !own.parts.is_disjoint(&before.usual) {
        return Ok(None);
    }
    if !before.usual.is_empty() {
        let (is, was) = (some(&own.parts), some(&before.usual));
        let ask = "Is it the right file, and the right program for this part?";
        return Ok(Some(format!("The file names the part {is}, and the runs of this program before had {was}. {ask}")));
    }
    let known = known()?;
    let new = new.difference(&known).cloned().collect();
    Ok(serial.filter(|_| !known.is_empty()).and_then(|s| others(&new, s, "part")))
}

/// Whether the run has values, and none of a characteristic that the project has values of elsewhere.
fn characteristics(tree: &Tree, view: &dyn StateView, stage: &Uuid) -> Result<Option<String>, BusError> {
    let of = |stage: &Uuid| -> Result<BTreeSet<String>, BusError> {
        let rows = crate::interop::records::measured(tree, view, stage)?;
        Ok(rows.into_iter().map(|row| row.characteristic).filter(|name| !name.is_empty()).collect())
    };
    let own = of(stage)?;
    if own.is_empty() {
        return Ok(None);
    }
    let mut known = BTreeSet::new();
    for other in tree.live_stages().iter().filter(|other| *other != stage) {
        known.extend(of(other)?);
    }
    if known.is_empty() || !known.is_disjoint(&own) {
        return Ok(None);
    }
    let (is, was) = (some(&own), some(&known));
    let ask = "Is it the file of this part?";
    Ok(Some(format!("The file has the characteristic {is}, and none that the project knows, such as {was}. {ask}")))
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
