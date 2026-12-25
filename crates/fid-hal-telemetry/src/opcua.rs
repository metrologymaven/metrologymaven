//! Clean-room OPC UA Part 6 Binary Framing & Structured Telemetry Decoder + PubSub JSON Adapter.
//!
//! Security and metrology invariants:
//! - Zero `unsafe`, zero raw slice indexing: every binary read goes through checked [`BinReader`]
//!   bounds checks.
//! - Rejects oversized frames (`> MAX_FRAME_BYTES`), unknown message/chunk types, unknown
//!   `NodeId`/`Variant`/`DataValue` encoding bits, truncated payloads, trailing garbage bytes,
//!   and any non-finite (`NaN`/`Inf`) `Float`/`Double` scalar or array element.
//! - Classifies every OPC UA `StatusCode` top-2-bit severity (`Good` / `Uncertain` / `Bad`),
//!   explicitly marking reserved `0b11` as `Bad` (fail-closed) and gating closed-loop control
//!   on `StatusCode::is_usable_for_control()` (`Good` only).
//! - Converts OPC UA Part 6 `DateTime` (Windows FILETIME 100-ns ticks since 1601-01-01) via
//!   exact checked `i128` arithmetic ([`crate::time::filetime_to_unix_ns`]).
//! - Wraps all string `NodeId`s, string `Variant` values, and JSON publisher strings in
//!   [`UntrustedText`] (`CONSTITUTION C6`).

use fid_canon::{parse_with_budget, CValue};
use fid_io_reg::UntrustedText;

use crate::error::{sanitize_detail, TelemetryError};
use crate::time::{filetime_to_unix_ns, parse_rfc3339_ns, unix_ns_to_filetime};

/// Maximum accepted OPC UA TCP frame or PubSub JSON payload size (1 MiB).
pub const MAX_FRAME_BYTES: usize = 1_048_576;
/// Maximum accepted byte length for an OPC UA `String` or `ByteString`.
pub const MAX_STRING_BYTES: usize = 4_096;
/// Maximum accepted element count for a 1D `Variant` array.
pub const MAX_ARRAY_LEN: usize = 4_096;
/// Maximum accepted `(NodeId, DataValue)` items per telemetry publish message.
pub const MAX_ITEMS_PER_MESSAGE: usize = 4_096;
/// Maximum JSON AST elements accepted in `fid.opcua-telemetry/1` PubSub payloads.
const MAX_PUBSUB_JSON_ELEMENTS: usize = 65_536;

/// OPC UA TCP transport message type (Part 6 §7.1.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TcpMessageType {
    Hel,
    Ack,
    Err,
    Opn,
    Clo,
    Msg,
}

impl TcpMessageType {
    /// 3-byte ASCII wire code.
    pub fn as_bytes(self) -> &'static [u8; 3] {
        match self {
            TcpMessageType::Hel => b"HEL",
            TcpMessageType::Ack => b"ACK",
            TcpMessageType::Err => b"ERR",
            TcpMessageType::Opn => b"OPN",
            TcpMessageType::Clo => b"CLO",
            TcpMessageType::Msg => b"MSG",
        }
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        match bytes {
            b"HEL" => Some(TcpMessageType::Hel),
            b"ACK" => Some(TcpMessageType::Ack),
            b"ERR" => Some(TcpMessageType::Err),
            b"OPN" => Some(TcpMessageType::Opn),
            b"CLO" => Some(TcpMessageType::Clo),
            b"MSG" => Some(TcpMessageType::Msg),
            _ => None,
        }
    }
}

/// OPC UA TCP chunk flag (Part 6 §7.1.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChunkType {
    /// Final chunk (`'F'`).
    Final,
    /// Intermediate chunk (`'C'`).
    Intermediate,
    /// Abort chunk (`'A'`).
    Abort,
}

impl ChunkType {
    /// Single ASCII byte wire flag.
    pub fn as_byte(self) -> u8 {
        match self {
            ChunkType::Final => b'F',
            ChunkType::Intermediate => b'C',
            ChunkType::Abort => b'A',
        }
    }

    fn parse(b: u8) -> Option<Self> {
        match b {
            b'F' => Some(ChunkType::Final),
            b'C' => Some(ChunkType::Intermediate),
            b'A' => Some(ChunkType::Abort),
            _ => None,
        }
    }
}

/// Decoded 8-byte OPC UA TCP frame header + borrowed body slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpFrame<'a> {
    pub message_type: TcpMessageType,
    pub chunk_type: ChunkType,
    pub message_size: u32,
    pub body: &'a [u8],
}

