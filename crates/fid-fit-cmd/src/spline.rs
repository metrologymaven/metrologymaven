//! The least-squares smoothing spline (`KRN.LSQ.CURVE.SPLINE`), the command `fit.ls_spline@1`. It is one of
//! [`crate::more`] whose value says more:
//!
//! | member | what |
//! |---|---|
//! | `curve` | `bending`, the root mean square of the second derivative; `passes_used` and `last_gain`, how many passes changed the curve and by what part the last of them lowered the sum |
//! | `parameters` | for each point the parameter of its foot on the curve |
//! | `params.spline` | `degree`, `knot_rule`, `knot_count` or `knots` (the other is null), `lambda`, `passes`, `order_tol` |
//! | `frame`, `off_plane` | with a projection plane only, as of the fits that need one |

// `FitError` is returned at most once per call, as in `fid-fit`.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_fit::contract::{FitError, FitParams, FitResult, FittedFeature, PointsView};
use fid_fit::ls_poly::DEFAULT_ORDER_TOL_M;
use fid_fit::ls_spline::{fit_spline, KnotRule, SplineOptions, MAX_DEGREE, MAX_KNOTS, MAX_PASSES};
use fid_project::TreeError;

use crate::defs::{described, length, object, ratio, saying, strs};
use crate::more::{given, within};
use crate::shape::{exactly, number, numbers, text, wrong, Members};
use crate::{num, nums, obj, schema};

/// Largest `order_tol` of a call, metres.
const MAX_ORDER_TOL: f64 = 1e3;
/// Largest `lambda` of a call: with much less the curve is straight already.
const MAX_LAMBDA: f64 = 1e6;
const RULES: [&str; 3] = ["uniform", "averaging", "explicit"];

/// What the fit says beside the result.
pub(crate) struct Report {
    parameters: Vec<f64>,
    bending: f64,
    used: u32,
    last_gain: f64,
}

fn whole(o: &BTreeMap<String, CValue>, key: &str, least: u32, most: u32) -> Result<Option<u32>, BusError> {
    match given(o, key)? {
        None => Ok(None),
        // In range and whole, so the conversion is exact.
        Some(x) if (f64::from(least)..=f64::from(most)).contains(&x) && x.fract() == 0.0 => Ok(Some(x as u32)),
        Some(_) => Err(schema(&format!("{key} must be a whole number from {least} to {most}"))),
    }
}

/// The options in a call.
pub(crate) fn read(o: &BTreeMap<String, CValue>) -> Result<SplineOptions, BusError> {
    let count = whole(o, "knot_count", 0, MAX_KNOTS as u32)?;
    let list = match o.get("knots") {
        None | Some(CValue::Null) => None,
        Some(CValue::Arr(a)) => {
            let all = a.iter().map(|x| if let CValue::Num(x) = x { Some(*x) } else { None });
            Some(all.collect::<Option<Vec<_>>>().ok_or_else(|| schema("knots must be a list of numbers"))?)
        }
        Some(_) => return Err(schema("knots must be a list of numbers")),
    };
    let rule = match (o.get("knot_rule"), count, list) {
        (Some(CValue::Str(s)), Some(n), None) if s == "uniform" => KnotRule::Uniform(n),
        (Some(CValue::Str(s)), Some(n), None) if s == "averaging" => KnotRule::Averaging(n),
        (Some(CValue::Str(s)), None, Some(t)) if s == "explicit" => KnotRule::Explicit(t),
        (Some(CValue::Str(s)), _, _) if s == "explicit" => {
            return Err(schema("the rule explicit needs knots, and no knot_count"))
        }
        (Some(CValue::Str(s)), _, _) if RULES.contains(&s.as_str()) => {
            return Err(schema(&format!("the rule {s} needs knot_count, and no knots")))
        }
        _ => return Err(schema("knot_rule must be uniform, averaging or explicit")),
    };
    let options = SplineOptions {
        degree: whole(o, "degree", 1, MAX_DEGREE)?,
        knots: Some(rule),
        lambda: given(o, "lambda")?,
        passes: whole(o, "passes", 0, MAX_PASSES)?,
        order_tol_m: given(o, "order_tol")?.unwrap_or(DEFAULT_ORDER_TOL_M),
    };
    options.validate().map_err(|e| crate::fit_error(&e))?;
    if o.get("plane_point").is_some_and(|p| *p != CValue::Null) && crate::vector(o, "plane_normal")?.is_none() {
        return Err(schema("plane_point is for a call with plane_normal"));
    }
    Ok(options)
}

