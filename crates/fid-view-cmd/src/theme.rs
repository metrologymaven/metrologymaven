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
use fid_canon::{to_canonical_bytes, CValue};
use fid_overlay::status::{
    DisplayState, Palette, PaletteGuardConfig, Skin as OverlaySkin, Slot as OverlaySlot, StatusError,
    Theme as OverlayTheme,
};
use fid_registry::{CommandDef, Surface};
use fid_shell::error::KeymapError;
use fid_shell::palette::keymap::{Keymap, KeymapOverrides};
use fid_shell::theme::l10n::LanguageSetting;
use fid_shell::theme::tokens::{StatusGuardViolation, StatusPaletteGuard, StatusPaletteSlot, StatusPaletteSnapshot};
use fid_shell::theme::ThemeId;
use fid_store::privacy::{SET_TELEMETRY_CONSENT, TELEMETRY_CONSENT_KEY};
use fid_store::settings::{
    self, list_to_value, ActivityLog, Caller, FileStore, ListValuesParams, ListedValue,
    PrincipalKind as SettingsPrincipalKind, ResetValueParams, ResetValueResult, Scope, SetValueParams, SetValueResult,
    SettingDecl, SettingValue, SettingWarning, SettingsCtx, SettingsError, SettingsJournal, SettingsRegistry, Source,
    Sources, WarningReason, FILE_FORMAT, LIST_VALUES, MAX_FILE_BYTES, MAX_SETTINGS, MAX_VALUE_BYTES, RESET_VALUE,
    SET_ADMIN_VALUE, SET_VALUE,
};
use fid_types::PrincipalKind as BusPrincipalKind;
use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::io::{self, Read as _};
use std::path::Path;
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

/// Registered setting key for user UI scale percentage (`REQ-VIZ.SHELL.THEME.SCALE-001`).
pub const UI_SCALE_SETTING_KEY: &str = "viz.shell.ui_scale";
/// Registered setting key for reduced-motion preference (`REQ-VIZ.SHELL.THEME.SCALE-003`).
pub const REDUCED_MOTION_SETTING_KEY: &str = "viz.shell.reduced_motion";

fid_store::fid_settings! {
    pub fn shell_scale_settings;
    {
        key: "viz.shell.ui_scale",
        owner: "viz",
        schema: r#"{"type": "integer", "enum": [75, 100, 125, 150, 175, 200], "description": "User UI scale percentage applied on top of OS display scale (75, 100, 125, 150, 175, or 200)."}"#,
        default: "100",
        scopes: [User, Machine],
        admin: false,
    }
    {
        key: "viz.shell.reduced_motion",
        owner: "viz",
        schema: r#"{"type": "string", "enum": ["on", "off", "system"], "description": "Reduced-motion preference for camera and panel animations (on, off, or system)."}"#,
        default: r#""system""#,
        scopes: [User, Machine],
        admin: false,
    }
}

/// Registered setting key for active application shell UI language (`REQ-VIZ.SHELL.THEME.L10N-004`).
pub const LANGUAGE_SETTING_KEY: &str = "viz.shell.language";

fid_store::fid_settings! {
    pub fn shell_l10n_settings;
    {
        key: "viz.shell.language",
        owner: "viz",
        schema: r#"{"type": "string", "minLength": 2, "maxLength": 35, "description": "Active application shell UI language as a BCP 47 tag (for example en, de, ja, zh-Hans, qps-ploc) or system."}"#,
        default: r#""system""#,
        scopes: [User, Machine],
        admin: false,
    }
}

/// Registered setting key for user keymap overrides (`REQ-VIZ.SHELL.PALETTE.KEYMAP-003`).
pub const KEYMAP_SETTING_KEY: &str = "viz.shell.keymap";

fid_store::fid_settings! {
    pub fn shell_keymap_settings;
    {
        key: "viz.shell.keymap",
        owner: "viz",
        schema: r#"{"type":"object","additionalProperties":false,"required":["overrides","version"],"properties":{"version":{"type":"integer","const":1,"description":"Keymap overrides format version (always 1)."},"overrides":{"type":"array","maxItems":512,"uniqueItems":true,"description":"Ordered user keymap overrides applied over the generated default keymap.","items":{"type":"object","additionalProperties":false,"required":["action","op","scope"],"properties":{"action":{"type":"string","minLength":1,"maxLength":140,"description":"Target registry command ID (name@major) or GUI action ID."},"op":{"type":"string","enum":["add","rebind","unbind"],"description":"Override operation: add binding, replace action binding in scope, or unbind."},"scope":{"type":"string","minLength":1,"maxLength":140,"description":"Keymap dispatch scope (global, panel, viewport, or panel:<panel_id>)."},"chord":{"type":["string","null"],"minLength":1,"maxLength":64,"description":"Canonical key chord string (e.g. Ctrl+Shift+F); required non-null for add/rebind, optional or null for unbind."}}}}},"description":"User keymap overrides applied on top of the manifest- and GUI-action-generated default keymap."}"#,
        default: r#"{"overrides":[],"version":1}"#,
        scopes: [User, Machine],
        admin: false,
    }
}

/// Returns all `VIZ.SHELL.THEME.*` setting declarations (`viz.shell.language`,
/// `viz.shell.reduced_motion`, `viz.shell.theme`, `viz.shell.ui_scale`), sorted deterministically by key.
pub fn all_shell_theme_settings() -> Vec<fid_store::settings::SettingSource> {
    let mut out = shell_theme_settings();
    out.extend(shell_scale_settings());
    out.extend(shell_l10n_settings());
    out.sort_by_key(|s| s.key);
    out
}

