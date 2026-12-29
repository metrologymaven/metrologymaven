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
use fid_report::{
    bind::{r#gen::MAX_RESOLVED_BYTES, GenError, ResolvedReport, SaveReportEvent, SAVE_REPORT},
    doc::ReportId,
};
use fid_report_out::{
    sheet::{
        self,
        command::{self, PreparedSheet, ReportResolver},
        csv::EXPORT_CSV,
        xlsx::EXPORT_SPREADSHEET,
    },
    ExportSink,
};
use fid_store::cas::{BlobStore, CasError, PutOpts};
use fid_types::Digest;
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

/// Stage CAS bytes for a report producer. Append the returned body as the
/// single save_report event on commit, retaining the returned address as an
/// entry blob reference. Only a committed event makes the mapping visible.
pub fn stage_resolution(cas: &BlobStore, bytes: &[u8], save: &SaveReportEvent) -> Result<(CValue, Digest), GenError> {
    let report = ResolvedReport::from_cas_bytes(bytes)?;
    if report.digest != save.resolved_digest || report.provenance.head != save.head {
        return Err(GenError::StoreInvalid("resolved content or head mismatch"));
    }
    let address =
        cas.put_bytes(bytes, PutOpts { durable: true }).map_err(|_| GenError::StoreInvalid("store resolved report"))?;
    let mut value = save.to_value();
    if let (fid_store::cas::Address::Object(_), CValue::Obj(fields)) = (&address, &mut value) {
        fields.insert("chunk_manifest".into(), CValue::Str(address.digest().as_str().to_owned()));
    }
    Ok((value, address.digest()))
}

/// The stock host uses content from the open project only. Report IDs
/// resolve against saves on the active history, never a different branch.
struct ProjectReports<'a> {
    cas: &'a BlobStore,
    project: Uuid,
    events: &'a [(fid_canon::Digest, Arc<Event>)],
}

impl ReportResolver for ProjectReports<'_> {
    fn latest_saved(&self, report: &ReportId) -> Result<Option<Digest>, GenError> {
        for (_, event) in self.events.iter().rev() {
            if event.type_id().as_str() == SAVE_REPORT {
                let saved = SaveReportEvent::from_value(event.body())?;
                if saved.project != self.project {
                    return Err(GenError::StoreInvalid("different project"));
                }
                if &saved.report == report {
                    return Ok(Some(saved.resolved_digest));
                }
            }
        }
        Ok(None)
    }

    fn by_digest(&self, digest: &Digest) -> Result<Option<ResolvedReport>, GenError> {
        let mut address = *digest;
        for (_, event) in self.events.iter().rev() {
            if event.type_id().as_str() != SAVE_REPORT {
                continue;
            }
            let (saved, manifest) = SaveReportEvent::from_stored_value(event.body())?;
            if saved.project != self.project {
                return Err(GenError::StoreInvalid("different project"));
            }
            if saved.resolved_digest == *digest {
                address = manifest.unwrap_or(*digest);
                break;
            }
        }
        match self.cas.read_object(&address, MAX_RESOLVED_BYTES as u64) {
            Ok(bytes) => {
                let report = ResolvedReport::from_cas_bytes(&bytes)?;
                if report.digest != *digest {
                    return Err(GenError::StoreInvalid("resolved digest mismatch"));
                }
                Ok(Some(report))
            }
            Err(CasError::NotFound(_)) => Ok(None),
            Err(_) => Err(GenError::StoreInvalid("unreadable resolved report")),
        }
    }
}

struct Pending {
    sheet: PreparedSheet,
    cas: BlobStore,
}
impl PreparedFile for Pending {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        let event = self.sheet.event();
        self.sheet.place().map_err(|e| {
            // Placement is after the only W1 append. Preserve the complete
            // failure and receipts even when they exceed the bus detail limit.
            let failure = CValue::Obj(
                [
                    ("type".into(), CValue::Str("report.sheet_placement_failed@1".into())),
                    ("event".into(), event),
                    ("error".into(), CValue::Str(e.to_string())),
                ]
                .into(),
            );
            let record = to_canonical_bytes(&failure)
                .ok()
                .and_then(|bytes| self.cas.put_bytes(&bytes, PutOpts { durable: true }).ok());
            let detail = match record {
                Some(address) => format!("{} failure record {}: {e}", e.code(), address.digest().as_str()),
                None => format!("{} failure record unavailable: {e}", e.code()),
            };
            BusError::Internal(InternalReason::Storage, Detail::new(&detail))
        })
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
    let missing = || BusError::Precondition(PreconditionReason::False, Detail::new("no project report store"));
    let dir = host.project_root.as_ref().ok_or_else(missing)?;
    let cas = BlobStore::open_existing(&dir.join(fid_store::layout::BLOBS_DIR)).map_err(|_| missing())?;
    let project = ProjectReports { cas: &cas, events: view.project_events(), project: host.namespace };
    let snapshot = host.sheets.as_ref().map(|source| source(host.namespace, view, ctx)).transpose()?;
    let approved;
    let (reports, local): (&dyn ReportResolver, _) = match &snapshot {
        Some(s) => (s.reports.as_ref(), &s.local),
        None => {
            // ExportSink also checks that the folder is physically local.
            approved = host
                .roots
                .iter()
                .filter(|r| r.kind() == fid_bus::policy::fs::RootKind::Export)
                .filter_map(|r| RootId::new(r.id().as_str()))
                .collect();
            (&project, &approved)
        }
    };
    let roots = interop::root_set(&host.roots)?;
    let sink = ExportSink::new(&roots, local);
    let raw = to_canonical_bytes(&params).map_err(interop::bad)?;
    let (result, event, batch) =
        command::stage(&host.id, &raw, reports, &sink, interop::who(ctx), dry).map_err(interop::bad)?;
    for receipt in &result.files {
        approve(receipt.name.as_str())?;
    }
    let preview = Event::new(EventType::new(&host.id)?, event);
    let mut outcome = HandlerOutcome::with_result(vec![preview], Some(result.to_value()));
    if let Some(sheet) = batch {
        outcome.prepared.push(Box::new(Pending { sheet, cas }));
    }
    Ok(outcome)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_io_reg::{Principal, RootAccess, RootSet};
    use std::fs;

