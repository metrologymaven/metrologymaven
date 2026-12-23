//! `report.propose_balloons@1`: reads the drawing and works out the proposals. It changes neither the
//! register nor the characteristics.

use super::adopt::source;
use super::carried::carried;
use super::convert::characteristic;
use super::error::ProposeError;
use super::model::{
    Origin, Proposal, Proposals, ProposeBalloons, Remark, SheetSummary, MAX_PROPOSALS, RASTER_NEEDS_OCR,
};
use super::place::Board;
use super::PROPOSE_BALLOONS;
use crate::balloon::auto_parse::{parse_sheet, Confidence, Drawn, ParsedCallout, ParsedSheet, Reason};
use crate::balloon::auto_text::{
    extract_drawing_page, DrawingTextMap, ExtractDrawingTextParams, PageKind, SheetRect, TextRun,
};
use crate::balloon::register::{canonical_digest, Balloon, BalloonRegister};
use crate::balloon::sheet::{BalloonId, DrawingBlobBackend, DrawingStore, SheetId, SheetInfo, SheetPoint};
use crate::doc::model::obj;
use fid_canon::{to_canonical_bytes, CValue};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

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
    let changed = carried(env.drawings, env.blobs, env.register, p.drawing_rev);
    let changed: BTreeSet<BalloonId> = changed.iter().filter(|c| c.is_changed()).map(|c| c.balloon).collect();
    let mut number = env.register.max_number(p.drawing_rev);
    let mut out =
        Proposals { drawing_rev: p.drawing_rev, dialect: p.dialect, proposals: Vec::new(), sheets: Vec::new() };
    for sheet in sheets {
        let here: Vec<&Balloon> = balloons.iter().filter(|b| b.sheet == sheet).collect();
        let summary = propose_sheet(env, p, sheet, (&here, &changed), &mut number, &mut out.proposals)?;
        out.sheets.push(summary);
    }
    Ok(out)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Coordinates are cut to this, far outside of any sheet, so that sums and products cannot overflow.
const FAR: i64 = 1_000_000_000;

fn cut(r: SheetRect) -> SheetRect {
    let [x0, y0, x1, y1] = [r.x0, r.y0, r.x1, r.y1].map(|c| c.clamp(-FAR, FAR));
    SheetRect { x0, y0, x1, y1 }
}

fn middle(r: SheetRect) -> SheetPoint {
    let r = cut(r);
    SheetPoint::new((r.x0 + r.x1).div_euclid(2), (r.y0 + r.y1).div_euclid(2))
}

/// Whether a point is in the area of a callout.
pub(super) fn is_on(area: SheetRect, p: SheetPoint) -> bool {
    (area.x0..=area.x1).contains(&p.x) && (area.y0..=area.y1).contains(&p.y)
}

/// The callouts of one line: it can hold several requirements.
struct CalloutLine {
    area: SheetRect,
    callouts: Vec<ParsedCallout>,
}

fn by_line(callouts: Vec<ParsedCallout>) -> Vec<CalloutLine> {
    let mut lines: Vec<CalloutLine> = Vec::new();
    for c in callouts {
        match lines.last_mut() {
            Some(l) if l.callouts.first().is_some_and(|f| f.run_ids == c.run_ids) => l.callouts.push(c),
            _ => lines.push(CalloutLine { area: c.bbox, callouts: vec![c] }),
        }
    }
    lines
}

