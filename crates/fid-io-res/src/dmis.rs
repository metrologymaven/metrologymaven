//! Results of DMIS output files (`IO.RES.TRANS.DMIS`): the tolerance results that `IO.DMIS.OUT` reads, as
//! rows of the transcription model. The grammar rests on public sources only `[unverified]`.
//!
//! The number of a size, a distance, an angle between directions or a coordinate may be the measured value or
//! its deviation from nominal: no source that the project may cite says which. The caller says it, and an
//! answer that the limits and flags of the file contradict is refused.

use crate::exchange::{self, Batch, Error, Input, Result, UnitPlace};
use crate::trans::model::{Decimal, SourceRow, SourceStatus};
use fid_io_dmis::gdef::{TolCategory, TolFlag};
use fid_io_dmis::lex::{LexOptions, Relaxation};
use fid_io_dmis::out::{is_angle, is_zone, read_dmis_output, DmisOutput, HeaderFact, TolRow, Unread};
use fid_io_dmis::registry::Registry;
use fid_io_dmis::tree::{parse_with, ParseError, ParseOptions};
use fid_io_reg::{Budget, Principal};
use std::cmp::Ordering;
use std::collections::BTreeMap;

pub const COMMAND: &str = "import.results_dmis@1";
/// Kinds of unread statements, unread results and header words that the answer names one by one.
const NAMED: usize = 50;

/// What the numbers of sizes, distances, angles and coordinates are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sizes {
    Actuals,
    Deviations,
}

impl Sizes {
    pub const NAMES: [&'static str; 2] = ["actuals", "deviations"];

    pub fn parse(name: &str) -> Option<Sizes> {
        match name {
            "actuals" => Some(Sizes::Actuals),
            "deviations" => Some(Sizes::Deviations),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Sizes::Actuals => "actuals",
            Sizes::Deviations => "deviations",
        }
    }
}

fn refused(code: &'static str, line: u32, column: String) -> Error {
    Error { code, at: line.to_string(), column }
}

fn parse_error(e: &ParseError) -> Error {
    let line = match e {
        ParseError::Malformed { line, .. }
        | ParseError::LimitExceeded { line, .. }
        | ParseError::Budget { line, .. } => line.to_string(),
        _ => String::new(),
    };
    Error { code: e.code(), at: line, column: "dmis".into() }
}

/// The unit words of DMIS by the symbols of the program. It is the same unit, so no number changes.
fn symbol(word: &str) -> String {
    match word {
        "MM" => "mm",
        "CM" => "cm",
        "M" => "m",
        "INCH" => "in",
        "FEET" => "ft",
        "ANGDEC" => "deg",
        "ANGRAD" => "rad",
        other => other,
    }
    .to_owned()
}

/// The limits around the nominal in the tolerance of the same file, if it is of the same kind and unit.
fn around(row: &TolRow) -> Option<(&str, &str)> {
    let tolerance = row.defined.as_ref().filter(|d| d.kind == row.kind && d.unit == row.unit)?;
    let [lower, upper] = tolerance.values.as_slice() else { return None };
    let ordered = Decimal::parse(lower)?.cmp_value(&Decimal::parse(upper)?) != Ordering::Greater;
    ordered.then_some((lower, upper))
}

/// The width that a zone may have. A material condition can enlarge it by a bonus that the file does not state.
fn width(row: &TolRow) -> Option<&str> {
    let tolerance = row.defined.as_ref().filter(|d| d.kind == row.kind && d.unit == row.unit)?;
    let bonus = |words: &[String]| words.iter().any(|w| w == "MMC" || w == "LMC");
    match tolerance.values.as_slice() {
        [one] if !bonus(&row.words) && !bonus(&tolerance.words) => Some(one),
        _ => None,
    }
}

fn flag(row: &TolRow) -> Option<&'static str> {
    row.flag.map(|f| match f {
        TolFlag::InTol => "INTOL",
        TolFlag::OutTol => "OUTOL",
    })
}

/// The result in the words of the file.
fn shown(row: &TolRow, value: &str) -> String {
    let limits = around(row).map(|(lo, up)| format!(" with the limits {lo} to {up}")).unwrap_or_default();
    let flag = flag(row).map(|f| format!(",{f}")).unwrap_or_default();
    format!("TA({})=TOL/{},{value}{flag}{limits}", row.label, row.kind.word)
}

