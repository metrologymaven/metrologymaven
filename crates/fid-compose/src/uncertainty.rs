//! Uncertainty Models, instrument models and Open Reference Suites on the bus: the project
//! commands of `fid-unc` and `fid-unc-inst` and the two suite reads of `fid-ors`.
//!
//! The crates own the rules. This module gives them what they ask a host for:
//!
//! - **The store of the branch.** It is rebuilt for each call from the committed events at the
//!   head the bus runs the call against, so an undo, a redo or a reopened project shows exactly
//!   the models of that head. Each document is read back and hashed again on the way.
//! - **The blob store.** A document travels in the event that creates it
//!   (`{"documents": {<address>: <document>}, "record": <event>}`), so no separate write can
//!   outlive a refused commit and a project carries its models. A document over
//!   [`MAX_DOCUMENT_BYTES`] is refused.
//! - **Files.** Only a `root:` handle of an approved import root to a `.json` file, for people
//!   too; the checks are those of the bus ([`fid_bus::policy::fs::resolve`]).
//! - **The kernel** ([`Inputs`]). The default is the kernel of this program, which is no release build. Models
//!   are checked against what the build says of it, and everything that comes from it is marked
//!   ([`crate::unreleased`], D-108).
//!
//! An agent's commit goes to its own branch. The branch is known here once the agent has one; a
//! dry run does not need it.

use fid_bus::error::{
    BusError, ConflictReason, Detail, InternalReason, NotFoundReason, PolicyReason, PreconditionReason,
    ValidationReason,
};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::policy::fs::{is_handle, resolve, Roots};
use fid_bus::principal::Principal;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, MAX_DEPTH};
use fid_kci::{AlgorithmTable, KernelCall, KernelError, KernelResult};
use fid_ors::{CheckParams, OrsError, SuiteStore, CHECK_SUITE, LIST_SUITE};
use fid_registry::CommandDef;
use fid_types::{Digest, PrincipalKind};
use fid_unc::model_store::{
    self as models, BlobKey, CreateModelEvent, ModelBlobs, ModelFiles, ModelJournal, ModelStore, ReleaseManifestSource,
    RunningKernel, StoreError, UncCtx, CREATE_MODEL,
};
use fid_unc_inst::{
    self as inst, DeriveCtx, DeviceDirectory, DeviceRecord, InstCtx, InstError, InstEvent, InstJournal,
    InstrumentStore, MpeError, MpeMaps, BIND_INSTRUMENT_MODEL, DERIVE_INSTRUMENT_MODEL, IMPORT_INSTRUMENT_MODEL,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read as _;
use std::sync::Arc;

use crate::sources::{FreeParts, ProjectParts};

/// Largest document one event carries: with the parameters beside it, an entry stays within the
/// 16 MiB a payload may have.
pub const MAX_DOCUMENT_BYTES: usize = 6 * 1024 * 1024;
/// The branch a dry run of an agent without a branch is checked against. It is never recorded.
const DRY_RUN_BRANCH: &str = "agent/dry-run/1";

/// What the host gives the uncertainty commands. The default is what this program holds itself.
#[derive(Default, Clone)]
pub struct Inputs {
    /// The running kernel, which must answer with its own compiled-in core digest
    /// ([`RunningKernel`], host trust). By default the kernel in this program.
    pub kernel: Option<Arc<dyn RunningKernel + Send + Sync>>,
    /// The manifest file released with that kernel.
    pub release_manifest: Option<Arc<dyn ReleaseManifestSource + Send + Sync>>,
    /// The connected devices.
    pub devices: Option<Arc<dyn DeviceDirectory + Send + Sync>>,
    /// The tables that say what the accuracy terms of a datasheet stand for (`mpe-map/v1`), by ID.
    /// The program ships none: each needs the review of a person who knows the standard.
    pub mpe_maps: BTreeMap<String, Vec<u8>>,
    /// The released and staged reference suites.
    pub suites: SuiteStore,
    /// What evaluates the cases of the suites. By default the commands of this program ([`crate::suites`]).
    pub suite_host: Option<Arc<dyn fid_ors::run::SuiteHost + Send + Sync>>,
    /// Releases of reference data by name, beside the one the program carries.
    pub releases: Vec<(String, Arc<dyn fid_rdl::selftest::ReleaseFiles + Send + Sync>)>,
    /// The decision rules of the tenant, beside the built-in ones.
    pub customer_rules: Vec<fid_kdec::DecisionRule>,
}

impl fmt::Debug for Inputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inputs").finish_non_exhaustive()
    }
}