/// Parses a single complete OPC UA TCP transport frame (`HEL`/`ACK`/`ERR`/`OPN`/`CLO`/`MSG`).
///
/// Fails closed if `bytes.len() < 8`, `message_size < 8`, `message_size > MAX_FRAME_BYTES`,
/// `bytes.len() != message_size`, or if the message/chunk code is invalid.
pub fn parse_tcp_frame(bytes: &[u8]) -> Result<TcpFrame<'_>, TelemetryError> {
    if bytes.len() < 8 {
        return Err(TelemetryError::TruncatedFrame { expected: 8, actual: bytes.len() });
    }
    let mt_slice = bytes.get(0..3).ok_or(TelemetryError::TruncatedFrame { expected: 8, actual: bytes.len() })?;
    let message_type = TcpMessageType::parse(mt_slice)
        .ok_or(TelemetryError::InvalidWireEncoding { reason: "unknown_tcp_message_type", offset: 0 })?;
    let chunk_byte = *bytes.get(3).ok_or(TelemetryError::TruncatedFrame { expected: 8, actual: bytes.len() })?;
    let chunk_type = ChunkType::parse(chunk_byte)
        .ok_or(TelemetryError::InvalidWireEncoding { reason: "unknown_chunk_type", offset: 3 })?;
    let size_slice = bytes.get(4..8).ok_or(TelemetryError::TruncatedFrame { expected: 8, actual: bytes.len() })?;
    let size_arr: [u8; 4] =
        size_slice.try_into().map_err(|_| TelemetryError::TruncatedFrame { expected: 8, actual: bytes.len() })?;
    let message_size = u32::from_le_bytes(size_arr);
    let size_usize = message_size as usize;
    if size_usize < 8 {
        return Err(TelemetryError::InvalidWireEncoding { reason: "frame_size_lt_header", offset: 4 });
    }
    if size_usize > MAX_FRAME_BYTES {
        return Err(TelemetryError::BudgetExceeded { reason: "opcua_frame_size" });
    }
    if bytes.len() < size_usize {
        return Err(TelemetryError::TruncatedFrame { expected: size_usize, actual: bytes.len() });
    }
    if bytes.len() > size_usize {
        return Err(TelemetryError::InvalidWireEncoding { reason: "trailing_frame_bytes", offset: size_usize });
    }
    let body =
        bytes.get(8..size_usize).ok_or(TelemetryError::TruncatedFrame { expected: size_usize, actual: bytes.len() })?;
    Ok(TcpFrame { message_type, chunk_type, message_size, body })
}

/// OPC UA `StatusCode` severity class derived from bits `31..30` (Part 6 §5.2.2.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StatusSeverity {
    /// `0b00`: measurement/status is valid and usable for metrology control.
    Good,
    /// `0b01`: degraded/uncertain quality; never used for closed-loop compensation.
    Uncertain,
    /// `0b10` or reserved `0b11`: invalid/faulted reading; strictly blocked from control.
    Bad,
}

impl StatusSeverity {
    /// Stable canonical string.
    pub fn as_str(self) -> &'static str {
        match self {
            StatusSeverity::Good => "GOOD",
            StatusSeverity::Uncertain => "UNCERTAIN",
            StatusSeverity::Bad => "BAD",
        }
    }
}

/// OPC UA 32-bit `StatusCode` wrapper with fail-closed severity classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpcStatusCode(pub u32);

impl OpcStatusCode {
    /// `Good` (`0x0000_0000`).
    pub const GOOD: Self = Self(0x0000_0000);
    /// `UncertainSensorNotAccurate` (`0x4093_0000`).
    pub const UNCERTAIN_SENSOR_NOT_ACCURATE: Self = Self(0x4093_0000);
    /// `BadSensorFailure` (`0x808D_0000`).
    pub const BAD_SENSOR_FAILURE: Self = Self(0x808D_0000);

    /// Classifies bits `31..30`. Reserved `0b11` fails closed as [`StatusSeverity::Bad`].
    pub fn severity(self) -> StatusSeverity {
        match self.0 >> 30 {
            0b00 => StatusSeverity::Good,
            0b01 => StatusSeverity::Uncertain,
            _ => StatusSeverity::Bad,
        }
    }

    /// True ONLY when `severity() == StatusSeverity::Good`.
    pub fn is_usable_for_control(self) -> bool {
        self.severity() == StatusSeverity::Good
    }
}

/// OPC UA Part 6 §5.2.2.9 `NodeId` (clean-room subset covering all 6 binary forms).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum NodeId {
    Numeric { namespace: u16, id: u32 },
    String { namespace: u16, id: UntrustedText },
    Guid { namespace: u16, bytes: [u8; 16] },
    ByteString { namespace: u16, bytes: Vec<u8> },
}

impl NodeId {
    /// Formats a C6-safe canonical NodeId string (`ns=<n>;i=...`, `ns=<n>;s=...`, etc.).
    pub fn to_canonical_string(&self) -> String {
        match self {
            NodeId::Numeric { namespace, id } => format!("ns={namespace};i={id}"),
            NodeId::String { namespace, id } => format!("ns={namespace};s={}", id.as_display()),
            NodeId::Guid { namespace, bytes } => {
                let mut hex = String::with_capacity(32);
                for b in bytes {
                    use std::fmt::Write as _;
                    let _ = write!(hex, "{b:02x}");
                }
                format!("ns={namespace};g={hex}")
            }
            NodeId::ByteString { namespace, bytes } => {
                let mut hex = String::with_capacity(bytes.len() * 2);
                for b in bytes {
                    use std::fmt::Write as _;
                    let _ = write!(hex, "{b:02x}");
                }
                format!("ns={namespace};b={hex}")
            }
        }
    }
}

/// OPC UA Part 6 §5.2.2.16 `Variant` values supported for metrology telemetry.
///
/// All floating-point variants are validated finite on decode (`NaN` and `±Inf` fail closed).
#[derive(Debug, Clone, PartialEq)]
pub enum OpcVariant {
    Null,
    Boolean(bool),
    Int32(i32),
    UInt32(u32),
    Int64(i64),
    UInt64(u64),
    Float(f32),
    Double(f64),
    String(Option<UntrustedText>),
    DoubleArray(Vec<f64>),
    Int32Array(Vec<i32>),
}

