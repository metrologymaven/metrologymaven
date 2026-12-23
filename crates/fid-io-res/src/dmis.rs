//! Results of DMIS output files (`IO.RES.TRANS.DMIS`): the tolerance results that `IO.DMIS.OUT` reads, as
//! rows of the transcription model. The grammar rests on public sources only `[unverified]`.
//!
//! The number of a size, a distance, an angle between directions or a coordinate may be the measured value or
//! its deviation from nominal: no source that the project may cite says which. The caller says it, and an
//! answer that the limits and flags of the file contradict is refused. What the limits are is in [`limits`].

use crate::exchange::{self, Batch, Error, Input, Result, UnitPlace};
use crate::trans::model::{Decimal, SkippedRow, SourceRow, SourceStatus, SourceText};
use fid_io_dmis::gdef::TolFlag;
use fid_io_dmis::lex::{LexOptions, Relaxation};
use fid_io_dmis::out::{is_angle, is_zone, read_dmis_output, DmisOutput, HeaderFact, TolRow, Unread};
use fid_io_dmis::registry::Registry;
use fid_io_dmis::tree::{parse_with, ParseError, ParseOptions};
use fid_io_reg::{Budget, Principal};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

mod limits;
pub use limits::Limits;

pub const COMMAND: &str = "import.results_dmis@1";
/// Kinds of unread statements, unread results and header words that the answer names one by one.
const NAMED: usize = 50;
/// Most bytes of a label that the results catalog takes for a characteristic.
const MAX_LABEL: usize = 1024;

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
        "METER" => "m",
        "CM" => "cm",
        "INCH" => "in",
        "FEET" => "ft",
        "ANGDEC" => "deg",
        "ANGRAD" => "rad",
        other => other,
    }
    .to_owned()
}

/// A number as the program writes decimal numbers: DMIS also has `.05` and `5.`, which are 0.05 and 5.
fn decimal(text: &str) -> Option<Cow<'_, str>> {
    if Decimal::parse(text).is_some() {
        return Some(text.into());
    }
    let (sign, rest) = match text.strip_prefix(['-', '+']) {
        Some(rest) => (text.get(..1)?, rest),
        None => ("", text),
    };
    let (whole, more) = rest.split_once('.')?;
    let (part, exponent) = more.split_at(more.find(['e', 'E']).unwrap_or(more.len()));
    if whole.is_empty() && part.is_empty() {
        return None;
    }
    let whole = if whole.is_empty() { "0" } else { whole };
    let point = if part.is_empty() { "" } else { "." };
    let written = format!("{sign}{whole}{point}{part}{exponent}");
    Decimal::parse(&written).map(|_| written.into())
}

