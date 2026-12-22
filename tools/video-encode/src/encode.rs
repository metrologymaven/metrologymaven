//! AV1 by `rav1e`. The coded bytes are not promised to repeat on another computer; the record names
//! the digest of the file that was made.
use crate::{
    frames::{yuv420, Frames},
    obu::unit,
    webm::{self, Block, Track},
    Result,
};
use rav1e::prelude::*;

pub const ENCODER: &str = "rav1e";
pub const VERSION: &str = "0.8.1";
/// Of 255, smaller is better. When the limits of the check were not met, this was lowered and the
/// limits were not raised.
pub const QUANTIZER: usize = 16;
pub const SPEED: u8 = 6;
pub const TILES: usize = 4;

fn context(width: u32, height: u32, fps: u32) -> Result<Context<u8>> {
    if !(1..=60).contains(&fps) {
        return Err("fps is 1 to 60".into());
    }
    let mut enc = EncoderConfig {
        width: width as usize,
        height: height as usize,
        time_base: Rational::new(1, fps.into()),
        bit_depth: 8,
        chroma_sampling: ChromaSampling::Cs420,
        pixel_range: PixelRange::Limited,
        color_description: Some(ColorDescription {
            color_primaries: ColorPrimaries::BT709,
            transfer_characteristics: TransferCharacteristics::SRGB,
            matrix_coefficients: MatrixCoefficients::BT709,
        }),
        quantizer: QUANTIZER,
        speed_settings: SpeedSettings::from_preset(SPEED),
        tiles: TILES,
        ..Default::default()
    };
    enc.set_key_frame_interval(0, 0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    Config::new().with_encoder_config(enc).with_threads(threads).new_context().map_err(|e| format!("{ENCODER}: {e}"))
}

/// When a picture is shown, in milliseconds.
pub fn time_ms(i: u64, fps: u32) -> u64 {
    i * 1000 / u64::from(fps)
}

/// What the head of the file says of `count` pictures. The check builds it again and compares.
pub fn track(width: u32, height: u32, fps: u32, count: usize) -> Result<Track> {
    let codec_private = context(width, height, fps)?.container_sequence_header();
    Ok(Track { width, height, codec_private, duration_ms: time_ms(count as u64, fps) })
}

/// The sequence header that this encoder writes for such a video, with its size. It says how a player
/// turns the numbers into colours, and it depends on the settings only. So a grey picture yields it.
pub fn sequence_header(width: u32, height: u32, fps: u32) -> Result<Vec<u8>> {
    let mut ctx = context(width, height, fps)?;
    let say = |e: EncoderStatus| format!("{ENCODER}: {e}");
    let mut picture = ctx.new_frame();
    for plane in picture.planes.iter_mut() {
        plane.data_origin_mut().fill(128);
    }
    ctx.send_frame(picture).map_err(say)?;
    ctx.flush();
    let packet = loop {
        match ctx.receive_packet() {
            Err(EncoderStatus::Encoded) => {}
            other => break other.map_err(say)?,
        }
    };
    let data = packet.data.strip_prefix(&[0x12, 0x00]).unwrap_or(&packet.data);
    let (kind, header, _) = unit(data).ok_or("sequence header")?;
    if kind != 1 {
        return Err("the encoder did not start with a sequence header".into());
    }
    Ok(header.to_vec())
}

/// Encodes every frame at a constant rate, the first as the only key frame that is asked for.
pub fn encode(frames: &Frames, fps: u32) -> Result<Vec<u8>> {
    let mut ctx = context(frames.width, frames.height, fps)?;
    let (w, h) = (frames.width as usize, frames.height as usize);
    let say = |e: &dyn std::fmt::Display| format!("{ENCODER}: {e}");
    let mut blocks = Vec::with_capacity(frames.len());
    let mut drain = |ctx: &mut Context<u8>| loop {
        match ctx.receive_packet() {
            Ok(p) => {
                // The container carries no temporal delimiters.
                let data = p.data.strip_prefix(&[0x12, 0x00]).unwrap_or(&p.data).to_vec();
                blocks.push(Block {
                    time_ms: time_ms(p.input_frameno, fps),
                    key: p.frame_type == FrameType::KEY,
                    data,
                });
            }
            Err(EncoderStatus::Encoded) => {}
            Err(EncoderStatus::NeedMoreData | EncoderStatus::LimitReached) => return Ok(()),
            Err(e) => return Err(format!("{ENCODER}: {e}")),
        }
    };
    let (luma, cw) = (w * h, w.div_ceil(2));
    for i in 0..frames.len() {
        let planes = yuv420(&frames.rgba(i)?, w, h).ok_or("frame size")?;
        let (y, c) = planes.split_at(luma);
        let (cb, cr) = c.split_at(c.len() / 2);
        let mut picture = ctx.new_frame();
        for (plane, (data, stride)) in picture.planes.iter_mut().zip([(y, w), (cb, cw), (cr, cw)]) {
            plane.copy_from_raw_u8(data, stride, 1);
        }
        match ctx.send_frame(picture) {
            Ok(()) | Err(EncoderStatus::EnoughData) => drain(&mut ctx)?,
            Err(e) => return Err(say(&e)),
        }
    }
    ctx.flush();
    drain(&mut ctx)?;
    if blocks.len() != frames.len() || !blocks.first().is_some_and(|b| b.key) {
        return Err("the encoder did not return every frame".into());
    }
    let track = track(frames.width, frames.height, fps, frames.len())?;
    Ok(webm::write(&track, &blocks))
}
