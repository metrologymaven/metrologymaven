//! The canonical bytes of a point set, `points@1`: the input of every fit.
//!
//! All numbers are little-endian, coordinates are metres.
//!
//! ```text
//! "FIDPTS" | 0x01 | flags u8 | n u64 | n x (x, y, z) f64 | n x (nx, ny, nz) f64
//! ```
//!
//! `flags` is 0 without normals and 1 with them, and the last part is there only with them. The
//! order of the points is part of the value, because residuals and contact points are given by
//! index. Every number is finite and not `-0.0`, no coordinate is subnormal, and every normal has
//! length 1.
//!
//! This is not the layout of a stored point set (`GEO.TYPES.DIGEST`), which also has the frame
//! and the measured channels. Those do not enter a fit, and a fit often takes a selection.

use fid_fit::contract::{FitError, PointsView};
use fid_kci::{AlgorithmFailure, KernelError};

/// First bytes of `points@1`: the name and the version.
pub const MAGIC: [u8; 7] = *b"FIDPTS\x01";
/// Length of the part before the coordinates.
pub const HEADER_BYTES: usize = 16;

/// Code for bytes that are not `points@1`.
pub const MALFORMED: &str = "malformed_points";
/// Code for a coordinate or a component of a normal that is `-0.0`.
pub const NEGATIVE_ZERO: &str = "negative_zero";

fn failed(code: &'static str) -> KernelError {
    KernelError::Algorithm(AlgorithmFailure { code })
}

/// The kernel error of a fit's error. The index or value that some of them have is not passed on:
/// kernel errors have no free text and no data.
pub(crate) fn of_fit(e: &FitError) -> KernelError {
    match e {
        FitError::InvalidParams { field } => KernelError::InvalidParams { reason: field },
        other => failed(other.code()),
    }
}

fn buffer<T>(n: usize) -> Result<Vec<T>, KernelError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| failed("allocation_failed"))?;
    Ok(v)
}

/// The bytes of `pts`. `-0.0` is written as `+0.0`. Fails only if there is no memory.
pub fn encode(pts: &PointsView<'_>) -> Result<Vec<u8>, KernelError> {
    let normals = pts.normals();
    let numbers = pts.xyz().len() + normals.map_or(0, <[f64]>::len);
    let mut out = buffer(numbers.saturating_mul(8).saturating_add(HEADER_BYTES))?;
    out.extend_from_slice(&MAGIC);
    out.push(u8::from(normals.is_some()));
    out.extend_from_slice(&(pts.len() as u64).to_le_bytes());
    for x in pts.xyz().iter().chain(normals.unwrap_or(&[])) {
        out.extend_from_slice(&(x + 0.0).to_le_bytes());
    }
    Ok(out)
}

/// A decoded point set.
#[derive(Debug, Clone, PartialEq)]
pub struct Points {
    xyz: Vec<f64>,
    normals: Option<Vec<f64>>,
}

impl Points {
    /// The validated view that the fits take.
    pub fn view(&self) -> Result<PointsView<'_>, KernelError> {
        PointsView::new(&self.xyz, self.normals.as_deref()).map_err(|e| of_fit(&e))
    }
}

fn numbers(bytes: &[u8]) -> Result<Vec<f64>, KernelError> {
    let mut out = buffer(bytes.len() / 8)?;
    for c in bytes.as_chunks::<8>().0 {
        let mut b = [0u8; 8];
        b.copy_from_slice(c);
        let x = f64::from_le_bytes(b);
        if x == 0.0 && x.is_sign_negative() {
            return Err(failed(NEGATIVE_ZERO));
        }
        out.push(x);
    }
    Ok(out)
}

/// Reads `points@1`. The length is checked against the number of points before anything is
/// allocated. [`Points::view`] checks the coordinates.
pub fn decode(bytes: &[u8]) -> Result<Points, KernelError> {
    let bad = || failed(MALFORMED);
    let (head, body) = bytes.split_at_checked(HEADER_BYTES).ok_or_else(bad)?;
    let (magic, rest) = head.split_at(MAGIC.len());
    let (flags, count) = rest.split_at(1);
    if magic != MAGIC {
        return Err(bad());
    }
    let parts = match flags {
        [0] => 1u64,
        [1] => 2u64,
        _ => return Err(bad()),
    };
    let mut n = [0u8; 8];
    n.copy_from_slice(count);
    let each = u64::from_le_bytes(n).checked_mul(24).ok_or_else(bad)?;
    if each.checked_mul(parts) != Some(body.len() as u64) {
        return Err(bad());
    }
    // `each` is at most the length of `body`.
    let (xyz, normals) = body.split_at(each as usize);
    let normals = if parts == 2 { Some(numbers(normals)?) } else { None };
    Ok(Points { xyz: numbers(xyz)?, normals })
}
