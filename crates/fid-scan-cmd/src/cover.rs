//! Where around a place a face was measured (spec node `SCAN.CMP.CPT`, REQ-020).
//!
//! The disc of the search radius around the place, across its direction, is laid out in small cells. A
//! cell is seen when a measured point is so near that a circle of the diameter of the widest allowed gap
//! around the cell cannot be empty. So a gap of that width is always found, and one 0.9 times as wide
//! can be.
use super::*;

type V3 = [f64; 3];

/// The widest gap that still counts as measured, in spacings of the points, and never wider than this, in
/// metres [unverified: provisional]. It does not grow with the search radius: a hole at the place stays one.
const SPACINGS_WIDE: f64 = 3.5;
const WIDEST: f64 = 0.001;
/// Cells across such a gap, and most cells from the middle of the disc to its rim.
const FINE: f64 = 16.;
const MOST: f64 = 1000.;

/// The widest gap for points so far from their nearest ones.
pub(super) fn widest(spacing: f64, search_radius: f64) -> f64 {
    [SPACINGS_WIDE * spacing, WIDEST, search_radius].into_iter().fold(f64::INFINITY, |a, b| if b < a { b } else { a })
}

fn invalid() -> Error {
    Error::new("scan.cmp.invalid_parameter")
}
fn root(x: f64) -> Result<f64> {
    fid_num::f::sqrt(x).map_err(|_| invalid())
}

/// Two unit vectors across `d` and across each other.
pub(super) fn across(d: V3) -> Result<[V3; 2]> {
    // Away from the axis nearest to `d`.
    let [x, y, z] = d.map(f64::abs);
    let e: V3 = if x <= y && x <= z {
        [1., 0., 0.]
    } else if y <= z {
        [0., 1., 0.]
    } else {
        [0., 0., 1.]
    };
    let cross = |a: V3, b: V3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let a = cross(d, e);
    let len = root((a[0] * a[0] + a[1] * a[1]) + a[2] * a[2])?;
    if len < 0.5 {
        return Err(invalid());
    }
    let a = a.map(|v| v / len);
    Ok([a, cross(d, a)])
}

/// Whether a face lies over a circle: its middle, and places on it from there.
pub(super) type Lies<'a> = dyn Fn([f64; 2], &[[f64; 2]]) -> Result<bool> + 'a;

/// The middle and eight places on a circle.
pub(super) fn ring(radius: f64) -> Result<[[f64; 2]; 9]> {
    let s = root(0.5)? * radius;
    Ok([
        [0., 0.],
        [radius, 0.],
        [s, s],
        [0., radius],
        [0. - s, s],
        [0. - radius, 0.],
        [0. - s, 0. - s],
        [0., 0. - radius],
        [s, 0. - s],
    ])
}

