//! Deterministic `D0` replayable telemetry hash-chain log and `fid-pkg` Result Package export.
//!
//! Every decoded MTConnect observation and OPC UA `DataValue` is normalized into a
//! [`TelemetryRecord`] and appended to a [`TelemetryReplayLog`] where each entry commits
//! cryptographically to its sequence index, the previous chain digest, and the RFC 8785 JCS
//! canonical JSON of the record (`FIDTEL01`).
//!
//! Safety guarantees:
//! - [`TelemetryReplayLog::good_control_quantities`] yields ONLY validated SI
//!   [`fid_hal_idl::units::Quantity`] entries whose [`TelemetryQuality`] is
//!   [`TelemetryQuality::Good`]. `Uncertain`, `Bad`, and `Unavailable` telemetry can never
//!   leak into closed-loop thermal or axis compensation.
//! - [`TelemetryReplayLog::verify_chain`] re-derives every canonical JSON encoding from the
//!   in-memory [`TelemetryRecord`] and recomputes every SHA-256 chain link from genesis, so
//!   any single-bit mutation to any value, timestamp, quality flag, unit, or sequence fails
//!   closed with [`TelemetryError::ChainIntegrity`].
//! - [`TelemetryReplayLog::export_replay_package`] runs [`verify_chain`] before assembling a
//!   deterministic `D0` `fid-pkg` ZIP archive verifiable by `fid_pkg::reader::PackageReader`.

use std::collections::BTreeMap;

use fid_canon::{to_canonical_bytes, CValue};
use fid_hal_idl::units::{Quantity, TimeSource, Timestamp};
use fid_io_reg::UntrustedText;
use fid_kci::kci::Sha256;
use fid_pkg::{build_package, BuiltPackage, EvidenceTier, MemberInput, PackageInput, PkgPath, JSON_MEDIA_TYPE};
use fid_types::Digest;
use fid_uuid::Uuid;

use crate::error::TelemetryError;
use crate::mtconnect::{
    normalize_mtconnect_unit, ConditionLevel, DerivedSiUnit, MtConnectObservation, MtConnectStreams, SampleReading,
    SampleValue,
};
use crate::opcua::{
    NodeId, OpcPubSubBatch, OpcStatusCode, OpcTelemetryItem, OpcTelemetryMessage, OpcVariant, StatusSeverity,
};

const CHAIN_GENESIS_TAG: &[u8] = b"FIDTEL01:GENESIS:";
const CHAIN_ENTRY_TAG: &[u8] = b"FIDTEL01:ENTRY:";

/// Maximum number of entries retained in a single [`TelemetryReplayLog`].
pub const MAX_LOG_ENTRIES: usize = 131_072;

/// Source shop-floor telemetry protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TelemetryProtocol {
    MtConnect,
    OpcUaBinary,
    OpcUaPubSubJson,
}

impl TelemetryProtocol {
    /// Stable canonical wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            TelemetryProtocol::MtConnect => "mtconnect_xml",
            TelemetryProtocol::OpcUaBinary => "opcua_part6_binary",
            TelemetryProtocol::OpcUaPubSubJson => "opcua_pubsub_json",
        }
    }
}

/// Structured, delimiter-collision-free, C6-safe provenance identity of a telemetry point.
///
/// Storing structured fields rather than pre-concatenated strings guarantees single-pass C6
/// escaping (zero double-escaping) and prevents delimiter collisions (`"a/b" + "c"` vs `"a" + "b/c"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TelemetrySource {
    MtConnect { device_uuid: UntrustedText, data_item_id: UntrustedText },
    OpcUa { endpoint: UntrustedText, node_id: NodeId },
}

impl TelemetrySource {
    fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        match self {
            TelemetrySource::MtConnect { device_uuid, data_item_id } => {
                m.insert("data_item_id".to_owned(), CValue::Str(data_item_id.as_display().to_string()));
                m.insert("device_uuid".to_owned(), CValue::Str(device_uuid.as_display().to_string()));
                m.insert("kind".to_owned(), CValue::Str("mtconnect".to_owned()));
            }
            TelemetrySource::OpcUa { endpoint, node_id } => {
                m.insert("endpoint".to_owned(), CValue::Str(endpoint.as_display().to_string()));
                m.insert("kind".to_owned(), CValue::Str("opcua".to_owned()));
                m.insert("node_id".to_owned(), CValue::Str(node_id.to_canonical_string()));
            }
        }
        CValue::Obj(m)
    }
}

