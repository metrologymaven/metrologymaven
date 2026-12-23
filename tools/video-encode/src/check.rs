//! Does the finished file show the frames? It is decoded by `dav1d`, a decoder by other people that
//! shares no code with the encoder, and every decoded picture is compared with its own frame.
//!
//! Nothing in the file is left unread. The container is built again from the coded pictures and must be
//! the same bytes, and every block must hold exactly one picture that is shown and nothing else, so a
//! player shows what the decoder decodes, when it should.
//!
//! The limits were set before real videos were measured with them. A whole-picture average would not
//! notice one changed digit in a legend or two colours exchanged, so small blocks of brightness and of
//! colour have limits of their own.
use crate::{
    file::{
        pictures as pictures_of,
        planes::yuv420,
        reduced::{self, Grid},
        stream,
    },
    frames::Frames,
    Result,
};
use std::{io::Read, path::Path, process::Stdio};

/// Least peak signal-to-noise ratio of any picture, over its three planes, in decibels.
pub const MIN_PSNR_DB: f64 = 40.;
/// Most mean difference of any block, in steps of 255: brightness in 8 by 8 pixels, brightness in
/// 4 by 4, and either colour plane in 4 by 4 of its samples, which are 8 by 8 pixels.
pub const MAX_BLOCKS: [f64; 3] = [12., 20., 8.];
pub const BLOCK_NAMES: [&str; 3] = ["brightness_8x8", "brightness_4x4", "colour_8x8"];

