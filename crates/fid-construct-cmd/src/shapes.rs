//! What the commands for cylinders, cones, slots and rectangles have beside those for the simple features
//! of [`crate::build`]: inputs that have to agree, and how far they do. Spec node
//! `KRN.CONS.ELEM.SHAPE`.

use fid_canon::CValue;
use fid_construct::contract::{
    run, Agreement, ConstructError, ConstructParams, ConstructedElement, Construction, ElementGeom, ElementId, Inputs,
    Mismatch, UndefinedReason,
};
use fid_construct::elem_shape::{
    ConeAxisApexAngle, ConeTwoCircles, CylinderAxisRadius, CylinderTwoCircles, RectangleCentreDirSizes,
    RectangleTwoLinePairs, ShapeDiagnostics, SlotTwoCircles,
};
use fid_construct::rel::MOST_TILT;
use fid_fit::contract::{FittedFeature, Primitive};
use fid_fit_cmd::defs::{length, limited, object, ratio, saying, three};
use fid_fit_cmd::num;
use fid_fit_cmd::shape::Members;

use crate::build::{at_least_0, Build, Limits, BUILDS, SMALLEST_DISTANCE};
use crate::defs::{angle, angular_threshold};
use crate::{ANGULAR_THRESHOLD, DISTANCE_THRESHOLD, SMALLEST_ANGLE};

type Made = Result<Box<dyn Construction>, ConstructError>;

/// The algorithm of `build` on these elements; `None` when there is none.
pub(crate) fn construction(build: &Build, ids: &[ElementId]) -> Option<Made> {
    Some(match (build.makes, build.variant, ids) {
        (Primitive::Cylinder, "axis_radius", [a]) => CylinderAxisRadius::new(*a).map(|c| Box::new(c) as _),
        (Primitive::Cylinder, "two_circles", [a, b]) => CylinderTwoCircles::new(*a, *b).map(|c| Box::new(c) as _),
        (Primitive::Cone, "axis_apex_angle", [a, b]) => ConeAxisApexAngle::new(*a, *b).map(|c| Box::new(c) as _),
        (Primitive::Cone, "two_circles", [a, b]) => ConeTwoCircles::new(*a, *b).map(|c| Box::new(c) as _),
        (Primitive::Slot, "two_circles", [a, b]) => SlotTwoCircles::new(*a, *b).map(|c| Box::new(c) as _),
        (Primitive::Rectangle, "centre_dir_sizes", [a, b, c]) => {
            RectangleCentreDirSizes::new(*a, *b, *c).map(|c| Box::new(c) as _)
        }
        (Primitive::Rectangle, "two_line_pairs", [a, b, c, d]) => {
            RectangleTwoLinePairs::new(*a, *b, *c, *d).map(|c| Box::new(c) as _)
        }
        _ => return None,
    })
}

type Measured = Result<(ConstructedElement, ShapeDiagnostics), ConstructError>;

