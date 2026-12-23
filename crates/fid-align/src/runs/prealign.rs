//! Automatic prealignment: [`prealign`], the pure function other domains call (REQ-ALN.PRE.GLOBAL.CMD-006),
//! and `align.run_prealign@1`, which stores its result (spec node `ALN.PRE.GLOBAL.CMD`).
//!
//! Both sides are thinned to one sample per voxel, poses are proposed without a start, each is refined
//! and scored on the reference surface, and the hints decide what is left (`fid_align_solve::pre_sample`,
//! [`pre_hypo`](fid_align_solve::pre_hypo), [`pre_score`](fid_align_solve::pre_score),
//! [`pre_ambig`](fid_align_solve::pre_ambig)). When several poses fit alike the alignment takes the best
//! one with status `ambiguous` and lists the others; `candidate_index` takes one of the list instead.
//! Nothing here chooses silently.
//!
//! The result rests on starting values that are not tuned yet (interpretation: provisional
//! `[unverified]`), which the member `provisional` says.

use super::{
    count,
    fitted::{look, Fitted, Held},
    number,
    places::{looks_the_same, Motion},
    relative, value_digest, Call, Solved,
};
use crate::{
    element::{id_value, obj},
    rps_run::Surface,
    workspace::{arr, field, id, string, text, vector, EditError, Fields, R},
    AlignmentDiagnostics, AlignmentStatus, ElementRef, ParamSet,
};
use fid_align_solve::{
    correspond, filter_candidates,
    pre_ambig::{AmbigKind, AmbigOptions, AmbigOutcome, AxisSet, PrealignHints, Symmetry, UpHint},
    pre_hypo::{generate, HypoParams, Hypotheses, Hypothesis},
    pre_sample::{sample, PointView, SampleParams, SampleSource, SampledCloud},
    pre_score::{score, ScoreParams, Scored, ScoredCandidate, MAX_CANDIDATES},
    CorrOptions, CorrReason, Disposition, Entry, EntryKind, EntryRef, Reference, RejectReason, ReportBuilder,
    ResidualReport,
};
use fid_canon::CValue as V;
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PointIndex;
use fid_geo_types::{PointBuffer, PointSet};
use std::sync::atomic::{AtomicBool, Ordering};

/// Registry command ID of the automatic prealignment.
pub const PREALIGN_CMD: &str = "align.run_prealign@1";
/// The algorithm ID of the whole search. The method that proposed the pose is in the record.
pub const PREALIGN_ALGORITHM_ID: &str = "align.prealign.global@1.1.0";
const MAX_WORKERS: usize = 16;
/// The best candidates are refined again with this limit. Within the ten steps of the first pass some stop on
/// the way to a pose that others reach, are not merged with it, and a part without a symmetry looks
/// ambiguous.
const SECOND_PASS_ITERATIONS: u64 = 50;
/// How many candidates of the first pass go into the second, at least.
const SECOND_PASS: usize = 16;
/// The last judgement counts samples within this many trimmed RMS of the best candidate, between
/// [`MIN_FACTOR`] voxels and the two of the first pass. On a small or coarsely sampled part two voxels hold
/// wrong poses too, and then they would all look alike.
const RMS_FACTOR: f64 = 4.0;
const MIN_FACTOR: f64 = 0.25;
const PARAMS: [&str; 12] = [
    "allowed_axes",
    "candidate_index",
    "k_candidates",
    "measured",
    "parent",
    "reference",
    "roi",
    "seed",
    "symmetry",
    "up",
    "up_tolerance",
    "voxel_size",
];

/// What [`prealign`] runs with.
#[derive(Debug, Clone, PartialEq)]
pub struct PrealignParams {
    pub seed: u64,
    /// Candidates to keep, `1..=64`.
    pub k: usize,
    pub hints: PrealignHints,
    /// Take the candidate of this rank.
    pub candidate_index: Option<usize>,
    /// Metres; `None` takes 1 % of the diagonal of the reference box.
    pub voxel_size: Option<f64>,
    /// Worker threads; does not change the result.
    pub threads: usize,
}

impl Default for PrealignParams {
    fn default() -> PrealignParams {
        PrealignParams {
            seed: 0,
            k: 8,
            hints: PrealignHints::default(),
            candidate_index: None,
            voxel_size: None,
            threads: 1,
        }
    }
}

