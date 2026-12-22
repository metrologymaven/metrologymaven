//! Reference data on the bus: the self-test of the running kernel and the two reads of the
//! datasets (`fid-rdl`).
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
use fid_bus::policy::fs::{is_handle, resolve, Roots};
use fid_canon::{parse_with_limits, CValue, MAX_DEPTH};
use fid_fit::contract::{FitParams, PointsView};
use fid_kci::{AlgorithmId, KernelAlgorithm as _, KernelError};
use fid_rdl::selftest::{
    self, Answer, Builtin, ReleaseFiles, RunRecord, SelfTestCtx, SelfTestError, SelfTestJournal, SelfTestKernel,
    SelfTestParams, BUILTIN_RELEASE, RUN_SELFTEST,
};
use fid_rdl::{ListParams, RdlError, RdlStore, ShowParams, LIST_DATASET, SHOW_DATASET};
use fid_registry::CommandDef;
use fid_types::Digest;
use fid_unc::model_store::{bind_release_manifest, ReleaseManifestSource, RunningKernel};
use std::io::Read as _;
use std::sync::{Arc, OnceLock};

use crate::sources::FreeParts;
use crate::uncertainty::{artifact, failed, invalid, not_now, unknown, Inputs};

/// The version of the fits the self-test calls.
const FIT_VERSION: &str = "1.0.0";
/// The seed of the fits that draw random starts. It is the one the GD&T commands use.
const FIT_SEED: u64 = 0;
/// Largest answer of a fit.
const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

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
        let manifest = match source.release_manifest() {
            Err(_) => None,
            Ok(_) => Some(bind_release_manifest(source, kernel).map_err(|e| not_now(&e))?.manifest_digest()),
        };
        Ok(Running { kernel, manifest, ctx })
    }
}

impl SelfTestKernel for Running<'_> {
    fn manifest_digest(&self) -> Option<Digest> {
        self.manifest
    }

    fn cancelled(&self) -> bool {
        self.ctx.cancel().is_cancelled()
    }

    fn artifact_digest(&self) -> Option<Digest> {
        // The kernel is linked into this program and is no artifact of its own.
        None
    }

    fn evaluate(&self, aim: &str, points: &[[f64; 3]]) -> Result<Answer, String> {
        let code = |e: &KernelError| e.code().to_owned();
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

/// The selection a call names, read below an approved import root.
fn selection(handle: &str, def: &CommandDef, ctx: &HandlerCtx, roots: &Roots) -> Result<Vec<u8>, BusError> {
    if !is_handle(handle) {
        return Err(BusError::Policy(PolicyReason::RawPathRefused, Detail::new("an import handle is required")));
    }
    let limit = fid_rdl::MAX_SELECTION_BYTES;
    let mut bytes = Vec::new();
    let file = resolve(ctx.principal(), def, "subset", handle, roots)?.open_read()?;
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
        let chosen = text("subset").map(|h| selection(&h, &self.def, ctx, &self.roots)).transpose()?;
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

/// `fid-rdl`: the self-test, the list and the view of the datasets, with a project or without.
pub(crate) fn register(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    for d in selftest::declarations() {
        let handler =
            SelfTest { def: d.def.clone(), inspection: Arc::clone(&parts.inspection), roots: Arc::clone(&parts.roots) };
        set.register(d.def, Box::new(handler))?;
    }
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
