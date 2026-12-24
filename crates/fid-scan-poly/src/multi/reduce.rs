//! Which scan represents the surface where registered scans overlap. Spec node
//! `SCAN.POLY.MULTI.REDUCE`.
//!
//! Space is divided into cells of edge `d` (the overlap distance of the map) from the lowest corner
//! of all scans together. In a cell every scan with a point there gets a score by the [`Rule`]; the
//! best scan keeps all its points of the cell, and a point of another scan is discarded exactly when
//! the overlap map marks it overlapping with that best scan.
//!
//! # Scores
//!
//! Sums run over the points of the scan in the cell in index order.
//!
//! * [`Rule::IncidenceAngle`]: mean `|n . u|`, with `n` the point normal and `u` the unit vector to
//!   the sensor origin, over the points that have a normal and are not at the origin. Higher is better.
//! * [`Rule::SensorDistance`]: mean distance to the sensor origin. Lower is better.
//! * [`Rule::LocalNoise`]: RMS distance to the least-squares plane of the points. Lower is better.
//!   Fewer than [`MIN_PLANE_POINTS`] points, or points on one line, say nothing about noise.
//!
//! A scan that cannot be scored in a cell comes after every scan that can. Ties, and cells in which no
//! scan can be scored, go to the lowest scan. [`Reduced::unscored_cells`] counts the cells of several
//! scans in which none could be scored: many of them mean that `d` is too small for the rule.
use super::overlap::{OverlapMap, ScanView};
use crate::prep::{cell_of, morton, PolyError, PLANE_RANK_TOL};
use fid_num::la::{sym_eig, LaError, Mat};
use std::cmp::Ordering;

/// Fewest points a plane is fitted to: three always lie on one.
pub const MIN_PLANE_POINTS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    IncidenceAngle,
    SensorDistance,
    LocalNoise,
}
impl Rule {
    /// The rule of a name; there is no default (`scan.poly.rule_required`).
    pub fn named(name: Option<&str>) -> Result<Self, PolyError> {
        match name.ok_or(PolyError::RuleRequired)? {
            "incidence_angle" => Ok(Self::IncidenceAngle),
            "sensor_distance" => Ok(Self::SensorDistance),
            "local_noise" => Ok(Self::LocalNoise),
            _ => Err(PolyError::InvalidParameter { name: "rule", reason: "not a rule name" }),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IncidenceAngle => "incidence_angle",
            Self::SensorDistance => "sensor_distance",
            Self::LocalNoise => "local_noise",
        }
    }
    fn needs_origin(self) -> bool {
        self != Self::LocalNoise
    }
}

