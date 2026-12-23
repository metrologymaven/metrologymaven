//! What is doubtful about a run whose status is `ok` (spec node `ALN.MODEL.ELEM`, *Statement*). `ok` says that a
//! calculation has settled, and nothing about whether it settled in the right place.
//!
//! A doubt is a member `doubts` of the event beside the result, `[{code, ..figures}]`. An event of an earlier version
//! has none, and its exact replay leaves it out. It goes along to whatever takes its place from the run.

use crate::{
    element::obj,
    runs::{fitted::Fitted, places::Places, POOR_FIT},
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

/// Some of the chosen faces have no points of the scan.
pub const FACES_NOT_SCANNED: &str = "faces_not_scanned";
/// The best-fit or the search is of a version that did not look whether the scan lies in the right place.
pub const NOT_JUDGED: &str = "not_judged";
/// What [`NOT_JUDGED`] means, for a person.
pub const NOT_JUDGED_WORDS: &str =
    "An earlier version of the program made this fit and did not look whether the part also lies elsewhere, or whether the \
     scan lies on the right faces. Run it again to know";
/// Another place that was found fits clearly better, and the fit could not go there.
pub const BETTER_PLACE: &str = "better_place";
/// The fit went to a better place than the one where it settled first.
pub const MOVED: &str = "moved_to_better_place";
/// A group of points is far off.
pub const FAR_POINTS: &str = "far_points";
/// One motion rests on few of the points. That is no fault, and worth knowing.
pub const FEW_POINTS: &str = "few_points_hold";
/// Below this part of the points a motion rests on few of them, and below that one on none: what is left is the facets of a
/// mesh and single points. `[unverified]`
const FEW: f64 = 0.05;
const NONE: f64 = 0.002;

/// The doubts that a frame and a comparison show besides `poor_fit`.
pub const CARRIED: [&str; 12] = [
    FACES_NOT_SCANNED,
    BETTER_PLACE,
    MOVED,
    FAR_POINTS,
    WEAKLY_HELD,
    FEW_POINTS,
    COVERS_PART,
    NOT_CHECKED,
    NOT_JUDGED,
    UNSURE_ORIGIN,
    UNSURE_DIRECTION,
    PLACE_IGNORED,
];

/// The origin of a 3-2-1 hangs on elements that hardly fix it: nearly parallel ones, or a line that misses the others.
pub const UNSURE_ORIGIN: &str = "unsure_origin";
/// The direction of an element of a 3-2-1 could as well have come out the other way round.
pub const UNSURE_DIRECTION: &str = "unsure_direction";
/// A 3-2-1 has an element that gives less of the origin than people expect.
pub const PLACE_IGNORED: &str = "place_ignored";

pub(crate) fn of_angle([role, other]: [&str; 2], factor: f64) -> V {
    obj([("code", text(UNSURE_ORIGIN)), ("factor", V::Num(factor)), ("role", text(role)), ("other", text(other))])
}
pub(crate) fn of_far_origin(by: f64) -> V {
    obj([("code", text(UNSURE_ORIGIN)), ("far_m", V::Num(by))])
}
pub(crate) fn of_gap(by: f64) -> V {
    obj([("code", text(UNSURE_ORIGIN)), ("gap_m", V::Num(by))])
}
pub(crate) fn of_sense(role: &str) -> V {
    obj([("code", text(UNSURE_DIRECTION)), ("role", text(role))])
}
pub(crate) fn of_ignored(role: &str, by: f64) -> V {
    obj([("code", text(PLACE_IGNORED)), ("role", text(role)), ("beside_m", V::Num(by))])
}

/// The condition number from which on a motion is weakly held (D-131). `[unverified]`: parts with edges have 2 to 40, a
/// shaft whose turn only the facets of its mesh hold has some two thirds of their number. With 64 facets it cannot be told
/// from a part that is held.
const WEAK: f64 = 50.0;
/// A scan that covers less than this of its reference.
const PART: f64 = 0.6;

/// The doubt about how a scan lies on its reference, if there is one.
pub(crate) fn of_fit(f: &Fitted, by: &str) -> Option<V> {
    let code = match f.poor() {
        Some(false) => return None,
        Some(true) => POOR_FIT,
        None => NOT_CHECKED,
    };
    Some(obj([
        ("code", text(code)),
        ("by", text(by)),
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

/// The doubt about how well the points hold the part, if there is one. `held` are the points that were used and the part of
/// them that holds the weakest motion, where nothing is locked.
pub(crate) fn of_hold(d: &AlignmentDiagnostics, held: Option<(f64, f64)>) -> Option<V> {
    let number = d.condition_number();
    let few = held.filter(|(_, part)| *part < FEW);
    let weak = number.is_none_or(|c| c > WEAK) || few.is_some_and(|(_, part)| part < NONE);
    if !weak && few.is_none() {
        return None;
    }
    let weakest = d.weakest_dof();
    let lock = match weakest.kind() {
        MotionKind::Translation(a) => text(&format!("t{}", a.as_str())),
        MotionKind::Rotation(a) => text(&format!("r{}", a.as_str())),
        MotionKind::Twist => V::Null,
    };
    let mut doubt = vec![
        ("code", text(if weak { WEAKLY_HELD } else { FEW_POINTS })),
        ("condition_number", number.map_or(V::Null, V::Num)),
        ("weakest", text(&weakest.name())),
        ("lock", lock),
    ];
    doubt.extend(few.map(|(n, part)| ("held_by", V::Num((n * part).round()))));
    Some(V::Obj(doubt.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
}

/// The same for a shift that hardly any point holds. The condition number takes the pairs of points for right; this asks
/// whether a place beside fits about as well.
pub(crate) fn of_slide(f: &Fitted) -> Option<V> {
    let l = f.slides()?;
    let [x, y, z] = l.direction;
    Some(obj([
        ("code", text(WEAKLY_HELD)),
        ("weakest", text(&format!("shift along ({x:.2}, {y:.2}, {z:.2})"))),
        ("holding_part", V::Num(l.share)),
        ("beside_m", V::Num(f.beside_m())),
        ("lock", V::Null),
    ]))
}

/// What is known of the other places of the scan.
pub(crate) fn of_places(found: &Places, locked: bool) -> Option<V> {
    if let Some(p) = found.better() {
        return Some(obj([
            ("code", text(BETTER_PLACE)),
            ("here_m", V::Num(found.here_m)),
            ("there_m", V::Num(p.rms_m)),
            ("locked", V::Bool(locked)),
        ]));
    }
    let ways = found.others.len();
    (ways > 0).then(|| obj([("code", text(crate::FITS_ANOTHER_WAY)), ("ways", V::Num(ways as f64))]))
}
/// The doubt about chosen faces of which the scan has the part `part`.
pub(crate) fn of_scanned(part: f64) -> Option<V> {
    /// A strip along the edges is always missing, and scans have holes.
    const ALL: f64 = 0.5;
    (part < ALL).then(|| obj([("code", text(FACES_NOT_SCANNED)), ("scanned_part", V::Num(part))]))
}
/// The fit left the place where it had settled first for one that fits clearly better.
pub(crate) fn of_move(here_m: f64, there_m: f64, (turn, by): (f64, f64)) -> V {
    obj([
        ("code", text(MOVED)),
        ("here_m", V::Num(here_m)),
        ("there_m", V::Num(there_m)),
        ("turned_rad", V::Num(turn)),
        ("moved_m", V::Num(by)),
    ])
}
/// The doubt about a group of points far off, unless the fit is poor as a whole.
pub(crate) fn of_cluster(f: &Fitted) -> Option<V> {
    let c = f.cluster.filter(|_| f.poor() != Some(true))?;
    let at = V::Arr(c.at.iter().map(|x| V::Num(*x)).collect());
    Some(obj([("code", text(FAR_POINTS)), ("part", V::Num(c.part)), ("largest_m", V::Num(c.largest_m)), ("at_m", at)]))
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
        POOR_FIT if said("by") == Some("search") => format!(
            "The scan does not lie on its reference in the position that was taken: {} of the points are on a face that \
             looks elsewhere, {} are far from it, and the distances are {:.3} mm in the mean (RMS). Take another one of \
             `candidates` with `--candidate-index`, say with `--up` and `--up-tolerance` what you know, or start from \
             points that you pick, with `fid align run-pick-pairs`. If the scan has things in it that are no part of \
             the part, remove them first",
            part("turned_part"),
            part("far_part"),
            1e3 * num("rms_m")
        ),
        POOR_FIT => format!(
            "The scan does not lie on its reference as a scan of this part would: {} of the points are on a face that \
             looks elsewhere, {} are far from it, and the distances are {:.3} mm in the mean (RMS). The fit has settled, \
             but probably in the wrong place. Find the place with `fid align run-prealign`, with a mesh as the reference, \
             or with `fid align run-pick-pairs`, and start the best-fit from that with `--parent`. If the scan has things in it that are no part of the part, remove them first",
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
                |l| format!("If it has no meaning for this part, lock it with `--dof-locks {l}` in a fit that does not start from this one; else add points that hold it"),
            );
            if doubt.contains_key("beside_m") {
                return Some(format!(
                    "Only {:.1} % of the points hold the {}, and {:.2} mm beside this place the scan fits about as well, so \
                     the position in that direction says little. {lock}",
                    100.0 * num("holding_part"),
                    said("weakest").unwrap_or("part"),
                    1e3 * num("beside_m")
                ));
            }
            format!(
                "The points hardly hold one motion, the {}: a small error of the points moves the part a lot in it, so \
                 that its value says little. {lock}",
                said("weakest").unwrap_or("weakest one")
            )
        }
        UNSURE_ORIGIN if doubt.contains_key("factor") => format!(
            "The {} element is nearly parallel to the {}, so that an error of the points counts {:.0} times in the \
             origin. Check that it is the right element, or take one that lies across",
            said("role").unwrap_or("tertiary"),
            said("other").unwrap_or("others"),
            num("factor")
        ),
        UNSURE_ORIGIN if doubt.contains_key("gap_m") => format!(
            "The line of the tertiary element does not meet the place that the others leave open, it passes at {:.3} mm. \
             The origin is where the two are nearest. Check that it is the right element",
            1e3 * num("gap_m")
        ),
        UNSURE_ORIGIN => format!(
            "The origin is {:.1} mm from the nearest of the elements, much further than they are from each other. Check \
             that each has the right role",
            1e3 * num("far_m")
        ),
        UNSURE_DIRECTION => {
            let role = said("role").unwrap_or("primary");
            format!(
                "The {role} element looks as much to one side as to the other, so the same element measured on the next \
                 part can come out the other way round, with the part turned by 180 degrees. Say which way it looks \
                 with `--{role}-direction`"
            )
        }
        PLACE_IGNORED => format!(
            "The origin is {:.3} mm beside the {} element: {}. If the origin belongs there, give the elements other roles",
            1e3 * num("beside_m"),
            said("role").unwrap_or("secondary"),
            if said("role") == Some("primary") {
                "a circle as the primary one gives a direction and a height, not its centre"
            } else {
                "below a primary axis the secondary one gives a direction, not a place"
            }
        ),
        BETTER_PLACE => format!(
            "Another place fits clearly better: the distances are {:.3} mm there and {:.3} mm here (RMS), so this is most \
             likely the wrong one. {}",
            1e3 * num("there_m"),
            1e3 * num("here_m"),
            if doubt.get("locked") == Some(&V::Bool(true)) {
                "A lock keeps the part here. If the locked direction has a meaning for this part, a groove or a hole for \
                 example, run the fit without the lock"
            } else {
                "The fit was told to stay (`--stay`). Leave that out, and it goes there"
            }
        ),
        MOVED => format!(
            "The fit settled in one place first ({:.3} mm, RMS) and then went to another that fits clearly better \
             ({:.3} mm), turned by {:.0} degrees and moved by {:.1} mm from it. The first one is in `replaced`. If it was \
             the right one, because the part itself differs from its reference, give `--stay`",
            1e3 * num("here_m"),
            1e3 * num("there_m"),
            num("turned_rad").to_degrees(),
            1e3 * num("moved_m")
        ),
        FACES_NOT_SCANNED => format!(
            "One of the chosen faces, or one side of them, was scanned only to some {:.0} %. What it should hold rests on the \
             others: scan it, or choose faces that were scanned",
            100.0 * num("scanned_part")
        ),
        FAR_POINTS => {
            let at = match doubt.get("at_m") {
                Some(V::Arr(a)) => a.iter().map(|x| if let V::Num(x) = x { format!("{:.1}", 1e3 * x) } else { String::new() }),
                _ => return None,
            };
            format!(
                "{:.1} % of the points are far off, up to {:.3} mm, most of all near ({}) mm on the reference. That is a \
                 defect of the part, something that lies on it, or the sign that the scan lies in a wrong place: look there",
                100.0 * num("part"),
                1e3 * num("largest_m"),
                at.collect::<Vec<_>>().join(", ")
            )
        }
        crate::FITS_ANOTHER_WAY => format!(
            "The part also fits in at least {:.0} other {} about as well, turned or moved. Which one is right \
             cannot be told from its shape. If you started from picked points or a known position, that has decided it; \
             else name something that tells them apart, or start with `fid align run-pick-pairs`",
            num("ways"),
            if num("ways") == 1.0 { "way" } else { "ways" }
        ),
        FEW_POINTS => format!(
            "One motion, the {}, rests on some {:.0} of the points only, for example on the walls of one groove. That can \
             be right, but an error of these few goes fully into it: look at them in the comparison, or measure more there",
            said("weakest").unwrap_or("weakest one"),
            num("held_by")
        ),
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
