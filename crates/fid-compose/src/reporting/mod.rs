//! Reports of an open project: `report.generate_report@1`, and its exports as PDF, HTML, CSV and XLSX.
//!
//! A report is filled in at the current head ([`data`]) with what was imported and what was measured
//! ([`measured`]), and gets a last part ([`about`]) that says where each value comes from, what the project has
//! and the report does not show ([`left_out`]), which alignment was used, which program and journal head it comes from, and
//! whether anyone signed it. An export journals the filled-in report, so its digest names the same report
//! later, and its file is moved to its name only after that entry is in the journal.
//!
//! On the branch of a program run a report shows the part of the run alone ([`run`], decision D-125).

mod about;
mod checks;
mod data;
mod left_out;
mod measured;
mod omit;
mod places;
mod refusals;
mod run;
mod scans;
mod stated;

use crate::capture::report::{Drawer, Picture};
use crate::inspection::align::Poses;
use crate::interop::{bad, fields, get, root_set, text, who, Fields, Reply, TreeSnapshot};
use crate::ProjectParts;
use data::Data;
use fid_bus::{
    error::{BusError, Detail, InternalReason, PolicyReason, PreconditionReason},
    handler::{
        Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, PreparedFile,
        StateView, ValidParams,
    },
    policy::fs::{self, Roots},
};
use fid_canon::CValue::{self, Arr, Bool, Null, Obj, Str};
use fid_capture::rec::policy::RecordingPolicy;
use fid_geo_ooc::ChunkStore as _;
use fid_io_reg::{Principal, RootId};
use fid_journal_cmd::UndoSource;
use fid_project::Uuid;
use fid_project_cmd::tree::TreeState;
use fid_registry::{CommandDef, DefError};
use fid_report::bind::{
    generate_report, GenerateCmdEnv, GenerateReportParams, MemoryScratch, ResolvedReport, ResolverRegistry,
    EXCLUDE_RESULT, INCLUDE_RESULT,
};
use fid_report::doc::{show_report, ShowReport};
use fid_report::fmt::{Catalog, DefaultDecimals};
use fid_report_out::sheet::{command::ExportResult, csv, xlsx, SheetExportError};
use fid_report_out::{commands, html, pdf, ExportError, ExportName, ExportReceipt, ExportSink, ExportedFile};
use fid_report_pdf::layout::content::{read as read_block, Content};
use fid_report_pdf::layout::{LayoutWarning, Setup};
use fid_report_pdf::picture::Pictures;
use fid_store::Store;
use fid_types::Digest;
use omit::{Omissions, Shown};
use refusals::{refused, PageNumber};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// `inspection` member of the events of an export.
pub(crate) const OUTPUT: &str = "report_output";
/// Most bytes of a filled-in report in the journal, below the 16 MiB of a command payload.
const MAX_REPORT_BYTES: usize = 12 << 20;
/// Largest picture that is read back from the store.
const MAX_PICTURE_BYTES: u64 = 16 << 20;

pub(crate) fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The state of the project that a report shows. An export changes nothing in it, so every export of the same
/// report is the same report, however many files were written in between.
struct State {
    /// The last entry of the journal that changed something.
    head: Digest,
    /// When that entry was made.
    time: Option<String>,
    /// The name of the project.
    label: String,
    project: Uuid,
    /// The version of the program.
    version: String,
}
fn flag(o: &Fields, key: &str) -> bool {
    o.get(key) == Some(&Bool(true))
}
fn number(n: usize) -> CValue {
    CValue::Num(n as f64)
}
fn texts(lines: Vec<String>) -> CValue {
    Arr(lines.into_iter().map(Str).collect())
}
/// The ID of a command without its major version, as its definition has it.
fn trimmed(command: &str) -> &str {
    command.trim_end_matches("@1")
}
fn si() -> CValue {
    Str("si".to_owned())
}

/// What to export and where to.
#[derive(Clone, Copy)]
struct Request<'a> {
    report: &'a ResolvedReport,
    /// For a refusal.
    page_number: PageNumber<'a>,
    root: &'a str,
    name: &'a str,
    overwrite: bool,
    si: bool,
    /// Only for an export of CSV files.
    mark: csv::DecimalMark,
    pictures: &'a Pictures,
}

/// A filled-in report.
struct Made {
    report: ResolvedReport,
    /// What an export has to put into the journal of it.
    content: CValue,
    /// Those of a report that was filled in now. The store may not have them yet.
    drawn: Vec<Picture>,
}

