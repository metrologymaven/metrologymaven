//! What has to be proven before anybody is told CONFORMS or NONCONFORMS.
//!
//! CONFORMS does not follow from a value within the limits. It follows from a [`ConformEvidence`],
//! which has no public field and which only [`prove`] makes, when every row below is there. Whatever
//! is missing is a [`Gap`] with a reason and the next step in words, and then the answer is
//! NOT_DECIDABLE. NONCONFORMS needs a [`NonconformEvidence`] in the same way, from [`refute`].
//!
//! | Row | What has to be there |
//! |---|---|
//! | datum | A surface other than the feature. When the points of the feature lie in the datum, somebody has to declare that these are two faces. |
//! | extent | The size of each surface, stated; at least 9 points that reach 90 % of it, or to 2 mm from its edges, with one in each ninth that is not stated as empty. For a cylinder at least 3 sections, of which the outer ones reach 80 % of its length. |
//! | kind | A size needs two faces or a whole cylinder. |
//! | setup | Stated, and not by an agent: all points are from one setup and were not moved, best-fitted or scaled. A best fit hides exactly the errors that are looked for. |
//! | uncertainty | Stated for this value. A tolerance zone and a single limit are met with U to spare, and 2 U fit between two limits. Also how far a single point can be off, which a mean does not show and which says how far a bow between the points can go unseen. |
//! | shape | The points say how the surface leans, bends and twists, or how a section is lobed, and with that the value is worked out for the whole surface. The worst of that has to be within the limits. |
//! | points | Some surface of the kind that is worked out has to be within the stated error of every point. Where none is, the points themselves show a dent, a wave or a bad point ([`least_error`]). |
//!
//! What this can prove: flatness, the orientation of a face to one plane, the distance of two faces,
//! and the diameter, roundness and cylindricity of a whole cylinder. Every other check gives no
//! [`Proof`], and so never CONFORMS nor NONCONFORMS.
//!
//! Four assumptions stay. The outcome names them in its own sentence ([`ConformEvidence::holds_if`]) and the
//! result one by one ([`Proof::judged_on`]): between its points a face
//! is of the second degree but for what the points themselves are off it; a section has no more than
//! [`WAVES`] waves in a turn, or as many as the caller states, and it changes along the axis by the
//! second degree; the stated size is right; and no point is further from the surface than
//! the error that is stated for one. Under these the bounds are worked out exactly or with what the
//! steps can miss added, so none of them is below what is true ([`face`], [`round`]).
//! A dent or a wave that no point shows, or that shows by less than the error of a point, passes: more points
//! are the only help. The search in the tests counts how many bad parts get through that way.
//! Every number here is provisional: nobody has reviewed these rules.

mod face;
mod round;

pub use face::{between, flatness, orientation, Face, Orientation};
pub use round::{cylindricity, diameter, roundness, Reference, Tube, CYLINDER_GAP};

use fid_canon::CValue;

/// A point or a direction.
pub type V3 = [f64; 3];

/// Waves in a turn that a section can have when the caller states no other number.
pub const WAVES: usize = 5;
/// The fewest waves that a caller can state as the most. With 1 there would be no oval, and that is what a
/// check of roundness has to find out.
pub const MIN_WAVES: usize = 2;
/// The most waves that a caller can state.
pub const MAX_WAVES: usize = 15;
/// How many ninths of a face can be stated as empty.
pub const MAX_EMPTY: usize = 4;
/// The greatest factor by which the error of a point may grow on the way to the edge.
pub const MAX_GAIN: f64 = 5.0;

/// What the limits, which are exact, and the values, which are not, can differ by.
const ROUNDING: f64 = crate::decide::ON_LIMIT;

/// The size of a surface, as somebody stated it, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extent {
    /// A face of this length and width, of whose ninths so many have no surface.
    Rect {
        /// Along.
        length: f64,
        /// Across.
        width: f64,
        /// Ninths without a surface: a hole, or the notch of an L.
        empty: usize,
    },
    /// A round face; its middle and eight sectors around it are its ninths.
    Disc {
        /// Across.
        diameter: f64,
        /// Ninths without a surface; the middle of a ring is one.
        empty: usize,
    },
    /// A cylinder.
    Tube {
        /// Along its axis.
        length: f64,
    },
}

/// A number that grows with the uncertainty: `at + per_u * U`, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Lin {
    pub at: f64,
    pub per_u: f64,
}

impl Lin {
    fn with(self, u: f64) -> f64 {
        self.at + self.per_u * u
    }
}

/// Something that is not known, so that there is no decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// The stable code, which is the reason of a decision.
    pub code: &'static str,
    /// What is not known.
    pub text: String,
    /// What to do to get a decision.
    pub next: String,
}

impl Gap {
    /// A gap in these words.
    pub fn of(code: &'static str, text: impl Into<String>, next: impl Into<String>) -> Gap {
        Gap { code, text: text.into(), next: next.into() }
    }
}