/// Returns all `VIZ.SHELL.*` setting declarations (`viz.shell.keymap`, `viz.shell.language`,
/// `viz.shell.reduced_motion`, `viz.shell.theme`, `viz.shell.ui_scale`), sorted deterministically by key.
pub fn all_shell_settings() -> Vec<fid_store::settings::SettingSource> {
    let mut out = all_shell_theme_settings();
    out.extend(shell_keymap_settings());
    out.sort_by_key(|s| s.key);
    out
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

type KeymapValidatorRef = dyn Fn(&KeymapOverrides) -> Result<(), KeymapError> + Send + Sync;

/// Optional semantic validator hook for `viz.shell.keymap` overrides (verifies conflicts against
/// defaults, unknown actions, unbind reachability, and per-OS reserved shortcuts on direct CLI writes).
pub type KeymapValidatorFn = Box<KeymapValidatorRef>;

struct FileBackendState {
    registry: SettingsRegistry,
    user: FileStore,
    machine: FileStore,
    journal: Box<dyn SettingsJournal + Send>,
    log: Box<dyn ActivityLog + Send>,
    keymap_validator: Option<KeymapValidatorFn>,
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
        Self { state: Mutex::new(FileBackendState { registry, user, machine, journal, log, keymap_validator: None }) }
    }

    /// Attaches a semantic validator hook for `viz.shell.keymap` (`set_value`, `dry_run_set_value`,
    /// and `list_values` fallback).
    pub fn with_keymap_validator(
        self,
        validator: impl Fn(&KeymapOverrides) -> Result<(), KeymapError> + Send + Sync + 'static,
    ) -> Self {
        {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.keymap_validator = Some(Box::new(validator));
        }
        self
    }

    /// Attaches full default-keymap validation (same-scope conflict, unknown action, unbind
    /// reachability, and OS-reserved shortcut rejection) for `viz.shell.keymap` writes and loads.
    pub fn with_default_keymap(self, default_keymap: Keymap) -> Self {
        self.with_keymap_validator(move |overrides| default_keymap.with_overrides(overrides).map(|_| ()))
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
        let mut rows = settings::list_values(&ctx, params)?;
        for row in &mut rows {
            if row.key == LANGUAGE_SETTING_KEY
                && row.source_scope != Source::Default
                && LanguageSetting::from_cvalue(&row.value.0).is_err()
            {
                let bad_scope = match row.source_scope {
                    Source::User => Scope::User,
                    Source::Machine => Scope::Machine,
                    Source::Project => Scope::Project,
                    Source::Default => Scope::User,
                };
                guard.log.warn(&SettingWarning {
                    key: Some(LANGUAGE_SETTING_KEY.to_string()),
                    scope: bad_scope,
                    reason: WarningReason::InvalidValue,
                });
                if row.source_scope == Source::User {
                    let decl = guard.registry.get(LANGUAGE_SETTING_KEY);
                    match read_valid_language_from_store(&guard.machine, decl) {
                        StoreLanguageLookup::Valid(val) => {
                            row.value = SettingValue(val);
                            row.source_scope = Source::Machine;
                            continue;
                        }
                        StoreLanguageLookup::Bcp47Invalid => {
                            guard.log.warn(&SettingWarning {
                                key: Some(LANGUAGE_SETTING_KEY.to_string()),
                                scope: Scope::Machine,
                                reason: WarningReason::InvalidValue,
                            });
                        }
                        StoreLanguageLookup::SchemaInvalid | StoreLanguageLookup::Absent => {}
                    }
                }
                row.value = row.default.clone();
                row.source_scope = Source::Default;
            } else if row.key == KEYMAP_SETTING_KEY
                && row.source_scope != Source::Default
                && validate_keymap_value_semantic(&row.value.0, guard.keymap_validator.as_deref()).is_err()
            {
                let bad_scope = match row.source_scope {
                    Source::User => Scope::User,
                    Source::Machine => Scope::Machine,
                    Source::Project => Scope::Project,
                    Source::Default => Scope::User,
                };
                guard.log.warn(&SettingWarning {
                    key: Some(KEYMAP_SETTING_KEY.to_string()),
                    scope: bad_scope,
                    reason: WarningReason::InvalidValue,
                });
                if row.source_scope == Source::User {
                    let decl = guard.registry.get(KEYMAP_SETTING_KEY);
                    match read_valid_keymap_from_store(&guard.machine, decl, guard.keymap_validator.as_deref()) {
                        StoreKeymapLookup::Valid(val) => {
                            row.value = SettingValue(val);
                            row.source_scope = Source::Machine;
                            continue;
                        }
                        StoreKeymapLookup::SemanticInvalid => {
                            guard.log.warn(&SettingWarning {
                                key: Some(KEYMAP_SETTING_KEY.to_string()),
                                scope: Scope::Machine,
                                reason: WarningReason::InvalidValue,
                            });
                        }
                        StoreKeymapLookup::SchemaInvalid | StoreKeymapLookup::Absent => {}
                    }
                }
                row.value = row.default.clone();
                row.source_scope = Source::Default;
            }
        }
        Ok(rows)
    }

    fn set_value(&self, caller: Caller, params: SetValueParams) -> Result<SetValueResult, SettingsError> {
        if matches!(params.key.as_str(), LANGUAGE_SETTING_KEY | KEYMAP_SETTING_KEY) {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = validate_change_prechecks(&guard, caller, &params.key, params.scope, Some(&params.value.0))?;
            let ctx = SettingsCtx {
                registry: &guard.registry,
                caller,
                project: None,
                user: &guard.user,
                machine: &guard.machine,
                journal: guard.journal.as_ref(),
                log: guard.log.as_ref(),
            };
            return settings::set_value(&ctx, params);
        }
        self.with_ctx(caller, |ctx| settings::set_value(ctx, params))
    }

    fn reset_value(&self, caller: Caller, params: ResetValueParams) -> Result<ResetValueResult, SettingsError> {
        self.with_ctx(caller, |ctx| settings::reset_value(ctx, params))
    }

    fn dry_run_set_value(&self, caller: Caller, params: &SetValueParams) -> Result<SetValueResult, SettingsError> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let wire = validate_dry_run_change(&guard, caller, &params.key, params.scope, Some(&params.value.0))?;
        let value = SettingValue(wire.unwrap_or_else(|| params.value.0.clone()));
        Ok(SetValueResult { key: params.key.clone(), scope: params.scope, value, previous: None })
    }

    fn dry_run_reset_value(
        &self,
        caller: Caller,
        params: &ResetValueParams,
    ) -> Result<ResetValueResult, SettingsError> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = validate_dry_run_change(&guard, caller, &params.key, params.scope, None)?;
        Ok(ResetValueResult { key: params.key.clone(), scope: params.scope, previous: None })
    }
}

