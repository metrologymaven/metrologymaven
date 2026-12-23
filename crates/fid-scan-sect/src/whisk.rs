//! Comparison of actual and nominal sections (spec node `SCAN.SECT.WHISK`).
//!
//! # Stations (REQ-SCAN.SECT.WHISK-002)
//!
//! Station `k` of a nominal curve is at arc length `k d` from its first point, with the segment
//! lengths summed in order. An open curve has the stations with `k d <= L`, a closed one those
//! with `k d < L`. The tangent is that of the segment the station lies in (at a vertex, of the
//! segment that starts there). The station normal is `plane normal x tangent`, turned to the side
//! of the segment's outward surface normal. A nominal segment without a normal gives `NO_MATCH`.
//!
//! # The actual point
//!
//! - Curves: the crossing of an actual curve with the normal line that is nearest to the station
//!   (ties: lowest curve, then segment). A vertex exactly on the line counts as on the forward
//!   side, so a line through a vertex crosses once; the free end of an open curve on the line
//!   counts too. Its normal is the in-plane outward normal of the actual surface, which the angle
//!   cutoff is tested against (the angle between the tangents is the same).
//! - Slab points: the point nearest to the station among those within half the spacing of the
//!   normal line and within the search distance along it (ties: lowest index). The angle cutoff is
//!   tested against its in-plane normal, so that where the near side of a sheet is missing its far
//!   side is `NO_MATCH`. Points without a normal are passed over. A slab without any normals fails
//!   `scan.sect.no_normals`, unless the cutoff is pi and so excludes nothing.
//!
//! The value is that of the SCAN.CMP.DEV primitive with the station as the nominal, so a whisker
//! means the same as a colour-map value: positive toward the material-outside side.
//!
//! # Statistics
//!
//! Over the `VALID` stations of all curves of one plane, in station order: totalOrder minimum and
//! maximum, and the mean and RMS from the fixed-order sums of `fid-num`.

use crate::bytes::Layout;
use crate::cut::{Actual, Curve, PlaneSection, SectionElement};
use crate::slice::{Frame2d, Slab};
use crate::vec3::{along, cross, dot, sub, unit, V3};
use fid_geo_types::FrameRef;
use fid_num::{f, red};
use fid_scan_cmp::dev::curve::CurveStation;
use fid_scan_cmp::{deviation, DevParams, DevResult, DevStatus, Method, NominalRef};
use fid_types::Digest;

/// Most stations of one comparison.
pub const MAX_STATIONS: usize = 1_000_000;

/// The algorithm ID of a section comparison.
pub const ALGORITHM: &str = "scan.sect_compare.normal@1.0.0";

/// Segments per bounding box of the search.
const RUN: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub enum WhiskError {
    /// A plane has no nominal result.
    MissingNominal,
    /// A plane has no actual result.
    MissingActual,
    /// The actual points have no normals to test the angle against.
    NoNormals,
    InvalidParameter(&'static str),
    /// More than [`MAX_STATIONS`] stations.
    TooManyStations,
    NonFinite,
    Deviation(String),
    Cancelled,
}

impl WhiskError {
    pub fn code(&self) -> &'static str {
        match self {
            WhiskError::MissingNominal => "scan.sect.missing_nominal",
            WhiskError::MissingActual => "scan.sect.missing_actual",
            WhiskError::NoNormals => "scan.sect.no_normals",
            WhiskError::InvalidParameter(_) | WhiskError::TooManyStations => "scan.cmp.invalid_parameter",
            WhiskError::NonFinite => "scan.sect.non_finite",
            WhiskError::Deviation(_) => "scan.cmp.projection_failed",
            WhiskError::Cancelled => "scan.sect.cancelled",
        }
    }
}

impl std::fmt::Display for WhiskError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WhiskError::InvalidParameter(name) => write!(out, "{}: {name}", self.code()),
            WhiskError::NoNormals => {
                write!(out, "{}: the cloud has no normals; a max_angle of 180 degrees tests none", self.code())
            }
            WhiskError::TooManyStations => write!(out, "{}: spacing gives too many stations", self.code()),
            WhiskError::Deviation(detail) => write!(out, "{}: {detail}", self.code()),
            _ => out.write_str(self.code()),
        }
    }
}
impl std::error::Error for WhiskError {}

/// Lengths in metres, the angle in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WhiskParams {
    pub spacing: f64,
    pub max_distance: f64,
    pub max_angle: f64,
}

impl WhiskParams {
    pub const DEFAULT_MAX_ANGLE: f64 = 0.5;

