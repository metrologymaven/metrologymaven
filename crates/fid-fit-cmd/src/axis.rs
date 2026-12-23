//! How far the axis of an envelope cylinder can be from one that is as good (`fid_fit::axis_span`), for
//! `fit.mi_cylinder` and `fit.mc_cylinder`.
//!
//! A call asks for it with `axis_bound: true`, or with `projected_zone`, two points at the ends of a
//! projected zone. The value then has the member `axis_bound`:
//!
//! | member | what |
//! |---|---|
//! | `reason` | null, or why there are no numbers: `fit_not_proven`, `other_direction`, `search_limit`, `tilt`, `no_axis_left` |
//! | `shift`, `tilt` | largest distance over the length of the points, and largest angle; null without a proof |
//! | `projected_shift` | the largest distance over the projected zone; null without one or without a proof |
//! | `region_limited` | the bound may end at the trust region and not at the points |
//! | `resolved` | false when the search ended at its limits: the numbers hold but are wider than need be |

// `FitError` is returned at most once per call, as in `fid-fit`.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_fit::axis_span::{mcc_axis_span, mic_axis_span, AxisSpan};
use fid_fit::contract::{FitError, FitParams, FitResult, Method, PointsView, Primitive};
use fid_fit::mcc_cyl::{self, fit_round_the_feature};
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::{self, fit_mic_cylinder_flagged};
use fid_project::TreeError;

use crate::defs::{angle, described, length, limited, object, saying, strs, three};
use crate::shape::{exactly, number, wrong, Members};
use crate::{num, nums, obj, schema, FitCommand};

const REASONS: [&str; 5] = ["fit_not_proven", "no_axis_left", "other_direction", "search_limit", "tilt"];
const KEYS: [&str; 6] = ["projected_shift", "reason", "region_limited", "resolved", "shift", "tilt"];

/// What a call asks for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AxisBound {
    zone: Option<[[f64; 3]; 2]>,
}

/// The command has these parameters.
pub(crate) fn has(c: &FitCommand) -> bool {
    c.primitive == Primitive::Cylinder && matches!(c.method, Method::MinimumCircumscribed | Method::MaximumInscribed)
}

impl AxisBound {
    pub(crate) fn read(c: &FitCommand, o: &BTreeMap<String, CValue>) -> Result<Option<AxisBound>, BusError> {
        if !has(c) {
            return Ok(None);
        }
        let bad = || schema("projected_zone must be two points of three numbers");
        let zone = match o.get("projected_zone") {
            None | Some(CValue::Null) => None,
            Some(CValue::Arr(v)) => {
                let [a, b] = v.as_slice() else { return Err(bad()) };
                let point = |p: &CValue| match p {
                    CValue::Arr(p) => match p[..] {
                        [CValue::Num(x), CValue::Num(y), CValue::Num(z)] => Ok([x, y, z]),
                        _ => Err(bad()),
                    },
                    _ => Err(bad()),
                };
                Some([point(a)?, point(b)?])
            }
            Some(_) => return Err(bad()),
        };
        match (o.get("axis_bound"), zone) {
            (Some(CValue::Bool(false)), Some(_)) => Err(schema("projected_zone needs axis_bound, which is false")),
            (None | Some(CValue::Null | CValue::Bool(false)), None) => Ok(None),
            (None | Some(CValue::Null | CValue::Bool(true)), zone) => Ok(Some(AxisBound { zone })),
            _ => Err(schema("axis_bound must be true or false")),
        }
    }

    /// `params.axis_bound`.
    pub(crate) fn value(&self) -> CValue {
        let zone = self.zone.map_or(CValue::Null, |z| CValue::Arr(z.iter().map(|p| nums(p)).collect()));
        obj([("projected_zone", zone)])
    }

    /// The fit, the same as without this, and the bound.
    pub(crate) fn run(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        trust: Option<&MicParams>,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool, AxisSpan), FitError> {
        if let Some(t) = trust {
            let m = fit_mic_cylinder_flagged(pts, params, t, seed)?;
            let (r, flag) = mic_cyl::with_flag(m.clone())?;
            return Ok((r, flag, mic_axis_span(pts, params, &m, self.zone)?));
        }
        let (m, _) = fit_round_the_feature(pts, params, None, seed)?;
        let (r, flag) = mcc_cyl::with_flag(m.clone())?;
        Ok((r, flag, mcc_axis_span(pts, params, &m, self.zone)?))
    }
}

/// The member `axis_bound` of the value.
pub(crate) fn member(s: &AxisSpan) -> CValue {
    let b = s.bound();
    let reason = if let AxisSpan::NotProven(why) = s { crate::text(why) } else { CValue::Null };
    let or_null = |x: Option<f64>| x.map_or(CValue::Null, num);
    obj([
        ("projected_shift", or_null(b.and_then(|b| b.projected_shift_m))),
        ("reason", reason),
        ("region_limited", b.map_or(CValue::Null, |b| CValue::Bool(b.region_limited))),
        ("resolved", b.map_or(CValue::Null, |b| CValue::Bool(b.resolved))),
        ("shift", or_null(b.map(|b| b.shift_m))),
        ("tilt", or_null(b.map(|b| b.tilt_rad))),
    ])
}

