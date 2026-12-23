//! `fit.reject_outliers@1`: a fit without the points that an outlier policy leaves out (`KRN.OUT.RUN`,
//! `fid_filter::run`). The feature is stored as that of the fit itself, with the member `rejection`
//! beside it, so that nobody can take it for a fit of all the points:
//!
//! | member | what |
//! |---|---|
//! | `policy` | the policy with all its parameters, `algorithm`, and `max_excluded_fraction` |
//! | `max_iterations`, `iterations`, `stop` | how long the run could go on, and why it ended |
//! | `point_count`, `excluded`, `excluded_count`, `excluded_digest`, `status` | the points of the input, and those that were left out |
//! | `impact` | null when none was; else the fit of all points, `before`, and what the exclusion changed. When that fit was refused, `before` is null and `refused` says with which error |
//! | `record_digest` | the digest of the record (`fid_filter::disclose::ExclusionRecord::encode`) |
//! | `warning` | null when no point was left out; else what to look at |
//!
//! `residuals`, and the points that a certificate names, are those of the kept points in their order.
//! `off_plane` is about all points.
//!
//! A stored value is checked by making its record again from the other members.
//!
//! The gate policies are not offered: a point set of a project has no distances to a nominal shape.

use std::collections::BTreeMap;

use fid_bus::error::{BusError, Detail};
use fid_canon::CValue;
use fid_filter::disclose::{ExclusionRecord, FitSnapshot};
use fid_filter::policy::{
    outlier_algorithm_id, MethodStatus, OutlierPolicy, PolicyError, PolicyKind, PolicySpec, ScaleEstimator, Side,
    DEFAULT_MAX_EXCLUDED_FRACTION, MAX_RANSAC_ITERATIONS,
};
use fid_filter::run::{reject_outliers, RunError, StopCondition, MAX_ITERATIONS};
use fid_filter::{ransac, stat};
use fid_fit::contract::{AlgorithmId, FitParams, FittedFeature, PointsView, Primitive, ResidualStats};
use fid_project::TreeError;
use fid_registry::{CommandDef, DefError};

use crate::defs::{self, angle, described, digest, length, limited, object, ratio, saying, strs, three};
use crate::more::{given, within, Extra, Found, MAX_SEED};
use crate::shape::{exactly, feature_of, feature_value, number, text, wrong, Members};
use crate::{commands, fit_error, num, nums, obj, schema, unmet, FitCommand, Runner};

/// The command.
pub const COMMAND: &str = "fit.reject_outliers";
/// The policies that a call can name.
pub const POLICIES: [PolicyKind; 3] = [PolicyKind::NSigma, PolicyKind::RobustScale, PolicyKind::Ransac];

/// The fits that can run under a policy: those with the parameters of the contract, other options at their
/// defaults. `fid-filter` has no distance from a torus or a paraboloid.
pub fn fits() -> impl Iterator<Item = &'static FitCommand> {
    commands().filter(|c| matches!(c.fit, Runner::Plain(_)) && !c.torus() && !c.dish())
}

/// The algorithm IDs of the policies.
pub(crate) fn policy_algorithms() -> [String; 3] {
    [
        outlier_algorithm_id(PolicyKind::NSigma, stat::VERSION).to_string(),
        outlier_algorithm_id(PolicyKind::RobustScale, stat::VERSION).to_string(),
        outlier_algorithm_id(PolicyKind::Ransac, ransac::VERSION).to_string(),
    ]
}

/// How a call names a fit: its algorithm without the version.
pub fn name_of(c: &FitCommand) -> String {
    format!("fit.{}.{}", c.primitive.slug(), c.method.slug())
}

/// A policy with its limits, as a call or a value gives it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rejection {
    spec: PolicySpec,
    max_iterations: u32,
}

fn whole(o: &BTreeMap<String, CValue>, key: &str, most: f64) -> Result<u64, BusError> {
    match given(o, key)? {
        // In range and whole, so the conversion is exact.
        Some(x) if (0.0..=most).contains(&x) && x.fract() == 0.0 => Ok(x as u64),
        Some(_) => Err(schema(&format!("{key} must be a whole number from 0 to {most}"))),
        None => Err(schema(&format!("{key} must be given"))),
    }
}

