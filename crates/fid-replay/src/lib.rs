//! Replay for Metrology Maven. Modules land one spec leaf at a time; see `spec/core/rpl/`.

pub mod bisect;
pub mod classify;
pub mod fold;
#[cfg(feature = "store")]
pub mod rebase;
pub mod run;
pub mod snapshot;
pub mod subst;

pub use bisect::{
    attribute, bisect, first_divergent, first_divergent_by_seq, report_fragment, report_value, Attribution,
    BisectError, BisectResult, Cause, EntryFacts, TaggedDigest, NO_INPUT_DIFFERENCE,
};
pub use classify::{
    aggregate, classify, Annotation, ClassifyError, Decision, Determinism, DeterminismExt, Limit, Output,
    ReplayOutcome, StepComparison, StepResult, Tolerance, ToleranceTable,
};
#[cfg(feature = "store")]
pub use fold::store_adapter::{ActivityIncidentSink, StoreJournalReader, ROLE_PAYLOAD};
pub use fold::{
    check_fold_invariant, reconstruct, CloseSampler, DurableEntry, FoldInvariantMismatch, FoldInvariantOutcome,
    IncidentSink, JournalReader, JournalReconstructor, LiveState, MemJournalReader, Reconstructed, Reconstructor,
    VecIncidentSink, ACTIVITY_INCIDENT_COMMAND, CLOSE_CHECK_INTERVAL,
};
#[cfg(feature = "store")]
pub use rebase::{
    rebase, Conflict, Entries, History, Kept, LeftOut, Limits, RebaseError, RebaseResult, RebaseStep, Side, Stop,
    Taken, Target,
};
#[cfg(feature = "test-support")]
pub use run::span_to_recorded_span_trusting;
#[cfg(feature = "store")]
pub use run::store_adapter::{StoreBlobSource, StoreSpanSource};
pub use run::{
    entry_to_recorded_step, is_replay_engine_principal, is_w_class, payload_from_value, replay_span,
    span_to_recorded_span, span_to_recorded_span_but, BusStepError, CallerPrincipal, CancelCheck, DispatchOutput,
    JournalSink, MemSpanSource, MigratorId, MigratorRegistry, MigratorTransform, NeverCancel, PrincipalCheck,
    RecordedOutput, RecordingSink, ReplayBus, ReplayCall, ReplayCancelSource, ReplayCancelToken, ReplayCatalog,
    ReplayConfig, ReplayCursor, ReplayDispatchContext, ReplayDispatchTable, ReplayEntry, ReplayHandler,
    ReplayHandlerCtx, ReplayLimits, ReplayMigrator, ReplayPrincipal, ReplayRun, Requester, ResolvedCommand, RunError,
    ScratchCommit, ScratchSink, Span, SpanSource, StepError, StepRecord, DEFAULT_MAX_COMMANDS, DEFAULT_MAX_COMMITS,
    DEFAULT_MAX_DECISIONS_PER_STEP, DEFAULT_MAX_ERROR_MSG_BYTES, DEFAULT_MAX_EVENTS_PER_STEP,
    DEFAULT_MAX_LIMITS_PER_STEP, DEFAULT_MAX_MIGRATORS, DEFAULT_MAX_MIGRATOR_HOPS, DEFAULT_MAX_OUTPUTS_PER_STEP,
    MAX_BRANCH_BYTES, MAX_COMMANDS_CAP, MAX_DECISION_BYTES, MAX_ERROR_MSG_BYTES_CAP, MAX_MIGRATORS_CAP,
    MAX_MIGRATOR_HOPS_CAP, MAX_MIGRATOR_ID_BYTES, MAX_PER_STEP_CAP, MAX_REQUESTER_ID_BYTES, REPLAY_PRINCIPAL_ID,
};
#[cfg(feature = "store")]
pub use snapshot::store_adapter::{ActivityWarningSink, StoreLogicalAncestors, StoreSnapshotCache, StoreSnapshotTable};
pub use snapshot::{
    content_digest, select_valid, take, CacheRead, DocState, EventBody, FoldError, LogicalAncestors,
    MemLogicalAncestors, MemSnapshotCache, MemSnapshotTable, SnapshotCache, SnapshotError, SnapshotPolicy,
    SnapshotRecord, SnapshotTable, SnapshotWarning, VecWarningSink, WarningSink, ACTIVITY_WARNING_COMMAND,
    MAX_ANCESTOR_WALK, SNAPSHOT_INTERVAL,
};
pub use subst::{
    preflight, BlobSource, CommandCatalog, KernelSource, MissingItem, MissingKind, Observation, ObservationKind,
    ObservationSource, RecordedObservation, RecordedSpan, RecordedStep, StepObservations, StepPayload, Storage,
    SubstError, MAX_INLINE_BYTES, MAX_KIND_LEN, MAX_OBSERVATIONS_PER_STEP, MAX_STEPS, UNRECORDED_KIND,
};