/// What the points of a check prove about the whole feature. Only the functions of this module make
/// one, and none of them can leave a missing row out.
#[derive(Debug, Clone, PartialEq)]
pub struct Proof {
    /// The limits go from 0 to the tolerance.
    zone: bool,
    /// The least and the greatest value over the whole feature.
    whole: Option<(Lin, Lin)>,
    /// At some place the size is surely no greater than the first, and at some place surely no less
    /// than the second. For a zone the second is the value that the points alone need.
    places: (Option<Lin>, Option<Lin>),
    missing: Vec<Gap>,
    /// Other ways to measure, in words, and what `whole` would be with them.
    others: Vec<(String, (Lin, Lin))>,
    /// Who stated that all of the points are from one setup ([`Proof::from_one_setup`]).
    one_setup: Option<Who>,
    /// By which part of itself a zone can be wider than the narrowest, for all that the fit proves.
    loose: f64,
    /// How far the points reach beyond the stated size.
    beyond: f64,
    /// The greatest distance of a point of the feature from the surface of its datum.
    off_datum: Option<f64>,
    judged_on: Vec<String>,
    /// How the surface is taken to be between its points.
    shape: Option<Shape>,
    /// What the points say against the surface that the bounds rest on.
    rough: Option<Rough>,
    /// The value at each point: from the middle of the zone, or a size.
    points: Vec<f64>,
    /// Where these points are.
    at: Vec<V3>,
    /// The value of the check.
    value: f64,
}

/// How a surface is taken to be between its points, as the end of a sentence with "if".
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    words: String,
    /// Whether a place that is outside the limits rests on it too, and not on its own points alone.
    of_bad_too: bool,
}

/// What every decision rests on besides [`Shape`].
const AS_STATED: &str = "what was stated with it is right";

/// The points cannot all be within `error` of a surface as this module takes it to be, and the point that
/// says so the loudest is at `at`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rough {
    error: f64,
    at: V3,
    /// Such a surface in words.
    shape: &'static str,
}

/// How many points [`least_error`] looks at one by one, how often it weighs all of them anew, and how much
/// work it takes on.
const LOUDEST: usize = 8;
const TURNS: usize = 40;
const MOST_WORK: usize = 2_000_000_000;
/// The part of a column that has to be its own.
const OWN: f64 = 1e-9;

/// The least `e` for which the `values` can all be within `e` of a sum of these `columns`, or a little less,
/// and which of the values is the furthest off. `None` when that is too much work.
///
/// Weights that cancel every column cancel the surface, and what is left of the values is that of their
/// errors alone: at the most `e` times the sum of the weights without their signs. So any such weights give a
/// lower bound that no surface of this kind can break, and there are no false alarms. Two kinds are
/// taken here. One is what a value is off the surface of least squares, for each of the values that are the
/// furthest off. The other is all that the values are off a surface of weighted least squares, each times its
/// weight; when the weights then grow with what is left, the bound goes up to the least `e` itself (the method of
/// Lawson).
fn least_error(values: &[f64], columns: &[Vec<f64>]) -> Option<(f64, usize)> {
    let work = columns.len() * columns.len() * values.len();
    if work > MOST_WORK {
        return None;
    }
    let along = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    // Twice, so that what is rounded in the first turn is taken out as well.
    let clear = |v: &mut Vec<f64>, own: &[Vec<f64>]| {
        for q in own.iter().chain(own) {
            let a = along(v, q);
            v.iter_mut().zip(q).for_each(|(v, q)| *v -= a * q);
        }
    };
    let own = |columns: &mut dyn Iterator<Item = Vec<f64>>| {
        let mut own: Vec<Vec<f64>> = Vec::new();
        for mut c in columns {
            let whole = root(along(&c, &c));
            clear(&mut c, &own);
            let left = root(along(&c, &c));
            if left > OWN * whole {
                c.iter_mut().for_each(|x| *x /= left);
                own.push(c);
            }
        }
        own
    };
    let even = own(&mut columns.iter().cloned());
    let mut off = values.to_vec();
    clear(&mut off, &even);
    let mut order: Vec<usize> = (0..off.len()).collect();
    order.sort_by(|a, b| off[*b].abs().total_cmp(&off[*a].abs()));
    let loudest = *order.first()?;
    let mut best = 0.0_f64;
    for i in order.into_iter().take(LOUDEST) {
        let mut w = vec![0.0; values.len()];
        *w.get_mut(i)? = 1.0;
        clear(&mut w, &even);
        let (left, sum) = (along(&w, &w), w.iter().map(|x| x.abs()).sum::<f64>());
        if left > 1e-6 {
            best = best.max(along(&w, values).abs() / sum);
        }
    }
    let mut weights = vec![1.0 / values.len() as f64; values.len()];
    for _ in 0..TURNS.min(MOST_WORK / work.max(1)) {
        let roots: Vec<f64> = weights.iter().map(|w| root(*w)).collect();
        let weighed = |v: &[f64]| v.iter().zip(&roots).map(|(v, r)| v * r).collect::<Vec<_>>();
        let own = own(&mut columns.iter().map(|c| weighed(c)));
        let mut left = weighed(values);
        clear(&mut left, &own);
        // The weights that cancel the columns are left * root, and the values are off by left / root.
        let sum = left.iter().zip(&roots).map(|(l, r)| (l * r).abs()).sum::<f64>();
        let most = left.iter().zip(&roots).filter(|(_, r)| **r > 0.0).map(|(l, r)| (l / r).abs()).fold(0.0, f64::max);
        if !(sum > 0.0 && most.is_finite()) {
            break;
        }
        best = best.max(along(&left, &left) / sum);
        if best > 0.999 * most {
            break;
        }
        weights = left.iter().zip(&roots).map(|(l, r)| (l * r).abs() / sum).collect();
    }
    Some((best, loudest))
}

