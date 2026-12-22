//! What the two numbers of a tolerance are: the limits of the size itself, or the allowed deviations from its
//! nominal. No source that the project may cite says it, and files of both kinds exist.
//!
//! It is one property of a kind of tolerance in a file, and all results of that kind decide it together, with
//! their INTOL and OUTOL. A bad part can be anywhere, so that a single value is far off says nothing. If the
//! results fit no reading, the file is refused; if they fit both, the caller is asked.

use super::{flag, limits, refused, rounding, shown, Sizes};
use crate::exchange::Result;
use fid_io_dmis::gdef::{TolCategory, TolFlag};
use fid_io_dmis::out::TolRow;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// Results that a refusal shows.
const SHOWN: usize = 3;

/// What the two numbers of the tolerances of sizes, distances, angles and coordinates are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limits {
    Sizes,
    Deviations,
}

impl Limits {
    pub const NAMES: [&'static str; 2] = ["sizes", "deviations"];

    pub fn parse(name: &str) -> Option<Limits> {
        match name {
            "sizes" => Some(Limits::Sizes),
            "deviations" => Some(Limits::Deviations),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Limits::Sizes => "sizes",
            Limits::Deviations => "deviations",
        }
    }
}

type Row<'a> = (&'a TolRow, Cow<'a, str>);

/// How one result fits the two readings.
struct Fit<'r, 'a> {
    row: &'r Row<'a>,
    /// Why it cannot be compared with the limits as it stands.
    direct: Option<&'static str>,
    /// Why the limits cannot be of the other kind than the number: allowed deviations of a measured size, or
    /// the limits of the size of a deviation.
    other: Option<&'static str>,
    /// The limits lie on both sides of 0, or on it.
    around_zero: bool,
    /// The number alone would do for the other reading.
    likely_other: bool,
}

fn fit<'r, 'a>(row: &'r Row<'a>, sizes: Sizes) -> Option<Fit<'r, 'a>> {
    let (result, value) = row;
    let [(_, lower), (_, upper)] = limits(result)?;
    let number: f64 = value.parse().ok()?;
    let slack = rounding(value) * (1.0 + 1e-6);
    let around_zero = lower <= 0.0 && upper >= 0.0;
    let of_size = result.kind.category == TolCategory::Size;
    let flagged = match result.flag {
        Some(TolFlag::InTol) if number < lower - slack || number > upper + slack => {
            Some("it is not between them, and the file says INTOL")
        }
        Some(TolFlag::OutTol) if number > lower + slack && number < upper - slack => {
            Some("it is between them, and the file says OUTOL")
        }
        _ => None,
    };
    let good = result.flag != Some(TolFlag::OutTol);
    let (small, large) = (lower.abs().min(upper.abs()), lower.abs().max(upper.abs()));
    // A nominal is larger than the deviations that it may have, and a deviation smaller than the size.
    let likely_other = match sizes {
        Sizes::Actuals => number.abs() > 2.0 * large,
        Sizes::Deviations => number.abs() < small / 2.0,
    };
    let (direct, other) = match sizes {
        Sizes::Actuals if around_zero && of_size => (
            Some("a size has no limit of 0 or less"),
            (number <= upper && result.flag == Some(TolFlag::InTol))
                .then_some("a part of that size would be no larger than its own tolerance"),
        ),
        // A coordinate or a distance can have limits around 0 in both readings.
        Sizes::Actuals if around_zero => (flagged, None),
        Sizes::Actuals => (flagged, (good && !likely_other).then_some("its nominal would be smaller than they are")),
        Sizes::Deviations if around_zero => (flagged, Some("limits around 0 are allowed deviations")),
        Sizes::Deviations => (flagged, (good && !likely_other).then_some("it is too large for a deviation from them")),
    };
    Some(Fit { row, direct, other, around_zero, likely_other })
}

fn contradicted(fits: &[Fit<'_, '_>], sizes: Sizes) -> crate::exchange::Error {
    let line = |fit: &Fit<'_, '_>, why: &str| {
        let (row, value) = fit.row;
        format!("{} in line {} cannot be one of the {}: {why}", shown(row, value), row.line, sizes.as_str())
    };
    let of_size = |fit: &Fit<'_, '_>| fit.row.0.kind.category == TolCategory::Size;
    // Around 0 the limits of a measured size are allowed deviations, so what speaks against that counts.
    let main = |fit: &Fit<'_, '_>| match (fit.direct, fit.other) {
        (Some(_), Some(other)) if fit.around_zero && of_size(fit) && sizes == Sizes::Actuals => Some(other),
        (Some(direct), Some(_)) => Some(direct),
        _ => None,
    };
    let mut alone: Vec<(&Fit<'_, '_>, &str)> = fits.iter().filter_map(|f| Some((f, main(f)?))).collect();
    let mut together = "";
    if alone.is_empty() {
        // Each result fits one reading, but not all of them the same.
        together = "\nThe tolerances of one kind have one meaning in a file, and these two do not go together";
        alone.extend(fits.iter().find_map(|f| Some((f, f.direct?))));
        alone.extend(fits.iter().find_map(|f| Some((f, f.other?))));
    }
    let at = alone.first().map_or(0, |(f, _)| f.row.0.line);
    let more = match alone.len().saturating_sub(SHOWN) {
        0 => String::new(),
        n => format!("\nand {n} more"),
    };
    let lines: Vec<String> = alone.iter().take(SHOWN).map(|(f, why)| line(f, why)).collect();
    refused("sizes_contradicted", at, format!("{}{more}{together}", lines.join(";\n")))
}

/// Whether the results of each kind of tolerance, by its word, can be compared with the numbers of the
/// tolerance as they stand.
pub(super) fn comparable<'a>(rows: &[Row<'a>], sizes: Sizes, given: Option<Limits>) -> Result<BTreeMap<&'a str, bool>> {
    let mut kinds: BTreeMap<&'a str, Vec<Fit<'_, 'a>>> = BTreeMap::new();
    for row in rows {
        let (result, value) = row;
        let positive = value.parse::<f64>().is_ok_and(|n| n > 0.0);
        // A distance can be that of two faces that are meant to be level, and can have a sign.
        if sizes == Sizes::Actuals && result.kind.category == TolCategory::Size && !positive {
            let text =
                format!("{} cannot be one of the actuals: a measured size is larger than 0", shown(result, value));
            return Err(refused("sizes_contradicted", result.line, text));
        }
        if let Some(fit) = fit(row, sizes) {
            kinds.entry(result.kind.word).or_default().push(fit);
        }
    }
    let mut decided = BTreeMap::new();
    let mut open = Vec::new();
    let mut found = BTreeSet::new();
    for (kind, fits) in kinds {
        let direct = fits.iter().all(|f| f.direct.is_none());
        let other = fits.iter().all(|f| f.other.is_none());
        let sided = fits.iter().any(|f| !f.around_zero);
        let wanted = given.map(|g| (g == Limits::Sizes) == (sizes == Sizes::Actuals));
        let answer = match (direct, other, wanted) {
            (true, _, Some(true)) => Some(true),
            (_, true, Some(false)) => Some(false),
            (_, _, Some(_)) | (false, false, None) => return Err(contradicted(&fits, sizes)),
            (true, false, None) => Some(true),
            (false, true, None) => Some(false),
            // Limits around 0 of a coordinate: its nominal is 0 or not stated, so they are not used.
            (true, true, None) if !sided => {
                decided.insert(kind, false);
                continue;
            }
            (true, true, None) => fits.iter().any(|f| !f.around_zero && !f.likely_other).then_some(true),
        };
        match answer {
            Some(answer) => {
                found.insert(answer);
                decided.insert(kind, answer);
            }
            None => open.push((kind, fits)),
        }
    }
    for (kind, fits) in open {
        // The other kinds of the same file say it, if they agree.
        if let (1, Some(answer)) = (found.len(), found.first()) {
            decided.insert(kind, *answer);
            continue;
        }
        let Some(Fit { row: (row, value), .. }) = fits.iter().find(|f| !f.around_zero) else { continue };
        let text = format!(
            "{}: the limits may be those of the size itself or the allowed deviations from its nominal,\nand no result \
             of this kind{} shows which. Say it with limits_are: sizes or deviations",
            shown(row, value),
            flag(row).map(|_| " that is in tolerance").unwrap_or_default()
        );
        return Err(refused("limits_unclear", row.line, text));
    }
    Ok(decided)
}
