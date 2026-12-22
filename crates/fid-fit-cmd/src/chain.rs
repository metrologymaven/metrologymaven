//! The least-squares polyline (`KRN.LSQ.CURVE.POLY`), the command `fit.ls_polyline@1`. It is one of
//! [`crate::more`] whose value says more:
//!
//! | member | what |
//! |---|---|
//! | `chain` | for each segment the number, the extremes and the root mean square of the distances of its points; the `uncertainty` of each vertex and the `sigma` that it follows from; `backward`, the most that a point falls behind the one before |
//! | `segment_of` | for each point the number of its segment |
//! | `params.chain` | `vertices`, their number; `first` and `last`, the given ends or null; `order_tol` |
//! | `frame`, `off_plane` | with a projection plane only, as of the fits that need one |

// `FitError` is returned at most once per call, as in `fid-fit`.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_fit::contract::{FitError, FitParams, FitResult, FittedFeature, PointsView, ResidualStats};
use fid_fit::ls_poly::{fit_polyline, PolyOptions, DEFAULT_ORDER_TOL_M, MAX_VERTICES};
use fid_project::TreeError;

use crate::defs::{described, length, object, ratio, saying, three};
use crate::more::{given, within};
use crate::shape::{exactly, number, numbers, vector, wrong, Members};
use crate::{num, nums, obj, schema};

/// Largest `order_tol` of a call, metres.
const MAX_ORDER_TOL: f64 = 1e3;

/// What a polyline fit says beside the result.
pub(crate) struct Report {
    segment_of: Vec<usize>,
    segments: usize,
    uncertainty: Vec<f64>,
    sigma: f64,
    backward: f64,
}

/// The options in a call.
pub(crate) fn read(o: &BTreeMap<String, CValue>) -> Result<PolyOptions, BusError> {
    let vertices = match given(o, "vertices")? {
        // In range and whole, so the conversion is exact.
        Some(x) if (2.0..=MAX_VERTICES as f64).contains(&x) && x.fract() == 0.0 => x as usize,
        _ => return Err(schema(&format!("vertices must be a whole number from 2 to {MAX_VERTICES}"))),
    };
    let options = PolyOptions {
        vertices,
        first: crate::vector(o, "first")?,
        last: crate::vector(o, "last")?,
        order_tol_m: given(o, "order_tol")?.unwrap_or(DEFAULT_ORDER_TOL_M),
    };
    options.validate().map_err(|e| crate::fit_error(&e))?;
    if o.get("plane_point").is_some_and(|p| *p != CValue::Null) && crate::vector(o, "plane_normal")?.is_none() {
        return Err(schema("plane_point is for a call with plane_normal"));
    }
    Ok(options)
}

/// The result, whether it may be a local optimum only, and the report.
pub(crate) fn run(
    options: &PolyOptions,
    pts: &PointsView<'_>,
    params: &FitParams,
) -> Result<(FitResult, bool, Report), FitError> {
    let m = fit_polyline(pts, params, options)?;
    let report = Report {
        segment_of: m.segment_of,
        segments: m.segments.len(),
        uncertainty: m.uncertainty_m,
        sigma: m.sigma_m,
        backward: m.backward_m,
    };
    Ok((m.result, m.local_optimum_only, report))
}

/// `params.chain`.
pub(crate) fn value(o: &PolyOptions) -> CValue {
    let end = |p: Option<[f64; 3]>| p.map_or(CValue::Null, |p| nums(&p));
    obj([
        ("first", end(o.first)),
        ("last", end(o.last)),
        ("order_tol", num(o.order_tol_m)),
        ("vertices", CValue::Num(o.vertices as f64)),
    ])
}

/// `chain.segments`: what follows from the residuals and the segment of each.
fn segments(n: usize, residuals: &[f64], segment_of: &[usize]) -> Option<CValue> {
    let mut parts = vec![Vec::new(); n];
    for (r, k) in residuals.iter().zip(segment_of) {
        parts.get_mut(*k)?.push(*r);
    }
    let one = |r: &Vec<f64>| {
        let s = ResidualStats::of(r).ok()?;
        Some(obj([("max", num(s.max)), ("min", num(s.min)), ("n", CValue::Num(s.n as f64)), ("rms", num(s.rms))]))
    };
    parts.iter().map(one).collect::<Option<Vec<_>>>().map(CValue::Arr)
}

