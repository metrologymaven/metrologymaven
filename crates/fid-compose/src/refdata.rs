//! Reference data on the bus: the self-test of the running kernel, the two reads of the datasets, and
//! the freezing and the view of a release (`fid-rdl`).
//!
//! The program carries one release ([`BUILTIN_RELEASE`]); the host can add others
//! ([`crate::uncertainty::Inputs::releases`]). The kernel under test is the running one, asked
//! through its call interface with the bytes any other caller would send.
//!
//! The commands work without a project as well. A self-test then has to be a dry run, because there
//! is no journal to keep its record.

use fid_bus::error::{BusError, Detail, PolicyReason, ValidationReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::policy::fs::{is_handle, resolve, resolve_read_folder, ReadFolder, Roots};
use fid_canon::{parse_with_limits, CValue, MAX_DEPTH};
use fid_fit::contract::{FitParams, PointsView};
use fid_kci::{AlgorithmId, KernelAlgorithm as _, KernelError};
use fid_rdl::freeze::{
    self, FreezeCtx, FreezeError, FreezeEvent, FreezeInputs, FreezeJournal, FreezeParams, FrozenReleases,
    ShowReleaseCtx, ShowReleaseParams, FREEZE_RELEASE,
};
use fid_rdl::selftest::{
    self, Answer, Builtin, ReleaseFiles, RunRecord, SelfTestCtx, SelfTestError, SelfTestJournal, SelfTestKernel,
    SelfTestParams, BUILTIN_RELEASE, RUN_SELFTEST,
};
use fid_rdl::{ListParams, RdlError, RdlStore, ReleaseError, ShowParams, LIST_DATASET, SHOW_DATASET};
use fid_registry::CommandDef;
use fid_types::{Digest, PrincipalKind};
use fid_unc::model_store::{bind_release_manifest, ReleaseManifestSource, RunningKernel};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Read as _;
use std::sync::{Arc, OnceLock};

use crate::sources::{FreeParts, ProjectParts};
use crate::uncertainty::{artifact, differs, failed, invalid, not_now, unknown, Inputs};

/// The version of the fits the self-test calls.
const FIT_VERSION: &str = "1.0.0";
/// The seed of the fits that draw random starts. It is the one the GD&T commands use.
const FIT_SEED: u64 = 0;
/// Largest answer of a fit.
const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// The digest of the release manifest of the running kernel, or `None` for a program that has none.
fn digest_of(kernel: &dyn RunningKernel, source: &dyn ReleaseManifestSource) -> Result<Option<Digest>, BusError> {
    match source.release_manifest() {
        Err(_) => Ok(None),
        Ok(_) => Ok(Some(bind_release_manifest(source, kernel).map_err(|e| not_now(&e))?.manifest_digest())),
    }
}

pub(crate) fn manifest_digest(inputs: &Inputs) -> Result<Option<Digest>, BusError> {
    digest_of(inputs.running_kernel(), inputs.manifest_source())
}

struct Running<'a> {
    kernel: &'a dyn RunningKernel,
    manifest: Option<Digest>,
    ctx: &'a HandlerCtx,
}

impl<'a> Running<'a> {
    /// A program without a release manifest is no release, and its record says `null`. A manifest that
    /// is there but not that of this kernel is an error, not a kernel without one.
    fn new(
        kernel: &'a dyn RunningKernel,
        source: &dyn ReleaseManifestSource,
        ctx: &'a HandlerCtx,
    ) -> Result<Running<'a>, BusError> {
        Ok(Running { kernel, manifest: digest_of(kernel, source)?, ctx })
    }
}