/// Unified metrology quality classification across MTConnect and OPC UA.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TelemetryQuality {
    /// Valid observation safe for closed-loop metrology analysis/compensation.
    Good,
    /// Degraded/warning quality; must NOT drive closed-loop machine compensation.
    Uncertain,
    /// Faulted/bad sensor reading; strictly excluded from closed-loop control.
    Bad,
    /// Explicit `UNAVAILABLE` / null reading; never coerced to zero.
    Unavailable,
}

impl TelemetryQuality {
    /// Stable canonical wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            TelemetryQuality::Good => "GOOD",
            TelemetryQuality::Uncertain => "UNCERTAIN",
            TelemetryQuality::Bad => "BAD",
            TelemetryQuality::Unavailable => "UNAVAILABLE",
        }
    }

    /// True ONLY for [`TelemetryQuality::Good`].
    pub fn is_usable_for_control(self) -> bool {
        self == TelemetryQuality::Good
    }
}

/// Canonical payload variants stored inside a [`TelemetryRecord`].
#[derive(Debug, Clone, PartialEq)]
pub enum TelemetryPayload {
    /// Validated SI base quantity (`m`, `rad`, `s`, `K`, `Pa`, `1`).
    SiQuantity(Quantity),
    /// Validated derived SI quantity (`m/s`, `rad/s`, `Hz`, `N`, `W`).
    DerivedQuantity { value: f64, unit: DerivedSiUnit },
    /// Finite scalar numeric value without declared unit metadata.
    RawNumeric { value: f64 },
    /// Textual event or unavailable marker (`C6` untrusted text).
    EventText { event_type: UntrustedText, text: UntrustedText },
    /// MTConnect alarm/condition state (`C6` untrusted text).
    Condition {
        level: ConditionLevel,
        condition_type: UntrustedText,
        native_code: Option<UntrustedText>,
        message: UntrustedText,
    },
    /// OPC UA typed scalar or 1D array value (when no SI unit mapping was applied, or when
    /// quality is non-`Good` so sentinel values from faulted sensors are preserved faithfully).
    OpcValue { status_code: OpcStatusCode, variant: Option<OpcVariant> },
}

impl TelemetryPayload {
    /// Validates numeric finiteness and array bounds before hashing or chaining.
    pub fn validate(&self) -> Result<(), TelemetryError> {
        match self {
            TelemetryPayload::SiQuantity(q) => {
                if !q.value().is_finite() {
                    return Err(TelemetryError::InvalidNumber {
                        field: "si_quantity",
                        detail: "non-finite SI quantity".to_owned(),
                    });
                }
                Ok(())
            }
            TelemetryPayload::DerivedQuantity { value, .. } => {
                if !value.is_finite() {
                    return Err(TelemetryError::InvalidNumber {
                        field: "derived_quantity",
                        detail: "non-finite derived quantity".to_owned(),
                    });
                }
                Ok(())
            }
            TelemetryPayload::RawNumeric { value } => {
                if !value.is_finite() {
                    return Err(TelemetryError::InvalidNumber {
                        field: "raw_numeric",
                        detail: "non-finite raw numeric".to_owned(),
                    });
                }
                Ok(())
            }
            TelemetryPayload::OpcValue { variant: Some(v), .. } => v.validate(),
            TelemetryPayload::OpcValue { variant: None, .. }
            | TelemetryPayload::EventText { .. }
            | TelemetryPayload::Condition { .. } => Ok(()),
        }
    }

    fn to_cvalue(&self) -> Result<CValue, TelemetryError> {
        self.validate()?;
        let mut m = BTreeMap::new();
        match self {
            TelemetryPayload::SiQuantity(q) => {
                m.insert("kind".to_owned(), CValue::Str("si_quantity".to_owned()));
                m.insert("quantity".to_owned(), q.to_value());
            }
            TelemetryPayload::DerivedQuantity { value, unit } => {
                m.insert("kind".to_owned(), CValue::Str("derived_quantity".to_owned()));
                m.insert("unit".to_owned(), CValue::Str(unit.as_str().to_owned()));
                m.insert("value".to_owned(), CValue::F64Bits(*value));
            }
            TelemetryPayload::RawNumeric { value } => {
                m.insert("kind".to_owned(), CValue::Str("raw_numeric".to_owned()));
                m.insert("value".to_owned(), CValue::F64Bits(*value));
            }
            TelemetryPayload::EventText { event_type, text } => {
                m.insert("event_type".to_owned(), CValue::Str(event_type.as_display().to_string()));
                m.insert("kind".to_owned(), CValue::Str("event_text".to_owned()));
                m.insert("text".to_owned(), CValue::Str(text.as_display().to_string()));
            }
            TelemetryPayload::Condition { level, condition_type, native_code, message } => {
                m.insert("condition_type".to_owned(), CValue::Str(condition_type.as_display().to_string()));
                m.insert("kind".to_owned(), CValue::Str("condition".to_owned()));
                m.insert("level".to_owned(), CValue::Str(level.as_str().to_owned()));
                m.insert("message".to_owned(), CValue::Str(message.as_display().to_string()));
                m.insert(
                    "native_code".to_owned(),
                    match native_code {
                        Some(nc) => CValue::Str(nc.as_display().to_string()),
                        None => CValue::Null,
                    },
                );
            }
            TelemetryPayload::OpcValue { status_code, variant } => {
                m.insert("kind".to_owned(), CValue::Str("opc_value".to_owned()));
                m.insert("status_code".to_owned(), CValue::U64(u64::from(status_code.0)));
                m.insert("status_severity".to_owned(), CValue::Str(status_code.severity().as_str().to_owned()));
                m.insert("variant".to_owned(), variant_to_cvalue(variant.as_ref()));
            }
        }
        Ok(CValue::Obj(m))
    }
}

