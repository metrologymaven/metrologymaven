//! `align.run_bestfit_features@1` (ALN.BFIT.FEAT.CMD): best-fit of measured to nominal features.
//!
//! The solver is [`fid_align_solve::bestfit_features()`], started from the pose of the parent alignment. The
//! member `record` of the result and of the journal event holds the mode, the working plane, the locks,
//! the digest of the weights, `use_size` and the length scale used for each pair, the stopping criteria
//! and why the run stopped.
//!
//! The angular part of a deviation needs a length. Unless a pair states one, it is the extent of the
//! points a plane, a line, a cylinder or a cone was fitted to, or the diameter of a circle; a feature with
//! neither is refused with `invalid_length_scale`.

use super::{locks, number, relative, rigid, stop_criteria, value_digest, Call, Solved};
use crate::{
    element::{id_value, obj},
    rps_run::Feature,
    workspace::{arr, field, id, string, text, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet,
};
use fid_align_solve::{
    bestfit_features,
    feat_dev::{FeaturePair, FittedFeature as Measured, NominalFeature as Nominal},
    FeatMode, FeatParams, FitStatus, FrameContext, LockFrameRef, Threshold, WeightedPair, FEATURES_ALGORITHM_ID,
};
use fid_canon::CValue as V;
use fid_fit::contract::FittedFeature as F;
use fid_geo_frame::FrameId;
use fid_uuid::Uuid;

/// Registry command ID of the feature best-fit.
pub const FEATURES_CMD: &str = "align.run_bestfit_features@1";
const PARAMS: [&str; 11] = [
    "divergence_window",
    "dof_locks",
    "lock_frame",
    "max_iterations",
    "mode",
    "objective_rel_tol",
    "pairs",
    "parent",
    "rotation_tol",
    "translation_tol",
    "working_plane",
];

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

fn measured(f: &Feature) -> Option<Measured> {
    Some(match f.feature {
        F::Point { c } => Measured::Point { position: c },
        F::Plane { p, n } => Measured::Plane { centroid: p, normal: n, support_radius: f.extent.unwrap_or(0.0) },
        F::Line3 { p, d } => Measured::Line { point: p, direction: d },
        F::Circle3 { c, n, r } => Measured::Circle { centre: c, normal: n, diameter: 2.0 * r },
        F::Sphere { c, r } => Measured::Sphere { centre: c, diameter: 2.0 * r },
        F::Cylinder { p, d, r } => Measured::Cylinder { point: p, axis: d, diameter: 2.0 * r },
        F::Cone { apex, d, half_angle } => Measured::Cone { apex, axis: d, half_angle },
        F::Slot { c, n, d, width, .. } => Measured::Slot { centre: c, normal: n, long_axis: d, width },
        _ => return None,
    })
}

fn nominal(f: &Feature) -> Option<Nominal> {
    // The extent is a radius. Without one the length is 0, which the solver refuses unless the pair
    // states a length scale.
    let length = 2.0 * f.extent.unwrap_or(0.0);
    Some(match f.feature {
        F::Point { c } => Nominal::Point { position: c },
        F::Plane { p, n } => Nominal::Plane { point: p, normal: n },
        F::Line3 { p, d } => Nominal::Line { point: p, direction: d, length },
        F::Circle3 { c, n, r } => Nominal::Circle { centre: c, normal: n, diameter: 2.0 * r },
        F::Sphere { c, r } => Nominal::Sphere { centre: c, diameter: 2.0 * r },
        F::Cylinder { p, d, r } => Nominal::Cylinder { point: p, axis: d, diameter: 2.0 * r, length },
        F::Cone { apex, d, half_angle } => Nominal::Cone { apex, axis: d, half_angle, length },
        F::Slot { c, n, d, length, width } => Nominal::Slot { centre: c, normal: n, long_axis: d, width, length },
        _ => return None,
    })
}

/// A feature of the project, or a one-point set as a point.
pub(super) fn feature(call: &Call<'_>, key: Uuid) -> R<Feature> {
    if let Some(f) = call.sources.features.get(&key) {
        return Ok(f.clone());
    }
    match call.sources.nominal_point(&key) {
        Some((digest, Some(c))) => Ok(Feature { digest, feature: F::Point { c }, extent: None }),
        Some(_) => Err(EditError::with("element_unsupported", id_value(&key))),
        None => Err(EditError::with("element_not_found", id_value(&key))),
    }
}

/// The pair as the solvers take it, each side with the ID a refusal names.
pub(super) fn pair(index: usize, measured: (Uuid, &Feature), nominal: (Uuid, &Feature)) -> R<FeaturePair> {
    let unsupported = |k: Uuid| EditError::with("element_unsupported", id_value(&k));
    Ok(FeaturePair {
        index,
        measured: self::measured(measured.1).ok_or_else(|| unsupported(measured.0))?,
        nominal: self::nominal(nominal.1).ok_or_else(|| unsupported(nominal.0))?,
    })
}

fn pairs(call: &Call<'_>) -> R<(Vec<WeightedPair>, Vec<ElementRef>)> {
    let (mut out, mut inputs) = (Vec::new(), Vec::<ElementRef>::new());
    for (index, pair) in arr(field(call.p, "pairs")?)?.iter().enumerate() {
        let V::Obj(row) = pair else { return Err(refused("invalid_params", "pairs")) };
        if let Some(k) =
            row.keys().find(|k| !matches!(k.as_str(), "measured" | "nominal" | "weight" | "use_size" | "length_scale"))
        {
            return Err(refused("invalid_params", k));
        }
        let mut side = |k: &str| -> R<(Uuid, Feature)> {
            let key = id(field(row, k)?)?;
            let f = feature(call, key)?;
            if inputs.iter().all(|r| r.id != key) {
                inputs.push(ElementRef { id: key, digest: f.digest });
            }
            Ok((key, f))
        };
        let ((from, m), (to, n)) = (side("measured")?, side("nominal")?);
        let use_size = match row.get("use_size") {
            None => false,
            Some(V::Bool(b)) => *b,
            _ => return Err(refused("invalid_params", "use_size")),
        };
        out.push(WeightedPair {
            pair: self::pair(index, (from, &m), (to, &n))?,
            weight: number(row, "weight")?.unwrap_or(1.0),
            use_size,
            length_scale: number(row, "length_scale")?,
        });
    }
    Ok((out, inputs))
}

pub(super) fn run(call: &Call<'_>) -> R<Solved> {
    let p = call.p;
    if let Some(k) = p.keys().find(|k| !PARAMS.contains(&k.as_str())) {
        return Err(refused("invalid_params", k));
    }
    let plane = p.get("working_plane").map(string).transpose()?;
    let in_plane = match (p.get("mode").map(string).transpose()?.unwrap_or("3d"), plane) {
        ("3d", None) => false,
        ("2d", Some(_)) if !p.contains_key("lock_frame") => true,
        ("2d", Some(_)) => return Err(refused("lock_frame_in_2d", "in a working plane the locks are its own")),
        ("2d", None) => return Err(EditError::new("working_plane_required")),
        _ => return Err(refused("invalid_params", "mode and working_plane")),
    };
    let (pairs, inputs) = pairs(call)?;
    let (tree, frame) = call.place.frames("locks")?;
    let mode = match frame {
        LockFrameRef::Id(plane) if in_plane => FeatMode::TwoD(plane),
        _ if in_plane => return Err(EditError::new("working_plane_required")),
        _ => FeatMode::ThreeD,
    };
    let stop = stop_criteria(p)?;
    let params = FeatParams {
        mode,
        locks: locks(p)?,
        lock_frame: if in_plane { LockFrameRef::Parent } else { frame },
        frames: FrameContext { tree: &tree, parent: FrameId::WORLD },
        stop,
        cond_threshold: Threshold::default(),
    };
    let out = bestfit_features(&pairs, &params, &rigid(&call.place.start())?)
        .map_err(|e| refused(e.code(), &e.to_string()))?;
    let per_pair = pairs
        .iter()
        .zip(&out.length_scales)
        .map(|(p, scale)| obj([("use_size", V::Bool(p.use_size)), ("length_scale_m", V::Num(*scale))]))
        .collect();
    let record = obj([
        ("mode", text(if in_plane { "2d" } else { "3d" })),
        ("working_plane", plane.map_or(V::Null, text)),
        ("working_plane_digest", out.plane.map_or(V::Null, |(_, d)| text(d.as_str()))),
        ("locks", p.get("dof_locks").cloned().unwrap_or_else(|| V::Arr(Vec::new()))),
        ("lock_frame", p.get("lock_frame").cloned().unwrap_or(V::Null)),
        ("locks_digest", text(out.locks_digest.as_str())),
        ("weights_digest", text(out.weights_digest.as_str())),
        ("pairs", V::Arr(per_pair)),
        ("stop_criteria", super::stop_value(&stop)),
        ("stop_reason", text(out.verdict.as_str())),
        ("history_digest", text(out.history.digest().as_str())),
    ]);
    let mut result = Fields::from([
        ("stop_reason".into(), text(out.verdict.as_str())),
        ("iterations".into(), V::Num(out.iterations as f64)),
        ("components".into(), V::Arr(out.labels.iter().map(|l| text(l.as_str())).collect())),
        ("record_digest".into(), text(value_digest(&record)?.as_str())),
        ("record".into(), record),
    ]);
    result.extend(super::nearness(out.rest, out.advice));
    Ok(Solved {
        algorithm: FEATURES_ALGORITHM_ID,
        inputs,
        params: ParamSet::new(),
        local: relative(call.place.parent.as_ref(), out.pose.pose())?,
        status: if out.status == FitStatus::Ok { AlignmentStatus::Ok } else { AlignmentStatus::NotConverged },
        report: out.report,
        diagnostics: Some(out.diagnostics),
        result,
    })
}
