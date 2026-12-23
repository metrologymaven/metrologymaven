//! Ray against triangle, the exact-side companion of the conservative [`crate::PrimitiveBvh::ray`].
//!
//! The triangle is sheared so that the ray is the z axis, and the signs of its three edge functions
//! decide (after the watertight test of Woop, Benthin and Wald [unverified citation detail]). Two
//! triangles sharing an edge evaluate the same products there, so a ray through an edge or a corner
//! cannot slip between them. The border counts as part of the triangle. Binary64, no FMA.

/// The shear of one ray direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayShear {
    axes: [usize; 3],
    k: [f64; 3],
}

impl RayShear {
    /// `None` for a direction that is zero or not finite.
    pub fn new(d: [f64; 3]) -> Option<RayShear> {
        let mut z = 0;
        for i in 1..3 {
            if d[i].abs() > d[z].abs() {
                z = i;
            }
        }
        if d[z] == 0.0 || !d.iter().all(|v| v.is_finite()) {
            return None;
        }
        let (x, y) = ((z + 1) % 3, (z + 2) % 3);
        Some(RayShear { axes: [x, y, z], k: [d[x] / d[z], d[y] / d[z], 1.0 / d[z]] })
    }

    /// The parameter `t` of the point `o + t d` where the line of the ray meets the triangle, of
    /// either sign; `None` when it misses or lies in the plane of the triangle.
    pub fn hit(&self, o: [f64; 3], corners: [[f64; 3]; 3]) -> Option<f64> {
        let [x, y, z] = self.axes;
        let q = corners.map(|c| {
            let v = [c[0] - o[0], c[1] - o[1], c[2] - o[2]];
            [v[x] - self.k[0] * v[z], v[y] - self.k[1] * v[z], self.k[2] * v[z]]
        });
        let edge = |a: &[f64; 3], b: &[f64; 3]| a[0] * b[1] - a[1] * b[0];
        let w = [edge(&q[1], &q[2]), edge(&q[2], &q[0]), edge(&q[0], &q[1])];
        if w.iter().any(|v| *v < 0.0) && w.iter().any(|v| *v > 0.0) {
            return None;
        }
        let det = (w[0] + w[1]) + w[2];
        if det == 0.0 {
            return None;
        }
        let t = ((w[0] * q[0][2] + w[1] * q[1][2]) + w[2] * q[2][2]) / det;
        t.is_finite().then_some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_borders_and_misses() {
        let t = [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]];
        let z = RayShear::new([0.0, 0.0, 2.0]);
        let at = |x, y| z.and_then(|s| s.hit([x, y, 0.0], t));
        assert_eq!(at(0.25, 0.25), Some(0.5));
        assert_eq!(at(0.0, 0.0), Some(0.5));
        assert_eq!(at(0.5, 0.5), Some(0.5));
        assert_eq!(at(0.6, 0.6), None);
        assert_eq!(z.and_then(|s| s.hit([0.25, 0.25, 3.0], t)), Some(-1.0));
        assert_eq!(RayShear::new([1.0, 0.0, 0.0]).and_then(|s| s.hit([-1.0, 0.25, 1.0], t)), None);
        assert_eq!(RayShear::new([0.0; 3]), None);
        assert_eq!(RayShear::new([f64::NAN, 0.0, 1.0]), None);
    }
}
