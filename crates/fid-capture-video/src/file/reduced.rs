//! A small picture of every frame, made from the frames themselves when a video is recorded. Whoever has
//! only the published file can compare its decoded pictures with them.
//!
//! The cells of the grid lie on whole colour samples, so that averages of either side cover the same
//! pixels. A cell has the mean of its brightness and of its two colours, and how far each is spread about
//! its mean, so that a fine pattern that evens out is seen too. A change that leaves both as they were
//! passes. The full comparison of `tools/video-encode` looks at every pixel, but needs the frames.
use super::planes::yuv420;
use std::io::Read;

/// Most cells in a row.
const COLUMNS: usize = 192;
/// Least side of a cell in colour samples, so 8 pixels: in less, the loss of the compression does not even
/// out.
const SIDE: usize = 4;
/// Most difference from the reference in steps of 255: of the means of brightness and of either
/// colour, and of their mean distances from these means.
/// Set before a video was measured.
pub const LIMIT: f64 = 3.;

/// Where the cells of pictures of one size lie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    width: usize,
    height: usize,
    /// Edges in colour samples, one more than there are cells.
    x: Vec<usize>,
    y: Vec<usize>,
}

/// Means of brightness and colours of a cell, and the spread of each.
type Cell = [f64; 6];

impl Grid {
    /// `None` for a picture without pixels, one too large to count, and one with an odd side: its last
    /// colour samples stand for pixels that are not there.
    pub fn new(width: usize, height: usize) -> Option<Self> {
        width.checked_mul(height)?.checked_mul(4)?;
        if width % 2 + height % 2 != 0 {
            return None;
        }
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let columns = COLUMNS.min(cw / SIDE).max(1);
        let rows = ((columns * height + width / 2).checked_div(width)?).clamp(1, (ch / SIDE).max(1));
        let edges = |n: usize, size: usize| (0..=n).map(|i| i * size / n.max(1)).collect::<Vec<_>>();
        (cw > 0 && ch > 0).then(|| Self { width, height, x: edges(columns, cw), y: edges(rows, ch) })
    }
    /// Columns and rows.
    pub fn size(&self) -> [usize; 2] {
        [self.x.len() - 1, self.y.len() - 1]
    }

    /// The mean of every cell of a plane whose rows have `width` samples of `bytes` bytes. `scale` is how
    /// many samples of the plane there are for one of colour in either direction.
    fn means(&self, plane: &[u8], [width, height]: [usize; 2], scale: usize, bytes: usize) -> Vec<Vec<f64>> {
        let [columns, rows] = self.size();
        let mut sums = vec![vec![(0u64, 0u64); columns * rows]; bytes];
        let edge = |e: &usize, end: usize| (e * scale).min(end);
        for (r, y) in self.y.windows(2).enumerate() {
            let [top, bottom] = [y.first(), y.last()].map(|e| e.map_or(0, |e| edge(e, height)));
            for line in plane.chunks(width * bytes).take(bottom).skip(top) {
                for (c, x) in self.x.windows(2).enumerate() {
                    let [left, right] = [x.first(), x.last()].map(|e| e.map_or(0, |e| edge(e, width)));
                    let Some(run) = line.get(left * bytes..right * bytes) else { continue };
                    for (k, sums) in sums.iter_mut().enumerate() {
                        if let Some((sum, n)) = sums.get_mut(r * columns + c) {
                            *sum += run.iter().skip(k).step_by(bytes).map(|v| u64::from(*v)).sum::<u64>();
                            *n += (right - left) as u64;
                        }
                    }
                }
            }
        }
        sums.into_iter().map(|s| s.into_iter().map(|(sum, n)| sum as f64 / n.max(1) as f64).collect()).collect()
    }

    /// The mean distance of the samples of a plane from the mean of their cell.
    fn spread(&self, plane: &[u8], [width, height]: [usize; 2], scale: usize, means: &[f64]) -> Vec<f64> {
        let [columns, rows] = self.size();
        let mut sums = vec![(0f64, 0u64); columns * rows];
        let edge = |e: &usize, end: usize| (e * scale).min(end);
        for (r, y) in self.y.windows(2).enumerate() {
            let [top, bottom] = [y.first(), y.last()].map(|e| e.map_or(0, |e| edge(e, height)));
            for line in plane.chunks(width).take(bottom).skip(top) {
                for (c, x) in self.x.windows(2).enumerate() {
                    let [left, right] = [x.first(), x.last()].map(|e| e.map_or(0, |e| edge(e, width)));
                    let at = r * columns + c;
                    let (Some(run), Some(mean), Some((sum, n))) =
                        (line.get(left..right), means.get(at), sums.get_mut(at))
                    else {
                        continue;
                    };
                    *sum += run.iter().map(|v| (f64::from(*v) - mean).abs()).sum::<f64>();
                    *n += run.len() as u64;
                }
            }
        }
        sums.into_iter().map(|(sum, n)| sum / n.max(1) as f64).collect()
    }