impl OpcVariant {
    /// Validates that any contained floating-point values are finite.
    pub fn validate(&self) -> Result<(), TelemetryError> {
        match self {
            OpcVariant::Float(v) if !v.is_finite() => {
                Err(TelemetryError::InvalidNumber { field: "opc_float", detail: "non-finite f32 variant".to_owned() })
            }
            OpcVariant::Double(v) if !v.is_finite() => {
                Err(TelemetryError::InvalidNumber { field: "opc_double", detail: "non-finite f64 variant".to_owned() })
            }
            OpcVariant::DoubleArray(vals) => {
                if vals.len() > MAX_ARRAY_LEN {
                    return Err(TelemetryError::BudgetExceeded { reason: "opcua_array_len" });
                }
                for &v in vals {
                    if !v.is_finite() {
                        return Err(TelemetryError::InvalidNumber {
                            field: "opc_double_array",
                            detail: "non-finite f64 array element".to_owned(),
                        });
                    }
                }
                Ok(())
            }
            OpcVariant::Int32Array(vals) => {
                if vals.len() > MAX_ARRAY_LEN {
                    return Err(TelemetryError::BudgetExceeded { reason: "opcua_array_len" });
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// OPC UA Part 6 §5.2.2.17 `DataValue`.
#[derive(Debug, Clone, PartialEq)]
pub struct OpcDataValue {
    pub value: Option<OpcVariant>,
    pub status_code: OpcStatusCode,
    pub source_timestamp_ns: Option<i64>,
    pub server_timestamp_ns: Option<i64>,
    pub source_picoseconds: Option<u16>,
    pub server_picoseconds: Option<u16>,
}

/// One decoded `(NodeId, DataValue)` item in an OPC UA telemetry publish batch.
#[derive(Debug, Clone, PartialEq)]
pub struct OpcTelemetryItem {
    pub node_id: NodeId,
    pub data_value: OpcDataValue,
    /// Optional declared MTConnect-compatible unit hint (present in PubSub JSON envelopes).
    pub unit_hint: Option<String>,
}

/// Decoded OPC UA binary telemetry publish message (Part 6 `MSG` `F` frame).
#[derive(Debug, Clone, PartialEq)]
pub struct OpcTelemetryMessage {
    pub channel_id: u32,
    pub token_id: u32,
    pub sequence_number: u32,
    pub request_id: u32,
    pub items: Vec<OpcTelemetryItem>,
}

/// Decoded `fid.opcua-telemetry/1` PubSub JSON telemetry batch.
#[derive(Debug, Clone, PartialEq)]
pub struct OpcPubSubBatch {
    pub publisher_id: UntrustedText,
    pub sequence: u64,
    pub timestamp_ns: i64,
    pub items: Vec<OpcTelemetryItem>,
}

/// Checked, zero-`unsafe` little-endian binary reader cursor.
struct BinReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], TelemetryError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(TelemetryError::TruncatedFrame { expected: usize::MAX, actual: self.buf.len() })?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or(TelemetryError::TruncatedFrame { expected: end, actual: self.buf.len() })?;
        self.pos = end;
        Ok(slice)
    }

    fn take_array<const N: usize>(&mut self) -> Result<[u8; N], TelemetryError> {
        let slice = self.take(N)?;
        slice.try_into().map_err(|_| TelemetryError::TruncatedFrame { expected: self.pos, actual: self.buf.len() })
    }

    fn read_u8(&mut self) -> Result<u8, TelemetryError> {
        let [b] = self.take_array::<1>()?;
        Ok(b)
    }

    fn read_u16(&mut self) -> Result<u16, TelemetryError> {
        Ok(u16::from_le_bytes(self.take_array::<2>()?))
    }

    fn read_i32(&mut self) -> Result<i32, TelemetryError> {
        Ok(i32::from_le_bytes(self.take_array::<4>()?))
    }

    fn read_u32(&mut self) -> Result<u32, TelemetryError> {
        Ok(u32::from_le_bytes(self.take_array::<4>()?))
    }

    fn read_i64(&mut self) -> Result<i64, TelemetryError> {
        Ok(i64::from_le_bytes(self.take_array::<8>()?))
    }

    fn read_u64(&mut self) -> Result<u64, TelemetryError> {
        Ok(u64::from_le_bytes(self.take_array::<8>()?))
    }

    fn read_f32(&mut self) -> Result<f32, TelemetryError> {
        let off = self.pos;
        let v = f32::from_le_bytes(self.take_array::<4>()?);
        if !v.is_finite() {
            return Err(TelemetryError::InvalidWireEncoding { reason: "non_finite_f32", offset: off });
        }
        Ok(v)
    }

    fn read_f64(&mut self) -> Result<f64, TelemetryError> {
        let off = self.pos;
        let v = f64::from_le_bytes(self.take_array::<8>()?);
        if !v.is_finite() {
            return Err(TelemetryError::InvalidWireEncoding { reason: "non_finite_f64", offset: off });
        }
        Ok(v)
    }

    fn read_opc_string(&mut self) -> Result<Option<UntrustedText>, TelemetryError> {
        let off = self.pos;
        let len = self.read_i32()?;
        if len == -1 {
            return Ok(None);
        }
        if len < -1 {
            return Err(TelemetryError::InvalidWireEncoding { reason: "negative_string_len", offset: off });
        }
        let n = len as usize;
        if n > MAX_STRING_BYTES {
            return Err(TelemetryError::BudgetExceeded { reason: "opcua_string_len" });
        }
        let raw = self.take(n)?;
        let s = std::str::from_utf8(raw)
            .map_err(|_| TelemetryError::InvalidWireEncoding { reason: "invalid_utf8_string", offset: off })?;
        Ok(Some(UntrustedText::new(s)))
    }

    fn read_opc_bytestring(&mut self) -> Result<Option<Vec<u8>>, TelemetryError> {
        let off = self.pos;
        let len = self.read_i32()?;
        if len == -1 {
            return Ok(None);
        }
        if len < -1 {
            return Err(TelemetryError::InvalidWireEncoding { reason: "negative_bytestring_len", offset: off });
        }
        let n = len as usize;
        if n > MAX_STRING_BYTES {
            return Err(TelemetryError::BudgetExceeded { reason: "opcua_bytestring_len" });
        }
        Ok(Some(self.take(n)?.to_vec()))
    }

    fn read_node_id(&mut self) -> Result<NodeId, TelemetryError> {
        let off = self.pos;
        let mask = self.read_u8()?;
        match mask {
            0x00 => {
                let id = u32::from(self.read_u8()?);
                Ok(NodeId::Numeric { namespace: 0, id })
            }
            0x01 => {
                let ns = u16::from(self.read_u8()?);
                let id = u32::from(self.read_u16()?);
                Ok(NodeId::Numeric { namespace: ns, id })
            }
            0x02 => {
                let ns = self.read_u16()?;
                let id = self.read_u32()?;
                Ok(NodeId::Numeric { namespace: ns, id })
            }
            0x03 => {
                let ns = self.read_u16()?;
                let id = self
                    .read_opc_string()?
                    .ok_or(TelemetryError::InvalidWireEncoding { reason: "null_string_node_id", offset: off })?;
                Ok(NodeId::String { namespace: ns, id })
            }
            0x04 => {
                let ns = self.read_u16()?;
                let raw = self.take(16)?;
                let mut bytes = [0u8; 16];
                bytes.copy_from_slice(raw);
                Ok(NodeId::Guid { namespace: ns, bytes })
            }
            0x05 => {
                let ns = self.read_u16()?;
                let bytes = self
                    .read_opc_bytestring()?
                    .ok_or(TelemetryError::InvalidWireEncoding { reason: "null_bytestring_node_id", offset: off })?;
                Ok(NodeId::ByteString { namespace: ns, bytes })
            }
            _ => Err(TelemetryError::InvalidWireEncoding { reason: "unsupported_node_id_encoding", offset: off }),
        }
    }

    fn read_variant(&mut self) -> Result<OpcVariant, TelemetryError> {
        let off = self.pos;
        let mask = self.read_u8()?;
        if (mask & 0x40) != 0 {
            return Err(TelemetryError::InvalidWireEncoding {
                reason: "unsupported_multidim_variant_array",
                offset: off,
            });
        }
        let is_array = (mask & 0x80) != 0;
        let type_id = mask & 0x3F;
        if is_array {
            let len_off = self.pos;
            let len = self.read_i32()?;
            if len < -1 {
                return Err(TelemetryError::InvalidWireEncoding { reason: "negative_array_len", offset: len_off });
            }
            let count = if len <= 0 { 0usize } else { len as usize };
            if count > MAX_ARRAY_LEN {
                return Err(TelemetryError::BudgetExceeded { reason: "opcua_array_len" });
            }
            match type_id {
                6 => {
                    let mut vals = Vec::with_capacity(count);
                    for _ in 0..count {
                        vals.push(self.read_i32()?);
                    }
                    Ok(OpcVariant::Int32Array(vals))
                }
                11 => {
                    let mut vals = Vec::with_capacity(count);
                    for _ in 0..count {
                        vals.push(self.read_f64()?);
                    }
                    Ok(OpcVariant::DoubleArray(vals))
                }
                _ => Err(TelemetryError::InvalidWireEncoding { reason: "unsupported_array_type", offset: off }),
            }
        } else {
            match type_id {
                0 => Ok(OpcVariant::Null),
                1 => Ok(OpcVariant::Boolean(self.read_u8()? != 0)),
                6 => Ok(OpcVariant::Int32(self.read_i32()?)),
                7 => Ok(OpcVariant::UInt32(self.read_u32()?)),
                8 => Ok(OpcVariant::Int64(self.read_i64()?)),
                9 => Ok(OpcVariant::UInt64(self.read_u64()?)),
                10 => Ok(OpcVariant::Float(self.read_f32()?)),
                11 => Ok(OpcVariant::Double(self.read_f64()?)),
                12 => Ok(OpcVariant::String(self.read_opc_string()?)),
                _ => Err(TelemetryError::InvalidWireEncoding { reason: "unsupported_variant_type", offset: off }),
            }
        }
    }

    fn read_data_value(&mut self) -> Result<OpcDataValue, TelemetryError> {
        let off = self.pos;
        let mask = self.read_u8()?;
        if (mask & 0xC0) != 0 {
            return Err(TelemetryError::InvalidWireEncoding { reason: "unknown_data_value_mask_bits", offset: off });
        }
        if ((mask & 0x10) != 0 && (mask & 0x04) == 0) || ((mask & 0x20) != 0 && (mask & 0x08) == 0) {
            return Err(TelemetryError::InvalidWireEncoding { reason: "picoseconds_without_timestamp", offset: off });
        }
        let value = if (mask & 0x01) != 0 { Some(self.read_variant()?) } else { None };
        let status_code = if (mask & 0x02) != 0 { OpcStatusCode(self.read_u32()?) } else { OpcStatusCode::GOOD };
        let source_timestamp_ns = if (mask & 0x04) != 0 { filetime_to_unix_ns(self.read_i64()?)? } else { None };
        let source_picoseconds = if (mask & 0x10) != 0 {
            let ps_off = self.pos;
            if source_timestamp_ns.is_none() {
                return Err(TelemetryError::InvalidWireEncoding {
                    reason: "picoseconds_without_timestamp",
                    offset: ps_off,
                });
            }
            let ps = self.read_u16()?;
            if ps > 9_999 {
                return Err(TelemetryError::InvalidWireEncoding { reason: "picoseconds_out_of_range", offset: ps_off });
            }
            Some(ps)
        } else {
            None
        };
        let server_timestamp_ns = if (mask & 0x08) != 0 { filetime_to_unix_ns(self.read_i64()?)? } else { None };
        let server_picoseconds = if (mask & 0x20) != 0 {
            let ps_off = self.pos;
            if server_timestamp_ns.is_none() {
                return Err(TelemetryError::InvalidWireEncoding {
                    reason: "picoseconds_without_timestamp",
                    offset: ps_off,
                });
            }
            let ps = self.read_u16()?;
            if ps > 9_999 {
                return Err(TelemetryError::InvalidWireEncoding { reason: "picoseconds_out_of_range", offset: ps_off });
            }
            Some(ps)
        } else {
            None
        };
        Ok(OpcDataValue {
            value,
            status_code,
            source_timestamp_ns,
            server_timestamp_ns,
            source_picoseconds,
            server_picoseconds,
        })
    }
}

/// Decodes a complete OPC UA Part 6 binary `MSG` `F` telemetry publish frame.
///
/// Wire layout inside the `MSG`/`F` TCP frame body:
/// - `channel_id: u32` (LE)
/// - `token_id: u32` (LE)
/// - `sequence_number: u32` (LE)
/// - `request_id: u32` (LE)
/// - `item_count: u32` (LE, `<= MAX_ITEMS_PER_MESSAGE`)
/// - `item_count` repetitions of `(NodeId, DataValue)`
///
/// Fails closed on non-`MSG`/non-`F` frames, truncated payloads, non-finite floats, unknown
/// encoding bits, or any trailing unconsumed bytes.
pub fn decode_opcua_telemetry_frame(bytes: &[u8]) -> Result<OpcTelemetryMessage, TelemetryError> {
    let frame = parse_tcp_frame(bytes)?;
    if frame.message_type != TcpMessageType::Msg || frame.chunk_type != ChunkType::Final {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "opcua",
            reason: "unexpected_frame_kind",
            detail: format!("expected MSG/F, got {:?}/{:?}", frame.message_type, frame.chunk_type),
        });
    }
    let mut r = BinReader::new(frame.body);
    let channel_id = r.read_u32()?;
    let token_id = r.read_u32()?;
    let sequence_number = r.read_u32()?;
    let request_id = r.read_u32()?;
    let item_count = r.read_u32()? as usize;
    if item_count > MAX_ITEMS_PER_MESSAGE {
        return Err(TelemetryError::BudgetExceeded { reason: "opcua_item_count" });
    }
    let mut items = Vec::with_capacity(item_count);
    for _ in 0..item_count {
        let node_id = r.read_node_id()?;
        let data_value = r.read_data_value()?;
        items.push(OpcTelemetryItem { node_id, data_value, unit_hint: None });
    }
    if !r.is_empty() {
        return Err(TelemetryError::InvalidWireEncoding {
            reason: "trailing_message_bytes",
            offset: 8usize.saturating_add(r.pos),
        });
    }
    Ok(OpcTelemetryMessage { channel_id, token_id, sequence_number, request_id, items })
}

