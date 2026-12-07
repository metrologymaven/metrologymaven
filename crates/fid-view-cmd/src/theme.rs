//! `VIZ.SHELL.THEME.TOKENS` settings declaration, live `VIZ.OVERLAY.STATUS` palette guard
//! adapter, and `fid-bus` settings handler adapter (`settings.{list,set,reset}_value@1`).
//!
//! Lives in non-surface `viewer`-layer `fid-view-cmd` so `[surfaces]` `fid-shell` remains 100%
//! free of `[core]` dependencies (`fid-store`, `fid-project`, `fid-registry`) while sharing the
//! exact `VIZ.OVERLAY.STATUS` guard and `CORE.STO.SET` settings subsystem (`D-055`, `lint-crate-graph`).

use fid_bus::error::{BusError, Detail, InternalReason, PolicyReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_overlay::status::{
    DisplayState, Palette, PaletteGuardConfig, Skin as OverlaySkin, Slot as OverlaySlot, StatusError,
    Theme as OverlayTheme,
};
use fid_registry::{CommandDef, Surface};
use fid_shell::theme::tokens::{StatusGuardViolation, StatusPaletteGuard, StatusPaletteSlot, StatusPaletteSnapshot};
use fid_shell::theme::ThemeId;
use fid_store::settings::{
    self, list_to_value, ActivityLog, Caller, FileStore, ListValuesParams, ListedValue,
    PrincipalKind as SettingsPrincipalKind, ResetValueParams, ResetValueResult, Scope, SetValueParams, SetValueResult,
    SettingValue, SettingsCtx, SettingsError, SettingsJournal, SettingsRegistry, LIST_VALUES, RESET_VALUE, SET_VALUE,
};
use fid_types::PrincipalKind as BusPrincipalKind;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Registered setting key for the active application shell theme (`REQ-VIZ.SHELL.THEME.TOKENS-003`).
pub const THEME_SETTING_KEY: &str = "viz.shell.theme";

fid_store::fid_settings! {
    pub fn shell_theme_settings;
    {
        key: "viz.shell.theme",
        owner: "viz",
        schema: r#"{"type": "string", "enum": ["light", "dark", "high_contrast", "shop_floor", "system"], "description": "Active application shell theme (light, dark, high_contrast, shop_floor, or system)."}"#,
        default: r#""system""#,
        scopes: [User, Machine],
        admin: false,
    }
}

// ------------------------------------------------------------------ VIZ.OVERLAY.STATUS guard adapter

fn to_overlay_theme(theme: ThemeId) -> OverlayTheme {
    match theme {
        ThemeId::Light => OverlayTheme::Light,
        ThemeId::Dark => OverlayTheme::Dark,
        ThemeId::Hc => OverlayTheme::Hc,
        ThemeId::Floor => OverlayTheme::Floor,
    }
}

fn from_overlay_theme(theme: OverlayTheme) -> ThemeId {
    match theme {
        OverlayTheme::Light => ThemeId::Light,
        OverlayTheme::Dark => ThemeId::Dark,
        OverlayTheme::Hc => ThemeId::Hc,
        OverlayTheme::Floor => ThemeId::Floor,
    }
}

fn to_overlay_slot(slot: StatusPaletteSlot) -> OverlaySlot {
    match slot {
        StatusPaletteSlot::Conforms => OverlaySlot::State(DisplayState::Conforms),
        StatusPaletteSlot::Nonconforms => OverlaySlot::State(DisplayState::Nonconforms),
        StatusPaletteSlot::Indeterminate => OverlaySlot::State(DisplayState::Indeterminate),
        StatusPaletteSlot::NotDecidable => OverlaySlot::State(DisplayState::NotDecidable),
        StatusPaletteSlot::NotEvaluated => OverlaySlot::State(DisplayState::NotEvaluated),
        StatusPaletteSlot::Stale => OverlaySlot::State(DisplayState::Stale),
        StatusPaletteSlot::UnderTolerance => OverlaySlot::UnderTolerance,
        StatusPaletteSlot::OverTolerance => OverlaySlot::OverTolerance,
    }
}

fn from_overlay_slot(slot: OverlaySlot) -> StatusPaletteSlot {
    match slot {
        OverlaySlot::State(DisplayState::Conforms) => StatusPaletteSlot::Conforms,
        OverlaySlot::State(DisplayState::Nonconforms) => StatusPaletteSlot::Nonconforms,
        OverlaySlot::State(DisplayState::Indeterminate) => StatusPaletteSlot::Indeterminate,
        OverlaySlot::State(DisplayState::NotDecidable) => StatusPaletteSlot::NotDecidable,
        OverlaySlot::State(DisplayState::NotEvaluated) => StatusPaletteSlot::NotEvaluated,
        OverlaySlot::State(DisplayState::Stale) => StatusPaletteSlot::Stale,
        OverlaySlot::UnderTolerance => StatusPaletteSlot::UnderTolerance,
        OverlaySlot::OverTolerance => StatusPaletteSlot::OverTolerance,
    }
}

/// Authoritative `VIZ.OVERLAY.STATUS` palette guard adapter implementing `fid-shell`'s
/// [`StatusPaletteGuard`] (`REQ-VIZ.SHELL.THEME.TOKENS-004`, `AC-2`).
///
/// Invokes the live [`fid_overlay::status::Palette::apply`] and [`Palette::violation`] (full
/// CIEDE2000 + Machado 2009 Protanopia/Deuteranopia/Tritanopia guard) and rejects ANY change to
/// locked status or out-of-tolerance slots across all 4 themes × 8 slots, naming every offending
/// semantic token.
#[derive(Debug, Clone, Copy, Default)]
pub struct OverlayStatusPaletteGuard {
    pub config: PaletteGuardConfig,
}

impl OverlayStatusPaletteGuard {
    /// Creates a guard using [`PaletteGuardConfig::default`] (`LOCKED_MIN_DELTA_E2000 = 20.0`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a guard with an explicit [`PaletteGuardConfig`].
    pub const fn with_config(config: PaletteGuardConfig) -> Self {
        Self { config }
    }
}

impl StatusPaletteGuard for OverlayStatusPaletteGuard {
    fn validate_merged_palette(&self, candidate: &StatusPaletteSnapshot) -> Result<(), Vec<StatusGuardViolation>> {
        let locked = Palette::locked();
        let mut violations: BTreeMap<(ThemeId, StatusPaletteSlot), StatusGuardViolation> = BTreeMap::new();
        let mut overlay_skin = OverlaySkin::default();

        for theme in ThemeId::ALL {
            let ov_theme = to_overlay_theme(theme);
            for slot in StatusPaletteSlot::ALL {
                let ov_slot = to_overlay_slot(slot);
                let expected_rgb = locked.colour(ov_slot, ov_theme);
                match candidate.get(theme, slot) {
                    None => {
                        violations.insert(
                            (theme, slot),
                            StatusGuardViolation {
                                theme,
                                slot,
                                token_name: slot.token_name().to_string(),
                                reason: format!(
                                    "missing locked status/tolerance slot {} in theme {}",
                                    slot.token_name(),
                                    theme.setting_str()
                                ),
                            },
                        );
                    }
                    Some(actual) => {
                        let actual_rgb = actual.to_array();
                        if actual_rgb != expected_rgb {
                            overlay_skin.colours.insert((ov_theme, ov_slot), actual_rgb);
                            violations.insert(
                                (theme, slot),
                                StatusGuardViolation {
                                    theme,
                                    slot,
                                    token_name: slot.token_name().to_string(),
                                    reason: format!(
                                        "locked status/tolerance slot {} in theme {} diverged from VIZ.OVERLAY.STATUS",
                                        slot.token_name(),
                                        theme.setting_str()
                                    ),
                                },
                            );
                        }
                    }
                }
            }
        }

        // Run the exact live VIZ.OVERLAY.STATUS CIEDE2000 + Machado 2009 guard.
        let mut live_palette = Palette::locked();
        match live_palette.apply(&overlay_skin, &self.config) {
            Ok(()) => {
                if let Some((ov_slot, ov_theme)) = live_palette.violation(&self.config) {
                    let theme = from_overlay_theme(ov_theme);
                    let slot = from_overlay_slot(ov_slot);
                    violations.insert(
                        (theme, slot),
                        StatusGuardViolation {
                            theme,
                            slot,
                            token_name: slot.token_name().to_string(),
                            reason: format!(
                                "VIZ.OVERLAY.STATUS guard violation on {} in theme {}",
                                slot.token_name(),
                                theme.setting_str()
                            ),
                        },
                    );
                }
            }
            Err(StatusError::LockedPaletteViolation { state, theme: ov_theme }) => {
                let theme = from_overlay_theme(ov_theme);
                let slot = from_overlay_slot(state);
                violations.insert(
                    (theme, slot),
                    StatusGuardViolation {
                        theme,
                        slot,
                        token_name: slot.token_name().to_string(),
                        reason: format!(
                            "LockedPaletteViolation: {} in theme {} violates VIZ.OVERLAY.STATUS CIEDE2000/CVD separation",
                            slot.token_name(),
                            theme.setting_str()
                        ),
                    },
                );
            }
            Err(StatusError::SkinSchema(msg)) => {
                // Occurs when a skin attempts to set CONFORMS.
                for theme in ThemeId::ALL {
                    let ov_theme = to_overlay_theme(theme);
                    if overlay_skin.colours.contains_key(&(ov_theme, OverlaySlot::State(DisplayState::Conforms))) {
                        violations.insert(
                            (theme, StatusPaletteSlot::Conforms),
                            StatusGuardViolation {
                                theme,
                                slot: StatusPaletteSlot::Conforms,
                                token_name: StatusPaletteSlot::Conforms.token_name().to_string(),
                                reason: msg.clone(),
                            },
                        );
                    }
                }
            }
            Err(other) => {
                violations.insert(
                    (ThemeId::Light, StatusPaletteSlot::Conforms),
                    StatusGuardViolation {
                        theme: ThemeId::Light,
                        slot: StatusPaletteSlot::Conforms,
                        token_name: StatusPaletteSlot::Conforms.token_name().to_string(),
                        reason: other.to_string(),
                    },
                );
            }
        }

        if violations.is_empty() {
            Ok(())
        } else {
            Err(violations.into_values().collect())
        }
    }
}

// ------------------------------------------------------------------ CORE.STO.SET bus handler adapter

/// Maps [`SettingsError`] onto the frozen `fid-bus` error catalogue matching
/// [`SettingsError::bus_code`] (`CORE.STO.SET`).
pub fn settings_error_to_bus_error(err: &SettingsError) -> BusError {
    let detail = Detail::new(&format!("{}: {}", err.code(), err.detail()));
    match err {
        SettingsError::AdminSetting(_) => BusError::Policy(PolicyReason::ClassForbidden, detail),
        SettingsError::Policy(_) => BusError::Policy(PolicyReason::AgentWriteForbidden, detail),
        SettingsError::ScopeNotAllowed(_) => BusError::Validation(ValidationReason::Schema, detail),
        SettingsError::ScopeNotWritable(_) => BusError::Precondition(PreconditionReason::CapabilityMissing, detail),
        SettingsError::UnknownKey(_) => BusError::Validation(ValidationReason::BadReference, detail),
        SettingsError::Validation(_) => BusError::Validation(ValidationReason::Schema, detail),
        SettingsError::Journal(_) => BusError::Internal(InternalReason::JournalUnavailable, detail),
        SettingsError::Storage(_) => BusError::Internal(InternalReason::Storage, detail),
    }
}

fn caller_from_bus_principal(principal: &Principal) -> Result<Caller, BusError> {
    match principal.kind() {
        BusPrincipalKind::Human => Ok(Caller { kind: SettingsPrincipalKind::Human, surface: Surface::Gui }),
        BusPrincipalKind::Script => Ok(Caller { kind: SettingsPrincipalKind::Script, surface: Surface::Cli }),
        BusPrincipalKind::Agent => Ok(Caller { kind: SettingsPrincipalKind::Agent, surface: Surface::Mcp }),
        BusPrincipalKind::Device | BusPrincipalKind::Service | BusPrincipalKind::System => Err(BusError::Policy(
            PolicyReason::AgentWriteForbidden,
            Detail::new(&format!(
                "policy: principal kind {} cannot execute settings commands",
                principal.kind().as_str()
            )),
        )),
    }
}

/// Thread-safe storage/journal seam backing the `fid-bus` handlers for
/// `settings.list_values@1`, `settings.set_value@1`, and `settings.reset_value@1`.
pub trait SettingsBackend: Send + Sync {
    fn list_values(&self, caller: Caller, params: ListValuesParams) -> Result<Vec<ListedValue>, SettingsError>;
    fn set_value(&self, caller: Caller, params: SetValueParams) -> Result<SetValueResult, SettingsError>;
    fn reset_value(&self, caller: Caller, params: ResetValueParams) -> Result<ResetValueResult, SettingsError>;
    /// Dry-run validation of `settings.set_value@1` without committing to the journal or writing files.
    fn dry_run_set_value(&self, caller: Caller, params: &SetValueParams) -> Result<SetValueResult, SettingsError>;
    /// Dry-run validation of `settings.reset_value@1` without committing to the journal or writing files.
    fn dry_run_reset_value(&self, caller: Caller, params: &ResetValueParams)
        -> Result<ResetValueResult, SettingsError>;
}

struct FileBackendState {
    registry: SettingsRegistry,
    user: FileStore,
    machine: FileStore,
    journal: Box<dyn SettingsJournal + Send>,
    log: Box<dyn ActivityLog + Send>,
}

/// Concrete [`SettingsBackend`] backed by real `fid-store::settings` (`SettingsRegistry` +
/// user/machine [`FileStore`]s + [`SettingsJournal`] + [`ActivityLog`]).
pub struct FileSettingsBackend {
    state: Mutex<FileBackendState>,
}

impl FileSettingsBackend {
    /// Creates a new [`FileSettingsBackend`].
    pub fn new(
        registry: SettingsRegistry,
        user: FileStore,
        machine: FileStore,
        journal: Box<dyn SettingsJournal + Send>,
        log: Box<dyn ActivityLog + Send>,
    ) -> Self {
        Self { state: Mutex::new(FileBackendState { registry, user, machine, journal, log }) }
    }

    fn with_ctx<T>(&self, caller: Caller, f: impl FnOnce(&SettingsCtx<'_>) -> T) -> T {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let ctx = SettingsCtx {
            registry: &guard.registry,
            caller,
            project: None,
            user: &guard.user,
            machine: &guard.machine,
            journal: guard.journal.as_ref(),
            log: guard.log.as_ref(),
        };
        f(&ctx)
    }
}

impl SettingsBackend for FileSettingsBackend {
    fn list_values(&self, caller: Caller, params: ListValuesParams) -> Result<Vec<ListedValue>, SettingsError> {
        self.with_ctx(caller, |ctx| settings::list_values(ctx, params))
    }

    fn set_value(&self, caller: Caller, params: SetValueParams) -> Result<SetValueResult, SettingsError> {
        self.with_ctx(caller, |ctx| settings::set_value(ctx, params))
    }

    fn reset_value(&self, caller: Caller, params: ResetValueParams) -> Result<ResetValueResult, SettingsError> {
        self.with_ctx(caller, |ctx| settings::reset_value(ctx, params))
    }

    fn dry_run_set_value(&self, caller: Caller, params: &SetValueParams) -> Result<SetValueResult, SettingsError> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        validate_dry_run_change(&guard.registry, caller, &params.key, params.scope, Some(&params.value.0))?;
        Ok(SetValueResult { key: params.key.clone(), scope: params.scope, value: params.value.clone(), previous: None })
    }

    fn dry_run_reset_value(
        &self,
        caller: Caller,
        params: &ResetValueParams,
    ) -> Result<ResetValueResult, SettingsError> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        validate_dry_run_change(&guard.registry, caller, &params.key, params.scope, None)?;
        Ok(ResetValueResult { key: params.key.clone(), scope: params.scope, previous: None })
    }
}

