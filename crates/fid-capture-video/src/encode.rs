//! RGBA frames to one self-contained AV1 segment (`VIZ.CAPTURE.VIDEO.ENCODE`).
//!
//! The colour conversion is integer arithmetic (BT.709 matrix, limited range, 4:2:0), so the
//! planes are the same for the same frame everywhere. The coded bytes are not promised to be
//! (determinism class N): a segment is evidence of what was shown and is bound by its digest.

use crate::webm::{self, Block, Track};
use rav1e::prelude::*;
use std::fmt;
use std::sync::Arc;

/// Largest segment file.
pub const MAX_SEGMENT_BYTES: u64 = 2 << 30;
/// Version of the encoder crate, pinned by the workspace lock file.
const ENCODER: &str = "rav1e 0.8.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// For live capture: fastest, no frame reordering.
    Realtime,
    /// For frames that already exist.
    Quality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeParams {
    pub width: u32,
    pub height: u32,
    pub preset: Preset,
    /// Expected frame rate; the length of the last frame and rate decisions use it.
    pub fps_hint: u32,
    /// Encoder threads; 0 takes half of the logical cores.
    pub threads: usize,
}

/// One frame and the journal's monotonic time at which it was shown.
#[derive(Debug, Clone)]
pub struct TimedFrame {
    /// Rows from the top, 4 bytes per pixel, sRGB. Alpha is ignored.
    pub rgba: Arc<[u8]>,
    pub width: u32,
    pub height: u32,
    pub mono_ns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedSegment {
    pub webm: Vec<u8>,
    pub frame_count: u32,
    pub first_mono_ns: u64,
    pub last_mono_ns: u64,
    pub encoder_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    /// The frame does not have the size given at `begin`. The segment ends at the frame before.
    FrameSizeChanged,
    EncoderFailed {
        detail: String,
    },
    TooLarge,
}
impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameSizeChanged => f.write_str("FrameSizeChanged"),
            Self::EncoderFailed { detail } => write!(f, "EncoderFailed: {detail}"),
            Self::TooLarge => f.write_str("TooLarge"),
        }
    }
}
impl std::error::Error for EncodeError {}
fn failed(e: impl fmt::Display) -> EncodeError {
    EncodeError::EncoderFailed { detail: e.to_string() }
}

/// One segment at a time. A hardware encoder can implement it later.
pub trait SegmentEncoder: Send {
    fn begin(&mut self, params: EncodeParams) -> Result<(), EncodeError>;
    fn push(&mut self, frame: &TimedFrame) -> Result<(), EncodeError>;
    fn finish(&mut self) -> Result<EncodedSegment, EncodeError>;
}

/// The Y, Cb and Cr planes of an RGBA frame, chroma at half size rounded up.
/// `None` when the buffer does not hold `width * height` pixels.
pub fn yuv420(rgba: &[u8], width: usize, height: usize) -> Option<[Vec<u8>; 3]> {
    if width == 0 || height == 0 || width.checked_mul(height)?.checked_mul(4)? != rgba.len() {
        return None;
    }
    let mut y = Vec::with_capacity(width * height);
    for p in rgba.chunks_exact(4) {
        let [r, g, b] = [p[0], p[1], p[2]].map(i32::from);
        y.push((16 + ((11966 * r + 40254 * g + 4064 * b + 32768) >> 16)) as u8);
    }
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    let mut cb = Vec::with_capacity(cw * ch);
    let mut cr = Vec::with_capacity(cw * ch);
    for j in 0..ch {
        for i in 0..cw {
            let mut sum = [0i32; 3];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                // An odd edge repeats its last row or column.
                let at = 4 * ((2 * j + dy).min(height - 1) * width + (2 * i + dx).min(width - 1));
                for (s, v) in sum.iter_mut().zip(&rgba[at..at + 3]) {
                    *s += i32::from(*v);
                }
            }
            let [r, g, b] = sum;
            cb.push((128 + ((-6596 * r - 22188 * g + 28784 * b + 131_072) >> 18)) as u8);
            cr.push((128 + ((28784 * r - 26145 * g - 2639 * b + 131_072) >> 18)) as u8);
        }
    }
    Some([y, cb, cr])
}

struct Open {
    params: EncodeParams,
    ctx: Context<u8>,
    times: Vec<u64>,
    blocks: Vec<Block>,
    bytes: u64,
}
impl Open {
    /// Takes the packets that are ready. They come in presentation order.
    fn drain(&mut self) -> Result<(), EncodeError> {
        loop {
            match self.ctx.receive_packet() {
                Ok(p) => {
                    let index = usize::try_from(p.input_frameno).map_err(failed)?;
                    let (Some(&at), Some(&start)) = (self.times.get(index), self.times.first()) else {
                        return Err(failed("packet of an unknown frame"));
                    };
                    // The container carries no temporal delimiters.
                    let data = p.data.strip_prefix(&[0x12, 0x00]).unwrap_or(&p.data).to_vec();
                    self.bytes += data.len() as u64 + 16;
                    if self.bytes > MAX_SEGMENT_BYTES {
                        return Err(EncodeError::TooLarge);
                    }
                    let key = p.frame_type == FrameType::KEY;
                    self.blocks.push(Block { time_ms: (at - start) / 1_000_000, key, data });
                }
                Err(EncoderStatus::Encoded) => {}
                Err(EncoderStatus::NeedMoreData | EncoderStatus::LimitReached) => return Ok(()),
                Err(e) => return Err(failed(e)),
            }
        }
    }
}