enum StoreLanguageLookup {
    Valid(CValue),
    /// Value failed the JSON schema or value-byte cap and was already warned by
    /// `fid-store::settings::resolve_one`.
    SchemaInvalid,
    /// Value passed the JSON schema (`string`, `2..=35` chars) but failed BCP 47 parsing, so
    /// `fid-store::settings::resolve_one` did not warn on it.
    Bcp47Invalid,
    Absent,
}

fn read_valid_language_from_store(store: &FileStore, decl: Option<&SettingDecl>) -> StoreLanguageLookup {
    let Ok(file) = fs::File::open(store.path()) else {
        return StoreLanguageLookup::Absent;
    };
    let mut bytes = Vec::new();
    let max_file_bytes = usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX);
    let cap = MAX_FILE_BYTES.saturating_add(1);
    if file.take(cap).read_to_end(&mut bytes).is_err() || bytes.len() > max_file_bytes {
        return StoreLanguageLookup::Absent;
    }
    let Ok(CValue::Obj(mut root)) = fid_canon::parse_with_limits(&bytes, max_file_bytes, 64) else {
        return StoreLanguageLookup::Absent;
    };
    if root.len() != 2 || root.get("format") != Some(&CValue::Str(FILE_FORMAT.to_string())) {
        return StoreLanguageLookup::Absent;
    }
    let Some(CValue::Obj(values)) = root.remove("values") else {
        return StoreLanguageLookup::Absent;
    };
    if values.len() > MAX_SETTINGS {
        return StoreLanguageLookup::Absent;
    }
    let Some(val) = values.get(LANGUAGE_SETTING_KEY) else {
        return StoreLanguageLookup::Absent;
    };
    let schema_ok = match decl {
        Some(d) => {
            to_canonical_bytes(val).is_ok_and(|b| b.len() <= MAX_VALUE_BYTES)
                && settings::validate_value(d.schema(), val).is_ok()
        }
        None => matches!(val, CValue::Str(s) if (2..=35).contains(&s.chars().count())),
    };
    if !schema_ok {
        return StoreLanguageLookup::SchemaInvalid;
    }
    match LanguageSetting::from_cvalue(val) {
        Ok(_) => StoreLanguageLookup::Valid(val.clone()),
        Err(_) => StoreLanguageLookup::Bcp47Invalid,
    }
}

enum StoreKeymapLookup {
    Valid(CValue),
    /// Value failed the JSON schema or value-byte cap and was already warned by `resolve_one`.
    SchemaInvalid,
    /// Value passed JSON Schema but failed `KeymapOverrides` parsing or default-keymap validation.
    SemanticInvalid,
    Absent,
}

fn validate_keymap_value_semantic(val: &CValue, validator: Option<&KeymapValidatorRef>) -> Result<(), KeymapError> {
    let parsed = KeymapOverrides::from_cvalue(val)?;
    if let Some(check) = validator {
        check(&parsed)?;
    }
    Ok(())
}

fn read_valid_keymap_from_store(
    store: &FileStore,
    decl: Option<&SettingDecl>,
    validator: Option<&KeymapValidatorRef>,
) -> StoreKeymapLookup {
    let Ok(file) = fs::File::open(store.path()) else {
        return StoreKeymapLookup::Absent;
    };
    let mut bytes = Vec::new();
    let max_file_bytes = usize::try_from(MAX_FILE_BYTES).unwrap_or(usize::MAX);
    let cap = MAX_FILE_BYTES.saturating_add(1);
    if file.take(cap).read_to_end(&mut bytes).is_err() || bytes.len() > max_file_bytes {
        return StoreKeymapLookup::Absent;
    }
    let Ok(CValue::Obj(mut root)) = fid_canon::parse_with_limits(&bytes, max_file_bytes, 64) else {
        return StoreKeymapLookup::Absent;
    };
    if root.len() != 2 || root.get("format") != Some(&CValue::Str(FILE_FORMAT.to_string())) {
        return StoreKeymapLookup::Absent;
    }
    let Some(CValue::Obj(values)) = root.remove("values") else {
        return StoreKeymapLookup::Absent;
    };
    if values.len() > MAX_SETTINGS {
        return StoreKeymapLookup::Absent;
    }
    let Some(val) = values.get(KEYMAP_SETTING_KEY) else {
        return StoreKeymapLookup::Absent;
    };
    let schema_ok = match decl {
        Some(d) => {
            to_canonical_bytes(val).is_ok_and(|b| b.len() <= MAX_VALUE_BYTES)
                && settings::validate_value(d.schema(), val).is_ok()
        }
        None => matches!(val, CValue::Obj(_)),
    };
    if !schema_ok {
        return StoreKeymapLookup::SchemaInvalid;
    }
    match validate_keymap_value_semantic(val, validator) {
        Ok(()) => StoreKeymapLookup::Valid(val.clone()),
        Err(_) => StoreKeymapLookup::SemanticInvalid,
    }
}

