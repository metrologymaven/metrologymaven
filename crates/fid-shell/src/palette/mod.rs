//! Command palette subsystem (`VIZ.SHELL.PALETTE.*`).
//!
//! - [`search`] (`VIZ.SHELL.PALETTE.SEARCH`): manifest-driven GUI command index, deterministic
//!   local fuzzy/synonym/recency ranking (`C7`, `D0`), fail-closed FPL precondition hook
//!   ([`search::PreconditionEvaluator`]), single-path `ShellBus` execution (`REQ-004`, `C3`),
//!   standalone user-profile recency storage, and accessible `PanelUi` / `AxTree` rendering
//!   (`REQ-006`).
//! - [`forms`] (`VIZ.SHELL.PALETTE.FORMS`): schema-generated command argument forms across the
//!   closed 67-keyword registry dialect (`CORE.REG.DEF.SCHEMA`), core-free [`forms::QuantityCatalog`],
//!   exact string-preserving decimals (`REQ-002`, zero binary float), locale normalization
//!   (`REQ-004`), entity selection seam (`forms::SelectionSource`), live form preconditions,
//!   accessible `<command id>/<parameter path>` widget IDs (`REQ-005`), and manifest-wide CI
//!   completeness checking (`forms::check_manifest_forms`, `REQ-003`).
//! - [`keymap`] (`VIZ.SHELL.PALETTE.KEYMAP`): single-source generated menus ([`keymap::MenuBar`],
//!   [`keymap::MenuGroup`], [`keymap::MenuItem`]), scoped default keymap ([`keymap::Keymap`]),
//!   UI-only [`keymap::GuiActionRegistry`], transactional `viz.shell.keymap` overrides &
//!   per-OS reserved shortcut guards, bus-only [`keymap::KeymapRuntime`], keyboard-completeness
//!   auditing, and canonical `keymap.json` (`fid.keymap` v1) export.

pub mod forms;
pub mod keymap;
pub mod search;

pub use forms::{
    check_manifest_forms, is_valid_entity_id, is_valid_root_handle, param_label_message_id, AlwaysEnabledFormEvaluator,
    CommandForm, ConditionalConstraint, DisplayUnitPrefs, EmptySelectionSource, EntityRef, EntityType, FieldKind,
    FieldValue, FormChoice, FormFieldSpec, FormHelp, FormPreconditionEvaluator, FormPrincipalPolicy, FormSpec,
    FormSubmitOutcome, FormValidationError, FormValidationKind, ManifestFormAudit, ManifestFormFinding, NumericBounds,
    QuantityCatalog, QuantityKindSpec, QuantityUnitSpec, SelectionSource, StaticSelectionSource, StringConstraints,
    StringFormat, UnionKind, UnionVariantSpec, UnitFactor, UnsupportedConstruct, GEO_FRAME_PI_HEX, MAX_ARRAY_ITEMS_UI,
    MAX_ENTITY_ID_BYTES, MAX_FORM_FIELDS, MAX_QUANTITY_CATALOGUE_BYTES, MAX_QUANTITY_KINDS, MAX_SAFE_JSON_INT,
    MAX_SCHEMA_BYTES, MAX_SCHEMA_DEPTH, MAX_TEXT_INPUT_BYTES, MAX_UNITS_PER_KIND, PALETTE_FORM_PANEL_ID,
    QUANTITY_CATALOGUE_FORMAT, QUANTITY_KINDS_FORMAT,
};
pub use keymap::{
    check_keymap_completeness, export_keymap_json, reserved_os_shortcut, GuiAction, GuiActionId, GuiActionRegistry,
    KeyAction, KeyChord, KeyCode, KeyModifier, KeyModifiers, KeyOverrideOp, KeyScope, Keymap, KeymapActionMeta,
    KeymapAuditFinding, KeymapCompletenessAudit, KeymapOverride, KeymapOverrides, KeymapRuntime, MenuBar, MenuGroup,
    MenuItem, MenuPath, Platform, KEYMAP_CHECK_FORMAT_ID, KEYMAP_FORMAT_ID, KEYMAP_FORMAT_VERSION,
    KEYMAP_OVERRIDES_VERSION, KEYMAP_SETTING_KEY, MAX_ACTION_ID_BYTES, MAX_GUI_ACTIONS, MAX_KEYMAP_OVERRIDES,
    MAX_KEY_CHORD_BYTES, MAX_MENU_PATH_DEPTH, MAX_MENU_SEGMENT_CHARS, MAX_SCOPE_BYTES,
};
pub use search::{
    command_title_message_id, normalize_precondition_message_id, AlwaysEnabledEvaluator, CommandPalette,
    ContextGeneration, PaletteCommandDef, PaletteEntry, PaletteExecution, PaletteGuide, PaletteIndex, PaletteScope,
    PreconditionDecl, PreconditionError, PreconditionEvaluator, PreconditionFailure, ReasonMessage, RecencyList,
    RecencyLoadReport, StaticPreconditionEvaluator, DEFAULT_MAX_VISIBLE_ROWS, MAX_CANDIDATE_TEXT_CHARS,
    MAX_MANIFEST_BYTES, MAX_MANIFEST_COMMANDS, MAX_MANIFEST_DEPTH, MAX_PRECONDITIONS_PER_COMMAND, MAX_QUERY_BYTES,
    MAX_QUERY_CHARS, MAX_QUERY_TOKENS, MAX_RECENCY_DEPTH, MAX_RECENCY_ENTRIES, MAX_RECENCY_FILE_BYTES,
    MAX_SYNONYMS_PER_COMMAND, MAX_VISIBLE_ROWS_CAP, PALETTE_PANEL_ID, RECENCY_FORMAT_ID, RECENCY_FORMAT_VERSION,
};
