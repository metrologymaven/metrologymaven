//! `VIZ.SHELL.DOCK.LAYOUT` registry command declarations (`view.save_layout@1`,
//! `view.apply_layout@1`, `view.list_layouts@1`), `fid-bus` handlers with agent `policy` refusal,
//! atomic Stage-8 [`LayoutCommitHook`], per-user settings journal [`UserSettingsLayoutBus`]
//! (`stream = "settings"`), and deterministic [`replay_layout_journal`] verifier (`AC-1`..`AC-6`).
//!
//! Lives in non-surface `viewer`-layer `fid-view-cmd` so `[surfaces]` `fid-shell` stays 100% free
//! of `[core]` dependencies (`lint-allowlist.toml` `[surfaces]`).

use fid_bus::error::{BusError, Detail, InternalReason, NotFoundReason, PolicyReason, ValidationReason};
use fid_bus::handler::{
    EntityId, EntityRef, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet,
    SettingKey, StateView, ValidParams,
};
use fid_bus::pipeline::{Bus, BusEnv, BusParts, CommitHook, CommitRecord, StagedFold, Watch};
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{CallParts, LocalBus};
use fid_bus::principal::{Channel, ChannelKind, Principal};
use fid_bus::route::SessionRouter;
use fid_bus::validate::{CommandTable, NoRoots};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue, Digest as CanonDigest};
use fid_journal::branch::BranchName;
use fid_journal::stream::{ActivityLog, ActivityLogConfig, Streams};
use fid_journal::{Clock as JournalClock, EntryTime, Field, HeaderBody, Journal, Manifests, GENESIS_PREV};
use fid_registry::manifest::ManifestInForce;
use fid_registry::{Catalogue, CommandDecl, CommandDef, ContextTypes, DefError, PredContext};
use fid_shell::{
    ApplyLayoutResult, DockHost, DockState, LayoutCatalog, LayoutError, LayoutId, LayoutName, LayoutOrigin,
    LayoutRecord, ListLayoutsResult, PanelId, PlannedApply, SaveLayoutResult, ScreenConfig, ScreenFingerprint,
    MAX_LAYOUT_ID_BYTES, MAX_LAYOUT_NAME_CHARS, MAX_LAYOUT_PANELS, MAX_MONITORS, MAX_MONITOR_DIM,
    MAX_MONITOR_SCALE_BPS, MIN_MONITOR_SCALE_BPS,
};
use fid_store::settings::{replay_outcome, ReplayOutcome};
use fid_store::{OpenMode, ProjectLocation};
use fid_types::{Digest, PrincipalKind};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Registry command name for saving a role layout (`W2`).
pub const SAVE_LAYOUT_ID: &str = "view.save_layout";
/// Registry command name for applying a saved or built-in role layout (`W2`).
pub const APPLY_LAYOUT_ID: &str = "view.apply_layout";
/// Registry command name for listing built-in and user role layouts (`R0`).
pub const LIST_LAYOUTS_ID: &str = "view.list_layouts";

/// Journal event type emitted by `view.save_layout@1`.
pub const EVENT_LAYOUT_SAVED: &str = "LayoutSaved";
/// Journal event type emitted by `view.apply_layout@1`.
pub const EVENT_LAYOUT_APPLIED: &str = "LayoutApplied";

/// Dedicated per-user settings journal stream name (`CORE.STO.SET`, `NODE.md:55`).
pub const USER_SETTINGS_JOURNAL_STREAM: &str = "settings";

const LIFECYCLE_SINCE: &str = "2026-12-08";
const DIGEST_PATTERN: &str = "^sha256:[0-9a-f]{64}$";

// ------------------------------------------------------------------ error mapping & policy guard

/// Enforces `REQ-VIZ.SHELL.DOCK.LAYOUT-006` / `AC-4`: ONLY `Human` and `Script` principals
/// (and never acting `on_behalf_of` an agent or non-user principal) may save or apply user layouts.
pub fn require_user_layout_principal(principal: &Principal) -> Result<(), BusError> {
    let is_user_kind = |kind: PrincipalKind| matches!(kind, PrincipalKind::Human | PrincipalKind::Script);
    if !is_user_kind(principal.kind()) {
        return Err(BusError::Policy(
            PolicyReason::AgentWriteForbidden,
            Detail::new(&format!(
                "policy: principal kind {} cannot save or apply user-scope layouts",
                principal.kind().as_str()
            )),
        ));
    }
    if let Some(obo) = principal.on_behalf_of() {
        if !is_user_kind(obo.kind) {
            return Err(BusError::Policy(
                PolicyReason::AgentWriteForbidden,
                Detail::new(&format!(
                    "policy: principal acting on behalf of {} cannot save or apply user-scope layouts",
                    obo.kind.as_str()
                )),
            ));
        }
    }
    Ok(())
}

/// Maps a [`LayoutError`] onto the frozen `fid-bus` error catalogue.
pub fn layout_error_to_bus(err: &LayoutError) -> BusError {
    match err {
        LayoutError::UnknownLayout(_) => {
            BusError::NotFound(NotFoundReason::UnknownEntity, Detail::new(&err.to_string()))
        }
        LayoutError::PolicyError(_) => {
            BusError::Policy(PolicyReason::AgentWriteForbidden, Detail::new(&err.to_string()))
        }
        LayoutError::InvalidName(_)
        | LayoutError::InvalidLayoutId(_)
        | LayoutError::ReservedBuiltInId(_)
        | LayoutError::InvalidLayout(_)
        | LayoutError::InvalidScreenConfig(_) => {
            BusError::Validation(ValidationReason::Schema, Detail::new(&err.to_string()))
        }
        LayoutError::Dock(_) | LayoutError::Serialization(_) => {
            BusError::Internal(InternalReason::HandlerFailed, Detail::new(&err.to_string()))
        }
    }
}

fn lock_poisoned() -> BusError {
    BusError::Internal(
        InternalReason::InvariantViolated,
        Detail::new("layout session state lock is poisoned; reopen user settings store"),
    )
}

// ------------------------------------------------------------------ canonical LayoutApplied event

/// Canonical event payload committed on `view.apply_layout@1` (`EVENT_LAYOUT_APPLIED`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutAppliedEvent {
    pub layout_id: LayoutId,
    pub screen: ScreenFingerprint,
    pub dock: DockState,
    pub digest: Digest,
    pub skipped: Vec<PanelId>,
    pub adapted: bool,
}