/// Validates steps 1–5 of `fid_store::settings::commands::change` (including BCP 47 tag validation
/// for `viz.shell.language` and semantic override validation for `viz.shell.keymap`) without
/// touching disk or journal.
fn validate_change_prechecks(
    state: &FileBackendState,
    caller: Caller,
    key: &str,
    scope: Scope,
    value: Option<&CValue>,
) -> Result<Option<CValue>, SettingsError> {
    // 1. Declared key (`commands.rs:534`).
    let decl = state.registry.get(key).ok_or_else(|| SettingsError::UnknownKey(format!("no setting {key}")))?;

    // 1b. Dedicated-command guard (`CORE.STO.PRIV`, `commands.rs:537-542`).
    if key == TELEMETRY_CONSENT_KEY {
        return Err(SettingsError::Policy(format!("{key} changes only through {SET_TELEMETRY_CONSENT}")));
    }

    // 2. Admin flag (`commands.rs:544-549`; W2 commands never run as `SET_ADMIN_VALUE`).
    if decl.admin() {
        return Err(SettingsError::AdminSetting(format!(
            "{key} is an admin setting; it changes only through {SET_ADMIN_VALUE}"
        )));
    }

    // 3. Surface and principal (`commands.rs:564-571`).
    // `FileSettingsBackend` always runs with `project: None`, so an agent has no active
    // `agent/<client>/<n>` project branch even for `Scope::Project`. The values of the user are for
    // everybody whom the user lets work here (D-072).
    match scope {
        Scope::Machine if caller.is_agent() => {
            let why = "the settings of the machine are the administrator's; an agent cannot change them";
            return Err(SettingsError::Policy(why.into()));
        }
        Scope::Project if caller.is_agent() => {
            return Err(SettingsError::Policy("agents change project values only on their agent branch".into()));
        }
        _ => {}
    }

    // 4. Allowed scope (`commands.rs:573-575`).
    if !decl.allows(scope) {
        return Err(SettingsError::ScopeNotAllowed(format!("{key} cannot be set in scope {scope}")));
    }

    // 5. Canonical value byte cap (`MAX_VALUE_BYTES`) + wire form + schema (`commands.rs:578-587`).
    let canonical_value = match value {
        None => None,
        Some(v) => {
            let bytes = to_canonical_bytes(v)
                .map_err(|e| SettingsError::Validation(format!("value has no canonical form ({})", e.code())))?;
            if bytes.len() > MAX_VALUE_BYTES {
                return Err(SettingsError::Validation(format!("value is larger than {MAX_VALUE_BYTES} bytes")));
            }
            let wire = settings::wire_form(v).map_err(|e| SettingsError::Validation(e.message))?;
            settings::validate_value(decl.schema(), &wire)
                .map_err(|e| SettingsError::Validation(format!("value fails the schema of {key} {e}")))?;
            if key == LANGUAGE_SETTING_KEY {
                let _ = LanguageSetting::from_cvalue(&wire)
                    .map_err(|e| SettingsError::Validation(format!("value fails BCP 47 grammar of {key}: {e}")))?;
            } else if key == KEYMAP_SETTING_KEY {
                validate_keymap_value_semantic(&wire, state.keymap_validator.as_deref())
                    .map_err(|e| SettingsError::Validation(format!("value fails keymap validation for {key}: {e}")))?;
            }
            Some(wire)
        }
    };

    Ok(canonical_value)
}

/// Mirrors the exact pinned pre-commit guard order of `fid_store::settings::commands::change`
/// (steps 1–6) without creating any files/directories, writing to `ActivityLog`, or committing
/// to `SettingsJournal`.
fn validate_dry_run_change(
    state: &FileBackendState,
    caller: Caller,
    key: &str,
    scope: Scope,
    value: Option<&CValue>,
) -> Result<Option<CValue>, SettingsError> {
    let canonical_value = validate_change_prechecks(state, caller, key, scope, value)?;

    // 6. Writable store check without mutating disk or journal (`commands.rs:588-602`).
    match scope {
        Scope::Project => return Err(SettingsError::ScopeNotWritable("no project is open".into())),
        Scope::User => check_file_store_dry_run_writable(state, &state.user)?,
        Scope::Machine => check_file_store_dry_run_writable(state, &state.machine)?,
    }

    Ok(canonical_value)
}

