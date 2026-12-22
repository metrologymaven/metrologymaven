//! The closed-form commands: classic 3-2-1, a known matrix and rigid point pairs. Their parameters
//! and solutions are those of [`crate::rps321`], [`crate::matrix`] and [`crate::pairs`].

use super::{Call, Solved};
use crate::{
    element::{obj, transform_value, PrincipalKind},
    matrix, pairs, rps321,
    workspace::{missing, text, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet, Transform,
};
use fid_align_solve::{MATRIX_ALGORITHM_ID, PAIRS_ALGORITHM_ID, RPS321_ALGORITHM_ID, SIMILARITY_ALGORITHM_ID};
use fid_canon::CValue as V;

/// The principal goes into the provenance of the alignment, never into a solution.
const NOBODY: (&str, PrincipalKind) = ("solver", PrincipalKind::Agent);

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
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
    let result = Fields::from([
        ("origin_world".into(), V::Arr(solution.origin_world.iter().map(|x| V::Num(*x)).collect())),
        ("primary_axis".into(), text(params.primary_axis.as_str())),
        ("secondary_axis".into(), text(params.secondary_axis.as_str())),
    ]);
    Ok(Solved {
        algorithm: RPS321_ALGORITHM_ID,
        inputs,
        params: ParamSet::new(),
        local: Transform::Rigid(solution.transform),
        status: AlignmentStatus::Ok,
        report: solution.report,
        diagnostics: None,
        result,
    })
}

pub(super) fn set_matrix(call: &Call<'_>) -> R<Solved> {
    let fail = |e: matrix::SetMatrixError| refused(e.code(), &e.to_string());
    let params = matrix::parse_params_value(&V::Obj(call.p.clone()), NOBODY.0, NOBODY.1).map_err(fail)?;
    let solved = matrix::solve(&params).map_err(fail)?;
    let result = Fields::from([
        ("convention".into(), text(&solved.convention)),
        ("conversions".into(), V::Arr(solved.conversions.iter().map(matrix::ConversionRecord::to_value).collect())),
        ("direction".into(), text(params.direction.as_str())),
        ("length_unit".into(), text(&solved.length_unit)),
        // The label comes from a file or a person: other surfaces must show it as untrusted.
        ("source".into(), obj([("untrusted", V::Bool(true)), ("text", text(&params.source))])),
        ("exact".into(), transform_value(&solved.solution.transform)),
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
    if params.lock_frame.is_some() && call.place.parent.is_some() {
        return Err(refused("bad_params", "lock_frame cannot be combined with parent"));
    }
    if similar {
        if !params.dof_locks.is_empty() {
            return Err(refused("scale_with_locks_unsupported", "a scale is solved with all degrees of freedom free"));
        }
        let solution = pairs::solve_similarity(&params).map_err(fail)?;
        let mut out = super::pick::solved(SIMILARITY_ALGORITHM_ID, inputs, solution.pairs);
        out.local = Transform::Similarity(solution.transform);
        out.result.insert("scale".into(), V::Num(solution.transform.s()));
        out.result.insert("scale_ppm".into(), V::Num(solution.scale_ppm));
        return Ok(out);
    }
    let (tree, _) = call.place.frames(params.lock_frame.as_deref().unwrap_or("locks"))?;
    let (solution, _) = pairs::solve(&tree, &params).map_err(fail)?;
    Ok(super::pick::solved(PAIRS_ALGORITHM_ID, inputs, solution))
}
