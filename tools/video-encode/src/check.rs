//! Does the finished file show the frames? It is decoded by `dav1d`, a decoder by other people that
//! shares no code with the encoder, and every decoded picture is compared with its own frame.
//!
//! The limits were set before the first real video was measured. A whole-picture average alone would
//! not notice one changed digit in a legend, so the worst small block of every picture has a limit too.
use crate::{
    frames::{yuv420, Frames},
    webm, Result,
};
use std::{io::Read, path::Path, process::Stdio};

/// Least peak signal-to-noise ratio of any picture, over its three planes, in decibels.
pub const MIN_PSNR_DB: f64 = 40.;
/// Most mean difference of any 8 by 8 block of brightness, in steps of 255.
pub const MAX_BLOCK: f64 = 12.;
const BLOCK: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub decoder: String,
    pub min_psnr_db: f64,
    pub mean_psnr_db: f64,
    pub worst_block: f64,
    /// Frame with the worst block, from 0.
    pub worst_frame: usize,
}

/// Difference of two pictures: (PSNR in dB, worst mean block difference in brightness).
pub fn compare(a: &[u8], b: &[u8], width: usize, height: usize) -> Option<(f64, f64)> {
    if a.len() != b.len() || a.len() < width * height || a.is_empty() {
        return None;
    }
    let square: u64 = a.iter().zip(b).map(|(x, y)| u64::from(x.abs_diff(*y)).pow(2)).sum();
    // Equal pictures count as one step in one place, so that every value is finite.
    let psnr = 10. * (255. * 255. * a.len() as f64 / square.max(1) as f64).log10();
    let mut worst = 0f64;
    for y in (0..height).step_by(BLOCK) {
        for x in (0..width).step_by(BLOCK) {
            let (right, below) = ((x + BLOCK).min(width), (y + BLOCK).min(height));
            let sum: u64 = (y..below)
                .map(|row| {
                    let span = row * width + x..row * width + right;
                    a[span.clone()].iter().zip(&b[span]).map(|(p, q)| u64::from(p.abs_diff(*q))).sum::<u64>()
                })
                .sum();
            worst = worst.max(sum as f64 / ((right - x) * (below - y)) as f64);
        }
    }
    Some((psnr, worst))
}

/// Decodes `media` and compares it with the frames. An error says what is wrong with the file.
pub fn check(media: &[u8], frames: &Frames, fps: u32, scratch: &Path) -> Result<Measured> {
    let file = webm::read(media)?;
    if (file.width, file.height) != (frames.width, frames.height) {
        return Err("the video has another size than the frames".into());
    }
    let times = (0..frames.len() as u64).map(|i| i * 1000 / u64::from(fps));
    if !file.blocks.iter().map(|b| b.time_ms).eq(times) {
        return Err("the video does not have one picture for every frame at its time".into());
    }
    // The coded stream alone, each picture behind a delimiter, as the decoder reads it.
    let mut stream = Vec::with_capacity(media.len());
    for b in &file.blocks {
        stream.extend([0x12, 0x00]);
        stream.extend(&b.data);
    }
    let input = scratch.join(format!("video-encode-{}.obu", std::process::id()));
    std::fs::write(&input, stream).map_err(|e| format!("{}: {e}", input.display()))?;
    let out = decoded(&input, frames);
    let _ = std::fs::remove_file(&input);
    out
}

fn decoded(input: &Path, frames: &Frames) -> Result<Measured> {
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
        return Err(say(&status));
    }
    Ok(measured)
}

fn pictures(pipe: &mut impl Read, frames: &Frames, version: String) -> Result<Measured> {
    let (w, h) = (frames.width as usize, frames.height as usize);
    let size = w * h + 2 * w.div_ceil(2) * h.div_ceil(2);
    let mut out = Measured {
        decoder: format!("dav1d {version}"),
        min_psnr_db: f64::INFINITY,
        mean_psnr_db: 0.,
        worst_block: 0.,
        worst_frame: 0,
    };
    let plane = |i: usize| yuv420(&frames.rgba(i)?, w, h).ok_or_else(|| "frame size".to_owned());
    let mut before: Option<Vec<u8>> = None;
    let mut now = plane(0)?;
    let mut got = vec![0; size];
    for i in 0..frames.len() {
        pipe.read_exact(&mut got).map_err(|_| format!("the video ends before frame {i}"))?;
        let next = if i + 1 < frames.len() { Some(plane(i + 1)?) } else { None };
        let (psnr, block) = compare(&got, &now, w, h).ok_or("frame size")?;
        if psnr < MIN_PSNR_DB || block > MAX_BLOCK {
            return Err(format!(
                "picture {i} is not its frame: {psnr:.1} dB (at least {MIN_PSNR_DB}), \
                 worst block {block:.1} (at most {MAX_BLOCK})"
            ));
        }
        // Neighbours are alike. The picture must be nearest to its own frame, or the order is wrong.
        for other in [before.as_ref(), next.as_ref()].into_iter().flatten().filter(|o| **o != now) {
            if compare(&got, other, w, h).is_none_or(|(p, _)| p >= psnr) {
                return Err(format!("picture {i} is nearer to the frame beside its own"));
            }
        }
        out.min_psnr_db = out.min_psnr_db.min(psnr);
        out.mean_psnr_db += psnr / frames.len() as f64;
        if block > out.worst_block {
            (out.worst_block, out.worst_frame) = (block, i);
        }
        before = next.map(|n| std::mem::replace(&mut now, n));
    }
    if pipe.read(&mut got).map_err(|e| e.to_string())? != 0 {
        return Err("the video has more pictures than there are frames".into());
    }
    Ok(out)
}
