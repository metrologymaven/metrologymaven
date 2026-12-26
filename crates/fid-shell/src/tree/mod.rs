//! Tree, inspector, problems, and results panels (`VIZ.SHELL.TREE.*`).

pub mod eltree;
pub mod problems;
pub mod results;

pub use eltree::{
    load_tree_10k_tsv_bytes, load_tree_10k_tsv_file, AllEditableInfo, DomainCommandRouting, DomainElementCommands,
    ElementKind, ElementTreePanel, LockedStatus, ReadOnlyBadge, ReadOnlyInfo, TreeChangeBatch, TreeChangeOp,
    TreeCommandSubmission, TreeContextAction, TreeElementInput, TreeEntityId, TreeKey, TreeRowModel, VisibilityOp,
    DEFAULT_DELETE_ELEMENT_CMD, DEFAULT_ELTREE_VIEWPORT, DEFAULT_MAX_VISIBLE_TREE_ROWS, ELTREE_PANEL_ID,
    MAX_BATCH_ENTITIES, MAX_CONTEXT_ACTIONS, MAX_FILTER_BYTES, MAX_METADATA_TEXT_BYTES, MAX_RENAME_CHARS,
    MAX_TAGS_PER_ELEMENT, MAX_TREE_ENTITY_ID_BYTES, MAX_TREE_FIXTURE_BYTES, MAX_TREE_ITEMS, MAX_VISIBLE_TREE_ROWS_CAP,
    PROJECT_CREATE_GROUP_CMD, PROJECT_MOVE_ELEMENT_CMD, PROJECT_RENAME_ELEMENT_CMD, VIEW_SET_VISIBILITY_CMD,
};
pub use problems::{
    normalize_domain_reason_code, prefill_command_form, reason_code_for_bus_error, reason_code_for_fix_error,
    reason_code_for_not_decidable, reason_code_for_scene_diagnostic, reason_code_for_scene_status_error, ArgTemplate,
    FixAction, FixActivation, FixCatalogue, FixContext, FixError, FixResolution, FixService, Problem,
    ProblemDiagnostic, ProblemEntityId, ProblemSeverity, ProblemSource, ProblemsPanel, ResolvedFixAction, StateKind,
    DEFAULT_MAX_VISIBLE_PROBLEMS, MAX_FIX_ACTIONS_PER_REASON, MAX_PROBLEMS, MAX_PROBLEM_DIAGNOSTICS,
    MAX_PROBLEM_ENTITY_ID_BYTES, MAX_VISIBLE_PROBLEMS_CAP, PROBLEMS_PANEL_ID,
};
pub use results::{
    reason_code_for_result_not_decidable, CharacteristicId, FlyToActivation, KernelNumericCell, OutcomeCounts,
    ResultColumn, ResultEntityId, ResultFilter, ResultOutcome, ResultProvenance, ResultRow, ResultRowSpec,
    ResultsPanel, SortDirection, SortSpec, SparkbarGeometry, SpecContextRef, WhyRequest, DEFAULT_FROZEN_COLUMNS,
    DEFAULT_MAX_VISIBLE_RESULTS, DEFAULT_VIEWPORT_ID, EXPLAIN_RESULT_CMD, MAX_CHAR_ID_BYTES, MAX_RESULTS_FIXTURE_BYTES,
    MAX_RESULTS_FIXTURE_DEPTH, MAX_RESULT_ROWS, MAX_SEARCH_QUERY_BYTES, MAX_TSV_COPY_ROWS, MAX_VISIBLE_RESULTS_CAP,
    RESULTS_PANEL_ID, SPARKBAR_SLOTS, VIEW_FLY_TO_CMD,
};