fn variant_to_cvalue(v: Option<&OpcVariant>) -> CValue {
    let Some(var) = v else {
        return CValue::Null;
    };
    let mut m = BTreeMap::new();
    match var {
        OpcVariant::Null => {
            m.insert("type".to_owned(), CValue::Str("Null".to_owned()));
        }
        OpcVariant::Boolean(b) => {
            m.insert("type".to_owned(), CValue::Str("Boolean".to_owned()));
            m.insert("v".to_owned(), CValue::Bool(*b));
        }
        OpcVariant::Int32(x) => {
            m.insert("type".to_owned(), CValue::Str("Int32".to_owned()));
            m.insert("v".to_owned(), CValue::I64(i64::from(*x)));
        }
        OpcVariant::UInt32(x) => {
            m.insert("type".to_owned(), CValue::Str("UInt32".to_owned()));
            m.insert("v".to_owned(), CValue::U64(u64::from(*x)));
        }
        OpcVariant::Int64(x) => {
            m.insert("type".to_owned(), CValue::Str("Int64".to_owned()));
            m.insert("v".to_owned(), CValue::I64(*x));
        }
        OpcVariant::UInt64(x) => {
            m.insert("type".to_owned(), CValue::Str("UInt64".to_owned()));
            m.insert("v".to_owned(), CValue::U64(*x));
        }
        OpcVariant::Float(x) => {
            m.insert("type".to_owned(), CValue::Str("Float".to_owned()));
            m.insert("v".to_owned(), CValue::F64Bits(f64::from(*x)));
        }
        OpcVariant::Double(x) => {
            m.insert("type".to_owned(), CValue::Str("Double".to_owned()));
            m.insert("v".to_owned(), CValue::F64Bits(*x));
        }
        OpcVariant::String(opt) => {
            m.insert("type".to_owned(), CValue::Str("String".to_owned()));
            m.insert(
                "v".to_owned(),
                match opt {
                    Some(t) => CValue::Str(t.as_display().to_string()),
                    None => CValue::Null,
                },
            );
        }
        OpcVariant::Int32Array(vals) => {
            m.insert("type".to_owned(), CValue::Str("Int32Array".to_owned()));
            m.insert("v".to_owned(), CValue::Arr(vals.iter().map(|&x| CValue::I64(i64::from(x))).collect()));
        }
        OpcVariant::DoubleArray(vals) => {
            m.insert("type".to_owned(), CValue::Str("DoubleArray".to_owned()));
            m.insert("v".to_owned(), CValue::Arr(vals.iter().map(|&x| CValue::F64Bits(x)).collect()));
        }
    }
    CValue::Obj(m)
}

/// One normalized, timestamped, provenance-tagged shop-floor telemetry observation.
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryRecord {
    pub protocol: TelemetryProtocol,
    pub source: TelemetrySource,
    pub sequence: u64,
    pub timestamp: Timestamp,
    pub time_source: TimeSource,
    pub quality: TelemetryQuality,
    pub payload: TelemetryPayload,
}

impl TelemetryRecord {
    /// Converts this record into a deterministic RFC 8785 JCS [`CValue`] with bit-exact
    /// `f64` encoding and single-pass `C6`-escaped display text.
    pub fn to_cvalue(&self) -> Result<CValue, TelemetryError> {
        let mut m = BTreeMap::new();
        m.insert("payload".to_owned(), self.payload.to_cvalue()?);
        m.insert("protocol".to_owned(), CValue::Str(self.protocol.as_str().to_owned()));
        m.insert("quality".to_owned(), CValue::Str(self.quality.as_str().to_owned()));
        m.insert("sequence".to_owned(), CValue::U64(self.sequence));
        m.insert("source".to_owned(), self.source.to_cvalue());
        m.insert("time_source".to_owned(), self.time_source.to_value());
        m.insert("timestamp".to_owned(), self.timestamp.to_value());
        Ok(CValue::Obj(m))
    }

