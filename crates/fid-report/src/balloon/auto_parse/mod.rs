//! Drawing text to requirements (`RPT.BALLOON.AUTO.PARSE`): a pure function from the
//! [`DrawingTextMap`] of a sheet to [`ParsedCallout`]s for a person to confirm.
//!
//! - [`layout`] puts runs together to lines: what stands next to each other, and deviations or
//!   limits on top of each other.
//! - [`token`] knows the symbols, in Unicode and as `%%` codes.
//! - [`grammar`] reads a line. A line that is not one of the known forms from its first character on
//!   is a note.
//! - [`model`] is the result.
//!
//! Nothing is guessed: what the text does not say stays empty, and what can be read in two ways is
//! `low` and says why. All text stays [`crate::doc::text::Untrusted`].

mod grammar;
mod layout;
pub mod model;
mod token;

pub use model::{
    Confidence, Datum, Dimension, DrawingNote, Form, Frame, Modifier, NoteTag, Other, ParsedCallout, ParsedSheet,
    Reason, Requirement, Toleranced, Unit, UnitSource,
};

pub(crate) use model::words;

use super::auto_text::DrawingTextMap;
use crate::doc::text::Untrusted;
use crate::doc::ReportError;
use grammar::{read_line, Read};
use layout::{continuations, lines, Line};
use std::collections::BTreeSet;
use token::{Tok, Token};

/// Reads the callouts of a sheet. `given` is the unit the caller knows the drawing to have; it wins
/// over what a note on the sheet says.
pub fn parse_sheet(map: &DrawingTextMap, given: Option<Unit>) -> Result<ParsedSheet, ReportError> {
    let lines = continuations(lines(map));
    let read: Vec<(&Line<'_>, Vec<Token>, Vec<Read>)> = lines
        .iter()
        .map(|l| {
            let tokens = l.tokens();
            let read = read_line(&tokens, l.boxed);
            (l, tokens, read)
        })
        .collect();

    let units = read.iter().filter(|(_, _, r)| r.is_empty()).flat_map(|(_, t, _)| stated_units(t));
    let units: BTreeSet<Unit> = units.collect();
    let stated = if units.len() == 1 { units.first().copied() } else { None };

    let mut out = ParsedSheet { callouts: Vec::new(), notes: Vec::new(), stated_unit: stated };
    for (line, tokens, reads) in &read {
        let raw_text = Untrusted::text(&line.text())?;
        let run_ids: Vec<u32> = line.runs.iter().map(|r| r.id).collect();
        if reads.is_empty() {
            out.notes.push(DrawingNote { tag: tag(tokens), raw_text, bbox: line.bbox(), run_ids });
            continue;
        }
        for r in reads {
            let mut reasons = r.reasons.clone();
            reasons.extend(line.stacked);
            let mut count = r.count;
            if count.is_none() && matches!(r.requirement, Requirement::Frame(_)) {
                count = line.above.and_then(|i| read.get(i)).and_then(|(_, _, a)| a.first()?.count);
                reasons.extend(count.map(|_| Reason::CountFromAbove));
            }
            let unit = unit(r, given, stated, &units, &mut reasons);
            out.callouts.push(ParsedCallout {
                requirement: r.requirement.clone(),
                count: count.unwrap_or(1),
                unit,
                confidence: reasons.iter().map(|r| r.confidence()).min().unwrap_or(Confidence::High),
                reasons: reasons.into_iter().collect(),
                raw_text: raw_text.clone(),
                bbox: line.bbox(),
                run_ids: run_ids.clone(),
            });
        }
    }
    Ok(out)
}

fn unit(
    read: &Read,
    given: Option<Unit>,
    stated: Option<Unit>,
    on_sheet: &BTreeSet<Unit>,
    reasons: &mut BTreeSet<Reason>,
) -> Option<(Unit, UnitSource)> {
    if let Some(u) = read.unit {
        return Some((u, UnitSource::Callout));
    }
    match &read.requirement {
        // The raw text has everything, the unit too.
        Requirement::Other(_) => return None,
        // An angle has its sign, or it would not be one.
        Requirement::Dimension(_) | Requirement::Frame(_) => {}
    }
    let found = given.map(|u| (u, UnitSource::Given)).or(stated.map(|u| (u, UnitSource::Sheet)));
    match found {
        None => reasons.insert(Reason::MissingUnit),
        Some((u, _)) if on_sheet.iter().any(|s| *s != u) => reasons.insert(Reason::UnitConflict),
        Some((Unit::Mm, _)) if read.bare_point => reasons.insert(Reason::InchStyle),
        Some(_) => false,
    };
    found
}

fn words(tokens: &[Token]) -> BTreeSet<String> {
    tokens.iter().filter_map(Token::word).collect()
}

/// The units that a note such as `ALL DIMENSIONS IN MILLIMETERS` gives for the sheet.
fn stated_units(tokens: &[Token]) -> Vec<Unit> {
    let words = words(tokens);
    let has = |any: &[&str]| any.iter().any(|w| words.contains(*w));
    if !has(&["DIMENSION", "DIMENSIONS", "DIMS", "UNIT", "UNITS"]) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if has(&["MM", "MILLIMETER", "MILLIMETERS", "MILLIMETRE", "MILLIMETRES"]) {
        out.push(Unit::Mm);
    }
    if has(&["INCH", "INCHES"]) {
        out.push(Unit::Inch);
    }
    out
}

fn tag(tokens: &[Token]) -> NoteTag {
    let words = words(tokens);
    // `.XX ±0.01` and `ANGLES ±0.5°`.
    let with_tolerance = tokens.iter().any(|t| t.tok == Tok::PlusMinus)
        && words.iter().any(|w| w.bytes().all(|b| b == b'X') || w.starts_with("ANG") || w.starts_with("DECIMAL"));
    if with_tolerance || words.contains("TOLERANCE") || words.contains("TOLERANCES") {
        NoteTag::GeneralTolerance
    } else if !stated_units(tokens).is_empty() {
        NoteTag::Units
    } else {
        NoteTag::NoteOnly
    }
}
