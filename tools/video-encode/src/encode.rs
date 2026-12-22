//! AV1 by `rav1e`. The coded bytes are not promised to repeat on another computer; the record names
//! the digest of the file that was made.
use crate::{
    frames::{yuv420, Frames},
    webm::{self, Block, Track},
    Result,
};
use rav1e::prelude::*;

pub const ENCODER: &str = "rav1e";
pub const VERSION: &str = "0.8.1";
/// Of 255, smaller is better. At 60 the worst block of a real video came to 11.8 of the 12 that the check
/// allows, so the quality was raised and not the limit.
pub const QUANTIZER: usize = 36;
pub const SPEED: u8 = 6;
pub const TILES: usize = 4;

/// Encodes every frame at a constant rate, the first as the only key frame that is asked for.
pub fn encode(frames: &Frames, fps: u32) -> Result<Vec<u8>> {
    if !(1..=60).contains(&fps) {
        return Err("fps is 1 to 60".into());
    }
    let (w, h) = (frames.width as usize, frames.height as usize);
    let mut enc = EncoderConfig {
        width: w,
        height: h,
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
    let say = |e: &dyn std::fmt::Display| format!("{ENCODER}: {e}");
    let mut ctx: Context<u8> =
        Config::new().with_encoder_config(enc).with_threads(threads).new_context().map_err(|e| say(&e))?;
    let time = |i: u64| i * 1000 / u64::from(fps);
    let mut blocks = Vec::with_capacity(frames.len());
    let mut drain = |ctx: &mut Context<u8>| loop {
        match ctx.receive_packet() {
            Ok(p) => {
                // The container carries no temporal delimiters.
                let data = p.data.strip_prefix(&[0x12, 0x00]).unwrap_or(&p.data).to_vec();
                blocks.push(Block { time_ms: time(p.input_frameno), key: p.frame_type == FrameType::KEY, data });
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
    let track = Track {
        width: frames.width,
        height: frames.height,
        codec_private: ctx.container_sequence_header(),
        duration_ms: time(frames.len() as u64),
    };
    Ok(webm::write(&track, &blocks))
}
