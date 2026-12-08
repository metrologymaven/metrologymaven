//! Command palette subsystem (`VIZ.SHELL.PALETTE.*`).
//!
//! - [`search`] (`VIZ.SHELL.PALETTE.SEARCH`): manifest-driven GUI command index, deterministic
//!   local fuzzy/synonym/recency ranking (`C7`, `D0`), fail-closed FPL precondition hook
//!   ([`search::PreconditionEvaluator`]), single-path `ShellBus` execution (`REQ-004`, `C3`),
//!   standalone user-profile recency storage, and accessible `PanelUi` / `AxTree` rendering
//!   (`REQ-006`).
//! - Sibling submodules `forms` (`VIZ.SHELL.PALETTE.FORMS`) and `keymap`
//!   (`VIZ.SHELL.PALETTE.KEYMAP`) attach cleanly beside `search` without breaking exports.

pub mod search;

pub use search::{
    command_title_message_id, normalize_precondition_message_id, AlwaysEnabledEvaluator, CommandPalette,
    ContextGeneration, PaletteCommandDef, PaletteEntry, PaletteExecution, PaletteIndex, PaletteScope, PreconditionDecl,
    PreconditionError, PreconditionEvaluator, PreconditionFailure, ReasonMessage, RecencyList, RecencyLoadReport,
    StaticPreconditionEvaluator, DEFAULT_MAX_VISIBLE_ROWS, MAX_CANDIDATE_TEXT_CHARS, MAX_MANIFEST_BYTES,
    MAX_MANIFEST_COMMANDS, MAX_MANIFEST_DEPTH, MAX_PRECONDITIONS_PER_COMMAND, MAX_QUERY_BYTES, MAX_QUERY_CHARS,
    MAX_QUERY_TOKENS, MAX_RECENCY_DEPTH, MAX_RECENCY_ENTRIES, MAX_RECENCY_FILE_BYTES, MAX_SYNONYMS_PER_COMMAND,
    MAX_VISIBLE_ROWS_CAP, PALETTE_PANEL_ID, RECENCY_FORMAT_ID, RECENCY_FORMAT_VERSION,
};