/// What a decision is about.
#[derive(Debug, Clone, Copy)]
pub struct Question<'a> {
    /// The limits in metres.
    pub limits: (Option<f64>, Option<f64>),
    /// The expanded uncertainty in metres.
    pub u: f64,
    /// Whether it was stated for this value, and not for a point, a size or the machine.
    pub of_this_value: bool,
    /// No measured point is further than this from the surface of the part, in metres, when somebody
    /// states that.
    pub point_error: Option<f64>,
    /// What the check itself leaves open.
    pub open: &'a [Gap],
}

impl Question<'_> {
    /// What the bounds grow with. A point that is off by e moves a zone and a size by up to 2 e.
    fn error(&self) -> f64 {
        self.point_error.map_or(self.u, |e| self.u.max(2.0 * e))
    }
}

/// That a part conforms. Only [`prove`] makes one.
#[derive(Debug)]
pub struct ConformEvidence {
    holds_if: String,
}

impl ConformEvidence {
    /// The outcome that this is the evidence for.
    pub fn outcome(&self) -> &'static str {
        "CONFORMS"
    }

    /// What has to be true for that, in words that go on after "if". Whoever shows the outcome shows it too.
    pub fn holds_if(&self) -> &str {
        &self.holds_if
    }
}

/// That a part does not conform. Only [`refute`] makes one.
#[derive(Debug)]
pub struct NonconformEvidence {
    holds_if: String,
    worst: Option<V3>,
}

impl NonconformEvidence {
    /// What to do before the part is rejected.
    pub fn advice(&self) -> String {
        let at = self.worst.map_or_else(String::new, |[x, y, z]| {
            let mm = |v: f64| format!("{:.3}", v * 1e3 + 0.0);
            format!(" The point that is the furthest out is at x {}, y {}, z {} mm.", mm(x), mm(y), mm(z))
        });
        format!("Clean the place and measure it once more before the part is rejected: a burr, dirt or one bad point looks the same.{at} Keep both results. If it is out again, reject the part.")
    }

    /// The outcome that this is the evidence for.
    pub fn outcome(&self) -> &'static str {
        "NONCONFORMS"
    }

    /// What has to be true for that, as for [`ConformEvidence::holds_if`].
    pub fn holds_if(&self) -> &str {
        &self.holds_if
    }
}

fn mm(x: f64) -> String {
    // Without the sign of a zero.
    let s = format!("{:.4}", x * 1e3);
    if s == "-0.0000" {
        s[1..].to_owned()
    } else {
        s
    }
}

fn not_of_this_value() -> Gap {
    Gap::of(
        "uncertainty_of_something_else",
        "The uncertainty is not stated for this value. That of a diameter, of one point or of the machine is often far smaller than that of a form or a direction.",
        "State the uncertainty of this characteristic, with uncertainty_of = this_value.",
    )
}

fn setup_unknown() -> Gap {
    Gap::of(
        "setup_unknown",
        "Nobody has stated that all of these points were measured in one setup. When some were moved or best-fitted to the others, to a CAD model or to nominal points, an error of the part can be hidden in that move, and after scaling a size is another.",
        "If the part stayed clamped and the points are as the machine gave them, state that with one_setup; the record names who stated it. Else measure all of the surfaces in one setup.",
    )
}

/// What stands against either decision.
fn against(proof: &Proof, q: &Question<'_>) -> Vec<Gap> {
    let mut gaps = q.open.to_vec();
    if !q.of_this_value {
        gaps.push(not_of_this_value());
    }
    match q.point_error {
        None => gaps.push(Gap::of(
            "point_error_unknown",
            "How far a single measured point can be off is not stated. The uncertainty U of the value can be far smaller, and between and beyond the points the part can be worse by several times the error of a point.",
            "State point_error: how far a single measured point can be from the surface. Add up: the probing error on the test certificate of the machine, for the stylus that you used; its error of length over the size of this feature and its datum; what the temperature changed while you measured; and how far the part can have moved or bent in its setup. It is not the uncertainty U.",
        )),
        Some(e) if !(e.is_finite() && e >= 0.0) => gaps.push(Gap::of(
            "point_error_unknown",
            "The stated error of a point makes no sense.",
            "State it as a length.",
        )),
        _ => {}
    }
    if proof.beyond > q.u {
        let text = format!("The points reach {} mm beyond the size that was stated for the surface.", mm(proof.beyond));
        gaps.push(Gap::of(
            "size_contradicted",
            text,
            "State the size of the surface as it is, or take the points of another surface out.",
        ));
    }
    let zone = q.limits.1.unwrap_or(0.0);
    if proof.off_datum.is_some_and(|d| d <= zone + q.u) {
        gaps.push(Gap::of(
            "same_surface_as_datum",
            "The points lie in the surface of the datum itself. They can be the same surface, which is always in order with itself, or a second pad in the same plane.",
            "If these are two separate faces, state that with separate_faces; else measure the other face.",
        ));
    }
    gaps
}

