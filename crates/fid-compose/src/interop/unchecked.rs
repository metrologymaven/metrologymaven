//! Values that an earlier version of this program imported without comparing their unit with the headings of the
//! table. Their limits can be in another unit, and only the file can tell: the result does not name the headings.

use super::*;
use fid_io_reg::env::import::ImportEvent;
use fid_io_res::csv::units::metres;
use fid_io_res::exchange::UNITS_COMPARED_SINCE;

/// One imported value.
pub(crate) struct Value {
    pub element: Uuid,
    /// The digest of the record of its file.
    pub file: fid_types::Digest,
    pub unit: Option<String>,
    pub has_limits: bool,
}

/// The places in `values` of those that are doubtful: lengths with limits, from such an import, in another unit than
/// most lengths of their file or of all files.
pub(crate) fn unchecked(view: &dyn StateView, values: &[Value]) -> Result<BTreeSet<usize>, BusError> {
    let old = imported_before(view)?;
    if old.is_empty() {
        return Ok(BTreeSet::new());
    }
    Ok(doubtful(values, &old))
}

fn doubtful(values: &[Value], old: &BTreeSet<Uuid>) -> BTreeSet<usize> {
    let sizes: Vec<Option<u64>> = values.iter().map(|v| Some(metres(v.unit.as_deref()?)?.to_bits())).collect();
    let mut all: BTreeMap<u64, usize> = BTreeMap::new();
    let mut files: BTreeMap<fid_types::Digest, BTreeMap<u64, usize>> = BTreeMap::new();
    for (value, size) in values.iter().zip(&sizes) {
        if let Some(size) = size {
            *all.entry(*size).or_default() += 1;
            *files.entry(value.file).or_default().entry(*size).or_default() += 1;
        }
    }
    // Of two that are equally frequent neither is the usual one.
    let most = |counts: &BTreeMap<u64, usize>| {
        let (size, n) = counts.iter().max_by_key(|(_, n)| **n)?;
        (counts.values().filter(|other| *other == n).count() == 1).then_some(*size)
    };
    let of_all = most(&all);
    let is_usual =
        |value: &Value, size: u64| of_all == Some(size) && files.get(&value.file).and_then(most) == Some(size);
    let rows = values.iter().zip(sizes).enumerate();
    let doubts = rows.filter(|(_, (v, size))| {
        v.has_limits && old.contains(&v.element) && size.is_some_and(|size| !is_usual(v, size))
    });
    doubts.map(|(i, _)| i).collect()
}

/// The elements of the tables whose limits are in the unit of each row, by their column of units alone.
pub(crate) fn limits_by_row(view: &dyn StateView) -> Result<BTreeSet<Uuid>, BusError> {
    let by_row = |provenance: &CValue| -> Option<bool> {
        let declared = fields(provenance).ok()?.get("declared")?;
        Some(fields(declared).ok()?.contains_key(fid_io_res::exchange::LIMITS_BY_ROW))
    };
    tables(view, |provenance| by_row(provenance) == Some(true))
}

/// The elements that such a version brought.
fn imported_before(view: &dyn StateView) -> Result<BTreeSet<Uuid>, BusError> {
    let version = |provenance: &CValue| fields(provenance).ok()?.get("reader_version").cloned();
    tables(view, |provenance| !compares_units(version(provenance).as_ref()))
}

/// The elements of the imported tables whose provenance is one `of` these.
fn tables(view: &dyn StateView, of: impl Fn(&CValue) -> bool) -> Result<BTreeSet<Uuid>, BusError> {
    let mut out = BTreeSet::new();
    for (_, event) in view.project_events() {
        if event.type_id().as_str() != fid_io_res::csv::r#in::COMMAND {
            continue;
        }
        let Obj(body) = event.body() else { return Err(failure("an import without a record")) };
        let event = ImportEvent::from_value(get(body, "record")?).map_err(bad)?;
        if of(&event.provenance) {
            out.extend(event.entities);
        }
    }
    Ok(out)
}

fn compares_units(reader_version: Option<&CValue>) -> bool {
    matches!(reader_version, Some(Str(v)) if v.parse::<u32>().is_ok_and(|v| v >= UNITS_COMPARED_SINCE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_import_knows_whether_it_compared_units() {
        let version = |v: &str| compares_units(Some(&Str(v.to_owned())));
        assert_eq!(["1", "2", "3", "4", "10", "x", ""].map(version), [false, false, false, true, true, false, false]);
        assert!(!compares_units(None));
    }

    #[test]
    fn a_length_in_an_unusual_unit_is_doubtful() {
        let value = |element: u128, file: &str, unit: &str, has_limits| Value {
            element: Uuid::from_u128(element),
            file: fid_types::Digest::from_bytes(fid_canon::digest_bytes(file.as_bytes()).0),
            unit: Some(unit.to_owned()),
            has_limits,
        };
        let values = [
            value(1, "a", "mm", true),
            value(2, "a", "MM", true),
            value(3, "a", "dm", true),
            value(4, "a", "deg", true),
            value(5, "a", "km", false),
            // The usual unit of its file, and not that of the others.
            value(6, "b", "in", true),
            // From a version that compared it.
            value(7, "a", "cm", true),
        ];
        let old = (1..7).map(Uuid::from_u128).collect();
        assert_eq!(doubtful(&values, &old), BTreeSet::from([2, 5]));
        let two = [value(1, "a", "mm", true), value(2, "a", "in", true)];
        assert_eq!(doubtful(&two, &old), BTreeSet::from([0, 1]));
    }
}