pub(crate) fn run(
    options: &SplineOptions,
    pts: &PointsView<'_>,
    params: &FitParams,
) -> Result<(FitResult, Report), FitError> {
    let m = fit_spline(pts, params, options)?;
    let report = Report { parameters: m.parameters, bending: m.bending_m, used: m.passes_used, last_gain: m.last_gain };
    Ok((m.result, report))
}

/// `params.spline`.
pub(crate) fn value(o: &SplineOptions) -> CValue {
    let whole = |x: Option<u32>| x.map_or(CValue::Null, |x| CValue::Num(f64::from(x)));
    let (rule, count, list) = match &o.knots {
        Some(KnotRule::Uniform(n)) => ("uniform", whole(Some(*n)), CValue::Null),
        Some(KnotRule::Averaging(n)) => ("averaging", whole(Some(*n)), CValue::Null),
        Some(KnotRule::Explicit(t)) => ("explicit", CValue::Null, nums(t)),
        None => ("", CValue::Null, CValue::Null),
    };
    obj([
        ("degree", whole(o.degree)),
        ("knot_count", count),
        ("knot_rule", crate::text(rule)),
        ("knots", list),
        ("lambda", o.lambda.map_or(CValue::Null, num)),
        ("order_tol", num(o.order_tol_m)),
        ("passes", whole(o.passes)),
    ])
}