/// The cells that were seen.
pub(super) struct Cover {
    /// The search radius and half the widest gap in cells.
    radius: f64,
    half_gap: f64,
    /// The size of a cell in metres.
    cell: f64,
    /// Cells from the middle to the end of a row.
    half: i64,
    seen: Vec<u64>,
}
impl Cover {
    pub(super) fn new(search_radius: f64, gap: f64) -> Cover {
        let radius = FINE * search_radius / gap;
        // Where the gap is tiny the cells are as fine as there is room for. Then smaller gaps are found, too.
        let radius = if radius < MOST { radius } else { MOST };
        let half_gap = 0.5 * radius * gap / search_radius;
        let half = radius.ceil() as i64;
        let cells = (2 * half + 1) * (2 * half + 1);
        Cover { radius, half_gap, cell: search_radius / radius, half, seen: vec![0; (cells / 64 + 1) as usize] }
    }
    fn at(&self, i: i64, j: i64) -> (usize, u64) {
        let k = (j + self.half) * (2 * self.half + 1) + i + self.half;
        ((k / 64) as usize, 1 << (k % 64))
    }
    fn holds(&self, i: i64, j: i64) -> bool {
        let (word, bit) = self.at(i, j);
        self.seen.get(word).is_some_and(|w| w & bit != 0)
    }
    /// A point of the face, beside the line through the place.
    pub(super) fn add(&mut self, beside: [f64; 2]) {
        let [u, v] = beside.map(|x| x / self.cell);
        // Every place of a cell is within half its diagonal of its middle, so nearer than half a gap.
        let reach = self.half_gap - std::f64::consts::FRAC_1_SQRT_2;
        if reach <= 0. {
            return;
        }
        let bound =
            |x: f64| [(x - reach).ceil() as i64, (x + reach).floor() as i64].map(|k| k.clamp(-self.half, self.half));
        let ([i0, i1], [j0, j1]) = (bound(u), bound(v));
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (x, y) = (i as f64 - u, j as f64 - v);
                if x * x + y * y <= reach * reach {
                    let (word, bit) = self.at(i, j);
                    if let Some(w) = self.seen.get_mut(word) {
                        *w |= bit;
                    }
                }
            }
        }
    }
    /// The cells within `radius`, given in cells, the middle one first.
    fn within(&self, radius: f64) -> impl Iterator<Item = (i64, i64)> {
        let half = self.half;
        let rest = (-half..=half).flat_map(move |j| (-half..=half).map(move |i| (i, j)));
        let inside = move |(i, j): &(i64, i64)| (i * i + j * j) as f64 <= radius * radius;
        std::iter::once((0, 0)).chain(rest.filter(|c| *c != (0, 0))).filter(inside)
    }
    /// Whether the place itself was measured.
    pub(super) fn middle(&self) -> bool {
        self.holds(0, 0)
    }
    /// The part of the disc that was seen.
    pub(super) fn share(&self) -> f64 {
        let (mut all, mut seen) = (0u32, 0u32);
        for (i, j) in self.within(self.radius) {
            all += 1;
            seen += u32::from(self.holds(i, j));
        }
        f64::from(seen) / f64::from(all)
    }
    /// Whether a circle as wide as a gap, wholly within the disc and wholly on the face, holds no point.
    /// `lies` says whether the face is there, from the middle of such a circle and [`ring`] of it.
    pub(super) fn gap(&self, lies: &Lies<'_>) -> Result<bool> {
        let ring = ring(self.half_gap * self.cell)?;
        for (i, j) in self.within(self.radius - self.half_gap).filter(|(i, j)| !self.holds(*i, *j)) {
            if lies([i as f64 * self.cell, j as f64 * self.cell], &ring)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GAP: f64 = 0.3;

    /// A square grid with a round hole.
    fn grid(step: f64, hole: f64, at: [f64; 2]) -> Cover {
        let mut c = Cover::new(1., GAP);
        let n = (1.2 / step) as i64;
        for (i, j) in (-n..=n).flat_map(|i| (-n..=n).map(move |j| (i, j))) {
            let p = [(i as f64 + 0.3) * step, (j as f64 + 0.4) * step];
            if (p[0] - at[0]).hypot(p[1] - at[1]) >= 0.5 * hole {
                c.add(p);
            }
        }
        c
    }
    #[test]
    fn a_gap_is_found_wherever_it_is() {
        let all = |_: [f64; 2], _: &[[f64; 2]]| Ok(true);
        assert_eq!(grid(0.05, 0., [0., 0.]).gap(&all), Ok(false));
        assert!((grid(0.05, 0., [0., 0.]).share() - 1.).abs() < 1e-12);
        for k in 0..200 {
            let (r, a) = ((1. - 0.5 * GAP) * f64::from(k) / 200., f64::from(k));
            let at = [r * a.cos(), r * a.sin()];
            assert_eq!(grid(0.02, GAP, at).gap(&all), Ok(true), "{at:?}");
            assert_eq!(grid(0.02, 0.7 * GAP, at).gap(&all), Ok(false), "{at:?}");
        }
        assert!(grid(0.02, GAP, [0., 0.]).share() > 0.9 && !grid(0.02, GAP, [0., 0.]).middle());
        // Points as far apart as this leave gaps between them.
        assert_eq!(grid(0.75 * GAP, 0., [0., 0.]).gap(&all), Ok(true));
        // Where the face ends there is nothing to see.
        let half = |c: [f64; 2], ring: &[[f64; 2]]| Ok(ring.iter().all(|r| c[0] + r[0] < 0.1));
        let mut c = Cover::new(1., GAP);
        (-60..=5)
            .flat_map(|i| (-60..=60).map(move |j| [f64::from(i) * 0.02, f64::from(j) * 0.02]))
            .for_each(|p| c.add(p));
        assert_eq!((c.gap(&half), c.gap(&all)), (Ok(false), Ok(true)));
    }
    #[test]
    fn the_widest_gap_follows_the_points_and_not_the_radius() {
        assert_eq!([0.0002, 0.001, 0.005].map(|r| widest(0.0001, r)), [0.0002, 0.00035, 0.00035]);
        assert_eq!(widest(0.0008, 0.005), 0.001);
        assert_eq!(widest(0., 0.005), 0.);
        // As fine as there is room for, and then to the safe side.
        let mut c = Cover::new(1., 0.0005);
        c.add([0., 0.]);
        assert!(!c.middle());
    }
    #[test]
    fn directions_across() {
        let mut seen = 0;
        for d in [[0., 0., 1.], [0.6, 0., -0.8], [-1., 0., 0.], [0.36, 0.48, 0.8]] {
            let Ok([a, b]) = across(d) else { continue };
            seen += 1;
            for (u, v, want) in [(a, a, 1.), (b, b, 1.), (a, b, 0.), (a, d, 0.), (b, d, 0.)] {
                let dot: f64 = (0..3).map(|k| u[k] * v[k]).sum();
                assert!((dot - want).abs() < 1e-15);
            }
        }
        assert_eq!(seen, 4);
    }
}
