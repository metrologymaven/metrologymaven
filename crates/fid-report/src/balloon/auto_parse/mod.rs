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

use super::auto_text::DrawingTextMap;
use crate::doc::text::Untrusted;
use crate::doc::ReportError;
use grammar::{loose, read_line, Loose, Read};
use layout::{continuations, lines, neighbours, Line};
use std::collections::BTreeSet;
use token::{Tok, Token};

/// Most frames under one dimension that take their count from it.
const MAX_FRAMES: usize = 16;

/// Reads the callouts of a sheet. `given` is the unit the caller knows the drawing to have; it wins
/// over what a note on the sheet says.
pub fn parse_sheet(map: &DrawingTextMap, given: Option<Unit>) -> Result<ParsedSheet, ReportError> {
    let lines = continuations(lines(map));
    let read: Vec<ReadLine<'_, '_>> = lines
        .iter()
        .map(|l| {
            let tokens = l.tokens();
            let read = read_line(&tokens, l.boxed);
            (l, tokens, read)
        })
        .collect();

    let nearby = with_text_nearby(&lines, &read);
    let units = read.iter().filter(|(_, _, r)| r.is_empty()).flat_map(|(_, t, _)| stated_units(t));
    let units: BTreeSet<Unit> = units.collect();
    let stated = if units.len() == 1 { units.first().copied() } else { None };

    let mut out = ParsedSheet { callouts: Vec::new(), notes: Vec::new(), stated_unit: stated };
    for (i, (line, tokens, reads)) in read.iter().enumerate() {
        let raw_text = Untrusted::text(&line.text())?;
        let run_ids: Vec<u32> = line.runs.iter().map(|r| r.id).collect();
        if reads.is_empty() {
            out.notes.push(DrawingNote { tag: tag(tokens), raw_text, bbox: line.bbox(), run_ids });
            continue;
        }
        for r in reads {
            let mut reasons = r.reasons.clone();
            reasons.extend(line.stacked);
            reasons.extend(nearby.contains(&i).then_some(Reason::TextNearby));
            let mut count = r.count;
            if count.is_none() && matches!(r.requirement, Requirement::Frame(_)) {
                count = count_above(line, &read);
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

type ReadLine<'l, 'm> = (&'l Line<'m>, Vec<Token>, Vec<Read>);

/// The count of the dimension above a frame, also through the frames between them.
fn count_above(line: &Line<'_>, read: &[ReadLine<'_, '_>]) -> Option<u32> {
    let mut line = line;
    for _ in 0..MAX_FRAMES {
        let (above, _, reads) = read.get(line.above?)?;
        let first = reads.first()?;
        if first.count.is_some() || !matches!(first.requirement, Requirement::Frame(_)) {
            return first.count;
        }
        line = above;
    }
    None
}

/// The lines with a callout next to a text that may belong to it.
fn with_text_nearby(lines: &[Line<'_>], read: &[ReadLine<'_, '_>]) -> BTreeSet<usize> {
    let kinds: Vec<Option<Loose>> = read.iter().map(|(_, t, r)| loose(t, r)).collect();
    let mut out = BTreeSet::new();
    for near in neighbours(lines) {
        let (i, j) = near.lines;
        let frame = |i: usize| {
            read.get(i).and_then(|(_, _, r)| r.first()).map(|r| matches!(r.requirement, Requirement::Frame(_)))
        };
        let belongs = |part: usize, whole: usize| match (kinds.get(part).copied().flatten(), frame(whole)) {
            (None, _) | (_, None) => false,
            (Some(Loose::Part), _) => true,
            (Some(Loose::Number), Some(frame)) => !frame && near.touching,
            (Some(Loose::Box), Some(frame)) => frame,
        };
        if belongs(i, j) || belongs(j, i) {
            out.extend([i, j]);
        }
    }
    out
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

/// The units that a note such as `ALL DIMENSIONS ARE IN MILLIMETERS` gives for the sheet. Only words
/// that change nothing may stand between, so that `DIMENSIONS APPLY BEFORE PLATING 0.02 MM MAX` gives
/// none. `DIMENSIONS IN [ ] ARE IN MILLIMETERS` gives both, because the others are in another unit.
fn stated_units(tokens: &[Token]) -> Vec<Unit> {
    const LINKS: [&str; 11] =
        ["ARE", "IS", "IN", "ALL", "LINEAR", "GIVEN", "SHOWN", "EXPRESSED", "STATED", "AND", "OR"];
    let word = |i: usize| tokens.get(i).and_then(Token::word).unwrap_or_default();
    let mut out = Vec::new();
    for start in 0..tokens.len() {
        if !["DIMENSION", "DIMENSIONS", "DIMS", "UNIT", "UNITS"].contains(&word(start).as_str()) {
            continue;
        }
        let (mut found, mut in_brackets) = (Vec::new(), false);
        for (i, t) in tokens.iter().enumerate().skip(start + 1) {
            match (&t.tok, word(i).as_str()) {
                (_, "MM" | "MILLIMETER" | "MILLIMETERS" | "MILLIMETRE" | "MILLIMETRES") => found.push(Unit::Mm),
                (_, "INCH" | "INCHES") => found.push(Unit::Inch),
                (Tok::Close | Tok::CloseBracket, _) if found.is_empty() => in_brackets = true,
                (Tok::Open | Tok::Close | Tok::OpenBracket | Tok::CloseBracket, _) => {}
                (Tok::Slash | Tok::Minus | Tok::Unknown, _) => {}
                (_, w) if LINKS.contains(&w) => {}
                _ => break,
            }
        }
        if in_brackets && !found.is_empty() {
            found = vec![Unit::Mm, Unit::Inch];
        }
        out.extend(found);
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