    /// The cells of a picture, as [`yuv420`] lays it out.
    fn decoded(&self, planes: &[u8]) -> Option<Vec<Cell>> {
        let (cw, ch) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let (light, colour) = planes.split_at_checked(self.width * self.height)?;
        let (cb, cr) = colour.split_at_checked(cw * ch).filter(|(_, cr)| cr.len() == cw * ch)?;
        let mut cells = vec![[0.; 6]; self.size().iter().product()];
        for (k, (plane, size, scale)) in
            [(light, [self.width, self.height], 2), (cb, [cw, ch], 1), (cr, [cw, ch], 1)].into_iter().enumerate()
        {
            let means = self.means(plane, size, scale, 1).pop()?;
            let spread = self.spread(plane, size, scale, &means);
            for ((cell, mean), spread) in cells.iter_mut().zip(means).zip(spread) {
                (cell[k], cell[k + 3]) = (mean, spread);
            }
        }
        Some(cells)
    }

    /// Columns and rows of the small picture: the colours on the left and the spreads on the right.
    pub fn small(&self) -> [usize; 2] {
        let [columns, rows] = self.size();
        [2 * columns, rows]
    }

    /// The small picture of a frame: three bytes for each cell, row by row. On the left the mean colour, on
    /// the right the spreads of brightness and of both colours in place of red, green and blue.
    pub fn reduce(&self, rgba: &[u8]) -> Option<Vec<u8>> {
        if rgba.len() != self.width * self.height * 4 {
            return None;
        }
        let means = self.means(rgba, [self.width, self.height], 2, 4);
        let [r, g, b, _] = means.as_slice() else { return None };
        let bytes = |v: [f64; 3]| v.map(|v| v.round() as u8);
        let colours: Vec<[u8; 3]> = r.iter().zip(g).zip(b).map(|((r, g), b)| bytes([*r, *g, *b])).collect();
        let cells = self.decoded(&yuv420(rgba, self.width, self.height)?)?;
        let spreads: Vec<[u8; 3]> = cells.iter().map(|[_, _, _, y, cb, cr]| bytes([*y, *cb, *cr])).collect();
        let [columns, _] = self.size();
        let rows = colours.chunks(columns).zip(spreads.chunks(columns));
        Some(rows.flat_map(|(a, b)| [a, b].concat()).flatten().collect())
    }

    /// The cells of a small picture.
    fn cells(&self, small: &[u8]) -> Option<Vec<Cell>> {
        let [columns, _] = self.size();
        let mut out = Vec::new();
        for row in small.chunks(6 * columns) {
            let (colours, spreads) = row.split_at_checked(3 * columns)?;
            for (c, spread) in colours.chunks(3).zip(spreads.chunks(3)) {
                let ([r, g, b], [sy, sb, sr]) = (c, spread) else { return None };
                // A picture of one colour, so all its samples are that colour.
                let planes = yuv420(&[*r, *g, *b, 255].repeat(4), 2, 2)?;
                let [y, _, _, _, cb, cr] = planes.as_slice() else { return None };
                out.push([*y, *cb, *cr, *sy, *sb, *sr].map(f64::from));
            }
        }
        Some(out)
    }
}

fn apart(a: &[Cell], b: &[Cell]) -> impl Iterator<Item = f64> {
    let all = a.iter().zip(b).flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs()));
    all.collect::<Vec<_>>().into_iter()
}
fn squares(a: &[Cell], b: &[Cell]) -> f64 {
    apart(a, b).map(|d| d * d).sum()
}

/// Why there is no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The pictures are not those of the reference.
    Differs(String),
    /// There were fewer pictures than frames. That is the fault of the file or of the decoder.
    Short(String),
    /// The reference does not fit the video, so nothing was compared.
    Reference(String),
}

/// Compares the pictures that a decoder writes to `pipe`, one after the other, with `reference`, the small
/// pictures of all frames in order. Returns the largest difference that was found.
pub fn compare(pipe: &mut impl Read, grid: &Grid, reference: &[u8], count: usize) -> Result<f64, Fault> {
    let bad = |why: &str| Fault::Reference(why.to_owned());
    let [columns, rows] = grid.small();
    let each = columns * rows * 3;
    if count == 0 || reference.len() != each * count {
        return Err(bad("the reference does not have one small picture for every frame"));
    }
    let known =
        reference.chunks(each).map(|s| grid.cells(s)).collect::<Option<Vec<_>>>().ok_or_else(|| bad("reference"))?;
    let (w, h) = (grid.width, grid.height);
    let mut picture = vec![0; w * h + 2 * w.div_ceil(2) * h.div_ceil(2)];
    let mut worst = 0f64;
    for (i, own) in known.iter().enumerate() {
        pipe.read_exact(&mut picture).map_err(|_| Fault::Short(format!("the video ends before frame {i}")))?;
        let got = grid.decoded(&picture).ok_or_else(|| bad("picture size"))?;
        let off = apart(&got, own).fold(0., f64::max);
        if off > LIMIT {
            return Err(Fault::Differs(format!("picture {i} is not its frame: a cell is off by {off:.1}")));
        }
        // Neighbours can be alike within the limit. The picture must be nearest to its own frame.
        let beside = [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|k| known.get(k));
        for other in beside.filter(|other| *other != own) {
            if squares(&got, other) <= squares(&got, own) {
                return Err(Fault::Differs(format!("picture {i} is nearer to the frame beside its own")));
            }
        }
        worst = worst.max(off);
    }
    match pipe.read(&mut [0]) {
        Ok(0) => Ok(worst),
        _ => Err(Fault::Differs("the video has more pictures than there are frames".into())),
    }
}
