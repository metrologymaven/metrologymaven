//! One module per format. Every input is written by hand in the layout the reader's module
//! documentation cites, with names and numbers of our own: none is copied from a standard or a
//! vendor's example. No writer shares code with a reader.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod calypso;
mod detect;
mod dmo;
mod dxf;
mod leica;
mod pcdmis;
mod vda_fs;
mod xyz;

use fid_io_reg::{Budget, IoError, LimitRequest, Principal, UntrustedText};
use fid_io_vendor_dim::{
    decode_dimensional_with, DecodeOptions, DimDocument, DimError, GeometrySet, LengthUnit, RegisteredCloud,
    TranscribedTable,
};

pub const MM: Option<LengthUnit> = Some(LengthUnit::Mm);
pub const M: Option<LengthUnit> = Some(LengthUnit::M);

pub fn decode(bytes: &[u8], name: &str, length_unit: Option<LengthUnit>) -> Result<DimDocument, DimError> {
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let options = DecodeOptions { length_unit, ..DecodeOptions::default() };
    decode_dimensional_with(bytes, Some(name), &options, &mut budget)
}

pub fn cloud(text: &str, name: &str, unit: Option<LengthUnit>) -> RegisteredCloud {
    match decode(text.as_bytes(), name, unit) {
        Ok(DimDocument::Cloud(c)) => c,
        other => panic!("expected a cloud, got {other:?}"),
    }
}

pub fn table(text: &str, name: &str, unit: Option<LengthUnit>) -> TranscribedTable {
    match decode(text.as_bytes(), name, unit) {
        Ok(DimDocument::Transcribed(t)) => t,
        other => panic!("expected a table, got {other:?}"),
    }
}

pub fn geometry(text: &str, name: &str, unit: Option<LengthUnit>) -> GeometrySet {
    match decode(text.as_bytes(), name, unit) {
        Ok(DimDocument::Geometry(g)) => g,
        other => panic!("expected geometry, got {other:?}"),
    }
}

/// The error code, or the reader's reason for `malformed`.
pub fn failure(text: &str, name: &str, unit: Option<LengthUnit>) -> &'static str {
    match decode(text.as_bytes(), name, unit) {
        Err(DimError::Io(IoError::Malformed { reason, .. })) => reason,
        Err(e) => e.code(),
        Ok(d) => panic!("expected a failure, got {d:?}"),
    }
}

pub fn key(name: &str) -> UntrustedText {
    UntrustedText::new(name)
}

/// Every proper prefix fails with an error; every single-byte change returns.
pub fn hostile(text: &str, name: &str, unit: Option<LengthUnit>) {
    let bytes = text.trim_end().as_bytes();
    assert!(decode(bytes, name, unit).is_ok());
    for n in 0..bytes.len() {
        assert!(decode(&bytes[..n], name, unit).is_err(), "prefix of {n} bytes was accepted");
    }
    changed(bytes, name, unit);
}

/// Every single-byte change returns, whatever it returns.
pub fn changed(bytes: &[u8], name: &str, unit: Option<LengthUnit>) {
    let mut copy = bytes.to_vec();
    for n in 0..copy.len() {
        for b in [0u8, 0xFF, b'9', b'\n'] {
            copy[n] = b;
            let _ = decode(&copy, name, unit);
        }
        copy[n] = bytes[n];
    }
}

/// Decoding under a budget of `elements` stops with `limit_exceeded`.
pub fn over_budget(text: &str, name: &str, unit: Option<LengthUnit>, elements: u64) {
    let request = LimitRequest::default().elements(elements);
    let mut budget = Budget::new(Principal::Agent, &request).unwrap();
    let options = DecodeOptions { length_unit: unit, ..DecodeOptions::default() };
    let error = decode_dimensional_with(text.as_bytes(), Some(name), &options, &mut budget).unwrap_err();
    assert_eq!(error.code(), "limit_exceeded");
}