/// The candidates of one search and how they came about.
#[derive(Debug, Clone, PartialEq)]
pub struct CandidateSet {
    pub scored: Scored,
    pub outcome: AmbigOutcome,
    pub voxel_size_m: f64,
    /// The distance within which a sample counted in the last judgement.
    pub inlier_radius_m: f64,
    /// Measured and reference samples.
    pub samples: (usize, usize),
    /// Mutually nearest descriptors.
    pub matches: usize,
    pub warnings: Vec<&'static str>,
    /// Candidates whose second refinement was refused.
    pub refused_late: usize,
    /// The distances of the measured samples to the reference at the pose that was taken.
    pub report: ResidualReport,
    /// How the scan lies at that pose, and the part of the reference that it covers.
    pub fitted: Fitted,
    pub covered: f64,
    /// In how many other poses that fit as well the whole reference looks the same; 0 when it does not in one of them.
    pub alike: usize,
}

impl CandidateSet {
    /// The candidate the outcome takes: the best one, or the one the caller chose.
    pub fn taken(&self) -> Option<&ScoredCandidate> {
        let rank = self.outcome.selected().first()?;
        self.scored.candidates.get(self.outcome.ranked().get(*rank)?.index)
    }
}

/// The scan stays further from the reference, even at the best pose, than a scan of the same part would:
/// the trimmed RMS is above [`POOR_RMS`] voxels.
pub const POOR_FIT: &str = "poor_fit";
/// `[unverified]`: chosen on synthetic parts, not calibrated.
const POOR_RMS: f64 = 0.25;

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

fn distances(
    samples: &SampledCloud,
    target: Reference<'_, '_, '_>,
    surface: &Surface,
    pose: &Rigid,
    cancel: &AtomicBool,
) -> R<ResidualReport> {
    let failed = |_| EditError::new("nan_input");
    let mut moved = Vec::with_capacity(samples.samples().len());
    for s in samples.samples() {
        moved.push(Transform::Rigid(*pose).apply_point(&s.position()).map_err(failed)?);
    }
    let moved = PointSet::from_points(surface.frame, &moved).map_err(|_| EditError::new("nan_input"))?;
    let options = CorrOptions { max_distance: None, patches: None, threads: 1 };
    let found = correspond(&moved, target, &options, cancel).map_err(|e| refused(e.code(), &e.to_string()))?;
    let c = found.correspondences();
    let mut report = ReportBuilder::new();
    let rejected = |e: fid_align_solve::ReportError| EditError::new(e.code());
    for (i, (s, reason)) in samples.samples().iter().zip(&c.reason).enumerate() {
        let used = matches!(reason, CorrReason::Hit | CorrReason::NormalUndefined(_));
        let entry = Entry {
            // The point of the scan that stands for its voxel.
            reference: EntryRef { input: 0, item: s.source_index() },
            kind: EntryKind::Point,
            residual_m: if used { c.dist.get(i).copied().unwrap_or(0.0) } else { 0.0 },
            vector_m: None,
            weight: None,
        };
        let disposition = if used {
            Disposition::Used
        } else {
            Disposition::Rejected(RejectReason::new(reason.code()).map_err(rejected)?)
        };
        report.push(entry, disposition).map_err(rejected)?;
    }
    report.finish().map_err(rejected)
}

/// The part of the samples of the reference that have one of the scan within two voxels.
fn covered(scan: &SampledCloud, reference: &SampledCloud, pose: &Rigid) -> R<f64> {
    let failed = |_| EditError::new("nan_input");
    let mut moved = Vec::with_capacity(scan.samples().len());
    for s in scan.samples() {
        moved.push(Transform::Rigid(*pose).apply_point(&s.position()).map_err(failed)?);
    }
    let points = PointBuffer::from_points(&moved);
    let index = PointIndex::build(&points, 1).map_err(|e| refused("not_judged", &e.to_string()))?;
    let near = 2.0 * scan.voxel_size();
    let mut found = 0usize;
    for s in reference.samples() {
        let nearest = index.knn(s.position(), 1).map_err(|e| refused("not_judged", &e.to_string()))?;
        let p = nearest.first().and_then(|n| points.point(n.index));
        let q = s.position();
        found += usize::from(p.is_some_and(|p| {
            let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
            d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= near * near
        }));
    }
    Ok(found as f64 / reference.samples().len().max(1) as f64)
}

