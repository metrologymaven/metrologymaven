//! Reports of an open project: `report.generate_report@1`, and its exports as PDF, HTML, CSV and XLSX.
//!
//! A report is filled in at the current head ([`data`]) and gets a last part ([`about`]) that says what the
//! file of an import states, which alignment was used, which program and journal head it comes from, and
//! whether anyone signed it. An export journals the filled-in report, so its digest names the same report
//! later, and its file is moved to its name only after that entry is in the journal.
//!
//! Results that somebody left out are in no part of it but the one that names them ([`excluded`]).
//!
//! On the branch of a program run a report shows the part of the run alone ([`run`], decision D-125).

mod about;
mod data;
mod defaults;
mod excluded;
mod placement;
mod refusals;
mod run;
mod scans;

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
use fid_io_reg::{Principal, RootId};
use fid_journal_cmd::UndoSource;
use fid_project::Uuid;
use fid_registry::{CommandDef, DefError};
use fid_report::bind::{
    generate_report, GenerateCmdEnv, GenerateReportParams, MemoryScratch, ResolvedReport, ResolverRegistry,
};
use fid_report::doc::{show_report, ReportId, ShowReport};
use fid_report::fmt::{Catalog, DefaultDecimals};
use fid_report_out::sheet::{command::ExportResult, csv, xlsx};
use fid_report_out::{commands, html, names, pdf, ExportReceipt, ExportSink};
use fid_report_pdf::layout::{LayoutWarning, Setup};
use fid_store::Store;
use fid_types::Digest;
use placement::Placement;
use refusals::refused;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// `inspection` member of the events of an export.
const OUTPUT: &str = "report_output";
/// Most bytes of a filled-in report in the journal, below the 16 MiB of a command payload.
const MAX_REPORT_BYTES: usize = 12 << 20;
/// The version of the program, as `fid --version` gives it.
const VERSION: &str = env!("CARGO_PKG_VERSION");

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
}
fn flag(o: &Fields, key: &str) -> bool {
    o.get(key) == Some(&Bool(true))
}
fn number(n: usize) -> CValue {
    CValue::Num(n as f64)
}
/// The ID of a command without its major version, as its definition has it.
fn trimmed(command: &str) -> &str {
    command.trim_end_matches("@1")
}
fn si() -> CValue {
    Str("si".to_owned())
}

/// The report of the project that was filled in: its ID and its title.
type Source = Option<(Uuid, String)>;

/// The report to export.
struct Chosen {
    report: ResolvedReport,
    /// Its content, if the journal does not have it yet.
    content: CValue,
    /// Absent for a report that an earlier export wrote.
    source: Source,
    placement: Placement,
}

/// What to export and where to.
#[derive(Clone, Copy)]
struct Request<'a> {
    report: &'a ResolvedReport,
    root: &'a str,
    name: &'a str,
    overwrite: bool,
    si: bool,
}

/// The files of an export, and unless it is a dry run its journal event and the step that gives them their
/// names.
struct Written {
    files: Vec<ExportReceipt>,
    warnings: Vec<LayoutWarning>,
    prepared: Option<(CValue, Box<dyn PreparedFile>)>,
}

struct Host {
    def: CommandDef,
    roots: Arc<Roots>,
    tree: Option<TreeSnapshot>,
    scan: Option<Arc<crate::scan::Host>>,
    poses: Arc<Poses>,
    namespace: Uuid,
    project: Uuid,
    undo: Arc<dyn UndoSource>,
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
fn placed<T: Send + 'static, E: std::fmt::Display + 'static>(
    file: T,
    place: fn(T) -> Result<(), E>,
) -> Box<dyn PreparedFile> {
    Box::new(Placed(file, place))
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
    })
}