impl Inputs {
    /// The kernel of the host, or the one in this program.
    pub(crate) fn running_kernel(&self) -> &(dyn RunningKernel + Sync) {
        self.kernel.as_deref().map_or(&OwnKernel as &(dyn RunningKernel + Sync), |k| k)
    }

    /// The kernel for uncertainty models, with the manifest it is checked against. If the host gives neither, it
    /// is the kernel of this program with what its build says of it, which counts as not released (D-108).
    /// Reference data and self-tests do not use this one.
    pub(crate) fn model_kernel(&self) -> (&(dyn RunningKernel + Sync), &dyn ReleaseManifestSource) {
        let given = self.kernel.is_some() || self.release_manifest.is_some();
        if !given && crate::unreleased::is_unreleased(&OwnKernel) {
            (&crate::unreleased::Own, &crate::unreleased::Own)
        } else {
            (self.running_kernel(), self.manifest_source())
        }
    }

    /// Where its release manifest comes from.
    pub(crate) fn manifest_source(&self) -> &dyn ReleaseManifestSource {
        self.release_manifest.as_deref().map_or(&Absent as &dyn ReleaseManifestSource, |m| m)
    }
}

impl MpeMaps for Inputs {
    fn map(&self, id: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.mpe_maps.get(id).cloned())
    }
}

struct OwnKernel;

impl RunningKernel for OwnKernel {
    fn evaluate(&self, call: &KernelCall) -> Result<KernelResult, KernelError> {
        // Asked once per model call, for the core digest. A table that cannot be put together
        // reports none, so nothing is stored.
        match fid_kernel::table() {
            Ok(table) => fid_kci::evaluate(&table, call),
            Err(_) => Err(KernelError::ManifestCoreDigestUnset),
        }
    }

    fn with_table(&self, run: &mut dyn FnMut(&AlgorithmTable)) -> Result<(), KernelError> {
        run(&fid_kernel::table().map_err(|_| KernelError::ManifestCoreDigestUnset)?);
        Ok(())
    }
}

struct Absent;

impl ReleaseManifestSource for Absent {
    fn release_manifest(&self) -> Result<Vec<u8>, String> {
        Err("this program was started without a release manifest".to_owned())
    }
}

impl DeviceDirectory for Absent {
    fn device(&self, _: &str) -> Result<Option<DeviceRecord>, String> {
        Err("no device directory is connected".to_owned())
    }
}

// ------------------------------------------------------------------ errors

pub(crate) fn failed(e: impl fmt::Display) -> BusError {
    BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
}

pub(crate) fn invalid(e: impl fmt::Display) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(&e.to_string()))
}

pub(crate) fn artifact(e: impl fmt::Display) -> BusError {
    BusError::Validation(ValidationReason::BadArtifact, Detail::new(&e.to_string()))
}

pub(crate) fn not_now(e: impl fmt::Display) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(&e.to_string()))
}

pub(crate) fn policy(reason: &'static str, e: impl fmt::Display) -> BusError {
    let kind = if reason == "human_only" { PolicyReason::HumanOnly } else { PolicyReason::ClassForbidden };
    BusError::Policy(kind, Detail::new(&e.to_string()))
}

pub(crate) fn unknown(e: impl fmt::Display) -> BusError {
    BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&e.to_string()))
}

pub(crate) fn differs(e: impl fmt::Display) -> BusError {
    BusError::Conflict(ConflictReason::ExpectedDigestMismatch, Detail::new(&e.to_string()))
}

