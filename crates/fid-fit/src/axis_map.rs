//! Axes as a function of a few variables (`axis_span`, `held_cyl`): the crossings `(X1, X2)` of the two planes
//! of a `radial::Cloud`, linear in the variables or, for an axis at a given distance from another, along an arc.

use fid_num::{f, red};

use crate::contract::FitError;

/// The crossings as a function of the variables.
pub(crate) struct Map {
    /// At `v = 0`.
    pub x0: [f64; 4],
    /// Change of the crossings with each variable.
    pub a: Vec<[f64; 4]>,
    /// `Around`: the vector from the centre to the start, whose turning the one variable is, as an arc.
    pub arc: Option<[f64; 2]>,
}

impl Map {
    /// All four crossings.
    pub fn free() -> Map {
        let one = |k: usize| [0, 1, 2, 3].map(|j| if j == k { 1.0 } else { 0.0 });
        Map { x0: [0.0; 4], a: (0..4).map(one).collect(), arc: None }
    }

    /// The axes parallel to that with the crossings `x0`.
    pub fn parallel(x0: [f64; 4]) -> Map {
        Map { x0, a: vec![[1.0, 0.0, 1.0, 0.0], [0.0, 1.0, 0.0, 1.0]], arc: None }
    }

    pub fn vars(&self) -> usize {
        self.a.len()
    }

    /// The crossings and their derivatives.
    pub fn at(&self, v: &[f64]) -> Result<([f64; 4], Vec<[f64; 4]>), FitError> {
        if let (Some(c), Some(&s)) = (self.arc, v.first()) {
            let rho = red::norm2(&c)?;
            // The change itself, not as the difference of two far places.
            let (half, sin) = (f::sin(0.5 * (s / rho))?, f::sin(s / rho)?);
            let back = 2.0 * (half * half);
            let d = [-(back * c[0]) - sin * c[1], sin * c[0] - back * c[1]];
            let to = [c[0] + d[0], c[1] + d[1]];
            let t = [-to[1] / rho, to[0] / rho];
            let x = [self.x0[0] + d[0], self.x0[1] + d[1], self.x0[2] + d[0], self.x0[3] + d[1]];
            return Ok((x, vec![[t[0], t[1], t[0], t[1]]]));
        }
        let mut x = self.x0;
        for (v, a) in v.iter().zip(&self.a) {
            for (x, a) in x.iter_mut().zip(a) {
                *x += v * a;
            }
        }
        Ok((x, self.a.clone()))
    }

    /// The largest change of each crossing for a step of `h`, and of the difference of the two, without the
    /// deviation of [`Map::bend`].
    pub fn change(a: &[[f64; 4]], h: &[f64]) -> ([f64; 4], [f64; 2]) {
        let (mut c, mut t) = ([0.0; 4], [0.0; 2]);
        for (a, h) in a.iter().zip(h) {
            for (c, a) in c.iter_mut().zip(a) {
                *c += a.abs() * h;
            }
            t[0] += (a[2] - a[0]).abs() * h;
            t[1] += (a[3] - a[1]).abs() * h;
        }
        (c, t)
    }

    /// How far the crossings `x` are from the nearest ones that the variables give, in their neighbourhood.
    pub fn off(&self, x: &[f64; 4]) -> Result<f64, FitError> {
        let d = [x[0] - self.x0[0], x[1] - self.x0[1], x[2] - self.x0[2], x[3] - self.x0[3]];
        let mut v = Vec::with_capacity(self.a.len());
        for a in &self.a {
            v.push(red::dot(&d, a)? / red::sum_sq(a)?);
        }
        if let (Some(c), Some(v)) = (self.arc, v.first_mut()) {
            let to = [c[0] + d[0], c[1] + d[1]];
            *v = red::norm2(&c)? * f::atan2(c[0] * to[1] - c[1] * to[0], red::dot(&c, &to)?)?;
        }
        let (at, _) = self.at(&v)?;
        Ok(red::norm2(&[x[0] - at[0], x[1] - at[1], x[2] - at[2], x[3] - at[3]])?)
    }

    /// Largest deviation from the tangent for a step of `h`: `|c(s + d) - c(s) - d t| <= d^2 / (2 rho)`.
    pub fn bend(&self, h: &[f64]) -> Result<f64, FitError> {
        match (self.arc, h.first()) {
            (Some(c), Some(h)) => Ok(h * h / (2.0 * red::norm2(&c)?)),
            _ => Ok(0.0),
        }
    }
}
