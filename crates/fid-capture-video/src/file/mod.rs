//! Finished video files that were encoded outside the product (D-073): what such a file must look like,
//! and whether its pictures are the frames that the software drew. Used by `tools/video-encode`, which
//! makes them, and by `fid-outreach`, which checks them before they are published.
//!
//! - [`webm`], [`obu`]: the container and the units in it, as the tool writes them and nothing else.
//! - [`pictures`]: the coded pictures of a file after every other byte of it was found to be as expected.
//! - [`planes`]: from RGBA to the planes that are coded.
//! - [`reduced`]: a small picture of every frame, to compare with where the frames are not at hand.
//!
//! Decoding is left to `dav1d`, a program by other people. Nothing here starts it.
pub mod obu;
pub mod planes;
pub mod reduced;
pub mod webm;

use obu::unit;
use webm::{Block, Track};

/// The AV1 configuration record of the track: main profile, no level, 8 bits, 4:2:0.
const CODEC_PRIVATE: [u8; 4] = [0x81, 0x1F, 0x0C, 0x00];

/// When a picture is shown, in milliseconds.
pub fn time_ms(i: u64, fps: u32) -> u64 {
    i * 1000 / u64::from(fps.max(1))
}

/// What the head of the file says of `count` pictures.
pub fn track(width: u32, height: u32, fps: u32, count: usize) -> Track {
    Track { width, height, codec_private: CODEC_PRIVATE.to_vec(), duration_ms: time_ms(count as u64, fps) }
}

/// Whether a block holds one temporal unit as the tool writes it: coded pictures only, each with its
/// size, and exactly one picture that is shown. The first block, and each other that is marked as a key
/// frame, begins with `header`. A sequence header anywhere else, or another one, is refused: a player
/// takes the colours from it, and the decoder hands out the numbers without them.
fn one_picture(block: &Block, first: bool, header: &[u8]) -> bool {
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
    // Whether tiles may follow: those of the frame header just before them.
    let mut tiles = false;
    while !data.is_empty() {
        let Some((kind, unit, body)) = unit(data) else { return false };
        let behind = std::mem::replace(&mut tiles, matches!(kind, 3 | 4));
        match kind {
            // Frame header, or a frame with its tiles. The first bits say whether a picture that is
            // already decoded is shown, else the type in two bits and whether this one is shown.
            3 | 6 => match unit.get(body) {
                Some(b) => {
                    if obu::shown_as_coded(unit.get(body..).unwrap_or_default()) != Some(true) {
                        return false;
                    }
                    shown += usize::from(b & 0x80 != 0 || b & 0x10 != 0);
                    key |= b & 0xE0 == 0;
                }
                None => return false,
            },
            // Tiles of the frame header before them.
            4 if behind => {}
            _ => return false,
        }
        data = data.get(unit.len()..).unwrap_or_default();
    }
    // A player jumps to marked pictures, and only a key frame can be shown without those before it.
    shown == 1 && key == block.key
}

/// The coded pictures of a file that has one for each of `count` frames at its time, and nothing else.
/// An error says what is wrong with the file.
pub fn pictures(media: &[u8], [width, height]: [u32; 2], fps: u32, count: usize) -> Result<Vec<Block>, String> {
    let blocks = webm::read(media)?;
    if !blocks.iter().map(|b| b.time_ms).eq((0..count as u64).map(|i| time_ms(i, fps))) {
        return Err("the video does not have one picture for every frame at its time".into());
    }
    if webm::write(&track(width, height, fps, count), &blocks) != media {
        return Err("the video file says something else, or holds more, than the tool writes".into());
    }
    let header = obu::sequence_header(width, height);
    if let Some((i, _)) = blocks.iter().enumerate().find(|(i, b)| !one_picture(b, *i == 0, &header)) {
        return Err(format!("block {i} is not one picture and nothing else"));
    }
    Ok(blocks)
}

/// The coded stream alone, each picture behind a delimiter, as `dav1d` reads it from a file `*.obu`.
pub fn stream(blocks: &[Block]) -> Vec<u8> {
    blocks.iter().flat_map(|b| [&[0x12, 0x00], b.data.as_slice()].concat()).collect()
}