/// Finds the pose that brings `measured` onto `reference` without a start (module docs). Class D2: the seed
/// is the only randomness.
///
/// Setting `cancel` ends it with `cancelled`.
pub fn prealign(
    measured: &PointSet,
    reference: &Surface,
    params: &PrealignParams,
    cancel: &AtomicBool,
) -> R<CandidateSet> {
    let go_on = || if cancel.load(Ordering::Acquire) { Err(EditError::new("cancelled")) } else { Ok(()) };
    let extent = reference.mesh.aabb().map_err(|e| refused("unsupported_reference", &e.to_string()))?;
    let part;
    let points = match &params.hints.roi {
        None => measured,
        Some(roi) => {
            let picked: Option<Vec<_>> = roi.iter().map(|i| measured.point(*i)).collect();
            let picked = picked.ok_or_else(|| refused("invalid_hints", "roi: no such point"))?;
            part = PointSet::from_points(measured.frame(), &picked).map_err(|_| EditError::new("nan_input"))?;
            &part
        }
    };
    let (mut from, mut to) = (SampleParams::measured(extent), SampleParams::reference(extent));
    if let Some(v) = params.voxel_size {
        (from, to) = (from.with_voxel(v), to.with_voxel(v));
    }
    let failed = |e: fid_align_solve::pre_sample::SampleError| refused(e.code(), &e.to_string());
    let a = sample(&SampleSource::Cloud(PointView::of_set(points)), &from, params.seed).map_err(failed)?;
    let b = sample(&SampleSource::Mesh(&reference.mesh), &to, params.seed).map_err(failed)?;
    let threads = params.threads;
    let Hypotheses { list, matches, mut warnings } =
        generate(&a, &b, &HypoParams { threads, ..HypoParams::default() }, params.seed)
            .map_err(|e| refused(e.code(), &e.to_string()))?;
    let mesh = MeshTarget::new(&reference.mesh, &reference.bvh);
    let sign = mesh
        .map_err(|e| refused("unsupported_reference", &e.to_string()))
        .and_then(|m| SignTarget::new(m).map_err(|e| refused("unsupported_reference", &e.to_string())))?;
    let target = Reference::Mesh(&sign);
    if params.k == 0 || params.k > MAX_CANDIDATES {
        return Err(refused("invalid_k", "k_candidates is not in 1..=64"));
    }
    go_on()?;
    let judge = |list: &[Hypothesis], options: ScoreParams| {
        let scored = score(list, &a, target, reference.frame, &extent, &options, cancel);
        go_on()?;
        scored.map_err(|e| refused(e.code(), &e.to_string()))
    };
    let wide = ScoreParams { k: params.k.max(SECOND_PASS), threads, ..ScoreParams::default() };
    let first = judge(&list, wide)?;
    let proposals = |of: &Scored| -> Vec<Hypothesis> {
        of.candidates.iter().map(|c| Hypothesis { pose: c.candidate.pose, inliers: 0, method: c.method }).collect()
    };
    let deep = ScoreParams { refine_iterations: SECOND_PASS_ITERATIONS, ..wide };
    let second = judge(&proposals(&first), deep)?;
    let best = second.candidates.first().map_or(0.0, |c| c.trimmed_rms_m);
    let inlier_factor = (RMS_FACTOR * best / a.voxel_size()).clamp(MIN_FACTOR, wide.inlier_factor);
    let mut scored = judge(&proposals(&second), ScoreParams { inlier_factor, ..deep })?;
    // Indexes are those of the first list of hypotheses; a candidate refused only later is counted, not listed.
    let refused_late = second.dropped.len() + scored.dropped.len();
    scored.merged += first.merged + second.merged;
    scored.dropped = first.dropped;
    let (low, high) = (extent.min(), extent.max());
    let mut choice = AmbigOptions::new(std::array::from_fn(|k| 0.5 * low[k] + 0.5 * high[k]));
    choice.candidate_index = params.candidate_index;
    // The region of interest did its work on the points.
    let hints = PrealignHints { roi: None, ..params.hints.clone() };
    let list: Vec<_> = scored.candidates.iter().map(|c| c.candidate).collect();
    if list.is_empty() {
        return Err(refused("no_candidate", "no hypothesis could be refined onto the reference"));
    }
    let outcome = filter_candidates(&list, &hints, choice).map_err(|e| refused(e.code(), &e.to_string()))?;
    let taken = outcome.candidates().first().copied().ok_or_else(|| EditError::new("no_candidate"))?;
    let report = distances(&a, target, reference, &taken.candidate.pose, cancel)?;
    // The pose that is taken is the one to judge: a hint or the caller may have passed over the best.
    let rms = scored.candidates.get(taken.index).map_or(best, |c| c.trimmed_rms_m);
    if rms > POOR_RMS * a.voxel_size() {
        warnings.push(POOR_FIT);
    }
    let fitted = look((points, None), (target, reference.frame, None), (&taken.candidate.pose, &Held::free()), cancel)?;
    let covered = covered(&a, &b, &taken.candidate.pose)?;
    let samples = (a.samples().len(), b.samples().len());
    // The best one and those that fit as well, seen from the one that was taken.
    let motion = |p: &Rigid| Motion { r: p.r(), t: p.t() };
    let back = motion(&taken.candidate.pose).back();
    let ranks = [0].into_iter().chain(outcome.contenders().iter().copied());
    let others = ranks.filter_map(|r| outcome.ranked().get(r)).filter(|r| r.index != taken.index);
    let others: Vec<Motion> = others.map(|r| motion(&r.candidate.pose).after(&back)).collect();
    let alike = looks_the_same((target, reference.frame), &others, (threads, cancel))?;
    let alike = if alike { others.len() } else { 0 };
    let (voxel_size_m, inlier_radius_m) = (a.voxel_size(), inlier_factor * a.voxel_size());
    Ok(CandidateSet {
        scored,
        outcome,
        voxel_size_m,
        inlier_radius_m,
        samples,
        matches,
        warnings,
        refused_late,
        report,
        fitted,
        covered,
        alike,
    })
}