    /// Serializes this record to RFC 8785 canonical JSON bytes.
    pub fn to_canonical_json(&self) -> Result<Vec<u8>, TelemetryError> {
        let cv = self.to_cvalue()?;
        to_canonical_bytes(&cv)
            .map_err(|e| TelemetryError::JsonError { code: e.code(), detail: format!("record encode: {e}") })
    }
}

/// One hash-chained entry inside a [`TelemetryReplayLog`].
#[derive(Debug, Clone, PartialEq)]
pub struct ChainedEntry {
    pub index: u64,
    pub prev_digest: Digest,
    pub record: TelemetryRecord,
    pub canonical_record_json: Vec<u8>,
    pub entry_digest: Digest,
}

/// Result summary of [`TelemetryReplayLog::verify_chain`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainVerification {
    pub entry_count: usize,
    pub genesis_digest: Digest,
    pub head_digest: Digest,
}

/// Caller metadata for [`TelemetryReplayLog::export_replay_package`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryExportMetadata {
    pub created_by: String,
    pub profile_digest: Digest,
    pub kernel_manifest_digest: Digest,
}

/// Deterministic `D0` tamper-evident SHA-256 hash-chained replay log for shop-floor telemetry.
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryReplayLog {
    cell_id: Uuid,
    session_id: Uuid,
    genesis_digest: Digest,
    head_digest: Digest,
    last_host_ns: Option<i64>,
    entries: Vec<ChainedEntry>,
}

impl TelemetryReplayLog {
    /// Creates an empty replay log anchored to `(cell_id, session_id)`.
    pub fn new(cell_id: Uuid, session_id: Uuid) -> Self {
        let genesis_digest = compute_genesis_digest(cell_id, session_id);
        Self {
            cell_id,
            session_id,
            genesis_digest,
            head_digest: genesis_digest,
            last_host_ns: None,
            entries: Vec::new(),
        }
    }

    /// Workcell UUID.
    pub fn cell_id(&self) -> Uuid {
        self.cell_id
    }

    /// Session UUID.
    pub fn session_id(&self) -> Uuid {
        self.session_id
    }

    /// Genesis chain anchor digest (`FIDTEL01:GENESIS:`).
    pub fn genesis_digest(&self) -> Digest {
        self.genesis_digest
    }

    /// Current head digest (equals `genesis_digest()` when empty).
    pub fn head_digest(&self) -> Digest {
        self.head_digest
    }

    /// Immutable view of all chained telemetry entries.
    pub fn entries(&self) -> &[ChainedEntry] {
        &self.entries
    }

    /// Mutable access solely for tamper-detection tests (never call in production code).
    #[doc(hidden)]
    pub fn entries_mut_for_tamper_test(&mut self) -> &mut [ChainedEntry] {
        &mut self.entries
    }

    /// Appends a single validated [`TelemetryRecord`] to the SHA-256 hash chain.
    ///
    /// Rejects non-finite payloads, host-clock regression (`timestamp.t_host < prev_t_host`),
    /// and capacity overflow (`> MAX_LOG_ENTRIES`).
    pub fn append(&mut self, record: TelemetryRecord) -> Result<Digest, TelemetryError> {
        if self.entries.len() >= MAX_LOG_ENTRIES {
            return Err(TelemetryError::BudgetExceeded { reason: "telemetry_log_entries" });
        }
        record.payload.validate()?;
        if let Some(prev_ns) = self.last_host_ns {
            if record.timestamp.t_host < prev_ns {
                return Err(TelemetryError::ClockRegression { prev_ns, got_ns: record.timestamp.t_host });
            }
        }
        let index = self.entries.len() as u64;
        let prev_digest = self.head_digest;
        let canonical_record_json = record.to_canonical_json()?;
        let entry_digest = compute_entry_digest(index, prev_digest, &canonical_record_json);
        self.last_host_ns = Some(record.timestamp.t_host);
        self.head_digest = entry_digest;
        self.entries.push(ChainedEntry { index, prev_digest, record, canonical_record_json, entry_digest });
        Ok(entry_digest)
    }

