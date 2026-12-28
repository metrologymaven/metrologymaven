//! Resolve report styles, PPAP and FAI forms from the same ordered events used by
//! CLI, MCP and undo. Replaying must consume exactly the recorded observations.
use super::*;
use fid_bus::error::NotFoundReason;
use fid_report::{
    bind::JournalHead,
    blocks::{table::TableBlockKind, text::*},
    doc::ReportBackend,
    fmt::ValueText,
    style::{defaults, ovr::Styles, set::StyleSet},
};
use fid_report_forms::layout::LayoutError;
use fid_store::cas::{Address, BlobStore};
use fid_types::Digest;
use view::{
    store::{ManifestLinks, ProjectViews},
    ViewArtifacts,
};

/// Index supplied by the host's VIZ reader. The adapter resolves addresses
/// against the open project's store and verifies the linked bytes on use.
#[derive(Clone)]
pub struct CaptureIndex {
    pub project: Uuid,
    pub head: fid_canon::Digest,
    pub views: BTreeMap<Uuid, Digest>,
    pub captures: BTreeMap<(Uuid, Digest, Digest), Digest>,
    pub addresses: BTreeMap<Digest, Address>,
    pub parse_manifest: fn(&[u8]) -> Option<ManifestLinks>,
}
/// Fetch the index for this project and head. The returned identity is
/// checked independently before any address is read.
pub type CaptureLoader = dyn Fn(Uuid, fid_canon::Digest) -> Option<Arc<CaptureIndex>> + Send + Sync;

