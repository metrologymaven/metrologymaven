//! Simultaneous point-to-plane registration in a common world frame.
mod rows;
use crate::{
    overlap_fraction, pair_graph, stride_sample, write_registered, CloudProjection, NewCloudVersion,
    OrientedCloudTarget, PairGraph, PairResiduals, PairStat, RegError, RegistrationReport, ScanInput, SolverSummary,
};
use fid_align_solve::{StopCriteria, StopMonitor};
use fid_geo_dist::ProjectionOptions;
use fid_geo_frame::{Rigid, Transform};
use fid_geo_types::GeometryElement;
use fid_kci::AlgorithmId;
use fid_num::f;
use fid_types::CommandId;
use rows::Rows;
type V3 = [f64; 3];
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
pub enum Error {
    Invalid,
    Disconnected(Vec<Vec<u32>>),
    Insufficient(usize),
    Numeric,
    /// The caller asked to stop.
    Cancelled,
    Registration(RegError),
}
impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid => "scan.cloud.invalid_parameter",
            Self::Disconnected(_) => "scan.cloud.reg_disconnected",
            Self::Insufficient(_) => "insufficient_correspondences",
            Self::Numeric => "nan_in_iteration",
            Self::Cancelled => "scan.cloud.cancelled",
            Self::Registration(e) => e.code(),
        }
    }
}
impl From<RegError> for Error {
    fn from(e: RegError) -> Self {
        match e {
            RegError::Disconnected { components, .. } => Self::Disconnected(components),
            _ => Self::Registration(e),
        }
    }
}
fn numeric<E>(_: E) -> Error {
    Error::Numeric
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gauge {
    Fixed(usize),
    GroupFrame,
}
#[derive(Clone, Debug)]
pub struct Params {
    pub gauge: Gauge,
    pub overlap_distance: f64,
    pub min_overlap: f64,
    pub max_samples_per_edge: u64,
    pub max_corr_distance: f64,
    pub stop: StopCriteria,
    pub accept_not_converged: bool,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            gauge: Gauge::Fixed(0),
            overlap_distance: 0.005,
            min_overlap: 0.1,
            max_samples_per_edge: 20000,
            max_corr_distance: 0.005,
            stop: Default::default(),
            accept_not_converged: false,
        }
    }
}
#[derive(Debug)]
pub struct Registered {
    pub report: RegistrationReport,
    pub versions: Vec<NewCloudVersion>,
    pub gauge: Gauge,
    pub last_steps: Vec<[f64; 6]>,
}

fn norm([x, y, z]: V3) -> Result<f64> {
    f::sqrt(x * x + y * y + z * z).map_err(numeric)
}
fn increment(step: [f64; 6]) -> Result<(Transform, f64, f64)> {
    let [tx, ty, tz, x, y, z] = step;
    let t = [tx, ty, tz];
    let angle = norm([x, y, z])?;
    let (s, c) = if angle < 1e-8 {
        (1., 0.5)
    } else {
        (f::sin(angle).map_err(numeric)? / angle, (1. - f::cos(angle).map_err(numeric)?) / (angle * angle))
    };
    let r = [
        [1. - c * (y * y + z * z), c * x * y - s * z, c * x * z + s * y],
        [c * x * y + s * z, 1. - c * (x * x + z * z), c * y * z - s * x],
        [c * x * z - s * y, c * y * z + s * x, 1. - c * (x * x + y * y)],
    ];
    Ok((Transform::Rigid(Rigid::new(r, t).map_err(numeric)?), norm(t)?, angle))
}