fn hints(p: &Fields) -> R<PrealignHints> {
    let bad = |k: &str| refused("invalid_params", k);
    let up = match (p.get("up"), number(p, "up_tolerance")?) {
        (None, None) => None,
        (Some(v), Some(tolerance)) => Some(UpHint { direction: vector(v)?, tolerance }),
        _ => return Err(bad("up and up_tolerance go together")),
    };
    let allowed_rotation_axes = match p.get("allowed_axes") {
        None => None,
        Some(v) => {
            let mut set = AxisSet { x: false, y: false, z: false };
            for axis in arr(v)? {
                match string(axis)? {
                    "x" => set.x = true,
                    "y" => set.y = true,
                    "z" => set.z = true,
                    _ => return Err(bad("allowed_axes")),
                }
            }
            Some(set)
        }
    };
    let symmetry = match p.get("symmetry") {
        None => None,
        Some(V::Obj(s)) => {
            let point = vector(field(s, "point")?)?;
            Some(match string(field(s, "kind")?)? {
                "rotational" => {
                    let order = count(s, "order", u64::from(u32::MAX))?.ok_or_else(|| bad("symmetry.order"))?;
                    Symmetry::Rotational { order: order as u32, axis: vector(field(s, "axis")?)?, point }
                }
                "mirror" => Symmetry::Mirror { normal: vector(field(s, "axis")?)?, point },
                _ => return Err(bad("symmetry.kind")),
            })
        }
        Some(_) => return Err(bad("symmetry")),
    };
    let roi = match p.get("roi") {
        None => None,
        Some(v) => Some(super::bestfit::indices_of(v, "roi")?),
    };
    Ok(PrealignHints { up, allowed_rotation_axes, symmetry, roi })
}

fn integer(p: &Fields, key: &str) -> R<Option<u64>> {
    match number(p, key)? {
        None => Ok(None),
        Some(x) if x.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&x) => Ok(Some(x as u64)),
        Some(_) => Err(refused("invalid_params", key)),
    }
}

fn shown(c: &ScoredCandidate, rank: usize) -> V {
    let row = |x: [f64; 3]| V::Arr(x.into_iter().map(|v| V::Num(if v == 0.0 { 0.0 } else { v })).collect());
    obj([
        ("rank", V::Num(rank as f64)),
        ("score", V::Num(c.candidate.score)),
        ("inlier_fraction", V::Num(c.candidate.inlier_fraction)),
        ("trimmed_rms_m", V::Num(c.trimmed_rms_m)),
        ("method", text(c.method)),
        (
            "transform",
            obj([("r", V::Arr(c.candidate.pose.r().into_iter().map(row).collect())), ("t", row(c.candidate.pose.t()))]),
        ),
    ])
}

