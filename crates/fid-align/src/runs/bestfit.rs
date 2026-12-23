//! `align.run_bestfit@1` (ALN.BFIT.ICP.CMD): surface best-fit of measured points to a mesh or a CAD body.
//!
//! The run is [`fid_align_solve::bestfit()`] from the pose of the parent alignment. What it ran with is in
//! the member `record` of the result and of the journal event: the scope with its selector and set digests
//! (ALN.BFIT.LOCAL), the metric, the locks and their frame, the digest of the weights, the outlier
//! policy with the digest of the excluded points, the stopping criteria and why the run stopped. A run that
//! does not converge gives an alignment with status `not_converged` and the best pose it saw.

use super::{
    locks, number,
    places::{self, Motion, Places},
    relative, rigid, stop_criteria, value_digest, Call, Solved,
};
use crate::{
    element::{id_value, obj, transform_value},
    rps_run::Sources,
    scope::{resolve_scope, BestfitScope, ResolvedScope, ScopeSide, ScopeView, Selector},
    workspace::{arr, field, id, invalid, string, text, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet,
};
use fid_align_solve::{
    bestfit, correspond, validate, BestfitOutput, BestfitParams, CadReference, CorrOptions, CorrReason, FitStatus,
    FrameContext, LoopWarning, Metric, Reference, Scope, StopCriteria, Threshold, WeightSpec,
};
use fid_canon::CValue as V;
use fid_filter::policy::{OutlierPolicy, PolicySpec, ScaleEstimator, Side, DEFAULT_MAX_EXCLUDED_FRACTION};
use fid_fit::contract::Primitive;
use fid_geo_dist::{FaceSetTarget, MeshTarget, SignTarget};
use fid_geo_frame::{FrameId, Rigid, Transform};
use fid_geo_sel::{Domain, Selection};
use fid_geo_types::{FrameRef, GeometryElement, PointSet};
use fid_uuid::Uuid;
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

/// Registry command ID of the surface best-fit.
pub const BESTFIT_CMD: &str = "align.run_bestfit@1";
/// Largest fraction of the points an outlier rule may exclude when the call does not say.
pub const POLICY_FRACTION: f64 = DEFAULT_MAX_EXCLUDED_FRACTION;
const PARAMS: [&str; 21] = [
    "measured",
    "reference",
    "scope",
    "measured_selection",
    "reference_selection",
    "metric",
    "dof_locks",
    "lock_frame",
    "weights",
    "outlier_gate",
    "outlier_sigma",
    "outlier_robust",
    "max_excluded_fraction",
    "max_iterations",
    "translation_tol",
    "rotation_tol",
    "objective_rel_tol",
    "divergence_window",
    "max_corr_distance",
    "parent",
    "stay",
];
/// Most worker threads of the correspondence search. The result does not depend on their number.
const MAX_WORKERS: usize = 16;

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

fn entity(id: Uuid) -> fid_geo_sel::EntityId {
    fid_geo_sel::EntityId::from_bytes(*id.as_bytes())
}

/// The document view of the scope resolution. Stored selections and queries over CAD are not available.
struct View<'a> {
    measured: (Uuid, &'a GeometryElement),
    reference: Option<(Uuid, &'a GeometryElement, Option<u64>)>,
}
impl ScopeView for View<'_> {
    fn measured(&self) -> ScopeSide<'_> {
        ScopeSide { id: entity(self.measured.0), element: self.measured.1, topology_count: None }
    }
    fn reference(&self) -> Option<ScopeSide<'_>> {
        self.reference.map(|(id, element, topology_count)| ScopeSide { id: entity(id), element, topology_count })
    }
    fn selection(&self, _: fid_geo_sel::EntityId) -> Option<&Selection> {
        None
    }
}

fn indices(p: &Fields, key: &str) -> R<Vec<u64>> {
    p.get(key).map_or(Ok(Vec::new()), |v| indices_of(v, key))
}

/// A list of indexes.
pub(super) fn indices_of(v: &V, key: &str) -> R<Vec<u64>> {
    arr(v)?
        .iter()
        .map(|v| match v {
            V::Num(x) if x.fract() == 0.0 && (0.0..=9e15).contains(x) => Ok(*x as u64),
            _ => Err(refused("invalid_params", key)),
        })
        .collect()
}

