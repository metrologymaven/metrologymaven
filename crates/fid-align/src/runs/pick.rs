//! `align.run_pick_pairs@1` (ALN.PRE.PAIRS): a rough start from three or more corresponding points.
//!
//! A side of a pair is one of
//!
//! - coordinates `[x, y, z]` (metres; the bus converts authored literals and journals them);
//! - `{"element": <id>, "index": n}`, or `{"element": <id>, "set": [n]}`: one point of a measured
//!   element, else `invalid_pair_point` with the number of the pair;
//! - `{"element": <id>}`: the nominal point of an element: the point of a one-point set, the centre of a
//!   circle or a sphere, a fitted point.
//!
//! The solver is [`fid_align_solve::point_pairs_rigid`]. This command checks collinearity on its own
//! measured points first, at the ratio its spec node names. The preset `quick` takes 3 to 6 pairs and
//! marks the alignment as coarse.

use super::{Call, Solved};
use crate::{
    element::obj,
    rps_run::Sources,
    workspace::{arr, field, id, invalid, lengths, string, text, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet, Transform,
};
use fid_align_solve::{point_pairs_rigid, PairSolution};
use fid_canon::CValue as V;

/// Registry command ID of the picked pairs.
pub const PICK_PAIRS: &str = "align.run_pick_pairs@1";
/// The warning a result evaluated in a coarse alignment carries (REQ-006).
pub const COARSE_WARNING: &str = "coarse_alignment";
/// Most pairs of the preset `quick`.
const QUICK_MAX: usize = 6;
/// Below this ratio of the second-largest to the largest singular value of the centred measured points
/// they lie on a line (REQ-004) `[unverified]`.
const COLLINEAR: f64 = 1e-6;

type P3 = [f64; 3];

fn bad_point(pair: usize) -> EditError {
    EditError::with("invalid_pair_point", obj([("pair", V::Num(pair as f64))]))
}

/// One side of pair `n`, and the element it comes from.
pub(super) fn side(sources: &Sources, v: &V, n: usize) -> R<(P3, Option<ElementRef>)> {
    let V::Obj(o) = v else {
        let point = lengths(v, "m", &mut Vec::new()).map_err(|_| bad_point(n))?;
        return Ok((point, None));
    };
    if o.keys().any(|k| !matches!(k.as_str(), "element" | "index" | "set")) || o.len() > 2 {
        return Err(bad_point(n));
    }
    let key = id(field(o, "element")?)?;
    let missing = || EditError::with("element_not_found", text(&key.to_string()));
    let index = match (o.get("index"), o.get("set")) {
        (Some(i), None) => Some(i),
        (None, Some(set)) => match arr(set)? {
            [one] => Some(one),
            _ => return Err(bad_point(n)),
        },
        _ => None,
    };
    let Some(index) = index else {
        let (digest, point) = sources.nominal_point(&key).ok_or_else(missing)?;
        return Ok((point.ok_or_else(|| bad_point(n))?, Some(ElementRef { id: key, digest })));
    };
    let V::Num(i) = index else { return Err(bad_point(n)) };
    if i.fract() != 0.0 || *i < 0.0 || *i > 9e15 {
        return Err(bad_point(n));
    }
    let cloud = sources.points.get(&key).ok_or_else(missing)?;
    let point = cloud.points.point(*i as u64).ok_or_else(|| bad_point(n))?;
    Ok((point, Some(ElementRef { id: key, digest: cloud.digest })))
}

/// The pairs of a call with coordinates for every element reference, and the elements they name in the
/// order they are named first.
pub(super) fn resolve_refs(call: &Call<'_>) -> R<(Fields, Vec<ElementRef>)> {
    let mut inputs: Vec<ElementRef> = Vec::new();
    let mut pairs = Vec::new();
    for (n, pair) in arr(field(call.p, "pairs")?)?.iter().enumerate() {
        let V::Obj(row) = pair else { return Err(bad_point(n)) };
        let mut row = row.clone();
        for key in ["measured", "reference"] {
            let (point, from) = side(call.sources, field(&row, key).map_err(|_| bad_point(n))?, n)?;
            row.insert(key.into(), V::Arr(point.into_iter().map(V::Num).collect()));
            if let Some(r) = from.filter(|r| inputs.iter().all(|i| i.id != r.id)) {
                inputs.push(r);
            }
        }
        pairs.push(V::Obj(row));
    }
    let mut p = call.p.clone();
    p.insert("pairs".into(), V::Arr(pairs));
    Ok((p, inputs))
}

/// The common part of both pair commands.
pub(super) fn solved(algorithm: &'static str, inputs: Vec<ElementRef>, solution: PairSolution) -> Solved {
    let residuals = solution
        .residuals
        .iter()
        .enumerate()
        .map(|(i, r)| {
            obj([
                ("pair", V::Num(i as f64)),
                ("vector_m", V::Arr(r.vector_m.iter().map(|x| V::Num(*x)).collect())),
                ("length_m", V::Num(r.length_m)),
                ("weight", V::Num(r.weight)),
            ])
        })
        .collect();
    let result = Fields::from([
        ("residuals".into(), V::Arr(residuals)),
        ("weighted_rms_m".into(), V::Num(solution.weighted_rms_m)),
        ("max_len_m".into(), V::Num(solution.max_len_m)),
        ("iterations".into(), V::Num(solution.iterations as f64)),
    ]);
    Solved {
        algorithm,
        inputs,
        params: ParamSet::new(),
        local: Transform::Rigid(solution.transform),
        status: AlignmentStatus::Ok,
        report: solution.report,
        diagnostics: None,
        result,
    }
}

/// Second-largest to largest singular value of the centred points; 0 when they all coincide.
fn spread(points: &[P3]) -> R<f64> {
    let failed = |_| EditError::new("nan_input");
    let n = points.len() as f64;
    let mut rows = Vec::with_capacity(points.len());
    let mut centre = [0.0; 3];
    for (k, c) in centre.iter_mut().enumerate() {
        let column: Vec<f64> = points.iter().map(|p| p[k]).collect();
        *c = fid_num::red::sum(&column).map_err(failed)? / n;
    }
    for p in points {
        rows.push([p[0] - centre[0], p[1] - centre[1], p[2] - centre[2]]);
    }
    let mut scale = 0.0f64;
    for x in rows.iter().flatten() {
        if x.abs() > scale {
            scale = x.abs();
        }
    }
    if scale == 0.0 {
        return Ok(0.0);
    }
    // The scatter matrix squares the ratio, so 1e-6 is 1e-12 there: well above its rounding.
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            let products: Vec<f64> = rows.iter().map(|r| (r[i] / scale) * (r[j] / scale)).collect();
            *cell = fid_num::red::sum(&products).map_err(failed)?;
        }
    }
    let m = fid_num::la::Mat::from_rows(&m).map_err(failed)?;
    let (_, s, _) = fid_num::la::svd(&m, 0.0).map_err(failed)?.into_parts();
    match (s.first(), s.get(1)) {
        (Some(&a), Some(&b)) if a > 0.0 => fid_num::f::sqrt(b / a).map_err(failed),
        _ => Ok(0.0),
    }
}

