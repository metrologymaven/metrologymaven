//! Balloons that were carried from an earlier revision of the drawing, held against the drawing that they are on.
//!
//! Carrying copies the number, the place and the link to the characteristic. What the characteristic asks for was
//! read from the earlier revision, and the new one may ask for something else at the same place. The two texts are
//! compared as they are drawn, so this says nothing about a callout that nobody can read, such as one in a scan.

use super::command::{is_near, is_on};
use crate::balloon::auto_parse::{parse_sheet, Drawn, NoteTag};
use crate::balloon::auto_text::{extract_drawing_page, ExtractDrawingTextParams, SheetRect};
use crate::balloon::register::{BalloonEvent, BalloonRegister};
use crate::balloon::sheet::{BalloonId, DrawingBlobBackend, DrawingRevId, DrawingStore, SheetId, SheetPoint};
use crate::doc::model::obj;
use fid_canon::CValue;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Most characters of a callout in a message.
const SHOWN: usize = 80;

/// What the drawing says at a carried balloon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtBalloon {
    /// The same text as on the revision that the characteristic is from. Another text of the drawing may differ, such
    /// as the date in the title block or a general tolerance in words that nobody knows here.
    Same { others_differ: bool },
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
            AtBalloon::Same { others_differ } => {
                let but = if *others_differ { "; other texts of the drawing differ and were not compared" } else { "" };
                format!("taken from drawing revision {from}, where the callout reads the same{but}")
            }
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
    /// What the notes say about units and general tolerances, which are part of a callout that states none, and every
    /// other note.
    notes: Notes,
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Blanks say nothing: another export of the same drawing can have others.
fn same_text(a: &str, b: &str) -> bool {
    let bare = |text: &str| text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    bare(a) == bare(b)
}

/// The texts at a point, and those right beside them.
struct At {
    on: String,
    beside: String,
}

/// The notes of all sheets of a drawing, without blanks.
#[derive(Clone, Default)]
struct Notes {
    general: BTreeSet<String>,
    others: BTreeSet<String>,
}

struct Reader<'a> {
    drawings: &'a DrawingStore,
    blobs: &'a dyn DrawingBlobBackend,
    sheets: BTreeMap<SheetId, Option<Lines>>,
    whole: BTreeMap<DrawingRevId, Option<Rc<Notes>>>,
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
            let mut notes = Notes::default();
            for c in &parsed.callouts {
                let text = plain(c.raw_text.untrusted_value().as_str());
                all.insert(c.run_ids.clone(), (c.bbox, text));
            }
            for n in &parsed.notes {
                let text = plain(n.raw_text.untrusted_value().as_str());
                let bare: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let list = if n.tag == NoteTag::NoteOnly { &mut notes.others } else { &mut notes.general };
                list.insert(bare);
                all.insert(n.run_ids.clone(), (n.bbox, text));
            }
            Some(Lines { all: all.into_values().collect(), notes })
        };
        self.sheets.entry(sheet).or_insert_with(read).as_ref()
    }

    /// The notes of all sheets. `None` if one of them cannot be read.
    fn whole(&mut self, rev: DrawingRevId) -> Option<Rc<Notes>> {
        if let Some(known) = self.whole.get(&rev) {
            return known.clone();
        }
        let sheets = self.drawings.get_revision(rev).map(|r| r.sheets.clone()).unwrap_or_default();
        let mut all = Some(Notes::default());
        for sheet in sheets {
            all = match (all, self.lines(sheet)) {
                (Some(mut all), Some(lines)) => {
                    all.general.extend(lines.notes.general.iter().cloned());
                    all.others.extend(lines.notes.others.iter().cloned());
                    Some(all)
                }
                _ => None,
            };
        }
        let all = all.map(Rc::new);
        self.whole.insert(rev, all.clone());
        all
    }

    fn has_text(&mut self, sheet: SheetId) -> bool {
        self.lines(sheet).is_some_and(|lines| !lines.all.is_empty())
    }

    /// The text at a point, and those right beside it.
    fn at(&mut self, sheet: SheetId, point: SheetPoint) -> Option<At> {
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
        Some(At { on: on.join(" / "), beside: beside.join(" / ") })
    }
}

