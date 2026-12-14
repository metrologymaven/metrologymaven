//! `report.propose_balloons@1`: reads the drawing and works out the proposals. It changes neither the
//! register nor the characteristics.

use super::convert::characteristic;
use super::error::ProposeError;
use super::model::{
    Origin, Proposal, Proposals, ProposeBalloons, Remark, SheetSummary, MAX_PROPOSALS, RASTER_NEEDS_OCR,
};
use super::place::Board;
use super::PROPOSE_BALLOONS;
use crate::balloon::auto_parse::{parse_sheet, NoteTag};
use crate::balloon::auto_text::{
    extract_drawing_text, DrawingTextMap, ExtractDrawingTextParams, PageKind, SheetRect, TextRun,
};
use crate::balloon::register::{canonical_digest, Balloon, BalloonRegister};
use crate::balloon::sheet::{DrawingBlobBackend, DrawingStore, SheetId, SheetInfo, SheetPoint};
use crate::doc::model::obj;
use fid_canon::{to_canonical_bytes, CValue};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeSet;

/// What the command reads.
#[derive(Clone, Copy)]
pub struct ProposeEnv<'a> {
    pub drawings: &'a DrawingStore,
    pub blobs: &'a dyn DrawingBlobBackend,
    /// The register of the branch that the proposals are for.
    pub register: &'a BalloonRegister,
}

/// Works out the proposals. The same drawing, register and parameters give the same result.
pub fn propose_balloons(env: &ProposeEnv<'_>, p: &ProposeBalloons) -> Result<Proposals, ProposeError> {
    let rev = env.drawings.get_revision(p.drawing_rev).ok_or(ProposeError::NotFound("drawing revision"))?;
    let mut sheets: Vec<SheetId> = rev.sheets.clone();
    if let Some(asked) = &p.sheets {
        let asked: BTreeSet<SheetId> = asked.iter().copied().collect();
        if asked.iter().any(|id| !sheets.contains(id)) {
            return Err(ProposeError::NotFound("sheet of the drawing revision"));
        }
        sheets.retain(|id| asked.contains(id));
    }
    for (candidate, c) in p.ocr_candidates.iter().enumerate() {
        if !sheets.contains(&c.sheet) {
            return Err(ProposeError::NotFound("sheet of an OCR candidate"));
        }
        let (w, h) = env.drawings.bounds(c.sheet).unwrap_or((-1, -1));
        let inside = |x, y| SheetPoint::new(x, y).inside(w, h);
        if !inside(c.bbox.x0, c.bbox.y0) || !inside(c.bbox.x1, c.bbox.y1) {
            return Err(ProposeError::OffSheet { candidate });
        }
    }

    let balloons = env.register.list(p.drawing_rev);
    let mut number = env.register.max_number(p.drawing_rev);
    let mut out =
        Proposals { drawing_rev: p.drawing_rev, dialect: p.dialect, proposals: Vec::new(), sheets: Vec::new() };
    for sheet in sheets {
        let here: Vec<&Balloon> = balloons.iter().filter(|b| b.sheet == sheet).collect();
        let summary = propose_sheet(env, p, sheet, &here, &mut number, &mut out.proposals)?;
        out.sheets.push(summary);
    }
    Ok(out)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn propose_sheet(
    env: &ProposeEnv<'_>,
    p: &ProposeBalloons,
    sheet: SheetId,
    balloons: &[&Balloon],
    number: &mut u32,
    proposals: &mut Vec<Proposal>,
) -> Result<SheetSummary, ProposeError> {
    let read = ExtractDrawingTextParams { sheet, include_frame_boxes: true };
    let mut map = extract_drawing_text(env.drawings, env.blobs, &read)?;
    let (from_ocr, repeated) = merge(&mut map, p);
    let parsed = parse_sheet(&map, p.default_unit)?;
    let mut summary = SheetSummary {
        sheet,
        page_kind: map.page_kind,
        notes: Vec::new(),
        other_lines: 0,
        stated_unit: parsed.stated_unit,
        already_ballooned: 0,
        off_sheet: 0,
        repeated_candidates: repeated,
        diagnostics: Vec::new(),
    };
    if map.page_kind == PageKind::RasterOnly && from_ocr.is_empty() {
        summary.diagnostics.push(RASTER_NEEDS_OCR);
    }
    let lines = parsed.callouts.iter().map(|c| c.bbox).chain(parsed.notes.iter().map(|n| n.bbox));
    let lines: Vec<SheetRect> = lines.collect();
    for note in parsed.notes {
        if note.tag == NoteTag::NoteOnly {
            summary.other_lines += 1;
        } else {
            summary.notes.push(note);
        }
    }
    // A raster sheet without a stated size has no places, but then it has no candidates either.
    let Some(bounds) = env.drawings.bounds(sheet).filter(|_| !parsed.callouts.is_empty()) else { return Ok(summary) };
    let mut board = Board::new(bounds, &lines);
    for b in balloons {
        board.add(b.anchor, b.label);
    }
    let mut rest = parsed.callouts.into_iter().peekable();
    while let Some(first) = rest.next() {
        // One line can hold several requirements.
        let mut line = vec![first];
        while let Some(c) = rest.next_if(|c| line.first().is_some_and(|f| f.run_ids == c.run_ids)) {
            line.push(c);
        }
        let Some(area) = line.first().map(|c| c.bbox) else { continue };
        let middle = SheetPoint::new(area.x0 + area.width() / 2, area.y0 + area.height() / 2);
        if !middle.inside(bounds.0, bounds.1) {
            summary.off_sheet += count(line.len());
            continue;
        }
        let on = |q: SheetPoint| (area.x0..=area.x1).contains(&q.x) && (area.y0..=area.y1).contains(&q.y);
        let there = balloons.iter().filter(|b| on(b.anchor)).count();
        if there >= line.len() {
            summary.already_ballooned += count(line.len());
            continue;
        }
        for callout in line {
            if proposals.len() >= MAX_PROPOSALS {
                return Err(ProposeError::LimitExceeded { limit: "proposals", max: MAX_PROPOSALS });
            }
            let ocr = callout.run_ids.iter().any(|id| from_ocr.contains(id));
            let place = board.place(area);
            let (characteristic, mut remarks) = characteristic(&callout, p.dialect);
            remarks.extend(ocr.then_some(Remark::OcrText));
            remarks.extend((there > 0).then_some(Remark::BalloonAtSamePlace));
            remarks.extend((!place.free).then_some(Remark::NoFreePlace));
            remarks.sort_unstable();
            *number =
                number.checked_add(1).ok_or(ProposeError::LimitExceeded { limit: "number", max: MAX_PROPOSALS })?;
            proposals.push(Proposal {
                number: *number,
                sheet,
                anchor: place.anchor,
                label: place.label,
                zone: p.zone_grid.and_then(|g| g.zone(middle, bounds)),
                origin: if ocr { Origin::OcrCandidate } else { Origin::VectorParse },
                callout,
                characteristic,
                remarks,
            });
        }
    }
    Ok(summary)
}

/// Adds the candidates of this sheet to its text, with the IDs that follow. A candidate that shares
/// more than half of its area with a text of the PDF is left out: the PDF is right.
fn merge(map: &mut DrawingTextMap, p: &ProposeBalloons) -> (BTreeSet<u32>, u32) {
    let vector = map.runs.len();
    let mut id = map.runs.iter().map(|r| r.id).max().unwrap_or(0);
    let (mut added, mut repeated) = (BTreeSet::new(), 0);
    for c in p.ocr_candidates.iter().filter(|c| c.sheet == map.sheet) {
        if map.runs.iter().take(vector).any(|r| mostly_the_same(r.bbox, c.bbox)) {
            repeated += 1;
            continue;
        }
        id = id.saturating_add(1);
        added.insert(id);
        map.runs.push(TextRun {
            id,
            text: c.text.clone(),
            bbox: c.bbox,
            font_h_cmm: c.font_h_cmm,
            angle_mdeg: c.angle_mdeg,
        });
    }
    (added, repeated)
}

/// Whether the area that two rectangles share is more than half of the area that either covers.
fn mostly_the_same(a: SheetRect, b: SheetRect) -> bool {
    let (x0, x1) = (a.x0.max(b.x0), a.x1.min(b.x1));
    let (y0, y1) = (a.y0.max(b.y0), a.y1.min(b.y1));
    if x0 >= x1 || y0 >= y1 {
        return false;
    }
    let size = |x0: i64, y0: i64, x1: i64, y1: i64| i128::from(x1.abs_diff(x0)) * i128::from(y1.abs_diff(y0));
    let shared = size(x0, y0, x1, y1);
    shared * 3 > size(a.x0, a.y0, a.x1, a.y1) + size(b.x0, b.y0, b.x1, b.y1)
}

/// The journal event: what was asked, and the SHA-256 of the result. The result itself is worked
/// out again when it is needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposeEvent {
    pub params: ProposeBalloons,
    pub result_digest: Digest,
}

