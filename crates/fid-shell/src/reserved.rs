//! Reserved window composition, after every panel and before presentation.
use crate::dock::host::WindowId;

/// A host provides a device pixel scale and an opaque, packed RGBA8 blit.
/// Return false for a lost device or if the image cannot be shown in full.
pub trait WindowTarget {
    fn scale_percent(&self, window: WindowId) -> u32;
    fn blit(&mut self, window: WindowId, x: u32, y: u32, width: u32, height: u32, rgba: &[u8]) -> bool;
    fn fallback(&mut self, window: WindowId, label: &'static str);
}
pub trait ReservedLayer {
    fn draw(&self, window: WindowId, mono_ns: u64, target: &mut impl WindowTarget);
}