fn slug<'v>(o: &'v BTreeMap<String, CValue>, key: &str) -> Result<Option<&'v str>, BusError> {
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s)),
        Some(_) => Err(schema(&format!("{key} must be a text"))),
    }
}

/// The parameters of a policy beside those of every policy.
fn own(kind: PolicyKind) -> &'static [&'static str] {
    match kind {
        PolicyKind::NSigma => &["k", "side"],
        PolicyKind::RobustScale => &["k", "scale", "side"],
        PolicyKind::Ransac => &["iterations", "min_inliers", "seed", "threshold_m"],
        _ => &[],
    }
}

fn policy(o: &BTreeMap<String, CValue>) -> Result<OutlierPolicy, BusError> {
    let unknown = || schema("policy must be one of nsigma, robust_scale, ransac");
    let kind = slug(o, "policy")?.and_then(PolicyKind::parse).filter(|k| POLICIES.contains(k)).ok_or_else(unknown)?;
    // The seed is also that of a fit with random starts.
    for key in ["iterations", "k", "min_inliers", "scale", "side", "threshold_m"] {
        if !own(kind).contains(&key) && !matches!(o.get(key), None | Some(CValue::Null)) {
            return Err(schema(&format!("{key} is not a parameter of the policy {}", kind.slug())));
        }
    }
    let must = |key: &str| given(o, key)?.ok_or_else(|| schema(&format!("{key} must be given")));
    let side = || match slug(o, "side")? {
        None => Ok(Side::Both),
        Some(s) => Side::parse(s).ok_or_else(|| schema("side must be both, positive or negative")),
    };
    Ok(match kind {
        PolicyKind::NSigma => OutlierPolicy::NSigma { k: must("k")?, side: side()? },
        PolicyKind::RobustScale => {
            let scale = match slug(o, "scale")? {
                None => ScaleEstimator::Mad,
                Some(s) => ScaleEstimator::parse(s).ok_or_else(|| schema("scale must be mad or qn"))?,
            };
            OutlierPolicy::RobustScale { k: must("k")?, scale, side: side()? }
        }
        _ => OutlierPolicy::Ransac {
            threshold_m: must("threshold_m")?,
            // At most 2^20 and 2^24, so the conversions are exact.
            iterations: whole(o, "iterations", f64::from(MAX_RANSAC_ITERATIONS))? as u32,
            min_inliers: whole(o, "min_inliers", MAX_POINTS)? as u32,
            seed: whole(o, "seed", MAX_SEED)?,
        },
    })
}

/// Largest number of points of a fit (`fid_fit`), as a number.
const MAX_POINTS: f64 = 16_777_216.0;

/// The fit and the policy that a call names.
pub(crate) fn read(o: &BTreeMap<String, CValue>) -> Result<(&'static FitCommand, Rejection), BusError> {
    let name = slug(o, "fit")?.unwrap_or_default();
    let c = fits().find(|c| name_of(c) == name).ok_or_else(|| schema("fit must be the name of a fit"))?;
    for (key, takes) in [
        ("direction", c.direction),
        ("near", c.near()),
        ("plane_normal", c.plane),
        ("plane_point", c.plane),
        ("radius", c.radius),
        ("min_coverage", c.coverage),
    ] {
        if !takes && !matches!(o.get(key), None | Some(CValue::Null)) {
            return Err(schema(&format!("{name} has no {key}")));
        }
    }
    let policy = policy(o)?;
    if !c.seeded && policy.kind() != PolicyKind::Ransac && given(o, "seed")?.is_some() {
        return Err(schema("neither the fit nor the policy draws random numbers: seed must not be given"));
    }
    let max_excluded_fraction = given(o, "max_excluded_fraction")?.unwrap_or(DEFAULT_MAX_EXCLUDED_FRACTION);
    let spec = PolicySpec { policy, max_excluded_fraction, target: c.primitive };
    let max_iterations = whole(o, "max_iterations", f64::from(MAX_ITERATIONS))? as u32;
    Ok((c, Rejection { spec, max_iterations }))
}

