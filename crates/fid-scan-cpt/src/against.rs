//! What speaks against relying on the value of a place (SCAN.CMP.CPT REQ-023), by the codes of
//! [`fid_scan_cmd::AGAINST`]. It is found from what is known of the data, for every value.
use super::eval::Item;
use fid_scan_cmd::AGAINST;

/// What is known of the data besides the place itself.
#[derive(Default)]
pub(crate) struct Before {
    /// The place could be followed through earlier steps.
    pub followed: bool,
    /// Earlier steps removed points or triangles.
    pub removed: bool,
    /// How well the scan is placed is in doubt.
    pub doubtful: bool,
    /// Nothing says which standard the point follows.
    pub no_spec: bool,
    pub no_uncertainty: bool,
}

/// The codes against `item`, in the order of [`AGAINST`].
pub(crate) fn of(item: &Item, b: &Before) -> Vec<String> {
    let a = item.told.around.as_ref();
    let [lower, upper] = item.limits;
    let within = |v: f64| (lower..=upper).contains(&v);
    let moved = item.displaced.metres;
    // The surface before earlier steps could give any value up to `moved` away.
    let crosses = |v: f64| {
        let touches = v - moved <= upper && v + moved >= lower;
        !moved.is_finite() || if within(v) { !within(v - moved) || !within(v + moved) } else { touches }
    };
    let found = [
        item.value.is_none(),
        a.is_some_and(|a| a.outside > 0),
        a.is_some_and(|a| a.unclear > 0),
        a.is_some_and(|a| a.no_answer > 0),
        a.is_some_and(|a| a.thin.is_some()),
        a.is_none(),
        b.removed && !b.followed,
        moved > 0. && item.value.is_some_and(|v| !b.followed || crosses(v)),
        b.doubtful,
        b.no_spec,
        b.no_uncertainty,
    ];
    AGAINST.iter().zip(found).filter(|(_, is)| *is).map(|((code, ..), _)| (*code).to_owned()).collect()
}
