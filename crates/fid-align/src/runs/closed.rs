//! The closed-form commands: classic 3-2-1, a known matrix and rigid point pairs. Their parameters
//! and solutions are those of [`crate::rps321`], [`crate::matrix`] and [`crate::pairs`].

use super::{relative, rigid, Call, Solved};
use crate::{
    element::{obj, transform_value, PrincipalKind},
    matrix, pairs, rps321,
    rps_run::sense_is_unsure,
    workspace::{missing, text, vector, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet, Transform,
};
use fid_align_solve::constr::LockFrameRef;
use fid_align_solve::{
    Hold321, RpsElement, MATRIX_ALGORITHM_ID, PAIRS_ALGORITHM_ID, RPS321_ALGORITHM_ID, SIMILARITY_ALGORITHM_ID,
};
use fid_canon::CValue as V;

/// The principal goes into the provenance of the alignment, never into a solution.
const NOBODY: (&str, PrincipalKind) = ("solver", PrincipalKind::Agent);

const LOCKS: &str = "locks of this run";

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

const ROLES: [&str; 3] = ["primary", "secondary", "tertiary"];

/// The direction of an element, when it has one.
fn facing(e: &RpsElement) -> Option<[f64; 3]> {
    match *e {
        RpsElement::Plane { normal: d, .. }
        | RpsElement::Line { direction: d, .. }
        | RpsElement::Cylinder { axis: d, .. }
        | RpsElement::Cone { axis: d, .. }
        | RpsElement::Circle { normal: d, .. } => Some(d),
        RpsElement::Point { .. } | RpsElement::Sphere { .. } => None,
    }
}
/// A point of an element: of a plane or an axis, one in the middle of what was probed.
fn place(e: &RpsElement) -> [f64; 3] {
    match *e {
        RpsElement::Plane { point: p, .. }
        | RpsElement::Line { point: p, .. }
        | RpsElement::Cylinder { point: p, .. }
        | RpsElement::Cone { point: p, .. }
        | RpsElement::Circle { center: p, .. }
        | RpsElement::Point { position: p }
        | RpsElement::Sphere { center: p } => p,
    }
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn length(a: [f64; 3]) -> f64 {
    fid_num::f::sqrt(dot(a, a)).unwrap_or(f64::INFINITY)
}
fn from_to(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
}
fn said_nothing(role: &str) -> EditError {
    let why = format!("{role}_direction lies across the direction of the element and does not say which way it looks");
    EditError::said("invalid_params", &why)
}
/// `e`, whose direction is `d`, looking to the side of `to`; `None` when that is more than 60 degrees from it.
fn turned_to(e: RpsElement, d: [f64; 3], to: [f64; 3]) -> Option<RpsElement> {
    let along = dot(d, to);
    if along.abs() < 0.5 * length(d) * length(to) || along == 0.0 {
        return None;
    }
    let turn = |d: [f64; 3]| if along < 0.0 { d.map(|x| if x == 0.0 { 0.0 } else { -x }) } else { d };
    Some(match e {
        RpsElement::Plane { point, normal } => RpsElement::Plane { point, normal: turn(normal) },
        RpsElement::Line { point, direction } => RpsElement::Line { point, direction: turn(direction) },
        RpsElement::Cylinder { point, axis } => RpsElement::Cylinder { point, axis: turn(axis) },
        RpsElement::Cone { point, axis } => RpsElement::Cone { point, axis: turn(axis) },
        RpsElement::Circle { center, normal } => RpsElement::Circle { center, normal: turn(normal) },
        other => other,
    })
}

/// What is doubtful about the origin of a 3-2-1.
fn origin_doubts(hold: &Hold321, origin: [f64; 3], of: [Option<&RpsElement>; 3]) -> Vec<V> {
    /// The sine of 10 degrees: from there on an error of an element counts six times.
    const FLAT: f64 = 0.173_648_177_666_930_33;
    /// The origin lies so many times further from all elements than they do from each other.
    const FAR: f64 = 5.0;
    /// Below this a line that misses, or a place that is not used, makes no difference to anybody.
    const LEAST: f64 = 1e-5;
    let [Some(first), Some(second), Some(third)] = of else { return Vec::new() };
    let mut out = Vec::new();
    for (sine, one, other) in [(hold.secondary_sine, 1, "primary one"), (hold.tertiary_sine, 2, "others")] {
        if sine < FLAT {
            out.push(crate::doubts::of_angle([ROLES[one], other], 1.0 / sine));
        }
    }
    let at = [place(first), place(second), place(third)];
    let between = |a: usize, b: usize| length(from_to(at[a], at[b]));
    let wide = between(0, 1).max(between(1, 2)).max(between(0, 2));
    let near = at.iter().map(|p| length(from_to(*p, origin))).fold(f64::INFINITY, f64::min);
    if wide > 0.0 && near > FAR * wide {
        out.push(crate::doubts::of_far_origin(near));
    }
    if hold.gap_m > LEAST {
        out.push(crate::doubts::of_gap(hold.gap_m));
    }
    // What people take for the place of the origin, and is not.
    let beside = |e: &RpsElement| {
        let to = from_to(place(e), origin);
        match *e {
            RpsElement::Plane { normal, .. } => dot(to, normal).abs(),
            RpsElement::Line { direction: d, .. }
            | RpsElement::Cylinder { axis: d, .. }
            | RpsElement::Cone { axis: d, .. } => {
                let along = dot(to, d);
                length([to[0] - along * d[0], to[1] - along * d[1], to[2] - along * d[2]])
            }
            _ => length(to),
        }
    };
    let axis = matches!(first, RpsElement::Line { .. } | RpsElement::Cylinder { .. } | RpsElement::Cone { .. });
    let ignored = match first {
        RpsElement::Circle { .. } => Some((ROLES[0], beside(first))),
        _ if axis => Some((ROLES[1], beside(second))),
        _ => None,
    };
    out.extend(ignored.filter(|(_, by)| *by > LEAST).map(|(role, by)| crate::doubts::of_ignored(role, by)));
    out
}

/// Where the origin of a 3-2-1 comes from, in words: a drawing can mean another reading. See
/// [`fid_align_solve::rps321`] for the rule.
fn origin_from(elements: &rps321::Rps321Elements, mode: &rps321::Run321Mode) -> String {
    use fid_align_solve::RpsElement::{Circle, Cone, Cylinder, Line, Plane, Point, Sphere};
    let rps321::Run321Mode::Elements { primary, secondary, tertiary } = mode else {
        return "The origin is the first point.".into();
    };
    let on = match elements.get(primary) {
        Some(Line { .. } | Cylinder { .. } | Cone { .. }) => {
            return format!(
                "The origin is on the axis of the primary element, at the place that the tertiary element gives{}. The \
                 secondary element gives its direction only, not where it lies.",
                centre(elements.get(tertiary))
            );
        }
        Some(Plane { .. }) => "in the primary plane",
        Some(Circle { .. } | Point { .. } | Sphere { .. }) | None => {
            "at the height of the centre of the primary element"
        }
    };
    let second = match elements.get(secondary) {
        Some(Plane { .. }) => "in the secondary plane".to_string(),
        Some(Line { .. } | Cylinder { .. } | Cone { .. }) => "level with the axis of the secondary element".into(),
        Some(Circle { .. } | Point { .. } | Sphere { .. }) | None => {
            "level with the centre of the secondary element".into()
        }
    };
    let last = centre(elements.get(tertiary));
    format!("The origin is {on} and {second}. The tertiary element gives the place that is left{last}.")
}
/// By what the tertiary element gives a place.
fn centre(element: Option<&fid_align_solve::RpsElement>) -> &'static str {
    use fid_align_solve::RpsElement::{Cone, Cylinder, Line, Plane};
    match element {
        Some(Plane { .. }) => ", at its plane",
        Some(Line { .. } | Cylinder { .. } | Cone { .. }) => ", at its axis",
        _ => ", at its centre",
    }
}

pub(super) fn run_321(call: &Call<'_>) -> R<Solved> {
    let fail = |e: rps321::Run321Error| refused(e.code(), &e.to_string());
    let mut p = call.p.clone();
    let looks = [p.remove("primary_direction"), p.remove("secondary_direction")];
    let looks = [looks[0].as_ref().map(vector).transpose()?, looks[1].as_ref().map(vector).transpose()?];
    let params = rps321::parse_params_value(&V::Obj(p), NOBODY.0, NOBODY.1).map_err(fail)?;
    if looks.iter().any(Option::is_some) && !matches!(params.mode, rps321::Run321Mode::Elements { .. }) {
        return Err(refused("bad_params", "a direction belongs to an element, and three points have none"));
    }
    let mut unsure = Vec::new();
    let mut inputs: Vec<ElementRef> = Vec::new();
    let mut elements = rps321::Rps321Elements::new();
    if let rps321::Run321Mode::Elements { primary, secondary, tertiary } = &params.mode {
        for (role, name) in ROLES.into_iter().zip([primary, secondary, tertiary]) {
            let key = crate::element::parse_id(name).ok_or_else(missing)?;
            let missing = || EditError::with("element_missing", text(name));
            let (digest, element) = call.sources.rps_element(&key).ok_or_else(missing)?;
            let mut element = element.ok_or_else(|| EditError::with("element_unsupported", text(name)))?;
            let looks = ROLES.iter().position(|r| *r == role).and_then(|k| looks.get(k).copied().flatten());
            match (facing(&element), looks) {
                (Some(d), Some(l)) => element = turned_to(element, d, l).ok_or_else(|| said_nothing(role))?,
                // The axis of a cone has a sense of its own, and only these two roles give a direction.
                (Some(d), None) if role != ROLES[2] && !matches!(element, RpsElement::Cone { .. }) => {
                    unsure.extend(sense_is_unsure(d).then(|| crate::doubts::of_sense(role)));
                }
                _ => {}
            }
            elements.insert(name, element).map_err(fail)?;
            if !inputs.iter().any(|r| r.id == key) {
                inputs.push(ElementRef { id: key, digest });
            }
        }
    }
    let solution = rps321::solve(&elements, &params).map_err(fail)?;
    let mut result = Fields::from([
        ("origin_world".into(), V::Arr(solution.origin_world.iter().map(|x| V::Num(*x)).collect())),
        ("primary_axis".into(), text(params.primary_axis.as_str())),
        ("secondary_axis".into(), text(params.secondary_axis.as_str())),
    ]);
    if call.judged {
        result.insert("origin_from".into(), text(&origin_from(&elements, &params.mode)));
        let mut doubts = unsure;
        if let rps321::Run321Mode::Elements { primary, secondary, tertiary } = &params.mode {
            let of = [primary, secondary, tertiary].map(|name| elements.get(name));
            doubts.extend(origin_doubts(&solution.hold, solution.origin_world, of));
        }
        result.insert("doubts".into(), V::Arr(doubts));
    }
    Ok(Solved {
        algorithm: RPS321_ALGORITHM_ID,
        inputs,
        params: ParamSet::new(),
        local: relative(call.place.parent.as_ref(), solution.transform)?,
        status: AlignmentStatus::Ok,
        report: solution.report,
        diagnostics: None,
        result,
    })
}

/// The parameters of a matrix as [`matrix::parse_params_value`] reads them. One that belongs to the other
/// form is refused, because it would have no effect.
fn stated(p: &Fields) -> R<Fields> {
    let mut p = p.clone();
    let foreign: &[&str] = match p.get("form") {
        Some(V::Str(f)) if f == "matrix4" => &["translation", "rotation", "scale_factor", "angle_unit"],
        Some(V::Str(f)) if f == "trs" => &["matrix", "order", "scale"],
        _ => &[],
    };
    if let Some(k) = foreign.iter().find(|k| p.contains_key(**k)) {
        return Err(refused("bad_params", &format!("{k} does not belong to this form")));
    }
    if let Some(factor) = p.remove("scale_factor") {
        p.insert("scale".into(), factor);
    }
    Ok(p)
}

pub(super) fn set_matrix(call: &Call<'_>) -> R<Solved> {
    let fail = |e: matrix::SetMatrixError| refused(e.code(), &e.to_string());
    let stated = stated(call.p)?;
    let params = matrix::parse_params_value(&V::Obj(stated), NOBODY.0, NOBODY.1).map_err(fail)?;
    let solved = matrix::solve(&params).map_err(fail)?;
    let result = Fields::from([
        ("convention".into(), text(&solved.convention)),
        ("conversions".into(), V::Arr(solved.conversions.iter().map(matrix::ConversionRecord::to_value).collect())),
        ("direction".into(), text(params.direction.as_str())),
        ("length_unit".into(), text(&solved.length_unit)),
        // The label comes from a file or a person: other surfaces must show it as untrusted.
        ("source".into(), obj([("untrusted", V::Bool(true)), ("text", text(&params.source))])),
        ("exact".into(), transform_value(&solved.solution.transform)),
        // Nothing was measured, so nothing was left out either.
        ("n_rejected".into(), V::Num(0.0)),
    ]);
    Ok(Solved {
        algorithm: MATRIX_ALGORITHM_ID,
        inputs: Vec::new(),
        params: solved.param_set,
        local: solved.solution.transform,
        status: AlignmentStatus::Ok,
        report: matrix::stated_report().map_err(fail)?,
        diagnostics: None,
        result,
    })
}

pub(super) fn point_pairs(call: &Call<'_>) -> R<Solved> {
    let fail = |e: pairs::RunPointPairsError| refused(e.code(), &e.to_string());
    let (mut resolved, inputs) = super::pick::resolve_refs(call)?;
    let similar = match resolved.remove("scale") {
        None | Some(V::Bool(false)) => false,
        Some(V::Bool(true)) => true,
        _ => return Err(refused("bad_params", "scale is true or false")),
    };
    let mut params = pairs::parse_params_value(&V::Obj(resolved), NOBODY.0, NOBODY.1).map_err(fail)?;
    // The parent alignment is resolved by the project already.
    params.parent = None;
    if params.lock_frame.is_some() && params.dof_locks.is_empty() {
        return Err(refused("bad_params", "lock_frame needs dof_locks"));
    }
    if similar {
        if !params.dof_locks.is_empty() {
            return Err(refused("scale_with_locks_unsupported", "a scale is solved with all degrees of freedom free"));
        }
        let solution = pairs::solve_similarity(&params).map_err(fail)?;
        let mut out = super::pick::solved(SIMILARITY_ALGORITHM_ID, inputs, solution.pairs);
        out.local = relative(call.place.parent.as_ref(), Transform::Similarity(solution.transform))?;
        out.result.insert("scale".into(), V::Num(solution.transform.s()));
        out.result.insert("scale_ppm".into(), V::Num(solution.scale_ppm));
        return Ok(out);
    }
    // The locks hold what the parent has, in the named frame or else in that of the parent. The frame
    // gets a name of its own here, so a frame of the project may have any.
    let (tree, frame) = call.place.frames(LOCKS)?;
    params.lock_frame = None;
    if !params.dof_locks.is_empty() {
        params.start_pose = call.place.parent.as_ref().map(rigid).transpose()?;
        if frame != LockFrameRef::Parent {
            params.lock_frame = Some(LOCKS.into());
        }
    }
    let (solution, _) = pairs::solve(&tree, &params).map_err(fail)?;
    let pose = relative(call.place.parent.as_ref(), solution.transform)?;
    Ok(Solved { local: pose, ..super::pick::solved(PAIRS_ALGORITHM_ID, inputs, solution) })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_321_says_where_its_origin_comes_from() {
        let mut e = rps321::Rps321Elements::new();
        let (at, z) = ([0.0; 3], [0.0, 0.0, 1.0]);
        e.insert("bore", RpsElement::Cylinder { point: at, axis: z }).unwrap();
        e.insert("face", RpsElement::Plane { point: at, normal: z }).unwrap();
        e.insert("ball", RpsElement::Sphere { center: at }).unwrap();
        let said = |a: &str, b: &str, c: &str| {
            let [primary, secondary, tertiary] = [a, b, c].map(String::from);
            origin_from(&e, &rps321::Run321Mode::Elements { primary, secondary, tertiary })
        };
        let below = said("bore", "face", "ball");
        assert!(below.contains("on the axis of the primary") && below.contains("its direction only"), "{below}");
        let block = said("face", "bore", "ball");
        assert_eq!(
            block,
            "The origin is in the primary plane and level with the axis of the secondary element. The tertiary element \
             gives the place that is left, at its centre."
        );
    }
}
