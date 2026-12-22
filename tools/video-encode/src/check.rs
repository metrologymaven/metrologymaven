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
    encode::{sequence_header, time_ms, track},
    frames::{yuv420, Frames},
    obu::unit,
    webm, Result,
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
    /// The comparison could not be made: a frame or the decoder is missing, for example.
    NotRun(String),
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Differs(why) | Self::NotRun(why)) = self;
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

/// Whether a block holds one temporal unit as this tool writes it: coded pictures only, each with its
/// size, and exactly one picture that is shown. The first block, and each other that is marked as a key
/// frame, begins with `header`. A sequence header anywhere else, or another one, is refused: a player
/// takes the colours from it, and the decoder of this check hands out the numbers without them.
fn one_picture(block: &webm::Block, first: bool, header: &[u8]) -> bool {
    if first && !block.key {
        return false;
    }
    let mut data = block.data.as_slice();
    if block.key {
        match data.strip_prefix(header) {
            Some(rest) => data = rest,
            None => return false,
        }
    }
    let (mut shown, mut key) = (0, false);
    while !data.is_empty() {
        let Some((kind, unit, body)) = unit(data) else { return false };
        match kind {
            // Frame header, or a frame with its tiles. The first bits say whether a picture that is
            // already decoded is shown, else the type in two bits and whether this one is shown.
            3 | 6 => match unit.get(body) {
                Some(b) => {
                    shown += usize::from(b & 0x80 != 0 || b & 0x10 != 0);
                    key |= b & 0xE0 == 0;
                }
                None => return false,
            },
            // Tiles of the frame header before them.
            4 => {}
            _ => return false,
        }
        data = data.get(unit.len()..).unwrap_or_default();
    }
    // A player jumps to marked pictures, and only a key frame can be shown without those before it.
    shown == 1 && key == block.key
}

/// Decodes `media` and compares it with the frames. An error says what is wrong with the file.
pub fn check(media: &[u8], frames: &Frames, fps: u32, scratch: &Path) -> Result<Measured, Fault> {
    let blocks = webm::read(media).map_err(Fault::Differs)?;
    let times = (0..frames.len() as u64).map(|i| time_ms(i, fps));
    if !blocks.iter().map(|b| b.time_ms).eq(times) {
        return differs("the video does not have one picture for every frame at its time");
    }
    let track = track(frames.width, frames.height, fps, frames.len())?;
    if webm::write(&track, &blocks) != media {
        return differs("the video file says something else, or holds more, than this tool writes");
    }
    let header = sequence_header(frames.width, frames.height, fps)?;
    if let Some((i, _)) = blocks.iter().enumerate().find(|(i, b)| !one_picture(b, *i == 0, &header)) {
        return differs(format!("block {i} is not one picture and nothing else"));
    }
    // The coded stream alone, each picture behind a delimiter, as the decoder reads it.
    let mut stream = Vec::with_capacity(media.len());
    for b in &blocks {
        stream.extend([0x12, 0x00]);
        stream.extend(&b.data);
    }
    let folder = Scratch::new(scratch)?;
    let input = folder.0.join("video.obu");
    std::fs::write(&input, stream).map_err(|e| format!("{}: {e}", input.display()))?;
    decoded(&input, frames)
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

fn decoded(input: &Path, frames: &Frames) -> Result<Measured, Fault> {
    let say = |e: &dyn std::fmt::Display| format!("dav1d, which this check needs: {e}");
    let version = std::process::Command::new("dav1d").arg("--version").output().map_err(|e| say(&e))?;
    let text = [version.stdout, version.stderr].concat();
    let version = String::from_utf8_lossy(&text).split_whitespace().next().unwrap_or("?").to_owned();
    let mut child = std::process::Command::new("dav1d")
        .args(["-q", "--muxer", "yuv", "-i"])
        .arg(input)
        .args(["-o", "-"])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| say(&e))?;
    let mut pipe = child.stdout.take().ok_or("no output")?;
    let result = pictures(&mut pipe, frames, version);
    drop(pipe);
    let status = child.wait().map_err(|e| say(&e))?;
    let measured = result?;
    if !status.success() {
        return differs(say(&status));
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
    for i in 0..frames.len() {
        pipe.read_exact(&mut got).map_err(|_| Fault::Differs(format!("the video ends before frame {i}")))?;
        let next = if i + 1 < frames.len() { Some(plane(i + 1)?) } else { None };
        let (psnr, blocks) = compare(&got, &now, w, h).ok_or("frame size")?;
        if psnr < MIN_PSNR_DB || blocks.iter().zip(MAX_BLOCKS).any(|(b, max)| *b > max) {
            return differs(format!(
                "picture {i} is not its frame: {psnr:.1} dB (at least {MIN_PSNR_DB}), worst blocks {blocks:.1?} \
                 (at most {MAX_BLOCKS:?}: {BLOCK_NAMES:?})"
            ));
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
