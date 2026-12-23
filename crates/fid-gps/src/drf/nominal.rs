//! The nominal directions of datum features that somebody states by hand, pure.
//!
//! The simulation of a datum reference frame ([`super::plane_sim`]) needs the basic relationship
//! of its datum features, which a drawing gives by its square corners and a CAD model by its
//! faces. Without a model a person states each direction in the coordinates of the measurement,
//! and reads it off a part that lies there at an angle, so it is never exactly square.
//! [`square_nominals`] takes a direction within [`SQUARE_TOL_DEG`] of parallel or perpendicular to
//! those before it as exactly that, which is the angle that a drawing implies between lines drawn
//! square. A direction further off stays as it is, and the simulation then refuses the frame.
//!
//! The stated direction is only the nominal: the datum itself still comes from the measured
//! points. D0: products and sums in the written order and `fid_num::f::sqrt`.

use fid_num::f as numf;

/// A direction this close to square is taken as square, in degrees.
pub const SQUARE_TOL_DEG: f64 = 10.0;
/// `sin` of [`SQUARE_TOL_DEG`].
const SQUARE_SIN: f64 = 0.173_648_177_666_930_35;
/// `cos` of [`SQUARE_TOL_DEG`].
const SQUARE_COS: f64 = 0.984_807_753_012_208;

type V3 = [f64; 3];

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn unit(v: V3) -> Option<V3> {
    let n = numf::sqrt(dot(v, v)).ok().filter(|n| n.is_finite() && *n > 0.0)?;
    Some(v.map(|x| x / n))
}

fn without(v: V3, a: V3) -> V3 {
    let h = dot(v, a);
    [v[0] - h * a[0], v[1] - h * a[1], v[2] - h * a[2]]
}

/// The directions as unit vectors, made square to those before them where they nearly are.
/// `None` when one has no length or is not finite.
pub fn square_nominals(directions: &[V3]) -> Option<Vec<V3>> {
    // The axes set so far, each square to the others.
    let mut axes: Vec<V3> = Vec::new();
    let mut out = Vec::with_capacity(directions.len());
    for d in directions {
        let d = unit(*d)?;
        if let Some(a) = axes.iter().find(|a| dot(d, **a).abs() >= SQUARE_COS) {
            out.push(if dot(d, *a) < 0.0 { a.map(|x| -x) } else { *a });
            continue;
        }
        if axes.iter().all(|a| dot(d, *a).abs() <= SQUARE_SIN) {
            // Twice, because the first pass leaves the rounding of its own subtraction.
            let once = unit(axes.iter().fold(d, |v, a| without(v, *a)))?;
            let square = unit(axes.iter().fold(once, |v, a| without(v, *a)))?;
            axes.push(square);
            out.push(square);
        } else {
            out.push(d);
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn nearly_square_is_square_and_oblique_stays() {
        // Read off by hand with an error of about a degree each.
        let n = square_nominals(&[[0.01, 0.0, -2.0], [0.81, -0.6, 0.02], [-0.6, -0.79, 0.0]]).unwrap();
        for (i, a) in n.iter().enumerate() {
            assert!((dot(*a, *a) - 1.0).abs() < 1e-15);
            for b in n.iter().skip(i + 1) {
                assert!(dot(*a, *b).abs() < 1e-15, "{a:?} {b:?}");
            }
        }
        assert!(n[0][2] < -0.99 && n[1][0] > 0.79 && n[2][1] < -0.78);
        // The opposite face, and one at 45 degrees.
        let n = square_nominals(&[[0.0, 0.0, 1.0], [0.0, 0.1, -1.0], [0.0, 1.0, 1.0]]).unwrap();
        assert_eq!(n[1], [0.0, 0.0, -1.0]);
        assert!((n[2][1] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-15);
        assert_eq!(square_nominals(&[[0.0; 3]]), None);
        assert_eq!(square_nominals(&[[f64::NAN, 0.0, 1.0]]), None);
    }
}