impl SelfTestKernel for Running<'_> {
    fn manifest_digest(&self) -> Option<Digest> {
        self.manifest
    }

    fn version(&self, _: &str) -> String {
        FIT_VERSION.to_owned()
    }

    fn cancelled(&self) -> bool {
        self.ctx.cancel().is_cancelled()
    }

    fn artifact_digest(&self) -> Option<Digest> {
        // The kernel is linked into this program and is no artifact of its own.
        None
    }

    fn evaluate(&self, aim: &str, points: &[[f64; 3]]) -> Result<Answer, String> {
        // With the reason of the algorithm, so that a refusal can be told from a fault.
        let code = |e: &KernelError| match e.reason() {
            Some(reason) => format!("{}: {reason}", e.code()),
            None => e.code().to_owned(),
        };
        let algorithm = AlgorithmId::parse(&format!("{aim}@{FIT_VERSION}")).map_err(|_| "bad aim".to_owned())?;
        let Some(fit) = fid_kernel::fits::FITS.iter().find(|f| f.id() == algorithm) else {
            return Ok(Answer::NotProvided);
        };
        let xyz: Vec<f64> = points.iter().flatten().copied().collect();
        let view = PointsView::new(&xyz, None).map_err(|e| e.code().to_owned())?;
        let seed = fit.seeded().then_some(FIT_SEED);
        let call =
            fid_kernel::fits::call(&algorithm, &view, &FitParams::new(fit.method()), seed).map_err(|e| code(&e))?;
        match self.kernel.evaluate(&call) {
            Ok(result) => parse_with_limits(result.output(), MAX_OUTPUT_BYTES, MAX_DEPTH)
                .map(Answer::Output)
                .map_err(|_| "the output is not JSON".to_owned()),
            Err(KernelError::UnknownAlgorithm(_)) => Ok(Answer::NotProvided),
            Err(e) => Ok(Answer::Refused(code(&e))),
        }
    }
}

fn selftest_error(e: &SelfTestError) -> BusError {
    match e {
        SelfTestError::ReleaseNotFound => unknown(e),
        SelfTestError::ReleaseInvalid(_) => artifact(e),
        SelfTestError::SubsetInvalid(_) | SelfTestError::UnknownMpeTable => invalid(e),
        SelfTestError::Cancelled | SelfTestError::Journal(_) | SelfTestError::Internal(_) => failed(e),
    }
}

fn data_error(e: &RdlError) -> BusError {
    match e.code() {
        "dataset_not_found" => unknown(e),
        "bad_params" => invalid(e),
        _ => failed(e),
    }
}

/// The built-in release, or the one of the host with this name.
fn release<'a>(inputs: &'a Inputs, name: &str) -> Result<Option<&'a dyn ReleaseFiles>, BusError> {
    static BUILTIN: OnceLock<Option<Builtin>> = OnceLock::new();
    if name == BUILTIN_RELEASE {
        let builtin = BUILTIN.get_or_init(|| Builtin::open().ok()).as_ref();
        return builtin.map(|b| Some(b as &dyn ReleaseFiles)).ok_or_else(|| failed("the built-in release"));
    }
    Ok(inputs.releases.iter().find(|(n, _)| n == name).map(|(_, f)| f.as_ref() as &dyn ReleaseFiles))
}

/// The records of every release, for the reads. An ID that several releases have is taken from the
/// first, the built-in one.
fn datasets(inputs: &Inputs) -> Result<RdlStore, BusError> {
    let mut store = RdlStore::new();
    let names = std::iter::once(BUILTIN_RELEASE).chain(inputs.releases.iter().map(|(n, _)| n.as_str()));
    for name in names {
        let Some(files) = release(inputs, name)? else { continue };
        let set = selftest::open_release(name, files).map_err(|e| selftest_error(&e))?;
        for (id, digest) in set.members() {
            if store.get(id).is_none() {
                let record = selftest::open_member(&set, files, id, digest).map_err(|e| selftest_error(&e))?;
                store.insert(record).map_err(|e| data_error(&e))?;
            }
        }
    }
    Ok(store)
}

/// The refusal with the parameter or the file that it is about.
fn about(what: &str, e: BusError) -> BusError {
    let detail = format!("{what}: {}", e.detail().as_untrusted_str());
    BusError::from_wire(e.code().as_str(), e.reason(), &detail).unwrap_or(e)
}

fn handle_only(value: &str) -> Result<(), BusError> {
    if is_handle(value) {
        return Ok(());
    }
    Err(BusError::Policy(PolicyReason::RawPathRefused, Detail::new("an import handle is required")))
}