/// Why there is no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The file does not show the frames, or says something else.
    Differs(String),
    /// Fewer pictures came than there are frames, by the fault of the file or of the decoder. Never the
    /// answer of [`check`], which finds out whose fault it was.
    Short(String),
    /// The comparison could not be made: a frame or the decoder is missing, for example.
    NotRun(String),
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Differs(why) | Self::Short(why) | Self::NotRun(why)) = self;
        f.write_str(why)
    }
}
impl From<String> for Fault {
    fn from(why: String) -> Self {
        Self::NotRun(why)
    }
}
impl From<&str> for Fault {
    fn from(why: &str) -> Self {
        Self::NotRun(why.into())
    }
}
fn differs<T>(why: impl Into<String>) -> Result<T, Fault> {
    Err(Fault::Differs(why.into()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub decoder: String,
    pub min_psnr_db: f64,
    pub mean_psnr_db: f64,
    /// The worst block of each kind in [`MAX_BLOCKS`].
    pub worst: [f64; 3],
}

/// Most mean difference of any `side` by `side` block of a plane.
fn worst_block(a: &[u8], b: &[u8], width: usize, side: usize) -> f64 {
    let mut worst = 0f64;
    for (a, b) in a.chunks(width * side).zip(b.chunks(width * side)) {
        let mut sums = vec![(0u64, 0u64); width.div_ceil(side)];
        for (a, b) in a.chunks(width).zip(b.chunks(width)) {
            for ((sum, n), (p, q)) in sums.iter_mut().zip(a.chunks(side).zip(b.chunks(side))) {
                *sum += p.iter().zip(q).map(|(p, q)| u64::from(p.abs_diff(*q))).sum::<u64>();
                *n += p.len() as u64;
            }
        }
        worst = sums.iter().fold(worst, |w, (sum, n)| w.max(*sum as f64 / (*n).max(1) as f64));
    }
    worst
}

/// Difference of two pictures as [`yuv420`] lays them out: PSNR in dB, and the worst blocks.
pub fn compare(a: &[u8], b: &[u8], width: usize, height: usize) -> Option<(f64, [f64; 3])> {
    let (luma, cw) = (width.checked_mul(height)?, width.div_ceil(2));
    let chroma = cw.checked_mul(height.div_ceil(2))?;
    if luma == 0 || a.len() != b.len() || a.len() != luma + 2 * chroma {
        return None;
    }
    let square: u64 = a.iter().zip(b).map(|(x, y)| u64::from(x.abs_diff(*y)).pow(2)).sum();
    // Equal pictures count as one step in one place, so that every value is finite.
    let psnr = 10. * (255. * 255. * a.len() as f64 / square.max(1) as f64).log10();
    let ((ya, ca), (yb, cb)) = (a.split_at(luma), b.split_at(luma));
    let colour = ca.chunks(chroma).zip(cb.chunks(chroma)).map(|(a, b)| worst_block(a, b, cw, 4)).fold(0., f64::max);
    Some((psnr, [worst_block(ya, yb, width, 8), worst_block(ya, yb, width, 4), colour]))
}

/// Decodes `media` and compares it with the frames. An error says what is wrong with the file.
pub fn check(media: &[u8], frames: &Frames, fps: u32, scratch: &Path) -> Result<Measured, Fault> {
    let blocks = pictures_of(media, [frames.width, frames.height], fps, frames.len()).map_err(Fault::Differs)?;
    let folder = Scratch::new(scratch)?;
    let input = folder.0.join("video.obu");
    std::fs::write(&input, stream(&blocks)).map_err(|e| format!("{}: {e}", input.display()))?;
    decoded(&input, &folder.0.join("complaints"), frames)
}

/// A new folder that is removed again. Creating it fails if anything of that name is there, a link too.
struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new(within: &Path) -> Result<Self> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = within.join(format!("video-encode-{}-{now}", std::process::id()));
        std::fs::create_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn decoded(input: &Path, complaints: &Path, frames: &Frames) -> Result<Measured, Fault> {
    let say = |e: &dyn std::fmt::Display| format!("dav1d, which this check needs: {e}");
    let version = std::process::Command::new("dav1d").arg("--version").output().map_err(|e| say(&e))?;
    let text = [version.stdout, version.stderr].concat();
    let version = String::from_utf8_lossy(&text).split_whitespace().next().unwrap_or("?").to_owned();
    let mut child = std::process::Command::new("dav1d")
        .args(["-q", "--muxer", "yuv", "-i"])
        .arg(input)
        .args(["-o", "-"])
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(complaints).map_err(|e| say(&e))?)
        .spawn()
        .map_err(|e| say(&e))?;
    let mut pipe = child.stdout.take().ok_or("no output")?;
    let result = pictures(&mut pipe, frames, version);
    drop(pipe);
    let status = child.wait().map_err(|e| say(&e))?;
    let measured = match result {
        // Too few pictures from a decoder that failed say nothing about the file.
        Err(Fault::Short(_)) if !status.success() => return Err(Fault::NotRun(say(&status))),
        Err(Fault::Short(why)) => return differs(why),
        result => result?,
    };
    if !status.success() {
        return Err(Fault::NotRun(say(&status)));
    }
    // It ends well even when it could not decode a picture that is not shown, and a player stops there.
    let said = crate::frames::read_file(complaints)?;
    if !said.is_empty() {
        return differs(format!("dav1d says: {}", String::from_utf8_lossy(&said).trim()));
    }
    Ok(measured)
}

fn pictures(pipe: &mut impl Read, frames: &Frames, version: String) -> Result<Measured, Fault> {
    let (w, h) = (frames.width as usize, frames.height as usize);
    let size = w * h + 2 * w.div_ceil(2) * h.div_ceil(2);
    let mut out =
        Measured { decoder: format!("dav1d {version}"), min_psnr_db: f64::INFINITY, mean_psnr_db: 0., worst: [0.; 3] };
    let plane = |i: usize| yuv420(&frames.rgba(i)?, w, h).ok_or_else(|| "frame size".to_owned());
    let mut before: Option<Vec<u8>> = None;
    let mut now = plane(0)?;
    let mut got = vec![0; size];
    let grid = Grid::new(w, h).ok_or("the sides of a frame have to be even")?;
    for i in 0..frames.len() {
        pipe.read_exact(&mut got).map_err(|_| Fault::Short(format!("the video ends before frame {i}")))?;
        let next = if i + 1 < frames.len() { Some(plane(i + 1)?) } else { None };
        let (psnr, blocks) = compare(&got, &now, w, h).ok_or("frame size")?;
        if psnr < MIN_PSNR_DB || blocks.iter().zip(MAX_BLOCKS).any(|(b, max)| *b > max) {
            return differs(format!(
                "picture {i} is not its frame: {psnr:.1} dB (at least {MIN_PSNR_DB}), worst blocks {blocks:.1?} \
                 (at most {MAX_BLOCKS:?}: {BLOCK_NAMES:?})"
            ));
        }
        // The check without the frames has limits of its own. What it would refuse is not written.
        let small = grid.reduce(&frames.rgba(i)?).ok_or("frame size")?;
        if let Err(reduced::Fault::Differs(why) | reduced::Fault::Reference(why) | reduced::Fault::Short(why)) =
            reduced::compare(&mut got.as_slice(), &grid, &small, 1)
        {
            return differs(format!("frame {i}, small pictures: {why}"));
        }
        // Neighbours are alike. The picture must be nearest to its own frame, or the order is wrong.
        for other in [before.as_ref(), next.as_ref()].into_iter().flatten().filter(|o| **o != now) {
            if compare(&got, other, w, h).is_none_or(|(p, _)| p >= psnr) {
                return differs(format!("picture {i} is nearer to the frame beside its own"));
            }
        }
        out.min_psnr_db = out.min_psnr_db.min(psnr);
        out.mean_psnr_db += psnr / frames.len() as f64;
        out.worst = std::array::from_fn(|k| out.worst[k].max(blocks[k]));
        before = next.map(|n| std::mem::replace(&mut now, n));
    }
    if pipe.read(&mut got).map_err(|e| e.to_string())? != 0 {
        return differs("the video has more pictures than there are frames");
    }
    Ok(out)
}