pub(crate) fn store_error(e: &StoreError) -> BusError {
    match e {
        StoreError::BadParams { .. } => invalid(e),
        StoreError::PolicyRefused { reason } => policy(reason, e),
        StoreError::FileUnreadable { .. } | StoreError::ModelUnreadable { .. } => artifact(e),
        // Each finding, one per line; a detail that is too long is cut with a marker.
        StoreError::ModelInvalid { findings } => artifact(format!("{e}\n{}", findings.join("\n"))),
        StoreError::KernelManifestUnset
        | StoreError::KernelManifestUnavailable { .. }
        | StoreError::KernelManifestMismatch { .. }
        | StoreError::ModelManifestStale { .. } => not_now(e),
        StoreError::VersionConflict { .. } | StoreError::DigestMismatch { .. } => differs(e),
        StoreError::ModelNotFound { .. } => unknown(e),
        StoreError::KernelUnavailable { .. }
        | StoreError::KernelManifestInvalid { .. }
        | StoreError::BlobStore { .. }
        | StoreError::Journal { .. }
        | StoreError::Internal { .. } => failed(e),
    }
}

fn inst_error(e: &InstError) -> BusError {
    match e {
        InstError::BadParams { .. } => invalid(e),
        InstError::PolicyRefused { reason } => policy(reason, e),
        InstError::FileUnreadable { .. } | InstError::Model(_) | InstError::DescriptorInvalid { .. } => artifact(e),
        InstError::Mpe(MpeError::MapNotFound) => unknown(e),
        InstError::Mpe(MpeError::MapNotReviewed) => not_now(e),
        InstError::Mpe(MpeError::DerivationDiffers) => differs(e),
        InstError::Mpe(_) => artifact(e),
        InstError::VersionConflict { .. } | InstError::DigestMismatch { .. } => differs(e),
        InstError::ModelNotFound { .. } | InstError::DeviceNotFound { .. } => unknown(e),
        InstError::DeviceUnavailable { .. } => not_now(e),
        InstError::BlobStore { .. } | InstError::Journal { .. } | InstError::Internal { .. } => failed(e),
    }
}

// ------------------------------------------------------------------ what the crates ask for

/// The documents of the committed events, and those of this call.
#[derive(Default)]
pub(crate) struct Documents(RefCell<BTreeMap<Digest, Vec<u8>>>);

impl ModelBlobs for Documents {
    fn put(&self, bytes: &[u8]) -> Result<BlobKey, String> {
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(format!("limit_exceeded: a document of a project has at most {MAX_DOCUMENT_BYTES} bytes"));
        }
        let address = Digest::from_bytes(fid_canon::digest_bytes(bytes).0);
        self.0.borrow_mut().insert(address, bytes.to_vec());
        Ok(BlobKey { address, size: bytes.len() as u64 })
    }

    fn get(&self, key: &BlobKey) -> Result<Vec<u8>, String> {
        let held = self.0.borrow();
        let bytes = held.get(&key.address).ok_or("the project does not hold this document")?;
        if bytes.len() as u64 != key.size {
            return Err("the document has another length".to_owned());
        }
        Ok(bytes.clone())
    }
}

/// Files below the approved import roots. The refusal of the bus is kept, which the text a crate
/// passes on would lose.
struct Files<'a> {
    principal: &'a Principal,
    roots: &'a Roots,
    /// The definition with `param` declared as the path it is.
    def: &'a CommandDef,
    param: &'static str,
    refused: RefCell<Option<BusError>>,
}

impl Files<'_> {
    fn open(&self, handle: &str, limit: usize) -> Result<Vec<u8>, BusError> {
        if !is_handle(handle) {
            return Err(BusError::Policy(PolicyReason::RawPathRefused, Detail::new("an import handle is required")));
        }
        let file = resolve(self.principal, self.def, self.param, handle, self.roots)?.open_read()?;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| BusError::Internal(InternalReason::Storage, Detail::new("the file cannot be read")))?;
        if bytes.len() > limit {
            let detail = format!("the file is larger than {limit} bytes");
            return Err(BusError::Validation(ValidationReason::InputLimit, Detail::new(&detail)));
        }
        Ok(bytes)
    }
}

impl ModelFiles for Files<'_> {
    fn read(&self, handle: &str, limit: usize) -> Result<Vec<u8>, String> {
        self.open(handle, limit).map_err(|e| {
            let text = e.reason().to_owned();
            *self.refused.borrow_mut() = Some(e);
            text
        })
    }
}