/// Encodes an [`OpcTelemetryMessage`] into a wire-canonical OPC UA Part 6 `MSG` `F` binary
/// frame, validating all finiteness and size limits before writing.
pub fn encode_opcua_telemetry_frame(msg: &OpcTelemetryMessage) -> Result<Vec<u8>, TelemetryError> {
    if msg.items.len() > MAX_ITEMS_PER_MESSAGE {
        return Err(TelemetryError::BudgetExceeded { reason: "opcua_item_count" });
    }
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(TcpMessageType::Msg.as_bytes());
    out.push(ChunkType::Final.as_byte());
    out.extend_from_slice(&0u32.to_le_bytes()); // placeholder for message_size

    out.extend_from_slice(&msg.channel_id.to_le_bytes());
    out.extend_from_slice(&msg.token_id.to_le_bytes());
    out.extend_from_slice(&msg.sequence_number.to_le_bytes());
    out.extend_from_slice(&msg.request_id.to_le_bytes());
    out.extend_from_slice(&(msg.items.len() as u32).to_le_bytes());

    for item in &msg.items {
        write_node_id(&mut out, &item.node_id)?;
        write_data_value(&mut out, &item.data_value)?;
        if out.len() > MAX_FRAME_BYTES {
            return Err(TelemetryError::BudgetExceeded { reason: "opcua_frame_size" });
        }
    }

    if out.len() > MAX_FRAME_BYTES {
        return Err(TelemetryError::BudgetExceeded { reason: "opcua_frame_size" });
    }
    let total_size =
        u32::try_from(out.len()).map_err(|_| TelemetryError::BudgetExceeded { reason: "opcua_frame_size" })?;
    let sz_bytes = total_size.to_le_bytes();
    if let Some(dst) = out.get_mut(4..8) {
        dst.copy_from_slice(&sz_bytes);
    }
    Ok(out)
}

