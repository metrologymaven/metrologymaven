//! Where a scan ends. A point outside the area that the fixed scan covers has no counterpart in it. Its nearest
//! point is one on the border, up to the limit away, and a fit that takes the two for a pair is pulled by it.
use super::target::{dot3, OrientedCloudTarget};
use fid_geo_index::PointIndexError;

type V3 = [f64; 3];

/// Neighbours of a point that tell whether it lies on the border.
const NEAR: usize = 13;
/// How far the mean of these neighbours is from a point on the border, in distances between points. On a straight
/// border it is 1.2, on a sharp edge between two scanned faces 0.6, and inside a face 0 but for chance.
const ASIDE: f64 = 0.9;

/// A place where a scan ends.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Border {
    /// Unit direction out of the scan.
    pub(crate) out: V3,
    /// The distance between points there, in metres.
    pub(crate) spacing: f64,
}

fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|k| a[k] - b[k])
}
fn root(x: f64) -> Result<f64, PointIndexError> {
    fid_num::f::sqrt(x).map_err(|_| PointIndexError::Inconsistent)
}

impl OrientedCloudTarget {
    /// The offsets from `p` to its nearest neighbours, nearest first, and the distance of the last.
    fn around(&self, p: V3) -> Result<(Vec<V3>, f64), PointIndexError> {
        let hits = self.knn(p, NEAR + 1)?;
        let reach = root(hits.last().map_or(0., |h| h.dist2))?;
        // The first is the point itself.
        let of = |h: &fid_geo_index::Neighbour| self.place(h.index).map(|q| sub(q, p));
        Ok((hits.iter().skip(1).map(of).collect::<Option<_>>().ok_or(PointIndexError::Inconsistent)?, reach))
    }

    /// Whether the scan ends at the point with this original index: its neighbours all lie to one side.
    pub(crate) fn border(&self, entity_id: u64) -> Result<Option<Border>, PointIndexError> {
        let p = self.placed(entity_id).ok_or(PointIndexError::Inconsistent)?;
        let (near, _) = self.around(p)?;
        if near.len() < NEAR {
            return Ok(None);
        }
        let mean: V3 = std::array::from_fn(|k| near.iter().map(|q| q[k]).sum::<f64>() / NEAR as f64);
        let aside = root(dot3(&mean, &mean))?;
        if aside <= 0. {
            return Ok(None);
        }
        // How close the points are is seen at the neighbour furthest inside: around that the disc is full.
        let inside = near.iter().max_by(|a, b| dot3(a, &mean).total_cmp(&dot3(b, &mean))).copied().unwrap_or(mean);
        let (_, reach) = self.around(std::array::from_fn(|k| p[k] + inside[k]))?;
        let spacing = reach * root(std::f64::consts::PI / NEAR as f64)?;
        Ok((aside > ASIDE * spacing).then(|| Border { out: mean.map(|x| 0. - x / aside), spacing }))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::Bitmask;
    use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};

    /// A number from 0 to 1 that looks random.
    fn chance(i: u32) -> f64 {
        let x = i.wrapping_mul(0x9e37_79b9).rotate_left(13).wrapping_mul(0x85eb_ca6b);
        f64::from(x ^ (x >> 15)) / f64::from(u32::MAX)
    }

    const N: u32 = 40;
    /// Two square faces of `N` x `N` points that meet at a right angle along x = 0, the points off their grid by up
    /// to `jitter` of its width.
    fn corner(jitter: f64) -> OrientedCloudTarget {
        let mut points = Vec::new();
        for (face, i, j) in (0..2).flat_map(|f| (0..N).flat_map(move |i| (0..N).map(move |j| (f, i, j)))) {
            let k = 2 * (face * N * N + i * N + j);
            let u = f64::from(i) + 0.5 + jitter * (chance(k) - 0.5);
            let v = f64::from(j) + 0.5 + jitter * (chance(k + 1) - 0.5);
            points.push(if face == 0 { [u, v, 0.] } else { [0., v, u] });
        }
        let column = |k: usize| points.iter().map(|p: &V3| p[k]).collect::<Vec<_>>();
        let buffer = PointBuffer::new(column(0), column(1), column(2));
        let n = points.len();
        let normal = Some([vec![0.; n], vec![0.; n], vec![1.; n]]);
        let attributes = AttributeSet { normal, ..Default::default() };
        let cloud = PointCloud::new(FrameRef::from_bytes([1; 16]), buffer, attributes).unwrap();
        OrientedCloudTarget::new(&cloud, &Bitmask::filled(n as u64, true).unwrap()).unwrap()
    }

    #[test]
    fn the_border_is_found_and_the_edge_between_two_faces_is_none() {
        for jitter in [0., 0.5, 0.95] {
            let target = corner(jitter);
            let (mut rim, mut found, mut edge, mut wrong, mut inner) = (0, 0, 0, 0, 0);
            for k in 0..2 * N * N {
                let (i, j) = (k / N % N, k % N);
                let border = target.border(u64::from(k)).unwrap();
                // Away from the corners, where two of them meet.
                if i == N - 1 && (3..N - 3).contains(&j) {
                    rim += 1;
                    found += u32::from(border.is_some());
                } else if (2..N - 3).contains(&i) && (3..N - 3).contains(&j) {
                    inner += u32::from(border.is_some());
                } else if i == 0 && (3..N - 3).contains(&j) {
                    edge += 1;
                    wrong += u32::from(border.is_some());
                }
            }
            // Of points that do not lie in rows the border is ragged, and some of the last row are not at its end.
            let least = if jitter > 0. { rim / 2 } else { rim };
            assert!(rim == 68 && found >= least, "{jitter}: {found} of {rim}");
            assert!(edge == 68 && (wrong, inner) == (0, 0), "{jitter}: {wrong} on the edge, {inner} inside");
        }
    }
}
