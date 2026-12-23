//! What the commands do beside the kernel, by the rules of this version, and what has to be said of a value that was
//! made by older ones.
//!
//! 1. **The height of a plane.** A fit in a projection plane does not see how far the points are from it. A call that
//!    names the normal only gets the plane at the height of its points: the middle between the lowest and the highest
//!    along the normal. So the centre of an ellipse, a slot or a rectangle is among its points, and the frame of a
//!    circle or a line too. A plane point that the call names is taken as it is: the feature lies in that plane, and
//!    how far the points are from it is said ([`remarks`]).
//! 2. **One axis.** A cylinder of a few points is refused where they also lie on another one
//!    (`fid_fit::ls_cyl::check_one_axis`).
//!
//! A value has the member `rules` since then, and says in it whether the call named the plane point. A value without it
//! is older. It stays as it was recorded, nothing is calculated again, and [`remarks`] says what is not known of it.

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_fit::contract::{normalize_direction, Constraint, FitError, FitParams, PointsView};
use fid_num::{f, red};
use fid_project::TreeError;

use crate::shape::{exactly, number, vector, wrong};
use crate::text;

type Members = BTreeMap<String, CValue>;

/// The member of a value.
pub(crate) const KEY: &str = "rules";
/// These rules.
const VERSION: f64 = 2.0;

/// The largest number of points for which an older cylinder is called unchecked \[unverified\]: more points can be few
/// places that were touched again and again, but the value does not say so.
const OLD_POINTS: f64 = 200.0;
/// Below this no distance along the normal is worth a word, metres \[unverified\].
const LEAST: f64 = 10e-6;

/// Puts the projection plane of `params` at the height of the points if the call `o` names no point of it.
pub(crate) fn level(o: &Members, params: &mut FitParams, pts: &PointsView<'_>) -> Result<(), Box<FitError>> {
    if given(o) {
        return Ok(());
    }
    let num = |e| Box::new(FitError::Num(e));
    for c in &mut params.constraints {
        let Constraint::ProjectionPlane { p, n } = c else { continue };
        let n = normalize_direction(*n).map_err(Box::new)?;
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for q in pts.xyz().chunks_exact(3) {
            let h = red::dot(q, &n).map_err(num)?;
            lo = f::total_min(lo, h).map_err(num)?;
            hi = f::total_max(hi, h).map_err(num)?;
        }
        let middle = lo + 0.5 * (hi - lo);
        // Without the -0 that a value cannot hold.
        *p = n.map(|x| if x == 0.0 || middle == 0.0 { 0.0 } else { middle * x });
    }
    Ok(())
}

fn given(o: &Members) -> bool {
    !matches!(o.get("plane_point"), None | Some(CValue::Null))
}

/// The member of a new value.
pub(crate) fn value(o: &Members, params: &FitParams) -> CValue {
    let mut out = Members::from([("version".to_owned(), CValue::Num(VERSION))]);
    if params.constraints.iter().any(|c| matches!(c, Constraint::ProjectionPlane { .. })) {
        out.insert("plane_point".to_owned(), text(if given(o) { "given" } else { "points" }));
    }
    CValue::Obj(out)
}

pub(crate) fn check(o: &Members, flat: bool) -> Result<(), TreeError> {
    let Some(v) = o.get(KEY) else { return Ok(()) };
    let keys: &[&str] = if flat { &["plane_point", "version"] } else { &["version"] };
    let v = exactly(Some(v), KEY, keys)?;
    if number(v, "version")? < VERSION {
        return Err(wrong("rules has no such version"));
    }
    if flat && !matches!(v.get("plane_point"), Some(CValue::Str(s)) if s == "given" || s == "points") {
        return Err(wrong("rules.plane_point is neither given nor points"));
    }
    Ok(())
}

fn member<'v>(o: &'v Members, key: &str) -> Option<&'v Members> {
    match o.get(key) {
        Some(CValue::Obj(o)) => Some(o),
        _ => None,
    }
}

/// How far the feature of a value in a projection plane has to be moved along the normal to be at the height of its
/// points: 0 where the call named the plane point, and for every value of these rules. An older value does not say
/// whether its plane through the origin was named or taken for want of a point; it is taken for the latter.
pub fn height(value: &Members) -> f64 {
    let Some(plane) = member(value, "params").and_then(|p| member(p, "constraints")).and_then(|c| member(c, "plane"))
    else {
        return 0.0;
    };
    let origin = vector::<3>(plane, "point").is_ok_and(|p| p == [0.0; 3]);
    match member(value, "off_plane").map(|off| (number(off, "min"), number(off, "max"))) {
        Some((Ok(lo), Ok(hi))) if origin && !value.contains_key(KEY) => lo + 0.5 * (hi - lo),
        _ => 0.0,
    }
}

/// Millimetres with the digits that count for a reader.
fn mm(x: f64) -> String {
    let shown = format!("{:.4}", x * 1000.0);
    let shown = shown.trim_end_matches('0').trim_end_matches('.');
    if shown == "-0" { "0" } else { shown }.to_owned()
}

/// What a person must know of the value of a fit beside its proof: where its plane does not suit the points, and what
/// an older version did not look at.
pub fn remarks(value: &Members) -> Vec<String> {
    let mut out = Vec::new();
    let old = !value.contains_key(KEY);
    let stats = |key| member(value, "stats").and_then(|s| number(s, key).ok());
    let form = stats("max").zip(stats("min")).map_or(0.0, |(hi, lo)| hi - lo);
    let least = if form > LEAST { form } else { LEAST };
    let off = member(value, "off_plane").and_then(|off| number(off, "min").ok().zip(number(off, "max").ok()));
    if let Some((lo, hi)) = off {
        let away = if lo > 0.0 { lo } else { -hi };
        let moved = height(value);
        if old && moved.abs() > least {
            out.push(format!(
                "made with an older method: the feature lies in the plane through the origin, {} mm along the normal from the middle of its points; fit it again, or name the plane with plane_point",
                mm(-moved)
            ));
        } else if away > least {
            out.push(format!(
                "the feature lies in the given plane, and the points are {} to {} mm from it along the normal; leave plane_point out for a feature at the height of its points",
                mm(lo),
                mm(hi)
            ));
        }
        if hi - lo > least {
            out.push(format!(
                "the points lie {} mm apart along the normal of the plane, more than their form of {} mm: the direction of the normal can be wrong, or they are at several heights",
                mm(hi - lo),
                mm(form)
            ));
        }
    }
    let cylinder = matches!(value.get("algorithm"), Some(CValue::Str(a)) if a.starts_with("fit.cylinder."));
    let held =
        member(value, "params").and_then(|p| member(p, "constraints")).is_some_and(|c| c.contains_key("direction"));
    if old && cylinder && !held && stats("n").is_some_and(|n| n <= OLD_POINTS) {
        out.push(UNCHECKED.to_owned());
    }
    out
}

/// Of an older cylinder of a few points.
pub const UNCHECKED: &str = "made with an older method, not checked: a few points can lie on several cylinders of other diameters, and this version did not look for them; fit it again, with near = the direction of the axis if that is known";

/// In short for whatever is made from the feature of this value; `None` for nothing to say.
pub fn mark(value: &Members) -> Option<&'static str> {
    let said = remarks(value);
    if said.iter().any(|s| s.starts_with("made with")) {
        Some(OLDER)
    } else {
        (!said.is_empty()).then_some(OFF_PLANE)
    }
}

/// See [`mark`].
pub const OLDER: &str = "made with an older method, not checked";
/// See [`mark`].
pub const OFF_PLANE: &str = "in a plane that does not suit its points";
