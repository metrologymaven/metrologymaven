//! `fid-shell`: toolkit-neutral Metrology Maven application shell (spec node `VIZ.SHELL.DOCK.HOST`).
//!
//! # Architecture & MSRV `1.89` Isolation (`D-055`, `D-057`)
//!
//! Per `D-055` §2 (`PanelUi` + `ExternalViewportSurface`) and `D-057` (prohibiting `ttf-parser` /
//! `RUSTSEC-2026-0192` in shipped production crates and maintaining workspace MSRV `1.89`),
//! `crates/fid-shell` implements the complete toolkit-neutral shell host in pure safe Rust:
//! - Window frame, binary split/tab [`dock::DockTree`], multi-monitor [`dock::FloatingWindow`]
//!   support sharing one [`viewport::SharedGpuContext`] (`wgpu::Device`), [`dock::PanelHost`]
//!   trait, [`dock::DockHost`], menu-bar & dialog hosting surfaces, and canonical `panels.json`
//!   export (`fid.panels` v1, validated against `schemas/panels-1.json`).
//! - Toolkit-neutral declarative [`panel::PanelUi`] facade so panel crates never depend on GPUI
//!   or any other UI toolkit's widget types.
//! - [`viewport::ExternalViewportSurface`] + [`viewport::FidRenderViewport`] driving
//!   `fid-render` (`wgpu 27`, `NoAdapter`-safe) with dirty-keyed caching on
//!   [`viewport::ViewportCacheState`] (`scene_digest`, `camera_hash`, `streaming_epoch`,
//!   `physical_size`) and zero GPU-to-CPU readbacks on the interactive path.
//! - [`bus::ShellBus`] wrapping `Box<dyn fid_bus_api::BusPort>` and [`fid_surface::Envelope`] as
//!   the **only** engine handle held by the shell (`lint-allowlist.toml` `[surfaces]` enforced by
//!   `cargo xtask lint-crate-graph`).
//! - [`focus::FocusModeState`] (`F11`/`Tab` keeping HUD chips & pinned recording slot visible),
//!   [`focus::ContextActionStrip`] (`1`–`5` strictly through [`bus::ShellBus`]), and read-only
//!   [`focus::DepGraphLens`].
//! - Token-isolated [`theme::map`] (the single module permitted to construct sRGB colors from
//!   `design/tokens/`) and [`export::export_audit_matrix`] emitting 4-theme × 4-scale RGBA8, 2D
//!   layout, canonical AccessKit, and Machado CVD artifacts audited out-of-process by
//!   `fid-northstar audit-ui` (`LAYER-TOOL`).
//!
//! Native OS GPUI window binding is cleanly isolated behind [`panel::PanelUi`] and
//! [`viewport::ExternalViewportSurface`] for a thin `fid-shell-gpui` adapter crate once
//! `ttf-parser`-free standalone upstream `gpui` (or an explicit `D-060` decision) lands.

#![forbid(unsafe_code)]

pub mod a11y;
pub mod bus;
pub mod dock;
pub mod error;
pub mod export;
pub mod focus;
pub mod palette;
pub mod panel;
pub mod reserved;
pub mod theme;
pub mod tree;
pub mod viewport;

/// Build-time canonical `panels.json` (`fid.panels` v1) written by `build.rs` into `OUT_DIR`
/// (`REQ-VIZ.SHELL.DOCK.HOST-005`, `AC-4`).
pub const BUILD_TIME_PANELS_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/panels.json"));

/// Build-time canonical `keymap.json` (`fid.keymap` v1) written by `build.rs` into `OUT_DIR`
/// (`REQ-VIZ.SHELL.PALETTE.KEYMAP-005`, `AC-5`).
pub const BUILD_TIME_KEYMAP_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/keymap.json"));

/// Build-time canonical `layouts.json` (`fid.layouts` v1) written by `build.rs` into `OUT_DIR`
/// (`REQ-VIZ.SHELL.DOCK.LAYOUT-007`, `AC-5`).
pub const BUILD_TIME_LAYOUTS_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/layouts.json"));

