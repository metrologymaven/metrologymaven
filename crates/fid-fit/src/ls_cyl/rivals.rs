//! Every cylinder that a few places allow.
//!
//! A cylinder has 5 numbers. Points at a few places can lie on several cylinders, also exactly on a wrong one while the
//! right one shows the form of the part or a stray point. So neither the lowest RMS nor a form of zero says which one
//! the feature is, and no answer may hide that there are others:
//!
//! 1. **Places.** Points closer together than [`SAME`] of the size of the cloud are one place, at their mean: a spot
//!    that is touched eight times holds a cylinder no better than one touch. With [`ENOUGH`] places nothing is looked
//!    for.
//! 2. **Candidates.** Every least-squares cylinder that the search of rule 9 of [`super`] reaches, from its 52
//!    directions and from the one that the caller knows, through all places and, from [`LEAVE`] places on, through all
//!    but one of them, so that a stray point hides nothing. Up to [`EACH`] places each is left out in turn; of more,
//!    only those that are the farthest from one of the cylinders through all. Near a known direction none is left out.
//! 3. **Limit.** A candidate counts if its RMS over the places it was fitted to is one that form and measurement
//!    explain: [`FORM`], but no more than [`FORM_PART`] of the radius, or [`PART`] of the radius if that is more. Fewer than [`LEAVE`] places leave at most two
//!    numbers over, and a stray point is not seen: there the limit is [`FEW_PART`].
//!    Near a direction that the caller knows there are few others, and [`NEAR_PART`] takes the place of [`PART`].
//!    More than [`EACH`] places do not lie on a wrong cylinder by chance: there it must not have more than [`WORSE`] times
//!    the RMS of the answer either.
//!    The answer itself has to be within the usual limit there if no direction is known: a larger RMS is the only sign of
//!    a stray point ([`Found::Stray`]).
//! 4. **Another one.** Its axis is more than 30 degrees away, or its diameter differs by more than the form of the
//!    answer and the limit. With more than [`EACH`] places only the axis counts: that the diameter of a flat arc moves
//!    with each point is its uncertainty, not another cylinder.
//!
//! The limits are measured and \[unverified\] otherwise: of 88 000 random parts with 2 x 3 to 4 x 8 places, all round
//! or half round, with and without a stray point of 0.02 to 0.5 mm, none got the diameter of another cylinder without
//! a word, with [`PART`] from 0.003 to 0.02; with 0.001 two did.

use super::{apart, from_all_directions, rms_on_all, Candidate, EvalScratch};
use crate::contract::{unit_direction, FitError, PointsView, Thresholds, V3};
use fid_num::{f, red};

const SAME: f64 = 0.005;
pub(super) const ENOUGH: usize = 64;
const LEAVE: usize = 8;
const EACH: usize = 16;
const WORSE: f64 = 3.0;
const FORM: f64 = 20e-6;
const FORM_PART: f64 = 0.02;
const PART: f64 = 0.005;
const FEW_PART: f64 = 0.1;
const NEAR_PART: f64 = 0.001;
/// Once an answer is refused, the message names those within this part of the radius: the right one of an oval hole
/// has to be among them.
const NAMED_PART: f64 = 0.03;

/// One point for each place; `None` for [`ENOUGH`] places or more.
fn places(pts: &PointsView<'_>) -> Result<Option<Vec<V3>>, FitError> {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for q in pts.xyz().chunks_exact(3) {
        for k in 0..3 {
            lo[k] = f::total_min(lo[k], q[k])?;
            hi[k] = f::total_max(hi[k], q[k])?;
        }
    }
    let near = SAME * red::norm2(&[hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]])?;
    // The first point of a place, the sum of what the others are from it, and their count.
    let mut out: Vec<(V3, V3, f64)> = Vec::new();
    for q in pts.xyz().chunks_exact(3) {
        let mut new = true;
        for (first, sum, n) in &mut out {
            let w = [q[0] - first[0], q[1] - first[1], q[2] - first[2]];
            if red::norm2(&w)? <= near {
                *sum = [sum[0] + w[0], sum[1] + w[1], sum[2] + w[2]];
                *n += 1.0;
                new = false;
                break;
            }
        }
        if new {
            if out.len() + 1 >= ENOUGH {
                return Ok(None);
            }
            out.push(([q[0], q[1], q[2]], [0.0; 3], 1.0));
        }
    }
    Ok(Some(out.into_iter().map(|(first, sum, n)| [0, 1, 2].map(|k| first[k] + sum[k] / n)).collect()))
}