/// The files of an export, and unless it is a dry run its journal event and the step that gives them their
/// names.
#[derive(Default)]
struct Written {
    files: Vec<ExportReceipt>,
    warnings: Vec<LayoutWarning>,
    /// Only for an export of several files.
    leftovers: Option<Vec<String>>,
    /// What a dry run would journal.
    planned: Option<CValue>,
    prepared: Option<(CValue, Box<dyn PreparedFile>)>,
}

struct Host {
    def: CommandDef,
    roots: Arc<Roots>,
    tree: Option<TreeSnapshot>,
    scan: Option<Arc<crate::scan::Host>>,
    poses: Arc<Poses>,
    /// Whether pictures may be drawn on this computer.
    policy: RecordingPolicy,
    namespace: Uuid,
    project: Uuid,
    undo: Arc<dyn UndoSource>,
    version: Arc<str>,
    entries: Arc<dyn fid_inbox::EntrySource>,
}

/// Why the bus refuses the name of a file that an export would take: a character that looks like one that no file name
/// can have, or what could be the short name of another file.
fn not_for_every_computer(name: &str) -> Option<String> {
    if fs::plain_segment(name) {
        return None;
    }
    let strange = name.chars().find(|c| !fs::plain_segment(&format!("-{c}-")));
    Some(match strange {
        Some(c) => format!(
            "a file name cannot have the character {c} (U+{:04X}) in it: it looks like one that no file name can have.",
            u32::from(c)
        ),
        None => {
            "a file name cannot have a ~ with a digit behind it: Windows shortens the names of other files to that."
                .to_owned()
        }
    })
}

/// The refusal to write over a file that nobody said to replace.
fn there_already(name: &str) -> BusError {
    let says =
        format!("the folder has a file {name} already. Take another name, or set overwrite to true to replace it.");
    BusError::Policy(PolicyReason::WouldOverwrite, Detail::new(&says))
}

/// What a person reads when a table export is refused.
fn no_tables(report: &ResolvedReport, page_number: PageNumber<'_>, error: SheetExportError) -> BusError {
    match error {
        SheetExportError::Export(ExportError::Exists { name }) => there_already(name.as_str()),
        other => refused(report, page_number, other),
    }
}

struct Placed<T, E>(T, fn(T) -> Result<(), E>);
impl<T: Send, E: std::fmt::Display> PreparedFile for Placed<T, E> {
    fn place(self: Box<Self>) -> Result<(), BusError> {
        let Placed(file, place) = *self;
        place(file).map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))
    }
    /// Dropping it removes the temporary files.
    fn discard(self: Box<Self>) {}
}
pub(crate) fn placed<T: Send + 'static, E: std::fmt::Display + 'static>(
    file: T,
    place: fn(T) -> Result<(), E>,
) -> Box<dyn PreparedFile> {
    Box::new(Placed(file, place))
}

/// What `pictures` says, if it is there.
fn wants_pictures(args: &Fields) -> Option<bool> {
    args.get("pictures").map(|v| *v == Bool(true))
}

