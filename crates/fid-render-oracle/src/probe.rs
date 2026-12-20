//! Exact Euclidean interior probes. Horizontal runs and a separable lower
//! envelope of squared distances give linear time even for large solid areas.
use fid_view_state::draw::Id;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultPixel {
    NotVisible,
    Visible { x: u32, y: u32, colour: [u8; 4] },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    SizeMismatch,
    TooManyQueries,
}

/// Squared Euclidean distance transform of a vertical run, with the nearest
/// nonmatching row just above and below the run included as zero-cost sites.
fn transform(cost: &[i64], sites: &mut Vec<(i64, i64, i64)>, mut visit: impl FnMut(usize, i64)) {
    sites.clear();
    sites.push((-1, 0, i64::MIN));
    for (i, c) in cost.iter().copied().chain([0]).enumerate() {
        let q = i as i64;
        let mut start = i64::MIN;
        while let Some(&(p, b, left)) = sites.last() {
            // First integer x such that (x-q)^2+c <= (x-p)^2+b.
            start = -((p * p + b - q * q - c).div_euclid(2 * (q - p)));
            if start > left {
                break;
            }
            sites.pop();
        }
        sites.push((q, c, start));
    }
    let mut current = 0;
    for i in 0..cost.len() {
        let x = i as i64;
        while sites.get(current + 1).is_some_and(|s| s.2 <= x) {
            current += 1;
        }
        let (p, c, _) = sites[current];
        visit(i, (x - p) * (x - p) + c);
    }
}

pub fn probe(size: [u32; 2], colour: &[[u8; 4]], ids: &[Id], queries: &[Id]) -> Result<Vec<ResultPixel>, Error> {
    if queries.len() > 100_000 {
        return Err(Error::TooManyQueries);
    }
    let [w, h] = size.map(|n| n as usize);
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) || ids.len() != w * h || colour.len() != w * h {
        return Err(Error::SizeMismatch);
    }
    let mut best: BTreeMap<Id, (i64, usize)> = queries.iter().map(|&id| (id, (0, usize::MAX))).collect();
    let mut dx = vec![0u16; ids.len()];
    for (row, dist) in ids.chunks_exact(w).zip(dx.chunks_exact_mut(w)) {
        let mut a = 0;
        while a < w {
            let mut b = a + 1;
            while b < w && row[b] == row[a] {
                b += 1;
            }
            for (i, d) in dist.iter_mut().enumerate().take(b).skip(a) {
                *d = (i + 1 - a).min(b - i) as u16;
            }
            a = b;
        }
    }
    let mut sites = Vec::new();
    let mut cost = Vec::new();
    for x in 0..w {
        let mut a = 0;
        while a < h {
            let id = ids[a * w + x];
            let mut b = a + 1;
            while b < h && ids[b * w + x] == id {
                b += 1;
            }
            if let Some(entry) = best.get_mut(&id) {
                cost.clear();
                cost.extend((a..b).map(|i| i64::from(dx[i * w + x]).pow(2)));
                transform(&cost, &mut sites, |i, d| {
                    let at = (i + a) * w + x;
                    if d > entry.0 || (d == entry.0 && at < entry.1) {
                        *entry = (d, at);
                    }
                });
            }
            a = b;
        }
    }
    Ok(queries
        .iter()
        .map(|id| match best.get(id) {
            Some(&(_, i)) if i < colour.len() => {
                ResultPixel::Visible { x: (i % w) as u32, y: (i / w) as u32, colour: colour[i] }
            }
            _ => ResultPixel::NotVisible,
        })
        .collect())
}
