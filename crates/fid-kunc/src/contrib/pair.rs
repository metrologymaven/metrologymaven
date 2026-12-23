//! The distance or the angle between two features, and how their uncertainties reach it. Spec node
//! `UNC.MODEL.CONTRIB.PAIR`. [`reach`] is the same for one place of a part that is shifted and turned (`UNC.XFM.PLACE`).
//!
//! To first order a distance changes by the difference of the errors of its ends along the line between them, and an
//! angle by the difference of the tilts of its sides in their common plane. [`spread`] is the standard uncertainty of
//! such a difference. A plane tilted about the centre of its points moves by the lever times the tilt at the place where
//! it is used ([`Foot::lever`]).
//!
//! What is left out: errors across the line make a distance `d` longer by about `u^2 / d`, and those across the plane of
//! an angle do the same to it. [`follows_its_ends`] is the limit for that, and [`tilt_is_small`] the one for a plane, whose
//! tilt `t` makes the distance shorter by about `d t^2` [limits provisional].
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`.

use fid_num::{f, red, NumError};

/// How many standard uncertainties a distance or an angle has to be away from zero.
pub const CLEAR: f64 = 10.0;
/// The part of the uncertainty that a shift of the mean may have.
const SHIFT: f64 = 0.1;

type V3 = [f64; 3];

fn minus(a: V3, b: V3) -> V3 {
    let ([ax, ay, az], [bx, by, bz]) = (a, b);
    [ax - bx, ay - by, az - bz]
}

fn cross(a: V3, b: V3) -> V3 {
    let ([ax, ay, az], [bx, by, bz]) = (a, b);
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

/// The distance between two points.
pub fn between(a: V3, b: V3) -> Result<f64, NumError> {
    red::norm2(&minus(b, a))
}

/// Where a point stands over a plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Foot {
    /// The distance from the plane, on either side of it.
    pub distance: f64,
    /// The distance from the foot of the point to the centre of the plane.
    pub lever: f64,
}

/// Where `point` stands over the plane through `centre` with the unit normal `n`.
pub fn over(point: V3, centre: V3, n: V3) -> Result<Foot, NumError> {
    let away = minus(point, centre);
    Ok(Foot { distance: red::dot(&away, &n)?.abs(), lever: red::norm2(&cross(away, n))? })
}

/// How a small shift and turn of a part reach the deviation along the normal at one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reach {
    /// The unit normal: the factors of a shift along the axes.
    pub normal: V3,
    /// The factors of a turn about the axes.
    pub turns: V3,
    /// How far the place is from the centre of the turn.
    pub lever: f64,
}

/// [`Reach`] at `place` for a part that turns about `centre`, or nothing if `normal` has no length.
pub fn reach(place: V3, centre: V3, normal: V3) -> Result<Option<Reach>, NumError> {
    let length = red::norm2(&normal)?;
    if length == 0.0 {
        return Ok(None);
    }
    let (q, normal) = (minus(place, centre), normal.map(|x| x / length));
    Ok(Some(Reach { normal, turns: cross(q, normal), lever: red::norm2(&q)? }))
}

/// Whether a deviation follows the turns of some steps in a straight line, each with how far from its centre the place is.
/// A turn moves the place by about `lever turn^2 / 2` besides, and what the steps move adds up.
pub fn turns_are_small(steps: &[(f64, f64)], u: f64) -> bool {
    steps.iter().fold(0.0, |all, (lever, turn)| all + lever * turn * turn / 2.0) <= SHIFT * u
}

/// The angle between two directions as lines, 0 to a right angle.
pub fn angle(a: V3, b: V3) -> Result<f64, NumError> {
    f::atan2(red::norm2(&cross(a, b))?, red::dot(&a, &b)?.abs())
}

/// The standard uncertainty of the difference of two errors with the correlation `r`, and of an independent `third`.
pub fn spread(a: f64, b: f64, r: f64, third: f64) -> Result<f64, NumError> {
    // The same as a^2 + b^2 - 2 r a b, without the loss of digits for nearly equal ones that go together.
    let shared = f::sqrt(2.0 * (1.0 - r))? * f::sqrt(a)? * f::sqrt(b)?;
    red::norm2(&[a - b, shared, third])
}

/// Whether a distance or an angle is so far from zero that it follows its ends in a straight line.
pub fn clear_of_zero(value: f64, u: f64) -> bool {
    value >= CLEAR * u
}

/// The same between two points, or two directions, that are `loose` apart from each other without their correlation. The
/// correlation is that along the line and need not hold across it, where errors make the value larger by up to about
/// `loose^2 / value`. So the less is left along the line, the farther from zero the value has to be.
pub fn follows_its_ends(value: f64, u: f64, loose: f64) -> bool {
    clear_of_zero(value, u) && SHIFT * u * value >= loose * loose
}

/// Whether a plane at this distance follows its tilt in a straight line.
pub fn tilt_is_small(distance: f64, tilt: f64, u: f64) -> bool {
    distance * tilt * tilt <= SHIFT * u
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_point_over_a_plane() {
        let foot = over([3.0, 4.0, -2.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
        assert_eq!(foot, Foot { distance: 2.0, lever: 5.0 });
        assert_eq!(between([1.0, 1.0, 1.0], [1.0, 4.0, 5.0]).unwrap(), 5.0);
    }

    #[test]
    fn angles_are_those_of_lines() {
        let (s, c) = 0.3_f64.sin_cos();
        assert!((angle([1.0, 0.0, 0.0], [c, s, 0.0]).unwrap() - 0.3).abs() < 1e-15);
        assert!((angle([1.0, 0.0, 0.0], [-c, 0.0, s]).unwrap() - 0.3).abs() < 1e-15);
        assert_eq!(angle([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap(), core::f64::consts::FRAC_PI_2);
        // Far below the square root of the precision, where an arccosine has nothing left.
        assert!((angle([1.0, 0.0, 0.0], [1.0, 1e-9, 0.0]).unwrap() / 1e-9 - 1.0).abs() < 1e-12);
    }

    #[test]
    fn errors_that_go_together_leave_little() {
        assert!((spread(3.0, 4.0, 0.0, 0.0).unwrap() - 5.0).abs() < 1e-15);
        assert!((spread(1.0, 2.0, 0.5, 0.0).unwrap() - 3.0_f64.sqrt()).abs() < 1e-15);
        assert!((spread(1.0, 2.0, -0.5, 0.0).unwrap() - 7.0_f64.sqrt()).abs() < 1e-15);
        assert!((spread(3.0, 4.0, 0.0, 12.0).unwrap() - 13.0).abs() < 1e-14);
        assert!((spread(1.0, 1.0, 1.0 - 1e-12, 0.0).unwrap() / 2e-12_f64.sqrt() - 1.0).abs() < 1e-4);
        assert!(clear_of_zero(10.0, 1.0) && !clear_of_zero(9.9, 1.0));
        assert!(follows_its_ends(10.0, 1.0, 1.0) && !follows_its_ends(100.0, 0.1, 1.1));
        assert!(tilt_is_small(1.0, 1e-4, 1e-7) && !tilt_is_small(1.0, 1e-3, 1e-6));
    }
}