/// The evidence that the whole feature is within the limits, or everything that is missing, the most
/// important first. `accept` is the decision rule for one value.
pub fn prove(
    proof: &Proof,
    q: &Question<'_>,
    accept: &mut dyn FnMut(f64) -> bool,
) -> Result<ConformEvidence, Vec<Gap>> {
    let mut gaps = against(proof, q);
    gaps.extend(proof.missing.iter().cloned());
    if let Some((r, e)) = proof.rough.zip(q.point_error).filter(|(r, e)| r.error > e + ROUNDING) {
        let text = format!(
            "The points show something that this calculation does not cover, so it cannot say how the part is between them. No {} comes nearer than {} mm to all of them, and a point is stated to be off by no more than {} mm. There is a dent, a wave or a bad point.",
            r.shape,
            mm(r.error),
            mm(e)
        );
        let [x, y, z] = r.at.map(|v| format!("{:.3}", v * 1e3 + 0.0));
        // Half of the way to the nearest other point: far enough to say whether the bad place is one point.
        let near = |p: &V3| root(dot(sub(*p, r.at), sub(*p, r.at)));
        let nearest = proof.at.iter().map(near).filter(|d| *d > ROUNDING).fold(f64::INFINITY, f64::min);
        let around = if nearest.is_finite() {
            format!("and four more points around it, {} mm away or as far as the surface goes", mm(nearest / 2.0))
        } else {
            "and four more points around it".to_owned()
        };
        let next = format!("Clean the place at x {x}, y {y}, z {z} mm. Measure it again, {around}, and check with these in place of the old point. If the place was only dirty or badly probed, the part gets its decision. If it stays, the part has a dent or a wave there, which no number of points settles here: use a gauge or another way to check it.");
        gaps.push(Gap::of("points_not_smooth", text, next));
    }
    let u_ok = q.u.is_finite() && q.u > 0.0;
    let one_sided = |v: f64, spare: f64| {
        q.limits.0.is_none_or(|l| v - spare >= l - ROUNDING) && q.limits.1.is_none_or(|h| v + spare <= h + ROUNDING)
    };
    // The way between two limits; a zone or a single limit has none.
    let width = match q.limits {
        (Some(l), Some(h)) if !proof.zone => Some(h - l),
        _ => None,
    };
    let spare = if width.is_some() { 0.0 } else { q.u };
    let fits = width.is_none_or(|w| 2.0 * q.u <= w + ROUNDING) && q.limits.1.is_none_or(|h| !proof.zone || q.u <= h);
    if !(u_ok && fits) {
        let text = format!("The uncertainty of {} mm is too large for this tolerance.", mm(q.u));
        let most = width.map(|w| w / 2.0).or(q.limits.1.filter(|_| proof.zone));
        let most = most.map_or_else(String::new, |m| format!(", of clearly less than {} mm", mm(m)));
        gaps.push(Gap::of("uncertainty_too_large", text, format!("Measure with a smaller uncertainty{most}.")));
    }
    let setup = proof.setup();
    match proof.whole {
        // The builders say what is missing; this is for one that forgot to.
        None if gaps.is_empty() => gaps.push(Gap::of(
            "not_proven",
            "Nothing is known about the whole feature.",
            "Measure more of the feature.",
        )),
        None => {}
        Some((low, high)) => {
            let ends = proof.ends((low, high), q);
            let ok = |v: f64, accept: &mut dyn FnMut(f64) -> bool| v.is_finite() && accept(v) && one_sided(v, spare);
            // The value of the check is within what holds for the whole, but nothing rests on that.
            let all = [proof.value, ends[0], ends[1]];
            if !all.iter().all(|v| ok(*v, accept)) {
                gaps.push(cause(proof, (low, high), q, spare, accept));
            }
        }
    }
    gaps.extend(setup);
    if gaps.is_empty() {
        Ok(ConformEvidence { holds_if: proof.holds_if(false) })
    } else {
        Err(gaps)
    }
}

