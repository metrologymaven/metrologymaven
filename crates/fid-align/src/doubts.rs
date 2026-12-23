//! What is doubtful about a run whose status is `ok` (spec node `ALN.MODEL.ELEM`, *Statement*). `ok` says that a
//! calculation has settled, and nothing about whether it settled in the right place.
//!
//! A doubt is a member `doubts` of the event beside the result, `[{code, ..figures}]`. An event of an earlier version
//! has none, and its exact replay leaves it out. It goes along to whatever takes its place from the run.

use crate::{
    element::obj,
    runs::{fitted::Fitted, POOR_FIT},
    workspace::{text, Fields},
};
use fid_align_solve::{cond::MotionKind, AlignmentDiagnostics};
use fid_canon::CValue as V;

/// Too few points, or none that show a direction, to tell whether the scan lies on its reference.
pub const NOT_CHECKED: &str = "fit_not_checked";
/// One motion is held so weakly that a small error of the points moves the part a lot.
pub const WEAKLY_HELD: &str = "weakly_held";
/// The scan covers a small part of the reference only.
pub const COVERS_PART: &str = "covers_part";

/// The doubts that a frame and a comparison show besides `poor_fit`.
pub const CARRIED: [&str; 3] = [WEAKLY_HELD, COVERS_PART, NOT_CHECKED];

/// The condition number from which on a motion is weakly held (D-131). `[unverified]`: parts with edges have 2 to 40, a
/// shaft whose turn only the facets of its mesh hold has some two thirds of their number. With 64 facets it cannot be told
/// from a part that is held.
const WEAK: f64 = 50.0;
/// A scan that covers less than this of its reference.
const PART: f64 = 0.4;

/// The doubt about how a scan lies on its reference, if there is one.
pub(crate) fn of_fit(f: &Fitted) -> Option<V> {
    let code = match f.poor() {
        Some(false) => return None,
        Some(true) => POOR_FIT,
        None => NOT_CHECKED,
    };
    Some(obj([
        ("code", text(code)),
        ("turned_part", V::Num(f.turned)),
        ("far_part", V::Num(f.far)),
        ("rms_m", V::Num(f.rms_m)),
        ("points", V::Num(f.points as f64)),
    ]))
}

/// The doubt about a run that was solved again because something it was made from has changed.
pub(crate) fn solved_again() -> V {
    obj([("code", text(NOT_CHECKED)), ("solved_again", V::Bool(true))])
}

/// The doubt about how well the points hold the part, if there is one.
pub(crate) fn of_hold(d: &AlignmentDiagnostics) -> Option<V> {
    let number = d.condition_number();
    if number.is_some_and(|c| c <= WEAK) {
        return None;
    }
    let weakest = d.weakest_dof();
    let lock = match weakest.kind() {
        MotionKind::Translation(a) => text(&format!("t{}", a.as_str())),
        MotionKind::Rotation(a) => text(&format!("r{}", a.as_str())),
        MotionKind::Twist => V::Null,
    };
    Some(obj([
        ("code", text(WEAKLY_HELD)),
        ("condition_number", number.map_or(V::Null, V::Num)),
        ("weakest", text(&weakest.name())),
        ("lock", lock),
    ]))
}

/// The doubt about a scan that covers the part `covered` of its reference, if that is little.
pub(crate) fn of_cover(covered: f64) -> Option<V> {
    (covered < PART).then(|| obj([("code", text(COVERS_PART)), ("covered_part", V::Num(covered))]))
}

/// A doubt in words, with its figures.
pub fn words(doubt: &Fields) -> Option<String> {
    let num = |k: &str| match doubt.get(k) {
        Some(V::Num(x)) => *x,
        _ => 0.0,
    };
    let part = |k: &str| format!("{:.0} %", 100.0 * num(k));
    let said = |k: &str| match doubt.get(k) {
        Some(V::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    Some(match said("code")? {
        POOR_FIT => format!(
            "The scan does not lie on its reference as a scan of this part would: {} of the points are on a face that \
             looks elsewhere, {} are far from it, and the distances are {:.3} mm in the mean (RMS). The fit has settled, \
             but probably in the wrong place. Find the place with `fid align run-prealign`, and start the best-fit from \
             that with `--parent`. If the scan has things in it that are no part of the part, remove them first",
            part("turned_part"),
            part("far_part"),
            1e3 * num("rms_m")
        ),
        NOT_CHECKED if doubt.get("solved_again") == Some(&V::Bool(true)) => {
            "It was calculated again because something it was made from has changed, and nobody checked how the scan lies \
             now. Run the method again to know"
                .to_string()
        }
        NOT_CHECKED => "There are too few points, or they lie too far apart, to tell whether the scan lies on the right \
                        faces of its reference. Check the position yourself"
            .to_string(),
        WEAKLY_HELD => {
            let lock = said("lock").map_or_else(
                || "Add points that hold it, or lock a direction with `--dof-locks`".to_string(),
                |l| format!("If it has no meaning for this part, lock it with `--dof-locks {l}`; else add points that hold it"),
            );
            format!(
                "The points hardly hold one motion, the {}: a small error of the points moves the part a lot in it, so \
                 that its value says little. {lock}",
                said("weakest").unwrap_or("weakest one")
            )
        }
        COVERS_PART => format!(
            "The scan covers about {} of its reference only. A piece of a part often fits in several places, and the \
             search can have missed the right one. Check the position yourself, or say with `--up` and `--up-tolerance` \
             what you know of it",
            part("covered_part")
        ),
        _ => return None,
    })
}

/// `doubts` as an answer shows them: each with its words.
pub(crate) fn shown(doubts: &[V]) -> V {
    let one = |d: &V| {
        let V::Obj(o) = d else { return d.clone() };
        let mut o = o.clone();
        o.extend(words(&o).map(|w| ("text".to_string(), V::Str(w))));
        V::Obj(o)
    };
    V::Arr(doubts.iter().map(one).collect())
}

pub(crate) fn code(doubt: &V) -> &str {
    match doubt {
        V::Obj(o) => match o.get("code") {
            Some(V::Str(s)) => s,
            _ => "",
        },
        _ => "",
    }
}
