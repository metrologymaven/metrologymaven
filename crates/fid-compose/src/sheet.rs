//! W1 table exports. The resolver is supplied by the host at the exact read
//! head. Only the bus can publish the batch, after its journal append.
use crate::{interop, ProjectParts};
use fid_bus::{
    error::{BusError, Detail, InternalReason, PreconditionReason},
    handler::{Event, EventType, HandlerCtx, HandlerOutcome, HandlerSet, PreparedFile, StateView},
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_io_reg::RootId;
use fid_project::{Tree, Uuid};
use fid_report_out::{
    sheet::{
        self,
        command::{self, PreparedSheet, ReportResolver},
        csv::EXPORT_CSV,
        xlsx::EXPORT_SPREADSHEET,
    },
    ExportSink,
};
use std::{collections::BTreeSet, sync::Arc};

/// The host grants access to resolutions and designates local roots. The
/// export root must also be approved in this session's file policy.
pub struct Snapshot {
    pub reports: Arc<dyn ReportResolver + Send + Sync>,
    pub local: BTreeSet<RootId>,
}

pub type Source = Arc<dyn Fn(Uuid, &dyn StateView, &HandlerCtx) -> Result<Snapshot, BusError> + Send + Sync>;

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    interop::register(set, parts, sheet::command_defs().map_err(interop::bad)?, run)
}

pub(crate) fn preview(id: &str, params: &CValue) -> bool {
    matches!(id, EXPORT_CSV | EXPORT_SPREADSHEET)
        && matches!(params, CValue::Obj(fields) if fields.get("preview") == Some(&CValue::Bool(true)))
}

struct Pending(PreparedSheet);
impl PreparedFile for Pending {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        self.0.place().map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))
    }

    fn discard(self: Box<Self>) {}
}

fn run(
    host: &interop::Host,
    view: &dyn StateView,
    _: &Tree,
    ctx: &HandlerCtx,
    fields: &interop::Fields,
    dry: bool,
) -> interop::Reply {
    let params = CValue::Obj(fields.clone());
    if !dry && preview(&host.id, &params) {
        return Err(interop::bad("preview requires a bus dry run"));
    }
    let text = |k| match fields.get(k) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(interop::bad("expected a sheet destination")),
    };
    let root = text("root")?;
    let approve = |name: &str| interop::file(&host.roots, ctx, &host.def, "root", &format!("{root}/{name}"));
    // Validate both extensions before preparing the first CSV temporary.
    if host.id == EXPORT_CSV {
        let base = text("base")?;
        approve(&format!("{base}-01.csv"))?;
        approve(&format!("{base}-meta.json"))?;
    } else {
        approve(text("name")?)?;
    }
    let source = host.sheets.as_ref().ok_or_else(|| {
        BusError::Precondition(PreconditionReason::False, Detail::new("no resolved reports for this project"))
    })?;
    let snapshot = source(host.namespace, view, ctx)?;
    let roots = interop::root_set(&host.roots)?;
    let sink = ExportSink::new(&roots, &snapshot.local);
    let raw = to_canonical_bytes(&params).map_err(interop::bad)?;
    let (result, batch) = command::stage(&host.id, &raw, snapshot.reports.as_ref(), &sink, interop::who(ctx), dry)
        .map_err(interop::bad)?;
    for receipt in &result.files {
        approve(receipt.name.as_str())?;
    }
    let mut outcome = HandlerOutcome::with_result(Vec::new(), Some(result.to_value()));
    if let Some(plan) = batch {
        outcome.events.push(Event::new(EventType::new(&host.id)?, plan.event()));
        outcome.prepared.push(Box::new(Pending(plan)));
    }
    Ok(outcome)
}
