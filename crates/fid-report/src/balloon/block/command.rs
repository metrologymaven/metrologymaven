//! `report.set_drawing_balloon@1`: parameters, handler and the `--json` dispatcher.

use super::payload::DrawingPayload;
use crate::balloon::sheet::SheetInfo;
use crate::doc::model::{obj, parse_canonical_uuid, CanonicalJson};
use crate::doc::{
    Block, KindRegistry, Op, ReportBackend, ReportError, ReportEvent, ReportId, StoredReport, SET_DRAWING_BALLOON,
};
use fid_canon::CValue;
use fid_project::Uuid;

/// Parameters: `{report, block, sheet, crop?, scale?, outcome_marking?, show_leaders?}`. The
/// command replaces the whole payload, so that what is left out gets its default: the whole
/// sheet, fitted to the frame, without marks and with leaders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetDrawingBalloon {
    pub report: Uuid,
    pub block: Uuid,
    pub payload: DrawingPayload,
}

impl SetDrawingBalloon {
    pub fn from_value(v: &CValue) -> Result<SetDrawingBalloon, ReportError> {
        let CValue::Obj(m) = v else { return Err(ReportError::BadParams("params is not an object")) };
        let mut m = m.clone();
        let mut id = |k: &'static str| match m.remove(k) {
            Some(CValue::Str(s)) => parse_canonical_uuid(&s).ok_or(ReportError::BadParams(k)),
            _ => Err(ReportError::BadParams(k)),
        };
        let (report, block) = (id("report")?, id("block")?);
        for (k, default) in [
            ("crop", CValue::Null),
            ("outcome_marking", CValue::Bool(false)),
            ("scale", CValue::Null),
            ("show_leaders", CValue::Bool(true)),
        ] {
            m.entry(k.to_string()).or_insert(default);
        }
        let payload = DrawingPayload::from_value(&CValue::Obj(m)).map_err(ReportError::InvalidBlockPayload)?;
        Ok(SetDrawingBalloon { report, block, payload })
    }
}

/// Everything that can fail, in this order: the report and the block (`report.not_found`), the
/// sheet, the crop and the kind of the block (`report.invalid_block_payload`, REQ-006).
fn plan(
    backend: &dyn ReportBackend,
    kinds: &KindRegistry,
    sheets: &dyn SheetInfo,
    p: &SetDrawingBalloon,
) -> Result<(StoredReport, ReportEvent, Block), ReportError> {
    let id = ReportId::new(p.report).ok_or(ReportError::NotFound(p.report))?;
    let report = backend.load(&id)?.ok_or(ReportError::NotFound(p.report))?.open(&id, kinds)?;
    let block = report.block(&p.block).ok_or(ReportError::NotFound(p.block))?.id();
    p.payload.region(sheets)?;
    let payload = CanonicalJson::new(&p.payload.to_value()).ok_or(ReportError::LimitExceeded("payload"))?;
    let op = Op::SetDrawingBalloon { report: id, block, payload };
    let next = op.apply(Some(report), kinds)?;
    let block = next.block(&p.block).cloned().ok_or(ReportError::NotFound(p.block))?;
    let stored = StoredReport::of(&next)?;
    let event = ReportEvent::new(op, stored.digest);
    Ok((stored, event, block))
}

/// `report.set_drawing_balloon@1` (`W2`): replaces the payload of a `drawing` block and journals
/// one event. A failed command commits and journals nothing (REQ-006).
pub fn set_drawing_balloon(
    backend: &mut dyn ReportBackend,
    kinds: &KindRegistry,
    sheets: &dyn SheetInfo,
    p: &SetDrawingBalloon,
) -> Result<Block, ReportError> {
    let (stored, event, block) = plan(&*backend, kinds, sheets, p)?;
    backend.commit(&event.report(), stored, event)?;
    Ok(block)
}

/// The `--dry-run` form: the same checks and the same block, with nothing committed.
pub fn preview_set_drawing_balloon(
    backend: &dyn ReportBackend,
    kinds: &KindRegistry,
    sheets: &dyn SheetInfo,
    p: &SetDrawingBalloon,
) -> Result<Block, ReportError> {
    plan(backend, kinds, sheets, p).map(|(.., block)| block)
}

/// Runs the command with `--json` parameters and returns its `--json` result, the block.
pub fn execute(
    command: &str,
    params: &CValue,
    backend: &mut dyn ReportBackend,
    kinds: &KindRegistry,
    sheets: &dyn SheetInfo,
) -> Result<CValue, ReportError> {
    if command != SET_DRAWING_BALLOON {
        return Err(ReportError::BadParams("unknown command"));
    }
    let b = set_drawing_balloon(backend, kinds, sheets, &SetDrawingBalloon::from_value(params)?)?;
    Ok(obj([
        ("block", CValue::Str(b.id().uuid().to_string())),
        ("kind", CValue::Str(b.kind().as_str().to_string())),
        ("kind_version", CValue::Str(b.kind_version().to_string())),
        ("payload", b.payload().value().clone()),
    ]))
}