impl LayoutAppliedEvent {
    /// Builds a [`LayoutAppliedEvent`] from a validated [`PlannedApply`].
    pub fn from_planned(planned: &PlannedApply) -> Self {
        Self {
            layout_id: planned.layout_id.clone(),
            screen: planned.screen.clone(),
            dock: planned.resulting_dock.clone(),
            digest: planned.digest,
            skipped: planned.skipped.clone(),
            adapted: planned.adapted,
        }
    }

    /// Deterministic RFC 8785 [`CValue`] representation.
    pub fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert("adapted".to_string(), CValue::Bool(self.adapted));
        m.insert("digest".to_string(), CValue::Str(self.digest.as_str().to_string()));
        m.insert("dock".to_string(), self.dock.to_cvalue());
        m.insert("layout_id".to_string(), CValue::Str(self.layout_id.as_str().to_string()));
        m.insert("screen".to_string(), self.screen.to_cvalue());
        m.insert(
            "skipped".to_string(),
            CValue::Arr(self.skipped.iter().map(|p| CValue::Str(p.as_str().to_string())).collect()),
        );
        CValue::Obj(m)
    }

    /// Parses and validates a [`LayoutAppliedEvent`] from canonical [`CValue`], verifying that
    /// `dock.digest() == digest`.
    pub fn from_cvalue(v: &CValue) -> Result<Self, LayoutError> {
        let CValue::Obj(obj) = v else {
            return Err(LayoutError::InvalidLayout("LayoutApplied event body must be an object".into()));
        };
        let expected = ["adapted", "digest", "dock", "layout_id", "screen", "skipped"];
        if obj.len() != expected.len() || !expected.iter().all(|k| obj.contains_key(*k)) {
            return Err(LayoutError::InvalidLayout("LayoutApplied event keys do not match schema".into()));
        }
        let Some(CValue::Str(id_raw)) = obj.get("layout_id") else {
            return Err(LayoutError::InvalidLayout("LayoutApplied missing layout_id".into()));
        };
        let layout_id = LayoutId::parse(id_raw)?;
        let screen = ScreenFingerprint::from_cvalue(
            obj.get("screen").ok_or_else(|| LayoutError::InvalidLayout("LayoutApplied missing screen".into()))?,
        )?;
        let dock = DockState::from_cvalue(
            obj.get("dock").ok_or_else(|| LayoutError::InvalidLayout("LayoutApplied missing dock".into()))?,
        )?;
        let Some(CValue::Str(digest_raw)) = obj.get("digest") else {
            return Err(LayoutError::InvalidLayout("LayoutApplied missing digest".into()));
        };
        let digest = Digest::parse(digest_raw)
            .map_err(|e| LayoutError::InvalidLayout(format!("LayoutApplied invalid digest: {e}")))?;
        let computed = dock.digest()?;
        if digest != computed {
            return Err(LayoutError::InvalidLayout(format!(
                "LayoutApplied digest mismatch: claimed {}, computed {}",
                digest.as_str(),
                computed.as_str()
            )));
        }
        let Some(CValue::Bool(adapted)) = obj.get("adapted") else {
            return Err(LayoutError::InvalidLayout("LayoutApplied missing adapted flag".into()));
        };
        let Some(CValue::Arr(skipped_arr)) = obj.get("skipped") else {
            return Err(LayoutError::InvalidLayout("LayoutApplied missing skipped array".into()));
        };
        let mut skipped = Vec::with_capacity(skipped_arr.len());
        for item in skipped_arr {
            let CValue::Str(raw) = item else {
                return Err(LayoutError::InvalidLayout("LayoutApplied skipped item must be string".into()));
            };
            skipped.push(PanelId::parse(raw)?);
        }
        Ok(Self { layout_id, screen, dock, digest, skipped, adapted: *adapted })
    }
}

// ------------------------------------------------------------------ Send + Sync session state

/// Thread-safe, `Send + Sync` layout session state bridging UI-thread [`DockHost`] (`!Send` due to
/// `PanelDecl` render closures) and `fid-bus` [`Handler`]s / [`CommitHook`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutSessionState {
    pub catalog: LayoutCatalog,
    pub screen: ScreenConfig,
    pub dock: DockState,
    pub registered_panels: BTreeSet<PanelId>,
    pub viewport_panels: BTreeSet<PanelId>,
    pub shared_gpu_context_id: u64,
    pub active_layout: Option<LayoutId>,
}

impl LayoutSessionState {
    /// Initializes [`LayoutSessionState`] from a live [`DockHost`] and active [`ScreenConfig`].
    pub fn from_host(host: &DockHost, screen: ScreenConfig) -> Result<Self, LayoutError> {
        let catalog = LayoutCatalog::new_with_builtins()?;
        let dock = DockState::capture(host, &screen)?;
        let (registered_panels, viewport_panels) = extract_panel_sets(host);
        Ok(Self {
            catalog,
            screen,
            dock,
            registered_panels,
            viewport_panels,
            shared_gpu_context_id: host.shared_gpu_context_id(),
            active_layout: None,
        })
    }

    /// Captures live UI-thread rearrangements and panel registrations from `host` into this session
    /// state before invoking `view.save_layout@1`.
    pub fn sync_from_host(&mut self, host: &DockHost) -> Result<(), LayoutError> {
        let (registered, viewports) = extract_panel_sets(host);
        self.dock = DockState::capture(host, &self.screen)?;
        self.registered_panels = registered;
        self.viewport_panels = viewports;
        self.shared_gpu_context_id = host.shared_gpu_context_id();
        Ok(())
    }

    /// Applies the committed [`Self::dock`] state onto a live UI-thread [`DockHost`] (restoring
    /// primary tree, floating windows, exact focus, and primary window geometry).
    pub fn sync_to_host(&self, host: &mut DockHost) -> Result<Vec<PanelId>, LayoutError> {
        let floating: Vec<fid_shell::FloatingWindow> =
            self.dock.floating.iter().map(|w| w.to_floating(host.shared_gpu_context_id())).collect();
        let skipped =
            host.apply_dock_snapshot_with_focus(self.dock.primary.clone(), floating, self.dock.focused.as_ref())?;
        host.set_primary_window_geometry(self.dock.primary_window.monitor_index, self.dock.primary_window.rect)?;
        Ok(skipped)
    }

    /// Switches the observed display configuration (e.g. moving from dual monitors to a `1366x768`
    /// laptop screen before applying a layout).
    pub fn set_screen(&mut self, screen: ScreenConfig) {
        self.screen = screen;
    }
}