fn with_views<T>(
    a: &Adapter,
    state: &dyn StateView,
    check: impl FnOnce(&ProjectViews<'_>) -> Result<T, BusError>,
) -> Result<T, BusError> {
    let missing = || bad("report.view_not_found");
    let load = a.inputs.captures.as_ref().ok_or_else(missing)?;
    let head = state.head();
    let index = load(a.namespace, head)
        .filter(|index| index.project == a.namespace && index.head == head)
        .ok_or_else(missing)?;
    let root = a.project_root.as_ref().ok_or_else(missing)?;
    let cas = BlobStore::open_existing(&root.join(fid_store::layout::BLOBS_DIR)).map_err(|_| missing())?;
    check(&ProjectViews {
        cas: &cas,
        project: a.namespace,
        parse_manifest: &index.parse_manifest,
        views: &index.views,
        captures: &index.captures,
        addresses: &index.addresses,
    })
}

struct Book {
    kinds: doc::KindRegistry,
    builtins: ver::BuiltinRegistry,
    backend: ver::MemoryTemplateBackend,
    layout: page::MemoryProject,
    styles: BTreeMap<doc::ReportId, Styles>,
    active: Option<doc::ReportId>,
}

// Pin the base before the first style edit of each report. A block edit's
// result includes overrides, so it cannot be used to reconstruct that base.
enum StyleStart<'a> {
    Record(&'a mut Option<String>),
    Replay(Option<&'a V>),
}
impl StyleStart<'_> {
    fn initial(self, backend: &dyn ver::TemplateBackend, report: &doc::Report) -> Result<Styles, BusError> {
        let pinned = report
            .template_ref()
            .map(|reference| style::set::saved_style(backend, reference))
            .transpose()
            .map_err(invalid)?
            .flatten();
        let base = match self {
            Self::Record(slot) => {
                let base = pinned.map_or_else(defaults::built_in, Ok).map_err(invalid)?;
                *slot = Some(base.encode().map_err(invalid)?);
                base
            }
            Self::Replay(None) => pinned.map_or_else(defaults::legacy_provisional, Ok).map_err(invalid)?,
            Self::Replay(Some(V::Str(raw))) => {
                let saved = StyleSet::decode(raw).map_err(invalid)?;
                if pinned.is_some_and(|template| template != saved) {
                    return Err(bad("report template style mismatch"));
                }
                saved
            }
            Self::Replay(Some(_)) => return Err(bad("invalid starting report style")),
        };
        Styles::new(base, []).map_err(invalid)
    }
}

fn report_id(value: &str) -> Result<doc::ReportId, BusError> {
    let id = Uuid::parse(value).map_err(invalid)?;
    doc::ReportId::new(id).ok_or_else(|| bad("invalid report"))
}
impl Book {
    fn new(project: Uuid) -> Result<Self, BusError> {
        let mut kinds = doc::KindRegistry::new();
        kinds.register(Box::new(TextBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(ImageBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(HeaderBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(FooterBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(TableBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(chart::ChartBlockKind)).map_err(invalid)?;
        kinds.register(Box::new(view::ViewBlockKind)).map_err(invalid)?;
        Ok(Self {
            kinds,
            builtins: ver::BuiltinRegistry::with_starters().map_err(invalid)?,
            backend: ver::MemoryTemplateBackend::new(project),
            layout: page::MemoryProject::new(project),
            styles: BTreeMap::new(),
            active: None,
        })
    }
    // A set operation records the checked payload. Reopening the project must
    // never consult today's providers to reconstruct a historical edit.
    fn replay_block(&mut self, cmd: &str, raw: &V) -> Result<V, BusError> {
        let edit = doc::ReportEvent::from_value(raw).map_err(invalid)?;
        if edit.event_type() != cmd {
            return Err(bad("report block event mismatch"));
        }
        let block = match edit.op() {
            doc::Op::SetChartBlock { block, .. } | doc::Op::SetViewBlock { block, .. } => *block,
            _ => return Err(bad("unexpected report block event")),
        };
        let id = edit.report();
        let current =
            self.backend.stored(&id).ok_or_else(|| bad("report not found"))?.open(&id, &self.kinds).map_err(invalid)?;
        let next = edit.op().apply(Some(current), &self.kinds).map_err(invalid)?;
        let stored = doc::StoredReport::of(&next).map_err(invalid)?;
        let digest = stored.digest;
        // commit checks the recomputed digest against the recorded event.
        self.backend.commit(&id, stored, edit).map_err(invalid)?;
        self.active = Some(id);
        Ok(obj([("block_id", V::Str(block.uuid().to_string())), ("report_digest", V::Str(digest.as_str().into()))]))
    }
    fn set_block(&mut self, a: &Adapter, state: &dyn StateView, args: &V) -> Reply {
        let cmd = a.command.as_str();
        let start = self.backend.journal().len();
        let result = match cmd {
            doc::SET_CHART_BLOCK => {
                let series = a.inputs.chart_series.get(&a.namespace).ok_or_else(|| bad("report.series_unavailable"))?;
                let mut ctx = chart::ChartCmdCtx { backend: &mut self.backend, kinds: &self.kinds, series };
                chart::execute_set_chart_block(&mut ctx, args).map_err(|e| bad(e.code()))?
            }
            doc::SET_VIEW_BLOCK => with_views(a, state, |artifacts| {
                let mut ctx = view::ViewCmdCtx { backend: &mut self.backend, kinds: &self.kinds, artifacts };
                view::execute_set_view_block(&mut ctx, args).map_err(|e| bad(e.code()))
            })?,
            _ => return Err(bad("unknown report block command")),
        };
        let Some([ver::JournalEntry::Report(edit)]) = self.backend.journal().get(start..) else {
            return Err(bad("expected one report block event"));
        };
        let data = record(cmd, &edit.to_value(), &result, &[]);
        Ok((vec![event(edit.event_type(), "report", data)?], result))
    }
    fn apply(
        &mut self,
        cmd: &str,
        params: &V,
        ids: &mut dyn ObservationSource,
        start: StyleStart<'_>,
    ) -> Result<V, BusError> {
        let result = match cmd {
            doc::SET_CHART_BLOCK | doc::SET_VIEW_BLOCK => return self.replay_block(cmd, params),
            page::SET_PAGE_LAYOUT
            | frame::MOVE_BLOCK_LAYOUT
            | edit::ALIGN
            | edit::GROUP
            | edit::ORDER
            | edit::SET_BREAK => {
                self.backend.replay_layout(&mut self.layout, &self.kinds, cmd, params).map_err(|e| bad(e.code()))?
            }
            doc::CREATE_REPORT
            | doc::ADD_PAGE
            | doc::ADD_BLOCK
            | doc::REMOVE_PAGE
            | doc::REMOVE_BLOCK
            | doc::SHOW_REPORT => doc::execute(cmd, params, &mut self.backend, &self.kinds, ids).map_err(invalid)?,
            ver::SAVE_TEMPLATE | ver::APPLY_TEMPLATE | ver::SHOW_TEMPLATE | ver::LIST_TEMPLATE => {
                // The report's stored template or a built-in can be replayed without
                // external authority. Never grant a replay access to the file system.
                let env = ver::Env {
                    kinds: &self.kinds,
                    builtins: &self.builtins,
                    roots: &fid_io_reg::RootSet::new(),
                    principal: fid_io_reg::Principal::Script,
                };
                ver::execute(cmd, params, &mut self.backend, &env, ids).map_err(invalid)?
            }
            _ => {
                let id = text(params, "report")
                    .map(report_id)
                    .transpose()?
                    .or(self.active)
                    .ok_or_else(|| bad("no active report"))?;
                let report = self
                    .backend
                    .stored(&id)
                    .ok_or_else(|| bad("report not found"))?
                    .open(&id, &self.kinds)
                    .map_err(invalid)?;
                let styles = match self.styles.entry(id) {
                    std::collections::btree_map::Entry::Occupied(slot) => {
                        if matches!(start, StyleStart::Replay(Some(_))) {
                            return Err(bad("duplicate starting report style"));
                        }
                        slot.into_mut()
                    }
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(start.initial(&self.backend, &report)?)
                    }
                };
                styles.sync_blocks(&report);
                style::commands::execute(cmd, params, &report, styles, &mut self.backend, &self.builtins)
                    .map_err(invalid)?
            }
        };
        if let Some(raw) = text(&result, "report_id").or_else(|| text(params, "report")) {
            self.active = Some(report_id(raw)?)
        }
        Ok(result)
    }
}
fn reopen(a: &Adapter, view: &dyn StateView) -> Result<Book, BusError> {
    let mut book = Book::new(a.namespace)?;
    for old in history(view, "report") {
        let old = old?;
        let mut ids = replay(old)?;
        let cmd = text(old, "command").ok_or_else(|| bad("missing command"))?;
        let start = StyleStart::Replay(field(old, "starting_style").ok());
        let value = book.apply(cmd, field(old, "params")?, &mut ids, start)?;
        verify(old, &value, &ids)?;
    }
    Ok(book)
}

pub(super) fn layout(a: &Adapter, view: &dyn StateView, args: &V, _: &HandlerCtx, dry_run: bool) -> Reply {
    let mut book = reopen(a, view)?;
    let id = report_id(text(args, "report").ok_or_else(|| bad("missing report"))?)?;
    let state = &mut book.layout;
    book.backend.stage_layout(state, id).map_err(|e| bad(e.code()))?;
    let cmd = a.command.as_str();
    let result = match cmd {
        page::SET_PAGE_LAYOUT | page::SHOW_PAGE_LAYOUT => page::execute(cmd, args, state, &book.kinds),
        frame::MOVE_BLOCK_LAYOUT => {
            let default = Ok(frame::GridPitch::default());
            let pitch = a.inputs.grid_pitch.as_ref().unwrap_or(&default);
            frame::execute(cmd, args, state, &book.kinds, pitch)
        }
        _ => edit::execute(state, &book.kinds, &mut SystemSource, cmd, args, dry_run),
    }
    .map_err(|e| bad(e.code()))?;
    // Only this call's private stage can contain a fresh layout event.
    // The resolved event includes the generated group ID and snapped frame.
    if dry_run || cmd == page::SHOW_PAGE_LAYOUT {
        return Ok((Vec::new(), result));
    }
    let [committed] = state.journal() else { return Err(bad("expected one layout event")) };
    let data = record(cmd, committed, &result, &[]);
    Ok((vec![event(cmd, "report", data)?], result))
}

pub(super) fn dispatch(a: &Adapter, view: &dyn StateView, args: &V, _: &HandlerCtx, _: bool) -> Reply {
    let mut book = reopen(a, view)?;
    let mut ids = Recording::new(SystemSource);
    let cmd = a.command.as_str();
    if matches!(cmd, doc::SET_CHART_BLOCK | doc::SET_VIEW_BLOCK) {
        return book.set_block(a, view, args);
    }
    // The generic add command must not bypass the definition catalogue.
    if cmd == doc::ADD_BLOCK && text(args, "kind") == Some(chart::CHART_KIND_ID) {
        let payload = chart::ChartPayload::from_value(field(args, "payload")?).map_err(|e| bad(e.code()))?;
        let actual = a
            .inputs
            .chart_series
            .get(&a.namespace)
            .and_then(|defs| defs.get(&payload.series))
            .ok_or_else(|| bad("report.series_unavailable"))?;
        if *actual != payload.chart_type {
            return Err(bad("report.chart_type_mismatch"));
        }
    }
    if cmd == doc::ADD_BLOCK && text(args, "kind") == Some(view::VIEW_KIND_ID) {
        // A reference-only view can be pinned later. Never accept caller-
        // supplied state or manifest digests without verifying the capture.
        let raw = field(args, "payload")?;
        if let Some(pin) = view::ViewPayload::for_add(raw).map_err(invalid)? {
            with_views(a, view, |artifacts| {
                if artifacts.verify(&pin.view_id, &pin.snapshot_digest) != Some((pin.view_digest, pin.manifest_digest))
                {
                    return Err(bad("report.view_not_found"));
                }
                Ok(())
            })?;
        }
    }
    let mut starting_style = None;
    let result = book.apply(cmd, args, &mut ids, StyleStart::Record(&mut starting_style))?;
    let events = if matches!(cmd, doc::SHOW_REPORT | ver::SHOW_TEMPLATE | ver::LIST_TEMPLATE | "report.show_style@1")
        || matches!(field(args, "dry_run"), Ok(V::Bool(true)))
    {
        Vec::new()
    } else {
        let name = if cmd.ends_with("_style@1") { "ProjectOperation" } else { cmd };
        let mut data = record(cmd, args, &result, ids.observations());
        if let (V::Obj(fields), Some(start)) = (&mut data, starting_style) {
            fields.insert("starting_style".into(), V::Str(start));
        }
        vec![event(name, "report", data)?]
    };
    Ok((events, result))
}

struct NoFormatter;
impl FormNumericFormatter for NoFormatter {
    fn format_result(&self, _: &Uuid) -> Result<ValueText, LayoutError> {
        Err(LayoutError::FormatterFailed("missing source record".into()))
    }
}
pub(super) fn form(a: &Adapter, view: &dyn StateView, args: &V, _: &HandlerCtx, _: bool) -> Reply {
    let mut store = ppap::Store::default();
    let snapshot = &a.inputs.forms;
    let formatter: &dyn FormNumericFormatter = match a.inputs.formatter.as_deref() {
        Some(f) => f,
        None => &NoFormatter,
    };
    for old in history(view, "ppap") {
        let old = old?;
        let mut ids = replay(old)?;
        let head = text(old, "head").ok_or_else(|| bad("bad form head"))?.parse().map_err(invalid)?;
        let value = store
            .execute(
                text(old, "command").ok_or_else(|| bad("missing command"))?,
                field(old, "params")?,
                snapshot,
                head,
                formatter,
                &mut ids,
            )
            .map_err(|e| bad(e.code()))?;
        verify(old, &value, &ids)?;
    }
    let mut ids = Recording::new(SystemSource);
    let head = position(a, view.head())?.ok_or_else(|| bad("missing report head"))?;
    let cmd = a.command.as_str();
    let result = store.execute(cmd, args, snapshot, head, formatter, &mut ids).map_err(|e| bad(e.code()))?;
    let events = if cmd == ppap::GENERATE {
        vec![]
    } else {
        let mut entry = record(cmd, args, &result, ids.observations());
        if let V::Obj(m) = &mut entry {
            m.insert("head".into(), V::Str(head.to_string()));
        }
        vec![event("ProjectOperation", "ppap", entry)?]
    };
    Ok((events, result))
}

// Result positions count verified journal entries. Report events alone
// skip intervening measurements and project operations.
fn position(a: &Adapter, wanted: fid_canon::Digest) -> Result<Option<u64>, BusError> {
    if wanted == fid_journal::GENESIS_PREV {
        return Ok(Some(0));
    }
    let mut position = None;
    a.entries.visit(&mut |entry| {
        if entry.header.hash == wanted {
            position = Some(entry.header.seq);
        }
        Ok(())
    })?;
    Ok(position)
}

struct PinnedFai<'a> {
    source: &'a dyn rows::FaiSource,
    seq: u64,
}
impl rows::FaiSource for PinnedFai<'_> {
    fn snapshot(&self, params: &rows::GenerateFaiParams) -> Result<rows::FaiSnapshot<'_>, rows::RowsError> {
        let snapshot = self.source.snapshot(params)?;
        // The row selector uses this cutoff even when the index contains
        // more recent readings. The generator checks the head digest too.
        if snapshot.head_seq != self.seq {
            return Err(rows::RowsError::Invalid("FAI head sequence mismatch"));
        }
        Ok(snapshot)
    }
}

pub(super) fn fai(a: &Adapter, view: &dyn StateView, args: &V, _: &HandlerCtx, _: bool) -> Reply {
    let missing = || BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new("report.not_found"));
    let mut params = rows::GenerateFaiParams::from_value(args).map_err(|e| bad(e.code()))?;
    let source = a.inputs.fai.get(&a.namespace).ok_or_else(missing)?;
    let head = params.head.unwrap_or_else(|| JournalHead::new(fid_types::Digest::from_bytes(view.head().0)));
    let seq = position(a, fid_canon::Digest(head.digest().to_bytes()))?.ok_or_else(missing)?;
    params.head = Some(head);
    let pinned = PinnedFai { source: source.as_ref(), seq };
    let report = rows::generate_fai(&params, &pinned).map_err(|e| match e {
        rows::RowsError::NotFound(_) => missing(),
        _ => bad(e.code()),
    })?;
    Ok((Vec::new(), report.to_value()))
}
