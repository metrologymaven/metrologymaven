//! Points that lie together. Points without a judgement can sit exactly where a part has its defect, so
//! an answer names the places where they are and how large these are, not only how many there are.

use std::collections::BTreeMap;

type V3 = [f64; 3];

/// Points that lie together: from each of them another one, or a cell next to it that holds one, is within reach.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// How many points.
    pub count: u64,
    /// The lowest of their indices.
    pub first: u64,
    /// Their box.
    pub lo: V3,
    /// Its other corner.
    pub hi: V3,
}

impl Place {
    /// The middle of the box.
    pub fn centre(&self) -> V3 {
        core::array::from_fn(|k| 0.5 * self.lo[k] + 0.5 * self.hi[k])
    }

    /// The longest side of the box.
    pub fn size(&self) -> f64 {
        (0..3).map(|k| self.hi[k] - self.lo[k]).fold(0.0, |m, x| if x > m { x } else { m })
    }

    fn join(&mut self, o: &Place) {
        self.count = self.count.saturating_add(o.count);
        self.first = self.first.min(o.first);
        for k in 0..3 {
            self.lo[k] = if o.lo[k] < self.lo[k] { o.lo[k] } else { self.lo[k] };
            self.hi[k] = if o.hi[k] > self.hi[k] { o.hi[k] } else { self.hi[k] };
        }
    }
}

fn root(of: &mut [usize], mut i: usize) -> usize {
    while let Some(&up) = of.get(i).filter(|&&up| up != i) {
        let next = of.get(up).copied().unwrap_or(up);
        if let Some(slot) = of.get_mut(i) {
            *slot = next;
        }
        i = up;
    }
    i
}

/// The places of `points`, the largest count first and then the lowest index. Space is divided into cubes of the
/// side `reach` (metres, above zero); points in the same cube or in cubes that touch are one place. So
/// points nearer than `reach` always are, and points farther apart than `2 sqrt(3) reach` only by others
/// between them.
pub fn places(points: impl IntoIterator<Item = (u64, V3)>, reach: f64) -> Vec<Place> {
    let mut cells: BTreeMap<[i64; 3], Place> = BTreeMap::new();
    for (i, p) in points {
        let one = Place { count: 1, first: i, lo: p, hi: p };
        cells.entry(p.map(|x| (x / reach).floor() as i64)).and_modify(|c| c.join(&one)).or_insert(one);
    }
    let keys: BTreeMap<[i64; 3], usize> = cells.keys().copied().zip(0..).collect();
    let mut of: Vec<usize> = (0..keys.len()).collect();
    for (key, &i) in &keys {
        for n in 0..27 {
            let d = [n % 3 - 1, n / 3 % 3 - 1, n / 9 - 1];
            let next = core::array::from_fn(|k| key[k].saturating_add(d[k]));
            if let Some(&j) = keys.get(&next) {
                let (a, b) = (root(&mut of, i), root(&mut of, j));
                if let Some(slot) = of.get_mut(a.max(b)) {
                    *slot = a.min(b);
                }
            }
        }
    }
    let mut out: BTreeMap<usize, Place> = BTreeMap::new();
    for (i, cell) in cells.into_values().enumerate() {
        let r = root(&mut of, i);
        out.entry(r).and_modify(|p| p.join(&cell)).or_insert(cell);
    }
    let mut out: Vec<Place> = out.into_values().collect();
    out.sort_unstable_by_key(|p| (core::cmp::Reverse(p.count), p.first));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_that_lie_together_are_one_place() {
        // A line of points 0.9 apart, two that touch across zero, and one alone.
        let mut points: Vec<(u64, V3)> = (0..10).map(|k| (20 + k, [10.0 + 0.9 * k as f64, 5.0, 5.0])).collect();
        points.extend([(3, [-0.01, 0.0, 0.0]), (7, [0.01, 0.0, 0.0]), (1, [0.0, 90.0, 0.0])]);
        let got = places(points, 1.0);
        let seen: Vec<_> = got.iter().map(|p| (p.count, p.first)).collect();
        assert_eq!(seen, [(10, 20), (2, 3), (1, 1)]);
        assert!((got[0].size() - 8.1).abs() < 1e-12 && (got[0].centre()[0] - 14.05).abs() < 1e-12);
        assert_eq!((got[1].lo, got[1].hi), ([-0.01, 0.0, 0.0], [0.01, 0.0, 0.0]));
        assert!(places([], 1.0).is_empty());
    }
}