fn scope_of(call: &Call<'_>, measured: (Uuid, &GeometryElement), reference: Uuid) -> R<ResolvedScope> {
    let fail = |e: crate::ScopeError| refused(e.code(), &e.to_string());
    let bad = |e: fid_geo_sel::SelError| refused("selector_invalid", e.code());
    let (points, patches) = (indices(call.p, "measured_selection")?, indices(call.p, "reference_selection")?);
    let named = call.p.contains_key("measured_selection") || call.p.contains_key("reference_selection");
    match call.p.get("scope").map(string).transpose()?.unwrap_or(if named { "local" } else { "global" }) {
        "global" if !named => resolve_scope(&View { measured, reference: None }, &BestfitScope::Global).map_err(fail),
        "local" => {
            let mut scope = (Vec::new(), Vec::new());
            if points.is_empty() {
                // A restriction of the reference alone leaves every measured point in.
                let all = call.sources.points.get(&measured.0).map_or(0, |c| c.points.len());
                let whole = fid_geo_sel::IndexSet::from_ranges(Domain::Points, &[(0, all)], all).map_err(bad)?;
                if call.p.contains_key("measured_selection") {
                    return Err(refused("empty_local_scope", "measured"));
                }
                scope.0.push(Selector::Indices(whole));
            } else {
                scope.0.push(Selector::indices(Domain::Points, &points).map_err(bad)?);
            }
            let (element, faces) = if let Some(cad) = call.sources.bodies.get(&reference) {
                if !patches.is_empty() {
                    scope.1.push(Selector::cad_faces(&patches).map_err(bad)?);
                }
                // Only the identity of the body counts here, not its extent.
                let extent = fid_geo_types::Aabb::new([0.0; 3], [0.0; 3]).map_err(crate::workspace::graph)?;
                let handle = fid_geo_types::CadBodyRef::new(cad.frame, *reference.as_bytes(), cad.digest, extent);
                (GeometryElement::CadBody(handle), Some(cad.body.faces().len() as u64))
            } else {
                let surface = call.sources.surfaces.as_ref().and_then(|s| s.get(&reference)).ok_or_else(invalid)?;
                if !patches.is_empty() {
                    scope.1.push(Selector::indices(Domain::Triangles, &patches).map_err(bad)?);
                }
                (GeometryElement::Mesh(surface.mesh.clone()), None)
            };
            let view = View { measured, reference: Some((reference, &element, faces)) };
            resolve_scope(&view, &BestfitScope::Local { measured: scope.0, reference: scope.1 }).map_err(fail)
        }
        _ => Err(refused("invalid_params", "scope")),
    }
}

/// The outlier rule of a call: at most one of a gate, an n-sigma and a robust rule.
fn outlier(p: &Fields) -> R<Option<PolicySpec>> {
    let rules = [
        number(p, "outlier_gate")?.map(|max_distance_m| OutlierPolicy::NominalGate { max_distance_m }),
        number(p, "outlier_sigma")?.map(|k| OutlierPolicy::NSigma { k, side: Side::Both }),
        number(p, "outlier_robust")?.map(|k| OutlierPolicy::RobustScale {
            k,
            scale: ScaleEstimator::Mad,
            side: Side::Both,
        }),
    ];
    let mut rules = rules.into_iter().flatten();
    let fraction = number(p, "max_excluded_fraction")?;
    let Some(policy) = rules.next() else {
        return if fraction.is_some() { Err(refused("invalid_params", "max_excluded_fraction")) } else { Ok(None) };
    };
    if rules.next().is_some() {
        return Err(refused("invalid_params", "more than one outlier rule"));
    }
    Ok(Some(PolicySpec {
        policy,
        max_excluded_fraction: fraction.unwrap_or(POLICY_FRACTION),
        // The fit is of a pose, not of a primitive. The loop guards the rows that remain on its own.
        target: Primitive::Plane,
    }))
}

/// The part of the objective by which a position has to be better than the last one to be worth a warning.
const PASSED_BETTER: f64 = 0.01;

/// The methods of the command. Beyond the fit of the solver, whose versions 1.0.0 and 1.1.0 were those of the command before,
/// they find out which points of the scan belong to chosen faces, those that lie nearer to them than to all others; and
/// after a fit to a whole mesh they try other places of the part and go to one that fits clearly better.
pub(crate) const ALGORITHMS: [&str; 2] = ["align.bestfit.point_to_plane@1.2.0", "align.bestfit.point_to_point@1.2.0"];
/// Whether a run under the ID `algorithm` does that. Events of earlier versions are solved as they were.
pub(crate) fn looks_around(algorithm: &str) -> bool {
    algorithm.ends_with("@1.2.0")
}
/// Whether the fit stays where it settles: when that was said, or when somebody chose the place it starts from.
fn stays(call: &Call<'_>) -> bool {
    match call.p.get("stay") {
        Some(V::Bool(stay)) => *stay,
        _ => call.chosen,
    }
}
/// How often a fit goes on to a better place.
const PLACES: usize = 3;
/// The points are looked up again after each fit, until they stay the same. From a rough start that takes some rounds.
const ROUNDS: usize = 12;