pub(super) fn run(call: &Call<'_>) -> R<Solved> {
    if call.p.keys().any(|k| !matches!(k.as_str(), "pairs" | "preset" | "parent")) {
        return Err(invalid());
    }
    let coarse = match call.p.get("preset").map(string).transpose()?.unwrap_or("standard") {
        "standard" => false,
        "quick" => true,
        _ => return Err(EditError::with("invalid_params", text("preset"))),
    };
    let count = arr(field(call.p, "pairs")?)?.len();
    if count < 3 {
        return Err(EditError::with("too_few_pairs", obj([("pairs", V::Num(count as f64))])));
    }
    if coarse && count > QUICK_MAX {
        return Err(EditError::with("too_many_pairs_for_preset", obj([("pairs", V::Num(count as f64))])));
    }
    if count > crate::MAX_PAIRS {
        return Err(EditError::new("input_limit"));
    }
    let (resolved, inputs) = resolve_refs(call)?;
    let (mut measured, mut reference) = (Vec::with_capacity(count), Vec::with_capacity(count));
    for (n, pair) in arr(field(&resolved, "pairs")?)?.iter().enumerate() {
        let V::Obj(row) = pair else { return Err(bad_point(n)) };
        if row.len() != 2 {
            return Err(bad_point(n));
        }
        measured.push(crate::workspace::vector(field(row, "measured")?)?);
        reference.push(crate::workspace::vector(field(row, "reference")?)?);
    }
    if spread(&measured)? < COLLINEAR {
        return Err(EditError::new("collinear_pairs"));
    }
    let solution = point_pairs_rigid(&measured, &reference, None, None)
        .map_err(|e| EditError::with(e.code(), text(&e.to_string())))?;
    let mut out = solved(fid_align_solve::PAIRS_ALGORITHM_ID, inputs, solution);
    out.local = super::relative(call.place.parent.as_ref(), out.local)?;
    out.result.insert("coarse".into(), V::Bool(coarse));
    out.result.insert("warnings".into(), V::Arr(if coarse { vec![text(COARSE_WARNING)] } else { Vec::new() }));
    Ok(out)
}