fn propose_sheet(
    env: &ProposeEnv<'_>,
    p: &ProposeBalloons,
    sheet: SheetId,
    (balloons, changed): (&[&Balloon], &BTreeSet<BalloonId>),
    number: &mut u32,
    proposals: &mut Vec<Proposal>,
) -> Result<SheetSummary, ProposeError> {
    let read = ExtractDrawingTextParams { sheet, include_frame_boxes: true };
    let page = extract_drawing_page(env.drawings, env.blobs, &read)?;
    let drawn = Drawn { segments: &page.segments, words: &page.words, complete: !page.segments_cut };
    let mut map = page.map;
    let bounds = env.drawings.bounds(sheet);
    let (on_sheet, off_sheet): (Vec<TextRun>, Vec<TextRun>) =
        map.runs.into_iter().partition(|r| bounds.is_none_or(|(w, h)| middle(r.bbox).inside(w, h)));
    map.runs = on_sheet;
    let of_pdf = parse_sheet(&map, drawn, p.default_unit)?;
    let ocr = merge(&mut map, p);
    let mut parsed = if ocr.added.is_empty() { of_pdf.clone() } else { parse_sheet(&map, drawn, p.default_unit)? };
    let by_ocr = if ocr.added.is_empty() { Influence::default() } else { Influence::new(&of_pdf, &mut parsed, &ocr) };
    let mut summary = SheetSummary {
        sheet,
        size: bounds,
        page_kind: map.page_kind,
        notes: Vec::new(),
        stated_unit: parsed.stated_unit,
        already_ballooned: 0,
        off_sheet: count(off_sheet.len()),
        repeated_candidates: ocr.left_out,
        diagnostics: Vec::new(),
        warnings: map.warnings,
    };
    if map.page_kind == PageKind::RasterOnly && ocr.added.is_empty() {
        summary.diagnostics.push(RASTER_NEEDS_OCR);
    }
    let texts = parsed.callouts.iter().map(|c| c.bbox).chain(parsed.notes.iter().map(|n| n.bbox));
    let texts: Vec<SheetRect> = texts.collect();
    let low = parsed.callouts.iter().filter(|c| c.confidence == Confidence::Low).map(|c| c.bbox);
    let unread: Vec<SheetRect> = parsed.notes.iter().map(|n| n.bbox).chain(low).collect();
    summary.notes = parsed.notes;
    // A raster sheet without a stated size has no places, but then it has no candidates either.
    let Some(bounds) = bounds.filter(|_| !parsed.callouts.is_empty()) else { return Ok(summary) };
    let mut board = Board::new(bounds, &texts);
    for b in balloons {
        board.add(b.anchor, b.label);
    }
    let lines = by_line(parsed.callouts);
    // One of an earlier revision with another text is no balloon of this callout.
    let own: Vec<&Balloon> = balloons.iter().filter(|b| !changed.contains(&b.id)).copied().collect();
    let done = already_there(&lines, &own);
    for (line, done) in lines.into_iter().zip(done) {
        if done {
            summary.already_ballooned += count(line.callouts.len());
            continue;
        }
        let area = line.area;
        let there: Vec<BalloonId> = balloons.iter().filter(|b| is_on(area, b.anchor)).map(|b| b.id).collect();
        let near = unread.iter().any(|t| *t != area && is_near(area, *t))
            || line.callouts.iter().any(|c| c.reasons.contains(&Reason::UnparsedText));
        // Its next word may be beyond the edge of the sheet.
        let cut_off = off_sheet.iter().any(|r| is_near(area, r.bbox));
        for callout in line.callouts {
            if proposals.len() >= MAX_PROPOSALS {
                return Err(ProposeError::LimitExceeded { limit: "proposals", max: MAX_PROPOSALS });
            }
            let from_ocr = by_ocr.changed.contains(&callout.run_ids);
            let place = board.place(area);
            let (mut characteristic, mut remarks) = characteristic(&callout, p.dialect);
            let of = |lines: &BTreeSet<Vec<u32>>| lines.contains(&callout.run_ids);
            let unclear = cut_off || of(&by_ocr.torn) || of(&by_ocr.completed);
            let doubt = [(unclear, Remark::Unclear), (of(&by_ocr.disputed), Remark::OcrConflict)];
            for (_, why) in doubt.into_iter().filter(|(is, _)| *is) {
                characteristic = None;
                remarks.push(why);
            }
            remarks.extend(near.then_some(Remark::TextNear));
            remarks.extend(from_ocr.then_some(Remark::OcrText));
            remarks.extend((!there.is_empty()).then_some(Remark::BalloonAtSamePlace));
            remarks.extend((!place.free).then_some(Remark::NoFreePlace));
            let other = there.iter().any(|b| changed.contains(b));
            remarks.extend(other.then_some(Remark::CalloutChanged));
            remarks.sort_unstable();
            remarks.dedup();
            let origin = if from_ocr { Origin::OcrCandidate } else { Origin::VectorParse };
            // Whoever adds it as it is keeps the text of the drawing and for how many features it stands.
            if let Some(characteristic) = &mut characteristic {
                characteristic.ext_attrs.extend(source(&callout, origin));
            }
            *number =
                number.checked_add(1).ok_or(ProposeError::LimitExceeded { limit: "number", max: MAX_PROPOSALS })?;
            proposals.push(Proposal {
                number: *number,
                sheet,
                anchor: place.anchor,
                label: place.label,
                zone: p.zone_grid.and_then(|g| g.zone(middle(area), bounds)),
                origin,
                callout,
                characteristic,
                remarks,
                balloons: there.clone(),
            });
        }
    }
    Ok(summary)
}

