//! What a video encoder takes and gives (`VIZ.CAPTURE.VIDEO.ENCODE`). There is none in this
//! workspace: which one may be linked is an open decision (D-073). A host hands one in.

use std::fmt;
use std::sync::Arc;

/// Largest segment file.
pub const MAX_SEGMENT_BYTES: u64 = 2 << 30;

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

/// One segment at a time. A hardware encoder can implement it later.
pub trait SegmentEncoder: Send {
    fn begin(&mut self, params: EncodeParams) -> Result<(), EncodeError>;
    fn push(&mut self, frame: &TimedFrame) -> Result<(), EncodeError>;
    fn finish(&mut self) -> Result<EncodedSegment, EncodeError>;
}
impl<T: SegmentEncoder + ?Sized> SegmentEncoder for Box<T> {
    fn begin(&mut self, params: EncodeParams) -> Result<(), EncodeError> {
        (**self).begin(params)
    }
    fn push(&mut self, frame: &TimedFrame) -> Result<(), EncodeError> {
        (**self).push(frame)
    }
    fn finish(&mut self) -> Result<EncodedSegment, EncodeError> {
        (**self).finish()
    }
}