/// `def` with its `file` or `values` parameter declared as a path to a `.json` file, for the checks of the bus.
fn with_file(def: &CommandDef) -> CommandDef {
    let mut def = def.clone();
    if let CValue::Obj(schema) = &mut def.params_schema {
        if let Some(CValue::Obj(properties)) = schema.get_mut("properties") {
            for name in ["file", "values"] {
                if let Some(CValue::Obj(file)) = properties.get_mut(name) {
                    file.insert("path_like".to_owned(), CValue::Bool(true));
                    file.insert("x-extensions".to_owned(), CValue::Arr(vec![CValue::Str("json".to_owned())]));
                }
            }
        }
    }
    def
}

/// The events a command commits. The bus appends them after the handler, whole or not at all.
struct Pending<E> {
    next: u64,
    events: Vec<E>,
}

impl ModelJournal for Pending<CreateModelEvent> {
    fn commit(&mut self, event: &CreateModelEvent) -> Result<u64, String> {
        self.events.push(event.clone());
        Ok(self.next)
    }
}

impl InstJournal for Pending<InstEvent> {
    fn commit(&mut self, event: &InstEvent) -> Result<u64, String> {
        self.events.push(event.clone());
        Ok(self.next)
    }
}

// ------------------------------------------------------------------ events

fn member<'a>(v: &'a CValue, key: &str) -> Result<&'a CValue, BusError> {
    match v {
        CValue::Obj(o) => o.get(key).ok_or_else(|| failed(format!("the event has no {key}"))),
        _ => Err(failed("the event is not an object")),
    }
}

/// The event of `record` with the documents at `keys`.
fn sealed(command: &str, record: CValue, keys: &[BlobKey], blobs: &Documents) -> Result<Event, BusError> {
    let mut documents = BTreeMap::new();
    for key in keys {
        let bytes = blobs.get(key).map_err(failed)?;
        let document = parse_with_limits(&bytes, MAX_DOCUMENT_BYTES, MAX_DEPTH).map_err(failed)?;
        // Only the canonical form comes back byte for byte from the journal.
        if to_canonical_bytes(&document).map_err(failed)? != bytes {
            return Err(failed("a document of a model is not in its canonical form"));
        }
        documents.insert(key.address.as_str().to_owned(), document);
    }
    let body = [("documents".to_owned(), CValue::Obj(documents)), ("record".to_owned(), record)];
    Ok(Event::new(EventType::new(command)?, CValue::Obj(body.into())))
}

/// Each committed event of `kinds` at the head of `view` as the number of its operation and the
/// canonical bytes of its record. Its documents are added to `blobs`.
fn committed(view: &dyn StateView, kinds: &[&str], blobs: &Documents) -> Result<Vec<(u64, Vec<u8>)>, BusError> {
    let mut out = Vec::new();
    for (at, (_, event)) in (0_u64..).zip(view.project_events()) {
        if !kinds.contains(&event.type_id().as_str()) {
            continue;
        }
        let CValue::Obj(documents) = member(event.body(), "documents")? else {
            return Err(failed("the documents of the event are not an object"));
        };
        for (address, document) in documents {
            let key = blobs.put(&to_canonical_bytes(document).map_err(failed)?).map_err(failed)?;
            if key.address.as_str() != address {
                return Err(failed("a document of the project does not have the digest it is stored under"));
            }
        }
        out.push((at, to_canonical_bytes(member(event.body(), "record")?).map_err(failed)?));
    }
    Ok(out)
}

/// The branch the call commits to.
pub(crate) fn branch<'a>(ctx: &'a HandlerCtx, working: &'a str, dry_run: bool) -> Result<&'a str, BusError> {
    if ctx.principal().kind() != PrincipalKind::Agent {
        return Ok(working);
    }
    match ctx.review_branch() {
        Some(branch) => Ok(branch),
        None if dry_run => Ok(DRY_RUN_BRANCH),
        None => Err(not_now("the agent has no branch in this project yet")),
    }
}

fn flag(params: &CValue, key: &str) -> bool {
    matches!(params, CValue::Obj(o) if o.get(key) == Some(&CValue::Bool(true)))
}

// ------------------------------------------------------------------ handlers

type Reply = Result<(Vec<Event>, CValue), BusError>;
type Run = fn(&Adapter, &dyn StateView, &CValue, &HandlerCtx, bool) -> Reply;