impl ProposeEvent {
    /// The event of a call and its result.
    pub fn new(params: ProposeBalloons, result: &Proposals) -> Result<ProposeEvent, ProposeError> {
        let result_digest = canonical_digest(&result.to_value()).map_err(|_| ProposeError::Event("encode"))?;
        Ok(ProposeEvent { params, result_digest })
    }

    /// The canonical machine form.
    pub fn to_value(&self) -> CValue {
        obj([
            ("kind", CValue::Str(PROPOSE_BALLOONS.to_string())),
            ("params", self.params.to_value()),
            ("result_digest", CValue::Str(self.result_digest.to_string())),
        ])
    }

    /// Reads an event back; exactly the form that [`ProposeEvent::to_value`] writes.
    pub fn from_value(v: &CValue) -> Result<ProposeEvent, ProposeError> {
        let CValue::Obj(m) = v else { return Err(ProposeError::Event("not an object")) };
        let (Some(params), Some(CValue::Str(digest))) = (m.get("params"), m.get("result_digest")) else {
            return Err(ProposeError::Event("keys"));
        };
        let params = ProposeBalloons::from_value(params).map_err(|_| ProposeError::Event("params"))?;
        let result_digest = Digest::parse(digest).map_err(|_| ProposeError::Event("result_digest"))?;
        let event = ProposeEvent { params, result_digest };
        let bytes = |v: &CValue| to_canonical_bytes(v).map_err(|_| ProposeError::Event("encode"));
        if bytes(&event.to_value())? != bytes(v)? {
            return Err(ProposeError::Event("not in its one form"));
        }
        Ok(event)
    }

    /// Works the proposals out again. `env` has the state from before the command.
    pub fn replay(&self, env: &ProposeEnv<'_>) -> ReplayOutcome {
        let again = propose_balloons(env, &self.params).and_then(|r| ProposeEvent::new(self.params.clone(), &r));
        if again.is_ok_and(|a| a == *self) {
            ReplayOutcome::Identical
        } else {
            ReplayOutcome::Divergent
        }
    }
}

/// The wire form of [`propose_balloons`]: the result and its event.
pub fn execute(env: &ProposeEnv<'_>, params: &CValue) -> Result<(Proposals, ProposeEvent), ProposeError> {
    let params = ProposeBalloons::from_value(params)?;
    let result = propose_balloons(env, &params)?;
    let event = ProposeEvent::new(params, &result)?;
    Ok((result, event))
}