/// When the entry `hash` was made, as the journal has it.
fn entry_time(store: &Store, hash: &Digest) -> Result<Option<String>, BusError> {
    let header: Option<Vec<u8>> = store
        .read(|conn| {
            let mut found = conn.prepare("SELECT CAST(header AS BLOB) FROM entries WHERE stream = ?1 AND hash = ?2")?;
            let mut rows = found.query_map([crate::RECORD_STREAM, hash.as_str()], |row| row.get(0))?;
            rows.next().transpose()
        })
        .map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))?;
    let header = header.and_then(|bytes| fid_canon::parse(&bytes).ok());
    let utc = header
        .as_ref()
        .and_then(|h| Some(text(fields(get(fields(h).ok()?, "time").ok()?).ok()?, "utc").ok()?.to_owned()));
    Ok(utc)
}

/// Puts `more` warnings before those of the renderer.
fn add_warnings(result: &mut CValue, more: Vec<CValue>) {
    let Obj(result) = result else { return };
    if let Some(CValue::Num(n)) = result.get_mut("warning_count") {
        *n += more.len() as f64;
    }
    if let Some(Arr(shown)) = result.get_mut("warnings") {
        shown.splice(0..0, more);
        shown.truncate(commands::MAX_WARNINGS);
    }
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
        Ok(State { head, time, label, project: self.project })
    }

    fn generate(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        params: &GenerateReportParams,
    ) -> Result<(ResolvedReport, Source, Placement), BusError> {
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
        let choice = excluded::read(view, state.tree(), self.scan.as_ref())?;
        let out = choice.ids();
        let own = own.map(|run| run::RunPart::read(run, state.tree(), view, &out)).transpose()?;
        let stage = own.as_ref().map(|own| own.run.stage);
        let mut data = Data::read(view, state.tree(), &at.head, self.namespace, self.project, stage, &out)?;
        // A person knows the part by its serial. The label of the stage is the ID of the run.
        if let Some(own) = &own {
            let part = own.run.record.serial().unwrap_or("This run");
            data.stages.iter_mut().for_each(|(_, label)| part.clone_into(label));
        }
        let book = crate::inspection::book(self.project, view)?;
        let (resolvers, catalog, mut scratch) = (ResolverRegistry::new(), Catalog::english(), MemoryScratch::new());
        let mut report = loop {
            let mut env = GenerateCmdEnv {
                backend: &book.backend,
                builtins: &book.builtins,
                kinds: &book.kinds,
                resolvers: &resolvers,
                model: &data.model,
                journal: &data,
                catalog: &catalog,
                default_decimals: DefaultDecimals::initial(),
                kernel_version: VERSION.to_owned(),
                metadata: &data.metadata,
                query_provider: None,
                field_sources: vec![],
                custom_locales: BTreeMap::new(),
                scratch: &mut scratch,
            };
            match generate_report(params, &mut env) {
                Ok(report) => break report,
                // A template can name a characteristic of which every result is left out. Its row says so.
                Err(e) if e.code() == "report.not_found" && data.ask_for(&e.to_string()) => {}
                Err(e) => return Err(bad(format!("{}: {e}", e.code()))),
            }
        };
        let mut placement = Placement::default();
        if let Some(id) = params.report.as_deref().and_then(|id| ReportId::new(Uuid::parse(id).ok()?)) {
            let document = book.backend.stored(&id).ok_or_else(|| bad("report not found"))?;
            let document = document.open(&id, &book.kinds).map_err(|e| bad(e.to_string()))?;
            let (layout, frames) = crate::page_layout::of(view, book.backend.clone(), &id)?;
            placement = placement::place(&mut report.pages, &document, &layout, &frames);
        }
        let comparisons = match &self.scan {
            Some(host) => {
                let only = own.as_ref().map(|own| own.compared(view));
                let remark = |scan: &Uuid| own.as_ref()?.remark(scan).map(str::to_owned);
                let of_reference = |scan: &Uuid| own.as_ref()?.of_reference(scan).map(str::to_owned);
                scans::read(host, &self.poses, view, ctx, state.tree(), only.as_ref(), [&remark, &of_reference])?
            }
            None => scans::Comparisons::default(),
        };
        let of = match params.report.as_deref().map(Uuid::parse) {
            Some(Ok(id)) => {
                let shown = show_report(&book.backend, &book.kinds, &ShowReport { report: id })
                    .map_err(|e| bad(e.to_string()))?;
                Some((id, shown.title().untrusted_value().as_str().to_owned()))
            }
            _ => None,
        };
        let own = own.as_ref();
        let report = about::add(report, of.clone(), &data, &choice, &comparisons, own, view, &at, self.namespace)?;
        Ok((report, of, placement))
    }

    /// The report that `resolved` names, or without it the one that was made or changed last.
    fn resolve(&self, view: &dyn StateView, ctx: &HandlerCtx, resolved: Option<&str>) -> Result<Chosen, BusError> {
        let last;
        let resolved = match resolved {
            Some(resolved) => resolved,
            None => {
                last = crate::inspection::book(self.project, view)?.last().ok_or_else(|| {
                    bad("report.not_found: this project has no report yet. Make one with \
                         `fid report create-report --template char-table`")
                })?;
                &last
            }
        };
        if Digest::parse(resolved).is_err() {
            let params = GenerateReportParams { report: Some(resolved.to_owned()), ..Default::default() };
            let (report, source, placement) = self.generate(view, ctx, &params)?;
            // The journal keeps the content of a report once.
            let known = self.stored(view, report.digest.as_str())?.is_some();
            let content = if known { Null } else { report.to_content_value() };
            return Ok(Chosen { report, content, source, placement });
        }
        let found = self.stored(view, resolved)?;
        let chosen = |(report, setup)| Chosen {
            report,
            content: Null,
            source: None,
            placement: Placement { setup, warnings: vec![] },
        };
        found.map(chosen).ok_or_else(|| {
            BusError::Precondition(
                PreconditionReason::False,
                Detail::new(
                    "report.resolved_not_found: no earlier export in this project wrote a report with this digest; \
                     give the ID of the report instead",
                ),
            )
        })
    }

    /// The report that an earlier export kept under this digest, with the page set-up of the last one.
    fn stored(&self, view: &dyn StateView, resolved: &str) -> Result<Option<(ResolvedReport, Setup)>, BusError> {
        let mut setup = None;
        for (_, event) in view.project_events().iter().rev() {
            let Ok(body) = fields(event.body()) else { continue };
            if body.get("inspection") != Some(&Str(OUTPUT.to_owned())) {
                continue;
            }
            let data = fields(get(body, "data")?)?;
            if text(data, "report")? != resolved {
                continue;
            }
            if let (None, Some(v)) = (&setup, data.get("page_setup")) {
                setup = Some(placement::read(v)?);
            }
            if get(data, "content")? != &Null {
                let bytes = fid_canon::to_canonical_bytes(get(data, "content")?)
                    .map_err(|_| bad("report.resolved_invalid: the stored report"))?;
                let report = ResolvedReport::from_cas_bytes(&bytes).map_err(|e| bad(format!("{}: {e}", e.code())))?;
                if report.digest.as_str() != resolved {
                    return Err(bad("report.resolved_invalid: the stored report has another digest"));
                }
                return Ok(Some((report, setup.unwrap_or_default())));
            }
        }
        Ok(None)
    }

    fn export(&self, view: &dyn StateView, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
        let extension = self.extension();
        let table = extension == "csv";
        // What the call says is checked before the report is filled in, which can take a while.
        let flag_of_name = if table { "base" } else { "name" };
        let given = text(args, flag_of_name).ok();
        let given = given.map(|name| defaults::given(name, extension)).transpose()?;
        let id = match text(args, "root") {
            Ok(root) => root.trim_start_matches("root:").trim_start_matches('/').to_owned(),
            Err(_) if table => defaults::root(&self.roots, &["csv", "json"])?,
            Err(_) => defaults::root(&self.roots, &[extension])?,
        };
        let Chosen { report, content, source, placement } = self.resolve(view, ctx, text(args, "resolved").ok())?;
        let stem = match (given, &source) {
            (Some(stem), _) => stem.to_owned(),
            (None, Some((_, title))) => names::from_title(title),
            (None, None) => format!("report-{}", report.digest.hex().get(..8).unwrap_or_default()),
        };
        let name = if table { stem } else { format!("{stem}.{extension}") };
        let (root, overwrite) = (format!("root://{id}"), flag(args, "overwrite"));
        // The policy of the bus: the folder is approved for exports and takes this kind of file.
        let first = if table { format!("{name}-meta.json") } else { name.clone() };
        match fs::resolve(ctx.principal(), &self.def, "root", &format!("root:{id}/{first}"), &self.roots) {
            Err(BusError::Policy(PolicyReason::WouldOverwrite, _)) if overwrite => {}
            Err(BusError::Policy(PolicyReason::WouldOverwrite, _)) => {
                return Err(defaults::exists(&id, &first, flag_of_name))
            }
            checked => drop(checked?),
        }
        let roots = root_set(&self.roots)?;
        // Every folder in the settings of this computer is a local one.
        let local: BTreeSet<RootId> = self.roots.iter().filter_map(|r| RootId::new(r.id().as_str())).collect();
        let sink = ExportSink::new(&roots, &local);
        let request =
            Request { report: &report, root: &root, name: &name, overwrite, si: args.get("units") == Some(&si()) };
        let dry = dry || flag(args, "preview");
        if !dry && content != Null && report.to_content_canonical_bytes().map_or(true, |b| b.len() > MAX_REPORT_BYTES) {
            return Err(bad("limit_exceeded: the report is too large for one journal entry"));
        }
        let written = self.write(&request, &placement.setup, &sink, who(ctx), dry).map_err(|e| {
            // One of several files is there, and not the first.
            let name =
                e.detail().as_untrusted_str().strip_prefix("report.export_exists{").map(|n| n.trim_end_matches('}'));
            name.map(|name| defaults::exists(&id, name, flag_of_name)).unwrap_or(e)
        })?;
        let mut result = self.result(&report, &written, dry)?;
        if extension == "pdf" {
            add_warnings(&mut result, placement.warnings);
        }
        if let (Obj(result), Some((id, _))) = (&mut result, &source) {
            result.insert("report_id".to_owned(), Str(id.to_string()));
        }
        let Some((event, file)) = written.prepared else {
            return Ok(HandlerOutcome::with_result(vec![], Some(result)));
        };
        let data = obj([
            ("report", Str(report.digest.as_str().to_owned())),
            ("content", content),
            ("export", event),
            ("page_setup", pdf::setup_value(&placement.setup)),
        ]);
        let kind = format!("{}@{}", self.def.id, self.def.major);
        let event = Event::new(EventType::new(&kind)?, obj([("inspection", Str(OUTPUT.to_owned())), ("data", data)]));
        let mut outcome = HandlerOutcome::with_result(vec![event], Some(result));
        outcome.prepared.push(file);
        Ok(outcome)
    }

    /// The extension of the files that this command writes.
    fn extension(&self) -> &'static str {
        match self.def.id.as_str() {
            id if id == trimmed(pdf::EXPORT_PDF) => "pdf",
            id if id == trimmed(html::EXPORT_HTML) => "html",
            id if id == trimmed(csv::EXPORT_CSV) => "csv",
            _ => "xlsx",
        }
    }

    /// The files of the export under temporary names, or in a dry run only what they would be.
    fn write(
        &self,
        to: &Request<'_>,
        setup: &Setup,
        sink: &ExportSink<'_>,
        who: Principal,
        dry: bool,
    ) -> Result<Written, BusError> {
        let Request { report, root, name, overwrite, si } = *to;
        let plan = |(receipt, warnings)| Written { files: vec![receipt], warnings, prepared: None };
        let id = self.def.id.as_str();
        if id == trimmed(pdf::EXPORT_PDF) {
            let request = pdf::PdfRequest { report, setup, root, name, overwrite };
            if dry {
                return pdf::check(&request, sink, who).map(plan).map_err(|e| refused(report, e));
            }
            let file = pdf::prepare(&request, sink, who).map_err(|e| refused(report, e))?;
            let (files, warnings) = (vec![file.receipt().clone()], file.warnings().to_vec());
            let event = file.event();
            return Ok(Written { files, warnings, prepared: Some((event, placed(file, |f| f.place().map(drop)))) });
        }
        if id == trimmed(html::EXPORT_HTML) {
            let request = html::HtmlRequest { report, root, name, overwrite };
            if dry {
                return html::check(&request, sink, who).map(plan).map_err(|e| refused(report, e));
            }
            let file = html::prepare(&request, sink, who).map_err(|e| refused(report, e))?;
            let (files, warnings) = (vec![file.receipt().clone()], file.warnings().to_vec());
            let event = file.event();
            return Ok(Written { files, warnings, prepared: Some((event, placed(file, |f| f.place().map(drop)))) });
        }
        if id == trimmed(csv::EXPORT_CSV) {
            let request = csv::CsvRequest { report, root, base: name, overwrite, si };
            let files = csv::check(&request, sink, who).map_err(|e| refused(report, e))?;
            if dry {
                return Ok(Written { files, warnings: vec![], prepared: None });
            }
            let staged = csv::prepare(&request, sink, who).map_err(|e| refused(report, e))?;
            let event = staged.event();
            let prepared = Some((event, placed(staged, |f| f.place().map(drop))));
            return Ok(Written { files, warnings: vec![], prepared });
        }
        let request = xlsx::XlsxRequest { report, root, name, overwrite, si };
        let files = vec![xlsx::check(&request, sink, who).map_err(|e| refused(report, e))?];
        if dry {
            return Ok(Written { files, warnings: vec![], prepared: None });
        }
        let staged = xlsx::prepare(&request, sink, who).map_err(|e| refused(report, e))?;
        let event = staged.event();
        Ok(Written { files, warnings: vec![], prepared: Some((event, placed(staged, |f| f.place().map(drop)))) })
    }

    fn result(&self, report: &ResolvedReport, written: &Written, dry_run: bool) -> Result<CValue, BusError> {
        let sheets = ExportResult { report: report.digest, dry_run, files: written.files.clone() }.to_value();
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
        ]))
    }

    fn run(&self, view: &dyn StateView, ctx: &HandlerCtx, args: &Fields, dry: bool) -> Reply {
        if self.def.id != "report.generate_report" {
            return self.export(view, ctx, args, dry);
        }
        let (report, ..) = self.generate(view, ctx, &generate_params(args)?)?;
        let from = &report.provenance;
        let result = obj([
            ("digest", Str(report.digest.as_str().to_owned())),
            ("head", Str(from.head.digest().as_str().to_owned())),
            ("locale", Str(from.locale.clone())),
            ("locale_release", Str(from.locale_release.clone())),
            ("page_count", number(report.pages.len())),
            ("warning_count", number(report.warnings.len())),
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
        Host::run(self, view, ctx, fields(params.value())?, caps.dry_run()).map_err(HandlerError::Refused)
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
            namespace: parts.namespace,
            project: parts.project,
            undo: Arc::clone(&parts.undo),
        };
        set.register(def, Box::new(host))?;
    }
    Ok(())
}

/// `report.generate_report@1` of `fid-report`.
pub(crate) fn generate(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, fid_registry_build::report_generation_defs())
}

/// The commands of `fid-report` about results that the reports leave out.
pub(crate) fn excluded(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    excluded::register(set, parts)
}

/// The results that no report shows at the head of `view`.
pub(crate) fn left_out(view: &dyn StateView, tree: &fid_project::Tree) -> Result<BTreeSet<Uuid>, BusError> {
    excluded::ids(view, tree)
}

/// The exports of `fid-report-out`: a whole report, and its tables.
pub(crate) fn exports(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, parts, commands::command_defs())?;
    register(set, parts, fid_report_out::sheet::command_defs())
}