struct Adapter {
    /// The definition, with `file` as a path ([`with_file`]).
    def: CommandDef,
    inspection: Arc<crate::inspection::Inputs>,
    roots: Arc<Roots>,
    working: String,
    run: Run,
}

impl Adapter {
    fn inputs(&self) -> &Inputs {
        &self.inspection.uncertainty
    }

    /// The parameters as the reader of the crate takes them, and the name of its tool.
    fn call(&self, params: &CValue) -> Result<(String, Vec<u8>), BusError> {
        Ok((self.def.id.replace('.', "_"), to_canonical_bytes(params).map_err(invalid)?))
    }

    fn files<'a>(&'a self, ctx: &'a HandlerCtx) -> Files<'a> {
        let param = if self.def.effects.iter().any(|e| e == DERIVE_INSTRUMENT_MODEL) { "values" } else { "file" };
        Files { principal: ctx.principal(), roots: &self.roots, def: &self.def, param, refused: RefCell::new(None) }
    }

    fn answer(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, CValue), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let dry_run = dry_run || flag(params.value(), "dry_run");
        Ok((self.run)(self, view, params.value(), ctx, dry_run)?)
    }
}

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(view, params, ctx, false).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.answer(view, params, ctx, false).map(|(events, result)| (events, Some(result)))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.answer(view, params, ctx, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, Some(result)))
    }
}

fn result_of(bytes: &[u8]) -> Result<CValue, BusError> {
    parse_with_limits(bytes, bytes.len(), MAX_DEPTH).map_err(failed)
}

/// The models of the branch at the head of the call. Their bytes go to `blobs`.
pub(crate) fn stored_models(view: &dyn StateView, blobs: &Documents) -> Result<ModelStore, BusError> {
    let mut store = ModelStore::new();
    for (at, record) in committed(view, &[CREATE_MODEL], blobs)? {
        let event = CreateModelEvent::from_canonical_bytes(&record).map_err(|e| failed(e.0))?;
        store.restore(&event, at, blobs).map_err(failed)?;
    }
    Ok(store)
}

fn model(a: &Adapter, view: &dyn StateView, params: &CValue, ctx: &HandlerCtx, dry_run: bool) -> Reply {
    let blobs = Documents::default();
    let mut store = stored_models(view, &blobs)?;
    let inputs = a.inputs();
    let files = a.files(ctx);
    let mut journal = Pending { next: view.project_events().len() as u64, events: Vec::new() };
    let writes = !a.def.effects.is_empty();
    let (kernel, release_manifest) = inputs.model_kernel();
    let mut call = UncCtx {
        principal: ctx.principal(),
        branch: if writes { branch(ctx, &a.working, dry_run)? } else { &a.working },
        store: &mut store,
        blobs: &blobs,
        files: &files,
        kernel,
        release_manifest,
        journal: &mut journal,
    };
    let (tool, raw) = a.call(params)?;
    let bytes = models::invoke_mcp(&mut call, &tool, &raw)
        .map_err(|e| files.refused.take().unwrap_or_else(|| store_error(&e)))?;
    let events = journal.events.iter().map(|e| sealed(CREATE_MODEL, e.to_value(), &[e.blob], &blobs));
    Ok((events.collect::<Result<_, _>>()?, result_of(&bytes)?))
}

/// The instrument models at the head of `view`.
pub(crate) fn instrument_models(view: &dyn StateView) -> Result<InstrumentStore, BusError> {
    stored_instruments(view, &Documents::default())
}

fn stored_instruments(view: &dyn StateView, blobs: &Documents) -> Result<InstrumentStore, BusError> {
    let mut store = InstrumentStore::new();
    for (at, record) in
        committed(view, &[IMPORT_INSTRUMENT_MODEL, BIND_INSTRUMENT_MODEL, DERIVE_INSTRUMENT_MODEL], blobs)?
    {
        let event = InstEvent::from_canonical_bytes(&record).map_err(|e| failed(e.0))?;
        store.restore(&event, at, blobs).map_err(failed)?;
    }
    Ok(store)
}