/// Parameters of `report.generate_report@1`, whose schema the bus has checked.
fn generate_params(args: &Fields) -> Result<GenerateReportParams, BusError> {
    let one = |key: &str| match args.get(key) {
        Some(Str(s)) => Some(s.clone()),
        _ => None,
    };
    let many = |key: &str| match args.get(key) {
        Some(Arr(items)) => items
            .iter()
            .map(|item| match item {
                Str(s) => Ok(s.clone()),
                _ => Err(bad(format!("expected text in {key}"))),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        _ => Ok(None),
    };
    Ok(GenerateReportParams {
        report: one("report"),
        template: one("template"),
        head: one("head"),
        locale: one("locale"),
        units: one("units"),
        stages: many("stages")?,
        runs: many("runs")?,
        pictures: wants_pictures(args),
    })
}

/// The pictures that earlier exports of this project stored, by what they were drawn from. The first one counts: every
/// report that shows it names it.
fn earlier_pictures(view: &dyn StateView) -> BTreeMap<Digest, Digest> {
    let mut found = BTreeMap::new();
    for (_, event) in view.project_events().iter().rev() {
        let Some(body) = fields(event.body()).ok().filter(|b| b.get("inspection") == Some(&Str(OUTPUT.to_owned())))
        else {
            continue;
        };
        let Some(Arr(pictures)) = body.get("data").and_then(|d| fields(d).ok()?.get("pictures")) else { continue };
        for picture in pictures {
            let digest = |key| Digest::parse(text(fields(picture).ok()?, key).ok()?).ok();
            if let (Some(from), Some(digest)) = (digest("drawn_from"), digest("digest")) {
                found.insert(from, digest);
            }
        }
    }
    found
}

/// When the entry `hash` was made, as the journal has it.
fn entry_time(store: &Store, hash: &Digest) -> Result<Option<String>, BusError> {
    time_in(store, "hash = ?2", hash.as_str())
}

/// When the element `id` was last imported, as the journal has it.
fn import_time(store: &Store, id: &Uuid) -> Result<Option<String>, BusError> {
    // The header of a command names what it made.
    let made = "kind = 'command' AND instr(header, CAST('\"id\":\"import.' AS BLOB)) > 0 \
                AND instr(header, CAST(?2 AS BLOB)) > 0 ORDER BY seq DESC LIMIT 1";
    time_in(store, made, &format!("\"entity\":\"{id}\""))
}

/// The time in the header of the first entry for which `condition` holds of `value`.
fn time_in(store: &Store, condition: &str, value: &str) -> Result<Option<String>, BusError> {
    let header: Option<Vec<u8>> = store
        .read(|conn| {
            let query = format!("SELECT CAST(header AS BLOB) FROM entries WHERE stream = ?1 AND {condition}");
            let mut found = conn.prepare(&query)?;
            let mut rows = found.query_map([crate::RECORD_STREAM, value], |row| row.get(0))?;
            rows.next().transpose()
        })
        .map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))?;
    let header = header.and_then(|bytes| fid_canon::parse(&bytes).ok());
    let utc = header
        .as_ref()
        .and_then(|h| Some(text(fields(get(fields(h).ok()?, "time").ok()?).ok()?, "utc").ok()?.to_owned()));
    Ok(utc)
}

impl Host {
    fn state(&self, view: &dyn StateView) -> Result<State, BusError> {
        let mut head = Digest::from_bytes(view.head().0);
        let tree = self.undo.tree().map_err(|e| fid_journal_cmd::undo_bus_error(&e))?;
        // A session header or an undo stands for the state that it leads to.
        if let Some(at) = tree.entry_path(head).ok().and_then(|path| path.last().copied()) {
            head = at;
            while let Some(node) = tree.node(&head).filter(|node| node.passed_over) {
                let Some(parent) = node.parent else { break };
                head = parent;
            }
        }
        let store = self.scan.as_ref().map(|host| host.store());
        let time = store.map(|store| entry_time(store, &head)).transpose()?.flatten();
        let label = store.map(|store| fid_project_cmd::lifecycle::read_project_label(store)).unwrap_or_default();
        let version = crate::observe::program_version(&self.version);
        Ok(State { head, time, label, project: self.project, version })
    }

    /// What a report shows, before a template arranges it. What is `omitted` is in no part of it.
    #[allow(clippy::too_many_arguments)]
    fn gather(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        state: &TreeState,
        at: &State,
        own: Option<&run::RunPart>,
        omitted: &Omissions,
        pictures: bool,
    ) -> Result<(scans::Comparisons, places::Points, Data), BusError> {
        let mut points = places::Points::default();
        let comparisons = match &self.scan {
            Some(host) => {
                let known = earlier_pictures(view);
                let blobs = host.store().blobs();
                let stored = |key: &Digest| {
                    let digest = *known.get(key)?;
                    // The store checks the bytes against the digest. A lost one is drawn anew.
                    Some((digest, blobs.read_object(&digest, MAX_PICTURE_BYTES).ok()?.into()))
                };
                let drawer = Drawer { policy: self.policy, poses: &self.poses, stored: &stored, renderer: None };
                let drawer = pictures.then_some(drawer);
                let only = own.map(|own| own.compared(view));
                let remark = |scan: &Uuid| own?.remark(scan).map(str::to_owned);
                let of_reference = |scan: &Uuid| own?.of_reference(scan).map(str::to_owned);
                let wanted = scans::Wanted {
                    only: only.as_ref(),
                    remark: &remark,
                    of_reference: &of_reference,
                    omitted,
                    drawer,
                };
                scans::read(host, &self.poses, view, ctx, state.tree(), wanted, &mut points)?
            }
            None => scans::Comparisons::default(),
        };
        if !points.is_empty() {
            points.states = self.poses.states(view, ctx).map_err(|e| match e {
                HandlerError::Refused(e) => e,
                _ => bad("the alignments of the project cannot be read"),
            })?;
        }
        let only = own.map(|own| &own.of_run);
        let mut data =
            Data::read(view, state.tree(), &at.head, self.namespace, self.project, &comparisons, only, omitted)?;
        data.left_out.extend(comparisons.left_out.iter().cloned());
        // A person knows the part by its serial. The label of the stage is the ID of the run.
        if let Some(own) = own {
            let part = own.run.record.serial().unwrap_or("This run");
            data.stages.iter_mut().for_each(|(_, label)| part.clone_into(label));
        }
        data.stated = stated::lines(view, state.tree(), &data, own.is_some())?;
        Ok((comparisons, points, data))
    }