    fn check(&self) -> Result<(), WhiskError> {
        let positive = |v: f64| v.is_finite() && v > 0.0;
        if !positive(self.spacing) {
            return Err(WhiskError::InvalidParameter("spacing"));
        }
        if !positive(self.max_distance) {
            return Err(WhiskError::InvalidParameter("max_distance"));
        }
        if !(0.0..=core::f64::consts::PI).contains(&self.max_angle) {
            return Err(WhiskError::InvalidParameter("max_angle"));
        }
        Ok(())
    }
}

/// One whisker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Station {
    /// The nominal curve of the plane it lies on.
    pub curve: u32,
    /// Arc length from the start of the curve in metres.
    pub arc: f64,
    pub position: V3,
    /// Unit in-plane normal out of the material; zero when the nominal has none there.
    pub normal: V3,
    /// Signed deviation in metres; `None` is `NO_MATCH`.
    pub value: Option<f64>,
}

impl Station {
    pub fn status(&self) -> DevStatus {
        if self.value.is_some() {
            DevStatus::Valid
        } else {
            DevStatus::NoMatch
        }
    }
}

/// Statistics of one plane in metres. The values are `None` without a valid station.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SectionStats {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub mean: Option<f64>,
    pub rms: Option<f64>,
    pub valid: u64,
    pub no_match: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaneComparison {
    pub stations: Vec<Station>,
    pub stats: SectionStats,
}

/// The stored comparison of a section element (REQ-SCAN.SECT.WHISK-001).
#[derive(Debug, Clone, PartialEq)]
pub struct SectionComparison {
    pub section_digest: Digest,
    pub params: WhiskParams,
    pub planes: Vec<PlaneComparison>,
}

impl SectionComparison {
    /// SHA-256 of `"FIDWHISK" | 1 | algorithm | section digest | spacing, distance, angle |
    /// planes`, little-endian, every list with its length.
    pub fn digest(&self) -> Digest {
        let mut h = Layout::new(b"FIDWHISK", 1);
        h.bytes(ALGORITHM.as_bytes());
        h.digest(&self.section_digest);
        h.all(&[self.params.spacing, self.params.max_distance, self.params.max_angle]);
        h.len(self.planes.len());
        for p in &self.planes {
            h.len(p.stations.len());
            for s in &p.stations {
                h.u64(u64::from(s.curve));
                h.f64(s.arc);
                h.all(&s.position);
                h.all(&s.normal);
                h.u8(s.status().byte());
                h.f64(s.value.unwrap_or(0.0));
            }
            for v in [p.stats.min, p.stats.max, p.stats.mean, p.stats.rms] {
                h.u8(u8::from(v.is_some()));
                h.f64(v.unwrap_or(0.0));
            }
            h.u64(p.stats.valid);
            h.u64(p.stats.no_match);
        }
        h.finish()
    }
}

/// Compares every plane of `section`; `frame` is the frame of its coordinates.
pub fn compare(
    section: &SectionElement,
    frame: FrameRef,
    params: &WhiskParams,
    cancel: &dyn Fn() -> bool,
) -> Result<SectionComparison, WhiskError> {
    params.check()?;
    let mut planes = Vec::with_capacity(section.planes.len());
    let mut left = MAX_STATIONS;
    // Everything that can be refused is, before any station is measured.
    let mut expected = 0.0;
    for p in &section.planes {
        let nominal = p.nominal.as_ref().ok_or(WhiskError::MissingNominal)?;
        match p.actual.as_ref().ok_or(WhiskError::MissingActual)? {
            Actual::Points(s) if s.normals.is_none() && params.max_angle < core::f64::consts::PI => {
                return Err(WhiskError::NoNormals);
            }
            _ => {}
        }
        for c in &nominal.curves {
            for (a, b) in (0..c.normals.len()).filter_map(|i| c.segment(i)) {
                expected += red::norm2(&sub(&b, &a)).map_err(|_| WhiskError::NonFinite)? / params.spacing;
            }
        }
    }
    if !expected.is_finite() || expected > MAX_STATIONS as f64 {
        return Err(WhiskError::TooManyStations);
    }
    for p in &section.planes {
        let stations = plane_stations(p, frame, params, &mut left, cancel)?;
        let stats = statistics(&stations)?;
        planes.push(PlaneComparison { stations, stats });
    }
    Ok(SectionComparison { section_digest: section.digest(), params: *params, planes })
}