/// The selection that the parameter `param` of a call names, read below an approved import root. Only a
/// person may name it by a path, which the bus checks.
fn selection(
    param: &str,
    handle: &str,
    def: &CommandDef,
    ctx: &HandlerCtx,
    roots: &Roots,
) -> Result<Vec<u8>, BusError> {
    let limit = fid_rdl::MAX_SELECTION_BYTES;
    let mut bytes = Vec::new();
    let file = resolve(ctx.principal(), def, param, handle, roots)?.open_read()?;
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|_| failed("the selection cannot be read"))?;
    if bytes.len() > limit {
        return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new("the selection is too large")));
    }
    Ok(bytes)
}

#[derive(Default)]
struct Pending(Vec<CValue>);

impl SelfTestJournal for Pending {
    fn commit(&mut self, record: &RunRecord) -> Result<(), String> {
        self.0.push(record.to_value());
        Ok(())
    }
}

struct SelfTest {
    def: CommandDef,
    inspection: Arc<crate::inspection::Inputs>,
    roots: Arc<Roots>,
}

impl SelfTest {
    fn answer(&self, params: &CValue, ctx: &HandlerCtx, dry_run: bool) -> Result<(Vec<Event>, CValue), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let CValue::Obj(o) = params else { return Err(invalid("params is not an object").into()) };
        let text = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        };
        let inputs = &self.inspection.uncertainty;
        let name = text("release").unwrap_or_else(|| BUILTIN_RELEASE.to_owned());
        let chosen = text("subset")
            .map(|h| handle_only(&h).and_then(|()| selection("subset", &h, &self.def, ctx, &self.roots)))
            .transpose()?;
        let mut journal = Pending::default();
        let kernel = Running::new(inputs.running_kernel(), inputs.manifest_source(), ctx)?;
        let mut call = SelfTestCtx {
            kernel: &kernel,
            release: release(inputs, &name)?,
            selection: chosen,
            journal: &mut journal,
            dry_run,
        };
        let params = SelfTestParams { release: Some(name), subset: text("subset"), mpe_table: text("mpe_table") };
        let record = selftest::run_selftest(&mut call, params).map_err(|e| match e {
            SelfTestError::Cancelled => HandlerError::Cancelled,
            e => selftest_error(&e).into(),
        })?;
        let events = journal.0.into_iter().map(|body| Ok(Event::new(EventType::new(RUN_SELFTEST)?, body)));
        Ok((events.collect::<Result<_, BusError>>()?, record.0.to_value()))
    }
}

impl Handler for SelfTest {
    fn run(&self, _: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(params.value(), ctx, false).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.answer(params.value(), ctx, false).map(|(events, result)| (events, Some(result)))
    }

    /// A dry run returns the event a real run would commit, like every command
    /// (`CORE.BUS.PIPE.STAGE` AC-8); the bus commits nothing.
    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        _: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.run_with_result(view, params, ctx)?;
        Ok(HandlerOutcome::with_result(events, result))
    }
}

/// The files of a release directory: a folder below an approved import root, or the folder at a path
/// that a person gave. A path in it has at most one folder.
/// The refusal of the bus is kept, which the text that `fid-rdl` passes on would lose.
struct Directory<'a> {
    handle: &'a str,
    def: &'a CommandDef,
    ctx: &'a HandlerCtx,
    roots: &'a Roots,
    /// The folders that were opened, by name.
    open: RefCell<BTreeMap<String, ReadFolder>>,
    refused: RefCell<Option<BusError>>,
}

impl Directory<'_> {
    fn file(&self, path: &str, limit: usize) -> Result<Vec<u8>, BusError> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let mut open = self.open.borrow_mut();
        if !open.contains_key(folder) {
            let handle = if folder.is_empty() { self.handle.to_owned() } else { format!("{}/{folder}", self.handle) };
            let target = resolve_read_folder(self.ctx.principal(), self.def, "from", &handle, self.roots)?;
            open.insert(folder.to_owned(), target.open_read()?);
        }
        let folder = open.get(folder).ok_or_else(|| failed("the folder is not open"))?;
        let mut bytes = Vec::new();
        let file = folder.open_file(name)?;
        file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|_| failed("the file cannot be read"))?;
        if bytes.len() > limit {
            return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new("a file is too large")));
        }
        Ok(bytes)
    }
}

