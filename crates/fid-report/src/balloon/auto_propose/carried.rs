//! Balloons that were carried from an earlier revision of the drawing, held against the drawing that they are on.
//!
//! Carrying copies the number, the place and the link to the characteristic. What the characteristic asks for was
//! read from the earlier revision, and the new one may ask for something else at the same place. The two texts are
//! compared as they are drawn, so this says nothing about a callout that nobody can read, such as one in a scan.

use super::command::{is_near, is_on};
use crate::balloon::auto_parse::{parse_sheet, Drawn, NoteTag};
use crate::balloon::auto_text::{extract_drawing_page, ExtractDrawingTextParams, SheetRect};
use crate::balloon::register::{Balloon, BalloonEvent, BalloonRegister};
use crate::balloon::sheet::{
    BalloonId, DrawingBlobBackend, DrawingEvent, DrawingRevId, DrawingStore, SheetId, SheetPoint,
};
use crate::doc::model::obj;
use fid_canon::CValue;
use std::collections::{BTreeMap, BTreeSet};

/// Most characters of a callout in a message.
const SHOWN: usize = 80;

/// What the drawing says at a carried balloon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtBalloon {
    /// The same text as on the revision that the characteristic is from.
    Same,
    /// Another one. The characteristic is not what this drawing asks for.
    Other { was: String, is: String },
    /// Nobody can tell without looking at both.
    NotCompared(&'static str),
}

/// A balloon that was carried, and whose characteristic is still that of the earlier revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carried {
    pub balloon: BalloonId,
    pub number: u32,
    /// Label of the revision that the characteristic is from. Untrusted text.
    pub from: String,
    pub at: AtBalloon,
}

impl Carried {
    /// For the row of its requirement.
    pub fn note(&self) -> String {
        let from = shown(&self.from);
        match &self.at {
            AtBalloon::Same => format!("taken from drawing revision {from}, where the callout reads the same"),
            AtBalloon::Other { was, is } => {
                format!("taken from drawing revision {from}, where the callout is {was}; here it is {is}")
            }
            AtBalloon::NotCompared(why) => {
                format!("taken from drawing revision {from} and not compared with this drawing: {why}")
            }
        }
    }

    pub fn to_value(&self) -> CValue {
        obj([
            ("from_revision", CValue::Str(shown(&self.from))),
            ("note", CValue::Str(self.note())),
            ("number", CValue::Str(self.number.to_string())),
        ])
    }

    pub const fn is_changed(&self) -> bool {
        matches!(self.at, AtBalloon::Other { .. })
    }
}

fn shown(text: &str) -> String {
    let mut out: String = text.chars().take(SHOWN).flat_map(char::escape_debug).collect();
    if text.chars().count() > SHOWN {
        out.push_str("...");
    }
    out
}

/// The texts of a sheet: each line once, with its place.
struct Lines {
    all: Vec<(SheetRect, String)>,
    /// What the notes say about units and general tolerances. Both are part of a callout that states none.
    general: BTreeSet<String>,
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Reader<'a> {
    drawings: &'a DrawingStore,
    blobs: &'a dyn DrawingBlobBackend,
    sheets: BTreeMap<SheetId, Option<Lines>>,
    general: BTreeMap<DrawingRevId, Option<BTreeSet<String>>>,
}

impl Reader<'_> {
    /// `None` if the sheet cannot be read.
    fn lines(&mut self, sheet: SheetId) -> Option<&Lines> {
        let (drawings, blobs) = (self.drawings, self.blobs);
        let read = || {
            let params = ExtractDrawingTextParams { sheet, include_frame_boxes: true };
            let page = extract_drawing_page(drawings, blobs, &params).ok()?;
            let drawn = Drawn { segments: &page.segments, words: &page.words, complete: !page.segments_cut };
            let parsed = parse_sheet(&page.map, drawn, None).ok()?;
            // Two requirements of one line have the same text and the same place.
            let mut all: BTreeMap<Vec<u32>, (SheetRect, String)> = BTreeMap::new();
            let mut general = BTreeSet::new();
            for c in &parsed.callouts {
                let text = plain(c.raw_text.untrusted_value().as_str());
                all.insert(c.run_ids.clone(), (c.bbox, text));
            }
            for n in &parsed.notes {
                let text = plain(n.raw_text.untrusted_value().as_str());
                if n.tag != NoteTag::NoteOnly {
                    general.insert(text.clone());
                }
                all.insert(n.run_ids.clone(), (n.bbox, text));
            }
            Some(Lines { all: all.into_values().collect(), general })
        };
        self.sheets.entry(sheet).or_insert_with(read).as_ref()
    }

    /// The notes on units and general tolerances of all sheets.
    fn general(&mut self, rev: DrawingRevId) -> Option<BTreeSet<String>> {
        if let Some(known) = self.general.get(&rev) {
            return known.clone();
        }
        let sheets = self.drawings.get_revision(rev).map(|r| r.sheets.clone()).unwrap_or_default();
        let mut all = Some(BTreeSet::new());
        for sheet in sheets {
            all = match (all, self.lines(sheet)) {
                (Some(mut all), Some(lines)) => {
                    all.extend(lines.general.iter().cloned());
                    Some(all)
                }
                _ => None,
            };
        }
        self.general.insert(rev, all.clone());
        all
    }

    fn has_text(&mut self, sheet: SheetId) -> bool {
        self.lines(sheet).is_some_and(|lines| !lines.all.is_empty())
    }

    /// The text at a point, and those right beside it.
    fn at(&mut self, sheet: SheetId, point: SheetPoint) -> Option<(String, Vec<String>)> {
        let lines = self.lines(sheet)?;
        let on: Vec<&(SheetRect, String)> = lines.all.iter().filter(|(area, _)| is_on(*area, point)).collect();
        if on.is_empty() {
            return None;
        }
        let is_in = |area: &SheetRect| on.iter().any(|(on, _)| on == area);
        let near = |area: &SheetRect| !is_in(area) && on.iter().any(|(on, _)| is_near(*on, *area));
        let mut beside: Vec<String> =
            lines.all.iter().filter(|(area, _)| near(area)).map(|(_, text)| text.clone()).collect();
        let mut on: Vec<&str> = on.iter().map(|(_, text)| text.as_str()).collect();
        on.sort_unstable();
        beside.sort_unstable();
        Some((on.join(" / "), beside))
    }
}