fn statistics(stations: &[Station]) -> Result<SectionStats, WhiskError> {
    let values: Vec<f64> = stations.iter().filter_map(|s| s.value).collect();
    let mut st = SectionStats {
        valid: values.len() as u64,
        no_match: (stations.len() - values.len()) as u64,
        ..SectionStats::default()
    };
    let Some((&first, rest)) = values.split_first() else { return Ok(st) };
    let bad = |_| WhiskError::NonFinite;
    let (mut lo, mut hi) = (first, first);
    for &v in rest {
        lo = f::total_min(lo, v).map_err(bad)?;
        hi = f::total_max(hi, v).map_err(bad)?;
    }
    st.min = Some(lo);
    st.max = Some(hi);
    st.mean = Some(red::mean(&values).map_err(bad)?);
    st.rms = Some(f::sqrt(red::sum_sq(&values).map_err(bad)? / values.len() as f64).map_err(bad)?);
    Ok(st)
}

fn plane_stations(
    p: &PlaneSection,
    frame: FrameRef,
    params: &WhiskParams,
    left: &mut usize,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<Station>, WhiskError> {
    let nominal = p.nominal.as_ref().ok_or(WhiskError::MissingNominal)?;
    let target = match p.actual.as_ref().ok_or(WhiskError::MissingActual)? {
        Actual::Curves(c) => Target::Curves(boxes(c)),
        Actual::Points(s) => Target::Points(Grid::new(s, &p.frame, params)),
    };
    let dev = DevParams { method: Method::Normal, max_distance: params.max_distance, max_angle: params.max_angle };
    let mut out = Vec::new();
    for (index, curve) in nominal.curves.iter().enumerate() {
        let mut start = 0.0;
        let mut k = 0u64;
        for i in 0..curve.normals.len() {
            if cancel() {
                return Err(WhiskError::Cancelled);
            }
            let (a, b) = curve.segment(i).ok_or(WhiskError::NonFinite)?;
            let along_ab = sub(&b, &a);
            let len = red::norm2(&along_ab).map_err(|_| WhiskError::NonFinite)?;
            let end = start + len;
            let last = !curve.closed && i + 1 == curve.normals.len();
            let normal = station_normal(&p.plane.normal(), &along_ab, curve.normals.get(i));
            loop {
                let arc = k as f64 * params.spacing;
                if !(arc < end || (last && arc <= end)) {
                    break;
                }
                *left = left.checked_sub(1).ok_or(WhiskError::TooManyStations)?;
                if k % 256 == 255 && cancel() {
                    return Err(WhiskError::Cancelled);
                }
                let t = if len > 0.0 { (arc - start) / len } else { 0.0 };
                let position = along(&a, t, &along_ab);
                let value = match normal {
                    Some(n) => measure(&target, &position, &n, &p.plane.normal(), frame, params, &dev)?,
                    None => None,
                };
                out.push(Station { curve: index as u32, arc, position, normal: normal.unwrap_or([0.0; 3]), value });
                k += 1;
            }
            start = end;
        }
    }
    Ok(out)
}

/// `plane normal x tangent` on the side of `outward`.
fn station_normal(plane: &V3, tangent: &V3, outward: Option<&V3>) -> Option<V3> {
    let n = unit(&cross(plane, tangent))?;
    let side = dot(&n, outward?);
    if side > 0.0 {
        Some(n)
    } else if side < 0.0 {
        Some(n.map(|v| 0.0 - v))
    } else {
        None
    }
}

/// A run of consecutive segments of one curve and its bounding box.
struct Run<'a> {
    curve: &'a Curve,
    first: usize,
    count: usize,
    min: V3,
    max: V3,
}

enum Target<'a> {
    Curves(Vec<Run<'a>>),
    Points(Grid<'a>),
}

fn boxes(curves: &[Curve]) -> Vec<Run<'_>> {
    let mut out = Vec::new();
    for curve in curves {
        let n = curve.normals.len();
        for first in (0..n).step_by(RUN) {
            let count = (n - first).min(RUN);
            let mut run = Run { curve, first, count, min: [f64::INFINITY; 3], max: [f64::NEG_INFINITY; 3] };
            for (a, b) in (first..first + count).filter_map(|i| curve.segment(i)) {
                for p in [a, b] {
                    for (k, v) in p.into_iter().enumerate() {
                        if v < run.min[k] {
                            run.min[k] = v;
                        }
                        if v > run.max[k] {
                            run.max[k] = v;
                        }
                    }
                }
            }
            out.push(run);
        }
    }
    out
}

/// The deviation at one station, or `None` for `NO_MATCH`.
fn measure(
    target: &Target<'_>,
    at: &V3,
    normal: &V3,
    plane: &V3,
    frame: FrameRef,
    params: &WhiskParams,
    dev: &DevParams,
) -> Result<Option<f64>, WhiskError> {
    let tangent = cross(plane, normal);
    let found = match target {
        Target::Curves(runs) => nearest_crossing(runs, at, normal, &tangent, params.max_distance),
        Target::Points(grid) => grid.nearest(at, normal, &tangent, params),
    };
    let Some((point, actual_normal)) = found else { return Ok(None) };
    // An actual segment without a normal cannot pass an angle test.
    let actual_normal = match actual_normal {
        Some(n) if n == [0.0; 3] => return Ok(None),
        other => other,
    };
    let fail = |e: fid_scan_cmp::DevError| WhiskError::Deviation(e.to_string());
    let station = CurveStation::new(frame, *at, *normal).map_err(fail)?;
    match deviation(point, actual_normal, NominalRef::PlanarCurve(&station), dev).map_err(fail)? {
        DevResult::Valid(v) => Ok(Some(v)),
        _ => Ok(None),
    }
}