    /// Ingests all observations from a decoded [`MtConnectStreams`] response atomically:
    /// validates and converts every record before mutating the hash chain.
    pub fn ingest_mtconnect_streams(
        &mut self,
        streams: &MtConnectStreams,
        host_receive_ns: i64,
        time_source: TimeSource,
    ) -> Result<usize, TelemetryError> {
        let mut staged = Vec::with_capacity(streams.observations.len());
        for obs in &streams.observations {
            staged.push(mtconnect_obs_to_record(obs, host_receive_ns, time_source));
        }
        self.append_batch(staged)
    }

    /// Ingests all items from a decoded OPC UA Part 6 binary [`OpcTelemetryMessage`] atomically.
    pub fn ingest_opcua_message(
        &mut self,
        msg: &OpcTelemetryMessage,
        endpoint_label: &str,
        host_receive_ns: i64,
        time_source: TimeSource,
    ) -> Result<usize, TelemetryError> {
        let ep = UntrustedText::new(endpoint_label);
        let mut staged = Vec::with_capacity(msg.items.len());
        for item in &msg.items {
            staged.push(opcua_item_to_record(
                TelemetryProtocol::OpcUaBinary,
                &ep,
                u64::from(msg.sequence_number),
                item,
                host_receive_ns,
                time_source,
            )?);
        }
        self.append_batch(staged)
    }

    /// Ingests all items from a decoded [`OpcPubSubBatch`] atomically, normalizing any
    /// declared `unit_hint` via [`normalize_mtconnect_unit`] (failing closed on unknown units).
    pub fn ingest_opcua_pubsub(
        &mut self,
        batch: &OpcPubSubBatch,
        host_receive_ns: i64,
        time_source: TimeSource,
    ) -> Result<usize, TelemetryError> {
        let mut staged = Vec::with_capacity(batch.items.len());
        for item in &batch.items {
            staged.push(opcua_item_to_record(
                TelemetryProtocol::OpcUaPubSubJson,
                &batch.publisher_id,
                batch.sequence,
                item,
                host_receive_ns,
                time_source,
            )?);
        }
        self.append_batch(staged)
    }

    fn append_batch(&mut self, staged: Vec<TelemetryRecord>) -> Result<usize, TelemetryError> {
        if self.entries.len().saturating_add(staged.len()) > MAX_LOG_ENTRIES {
            return Err(TelemetryError::BudgetExceeded { reason: "telemetry_log_entries" });
        }
        // Pre-validate every record and host timestamp so a batch error leaves the log untouched.
        let mut check_host = self.last_host_ns;
        for rec in &staged {
            rec.payload.validate()?;
            if let Some(prev) = check_host {
                if rec.timestamp.t_host < prev {
                    return Err(TelemetryError::ClockRegression { prev_ns: prev, got_ns: rec.timestamp.t_host });
                }
            }
            check_host = Some(rec.timestamp.t_host);
        }
        let count = staged.len();
        for rec in staged {
            let _ = self.append(rec)?;
        }
        Ok(count)
    }

    /// Re-verifies the entire hash chain from `genesis_digest` to `head_digest`, re-encoding
    /// every `TelemetryRecord` to canonical JSON to detect any in-memory or serialized tampering.
    pub fn verify_chain(&self) -> Result<ChainVerification, TelemetryError> {
        let expected_genesis = compute_genesis_digest(self.cell_id, self.session_id);
        if self.genesis_digest != expected_genesis {
            return Err(TelemetryError::ChainIntegrity { index: 0, reason: "genesis_digest_mismatch" });
        }
        let mut prev = expected_genesis;
        let mut prev_host: Option<i64> = None;
        for (idx, entry) in self.entries.iter().enumerate() {
            if entry.index != idx as u64 {
                return Err(TelemetryError::ChainIntegrity { index: idx, reason: "index_mismatch" });
            }
            if entry.prev_digest != prev {
                return Err(TelemetryError::ChainIntegrity { index: idx, reason: "prev_digest_mismatch" });
            }
            if let Some(p_ns) = prev_host {
                if entry.record.timestamp.t_host < p_ns {
                    return Err(TelemetryError::ChainIntegrity { index: idx, reason: "host_clock_regression" });
                }
            }
            prev_host = Some(entry.record.timestamp.t_host);
            let recomputed_json = entry
                .record
                .to_canonical_json()
                .map_err(|_| TelemetryError::ChainIntegrity { index: idx, reason: "record_reencode_failed" })?;
            if recomputed_json != entry.canonical_record_json {
                return Err(TelemetryError::ChainIntegrity { index: idx, reason: "canonical_json_tampered" });
            }
            let recomputed_digest = compute_entry_digest(entry.index, prev, &recomputed_json);
            if recomputed_digest != entry.entry_digest {
                return Err(TelemetryError::ChainIntegrity { index: idx, reason: "entry_digest_mismatch" });
            }
            prev = recomputed_digest;
        }
        if self.head_digest != prev {
            return Err(TelemetryError::ChainIntegrity { index: self.entries.len(), reason: "head_digest_mismatch" });
        }
        Ok(ChainVerification {
            entry_count: self.entries.len(),
            genesis_digest: self.genesis_digest,
            head_digest: self.head_digest,
        })
    }

