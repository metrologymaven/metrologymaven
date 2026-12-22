//! Exact replay of `RPT.BALLOON.SHEET` journal events (`RPT.BALLOON.SHEET.IMPORT` AC-6,
//! `RPT.BALLOON.SHEET.CARRY` AC-4).
//!
//! Replay never reads the filesystem or generates fresh UUIDs: IDs come from the journal events
//! and source bytes come from the content-addressed blob backend (re-hashed on every read),
//! re-running `fid_io_draw::read_drawing_bytes` and confirming that every entity digest, sheet
//! ID, dimension and warning matches identically (`ReplayOutcome::Identical`).

use super::carry::replay_carry;
use super::command::AddDrawingResult;
use super::event::{canonical_digest, AddDrawingEvent, DrawingEvent};
use super::model::{compute_raster_bounds_cmm, DrawingRevision, DrawingSheet, ReaderWarning, SheetStatus};
use super::store::{digest_bytes, DrawingBlobBackend, DrawingStore};
use fid_io_draw::read_drawing_bytes;
use fid_replay::ReplayOutcome;
use fid_store::cas::BlobRef;
use std::collections::BTreeMap;

/// Outcome of an exact replay of drawing-sheet import and sizing events (`AC-6`).
#[derive(Debug, Clone)]
pub struct SheetReplayRun {
    pub outcome: ReplayOutcome,
    /// Index of the first event that failed exact replay, if any.
    pub first_mismatch: Option<usize>,
    /// Replayed store state up to the last identical event.
    pub store: DrawingStore,
}

/// Replays `events` in order against `blobs` without touching any external path or clock.
pub fn replay_exact(events: &[DrawingEvent], blobs: &dyn DrawingBlobBackend) -> SheetReplayRun {
    let mut store = DrawingStore::new();

    for (idx, ev) in events.iter().enumerate() {
        match replay_next(&mut store, blobs, ev) {
            Ok(()) => {}
            Err(outcome) => {
                return SheetReplayRun { outcome, first_mismatch: Some(idx), store };
            }
        }
    }

    SheetReplayRun { outcome: ReplayOutcome::Identical, first_mismatch: None, store }
}

