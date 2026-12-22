//! Read, call, write (REQ-KRN.MAN.WASM-001, -002). [`respond`] turns the stdin bytes into the
//! stdout bytes and the exit code; `main` only moves bytes.
//!
//! | case | stdout | exit |
//! |---|---|---|
//! | `evaluate` returns a result | `KernelResult::canonical_json()` | 0 |
//! | `evaluate` returns an error | `{"error":"<KernelError code>"}` | 1 |
//! | the table cannot be built | `{"error":"table_unavailable"}` | 1 |
//! | malformed call or failed stdin read | `{"error":"malformed_call"}` | 2 |
//! | call larger than `MAX_CALL_BYTES` | `{"error":"oversized_call"}` | 2 |
//!
//! [`serve`] exits 3 if stdout cannot be written. Nothing is written to stderr.

use std::io::{Read, Write};

use fid_kci::{evaluate, AlgorithmTable};

use crate::call::{parse_call, MAX_CALL_BYTES};

/// Exit code: the kernel returned a result.
pub const EXIT_OK: u8 = 0;
/// Exit code: the kernel returned a typed error (written to stdout).
pub const EXIT_KERNEL_ERROR: u8 = 1;
/// Exit code: the input was malformed or oversized.
pub const EXIT_BAD_INPUT: u8 = 2;
/// Exit code: stdout could not be written.
pub const EXIT_IO: u8 = 3;

fn error(code: &str) -> Vec<u8> {
    let mut out = b"{\"error\":\"".to_vec();
    out.extend_from_slice(code.as_bytes());
    out.extend_from_slice(b"\"}");
    out
}

/// A kernel error, with the code of the fault behind it where there is one. Codes are identifiers
/// with dots, and nothing in them needs an escape.
fn kernel_error(code: &str, reason: Option<&str>) -> Vec<u8> {
    let mut out = error(code);
    if let Some(reason) = reason {
        out.pop();
        out.extend_from_slice(b",\"reason\":\"");
        out.extend_from_slice(reason.as_bytes());
        out.extend_from_slice(b"\"}");
    }
    out
}

/// The algorithms of this build: the stand-in test algorithms (only with the
/// `test-algorithms` feature). They are no kernel and have no manifest core digest.
#[cfg(feature = "test-algorithms")]
pub fn reference_table() -> Option<AlgorithmTable> {
    crate::stand_in::table()
}

/// The algorithms of this build: those of the kernel assembly (spec node `KRN.MAN.ASM`), with the
/// manifest core digest of a release build for the self-report query.
#[cfg(not(feature = "test-algorithms"))]
pub fn reference_table() -> Option<AlgorithmTable> {
    fid_kernel::table().ok()
}

/// Stdout bytes and exit code for one call read from stdin.
pub fn respond(table: Option<&AlgorithmTable>, input: &[u8]) -> (u8, Vec<u8>) {
    let call = match parse_call(input) {
        Ok(c) => c,
        Err(e) => return (EXIT_BAD_INPUT, error(e.code())),
    };
    let Some(table) = table else {
        return (EXIT_KERNEL_ERROR, error("table_unavailable"));
    };
    match evaluate(table, &call) {
        Ok(result) => (EXIT_OK, result.canonical_json()),
        Err(e) => (EXIT_KERNEL_ERROR, kernel_error(e.code(), e.reason())),
    }
}

/// Stdout bytes and exit code when stdin could not be read.
pub fn read_failed() -> (u8, Vec<u8>) {
    (EXIT_BAD_INPUT, error("malformed_call"))
}

/// Answers the one call in `input` on `output`; the exit code.
pub fn serve(input: impl Read, mut output: impl Write) -> u8 {
    let mut bytes = Vec::new();
    // One byte past the limit is read so an oversized call is seen as oversized.
    let limit = MAX_CALL_BYTES as u64 + 1;
    let (code, out) = match input.take(limit).read_to_end(&mut bytes) {
        Ok(_) => respond(reference_table().as_ref(), &bytes),
        Err(_) => read_failed(),
    };
    match output.write_all(&out).and_then(|()| output.flush()) {
        Ok(()) => code,
        Err(_) => EXIT_IO,
    }
}
