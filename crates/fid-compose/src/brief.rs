//! Proposal review reads a single verified journal with the project's own
//! branch origins, object store and command classes.
use crate::{ProjectParts, RECORD_STREAM};
use fid_agent::{ImpactProject, ObjectRead, ObjectSource, ShowError};
use fid_bus::{
    error::{BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PreconditionReason, ValidationReason},
    handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams},
};
use fid_canon::CValue;
use fid_journal::{diff::DiffOptions, verify::StoredEntry, HeaderBody};
use fid_journal_cmd::{diff_bus_error, BranchSource};
use fid_types::{Digest, PrincipalKind, SideEffect};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let def = fid_agent::show_brief_command_def()
        .map_err(|_| BusError::Internal(InternalReason::InvariantViolated, Detail::new("invalid brief definition")))?;
    set.register(
        def,
        Box::new(Review {
            branches: Arc::clone(&parts.branches),
            entries: Arc::clone(&parts.entries),
            classes: Arc::clone(&parts.free.command_classes),
        }),
    )
}

struct Review {
    branches: Arc<dyn BranchSource>,
    entries: Arc<dyn fid_inbox::EntrySource>,
    classes: Arc<BTreeMap<String, SideEffect>>,
}

impl ObjectSource for Review {
    fn read_object(&self, digest: &Digest, max_len: usize) -> ObjectRead {
        self.entries.read_object(digest, max_len)
    }
}

fn refused(error: ShowError) -> BusError {
    let detail = Detail::new(error.code());
    match error {
        ShowError::UnknownBranch(_) => BusError::NotFound(NotFoundReason::UnknownBranch, detail),
        ShowError::NoTarget(_) => BusError::Precondition(PreconditionReason::False, detail),
        ShowError::RecordMissing { .. } | ShowError::RecordInvalid { .. } => {
            BusError::Internal(InternalReason::InvariantViolated, detail)
        }
        ShowError::Journal(e) => diff_bus_error(&e),
        ShowError::Storage(_) => BusError::Internal(InternalReason::Storage, detail),
        ShowError::BadParams(_) => BusError::Validation(ValidationReason::Schema, detail),
        ShowError::InputLimit(_) => BusError::Validation(ValidationReason::InputLimit, detail),
        ShowError::Internal(_) => BusError::Internal(InternalReason::HandlerFailed, detail),
    }
}

impl Review {
    fn rows(&self, ctx: &HandlerCtx, opts: &DiffOptions) -> Result<Vec<StoredEntry>, BusError> {
        let mut rows = Vec::new();
        let mut remaining = opts.max_bytes;
        let limit = || refused(ShowError::InputLimit("proposal history"));
        let invalid = |_| BusError::Internal(InternalReason::InvariantViolated, Detail::new("invalid journal data"));
        self.entries.visit(&mut |entry| {
            if ctx.cancel().is_cancelled() {
                return Err(diff_bus_error(&fid_journal::diff::DiffError::Cancelled));
            }
            let h = entry.header;
            if h.seq > opts.max_entries {
                return Err(limit());
            }
            let header = fid_canon::to_canonical_bytes(&h.to_value()).map_err(invalid)?;
            remaining = remaining.checked_sub(header.len()).ok_or_else(limit)?;
            // The visitor verified the sole canonical payload and its salts.
            // Recover its CAS address for SHOW to reopen and check the attachment.
            let mut refs = Vec::new();
            if matches!(&h.body, HeaderBody::Command(c) if c.id == "agent.attach_brief" && c.major == 1) {
                let digest = fid_canon::digest(&entry.payload.to_value()).map_err(invalid)?;
                refs.push(("payload".into(), digest.to_string()));
            }
            rows.push(StoredEntry {
                seq: i64::try_from(h.seq).map_err(|_| limit())?,
                hash: h.hash.to_string(),
                kind: h.kind().as_str().into(),
                branch: h.branch,
                stream: h.stream,
                prev_hash: Some(h.prev.to_string()),
                header_len: header.len() as u64,
                header,
                refs,
            });
            Ok(())
        })?;
        Ok(rows)
    }
}

impl Handler for Review {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let branch = match params.value() {
            CValue::Obj(fields) => fields.get("branch"),
            _ => None,
        };
        let Some(CValue::Str(branch)) = branch else {
            return Err(refused(ShowError::BadParams("branch".into())).into());
        };
        let branches = self.branches.branches()?;
        if !branches.get(branch).is_some_and(|b| b.owner() == fid_journal::branch::Owner::Agent) {
            return Err(refused(ShowError::UnknownBranch(branch.clone())).into());
        }
        let caller = ctx.principal();
        let kind = if caller.on_behalf_of().is_some_and(|p| p.kind == PrincipalKind::Agent) {
            PrincipalKind::Agent
        } else {
            caller.kind()
        };
        let token = ctx.cancel().clone();
        let opts =
            DiffOptions { cancel: Some(Arc::new(move || token.is_cancelled())), ..DiffOptions::for_caller(kind) };
        let rows = self.rows(ctx, &opts)?;
        if self.branches.branches()? != branches {
            return Err(BusError::Conflict(ConflictReason::HeadMoved, Detail::new("proposal history changed")).into());
        }
        let project = ImpactProject {
            stream: RECORD_STREAM,
            rows: &rows,
            branches: &branches,
            objects: self,
            commands: self.classes.as_ref(),
        };
        let shown = fid_agent::show_brief(&project, branch, &opts).map_err(refused)?;
        Ok((Vec::new(), Some(shown.to_value())))
    }
}