/// AV1 in software by `rav1e`.
#[derive(Default)]
pub struct Av1Encoder(Option<Open>);

impl Av1Encoder {
    pub fn new() -> Self {
        Self::default()
    }
}

fn identity(preset: Preset) -> String {
    let name = match preset {
        Preset::Realtime => "realtime",
        Preset::Quality => "quality",
    };
    format!("{ENCODER} {name}")
}

impl SegmentEncoder for Av1Encoder {
    fn begin(&mut self, params: EncodeParams) -> Result<(), EncodeError> {
        if self.0.is_some() {
            return Err(failed("a segment is already open"));
        }
        if params.fps_hint == 0 {
            return Err(failed("fps_hint is 0"));
        }
        let live = params.preset == Preset::Realtime;
        let mut enc = EncoderConfig {
            width: params.width as usize,
            height: params.height as usize,
            time_base: Rational::new(1, params.fps_hint.into()),
            bit_depth: 8,
            chroma_sampling: ChromaSampling::Cs420,
            pixel_range: PixelRange::Limited,
            color_description: Some(ColorDescription {
                color_primaries: ColorPrimaries::BT709,
                transfer_characteristics: TransferCharacteristics::SRGB,
                matrix_coefficients: MatrixCoefficients::BT709,
            }),
            low_latency: live,
            quantizer: if live { 100 } else { 60 },
            speed_settings: SpeedSettings::from_preset(if live { 10 } else { 6 }),
            tiles: 4,
            ..Default::default()
        };
        // No limit: only the first frame has to be a key frame, and a segment is at most 11 s.
        enc.set_key_frame_interval(0, 0);
        let threads = if params.threads == 0 {
            std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1))
        } else {
            params.threads
        };
        let ctx = Config::new().with_encoder_config(enc).with_threads(threads).new_context().map_err(failed)?;
        self.0 = Some(Open { params, ctx, times: vec![], blocks: vec![], bytes: 0 });
        Ok(())
    }

    fn push(&mut self, frame: &TimedFrame) -> Result<(), EncodeError> {
        let open = self.0.as_mut().ok_or_else(|| failed("no open segment"))?;
        if (frame.width, frame.height) != (open.params.width, open.params.height) {
            return Err(EncodeError::FrameSizeChanged);
        }
        if open.times.last().is_some_and(|&t| t >= frame.mono_ns) {
            return Err(failed("timestamps do not increase"));
        }
        let (w, h) = (frame.width as usize, frame.height as usize);
        let planes = yuv420(&frame.rgba, w, h).ok_or_else(|| failed("frame buffer size"))?;
        let mut picture = open.ctx.new_frame();
        for (plane, (data, stride)) in
            picture.planes.iter_mut().zip(planes.iter().zip([w, w.div_ceil(2), w.div_ceil(2)]))
        {
            plane.copy_from_raw_u8(data, stride, 1);
        }
        open.times.push(frame.mono_ns);
        match open.ctx.send_frame(picture) {
            Ok(()) | Err(EncoderStatus::EnoughData) => open.drain(),
            Err(e) => Err(failed(e)),
        }
    }

    fn finish(&mut self) -> Result<EncodedSegment, EncodeError> {
        let mut open = self.0.take().ok_or_else(|| failed("no open segment"))?;
        let (Some(&first), Some(&last)) = (open.times.first(), open.times.last()) else {
            return Err(failed("no frames"));
        };
        open.ctx.flush();
        open.drain()?;
        if open.blocks.len() != open.times.len() || !open.blocks.first().is_some_and(|b| b.key) {
            return Err(failed("the encoder did not return every frame"));
        }
        let track = Track {
            width: open.params.width,
            height: open.params.height,
            codec_private: open.ctx.container_sequence_header(),
            duration_ms: (last - first) / 1_000_000 + u64::from(1000 / open.params.fps_hint).max(1),
        };
        let webm = webm::write(&track, &open.blocks);
        if webm.len() as u64 > MAX_SEGMENT_BYTES {
            return Err(EncodeError::TooLarge);
        }
        Ok(EncodedSegment {
            webm,
            frame_count: u32::try_from(open.times.len()).map_err(failed)?,
            first_mono_ns: first,
            last_mono_ns: last,
            encoder_id: identity(open.params.preset),
        })
    }
}