/// Replays the event that follows those of `store`.
pub fn replay_next(
    store: &mut DrawingStore,
    blobs: &dyn DrawingBlobBackend,
    ev: &DrawingEvent,
) -> Result<(), ReplayOutcome> {
    match ev {
        DrawingEvent::AddDrawingBalloon(add) => {
            let AddDrawingEvent { drawing_rev, source_digest, source_blob_digest, sheet_ids, warnings, .. } =
                add.as_ref();
            let raw = blobs
                .get_blob(source_blob_digest)
                .map_err(|_| ReplayOutcome::Divergent)?
                .ok_or(ReplayOutcome::NotReplayable)?;
            if digest_bytes(&raw) != *source_digest {
                return Err(ReplayOutcome::Divergent);
            }
            let parsed = read_drawing_bytes(None, &raw).map_err(|_| ReplayOutcome::Divergent)?;
            if parsed.pages.len() != sheet_ids.len() {
                return Err(ReplayOutcome::Divergent);
            }
            let replayed_warnings: Vec<ReaderWarning> =
                parsed.warnings.into_iter().map(ReaderWarning::from_draw).collect();
            if replayed_warnings != *warnings {
                return Err(ReplayOutcome::Divergent);
            }

            let mut sheets = Vec::with_capacity(parsed.pages.len());
            for (page, &sid) in parsed.pages.into_iter().zip(sheet_ids.iter()) {
                let (status, width_cmm, height_cmm, image, px) = match page.raster {
                    Some(r) => {
                        let d = digest_bytes(&r.pixels);
                        // Verify raster blob exists in CAS and matches re-decoded pixel bytes.
                        let stored_pix = blobs
                            .get_blob(&d)
                            .map_err(|_| ReplayOutcome::Divergent)?
                            .ok_or(ReplayOutcome::NotReplayable)?;
                        if stored_pix != r.pixels {
                            return Err(ReplayOutcome::Divergent);
                        }
                        let st = if r.dpi.is_some() && page.width_cmm > 0 && page.height_cmm > 0 {
                            SheetStatus::Ready
                        } else {
                            SheetStatus::NeedsSize
                        };
                        (
                            st,
                            page.width_cmm,
                            page.height_cmm,
                            Some(BlobRef { digest: d, size: r.pixels.len() as u64 }),
                            Some((r.width, r.height)),
                        )
                    }
                    None => (SheetStatus::Ready, page.width_cmm, page.height_cmm, None, None),
                };
                sheets.push(DrawingSheet {
                    id: sid,
                    drawing_rev: *drawing_rev,
                    index: page.index,
                    width_cmm,
                    height_cmm,
                    status,
                    image,
                    px,
                });
            }

            restore_added(store, add, sheets)
        }
        DrawingEvent::SetSizeDrawingBalloon { sheet, size, width_cmm, height_cmm, result_digest } => {
            let existing = store.sheet(*sheet).ok_or(ReplayOutcome::Divergent)?.clone();
            let px = existing.px.ok_or(ReplayOutcome::Divergent)?;
            let (w, h) = compute_raster_bounds_cmm(px, *size).map_err(|_| ReplayOutcome::Divergent)?;
            if w != *width_cmm || h != *height_cmm {
                return Err(ReplayOutcome::Divergent);
            }
            let mut updated = existing;
            updated.width_cmm = w;
            updated.height_cmm = h;
            updated.status = SheetStatus::Ready;
            let got = canonical_digest(&updated.to_value()).map_err(|_| ReplayOutcome::Divergent)?;
            if got != *result_digest {
                return Err(ReplayOutcome::Divergent);
            }
            store.update_sheet_bounds(*sheet, w, h, ev.clone()).map_err(|_| ReplayOutcome::Divergent)?;
            Ok(())
        }
        DrawingEvent::CarryDrawingBalloon(ev) => {
            if replay_carry(store, ev) {
                Ok(())
            } else {
                Err(ReplayOutcome::Divergent)
            }
        }
    }
}

/// Takes an import with the sheets that it made, without reading the drawing again. The event has the
/// digest of the whole result, so other sheets than those of the import are a divergence.
pub fn restore_added(
    store: &mut DrawingStore,
    add: &AddDrawingEvent,
    sheets: Vec<DrawingSheet>,
) -> Result<(), ReplayOutcome> {
    let AddDrawingEvent { drawing_number, revision_label, sheet_ids, warnings, .. } = add;
    let (number, label) = (drawing_number.untrusted_value(), revision_label.untrusted_value());
    let own = sheets.iter().all(|s| s.drawing_rev == add.drawing_rev) && sheets.iter().map(|s| &s.id).eq(sheet_ids);
    if !own || store.has_revision_key(add.part_rev, number.as_str(), label.as_str()) {
        return Err(ReplayOutcome::Divergent);
    }
    let rev = DrawingRevision {
        id: add.drawing_rev,
        part_rev: add.part_rev,
        drawing_number: drawing_number.clone(),
        revision_label: revision_label.clone(),
        title: add.title.clone(),
        source_digest: add.source_digest,
        sheets: sheet_ids.clone(),
        warnings: warnings.clone(),
        carried_from: BTreeMap::new(),
    };
    let res = AddDrawingResult {
        drawing_rev: rev.clone(),
        sheets: sheets.clone(),
        warnings: warnings.clone(),
        committed: true,
    };
    let got = canonical_digest(&res.to_value()).map_err(|_| ReplayOutcome::Divergent)?;
    if got != add.result_digest {
        return Err(ReplayOutcome::Divergent);
    }
    store.insert_revision_and_sheets(rev, sheets, DrawingEvent::AddDrawingBalloon(Box::new(add.clone())));
    Ok(())
}
