//! What a fit with several starts says of its search, for the torus (`KRN.LSQ.AXIS.TORUS`) and the
//! paraboloid (`KRN.LSQ.CURVE.PARAB`): the member `search` of the value.
//!
//! | member | what |
//! |---|---|
//! | `starts` | for each start its parameters, and either the code of its `error` or its `rms_ratio` |
//! | `best` | the number of the start that the result comes from |
//! | `frame` | the frame that the parameters of the starts are in |
//! | `plane_rms` | root mean square distance of the points from their best plane, metres |
//! | `coverage` | of a torus: the angles of the tube's section and of the sweep that the points cover |
//! | `uncertainty` | standard uncertainties that follow from the residuals |

use fid_canon::CValue;
use fid_fit::contract::{FitError, FittedFeature, ResidualStats};
use fid_fit::init::{AxisFrame, DEFAULT_COUNT};
use fid_fit::ls_parab::{self, ParabFit};
use fid_fit::ls_torus::{self, TorusFit};
use fid_project::TreeError;
use fid_solv::mstart::{StartError, StartSummary};

use crate::defs::{angle, coordinates, described, length, object, ratio, saying, three};
use crate::shape::{exactly, number, vector, wrong, Members};
use crate::{num, nums, obj, text, FitCommand};

/// The member name.
pub(crate) const KEY: &str = "search";
const KEYS: [&str; 5] = ["best", "frame", "plane_rms", "starts", "uncertainty"];

/// The members of `params.thresholds`.
const THRESHOLDS: [&str; 5] = ["cond_max", "eig_ratio_max", "min_coverage", "planarity_ratio_min", "rank_tol"];

/// The record of a search as it stands in the value.
#[derive(Debug, Clone, PartialEq)]
pub struct Search(CValue);

impl Search {
    pub(crate) fn value(&self) -> CValue {
        self.0.clone()
    }

    pub(crate) fn of_torus(t: &TorusFit) -> Search {
        let u = &t.uncertainty;
        let uncertainty = obj([
            ("axis", num(u.axis_rad)),
            ("centre", nums(&u.centre_m)),
            ("major_r", or_null(u.major_m)),
            ("minor_r", or_null(u.minor_m)),
            ("sigma", num(u.sigma_m)),
        ]);
        let mut all = record(&t.starts, &t.per_start, t.best_index, &t.param_names, &t.frame, t.plane_rms);
        all.insert("uncertainty".to_string(), uncertainty);
        let coverage = obj([("sweep", num(t.sweep_coverage)), ("tube", num(t.tube_coverage))]);
        all.insert("coverage".to_string(), coverage);
        Search(CValue::Obj(all))
    }

    pub(crate) fn of_dish(p: &ParabFit) -> Search {
        let u = &p.uncertainty;
        let uncertainty = obj([
            ("axis", num(u.axis_rad)),
            ("focal_ratio", or_null(u.focal_rel)),
            ("sigma", num(u.sigma_m)),
            ("vertex", nums(&u.vertex_m)),
        ]);
        let mut all = record(&p.starts, &p.per_start, p.best_index, &p.param_names, &p.frame, p.plane_rms);
        all.insert("uncertainty".to_string(), uncertainty);
        Search(CValue::Obj(all))
    }
}

fn or_null(x: Option<f64>) -> CValue {
    x.map_or(CValue::Null, num)
}