fn validate_dry_run_change(
    registry: &SettingsRegistry,
    caller: Caller,
    key: &str,
    scope: Scope,
    value: Option<&CValue>,
) -> Result<(), SettingsError> {
    let decl = registry.get(key).ok_or_else(|| SettingsError::UnknownKey(format!("no setting {key}")))?;
    if decl.admin() {
        return Err(SettingsError::AdminSetting(format!("{key} is an admin setting")));
    }
    if caller.is_agent() && scope != Scope::Project {
        return Err(SettingsError::Policy(format!("agents cannot change {scope}-scope values")));
    }
    if !decl.allows(scope) {
        return Err(SettingsError::ScopeNotAllowed(format!("{key} cannot be set in scope {scope}")));
    }
    if let Some(v) = value {
        let wire = settings::wire_form(v).map_err(|e| SettingsError::Validation(e.message))?;
        settings::validate_value(decl.schema(), &wire)
            .map_err(|e| SettingsError::Validation(format!("value fails the schema of {key} {e}")))?;
    }
    Ok(())
}

struct ListValuesHandler {
    backend: Arc<dyn SettingsBackend>,
}

impl Handler for ListValuesHandler {
    fn run(&self, _view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        let _ = self.run_with_result(_view, params, ctx)?;
        Ok(Vec::new())
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let caller = caller_from_bus_principal(ctx.principal()).map_err(HandlerError::from)?;
        let parsed = ListValuesParams::from_value(params.value())
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let rows = self
            .backend
            .list_values(caller, parsed)
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        Ok((Vec::new(), Some(list_to_value(&rows))))
    }
}

