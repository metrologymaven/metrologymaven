//! Placement changes share one checked command path and one event per edit.
//! Each edit starts from the report's current frame state. Neither the command
//! nor replay replaces the report or re-evaluates any measurement.

mod cli;
mod defs;
mod event;

pub use defs::command_defs;
pub use event::EditEvent;
pub(crate) use event::{is_edit_event, replay_step};

use super::arrange;
use super::flow::BreakRule;
use super::frame::{FrameBackend, ReportFrames};
use super::page::{LayoutBackend, LayoutError, MemoryProject, ReportLayout};
use crate::doc::model::{obj, parse_canonical_uuid};
use crate::doc::{is_v7, KindRegistry, Report, ReportBackend, ReportError, ReportId, MAX_BLOCKS};
use fid_canon::CValue;
use fid_project::{uuid_v7, ObservationSource, Uuid};
use std::collections::BTreeMap;

pub const ALIGN: &str = "report.align_block_layout@1";
pub const GROUP: &str = "report.group_block_layout@1";
pub const ORDER: &str = "report.order_block_layout@1";
pub const SET_BREAK: &str = "report.set_break_block_layout@1";

/// Only the grouping operation requires a new ID. Replay uses its recorded ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Align { blocks: Vec<Uuid>, mode: String, reference: String },
    Group { blocks: Vec<Uuid>, group: Uuid },
    Ungroup { group: Uuid },
    Order { block: Uuid, op: String },
    Break { block: Uuid, rule: BreakRule },
}

/// An atomic placement update. The backend must compare the report and prior
/// frame and page layout digests before publishing the new state and event.
pub trait EditBackend: FrameBackend {
    fn commit_edit(&mut self, frames: ReportFrames, event: EditEvent) -> Result<(), LayoutError>;
}

impl EditBackend for MemoryProject {
    fn commit_edit(&mut self, frames: ReportFrames, event: EditEvent) -> Result<(), LayoutError> {
        if self.load(&event.report)?.map(|r| r.digest) != Some(event.report_digest)
            || self.load_layout(&event.report)?.unwrap_or_default().digest()? != event.layout_digest
            || self.load_frames(&event.report)?.unwrap_or_default().digest()? != event.before
            || frames.digest()? != event.frames_digest
        {
            return Err(LayoutError::StoreInvalid("stale layout edit"));
        }
        self.journal.push(event.to_value());
        self.frames.insert(event.report, frames);
        Ok(())
    }
}

type Params = BTreeMap<String, CValue>;

fn text<'a>(m: &'a Params, key: &'static str) -> Result<&'a str, LayoutError> {
    match m.get(key) {
        Some(CValue::Str(s)) if !s.is_empty() && s.len() <= 36 => Ok(s),
        _ => Err(LayoutError::BadParams(key)),
    }
}

fn id(raw: &str) -> Result<Uuid, LayoutError> {
    parse_canonical_uuid(raw).filter(is_v7).ok_or(LayoutError::BadParams("expected UUIDv7"))
}

fn blocks(m: &Params) -> Result<Vec<Uuid>, LayoutError> {
    let Some(CValue::Arr(ids)) = m.get("blocks") else { return Err(LayoutError::BadParams("blocks")) };
    if ids.is_empty() || ids.len() > MAX_BLOCKS {
        return Err(LayoutError::LayoutInvalid { field: "blocks", reason: "selection_size" });
    }
    ids.iter()
        .map(|v| match v {
            CValue::Str(s) if s.len() == 36 => id(s),
            _ => Err(LayoutError::BadParams("blocks")),
        })
        .collect()
}

fn keys(m: &Params, allowed: &[&str]) -> Result<(), LayoutError> {
    if m.keys().all(|k| k == "report" || allowed.contains(&k.as_str())) {
        Ok(())
    } else {
        Err(LayoutError::BadParams("unknown edit parameter"))
    }
}

