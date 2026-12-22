//! `align.run_rps@1` (ALN.RPS.LOCK): reference points with locked axes. The solver is
//! [`fid_align_solve::rps_lock`]. Measured and nominal positions are given in the root frame, as
//! coordinates or as points of the project ([`super::pick`]); the locked axes are those of `rps_frame`,
//! else of the parent alignment, else of the root.

use super::{pick::side, relative, rigid, Call, Solved};
use crate::{
    element::obj,
    workspace::{arr, field, string, text, EditError, Fields, R},
    AlignmentStatus, ElementRef, ParamSet,
};
use fid_align_solve::rps_lock::{solve_locked_points, LockMode, LockedPoint, LOCK_ALGORITHM_ID};
use fid_canon::CValue as V;

/// Registry command ID of the locked reference points.
pub const LOCKS_CMD: &str = "align.run_rps@1";

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

pub(super) fn run(call: &Call<'_>) -> R<Solved> {
    if let Some(k) = call.p.keys().find(|k| !matches!(k.as_str(), "mode" | "parent" | "points" | "rps_frame")) {
        return Err(refused("invalid_params", k));
    }
    let mode = match call.p.get("mode").map(string).transpose()?.unwrap_or("exact") {
        "exact" => LockMode::Exact,
        "least_squares" => LockMode::LeastSquares,
        _ => return Err(refused("invalid_params", "mode")),
    };
    let (mut points, mut names, mut inputs) = (Vec::new(), Vec::new(), Vec::<ElementRef>::new());
    for (n, v) in arr(field(call.p, "points")?)?.iter().enumerate() {
        let V::Obj(row) = v else { return Err(refused("invalid_params", "points")) };
        if row.keys().any(|k| !matches!(k.as_str(), "locks" | "measured" | "name" | "nominal")) {
            return Err(refused("invalid_params", "points"));
        }
        let name = string(field(row, "name")?)?;
        if name.is_empty() || name.len() > 128 || names.contains(&name) {
            return Err(refused("invalid_params", "every point needs a name of its own"));
        }
        names.push(name);
        let mut place = |k: &str| -> R<[f64; 3]> {
            let (point, from) = side(call.sources, field(row, k)?, n)?;
            if let Some(r) = from.filter(|r| inputs.iter().all(|i| i.id != r.id)) {
                inputs.push(r);
            }
            Ok(point)
        };
        let (measured, nominal) = (place("measured")?, place("nominal")?);
        let mut locks = [false; 3];
        for axis in arr(field(row, "locks")?)? {
            let k = ["x", "y", "z"].iter().position(|a| string(axis).is_ok_and(|s| s.eq_ignore_ascii_case(a)));
            locks[k.ok_or_else(|| refused("invalid_params", "locks"))?] = true;
        }
        points.push(LockedPoint { measured, nominal, locks });
    }
    let start = rigid(&call.place.start())?;
    let axes = match call.place.lock {
        Some(frame) => rigid(&frame)?.r(),
        None => start.r(),
    };
    let out = solve_locked_points(&points, mode, &axes, &start).map_err(|e| {
        let named = match e {
            fid_align_solve::rps_lock::LockError::EmptyLockSet(i) => names.get(i).copied(),
            _ => None,
        };
        named.map_or_else(|| refused(e.code(), &e.to_string()), |n| refused(e.code(), n))
    })?;
    let mut shown = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let of = out.report.entries(3 * i, 3).map(|e| V::Num(e.residual.value())).collect();
        shown.push(obj([
            ("name", text(name)),
            ("deviation_m", V::Arr(of)),
            ("locked", V::Arr(points[i].locks.iter().map(|l| V::Bool(*l)).collect())),
        ]));
    }
    let result = Fields::from([
        ("mode".into(), text(mode.as_str())),
        ("iterations".into(), V::Num(out.iterations as f64)),
        ("locks".into(), V::Num(out.account.locks as f64)),
        ("rank".into(), V::Num(out.account.rank as f64)),
        ("points".into(), V::Arr(shown)),
    ]);
    Ok(Solved {
        algorithm: LOCK_ALGORITHM_ID,
        inputs,
        params: ParamSet::new(),
        local: relative(call.place.parent.as_ref(), out.pose)?,
        status: if out.converged { AlignmentStatus::Ok } else { AlignmentStatus::NotConverged },
        report: out.report,
        diagnostics: None,
        result,
    })
}
