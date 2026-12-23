//! Keys, without the names of a windowing library.
use crate::details::DETAILS_PANEL_ID;
use crate::findings::FINDINGS_PANEL_ID;
use crate::session::{Drag, Session};
use fid_canon::CValue;
use fid_shell::{SelectMode, TreeStep, PROBLEMS_PANEL_ID, RESULTS_PANEL_ID, TREE_PANEL_ID, WHY_PANEL_ID};
use fid_view::nav::StdView;
use std::collections::BTreeMap;

/// A key that the application acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F2,
}

/// The modifier keys that are down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    /// Control, or Command on macOS.
    pub command: bool,
}

/// Pixels that one arrow key turns the view by.
const NUDGE: f64 = 40.;

impl Session {
    /// Acts on a key. Returns whether anything may have changed.
    pub fn key(&mut self, key: Key, mods: Mods) -> bool {
        // The next action ends what was said about the last one.
        self.end_rest();
        // The way to the button in it, and a press on that, belong to it.
        let has_button = self.offers_step();
        let on_button = self.focused_widget() == Some(crate::notice::NEXT);
        let stays = has_button && (key == Key::Tab || (on_button && matches!(key, Key::Enter | Key::Char(' '))));
        let ended = !stays && self.end_notice();
        // Escape is meant for what lies on top, and not for the form under it.
        if ended && key == Key::Escape {
            return true;
        }
        // Control and A marks the whole text of a field, and what is typed then takes its place.
        if mods.command && matches!(key, Key::Char('a' | 'A')) && self.text_field().is_some() {
            self.whole = true;
            return true;
        }
        let whole = std::mem::take(&mut self.whole);
        let types = !mods.command && matches!(key, Key::Char(c) if !c.is_control());
        if let Some(field) = self.text_field().filter(|_| whole && (types || key == Key::Backspace)) {
            self.accessible_action(&field, accesskit::Action::SetValue, Some(""));
            if key == Key::Backspace {
                return true;
            }
        }
        self.act_on_key(key, mods) || ended
    }
    fn act_on_key(&mut self, key: Key, mods: Mods) -> bool {
        if self.is_start() {
            self.start_key(key, mods);
            return true;
        }
        if self.dialog().is_some() {
            self.dialog_key(key, mods);
            return true;
        }
        if mods.command {
            return self.shortcut(key, mods);
        }
        if self.type_text(key) {
            return true;
        }
        match key {
            // The button in a message comes first: it is the next step.
            Key::Tab if self.offers_step() && self.focused_widget() != Some(crate::notice::NEXT) && !mods.shift => {
                self.focus_on(crate::notice::NEXT);
                return true;
            }
            Key::Tab => {
                self.focus_next(mods.shift);
                return true;
            }
            Key::Escape => {
                self.clear_focus();
                return true;
            }
            _ => {}
        }
        match self.focused_panel().as_deref() {
            Some(TREE_PANEL_ID) => self.tree_key(key, mods),
            Some(panel) if key != Key::Enter && Self::has_lines(panel) => self.scroll_key(panel, key),
            // A press beside every widget of a panel gives the panel the focus.
            None => match self.pressed_panel().filter(|p| Self::has_lines(p)) {
                Some(panel) if self.scroll_key(&panel, key) => true,
                _ => self.view_key(key),
            },
            _ => self.view_key(key),
        }
    }

    /// Whether a panel holds lines to read, which can be more than fit.
    fn has_lines(panel: &str) -> bool {
        [FINDINGS_PANEL_ID, RESULTS_PANEL_ID, PROBLEMS_PANEL_ID, WHY_PANEL_ID, DETAILS_PANEL_ID].contains(&panel)
    }

    pub(crate) fn scroll_key(&mut self, panel: &str, key: Key) -> bool {
        const PAGE: f32 = 8.;
        // Further than any panel is long; painting brings it back to the end.
        const ALL: f32 = 100_000.;
        let lines = match key {
            Key::Up => [0., 1.],
            Key::Down => [0., -1.],
            Key::PageUp => [0., PAGE],
            Key::PageDown => [0., -PAGE],
            Key::Home => [0., ALL],
            Key::End => [0., -ALL],
            Key::Left => [1., 0.],
            Key::Right => [-1., 0.],
            _ => return false,
        };
        self.scroll_panel(panel, lines);
        true
    }