/// The two numbers in the tolerance of the same file, in their order, if it is of the same kind and unit.
fn limits(row: &TolRow) -> Option<[(Cow<'_, str>, f64); 2]> {
    let tolerance = row.defined.as_ref().filter(|d| d.kind == row.kind && d.unit == row.unit)?;
    let [lower, upper] = tolerance.values.as_slice() else { return None };
    let (lower, upper) = (decimal(lower)?, decimal(upper)?);
    let (l, u) = (lower.parse::<f64>().ok()?, upper.parse::<f64>().ok()?);
    (l <= u).then_some([(lower, l), (upper, u)])
}

/// Whether the first of the two numbers of its tolerance is the larger one.
fn reversed(row: &TolRow) -> bool {
    let tolerance = row.defined.as_ref().filter(|d| d.kind == row.kind && d.unit == row.unit);
    let Some([lower, upper]) = tolerance.map(|t| t.values.as_slice()) else { return false };
    let number = |text: &str| decimal(text)?.parse::<f64>().ok();
    matches!((number(lower), number(upper)), (Some(l), Some(u)) if l > u)
}

/// The width that a zone may have. A material condition can enlarge it by a bonus that the file does not state.
fn width(row: &TolRow) -> Option<Cow<'_, str>> {
    let tolerance = row.defined.as_ref().filter(|d| d.kind == row.kind && d.unit == row.unit)?;
    let bonus = |words: &[String]| words.iter().any(|w| w == "MMC" || w == "LMC");
    match tolerance.values.as_slice() {
        [one] if !bonus(&row.words) && !bonus(&tolerance.words) => decimal(one),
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
    let limits = limits(row).map(|[(lo, _), (up, _)]| format!(" with the limits {lo} to {up}")).unwrap_or_default();
    let flag = flag(row).map(|f| format!(",{f}")).unwrap_or_default();
    let label: String = row.label.chars().take(40).collect();
    format!("TA({label})=TOL/{},{value}{flag}{limits}", row.kind.word)
}

/// Half of the last digit that a number is written with: the machine may have compared a longer one.
fn rounding(value: &str) -> f64 {
    let (digits, exponent) = value.split_once(['e', 'E']).unwrap_or((value, "0"));
    let places = digits.split_once('.').map_or(0, |(_, part)| part.len());
    let places = i32::try_from(places).unwrap_or(i32::MAX);
    0.5 * 10_f64.powi(exponent.parse::<i32>().unwrap_or(0).saturating_sub(places))
}

/// Says that the answer is needed, with a result of the file in both readings. One with limits says most.
fn unclear(rows: &[(&TolRow, Cow<'_, str>)]) -> Error {
    let example = rows.iter().find(|(row, _)| limits(row).is_some()).or(rows.first());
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

/// The direction that a coordinate or distance is for.
fn axis(row: &TolRow) -> Option<&str> {
    let words = ["XAXIS", "YAXIS", "ZAXIS", "RADIUS", "ANGLE"];
    row.words.iter().map(String::as_str).find(|w| words.contains(w))
}

/// Names the labels under which the file has results of several features or directions. They become one
/// characteristic, because a label is all that names it, and that may not be what was meant.
fn repeated(rows: &[(&TolRow, Cow<'_, str>)], warnings: &mut Vec<(&'static str, String)>) {
    let mut seen: BTreeMap<String, (&TolRow, BTreeSet<String>)> = BTreeMap::new();
    for (row, _) in rows {
        let (_, meant) = seen.entry(row.label.to_ascii_lowercase()).or_insert_with(|| (row, BTreeSet::new()));
        if meant.len() > NAMED {
            continue;
        }
        let of = row.before.last().map(|f| f.chars().take(40).collect::<String>()).unwrap_or_default();
        meant.insert([row.kind.word, axis(row).unwrap_or_default(), &of].map(str::trim).join(" ").trim().to_owned());
    }
    let several: Vec<_> = seen.into_values().filter(|(_, meant)| meant.len() > 1).collect();
    for (row, meant) in several.iter().take(NAMED) {
        let label: String = row.label.chars().take(100).collect();
        let meant: Vec<&str> = meant.iter().take(5).map(String::as_str).collect();
        let text = format!(
            "{label} stands for results that may be of different features or directions ({}); they are one characteristic \
             now, and statistics over them would mix them",
            meant.join("; ")
        );
        warnings.push(("label_repeated", text));
    }
    if several.len() > NAMED {
        warnings.push(("label_repeated", format!("and {} more labels", several.len() - NAMED)));
    }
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

/// What the caller says about the numbers of a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Said {
    pub sizes: Option<Sizes>,
    pub limits: Option<Limits>,
}

/// The characteristic of a label, as its result has it. `None` if there is none.
fn characteristic(label: &str, input: &Input<'_>) -> Option<String> {
    let label = Some(label.trim()).filter(|l| !l.is_empty())?;
    Some(input.link(Some(label), Some(label)).unwrap_or_else(|_| label.to_owned()))
}

pub fn import(bytes: &[u8], said: Said, input: &Input<'_>) -> Result<Batch> {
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
    let mut output = read_dmis_output(&tree);
    if output.unread.iter().any(|u| u.what == "UNITS") {
        // Two numbers without a unit can be in two different ones, of which nobody knows either.
        output.tolerances.iter_mut().filter(|row| row.unit.is_none()).for_each(|row| row.defined = None);
    }
    let units = output.unread.iter().find(|u| u.what == "UNITS");
    if let (Some(unread), Some(unit)) = (units, input.unit) {
        let text = format!("a UNITS statement is not understood, and the values after it would be taken for {unit}");
        return Err(refused("units_not_understood", unread.line, text));
    }
    let mut dropped = Vec::new();
    let mut skipped = Vec::new();
    let mut left_out = Vec::new();
    let mut normalized = 0_usize;
    let mut read: Vec<(&TolRow, Cow<'_, str>)> = Vec::new();
    for row in &output.tolerances {
        let why = match row.values.as_slice() {
            _ if row.label.len() > MAX_LABEL => "its label is longer than 1024 bytes",
            [value] if decimal(value).is_none() => "its number is not a decimal number",
            [_] if is_angle(row.kind, &row.words) && row.unit.is_none() && input.unit.is_some() => {
                "it is an angle without a unit, and the unit given is one of length"
            }
            [value] => {
                let number = decimal(value).unwrap_or_else(|| value.into());
                normalized += usize::from(number != *value);
                read.push((row, number));
                continue;
            }
            [] => "it has no number",
            _ => "it has more than one number",
        };
        left_out.push((row.line, characteristic(&row.label, input)));
        // A report names what the file has and this import does not.
        skipped.push(SkippedRow {
            at: row.line.to_string(),
            column: why.to_owned(),
            reason: "result_left_out",
            characteristic: (!row.label.trim().is_empty()).then(|| SourceText::new(&row.label)),
            value: (!row.values.is_empty()).then(|| SourceText::new(&row.values.join(" "))),
            status: flag(row).map(SourceText::new),
        });
        dropped.push(refused(
            "result_left_out",
            row.line,
            format!("TA({}): {why}", row.label.chars().take(100).collect::<String>()),
        ));
    }
    let of_size: Vec<_> = read.iter().filter(|(row, _)| !is_zone(row.kind)).cloned().collect();
    let mut warnings = Vec::new();
    let mut readings = limits::Readings::default();
    let sizes = said.sizes;
    match sizes {
        None if !of_size.is_empty() => return Err(unclear(&of_size)),
        None => {}
        Some(sizes) => {
            readings = limits::readings(&of_size, sizes, said.limits)?;
            for text in readings.said.iter().take(NAMED) {
                warnings.push(("limits_read_as", format!("the limits were read: {text}")));
            }
            let what = match sizes {
                Sizes::Actuals => "measured values",
                Sizes::Deviations => "deviations from nominal, so their nominal is 0",
            };
            let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
            for (row, _) in &of_size {
                *kinds.entry(row.kind.word).or_default() += 1;
            }
            let kinds: Vec<_> = kinds.into_iter().map(|(kind, n)| format!("{n} {kind}")).collect();
            if !kinds.is_empty() {
                warnings.push(("sizes_read_as", format!("the numbers of {} were read as {what}", kinds.join(", "))));
            }
        }
    }
    repeated(&read, &mut warnings);
    let mut occurrences: BTreeMap<String, u32> = BTreeMap::new();
    let mut without_limits = 0_usize;
    let mut other_kind = Vec::new();
    let mut turned = Vec::new();
    let mut rows = Vec::with_capacity(read.len());
    for (row, value) in read {
        let deviation = sizes == Some(Sizes::Deviations) && !is_zone(row.kind);
        let (lower, upper) = match sizes {
            _ if is_zone(row.kind) => (None, width(row)),
            Some(_) => match limits(row) {
                Some([(lower, _), (upper, _)]) if readings.comparable.get(row.kind.word) == Some(&true) => {
                    (Some(lower), Some(upper))
                }
                Some(_) => {
                    other_kind.push(format!("{} in line {}", shown(row, &value), row.line));
                    (None, None)
                }
                None => {
                    if reversed(row) {
                        turned.push(format!(
                            "TA({}) in line {}",
                            row.label.chars().take(40).collect::<String>(),
                            row.line
                        ));
                    }
                    (None, None)
                }
            },
            None => (None, None),
        };
        without_limits += usize::from(upper.is_none());
        let characteristic = input.link(Some(&row.label), Some(&row.label))?;
        // Counted as the results are told apart: without regard to case.
        let occurrence = occurrences.entry(characteristic.trim().to_ascii_lowercase()).or_default();
        *occurrence = occurrence.saturating_add(1);
        let reading = if deviation { ", deviation from nominal" } else { "" };
        let axis = axis(row).map(|a| format!(" {a}")).unwrap_or_default();
        rows.push(SourceRow {
            characteristic: Some(characteristic),
            measurand: Some(format!("{}: {}{axis}{reading}", row.label, row.kind.word)),
            value: Some(value.into_owned()),
            unit: row.unit.as_deref().map(symbol),
            status: match row.flag {
                Some(TolFlag::InTol) => SourceStatus::Pass,
                Some(TolFlag::OutTol) => SourceStatus::Fail,
                None => SourceStatus::Absent,
            },
            status_text: flag(row).map(str::to_owned),
            lower_limit: lower.map(Cow::into_owned),
            upper_limit: upper.map(Cow::into_owned),
            nominal: deviation.then(|| "0".to_owned()),
            source_occurrence: Some(*occurrence),
            source_line: Some(row.line),
            ..SourceRow::default()
        });
    }
    if rows.is_empty() {
        return Err(Error::malformed(1, "dmis: the file has no result that can be read"));
    }
    if let Some(example) = other_kind.first() {
        let why = if sizes == Some(Sizes::Actuals) {
            "allowed deviations, and the file has no nominal to add them to"
        } else {
            "limits of the size itself, and the file has no nominal to take from them"
        };
        let text = format!(
            "the tolerances of {} of {} results are read as {why}: the results have no limits, for example {example}",
            other_kind.len(),
            rows.len()
        );
        warnings.push(("limits_not_comparable", text));
    }
    if let Some(example) = turned.first() {
        let text = format!(
            "the lower limit in the tolerance of {} of {} results is larger than the upper one: these results have no \
             limits, for example {example}",
            turned.len(),
            rows.len()
        );
        warnings.push(("limits_reversed", text));
    }
    let not_stated = without_limits.saturating_sub(other_kind.len()).saturating_sub(turned.len());
    if not_stated > 0 {
        let text = format!(
            "{not_stated} of {} results have no limits: the file has no tolerance with that label, kind and unit whose \
             numbers are known to be limits",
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
    // A result in a form that nobody knows is one too. Its label stands in the line.
    let lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    for unread in output.unread.iter().filter(|u| u.form_unknown) {
        let line = lines.get((unread.line as usize).saturating_sub(1)).copied().unwrap_or_default();
        let line = String::from_utf8_lossy(line);
        if !line.trim_start().get(..3).is_some_and(|start| start.eq_ignore_ascii_case("TA(")) {
            continue;
        }
        let label = line.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map_or("", |(label, _)| label);
        left_out.push((unread.line, characteristic(label, input)));
    }
    left_out.sort_by_key(|(line, _)| *line);
    let before = |line: u32| rows.partition_point(|r| r.source_line.is_some_and(|l| l < line));
    let left_out: Vec<_> = left_out.into_iter().map(|(line, name)| (before(line), name)).collect();
    let gone = crate::trans::model::place_left_out(&mut rows, &left_out);
    let beside = crate::trans::model::BesideResults { skipped, gone, ..Default::default() };
    let mut batch = input.batch(bytes, "results_dmis", None, &rows, beside, &UnitPlace::Read)?;
    batch.dropped = dropped;
    batch.normalized = normalized;
    batch.warnings.splice(..0, warnings);
    Ok(batch)
}