fn extract_panel_sets(host: &DockHost) -> (BTreeSet<PanelId>, BTreeSet<PanelId>) {
    let mut registered = BTreeSet::new();
    let mut viewports = BTreeSet::new();
    for meta in host.panel_metas() {
        if meta.is_viewport {
            viewports.insert(meta.id.clone());
        }
        registered.insert(meta.id);
    }
    (registered, viewports)
}

// ------------------------------------------------------------------ fid-bus Handlers (Stage 6: ZERO mutation!)

fn parse_save_params(params: &CValue) -> Result<(LayoutName, Option<LayoutId>), BusError> {
    let CValue::Obj(map) = params else {
        return Err(BusError::Validation(ValidationReason::Schema, Detail::new("params must be an object")));
    };
    for key in map.keys() {
        if key != "name" && key != "layout_id" {
            return Err(BusError::Validation(
                ValidationReason::Schema,
                Detail::new(&format!("unexpected parameter {key:?}")),
            ));
        }
    }
    let Some(CValue::Str(name_raw)) = map.get("name") else {
        return Err(BusError::Validation(ValidationReason::Schema, Detail::new("InvalidName: missing string `name`")));
    };
    let name = LayoutName::parse(name_raw).map_err(|e| layout_error_to_bus(&e))?;
    let layout_id = match map.get("layout_id") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(id_raw)) => Some(LayoutId::parse(id_raw).map_err(|e| layout_error_to_bus(&e))?),
        Some(_) => {
            return Err(BusError::Validation(
                ValidationReason::Schema,
                Detail::new("InvalidLayoutId: `layout_id` must be a string"),
            ));
        }
    };
    Ok((name, layout_id))
}

fn parse_apply_params(params: &CValue) -> Result<LayoutId, BusError> {
    let CValue::Obj(map) = params else {
        return Err(BusError::Validation(ValidationReason::Schema, Detail::new("params must be an object")));
    };
    if map.len() != 1 || !map.contains_key("layout_id") {
        return Err(BusError::Validation(
            ValidationReason::Schema,
            Detail::new("view.apply_layout@1 expects exact parameter `layout_id`"),
        ));
    }
    let Some(CValue::Str(id_raw)) = map.get("layout_id") else {
        return Err(BusError::Validation(
            ValidationReason::Schema,
            Detail::new("InvalidLayoutId: `layout_id` must be a string"),
        ));
    };
    LayoutId::parse(id_raw).map_err(|e| layout_error_to_bus(&e))
}

/// Bus [`Handler`] for `view.save_layout@1` (`W2`): enforces user-principal policy, plans
/// atomically with zero mutation during Stage 6 (safe for `dry_run: true`), and emits
/// `LayoutSaved` for Stage-8 persistence in the per-user settings journal.
pub struct SaveLayoutHandler {
    state: Arc<Mutex<LayoutSessionState>>,
}

impl SaveLayoutHandler {
    /// Creates a [`SaveLayoutHandler`] reading from `state`.
    pub fn new(state: Arc<Mutex<LayoutSessionState>>) -> Self {
        Self { state }
    }

    fn plan(&self, params: &ValidParams, ctx: &HandlerCtx) -> Result<(Vec<Event>, CValue), HandlerError> {
        require_user_layout_principal(ctx.principal()).map_err(HandlerError::from)?;
        let (name, explicit_id) = parse_save_params(params.value()).map_err(HandlerError::from)?;
        let guard = self.state.lock().map_err(|_| HandlerError::from(lock_poisoned()))?;
        let planned = guard
            .catalog
            .plan_save_from_dock(&guard.dock, &guard.screen, &name, explicit_id.as_ref())
            .map_err(|e| HandlerError::from(layout_error_to_bus(&e)))?;
        let ev_type = EventType::new(EVENT_LAYOUT_SAVED).map_err(HandlerError::from)?;
        let event = Event::new(ev_type, planned.record.to_cvalue());
        let result = SaveLayoutResult { layout_id: planned.record.id, digest: planned.digest }.to_cvalue();
        Ok((vec![event], result))
    }
}

impl Handler for SaveLayoutHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let (events, _) = self.plan(params, ctx)?;
        Ok(events)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let (events, result) = self.plan(params, ctx)?;
        Ok((events, Some(result)))
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        _caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.plan(params, ctx)?;
        Ok(HandlerOutcome::with_result(events, Some(result)))
    }
}

/// Bus [`Handler`] for `view.apply_layout@1` (`W2`): enforces user-principal policy, adapts and
/// previews against registered panels with zero mutation during Stage 6 (safe for `dry_run: true`),
/// and emits `LayoutApplied` for Stage-8 persistence in the per-user settings journal.
pub struct ApplyLayoutHandler {
    state: Arc<Mutex<LayoutSessionState>>,
}

impl ApplyLayoutHandler {
    /// Creates an [`ApplyLayoutHandler`] reading from `state`.
    pub fn new(state: Arc<Mutex<LayoutSessionState>>) -> Self {
        Self { state }
    }

    fn plan(&self, params: &ValidParams, ctx: &HandlerCtx) -> Result<(Vec<Event>, CValue), HandlerError> {
        require_user_layout_principal(ctx.principal()).map_err(HandlerError::from)?;
        let layout_id = parse_apply_params(params.value()).map_err(HandlerError::from)?;
        let guard = self.state.lock().map_err(|_| HandlerError::from(lock_poisoned()))?;
        let planned = guard
            .catalog
            .plan_apply_for_panels(
                &guard.registered_panels,
                &guard.viewport_panels,
                guard.shared_gpu_context_id,
                &guard.screen,
                &layout_id,
            )
            .map_err(|e| HandlerError::from(layout_error_to_bus(&e)))?;
        let ev_type = EventType::new(EVENT_LAYOUT_APPLIED).map_err(HandlerError::from)?;
        let event = Event::new(ev_type, LayoutAppliedEvent::from_planned(&planned).to_cvalue());
        let result = ApplyLayoutResult { digest: planned.digest, skipped: planned.skipped, adapted: planned.adapted }
            .to_cvalue();
        Ok((vec![event], result))
    }
}

impl Handler for ApplyLayoutHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let (events, _) = self.plan(params, ctx)?;
        Ok(events)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let (events, result) = self.plan(params, ctx)?;
        Ok((events, Some(result)))
    }

    fn run_extended(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        _caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.plan(params, ctx)?;
        Ok(HandlerOutcome::with_result(events, Some(result)))
    }
}

/// Bus [`Handler`] for `view.list_layouts@1` (`R0`): returns built-in and user layouts sorted
/// ascending by ID for any authenticated principal, mutating nothing and journaling nothing.
pub struct ListLayoutsHandler {
    state: Arc<Mutex<LayoutSessionState>>,
}

