//! VIZ.CAPTURE.REC.INDIC. The compositor owns the recording notice, never a panel.
use fid_shell::{
    dock::host::{DockHost, WindowId},
    reserved::{ReservedLayer, WindowTarget},
};

pub trait SessionObserver {
    fn started(&mut self, recording_id: u64, mono_ns: u64, host: &mut DockHost, target: &mut impl WindowTarget);
    fn stopped(&mut self, recording_id: u64, host: &mut DockHost);
}

/// A single observer for the application session. Start paints immediately,
/// even in a window that was idle when the journal event arrived.
#[derive(Default, Debug)]
pub struct IndicatorState {
    active: Option<(u64, u64)>,
}
impl SessionObserver for IndicatorState {
    fn started(&mut self, id: u64, mono_ns: u64, host: &mut DockHost, target: &mut impl WindowTarget) {
        if self.active.is_some_and(|(current, _)| current == id) {
            return;
        }
        if self.active.is_none() {
            host.announce("Recording started");
        }
        self.active = Some((id, mono_ns));
        host.finish_windows(self, mono_ns, target);
    }
    fn stopped(&mut self, id: u64, host: &mut DockHost) {
        if self.active.is_some_and(|(current, _)| current == id) {
            self.active = None;
            host.announce("Recording stopped");
        }
    }
}
impl ReservedLayer for IndicatorState {
    fn draw(&self, window: WindowId, mono_ns: u64, target: &mut impl WindowTarget) {
        let Some((_, start)) = self.active else { return };
        let seconds = mono_ns.saturating_sub(start) / 1_000_000_000;
        let label = format!("Recording {:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
        let scale = target.scale_percent(window).max(100);
        // Use the toolkit label on invalid/unrepresentable device scales.
        if scale > 1000 {
            return target.fallback(window, "Recording");
        }
        let width = ((28 + label.len() as u32 * 12) * scale).div_ceil(100);
        let height = (24 * scale).div_ceil(100);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for sy in 0..height {
            let y = (100 * sy / scale) as i32;
            for sx in 0..width {
                let x = (100 * sx / scale) as i32;
                let color = if (x - 12).pow(2) + (y - 12).pow(2) <= 49 {
                    [255, 80, 72, 255]
                } else if ink(&label, x, y) {
                    [255, 255, 255, 255]
                } else {
                    [18, 20, 26, 255]
                };
                rgba.extend_from_slice(&color);
            }
        }
        if !target.blit(window, 0, 0, width, height, &rgba) {
            target.fallback(window, "Recording")
        }
    }
}
fn ink(text: &str, x: i32, y: i32) -> bool {
    if x < 24 || !(5..19).contains(&y) {
        return false;
    }
    let col = (x - 24) as usize / 2;
    let Some(c) = text.as_bytes().get(col / 6) else { return false };
    let glyph: [u8; 7] = match c {
        b'0' => [14, 17, 19, 21, 25, 17, 14],
        b'1' => [4, 12, 4, 4, 4, 4, 14],
        b'2' => [14, 17, 1, 2, 4, 8, 31],
        b'3' => [30, 1, 1, 14, 1, 1, 30],
        b'4' => [2, 6, 10, 18, 31, 2, 2],
        b'5' => [31, 16, 16, 30, 1, 1, 30],
        b'6' => [14, 16, 16, 30, 17, 17, 14],
        b'7' => [31, 1, 2, 4, 8, 8, 8],
        b'8' => [14, 17, 17, 14, 17, 17, 14],
        b'9' => [14, 17, 17, 15, 1, 1, 14],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'e' => [0, 0, 14, 17, 31, 16, 14],
        b'c' => [0, 0, 15, 16, 16, 16, 15],
        b'o' => [0, 0, 14, 17, 17, 17, 14],
        b'r' => [0, 0, 22, 25, 16, 16, 16],
        b'd' => [1, 1, 15, 17, 17, 17, 15],
        b'i' => [4, 0, 12, 4, 4, 4, 14],
        b'n' => [0, 0, 30, 17, 17, 17, 17],
        b'g' => [0, 15, 17, 17, 15, 1, 14],
        b':' => [0, 4, 4, 0, 4, 4, 0],
        _ => return false,
    };
    glyph[(y - 5) as usize / 2] & (16 >> (col % 6)) != 0
}