/// The members of the value.
pub(crate) fn members(report: &Report) -> [(&'static str, CValue); 2] {
    let curve = obj([
        ("bending", num(report.bending)),
        ("last_gain", num(report.last_gain)),
        ("passes_used", CValue::Num(f64::from(report.used))),
    ]);
    [("curve", curve), ("parameters", nums(&report.parameters))]
}

/// Checks those members of a stored value whose feature is `f`, and `params.spline`.
pub(crate) fn check(f: &FittedFeature, o: &Members, params: &Members) -> Result<(), TreeError> {
    let FittedFeature::Spline { degree, knots, .. } = f else { return Err(wrong("the feature is no spline")) };
    let keys = ["degree", "knot_count", "knot_rule", "knots", "lambda", "order_tol", "passes"];
    let given = exactly(params.get("spline"), "params.spline", &keys)?;
    if number(given, "degree")? != f64::from(*degree) {
        return Err(wrong("the degree is not the given one"));
    }
    // `shape::feature_of` has counted the knots, the ends included.
    let p = *degree as usize;
    let inner = knots.get(p + 1..knots.len() - p - 1).unwrap_or_default();
    let n = inner.len() as f64;
    let null = |key: &str| given.get(key) == Some(&CValue::Null);
    let fits = match text(given, "knot_rule")? {
        "explicit" => null("knot_count") && numbers(given, "knots")? == inner,
        "uniform" => {
            let even = inner.iter().zip(1u32..).all(|(t, k)| *t == f64::from(k) / (n + 1.0));
            null("knots") && number(given, "knot_count")? == n && even
        }
        "averaging" => null("knots") && number(given, "knot_count")? == n,
        _ => return Err(wrong("the rule of the knots is unknown")),
    };
    if !fits {
        return Err(wrong("the knots are not those of the rule"));
    }
    let passes = number(given, "passes")?;
    if number(given, "lambda")? < 0.0 || number(given, "order_tol")? < 0.0 || !(0.0..=100.0).contains(&passes) {
        return Err(wrong("lambda, order_tol or passes is out of its range"));
    }
    let curve = exactly(o.get("curve"), "curve", &["bending", "last_gain", "passes_used"])?;
    let (used, gain) = (number(curve, "passes_used")?, number(curve, "last_gain")?);
    if used < 0.0
        || used.fract() != 0.0
        || used > passes
        || !(0.0..=1.0).contains(&gain)
        || (used == 0.0) != (gain == 0.0)
    {
        return Err(wrong("passes_used and last_gain do not suit the passes"));
    }
    if number(curve, "bending")? < 0.0 {
        return Err(wrong("bending is negative"));
    }
    let residuals = numbers(o, "residuals")?;
    let u = numbers(o, "parameters")?;
    if u.len() != residuals.len() || !u.iter().all(|u| (0.0..=1.0).contains(u)) || !residuals.iter().all(|r| *r >= 0.0)
    {
        return Err(wrong("there is not one parameter from 0 to 1 for each point, or a distance is negative"));
    }
    Ok(())
}

/// The parameters of the command, and whether the schema requires them. Degree, rule, `lambda` and passes have to
/// be given too, but a call without one gets as far as [`read`], which says which one is missing.
pub(crate) fn params() -> Vec<(&'static str, CValue, bool)> {
    let whole = |d: &str, least: f64, most: f64| match described("integer", d) {
        CValue::Obj(mut o) => {
            o.insert("minimum".to_string(), CValue::Num(least));
            o.insert("maximum".to_string(), CValue::Num(most));
            CValue::Obj(o)
        }
        other => other,
    };
    let CValue::Obj(mut rule) = described("string", "Where the knots between the ends go: `uniform` with even gaps, `averaging` with about as many points in each span, `explicit` as given in `knots`. It must be given.") else {
        return Vec::new();
    };
    rule.insert("enum".to_string(), strs(&RULES));
    let list = obj([
        ("type", crate::text("array")),
        ("items", saying(within(ratio(), 0.0, 1.0), "A knot: the part of the length along the points.")),
        ("maxItems", CValue::Num(MAX_KNOTS as f64)),
        ("description", crate::text("Of the rule `explicit`: the knots between the ends, greater than 0, less than 1, ascending; one can stand up to `degree` times.")),
    ]);
    let lambda = "Weight of the bending against the sum of the squared distances; 0 for none. The bending is the integral of the squared second derivative by the parameter, which runs from 0 to 1, so the weight does not change with the size of the part. Start with a small one, such as 1e-12. It must be given: there is no default.";
    let passes = "How often the parameters of the points are corrected and the curve is solved again; 0 keeps the length along the points as parameter. `last_gain` of the result says whether more would help; 10 is mostly enough. It must be given: there is no default.";
    let order = "A point that is farther than this from its place in the order, 0.0001 m if omitted, and nearer to the curve elsewhere, is in disorder, and the fit is refused (not_ordered).";
    let mut out = vec![
        ("degree", whole("Degree of the curve, 1 to 5; 3 is common. It must be given.", 1.0, f64::from(MAX_DEGREE)), false),
        ("knot_rule", CValue::Obj(rule), false),
        ("knot_count", whole("Of the rules `uniform` and `averaging`: the number of knots between the ends. The curve has that many control points and `degree` + 1 more.", 0.0, MAX_KNOTS as f64), false),
        ("knots", list, false),
        ("lambda", saying(within(ratio(), 0.0, MAX_LAMBDA), lambda), false),
        ("passes", whole(passes, 0.0, f64::from(MAX_PASSES)), false),
        ("order_tol", saying(within(length(), 0.0, MAX_ORDER_TOL), order), false),
    ];
    out.extend(crate::chain::plane_params("the curve"));
    out
}

/// The schema of the member `curve` of the result. `parameters` is as long as the points and stands in the
/// project only.
pub(crate) fn result() -> (&'static str, CValue) {
    let all = object(
        &["bending", "last_gain", "passes_used"],
        vec![
            ("bending", saying(length(), "Root mean square of the second derivative of the curve by its parameter from 0 to 1.")),
            ("last_gain", saying(ratio(), "By what part the last pass that changed the curve lowered the sum. Not near 0: more passes would change the curve further.")),
            ("passes_used", described("integer", "Passes that changed the curve. Fewer than asked for: the others found nothing better.")),
        ],
    );
    ("curve", saying(all, "What the feature does not say of the curve."))
}

pub(crate) fn words() -> (&'static str, &'static str) {
    (
        "Fit spline curve",
        "Fits a smooth B-spline curve to points in their order along a contour, by least squares of the distances plus a weight on its bending. Degree, knots, weight and passes have to be named: they shape the curve. In space, or in a plane onto which the points are projected. A corner of the contour is rounded off.",
    )
}