impl ListLayoutsHandler {
    /// Creates a [`ListLayoutsHandler`] reading from `state`.
    pub fn new(state: Arc<Mutex<LayoutSessionState>>) -> Self {
        Self { state }
    }

    fn list(&self, params: &ValidParams) -> Result<CValue, HandlerError> {
        let CValue::Obj(map) = params.value() else {
            return Err(HandlerError::from(BusError::Validation(
                ValidationReason::Schema,
                Detail::new("view.list_layouts@1 params must be an object"),
            )));
        };
        if !map.is_empty() {
            return Err(HandlerError::from(BusError::Validation(
                ValidationReason::Schema,
                Detail::new("view.list_layouts@1 accepts no parameters"),
            )));
        }
        let guard = self.state.lock().map_err(|_| HandlerError::from(lock_poisoned()))?;
        let layouts = guard.catalog.list_summaries().map_err(|e| HandlerError::from(layout_error_to_bus(&e)))?;
        Ok(ListLayoutsResult { layouts }.to_cvalue())
    }
}

impl Handler for ListLayoutsHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let _ = self.list(params)?;
        Ok(Vec::new())
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        _ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let result = self.list(params)?;
        Ok((Vec::new(), Some(result)))
    }
}

/// Registers `view.save_layout@1`, `view.apply_layout@1`, and `view.list_layouts@1` handlers in
/// `handlers`, backed by `state`.
pub fn register_layout_handlers(
    handlers: &mut HandlerSet,
    state: Arc<Mutex<LayoutSessionState>>,
) -> Result<(), BusError> {
    let defs = layout_command_defs()
        .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string())))?;
    for def in defs {
        match def.id.as_str() {
            SAVE_LAYOUT_ID => handlers.register(def, Box::new(SaveLayoutHandler::new(Arc::clone(&state))))?,
            APPLY_LAYOUT_ID => handlers.register(def, Box::new(ApplyLayoutHandler::new(Arc::clone(&state))))?,
            LIST_LAYOUTS_ID => handlers.register(def, Box::new(ListLayoutsHandler::new(Arc::clone(&state))))?,
            other => {
                return Err(BusError::Internal(
                    InternalReason::InvariantViolated,
                    Detail::new(&format!("unexpected layout command def {other}")),
                ));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ Stage-8 atomic LayoutCommitHook

/// Two-phase [`CommitHook`] maintaining [`LayoutSessionState`] atomically with the per-user
/// settings journal (`REQ-CORE.RPL.RECON.FOLD-008 (d)`): validates in `precommit`, installs only
/// after `Journal::append` succeeds, and supports [`Bus::rebuild_hooks`] on cold restart.
pub struct LayoutCommitHook {
    state: Arc<Mutex<LayoutSessionState>>,
}

impl LayoutCommitHook {
    /// Creates a [`LayoutCommitHook`] governing `state`.
    pub fn new(state: Arc<Mutex<LayoutSessionState>>) -> Self {
        Self { state }
    }
}

struct StagedLayoutFold<'a> {
    target: &'a Arc<Mutex<LayoutSessionState>>,
    catalog: LayoutCatalog,
    dock: DockState,
    active_layout: Option<LayoutId>,
}

impl CommitHook for LayoutCommitHook {
    fn name(&self) -> &str {
        "viz.shell.dock.layout"
    }

    fn watch(&self) -> Watch {
        let mut set = BTreeSet::new();
        set.insert(EVENT_LAYOUT_SAVED.to_string());
        set.insert(EVENT_LAYOUT_APPLIED.to_string());
        Watch::Effects(set)
    }

    fn stage(&self) -> Result<Box<dyn StagedFold + '_>, BusError> {
        let guard = self.state.lock().map_err(|_| lock_poisoned())?;
        Ok(Box::new(StagedLayoutFold {
            target: &self.state,
            catalog: guard.catalog.clone(),
            dock: guard.dock.clone(),
            active_layout: guard.active_layout.clone(),
        }))
    }
}

impl StagedFold for StagedLayoutFold<'_> {
    fn precommit(&mut self, record: &CommitRecord<'_>, events: &[Event]) -> Result<(), BusError> {
        if let Some(j) = record.journal() {
            if !matches!(j.kind, PrincipalKind::Human | PrincipalKind::Script) {
                return Err(BusError::Policy(
                    PolicyReason::AgentWriteForbidden,
                    Detail::new(&format!("policy: principal kind {} forbidden in layout commit hook", j.kind.as_str())),
                ));
            }
        }
        for event in events {
            match event.type_id().as_str() {
                EVENT_LAYOUT_SAVED => {
                    let rec = LayoutRecord::from_cvalue(event.body()).map_err(|e| layout_error_to_bus(&e))?;
                    if rec.origin != LayoutOrigin::User {
                        return Err(BusError::Validation(
                            ValidationReason::Schema,
                            Detail::new("LayoutSaved event must have origin \"user\""),
                        ));
                    }
                    self.catalog.install_user_layout(rec).map_err(|e| layout_error_to_bus(&e))?;
                }
                EVENT_LAYOUT_APPLIED => {
                    let ev = LayoutAppliedEvent::from_cvalue(event.body()).map_err(|e| layout_error_to_bus(&e))?;
                    if self.catalog.get(&ev.layout_id).is_none() {
                        return Err(BusError::NotFound(
                            NotFoundReason::UnknownEntity,
                            Detail::new(&format!("UnknownLayout: {}", ev.layout_id)),
                        ));
                    }
                    self.dock = ev.dock;
                    self.active_layout = Some(ev.layout_id);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn install(self: Box<Self>) -> Result<(), BusError> {
        let mut guard = self.target.lock().map_err(|_| lock_poisoned())?;
        guard.catalog = self.catalog;
        guard.dock = self.dock;
        guard.active_layout = self.active_layout;
        Ok(())
    }
}

// ------------------------------------------------------------------ UserSettingsLayoutBus (stream = "settings")

struct SettingsBusStateView {
    head: CanonDigest,
}

impl StateView for SettingsBusStateView {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> CanonDigest {
        self.head
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

struct SettingsBusCallParts {
    journal: Arc<Journal>,
    router: Arc<SessionRouter>,
}

impl CallParts for SettingsBusCallParts {
    fn inputs(&self, channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        if channel.kind() == ChannelKind::Mcp {
            self.router.set_agent_client(channel.session(), "mcp-agent")?;
        }
        let head = self.journal.tail().ok().flatten().map_or(GENESIS_PREV, |t| t.hash);
        Ok((Box::new(SettingsBusStateView { head }), Box::new(NoRoots)))
    }
}

struct SettingsBusEnv {
    mono: AtomicU64,
    fixed_utc: Option<String>,
}

impl BusEnv for SettingsBusEnv {
    fn now(&self) -> EntryTime {
        let mono_ns = self.mono.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        let utc = match &self.fixed_utc {
            Some(fixed) => fixed.clone(),
            None => format_utc_from_unix(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO)),
        };
        EntryTime { utc, mono_ns, sync: "synced".to_string() }
    }

    fn seed(&self) -> u64 {
        0
    }

    fn request_id(&self) -> Result<RequestId, BusError> {
        let seq = self.mono.fetch_add(1, Ordering::SeqCst).saturating_add(1);
        let raw = format!("01936f00-0000-7000-8000-{:012x}", seq & 0xffff_ffff_ffff);
        RequestId::parse(&raw)
    }
}

fn format_utc_from_unix(since_epoch: Duration) -> String {
    let total_secs = since_epoch.as_secs();
    let days = (total_secs / 86_400) as i64;
    let rem = total_secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    // Howard Hinnant civil-from-days algorithm (UTC, Gregorian).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

struct SystemSettingsClock;

impl JournalClock for SystemSettingsClock {
    fn now(&self) -> Duration {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO)
    }
}

struct FixedSettingsClock(i64);

impl JournalClock for FixedSettingsClock {
    fn now(&self) -> Duration {
        Duration::from_secs(u64::try_from(self.0).unwrap_or(0))
    }
}

/// Dedicated per-user settings journal bus for `VIZ.SHELL.DOCK.LAYOUT` (`NODE.md:55`, `AC-1`..`AC-6`).
///
/// Opens a real hash-chained `fid-journal::Journal` with `stream = "settings"` inside the
/// per-user configuration directory — completely isolated from any project's `.fid` `"record"`
/// stream — attaches [`LayoutCommitHook`], and runs [`Bus::rebuild_hooks`] on open so cold restarts
/// restore saved user layouts and active dock state atomically.
pub struct UserSettingsLayoutBus {
    local_bus: Arc<LocalBus>,
    journal: Arc<Journal>,
    state: Arc<Mutex<LayoutSessionState>>,
    manifest_in_force: Arc<ManifestInForce>,
    rebuilt_entries: u64,
}

impl UserSettingsLayoutBus {
    /// Opens or creates a per-user settings journal store under `settings_store_dir` (and its
    /// companion Activity Log under `activity_log_dir`), wires all 3 layout commands and
    /// [`LayoutCommitHook`], and rebuilds state from any previously committed entries.
    pub fn open_or_create(
        settings_store_dir: &Path,
        activity_log_dir: &Path,
        state: Arc<Mutex<LayoutSessionState>>,
        kernel_manifest_digest: Digest,
    ) -> Result<Self, BusError> {
        Self::open_or_create_inner(
            settings_store_dir,
            activity_log_dir,
            state,
            kernel_manifest_digest,
            Arc::new(SystemSettingsClock),
            None,
        )
    }

    /// Deterministic-clock counterpart of [`Self::open_or_create`] for reproducible replay tests.
    pub fn open_or_create_deterministic(
        settings_store_dir: &Path,
        activity_log_dir: &Path,
        state: Arc<Mutex<LayoutSessionState>>,
        kernel_manifest_digest: Digest,
        fixed_utc: &str,
        fixed_unix_secs: i64,
    ) -> Result<Self, BusError> {
        Self::open_or_create_inner(
            settings_store_dir,
            activity_log_dir,
            state,
            kernel_manifest_digest,
            Arc::new(FixedSettingsClock(fixed_unix_secs)),
            Some(fixed_utc.to_string()),
        )
    }

    fn open_or_create_inner(
        settings_store_dir: &Path,
        activity_log_dir: &Path,
        state: Arc<Mutex<LayoutSessionState>>,
        kernel_manifest_digest: Digest,
        clock: Arc<dyn JournalClock>,
        fixed_utc: Option<String>,
    ) -> Result<Self, BusError> {
        let (loc, lock) = if settings_store_dir.join("format").exists() {
            let (loc, opt_lock) = ProjectLocation::open(settings_store_dir, OpenMode::Write)
                .map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))?;
            let lock = opt_lock.ok_or_else(|| {
                BusError::Internal(InternalReason::Storage, Detail::new("expected write lock on settings store"))
            })?;
            (loc, lock)
        } else {
            ProjectLocation::create(settings_store_dir)
                .map_err(|e| BusError::Internal(InternalReason::Storage, Detail::new(&e.to_string())))?
        };

        let journal = Arc::new(
            Journal::open_with_clock(loc, lock, USER_SETTINGS_JOURNAL_STREAM, clock)
                .map_err(|e| BusError::Internal(InternalReason::JournalUnavailable, Detail::new(&e.to_string())))?,
        );

        let defs = layout_command_defs()
            .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string())))?;
        let decls: Vec<CommandDecl> = defs.iter().map(|d| CommandDecl(d.to_value())).collect();
        let catalogue = Catalogue::geo_frame()
            .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string())))?;
        let manifest_in_force = Arc::new(
            ManifestInForce::new(&decls, catalogue.clone())
                .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string())))?,
        );
        let manifest_canon = CanonDigest(manifest_in_force.digest().to_bytes());
        let table = CommandTable::build(manifest_canon, defs, catalogue, &ContextTypes::new())
            .map_err(|e| BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string())))?;
        if !table.compile_errors().is_empty() {
            return Err(BusError::Internal(
                InternalReason::InvariantViolated,
                Detail::new(&format!("layout command table compile errors: {:?}", table.compile_errors())),
            ));
        }

        let mut handlers = HandlerSet::new();
        register_layout_handlers(&mut handlers, Arc::clone(&state))?;

        let manifests = Manifests { kernel: CanonDigest(kernel_manifest_digest.to_bytes()), registry: manifest_canon };
        let router = Arc::new(SessionRouter::new(
            BranchName::parse("main")
                .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))?,
        ));
        let activity =
            Arc::new(ActivityLog::new(activity_log_dir.to_path_buf(), ActivityLogConfig::default(), manifests));
        let mut bus = Bus::new(BusParts {
            table: Arc::new(table),
            handlers,
            router: router.clone(),
            journal: journal.clone(),
            streams: Streams::new(activity),
            env: Arc::new(SettingsBusEnv { mono: AtomicU64::new(0), fixed_utc }),
            stream: USER_SETTINGS_JOURNAL_STREAM.to_string(),
            manifests,
        });
        bus.register_hook(Arc::new(LayoutCommitHook::new(Arc::clone(&state))));
        let rebuilt_entries = bus.rebuild_hooks()?;

        let local_bus = Arc::new(LocalBus::new(
            bus,
            Arc::new(SettingsBusCallParts { journal: Arc::clone(&journal), router }),
            None,
        ));
        Ok(Self { local_bus, journal, state, manifest_in_force, rebuilt_entries })
    }

    /// Underlying [`LocalBus`] to attach `SessionHost::open(PortKind::Cli | PortKind::Mcp, ...)`.
    pub fn local_bus(&self) -> Arc<LocalBus> {
        Arc::clone(&self.local_bus)
    }

    /// Dedicated per-user settings [`Journal`] (`stream = "settings"`).
    pub fn journal(&self) -> &Arc<Journal> {
        &self.journal
    }

    /// Shared [`LayoutSessionState`] updated atomically by [`LayoutCommitHook`].
    pub fn state(&self) -> &Arc<Mutex<LayoutSessionState>> {
        &self.state
    }

    /// Verified [`ManifestInForce`] covering the 3 layout commands (attachable to `ShellBus`).
    pub fn manifest_in_force(&self) -> &Arc<ManifestInForce> {
        &self.manifest_in_force
    }

    /// Number of verified entries folded during cold-start [`Bus::rebuild_hooks`].
    pub const fn rebuilt_entries(&self) -> u64 {
        self.rebuilt_entries
    }
}