/// The members of the value.
pub(crate) fn members(r: &FitResult, report: &Report) -> Option<[(&'static str, CValue); 2]> {
    let segments = segments(report.segments, &r.residuals, &report.segment_of)?;
    let of: Vec<f64> = report.segment_of.iter().map(|k| *k as f64).collect();
    let chain = obj([
        ("backward", num(report.backward)),
        ("segments", segments),
        ("sigma", num(report.sigma)),
        ("uncertainty", nums(&report.uncertainty)),
    ]);
    Some([("chain", chain), ("segment_of", nums(&of))])
}

/// Checks those members of a stored value whose feature is `f`, and `params.chain`.
pub(crate) fn check(f: &FittedFeature, o: &Members, params: &Members) -> Result<(), TreeError> {
    let FittedFeature::Polyline { vertices } = f else { return Err(wrong("the feature is no polyline")) };
    let given = exactly(params.get("chain"), "params.chain", &["first", "last", "order_tol", "vertices"])?;
    if number(given, "vertices")? != vertices.len() as f64 {
        return Err(wrong("the polyline has not the number of vertices that was asked for"));
    }
    let flat = o.contains_key("frame");
    let chain = exactly(o.get("chain"), "chain", &["backward", "segments", "sigma", "uncertainty"])?;
    let u = numbers(chain, "uncertainty")?;
    if u.len() != vertices.len() || !u.iter().all(|x| *x >= 0.0) || number(chain, "sigma")? < 0.0 {
        return Err(wrong("there is not one uncertainty for each vertex"));
    }
    for (key, at, u) in [("first", vertices.first(), u.first()), ("last", vertices.last(), u.last())] {
        if given.get(key) == Some(&CValue::Null) {
            continue;
        }
        let end = vector::<3>(given, key)?;
        // In a projection plane the foot of the given one is the vertex.
        if (!flat && at != Some(&end)) || u != Some(&0.0) {
            return Err(wrong(&format!("the {key} vertex is not the given one")));
        }
    }
    let backward = number(chain, "backward")?;
    // The fit compares them in units of its own.
    if backward < 0.0 || backward > number(given, "order_tol")? * (1.0 + 1e-9) {
        return Err(wrong("a point is farther behind the one before it than order_tol"));
    }
    let residuals = numbers(o, "residuals")?;
    let of = numbers(o, "segment_of")?;
    let n = vertices.len() - 1;
    let is_segment = |x: &f64| *x >= 0.0 && *x < n as f64 && x.fract() == 0.0;
    if of.len() != residuals.len() || !of.iter().all(is_segment) || !residuals.iter().all(|r| *r >= 0.0) {
        return Err(wrong("segment_of does not name a segment for each point, or a distance is negative"));
    }
    // In range and whole, so the conversions are exact.
    let of: Vec<usize> = of.into_iter().map(|x| x as usize).collect();
    if (0..n).any(|k| of.iter().filter(|s| **s == k).take(2).count() < 2) {
        return Err(wrong("a segment has fewer than two points"));
    }
    if segments(n, &residuals, &of).as_ref() != chain.get("segments") {
        return Err(wrong("segments is not that of the distances"));
    }
    Ok(())
}

/// The parameters of the command, and whether they are required.
pub(crate) fn params() -> Vec<(&'static str, CValue, bool)> {
    let count = format!(
        "Number of vertices, 2 to {MAX_VERTICES}; one more than the segments. At least two points for each are needed."
    );
    let CValue::Obj(mut vertices) = described("integer", &count) else { return Vec::new() };
    vertices.insert("minimum".to_string(), CValue::Num(2.0));
    vertices.insert("maximum".to_string(), CValue::Num(MAX_VERTICES as f64));
    let order = "How far a point may lie behind the one before it along the polyline, 0.0001 m if omitted. Points farther behind are in disorder, and the fit is refused (not_ordered). Points that are closer together than their noise need more.";
    let mut out = vec![
        ("vertices", CValue::Obj(vertices), true),
        ("first", three(length(), "Given first vertex; fitted too if omitted."), false),
        ("last", three(length(), "Given last vertex; fitted too if omitted."), false),
        ("order_tol", saying(within(length(), 0.0, MAX_ORDER_TOL), order), false),
    ];
    out.extend(plane_params("the polyline"));
    out
}

/// The parameters of a projection plane that a fit in space can have.
pub(crate) fn plane_params(what: &str) -> [(&'static str, CValue, bool); 2] {
    let normal = format!(
        "Normal of a projection plane, of any length: the points are projected onto it, and {what} lies in it. In space if omitted."
    );
    let point = "A point of that plane; the origin if omitted.";
    [("plane_normal", three(ratio(), &normal), false), ("plane_point", three(length(), point), false)]
}

/// The schema of the member `chain` of the result. `segment_of` is as long as the points and stands in the
/// project only.
pub(crate) fn result() -> (&'static str, CValue) {
    let segment = object(
        &["max", "min", "n", "rms"],
        vec![
            ("max", saying(length(), "Largest distance of its points.")),
            ("min", saying(length(), "Smallest distance of its points.")),
            ("n", described("integer", "Number of its points.")),
            ("rms", saying(length(), "Root mean square of the distances of its points.")),
        ],
    );
    let list = |items: CValue, d: &str| {
        obj([("type", crate::text("array")), ("items", items), ("description", crate::text(d))])
    };
    let u = "Standard uncertainty of each vertex from the scatter of the points alone, 0 for a given one: how far noise like this moves it. At a slight bend it is large along the segments.";
    let all = object(
        &["backward", "segments", "sigma", "uncertainty"],
        vec![
            ("backward", saying(length(), "The most that a point lies behind the one before it along the polyline.")),
            (
                "segments",
                list(segment, "The segments from the first vertex to the last; each point belongs to the nearest one."),
            ),
            ("sigma", saying(length(), "Standard deviation of one coordinate of the points across the polyline.")),
            ("uncertainty", list(length(), u)),
        ],
    );
    ("chain", saying(all, "What the feature does not say of the polyline."))
}

pub(crate) fn words() -> (&'static str, &'static str) {
    (
        "Fit polyline",
        "Fits a polyline with a given number of vertices to points in their order along a curve, by least squares of the distances from the nearest segment. In space, or in a plane onto which the points are projected. On a smooth curve other vertices can be nearly as good; local_optimum_only says so.",
    )
}
