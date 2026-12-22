//! The command bus of Metrology Maven: every surface invokes commands through it
//! (CONSTITUTION C3). Modules land one spec leaf at a time; see `spec/core/bus/`.

pub mod error;
pub mod handler;
pub mod observe;
pub mod pipeline;
pub mod policy;
pub mod port;
pub mod principal;
pub mod recorded_run;
pub mod route;
pub mod sub_runs;
mod unicode16;
pub mod unit;
pub mod validate;

/// Short alias for [`error`].
pub use self::error as err;

pub use error::{
    bus_error_schema, bus_errors_digest, bus_errors_json, catalog_value, check_compatible, current_catalog,
    parse_catalog, BusError, Catalog, CatalogError, Code, Detail, Removal, Untrusted, MAX_DETAIL_CHARS, SCHEMA_VERSION,
    TRUNCATION_MARKER,
};
pub use handler::{
    canonical_len, effects_check, run_handler, CancelSource, CancelToken, CheckedEvents, EntityId, EntityRef, Event,
    EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, PreparedFile, SettingKey,
    StagedTempFile, StateView, ValidParams, MAX_EVENTS, MAX_EVENT_BODY_BYTES,
};
pub use observe::CallRecord;
pub use pipeline::{
    append_outcome, journal_error, AppendFailure, AppendOutcome, Bus, BusEnv, BusJobClass, BusJobOpts, BusParts, Call,
    CommandResult, CommitHook, CommitRecord, EgressConfig, ExecuteExtras, HandshakeHostsSource, Invocation, JobCommit,
    JobMeta, JobScheduler, JobWork, JobWorkOutput, RecordJournal, Router, Stage, StageProbe, StagedFold,
    StateSnapshotProvider, SubmittedJob, SystemCall, Watch,
};
pub use policy::class::{
    authorise_cancel, authorise_class, class_rule, policy_matrix_json, policy_matrix_value, ClassRule,
};
pub use policy::egress::{
    permits_network, ApprovalDialog, Cleared, Destination, DestinationId, DestinationKind, Destinations,
    DestinationsError, DestinationsSource, EgressApproval, EgressDecision, EgressPrompt, EgressSender, HandshakePermit,
    HostEndpoint, HostIp, HttpMethod, HttpsUrl, MachineDestinations, NetPermit, NetworkRootTransport, Outcome,
    OwnedTransports, PermitScope, ResponseLimit, SendOutcome, SendParams, Sent, Transport, Transports,
    EMPTY_ARTIFACT_DIGEST, MAX_HANDSHAKE_ENDPOINTS, MAX_HANDSHAKE_READ_BYTES, MAX_HANDSHAKE_TIMEOUT,
    MAX_HANDSHAKE_WRITE_BYTES, MAX_RESPONSE_B64_CHARS, MAX_RESPONSE_BYTES,
};
pub use policy::projection::{
    authorise, authorise_projection, list_requests, Approval, Authorised, Decision, Filing, Projected, RejectHandler,
    RequestBook, RequestId, RequestRecord, RequestState, WithdrawHandler,
};
pub use port::{
    channel_kind, to_api_error, CallParts, JournalId, LocalBus, LocalPort, SessionHost, UpgradeJournal,
    NO_PRESENCE_PROVIDER, OTHER_JOURNAL,
};
pub use principal::{
    Channel, ChannelKind, ClientId, ConfirmMethod, ConfirmedUpgrade, HumanPresence, IdError, Identity, JournalAppend,
    OsUser, PendingUpgrade, PresenceOutcome, Principal, PrincipalId, PrincipalKind, PrincipalRef, SelfAsserted,
    SessionId, SessionKey, SessionTable, UpgradeClock, UpgradeContext, UpgradeGrant, UpgradeRequest, BLANK_CHARS,
    DEFAULT_IGNORABLE_RANGES, FORMAT_RANGES, MAX_ID_BYTES, MAX_SELF_ASSERTED_CHARS, MAX_UPGRADED_SESSIONS,
    PRIVATE_USE_RANGES, UNASSIGNED_RANGES, UPGRADE_DEADLINE,
};
pub use route::{
    args_digest, branch_session_id, check_expected_head, next_agent_branch_number, reduce_client_name,
    validate_idempotency_key, BranchHook, BranchLocks, BranchState, BranchTicket, HeadConflict, IdempotencyDecision,
    RouteTarget, SessionHandle, SessionRouter, MAX_CLIENT_BYTES, MAX_IDEMPOTENCY_KEY_BYTES,
};
pub use unit::{
    algorithm_id, normalise, normalise_value, AuthoredLiteral, DecimalString, Normalised, UnitSymbol, ALGORITHM,
    MAX_EXPONENT, MAX_LITERAL_BYTES, MAX_SIG_DIGITS, MIN_EXPONENT,
};
pub use validate::{
    check_preconditions, is_replay_engine, resolve, validate_params, validate_params_json, CommandTable, Deprecation,
    JsonPointer, NoRoots, NormalisedParam, Resolved, TableCache, TableError, Validated, ValidationError,
    MAX_PARAMS_BYTES, MAX_PARAMS_DEPTH, MAX_PARAMS_ELEMENTS, REPLAY_PRINCIPAL_ID,
};