struct Problem<'a> {
    scans: &'a [ScanInput<'a>],
    targets: Vec<OrientedCloudTarget>,
    graph: PairGraph,
    params: &'a Params,
    cancelled: &'a dyn Fn() -> bool,
}
struct Iteration {
    objective: f64,
    rows: Rows,
    pairs: Vec<PairStat>,
}
impl Problem<'_> {
    fn evaluate(&self, poses: &[Transform], final_stats: bool) -> Result<Iteration> {
        let p = self.params;
        let mut rows = Rows::new(poses.len(), p.gauge)?;
        let mut counts = vec![0usize; poses.len()];
        let mut pairs = Vec::new();
        let mut sum = 0.;
        let mut total = 0;
        let options = ProjectionOptions { max_distance: Some(p.max_corr_distance), ..Default::default() };
        for &(a, b) in self.graph.edges() {
            for (i, j) in [(a as usize, b as usize), (b as usize, a as usize)] {
                let inv = poses[j].inverse().map_err(numeric)?;
                let relative = inv.compose(&poses[i]).map_err(numeric)?;
                let cloud = self.scans[i].cloud;
                let sample = stride_sample(cloud.len(), p.max_samples_per_edge)?;
                let mut sq = 0.;
                let mut max = 0.;
                let mut n = 0;
                for pos in 0..sample.sample_len() {
                    if pos.is_multiple_of(1024) && (self.cancelled)() {
                        return Err(Error::Cancelled);
                    }
                    let point = cloud.point(sample.index(pos).ok_or(Error::Invalid)?).ok_or(Error::Invalid)?;
                    let local = relative.apply_point(&point).map_err(numeric)?;
                    let target = &self.targets[j];
                    let CloudProjection::Hit(hit) = target.closest(local, &options).map_err(numeric)? else { continue };
                    let r = hit.signed_distance;
                    if !final_stats {
                        let w = poses[i].apply_point(&point).map_err(numeric)?;
                        let normal = poses[j]
                            .apply_dir(&target.normal_at(hit.entity_id).ok_or(Error::Invalid)?)
                            .map_err(numeric)?;
                        rows.add(i, j, w, normal, r)?;
                    }
                    n += 1;
                    sq += r * r;
                    if r.abs().total_cmp(&max).is_gt() {
                        max = r.abs();
                    }
                }
                total += n;
                sum += sq;
                counts[i] += n as usize;
                counts[j] += n as usize;
                if final_stats && n > 0 {
                    let Transform::Rigid(r) = relative else { return Err(Error::Numeric) };
                    let overlap =
                        overlap_fraction(cloud, &r, &self.targets[j], p.overlap_distance, p.max_samples_per_edge)?;
                    pairs.push(PairStat::new(
                        i as u32,
                        j as u32,
                        p.overlap_distance,
                        &overlap,
                        PairResiduals {
                            rms_m: f::sqrt(sq / n as f64).map_err(numeric)?,
                            max_m: max,
                            n,
                            no_hit: sample.sample_len() - n,
                            no_normal: 0,
                            rejected: 0,
                        },
                    )?);
                }
            }
        }
        for (i, &count) in counts.iter().enumerate() {
            if count < 6 && p.gauge != Gauge::Fixed(i) {
                return Err(Error::Insufficient(i));
            }
        }
        if total < (poses.len() as u64 - 1) * 6 {
            return Err(Error::Insufficient(0));
        }
        Ok(Iteration { objective: sum / total as f64, rows, pairs })
    }
}

