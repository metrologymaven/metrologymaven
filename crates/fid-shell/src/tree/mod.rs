//! Tree, inspector, and problems panels (`VIZ.SHELL.TREE.*`).

pub mod problems;

pub use problems::{
    normalize_domain_reason_code, prefill_command_form, reason_code_for_bus_error, reason_code_for_fix_error,
    reason_code_for_not_decidable, reason_code_for_scene_diagnostic, reason_code_for_scene_status_error, ArgTemplate,
    FixAction, FixActivation, FixCatalogue, FixContext, FixError, FixResolution, FixService, Problem,
    ProblemDiagnostic, ProblemEntityId, ProblemSeverity, ProblemSource, ProblemsPanel, ResolvedFixAction, StateKind,
    DEFAULT_MAX_VISIBLE_PROBLEMS, MAX_FIX_ACTIONS_PER_REASON, MAX_PROBLEMS, MAX_PROBLEM_DIAGNOSTICS,
    MAX_PROBLEM_ENTITY_ID_BYTES, MAX_VISIBLE_PROBLEMS_CAP, PROBLEMS_PANEL_ID,
};
