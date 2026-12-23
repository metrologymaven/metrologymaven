//! What the value of a fitted feature has to look like (REQ-KRN.LSQ.CMD-008). An event is checked
//! with it when a command makes it and again on each replay, so that no damaged or forged value
//! becomes a feature.
//!
//! The check knows the form of a value and what follows from the value itself: the number of the
//! residuals, their statistics, and the digest of the parameters. It does not fit again: a later
//! version of an algorithm must not make a project unreadable.
//!
//! [`feature_value`] and [`feature_of`] are the one form of a feature in a value, for the constructed
//! features (`KRN.CONS.OPS.CMD`) too.

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_fit::contract::{AlgorithmId, FittedFeature, Primitive, ResidualStats, StopReason};
use fid_geo_cmd::valued::digest_of;
use fid_project::{TreeError, Uuid};
use fid_types::Digest;

use crate::{commands, hold, more, num, nums, FitCommand};

pub type Members = BTreeMap<String, CValue>;

/// The refusal of a value.
pub fn wrong(what: &str) -> TreeError {
    TreeError::Schema(format!("the value of the feature: {what}"))
}

/// The object `v` with the members `keys` and no other.
pub fn exactly<'v>(v: Option<&'v CValue>, name: &str, keys: &[&str]) -> Result<&'v Members, TreeError> {
    let Some(CValue::Obj(o)) = v else { return Err(wrong(&format!("{name} is not an object"))) };
    if o.len() != keys.len() || !keys.iter().all(|k| o.contains_key(*k)) {
        return Err(wrong(&format!("{name} must have exactly the keys {}", keys.join(", "))));
    }
    Ok(o)
}

/// The text at `key`.
pub fn text<'v>(o: &'v Members, key: &str) -> Result<&'v str, TreeError> {
    match o.get(key) {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(wrong(&format!("{key} is not a text"))),
    }
}

/// The finite number at `key`.
pub fn number(o: &Members, key: &str) -> Result<f64, TreeError> {
    match o.get(key) {
        Some(CValue::Num(x)) if x.is_finite() => Ok(*x),
        _ => Err(wrong(&format!("{key} is not a number"))),
    }
}

fn count(o: &Members, key: &str) -> Result<f64, TreeError> {
    let n = number(o, key)?;
    if n < 0.0 || n.fract() != 0.0 {
        return Err(wrong(&format!("{key} is not a count")));
    }
    Ok(n)
}

pub(crate) fn numbers(o: &Members, key: &str) -> Result<Vec<f64>, TreeError> {
    let bad = || wrong(&format!("{key} is not a list of numbers"));
    let Some(CValue::Arr(a)) = o.get(key) else { return Err(bad()) };
    a.iter()
        .map(|x| if let CValue::Num(x) = x { Some(*x).filter(|x| x.is_finite()) } else { None }.ok_or_else(bad))
        .collect()
}

/// Read a finite, fixed-size coordinate vector from a recorded fit.
pub fn vector<const N: usize>(o: &Members, key: &str) -> Result<[f64; N], TreeError> {
    numbers(o, key)?.try_into().map_err(|_| wrong(&format!("{key} does not have {N} numbers")))
}

/// The digest at `key`.
pub fn digest(o: &Members, key: &str) -> Result<Digest, TreeError> {
    Digest::parse(text(o, key)?).map_err(|_| wrong(&format!("{key} is not a digest")))
}

/// The vectors of a feature of kind `p` with the number of their coordinates, and its sizes, each of
/// which is greater than 0.
type Parts = (&'static [(&'static str, usize)], &'static [&'static str]);

fn parts(p: Primitive) -> Option<Parts> {
    Some(match p {
        Primitive::Point => (&[("c", 3)], &[]),
        Primitive::Line2 => (&[("d", 2), ("p", 2)], &[]),
        Primitive::Line3 => (&[("d", 3), ("p", 3)], &[]),
        Primitive::Plane => (&[("n", 3), ("p", 3)], &[]),
        Primitive::Circle2 => (&[("c", 2)], &["r"]),
        Primitive::Circle3 => (&[("c", 3), ("n", 3)], &["r"]),
        Primitive::Sphere => (&[("c", 3)], &["r"]),
        Primitive::Ellipse => (&[("c", 3), ("d", 3), ("n", 3)], &["a", "b"]),
        Primitive::Cylinder => (&[("d", 3), ("p", 3)], &["r"]),
        Primitive::Cone => (&[("apex", 3), ("d", 3)], &["half_angle"]),
        Primitive::Paraboloid => (&[("apex", 3), ("d", 3)], &["focal"]),
        Primitive::Torus => (&[("c", 3), ("n", 3)], &["major_r", "minor_r"]),
        Primitive::Slot | Primitive::Rectangle => (&[("c", 3), ("d", 3), ("n", 3)], &["length", "width"]),
        _ => return None,
    })
}