/// The points of the scan that lie nearest to one of the faces `on` when `pose` places it.
fn own_points(
    cloud: &PointSet,
    (target, frame, on): (Reference<'_, '_, '_>, FrameRef, &[u64]),
    pose: &Rigid,
    (threads, stop): (usize, &AtomicBool),
) -> R<(Vec<u64>, BTreeSet<u64>)> {
    let bad = |e: fid_geo_frame::XformError| refused("nan_input", &e.to_string());
    let mut moved = Vec::with_capacity(cloud.len() as usize);
    for i in 0..cloud.len() {
        let p = cloud.point(i).ok_or_else(invalid)?;
        moved.push(Transform::Rigid(*pose).apply_point(&p).map_err(bad)?);
    }
    let moved = PointSet::from_points(frame, &moved).map_err(|e| refused("nan_input", &e.to_string()))?;
    let options = CorrOptions { max_distance: None, patches: None, threads };
    let found = correspond(&moved, target, &options, stop).map_err(|e| refused(e.code(), &e.to_string()))?;
    let c = found.correspondences();
    let mine = c
        .reason
        .iter()
        .zip(&c.entity)
        .map(|(r, e)| matches!(r, CorrReason::Hit | CorrReason::NormalUndefined(_)) && on.binary_search(e).is_ok());
    let mine: Vec<u64> = (0u64..).zip(mine).filter(|(_, mine)| *mine).map(|(i, _)| i).collect();
    let faces = mine.iter().filter_map(|i| c.entity.get(*i as usize)).copied().collect();
    Ok((mine, faces))
}

/// The least part of the chosen faces that look one way that has points of the scan, given as `mine` and lying with
/// `pose`: a side that holds the part can be a small one. And the part of all these faces. For a body, the part of the
/// faces that have points.
fn scanned_part(
    cloud: &PointSet,
    (target, on, feet): (Reference<'_, '_, '_>, &[u64], &BTreeSet<u64>),
    mine: &[u64],
    pose: &Rigid,
) -> R<(f64, f64)> {
    /// Places on the faces that are looked at, and how much further than the next point of the scan is from a point the
    /// scan may be from one.
    const PLACES: usize = 1000;
    const WIDE: f64 = 4.0;
    let bad = |e: String| refused("not_judged", &e);
    let Reference::Mesh(t) = target else {
        let with = on.iter().filter(|f| feet.contains(f)).count();
        let part = with as f64 / on.len().max(1) as f64;
        return Ok((part, part));
    };
    let mesh = t.target().mesh();
    let mut points = Vec::with_capacity(mine.len());
    for p in mine.iter().filter_map(|i| cloud.point(*i)) {
        points.push(Transform::Rigid(*pose).apply_point(&p).map_err(|e| bad(e.to_string()))?);
    }
    let buffer = fid_geo_types::PointBuffer::from_points(&points);
    let index = fid_geo_index::PointIndex::build(&buffer, 1).map_err(|e| bad(e.to_string()))?;
    let mut apart = Vec::new();
    for p in points.iter().step_by(points.len().div_ceil(PLACES).max(1)) {
        let near = index.knn(*p, 2).map_err(|e| bad(e.to_string()))?;
        apart.extend(near.last().map(|n| n.dist2));
    }
    apart.sort_by(f64::total_cmp);
    // Between the lines of a scan in lines the part was scanned, too: there the fortieth point next to one tells how wide
    // apart they are.
    let mut far = Vec::new();
    for p in points.iter().step_by(points.len().div_ceil(PLACES).max(1)) {
        let near = index.knn(*p, 40).map_err(|e| bad(e.to_string()))?;
        far.extend(near.last().map(|n| n.dist2));
    }
    far.sort_by(f64::total_cmp);
    let far = 1.5 * 1.5 * far.get(far.len() * 9 / 10).copied().unwrap_or(0.0);
    // And nobody calls a gap of less than this part of the size not scanned.
    const GAP: f64 = 0.04;
    let gap = GAP * diagonal((0..mesh.vertices().len()).filter_map(|i| mesh.vertices().point(i)));
    let far = far.max(gap * gap);
    let wide = WIDE * WIDE * apart.get(apart.len() * 9 / 10).copied().unwrap_or(0.0);
    let corner = |v: u64| mesh.vertices().point(v);
    let faces: Vec<[[f64; 3]; 3]> = on
        .iter()
        .filter_map(|f| mesh.triangle(*f))
        .filter_map(|[a, b, c]| Some([corner(a)?, corner(b)?, corner(c)?]))
        .collect();
    let total: f64 = faces.iter().map(|[a, b, c]| super::fitted::weight(*a, *b, *c)).sum();
    // The faces that look the same way to 25 degrees, each with the places looked at and those with points.
    const SAME_WAY: f64 = 0.906;
    const FEWEST: usize = 10;
    let mut sides: Vec<([f64; 3], usize, usize)> = Vec::new();
    let (mut sum, mut next, mut near_one) = (0.0, 0usize, 0usize);
    for [a, b, c] in faces {
        sum += super::fitted::weight(a, b, c);
        let Some(up) = super::fitted::normal(a, b, c) else { continue };
        let known = sides.iter().position(|(d, ..)| (0..3).map(|k| d[k] * up[k]).sum::<f64>() > SAME_WAY);
        let side = known.unwrap_or_else(|| {
            sides.push((up, 0, 0));
            sides.len() - 1
        });
        while (next as f64 + 0.5) * total <= sum * PLACES as f64 && next < PLACES {
            // Spread evenly inside of the triangle.
            let (u, v) = ((next as f64 * 0.754_877_666_246_693).fract(), (next as f64 * 0.569_840_290_998_053).fract());
            let (u, v) = if u + v > 1.0 { (1.0 - u, 1.0 - v) } else { (u, v) };
            let at = |k: usize| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k]);
            let near = index.knn([at(0), at(1), at(2)], 1).map_err(|e| bad(e.to_string()))?;
            if let Some((_, all, seen)) = sides.get_mut(side) {
                *all += 1;
                near_one += usize::from(near.first().is_some_and(|n| n.dist2 <= far.max(wide)));
                *seen += usize::from(near.first().is_some_and(|n| n.dist2 <= wide));
            }
            next += 1;
        }
    }
    let parts = sides.iter().filter(|(_, all, _)| *all >= FEWEST).map(|(_, all, seen)| *seen as f64 / *all as f64);
    Ok((parts.fold(1.0, f64::min), near_one as f64 / next.max(1) as f64))
}