/// What `construction` measured beside its feature.
fn measured<C: Construction>(
    construction: Result<C, ConstructError>,
    evaluate: fn(&C, &Inputs<'_>, &ConstructParams) -> Measured,
    geometry: &[ElementGeom<'_>],
    params: &ConstructParams,
) -> Result<ShapeDiagnostics, ConstructError> {
    let construction = construction?;
    let decl = construction.declare(params);
    let inputs = Inputs::bind(&decl, geometry)?;
    evaluate(&construction, &inputs, params).map(|(_, beside)| beside)
}

/// What was measured beside the feature: only what the variant measures ([`Build::measures`]).
pub(crate) fn diagnostics(
    build: &Build,
    ids: &[ElementId],
    g: &[ElementGeom<'_>],
    p: &ConstructParams,
) -> Result<CValue, ConstructError> {
    let beside = match (build.makes, build.variant, ids) {
        (Primitive::Cylinder, "two_circles", [a, b]) => {
            measured(CylinderTwoCircles::new(*a, *b), CylinderTwoCircles::evaluate_with_diagnostics, g, p)?
        }
        (Primitive::Cone, "axis_apex_angle", [a, b]) => {
            measured(ConeAxisApexAngle::new(*a, *b), ConeAxisApexAngle::evaluate_with_diagnostics, g, p)?
        }
        (Primitive::Cone, "two_circles", [a, b]) => {
            measured(ConeTwoCircles::new(*a, *b), ConeTwoCircles::evaluate_with_diagnostics, g, p)?
        }
        (Primitive::Slot, "two_circles", [a, b]) => {
            measured(SlotTwoCircles::new(*a, *b), SlotTwoCircles::evaluate_with_diagnostics, g, p)?
        }
        (Primitive::Rectangle, "centre_dir_sizes", [a, b, c]) => measured(
            RectangleCentreDirSizes::new(*a, *b, *c),
            RectangleCentreDirSizes::evaluate_with_diagnostics,
            g,
            p,
        )?,
        (Primitive::Rectangle, "two_line_pairs", [a, b, c, d]) => measured(
            RectangleTwoLinePairs::new(*a, *b, *c, *d),
            RectangleTwoLinePairs::evaluate_with_diagnostics,
            g,
            p,
        )?,
        _ => ShapeDiagnostics::ZERO,
    };
    let ShapeDiagnostics { radius_diff_m, axis_angle_rad, offset_m } = beside;
    let all = [("angle", axis_angle_rad), ("offset", offset_m), ("radius", radius_diff_m)];
    let kept = all.into_iter().filter(|(k, _)| build.measures().contains(k));
    Ok(CValue::Obj(kept.map(|(k, x)| (k.to_string(), num(x))).collect()))
}

/// Whether `v` has the diagnostics of `build`, none of them beyond the thresholds in `params`; or what is
/// wrong.
pub(crate) fn check_diagnostics(build: &Build, v: Option<&CValue>, params: &Members) -> Result<(), String> {
    let Some(CValue::Obj(o)) = v else { return Err("diagnostics is not an object".to_string()) };
    let keys = build.measures();
    if o.len() != keys.len() || !keys.iter().all(|k| o.contains_key(*k)) {
        return Err(format!("the diagnostics of {} are not its own", build.variant));
    }
    for (key, v) in o {
        let threshold = if key == "angle" { "angular_threshold" } else { "distance_threshold" };
        match (v, params.get(threshold)) {
            (CValue::Num(x), Some(CValue::Num(most))) if (0.0..=*most).contains(x) => {}
            _ => return Err(format!("{key} is not a number from 0 to {threshold}")),
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ refusals

/// In what the inputs differ. The algorithm stops at the first difference, so it runs again with that one
/// allowed, until it has no more: who accepts what is named here needs one more call and not three. A
/// difference that is smaller than another one in the same unit can be missing, since allowing that one
/// allows it too.
///
/// With every difference allowed it runs once more, so that the thresholds in the refusal are ones with
/// which the next call succeeds. Where a distance is too small for that, none do, and the refusal says so.
pub(crate) fn differences(
    build: &Build,
    construction: &dyn Construction,
    geometry: &[ElementGeom<'_>],
    params: &ConstructParams,
    first: &Mismatch,
) -> String {
    let mut found = vec![*first];
    let allowing = |angle: f64, distance: f64| {
        let wider = ConstructParams::new(angle, distance);
        let wider = params.values().fold(wider, |p, (name, kind, x)| p.and_then(|p| p.with(name, kind, x)));
        wider.and_then(|p| run(construction, geometry, &p))
    };
    let (angle, distance) = (params.angular_threshold(), params.distance_threshold());
    for _ in Agreement::ALL {
        let most = |unit: &str, start: f64| {
            let all = found.iter().filter(|m| m.what().unit() == unit).map(Mismatch::value);
            all.fold(start, |a, b| if b > a { b } else { a })
        };
        let Err(ConstructError::Mismatch(m)) = allowing(most("rad", angle), most("m", distance)) else { break };
        found.retain(|old| old.what() != m.what());
        found.push(m);
    }
    found.sort_by_key(Mismatch::what);
    let one = |m: &Mismatch| {
        let x = m.value();
        match m.what() {
            Agreement::Parallel => format!("{x:.3e} rad from parallel"),
            Agreement::Square => format!("{x:.3e} rad from square"),
            Agreement::Offset => format!("{x:.3e} m out of line or plane"),
            Agreement::Axis => format!("{x:.3e} rad askew to the line through their centres"),
            Agreement::Radius => format!("{x:.3e} m apart in their radii"),
            Agreement::EndVertex => format!("{x:.3e} m from an end of the curve"),
        }
    };
    let all = found.iter().map(one).collect::<Vec<_>>().join(", ");
    let largest = |unit: &str| {
        let all = found.iter().filter(|m| m.what().unit() == unit).map(Mismatch::value);
        all.reduce(|a, b| if b > a { b } else { a })
    };
    let (tilt, gap) = (largest("rad"), largest("m"));
    let advice = if tilt.is_some_and(|x| x > MOST_TILT) {
        format!("More than {MOST_TILT} rad cannot be allowed")
    } else {
        // Four digits are easier to read. Where rounding up takes a distance over what has to be at least
        // as large, all digits are needed.
        let with = |text: fn(f64) -> String| {
            let (tilt, gap) = (tilt.map(text), gap.map(text));
            let number = |x: &Option<String>, or: f64| x.as_ref().and_then(|x| x.parse().ok()).unwrap_or(or);
            let made = allowing(number(&tilt, angle), number(&gap, distance));
            let stands_in_the_way = match &made {
                Ok(made) => made.output().as_feature().and_then(|f| noise_decides(build, f)),
                Err(e) => Some(says(build, e).unwrap_or_else(|| e.to_string())),
            };
            match stands_in_the_way {
                Some(why) => Err(format!("No threshold helps: {why}")),
                None => {
                    let tilt = tilt.map(|x| format!("angular_threshold {x}"));
                    let gap = gap.map(|x| format!("distance_threshold {x}"));
                    let names = tilt.into_iter().chain(gap).collect::<Vec<_>>().join(" and ");
                    Ok(format!("To accept this, name {names}"))
                }
            }
        };
        with(rounded_up).or_else(|_| with(|x| format!("{x:e}"))).unwrap_or_else(|why| why)
    };
    let angle = if found.iter().any(|m| m.what().unit() == "rad") || angle > 0.0 {
        format!("angular_threshold allows {angle:e} rad, ")
    } else {
        String::new()
    };
    format!(
        "the features do not fit together: they are {all}; {angle}distance_threshold allows {distance:e} m. {advice}"
    )
}

/// `x` with four digits, and not below it: who names the number as a threshold allows `x`.
fn rounded_up(x: f64) -> String {
    let mut steps = (0..=10).map(|k| format!("{:.3e}", x * (1.0 + f64::from(k) * 1e-4)));
    steps.find(|t| t.parse::<f64>().is_ok_and(|up| up >= x)).unwrap_or_else(|| format!("{x:e}"))
}

/// What a refusal of the kernel means for the caller, where it is not that the inputs differ.
pub(crate) fn says(build: &Build, e: &ConstructError) -> Option<String> {
    match e {
        ConstructError::IllConditioned(c) => {
            let what = match build.makes {
                Primitive::Cone => "the centres of the circles, or their radii,",
                Primitive::Rectangle => "two opposite sides",
                _ => "the centres of the circles",
            };
            Some(format!(
                "{what} are {:.3e} m apart, and they have to be at least distance_threshold apart, {:e} m",
                c.value(),
                c.threshold()
            ))
        }
        ConstructError::Undefined { reason: UndefinedReason::Coincident } => {
            Some("two of the features are in the same place".to_string())
        }
        ConstructError::Undefined { reason: UndefinedReason::Parallel } if build.makes == Primitive::Cone => {
            Some("the radii of the circles are equal, which makes a cylinder".to_string())
        }
        _ => None,
    }
}

/// What to say of a feature whose direction or kind only the noise of its inputs decides.
pub(crate) fn noise_decides(build: &Build, feature: &FittedFeature) -> Option<String> {
    match feature {
        FittedFeature::Slot { length, .. } if *length < SMALLEST_DISTANCE => Some(format!(
            "the centres of the circles are {length:.3e} m apart along their plane, and below {SMALLEST_DISTANCE:e} m noise decides where the slot points"
        )),
        FittedFeature::Cone { half_angle, .. } if build.variant == "two_circles" && *half_angle < SMALLEST_ANGLE => {
            Some(format!(
                "the cone would have a half-angle of {half_angle:.3e} rad, and below {SMALLEST_ANGLE:e} rad noise decides where its apex is; construct.build_cylinder@1 takes such circles, with a distance_threshold above the difference of their radii"
            ))
        }
        _ => None,
    }
}

/// `sin(0.1)`, rounded down: the kernel asks for 0.1 rad between `toward` and square to the axis, and here both
/// directions are rounded once more.
const LEAST_TOWARD: f64 = 0.099_833_4;

/// Whether the feature of a stored value is one that the command would have made, where the kernel does not
/// look: what noise decides, the side of a cone, and a long side that lies in the plane.
pub(crate) fn check_feature(build: &Build, feature: &FittedFeature, toward: Option<&CValue>) -> Result<(), String> {
    if let Some(m) = noise_decides(build, feature) {
        return Err(m);
    }
    let dot = |a: &[f64; 3], b: &[f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    match (feature, toward) {
        (FittedFeature::Slot { n, d, .. } | FittedFeature::Rectangle { n, d, .. }, _) if dot(n, d).abs() > 1e-12 => {
            Err("the direction does not lie in the plane".to_string())
        }
        (FittedFeature::Cone { d, .. }, Some(CValue::Arr(t))) => {
            let [CValue::Num(x), CValue::Num(y), CValue::Num(z)] = t.as_slice() else {
                return Err("toward is not a direction".to_string());
            };
            let size = x.abs() + y.abs() + z.abs();
            let t = [x / size, y / size, z / size];
            let along = dot(&t, d);
            if along <= 0.0 {
                return Err("the cone opens away from toward".to_string());
            }
            if along * along < LEAST_TOWARD * LEAST_TOWARD * dot(&t, &t) {
                return Err("toward is almost square to the axis".to_string());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

// ------------------------------------------------------------------ the definitions

/// The thresholds of the command of `makes`, where they say how far inputs may differ.
pub(crate) fn threshold_schemas(makes: Primitive) -> Vec<(&'static str, CValue)> {
    let of = |limits: Limits| BUILDS.iter().find(|b| b.makes == makes && b.limits == limits);
    let agree = of(Limits::Agree);
    if agree.is_none() && of(Limits::Near).is_none() {
        return Vec::new();
    }
    let fitted =
        "Fitted features are hardly ever that close, so name what you accept. A refusal says how far they are.";
    let mut p = Vec::new();
    if agree.is_some() {
        let what = match makes {
            Primitive::Rectangle => "parallel and from square",
            Primitive::Slot => "one common plane",
            _ => "one common axis",
        };
        let d = format!(
            "Only for `{}`: the largest angle by which the features may differ from {what}, at most {MOST_TILT} rad; {ANGULAR_THRESHOLD:e} rad if omitted. {fitted}",
            agreeing(makes).join("`, `")
        );
        p.push(("angular_threshold", saying(angular_threshold(), &d)));
    }
    let what = match makes {
        Primitive::Cylinder => "out of line, and by which their radii may differ",
        Primitive::Slot => "out of one plane, and by which their radii may differ",
        Primitive::Cone => "out of line",
        _ => "out of one plane",
    };
    let at_least = match makes {
        Primitive::Cone => "For `two_circles` it is also the least by which the centres and the radii have to differ.",
        Primitive::Rectangle => "For `two_line_pairs` it is also the least distance between opposite sides.",
        _ => "It is also the least distance between the centres of the circles.",
    };
    let reads: Vec<_> = builds_of(makes).filter(|b| b.defaults().1.is_some()).map(|b| b.variant).collect();
    let only = if reads.len() == builds_of(makes).count() {
        "The".to_string()
    } else {
        format!("Only for `{}`: the", reads.join("`, `"))
    };
    let d = format!(
        "{only} largest distance by which the features may lie {what}; {DISTANCE_THRESHOLD:e} m if omitted. {at_least} {fitted}"
    );
    p.push(("distance_threshold", saying(at_least_0(limited(length())), &d)));
    p
}

fn builds_of(makes: Primitive) -> impl Iterator<Item = &'static Build> {
    BUILDS.iter().filter(move |b| b.makes == makes)
}

/// The variants of `makes` that read both thresholds.
fn agreeing(makes: Primitive) -> Vec<&'static str> {
    BUILDS.iter().filter(|b| b.makes == makes && b.limits == Limits::Agree).map(|b| b.variant).collect()
}

pub(crate) fn side_schema() -> CValue {
    three(ratio(), "The side to which the cone opens, as a direction from the apex into the cone. Needed for `axis_apex_angle`, refused for anything else. Any length; at least 0.1 rad away from square to the line.")
}

pub(crate) fn diagnostics_schema(makes: Primitive) -> CValue {
    let has = |key: &str| BUILDS.iter().any(|b| b.makes == makes && b.measures().contains(&key));
    let mut members = vec![
        ("angle", saying(angle(), "The largest angle by which the features differ from parallel or square.")),
        (
            "offset",
            saying(length(), "The largest distance by which a feature lies out of line, or out of the common plane."),
        ),
        ("radius", saying(length(), "The difference of the two radii.")),
    ];
    members.retain(|(key, _)| has(key));
    saying(
        object(&[], members),
        "How far the features are from fitting together exactly. Only what this variant measures is there.",
    )
}
