//! Splitting and merging clouds (spec node `SCAN.CLOUD.MGMT`).
//!
//! Every part keeps its points in input order with all their channels, and the origins of the scans
//! that still have a point in it. The organised grid of a cloud is lost unless a part holds all points.
//!
//! # Scan IDs
//!
//! The scan of a point is its `scanner_id`. On a merge a cloud without one gets the first four bytes
//! (big-endian) of the UUIDv5 of its element ID in [`SCAN_NAMESPACE`], raised by one while that ID is
//! taken. A scan ID two inputs have in common means the same scan; if they give it different origins,
//! the merge fails with `scan.cloud.attribute_conflict`.
//!
//! # Grid cells
//!
//! Cell `floor((p - m) / size)` per axis, from the lowest corner `m` of the cloud, at most 2^21 cells
//! per axis. Cells come in Morton order: the bits of x, y and z interleaved, z highest.
use crate::reg::uuid::uuid_v5;
use fid_geo_types::{AttributeSet, PointBuffer, PointCloud};
use std::collections::{BTreeMap, BTreeSet};

/// The UUIDv5 namespace of derived scan IDs, a fixed value of this module.
pub const SCAN_NAMESPACE: [u8; 16] =
    [0x5c, 0x0e, 0x2a, 0x64, 0x7b, 0x1f, 0x5d, 0x3a, 0x9e, 0x46, 0x21, 0x8c, 0x4f, 0x70, 0x93, 0xb5];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MgmtError {
    InvalidParameter,
    FrameMismatch,
    /// Two inputs disagree about the origin of one scan.
    AttributeConflict,
    /// The cloud has no scan IDs to split by.
    NoScanIds,
}
impl MgmtError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidParameter => "scan.cloud.invalid_parameter",
            Self::FrameMismatch => "geo.frame.mismatch",
            Self::AttributeConflict => "scan.cloud.attribute_conflict",
            Self::NoScanIds => "scan.cloud.no_scan_ids",
        }
    }
}
type Result<T> = std::result::Result<T, MgmtError>;
const BAD: MgmtError = MgmtError::InvalidParameter;

fn gather<T: Copy>(v: &[T], rows: &[u64]) -> Result<Vec<T>> {
    rows.iter().map(|&i| v.get(i as usize).copied().ok_or(BAD)).collect()
}
fn channel<T: Copy>(v: &Option<Vec<T>>, rows: &[u64]) -> Result<Option<Vec<T>>> {
    v.as_ref().map(|v| gather(v, rows)).transpose()
}

/// The points `rows` of `c`, which are ascending.
pub fn part(c: &PointCloud, rows: &[u64]) -> Result<PointCloud> {
    let a = c.attributes();
    let scanner_id = channel(&a.scanner_id, rows)?;
    let present: Option<BTreeSet<u32>> = scanner_id.as_ref().map(|ids| ids.iter().copied().collect());
    let normal = match &a.normal {
        Some([x, y, z]) => Some([gather(x, rows)?, gather(y, rows)?, gather(z, rows)?]),
        None => None,
    };
    let attrs = AttributeSet {
        normal,
        intensity: channel(&a.intensity, rows)?,
        colour: channel(&a.colour, rows)?,
        scanner_id,
        timestamp_ns: channel(&a.timestamp_ns, rows)?,
        quality: channel(&a.quality, rows)?,
        scan_origins: a
            .scan_origins
            .iter()
            .filter(|(id, _)| present.as_ref().is_none_or(|p| p.contains(id)))
            .copied()
            .collect(),
        grid: a.grid.filter(|_| rows.len() as u64 == c.len()),
    };
    let points = PointBuffer::new(gather(c.x(), rows)?, gather(c.y(), rows)?, gather(c.z(), rows)?);
    PointCloud::new(c.frame(), points, attrs).map_err(|_| BAD)
}

/// The selected rows, then the others.
pub fn by_selection(c: &PointCloud, chosen: &[bool]) -> Result<[Vec<u64>; 2]> {
    if chosen.len() as u64 != c.len() {
        return Err(BAD);
    }
    let rows = |want: bool| (0..c.len()).zip(chosen).filter(|(_, s)| **s == want).map(|(i, _)| i).collect();
    Ok([rows(true), rows(false)])
}

/// The rows of every scan, by ascending scan ID.
pub fn by_scan(c: &PointCloud) -> Result<Vec<(u32, Vec<u64>)>> {
    let ids = c.attributes().scanner_id.as_ref().ok_or(MgmtError::NoScanIds)?;
    let mut out: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    for (i, id) in (0..).zip(ids) {
        out.entry(*id).or_default().push(i);
    }
    Ok(out.into_iter().collect())
}