/// Of the whole mesh `target` the part that has points of the scan.
fn covered(cloud: &PointSet, target: Reference<'_, '_, '_>, pose: &Rigid) -> R<Option<f64>> {
    /// So many points of the scan tell it.
    const ENOUGH: u64 = 20_000;
    let Reference::Mesh(t) = target else { return Ok(None) };
    let some: Vec<u64> = super::fitted::spread_of(cloud.len(), ENOUGH).collect();
    let all: Vec<u64> = (0..t.target().mesh().triangle_count()).collect();
    Ok(Some(scanned_part(cloud, (target, &all, &BTreeSet::new()), &some, pose)?.1))
}

/// The diagonal of the box around points.
fn diagonal(points: impl Iterator<Item = [f64; 3]>) -> f64 {
    let (low, high) = points.fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(a, b), p| {
        ([0, 1, 2].map(|k| p[k].min(a[k])), [0, 1, 2].map(|k| p[k].max(b[k])))
    });
    let d = [0, 1, 2].map(|k| high[k] - low[k]);
    fid_num::f::sqrt(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).unwrap_or(0.0)
}
/// Between which units the sizes of a scan and a mesh differ, when they do by a factor that units have.
pub(super) fn other_unit(scan: &PointSet, mesh: &fid_geo_types::Mesh) -> Option<(f64, bool)> {
    const FACTORS: [f64; 4] = [25.4, 1000.0, 304.8, 10.0];
    let (a, b) = (
        diagonal((0..scan.len()).filter_map(|i| scan.point(i))),
        diagonal((0..mesh.vertices().len()).filter_map(|i| mesh.vertices().point(i))),
    );
    let (times, smaller) = if a < b { (b / a, true) } else { (a / b, false) };
    // A turned box has another diagonal, and a scan lacks something. A piece of a part can be a tenth of it.
    let is = |f: &&f64| (0.8 * **f..=1.25 * **f).contains(&times) && !(smaller && **f == 10.0);
    FACTORS.iter().find(is).map(|f| (*f, smaller))
}
/// What a person hears of it.
pub(crate) fn unit_words(times: f64, smaller: bool) -> String {
    format!(
        "The scan is about {times} times {} than the reference. One of the two was probably read in the wrong unit{}: \
         import it again with the right one",
        if smaller { "smaller" } else { "larger" },
        if times == 25.4 { ", inches for millimetres or the other way round" } else { "" }
    )
}

