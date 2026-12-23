//! VIZ.CAPTURE.REC.INDIC. The compositor owns the recording notice, never a panel.
use super::session::StartedBy;
use fid_shell::{
    dock::host::{DockHost, WindowId},
    reserved::{ReservedLayer, WindowTarget},
};
use std::{
    collections::BTreeMap,
    ops::Range,
    sync::{Mutex, MutexGuard, PoisonError},
};

pub trait SessionObserver {
    fn started(
        &mut self,
        recording_id: u64,
        by: &StartedBy,
        mono_ns: u64,
        host: &mut DockHost,
        target: &mut impl WindowTarget,
    );
    fn stopped(&mut self, recording_id: u64, host: &mut DockHost);
}

/// A single observer for the application session. Start paints immediately,
/// even in a window that was idle when the journal event arrived.
#[derive(Default, Debug)]
pub struct IndicatorState {
    active: Option<(u64, u64)>,
    by: Option<StartedBy>,
    /// Where each window has the button now, in its pixels: from and to, across and down.
    buttons: Mutex<BTreeMap<u32, [Range<u32>; 2]>>,
}
const STOP: &str = "Stop";
/// Units of one letter, and those left of the first one.
const LETTER: u32 = 12;
const LEFT: u32 = 24;
/// What the sign says, from the most to the least that is of use. The first that fits into a window is drawn.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Full,
    ShortName,
    NoName,
    Least,
}
/// What the sign says, and the letters of it that are the button.
struct Text {
    letters: Vec<char>,
    button: Range<u32>,
}
impl IndicatorState {
    fn text(&self, start: u64, mono_ns: u64, form: Form) -> Text {
        let seconds = mono_ns.saturating_sub(start) / 1_000_000_000;
        let time = format!("Recording {:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
        // Nobody can stop what the policy mandates, so the sign does not offer it.
        let can_stop = self.by.as_ref() != Some(&StartedBy::Policy);
        let mut letters: Vec<char> = if form == Form::Least { "REC".chars() } else { time.chars() }.collect();
        let mut button = 0..0;
        if can_stop {
            letters.extend("  ".chars());
            button = letters.len() as u32..(letters.len() + STOP.len()) as u32;
            letters.extend(STOP.chars());
        }
        let who = match form {
            Form::Full => self.by.as_ref().map(StartedBy::words),
            Form::ShortName => self.by.as_ref().map(StartedBy::short),
            Form::NoName | Form::Least => None,
        };
        if let Some(who) = who {
            letters.extend("  ".chars());
            letters.extend(who.chars());
        }
        Text { letters, button }
    }
    /// Whether a click at this pixel of a window is on the button that is drawn there. Whoever sits at the computer
    /// may stop every recording there; the host then calls `capture.stop_recording@1`.
    pub fn stops_at(&self, window: WindowId, [x, y]: [u32; 2]) -> bool {
        self.buttons().get(&window.0).is_some_and(|[across, down]| across.contains(&x) && down.contains(&y))
    }
    fn buttons(&self) -> MutexGuard<'_, BTreeMap<u32, [Range<u32>; 2]>> {
        self.buttons.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
impl Text {
    /// The pixels that the button takes, with half a letter on both sides.
    fn at(&self, scale: u32) -> Option<[Range<u32>; 2]> {
        let px = |units: u32| (units * scale).div_ceil(100);
        let (from, to) = (LEFT + self.button.start * LETTER, LEFT + self.button.end * LETTER);
        (!self.button.is_empty()).then(|| [px(from - LETTER / 2)..px(to + LETTER / 2), px(2)..px(22)])
    }
    /// Draws it at the upper left of a window, or says that there is no room.
    fn draw(&self, window: WindowId, scale: u32, target: &mut impl WindowTarget) -> bool {
        let button = self.at(scale);
        let width = ((LEFT + 4 + self.letters.len() as u32 * LETTER) * scale).div_ceil(100);
        let height = (24 * scale).div_ceil(100);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for sy in 0..height {
            let y = (100 * sy / scale) as i32;
            for sx in 0..width {
                let x = (100 * sx / scale) as i32;
                let color = if (x - 12).pow(2) + (y - 12).pow(2) <= 49 {
                    [255, 80, 72, 255]
                } else if ink(&self.letters, x - LEFT as i32, y) {
                    [255, 255, 255, 255]
                } else if button.as_ref().is_some_and(|[a, d]| a.contains(&sx) && d.contains(&sy)) {
                    [176, 32, 28, 255]
                } else {
                    [18, 20, 26, 255]
                };
                rgba.extend_from_slice(&color);
            }
        }
        target.blit(window, 0, 0, width, height, &rgba)
    }
}
impl SessionObserver for IndicatorState {
    fn started(&mut self, id: u64, by: &StartedBy, mono_ns: u64, host: &mut DockHost, target: &mut impl WindowTarget) {
        if self.active.is_some_and(|(current, _)| current == id) {
            return;
        }
        if self.active.is_none() {
            host.announce(format!("Recording {}", by.words()));
        }
        self.by = Some(by.clone());
        self.active = Some((id, mono_ns));
        host.finish_windows(self, mono_ns, target);
    }
    fn stopped(&mut self, id: u64, host: &mut DockHost) {
        if self.active.is_some_and(|(current, _)| current == id) {
            self.active = None;
            self.buttons().clear();
            host.announce("Recording stopped");
        }
    }
}
impl ReservedLayer for IndicatorState {
    fn draw(&self, window: WindowId, mono_ns: u64, target: &mut impl WindowTarget) {
        // Nothing can be clicked that is not drawn.
        self.buttons().remove(&window.0);
        let Some((_, start)) = self.active else { return };
        let scale = target.scale_percent(window).max(100);
        // Use the toolkit label on invalid/unrepresentable device scales, and where nothing fits.
        let forms = [Form::Full, Form::ShortName, Form::NoName, Form::Least];
        for text in forms.map(|form| self.text(start, mono_ns, form)).iter().filter(|_| scale <= 1000) {
            if text.draw(window, scale, target) {
                if let Some(button) = text.at(scale) {
                    self.buttons().insert(window.0, button);
                }
                return;
            }
        }
        target.fallback(window, "Recording");
    }
}
/// Whether a point of the text is drawn: two units for each point of a glyph, from the left end.
fn ink(text: &[char], x: i32, y: i32) -> bool {
    if x < 0 || !(5..19).contains(&y) {
        return false;
    }
    let col = x as usize / 2;
    let Some(c) = text.get(col / 6) else { return false };
    #[rustfmt::skip]
    let glyph: [u8; 7] = match c {
        ' ' => return false,
        '0' => [14, 17, 19, 21, 25, 17, 14], '1' => [4, 12, 4, 4, 4, 4, 14], '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30], '4' => [2, 6, 10, 18, 31, 2, 2], '5' => [31, 16, 16, 30, 1, 1, 30],
        '6' => [14, 16, 16, 30, 17, 17, 14], '7' => [31, 1, 2, 4, 8, 8, 8], '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 1, 14],
        'A' => [14, 17, 17, 31, 17, 17, 17], 'B' => [30, 17, 17, 30, 17, 17, 30], 'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30], 'E' => [31, 16, 16, 30, 16, 16, 31], 'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [14, 17, 16, 23, 17, 17, 15], 'H' => [17, 17, 17, 31, 17, 17, 17], 'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 2, 18, 12], 'K' => [17, 18, 20, 24, 20, 18, 17], 'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17], 'N' => [17, 17, 25, 21, 19, 17, 17], 'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16], 'Q' => [14, 17, 17, 17, 21, 18, 13], 'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30], 'T' => [31, 4, 4, 4, 4, 4, 4], 'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4], 'W' => [17, 17, 17, 21, 21, 21, 10], 'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 17, 10, 4, 4, 4], 'Z' => [31, 1, 2, 4, 8, 16, 31],
        'a' => [0, 0, 14, 1, 15, 17, 15], 'b' => [16, 16, 22, 25, 17, 17, 30], 'c' => [0, 0, 15, 16, 16, 16, 15],
        'd' => [1, 1, 15, 17, 17, 17, 15], 'e' => [0, 0, 14, 17, 31, 16, 14], 'f' => [6, 9, 8, 28, 8, 8, 8],
        'g' => [0, 15, 17, 17, 15, 1, 14], 'h' => [16, 16, 22, 25, 17, 17, 17], 'i' => [4, 0, 12, 4, 4, 4, 14],
        'j' => [2, 0, 6, 2, 2, 18, 12], 'k' => [16, 16, 18, 20, 24, 20, 18], 'l' => [12, 4, 4, 4, 4, 4, 14],
        'm' => [0, 0, 26, 21, 21, 17, 17], 'n' => [0, 0, 30, 17, 17, 17, 17], 'o' => [0, 0, 14, 17, 17, 17, 14],
        'p' => [0, 0, 30, 17, 30, 16, 16], 'q' => [0, 0, 13, 19, 15, 1, 1], 'r' => [0, 0, 22, 25, 16, 16, 16],
        's' => [0, 0, 15, 16, 14, 1, 30], 't' => [8, 8, 28, 8, 8, 9, 6], 'u' => [0, 0, 17, 17, 17, 19, 13],
        'v' => [0, 0, 17, 17, 17, 10, 4], 'w' => [0, 0, 17, 17, 21, 21, 10], 'x' => [0, 0, 17, 10, 4, 10, 17],
        'y' => [0, 0, 17, 17, 15, 1, 14], 'z' => [0, 0, 31, 2, 4, 8, 31],
        ':' => [0, 4, 4, 0, 4, 4, 0], '.' => [0, 0, 0, 0, 0, 12, 12], ',' => [0, 0, 0, 0, 12, 4, 8],
        '-' => [0, 0, 0, 31, 0, 0, 0], '_' => [0, 0, 0, 0, 0, 0, 31], '/' => [0, 1, 2, 4, 8, 16, 0],
        '(' => [2, 4, 8, 8, 8, 4, 2], ')' => [8, 4, 2, 2, 2, 4, 8], '"' => [10, 10, 10, 0, 0, 0, 0],
        '\'' => [4, 4, 8, 0, 0, 0, 0], '+' => [0, 4, 4, 31, 4, 4, 0],
        // A name in other letters is still a name. The announcement has it in full.
        _ => [31, 17, 17, 17, 17, 17, 31],
    };
    glyph[(y - 5) as usize / 2] & (16 >> (col % 6)) != 0
}