/// Why the range is not within the limits.
fn cause(
    proof: &Proof,
    (low, high): (Lin, Lin),
    q: &Question<'_>,
    spare: f64,
    accept: &mut dyn FnMut(f64) -> bool,
) -> Gap {
    let [a, b] = proof.ends((low, high), q);
    let within = |v: f64| q.limits.0.is_none_or(|l| v >= l - ROUNDING) && q.limits.1.is_none_or(|h| v <= h + ROUNDING);
    if !(a.is_finite() && b.is_finite()) {
        return Gap::of(
            "not_proven",
            "The value over the whole surface could not be worked out.",
            "Measure more of the feature.",
        );
    }
    // Between what the fit found and what it proves there is no answer in either direction.
    let narrowest = proof.value * (1.0 - proof.loose);
    let over = |v: f64| q.limits.1.is_some_and(|h| v - q.error() > h);
    if over(proof.value) && !over(narrowest) {
        let text = format!(
            "The zone that was found is {} mm wide, and that is over the limit. But the fit proves only that no zone is narrower than {} mm, so the part may still be good.",
            mm(proof.value),
            mm(narrowest)
        );
        let next = "The value is too close to the limit for this calculation. Measure once more with more points; if that does not move it away from the limit, use a gauge or another way to check the part.";
        return Gap::of("narrowest_zone_not_proven", text, next);
    }
    let best = helps(proof, (low, high), q, spare, accept);
    if [proof.value, low.at, high.at].iter().all(|v| within(*v)) {
        // Only the uncertainty takes it out.
        let text = if [proof.value, a, b].iter().all(|v| accept(*v)) {
            format!("The value is within the limits, but the uncertainty of {} mm does not fit in between. With only one limit, or with a tolerance zone, the value has to keep the whole uncertainty away from the limit.", mm(spare))
        } else {
            format!("With an uncertainty of {} mm the value can be between {} and {} mm over the whole surface, and not all of that is accepted. Between the points and beyond them the uncertainty counts more than once.", mm(q.error()), mm(a), mm(b))
        };
        let next = "Measure with a smaller uncertainty, or with more points and nearer to the edges.";
        return Gap::of("uncertainty_too_large", text, best.unwrap_or_else(|| next.to_owned()));
    }
    let text = format!(
        "Over the whole surface the value can be between {} and {} mm, and not all of that is within the limits.",
        mm(a),
        mm(b)
    );
    let next = if let Some(best) = best.filter(|_| within(proof.value)) {
        return Gap::of("range_not_within", text, best);
    } else if within(proof.value) {
        "Measure more points, and nearer to the edges or ends; that makes the range smaller unless the part is like that."
    } else {
        "The value is outside the limits, but by less than what is not known. Measure with a smaller uncertainty, and nearer to the edges or ends."
    };
    Gap::of("range_not_within", text, next)
}

/// The one change of the measurement that would help the most here, worked out from these points, or
/// `None` when none is known to help. It says what the change gives when the new points lie where the
/// present ones do.
fn helps(
    proof: &Proof,
    whole: (Lin, Lin),
    q: &Question<'_>,
    spare: f64,
    accept: &mut dyn FnMut(f64) -> bool,
) -> Option<String> {
    let half = Question { u: q.u / 2.0, point_error: q.point_error.map(|e| e / 2.0), ..*q };
    let mut ways = vec![(
        match q.point_error {
            Some(e) => format!(
                "An uncertainty of {} mm and an error of a point of {} mm, half of what they are,",
                mm(half.u),
                mm(e / 2.0)
            ),
            None => format!("An uncertainty of {} mm, half of what it is,", mm(half.u)),
        },
        proof.ends(whole, &half),
        spare / 2.0,
    )];
    ways.extend(proof.others.iter().map(|(action, w)| (action.clone(), proof.ends(*w, q), spare)));
    let short = |[a, b]: [f64; 2], spare: f64| {
        let low = q.limits.0.map_or(0.0, |l| l - (a - spare));
        let high = q.limits.1.map_or(0.0, |h| (b + spare) - h);
        low.max(high).max(0.0)
    };
    let now = short(proof.ends(whole, q), spare);
    let (action, ends, spare) = ways
        .into_iter()
        .filter(|(_, [a, b], _)| a.is_finite() && b.is_finite())
        .min_by(|a, b| short(a.1, a.2).total_cmp(&short(b.1, b.2)))?;
    let left = short(ends, spare);
    if left > 0.9 * now && now > ROUNDING {
        return None;
    }
    let range = format!("between {} and {} mm", mm(ends[0]), mm(ends[1]));
    Some(if left <= ROUNDING && ends.iter().all(|v| accept(*v)) {
        format!("{action} would be enough: when the new points lie where the present ones do, the value is {range} over the whole surface.")
    } else {
        format!("{action} would help the most, but that alone is not enough: the value would be {range} over the whole surface. If the part has to be decided, use more of these together, or a gauge.")
    })
}

/// The evidence that some place of the feature is outside the limits by more than the uncertainty.
/// That needs no coverage of the feature: one bad place is enough. What the place is measured from, a
/// datum or the other face, has to be known as a whole.
pub fn refute(proof: &Proof, q: &Question<'_>) -> Option<NonconformEvidence> {
    if proof.one_setup.is_none() || !against(proof, q).is_empty() || !(q.u.is_finite() && q.u > 0.0) {
        return None;
    }
    let (small, large) = proof.places;
    let too_small = small.zip(q.limits.0).is_some_and(|(p, l)| p.with(q.error()) < l);
    let too_large = large.zip(q.limits.1).is_some_and(|(p, h)| p.with(q.error()) > h);
    // The point that is the furthest from where most of them are, or beyond the limit that is broken.
    // From the middle of a zone a burr is no further than the points on the other side.
    let mut sorted = proof.points.clone();
    sorted.sort_by(f64::total_cmp);
    let usual = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let far = |x: f64| match (proof.zone, too_large) {
        (true, _) => (x - usual).abs(),
        (false, true) => x,
        (false, false) => -x,
    };
    let worst = proof.points.iter().zip(&proof.at).max_by(|a, b| far(*a.0).total_cmp(&far(*b.0)));
    (too_small || too_large)
        .then(|| NonconformEvidence { holds_if: proof.holds_if(true), worst: worst.map(|(_, at)| *at) })
}