/// Checks the member and `params.axis_bound`; both are there or neither.
pub(crate) fn check(c: &FitCommand, o: &Members, params: &Members) -> Result<(), TreeError> {
    let (Some(said), Some(asked)) = (o.get("axis_bound"), params.get("axis_bound")) else {
        return if o.contains_key("axis_bound") || params.contains_key("axis_bound") {
            Err(wrong("axis_bound is in the value or in params only"))
        } else {
            Ok(())
        };
    };
    if !has(c) {
        return Err(wrong("axis_bound is not of this fit"));
    }
    let b = exactly(Some(said), "axis_bound", &KEYS)?;
    let zone = match exactly(Some(asked), "params.axis_bound", &["projected_zone"])?.get("projected_zone") {
        Some(CValue::Null) => false,
        Some(CValue::Arr(z)) if z.len() == 2 => true,
        _ => return Err(wrong("projected_zone is not two points")),
    };
    let null = |k: &str| b.get(k) == Some(&CValue::Null);
    let proven = match b.get("reason") {
        Some(CValue::Null) => true,
        Some(CValue::Str(s)) if REASONS.contains(&s.as_str()) => false,
        _ => return Err(wrong("the reason of axis_bound is unknown")),
    };
    let is_bool = |k: &str| matches!(b.get(k), Some(CValue::Bool(_)));
    if !["region_limited", "resolved"].iter().all(|k| if proven { is_bool(k) } else { null(k) }) {
        return Err(wrong("region_limited or resolved does not suit the reason"));
    }
    for (key, there) in [("shift", proven), ("tilt", proven), ("projected_shift", proven && zone)] {
        if there == null(key) || (there && number(b, key)? < 0.0) {
            return Err(wrong(&format!("{key} of axis_bound does not suit its reason")));
        }
    }
    Ok(())
}

/// The parameters.
pub(crate) fn params() -> Vec<(&'static str, CValue, bool)> {
    let ask = "Also say how far the axis can be from another one that is as good: `axis_bound` of the result. Ask for it when a position or an orientation is taken from the axis. It takes more time.";
    let zone = "The ends of a projected zone, two points in space: the bound is given between their feet on the axis too. Implies `axis_bound`.";
    let list = obj([
        ("type", crate::text("array")),
        ("items", three(limited(length()), "A point [x, y, z].")),
        ("minItems", CValue::Num(2.0)),
        ("maxItems", CValue::Num(2.0)),
        ("description", crate::text(zone)),
    ]);
    vec![("axis_bound", described("boolean", ask), false), ("projected_zone", list, false)]
}

fn or_null(schema: CValue, d: &str) -> CValue {
    match saying(schema, d) {
        CValue::Obj(mut o) => {
            if let Some(t) = o.get("type").cloned() {
                o.insert("type".to_string(), CValue::Arr(vec![t, crate::text("null")]));
            }
            CValue::Obj(o)
        }
        other => other,
    }
}

/// The schema of the member of the result.
pub(crate) fn result() -> (&'static str, CValue) {
    let mut why: Vec<CValue> = REASONS.iter().map(|r| crate::text(r)).collect();
    why.push(CValue::Null);
    let reason = obj([
        ("type", strs(&["string", "null"])),
        ("enum", CValue::Arr(why)),
        ("description", crate::text("Null when the numbers are proven. Else why there are none: the fit is not proven (`fit_not_proven`), a cylinder in quite another direction is as good (`other_direction`), the search ran out of time (`search_limit`), the axis leans too much against the start (`tilt`), or the numbers contradict each other (`no_axis_left`).")),
    ]);
    let t = object(
        &KEYS,
        vec![
            ("projected_shift", or_null(length(), "The same as `shift` over the projected zone.")),
            ("reason", reason),
            ("region_limited", or_null(described("boolean", ""), "The axes that are as good may go on beyond the trust region: the numbers can be due to `tr_fraction` and not to the points. Null without numbers.")),
            ("resolved", or_null(described("boolean", ""), "False when the search stopped at its limits: the numbers hold but are wider than they need be. Null without numbers.")),
            ("shift", or_null(length(), "Largest distance across the axis, over the length of the points, to any axis whose radius is within `gap` of the best.")),
            ("tilt", or_null(angle(), "Largest angle to any of them.")),
        ],
    );
    ("axis_bound", saying(t, "How far the axis can be from another one that is as good; only when asked for. An upper bound: it can be too large, not too small. It knows the measured points only, not their errors nor the surface between them."))
}
