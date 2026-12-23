//! The closed-form commands: classic 3-2-1, a known matrix and rigid point pairs. Their parameters
//! and solutions are those of [`crate::rps321`], [`crate::matrix`] and [`crate::pairs`].

use super::{relative, rigid, Call, Solved};
use crate::{
    element::{obj, transform_value, PrincipalKind},
    matrix, pairs, rps321,
    workspace::{missing, text, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet, Transform,
};
use fid_align_solve::constr::LockFrameRef;
use fid_align_solve::{MATRIX_ALGORITHM_ID, PAIRS_ALGORITHM_ID, RPS321_ALGORITHM_ID, SIMILARITY_ALGORITHM_ID};
use fid_canon::CValue as V;

/// The principal goes into the provenance of the alignment, never into a solution.
const NOBODY: (&str, PrincipalKind) = ("solver", PrincipalKind::Agent);

const LOCKS: &str = "locks of this run";

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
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
    let params = rps321::parse_params_value(&V::Obj(call.p.clone()), NOBODY.0, NOBODY.1).map_err(fail)?;
    let mut inputs: Vec<ElementRef> = Vec::new();
    let mut elements = rps321::Rps321Elements::new();
    if let rps321::Run321Mode::Elements { primary, secondary, tertiary } = &params.mode {
        for name in [primary, secondary, tertiary] {
            let key = crate::element::parse_id(name).ok_or_else(missing)?;
            let missing = || EditError::with("element_missing", text(name));
            let (digest, element) = call.sources.rps_element(&key).ok_or_else(missing)?;
            let element = element.ok_or_else(|| EditError::with("element_unsupported", text(name)))?;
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
    use fid_align_solve::RpsElement;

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