/// Non-mutating counterpart to `fid_store::settings::files::FileStore::check_writable`:
/// verifies the target settings file is readable (or absent) via `fid-store`'s own read-only
/// `settings::resolve`, then checks that the nearest existing ancestor directory is a writable
/// directory without creating any directories or probe files.
fn check_file_store_dry_run_writable(state: &FileBackendState, store: &FileStore) -> Result<(), SettingsError> {
    let scope = store.scope();
    let not_writable = |why: &str| SettingsError::ScopeNotWritable(format!("{scope} settings file: {why}"));

    // 6a. Exact `FileStore::load().unreadable` parity via read-only `settings::resolve`
    // (`resolve.rs:116-131`, `files.rs:114-126`): catches corrupt JSON, bad format, > 1 MiB,
    // > 64 nesting, > 4096 keys, duplicate keys, 0o000 file permissions, or directory at path.
    let sources = Sources { project: None, user: &state.user, machine: &state.machine };
    let (_, warnings) = settings::resolve(&state.registry, &sources, |_| false);
    if warnings.iter().any(|w| w.scope == scope && w.key.is_none() && w.reason == WarningReason::Unreadable) {
        return Err(not_writable("the file is unreadable; repair or remove it by hand"));
    }

    // 6b. Parent path existence & nearest existing directory ancestor check (`files.rs:139-155`).
    let dir = store.path().parent().ok_or_else(|| not_writable("no parent directory"))?;
    if dir.as_os_str().is_empty() {
        return Err(not_writable("cannot create the directory (empty parent path)"));
    }

    let mut cur = dir;
    let ancestor_meta = loop {
        match fs::symlink_metadata(cur) {
            Ok(_) => match fs::metadata(cur) {
                Ok(meta) if meta.is_dir() => break meta,
                Ok(_) => return Err(not_writable("parent path is not a directory")),
                Err(e) => return Err(not_writable(&format!("cannot access parent directory ({})", e.kind()))),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => match cur.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
                Some(_) if cur != Path::new(".") => cur = Path::new("."),
                _ => return Err(not_writable("no existing parent directory")),
            },
            Err(e) => return Err(not_writable(&format!("cannot access parent directory ({})", e.kind()))),
        }
    };

    if !dir_is_writable_without_mutation(cur, &ancestor_meta, dir, store.path()) {
        return Err(not_writable("cannot write (permission denied)"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
struct ProcessUnixCreds {
    fsuid: u32,
    fsgid: u32,
    groups: Vec<u32>,
}

#[cfg(target_os = "linux")]
fn parse_linux_process_creds() -> Option<ProcessUnixCreds> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let mut fsuid = None;
    let mut fsgid = None;
    let mut groups = Vec::new();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let mut fields = rest.split_whitespace();
            let _real = fields.next();
            let eff = fields.next().and_then(|s| s.parse::<u32>().ok());
            let _saved = fields.next();
            let fs_id = fields.next().and_then(|s| s.parse::<u32>().ok());
            fsuid = fs_id.or(eff);
        } else if let Some(rest) = line.strip_prefix("Gid:") {
            let mut fields = rest.split_whitespace();
            let _real = fields.next();
            let eff = fields.next().and_then(|s| s.parse::<u32>().ok());
            let _saved = fields.next();
            let fs_id = fields.next().and_then(|s| s.parse::<u32>().ok());
            fsgid = fs_id.or(eff);
        } else if let Some(rest) = line.strip_prefix("Groups:") {
            for tok in rest.split_whitespace() {
                if let Ok(g) = tok.parse::<u32>() {
                    groups.push(g);
                }
            }
        }
    }
    Some(ProcessUnixCreds { fsuid: fsuid?, fsgid: fsgid?, groups })
}

#[cfg(target_os = "linux")]
fn dir_is_writable_without_mutation(
    ancestor: &Path,
    ancestor_meta: &Metadata,
    parent_dir: &Path,
    target_path: &Path,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(creds) = parse_linux_process_creds() else {
        return !ancestor_meta.permissions().readonly();
    };
    if creds.fsuid == 0 {
        return true;
    }
    let mode = ancestor_meta.mode();
    let dir_uid = ancestor_meta.uid();
    let dir_gid = ancestor_meta.gid();
    let can_write_dir = if creds.fsuid == dir_uid {
        (mode & 0o300) == 0o300
    } else if creds.fsgid == dir_gid || creds.groups.contains(&dir_gid) {
        (mode & 0o030) == 0o030
    } else {
        (mode & 0o003) == 0o003
    };
    if !can_write_dir {
        return false;
    }
    // In a sticky directory (e.g. /tmp, mode 0o1777), atomic rename over an existing file
    // requires owning either the existing file or the directory.
    if (mode & 0o1000) != 0 && ancestor == parent_dir {
        if let Ok(file_meta) = fs::symlink_metadata(target_path) {
            if creds.fsuid != dir_uid && creds.fsuid != file_meta.uid() {
                return false;
            }
        }
    }
    true
}

#[cfg(all(unix, not(target_os = "linux")))]
fn dir_is_writable_without_mutation(
    _ancestor: &Path,
    ancestor_meta: &Metadata,
    _parent_dir: &Path,
    _target_path: &Path,
) -> bool {
    !ancestor_meta.permissions().readonly()
}

#[cfg(not(unix))]
fn dir_is_writable_without_mutation(
    _ancestor: &Path,
    _ancestor_meta: &Metadata,
    _parent_dir: &Path,
    _target_path: &Path,
) -> bool {
    true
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

/// Constructs a wire-form [`SettingValue`] (`CValue::Num`, never `U64`/`I64`) for `viz.shell.ui_scale`.
pub fn ui_scale_setting_cvalue(percent: u8) -> SettingValue {
    SettingValue(CValue::Num(f64::from(percent)))
}

/// Constructs a wire-form [`SettingValue`] for `viz.shell.reduced_motion`.
pub fn reduced_motion_setting_cvalue(value: &str) -> SettingValue {
    SettingValue(CValue::Str(value.to_string()))
}

/// Constructs a wire-form [`SettingValue`] for `viz.shell.language`.
pub fn language_setting_cvalue(value: &str) -> SettingValue {
    SettingValue(CValue::Str(value.to_string()))
}

/// Constructs a wire-form [`SettingValue`] (`version` encoded as `CValue::Num(1.0)`) for `viz.shell.keymap`.
pub fn keymap_setting_cvalue(overrides: &KeymapOverrides) -> SettingValue {
    SettingValue(overrides.to_cvalue())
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

    fid_store::fid_settings! {
        fn unit_test_project_settings;
        {
            key: "test.dry_run_project_note",
            owner: "test",
            schema: r#"{"type": "string"}"#,
            default: r#""""#,
            scopes: [Project, User],
            admin: false,
        }
    }

    struct DummyJournal;
    impl SettingsJournal for DummyJournal {
        fn commit(
            &self,
            _target: &fid_store::settings::JournalTarget,
            _entry: &fid_store::settings::ChangeEntry,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    struct DummyLog;
    impl ActivityLog for DummyLog {
        fn warn(&self, _w: &fid_store::settings::SettingWarning) {}
    }

    struct UnitTempDir(std::path::PathBuf);
    impl Drop for UnitTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn validate_dry_run_change_matches_fid_store_guard_order_and_limits() -> Result<(), String> {
        let mut sources: Vec<fid_registry_build::SettingsSource> = fid_registry_build::SETTINGS_SOURCES.to_vec();
        sources.push(fid_registry_build::SettingsSource { krate: "fid-view-cmd", settings: shell_theme_settings });
        sources.push(fid_registry_build::SettingsSource {
            krate: "fid-view-cmd-unit",
            settings: unit_test_project_settings,
        });
        let cat = fid_registry_build::workspace_catalogue().map_err(|e| format!("catalogue: {e}"))?;
        let registry = fid_registry_build::settings(&sources, &cat).map_err(|e| format!("registry: {e}"))?;

        let base = std::env::temp_dir().join(format!("fid-view-cmd-dryrun-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("user")).map_err(|e| format!("mkdir user: {e}"))?;
        let _guard = UnitTempDir(base.clone());

        let user_path = base.join("user").join("settings.json");
        let blocker = base.join("machine_file_blocker");
        fs::write(&blocker, b"not-a-dir").map_err(|e| format!("write blocker: {e}"))?;
        let machine_path = blocker.join("settings.json");

        let user_store = FileStore::new(Scope::User, user_path.clone()).map_err(|e| e.to_string())?;
        let machine_store = FileStore::new(Scope::Machine, machine_path).map_err(|e| e.to_string())?;
        let backend =
            FileSettingsBackend::new(registry, user_store, machine_store, Box::new(DummyJournal), Box::new(DummyLog));

        let human = Caller { kind: SettingsPrincipalKind::Human, surface: Surface::Gui };
        let agent = Caller { kind: SettingsPrincipalKind::Agent, surface: Surface::Mcp };

        // 1. UnknownKey.
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: "no.such.setting".into(),
                    scope: Scope::User,
                    value: SettingValue(CValue::Str("x".into())),
                },
            ),
            Err(SettingsError::UnknownKey(_))
        ));

        // 1b. Dedicated telemetry consent guard.
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: TELEMETRY_CONSENT_KEY.into(),
                    scope: Scope::User,
                    value: SettingValue(CValue::Bool(true)),
                },
            ),
            Err(SettingsError::Policy(_))
        ));
        assert!(matches!(
            backend.dry_run_reset_value(
                human,
                &ResetValueParams { key: TELEMETRY_CONSENT_KEY.into(), scope: Scope::User },
            ),
            Err(SettingsError::Policy(_))
        ));

        // 2. AdminSetting takes precedence even for an agent caller.
        assert!(matches!(
            backend.dry_run_set_value(
                agent,
                &SetValueParams {
                    key: "bus.fs_roots".into(),
                    scope: Scope::Machine,
                    value: SettingValue(CValue::Arr(Vec::new())),
                },
            ),
            Err(SettingsError::AdminSetting(_))
        ));

        // 3. Agent policy (machine AND project without active agent branch) precedes ScopeNotAllowed.
        assert!(matches!(
            backend.dry_run_set_value(
                agent,
                &SetValueParams {
                    key: THEME_SETTING_KEY.into(),
                    scope: Scope::Machine,
                    value: theme_setting_cvalue("dark"),
                },
            ),
            Err(SettingsError::Policy(_))
        ));
        assert!(matches!(
            backend.dry_run_set_value(
                agent,
                &SetValueParams {
                    key: THEME_SETTING_KEY.into(),
                    scope: Scope::Project,
                    value: theme_setting_cvalue("dark"),
                },
            ),
            Err(SettingsError::Policy(_))
        ));

        // 4. ScopeNotAllowed for human on viz.shell.theme project scope.
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: THEME_SETTING_KEY.into(),
                    scope: Scope::Project,
                    value: theme_setting_cvalue("dark"),
                },
            ),
            Err(SettingsError::ScopeNotAllowed(_))
        ));

        // 5. Non-finite canonical form, MAX_VALUE_BYTES overflow, and schema mismatch -> Validation.
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: "test.dry_run_project_note".into(),
                    scope: Scope::User,
                    value: SettingValue(CValue::Num(f64::NAN)),
                },
            ),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: "test.dry_run_project_note".into(),
                    scope: Scope::User,
                    value: SettingValue(CValue::Str("a".repeat(MAX_VALUE_BYTES - 1))),
                },
            ),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: THEME_SETTING_KEY.into(),
                    scope: Scope::User,
                    value: theme_setting_cvalue("neon"),
                },
            ),
            Err(SettingsError::Validation(_))
        ));

        // Exact MAX_VALUE_BYTES (65534 chars + 2 quotes = 65536 bytes) succeeds without touching disk.
        backend
            .dry_run_set_value(
                human,
                &SetValueParams {
                    key: "test.dry_run_project_note".into(),
                    scope: Scope::User,
                    value: SettingValue(CValue::Str("a".repeat(MAX_VALUE_BYTES - 2))),
                },
            )
            .map_err(|e| format!("exact MAX_VALUE_BYTES failed: {e}"))?;
        assert!(!user_path.exists());

        // 6. ScopeNotWritable: no project open, non-directory parent, and unreadable corrupt file.
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: "test.dry_run_project_note".into(),
                    scope: Scope::Project,
                    value: SettingValue(CValue::Str("ok".into())),
                },
            ),
            Err(SettingsError::ScopeNotWritable(_))
        ));
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: THEME_SETTING_KEY.into(),
                    scope: Scope::Machine,
                    value: theme_setting_cvalue("dark"),
                },
            ),
            Err(SettingsError::ScopeNotWritable(_))
        ));
        fs::write(&user_path, b"{not json").map_err(|e| format!("write corrupt user: {e}"))?;
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: THEME_SETTING_KEY.into(),
                    scope: Scope::User,
                    value: theme_setting_cvalue("dark"),
                },
            ),
            Err(SettingsError::ScopeNotWritable(_))
        ));
        Ok(())
    }

    #[test]
    fn shell_scale_settings_declares_exact_keys_defaults_scopes_and_merges_cleanly() -> Result<(), String> {
        let decls = shell_scale_settings();
        assert_eq!(decls.len(), 2);
        assert_eq!(decls[0].key, UI_SCALE_SETTING_KEY);
        assert_eq!(decls[0].owner, "viz");
        assert_eq!(decls[0].default, "100");
        assert_eq!(decls[0].scopes, &[Scope::User, Scope::Machine]);
        assert!(!decls[0].admin);

        assert_eq!(decls[1].key, REDUCED_MOTION_SETTING_KEY);
        assert_eq!(decls[1].owner, "viz");
        assert_eq!(decls[1].default, r#""system""#);
        assert_eq!(decls[1].scopes, &[Scope::User, Scope::Machine]);
        assert!(!decls[1].admin);

        let all = all_shell_theme_settings();
        let keys: Vec<&str> = all.iter().map(|s| s.key).collect();
        assert_eq!(
            keys,
            vec![LANGUAGE_SETTING_KEY, REDUCED_MOTION_SETTING_KEY, THEME_SETTING_KEY, UI_SCALE_SETTING_KEY]
        );

        assert_eq!(ui_scale_setting_cvalue(150).0, CValue::Num(150.0));
        assert_eq!(reduced_motion_setting_cvalue("on").0, CValue::Str("on".to_string()));
        assert_eq!(language_setting_cvalue("ja").0, CValue::Str("ja".to_string()));

        // Merge with full workspace settings catalogue and verify zero collisions and schema checks.
        let mut sources: Vec<fid_registry_build::SettingsSource> = fid_registry_build::SETTINGS_SOURCES.to_vec();
        sources.push(fid_registry_build::SettingsSource { krate: "fid-view-cmd", settings: all_shell_theme_settings });
        let cat = fid_registry_build::workspace_catalogue().map_err(|e| format!("catalogue: {e}"))?;
        let reg = fid_registry_build::settings(&sources, &cat).map_err(|e| format!("registry: {e}"))?;
        let scale_decl = reg.get(UI_SCALE_SETTING_KEY).ok_or_else(|| "missing viz.shell.ui_scale".to_string())?;
        assert_eq!(scale_decl.default_value(), &CValue::Num(100.0));
        let motion_decl =
            reg.get(REDUCED_MOTION_SETTING_KEY).ok_or_else(|| "missing viz.shell.reduced_motion".to_string())?;
        assert_eq!(motion_decl.default_value(), &CValue::Str("system".to_string()));
        let lang_decl = reg.get(LANGUAGE_SETTING_KEY).ok_or_else(|| "missing viz.shell.language".to_string())?;
        assert_eq!(lang_decl.default_value(), &CValue::Str("system".to_string()));
        Ok(())
    }

    #[test]
    fn shell_l10n_settings_declares_exact_key_scopes_and_enforces_bcp47_dry_run() -> Result<(), String> {
        let decls = shell_l10n_settings();
        assert_eq!(decls.len(), 1);
        assert_eq!(decls[0].key, LANGUAGE_SETTING_KEY);
        assert_eq!(decls[0].owner, "viz");
        assert_eq!(decls[0].default, r#""system""#);
        assert_eq!(decls[0].scopes, &[Scope::User, Scope::Machine]);
        assert!(!decls[0].admin);
        assert!(!decls[0].schema.contains("\"pattern\""), "fid-store schema forbids pattern keyword");

        let mut sources: Vec<fid_registry_build::SettingsSource> = fid_registry_build::SETTINGS_SOURCES.to_vec();
        sources.push(fid_registry_build::SettingsSource { krate: "fid-view-cmd", settings: all_shell_theme_settings });
        let cat = fid_registry_build::workspace_catalogue().map_err(|e| format!("catalogue: {e}"))?;
        let registry = fid_registry_build::settings(&sources, &cat).map_err(|e| format!("registry: {e}"))?;

        let base = std::env::temp_dir().join(format!("fid-view-cmd-l10n-dryrun-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("user")).map_err(|e| format!("mkdir user: {e}"))?;
        fs::create_dir_all(base.join("machine")).map_err(|e| format!("mkdir machine: {e}"))?;
        let _guard = UnitTempDir(base.clone());

        let user_path = base.join("user").join("settings.json");
        let machine_path = base.join("machine").join("settings.json");
        let user_store = FileStore::new(Scope::User, user_path.clone()).map_err(|e| e.to_string())?;
        let machine_store = FileStore::new(Scope::Machine, machine_path).map_err(|e| e.to_string())?;
        let backend =
            FileSettingsBackend::new(registry, user_store, machine_store, Box::new(DummyJournal), Box::new(DummyLog));

        let human = Caller { kind: SettingsPrincipalKind::Human, surface: Surface::Gui };
        let agent = Caller { kind: SettingsPrincipalKind::Agent, surface: Surface::Mcp };

        for ok_tag in ["system", "en", "de", "de-DE", "ja", "zh-Hans", "qps-ploc", "pseudo", "en-x-pseudo"] {
            backend
                .dry_run_set_value(
                    human,
                    &SetValueParams {
                        key: LANGUAGE_SETTING_KEY.into(),
                        scope: Scope::User,
                        value: language_setting_cvalue(ok_tag),
                    },
                )
                .map_err(|e| format!("valid language {ok_tag:?} failed: {e}"))?;
        }
        for bad_val in [
            CValue::Str(String::new()),
            CValue::Str("e".into()),
            CValue::Str("en_US".into()),
            CValue::Str("!!!".into()),
            CValue::Str("en--us".into()),
            CValue::Num(42.0),
            CValue::Bool(true),
        ] {
            assert!(
                matches!(
                    backend.dry_run_set_value(
                        human,
                        &SetValueParams {
                            key: LANGUAGE_SETTING_KEY.into(),
                            scope: Scope::User,
                            value: SettingValue(bad_val.clone()),
                        },
                    ),
                    Err(SettingsError::Validation(_))
                ),
                "expected Validation error for {bad_val:?}"
            );
        }
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: LANGUAGE_SETTING_KEY.into(),
                    scope: Scope::Project,
                    value: language_setting_cvalue("de"),
                },
            ),
            Err(SettingsError::ScopeNotAllowed(_))
        ));
        assert!(matches!(
            backend.dry_run_set_value(
                agent,
                &SetValueParams {
                    key: LANGUAGE_SETTING_KEY.into(),
                    scope: Scope::Machine,
                    value: language_setting_cvalue("de"),
                },
            ),
            Err(SettingsError::Policy(_))
        ));
        // The values of the user are for an agent as well (D-072).
        assert!(backend
            .dry_run_set_value(
                agent,
                &SetValueParams {
                    key: LANGUAGE_SETTING_KEY.into(),
                    scope: Scope::User,
                    value: language_setting_cvalue("de"),
                },
            )
            .is_ok());
        assert!(!user_path.exists());
        Ok(())
    }

    #[test]
    fn validate_dry_run_change_enforces_scale_and_reduced_motion_schemas_and_scopes() -> Result<(), String> {
        let mut sources: Vec<fid_registry_build::SettingsSource> = fid_registry_build::SETTINGS_SOURCES.to_vec();
        sources.push(fid_registry_build::SettingsSource { krate: "fid-view-cmd", settings: all_shell_theme_settings });
        let cat = fid_registry_build::workspace_catalogue().map_err(|e| format!("catalogue: {e}"))?;
        let registry = fid_registry_build::settings(&sources, &cat).map_err(|e| format!("registry: {e}"))?;

        let base = std::env::temp_dir().join(format!("fid-view-cmd-scale-dryrun-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("user")).map_err(|e| format!("mkdir user: {e}"))?;
        fs::create_dir_all(base.join("machine")).map_err(|e| format!("mkdir machine: {e}"))?;
        let _guard = UnitTempDir(base.clone());

        let user_path = base.join("user").join("settings.json");
        let machine_path = base.join("machine").join("settings.json");
        let user_store = FileStore::new(Scope::User, user_path.clone()).map_err(|e| e.to_string())?;
        let machine_store = FileStore::new(Scope::Machine, machine_path.clone()).map_err(|e| e.to_string())?;
        let backend =
            FileSettingsBackend::new(registry, user_store, machine_store, Box::new(DummyJournal), Box::new(DummyLog));

        let human = Caller { kind: SettingsPrincipalKind::Human, surface: Surface::Gui };
        let agent = Caller { kind: SettingsPrincipalKind::Agent, surface: Surface::Mcp };

        // All 6 valid UI scale percentages succeed in dry-run without touching disk.
        for pct in [75u8, 100, 125, 150, 175, 200] {
            backend
                .dry_run_set_value(
                    human,
                    &SetValueParams {
                        key: UI_SCALE_SETTING_KEY.into(),
                        scope: Scope::User,
                        value: ui_scale_setting_cvalue(pct),
                    },
                )
                .map_err(|e| format!("valid scale {pct} failed: {e}"))?;
        }
        // Invalid scales (110, fractional, U64/I64 stringified wire-form, string, bool) fail with Validation.
        for bad_val in [
            CValue::Num(110.0),
            CValue::Num(100.5),
            CValue::Num(-75.0),
            CValue::U64(100),
            CValue::I64(100),
            CValue::Str("100".into()),
            CValue::Bool(true),
            CValue::Null,
        ] {
            assert!(matches!(
                backend.dry_run_set_value(
                    human,
                    &SetValueParams {
                        key: UI_SCALE_SETTING_KEY.into(),
                        scope: Scope::User,
                        value: SettingValue(bad_val),
                    },
                ),
                Err(SettingsError::Validation(_))
            ));
        }

        // All 3 reduced-motion strings succeed; invalid strings/types fail with Validation.
        for valid in ["on", "off", "system"] {
            backend
                .dry_run_set_value(
                    human,
                    &SetValueParams {
                        key: REDUCED_MOTION_SETTING_KEY.into(),
                        scope: Scope::Machine,
                        value: reduced_motion_setting_cvalue(valid),
                    },
                )
                .map_err(|e| format!("valid reduced_motion {valid} failed: {e}"))?;
        }
        for bad_val in [CValue::Str("auto".into()), CValue::Bool(true), CValue::Num(1.0)] {
            assert!(matches!(
                backend.dry_run_set_value(
                    human,
                    &SetValueParams {
                        key: REDUCED_MOTION_SETTING_KEY.into(),
                        scope: Scope::User,
                        value: SettingValue(bad_val),
                    },
                ),
                Err(SettingsError::Validation(_))
            ));
        }

        // Project scope disallowed for human; agent refused with Policy on user & machine.
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: UI_SCALE_SETTING_KEY.into(),
                    scope: Scope::Project,
                    value: ui_scale_setting_cvalue(125),
                },
            ),
            Err(SettingsError::ScopeNotAllowed(_))
        ));
        assert!(matches!(
            backend.dry_run_set_value(
                human,
                &SetValueParams {
                    key: REDUCED_MOTION_SETTING_KEY.into(),
                    scope: Scope::Project,
                    value: reduced_motion_setting_cvalue("on"),
                },
            ),
            Err(SettingsError::ScopeNotAllowed(_))
        ));
        for key in [UI_SCALE_SETTING_KEY, REDUCED_MOTION_SETTING_KEY] {
            let val = if key == UI_SCALE_SETTING_KEY {
                ui_scale_setting_cvalue(150)
            } else {
                reduced_motion_setting_cvalue("on")
            };
            assert!(matches!(
                backend
                    .dry_run_set_value(agent, &SetValueParams { key: key.into(), scope: Scope::Machine, value: val }),
                Err(SettingsError::Policy(_))
            ));
        }

        assert!(!user_path.exists());
        assert!(!machine_path.exists());
        Ok(())
    }
}