fn instrument(a: &Adapter, view: &dyn StateView, params: &CValue, ctx: &HandlerCtx, dry_run: bool) -> Reply {
    let blobs = Documents::default();
    let mut store = stored_instruments(view, &blobs)?;
    let files = a.files(ctx);
    let mut journal = Pending { next: view.project_events().len() as u64, events: Vec::new() };
    let writes = !a.def.effects.is_empty();
    let mut call = InstCtx {
        principal: ctx.principal(),
        branch: if writes { branch(ctx, &a.working, dry_run)? } else { &a.working },
        store: &mut store,
        blobs: &blobs,
        files: &files,
        devices: a.inputs().devices.as_deref().map_or(&Absent as &dyn DeviceDirectory, |d| d),
        journal: &mut journal,
    };
    let (tool, raw) = a.call(params)?;
    let reply = if files.param == "values" {
        let mut call = DeriveCtx { inst: call, maps: a.inputs(), dry_run };
        let derived = inst::mpe::command::params(&raw).and_then(|p| inst::derive_instrument_model(&mut call, p));
        derived.map(|d| d.to_value()).map_err(|e| files.refused.take().unwrap_or_else(|| inst_error(&e)))?
    } else {
        let bytes = inst::invoke_mcp(&mut call, &tool, &raw)
            .map_err(|e| files.refused.take().unwrap_or_else(|| inst_error(&e)))?;
        result_of(&bytes)?
    };
    let events = journal.events.iter().map(|e| {
        let documents = match e {
            InstEvent::Import(i) => vec![i.blob],
            InstEvent::Bind(b) => b.device.iter().map(|d| d.evidence).collect(),
            InstEvent::Derive(d) => vec![d.blob, d.evidence],
        };
        sealed(e.command(), e.to_value(), &documents, &blobs)
    });
    Ok((events.collect::<Result<_, _>>()?, reply))
}

fn register(set: &mut HandlerSet, parts: &ProjectParts, defs: Vec<CommandDef>, run: Run) -> Result<(), BusError> {
    for def in defs {
        let adapter = Adapter {
            def: with_file(&def),
            inspection: Arc::clone(&parts.free.inspection),
            roots: Arc::clone(&parts.free.roots),
            working: parts.branch.clone(),
            run,
        };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}

/// `fid-unc`: the reads of the shipped contributors and the three model commands.
pub(crate) fn models(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    crate::reads::unc(set)?;
    crate::decisions::uncertainties(set, parts)?;
    register(set, parts, models::command::declarations().into_iter().map(|d| d.def).collect(), model)
}

/// `fid-unc-inst`: the import, the binding and the read of instrument models, and the register of gauges.
pub(crate) fn instruments(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let mut defs = inst::command_defs().map_err(failed)?;
    let gauges: Vec<_> = inst::register::command_defs().map_err(failed)?.into_iter().map(|d| d.id).collect();
    defs.retain(|d| !gauges.contains(&d.id));
    register(set, parts, defs, instrument)?;
    crate::gauges::register(set, parts)
}

// ------------------------------------------------------------------ reference suites

fn suite_error(e: &OrsError) -> BusError {
    match e {
        OrsError::BadParams { .. } => invalid(e),
        OrsError::SuiteNotFound { .. } => unknown(e),
        OrsError::SuiteInvalid { .. } => artifact(e),
        OrsError::PreviousMismatch => not_now(e),
        OrsError::HandleConflict { .. } => differs(e),
        OrsError::Internal { .. } => failed(e),
    }
}

/// `fid-ors`: the check and the list of the suites the host holds, with a project or without.
pub(crate) fn suites(set: &mut HandlerSet, parts: &FreeParts) -> Result<(), BusError> {
    let inputs = Arc::clone(&parts.inspection);
    let check: crate::reads::ReadFn = Box::new(move |params, _| {
        let params = CheckParams::from_value(params).map_err(|e| suite_error(&e))?;
        fid_ors::command::check(&inputs.uncertainty.suites, &params).map_err(|e| suite_error(&e))
    });
    let inputs = Arc::clone(&parts.inspection);
    let list: crate::reads::ReadFn = Box::new(move |_, _| Ok(fid_ors::command::list(&inputs.uncertainty.suites)));
    crate::suites::register(set, parts)?;
    let defs = fid_ors::command_defs().map_err(failed)?;
    crate::reads::register(set, defs, vec![(CHECK_SUITE, check), (LIST_SUITE, list)])
}