pub fn register_global(scans: &[ScanInput<'_>], p: &Params) -> Result<Registered> {
    solve(scans, scans, p, &|| false)
}

/// `c` with the partial channel `n` as dense normals. Invalid slots are filled only to satisfy the
/// dense representation: graph construction and ICP index exactly the set bits of `n.valid`.
pub fn filled(
    c: &fid_geo_types::PointCloud,
    n: &crate::process::normals::Normals,
) -> std::result::Result<fid_geo_types::PointCloud, fid_geo_types::GeoTypeError> {
    let mut attrs = c.attributes().clone();
    attrs.normal = Some(std::array::from_fn(|k| n.vectors.iter().map(|v| v.unwrap_or([0., 0., 1.])[k]).collect()));
    fid_geo_types::PointCloud::new(c.frame(), c.buffer().clone(), attrs)
}

/// Valid normals may live beside a measured cloud. Only marked targets are
/// used by the overlap graph and ICP. The report and registered versions refer
/// to the original measured clouds, never the dense scratch representation.
pub fn register_partial(
    scans: &[ScanInput<'_>],
    partial: &[Option<&crate::process::normals::Normals>],
    p: &Params,
    cancelled: &dyn Fn() -> bool,
) -> Result<Registered> {
    if partial.len() != scans.len() {
        return Err(Error::Invalid);
    }
    let mut scratch = Vec::with_capacity(scans.len());
    for (scan, channel) in scans.iter().zip(partial) {
        let Some(n) = channel else {
            scratch.push(None);
            continue;
        };
        let c = scan.cloud;
        if n.input_digest != fid_geo_types::digest_point_cloud(c).into()
            || &n.valid != scan.valid
            || n.vectors.len() as u64 != c.len()
            || n.vectors.iter().enumerate().any(|(i, v)| v.is_some() != n.valid.get(i as u64))
        {
            return Err(Error::Invalid);
        }
        scratch.push(Some(filled(c, n).map_err(|_| Error::Invalid)?));
    }
    let targets = scans
        .iter()
        .zip(&scratch)
        .map(|(scan, data)| ScanInput { cloud: data.as_ref().unwrap_or(scan.cloud), valid: scan.valid })
        .collect::<Vec<_>>();
    solve(&targets, scans, p, cancelled)
}

fn solve(
    scans: &[ScanInput<'_>],
    origins: &[ScanInput<'_>],
    p: &Params,
    cancelled: &dyn Fn() -> bool,
) -> Result<Registered> {
    if scans.len() < 3
        || matches!(p.gauge,Gauge::Fixed(i) if i>=scans.len())
        || !p.max_corr_distance.is_finite()
        || p.max_corr_distance <= 0.
    {
        return Err(Error::Invalid);
    }
    p.stop.validate().map_err(|_| Error::Invalid)?;
    let graph = pair_graph(
        scans,
        &vec![Rigid::IDENTITY; scans.len()],
        p.overlap_distance,
        p.min_overlap,
        p.max_samples_per_edge,
    )?;
    if graph.components().len() != 1 {
        return Err(Error::Disconnected(graph.components().to_vec()));
    }
    let targets =
        scans.iter().map(|s| OrientedCloudTarget::new(s.cloud, s.valid)).collect::<std::result::Result<_, _>>()?;
    let problem = Problem { scans, targets, graph, params: p, cancelled };
    let mut poses = vec![Transform::Rigid(Rigid::IDENTITY); scans.len()];
    let mut best = poses.clone();
    let mut current = problem.evaluate(&poses, false)?;
    let mut monitor = StopMonitor::new(p.stop, current.objective).map_err(|_| Error::Invalid)?;
    let (verdict, last_steps) = loop {
        let steps = current.rows.solve()?;
        let (mut dt, mut dr) = (0., 0.);
        for (pose, &step) in poses.iter_mut().zip(&steps) {
            let (inc, t, r) = increment(step)?;
            *pose = inc.compose(pose).map_err(numeric)?;
            if t.total_cmp(&dt).is_gt() {
                dt = t;
            }
            if r.total_cmp(&dr).is_gt() {
                dr = r;
            }
        }
        current = problem.evaluate(&poses, false)?;
        let iteration = monitor.last_iteration() + 1;
        let verdict = monitor.update(iteration, dt, dr, current.objective).map_err(numeric)?;
        if monitor.best().0 == iteration {
            best.clone_from(&poses);
        }
        if verdict.is_terminal() {
            if monitor.outcome().is_some_and(|o| o.pose_iteration() != iteration) {
                poses = best;
            }
            break (verdict, steps);
        }
    };
    let last = problem.evaluate(&poses, true)?;
    let inputs = origins.iter().map(|s| GeometryElement::PointCloud(s.cloud.clone())).collect::<Vec<_>>();
    let frame = scans[0].cloud.frame();
    let summary = SolverSummary {
        algorithm: AlgorithmId::parse("scan.reg.global_p2plane@1.0.0").map_err(numeric)?,
        verdict,
        pairs: last.pairs,
        global_rms_m: f::sqrt(last.objective).map_err(numeric)?,
    };
    let report = RegistrationReport::new(
        &CommandId::parse("cloud.register_global@1").map_err(numeric)?,
        &inputs,
        &poses,
        frame,
        &problem.graph,
        summary,
    )?;
    let versions = write_registered(&inputs, &poses, &report, frame, p.accept_not_converged)?;
    Ok(Registered { report, versions, gauge: p.gauge, last_steps })
}