fn write_opc_str_bytes(out: &mut Vec<u8>, raw: &[u8]) -> Result<(), TelemetryError> {
    if raw.len() > MAX_STRING_BYTES {
        return Err(TelemetryError::BudgetExceeded { reason: "opcua_string_len" });
    }
    let len = i32::try_from(raw.len()).map_err(|_| TelemetryError::BudgetExceeded { reason: "opcua_string_len" })?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(raw);
    Ok(())
}

fn write_untrusted_wire_str(out: &mut Vec<u8>, text: &UntrustedText) -> Result<(), TelemetryError> {
    let disp = text.as_display().to_string();
    // `UntrustedText::as_display()` strictly expands every escaped character (`\` 1->2 bytes,
    // Cc/Cf/Zl/Zp 1..4 -> 5..10 bytes), so `disp.len() == text.len()` holds iff no escaping
    // occurred, guaranteeing lossless encode->decode round-trip and zero double-escaping.
    if disp.len() != text.len() {
        return Err(TelemetryError::InvalidWireEncoding { reason: "unencodable_escaped_string", offset: out.len() });
    }
    write_opc_str_bytes(out, disp.as_bytes())
}

fn write_node_id(out: &mut Vec<u8>, id: &NodeId) -> Result<(), TelemetryError> {
    match id {
        NodeId::Numeric { namespace: 0, id } if *id <= u32::from(u8::MAX) => {
            out.push(0x00);
            out.push(*id as u8);
        }
        NodeId::Numeric { namespace, id } if *namespace <= u16::from(u8::MAX) && *id <= u32::from(u16::MAX) => {
            out.push(0x01);
            out.push(*namespace as u8);
            out.extend_from_slice(&(*id as u16).to_le_bytes());
        }
        NodeId::Numeric { namespace, id } => {
            out.push(0x02);
            out.extend_from_slice(&namespace.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
        }
        NodeId::String { namespace, id } => {
            out.push(0x03);
            out.extend_from_slice(&namespace.to_le_bytes());
            write_untrusted_wire_str(out, id)?;
        }
        NodeId::Guid { namespace, bytes } => {
            out.push(0x04);
            out.extend_from_slice(&namespace.to_le_bytes());
            out.extend_from_slice(bytes);
        }
        NodeId::ByteString { namespace, bytes } => {
            out.push(0x05);
            out.extend_from_slice(&namespace.to_le_bytes());
            write_opc_str_bytes(out, bytes)?;
        }
    }
    Ok(())
}

fn write_variant(out: &mut Vec<u8>, v: &OpcVariant) -> Result<(), TelemetryError> {
    v.validate()?;
    match v {
        OpcVariant::Null => out.push(0),
        OpcVariant::Boolean(b) => {
            out.push(1);
            out.push(u8::from(*b));
        }
        OpcVariant::Int32(x) => {
            out.push(6);
            out.extend_from_slice(&x.to_le_bytes());
        }
        OpcVariant::UInt32(x) => {
            out.push(7);
            out.extend_from_slice(&x.to_le_bytes());
        }
        OpcVariant::Int64(x) => {
            out.push(8);
            out.extend_from_slice(&x.to_le_bytes());
        }
        OpcVariant::UInt64(x) => {
            out.push(9);
            out.extend_from_slice(&x.to_le_bytes());
        }
        OpcVariant::Float(x) => {
            out.push(10);
            out.extend_from_slice(&x.to_le_bytes());
        }
        OpcVariant::Double(x) => {
            out.push(11);
            out.extend_from_slice(&x.to_le_bytes());
        }
        OpcVariant::String(None) => {
            out.push(12);
            out.extend_from_slice(&(-1i32).to_le_bytes());
        }
        OpcVariant::String(Some(t)) => {
            out.push(12);
            write_untrusted_wire_str(out, t)?;
        }
        OpcVariant::Int32Array(vals) => {
            out.push(0x80 | 6);
            let len =
                i32::try_from(vals.len()).map_err(|_| TelemetryError::BudgetExceeded { reason: "opcua_array_len" })?;
            out.extend_from_slice(&len.to_le_bytes());
            for &x in vals {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        OpcVariant::DoubleArray(vals) => {
            out.push(0x80 | 11);
            let len =
                i32::try_from(vals.len()).map_err(|_| TelemetryError::BudgetExceeded { reason: "opcua_array_len" })?;
            out.extend_from_slice(&len.to_le_bytes());
            for &x in vals {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
    }
    Ok(())
}

fn write_data_value(out: &mut Vec<u8>, dv: &OpcDataValue) -> Result<(), TelemetryError> {
    if dv.source_picoseconds.is_some() && dv.source_timestamp_ns.is_none() {
        return Err(TelemetryError::InvalidWireEncoding { reason: "picoseconds_without_timestamp", offset: out.len() });
    }
    if dv.server_picoseconds.is_some() && dv.server_timestamp_ns.is_none() {
        return Err(TelemetryError::InvalidWireEncoding { reason: "picoseconds_without_timestamp", offset: out.len() });
    }
    if let Some(ps) = dv.source_picoseconds {
        if ps > 9_999 {
            return Err(TelemetryError::InvalidWireEncoding { reason: "picoseconds_out_of_range", offset: out.len() });
        }
    }
    if let Some(ps) = dv.server_picoseconds {
        if ps > 9_999 {
            return Err(TelemetryError::InvalidWireEncoding { reason: "picoseconds_out_of_range", offset: out.len() });
        }
    }
    let mut mask: u8 = 0;
    if dv.value.is_some() {
        mask |= 0x01;
    }
    if dv.status_code != OpcStatusCode::GOOD {
        mask |= 0x02;
    }
    if dv.source_timestamp_ns.is_some() {
        mask |= 0x04;
    }
    if dv.server_timestamp_ns.is_some() {
        mask |= 0x08;
    }
    if dv.source_picoseconds.is_some() {
        mask |= 0x10;
    }
    if dv.server_picoseconds.is_some() {
        mask |= 0x20;
    }
    out.push(mask);
    if let Some(ref v) = dv.value {
        write_variant(out, v)?;
    }
    if (mask & 0x02) != 0 {
        out.extend_from_slice(&dv.status_code.0.to_le_bytes());
    }
    if let Some(ts) = dv.source_timestamp_ns {
        let ft = unix_ns_to_filetime(ts)?;
        out.extend_from_slice(&ft.to_le_bytes());
    }
    if let Some(ps) = dv.source_picoseconds {
        out.extend_from_slice(&ps.to_le_bytes());
    }
    if let Some(ts) = dv.server_timestamp_ns {
        let ft = unix_ns_to_filetime(ts)?;
        out.extend_from_slice(&ft.to_le_bytes());
    }
    if let Some(ps) = dv.server_picoseconds {
        out.extend_from_slice(&ps.to_le_bytes());
    }
    Ok(())
}

/// Decodes a bounded OPC UA PubSub JSON telemetry batch (`schema == "fid.opcua-telemetry/1"`).
///
/// Enforces duplicate-key rejection, element/depth/byte budgets via `fid_canon::parse_with_budget`,
/// closed field sets (rejects unknown fields), finite numeric checks, strict RFC 3339 timestamps,
/// and `C6` [`UntrustedText`] containment.
pub fn decode_opcua_pubsub_json(bytes: &[u8]) -> Result<OpcPubSubBatch, TelemetryError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(TelemetryError::BudgetExceeded { reason: "opcua_pubsub_json_bytes" });
    }
    let val = parse_with_budget(bytes, MAX_FRAME_BYTES, 16, MAX_PUBSUB_JSON_ELEMENTS)
        .map_err(|e| TelemetryError::JsonError { code: e.code(), detail: sanitize_detail(&e.to_string()) })?;
    let CValue::Obj(root) = val else {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "root_not_object",
            detail: "expected JSON object".to_owned(),
        });
    };
    const ROOT_KEYS: &[&str] = &["items", "publisher_id", "schema", "sequence", "timestamp"];
    for k in root.keys() {
        if !ROOT_KEYS.contains(&k.as_str()) {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "unknown_field",
                detail: format!("unknown root field '{}'", sanitize_detail(k)),
            });
        }
    }
    let schema = json_req_str(&root, "schema")?;
    if schema != "fid.opcua-telemetry/1" {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "unsupported_schema",
            detail: sanitize_detail(schema),
        });
    }
    let publisher_raw = json_req_str(&root, "publisher_id")?;
    if publisher_raw.is_empty() || publisher_raw.len() > MAX_STRING_BYTES {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "invalid_publisher_id",
            detail: "publisher_id empty or oversized".to_owned(),
        });
    }
    let publisher_id = UntrustedText::new(publisher_raw);
    let sequence = json_req_u64(&root, "sequence")?;
    let timestamp_ns = parse_rfc3339_ns(json_req_str(&root, "timestamp")?)?;
    let Some(CValue::Arr(raw_items)) = root.get("items") else {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "missing_items",
            detail: "items must be an array".to_owned(),
        });
    };
    if raw_items.len() > MAX_ITEMS_PER_MESSAGE {
        return Err(TelemetryError::BudgetExceeded { reason: "opcua_item_count" });
    }
    let mut items = Vec::with_capacity(raw_items.len());
    for entry in raw_items {
        items.push(parse_pubsub_item(entry)?);
    }
    Ok(OpcPubSubBatch { publisher_id, sequence, timestamp_ns, items })
}

