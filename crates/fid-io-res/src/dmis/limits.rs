//! What the two numbers of a tolerance are: the limits of the size itself, or the allowed deviations from its
//! nominal. No source that the project may cite says it, and files of both kinds exist.
//!
//! It is one property of a kind of tolerance in a file, and all results of that kind decide it together, with
//! their INTOL and OUTOL. A bad part can be anywhere, so that a single value is far off says nothing. If the
//! results fit no reading, the file is refused; if they fit both, the other kinds of the file or the caller say
//! it. What the caller says needs no likelihood: only what cannot be is refused then.

use super::{limits, refused, rounding, shown, Sizes};
use crate::exchange::{Error, Result};
use fid_io_dmis::gdef::{TolCategory, TolFlag};
use fid_io_dmis::out::TolRow;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// Results that a refusal shows.
const SHOWN: usize = 3;
/// So much larger than its allowed deviations is a nominal at least, as long as nobody says otherwise.
const NOMINAL: f64 = 10.0;

/// Allowed deviations are at most so much larger than their distance, as long as nobody says otherwise.
/// The deviations of the press fit of a large part are up to about 10 times as large.
const MEASURED: f64 = 11.0;

/// What the two numbers of the tolerances of sizes, distances, angles and coordinates are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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

    fn meaning(self) -> &'static str {
        match self {
            Limits::Sizes => "limits of the size itself",
            Limits::Deviations => "allowed deviations from nominal",
        }
    }
}

/// How the kinds of tolerance of a file are read.
#[derive(Default)]
pub(super) struct Readings<'a> {
    /// Whether the numbers of a kind can be compared with its limits as they stand.
    pub comparable: BTreeMap<&'a str, bool>,
    /// The limits of each kind and what shows it, for the answer.
    pub said: Vec<String>,
}

type Row<'a> = (&'a TolRow, Cow<'a, str>);
type Why = Option<&'static str>;

/// How one result fits the two readings.
struct Fit<'r, 'a> {
    row: &'r Row<'a>,
    /// Why the limits cannot be of the same sort as the number.
    same: Why,
    /// Why they cannot be of the other sort: allowed deviations of a measured size, or the limits of the size of
    /// a deviation.
    other: Why,
    /// Why nobody would think that they are of the other sort, although they can be.
    unlikely: Why,
    /// The limits lie on both sides of 0, or on it.
    around_zero: bool,
    /// The number and its limits look like those of a measured size, and are said to be deviations.
    looks_measured: bool,
}

fn fit<'r, 'a>(row: &'r Row<'a>, sizes: Sizes) -> Option<Fit<'r, 'a>> {
    let (result, value) = row;
    let [(_, lower), (_, upper)] = limits(result)?;
    let number: f64 = value.parse().ok()?;
    let slack = rounding(value) * (1.0 + 1e-6);
    let around_zero = lower <= 0.0 && upper >= 0.0;
    let of_size = result.kind.category == TolCategory::Size;
    let good = result.flag == Some(TolFlag::InTol);
    let flagged = match result.flag {
        Some(TolFlag::InTol) if number < lower - slack || number > upper + slack => {
            Some("it is not between them, and the file says INTOL")
        }
        Some(TolFlag::OutTol) if number > lower + slack && number < upper - slack => {
            Some("it is between them, and the file says OUTOL")
        }
        _ => None,
    };
    let looks_measured = sizes == Sizes::Deviations
        && lower.abs().min(upper.abs()) > MEASURED * (upper - lower)
        && flagged.is_none()
        && number.abs() > lower.abs() / 2.0;
    let (mut same, mut other, mut unlikely) = (flagged, None, None);
    match sizes {
        Sizes::Actuals if around_zero && of_size => {
            // From 0 on is what a maximum alone looks like.
            same = if lower < 0.0 { Some("a size has no limit below 0") } else { same };
            unlikely = (good && number <= upper).then_some("such a part would be no larger than its own tolerance");
        }
        // A coordinate or a distance can have limits around 0 in both readings.
        Sizes::Actuals if around_zero => {}
        Sizes::Actuals if of_size && upper < 0.0 => same = Some("a size has no limit below 0"),
        Sizes::Actuals => {
            let large = lower.abs().max(upper.abs());
            let nothing_left = good && of_size && number <= upper;
            other = nothing_left.then_some("its nominal would be 0 or less");
            unlikely = (number.abs() <= NOMINAL * large).then_some("they would be large for its nominal");
        }
        Sizes::Deviations => {
            // Two sizes in tolerance, the nominal and the measured one, are not further apart than the limits.
            let too_far = good && number.abs() > upper - lower + slack;
            other = too_far.then_some("so large a deviation from a size between them would be out of tolerance");
            if around_zero {
                let none = "a size has no limit below 0";
                other = if of_size && lower < 0.0 { Some(none) } else { other };
                unlikely = Some("limits around 0 are most likely allowed deviations");
            } else if number.abs() >= lower.abs().min(upper.abs()) {
                unlikely = Some("it is as large as the size itself");
            }
        }
    }
    Some(Fit { row, same, other, unlikely, around_zero, looks_measured })
}