/// The rows of every occupied grid cell of `size` metres, in Morton order, with the cell.
pub fn by_grid(c: &PointCloud, size: f64) -> Result<Vec<([u32; 3], Vec<u64>)>> {
    if !(size.is_finite() && size > 0.) {
        return Err(BAD);
    }
    if c.is_empty() {
        return Ok(Vec::new());
    }
    let low = c.aabb().map_err(|_| BAD)?.min();
    let mut out: BTreeMap<u64, ([u32; 3], Vec<u64>)> = BTreeMap::new();
    for i in 0..c.len() {
        let p = c.point(i).ok_or(BAD)?;
        let mut cell = [0u32; 3];
        for k in 0..3 {
            let v = ((p[k] - low[k]) / size).floor();
            if !(0. ..2_097_152.).contains(&v) {
                return Err(BAD);
            }
            cell[k] = v as u32;
        }
        let key = spread(cell[0]) | spread(cell[1]) << 1 | spread(cell[2]) << 2;
        out.entry(key).or_insert_with(|| (cell, Vec::new())).1.push(i);
    }
    Ok(out.into_values().collect())
}

/// Two free bits after each of the lowest 21 bits.
fn spread(v: u32) -> u64 {
    (0..21).fold(0, |out, b| out | (u64::from(v) >> b & 1) << (3 * b))
}

fn join<T: Copy>(clouds: &[&PointCloud], get: impl Fn(&AttributeSet) -> Option<&[T]>) -> Option<Vec<T>> {
    let mut out = Vec::new();
    for c in clouds {
        out.extend_from_slice(get(c.attributes())?);
    }
    Some(out)
}

/// The clouds one after another; `ids` are their element IDs. Channels that every input has are kept.
pub fn merge(clouds: &[&PointCloud], ids: &[[u8; 16]]) -> Result<PointCloud> {
    let Some(first) = clouds.first() else { return Err(BAD) };
    if clouds.len() < 2 || clouds.len() != ids.len() {
        return Err(BAD);
    }
    if clouds.iter().any(|c| c.frame() != first.frame()) {
        return Err(MgmtError::FrameMismatch);
    }
    let mut origins: BTreeMap<u32, [f64; 3]> = BTreeMap::new();
    let mut taken = BTreeSet::new();
    for c in clouds.iter().filter(|c| c.attributes().scanner_id.is_some()) {
        taken.extend(c.attributes().scanner_id.iter().flatten().copied());
        for &(id, o) in &c.attributes().scan_origins {
            if origins.insert(id, o).is_some_and(|other| other != o) {
                return Err(MgmtError::AttributeConflict);
            }
        }
    }
    taken.extend(origins.keys());
    let mut scans = Vec::new();
    for (c, element) in clouds.iter().zip(ids) {
        if let Some(own) = &c.attributes().scanner_id {
            scans.extend_from_slice(own);
            continue;
        }
        let u = uuid_v5(&SCAN_NAMESPACE, element);
        let mut id = u32::from_be_bytes([u[0], u[1], u[2], u[3]]);
        while !taken.insert(id) {
            id = id.wrapping_add(1);
        }
        // Without scan IDs a single origin can only be that of the whole cloud.
        if let [(_, o)] = c.attributes().scan_origins.as_slice() {
            origins.insert(id, *o);
        }
        scans.resize(scans.len() + c.len() as usize, id);
    }
    let axis = |k: usize| join(clouds, |a| a.normal.as_ref().map(|n| n[k].as_slice()));
    let attrs = AttributeSet {
        normal: match (axis(0), axis(1), axis(2)) {
            (Some(x), Some(y), Some(z)) => Some([x, y, z]),
            _ => None,
        },
        intensity: join(clouds, |a| a.intensity.as_deref()),
        colour: join(clouds, |a| a.colour.as_deref()),
        scanner_id: Some(scans),
        timestamp_ns: join(clouds, |a| a.timestamp_ns.as_deref()),
        quality: join(clouds, |a| a.quality.as_deref()),
        scan_origins: origins.into_iter().collect(),
        grid: None,
    };
    let column = |get: fn(&PointCloud) -> &[f64]| clouds.iter().flat_map(|c| get(c).iter().copied()).collect();
    let points = PointBuffer::new(column(PointCloud::x), column(PointCloud::y), column(PointCloud::z));
    PointCloud::new(first.frame(), points, attrs).map_err(|_| BAD)
}
