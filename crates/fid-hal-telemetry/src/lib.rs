//! Clean-room shop-floor telemetry adapter (**Wave 8.2**) for **MTConnect v2.x** XML
//! (Streams & Devices) and **OPC UA Part 6** (Binary Framing & PubSub JSON), feeding a
//! deterministic `D0` tamper-evident SHA-256 hash-chain replay log and `fid-pkg` Result
//! Package exporter.
//!
//! Architectural and safety properties:
//! - **Zero `unsafe`, zero panics, zero new external crates:** inherits `[lints] workspace = true`
//!   and composes `fid-xml`, `fid-io-reg`, `fid-hal-idl`, `fid-canon`, `fid-kci`, `fid-pkg`,
//!   `fid-types`, and `fid-uuid`.
//! - **Read-only passive telemetry (`SideEffect::R0`, `Determinism::D0`):** this crate never
//!   commands physical motion; closed-loop metrology consumers read strictly through
//!   [`TelemetryReplayLog::good_control_quantities`], which drops `Uncertain`, `Bad`, and
//!   `Unavailable` observations fail-closed.
//! - **XXE-free XML & C6 text isolation:** MTConnect XML runs through `fid-xml` (zero DTD,
//!   zero external entities, zero XInclude, bounded allocations), and every wire string is
//!   isolated in `UntrustedText`.

pub mod chain;
pub mod error;
pub mod mtconnect;
pub mod opcua;
pub mod time;

pub use chain::{
    ChainVerification, ChainedEntry, TelemetryExportMetadata, TelemetryPayload, TelemetryProtocol, TelemetryQuality,
    TelemetryRecord, TelemetryReplayLog, TelemetrySource, MAX_LOG_ENTRIES,
};
pub use error::TelemetryError;
pub use mtconnect::{
    decode_mtconnect_devices, decode_mtconnect_streams, normalize_mtconnect_unit, ConditionLevel, DataItemMeta,
    DerivedSiUnit, MtConnectCondition, MtConnectDevices, MtConnectEvent, MtConnectHeader, MtConnectObservation,
    MtConnectSample, MtConnectStreams, SampleReading, SampleValue, MAX_DATA_ITEMS, MAX_OBSERVATIONS,
    MAX_OBS_TEXT_BYTES, MAX_XML_ALLOC, MAX_XML_BYTES, MAX_XML_DEPTH, MAX_XML_ELEMENTS,
};
pub use opcua::{
    decode_opcua_pubsub_json, decode_opcua_telemetry_frame, encode_opcua_telemetry_frame, parse_tcp_frame, ChunkType,
    NodeId, OpcDataValue, OpcPubSubBatch, OpcStatusCode, OpcTelemetryItem, OpcTelemetryMessage, OpcVariant,
    StatusSeverity, TcpFrame, TcpMessageType, MAX_ARRAY_LEN, MAX_FRAME_BYTES, MAX_ITEMS_PER_MESSAGE, MAX_STRING_BYTES,
};
pub use time::{filetime_to_unix_ns, parse_rfc3339_ns, unix_ns_to_filetime, UNIX_EPOCH_FILETIME_TICKS};

use fid_types::{Determinism, SideEffect};

/// Determinism class of telemetry decoding, hash chaining, and replay package export.
pub const TELEMETRY_DETERMINISM: Determinism = Determinism::D0;

/// Side-effect class of passive shop-floor telemetry ingestion (read-only; zero motion).
pub const TELEMETRY_SIDE_EFFECT: SideEffect = SideEffect::R0;