fn record(
    starts: &[Vec<f64>],
    ends: &[StartSummary<FitError>],
    best: u32,
    names: &[&str],
    frame: &AxisFrame,
    plane_rms: f64,
) -> Members {
    let least = match ends.get(best as usize) {
        Some(StartSummary::Converged { objective, .. }) => *objective,
        _ => 0.0,
    };
    let one = |(start, end): (&Vec<f64>, &StartSummary<FitError>)| {
        let (error, ratio) = match end {
            // The objective is a sum of squares. Against a perfect fit nothing can be compared.
            StartSummary::Converged { objective, .. } if least > 0.0 => {
                (CValue::Null, or_null(Some((objective / least).sqrt()).filter(|x| x.is_finite())))
            }
            StartSummary::Converged { .. } => (CValue::Null, CValue::Null),
            StartSummary::Failed(StartError::Solver(e)) => (text(e.code()), CValue::Null),
            StartSummary::Failed(_) => (text("invalid"), CValue::Null),
        };
        let start = names.iter().zip(start).map(|(n, x)| (n.to_string(), num(*x))).collect();
        obj([("error", error), ("rms_ratio", ratio), ("start", CValue::Obj(start))])
    };
    Members::from([
        ("best".to_string(), CValue::Num(f64::from(best))),
        (
            "frame".to_string(),
            obj([
                ("axis", nums(&frame.axis)),
                ("e1", nums(&frame.e1)),
                ("e2", nums(&frame.e2)),
                ("point", nums(&frame.point)),
            ]),
        ),
        ("plane_rms".to_string(), num(plane_rms)),
        ("starts".to_string(), CValue::Arr(starts.iter().zip(ends).map(one).collect())),
    ])
}

/// Whether the fit has the member.
pub(crate) fn has(c: &FitCommand) -> bool {
    c.torus() || c.dish()
}

fn at_least_0(o: &Members, key: &str) -> Result<(), TreeError> {
    let x = number(o, key)?;
    if x.is_finite() && x >= 0.0 {
        Ok(())
    } else {
        Err(wrong(&format!("{key} of search is less than 0")))
    }
}

/// The parameters of a start, with their schema and what they are.
fn names(c: &FitCommand) -> Vec<(&'static str, CValue, &'static str)> {
    let mut out = vec![
        ("a", ratio(), "Slope of the axis along e1; not there if the axis is given."),
        ("b", ratio(), "Slope of the axis along e2; not there if the axis is given."),
        ("u", length(), "Place along e1."),
        ("v", length(), "Place along e2."),
        ("w", length(), "Place along the axis."),
    ];
    if c.torus() {
        out.push(("major_r", length(), "Major radius; not there if given."));
        out.push(("minor_r", length(), "Minor radius; not there if given."));
    } else {
        out.push(("focal", length(), "Focal length; not there if given."));
    }
    out
}

fn near(a: f64, b: f64, by: f64) -> bool {
    (a - b).abs() <= by
}