/// The members of a feature of kind `p`.
pub fn feature_keys(p: Primitive) -> Vec<&'static str> {
    if p == Primitive::Polyline {
        return vec!["kind", "vertices"];
    }
    if p == Primitive::Spline {
        return vec!["control", "degree", "kind", "knots"];
    }
    let (vectors, sizes) = parts(p).unwrap_or((&[], &[]));
    vectors.iter().map(|(k, _)| *k).chain(["kind"]).chain(sizes.iter().copied()).collect()
}

/// A feature as it stands in a value: `kind`, and the numbers of that kind by their names in
/// `FittedFeature`.
pub fn feature_value(f: &FittedFeature) -> Option<CValue> {
    let mut members = match f {
        FittedFeature::Point { c } => vec![("c", nums(c))],
        FittedFeature::Line2 { p, d } => vec![("d", nums(d)), ("p", nums(p))],
        FittedFeature::Line3 { p, d } => vec![("d", nums(d)), ("p", nums(p))],
        FittedFeature::Plane { p, n } => vec![("n", nums(n)), ("p", nums(p))],
        FittedFeature::Circle2 { c, r } => vec![("c", nums(c)), ("r", num(*r))],
        FittedFeature::Circle3 { c, n, r } => vec![("c", nums(c)), ("n", nums(n)), ("r", num(*r))],
        FittedFeature::Sphere { c, r } => vec![("c", nums(c)), ("r", num(*r))],
        FittedFeature::Ellipse { c, n, d, a, b } => {
            vec![("a", num(*a)), ("b", num(*b)), ("c", nums(c)), ("d", nums(d)), ("n", nums(n))]
        }
        FittedFeature::Cylinder { p, d, r } => vec![("d", nums(d)), ("p", nums(p)), ("r", num(*r))],
        FittedFeature::Cone { apex, d, half_angle } => {
            vec![("apex", nums(apex)), ("d", nums(d)), ("half_angle", num(*half_angle))]
        }
        FittedFeature::Paraboloid { apex, d, focal } => {
            vec![("apex", nums(apex)), ("d", nums(d)), ("focal", num(*focal))]
        }
        FittedFeature::Torus { c, n, major_r, minor_r } => {
            vec![("c", nums(c)), ("major_r", num(*major_r)), ("minor_r", num(*minor_r)), ("n", nums(n))]
        }
        FittedFeature::Slot { c, n, d, length, width } | FittedFeature::Rectangle { c, n, d, length, width } => {
            vec![("c", nums(c)), ("d", nums(d)), ("length", num(*length)), ("n", nums(n)), ("width", num(*width))]
        }
        FittedFeature::Spline { degree, knots, control } => vec![
            ("control", CValue::Arr(control.iter().map(|v| nums(v)).collect())),
            ("degree", CValue::Num(f64::from(*degree))),
            ("knots", nums(knots)),
        ],
        FittedFeature::Polyline { vertices } => {
            vec![("vertices", CValue::Arr(vertices.iter().map(|v| nums(v)).collect()))]
        }
    };
    members.push(("kind", crate::text(f.primitive().slug())));
    Some(CValue::Obj(members.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
}

fn corner(v: &CValue) -> Option<[f64; 3]> {
    match v {
        CValue::Arr(a) => match a[..] {
            [CValue::Num(x), CValue::Num(y), CValue::Num(z)] => {
                Some([x, y, z]).filter(|p| p.iter().all(|x| x.is_finite()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// A spline whose knots are those of a curve from 0 to 1 that goes from its first control point to its last.
fn spline_of(o: &Members) -> Result<FittedFeature, TreeError> {
    let bad = || wrong("control, degree and knots are not those of a curve");
    let Some(CValue::Arr(all)) = o.get("control") else { return Err(bad()) };
    let control = all.iter().map(corner).collect::<Option<Vec<_>>>().ok_or_else(bad)?;
    let (degree, knots) = (number(o, "degree")?, numbers(o, "knots")?);
    if !(1.0..=5.0).contains(&degree) || degree.fract() != 0.0 {
        return Err(bad());
    }
    // In range and whole, so the conversion is exact.
    let p = degree as usize;
    let ends = |t: Option<&[f64]>, x: f64| t.is_some_and(|t| t.iter().all(|t| *t == x));
    let good = control.len() > p
        && knots.len() == control.len() + p + 1
        && ends(knots.get(..=p), 0.0)
        && ends(knots.get(control.len()..), 1.0)
        && knots.windows(2).all(|w| w[0] <= w[1])
        && knots.get(p + 1..control.len()).is_some_and(|t| t.iter().all(|t| *t > 0.0 && *t < 1.0));
    if !good {
        return Err(bad());
    }
    Ok(FittedFeature::Spline { degree: p as u32, knots, control })
}

/// The feature that [`feature_value`] wrote, number by number, or what is wrong with it.
pub fn feature_of(v: Option<&CValue>) -> Result<FittedFeature, TreeError> {
    let unknown = || wrong("the feature is of an unknown kind");
    let kind = match v {
        Some(CValue::Obj(o)) => text(o, "kind")?,
        _ => return Err(wrong("there is no feature")),
    };
    let kind = Primitive::parse(kind).ok_or_else(unknown)?;
    if kind == Primitive::Polyline {
        let o = exactly(v, "feature", &feature_keys(kind))?;
        let Some(CValue::Arr(all)) = o.get("vertices") else { return Err(wrong("vertices is not a list")) };
        let vertices = all.iter().map(corner).collect::<Option<Vec<_>>>();
        let vertices = vertices.filter(|v| v.len() > 1).ok_or_else(|| wrong("vertices is not a list of corners"))?;
        return Ok(FittedFeature::Polyline { vertices });
    }
    if kind == Primitive::Spline {
        return spline_of(exactly(v, "feature", &feature_keys(kind))?);
    }
    let (_, sizes) = parts(kind).ok_or_else(unknown)?;
    let o = exactly(v, "feature", &feature_keys(kind))?;
    for key in sizes {
        if number(o, key)? <= 0.0 {
            return Err(wrong(&format!("{key} is not positive")));
        }
    }
    if kind == Primitive::Cone && number(o, "half_angle")? >= core::f64::consts::FRAC_PI_2 {
        return Err(wrong("half_angle is not less than a right angle"));
    }
    if kind == Primitive::Ellipse && number(o, "a")? < number(o, "b")? {
        return Err(wrong("a is not the longer half axis"));
    }
    let (c3, r) = (|| vector::<3>(o, "c"), || number(o, "r"));
    Ok(match kind {
        Primitive::Point => FittedFeature::Point { c: c3()? },
        Primitive::Line2 => FittedFeature::Line2 { p: vector(o, "p")?, d: vector(o, "d")? },
        Primitive::Line3 => FittedFeature::Line3 { p: vector(o, "p")?, d: vector(o, "d")? },
        Primitive::Plane => FittedFeature::Plane { p: vector(o, "p")?, n: vector(o, "n")? },
        Primitive::Circle2 => FittedFeature::Circle2 { c: vector(o, "c")?, r: r()? },
        Primitive::Circle3 => FittedFeature::Circle3 { c: c3()?, n: vector(o, "n")?, r: r()? },
        Primitive::Sphere => FittedFeature::Sphere { c: c3()?, r: r()? },
        Primitive::Ellipse => FittedFeature::Ellipse {
            c: c3()?,
            n: vector(o, "n")?,
            d: vector(o, "d")?,
            a: number(o, "a")?,
            b: number(o, "b")?,
        },
        Primitive::Cylinder => FittedFeature::Cylinder { p: vector(o, "p")?, d: vector(o, "d")?, r: r()? },
        Primitive::Cone => {
            FittedFeature::Cone { apex: vector(o, "apex")?, d: vector(o, "d")?, half_angle: number(o, "half_angle")? }
        }
        Primitive::Paraboloid => {
            FittedFeature::Paraboloid { apex: vector(o, "apex")?, d: vector(o, "d")?, focal: number(o, "focal")? }
        }
        Primitive::Torus => FittedFeature::Torus {
            c: c3()?,
            n: vector(o, "n")?,
            major_r: number(o, "major_r")?,
            minor_r: number(o, "minor_r")?,
        },
        Primitive::Slot => FittedFeature::Slot {
            c: c3()?,
            n: vector(o, "n")?,
            d: vector(o, "d")?,
            length: number(o, "length")?,
            width: number(o, "width")?,
        },
        Primitive::Rectangle => FittedFeature::Rectangle {
            c: c3()?,
            n: vector(o, "n")?,
            d: vector(o, "d")?,
            length: number(o, "length")?,
            width: number(o, "width")?,
        },
        _ => return Err(unknown()),
    })
}

/// The kind of the feature in `value`, or what is wrong with the value.
pub fn check(value: &CValue) -> Result<Primitive, TreeError> {
    let kind = match value {
        CValue::Obj(o) => match o.get("feature") {
            Some(CValue::Obj(f)) => text(f, "kind")?,
            _ => return Err(wrong("there is no feature")),
        },
        _ => return Err(wrong("it is not an object")),
    };
    if !commands().any(|c| c.primitive.slug() == kind) {
        return Err(wrong("the feature is of an unknown kind"));
    }
    let CValue::Obj(all) = value else { return Err(wrong("it is not an object")) };
    if !all.contains_key("algorithm") {
        return Err(wrong("it must have exactly the keys of a fit, and has no algorithm"));
    }
    let algorithm = AlgorithmId::parse(text(all, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    // A placed curve is a polyline that nobody fitted, and its algorithm says so.
    let made = |c: &&FitCommand| c.primitive.slug() == kind && c.feature() == algorithm.feature;
    if algorithm.module != "fit" || !commands().any(|c| made(&c)) {
        return Err(wrong("the algorithm makes features of another kind"));
    }
    // The three variants of a tangential command have a method segment each.
    let method = if algorithm.method.starts_with("tan_") { "tan" } else { algorithm.method.as_str() };
    let known = commands().find(|c| made(c) && c.method.slug() == method);
    let command = known.ok_or_else(|| wrong("the algorithm is not one of a command"))?;

    let mut keys = vec![
        "algorithm",
        "diagnostics",
        "feature",
        "input",
        "output_digest",
        "params",
        "params_digest",
        "residuals",
        "seed",
        "stats",
    ];
    // A projection plane is one of the parameters of a polyline.
    let plane = match all.get("params") {
        Some(CValue::Obj(p)) => match p.get("constraints") {
            Some(CValue::Obj(k)) => k.contains_key("plane"),
            _ => false,
        },
        _ => false,
    };
    let flat = command.plane || command.may_plane() && plane;
    if flat {
        keys.extend(["frame", "off_plane"]);
    }
    keys.extend(more::keys(command));
    // So is the search of a torus.
    if command.torus() && !all.contains_key(crate::search::KEY) {
        keys.retain(|k| *k != crate::search::KEY);
    }
    // These came later than the first values, or are there only when asked for.
    for key in ["axis_bound", "optimum", "rejection", crate::rules::KEY, hold::DEVIATION, hold::RANGE] {
        if all.contains_key(key) {
            keys.push(key);
        }
    }
    let o = exactly(Some(value), "it", &keys)?;

    crate::rules::check(o, flat)?;
    hold::check(o)?;

    let feature = feature_of(o.get("feature"))?;
    if flat {
        let frame = exactly(o.get("frame"), "frame", &["origin", "u", "v"])?;
        for key in ["origin", "u", "v"] {
            vector::<3>(frame, key)?;
        }
        let (u, v) = (vector::<3>(frame, "u")?, vector::<3>(frame, "v")?);
        let dot = |a: &[f64; 3], b: &[f64; 3]| (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
        if (dot(&u, &u) - 1.0).abs() > 1e-12 || (dot(&v, &v) - 1.0).abs() > 1e-12 || dot(&u, &v).abs() > 1e-12 {
            return Err(wrong("the frame is not of two unit vectors square to each other"));
        }
        let off = exactly(o.get("off_plane"), "off_plane", &["max", "min"])?;
        if number(off, "min")? > number(off, "max")? {
            return Err(wrong("off_plane has its limits the wrong way round"));
        }
    }

    let input = exactly(o.get("input"), "input", &["digest", "element"])?;
    digest(input, "digest")?;
    Uuid::parse(text(input, "element")?).map_err(|_| wrong("the element of the input is not a UUID"))?;
    digest(o, "output_digest")?;
    let mut keys = vec!["constraints", "method", "nlls", "thresholds", "weights"];
    if command.trust() {
        keys.push("trust_region");
    }
    if command.outline() {
        keys.push("outline");
    }
    if command.half_angle() {
        keys.push("half_angle");
    }
    if command.curve() {
        keys.push("curve");
    }
    if command.chain() {
        keys.push("chain");
    }
    if command.spline() {
        keys.push("spline");
    }
    if command.torus() {
        keys.push("radii");
    }
    if command.dish() {
        keys.push("dish");
    }
    if command.tangent() {
        keys.push("tangent");
    }
    if o.contains_key("axis_bound") {
        keys.push("axis_bound");
    }
    let params = exactly(o.get("params"), "params", &keys)?;
    crate::axis::check(command, o, params)?;
    let stats = fit_stats(command.primitive, o)?;
    crate::search::check(command, o, params, &feature, &stats)?;
    if command.trust() {
        more::check_trust(params)?;
    }
    if command.half_angle() && params.get("half_angle") != Some(&CValue::Null) {
        let given = number(params, "half_angle")?;
        if !matches!(feature, FittedFeature::Cone { half_angle, .. } if half_angle == given) {
            return Err(wrong("the half-angle is not the given one"));
        }
    }
    if let FittedFeature::Torus { major_r, minor_r, .. } = feature {
        let given = exactly(params.get("radii"), "params.radii", &["major_r", "minor_r"])?;
        for (key, r) in [("major_r", major_r), ("minor_r", minor_r)] {
            if given.get(key) != Some(&CValue::Null) && number(given, key)? != r {
                return Err(wrong(&format!("{key} is not the given one")));
            }
        }
        if minor_r >= major_r {
            return Err(wrong("the minor radius is not the smaller one"));
        }
    }
    if command.dish() {
        more::check_dish(&feature, params)?;
    }
    if command.chain() {
        crate::chain::check(&feature, o, params)?;
    }
    if command.spline() {
        crate::spline::check(&feature, o, params)?;
    }
    if command.curve() {
        crate::curve::check(&feature, o, params)?;
    }
    if command.outline() {
        crate::outline::check(command, &feature, o, params)?;
    }
    if command.tangent() {
        let n = numbers(o, "residuals")?.len();
        crate::tangent::check(command.primitive, &algorithm.method, o, params, n)?;
    }
    let params = digest_of(&CValue::Obj(params.clone()))?;
    if digest(o, "params_digest")? != params {
        return Err(wrong("params_digest is not the digest of params"));
    }
    more::check(command, o, stats.n, &stats)?;
    if o.get("optimum").is_some_and(|w| *w != crate::proof::words(o)) {
        return Err(wrong("optimum is not what the other members say"));
    }
    if let Some(v) = o.get("rejection") {
        crate::reject::check(command, v, feature, stats)?;
    }
    Ok(command.primitive)
}

/// Why a fit can have stopped.
const STOPS: [StopReason; 6] = [
    StopReason::ClosedForm,
    StopReason::ZeroResidual,
    StopReason::Gradient,
    StopReason::Step,
    StopReason::Cost,
    StopReason::Exchange,
];

/// Checks the members of a value that [`crate::fit_members`] gives for a fit of `p`, and returns the
/// number of points. The statistics follow from the residuals by the pinned rules of
/// [`ResidualStats`], so they are computed again. Whether the residuals are those of the points only a
/// replay can tell.
pub fn check_fit(p: Primitive, o: &Members) -> Result<usize, TreeError> {
    fit_stats(p, o).map(|s| s.n)
}

fn fit_stats(p: Primitive, o: &Members) -> Result<ResidualStats, TreeError> {
    let diagnostics =
        exactly(o.get("diagnostics"), "diagnostics", &["cond", "grad_norm", "iterations", "rank", "stop"])?;
    for key in ["cond", "grad_norm"] {
        if number(diagnostics, key)? < 0.0 {
            return Err(wrong(&format!("{key} is negative")));
        }
    }
    count(diagnostics, "iterations")?;
    count(diagnostics, "rank")?;
    let stop = text(diagnostics, "stop")?;
    if !STOPS.iter().any(|s| s.as_str() == stop) {
        return Err(wrong("stop is not a reason for which a fit stops"));
    }

    let residuals = numbers(o, "residuals")?;
    let stats = exactly(o.get("stats"), "stats", &["max", "mean", "min", "n", "rms", "std_dev"])?;
    if count(stats, "n")? != residuals.len() as f64 {
        return Err(wrong("there is not one residual for each point"));
    }
    let of = ResidualStats::of(&residuals).map_err(|_| wrong("there is no statistic of the residuals"))?;
    let all = [("max", of.max), ("mean", of.mean), ("min", of.min), ("rms", of.rms), ("std_dev", of.std_dev)];
    for (key, x) in all {
        if number(stats, key)? != x {
            return Err(wrong(&format!("{key} is not that of the residuals")));
        }
    }
    if matches!(p, Primitive::Point | Primitive::Line3) && of.min < 0.0 {
        return Err(wrong("a distance from a point or a line in space is negative"));
    }
    Ok(of)
}