fn policy_error(e: &PolicyError) -> BusError {
    let m = e.to_string();
    match e {
        PolicyError::InvalidParameter { .. } => schema(&m),
        PolicyError::TooFewRemaining { .. } | PolicyError::ExcessiveExclusion { .. } | PolicyError::NoConsensus => {
            unmet(&m)
        }
        _ => crate::internal(&m),
    }
}

/// The bus error of a run without a result; a fit has the class of [`fit_error`].
fn run_error(e: &RunError) -> BusError {
    match e {
        RunError::Fit(e) => fit_error(e),
        // The class of the fit's error, with the advice of the run's.
        RunError::NoFirstFit(f) => match fit_error(f) {
            BusError::Precondition(why, _) => BusError::Precondition(why, Detail::new(&e.to_string())),
            other => other,
        },
        RunError::Policy(e) => policy_error(e),
        RunError::Disclose(_) | RunError::Cancelled => crate::internal(&e.to_string()),
    }
}

impl Rejection {
    /// Runs `c` under the policy: what it found, and the member `rejection`; `None` when it was cancelled.
    pub(crate) fn run(
        &self,
        c: &FitCommand,
        pts: &PointsView<'_>,
        params: &FitParams,
        extra: &Extra,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<(Found, CValue)>, BusError> {
        let Runner::Plain(fit) = c.fit else { return Err(schema("the fit has options of its own")) };
        let settings = (&self.spec, self.max_iterations);
        let o = match reject_outliers(fit, pts, (params, extra.seed), settings, None, cancelled) {
            Err(RunError::Cancelled) => return Ok(None),
            Err(RunError::Fit(e) | RunError::NoFirstFit(e)) if e.code() == "cancelled" => return Ok(None),
            r => r.map_err(|e| run_error(&e))?,
        };
        let run = (self.max_iterations, o.iterations, o.stop);
        let first = value(&self.spec, run, &o.record).ok_or_else(|| crate::internal("no form of the record"))?;
        // A value has no -0, so the record is that of the numbers in the value.
        let bad = |e: TreeError| crate::internal(&e.to_string());
        let feature = feature_value(&o.fit.feature).ok_or_else(|| crate::internal("no form of the feature"))?;
        let after = (feature_of(Some(&feature)).map_err(bad)?, o.fit.stats);
        let mut rejection = again(c.primitive, &first, after).map_err(bad)?;
        if let CValue::Obj(r) = &mut rejection {
            let words = warning(&name_at(c), r);
            r.insert("warning".to_string(), words);
        }
        let found = Found { flag: o.local_optimum_only, ..Found::of(o.fit) };
        Ok(Some((found, rejection)))
    }
}

// ------------------------------------------------------------------ the value

fn stats_value(s: &ResidualStats) -> CValue {
    obj([
        ("max", num(s.max)),
        ("mean", num(s.mean)),
        ("min", num(s.min)),
        ("n", crate::count(s.n)),
        ("rms", num(s.rms)),
        ("std_dev", num(s.std_dev)),
    ])
}

fn policy_value(spec: &PolicySpec, algorithm: &AlgorithmId) -> CValue {
    let mut v = vec![
        ("algorithm", crate::text(&algorithm.to_string())),
        ("max_excluded_fraction", num(spec.max_excluded_fraction)),
        ("policy", crate::text(spec.policy.kind().slug())),
    ];
    match spec.policy {
        OutlierPolicy::NSigma { k, side } => v.extend([("k", num(k)), ("side", crate::text(side.slug()))]),
        OutlierPolicy::RobustScale { k, scale, side } => {
            v.extend([("k", num(k)), ("scale", crate::text(scale.slug())), ("side", crate::text(side.slug()))]);
        }
        OutlierPolicy::Ransac { threshold_m, iterations, min_inliers, seed } => v.extend([
            ("threshold_m", num(threshold_m)),
            ("iterations", num(f64::from(iterations))),
            ("min_inliers", num(f64::from(min_inliers))),
            // At most `MAX_SEED`, so exact.
            ("seed", num(seed as f64)),
        ]),
        OutlierPolicy::NominalGate { .. } | OutlierPolicy::ToleranceBand { .. } => {}
    }
    CValue::Obj(v.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn value(
    spec: &PolicySpec,
    (max_iterations, iterations, stop): (u32, u32, StopCondition),
    r: &ExclusionRecord,
) -> Option<CValue> {
    let impact = match (r.impact(), r.refused_before()) {
        (None, None) => CValue::Null,
        (None, Some((code, _))) => obj([("before", CValue::Null), ("refused", crate::text(code))]),
        (Some(i), _) => {
            let (feature, stats) = i.before();
            let d = i.stats_delta();
            let before = obj([("feature", feature_value(feature)?), ("stats", stats_value(stats))]);
            obj([
                ("before", before),
                ("opposed_directions", defs::strs(i.opposed_directions())),
                (
                    "stats_delta",
                    obj([
                        ("max", num(d.max)),
                        ("mean", num(d.mean)),
                        ("min", num(d.min)),
                        ("rms", num(d.rms)),
                        ("std_dev", num(d.std_dev)),
                    ]),
                ),
            ])
        }
    };
    let bytes = r.encode().ok()?;
    Some(obj([
        ("excluded", nums(&r.excluded().iter().map(|i| f64::from(*i)).collect::<Vec<_>>())),
        ("excluded_count", crate::count(r.excluded_count())),
        ("excluded_digest", crate::text(r.digest().as_str())),
        ("impact", impact),
        ("iterations", num(f64::from(iterations))),
        ("max_iterations", num(f64::from(max_iterations))),
        ("point_count", crate::count(r.point_count())),
        ("policy", policy_value(spec, r.algorithm())),
        ("record_digest", crate::text(fid_project::value_digest(&bytes).as_str())),
        ("status", crate::text(r.status().code())),
        ("stop", crate::text(stop.code())),
    ]))
}

const KEYS: [&str; 11] = [
    "excluded",
    "excluded_count",
    "excluded_digest",
    "impact",
    "iterations",
    "max_iterations",
    "point_count",
    "policy",
    "record_digest",
    "status",
    "stop",
];

fn stats_of(o: &Members) -> Result<ResidualStats, TreeError> {
    let s = exactly(o.get("stats"), "stats", &["max", "mean", "min", "n", "rms", "std_dev"])?;
    Ok(ResidualStats {
        n: at_most(s, "n", MAX_POINTS)? as usize,
        rms: number(s, "rms")?,
        max: number(s, "max")?,
        min: number(s, "min")?,
        mean: number(s, "mean")?,
        std_dev: number(s, "std_dev")?,
    })
}

fn at_most(o: &Members, key: &str, most: f64) -> Result<u32, TreeError> {
    let x = number(o, key)?;
    if !(0.0..=most).contains(&x) || x.fract() != 0.0 {
        return Err(wrong(&format!("{key} is not a count")));
    }
    // Whole, and `most` is at most 2^24.
    Ok(x as u32)
}

/// The member `rejection` made anew from the numbers of `v` and the final fit.
fn again(p: Primitive, v: &CValue, after: FitSnapshot) -> Result<CValue, TreeError> {
    let o = exactly(Some(v), "rejection", &KEYS)?;
    let refused = |e: &dyn std::fmt::Display| wrong(&format!("rejection: {e}"));
    let Some(CValue::Obj(given)) = o.get("policy") else { return Err(wrong("policy is not an object")) };
    let spec = PolicySpec {
        policy: policy(given).map_err(|e| refused(&e.detail().as_untrusted_str()))?,
        max_excluded_fraction: number(given, "max_excluded_fraction")?,
        target: p,
    };
    let algorithm = AlgorithmId::parse(text(given, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    let status = match text(o, "status")? {
        s if s == MethodStatus::Decided.code() => MethodStatus::Decided,
        s if s == MethodStatus::ZeroScale.code() => MethodStatus::ZeroScale,
        _ => return Err(wrong("status is unknown")),
    };
    let stop = text(o, "stop")?;
    let stop = StopCondition::ALL.into_iter().find(|s| s.code() == stop).ok_or_else(|| wrong("stop is unknown"))?;
    let most = at_most(o, "max_iterations", f64::from(MAX_ITERATIONS))?;
    let done = at_most(o, "iterations", f64::from(MAX_ITERATIONS))?;
    if done == 0 || done > most || (stop == StopCondition::IterationLimit && done != most) {
        return Err(wrong("the number of iterations does not go with the stop"));
    }
    let points = at_most(o, "point_count", MAX_POINTS)? as usize;
    let mut excluded = Vec::new();
    let Some(CValue::Arr(list)) = o.get("excluded") else { return Err(wrong("excluded is not a list")) };
    for x in list {
        match x {
            CValue::Num(x) if (0.0..MAX_POINTS).contains(x) && x.fract() == 0.0 => excluded.push(*x as u32),
            _ => return Err(wrong("excluded does not name points")),
        }
    }
    if points != after.1.n + excluded.len() {
        return Err(wrong("the kept and the excluded points are not all points"));
    }
    let params = spec.encode().map_err(|e| refused(&e))?;
    let run = (most, done, stop);
    if let Some(CValue::Obj(i)) = o.get("impact") {
        if i.contains_key("refused") {
            let i = exactly(o.get("impact"), "impact", &["before", "refused"])?;
            let alone = (text(i, "refused")?, after);
            let record = ExclusionRecord::without_before(algorithm, params, points, excluded, status, alone);
            let record = record.map_err(|e| refused(&e))?;
            return value(&spec, run, &record).ok_or_else(|| wrong("the record has no form"));
        }
    }
    let impact = match o.get("impact") {
        Some(CValue::Null) => None,
        i => {
            let i = exactly(i, "impact", &["before", "opposed_directions", "stats_delta"])?;
            let b = exactly(i.get("before"), "before", &["feature", "stats"])?;
            Some(((feature_of(b.get("feature"))?, stats_of(b)?), after))
        }
    };
    let record = ExclusionRecord::new(algorithm, params, points, excluded, status, impact).map_err(|e| refused(&e))?;
    value(&spec, run, &record).ok_or_else(|| wrong("the record has no form"))
}

/// The beginning of the algorithm ID of a fit, up to the version.
fn name_at(c: &FitCommand) -> String {
    format!("{}@", name_of(c))
}

/// Checks the member `rejection` of a stored fit of a `p` with this feature and these statistics.
pub(crate) fn check(c: &FitCommand, v: &CValue, feature: FittedFeature, stats: ResidualStats) -> Result<(), TreeError> {
    if !matches!(c.fit, Runner::Plain(_)) {
        return Err(wrong("the fit does not run under a policy"));
    }
    let CValue::Obj(mut own) = v.clone() else { return Err(wrong("rejection is not an object")) };
    // It came later than the first values.
    if own.remove("warning").is_some_and(|w| w != warning(&name_at(c), &own)) {
        return Err(wrong("warning is not that of the rejection"));
    }
    let own = CValue::Obj(own);
    if again(c.primitive, &own, (feature, stats))? != own {
        return Err(wrong("rejection is not that of its numbers"));
    }
    Ok(())
}

// ------------------------------------------------------------------ the result of the command

/// Most excluded points that the result of the command names.
pub const SHOWN: usize = 100;
/// What the value and the result say when points were left out: of a fit that its extreme points decide...
pub const FORM_WARNING: &str = "Points were left out of a fit that is decided by its extreme points. A real defect of the part can be among them, and the zone or the envelope no longer shows it: look at the excluded points before you use this value.";
/// ...and of a least-squares fit.
pub const WARNING: &str = "Points were left out. A real defect of the part, such as a dent, can be among them, and neither the feature nor its residuals show it any more: look at the excluded points before you use this value.";

/// The words for a rejection of the algorithm `fit`: null when no point was left out.
fn warning(fit: &str, rejection: &Members) -> CValue {
    match rejection.get("excluded") {
        Some(CValue::Arr(list)) if list.is_empty() => CValue::Null,
        _ if fit.contains(".ls@") => crate::text(WARNING),
        _ => crate::text(FORM_WARNING),
    }
}

/// The member `rejection` of the result: that of the value with the first [`SHOWN`] of the excluded points,
/// and `excluded_cut`, which says so when there are more.
pub(crate) fn shown(rejection: &Members) -> CValue {
    let mut o = rejection.clone();
    let mut cut = CValue::Null;
    if let Some(CValue::Arr(list)) = o.get_mut("excluded") {
        if list.len() > SHOWN {
            let all = list.len();
            cut = crate::text(&format!(
                "only the first {SHOWN} of {all} excluded points are listed here; the stored value names all of them"
            ));
        }
        list.truncate(SHOWN);
    }
    o.insert("excluded_cut".to_string(), cut);
    CValue::Obj(o)
}

// ------------------------------------------------------------------ definition

fn one_of(names: &[&str], d: &str) -> CValue {
    obj([("type", crate::text("string")), ("enum", strs(names)), ("description", crate::text(d))])
}

fn params_schema(common: Vec<(&str, CValue)>) -> CValue {
    let names: Vec<String> = fits().map(name_of).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let policies = POLICIES.map(PolicyKind::slug);
    let count = |d: &str, lo: f64, hi: f64| within(described("integer", d), lo, hi);
    let mut p = common;
    p.extend([
        ("fit", one_of(&names, "The fit, by its algorithm. The parameters `direction`, `plane_normal`, `plane_point`, `radius` and `min_coverage` are those of its own command, and refused where that has none.")),
        ("policy", one_of(&policies, "What decides which points stay out. `robust_scale`: those farther than `k` robust scales from the median residual; `nsigma`: those farther than `k` standard deviations, which many outliers inflate; `ransac`: those not within `threshold_m` of the feature through a few points with which most agree (points, lines, planes, circles and spheres only).")),
        ("max_iterations", count("Fitting and judging ends when the same points stay out twice, or after so many rounds; see `stop`.", 1.0, f64::from(MAX_ITERATIONS))),
        ("max_excluded_fraction", saying(within(ratio(), 0.0, 0.999), "The call is refused when a round leaves out more than this part of the points; 0.25 if omitted.")),
        ("k", saying(within(ratio(), 0.0, 1e6), "For `robust_scale` and `nsigma`: the limit in scales or standard deviations.")),
        ("scale", one_of(&ScaleEstimator::ALL.iter().map(|s| s.slug()).collect::<Vec<_>>(), "For `robust_scale`: 1.4826 times the median absolute deviation (`mad`, also when omitted) or the Qn estimator.")),
        ("side", one_of(&Side::ALL.iter().map(|s| s.slug()).collect::<Vec<_>>(), "For `robust_scale` and `nsigma`: the sign of the residuals that can stay out; both if omitted.")),
        ("threshold_m", saying(within(length(), 0.0, defs::MAX_GIVEN), "For `ransac`: the largest distance of a point that agrees.")),
        ("iterations", count("For `ransac`: how many samples are tried.", 1.0, f64::from(MAX_RANSAC_ITERATIONS))),
        ("min_inliers", count("For `ransac`: the call is refused when fewer points agree.", 1.0, MAX_POINTS)),
        ("seed", count("Seed of the samples of `ransac`, for which it must be given, and of the random starts of a fit that has them. The same seed gives the same result.", 0.0, MAX_SEED)),
        ("direction", three(limited(ratio()), "Fixed direction or normal, for a fit that takes one.")),
        ("near", three(limited(ratio()), "About where the axis points, for example [0, 0, 1], for a cylinder whose axis is fitted.")),
        ("plane_normal", three(limited(ratio()), "Normal of the projection plane, for a fit in a plane, which needs it.")),
        ("plane_point", three(limited(length()), "A point of the projection plane; if omitted, the plane is at the height of the points, half way between the lowest and the highest along the normal.")),
        ("radius", saying(limited(length()), "Fixed radius, for a fit that takes one.")),
        ("min_coverage", saying(within(angle(), 0.0, core::f64::consts::TAU), "Least coverage, for a fit that takes one.")),
    ]);
    object(&["element", "fit", "max_iterations", "name", "policy"], p)
}

fn coordinates(items: CValue, d: &str) -> CValue {
    let two = [("minItems", CValue::Num(2.0)), ("maxItems", CValue::Num(3.0))];
    let mut o = BTreeMap::from([("type".to_string(), crate::text("array")), ("items".to_string(), items)]);
    o.insert("description".to_string(), crate::text(d));
    o.extend(two.map(|(k, v)| (k.to_string(), v)));
    CValue::Obj(o)
}

fn feature_schema() -> CValue {
    let mut kinds: Vec<&str> = Vec::new();
    for c in fits() {
        if !kinds.contains(&c.primitive.slug()) {
            kinds.push(c.primitive.slug());
        }
    }
    object(
        &["kind"],
        vec![
            ("a", saying(length(), "Half the longer axis of an ellipse.")),
            ("apex", three(length(), "The apex of a cone.")),
            ("b", saying(length(), "Half the shorter axis of an ellipse.")),
            (
                "c",
                coordinates(length(), "The point, or the centre; two coordinates in `frame` for a circle in a plane."),
            ),
            ("d", coordinates(ratio(), "Unit direction; two coordinates in `frame` for a line in a plane.")),
            ("half_angle", saying(angle(), "Angle between the axis and the surface of a cone.")),
            ("kind", one_of(&kinds, "The kind of feature. It decides which other members are there.")),
            ("n", three(ratio(), "Unit normal.")),
            (
                "p",
                coordinates(
                    length(),
                    "A point of the line, the plane or the axis; two coordinates in `frame` for a line in a plane.",
                ),
            ),
            ("r", saying(length(), "Radius.")),
        ],
    )
}

fn nullable(schema: CValue) -> CValue {
    let CValue::Obj(mut o) = schema else { return schema };
    o.insert("type".to_string(), strs(&["object", "null"]));
    CValue::Obj(o)
}

fn rejection_schema() -> CValue {
    let list = |item: CValue| obj([("type", crate::text("array")), ("items", item)]);
    let residual = "the distance of a point from the feature, as in the result of the command of the fit";
    let before =
        object(&["feature", "stats"], vec![("feature", feature_schema()), ("stats", defs::stats_schema(residual))]);
    let changed = ["max", "mean", "min", "rms", "std_dev"];
    let stats = object(&changed, changed.iter().map(|k| (*k, saying(length(), "After minus before."))).collect());
    let impact = object(
        &["before"],
        vec![
            ("before", saying(nullable(before), "The fit of all points; null when it was refused.")),
            (
                "opposed_directions",
                saying(
                    list(described("string", "A member of the feature.")),
                    "Directions that the exclusion turned to the other side: their numbers differ by the sign, not by a tilt.",
                ),
            ),
            ("refused", described("string", "The error with which the fit of all points was refused, as happens when many of them belong to something else.")),
            ("stats_delta", stats),
        ],
    );
    let policy = object(
        &["algorithm", "max_excluded_fraction", "policy"],
        vec![
            ("algorithm", described("string", "The algorithm ID of the policy.")),
            ("iterations", described("integer", "As given.")),
            ("k", saying(ratio(), "As given.")),
            ("max_excluded_fraction", saying(ratio(), "The limit that held.")),
            ("min_inliers", described("integer", "As given.")),
            ("policy", described("string", "The policy.")),
            ("scale", described("string", "The scale that was used.")),
            ("seed", described("integer", "As given.")),
            ("side", described("string", "The side that was judged.")),
            ("threshold_m", saying(length(), "As given.")),
        ],
    );
    object(
        &KEYS.into_iter().chain(["excluded_cut", "warning"]).collect::<Vec<_>>(),
        vec![
            ("excluded", saying(list(described("integer", "Number of a point, from 0.")), "The points that were left out, in ascending order, at most the first 100. The stored value names all of them.")),
            ("excluded_count", described("integer", "How many points were left out.")),
            ("excluded_cut", obj([("type", strs(&["string", "null"])), ("description", crate::text("Says so when `excluded` is only a part of them; else null."))])),
            ("excluded_digest", digest("The digest of the set of these points.")),
            ("impact", saying(nullable(impact), "What the exclusion changed; null when no point was left out.")),
            ("iterations", described("integer", "Rounds that were run.")),
            ("max_iterations", described("integer", "As given.")),
            ("point_count", described("integer", "Points of the input.")),
            ("policy", saying(policy, "The policy with its parameters, those omitted in the call too.")),
            ("record_digest", digest("The digest of the exclusion record.")),
            ("status", described("string", "`decided`, or `zero_scale` when the residuals have no spread to judge by, so that no point was left out.")),
            ("stop", one_of(&StopCondition::ALL.map(StopCondition::code), "`fixed_point`: another round leaves out the same points. `cycle`: the policy goes round between several sets of points, and the result is one of several; another `k` or policy may settle. `iteration_limit`: neither was reached, and the result can still change.")),
            ("warning", obj([("type", strs(&["string", "null"])), ("description", crate::text("What to look at before the value is used: given whenever points were left out; null when none was."))])),
        ],
    )
}

fn result_schema() -> CValue {
    let index = described("integer", "Number of a point among the kept ones, from 0.");
    let support = obj([("type", crate::text("array")), ("items", index)]);
    let certificate = object(
        &["gap", "support"],
        vec![
            ("gap", saying(length(), "How far the result can be from the proven optimum.")),
            ("support", saying(support, "The points that decide the result.")),
        ],
    );
    let frame = object(
        &["origin", "u", "v"],
        vec![
            ("origin", three(length(), "The point with the coordinates [0, 0].")),
            ("u", three(ratio(), "Unit vector of the first coordinate.")),
            ("v", three(ratio(), "Unit vector of the second coordinate.")),
        ],
    );
    let off = object(
        &["max", "min"],
        vec![("max", saying(length(), "Largest distance.")), ("min", saying(length(), "Smallest distance."))],
    );
    let stats = defs::stats_schema("the distance of a kept point, as in the result of the command of the fit");
    object(
        &["algorithm", "diagnostics", "digest", "element", "feature", "optimum", "output_digest", "rejection", "stats"],
        vec![
            ("algorithm", described("string", "The algorithm ID of the fit.")),
            ("certificate", saying(nullable(certificate), "What proves a zone or an envelope.")),
            ("diagnostics", defs::diagnostics_all()),
            ("digest", digest("The digest of the stored value, residuals and parameters included.")),
            ("element", defs::id("The new feature's ID.")),
            ("feature", feature_schema()),
            ("frame", saying(frame, "The coordinates of a fit in a plane.")),
            (
                "local_optimum_only",
                described(
                    "boolean",
                    "Some starts of the search ended at another result: doubt this one. False is no proof.",
                ),
            ),
            ("off_plane", saying(off, "How far all points of the input lie from the projection plane.")),
            crate::proof::schema(),
            crate::proof::warnings_schema(),
            ("output_digest", digest("The digest of the exact result of the kernel.")),
            ("rejection", rejection_schema()),
            ("stats", stats),
            ("zone_width", saying(length(), "Width of a zone; for a line in space its diameter.")),
        ],
    )
}

/// The definition of the command. `algorithms` are those of the fits; `common` the parameters that every fit
/// command has.
pub(crate) fn def(algorithms: &[String], common: Vec<(&str, CValue)>, since: &str) -> Result<CommandDef, DefError> {
    CommandDef::from_value(obj([
        ("id", crate::text(COMMAND)),
        ("major", CValue::Num(1.0)),
        ("title", crate::text("Fit without outliers")),
        ("description", crate::text("Fits a feature, leaves out the points that a policy calls outliers, and fits again until the same points stay out. The result names them and says what their exclusion changed.")),
        ("params_schema", params_schema(common)),
        ("result_schema", result_schema()),
        ("side_effect", crate::text("W2")),
        ("mcp_projection", crate::text("exposed")),
        ("determinism", crate::text("D2")),
        ("idempotency", crate::text("none")),
        ("fs_effect", crate::text("none")),
        ("undo", crate::text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[crate::FEATURE_FITTED])),
        ("algorithms", strs(&algorithms.iter().map(String::as_str).collect::<Vec<_>>())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", crate::text("active")), ("since", crate::text(since))])),
        ("human_only", CValue::Bool(false)),
        ("network", crate::text("none")),
        ("web", crate::text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}