/// A balloon as it was at one place of the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    sheet: SheetId,
    anchor: SheetPoint,
}

/// Where the characteristic of each balloon was read: the revision, and the place of the balloon there when it was
/// carried away. What happened to the old balloon since says nothing about the characteristic. A balloon that was
/// made on its revision, or linked to a characteristic by hand since, has none.
fn origins(register: &BalloonRegister) -> BTreeMap<BalloonId, (DrawingRevId, Place)> {
    let mut places: BTreeMap<BalloonId, Place> = BTreeMap::new();
    let mut origins: BTreeMap<BalloonId, (DrawingRevId, Place)> = BTreeMap::new();
    for event in register.journal() {
        match event {
            BalloonEvent::Add(e) => {
                places.insert(e.id, Place { sheet: e.sheet, anchor: e.anchor });
            }
            BalloonEvent::AddChar(e) => {
                places.insert(e.balloon.id, Place { sheet: e.balloon.sheet, anchor: e.balloon.anchor });
            }
            BalloonEvent::Move { balloon, sheet, anchor, .. } => {
                if let Some(place) = places.get_mut(balloon) {
                    place.sheet = sheet.unwrap_or(place.sheet);
                    place.anchor = anchor.unwrap_or(place.anchor);
                }
            }
            BalloonEvent::Relink { balloon, .. } => {
                origins.remove(balloon);
            }
            BalloonEvent::Carry(e) => {
                let sheets: BTreeMap<SheetId, SheetId> = e.sheet_map.iter().copied().collect();
                for (old, new) in &e.carried {
                    let Some(place) = places.get(old).copied() else { continue };
                    let origin = origins.get(old).copied().unwrap_or((e.from, place));
                    origins.insert(*new, origin);
                    let sheet = sheets.get(&place.sheet).copied().unwrap_or(place.sheet);
                    places.insert(*new, Place { sheet, anchor: place.anchor });
                }
            }
            BalloonEvent::Renumber { .. } | BalloonEvent::Remove { .. } => {}
        }
    }
    origins
}

/// The balloons of a drawing revision whose characteristics are from an earlier one, by number.
pub fn carried(
    drawings: &DrawingStore,
    blobs: &dyn DrawingBlobBackend,
    register: &BalloonRegister,
    rev: DrawingRevId,
) -> Vec<Carried> {
    let mut read = Reader { drawings, blobs, sheets: BTreeMap::new(), whole: BTreeMap::new() };
    let origins = origins(register);
    let mut out = Vec::new();
    for balloon in register.list(rev) {
        let Some((from, old)) = origins.get(&balloon.id).copied() else { continue };
        let label = drawings.get_revision(from).map(|r| r.revision_label.untrusted_value().as_str().to_string());
        let was = read.at(old.sheet, old.anchor);
        let is = read.at(balloon.sheet, balloon.anchor);
        let at = match (was, is) {
            (Some(was), Some(is)) if !same_text(&was.on, &is.on) => {
                AtBalloon::Other { was: shown(&was.on), is: shown(&is.on) }
            }
            (Some(was), Some(is)) if !same_text(&was.beside, &is.beside) => {
                AtBalloon::NotCompared("the callout reads the same, and another text beside it differs")
            }
            (Some(_), Some(_)) => match (read.whole(from), read.whole(rev)) {
                (Some(was), Some(is)) if was.general != is.general => AtBalloon::NotCompared(
                    "the callout reads the same, and the notes on units or general tolerances differ",
                ),
                (Some(was), Some(is)) => AtBalloon::Same { others_differ: was.others != is.others },
                _ => AtBalloon::NotCompared("the callout reads the same, and another sheet cannot be read"),
            },
            (Some(_), None) if !read.has_text(balloon.sheet) => {
                AtBalloon::NotCompared("no text of this sheet can be read")
            }
            (Some(was), None) => AtBalloon::Other { was: shown(&was.on), is: "no text at all".to_owned() },
            (None, _) => AtBalloon::NotCompared("no text can be read at the balloon there"),
        };
        out.push(Carried { balloon: balloon.id, number: balloon.number, from: label.unwrap_or_default(), at });
    }
    out
}