fn parse_pubsub_item(val: &CValue) -> Result<OpcTelemetryItem, TelemetryError> {
    let CValue::Obj(obj) = val else {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "item_not_object",
            detail: "each item must be a JSON object".to_owned(),
        });
    };
    const ITEM_KEYS: &[&str] = &["node_id", "source_timestamp", "status_code", "unit", "value"];
    for k in obj.keys() {
        if !ITEM_KEYS.contains(&k.as_str()) {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "unknown_field",
                detail: format!("unknown item field '{}'", sanitize_detail(k)),
            });
        }
    }
    let node_str = json_req_str(obj, "node_id")?;
    let node_id = parse_node_id_str(node_str)?;
    let status_u64 = json_req_u64(obj, "status_code")?;
    let status_u32 = u32::try_from(status_u64).map_err(|_| TelemetryError::ProtocolViolation {
        protocol: "opcua_json",
        reason: "status_code_out_of_range",
        detail: format!("status_code {status_u64} exceeds u32::MAX"),
    })?;
    let source_timestamp_ns = match obj.get("source_timestamp") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(s)) => Some(parse_rfc3339_ns(s)?),
        _ => {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "bad_source_timestamp",
                detail: "source_timestamp must be RFC 3339 string or null".to_owned(),
            });
        }
    };
    let unit_hint = match obj.get("unit") {
        None | Some(CValue::Null) => None,
        Some(CValue::Str(s)) if !s.trim().is_empty() && s.len() <= 64 => {
            let trimmed = s.trim();
            // Validate unit upfront against the clean-room table so `unit_hint` can only ever
            // carry a validated ASCII unit token and never untrusted raw/control/bidi text.
            let _ = crate::mtconnect::normalize_mtconnect_unit(0.0, trimmed)?;
            Some(trimmed.to_owned())
        }
        _ => {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "bad_unit_hint",
                detail: "unit must be a non-empty string <= 64 bytes or null".to_owned(),
            });
        }
    };
    let value = match obj.get("value") {
        None | Some(CValue::Null) => None,
        Some(CValue::Bool(b)) => Some(OpcVariant::Boolean(*b)),
        Some(CValue::Num(f)) => {
            if !f.is_finite() {
                return Err(TelemetryError::InvalidNumber {
                    field: "value",
                    detail: "non-finite JSON number".to_owned(),
                });
            }
            Some(OpcVariant::Double(*f))
        }
        Some(CValue::Str(s)) => {
            if s.len() > MAX_STRING_BYTES {
                return Err(TelemetryError::BudgetExceeded { reason: "opcua_string_len" });
            }
            Some(OpcVariant::String(Some(UntrustedText::new(s))))
        }
        Some(CValue::Arr(arr)) => {
            if arr.len() > MAX_ARRAY_LEN {
                return Err(TelemetryError::BudgetExceeded { reason: "opcua_array_len" });
            }
            let mut nums = Vec::with_capacity(arr.len());
            for elem in arr {
                match elem {
                    CValue::Num(f) if f.is_finite() => nums.push(*f),
                    _ => {
                        return Err(TelemetryError::InvalidNumber {
                            field: "value_array",
                            detail: "array elements must be finite numbers".to_owned(),
                        });
                    }
                }
            }
            Some(OpcVariant::DoubleArray(nums))
        }
        _ => {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "unsupported_json_value",
                detail: "unsupported JSON variant type".to_owned(),
            });
        }
    };
    Ok(OpcTelemetryItem {
        node_id,
        data_value: OpcDataValue {
            value,
            status_code: OpcStatusCode(status_u32),
            source_timestamp_ns,
            server_timestamp_ns: None,
            source_picoseconds: None,
            server_picoseconds: None,
        },
        unit_hint,
    })
}