/// Points of the whole cloud, spread irregularly, where `pose` puts them.
fn spread_out(cloud: &PointSet, pose: &Rigid) -> R<Vec<[f64; 3]>> {
    let mut out = Vec::new();
    for i in super::fitted::spread_indices(cloud.len()) {
        let p = cloud.point(i).ok_or_else(invalid)?;
        out.push(Transform::Rigid(*pose).apply_point(&p).map_err(|e| refused("nan_input", &e.to_string()))?);
    }
    Ok(out)
}

fn with_reference<T>(sources: &Sources, key: Uuid, run: impl FnOnce(Reference<'_, '_, '_>, FrameRef) -> R<T>) -> R<T> {
    if let Some(cad) = sources.bodies.get(&key) {
        let faces: Vec<_> = cad
            .body
            .faces()
            .iter()
            .filter_map(|f| match cad.body.lookup(f.id()) {
                Some(fid_geo_cad::EntityIx::Face(ix)) => Some(ix),
                _ => None,
            })
            .collect();
        let set = FaceSetTarget::new(&cad.body, cad.frame, &faces)
            .map_err(|e| refused("unsupported_reference", &e.to_string()))?;
        let target = CadReference::new(&set).map_err(|e| refused(e.code(), &e.to_string()))?;
        return run(Reference::Cad(&target), cad.frame);
    }
    let surface = sources.surfaces.as_ref().and_then(|s| s.get(&key)).ok_or_else(invalid)?;
    let mesh =
        MeshTarget::new(&surface.mesh, &surface.bvh).map_err(|e| refused("unsupported_reference", &e.to_string()))?;
    let target = SignTarget::new(mesh).map_err(|e| refused("unsupported_reference", &e.to_string()))?;
    run(Reference::Mesh(&target), surface.frame)
}

fn record(call: &Call<'_>, scope: &ResolvedScope, stop: &StopCriteria, out: &BestfitOutput, digests: [V; 2]) -> V {
    let digest = |d: Option<fid_types::Digest>| d.map_or(V::Null, |d| text(d.as_str()));
    let [locks, weights] = digests;
    let exclusion = out.exclusion().map_or(V::Null, |e| {
        obj([
            ("policy", text(e.algorithm())),
            ("parameters_hex", text(&e.params().iter().map(|b| format!("{b:02x}")).collect::<String>())),
            ("excluded_digest", text(e.excluded_digest().as_str())),
            ("n_excluded", V::Num(e.n_excluded() as f64)),
        ])
    });
    obj([
        ("scope", text(if scope.is_global() { "global" } else { "local" })),
        ("selector_digest", text(scope.selector_digest().as_str())),
        ("measured_set_digest", text(scope.measured_digest().as_str())),
        ("reference_set_digest", digest(scope.reference_digest())),
        ("metric", text(if out.metric() == Metric::PointToPlane { "point_to_plane" } else { "point_to_point" })),
        ("locks", call.p.get("dof_locks").cloned().unwrap_or_else(|| V::Arr(Vec::new()))),
        ("lock_frame", call.p.get("lock_frame").cloned().unwrap_or(V::Null)),
        ("locks_digest", locks),
        ("weights_digest", weights),
        ("outlier", exclusion),
        ("stop_criteria", super::stop_value(stop)),
        ("stop_reason", text(out.verdict().as_str())),
        ("history_digest", text(out.history().digest().as_str())),
    ])
}

pub(super) fn run(call: &Call<'_>) -> R<Solved> {
    let p = call.p;
    if let Some(k) = p.keys().find(|k| !PARAMS.contains(&k.as_str())) {
        return Err(refused("invalid_params", k));
    }
    let metric = match p.get("metric").map(string).transpose()? {
        Some("point_to_point") => Metric::PointToPoint,
        Some("point_to_plane") | None => Metric::PointToPlane,
        Some(other) => return Err(refused("invalid_metric", other)),
    };
    let (measured, reference) = (id(field(p, "measured")?)?, id(field(p, "reference")?)?);
    let missing = |k: Uuid| EditError::with("element_not_found", id_value(&k));
    let cloud = call.sources.points.get(&measured).ok_or_else(|| missing(measured))?;
    let known = crate::ElementLookup::digest_of(call.sources, &reference).ok_or_else(|| missing(reference))?;
    let is_surface = call.sources.surfaces.as_ref().is_some_and(|s| s.contains_key(&reference));
    if !is_surface && !call.sources.bodies.contains_key(&reference) {
        return Err(EditError::with("unsupported_reference", id_value(&reference)));
    }
    if measured == reference {
        return Err(refused("unsupported_reference", "the reference is the measured element"));
    }
    let locks = locks(p)?;
    let stop = stop_criteria(p)?;
    let outlier = outlier(p)?;
    let element = GeometryElement::PointSet(cloud.points.clone());
    let scope = scope_of(call, (measured, &element), reference)?;
    let per_point = match p.get("weights") {
        None => None,
        Some(v) => Some(
            arr(v)?
                .iter()
                .map(|w| if let V::Num(w) = w { Ok(*w) } else { Err(refused("invalid_weight", "not a number")) })
                .collect::<R<Vec<f64>>>()?,
        ),
    };
    let start = rigid(&call.place.start())?;
    let (tree, lock_frame) = call.place.frames("locks")?;
    let context = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let constraints = validate(
        locks,
        lock_frame,
        &context,
        &start,
        &WeightSpec { per_point: per_point.clone(), per_region: Vec::new() },
        cloud.points.len() as usize,
    )
    .map_err(|e| refused(e.code(), &e.to_string()))?;
    let max_corr_distance = number(p, "max_corr_distance")?;
    let workers = std::thread::available_parallelism().map_or(1, usize::from).min(MAX_WORKERS);
    let fitted = with_reference(call.sources, reference, |target, frame| {
        let asked = call.sources.stop_flag();
        let fit_from = |scope: Scope<'_>, constraints: &fid_align_solve::ConstraintSet| -> R<(BestfitOutput, Rigid)> {
            let params = BestfitParams {
                frame,
                scope,
                metric,
                constraints,
                outlier,
                stop,
                max_corr_distance,
                threads: workers,
                cond_threshold: Threshold::default(),
            };
            let out = bestfit(&cloud.points, target, &params, asked);
            let out = out.map_err(|e| refused(e.code(), &e.to_string()))?;
            let pose = out.final_pose().or_else(|| out.not_converged_pose()).ok_or_else(invalid)?.pose();
            Ok((out, pose))
        };
        let fit = |scope: Scope<'_>| fit_from(scope, &constraints);
        // Whoever names the points as well has said which ones belong to the faces.
        let faces = scope.reference_patches().filter(|_| call.looks_around && !p.contains_key("measured_selection"));
        let mut rounds = None;
        let (mut out, mut pose) = match faces {
            None => fit(scope.bestfit_scope())?,
            Some(on) => {
                let mine = |pose: &Rigid| own_points(&cloud.points, (target, frame, on), pose, (workers, asked));
                let (mut seen, mut now) = (Vec::new(), mine(&start)?.0);
                loop {
                    let (out, pose) = fit(Scope { measured: Some(&now), patches: Some(on) })?;
                    seen.push(now);
                    let (points, faces) = mine(&pose)?;
                    now = points;
                    // Points on an edge can go to and fro. What has been there comes again.
                    let settled = seen.contains(&now);
                    if settled || seen.len() == ROUNDS {
                        let (part, _) = scanned_part(&cloud.points, (target, on, &faces), &now, &pose)?;
                        rounds = Some((seen.len(), settled, part));
                        break (out, pose);
                    }
                }
            }
        };
        // Settled is not the same as right.
        let locked = locks != fid_align_solve::DofLocks::NONE;
        // Who chose the place knows what the points do not show: a part can be made differently.
        let stay = stays(call);
        let (mut places, mut moves) = (None, Vec::new());
        // A run that was cut short is in no place yet.
        while call.looks_around && scope.is_global() && out.status() == FitStatus::Ok {
            let sample = spread_out(&cloud.points, &pose)?;
            let found = places::others(&sample, (target, frame), locked, (workers, asked))?;
            let better = found.as_ref().and_then(Places::better).filter(|_| !locked && !stay).copied();
            places = found;
            let (Some(better), true) = (better, moves.len() < PLACES) else { break };
            let there = better.motion.after(&Motion { r: pose.r(), t: pose.t() });
            let start = Rigid::new(there.r, there.t).map_err(|e| refused("not_judged", &e.to_string()))?;
            let weights = WeightSpec { per_point: per_point.clone(), per_region: Vec::new() };
            let n = cloud.points.len() as usize;
            let from = validate(locks, lock_frame, &context, &start, &weights, n);
            let next = fit_from(scope.bestfit_scope(), &from.map_err(|e| refused(e.code(), &e.to_string()))?);
            // A place that the fit itself cannot hold is none.
            let (new, at) = match next {
                Ok(next) if next.0.status() == FitStatus::Ok => next,
                Err(e) if e.code == "cancelled" => return Err(e),
                _ => break,
            };
            let here = places.as_ref().map_or(0.0, |f: &Places| f.here_m);
            moves.push((pose, here, better.rms_m));
            (out, pose) = (new, at);
        }
        let mut names = [false; 6];
        for d in fid_align_solve::Dof::ALL {
            names[d.index()] = locks.bits() >> d.index() & 1 == 1;
        }
        let held = super::fitted::Held::by(&constraints.lock_frame(), &names);
        let looked = call.judged.then(|| {
            let (of, on) = (scope.measured_indices(), scope.reference_patches());
            super::fitted::look((&cloud.points, of), (target, frame, on), (&pose, &held), asked)
        });
        let whole = call.looks_around && scope.is_global() && out.status() == FitStatus::Ok;
        let part = if whole { covered(&cloud.points, target, &pose)? } else { None };
        Ok((out, pose, looked.transpose()?, (rounds, places, moves, part)))
    });
    // Two files in different units come together in no fit, and what the solver says then helps nobody.
    let surface = call.sources.surfaces.as_ref().and_then(|s| s.get(&reference)).filter(|_| call.looks_around);
    let unit = surface.and_then(|s| other_unit(&cloud.points, &s.mesh));
    let (out, pose, looked, (rounds, places, moves, covered)) = fitted.map_err(|e| match unit {
        Some((times, smaller)) if e.code != "cancelled" && scope.is_global() => {
            let more =
                crate::words::words(&e.code).map_or_else(String::new, |w| format!(". If the units are right: {w}"));
            EditError::said(&e.code, &format!("{}{more}", unit_words(times, smaller)))
        }
        _ => e,
    })?;
    let digests = [text(constraints.locks_digest().as_str()), text(constraints.weights_digest().as_str())];
    let record = record(call, &scope, &stop, &out, digests);
    let provisional = out.provisional().iter().map(|r| text(r.code())).collect();
    // A position that the run passed and that was hardly better is no news; most good fits pass one.
    let last = out.iterations().iter().find(|s| s.iteration == out.pose_iteration()).map_or(0.0, |s| s.objective);
    let passed = |w: &&LoopWarning| match w {
        LoopWarning::ConvergedAboveBest { best_objective, .. } => {
            !call.judged || last - best_objective > PASSED_BETTER * last
        }
        LoopWarning::FinalStateUnobservable { .. } => true,
    };
    let warnings = out.warnings().iter().filter(passed).map(|w| text(w.code())).collect();
    let names = ["tx", "ty", "tz", "rx", "ry", "rz"];
    let held = names.iter().zip(out.held_params()).map(|(d, x)| ((*d).to_string(), V::Num(x))).collect();
    let mut result = Fields::from([
        ("lock_frame_params".into(), V::Obj(held)),
        ("stop_reason".into(), text(out.verdict().as_str())),
        ("iterations".into(), V::Num(out.last_iteration() as f64)),
        ("n_excluded".into(), V::Num(out.exclusion().map_or(0, |e| e.n_excluded()) as f64)),
        ("record_digest".into(), text(value_digest(&record)?.as_str())),
        ("record".into(), record),
        ("warnings".into(), V::Arr(warnings)),
        ("provisional".into(), V::Arr(provisional)),
    ]);
    result.extend(super::nearness(out.rest(), out.advice()));
    let lost = |r: Option<&str>| matches!(r, Some("no_hit" | "normal_undefined"));
    let on_body = call.looks_around && call.sources.bodies.contains_key(&reference);
    let all = if on_body { out.report().len() } else { 0 };
    let without = out.report().entries(0, all).filter(|e| lost(e.reason)).count();
    if on_body {
        result.insert("n_without_answer".into(), V::Num(without as f64));
    }
    if call.looks_around {
        result.insert("start".into(), text(if call.chosen { "chosen" } else { "open" }));
    }
    let unsettled = matches!(rounds, Some((_, false, _)));
    if let Some((n, ..)) = rounds {
        result.insert("rounds".into(), V::Num(n as f64));
    }
    if unsettled {
        let why =
            "the points that belong to the chosen faces changed with every fit. Align roughly first, and name that \
                   alignment as `--parent`, or choose the points with `--measured-selection`";
        result.insert("advice".into(), text(why));
    }
    if !moves.is_empty() {
        let was = |(pose, rms, ..): &(Rigid, f64, f64)| {
            obj([("root_transform", transform_value(&Transform::Rigid(*pose))), ("rms_m", V::Num(*rms))])
        };
        result.insert("replaced".into(), V::Arr(moves.iter().map(was).collect()));
    }
    if let Some(looked) = looked {
        let mut doubts: Vec<V> = crate::doubts::of_fit(&looked, "fit", places.as_ref()).into_iter().collect();
        let free = !matches!(call.p.get("dof_locks"), Some(V::Arr(l)) if !l.is_empty());
        let used = out.report().stats().n_used() as f64;
        let held = looked
            .holding
            .filter(|_| (free || call.looks_around) && looked.poor() != Some(true))
            .map(|part| (used, part));
        let hold = crate::doubts::of_hold(out.diagnostics(), held);
        // A shift that is locked needs no points, and in the wrong place nothing can be said about one.
        let locked = |kind: char| {
            let is = |v: &V| matches!(v, V::Str(s) if s.starts_with(kind));
            matches!(call.p.get("dof_locks"), Some(V::Arr(l)) if l.iter().any(is))
        };
        let asked = looked.poor() != Some(true) && (call.looks_around || !locked('t'));
        let weak = hold.as_ref().is_some_and(|d| crate::doubts::code(d) == crate::doubts::WEAKLY_HELD);
        // That a place beside fits as well says more than that few points hold it.
        let slide = crate::doubts::of_slide(&looked).filter(|_| asked && !weak);
        // A little slide says more than how many points hold it.
        let little = crate::doubts::of_little_slide(&looked).filter(|_| call.looks_around && asked && !weak);
        doubts.extend(slide.or(little).or(hold));
        // What a lock holds needs no points, and then the lock decides what they do not tell. A part always has ends that
        // show a shift; whether it has something that shows a turn, the tries tell.
        if call.looks_around && looked.poor() != Some(true) {
            let [shift, turn] = looked.locked;
            let unseen = places.as_ref().is_some_and(|p| p.unseen);
            let shift = shift.and_then(|part| crate::doubts::of_lock(part, true));
            doubts.extend(shift.or_else(|| turn.and_then(|part| crate::doubts::of_lock(part, unseen))));
        }
        let stay = stays(call);
        match &places {
            Some(f) => doubts.extend(crate::doubts::of_places(f, !free, stay)),
            None if call.looks_around => doubts.push(crate::doubts::not_tried()),
            None => {}
        }
        if let (Some((first, here, _)), Some((.., there))) = (moves.first(), moves.last()) {
            // From the first place to this one, however many were in between.
            let motion = |p: &Rigid| Motion { r: p.r(), t: p.t() };
            let all = motion(&pose).after(&motion(first).back());
            let middle = spread_out(&cloud.points, first)?;
            let middle = middle.get(middle.len() / 2).copied().unwrap_or([0.0; 3]);
            doubts.push(crate::doubts::of_move(*here, *there, all.size(middle)));
        }
        doubts.extend(crate::doubts::of_cluster(&looked));
        doubts.extend(rounds.and_then(|(_, _, part)| crate::doubts::of_scanned(part)));
        doubts.extend(covered.and_then(crate::doubts::of_rest));
        // A scan of a small place on a large part lies well there, and one in another unit does not.
        let unit = unit.filter(|_| scope.is_global() && looked.poor() != Some(false));
        doubts.extend(unit.map(|(times, smaller)| crate::doubts::of_unit(times, smaller)));
        if call.looks_around {
            // Where the other place explains it, a poor fit says nothing more.
            let other = doubts.iter().any(|d| crate::doubts::code(d) == crate::doubts::BETTER_PLACE);
            doubts.retain(|d| !other || crate::doubts::code(d) != super::POOR_FIT);
            doubts.extend(crate::doubts::of_lost(without, looked.lost || looked.holding.is_some_and(|h| h < 0.05)));
        }
        // A lock that holds a wrong value explains the rest.
        let order = |c: &str| (crate::doubts::is_note(c), c != crate::doubts::LOCK_BESIDE);
        if call.looks_around {
            doubts.sort_by_key(|d| order(crate::doubts::code(d)));
        }
        result.insert("doubts".into(), V::Arr(doubts));
    }
    Ok(Solved {
        algorithm: match metric {
            _ if !call.looks_around => out.algorithm_id(),
            Metric::PointToPlane => ALGORITHMS[0],
            Metric::PointToPoint => ALGORITHMS[1],
        },
        inputs: vec![ElementRef { id: measured, digest: cloud.digest }, ElementRef { id: reference, digest: known }],
        params: ParamSet::new(),
        local: relative(call.place.parent.as_ref(), pose)?,
        status: if out.status() == FitStatus::Ok && !unsettled {
            AlignmentStatus::Ok
        } else {
            AlignmentStatus::NotConverged
        },
        report: out.report().clone(),
        diagnostics: Some(out.diagnostics().clone()),
        result,
    })
}
