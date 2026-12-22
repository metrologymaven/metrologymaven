//! JSON-RPC 2.0 wire types, validation, and canonical message builders for `AUTO.MCP.SESS`.
//!
//! Uses `fid-canon` strictly: all numeric JSON-RPC fields (`error.code`, integer `id`,
//! `progress`, `total`) are encoded via [`CValue::Num`] (NEVER [`CValue::I64`]/[`CValue::U64`],
//! which `fid-canon` encodes as quoted strings).

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::framing::MAX_MESSAGE_BYTES;
use fid_canon::{parse_with_budget, CValue};
use std::collections::BTreeMap;
use std::fmt;

/// Maximum JSON nesting depth accepted for incoming JSON-RPC frames.
pub const MAX_MESSAGE_DEPTH: usize = 64;

/// Maximum number of JSON values and object keys accepted in a single incoming JSON-RPC frame
/// (bounds worst-case heap amplification on dense payloads such as `[{},{},...]`).
pub const MAX_MESSAGE_ELEMENTS: usize = 262_144;

/// Maximum exact IEEE 754 safe integer magnitude (`2^53 - 1`) accepted for numeric IDs/tokens.
const MAX_SAFE_INT: i64 = (1_i64 << 53) - 1;

/// Standard JSON-RPC 2.0 error codes, `-32002` for a handshake client that has not finished its
/// handshake (never sent by revision 2026-07-28), and the version error of that revision.
pub const ERR_PARSE: i32 = -32700;
pub const ERR_INVALID_REQUEST: i32 = -32600;
pub const ERR_METHOD_NOT_FOUND: i32 = -32601;
pub const ERR_INVALID_PARAMS: i32 = -32602;
pub const ERR_INTERNAL: i32 = -32603;
pub const ERR_NOT_INITIALIZED: i32 = -32002;
pub const ERR_UNSUPPORTED_VERSION: i32 = -32022;

/// Validated JSON-RPC 2.0 request ID (string or finite exact safe integer).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RequestId {
    Str(String),
    Int(i64),
}