fn nearest_crossing(runs: &[Run<'_>], at: &V3, n: &V3, t: &V3, reach: f64) -> Option<(V3, Option<V3>)> {
    let mut best: Option<(f64, V3, V3)> = None;
    // Rounding slack of the box test, in metres.
    let pad = 1e-9;
    for run in runs {
        let limit = best.as_ref().map_or(reach, |b| b.0);
        if (0..3).any(|k| {
            let r = limit * n[k].abs() + pad;
            at[k] + r < run.min[k] || at[k] - r > run.max[k]
        }) {
            continue;
        }
        for i in run.first..run.first + run.count {
            let Some((a, b)) = run.curve.segment(i) else { continue };
            let (ca, cb) = (dot(&sub(&a, at), t), dot(&sub(&b, at), t));
            let hit = if (ca >= 0.0) != (cb >= 0.0) {
                along(&a, ca / (ca - cb), &sub(&b, &a))
            } else if !run.curve.closed && ca == 0.0 && i == 0 {
                a
            } else if !run.curve.closed && cb == 0.0 && i + 1 == run.curve.normals.len() {
                b
            } else {
                continue;
            };
            let d = dot(&sub(&hit, at), n).abs();
            if d <= reach && best.as_ref().is_none_or(|x| d < x.0) {
                best = Some((d, hit, run.curve.normals.get(i).copied().unwrap_or([0.0; 3])));
            }
        }
    }
    best.map(|(_, p, n)| (p, Some(n)))
}

/// The slab points in square cells as wide as a station can see.
struct Grid<'a> {
    slab: &'a Slab,
    frame: &'a Frame2d,
    reach: f64,
    /// Cell and point, sorted.
    cells: Vec<([i64; 2], usize)>,
}

impl<'a> Grid<'a> {
    fn new(slab: &'a Slab, frame: &'a Frame2d, params: &WhiskParams) -> Grid<'a> {
        // At least the diagonal of what a station sees, with room for rounding.
        let reach = 1.01 * (params.spacing / 2.0 + params.max_distance);
        let mut cells: Vec<_> = slab.points.iter().map(|p| cell(p, reach)).zip(0..).collect();
        cells.sort_unstable();
        Grid { slab, frame, reach, cells }
    }

    /// The point a station measures and its normal, which is `None` if the slab has none.
    fn nearest(&self, at: &V3, n: &V3, t: &V3, params: &WhiskParams) -> Option<(V3, Option<V3>)> {
        let flat = |v: &V3| [dot(v, &self.frame.x), dot(v, &self.frame.y)];
        let (s, n, t) = (self.frame.to_2d(at), flat(n), flat(t));
        let half = params.spacing / 2.0;
        let [x, y] = cell(&s, self.reach);
        let mut best: Option<(f64, usize)> = None;
        for column in x.saturating_sub(1)..=x.saturating_add(1) {
            let (low, high) = ([column, y.saturating_sub(1)], [column, y.saturating_add(1)]);
            let first = self.cells.partition_point(|c| c.0 < low);
            for &(_, i) in self.cells.iter().skip(first).take_while(|c| c.0 <= high) {
                let p = self.slab.points.get(i)?;
                let d = [p[0] - s[0], p[1] - s[1]];
                let across = d[0] * t[0] + d[1] * t[1];
                let out = d[0] * n[0] + d[1] * n[1];
                if across.abs() > half || out.abs() > params.max_distance || self.normal(i) == Some([0.0; 3]) {
                    continue;
                }
                let r = d[0] * d[0] + d[1] * d[1];
                if best.is_none_or(|b| r < b.0 || (r == b.0 && i < b.1)) {
                    best = Some((r, i));
                }
            }
        }
        let (_, i) = best?;
        Some((self.frame.to_3d(*self.slab.points.get(i)?), self.normal(i)))
    }

    fn normal(&self, i: usize) -> Option<V3> {
        self.slab.normals.as_ref()?.get(i).copied()
    }
}

/// The cast saturates, which only makes the outermost cells larger.
fn cell(p: &[f64; 2], size: f64) -> [i64; 2] {
    p.map(|v| (v / size).floor() as i64)
}
