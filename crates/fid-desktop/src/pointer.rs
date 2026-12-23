//! The pointer, without the names of a windowing library. The window gives it what the mouse does;
//! tests do the same, so a tested click is the shipped click.
use crate::input::Mods;
use crate::paint::{Frame, Target};
use crate::session::{Drag, Session};
use crate::view3d::View3d;
use crate::DesktopError;
use fid_shell::SelectMode;

/// A pointer that moved less than this between press and release did not drag, in pixels.
const CLICK_SLOP: f64 = 3.;
/// How long a pointer stands still before the place under it is read, in milliseconds.
pub const REST_MS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Other,
}

/// What must be drawn again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redraw {
    Nothing,
    /// Only the 3D view changed.
    View,
    All,
}

#[derive(Debug, Clone, Copy)]
struct Press {
    button: Button,
    at: [f64; 2],
    last: [f64; 2],
    in_view: bool,
    /// It came so soon after other lines took the place of those on show that it was meant for them.
    late: bool,
}

/// The position of the pointer in the window and the button that is down.
#[derive(Debug, Clone, Default)]
pub struct Pointer {
    at: [f64; 2],
    press: Option<Press>,
}

impl Pointer {
    /// The pointer in the 3D view, in its pixels. An open dialog or the colour key covers the view:
    /// what lies on top takes the pointer.
    fn in_view(&self, session: &Session, frame: &Frame) -> Option<[f64; 2]> {
        let slot = frame.viewports.first()?.rect;
        let [x, y] = self.at.map(|v| v as f32);
        // Whatever takes the pointer there lies on top: a message, a button in it or anything that comes later.
        let covered = frame.hit(x, y).is_some()
            || session.dialog().is_some()
            || crate::session::key_bounds(frame).any(|r| r.contains(x, y));
        (slot.contains(x, y) && !covered).then(|| [self.at[0] - f64::from(slot.x), self.at[1] - f64::from(slot.y)])
    }

    /// Whether a press here would be for the 3D view.
    pub fn is_over_view(&self, session: &Session, frame: &Frame) -> bool {
        self.in_view(session, frame).is_some()
    }

    /// Whether a click here would do something.
    pub fn over_widget(&self, frame: &Frame) -> bool {
        let hit = frame.hit(self.at[0] as f32, self.at[1] as f32);
        hit.is_some_and(|h| !matches!(h.target, Target::Outside | Target::Locked { .. } | Target::Notice))
    }

    pub fn moved(&mut self, to: [f64; 2], mods: Mods, session: &mut Session, frame: &Frame) -> Redraw {
        self.at = to;
        if let Some(press) = self.press.as_mut().filter(|p| p.in_view) {
            let [dx, dy] = [to[0] - press.last[0], to[1] - press.last[1]];
            press.last = to;
            let pan = press.button != Button::Left || mods.shift;
            session.drag(if pan { Drag::Pan } else { Drag::Orbit }, dx, dy);
            // A reading beside another place than its own would be wrong.
            return if session.end_rest() | session.end_notice() { Redraw::All } else { Redraw::View };
        }
        if session.end_rest() | session.set_hover(frame.hit(to[0] as f32, to[1] as f32)) {
            Redraw::All
        } else {
            Redraw::Nothing
        }
    }

    /// The pointer has stood still for [`REST_MS`]: what is under it in the 3D view is read.
    pub fn rested(&self, session: &mut Session, view: &mut View3d, frame: &Frame) -> Result<Redraw, DesktopError> {
        if let (None, Some(at)) = (&self.press, self.in_view(session, frame)) {
            session.rest(view, at)?;
        }
        Ok(if session.rest_said().is_some() { Redraw::All } else { Redraw::Nothing })
    }

    pub fn pressed(&mut self, button: Button, session: &Session, frame: &Frame) {
        let in_view = self.in_view(session, frame).is_some();
        self.press = Some(Press { button, at: self.at, last: self.at, in_view, late: session.just_replaced() });
    }

    pub fn released(
        &mut self,
        button: Button,
        mods: Mods,
        session: &mut Session,
        view: &mut View3d,
        frame: &Frame,
    ) -> Result<Redraw, DesktopError> {
        let Some(press) = self.press.take_if(|p| p.button == button) else { return Ok(Redraw::Nothing) };
        session.end_rest();
        let far = (press.at[0] - self.at[0]).hypot(press.at[1] - self.at[1]) > CLICK_SLOP;
        // The next action ends what was said about the last one, unless it presses the button in it.
        let [x, y] = press.at.map(|v| v as f32);
        let on_notice = frame.hit(x, y).is_some_and(crate::notice::is_button);
        let ended = !on_notice && session.end_notice();
        let nothing = if ended { Redraw::All } else { Redraw::Nothing };
        // The second half of a double click would act on a line that the first one put there.
        if far || button != Button::Left || press.late || session.just_replaced() {
            return Ok(nothing);
        }
        let mode = match mods {
            Mods { command: true, .. } => SelectMode::Toggle,
            Mods { shift: true, .. } => SelectMode::Extend,
            _ => SelectMode::Replace,
        };
        if press.in_view {
            if let Some(at) = self.in_view(session, frame) {
                session.pick(view, at, mode)?;
                return Ok(Redraw::All);
            }
            return Ok(nothing);
        }
        let Some(hit) = frame.hit(self.at[0] as f32, self.at[1] as f32) else {
            return Ok(nothing);
        };
        let mode = if matches!(hit.target, Target::Widget { .. }) { mode } else { SelectMode::Replace };
        session.press(hit, mode)?;
        Ok(Redraw::All)
    }

    /// Turns the wheel by lines.
    pub fn wheel(&mut self, lines: [f32; 2], mods: Mods, scale: f32, session: &mut Session, frame: &Frame) -> Redraw {
        if let Some(at) = self.in_view(session, frame) {
            session.zoom(f64::from(lines[1]), Some(at));
            return if session.end_rest() { Redraw::All } else { Redraw::View };
        }
        let [x, y] = self.at.map(|v| v as f32);
        let lines = if mods.shift { [lines[1], 0.] } else { lines.map(|v| v * 3.) };
        session.scroll(frame, x, y, lines, scale);
        Redraw::All
    }
}