    /// Closed-loop metrology safety filter: returns ONLY `(index, &TelemetrySource, Quantity)`
    /// for entries with [`TelemetryQuality::Good`] and a validated SI base [`Quantity`].
    ///
    /// `Uncertain`, `Bad`, `Unavailable`, and un-typed raw numeric entries are strictly excluded.
    pub fn good_control_quantities(&self) -> Vec<(u64, &TelemetrySource, Quantity)> {
        let mut out = Vec::new();
        for entry in &self.entries {
            if entry.record.quality.is_usable_for_control() {
                if let TelemetryPayload::SiQuantity(q) = entry.record.payload {
                    out.push((entry.index, &entry.record.source, q));
                }
            }
        }
        out
    }

    /// Exports the verified telemetry hash chain and summary into a deterministic `D0`
    /// `fid-pkg` Result Package (`EvidenceTier::Results`), verifiable by
    /// `fid_pkg::reader::PackageReader`.
    ///
    /// Fails closed if [`verify_chain`] detects any integrity violation.
    pub fn export_replay_package(&self, meta: &TelemetryExportMetadata) -> Result<BuiltPackage, TelemetryError> {
        let verified = self.verify_chain()?;

        let mut chain_entries = Vec::with_capacity(self.entries.len());
        let mut good_count: u64 = 0;
        let mut uncertain_count: u64 = 0;
        let mut bad_count: u64 = 0;
        let mut unavailable_count: u64 = 0;
        let mut mtconnect_count: u64 = 0;
        let mut opcua_count: u64 = 0;

        for e in &self.entries {
            match e.record.quality {
                TelemetryQuality::Good => good_count += 1,
                TelemetryQuality::Uncertain => uncertain_count += 1,
                TelemetryQuality::Bad => bad_count += 1,
                TelemetryQuality::Unavailable => unavailable_count += 1,
            }
            match e.record.protocol {
                TelemetryProtocol::MtConnect => mtconnect_count += 1,
                TelemetryProtocol::OpcUaBinary | TelemetryProtocol::OpcUaPubSubJson => opcua_count += 1,
            }
            let mut obj = BTreeMap::new();
            obj.insert("entry_digest".to_owned(), CValue::Str(e.entry_digest.as_str().to_owned()));
            obj.insert("index".to_owned(), CValue::U64(e.index));
            obj.insert("prev_digest".to_owned(), CValue::Str(e.prev_digest.as_str().to_owned()));
            obj.insert("record".to_owned(), e.record.to_cvalue()?);
            chain_entries.push(CValue::Obj(obj));
        }

        let mut chain_doc = BTreeMap::new();
        chain_doc.insert("cell_id".to_owned(), CValue::Str(self.cell_id.to_string()));
        chain_doc.insert("entries".to_owned(), CValue::Arr(chain_entries));
        chain_doc.insert("genesis_digest".to_owned(), CValue::Str(verified.genesis_digest.as_str().to_owned()));
        chain_doc.insert("head_digest".to_owned(), CValue::Str(verified.head_digest.as_str().to_owned()));
        chain_doc.insert("schema".to_owned(), CValue::Str("fid.hal-telemetry-chain/1".to_owned()));
        chain_doc.insert("session_id".to_owned(), CValue::Str(self.session_id.to_string()));
        let chain_bytes = to_canonical_bytes(&CValue::Obj(chain_doc))
            .map_err(|e| TelemetryError::PackageError { detail: format!("chain json: {e}") })?;

        let mut summary_doc = BTreeMap::new();
        summary_doc.insert("bad_count".to_owned(), CValue::U64(bad_count));
        summary_doc.insert("cell_id".to_owned(), CValue::Str(self.cell_id.to_string()));
        summary_doc.insert("entry_count".to_owned(), CValue::U64(verified.entry_count as u64));
        summary_doc.insert("genesis_digest".to_owned(), CValue::Str(verified.genesis_digest.as_str().to_owned()));
        summary_doc.insert("good_count".to_owned(), CValue::U64(good_count));
        summary_doc.insert("head_digest".to_owned(), CValue::Str(verified.head_digest.as_str().to_owned()));
        summary_doc.insert("mtconnect_count".to_owned(), CValue::U64(mtconnect_count));
        summary_doc.insert("opcua_count".to_owned(), CValue::U64(opcua_count));
        summary_doc.insert("schema".to_owned(), CValue::Str("fid.hal-telemetry-summary/1".to_owned()));
        summary_doc.insert("session_id".to_owned(), CValue::Str(self.session_id.to_string()));
        summary_doc.insert("unavailable_count".to_owned(), CValue::U64(unavailable_count));
        summary_doc.insert("uncertain_count".to_owned(), CValue::U64(uncertain_count));
        let summary_bytes = to_canonical_bytes(&CValue::Obj(summary_doc))
            .map_err(|e| TelemetryError::PackageError { detail: format!("summary json: {e}") })?;

        let mk_path = |p: &str| {
            PkgPath::parse(p).map_err(|e| TelemetryError::PackageError { detail: format!("PkgPath {p}: {e}") })
        };

        let input = PackageInput {
            created_by: meta.created_by.clone(),
            evidence_tier: EvidenceTier::Results,
            profile_digest: meta.profile_digest,
            kernel_manifest_digest: meta.kernel_manifest_digest,
            result_count: verified.entry_count as u64,
            members: vec![
                MemberInput {
                    path: mk_path("journal/telemetry-chain.json")?,
                    media_type: JSON_MEDIA_TYPE.to_owned(),
                    body: chain_bytes,
                },
                MemberInput {
                    path: mk_path("results/telemetry-summary.json")?,
                    media_type: JSON_MEDIA_TYPE.to_owned(),
                    body: summary_bytes,
                },
            ],
        };
        build_package(&input).map_err(|e| TelemetryError::PackageError { detail: format!("build_package: {e}") })
    }
}