/// Whether the file itself speaks against this reading of a number, and why.
fn contradicted(row: &TolRow, value: &str, sizes: Sizes) -> Option<String> {
    let number = Decimal::parse(value)?;
    let zero = Decimal::parse("0")?;
    let limits = around(row).and_then(|(lo, up)| Some((Decimal::parse(lo)?, Decimal::parse(up)?)));
    match sizes {
        Sizes::Deviations => {
            let (lower, upper) = limits?;
            let inside = number.cmp_value(&lower) != Ordering::Less && number.cmp_value(&upper) != Ordering::Greater;
            match row.flag? {
                TolFlag::InTol if !inside => Some("it is not between them, and the file says INTOL".into()),
                TolFlag::OutTol if inside => Some("it is between them, and the file says OUTOL".into()),
                _ => None,
            }
        }
        // A coordinate can be anything. A size or distance is more than nothing, and more than its tolerance.
        Sizes::Actuals if row.kind.category == TolCategory::Size || row.kind.word == "DISTB" => {
            if number.cmp_value(&zero) != Ordering::Greater {
                return Some("a measured size or distance is larger than 0".into());
            }
            let (lower, upper) = limits?;
            let both_sides = lower.cmp_value(&zero) == Ordering::Less && upper.cmp_value(&zero) == Ordering::Greater;
            let small = number.cmp_value(&upper) != Ordering::Greater;
            (both_sides && small && row.flag == Some(TolFlag::InTol))
                .then(|| "a part of that size would be no larger than its own tolerance".into())
        }
        Sizes::Actuals => None,
    }
}

/// Says that the answer is needed, with a result of the file in both readings. One with limits says most.
fn unclear(rows: &[(&TolRow, &str)]) -> Error {
    let example = rows.iter().find(|(row, _)| around(row).is_some()).or(rows.first());
    let Some((row, value)) = example else { return "sizes_unclear".into() };
    let what = if is_angle(row.kind, &row.words) { "angle" } else { "size, distance or coordinate" };
    refused(
        "sizes_unclear",
        row.line,
        format!(
            "{}: either the measured {what} is {value}, or it differs by {value} from nominal. Say which with sizes_are: \
             actuals or deviations",
            shown(row, value)
        ),
    )
}