// ------------------------------------------------------------------ Deterministic Replay (AC-6)

/// Report returned by [`replay_layout_journal`] (`AC-6`, `D1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutReplayReport {
    pub outcome: ReplayOutcome,
    pub entries_replayed: u64,
    pub recorded_entry_digests: Vec<Digest>,
    pub replayed_entry_digests: Vec<Digest>,
    pub final_dock: DockState,
    pub final_catalog: LayoutCatalog,
    pub active_layout: Option<LayoutId>,
    pub divergence_detail: Option<String>,
}

/// Replays every verified entry of the per-user settings `journal` against a fresh
/// [`LayoutCatalog`], `registered_panels`/`viewport_panels`, `initial_dock`, and `replay_screen`
/// (`AC-6`, `REQ-VIZ.SHELL.DOCK.LAYOUT-001`, `REQ-002`).
///
/// Re-executes every `view.save_layout@1` and `view.apply_layout@1` genuinely under
/// `replay_screen` (never copying recorded screen fingerprints or adapted docks) and compares
/// canonical event bytes via [`fid_store::settings::replay_outcome`]. Returns
/// [`ReplayOutcome::Identical`] when replayed on the same fake monitor configuration, and
/// [`ReplayOutcome::Divergent`] when the monitor configuration differs.
pub fn replay_layout_journal(
    journal: &Journal,
    registered_panels: &BTreeSet<PanelId>,
    viewport_panels: &BTreeSet<PanelId>,
    shared_gpu_context_id: u64,
    initial_dock: &DockState,
    replay_screen: &ScreenConfig,
) -> Result<LayoutReplayReport, BusError> {
    let mut catalog = LayoutCatalog::new_with_builtins().map_err(|e| layout_error_to_bus(&e))?;
    let mut current_dock = initial_dock.clone();
    let mut active_layout: Option<LayoutId> = None;

    let mut recorded_bytes: Vec<Vec<u8>> = Vec::new();
    let mut replayed_bytes: Vec<Vec<u8>> = Vec::new();
    let mut recorded_entry_digests: Vec<Digest> = Vec::new();
    let mut replayed_entry_digests: Vec<Digest> = Vec::new();
    let mut entries_replayed: u64 = 0;
    let mut divergence_detail: Option<String> = None;

    let visit_res = journal
        .for_each_verified_entry(|entry| -> Result<(), BusError> {
            let HeaderBody::Command(cmd) = &entry.header().body else {
                return Ok(());
            };
            let Some(args) = entry.payload().values.get(&Field::Args) else {
                return Err(BusError::Internal(
                    InternalReason::InvariantViolated,
                    Detail::new(&format!("verified entry {} lacks args", entry.header().seq)),
                ));
            };
            let Some(CValue::Arr(raw_events)) = entry.payload().values.get(&Field::Events) else {
                return Err(BusError::Internal(
                    InternalReason::InvariantViolated,
                    Detail::new(&format!("verified entry {} lacks events", entry.header().seq)),
                ));
            };
            let events: Vec<Event> = raw_events
                .iter()
                .map(|v| {
                    Event::from_value(v.clone()).map_err(|e| {
                        BusError::Internal(
                            InternalReason::InvariantViolated,
                            Detail::new(&format!("verified entry {} malformed event: {e}", entry.header().seq)),
                        )
                    })
                })
                .collect::<Result<_, _>>()?;

            match (cmd.id.as_str(), cmd.major) {
                (SAVE_LAYOUT_ID, 1) => {
                    let Some(ev) = events.iter().find(|e| e.type_id().as_str() == EVENT_LAYOUT_SAVED) else {
                        return Err(BusError::Internal(
                            InternalReason::InvariantViolated,
                            Detail::new("view.save_layout@1 entry missing LayoutSaved event"),
                        ));
                    };
                    let recorded_rec = LayoutRecord::from_cvalue(ev.body()).map_err(|e| layout_error_to_bus(&e))?;
                    let rec_b = to_canonical_bytes(ev.body()).map_err(|e| {
                        BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
                    })?;

                    let (name, explicit_id) = parse_save_params(args)?;
                    let planned = catalog
                        .plan_save_from_dock(&recorded_rec.dock, replay_screen, &name, explicit_id.as_ref())
                        .map_err(|e| layout_error_to_bus(&e))?;
                    let rep_b = to_canonical_bytes(&planned.record.to_cvalue()).map_err(|e| {
                        BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
                    })?;
                    if rec_b != rep_b && divergence_detail.is_none() {
                        divergence_detail = Some(format!(
                            "entry {} ({SAVE_LAYOUT_ID}@1) diverged under replay screen configuration",
                            entry.header().seq
                        ));
                    }
                    catalog.install_user_layout(planned.record).map_err(|e| layout_error_to_bus(&e))?;

                    recorded_entry_digests.push(Digest::from_bytes(digest_bytes(&rec_b).0));
                    replayed_entry_digests.push(Digest::from_bytes(digest_bytes(&rep_b).0));
                    recorded_bytes.push(rec_b);
                    replayed_bytes.push(rep_b);
                    entries_replayed = entries_replayed.saturating_add(1);
                }
                (APPLY_LAYOUT_ID, 1) => {
                    let Some(ev) = events.iter().find(|e| e.type_id().as_str() == EVENT_LAYOUT_APPLIED) else {
                        return Err(BusError::Internal(
                            InternalReason::InvariantViolated,
                            Detail::new("view.apply_layout@1 entry missing LayoutApplied event"),
                        ));
                    };
                    let _recorded_ev =
                        LayoutAppliedEvent::from_cvalue(ev.body()).map_err(|e| layout_error_to_bus(&e))?;
                    let rec_b = to_canonical_bytes(ev.body()).map_err(|e| {
                        BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
                    })?;

                    let layout_id = parse_apply_params(args)?;
                    let planned = catalog
                        .plan_apply_for_panels(
                            registered_panels,
                            viewport_panels,
                            shared_gpu_context_id,
                            replay_screen,
                            &layout_id,
                        )
                        .map_err(|e| layout_error_to_bus(&e))?;
                    let replayed_ev = LayoutAppliedEvent::from_planned(&planned);
                    let rep_b = to_canonical_bytes(&replayed_ev.to_cvalue()).map_err(|e| {
                        BusError::Internal(InternalReason::HandlerFailed, Detail::new(&e.to_string()))
                    })?;
                    if rec_b != rep_b && divergence_detail.is_none() {
                        divergence_detail = Some(format!(
                            "entry {} ({APPLY_LAYOUT_ID}@1, layout={layout_id}) diverged under replay screen configuration",
                            entry.header().seq
                        ));
                    }
                    current_dock = planned.resulting_dock;
                    active_layout = Some(planned.layout_id);

                    recorded_entry_digests.push(Digest::from_bytes(digest_bytes(&rec_b).0));
                    replayed_entry_digests.push(Digest::from_bytes(digest_bytes(&rep_b).0));
                    recorded_bytes.push(rec_b);
                    replayed_bytes.push(rep_b);
                    entries_replayed = entries_replayed.saturating_add(1);
                }
                (other_id, other_major) => {
                    return Err(BusError::Internal(
                        InternalReason::InvariantViolated,
                        Detail::new(&format!(
                            "unexpected command {other_id}@{other_major} in layout settings journal replay"
                        )),
                    ));
                }
            }
            Ok(())
        })
        .map_err(|e| BusError::Internal(InternalReason::JournalUnavailable, Detail::new(&e.to_string())))?;
    visit_res?;

    let outcome = replay_outcome(&recorded_bytes, &replayed_bytes);
    Ok(LayoutReplayReport {
        outcome,
        entries_replayed,
        recorded_entry_digests,
        replayed_entry_digests,
        final_dock: current_dock,
        final_catalog: catalog,
        active_layout,
        divergence_detail,
    })
}