fn compute_genesis_digest(cell_id: Uuid, session_id: Uuid) -> Digest {
    let mut h = Sha256::new();
    h.update(CHAIN_GENESIS_TAG);
    h.update(cell_id.as_bytes());
    h.update(session_id.as_bytes());
    Digest::from_bytes(h.finish())
}

fn compute_entry_digest(index: u64, prev_digest: Digest, canonical_record_json: &[u8]) -> Digest {
    let mut h = Sha256::new();
    h.update(CHAIN_ENTRY_TAG);
    h.update(&index.to_be_bytes());
    h.update(&prev_digest.to_bytes());
    h.update(&(canonical_record_json.len() as u64).to_be_bytes());
    h.update(canonical_record_json);
    Digest::from_bytes(h.finish())
}

fn mtconnect_obs_to_record(
    obs: &MtConnectObservation,
    host_receive_ns: i64,
    time_source: TimeSource,
) -> TelemetryRecord {
    match obs {
        MtConnectObservation::Sample(s) => {
            let source =
                TelemetrySource::MtConnect { device_uuid: s.device_uuid.clone(), data_item_id: s.data_item_id.clone() };
            let (quality, payload) = match s.reading {
                SampleReading::Unavailable => (
                    TelemetryQuality::Unavailable,
                    TelemetryPayload::EventText {
                        event_type: s.sample_type.clone(),
                        text: UntrustedText::new("UNAVAILABLE"),
                    },
                ),
                SampleReading::Value(SampleValue::Si(q)) => (TelemetryQuality::Good, TelemetryPayload::SiQuantity(q)),
                SampleReading::Value(SampleValue::Derived { value, unit }) => {
                    (TelemetryQuality::Good, TelemetryPayload::DerivedQuantity { value, unit })
                }
                SampleReading::Value(SampleValue::Raw { value }) => {
                    (TelemetryQuality::Good, TelemetryPayload::RawNumeric { value })
                }
            };
            TelemetryRecord {
                protocol: TelemetryProtocol::MtConnect,
                source,
                sequence: s.sequence,
                timestamp: Timestamp { t_dev: Some(s.timestamp_ns), t_host: host_receive_ns },
                time_source,
                quality,
                payload,
            }
        }
        MtConnectObservation::Event(e) => {
            let source =
                TelemetrySource::MtConnect { device_uuid: e.device_uuid.clone(), data_item_id: e.data_item_id.clone() };
            let quality = if e.unavailable { TelemetryQuality::Unavailable } else { TelemetryQuality::Good };
            TelemetryRecord {
                protocol: TelemetryProtocol::MtConnect,
                source,
                sequence: e.sequence,
                timestamp: Timestamp { t_dev: Some(e.timestamp_ns), t_host: host_receive_ns },
                time_source,
                quality,
                payload: TelemetryPayload::EventText { event_type: e.event_type.clone(), text: e.value.clone() },
            }
        }
        MtConnectObservation::Condition(c) => {
            let source =
                TelemetrySource::MtConnect { device_uuid: c.device_uuid.clone(), data_item_id: c.data_item_id.clone() };
            let quality = match c.level {
                ConditionLevel::Normal => TelemetryQuality::Good,
                ConditionLevel::Warning => TelemetryQuality::Uncertain,
                ConditionLevel::Fault => TelemetryQuality::Bad,
                ConditionLevel::Unavailable => TelemetryQuality::Unavailable,
            };
            TelemetryRecord {
                protocol: TelemetryProtocol::MtConnect,
                source,
                sequence: c.sequence,
                timestamp: Timestamp { t_dev: Some(c.timestamp_ns), t_host: host_receive_ns },
                time_source,
                quality,
                payload: TelemetryPayload::Condition {
                    level: c.level,
                    condition_type: c.condition_type.clone(),
                    native_code: c.native_code.clone(),
                    message: c.message.clone(),
                },
            }
        }
    }
}