fn header(output: &DmisOutput, warnings: &mut Vec<(&'static str, String)>) {
    let mut say = |word: &str, fact: &Option<HeaderFact>| {
        let Some(fact) = fact else { return };
        let name = fact.name.as_ref().map(|n| n.as_display().to_string()).unwrap_or_default();
        let version = fact.version.as_deref().map(|v| format!(", {v}")).unwrap_or_default();
        warnings.push(("header_statement", format!("{word}: {name}{version}")));
    };
    say("DMISMN", &output.header.dmismn);
    say("DMISMD", &output.header.dmismd);
    say("FILNAM", &output.header.filnam);
}

/// The statements that gave no row, by their kind. A form that is not known may be a result, so each of
/// those is named with its line.
fn unread(statements: &[Unread], warnings: &mut Vec<(&'static str, String)>) {
    let mut kinds: BTreeMap<&str, (usize, u32)> = BTreeMap::new();
    let unknown: Vec<&Unread> = statements.iter().filter(|u| u.form_unknown).collect();
    for statement in unknown.iter().take(NAMED) {
        let what: String = statement.what.chars().take(100).collect();
        warnings.push(("form_unknown", format!("line {}: {what} is not in a form that is known", statement.line)));
    }
    if unknown.len() > NAMED {
        warnings.push(("form_unknown", format!("and {} more", unknown.len() - NAMED)));
    }
    for statement in statements.iter().filter(|u| !u.form_unknown) {
        kinds.entry(&statement.what).or_insert((0, statement.line)).0 += 1;
    }
    let more = kinds.len().saturating_sub(NAMED);
    for (what, (n, line)) in kinds.into_iter().take(NAMED) {
        let what: String = what.chars().take(100).collect();
        warnings.push(("statements_not_read", format!("{what}: {n}, the first in line {line}")));
    }
    if more > 0 {
        warnings.push(("statements_not_read", format!("and {more} other kinds")));
    }
}

pub fn import(bytes: &[u8], sizes: Option<Sizes>, input: &Input<'_>) -> Result<Batch> {
    if bytes.len() > exchange::MAX_INPUT {
        return Err("limit_exceeded".into());
    }
    let registry = Registry::builtin().map_err(|e| e.code())?;
    // Real files differ in form more than programs may.
    let forms = [Relaxation::InlineComment, Relaxation::BareCrLineEnd, Relaxation::AllowLowercaseLabels];
    let forms = forms.into_iter().fold(LexOptions::strict(), LexOptions::with);
    let budget = Budget::new(Principal::Script, &Default::default()).map_err(|e| e.code())?;
    let tree =
        parse_with(bytes, &registry, &forms, ParseOptions { lenient: true }, budget).map_err(|e| parse_error(&e))?;
    let output = read_dmis_output(&tree);
    let units = output.unread.iter().find(|u| u.what == "UNITS");
    if let (Some(unread), Some(unit)) = (units, input.unit) {
        let text = format!("a UNITS statement is not understood, and the values after it would be taken for {unit}");
        return Err(refused("units_not_understood", unread.line, text));
    }
    let mut dropped = Vec::new();
    let mut read: Vec<(&TolRow, &str)> = Vec::new();
    for row in &output.tolerances {
        let why = match row.values.as_slice() {
            [value] if Decimal::parse(value).is_none() => "its number is not a decimal number",
            [_] if is_angle(row.kind, &row.words) && row.unit.is_none() && input.unit.is_some() => {
                "it is an angle without a unit, and the unit given is one of length"
            }
            [value] => {
                read.push((row, value));
                continue;
            }
            [] => "it has no number",
            _ => "it has more than one number",
        };
        dropped.push(refused("result_left_out", row.line, format!("TA({}): {why}", row.label)));
    }
    let of_size: Vec<_> = read.iter().copied().filter(|(row, _)| !is_zone(row.kind)).collect();
    let mut warnings = Vec::new();
    match sizes {
        None if !of_size.is_empty() => return Err(unclear(&of_size)),
        None => {}
        Some(sizes) => {
            for (row, value) in &of_size {
                if let Some(why) = contradicted(row, value, sizes) {
                    let text = format!("{} cannot be one of the {}: {why}", shown(row, value), sizes.as_str());
                    return Err(refused("sizes_contradicted", row.line, text));
                }
            }
            let what = match sizes {
                Sizes::Actuals => "measured values",
                Sizes::Deviations => "deviations from nominal, so their nominal is 0",
            };
            let n = of_size.len();
            warnings.push((
                "sizes_read_as",
                format!("the numbers of {n} sizes, distances, angles and coordinates were read as {what}"),
            ));
        }
    }
    let mut occurrences: BTreeMap<&str, u32> = BTreeMap::new();
    let mut without_limits = 0_usize;
    let mut rows = Vec::with_capacity(read.len());
    for (row, value) in read {
        let deviation = sizes == Some(Sizes::Deviations) && !is_zone(row.kind);
        let (lower, upper) = if deviation {
            around(row).unzip()
        } else if is_zone(row.kind) {
            (None, width(row))
        } else {
            (None, None)
        };
        without_limits += usize::from(upper.is_none());
        let occurrence = occurrences.entry(&row.label).or_default();
        *occurrence = occurrence.saturating_add(1);
        let reading = if deviation { ", deviation from nominal" } else { "" };
        rows.push(SourceRow {
            characteristic: Some(input.link(Some(&row.label), Some(&row.label))?),
            measurand: Some(format!("{}: {}{reading}", row.label, row.kind.word)),
            value: Some(value.to_owned()),
            unit: row.unit.as_deref().map(symbol),
            status: match row.flag {
                Some(TolFlag::InTol) => SourceStatus::Pass,
                Some(TolFlag::OutTol) => SourceStatus::Fail,
                None => SourceStatus::Absent,
            },
            status_text: flag(row).map(str::to_owned),
            lower_limit: lower.map(str::to_owned),
            upper_limit: upper.map(str::to_owned),
            nominal: deviation.then(|| "0".to_owned()),
            source_occurrence: Some(*occurrence),
            source_line: Some(row.line),
            ..SourceRow::default()
        });
    }
    if rows.is_empty() {
        return Err(Error::malformed(1, "dmis: the file has no result that can be read"));
    }
    if without_limits > 0 {
        let text = format!(
            "{without_limits} of {} results have no limits: the file does not state them so that they can be compared with \
             the number",
            rows.len()
        );
        warnings.push(("limits_not_known", text));
    }
    if let Some(unread) = units {
        let text =
            format!("the UNITS statement in line {} is not understood; the values after it have no unit", unread.line);
        warnings.push(("units_not_understood", text));
    }
    header(&output, &mut warnings);
    unread(&output.unread, &mut warnings);
    let mut batch = input.batch(bytes, "results_dmis", None, &rows, vec![], &UnitPlace::Read)?;
    batch.dropped = dropped;
    batch.warnings.splice(..0, warnings);
    Ok(batch)
}