struct SetValueHandler {
    backend: Arc<dyn SettingsBackend>,
}

impl Handler for SetValueHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(ev, _)| ev)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let caller = caller_from_bus_principal(ctx.principal()).map_err(HandlerError::from)?;
        let parsed = SetValueParams::from_value(params.value())
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let res =
            self.backend.set_value(caller, parsed).map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let body = res.to_value();
        let ev_type = EventType::new(SET_VALUE).map_err(HandlerError::from)?;
        Ok((vec![Event::new(ev_type, body.clone())], Some(body)))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        if !caps.dry_run() {
            return self
                .run_with_result(view, params, ctx)
                .map(|(events, result)| HandlerOutcome::with_result(events, result));
        }
        let caller = caller_from_bus_principal(ctx.principal()).map_err(HandlerError::from)?;
        let parsed = SetValueParams::from_value(params.value())
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let res = self
            .backend
            .dry_run_set_value(caller, &parsed)
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let body = res.to_value();
        let ev_type = EventType::new(SET_VALUE).map_err(HandlerError::from)?;
        Ok(HandlerOutcome::with_result(vec![Event::new(ev_type, body.clone())], Some(body)))
    }
}

struct ResetValueHandler {
    backend: Arc<dyn SettingsBackend>,
}

impl Handler for ResetValueHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(ev, _)| ev)
    }

    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let caller = caller_from_bus_principal(ctx.principal()).map_err(HandlerError::from)?;
        let parsed = ResetValueParams::from_value(params.value())
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let res = self
            .backend
            .reset_value(caller, parsed)
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let body = res.to_value();
        let ev_type = EventType::new(RESET_VALUE).map_err(HandlerError::from)?;
        Ok((vec![Event::new(ev_type, body.clone())], Some(body)))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        if !caps.dry_run() {
            return self
                .run_with_result(view, params, ctx)
                .map(|(events, result)| HandlerOutcome::with_result(events, result));
        }
        let caller = caller_from_bus_principal(ctx.principal()).map_err(HandlerError::from)?;
        let parsed = ResetValueParams::from_value(params.value())
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let res = self
            .backend
            .dry_run_reset_value(caller, &parsed)
            .map_err(|e| HandlerError::from(settings_error_to_bus_error(&e)))?;
        let body = res.to_value();
        let ev_type = EventType::new(RESET_VALUE).map_err(HandlerError::from)?;
        Ok(HandlerOutcome::with_result(vec![Event::new(ev_type, body.clone())], Some(body)))
    }
}