fn opcua_item_to_record(
    protocol: TelemetryProtocol,
    endpoint: &UntrustedText,
    sequence: u64,
    item: &OpcTelemetryItem,
    host_receive_ns: i64,
    time_source: TimeSource,
) -> Result<TelemetryRecord, TelemetryError> {
    let source = TelemetrySource::OpcUa { endpoint: endpoint.clone(), node_id: item.node_id.clone() };
    let dv = &item.data_value;
    let severity = dv.status_code.severity();
    let quality = match severity {
        StatusSeverity::Good => {
            if dv.value.is_none() || matches!(dv.value, Some(OpcVariant::Null)) {
                TelemetryQuality::Unavailable
            } else {
                TelemetryQuality::Good
            }
        }
        StatusSeverity::Uncertain => TelemetryQuality::Uncertain,
        StatusSeverity::Bad => TelemetryQuality::Bad,
    };

    let payload = if let Some(ref unit_name) = item.unit_hint {
        // Always validate the declared unit name upfront, even on non-Good quality items.
        let _ = normalize_mtconnect_unit(0.0, unit_name)?;
        if quality == TelemetryQuality::Good {
            match &dv.value {
                Some(OpcVariant::Double(v)) => match normalize_mtconnect_unit(*v, unit_name)? {
                    SampleValue::Si(q) => TelemetryPayload::SiQuantity(q),
                    SampleValue::Derived { value, unit } => TelemetryPayload::DerivedQuantity { value, unit },
                    SampleValue::Raw { value } => TelemetryPayload::RawNumeric { value },
                },
                Some(OpcVariant::Float(v)) => match normalize_mtconnect_unit(f64::from(*v), unit_name)? {
                    SampleValue::Si(q) => TelemetryPayload::SiQuantity(q),
                    SampleValue::Derived { value, unit } => TelemetryPayload::DerivedQuantity { value, unit },
                    SampleValue::Raw { value } => TelemetryPayload::RawNumeric { value },
                },
                _ => TelemetryPayload::OpcValue { status_code: dv.status_code, variant: dv.value.clone() },
            }
        } else {
            // Preserve raw faulted/uncertain sensor sentinels (e.g., -999 C with BadSensorFailure)
            // in the audit trail while good_control_quantities() blocks them from control.
            TelemetryPayload::OpcValue { status_code: dv.status_code, variant: dv.value.clone() }
        }
    } else {
        TelemetryPayload::OpcValue { status_code: dv.status_code, variant: dv.value.clone() }
    };

    let t_dev = if let Some(src_ns) = dv.source_timestamp_ns {
        let extra_ns = i64::from(dv.source_picoseconds.unwrap_or(0) / 100);
        Some(src_ns.checked_add(extra_ns).ok_or_else(|| TelemetryError::InvalidTimestamp {
            detail: "source timestamp + picoseconds overflow".to_owned(),
        })?)
    } else if let Some(srv_ns) = dv.server_timestamp_ns {
        let extra_ns = i64::from(dv.server_picoseconds.unwrap_or(0) / 100);
        Some(srv_ns.checked_add(extra_ns).ok_or_else(|| TelemetryError::InvalidTimestamp {
            detail: "server timestamp + picoseconds overflow".to_owned(),
        })?)
    } else {
        None
    };
    Ok(TelemetryRecord {
        protocol,
        source,
        sequence,
        timestamp: Timestamp { t_dev, t_host: host_receive_ns },
        time_source,
        quality,
        payload,
    })
}