/// Which lines have their balloons already. A balloon can be on two lines that touch each other. Such lines
/// are done together: as long as balloons are missing, each that has not enough of its own is open.
fn already_there(lines: &[CalloutLine], balloons: &[&Balloon]) -> Vec<bool> {
    let mut own = vec![0_usize; lines.len()];
    // For each balloon on several lines, these lines. Then the lines that hang together, with the number of
    // balloons that they share.
    let mut groups: Vec<(BTreeSet<usize>, usize)> = Vec::new();
    for b in balloons {
        let on = lines.iter().enumerate().filter(|(_, l)| is_on(l.area, b.anchor)).map(|(i, _)| i);
        let mut on: BTreeSet<usize> = on.collect();
        if let (1, Some(n)) = (on.len(), on.first().and_then(|i| own.get_mut(*i))) {
            *n += 1;
        } else if !on.is_empty() {
            let mut shared = 1;
            groups.retain(|(lines, n)| {
                let apart = lines.is_disjoint(&on);
                if !apart {
                    on.extend(lines);
                    shared += n;
                }
                apart
            });
            groups.push((on, shared));
        }
    }
    let needed = |i: usize| lines.get(i).map_or(0, |l| l.callouts.len());
    let has = |i: usize| own.get(i).copied().unwrap_or(0);
    let mut done: Vec<bool> = (0..lines.len()).map(|i| has(i) >= needed(i)).collect();
    for (group, shared) in groups {
        let missing: usize = group.iter().map(|i| needed(*i).saturating_sub(has(*i))).sum();
        if missing <= shared {
            for i in group {
                if let Some(d) = done.get_mut(i) {
                    *d = true;
                }
            }
        }
    }
    done
}

/// Whether a text is so close to a callout that it may belong to it: one letter height away, or four along
/// the text.
pub(super) fn is_near(callout: SheetRect, text: SheetRect) -> bool {
    let (a, b) = (cut(callout), cut(text));
    let h = a.width().min(a.height());
    let (dx, dy) = if a.width() >= a.height() { (4 * h, h) } else { (h, 4 * h) };
    a.x0 - dx < b.x1 && b.x0 < a.x1 + dx && a.y0 - dy < b.y1 && b.y0 < a.y1 + dy
}

/// What was done with the OCR candidates of a sheet.
#[derive(Default)]
struct Merged {
    /// The IDs that they got.
    added: BTreeSet<u32>,
    /// The ones of those that lie on another one with a different text.
    disputed: BTreeSet<u32>,
    left_out: u32,
}

/// Adds the candidates of this sheet to its text, with the IDs that follow. A candidate that lies on a text
/// of the PDF is left out: the PDF is right, and a part of a callout must not take the place of another.
fn merge(map: &mut DrawingTextMap, p: &ProposeBalloons) -> Merged {
    let of_pdf = map.runs.len();
    let mut id = map.runs.iter().map(|r| r.id).max().unwrap_or(0);
    let mut out = Merged::default();
    for c in p.ocr_candidates.iter().filter(|c| c.sheet == map.sheet) {
        let (pdf, others) = map.runs.split_at(of_pdf);
        let same = |r: &TextRun| r.text == c.text && lie_on_each_other(r.bbox, c.bbox);
        if pdf.iter().any(|r| lie_on_each_other(r.bbox, c.bbox)) || others.iter().any(same) {
            out.left_out += 1;
            continue;
        }
        id = id.saturating_add(1);
        let on = others.iter().filter(|r| lie_on_each_other(r.bbox, c.bbox)).map(|r| r.id);
        let on: Vec<u32> = on.collect();
        out.disputed.extend((!on.is_empty()).then_some(id));
        out.disputed.extend(on);
        out.added.insert(id);
        map.runs.push(TextRun {
            id,
            text: c.text.clone(),
            bbox: c.bbox,
            font_h_cmm: c.font_h_cmm,
            angle_mdeg: c.angle_mdeg,
        });
    }
    out
}