fn parse(command: &str, params: &CValue) -> Result<(ReportId, Edit), LayoutError> {
    let CValue::Obj(m) = params else { return Err(LayoutError::BadParams("expected edit parameters")) };
    let rid = id(text(m, "report")?)?;
    let report = ReportId::new(rid).ok_or(LayoutError::NotFound(rid))?;
    let edit = match command {
        ALIGN => {
            keys(m, &["blocks", "mode", "reference"])?;
            let reference = if m.contains_key("reference") { text(m, "reference")? } else { "selection" };
            Edit::Align { blocks: blocks(m)?, mode: text(m, "mode")?.into(), reference: reference.into() }
        }
        GROUP => match text(m, "action")? {
            "group" => {
                keys(m, &["action", "blocks"])?;
                Edit::Group { blocks: blocks(m)?, group: Uuid::NIL }
            }
            "ungroup" => {
                keys(m, &["action", "group"])?;
                Edit::Ungroup { group: id(text(m, "group")?)? }
            }
            _ => return Err(LayoutError::BadParams("action")),
        },
        ORDER => {
            keys(m, &["block", "op"])?;
            Edit::Order { block: id(text(m, "block")?)?, op: text(m, "op")?.into() }
        }
        SET_BREAK => {
            keys(m, &["block", "mode", "repeat_header_rows"])?;
            let count = if m.contains_key("repeat_header_rows") { text(m, "repeat_header_rows")? } else { "0" };
            let rule = BreakRule::from_value(&obj([
                ("mode", CValue::Str(text(m, "mode")?.into())),
                ("repeat_header_rows", CValue::Str(count.into())),
            ]))?;
            Edit::Break { block: id(text(m, "block")?)?, rule }
        }
        _ => return Err(LayoutError::BadParams("unknown placement command")),
    };
    Ok((report, edit))
}

fn apply(
    report: &Report,
    layout: &ReportLayout,
    frames: &mut ReportFrames,
    edit: &Edit,
) -> Result<CValue, LayoutError> {
    if let Edit::Break { block, rule } = edit {
        let target = report.block(block).ok_or(LayoutError::NotFound(*block))?;
        frames.breaks.insert(target.id(), *rule);
        return Ok(rule.to_value());
    }
    arrange::apply(report, layout, frames, edit)
}

/// Registry/MCP path. A preview performs the same selection and geometry
/// checks. A group preview has no new ID and draws no clock or random bits.
pub fn execute(
    backend: &mut dyn EditBackend,
    kinds: &KindRegistry,
    ids: &mut dyn ObservationSource,
    command: &str,
    params: &CValue,
    dry_run: bool,
) -> Result<CValue, LayoutError> {
    let (rid, mut edit) = parse(command, params)?;
    let stored = backend.load(&rid)?.ok_or(LayoutError::NotFound(rid.uuid()))?;
    let report = stored.open(&rid, kinds)?;
    let layout = backend.load_layout(&rid)?.unwrap_or_default();
    let mut frames = backend.load_frames(&rid)?.unwrap_or_default();
    let before = frames.digest()?;
    let created = if let Edit::Group { blocks, group } = &mut edit {
        arrange::group_members(&report, &frames, blocks)?;
        if dry_run {
            return Ok(obj([("group", CValue::Null)]));
        }
        let (ms, bits) = ids.draw_v7().map_err(|e| ReportError::IdUnavailable(e.code()))?;
        *group = uuid_v7(ms, &bits).map_err(|e| ReportError::IdUnavailable(e.code()))?;
        Some(*group)
    } else {
        None
    };
    let result = apply(&report, &layout, &mut frames, &edit)?;
    if !dry_run {
        let event = EditEvent {
            report: rid,
            command: command.to_owned(),
            params: params.clone(),
            created,
            report_digest: stored.digest,
            layout_digest: layout.digest()?,
            before,
            frames_digest: frames.digest()?,
        };
        backend.commit_edit(frames, event)?;
    }
    Ok(result)
}

/// CLI path, starting at the subcommand following `fid report`.
pub fn invoke_cli(
    backend: &mut dyn EditBackend,
    kinds: &KindRegistry,
    ids: &mut dyn ObservationSource,
    args: &[&str],
) -> Result<CValue, LayoutError> {
    let (command, params, dry_run) = cli::parse(args)?;
    execute(backend, kinds, ids, command, &params, dry_run)
}
