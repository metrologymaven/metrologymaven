//! What speaks against calling a place good (SCAN.CMP.CPT REQ-023). It is collected from what was found, for
//! every value and with or without a rule, so that a value within the limits never stands alone.
use super::eval::{too_few, Item, HELP_FAR, HELP_GAP, HELP_SHAPE, HELP_SIDE, HELP_SWAPPED, HELP_WHOLE};
use super::*;

/// What is found at a place but is no reason of a record, in the style of `fid_types::REASONS`.
const FOUND: [(&str, &str); 5] = [
    ("gap_beside", "the measured points of this face have a gap beside the place"),
    ("no_match", "nothing was measured at the place that the value can be taken from"),
    ("no_governing_spec", "no standard is named that says how the value has to be measured"),
    ("nothing_at_place", "no point of this face was measured right at the place"),
    ("surroundings_not_checked", "the measured points around the place were not looked at"),
];
fn means(code: &str) -> &'static str {
    let own = FOUND.iter().find(|(c, _)| *c == code).map(|(_, text)| *text);
    own.or_else(|| fid_types::reason_text(code)).unwrap_or(fid_types::UNKNOWN_REASON)
}

/// One piece of evidence: a reason of a record or of [`FOUND`] and what a user can do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Against {
    pub reason: &'static str,
    pub help: Option<&'static str>,
}

/// What is known of the data besides the place itself.
#[derive(Default)]
pub(crate) struct Before {
    /// There is no value.
    pub nothing: bool,
    /// The place could be followed through earlier steps and looked at.
    pub followed: bool,
    /// Earlier steps removed points or triangles.
    pub removed: bool,
    /// How well the scans are placed is in doubt.
    pub doubtful: bool,
    /// Nothing says which standard the point follows.
    pub no_spec: bool,
    /// No uncertainty was evaluated.
    pub no_uncertainty: bool,
}

fn help(item: &Item, reason: &str, followed: bool) -> Option<&'static str> {
    match reason {
        "points_not_checked" => Some(HELP_WHOLE),
        "shape_changed" if followed => Some(HELP_SHAPE),
        "shape_changed" => Some(HELP_WHOLE),
        "nothing_at_place" | "gap_beside" => Some(HELP_GAP),
        "side_not_measured" => Some(HELP_SIDE),
        "points_swapped" => Some(HELP_SWAPPED),
        "points_outside_tolerance" => {
            let worst = item.outside.as_ref().and_then(|o| o.worst.first());
            worst.filter(|w| w.2.abs() > item.radius).map(|_| HELP_FAR)
        }
        _ => None,
    }
}

/// `item.against` with what the decision rules say as well, each reason once.
pub(crate) fn with(item: &Item, reasons: [Option<&'static str>; 2], followed: bool) -> Vec<Against> {
    let mut all = item.against.clone();
    for reason in reasons.into_iter().flatten() {
        if !all.iter().any(|a| a.reason == reason) {
            all.push(Against { reason, help: help(item, reason, followed) });
        }
    }
    all
}

/// Everything against `item`, what was measured at the place first.
pub(crate) fn of(item: &Item, b: &Before) -> Vec<Against> {
    let o = item.outside.as_ref();
    let [lower, upper] = item.limits;
    let moved = item.displaced.metres;
    // The surface before earlier steps could give any value up to `moved` away.
    let crosses = |v: f64| {
        let within = |v: f64| (lower..=upper).contains(&v);
        let touches = v - moved <= upper && v + moved >= lower;
        !moved.is_finite() || if within(v) { !within(v - moved) || !within(v + moved) } else { touches }
    };
    // Beside a value outside the limits they are what is to be expected, and `points_outside` has them.
    let inside = item.value.is_some_and(|v| (lower..=upper).contains(&v));
    let left_out = item.left_out.as_ref();
    let found = [
        ("no_match", b.nothing),
        ("nothing_at_place", o.is_some_and(|o| o.nothing_here)),
        ("gap_beside", o.is_some_and(|o| o.gap)),
        ("points_outside_tolerance", inside && o.is_some_and(|o| o.count > 0)),
        ("side_not_measured", o.is_some_and(|o| o.side_guessed)),
        ("points_swapped", o.is_some_and(|o| o.swapped > 0)),
        ("too_few_points_left", left_out.is_some_and(too_few)),
        ("exclusion_not_accepted", left_out.is_some_and(|l| l.by != Principal::Human)),
        ("surroundings_not_checked", o.is_none()),
        ("points_not_checked", b.removed && !b.followed),
        ("shape_changed", !b.nothing && moved > 0. && (!b.followed || item.value.is_some_and(crosses))),
        ("doubtful_registration", b.doubtful),
        ("no_governing_spec", b.no_spec),
        ("u_missing", b.no_uncertainty),
    ];
    let found = found.into_iter().filter(|(_, is)| *is);
    found.map(|(reason, _)| Against { reason, help: help(item, reason, b.followed) }).collect()
}

/// The list as a result shows it: every code with its sentence.
pub(crate) fn list(all: &[Against]) -> CValue {
    let row = |a: &Against| {
        obj([("help", a.help.map_or(CValue::Null, text)), ("means", text(means(a.reason))), ("reason", text(a.reason))])
    };
    CValue::Arr(all.iter().map(row).collect())
}