/// Returns the official [`CommandDef`]s for `settings.list_values@1`, `settings.set_value@1`,
/// and `settings.reset_value@1` declared in `fid-store::settings`.
pub fn settings_command_defs() -> Result<Vec<CommandDef>, BusError> {
    let mut out = Vec::new();
    for decl in settings::declarations() {
        let def = decl.def;
        let full_id = format!("{}@{}", def.id, def.major);
        if matches!(full_id.as_str(), LIST_VALUES | SET_VALUE | RESET_VALUE) {
            out.push(def);
        }
    }
    Ok(out)
}

/// Registers `fid-bus` [`Handler`] adapters for `settings.list_values@1`, `settings.set_value@1`,
/// and `settings.reset_value@1` backed by `backend` (`CORE.STO.SET`, `VIZ.SHELL.THEME.TOKENS`).
pub fn register_settings_handlers(set: &mut HandlerSet, backend: Arc<dyn SettingsBackend>) -> Result<(), BusError> {
    for def in settings_command_defs()? {
        let full_id = format!("{}@{}", def.id, def.major);
        match full_id.as_str() {
            LIST_VALUES => set.register(def, Box::new(ListValuesHandler { backend: Arc::clone(&backend) }))?,
            SET_VALUE => set.register(def, Box::new(SetValueHandler { backend: Arc::clone(&backend) }))?,
            RESET_VALUE => set.register(def, Box::new(ResetValueHandler { backend: Arc::clone(&backend) }))?,
            _ => {}
        }
    }
    Ok(())
}

