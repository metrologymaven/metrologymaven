//! Camera-relative uploads. World vertices never pass through f32 before subtraction.
use fid_view_state::draw::{sub, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NonFiniteVertex,
    MeshTooLarge,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub origin: Point,
    pub offsets: Vec<[f32; 3]>,
}

pub fn relative(origin: Point, eye: Point) -> [f32; 3] {
    sub(origin, eye).map(|v| v as f32)
}

/// Longest contiguous runs whose bounding boxes fit a two-metre cube.
/// Keep original indices and choose the midpoint so even a two-metre face fits.
pub fn chunks(vertices: &[Point]) -> Result<Vec<Chunk>, Error> {
    if vertices.iter().flatten().any(|v| !v.is_finite()) {
        return Err(Error::NonFiniteVertex);
    }
    let mut remaining = vertices;
    let mut result = Vec::new();
    while let Some(&initial) = remaining.first() {
        let (mut lo, mut hi) = (initial, initial);
        let mut n = 0;
        for &p in remaining {
            let min: Point = std::array::from_fn(|i| lo[i].min(p[i]));
            let max: Point = std::array::from_fn(|i| hi[i].max(p[i]));
            if (0..3).any(|k| max[k] - min[k] > 2.0) {
                break;
            }
            lo = min;
            hi = max;
            n += 1;
        }
        let origin = std::array::from_fn(|i| lo[i] + (hi[i] - lo[i]) * 0.5);
        let offsets = remaining[..n].iter().map(|&p| relative(p, origin)).collect();
        result.push(Chunk { origin, offsets });
        remaining = &remaining[n..];
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_metres_and_nonfinite() {
        let cloud: Vec<_> = (0..=50).map(|i| [i as f64 / 10., 0., 0.]).collect();
        let parts = chunks(&cloud).ok().unwrap_or_default();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().flat_map(|c| &c.offsets).flatten().all(|d| d.abs() <= 1.0));
        assert_eq!(chunks(&[[0., f64::NAN, 0.]]), Err(Error::NonFiniteVertex));
    }
    #[test]
    fn seeded_round_trip() {
        let mut seed = 42u64;
        let mut sample = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 11) as f64 / (1u64 << 52) as f64) - 1.0
        };
        for _ in 0..10000 {
            let o = std::array::from_fn(|_| sample() * 1e7);
            let p = std::array::from_fn(|i| o[i] + sample());
            let d = relative(p, o);
            for i in 0..3 {
                assert!((o[i] + d[i] as f64 - p[i]).abs() <= 1.2e-7);
            }
        }
    }
}
