//! Helpers for the format tests. Every test file is written byte by byte from the layout its
//! document gives; nothing here is shared with the readers.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_surface::{
    decode_surface_with, DecodeOptions, HeightSign, Profile1D, RowOrder, SurfaceData, SurfaceError, SurfaceFormat,
    SurfaceMap,
};

/// The map every format test encodes, as rows from the top. It is not square, its rows and
/// columns all differ, and it has one void: a swapped axis or a mirrored row cannot go unseen.
pub const TOP: [Option<f64>; 3] = [Some(1.0), Some(2.0), Some(3.0)];
pub const BOTTOM: [Option<f64>; 3] = [Some(4.0), None, Some(-6.0)];
pub const PITCH: [f64; 2] = [0.5, 0.25];

pub fn budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
}

pub fn small(request: LimitRequest) -> Budget {
    Budget::new(Principal::Agent, &request).unwrap()
}

pub fn decode(bytes: &[u8], name: &str) -> Result<SurfaceData, SurfaceError> {
    decode_surface_with(bytes, Some(name), &DecodeOptions::default(), &mut budget())
}

pub fn decode_pitch(bytes: &[u8], name: &str) -> Result<SurfaceData, SurfaceError> {
    decode_surface_with(bytes, Some(name), &DecodeOptions { lateral_pitch_m: Some(PITCH) }, &mut budget())
}

pub fn map(data: SurfaceData) -> SurfaceMap {
    match data {
        SurfaceData::Map(m) => m,
        SurfaceData::Profile(_) => panic!("expected a map"),
    }
}

pub fn profile(data: SurfaceData) -> Profile1D {
    match data {
        SurfaceData::Profile(p) => p,
        SurfaceData::Map(_) => panic!("expected a profile"),
    }
}

pub fn expected(format: SurfaceFormat, row_order: RowOrder) -> SurfaceMap {
    SurfaceMap {
        format,
        nx: 3,
        ny: 2,
        dx_m: PITCH[0],
        dy_m: PITCH[1],
        x_offset_m: 0.0,
        y_offset_m: 0.0,
        row_order,
        sign: HeightSign::Stated,
        heights_m: TOP.iter().chain(&BOTTOM).copied().collect(),
        metadata: BTreeMap::new(),
    }
}

/// Digest of the reference map, pinned; computed outside this crate from the documented byte
/// layout of the digest input. Every format whose document fixes the first row must
/// reach it once its own metadata is removed.
pub const TOP_FIRST_DIGEST: &str = "sha256:7fb0725a1d4fa8cfec50730410de13984efa6021df456af9324626b8afccd78b";
/// The same map from a format whose document does not fix the first row.
pub const UNVERIFIED_DIGEST: &str = "sha256:a88439496d00bf6a834392c0b0cdd30530154b55df5845ebb0bb3fd06e71e8ea";

/// The first map again, from a file whose sign flag was not read.
pub const SIGN_NOT_READ_DIGEST: &str = "sha256:40214b635694c60dc76d5bc1b09ceb3c18c2d22955d18e14191bb03968334ed8";

/// Checks `got` against the reference map and the pinned digest.
pub fn check_map(got: SurfaceMap, format: SurfaceFormat, row_order: RowOrder) {
    let mut bare = got;
    bare.metadata.clear();
    assert_eq!(bare, expected(format, row_order));
    let pinned = match row_order {
        RowOrder::TopFirst => TOP_FIRST_DIGEST,
        RowOrder::FileOrderUnverified => UNVERIFIED_DIGEST,
    };
    assert_eq!(bare.canonical_digest().to_string(), pinned);
}

/// The same for a file whose sign flag the reader cannot read. The rows start at the top.
pub fn check_map_without_sign(mut got: SurfaceMap, format: SurfaceFormat) {
    assert_eq!(got.sign, HeightSign::NotRead);
    let mut bare = got.clone();
    bare.metadata.clear();
    assert_eq!(bare.canonical_digest().to_string(), SIGN_NOT_READ_DIGEST);
    got.sign = HeightSign::Stated;
    check_map(got, format, RowOrder::TopFirst);
}

/// Every proper prefix shorter than `complete` must be refused with a typed error.
pub fn refuse_truncations(bytes: &[u8], complete: usize, read: impl Fn(&[u8]) -> Result<SurfaceData, SurfaceError>) {
    assert!(read(bytes).is_ok());
    for len in 0..complete {
        assert!(read(&bytes[..len]).is_err(), "a prefix of {len} bytes was accepted");
    }
}

/// Changes every byte in turn: any answer is fine, a panic is not.
pub fn survive_mutations(bytes: &[u8], read: impl Fn(&[u8]) -> Result<SurfaceData, SurfaceError>) {
    let mut copy = bytes.to_vec();
    for i in 0..copy.len() {
        let flip = [0xFF, 0x01, 0x80][i % 3];
        copy[i] ^= flip;
        let _ = read(&copy);
        copy[i] ^= flip;
    }
}

pub fn reason(result: Result<SurfaceData, SurfaceError>) -> String {
    match result.unwrap_err() {
        SurfaceError::Io(fid_io_reg::IoError::Malformed { reason, .. }) => reason.to_string(),
        other => other.code().to_string(),
    }
}