impl ReleaseFiles for Directory<'_> {
    fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        self.file(path, limit).map_err(|e| {
            let text = e.detail().as_untrusted_str().to_owned();
            *self.refused.borrow_mut() = Some(about(path, e));
            text
        })
    }
}

fn freeze_error(e: &FreezeError) -> BusError {
    match e {
        FreezeError::PrincipalNotHuman => BusError::Policy(PolicyReason::HumanOnly, Detail::new(&e.to_string())),
        FreezeError::CandidateName => invalid(e),
        FreezeError::Release(r) => match r {
            ReleaseError::InvalidName
            | ReleaseError::SelectionTooLarge
            | ReleaseError::SelectionInvalid { .. }
            | ReleaseError::SelectionEmpty => invalid(e),
            ReleaseError::DatasetNotFound { .. } => unknown(e),
            ReleaseError::Internal => failed(e),
            _ => artifact(e),
        },
        FreezeError::ReleaseExists { .. } | FreezeError::SourceDiffers { .. } | FreezeError::ResultDiffers { .. } => {
            differs(e)
        }
        FreezeError::DigestInvalid => invalid(e),
        FreezeError::TooLarge => BusError::Validation(ValidationReason::InputLimit, Detail::new(&e.to_string())),
        FreezeError::ReleaseNotFound { .. } => unknown(e),
        FreezeError::SourceInvalid(_) | FreezeError::Points { .. } | FreezeError::FileUnreadable { .. } => artifact(e),
        FreezeError::Cancelled | FreezeError::Journal(_) | FreezeError::BadEvent(_) => failed(e),
    }
}

/// The releases that the project at the head of `view` has frozen; none without a project.
fn frozen(view: &dyn StateView) -> Result<FrozenReleases, BusError> {
    let mut out = FrozenReleases::default();
    for (_, event) in view.project_events() {
        if event.type_id().as_str() == FREEZE_RELEASE {
            let event = FreezeEvent::from_value(event.body()).map_err(|e| failed(&e))?;
            out.apply(event).map_err(|e| failed(&e))?;
        }
    }
    Ok(out)
}

#[derive(Default)]
struct PendingFreeze(Vec<CValue>);

impl FreezeJournal for PendingFreeze {
    fn commit(&mut self, event: &FreezeEvent) -> Result<(), String> {
        self.0.push(event.to_value());
        Ok(())
    }
}

/// `rdl.freeze_release@1` and `rdl.show_release@1`.
struct Releases {
    def: CommandDef,
    inspection: Arc<crate::inspection::Inputs>,
    roots: Arc<Roots>,
}

impl Releases {
    fn text(params: &CValue, key: &str) -> Result<String, BusError> {
        match params {
            CValue::Obj(o) => match o.get(key) {
                Some(CValue::Str(s)) => Ok(s.clone()),
                _ => Err(invalid(format!("{key} is missing"))),
            },
            _ => Err(invalid("params is not an object")),
        }
    }