/// Checks the member in a stored value whose feature is `f`, with the statistics `stats` of its residuals. A torus from
/// before there was the member is without it.
pub(crate) fn check(
    c: &FitCommand,
    o: &Members,
    params: &Members,
    f: &FittedFeature,
    stats: &ResidualStats,
) -> Result<(), TreeError> {
    if !has(c) || c.torus() && !o.contains_key(KEY) {
        return Ok(());
    }
    let mut keys = KEYS.to_vec();
    if c.torus() {
        keys.push("coverage");
    }
    let s = exactly(o.get(KEY), KEY, &keys)?;
    let plane_rms = number(s, "plane_rms")?;
    if stats.rms >= plane_rms || plane_rms.is_nan() {
        return Err(wrong("the fit is no better than a plane, and such a fit is refused"));
    }
    let frame = exactly(s.get("frame"), "frame of search", &["axis", "e1", "e2", "point"])?;
    vector::<3>(frame, "point")?;
    let axes = [vector::<3>(frame, "axis")?, vector::<3>(frame, "e1")?, vector::<3>(frame, "e2")?];
    let dot = |a: &[f64; 3], b: &[f64; 3]| (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
    for (i, a) in axes.iter().enumerate() {
        for (j, b) in axes.iter().enumerate() {
            if !near(dot(a, b), if i == j { 1.0 } else { 0.0 }, 1e-12) {
                return Err(wrong("the frame of search is not of unit vectors square to each other"));
            }
        }
    }
    let (FittedFeature::Torus { n: d, .. } | FittedFeature::Paraboloid { d, .. }) = f else {
        return Err(wrong("the feature has no search"));
    };
    if !near(dot(d, d), 1.0, 1e-12) {
        return Err(wrong("the axis of the feature is not a unit vector"));
    }
    let is_given = |group: &str, key: &str| match params.get(group) {
        Some(CValue::Obj(o)) => !matches!(o.get(key), None | Some(CValue::Null)),
        _ => false,
    };
    // The parameters that every start has: all but what is given.
    let mut wanted: Vec<&str> = names(c).iter().map(|(n, _, _)| *n).collect();
    wanted.retain(|n| match *n {
        "a" | "b" => !is_given("dish", "axis"),
        "focal" => !is_given("dish", "focal"),
        n => !is_given("radii", n),
    });
    let Some(CValue::Arr(starts)) = s.get("starts") else { return Err(wrong("starts of search is not a list")) };
    if starts.len() != DEFAULT_COUNT as usize {
        return Err(wrong("the search has not the number of starts that every search has"));
    }
    let best = number(s, "best")?;
    // A perfect best start leaves nothing to compare the others with.
    let perfect = match starts.iter().zip(0u32..).find(|(_, k)| f64::from(*k) == best) {
        Some((CValue::Obj(o), _)) => o.get("rms_ratio") == Some(&CValue::Null),
        _ => return Err(wrong("best is not the number of a start")),
    };
    for (k, start) in starts.iter().enumerate() {
        let one = exactly(Some(start), "a start", &["error", "rms_ratio", "start"])?;
        let failed = match one.get("error") {
            Some(CValue::Null) => false,
            Some(CValue::Str(s)) if s == "invalid" || FitError::CODES.contains(&s.as_str()) => true,
            _ => return Err(wrong("the error of a start is not a code")),
        };
        if one.get("rms_ratio") != Some(&CValue::Null) {
            let ratio = number(one, "rms_ratio")?;
            if failed || perfect || ratio < 1.0 || k as f64 == best && ratio != 1.0 {
                return Err(wrong("the rms_ratio of a start does not suit it"));
            }
        }
        if k as f64 == best && failed {
            return Err(wrong("the best start failed"));
        }
        let Some(CValue::Obj(start)) = one.get("start") else { return Err(wrong("a start has no parameters")) };
        for key in exactly(Some(&CValue::Obj(start.clone())), "the parameters of a start", &wanted)?.keys() {
            if number(start, key)? <= 0.0 && matches!(key.as_str(), "focal" | "major_r" | "minor_r") {
                return Err(wrong("a start has a size that is not greater than 0"));
            }
        }
    }
    let (keys, pair, free): (&[&str], _, &[(&str, &str, &str)]) = if c.torus() {
        let coverage = exactly(s.get("coverage"), "coverage", &["sweep", "tube"])?;
        let need = exactly(params.get("thresholds"), "thresholds", &THRESHOLDS)?;
        for (key, least) in [("sweep", 0.0), ("tube", number(need, "min_coverage")?)] {
            if !(least..=core::f64::consts::TAU).contains(&number(coverage, key)?) {
                return Err(wrong(&format!("the {key} that is covered is out of its range")));
            }
        }
        let keys = &["axis", "centre", "major_r", "minor_r", "sigma"];
        (keys, "centre", &[("major_r", "radii", "major_r"), ("minor_r", "radii", "minor_r")])
    } else {
        (&["axis", "focal_ratio", "sigma", "vertex"], "vertex", &[("focal_ratio", "dish", "focal")])
    };
    let u = exactly(s.get("uncertainty"), "uncertainty", keys)?;
    // A given direction has no uncertainty; with more than the limit the fit is refused.
    let (axis, given) = (number(u, "axis")?, is_given("dish", "axis"));
    let most = if c.torus() { ls_torus::DEFAULT_MAX_AXIS_U_RAD } else { ls_parab::DEFAULT_MAX_AXIS_U_RAD };
    if axis < 0.0 || axis > most || given && axis != 0.0 {
        return Err(wrong("the uncertainty of the axis is out of its range"));
    }
    // The sum of squares over the points less the parameters that were fitted. The fit computes it in units of its own.
    let fitted = wanted.len() as f64;
    let n = stats.n as f64;
    if n <= fitted {
        return Err(wrong("there are too few points"));
    }
    let diagnostics = o.get("diagnostics");
    if !matches!(diagnostics, Some(CValue::Obj(d)) if d.get("rank") == Some(&CValue::Num(fitted))) {
        return Err(wrong("the rank is not the number of the parameters that were fitted"));
    }
    let sigma = stats.rms * (n / (n - fitted)).sqrt();
    if !near(number(u, "sigma")?, sigma, 1e-6 * sigma + 1e-9 * plane_rms) {
        return Err(wrong("sigma is not that of the residuals"));
    }
    if !vector::<2>(u, pair)?.iter().all(|x| *x >= 0.0) {
        return Err(wrong("an uncertainty is less than 0"));
    }
    // What the call gives has no uncertainty of the fit.
    for (key, group, name) in free {
        if is_given(group, name) != (u.get(*key) == Some(&CValue::Null)) {
            return Err(wrong(&format!("the uncertainty {key} does not suit the parameters")));
        }
        if !is_given(group, name) {
            at_least_0(u, key)?;
        }
    }
    if let (true, Some(CValue::Obj(dish))) = (c.dish() && !is_given("dish", "focal"), params.get("dish")) {
        if number(u, "focal_ratio")? > number(dish, "focal_cond_limit")? {
            return Err(wrong("focal_ratio is above focal_cond_limit, and such a fit is refused"));
        }
    }
    Ok(())
}

fn nullable(schema: CValue, d: &str) -> CValue {
    let CValue::Obj(mut o) = saying(schema, d) else { return CValue::Null };
    let of = o.remove("type").unwrap_or(CValue::Null);
    o.insert("type".to_string(), CValue::Arr(vec![of, text("null")]));
    CValue::Obj(o)
}

fn list(items: CValue, d: &str) -> CValue {
    obj([("type", text("array")), ("items", items), ("description", text(d))])
}

/// The member in the schema of the result.
pub(crate) fn result(c: &FitCommand) -> (&'static str, CValue) {
    let start = object(
        &["error", "rms_ratio", "start"],
        vec![
            ("error", nullable(described("string", ""), "The code of its error; null if it ended.")),
            ("rms_ratio", nullable(ratio(), "Its root mean square distance over that of the best start; null if it failed or the best one is perfect.")),
            ("start", saying(object(&[], names(c).into_iter().map(|(n, of, d)| (n, saying(of, d))).collect()), "Its parameters.")),
        ],
    );
    let frame = object(
        &["axis", "e1", "e2", "point"],
        vec![
            ("axis", three(ratio(), "The axis that the starts lean from.")),
            ("e1", three(ratio(), "Unit vector across it.")),
            ("e2", three(ratio(), "The other one.")),
            ("point", three(length(), "The origin.")),
        ],
    );
    let place = |d: &str| coordinates(2.0, length(), d);
    let mut uncertainty = vec![
        ("axis", saying(angle(), "Direction of the axis; 0 for a given one.")),
        ("sigma", saying(length(), "Standard deviation of the distances.")),
    ];
    let mut members = vec![
        ("best", described("integer", "Number of the start that the result comes from, from 0.")),
        ("frame", frame),
        (
            "plane_rms",
            saying(
                length(),
                "Root mean square distance of the points from their best plane: what a flat feature would give.",
            ),
        ),
        ("starts", list(start, "Every start of the search.")),
    ];
    if c.torus() {
        uncertainty.extend([
            ("centre", place("The centre across the axis and along it.")),
            ("major_r", nullable(length(), "Null if given.")),
            ("minor_r", nullable(length(), "Null if given.")),
        ]);
        let coverage = object(
            &["sweep", "tube"],
            vec![
                ("sweep", saying(angle(), "About the axis.")),
                ("tube", saying(angle(), "Around the section of the tube.")),
            ],
        );
        members.push(("coverage", saying(coverage, "The angles that the points cover.")));
    } else {
        uncertainty.extend([
            ("focal_ratio", nullable(ratio(), "Focal length, relative to itself; null if given.")),
            ("vertex", place("The vertex across the axis and along it.")),
        ]);
    }
    let required: Vec<&str> = uncertainty.iter().map(|(k, _)| *k).collect();
    let d = "Standard uncertainties that follow from the distances of the points alone, as if these were independent noise. Form errors and the errors of the machine are not in them.";
    let uncertainty = saying(object(&required, uncertainty), d);
    members.push(("uncertainty", uncertainty));
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    (
        KEY,
        saying(
            object(&required, members),
            "What the starts of the search gave, and how well the points hold the result.",
        ),
    )
}