pub(super) fn run(call: &Call<'_>) -> R<Solved> {
    let p = call.p;
    if let Some(k) = p.keys().find(|k| !PARAMS.contains(&k.as_str())) {
        return Err(refused("invalid_params", k));
    }
    let (measured, reference) = (id(field(p, "measured")?)?, id(field(p, "reference")?)?);
    let missing = |k| EditError::with("element_not_found", id_value(k));
    let cloud = call.sources.points.get(&measured).ok_or_else(|| missing(&measured))?;
    let known = crate::ElementLookup::digest_of(call.sources, &reference).ok_or_else(|| missing(&reference))?;
    let surface = call.sources.surfaces.as_ref().and_then(|s| s.get(&reference));
    // A CAD body needs the tessellation of whole bodies (GEO.CAD.TESS.BODY), which does not exist yet.
    let surface = surface.ok_or_else(|| {
        let why =
            "the search needs a mesh as the reference, and this element is none. Import the nominal shape as a mesh, \
                   for example from an STL file, or start from picked points with `fid align run-pick-pairs`";
        EditError::said("unsupported_reference", why)
    })?;
    let params = PrealignParams {
        seed: integer(p, "seed")?.unwrap_or(0),
        k: count(p, "k_candidates", 1 << 20)?.unwrap_or(8) as usize,
        hints: hints(p)?,
        candidate_index: integer(p, "candidate_index")?.map(|i| i as usize),
        voxel_size: number(p, "voxel_size")?,
        threads: std::thread::available_parallelism().map_or(1, usize::from).min(MAX_WORKERS),
    };
    let unit = super::bestfit::other_unit(&cloud.points, &surface.mesh).filter(|_| call.judged);
    let set = prealign(&cloud.points, surface, &params, call.sources.stop_flag()).map_err(|e| match unit {
        Some((times, smaller)) if e.code != "cancelled" => EditError::said(&e.code, &super::unit_words(times, smaller)),
        _ => e,
    })?;
    let taken = *set.taken().ok_or_else(|| EditError::new("no_candidate"))?;
    let outcome = &set.outcome;
    let listed = outcome.ranked().iter().enumerate();
    // Equal poses are all listed, even when fewer were asked for.
    let most = if outcome.kind() == AmbigKind::Unique { params.k } else { usize::MAX };
    let candidates = listed
        .take(most)
        .filter_map(|(rank, r)| set.scored.candidates.get(r.index).map(|c| shown(c, rank)))
        .collect::<Vec<_>>();
    let ranks = |list: &[usize]| V::Arr(list.iter().map(|r| V::Num(*r as f64)).collect());
    let hints_digest = value_digest(&V::Obj(
        p.iter()
            .filter(|(k, _)| matches!(k.as_str(), "up" | "up_tolerance" | "allowed_axes" | "symmetry" | "roi"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    ))?;
    let record = obj([
        ("seed", V::Num(params.seed as f64)),
        ("voxel_size_m", V::Num(set.voxel_size_m)),
        ("inlier_radius_m", V::Num(set.inlier_radius_m)),
        ("k", V::Num(params.k as f64)),
        ("method", text(taken.method)),
        ("hints_digest", text(hints_digest.as_str())),
        ("measured_samples", V::Num(set.samples.0 as f64)),
        ("reference_samples", V::Num(set.samples.1 as f64)),
        ("matches", V::Num(set.matches as f64)),
        ("removed_by_hints", V::Num(outcome.removed_by_hints() as f64)),
        ("merged_by_symmetry", V::Num(outcome.merged_by_symmetry() as f64)),
        ("dropped", V::Num((set.scored.dropped.len() + set.refused_late) as f64)),
    ]);
    let result = Fields::from([
        ("outcome".into(), text(outcome.kind().code())),
        ("candidates".into(), V::Arr(candidates)),
        ("selected".into(), ranks(outcome.selected())),
        ("record_digest".into(), text(value_digest(&record)?.as_str())),
        ("record".into(), record),
        ("warnings".into(), V::Arr(set.warnings.iter().chain(&[super::COARSE_WARNING]).map(|w| text(w)).collect())),
        // The pose is found on one sample for each voxel: a start for a fit.
        ("coarse".into(), V::Bool(true)),
        ("provisional".into(), V::Bool(true)),
    ]);
    let mut result = result;
    if call.judged {
        let doubts = [
            crate::doubts::of_fit(&set.fitted, "search", None),
            crate::doubts::of_cover(set.covered),
            unit.map(|(times, smaller)| crate::doubts::of_unit(times, smaller)),
            crate::doubts::of_symmetry(set.alike),
        ];
        result.insert("doubts".into(), V::Arr(doubts.into_iter().flatten().collect()));
    }
    let status = match outcome.kind() {
        AmbigKind::Ambiguous => AlignmentStatus::Ambiguous,
        AmbigKind::Unique | AmbigKind::ChosenByUser => AlignmentStatus::Ok,
    };
    Ok(Solved {
        algorithm: PREALIGN_ALGORITHM_ID,
        inputs: vec![ElementRef { id: measured, digest: cloud.digest }, ElementRef { id: reference, digest: known }],
        params: ParamSet::new(),
        local: relative(call.place.parent.as_ref(), taken.candidate.pose)?,
        status,
        report: set.report,
        diagnostics: None::<AlignmentDiagnostics>,
        result,
    })
}