/// Who stated something about a measurement that the program cannot check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Person,
    Script,
    Agent,
}

impl Who {
    /// `person`, `script` or `agent`.
    pub fn code(self) -> &'static str {
        match self {
            Who::Person => "person",
            Who::Script => "script",
            Who::Agent => "agent",
        }
    }

    /// `a person`, `a script` or `an assistant`.
    pub fn words(self) -> &'static str {
        match self {
            Who::Person => "a person",
            Who::Script => "a script",
            Who::Agent => "an assistant",
        }
    }

    /// That all points are from one setup, and who stated it.
    pub fn sentence(self) -> String {
        let person = if self == Who::Person { "" } else { ", not by a person" };
        format!(
            "That all points are from one setup and were not moved, best-fitted or scaled was stated by {}{person}. The program cannot check it.",
            self.words()
        )
    }
}

impl Proof {
    /// What a decision holds under, in words that go on after "if".
    fn holds_if(&self, bad: bool) -> String {
        match self.shape.as_ref().filter(|s| s.of_bad_too || !bad) {
            Some(s) => format!("{}, and {AS_STATED}", s.words),
            None => AS_STATED.to_owned(),
        }
    }

    /// Keeps the louder of what two surfaces say. When nothing else is missing, points that were not asked are.
    fn hears(&mut self, other: Option<Rough>) {
        let Some(r) = other else {
            if self.missing.is_empty() {
                self.missing.push(Gap::of(
                    "points_not_compared",
                    "These are too many points to work out whether they fit the surface that this calculation takes the part to have.",
                    "Use fewer points, spread evenly over the surface.",
                ));
            }
            return;
        };
        if self.rough.is_none_or(|own| r.error > own.error) {
            self.rough = Some(r);
        }
    }

    /// What the result rests on, in words.
    pub fn judged_on(&self) -> &[String] {
        &self.judged_on
    }

    /// What is missing whatever the limits and the uncertainty are.
    pub fn missing(&self) -> &[Gap] {
        &self.missing
    }

    /// `who` states that every point of the check was measured in one setup of the part and is as the
    /// machine gave it: not moved, best-fitted or scaled. Nothing in the points can show that, and
    /// without it there is no decision.
    pub fn from_one_setup(&mut self, who: Who) {
        self.one_setup = Some(who);
        self.note(who.sentence());
    }

    /// The gap of a check for which nobody has stated that.
    pub fn setup(&self) -> Option<Gap> {
        self.one_setup.is_none().then(setup_unknown)
    }

    /// Adds who stated the sizes, or another sentence that every reader has to see.
    pub fn note(&mut self, sentence: String) {
        self.judged_on.push(sentence);
    }

    /// The least and the greatest value over the whole feature. U is in them as often as it grows but
    /// once, and that once is left to the rule; what the error of a point is beyond U is in them.
    fn ends(&self, (low, high): (Lin, Lin), q: &Question<'_>) -> [f64; 2] {
        let e = q.error();
        [low.with(e) - (e - q.u), high.with(e) + (e - q.u)]
    }

    /// The least and the greatest value over the whole feature with this uncertainty.
    pub fn range(&self, u: f64) -> Option<(f64, f64)> {
        self.whole.map(|(a, b)| (a.with(u), b.with(u)))
    }

    /// How many points there are and how many of them are outside `limits` as they were measured. This
    /// is no decision.
    pub fn points_outside(&self, limits: (Option<f64>, Option<f64>)) -> (usize, usize) {
        let outside = if self.zone {
            // The zone lies where the most points are in it: about the middle of all, one point far off would
            // put every other one outside.
            let width = limits.1.unwrap_or(f64::INFINITY);
            if self.value <= width + ROUNDING {
                0
            } else {
                let mut sorted = self.points.clone();
                sorted.sort_unstable_by(f64::total_cmp);
                let from = |i: usize| sorted.partition_point(|x| *x <= sorted[i] + width + ROUNDING) - i;
                let most = (0..sorted.len()).map(from).max().unwrap_or(0);
                (sorted.len() - most).max(1)
            }
        } else {
            let (l, h) = (limits.0.unwrap_or(f64::NEG_INFINITY), limits.1.unwrap_or(f64::INFINITY));
            self.points.iter().filter(|x| **x < l - ROUNDING || **x > h + ROUNDING).count()
        };
        (self.points.len(), outside)
    }

    /// The plain fact about the points, for a result.
    pub fn points_value(&self, limits: (Option<f64>, Option<f64>)) -> CValue {
        let (n, k) = self.points_outside(limits);
        let text = if k == 0 {
            format!("All {n} measured points are within the limits. This is no decision about the part.")
        } else {
            let of = if self.zone { "the zone, where it holds the most of them" } else { "the limits" };
            format!("{k} of {n} measured points are outside {of}. This is no decision about the part.")
        };
        let items =
            [("measured", CValue::Num(n as f64)), ("outside", CValue::Num(k as f64)), ("text", CValue::Str(text))];
        CValue::Obj(items.map(|(k, v)| (k.to_owned(), v)).into())
    }
}