fn is_strict_uint_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_node_id_str(s: &str) -> Result<NodeId, TelemetryError> {
    if s.is_empty() || s.len() > MAX_STRING_BYTES {
        return Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "invalid_node_id",
            detail: sanitize_detail(s),
        });
    }
    let (ns, rest) = if let Some(after_ns) = s.strip_prefix("ns=") {
        let Some((ns_part, tail)) = after_ns.split_once(';') else {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "invalid_node_id",
                detail: sanitize_detail(s),
            });
        };
        if !is_strict_uint_digits(ns_part) {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "invalid_node_id",
                detail: sanitize_detail(s),
            });
        }
        let ns = ns_part.parse::<u16>().map_err(|_| TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "invalid_node_id",
            detail: sanitize_detail(s),
        })?;
        (ns, tail)
    } else {
        (0u16, s)
    };
    if let Some(id_str) = rest.strip_prefix("i=") {
        if !is_strict_uint_digits(id_str) {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "invalid_node_id",
                detail: sanitize_detail(s),
            });
        }
        let id = id_str.parse::<u32>().map_err(|_| TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "invalid_node_id",
            detail: sanitize_detail(s),
        })?;
        Ok(NodeId::Numeric { namespace: ns, id })
    } else if let Some(str_id) = rest.strip_prefix("s=") {
        if str_id.is_empty() {
            return Err(TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "invalid_node_id",
                detail: sanitize_detail(s),
            });
        }
        Ok(NodeId::String { namespace: ns, id: UntrustedText::new(str_id) })
    } else {
        Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "invalid_node_id",
            detail: sanitize_detail(s),
        })
    }
}

fn json_req_str<'a>(
    obj: &'a std::collections::BTreeMap<String, CValue>,
    key: &'static str,
) -> Result<&'a str, TelemetryError> {
    match obj.get(key) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "missing_or_bad_string",
            detail: format!("field '{key}' must be a string"),
        }),
    }
}

fn json_req_u64(obj: &std::collections::BTreeMap<String, CValue>, key: &'static str) -> Result<u64, TelemetryError> {
    match obj.get(key) {
        Some(CValue::Num(f)) if f.is_finite() && *f >= 0.0 && f.fract() == 0.0 && *f <= 9_007_199_254_740_991.0 => {
            Ok(*f as u64)
        }
        Some(CValue::Str(s)) if is_strict_uint_digits(s) => {
            s.parse::<u64>().map_err(|_| TelemetryError::ProtocolViolation {
                protocol: "opcua_json",
                reason: "invalid_u64_field",
                detail: format!("field '{key}' is not a valid u64"),
            })
        }
        _ => Err(TelemetryError::ProtocolViolation {
            protocol: "opcua_json",
            reason: "missing_or_bad_u64",
            detail: format!("field '{key}' must be an integer or decimal u64 string"),
        }),
    }
}