fn cannot(fit: &Fit<'_, '_>, why: &str) -> String {
    let (row, value) = fit.row;
    format!("line {}: {}: {why}", row.line, shown(row, value))
}

fn at_line(fits: &[(&Fit<'_, '_>, &str)]) -> u32 {
    fits.first().map_or(0, |(f, _)| f.row.0.line)
}

fn listed(fits: &[(&Fit<'_, '_>, &str)]) -> String {
    let lines: Vec<String> = fits.iter().take(SHOWN).map(|(f, why)| cannot(f, why)).collect();
    let more = match fits.len().saturating_sub(SHOWN) {
        0 => String::new(),
        n => format!("\nand {n} more"),
    };
    format!("{}{more}", lines.join(";\n"))
}

/// The results of a kind fit no reading.
fn contradicted(fits: &[Fit<'_, '_>], sizes: Sizes) -> Error {
    // Around 0 the limits of a measured size are deviations, so what speaks against that counts.
    let main = |fit: &Fit<'_, '_>| match (fit.same, fit.other.or(fit.unlikely)) {
        (Some(_), Some(other)) if fit.around_zero && sizes == Sizes::Actuals => Some(other),
        (Some(same), Some(_)) => Some(same),
        _ => None,
    };
    let mut alone: Vec<(&Fit<'_, '_>, &str)> = fits.iter().filter_map(|f| Some((f, main(f)?))).collect();
    // The caller can say what nobody would think, but not what cannot be.
    let mut hint = match fits.iter().any(|f| f.other.is_some()) {
        true => "\nCheck sizes_are and the file".to_owned(),
        false => format!("\nIf it is so all the same, say limits_are: {}", sort(sizes, false).as_str()),
    };
    if alone.is_empty() {
        // Each result fits one reading, but not all of them the same.
        hint.insert_str(0, "\nThe tolerances of one kind have one meaning in a file, and these two do not go together");
        alone.extend(fits.iter().find_map(|f| Some((f, f.same?))));
        alone.extend(fits.iter().find_map(|f| Some((f, f.other.or(f.unlikely)?))));
    }
    let text = format!("as {} these cannot be:\n{}{hint}", sizes.as_str(), listed(&alone));
    refused("sizes_contradicted", at_line(&alone), text)
}

/// What the caller says of the limits cannot be.
fn not_so(fits: &[Fit<'_, '_>], sizes: Sizes, given: Option<Limits>) -> Error {
    let same = given == Some(sort(sizes, true));
    let why: Vec<_> = fits.iter().filter_map(|f| Some((f, if same { f.same } else { f.other }?))).collect();
    let said = given.map_or("not given", Limits::as_str);
    refused(
        "sizes_contradicted",
        at_line(&why),
        format!("limits_are is {said}, which these cannot have:\n{}", listed(&why)),
    )
}

/// The sort of the limits if they are of the same sort as the numbers, or not.
fn sort(sizes: Sizes, comparable: bool) -> Limits {
    if (sizes == Sizes::Actuals) == comparable {
        Limits::Sizes
    } else {
        Limits::Deviations
    }
}

