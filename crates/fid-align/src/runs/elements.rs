//! `align.run_elements@1` (ALN.DATUM.ELEM.CMD): alignment of measured to nominal elements by priority.
//!
//! The solver is [`fid_align_solve::elements`], started from the pose of the parent alignment. The member
//! `record` of the result and of the journal event holds for each pair the elements, the priority, the
//! weight, the length scale used and the degrees of freedom it fixes alone and after the pairs before it,
//! and for the run the policy, what stays free, how each level ended and the stopping criteria.

use super::{features, number, relative, rigid, stop_criteria, stop_value, value_digest, Call, Solved};
use crate::{
    element::obj,
    workspace::{arr, field, id, string, text, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet,
};
use fid_align_solve::{
    dof::{UnconstrainedPolicy, MAX_DOF_PAIRS},
    elements::{solve_elements, PrioritisedPair, ELEMENTS_ALGORITHM_ID},
    FitStatus,
};
use fid_canon::CValue as V;

/// Registry command ID of the element alignment.
pub const ELEMENTS_CMD: &str = "align.run_elements@1";
const PARAMS: [&str; 8] = [
    "divergence_window",
    "max_iterations",
    "objective_rel_tol",
    "pairs",
    "parent",
    "rotation_tol",
    "translation_tol",
    "unconstrained",
];

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

pub(super) fn run(call: &Call<'_>) -> R<Solved> {
    let p = call.p;
    if let Some(k) = p.keys().find(|k| !PARAMS.contains(&k.as_str())) {
        return Err(refused("invalid_params", k));
    }
    let policy = match p.get("unconstrained").map(string).transpose()?.unwrap_or("keep_parent") {
        "keep_parent" => UnconstrainedPolicy::KeepParent,
        "reject" => UnconstrainedPolicy::Reject,
        _ => return Err(refused("invalid_params", "unconstrained")),
    };
    let rows = arr(field(p, "pairs")?)?;
    if rows.is_empty() || rows.len() > MAX_DOF_PAIRS {
        return Err(refused("invalid_pairs", &format!("1 to {MAX_DOF_PAIRS} pairs, not {}", rows.len())));
    }
    let (mut pairs, mut inputs, mut sides) = (Vec::new(), Vec::<ElementRef>::new(), Vec::new());
    for (index, row) in rows.iter().enumerate() {
        let V::Obj(row) = row else { return Err(refused("invalid_params", "pairs")) };
        let known = ["measured", "nominal", "priority", "weight", "length_scale"];
        if let Some(k) = row.keys().find(|k| !known.contains(&k.as_str())) {
            return Err(refused("invalid_params", k));
        }
        let priority = match field(row, "priority")? {
            V::Num(x) if x.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(x) => *x as u32,
            _ => return Err(refused("invalid_pairs", &format!("pair {index}: a priority is a whole number from 1"))),
        };
        let mut side = |k: &str| {
            let key = id(field(row, k)?)?;
            let f = features::feature(call, key)?;
            if inputs.iter().all(|r| r.id != key) {
                inputs.push(ElementRef { id: key, digest: f.digest });
            }
            sides.push(ElementRef { id: key, digest: f.digest });
            Ok::<_, EditError>((key, f))
        };
        let ((from, m), (to, n)) = (side("measured")?, side("nominal")?);
        pairs.push(PrioritisedPair {
            pair: features::pair(index, (from, &m), (to, &n))?,
            priority,
            weight: number(row, "weight")?.unwrap_or(1.0),
            length_scale: number(row, "length_scale")?,
        });
    }
    let stop = stop_criteria(p)?;
    let out = solve_elements(&pairs, policy, &rigid(&call.place.start())?, &stop)
        .map_err(|e| refused(e.code(), &e.to_string()))?;

    let per_pair: Vec<V> = pairs
        .iter()
        .zip(&out.per_pair)
        .zip(out.length_scales.iter().zip(sides.chunks(2)))
        .map(|((p, dof), (scale, sides))| {
            obj([
                ("elements", V::Arr(sides.iter().map(ElementRef::to_value).collect())),
                ("priority", V::Num(f64::from(p.priority))),
                ("weight", V::Num(p.weight)),
                ("length_scale_m", V::Num(*scale)),
                ("nominal_dof", V::Num(dof.nominal as f64)),
                ("effective_dof", V::Num(dof.effective as f64)),
                ("warnings", V::Arr(if dof.redundant { vec![text("redundant_pair")] } else { vec![] })),
            ])
        })
        .collect();
    let levels: Vec<V> = out
        .levels
        .iter()
        .map(|l| {
            obj([
                ("priority", V::Num(f64::from(l.priority))),
                ("stop_reason", l.verdict.map_or(V::Null, |v| text(v.as_str()))),
                ("iterations", V::Num(l.iterations as f64)),
            ])
        })
        .collect();
    let free = V::Arr(out.free_dof.iter().map(|n| text(n)).collect());
    let record = obj([
        ("pairs", V::Arr(per_pair.clone())),
        ("unconstrained", text(policy.as_str())),
        ("free_dof", free.clone()),
        ("levels", V::Arr(levels)),
        ("history_digest", text(out.history.digest().as_str())),
        ("algorithm", text(ELEMENTS_ALGORITHM_ID)),
        ("stop_criteria", stop_value(&stop)),
        // The count of the degrees of freedom rests on a threshold that is not calibrated (D-045).
        ("interpretation", text("provisional")),
    ]);
    let mut result = Fields::from([
        ("per_pair_dof".into(), V::Arr(per_pair)),
        ("free_dof".into(), free),
        ("not_converged_level".into(), out.stopped_level().map_or(V::Null, |l| V::Num(f64::from(l)))),
        ("components".into(), V::Arr(out.labels.iter().map(|l| text(l.as_str())).collect())),
        ("record_digest".into(), text(value_digest(&record)?.as_str())),
        ("warnings".into(), V::Arr(out.warnings.iter().map(|w| text(w)).collect())),
        ("record".into(), record),
    ]);
    result.extend(super::nearness(out.rest, out.advice));
    Ok(Solved {
        algorithm: ELEMENTS_ALGORITHM_ID,
        inputs,
        params: ParamSet::new(),
        local: relative(call.place.parent.as_ref(), out.pose)?,
        status: if out.status == FitStatus::Ok { AlignmentStatus::Ok } else { AlignmentStatus::NotConverged },
        report: out.report,
        diagnostics: out.diagnostics,
        result,
    })
}