    #[test]
    fn saved_chunked_reports_resolve_by_content_never_by_manifest() {
        let dir = std::env::temp_dir().join(format!("sheet-bus-chunked-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let cas = BlobStore::open(&dir.join("objects")).unwrap();
        let seed = ResolvedReport::from_canonical_bytes(include_bytes!(
            "../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json"
        ))
        .unwrap();
        let project = seed.pages[0].id;
        let warnings = (0..288)
            .map(|i| fid_report::bind::GenWarning {
                block_id: seed.pages[0].blocks[0].id,
                code: format!("warning_{i}"),
                detail: Some("x".repeat(32768)),
            })
            .collect();
        let report = ResolvedReport::finalize(seed.provenance, seed.pages, warnings).unwrap();
        let save = SaveReportEvent {
            project,
            report: ReportId::new(project).unwrap(),
            resolved_digest: report.digest,
            head: report.provenance.head,
        };
        let data = report.to_content_canonical_bytes().unwrap();
        assert!(data.len() as u64 > fid_store::cas::CHUNK_SIZE);
        let (body, address) = stage_resolution(&cas, &data, &save).unwrap();
        assert_ne!(address, report.digest);
        assert_eq!(SaveReportEvent::from_value(&body).unwrap(), save);
        let events =
            [(fid_canon::Digest([3; 32]), Arc::new(Event::new(EventType::new(SAVE_REPORT).unwrap(), body.clone())))];
        let resolver = ProjectReports { project, cas: &cas, events: &events };
        assert_eq!(resolver.latest_saved(&save.report).unwrap(), Some(report.digest));
        let loaded = resolver.by_digest(&report.digest).unwrap().unwrap();
        assert_eq!(loaded.to_content_canonical_bytes().unwrap(), data);
        assert!(resolver.by_digest(&address).is_err());
        let CValue::Obj(mut wrong) = body else { panic!("expected save body") };
        wrong.insert("resolved_digest".into(), CValue::Str(seed.digest.as_str().to_owned()));
        let forged = [(
            fid_canon::Digest([3; 32]),
            Arc::new(Event::new(EventType::new(SAVE_REPORT).unwrap(), CValue::Obj(wrong))),
        )];
        let resolver = ProjectReports { project, cas: &cas, events: &forged };
        assert!(resolver.by_digest(&seed.digest).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn late_collision_returns_a_durable_failure_record_with_placed_names() {
        let base = std::env::temp_dir().join(format!("sheet-bus-collision-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let dir = base.canonicalize().unwrap();
        let cas = BlobStore::open(&dir.join("objects")).unwrap();
        let report = ResolvedReport::from_canonical_bytes(include_bytes!(
            "../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json"
        ))
        .unwrap();
        let mut roots = RootSet::new();
        let id = RootId::new("export").unwrap();
        roots.insert(id.clone(), RootAccess::Export, &dir);
        let local = [id].into();
        let sink = ExportSink::new(&roots, &local);
        let request = sheet::csv::CsvRequest {
            report: &report,
            root: "root://export",
            base: "bracket",
            overwrite: false,
            si: false,
        };
        let staged = sheet::csv::prepare(&request, &sink, Principal::Human).unwrap();
        fs::write(dir.join("bracket-02.csv"), b"another writer").unwrap();
        let pending = Pending { sheet: PreparedSheet::Csv(staged), cas };
        let BusError::Internal(_, detail) = Box::new(pending).place().unwrap_err() else { panic!("storage") };
        let digest = detail.as_untrusted_str().split_whitespace().nth(3).unwrap().trim_end_matches(':');
        let cas = BlobStore::open_existing(&dir.join("objects")).unwrap();
        let bytes = cas.read_object(&Digest::parse(digest).unwrap(), 128 * 1024).unwrap();
        let CValue::Obj(failure) = fid_canon::parse(&bytes).unwrap() else { panic!("missing failure") };
        assert!(matches!(&failure["error"], CValue::Str(s) if s.contains("bracket-01.csv")));
        assert_eq!(fs::read(dir.join("bracket-02.csv")).unwrap(), b"another writer");
        fs::remove_dir_all(dir).unwrap();
    }
}