    /// Leaves a result out of the reports, or puts it back.
    fn omit(&self, view: &dyn StateView, ctx: &HandlerCtx, args: &Fields) -> Reply {
        let at = self.state(view)?;
        let state = self.tree.as_ref().ok_or_else(|| bad("no project tree"))?(view)?;
        let omitted = Omissions::read(view)?;
        let own = crate::run_stage::own_run(view, self.namespace)?;
        let own = own.map(|run| run::RunPart::read(run, state.tree(), view, &omitted)).transpose()?;
        let (comparisons, _, data) = self.gather(view, ctx, &state, &at, own.as_ref(), &omitted, false)?;
        let own = own.map_or_else(Default::default, |own| own.results);
        let [shown, out]: [Vec<Shown>; 2] = [0, 1].map(|n| {
            let all = [&comparisons.results, &data.results, &own];
            all.into_iter().filter_map(|results| results.get(n)).flatten().cloned().collect()
        });
        let command = format!("{}@{}", self.def.id, self.def.major);
        let (event, result) = omitted.change(&command, args, [&shown, &out], ctx.principal())?;
        let body = obj([("inspection", Str(omit::DOMAIN.to_owned())), ("data", event)]);
        Ok(HandlerOutcome::with_result(vec![Event::new(EventType::new(&command)?, body)], Some(result)))
    }

    fn generate(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        params: &GenerateReportParams,
    ) -> Result<(ResolvedReport, Vec<Picture>), BusError> {
        let at = self.state(view)?;
        let now = Digest::from_bytes(view.head().0);
        if params.head.as_deref().is_some_and(|head| head != at.head.as_str() && head != now.as_str()) {
            return Err(BusError::Precondition(
                PreconditionReason::False,
                Detail::new("a report can only be filled in at the current head; leave out head"),
            ));
        }
        let state = self.tree.as_ref().ok_or_else(|| bad("no project tree"))?(view)?;
        let own = crate::run_stage::own_run(view, self.namespace)?;
        let omitted = Omissions::read(view)?;
        let own = own.map(|run| run::RunPart::read(run, state.tree(), view, &omitted)).transpose()?;
        let (mut comparisons, points, data) =
            self.gather(view, ctx, &state, &at, own.as_ref(), &omitted, params.pictures != Some(false))?;
        let book = crate::inspection::book(self.project, view)?;
        let (resolvers, catalog, mut scratch) = (ResolverRegistry::new(), Catalog::english(), MemoryScratch::new());
        let mut env = GenerateCmdEnv {
            backend: &book.backend,
            builtins: &book.builtins,
            kinds: &book.kinds,
            resolvers: &resolvers,
            model: &data.model,
            journal: &data,
            catalog: &catalog,
            default_decimals: DefaultDecimals::initial(),
            kernel_version: crate::observe::program_version(&self.version),
            metadata: &data.metadata,
            query_provider: None,
            field_sources: vec![],
            custom_locales: BTreeMap::new(),
            scratch: &mut scratch,
        };
        let report = generate_report(params, &mut env).map_err(|e| bad(format!("{}: {e}", e.code())))?;
        let of = match params.report.as_deref().map(Uuid::parse) {
            Some(Ok(id)) => {
                let shown = show_report(&book.backend, &book.kinds, &ShowReport { report: id })
                    .map_err(|e| bad(e.to_string()))?;
                Some((id, shown.title().untrusted_value().as_str().to_owned()))
            }
            _ => None,
        };
        let checks = checks::read(view, self.entries.as_ref(), own.as_ref().map(|own| own.run.before))?;
        let run_results = own.as_ref().map(|own| &own.results);
        let left = [Some(&comparisons.results), Some(&data.results), run_results].into_iter().flatten();
        let left: Vec<Shown> = left.flat_map(|[_, out]| out).cloned().collect();
        let left = omitted.lines(&left);
        let report = about::add(
            report,
            of,
            &data,
            (&comparisons, &points, &left, &checks),
            own.as_ref(),
            view,
            &at,
            self.namespace,
        )?;
        let drawn = std::mem::take(&mut comparisons.pictures).into_values().filter_map(Result::ok).flatten();
        Ok((report, drawn.collect()))
    }

