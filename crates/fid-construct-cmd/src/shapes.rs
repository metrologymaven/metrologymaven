//! What the commands for cylinders, cones, slots and rectangles have beside those for the simple features
//! of [`crate::build`]: inputs that have to agree, and how far they do. Spec node
//! `KRN.CONS.ELEM.SHAPE`.

use fid_canon::CValue;
use fid_construct::contract::{
    run, Agreement, ConstructError, ConstructParams, ConstructedElement, Construction, ElementGeom, ElementId, Inputs,
    Mismatch,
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
pub(crate) fn differences(
    construction: &dyn Construction,
    geometry: &[ElementGeom<'_>],
    params: &ConstructParams,
    first: &Mismatch,
) -> String {
    let mut found = vec![*first];
    let (angle, distance) = (params.angular_threshold(), params.distance_threshold());
    // One angle can be found twice, between two normals and then between a normal and the axis.
    for _ in 0..2 * Agreement::ALL.len() {
        let most = |unit: &str, start: f64| {
            let all = found.iter().filter(|m| m.what().unit() == unit).map(Mismatch::value);
            all.fold(start, |a, b| if b > a { b } else { a })
        };
        let wider = ConstructParams::new(most("rad", angle), most("m", distance));
        let wider = params.values().fold(wider, |p, (name, kind, x)| p.and_then(|p| p.with(name, kind, x)));
        let again = wider.and_then(|p| run(construction, geometry, &p).map(|_| ()));
        let Err(ConstructError::Mismatch(m)) = again else { break };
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
            Agreement::Radius => format!("{x:.3e} m apart in their radii"),
        }
    };
    let all = found.iter().map(one).collect::<Vec<_>>().join(", ");
    let tilt = if found.iter().any(|m| m.what().unit() == "rad" && m.value() > MOST_TILT) {
        format!(". More than {MOST_TILT} rad cannot be allowed")
    } else {
        String::new()
    };
    let angle = if found.iter().any(|m| m.what().unit() == "rad") || angle > 0.0 {
        format!("angular_threshold allows {angle:e} rad, ")
    } else {
        String::new()
    };
    format!("the features do not fit together: they are {all}; {angle}distance_threshold allows {distance:e} m{tilt}")
}

/// What to say of a feature whose direction or kind only the noise of its inputs decides.
pub(crate) fn noise_decides(build: &Build, feature: &FittedFeature) -> Option<String> {
    match feature {
        FittedFeature::Slot { length, .. } if *length < SMALLEST_DISTANCE => Some(format!(
            "the centres of the circles are {length:.3e} m apart, and below {SMALLEST_DISTANCE:e} m noise decides where the slot points"
        )),
        FittedFeature::Cone { half_angle, .. } if build.variant == "two_circles" && *half_angle < SMALLEST_ANGLE => {
            Some(format!(
                "the cone would have a half-angle of {half_angle:.3e} rad, and below {SMALLEST_ANGLE:e} rad noise decides where its apex is; construct.build_cylinder@1 takes such circles, with a distance_threshold above the difference of their radii"
            ))
        }
        _ => None,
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
        Primitive::Cone => "out of line. For `two_circles` the radii have to differ by at least as much",
        Primitive::Slot => "out of one plane, and by which their radii may differ",
        _ => "out of one plane",
    };
    let d = format!(
        "The largest distance by which the features may lie {what}; {DISTANCE_THRESHOLD:e} m if omitted. {fitted}"
    );
    p.push(("distance_threshold", saying(at_least_0(limited(length())), &d)));
    p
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