// ------------------------------------------------------------------ Registry CommandDefs

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn strs(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn obj(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn window_rect_schema(description: &str) -> CValue {
    obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["height", "width", "x", "y"])),
        (
            "properties",
            obj(vec![
                ("x", obj(vec![("type", text("integer"))])),
                ("y", obj(vec![("type", text("integer"))])),
                (
                    "width",
                    obj(vec![
                        ("type", text("integer")),
                        ("minimum", CValue::Num(1.0)),
                        ("maximum", CValue::Num(f64::from(MAX_MONITOR_DIM))),
                    ]),
                ),
                (
                    "height",
                    obj(vec![
                        ("type", text("integer")),
                        ("minimum", CValue::Num(1.0)),
                        ("maximum", CValue::Num(f64::from(MAX_MONITOR_DIM))),
                    ]),
                ),
            ]),
        ),
        ("description", text(description)),
    ])
}

fn screen_fingerprint_schema() -> CValue {
    let monitor_schema = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["index", "rect", "scale_bps", "work_area"])),
        (
            "properties",
            obj(vec![
                ("index", obj(vec![("type", text("integer")), ("minimum", CValue::Num(0.0))])),
                ("rect", window_rect_schema("Full logical monitor bounds.")),
                ("work_area", window_rect_schema("Visible usable monitor work area excluding OS bars.")),
                (
                    "scale_bps",
                    obj(vec![
                        ("type", text("integer")),
                        ("minimum", CValue::Num(f64::from(MIN_MONITOR_SCALE_BPS))),
                        ("maximum", CValue::Num(f64::from(MAX_MONITOR_SCALE_BPS))),
                    ]),
                ),
            ]),
        ),
    ]);

    obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["digest", "monitor_count", "monitors"])),
        (
            "properties",
            obj(vec![
                ("digest", obj(vec![("type", text("string")), ("pattern", text(DIGEST_PATTERN))])),
                (
                    "monitor_count",
                    obj(vec![
                        ("type", text("integer")),
                        ("minimum", CValue::Num(1.0)),
                        ("maximum", CValue::Num(MAX_MONITORS as f64)),
                    ]),
                ),
                (
                    "monitors",
                    obj(vec![
                        ("type", text("array")),
                        ("minItems", CValue::Num(1.0)),
                        ("maxItems", CValue::Num(MAX_MONITORS as f64)),
                        ("items", monitor_schema),
                    ]),
                ),
            ]),
        ),
        ("description", text("Deterministic screen configuration fingerprint (monitor count, logical bounds, scale).")),
    ])
}