/// Each carried balloon with the one that it was copied from and the revision of that one, and the balloons that a
/// person linked to another characteristic since.
struct Origins {
    from: BTreeMap<BalloonId, (BalloonId, DrawingRevId)>,
    linked: BTreeSet<BalloonId>,
}

impl Origins {
    fn new(drawings: &DrawingStore, register: &BalloonRegister) -> Origins {
        let mut from = BTreeMap::new();
        for event in drawings.journal() {
            if let DrawingEvent::CarryDrawingBalloon(event) = event {
                from.extend(event.carried.iter().map(|(old, new)| (*new, (*old, event.from))));
            }
        }
        let linked = register.journal().iter().filter_map(|event| match event {
            BalloonEvent::Relink { balloon, .. } => Some(*balloon),
            _ => None,
        });
        Origins { from, linked: linked.collect() }
    }

    /// Where the characteristic of a balloon was read: the revision, and the balloon there or why it says nothing.
    /// `None` if that is the revision that the balloon is on.
    fn of(
        &self,
        register: &BalloonRegister,
        balloon: &Balloon,
    ) -> Option<(DrawingRevId, Result<Balloon, &'static str>)> {
        let mut found = None;
        let mut id = balloon.id;
        // Each step goes to an earlier carry. The count ends it in any case.
        for _ in 0..self.from.len() {
            if self.linked.contains(&id) {
                break;
            }
            let Some((before, rev)) = self.from.get(&id).copied() else { break };
            let Some(old) = register.get(before) else {
                return Some((rev, Err("the balloon there was removed")));
            };
            if old.characteristic != balloon.characteristic {
                return Some((rev, Err("the balloon there has another characteristic now")));
            }
            found = Some((rev, Ok(old.clone())));
            id = before;
        }
        found
    }
}

/// The balloons of a drawing revision whose characteristics are from an earlier one, by number.
pub fn carried(
    drawings: &DrawingStore,
    blobs: &dyn DrawingBlobBackend,
    register: &BalloonRegister,
    rev: DrawingRevId,
) -> Vec<Carried> {
    let mut read = Reader { drawings, blobs, sheets: BTreeMap::new(), general: BTreeMap::new() };
    let origins = Origins::new(drawings, register);
    let mut out = Vec::new();
    for balloon in register.list(rev) {
        let Some((from, old)) = origins.of(register, &balloon) else { continue };
        let label = drawings.get_revision(from).map(|r| r.revision_label.untrusted_value().as_str().to_string());
        let at = match old {
            Err(why) => AtBalloon::NotCompared(why),
            Ok(old) => {
                let was = read.at(old.sheet, old.anchor);
                let is = read.at(balloon.sheet, balloon.anchor);
                match (was, is) {
                    (Some((was, _)), Some((is, _))) if was != is => {
                        AtBalloon::Other { was: shown(&was), is: shown(&is) }
                    }
                    (Some((_, was)), Some((_, is))) if was != is => {
                        AtBalloon::NotCompared("the callout reads the same, and another text beside it differs")
                    }
                    (Some(_), Some(_)) => match (read.general(from), read.general(rev)) {
                        (Some(was), Some(is)) if was == is => AtBalloon::Same,
                        _ => AtBalloon::NotCompared(
                            "the callout reads the same, and the notes on units or general tolerances differ",
                        ),
                    },
                    (Some(_), None) if !read.has_text(balloon.sheet) => {
                        AtBalloon::NotCompared("no text of this sheet can be read")
                    }
                    (Some((was, _)), None) => AtBalloon::Other { was: shown(&was), is: "no text at all".to_owned() },
                    (None, _) => AtBalloon::NotCompared("no text can be read at the balloon there"),
                }
            }
        };
        out.push(Carried { balloon: balloon.id, number: balloon.number, from: label.unwrap_or_default(), at });
    }
    out
}