pub use a11y::{
    validate_key_segment, validate_reason_code, AccessKitNode, AccessKitRect, AccessKitRole, AccessKitTree,
    AccessKitTreeUpdate, AxAction, AxAttrs, AxBounds, AxDiagnostic, AxFocusTracker, AxNode, AxNodeId, AxNodeSpec,
    AxPlatformAdapter, AxPositionMeta, AxRole, AxState, AxTree, AxTreeBuilder, AxTreeDiff, CheckedState,
    EvaluationBasis, HeadlessPlatformAdapter, InspectionNode, InspectionOptions, InspectionTree, LiveRegion,
    PlatformTarget, ReasonCode, StandardsRef, WidgetId, ACCESSKIT_ROOT_TREE_ID, ACCESSKIT_TOOLKIT_NAME,
    ACCESSKIT_TOOLKIT_VERSION, MAX_AX_COORD, MAX_AX_DEPTH, MAX_AX_NODES, MAX_AX_TEXT_BYTES, MAX_KEY_SEGMENT_BYTES,
    MAX_SAFE_NODE_ID, MAX_WIDGET_ID_BYTES, MAX_WIDGET_ID_SEGMENTS, REDACTED_VALUE, SHELL_WINDOW_ID,
};
pub use bus::ShellBus;
pub use dock::{
    adapt_dock_state, built_in_layouts, clipboard_digest, demo_panel_metas, export_layouts_json,
    is_unattested_kernel_digest, short_digest, wire_digest, AngleStyle, ApplyLayoutResult, CapabilityTier,
    ClipboardSink, DialogSpec, DisplayUnits, DockHost, DockSnapshotPlan, DockState, DockTree, FloatingWindow,
    JournalHeadEvent, LayoutCatalog, LayoutId, LayoutName, LayoutOrigin, LayoutRecord, LayoutRuntime, LayoutSummary,
    ListLayoutsResult, MemoryClipboard, MenuEntry, MonitorSpec, PanelHost, PlannedApply, PlannedSave, PointRasterPath,
    PrimaryWindowGeometry, PrimitiveCountSnapshot, PrimitiveCounts, RecIndicator, RecordingAnnouncement, RedockMode,
    RenderBackend, RenderInfo, RenderSourceDetail, SaveLayoutResult, SavedFloatingWindow, ScreenConfig,
    ScreenFingerprint, SplitAxis, StatbarField, StatusBar, StatusBarLayoutMode, StatusBarVisibility, StatusModel,
    TransparencyPath, WindowId, WindowRect, BUILTIN_LAYOUT_INSPECTOR, BUILTIN_LAYOUT_PROGRAMMER,
    BUILTIN_LAYOUT_REVIEWER, COUNTS_REFRESH_INTERVAL_MS, DEFAULT_MONITOR_SCALE_BPS, DEMO_PANEL_RESULTS,
    DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT, LAYOUTS_FORMAT_ID, LAYOUTS_FORMAT_VERSION, MAX_CLIPBOARD_HISTORY,
    MAX_FLOATING_WINDOWS, MAX_LAYOUT_ID_BYTES, MAX_LAYOUT_JSON_BYTES, MAX_LAYOUT_JSON_DEPTH, MAX_LAYOUT_NAME_BYTES,
    MAX_LAYOUT_NAME_CHARS, MAX_LAYOUT_PANELS, MAX_MONITORS, MAX_MONITOR_DIM, MAX_MONITOR_SCALE_BPS, MAX_USER_LAYOUTS,
    MIN_FLOATING_FIT_HEIGHT, MIN_FLOATING_FIT_WIDTH, MIN_MONITOR_SCALE_BPS, NO_KERNEL_MANIFEST_HEX,
    RECORDING_CHIP_MIN_LOGICAL_PX, REGISTRY_SHOW_MANIFEST_CMD, SHORT_DIGEST_HEX_LEN, STATBAR_CHROME_ID,
    STATBAR_PANEL_ID, VIEW_APPLY_LAYOUT_CMD, VIEW_GET_RENDER_INFO_CMD, VIEW_LIST_LAYOUTS_CMD, VIEW_SAVE_LAYOUT_CMD,
};
pub use error::{
    AxTreeError, DockError, ElTreeError, FormError, KeymapError, L10nError, LayoutError, PaletteError, ProblemsError,
    ResultsError, ShellError, ThemeTokenError,
};
pub use export::{
    export_audit_matrix, export_audit_matrix_for_scales, export_audit_matrix_with_a11y_format,
    export_audit_matrix_with_l10n, render_panels_headless, render_panels_headless_with_l10n, A11yExportFormat,
    ExportSummary, HeadlessRenderFrame, PanelRenderOptions, Rect2d, RenderedWidgetMeta, RgbaCanvas, WidgetRenderState,
    MATRIX_SCALES_PCT,
};
pub use focus::{
    ContextAction, ContextActionStrip, DepGraphLens, DepLensEdge, DepLensNode, DepStage, FocusModeState, HudChip,
    SHOW_DEPENDENCIES_CMD,
};
pub use palette::{
    check_keymap_completeness, check_manifest_forms, command_title_message_id, export_keymap_json, is_valid_entity_id,
    is_valid_root_handle, normalize_precondition_message_id, param_label_message_id, reserved_os_shortcut,
    AlwaysEnabledEvaluator, AlwaysEnabledFormEvaluator, CommandForm, CommandPalette, ConditionalConstraint,
    ContextGeneration, DisplayUnitPrefs, EmptySelectionSource, EntityRef, EntityType, FieldKind, FieldValue,
    FormFieldSpec, FormPreconditionEvaluator, FormPrincipalPolicy, FormSpec, FormSubmitOutcome, FormValidationError,
    FormValidationKind, GuiAction, GuiActionId, GuiActionRegistry, KeyAction, KeyChord, KeyCode, KeyModifier,
    KeyModifiers, KeyOverrideOp, KeyScope, Keymap, KeymapActionMeta, KeymapAuditFinding, KeymapCompletenessAudit,
    KeymapOverride, KeymapOverrides, KeymapRuntime, ManifestFormAudit, ManifestFormFinding, MenuBar, MenuGroup,
    MenuItem, MenuPath, NumericBounds, PaletteCommandDef, PaletteEntry, PaletteExecution, PaletteIndex, PaletteScope,
    Platform, PreconditionDecl, PreconditionError, PreconditionEvaluator, PreconditionFailure, QuantityCatalog,
    QuantityKindSpec, QuantityUnitSpec, ReasonMessage, RecencyList, RecencyLoadReport, SelectionSource,
    StaticPreconditionEvaluator, StaticSelectionSource, StringConstraints, StringFormat, UnionKind, UnionVariantSpec,
    UnitFactor, UnsupportedConstruct, DEFAULT_MAX_VISIBLE_ROWS, GEO_FRAME_PI_HEX, KEYMAP_CHECK_FORMAT_ID,
    KEYMAP_FORMAT_ID, KEYMAP_FORMAT_VERSION, KEYMAP_OVERRIDES_VERSION, KEYMAP_SETTING_KEY, MAX_ACTION_ID_BYTES,
    MAX_ARRAY_ITEMS_UI, MAX_CANDIDATE_TEXT_CHARS, MAX_ENTITY_ID_BYTES, MAX_FORM_FIELDS, MAX_GUI_ACTIONS,
    MAX_KEYMAP_OVERRIDES, MAX_KEY_CHORD_BYTES, MAX_MANIFEST_BYTES, MAX_MANIFEST_COMMANDS, MAX_MANIFEST_DEPTH,
    MAX_MENU_PATH_DEPTH, MAX_MENU_SEGMENT_CHARS, MAX_PRECONDITIONS_PER_COMMAND, MAX_QUANTITY_CATALOGUE_BYTES,
    MAX_QUANTITY_KINDS, MAX_QUERY_BYTES, MAX_QUERY_CHARS, MAX_QUERY_TOKENS, MAX_RECENCY_DEPTH, MAX_RECENCY_ENTRIES,
    MAX_RECENCY_FILE_BYTES, MAX_SAFE_JSON_INT, MAX_SCHEMA_BYTES, MAX_SCHEMA_DEPTH, MAX_SCOPE_BYTES,
    MAX_SYNONYMS_PER_COMMAND, MAX_TEXT_INPUT_BYTES, MAX_UNITS_PER_KIND, MAX_VISIBLE_ROWS_CAP, PALETTE_FORM_PANEL_ID,
    PALETTE_PANEL_ID, QUANTITY_CATALOGUE_FORMAT, QUANTITY_KINDS_FORMAT, RECENCY_FORMAT_ID, RECENCY_FORMAT_VERSION,
};
pub use panel::{
    collect_interactive_nodes, sanitize_untrusted_text, verify_interactive_targets, AxMeta, DockArea, MessageId,
    PanelDecl, PanelId, PanelMeta, PanelUi, UiNode, UiRole, UiStyleToken,
};
pub use theme::{
    bidi_isolate_for_shaping, decode_logo_bytes, decode_logo_file, sanitize_non_negative_px,
    theme_min_target_logical_px, to_toolkit_visuals, Args, CameraFitTransition, Catalog, CatalogEntry, CatalogSet,
    CatalogUiText, DecodedLogo, DensityMode, EffectiveScale, ElevationToken, FixedDisplayProbe, FontFallbackChain,
    HeadlessDisplayProbe, KernelFormattedValue, L10nDiagnostic, LanguageSetting, LanguageTag, LocaleRules,
    LocalizedText, LogicalSize, LogoAsset, LogoFormat, MotionPolicy, MotionToken, MsgArg, OsScaleFactor,
    PackageLockedStatusGuard, PanelScaleContext, PanelStyle, PanelTransition, PhysicalSize, RawSkin,
    ReducedMotionSetting, Rgb8, Rgba, ScriptFontTable, Skin, SkinValue, StatusCue, StatusCvdPairSpec,
    StatusGuardViolation, StatusPaletteGuard, StatusPaletteSlot, StatusPaletteSnapshot, SystemDisplayPrefs,
    SystemDisplayProbe, TargetSizeViolation, TextDirection, ThemeDiagnostic, ThemeId, ThemeRuntime, ThemeSetting,
    ThemeTokens, TokenBundle, TokenName, TokenPackage, ToolkitVisuals, TypeToken, UiLabel, UiNumber, UiScale, UiText,
    UntrustedText, ViewportPalette, CATALOG_FORMAT_ID, DEFAULT_LOCALE_RELEASE, DIAG_MISSING_MESSAGE,
    DIAG_SCRIPT_FONTS_FALLBACK, LANGUAGE_SETTING_KEY, MAX_CAMERA_FIT_DURATION_MS, MAX_CATALOG_BYTES, MAX_CATALOG_DEPTH,
    MAX_DECIMAL_EXPONENT, MAX_DECIMAL_LITERAL_BYTES, MAX_DECIMAL_SIG_DIGITS, MAX_DIAGNOSTICS, MAX_KERNEL_VALUE_BYTES,
    MAX_LANGUAGE_TAG_BYTES, MAX_LOCALE_ID_BYTES, MAX_LOGICAL_DIM_PX, MAX_LOGO_BYTES, MAX_MESSAGES, MAX_MINUS_CHARS,
    MAX_OS_SCALE_FACTOR, MAX_PHYSICAL_DIM_PX, MAX_SCRIPT_FONTS_BYTES, MIN_DECIMAL_EXPONENT, MIN_LANGUAGE_TAG_BYTES,
    MIN_OS_SCALE_FACTOR, MOTION_FEEDBACK_PRESS, MOTION_FEEDBACK_TOAST, MOTION_PANEL_CLOSE, MOTION_PANEL_OPEN,
    SCRIPT_FONTS_FORMAT_ID, SETTINGS_LIST_VALUES_CMD, SETTINGS_RESET_VALUE_CMD, SETTINGS_SET_VALUE_CMD,
};
pub use tree::{
    load_tree_10k_tsv_bytes, load_tree_10k_tsv_file, normalize_domain_reason_code, prefill_command_form,
    reason_code_for_bus_error, reason_code_for_fix_error, reason_code_for_not_decidable,
    reason_code_for_result_not_decidable, reason_code_for_scene_diagnostic, reason_code_for_scene_status_error,
    AllEditableInfo, ArgTemplate, CharacteristicId, DomainCommandRouting, DomainElementCommands, ElementKind,
    ElementTreePanel, FixAction, FixActivation, FixCatalogue, FixContext, FixError, FixResolution, FixService,
    FlyToActivation, KernelNumericCell, LockedStatus, OutcomeCounts, Problem, ProblemDiagnostic, ProblemEntityId,
    ProblemSeverity, ProblemSource, ProblemsPanel, ReadOnlyBadge, ReadOnlyInfo, ResolvedFixAction, ResultColumn,
    ResultEntityId, ResultFilter, ResultOutcome, ResultProvenance, ResultRow, ResultRowSpec, ResultsPanel,
    SortDirection, SortSpec, SparkbarGeometry, SpecContextRef, StateKind, TreeChangeBatch, TreeChangeOp,
    TreeCommandSubmission, TreeContextAction, TreeElementInput, TreeEntityId, TreeKey, TreeRowModel, VisibilityOp,
    WhyRequest, DEFAULT_DELETE_ELEMENT_CMD, DEFAULT_ELTREE_VIEWPORT, DEFAULT_FROZEN_COLUMNS,
    DEFAULT_MAX_VISIBLE_PROBLEMS, DEFAULT_MAX_VISIBLE_RESULTS, DEFAULT_MAX_VISIBLE_TREE_ROWS, DEFAULT_VIEWPORT_ID,
    ELTREE_PANEL_ID, EXPLAIN_RESULT_CMD, MAX_BATCH_ENTITIES, MAX_CHAR_ID_BYTES, MAX_CONTEXT_ACTIONS, MAX_FILTER_BYTES,
    MAX_FIX_ACTIONS_PER_REASON, MAX_METADATA_TEXT_BYTES, MAX_PROBLEMS, MAX_PROBLEM_DIAGNOSTICS,
    MAX_PROBLEM_ENTITY_ID_BYTES, MAX_RENAME_CHARS, MAX_RESULTS_FIXTURE_BYTES, MAX_RESULTS_FIXTURE_DEPTH,
    MAX_RESULT_ROWS, MAX_SEARCH_QUERY_BYTES, MAX_TAGS_PER_ELEMENT, MAX_TREE_ENTITY_ID_BYTES, MAX_TREE_FIXTURE_BYTES,
    MAX_TREE_ITEMS, MAX_TSV_COPY_ROWS, MAX_VISIBLE_PROBLEMS_CAP, MAX_VISIBLE_RESULTS_CAP, MAX_VISIBLE_TREE_ROWS_CAP,
    PROBLEMS_PANEL_ID, PROJECT_CREATE_GROUP_CMD, PROJECT_MOVE_ELEMENT_CMD, PROJECT_RENAME_ELEMENT_CMD,
    RESULTS_PANEL_ID, SPARKBAR_SLOTS, VIEW_FLY_TO_CMD, VIEW_SET_VISIBILITY_CMD,
};
pub use viewport::{
    sample_scene_digest, CameraInputTarget, CameraState, ExternalViewportSurface, FidRenderViewport,
    LogicalViewportSize, PickInputTarget, PresentedFrame, ProbeOutcome, SharedGpuContext, ViewportCacheState,
    ViewportInputEvent, ViewportMetrics, MAX_VIEWPORT_DIM, MAX_VIEWPORT_PIXELS,
};