/// Helper to construct a [`SettingValue`] for tests and callers wiring `viz.shell.theme`.
pub fn theme_setting_cvalue(value: &str) -> SettingValue {
    SettingValue(CValue::Str(value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fid_shell::theme::TokenPackage;

    #[test]
    fn settings_error_bus_code_mapping_matches_fid_store_catalogue() {
        let samples = [
            SettingsError::AdminSetting("a".into()),
            SettingsError::Policy("b".into()),
            SettingsError::ScopeNotAllowed("c".into()),
            SettingsError::ScopeNotWritable("d".into()),
            SettingsError::UnknownKey("e".into()),
            SettingsError::Validation("f".into()),
            SettingsError::Journal("g".into()),
            SettingsError::Storage("h".into()),
        ];
        for err in &samples {
            let bus_err = settings_error_to_bus_error(err);
            assert_eq!((bus_err.code().as_str(), bus_err.reason()), err.bus_code());
        }
    }

    #[test]
    fn overlay_guard_accepts_bundled_locked_palette_and_rejects_nonconforms_override() {
        let pkg = TokenPackage::bundled();
        let guard = OverlayStatusPaletteGuard::new();
        assert!(guard.validate_merged_palette(pkg.status_snapshot()).is_ok());

        let mut bad = pkg.status_snapshot().clone();
        if let Some(conforms_rgb) = bad.get(ThemeId::Light, StatusPaletteSlot::Conforms) {
            bad.colors.insert((ThemeId::Light, StatusPaletteSlot::Nonconforms), conforms_rgb);
        }
        let violations = guard.validate_merged_palette(&bad).err().unwrap_or_default();
        assert!(!violations.is_empty());
        assert!(violations.iter().any(|v| v.token_name == "sem.status.nonconforms"));
    }

    #[test]
    fn shell_theme_settings_declares_exact_key_owner_and_scopes() {
        let decls = shell_theme_settings();
        assert_eq!(decls.len(), 1);
        assert_eq!(decls[0].key, THEME_SETTING_KEY);
        assert_eq!(decls[0].owner, "viz");
        assert_eq!(decls[0].default, r#""system""#);
        assert_eq!(decls[0].scopes, &[Scope::User, Scope::Machine]);
        assert!(!decls[0].admin);
    }
}