/// The name of the parameter with the sizes of the surfaces.
pub const SURFACES: &str = "surfaces";
/// The name of the parameter with the most waves in a turn.
pub const WAVES_PER_TURN: &str = "waves_per_turn";
/// The name of the parameter that says that all points are from one setup.
pub const ONE_SETUP: &str = "one_setup";
/// The name of the parameter that says that the feature is not the datum.
pub const SEPARATE_FACES: &str = "separate_faces";

/// The parameters that the check `id` takes beside those of its evaluator.
pub fn params(id: &str) -> Vec<(&'static str, CValue)> {
    let text = |s: &str| CValue::Str(s.to_owned());
    let obj = |items: Vec<(&str, CValue)>| CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let count = |d: &str, least: usize, most: usize| {
        obj(vec![
            ("description", text(d)),
            ("maximum", CValue::Num(most as f64)),
            ("minimum", CValue::Num(least as f64)),
            ("type", text("integer")),
        ])
    };
    let (faces, tube, datum) = match id {
        "check.eval_flatness" | "check.eval_distance" => (true, false, false),
        "check.eval_parallelism" | "check.eval_perpendicularity" | "check.eval_angularity" => (true, false, true),
        "check.eval_diameter" | "check.eval_roundness" | "check.eval_cylindricity" => (false, true, false),
        _ => return Vec::new(),
    };
    let length = || crate::decide::measured_schema(&["object"], &["mm"]);
    let mut size = vec![
        ("length", length()),
        (
            "of",
            obj(vec![
                ("description", text("The surface: the parameter that names it, or the label of a datum.")),
                ("maxLength", CValue::Num(32.0)),
                ("type", text("string")),
            ]),
        ),
    ];
    if faces {
        size.push(("diameter", length()));
        size.push(("width", length()));
        size.push((
            "empty_fields",
            count(
                "How many of the nine fields of the surface have no material: a hole, or the notch of an L.",
                0,
                MAX_EMPTY,
            ),
        ));
    }
    let surfaces = obj(vec![
        ("description", text("How large each surface is on the part: length and width of a face or its diameter, the length of a cylinder. Without it a check never says CONFORMS, because nobody knows how much of the surface was measured. Each size is in millimetres, under the key mm.")),
        ("items", obj(vec![
            ("additionalProperties", CValue::Bool(false)),
            ("properties", obj(size)),
            ("required", CValue::Arr(vec![text("of")])),
            ("type", text("object")),
        ])),
        ("maxItems", CValue::Num(8.0)),
        ("type", text("array")),
    ]);
    let yes = |d: &str| obj(vec![("description", text(d)), ("type", text("boolean"))]);
    let one_setup = yes("All points of this check, those of its datum included, were measured in one setup of the part, and they are as the machine gave them: not moved, scaled or best-fitted to each other, to a CAD model or to nominal points. The program cannot check it, so state it only when it is known; the record names who stated it. Without it there is no decision.");
    let mut out = vec![(SURFACES, surfaces), (ONE_SETUP, one_setup)];
    if tube {
        out.push((WAVES_PER_TURN, count("The most waves in a turn that the part can have. Every part can be oval, which is 2, and a centreless grinder often makes 3 or 5. More waves need more points in each section. Without it: 5.", MIN_WAVES, MAX_WAVES)));
    }
    if datum {
        let two = "The feature and the datum are two faces, though their points lie in one plane.";
        out.push((SEPARATE_FACES, yes(two)));
    }
    out
}

/// A proof that says no more than its numbers, for the tests of the decision alone.
#[cfg(test)]
pub(crate) fn numbers_only(zone: bool, value: f64, (low, high): (f64, f64)) -> Proof {
    let lin = |at, per_u| Lin { at, per_u };
    let whole = Some((lin(low, 0.0), lin(high, 0.0)));
    Proof {
        whole,
        rough: None,
        one_setup: Some(Who::Person),
        places: (Some(lin(low, 1.0)), Some(lin(high, -1.0))),
        ..face::empty(zone, value, 1)
    }
}

/// The sentence that every result has.
pub(crate) fn between_points(n: usize) -> String {
    format!("Nothing is known about the surface between the {n} measured points. No point is taken to be further from the surface than point_error.")
}

// ------------------------------------------------------------------ vectors

pub(crate) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub(crate) fn root(x: f64) -> f64 {
    fid_num::f::sqrt(x.max(0.0)).unwrap_or(f64::NAN)
}

pub(crate) fn unit(v: V3) -> Option<V3> {
    let l = root(dot(v, v));
    (l.is_finite() && l > 0.0).then(|| v.map(|x| x / l))
}

/// Two directions square to the unit vector `d` and to each other.
pub(crate) fn across(d: V3) -> Option<(V3, V3)> {
    let k = (0..3).min_by(|a, b| d[*a].abs().total_cmp(&d[*b].abs())).unwrap_or(0);
    let mut e = [0.0; 3];
    e[k] = 1.0;
    let u = unit(cross(d, e))?;
    Some((u, cross(d, u)))
}