/// The candidates through the places, without `but`, with their RMS over those; and of each the farthest place of all.
fn through(
    places: &[V3],
    but: Option<usize>,
    (thresholds, radius, near): (&Thresholds, Option<f64>, Option<V3>),
    sc: &mut EvalScratch,
    out: &mut Vec<(f64, Candidate)>,
) -> Result<Vec<usize>, FitError> {
    let mut farthest = Vec::new();
    let left = places.iter().enumerate().filter(|(i, _)| Some(*i) != but);
    let xyz: Vec<f64> = left.flat_map(|(_, q)| *q).collect();
    let pts = PointsView::new(&xyz, None)?;
    // Without this place the others hold no cylinder at all.
    let Ok(prep) = crate::init::prepare_cylinder_cloud(&pts, thresholds) else { return Ok(farthest) };
    let mut found = Vec::new();
    // The exact solver is for the cylinders through all places only: it takes ten times as long as all the rest.
    let layout = from_all_directions(&prep, radius, (near, but.is_none()), sc, |o| {
        if !near.map_or(Ok(false), |near| apart(o.d, near))? {
            found.push(o);
        }
        Ok(())
    })?;
    let map = prep.map();
    for o in found {
        let Some(rms) = rms_on_all(&prep, &o, layout, sc)? else { continue };
        let (point, radius) = (map.inverse(o.p)?, map.inverse_length(o.r)?);
        let mut most = (0.0, 0);
        for (i, q) in places.iter().enumerate() {
            let off = (Candidate::distance(point, o.d, q)? - radius).abs();
            if off > most.0 {
                most = (off, i);
            }
        }
        farthest.push(most.1);
        out.push((map.inverse_length(rms)?, Candidate { point, direction: unit_direction(o.d)?, radius, form: 0.0 }));
    }
    Ok(farthest)
}

/// What [`others`] says of an answer.
pub(super) enum Found {
    /// The points allow these too, the one with the lowest RMS first; none in most cases.
    Others(Vec<Candidate>),
    /// So few places are so far from the answer that one of them can be a stray one, and nothing is left over to tell.
    Stray,
}

/// The cylinders other than `own` that the points allow. `radius` and `near` are what
/// the caller knows: only cylinders with that radius, and within 30 degrees of that direction, are looked at.
pub(super) fn others(
    pts: &PointsView<'_>,
    thresholds: &Thresholds,
    (radius, near): (Option<f64>, Option<V3>),
    own: &Candidate,
) -> Result<Found, FitError> {
    let Some(places) = places(pts)? else { return Ok(Found::Others(Vec::new())) };
    let asked = (thresholds, radius, near.map(unit_direction).transpose()?);
    let (mut sc, mut all) = (EvalScratch::new(), Vec::new());
    let farthest = through(&places, None, asked, &mut sc, &mut all)?;
    let mut left_out: Vec<usize> = match places.len() {
        // Near a known direction only one through all of them says that the points do not hold the feature.
        _ if near.is_some() => Vec::new(),
        0..LEAVE => Vec::new(),
        LEAVE..=EACH => (0..places.len()).collect(),
        _ => farthest,
    };
    left_out.sort_unstable();
    left_out.dedup();
    for i in left_out {
        through(&places, Some(i), asked, &mut sc, &mut all)?;
    }
    all.sort_by(|a, b| a.0.total_cmp(&b.0));

    let usual = if near.is_some() { NEAR_PART } else { PART };
    let part = if places.len() < LEAVE { FEW_PART } else { usual };
    let within = |part: f64, r: f64| {
        let r = f::total_min(r, own.radius)?;
        f::total_max(f::total_min(FORM, FORM_PART * r)?, part * r)
    };
    let differs = |a: &Candidate, b: &Candidate, by: f64| -> Result<bool, FitError> {
        Ok(apart(unit_direction(a.direction)?, unit_direction(b.direction)?)? || 2.0 * (a.radius - b.radius).abs() > by)
    };
    let by = if places.len() > EACH { f64::INFINITY } else { f::total_max(own.form, within(usual, own.radius)?)? };
    let mut off = Vec::new();
    for q in &places {
        off.push(Candidate::distance(own.point, own.direction, q)? - own.radius);
    }
    let own_rms = red::norm2(&off)? / f::sqrt(off.len() as f64)?;
    let most = if places.len() > EACH { WORSE * own_rms } else { f64::INFINITY };
    let mut any = false;
    let mut out: Vec<Candidate> = Vec::new();
    for (rms, c) in &all {
        let named = if near.is_some() { part } else { f::total_max(part, NAMED_PART)? };
        if *rms > f::total_min(most, within(named, c.radius)?)? || !differs(c, own, by)? {
            continue;
        }
        any = any || *rms <= within(part, c.radius)?;
        let mut new = true;
        for seen in &out {
            new = new && differs(c, seen, by)?;
        }
        if new {
            out.push(Candidate::of(pts, c.point, c.direction, c.radius)?);
        }
    }
    if any {
        return Ok(Found::Others(out));
    }
    let stray = places.len() < LEAVE && near.is_none() && own_rms > within(PART, own.radius)?;
    Ok(if stray { Found::Stray } else { Found::Others(Vec::new()) })
}