    /// The files of the pictures that `report` names, from `drawn` or from the store. One that neither has is left out,
    /// and every export says so in its place.
    fn pictures(&self, report: &ResolvedReport, drawn: &[Picture]) -> Pictures {
        let mut found: Pictures = drawn.iter().map(|p| (p.digest, Arc::clone(&p.file))).collect();
        let blocks = report.pages.iter().flat_map(|p| &p.blocks).filter(|b| b.kind.as_str() == "picture");
        for block in blocks {
            let read = read_block(&block.id.to_string(), "picture", &block.payload, report.digest.as_str());
            let (Ok(Content::Picture(picture)), Some(host)) = (read, &self.scan) else { continue };
            if !found.contains_key(&picture.digest) {
                let file = host.store().blobs().read_object(&picture.digest, MAX_PICTURE_BYTES);
                found.extend(file.ok().map(|file| (picture.digest, file.into())));
            }
        }
        found
    }

    /// Puts the pictures into the store. Gives what the journal keeps: the references of the entry to all pictures of
    /// the report, and each one that was `drawn` with what it was drawn from, so that a later report finds it.
    fn keep(&self, drawn: &[Picture], all: &Pictures) -> Result<Option<(CValue, CValue)>, BusError> {
        let Some(host) = self.scan.as_ref().filter(|_| !all.is_empty()) else { return Ok(None) };
        let blobs = host.store().blobs();
        let mut kept = Vec::new();
        for picture in drawn {
            let put = blobs.put_blob(&picture.file).map(Digest::from_bytes);
            if put.ok() != Some(picture.digest) {
                return Err(BusError::Internal(InternalReason::Storage, Detail::new("a picture cannot be stored")));
            }
            kept.push(obj([
                ("drawn_from", Str(picture.key.as_str().to_owned())),
                ("digest", Str(picture.digest.as_str().to_owned())),
            ]));
        }
        let digests: Vec<Digest> = all.keys().copied().collect();
        Ok(Some((crate::capture::references(&digests, blobs)?, Arr(kept))))
    }

    /// The report that `resolved` names, and its content if the journal does not have it yet.
    fn resolve(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        resolved: &str,
        pictures: Option<bool>,
    ) -> Result<Made, BusError> {
        if Digest::parse(resolved).is_err() {
            let params = GenerateReportParams { report: Some(resolved.to_owned()), pictures, ..Default::default() };
            let (report, drawn) = self.generate(view, ctx, &params)?;
            // The journal keeps the content of a report once.
            let known = self.stored(view, report.digest.as_str())?.is_some();
            let content = if known { Null } else { report.to_content_value() };
            return Ok(Made { report, content, drawn });
        }
        let found = self.stored(view, resolved)?;
        found.map(|report| Made { report, content: Null, drawn: vec![] }).ok_or_else(|| {
            BusError::Precondition(
                PreconditionReason::False,
                Detail::new(
                    "report.resolved_not_found: no earlier export in this project wrote a report with this digest; \
                     give the ID of the report instead",
                ),
            )
        })
    }

    /// The report that an earlier export kept under this digest.
    fn stored(&self, view: &dyn StateView, resolved: &str) -> Result<Option<ResolvedReport>, BusError> {
        for (_, event) in view.project_events().iter().rev() {
            let Ok(body) = fields(event.body()) else { continue };
            if body.get("inspection") != Some(&Str(OUTPUT.to_owned())) {
                continue;
            }
            let data = fields(get(body, "data")?)?;
            if text(data, "report")? == resolved && get(data, "content")? != &Null {
                let bytes = fid_canon::to_canonical_bytes(get(data, "content")?)
                    .map_err(|_| bad("report.resolved_invalid: the stored report"))?;
                let report = ResolvedReport::from_cas_bytes(&bytes).map_err(|e| bad(format!("{}: {e}", e.code())))?;
                if report.digest.as_str() != resolved {
                    return Err(bad("report.resolved_invalid: the stored report has another digest"));
                }
                return Ok(Some(report));
            }
        }
        Ok(None)
    }