/// The inverse of a symmetric matrix of size `N`, by elimination with pivots, or `None` when it has
/// none that can be trusted.
pub(crate) fn inverse<const N: usize>(mut a: [[f64; N]; N]) -> Option<[[f64; N]; N]> {
    let mut inv = [[0.0; N]; N];
    for (i, row) in inv.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    let scale = a.iter().flatten().fold(0.0_f64, |m, x| m.max(x.abs()));
    for c in 0..N {
        let p = (c..N).max_by(|i, j| a[*i][c].abs().total_cmp(&a[*j][c].abs()))?;
        a.swap(c, p);
        inv.swap(c, p);
        let d = a[c][c];
        if !(d.is_finite() && d.abs() > 1e-9 * scale) {
            return None;
        }
        for k in 0..N {
            a[c][k] /= d;
            inv[c][k] /= d;
        }
        for r in 0..N {
            let f = a[r][c];
            if r != c && f != 0.0 {
                for k in 0..N {
                    a[r][k] -= f * a[c][k];
                    inv[r][k] -= f * inv[c][k];
                }
            }
        }
    }
    Some(inv)
}

/// A direction of greatest and one of least extent of the points about their centre: the axes of the
/// covariance, by Jacobi's rotations. The least comes last.
pub(crate) fn principal(points: &[V3]) -> Option<(V3, [V3; 3])> {
    let n = points.len() as f64;
    let o = [0, 1, 2].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let mut a = [[0.0; 3]; 3];
    for p in points {
        let q = sub(*p, o);
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += q[i] * q[j];
            }
        }
    }
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..24 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            // Less than this turns nothing, and its square would be too large for a number.
            if a[p][q].abs() <= 1e-18 * (a[p][p].abs() + a[q][q].abs()) {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + root(theta * theta + 1.0));
            let c = 1.0 / root(t * t + 1.0);
            let s = t * c;
            for row in &mut a {
                let (x, y) = (row[p], row[q]);
                row[p] = c * x - s * y;
                row[q] = s * x + c * y;
            }
            for k in 0..3 {
                let (x, y) = (a[p][k], a[q][k]);
                a[p][k] = c * x - s * y;
                a[q][k] = s * x + c * y;
            }
            // The rows of `v` are the axes.
            for k in 0..3 {
                let (x, y) = (v[p][k], v[q][k]);
                v[p][k] = c * x - s * y;
                v[q][k] = s * x + c * y;
            }
        }
    }
    let mut order = [0, 1, 2];
    order.sort_by(|i, j| a[*j][*j].total_cmp(&a[*i][*i]));
    let axes = order.map(|i| v[i]);
    axes.iter().flatten().chain(&o).all(|x| x.is_finite()).then_some((o, axes))
}

/// The curve of the second degree through values at the places `t`, by least squares: for each of them
/// the curve `[a, b, c]`, `a + b t + c t^2`, by which its value counts at any other place.
pub(crate) fn parabolas(t: &[f64]) -> Option<Vec<[f64; 3]>> {
    let phi = |x: f64| [1.0, x, x * x];
    let mut m = [[0.0; 3]; 3];
    for x in t {
        let p = phi(*x);
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += p[i] * p[j];
            }
        }
    }
    let inv = inverse(m)?;
    Some(t.iter().map(|x| inv.map(|row| dot(row, phi(*x)))).collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Worked out by hand: the nearest line to 0, 1, 0 is at 1/2 and misses each by 1/2; the nearest constant to
    /// 0, 0, 0, 1 is 1/2; and a parabola goes through any three.
    #[test]
    fn the_least_error_is_that_of_the_nearest_surface() {
        let x = [-1.0, 0.0, 1.0];
        let (one, line) = (vec![1.0; 3], x.to_vec());
        let square: Vec<f64> = x.iter().map(|x| x * x).collect();
        let (e, _) = least_error(&[0.0, 1.0, 0.0], &[one.clone(), line.clone()]).unwrap();
        assert!((e - 0.5).abs() < 1e-3, "{e}");
        let (e, at) = least_error(&[0.0, 0.0, 0.0, 1.0], &[vec![1.0; 4]]).unwrap();
        assert!(e <= 0.5 + 1e-15 && e > 0.499 && at == 3, "{e} {at}");
        let (e, _) = least_error(&[0.0, 1.0, 0.0], &[one, line, square]).unwrap();
        assert!(e < 1e-12, "{e}");
        // The nearest line to x^2 at -1, -0.5, 0, 0.5, 1 is at 1/2 as well, and a column that is twice there is
        // one column.
        let x = [-1.0, -0.5, 0.0, 0.5, 1.0];
        let values: Vec<f64> = x.iter().map(|x| x * x).collect();
        let (e, _) = least_error(&values, &[vec![1.0; 5], x.to_vec(), x.map(|x| 2.0 * x).to_vec()]).unwrap();
        assert!(e <= 0.5 + 1e-15 && e > 0.499, "{e}");
        assert!(least_error(&[0.0; 100], &vec![vec![0.0; 100]; 5000]).is_none(), "too much work");
    }
}
