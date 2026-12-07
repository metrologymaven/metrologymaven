//! Semantic accessibility widget tree, stable widget IDs, metrology roles, and
//! single-frame dual projections (`VIZ.SHELL.A11Y.AXTREE`).
//!
//! This module namespace also reserves sibling slots for future `VIZ.SHELL.A11Y.UIHOST` (`host`)
//! and `VIZ.SHELL.A11Y.DESCR` (`describe`).

pub mod tree;

pub use tree::{
    validate_key_segment, validate_reason_code, AccessKitNode, AccessKitRect, AccessKitRole, AccessKitTree,
    AccessKitTreeUpdate, AxAction, AxAttrs, AxBounds, AxDiagnostic, AxFocusTracker, AxNode, AxNodeId, AxNodeSpec,
    AxPlatformAdapter, AxPositionMeta, AxRole, AxState, AxTree, AxTreeBuilder, AxTreeDiff, CheckedState,
    EvaluationBasis, HeadlessPlatformAdapter, InspectionNode, InspectionOptions, InspectionTree, LiveRegion,
    PlatformTarget, ReasonCode, StandardsRef, WidgetId, ACCESSKIT_ROOT_TREE_ID, ACCESSKIT_TOOLKIT_NAME,
    ACCESSKIT_TOOLKIT_VERSION, MAX_AX_COORD, MAX_AX_DEPTH, MAX_AX_NODES, MAX_AX_TEXT_BYTES, MAX_KEY_SEGMENT_BYTES,
    MAX_SAFE_NODE_ID, MAX_WIDGET_ID_BYTES, MAX_WIDGET_ID_SEGMENTS, REDACTED_VALUE, SHELL_WINDOW_ID,
};