/// Whether two rectangles share more than a quarter of the smaller one.
fn lie_on_each_other(a: SheetRect, b: SheetRect) -> bool {
    // A rectangle without a width or height is a point of one.
    let [a, b] = [a, b].map(cut).map(|r| SheetRect { x1: r.x1.max(r.x0 + 1), y1: r.y1.max(r.y0 + 1), ..r });
    let (w, h) = (a.x1.min(b.x1) - a.x0.max(b.x0), a.y1.min(b.y1) - a.y0.max(b.y0));
    let size = |w: i64, h: i64| i128::from(w) * i128::from(h);
    w > 0 && h > 0 && size(w, h) * 4 > size(a.width(), a.height()).min(size(b.width(), b.height()))
}

/// The lines, by their runs, that are not only from the PDF.
#[derive(Default)]
struct Influence {
    /// With a candidate in them, or read in another way because of one.
    changed: BTreeSet<Vec<u32>>,
    /// Without a text of the PDF that belongs to the line when there are no candidates.
    torn: BTreeSet<Vec<u32>>,
    /// With a candidate that lies on another one.
    disputed: BTreeSet<Vec<u32>>,
    /// With a callout of the PDF that was complete without the candidates. It is never ready with them: a
    /// text that a program read from the picture does not change what the drawing says.
    completed: BTreeSet<Vec<u32>>,
}

impl Influence {
    /// Compares what was read with the candidates to what was read without them. A callout of the PDF keeps
    /// the unit that it has without them, so that a note in a candidate does not change it.
    fn new(of_pdf: &ParsedSheet, with: &mut ParsedSheet, ocr: &Merged) -> Influence {
        let mut before: BTreeMap<&[u32], Vec<&ParsedCallout>> = BTreeMap::new();
        let mut line_of: BTreeMap<u32, &[u32]> = BTreeMap::new();
        for c in &of_pdf.callouts {
            before.entry(&c.run_ids).or_default().push(c);
        }
        let lines = of_pdf.callouts.iter().map(|c| &c.run_ids).chain(of_pdf.notes.iter().map(|n| &n.run_ids));
        for line in lines {
            line_of.extend(line.iter().map(|id| (*id, line.as_slice())));
        }
        let but_unit = |c: &ParsedCallout| {
            let of_unit = [Reason::MissingUnit, Reason::UnitConflict, Reason::InchStyle];
            let reasons: Vec<Reason> = c.reasons.iter().copied().filter(|r| !of_unit.contains(r)).collect();
            (c.requirement.clone(), c.count, reasons)
        };
        let mut out = Influence::default();
        let mut place: BTreeMap<Vec<u32>, usize> = BTreeMap::new();
        for c in &mut with.callouts {
            let runs: BTreeSet<u32> = c.run_ids.iter().copied().collect();
            let n = place.entry(c.run_ids.clone()).or_default();
            let was = before.get(c.run_ids.as_slice()).and_then(|b| b.get(*n));
            *n += 1;
            match was {
                Some(was) if but_unit(was) == but_unit(c) => *c = (*was).clone(),
                _ => {
                    out.changed.insert(c.run_ids.clone());
                }
            }
            let whole = |id: &u32| line_of.get(id).is_none_or(|line| line.iter().all(|id| runs.contains(id)));
            if !runs.iter().all(whole) {
                out.torn.insert(c.run_ids.clone());
            }
            if !runs.is_disjoint(&ocr.disputed) {
                out.disputed.insert(c.run_ids.clone());
            }
        }
        for line in before.iter().filter(|(_, b)| b.iter().all(|c| c.confidence != Confidence::Low)) {
            let is_part = |c: &&ParsedCallout| c.run_ids.iter().any(|id| line.0.contains(id));
            let now: BTreeSet<Vec<u32>> = with.callouts.iter().filter(is_part).map(|c| c.run_ids.clone()).collect();
            out.completed.extend(now.iter().filter(|runs| out.changed.contains(*runs)).cloned());
            // With the candidates it is only a note.
            if now.is_empty() {
                out.changed.insert(line.0.to_vec());
                out.completed.insert(line.0.to_vec());
                with.callouts.extend(line.1.iter().map(|c| (*c).clone()));
            }
        }
        with.callouts.sort_by_key(|c| (c.bbox.y0, c.bbox.x0, c.run_ids.first().copied()));
        out
    }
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