    /// The number of `page` in the report `resolved`, as `report.show_report` lists it. A digest names no report. Then it
    /// is the number that all reports with this page give it: reports from one saved template have the same page IDs.
    fn page_number(&self, view: &dyn StateView, resolved: &str, page: &Uuid) -> Option<usize> {
        let book = crate::inspection::book(self.project, view).ok()?;
        let of = Uuid::parse(resolved).ok();
        let reports = book.backend.reports().filter(|(id, _)| of.is_none_or(|of| id.uuid() == of));
        let numbers: Option<BTreeSet<usize>> = reports
            .map(|(id, stored)| stored.open(id, &book.kinds).ok())
            .filter_map(|report| {
                let Some(report) = report else { return Some(None) };
                report.pages().iter().position(|p| p.id().uuid() == *page).map(|at| Some(at + 1))
            })
            .collect();
        let numbers = numbers?;
        numbers.first().copied().filter(|_| numbers.len() == 1)
    }

    fn export(&self, view: &dyn StateView, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
        let Made { report, content, drawn } = self.resolve(view, ctx, text(args, "resolved")?, wants_pictures(args))?;
        let pictures = self.pictures(&report, &drawn);
        let resolved = text(args, "resolved")?;
        let page_number = |page: &Uuid| self.page_number(view, resolved, page);
        let given = text(args, "root")?;
        let id = given.trim_start_matches("root:").trim_start_matches('/');
        let (root, overwrite) = (format!("root://{id}"), flag(args, "overwrite"));
        let name = text(args, "name").or_else(|_| text(args, "base"))?;
        let name = match self.def.id.as_str() {
            "report.export_pdf" => ExportName::ending(name, ".pdf"),
            "report.export_html" => ExportName::ending(name, ".html"),
            "report.export_spreadsheet" => ExportName::ending(name, ".xlsx"),
            _ => ExportName::parse(name),
        };
        let name = name.map_err(|e| refused(&report, &page_number, e))?;
        let name = name.as_str();
        if let Some(why) = not_for_every_computer(name) {
            return Err(bad(format!("report.export_name_invalid: {why}")));
        }
        // The policy of the bus: the folder is approved for exports and takes this kind of file.
        let first = if self.def.id == trimmed(csv::EXPORT_CSV) { format!("{name}-meta.json") } else { name.to_owned() };
        let again = crate::observe::replay_roots();
        // The recorded call has passed the policy, and a replay looks at no folder of this computer.
        if again.is_none() {
            match fs::resolve(ctx.principal(), &self.def, "root", &format!("root:{id}/{first}"), &self.roots) {
                Err(BusError::Policy(PolicyReason::WouldOverwrite, _)) if overwrite => {}
                Err(BusError::Policy(PolicyReason::WouldOverwrite, _)) => return Err(there_already(&first)),
                checked => drop(checked?),
            }
        }
        let roots = root_set(&self.roots)?;
        // Every folder in the settings of this computer is a local one.
        let local: BTreeSet<RootId> = match &again {
            Some(folders) => folders.keys().filter_map(|id| RootId::new(id)).collect(),
            None => self.roots.iter().filter_map(|r| RootId::new(r.id().as_str())).collect(),
        };
        let sink = ExportSink::new(&roots, &local);
        let si = args.get("units") == Some(&si());
        let mark = text(args, "decimal_mark").ok().and_then(csv::DecimalMark::parse).unwrap_or_default();
        let request = Request {
            report: &report,
            page_number: &page_number,
            root: &root,
            name,
            overwrite,
            si,
            mark,
            pictures: &pictures,
        };
        // The answer to `--dry-run` has the events only, and that to `preview` the result only.
        let tried = dry;
        let dry = dry || flag(args, "preview");
        if !dry && content != Null && report.to_content_canonical_bytes().map_or(true, |b| b.len() > MAX_REPORT_BYTES) {
            return Err(bad("limit_exceeded: the report is too large for one journal entry"));
        }
        // Whether a file is left over is asked of every export of this project into the folder, not only of the last one.
        let exports = view.project_events().iter().filter_map(|(_, event)| {
            let body = fields(event.body()).ok().filter(|b| b.get("inspection") == Some(&Str(OUTPUT.to_owned())))?;
            get(fields(get(body, "data").ok()?).ok()?, "export").ok()
        });
        let earlier = exports.flat_map(|export| csv::files_of(export, &root)).collect();
        let written = self.write(&request, &sink, who(ctx), dry, earlier)?;
        // The events hold the name that was found there, and no entry holds what was in the folder.
        if again.is_none() && written.files.iter().any(|file| file.name.is_of_the_folder()) {
            ctx.record().gap(crate::observe::EXPORT_SPELLING)?;
        }
        let result = self.result(&report, &written, dry)?;
        let journaled = |content, export, kept: Option<(CValue, CValue)>| {
            let report = Str(report.digest.as_str().to_owned());
            let mut data = Fields::from([
                ("report".to_owned(), report),
                ("content".to_owned(), content),
                ("export".to_owned(), export),
            ]);
            let mut body = Fields::from([("inspection".to_owned(), Str(OUTPUT.to_owned()))]);
            if let Some((references, pictures)) = kept {
                body.insert("blob_refs".to_owned(), references);
                data.insert("pictures".to_owned(), pictures);
            }
            body.insert("data".to_owned(), Obj(data));
            let kind = format!("{}@{}", self.def.id, self.def.major);
            Ok::<_, BusError>(Event::new(EventType::new(&kind)?, Obj(body)))
        };
        let Some((event, file)) = written.prepared else {
            let planned = written.planned.filter(|_| tried);
            let events = planned.map(|event| journaled(Null, event, None)).transpose()?.into_iter().collect();
            return Ok(HandlerOutcome::with_result(events, Some(result)));
        };
        let event = journaled(content, event, self.keep(&drawn, &pictures)?)?;
        let mut outcome = HandlerOutcome::with_result(vec![event], Some(result));
        outcome.prepared.push(file);
        Ok(outcome)
    }

