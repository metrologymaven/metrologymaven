//! Display clips of one view: `view.set_clip@1` (`VIZ.VIEW.CLIP`).
//!
//! A clip hides what lies on the far side of a plane, or outside a box. It is a setting of the
//! view and says nothing about the part: sections with a metrology meaning are `SCAN.SECT`.
//!
//! [`ViewState`] holds planes only, and shows where `normal·x >= offset_m` for all of them. A box
//! is the six planes of its faces. The number of a clip and its faces give the plane IDs: clip `n`
//! has plane `8n` if it is a plane, and planes `8n + 1` to `8n + 6` if it is a box.
use crate::state::{ClipPlane, ViewState, ViewStateError};
use fid_canon::CValue as V;
use std::collections::BTreeSet;
use std::fmt;

/// Most planes that the renderer draws at once: one box and two planes.
pub const MAX_PLANES: usize = 8;
/// Plane IDs per clip.
const FACES: u32 = 8;

/// Why a call changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A normal without a direction.
    InvalidNormal,
    /// A rotation that is no rotation.
    InvalidRotation,
    /// A box without a size.
    InvalidSize,
    NonFiniteNumber(&'static str),
    UnknownClip(u32),
    LimitExceeded,
    InvalidParams(String),
    State(ViewStateError),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNormal => write!(f, "InvalidNormal: the normal has no direction"),
            Self::InvalidRotation => write!(f, "InvalidRotation: a quaternion x,y,z,w that is not zero is expected"),
            Self::InvalidSize => write!(f, "InvalidSize: the half sizes of a box are positive"),
            Self::NonFiniteNumber(field) => write!(f, "NonFiniteNumber: {field}"),
            Self::UnknownClip(id) => write!(f, "UnknownClip: {id}"),
            Self::LimitExceeded => write!(f, "LimitExceeded: at most {MAX_PLANES} planes; a box is six"),
            Self::InvalidParams(why) => write!(f, "InvalidParams: {why}"),
            Self::State(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for Error {}

/// `N` numbers separated by commas.
fn numbers<const N: usize>(params: &V, field: &'static str) -> Result<[f64; N], Error> {
    let wrong = || Error::InvalidParams(format!("{field} is {N} numbers separated by commas"));
    let V::Obj(args) = params else { return Err(wrong()) };
    let Some(V::Str(text)) = args.get(field) else { return Err(wrong()) };
    let mut parts = text.split(',');
    let mut out = [0.; N];
    for slot in &mut out {
        *slot = parts.next().and_then(|p| p.trim().parse().ok()).ok_or_else(wrong)?;
    }
    if parts.next().is_some() {
        return Err(wrong());
    }
    if out.iter().any(|v: &f64| !v.is_finite()) {
        return Err(Error::NonFiniteNumber(field));
    }
    Ok(out)
}

/// The vector with length 1. It is scaled first, so that no square overflows or vanishes.
fn unit<const N: usize>(v: [f64; N]) -> Option<[f64; N]> {
    let most = v.iter().fold(0_f64, |m, c| m.max(c.abs()));
    if most == 0. {
        return None;
    }
    let v = v.map(|c| c / most);
    let len = v.iter().map(|c| c * c).sum::<f64>().sqrt();
    Some(v.map(|c| c / len))
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The planes of the shape that `params` gives, without their clip number.
fn shape(params: &V) -> Result<Vec<ClipPlane>, Error> {
    let kind = match params {
        V::Obj(o) => o.get("shape"),
        _ => None,
    };
    let given = |field: &str| matches!(params, V::Obj(o) if o.contains_key(field));
    let refuse = |fields: &[&str]| match fields.iter().find(|f| given(f)) {
        Some(f) => Err(Error::InvalidParams(format!("this shape takes no {f}"))),
        None => Ok(()),
    };
    match kind {
        Some(V::Str(k)) if k == "plane" => {
            refuse(&["centre", "half", "rotation"])?;
            let point = numbers::<3>(params, "point")?;
            let normal = unit(numbers::<3>(params, "normal")?).ok_or(Error::InvalidNormal)?;
            Ok(vec![ClipPlane { id: 0, normal, offset_m: dot(normal, point) }])
        }
        Some(V::Str(k)) if k == "box" => {
            refuse(&["point", "normal"])?;
            let centre = numbers::<3>(params, "centre")?;
            let half = numbers::<3>(params, "half")?;
            if half.iter().any(|h| *h <= 0.) {
                return Err(Error::InvalidSize);
            }
            let turn = if given("rotation") { numbers::<4>(params, "rotation")? } else { [0., 0., 0., 1.] };
            let [x, y, z, w] = unit(turn).ok_or(Error::InvalidRotation)?;
            // The turned axes of the box: the columns of the rotation matrix.
            let axes = [
                [1. - 2. * (y * y + z * z), 2. * (x * y + z * w), 2. * (x * z - y * w)],
                [2. * (x * y - z * w), 1. - 2. * (x * x + z * z), 2. * (y * z + x * w)],
                [2. * (x * z + y * w), 2. * (y * z - x * w), 1. - 2. * (x * x + y * y)],
            ];
            let mut out = Vec::with_capacity(6);
            let mut id = 1;
            for (axis, half) in axes.into_iter().zip(half) {
                let axis = unit(axis).ok_or(Error::InvalidRotation)?;
                for normal in [axis, axis.map(|c| 0. - c)] {
                    // The normal points into the box.
                    out.push(ClipPlane { id, normal, offset_m: dot(normal, centre) - half });
                    id += 1;
                }
            }
            Ok(out)
        }
        _ => Err(Error::InvalidParams("shape is plane or box".into())),
    }
}

/// Applies one call to a view and gives the number of the clip that was added, replaced or removed.
/// On an error the view is as it was.
pub fn set_clip(view: &mut ViewState, params: &V) -> Result<Option<u32>, Error> {
    let V::Obj(args) = params else { return Err(Error::InvalidParams("an object is expected".into())) };
    let used: BTreeSet<u32> = view.clips.iter().map(|c| c.id / FACES).collect();
    let id = match args.get("id") {
        None => None,
        Some(V::Num(n)) if n.fract() == 0. && (0. ..=f64::from(u32::MAX / FACES)).contains(n) => Some(*n as u32),
        Some(_) => return Err(Error::InvalidParams("id is the number of a clip".into())),
    };
    let known = || {
        let id = id.ok_or_else(|| Error::InvalidParams("this operation needs an id".into()))?;
        used.contains(&id).then_some(id).ok_or(Error::UnknownClip(id))
    };
    let shaped = ["shape", "point", "normal", "centre", "half", "rotation"].iter().any(|k| args.contains_key(*k));
    let bare = || if shaped { Err(Error::InvalidParams("this operation takes no shape".into())) } else { Ok(()) };
    let mut next = view.clone();
    let (at, planes) = match args.get("op") {
        Some(V::Str(op)) if op == "add" => {
            if id.is_some() {
                return Err(Error::InvalidParams("add gives the clip its number".into()));
            }
            let free = (1..=u32::MAX / FACES - 1).find(|n| !used.contains(n)).ok_or(Error::LimitExceeded)?;
            (Some(free), shape(params)?)
        }
        Some(V::Str(op)) if op == "replace" => (Some(known()?), shape(params)?),
        Some(V::Str(op)) if op == "remove" => {
            bare()?;
            (Some(known()?), Vec::new())
        }
        Some(V::Str(op)) if op == "clear" => {
            bare()?;
            next.clips.clear();
            (None, Vec::new())
        }
        _ => return Err(Error::InvalidParams("op is add, replace, remove or clear".into())),
    };
    if let Some(at) = at {
        next.clips.retain(|c| c.id / FACES != at);
        next.clips.extend(planes.into_iter().map(|p| ClipPlane { id: at * FACES + p.id, ..p }));
    }
    if next.clips.len() > MAX_PLANES {
        return Err(Error::LimitExceeded);
    }
    next.validate().map_err(Error::State)?;
    next.sort_collections();
    *view = next;
    Ok(at)
}