    fn shortcut(&mut self, key: Key, mods: Mods) -> bool {
        if let Key::Char('k' | 'K' | 'p' | 'P') = key {
            self.open_palette();
            return true;
        }
        if let Key::Char('s' | 'S') = key {
            // Every step is in the project as soon as it is done.
            self.say_saved();
            return true;
        }
        if let Key::Char('z' | 'Z') = key {
            if !mods.shift {
                self.step_back();
                return true;
            }
        }
        let command = match key {
            Key::Char('z' | 'Z' | 'y' | 'Y') => "journal.redo@1",
            _ => return false,
        };
        if !self.must_wait() && !self.refuse_write() {
            let _ = self.later(|s| s.submit(command, CValue::Obj(BTreeMap::new())));
        }
        true
    }

    /// Keys for the text field with the focus: a new name, or the filter of the tree.
    fn type_text(&mut self, key: Key) -> bool {
        let naming = self.tree().renaming().map(|(_, text)| text.to_string());
        let filtering = self.focused_widget() == Some("viz.tree/filter");
        let Some(mut text) = naming.clone().or_else(|| filtering.then(|| self.tree().filter().to_string())) else {
            return false;
        };
        match key {
            Key::Char(c) if !c.is_control() => text.push(c),
            Key::Backspace => {
                text.pop();
            }
            Key::Enter if naming.is_some() => {
                self.finish_rename();
                return true;
            }
            Key::Escape if naming.is_some() => {
                self.tree().cancel_rename();
                return true;
            }
            Key::Escape => text.clear(),
            _ => return false,
        }
        if naming.is_some() {
            self.tree().set_rename_text(&text);
        } else {
            // A filter that is too long keeps the last one that fits.
            let _ = self.tree().set_filter(&text);
        }
        true
    }

    fn tree_key(&mut self, key: Key, mods: Mods) -> bool {
        let step = match key {
            Key::Up => TreeStep::Up,
            Key::Down => TreeStep::Down,
            Key::Left => TreeStep::Left,
            Key::Right => TreeStep::Right,
            Key::Home => TreeStep::Home,
            Key::End => TreeStep::End,
            Key::PageUp => TreeStep::PageUp,
            Key::PageDown => TreeStep::PageDown,
            Key::F2 => {
                self.begin_rename();
                return true;
            }
            Key::Enter => return self.press_focused(),
            Key::Delete => return self.remove_key(),
            _ => return self.view_key(key),
        };
        let mode = if mods.shift { SelectMode::Extend } else { SelectMode::Replace };
        self.tree().step(step, mode);
        self.selection_changed();
        true
    }

    fn remove_key(&mut self) -> bool {
        self.ask_to_remove();
        true
    }

    fn view_key(&mut self, key: Key) -> bool {
        match key {
            Key::Char('f' | 'F') => self.fit(),
            Key::Char('1') => self.look_along(StdView::Front),
            Key::Char('2') => self.look_along(StdView::Back),
            Key::Char('3') => self.look_along(StdView::Left),
            Key::Char('4') => self.look_along(StdView::Right),
            Key::Char('5') => self.look_along(StdView::Top),
            Key::Char('6') => self.look_along(StdView::Bottom),
            Key::Char('0') => self.look_along(StdView::Isometric),
            Key::Char('+' | '=') => self.zoom(1., None),
            Key::Char('-') => self.zoom(-1., None),
            Key::Left => self.drag(Drag::Orbit, -NUDGE, 0.),
            Key::Right => self.drag(Drag::Orbit, NUDGE, 0.),
            Key::Up => self.drag(Drag::Orbit, 0., -NUDGE),
            Key::Down => self.drag(Drag::Orbit, 0., NUDGE),
            Key::Enter => return self.press_focused(),
            Key::Delete => return self.remove_key(),
            _ => return false,
        }
        true
    }
}