    /// The files of the export under temporary names, or in a dry run only what they would be.
    /// `earlier` are the files that exports of tables wrote before.
    fn write(
        &self,
        to: &Request<'_>,
        sink: &ExportSink<'_>,
        who: Principal,
        dry: bool,
        earlier: Vec<ExportedFile>,
    ) -> Result<Written, BusError> {
        let Request { report, page_number, root, name, overwrite, si, mark, pictures } = *to;
        let setup = Setup::default();
        let plan = |(receipt, warnings)| Written { files: vec![receipt], warnings, ..Default::default() };
        let id = self.def.id.as_str();
        if id == trimmed(pdf::EXPORT_PDF) {
            let request = pdf::PdfRequest { report, pictures, setup: &setup, root, name, overwrite };
            if dry {
                return pdf::check(&request, sink, who).map(plan).map_err(|e| refused(report, page_number, e));
            }
            let file = pdf::prepare(&request, sink, who).map_err(|e| refused(report, page_number, e))?;
            let (files, warnings) = (vec![file.receipt().clone()], file.warnings().to_vec());
            let event = file.event();
            let prepared = Some((event, placed(file, |f| f.place().map(drop))));
            return Ok(Written { files, warnings, prepared, ..Default::default() });
        }
        if id == trimmed(html::EXPORT_HTML) {
            let request = html::HtmlRequest { report, pictures, root, name, overwrite };
            if dry {
                return html::check(&request, sink, who).map(plan).map_err(|e| refused(report, page_number, e));
            }
            let file = html::prepare(&request, sink, who).map_err(|e| refused(report, page_number, e))?;
            let (files, warnings) = (vec![file.receipt().clone()], file.warnings().to_vec());
            let event = file.event();
            let prepared = Some((event, placed(file, |f| f.place().map(drop))));
            return Ok(Written { files, warnings, prepared, ..Default::default() });
        }
        if id == trimmed(csv::EXPORT_CSV) {
            let request = csv::CsvRequest { report, root, base: name, overwrite, si, decimal_mark: mark };
            let files = csv::check(&request, sink, who).map_err(|e| no_tables(report, page_number, e))?;
            let leftovers =
                csv::leftovers(&request, sink, &files, earlier).map_err(|e| no_tables(report, page_number, e))?;
            if dry {
                let planned = Some(csv::planned_event(&request, &files, &leftovers));
                return Ok(Written { files, leftovers: Some(leftovers), planned, ..Default::default() });
            }
            let staged = csv::prepare(&request, sink, who).map_err(|e| no_tables(report, page_number, e))?;
            let event = staged.event();
            let prepared = Some((event, placed(staged, |f| f.place().map(drop))));
            return Ok(Written { files, leftovers: Some(leftovers), prepared, ..Default::default() });
        }
        let request = xlsx::XlsxRequest { report, pictures, root, name, overwrite, si };
        let files = vec![xlsx::check(&request, sink, who).map_err(|e| refused(report, page_number, e))?];
        if dry {
            return Ok(Written { files, ..Default::default() });
        }
        let staged = xlsx::prepare(&request, sink, who).map_err(|e| refused(report, page_number, e))?;
        let event = staged.event();
        Ok(Written { files, prepared: Some((event, placed(staged, |f| f.place().map(drop)))), ..Default::default() })
    }

