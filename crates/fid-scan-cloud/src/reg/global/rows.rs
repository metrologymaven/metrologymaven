//! Streaming Householder QR. A block's upper triangle and the matching
//! slice of Q^T b preserve its minimiser when the next block is appended.
use super::*;
use fid_num::la::{lstsq, qr, Mat};

pub(super) struct Rows {
    width: usize,
    flat: Vec<f64>,
    rhs: Vec<f64>,
    gauge: Gauge,
}
impl Rows {
    pub(super) fn new(n: usize, gauge: Gauge) -> Result<Self> {
        let width = (n - 1) * 6;
        if width >= 4096 {
            return Err(Error::Invalid);
        }
        Ok(Self { width, gauge, flat: Vec::new(), rhs: Vec::new() })
    }
    pub(super) fn add(&mut self, src: usize, tgt: usize, w: V3, n: V3, r: f64) -> Result<()> {
        if self.rhs.len() == 4096 {
            let a = Mat::new(4096, self.width, std::mem::take(&mut self.flat)).map_err(numeric)?;
            let qr = qr(&a, 1e-13).map_err(numeric)?;
            self.rhs = qr.apply_qt(&self.rhs).map_err(numeric)?;
            self.rhs.truncate(self.width);
            let upper = qr.r().map_err(numeric)?;
            for i in 0..self.width {
                for j in 0..self.width {
                    self.flat.push(upper.get(i, j).map_err(numeric)?);
                }
            }
        }
        let jac = [n[0], n[1], n[2], w[1] * n[2] - w[2] * n[1], w[2] * n[0] - w[0] * n[2], w[0] * n[1] - w[1] * n[0]];
        let off = self.flat.len();
        self.flat.resize(off + self.width, 0.);
        let row = &mut self.flat[off..];
        // The point-to-plane foot differs from w by a multiple of n. Thus
        // foot x n = w x n, retaining exact opposite blocks for the common gauge.
        for (scan, sign) in [(src, 1.), (tgt, -1.)] {
            let col = match self.gauge {
                Gauge::Fixed(f) if f == scan => continue,
                Gauge::Fixed(f) if scan > f => scan - 1,
                Gauge::GroupFrame if scan * 6 == self.width => {
                    for block in row.as_chunks_mut::<6>().0 {
                        for i in 0..6 {
                            block[i] -= sign * jac[i];
                        }
                    }
                    continue;
                }
                _ => scan,
            };
            for i in 0..6 {
                row[col * 6 + i] += sign * jac[i];
            }
        }
        self.rhs.push(-r);
        Ok(())
    }
    pub(super) fn solve(self) -> Result<Vec<[f64; 6]>> {
        let a = Mat::new(self.rhs.len(), self.width, self.flat).map_err(numeric)?;
        let sol = lstsq(&a, &self.rhs, 1e-13).map_err(numeric)?;
        let mut steps = sol.x.as_chunks::<6>().0.iter().map(|s| std::array::from_fn(|i| s[i])).collect::<Vec<_>>();
        match self.gauge {
            Gauge::Fixed(i) => steps.insert(i, [0.; 6]),
            Gauge::GroupFrame => steps.push(std::array::from_fn(|i| -steps.iter().map(|s| s[i]).sum::<f64>())),
        }
        Ok(steps)
    }
}