/// A scan and where its sensor stood, if that is known.
#[derive(Clone, Copy)]
pub struct SensedScan<'a> {
    pub view: &'a dyn ScanView,
    pub origin: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanContribution {
    pub kept: u64,
    pub discarded: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reduced {
    /// The ascending rows each scan keeps.
    pub kept: Vec<Vec<u64>>,
    pub contributions: Vec<ScanContribution>,
    pub rule: Rule,
    pub d: f64,
    pub grid_origin: [f64; 3],
    /// Cells of two or more scans in which no scan could be scored.
    pub unscored_cells: u64,
}

const BROKEN: PolyError = PolyError::Inconsistent;

/// Reduces `scans`, whose overlap is `overlap`, to one scan per region.
pub fn reduce(scans: &[SensedScan<'_>], overlap: &OverlapMap, rule: Rule) -> Result<Reduced, PolyError> {
    let same = |(s, o): (&SensedScan<'_>, &super::overlap::ScanOverlap)| s.view.point_count() == o.sets.len() as u64;
    if scans.is_empty() || scans.len() != overlap.scans.len() || !scans.iter().zip(&overlap.scans).all(same) {
        return Err(PolyError::InvalidParameter { name: "overlap", reason: "not the overlap of these scans" });
    }
    if rule.needs_origin() {
        if let Some(scan) = scans.iter().position(|s| s.origin.is_none_or(|o| !o.iter().all(|v| v.is_finite()))) {
            return Err(PolyError::MissingSensorOrigin { scan });
        }
    }
    let mut low: Option<[f64; 3]> = None;
    for s in scans {
        for i in 0..s.view.point_count() {
            let p = s.view.point(i)?.position;
            low = Some(low.map_or(p, |l| std::array::from_fn(|k| if p[k] < l[k] { p[k] } else { l[k] })));
        }
    }
    let grid_origin = low.unwrap_or([0.; 3]);
    // (cell, scan, row), sorted: a cell is one run, and in it a scan is one run in row order.
    let mut rows: Vec<(u128, usize, u64)> = Vec::new();
    let total = scans.iter().map(|s| s.view.point_count()).sum::<u64>();
    rows.try_reserve_exact(usize::try_from(total).map_err(|_| PolyError::Allocation)?)
        .map_err(|_| PolyError::Allocation)?;
    for (s, scan) in scans.iter().enumerate() {
        for i in 0..scan.view.point_count() {
            rows.push((morton(cell_of(scan.view.point(i)?.position, grid_origin, overlap.d)?), s, i));
        }
    }
    rows.sort_unstable();
    let mut kept: Vec<Vec<u64>> = vec![Vec::new(); scans.len()];
    let mut contributions = vec![ScanContribution::default(); scans.len()];
    let mut unscored_cells = 0;
    for cell in rows.chunk_by(|a, b| a.0 == b.0) {
        let mut best: Option<(usize, Option<f64>)> = None;
        let mut several = false;
        for run in cell.chunk_by(|a, b| a.1 == b.1) {
            let &(_, s, _) = run.first().ok_or(BROKEN)?;
            several |= best.is_some();
            // A cell of one scan needs no score.
            let score = if run.len() == cell.len() { None } else { score(scans.get(s).ok_or(BROKEN)?, run, rule)? };
            if best.is_none_or(|(_, b)| better(score, b)) {
                best = Some((s, score));
            }
        }
        let (winner, score) = best.ok_or(BROKEN)?;
        unscored_cells += u64::from(several && score.is_none());
        let winner_id = u32::try_from(winner).map_err(|_| BROKEN)?;
        for &(_, s, i) in cell {
            let sets = &overlap.scans.get(s).ok_or(BROKEN)?.sets;
            let row = usize::try_from(i).map_err(|_| BROKEN)?;
            let count = contributions.get_mut(s).ok_or(BROKEN)?;
            if s != winner && sets.contains(row, winner_id).ok_or(BROKEN)? {
                count.discarded += 1;
            } else {
                count.kept += 1;
                kept.get_mut(s).ok_or(BROKEN)?.push(i);
            }
        }
    }
    for k in &mut kept {
        k.sort_unstable();
    }
    Ok(Reduced { kept, contributions, rule, d: overlap.d, grid_origin, unscored_cells })
}

/// Whether score `a` beats `b`; scores are oriented so that lower is better.
fn better(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.total_cmp(&b) == Ordering::Less,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The score of a scan's points `run` in one cell, lower is better; `None` when they have none.
fn score(scan: &SensedScan<'_>, run: &[(u128, usize, u64)], rule: Rule) -> Result<Option<f64>, PolyError> {
    if rule == Rule::LocalNoise {
        return noise(scan, run);
    }
    let origin = scan.origin.ok_or(BROKEN)?;
    let (mut sum, mut n) = (0., 0u64);
    for &(_, _, i) in run {
        let p = scan.view.point(i)?;
        let to = sub(origin, p.position);
        let distance = fid_num::f::sqrt(dot(to, to))?;
        if rule == Rule::SensorDistance {
            sum += distance;
            n += 1;
        } else if let (Some(normal), true) = (p.normal, distance > 0.) {
            sum -= (dot(normal, to) / distance).abs();
            n += 1;
        }
    }
    Ok((n > 0 && sum.is_finite()).then_some(sum / n as f64))
}

fn noise(scan: &SensedScan<'_>, run: &[(u128, usize, u64)]) -> Result<Option<f64>, PolyError> {
    if run.len() < MIN_PLANE_POINTS {
        return Ok(None);
    }
    let first = scan.view.point(run.first().ok_or(BROKEN)?.2)?.position;
    let n = run.len() as f64;
    let mut points = Vec::with_capacity(run.len());
    let mut mean = [0.; 3];
    for &(_, _, i) in run {
        // Relative to the first point, so that a far-away part loses nothing.
        let q = sub(scan.view.point(i)?.position, first);
        for (m, v) in mean.iter_mut().zip(q) {
            *m += v;
        }
        points.push(q);
    }
    let mean = mean.map(|v| v / n);
    let mut c = [[0.; 3]; 3];
    for q in &mut points {
        *q = sub(*q, mean);
        for (row, a) in c.iter_mut().zip(*q) {
            for (cell, b) in row.iter_mut().zip(*q) {
                *cell += a * b;
            }
        }
    }
    let eig = match sym_eig(&Mat::from_rows(&c)?, PLANE_RANK_TOL) {
        Ok(e) => e,
        Err(e) if LaError::of(&e) == Some(LaError::Subnormal) => return Ok(None),
        Err(e) => return Err(PolyError::Numeric(e)),
    };
    if eig.diag().rank < 2 {
        return Ok(None);
    }
    let v = eig.vectors();
    let normal = [v.get(0, 0)?, v.get(1, 0)?, v.get(2, 0)?];
    let mut sum = 0.;
    for q in &points {
        let e = dot(*q, normal);
        sum += e * e;
    }
    Ok(Some(fid_num::f::sqrt(sum / n)?))
}