    fn result(&self, report: &ResolvedReport, written: &Written, dry_run: bool) -> Result<CValue, BusError> {
        let (files, leftovers) = (written.files.clone(), written.leftovers.clone());
        let sheets =
            ExportResult { report: report.digest, dry_run, files, left_out: report.left_out(), leftovers }.to_value();
        if matches!(self.def.id.as_str(), id if id == trimmed(csv::EXPORT_CSV) || id == trimmed(xlsx::EXPORT_SPREADSHEET))
        {
            return Ok(sheets);
        }
        let Arr(files) = get(fields(&sheets)?, "files")? else { return Err(bad("no file")) };
        let shown = written.warnings.iter().take(commands::MAX_WARNINGS).map(commands::warning_value).collect();
        Ok(obj([
            ("report", Str(report.digest.as_str().to_owned())),
            ("dry_run", Bool(dry_run)),
            ("file", files.first().cloned().ok_or_else(|| bad("no file"))?),
            ("warnings", Arr(shown)),
            ("warning_count", number(written.warnings.len())),
            ("left_out", texts(report.left_out())),
        ]))
    }

    fn run(&self, view: &dyn StateView, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
        if [EXCLUDE_RESULT, INCLUDE_RESULT].map(trimmed).contains(&self.def.id.as_str()) {
            return self.omit(view, ctx, args);
        }
        if self.def.id != "report.generate_report" {
            return self.export(view, ctx, args, dry);
        }
        let (report, _) = self.generate(view, ctx, &generate_params(args)?)?;
        let from = &report.provenance;
        let result = obj([
            ("digest", Str(report.digest.as_str().to_owned())),
            ("head", Str(from.head.digest().as_str().to_owned())),
            ("locale", Str(from.locale.clone())),
            ("locale_release", Str(from.locale_release.clone())),
            ("page_count", number(report.pages.len())),
            ("warning_count", number(report.warnings.len())),
            ("left_out", texts(report.left_out())),
        ]);
        Ok(HandlerOutcome::with_result(vec![], Some(result)))
    }
}

impl Handler for Host {
    /// A preview of an export changes nothing, so the journal gets no entry for it.
    fn unchanged(&self, result: &CValue) -> bool {
        matches!(result, Obj(o) if flag(o, "dry_run"))
    }
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(HandlerError::Refused(bad("reports require the extended bus")))
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let done = Host::run(self, view, ctx, fields(params.value())?, caps.dry_run());
        done.map_err(|e| if ctx.cancel().is_cancelled() { HandlerError::Cancelled } else { HandlerError::Refused(e) })
    }
}

fn register(
    set: &mut HandlerSet,
    parts: &ProjectParts,
    defs: Result<Vec<CommandDef>, DefError>,
) -> Result<(), BusError> {
    let poses = Arc::new(Poses::of(parts));
    for def in defs.map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))? {
        let host = Host {
            def: def.clone(),
            roots: Arc::clone(&parts.free.roots),
            tree: parts.tree.clone(),
            scan: parts.scan.clone(),
            poses: Arc::clone(&poses),
            policy: parts.free.capture_policy,
            namespace: parts.namespace,
            project: parts.project,
            undo: Arc::clone(&parts.undo),
            version: Arc::clone(&parts.free.version),
            entries: Arc::clone(&parts.entries),
        };
        set.register(def, Box::new(host))?;
    }
    Ok(())
}

/// `report.generate_report@1` of `fid-report`.
pub(crate) fn generate(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, fid_registry_build::report_generation_defs())
}

/// The exports of `fid-report-out`: a whole report, and its tables.
pub(crate) fn exports(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, commands::command_defs())?;
    register(set, parts, fid_report_out::sheet::command_defs())
}