impl RequestId {
    /// Parses a JSON-RPC `id` or MCP `progressToken` from a [`CValue`].
    /// Rejects `null`, booleans, arrays, objects, non-finite numbers, fractional floats, and
    /// integers outside the IEEE 754 safe range.
    pub fn from_cvalue(value: &CValue) -> Option<Self> {
        match value {
            CValue::Str(s) => Some(RequestId::Str(s.clone())),
            CValue::Num(n) => {
                let bound = MAX_SAFE_INT as f64;
                if n.is_finite() && n.fract() == 0.0 && *n >= -bound && *n <= bound {
                    let i = *n as i64;
                    Some(RequestId::Int(i))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Encodes this ID as a JSON-RPC [`CValue`] (integer IDs use [`CValue::Num`]).
    pub fn to_cvalue(&self) -> CValue {
        match self {
            RequestId::Str(s) => CValue::Str(s.clone()),
            RequestId::Int(n) => CValue::Num(*n as f64),
        }
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestId::Str(s) => f.write_str(s),
            RequestId::Int(n) => write!(f, "{n}"),
        }
    }
}

/// Validated MCP progress token (string or exact safe integer).
pub type ProgressToken = RequestId;

/// Parsed, validated JSON-RPC 2.0 incoming message.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RpcMessage {
    Request { id: RequestId, method: String, params: Option<CValue> },
    Notification { method: String, params: Option<CValue> },
}

/// Failure parsing or validating an incoming JSON-RPC 2.0 frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RpcParseError {
    pub id: Option<RequestId>,
    pub code: i32,
    pub message: String,
}

/// Parses and validates one JSON-RPC 2.0 message from raw UTF-8 JSON bytes.
pub(crate) fn parse_rpc_message(bytes: &[u8]) -> Result<RpcMessage, RpcParseError> {
    let val = parse_with_budget(bytes, MAX_MESSAGE_BYTES, MAX_MESSAGE_DEPTH, MAX_MESSAGE_ELEMENTS)
        .map_err(|e| RpcParseError { id: None, code: ERR_PARSE, message: format!("parse error: {}", e.code()) })?;

    let CValue::Obj(mut obj) = val else {
        return Err(RpcParseError {
            id: None,
            code: ERR_INVALID_REQUEST,
            message: "invalid request: root value must be a JSON object".to_string(),
        });
    };

    // Validate optional `id` first so valid request IDs can be echoed on subsequent structural errors.
    let id = match obj.remove("id") {
        None => None,
        Some(raw_id) => match RequestId::from_cvalue(&raw_id) {
            Some(valid) => Some(valid),
            None => {
                return Err(RpcParseError {
                    id: None,
                    code: ERR_INVALID_REQUEST,
                    message: "invalid request: `id` must be a string or finite safe integer".to_string(),
                });
            }
        },
    };

    match obj.remove("jsonrpc") {
        Some(CValue::Str(ref v)) if v == "2.0" => {}
        _ => {
            return Err(RpcParseError {
                id,
                code: ERR_INVALID_REQUEST,
                message: "invalid request: `jsonrpc` must be \"2.0\"".to_string(),
            });
        }
    }

    let method = match obj.remove("method") {
        Some(CValue::Str(m)) if !m.is_empty() => m,
        _ => {
            return Err(RpcParseError {
                id,
                code: ERR_INVALID_REQUEST,
                message: "invalid request: `method` must be a non-empty string".to_string(),
            });
        }
    };

    let params = obj.remove("params");

    // Reject response-only keys mixed into a request/notification.
    if obj.contains_key("result") || obj.contains_key("error") {
        return Err(RpcParseError {
            id,
            code: ERR_INVALID_REQUEST,
            message: "invalid request: unexpected response fields".to_string(),
        });
    }

    match id {
        Some(id) => Ok(RpcMessage::Request { id, method, params }),
        None => Ok(RpcMessage::Notification { method, params }),
    }
}

/// Builds a JSON-RPC 2.0 success response `{"id": ..., "jsonrpc": "2.0", "result": ...}`.
pub(crate) fn ok_response(id: &RequestId, result: CValue) -> CValue {
    let mut o = BTreeMap::new();
    o.insert("id".to_string(), id.to_cvalue());
    o.insert("jsonrpc".to_string(), CValue::Str("2.0".to_string()));
    o.insert("result".to_string(), result);
    CValue::Obj(o)
}

/// Builds a JSON-RPC 2.0 error response `{"error": {"code": ..., "message": ...}, "id": ..., "jsonrpc": "2.0"}`.
pub(crate) fn error_response(id: Option<&RequestId>, code: i32, message: impl Into<String>) -> CValue {
    error_with_data(id, code, message, None)
}

/// [`error_response`] with the member `data`.
pub(crate) fn error_with_data(
    id: Option<&RequestId>,
    code: i32,
    message: impl Into<String>,
    data: Option<CValue>,
) -> CValue {
    let mut err = BTreeMap::new();
    err.insert("code".to_string(), CValue::Num(f64::from(code)));
    err.insert("message".to_string(), CValue::Str(message.into()));
    if let Some(data) = data {
        err.insert("data".to_string(), data);
    }

    let mut o = BTreeMap::new();
    o.insert("error".to_string(), CValue::Obj(err));
    o.insert("id".to_string(), id.map_or(CValue::Null, RequestId::to_cvalue));
    o.insert("jsonrpc".to_string(), CValue::Str("2.0".to_string()));
    CValue::Obj(o)
}

/// Builds a JSON-RPC 2.0 notification `{"jsonrpc": "2.0", "method": ..., "params"?: ...}`.
pub(crate) fn notification(method: &str, params: Option<CValue>) -> CValue {
    let mut o = BTreeMap::new();
    o.insert("jsonrpc".to_string(), CValue::Str("2.0".to_string()));
    o.insert("method".to_string(), CValue::Str(method.to_string()));
    if let Some(p) = params {
        o.insert("params".to_string(), p);
    }
    CValue::Obj(o)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use fid_canon::to_canonical_bytes;

    #[test]
    fn rejects_fractional_null_and_bool_ids() {
        for raw in [
            br#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#.as_slice(),
            br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#.as_slice(),
            br#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#.as_slice(),
            br#"{"jsonrpc":"2.0","id":[],"method":"ping"}"#.as_slice(),
            br#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#.as_slice(),
        ] {
            let err = parse_rpc_message(raw).unwrap_err();
            assert_eq!(err.code, ERR_INVALID_REQUEST, "{:?}", String::from_utf8_lossy(raw));
            assert_eq!(err.id, None);
        }
    }

    #[test]
    fn encodes_numeric_error_code_and_id_as_json_numbers_not_strings() {
        let resp = error_response(Some(&RequestId::Int(42)), ERR_INVALID_PARAMS, "bad");
        let bytes = to_canonical_bytes(&resp).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text, r#"{"error":{"code":-32602,"message":"bad"},"id":42,"jsonrpc":"2.0"}"#);
    }

    #[test]
    fn rejects_messages_exceeding_element_budget_with_parse_error() {
        let mut raw = Vec::with_capacity((MAX_MESSAGE_ELEMENTS + 1) * 3 + 2);
        raw.push(b'[');
        for i in 0..=MAX_MESSAGE_ELEMENTS {
            if i > 0 {
                raw.push(b',');
            }
            raw.extend_from_slice(b"{}");
        }
        raw.push(b']');
        assert!(raw.len() <= MAX_MESSAGE_BYTES);

        let err = parse_rpc_message(&raw).unwrap_err();
        assert_eq!(err.code, ERR_PARSE);
        assert_eq!(err.id, None);
        assert!(err.message.contains("input_limit"), "unexpected error message: {}", err.message);
    }
}