/// What the results of one kind show about its limits.
enum Shown {
    /// The limits are of the same sort as the numbers, or not.
    Yes(bool),
    /// Both readings fit.
    Both,
    Neither,
}

fn shows(fits: &[Fit<'_, '_>], sizes: Sizes) -> Shown {
    let same = fits.iter().all(|f| f.same.is_none());
    let other = fits.iter().all(|f| {
        // What only this reading explains has to be likely. A bad part may be anywhere, and limits around 0 of a
        // deviation say little beside others, so where both readings fit these are no evidence against it.
        let bad = f.row.0.flag == Some(TolFlag::OutTol);
        let silent = f.same.is_none() && (bad || f.around_zero && sizes == Sizes::Deviations);
        f.other.is_none() && (silent || f.unlikely.is_none())
    });
    let likely = fits.iter().all(|f| f.unlikely.is_none());
    match (same, other) {
        (true, true) if likely => Shown::Both,
        (true, _) => Shown::Yes(true),
        (false, true) => Shown::Yes(false),
        (false, false) => Shown::Neither,
    }
}

pub(super) fn readings<'a>(rows: &[Row<'a>], sizes: Sizes, given: Option<Limits>) -> Result<Readings<'a>> {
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
    let mut out = Readings::default();
    let mut say = |kind: &'a str, answer: bool, by: &str| {
        out.said.push(format!("those of {kind} as {}, {by}", sort(sizes, answer).meaning()));
        out.comparable.insert(kind, answer);
    };
    let wanted = given.map(|limits| sort(sizes, true) == limits);
    // What the caller says is for the kinds that do not show it themselves; if they all do, for those where it can
    // be true.
    let against = |fits: &[Fit<'_, 'a>], wanted: bool| {
        fits.iter().any(|f| if wanted { f.same.is_some() } else { f.other.is_some() })
    };
    let all_show = kinds.values().all(|fits| matches!(shows(fits, sizes), Shown::Yes(_)));
    let mut followed = false;
    let mut found = BTreeSet::new();
    let mut open = Vec::new();
    for (kind, fits) in &kinds {
        let shown = shows(fits, sizes);
        if let Some(wanted) = wanted.filter(|w| !against(fits, *w)) {
            if all_show || !matches!(shown, Shown::Yes(_)) {
                followed = true;
                say(kind, wanted, "as limits_are says");
                continue;
            }
            followed |= matches!(shown, Shown::Yes(answer) if answer == wanted);
        }
        let measured = fits.iter().find(|f| f.looks_measured);
        if let (Shown::Yes(true) | Shown::Both, None, Some(fit)) = (&shown, wanted, measured) {
            let (row, value) = fit.row;
            let text = format!(
                "{}:\nit looks like a measured size with its limits, and sizes_are says deviations. Say sizes_are: actuals, \
                 or, if it is a deviation all the same, limits_are: deviations too",
                super::shown(row, value)
            );
            return Err(refused("sizes_unclear", row.line, text));
        }
        match shown {
            Shown::Yes(answer) => {
                found.insert(answer);
                say(kind, answer, "as its results show");
            }
            Shown::Neither if wanted.is_some() => return Err(not_so(fits, sizes, given)),
            Shown::Neither => return Err(contradicted(fits, sizes)),
            Shown::Both => open.push((*kind, fits)),
        }
    }
    if let (Some(_), false, Some(fits)) = (given, followed, kinds.values().next()) {
        return Err(not_so(fits, sizes, given));
    }
    for (kind, fits) in open {
        // The other kinds of the same file say it, if they agree.
        if let (1, Some(answer)) = (found.len(), found.first()) {
            say(kind, *answer, "as the other kinds show");
            continue;
        }
        let Some(Fit { row: (row, value), .. }) = fits.iter().find(|f| !f.around_zero) else {
            // Around 0 they are most likely deviations.
            say(kind, sizes == Sizes::Deviations, "because they lie around 0");
            continue;
        };
        let text = format!(
            "{}:\nthe limits may be those of the size itself or the allowed deviations from its nominal, and the results \
             of this kind fit both. Say it with limits_are: sizes or deviations",
            shown(row, value),
        );
        return Err(refused("limits_unclear", row.line, text));
    }
    Ok(out)
}