    fn freeze(&self, view: &dyn StateView, p: &CValue, ctx: &HandlerCtx) -> Result<(Vec<Event>, CValue), HandlerError> {
        let params = FreezeParams {
            name: Self::text(p, "name")?,
            from: Self::text(p, "from")?,
            source_digest: Self::text(p, "source_digest")?,
            result_digest: Self::text(p, "result_digest")?,
            select: Self::text(p, "select")?,
        };
        let handle = params.from.clone();
        let files = Directory {
            handle: handle.trim_end_matches('/'),
            def: &self.def,
            ctx,
            roots: &self.roots,
            open: RefCell::default(),
            refused: RefCell::default(),
        };
        let supplied = &self.inspection.uncertainty.releases;
        let mut journal = PendingFreeze::default();
        let inputs = FreezeInputs {
            files: &files,
            selection: selection("select", &params.select, &self.def, ctx, &self.roots)
                .map_err(|e| about("select", e))?,
            frozen: &frozen(view)?,
            supplied: std::iter::once(BUILTIN_RELEASE.to_owned())
                .chain(supplied.iter().map(|(n, _)| n.clone()))
                .collect(),
            cancelled: &|| ctx.cancel().is_cancelled(),
        };
        let mut call = FreezeCtx {
            human: ctx.principal().kind() == PrincipalKind::Human || ctx.before_request(),
            inputs,
            journal: &mut journal,
        };
        let done = freeze::freeze_release(&mut call, params).map_err(|e| match e {
            FreezeError::Cancelled => HandlerError::Cancelled,
            // What the bus refuses to open is its own refusal. For a file that is not there the text of
            // `fid-rdl` says which.
            e => match files.refused.take() {
                Some(refused @ BusError::Policy(..)) => refused.into(),
                _ => freeze_error(&e).into(),
            },
        })?;
        let events = journal.0.into_iter().map(|body| Ok(Event::new(EventType::new(FREEZE_RELEASE)?, body)));
        let result = [
            ("count".to_owned(), CValue::Num(f64::from(done.count))),
            ("name".to_owned(), CValue::Str(done.name)),
            ("source".to_owned(), CValue::Str(done.source)),
            ("source_digest".to_owned(), CValue::Str(done.source_digest)),
            ("suite_digest".to_owned(), CValue::Str(done.suite_digest)),
        ];
        Ok((events.collect::<Result<_, BusError>>()?, CValue::Obj(result.into())))
    }

    fn show(&self, view: &dyn StateView, p: &CValue) -> Result<CValue, BusError> {
        let params = ShowReleaseParams { name: Self::text(p, "name")? };
        let files = release(&self.inspection.uncertainty, &params.name)?;
        let supplied =
            files.map(|f| selftest::open_release(&params.name, f)).transpose().map_err(|e| selftest_error(&e))?;
        let ctx = ShowReleaseCtx { frozen: &frozen(view)?, supplied };
        freeze::show_release(&ctx, params).map(|r| r.to_value()).map_err(|e| freeze_error(&e))
    }
}

impl Handler for Releases {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        if self.def.effects.is_empty() {
            return Ok((Vec::new(), Some(self.show(view, params.value())?)));
        }
        self.freeze(view, params.value(), ctx).map(|(events, result)| (events, Some(result)))
    }
}

/// The view of a release, or with `writes` the freezing.
fn releases(set: &mut HandlerSet, parts: &FreeParts, writes: bool) -> Result<(), BusError> {
    for def in freeze::declarations().into_iter().map(|d| d.def).filter(|d| d.effects.is_empty() != writes) {
        let (inspection, roots) = (Arc::clone(&parts.inspection), Arc::clone(&parts.roots));
        set.register(def.clone(), Box::new(Releases { def, inspection, roots }))?;
    }
    Ok(())
}

/// `fid-rdl` with a project: a release can be frozen as well, because there is a journal to say who
/// did it.
pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    register(set, &parts.free)?;
    releases(set, &parts.free, true)
}

/// `fid-rdl`: the self-test and the reads of the datasets and the releases, with a project or without.
pub(crate) fn register(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    for d in selftest::declarations() {
        let handler =
            SelfTest { def: d.def.clone(), inspection: Arc::clone(&parts.inspection), roots: Arc::clone(&parts.roots) };
        set.register(d.def, Box::new(handler))?;
    }
    releases(set, parts, false)?;
    let inputs = Arc::clone(&parts.inspection);
    let list: crate::reads::ReadFn = Box::new(move |params, _| {
        let params = ListParams::from_value(params).map_err(|e| data_error(&e))?;
        fid_rdl::list_dataset(&datasets(&inputs.uncertainty)?, &params).map_err(|e| data_error(&e))
    });
    let inputs = Arc::clone(&parts.inspection);
    let show: crate::reads::ReadFn = Box::new(move |params, _| {
        let params = ShowParams::from_value(params).map_err(|e| data_error(&e))?;
        fid_rdl::show_dataset(&datasets(&inputs.uncertainty)?, &params).map_err(|e| data_error(&e))
    });
    let defs = fid_rdl::command_defs().map_err(|e| not_now(&e))?;
    crate::reads::register(set, defs, vec![(LIST_DATASET, list), (SHOW_DATASET, show)])
}