fn layout_id_schema(description: &str) -> CValue {
    obj(vec![
        ("type", text("string")),
        ("minLength", CValue::Num(1.0)),
        ("maxLength", CValue::Num(MAX_LAYOUT_ID_BYTES as f64)),
        ("pattern", text(LayoutId::PATTERN)),
        ("description", text(description)),
    ])
}

fn panel_id_schema() -> CValue {
    obj(vec![
        ("type", text("string")),
        ("minLength", CValue::Num(3.0)),
        ("maxLength", CValue::Num(PanelId::MAX_BYTES as f64)),
        ("pattern", text(PanelId::PATTERN)),
    ])
}

/// Command declarations for `VIZ.SHELL.DOCK.LAYOUT` sorted ascending by ID:
/// `view.apply_layout@1` (`W2`), `view.list_layouts@1` (`R0`), and `view.save_layout@1` (`W2`).
pub fn layout_command_defs() -> Result<Vec<CommandDef>, DefError> {
    let save_params = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["name"])),
        (
            "properties",
            obj(vec![
                (
                    "name",
                    obj(vec![
                        ("type", text("string")),
                        ("minLength", CValue::Num(1.0)),
                        ("maxLength", CValue::Num(MAX_LAYOUT_NAME_CHARS as f64)),
                        ("x-untrusted", CValue::Bool(true)),
                        ("description", text("Untrusted user-supplied display name for the saved role layout.")),
                    ]),
                ),
                (
                    "layout_id",
                    layout_id_schema(
                        "Optional user layout identifier; derived deterministically from `name` when omitted.",
                    ),
                ),
            ]),
        ),
    ]);
    let save_result = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["digest", "layout_id"])),
        (
            "properties",
            obj(vec![
                ("layout_id", layout_id_schema("Saved layout identifier.")),
                ("digest", obj(vec![("type", text("string")), ("pattern", text(DIGEST_PATTERN))])),
            ]),
        ),
    ]);

    let apply_params = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["layout_id"])),
        (
            "properties",
            obj(vec![("layout_id", layout_id_schema("Identifier of the built-in or saved user layout to apply."))]),
        ),
    ]);
    let apply_result = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["adapted", "digest", "skipped"])),
        (
            "properties",
            obj(vec![
                ("digest", obj(vec![("type", text("string")), ("pattern", text(DIGEST_PATTERN))])),
                (
                    "skipped",
                    obj(vec![
                        ("type", text("array")),
                        ("maxItems", CValue::Num(MAX_LAYOUT_PANELS as f64)),
                        ("uniqueItems", CValue::Bool(true)),
                        ("items", panel_id_schema()),
                        ("description", text("Sorted panel IDs absent from the running app that were skipped.")),
                    ]),
                ),
                ("adapted", obj(vec![("type", text("boolean"))])),
            ]),
        ),
    ]);

    let list_params = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("properties", obj(Vec::new())),
    ]);
    let summary_schema = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["digest", "fingerprint", "id", "name", "origin", "panels"])),
        (
            "properties",
            obj(vec![
                ("id", layout_id_schema("Stable layout identifier.")),
                (
                    "name",
                    obj(vec![
                        ("type", text("string")),
                        ("minLength", CValue::Num(1.0)),
                        ("maxLength", CValue::Num(MAX_LAYOUT_NAME_CHARS as f64)),
                        ("x-untrusted", CValue::Bool(true)),
                        ("description", text("Untrusted display name for the role layout.")),
                    ]),
                ),
                ("origin", obj(vec![("type", text("string")), ("enum", strs(&["built_in", "user"]))])),
                ("fingerprint", screen_fingerprint_schema()),
                (
                    "panels",
                    obj(vec![
                        ("type", text("array")),
                        ("minItems", CValue::Num(1.0)),
                        ("maxItems", CValue::Num(MAX_LAYOUT_PANELS as f64)),
                        ("uniqueItems", CValue::Bool(true)),
                        ("items", panel_id_schema()),
                    ]),
                ),
                ("digest", obj(vec![("type", text("string")), ("pattern", text(DIGEST_PATTERN))])),
            ]),
        ),
    ]);
    let list_result = obj(vec![
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", strs(&["layouts"])),
        ("properties", obj(vec![("layouts", obj(vec![("type", text("array")), ("items", summary_schema)]))])),
    ]);

    let apply_def = CommandDef::from_value(obj(vec![
        ("id", text(APPLY_LAYOUT_ID)),
        ("major", CValue::Num(1.0)),
        ("title", text("Apply layout")),
        (
            "description",
            text(
                "Applies a built-in or user-saved role layout to the shell dock, reproducing saved bytes on the \
                 same screen configuration or adapting and clamping windows onto available work areas.",
            ),
        ),
        ("params_schema", apply_params),
        ("result_schema", apply_result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D1")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[EVENT_LAYOUT_APPLIED])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp", "gui"])),
        ("lifecycle", obj(vec![("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?;

    let list_def = CommandDef::from_value(obj(vec![
        ("id", text(LIST_LAYOUTS_ID)),
        ("major", CValue::Num(1.0)),
        ("title", text("List layouts")),
        (
            "description",
            text("Lists built-in and saved user role layouts sorted ascending by ID without mutating state."),
        ),
        ("params_schema", list_params),
        ("result_schema", list_result),
        ("side_effect", text("R0")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D1")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp", "gui"])),
        ("lifecycle", obj(vec![("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?;

    let save_def = CommandDef::from_value(obj(vec![
        ("id", text(SAVE_LAYOUT_ID)),
        ("major", CValue::Num(1.0)),
        ("title", text("Save layout")),
        (
            "description",
            text(
                "Saves the current dock tree, panel set, relative split ratios, window geometry, and screen \
                 configuration fingerprint into the per-user settings journal.",
            ),
        ),
        ("params_schema", save_params),
        ("result_schema", save_result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D1")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[EVENT_LAYOUT_SAVED])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp", "gui"])),
        ("lifecycle", obj(vec![("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?;

    Ok(vec![apply_def, list_def, save_def])
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_registry::manifest::export_with;
    use fid_surface::project;

    #[test]
    fn layout_command_defs_export_valid_manifest_and_surface_names() -> Result<(), Box<dyn std::error::Error>> {
        let defs = layout_command_defs()?;
        assert_eq!(defs.len(), 3);
        let ids: Vec<&str> = defs.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, vec!["view.apply_layout", "view.list_layouts", "view.save_layout"]);

        let decls: Vec<CommandDecl> = defs.iter().map(|d| CommandDecl(d.to_value())).collect();
        let cat = Catalogue::geo_frame()?;
        let exported = export_with(&decls, &cat)?;
        let projection = project(&exported.bytes)?;
        assert_eq!(projection.commands.len(), 3);

        let by_id: BTreeMap<&str, &fid_surface::SurfaceProjection> =
            projection.commands.iter().map(|c| (c.command_id.as_str(), c)).collect();
        assert_eq!(by_id["view.save_layout@1"].cli_path, vec!["fid", "view", "save-layout"]);
        assert_eq!(by_id["view.save_layout@1"].mcp_name, "view_save_layout");
        assert_eq!(by_id["view.apply_layout@1"].cli_path, vec!["fid", "view", "apply-layout"]);
        assert_eq!(by_id["view.apply_layout@1"].mcp_name, "view_apply_layout");
        assert_eq!(by_id["view.list_layouts@1"].cli_path, vec!["fid", "view", "list-layouts"]);
        assert_eq!(by_id["view.list_layouts@1"].mcp_name, "view_list_layouts");
        Ok(())
    }
}
