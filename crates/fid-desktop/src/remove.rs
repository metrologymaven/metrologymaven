//! Removing elements (VIZ.SHELL.DOCK.WINDOW): what else goes with them is asked and shown first. The project says
//! what needs an element (`project.show_uses@1`); the window removes nothing that it did not name.
use crate::session::{lock, Session};
use crate::{names, DesktopError};
use fid_canon::CValue;
use fid_shell::{Args, DockArea, MessageId, PanelDecl, PanelId, UiNumber, UiStyleToken, UntrustedText};
use fid_surface::Outcome;
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const REMOVE_PANEL_ID: &str = "viz.remove";
const USES: &str = "project.show_uses@1";
const DELETE: &str = "project.delete_element@1";
/// The things that are named; the others are counted.
const NAMED: usize = 8;

/// Answers the two commands in a test, by their IDs and the elements.
pub type Remover = Box<dyn FnMut(&str, &[String]) -> Result<CValue, String> + Send>;

/// What is to be removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Removal {
    /// The names of what was asked for.
    names: String,
    /// What goes with it, by name, and how many there are besides.
    with: Vec<String>,
    more: usize,
    /// All that would go; empty where that is not possible.
    ids: Vec<String>,
    /// Why it is not possible, as the project says it.
    why: Option<String>,
}

fn string(v: &CValue, key: &str) -> Option<String> {
    match v {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}
fn list<'a>(v: &'a CValue, key: &str) -> Option<&'a [CValue]> {
    match v {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Arr(all)) => Some(all),
            _ => None,
        },
        _ => None,
    }
}

impl Removal {
    /// Reads the answer about the elements `asked`. `name` gives the name that the window has for an ID.
    fn read(asked: &[String], answer: &CValue, name: impl Fn(&str) -> Option<String>) -> Self {
        let text = |v: &CValue| if let CValue::Str(s) = v { Some(s.clone()) } else { None };
        let ids: Vec<String> = list(answer, "would_work").unwrap_or_default().iter().filter_map(text).collect();
        // What the project calls them, where the window has no row for them.
        let mut known = BTreeMap::new();
        for one in ["uses", "outdated"].iter().flat_map(|key| list(answer, key).unwrap_or_default()) {
            if let Some(id) = string(one, "id") {
                known.insert(id, string(one, "name").or_else(|| string(one, "kind")).unwrap_or_default());
            }
        }
        let called = |id: &String| name(id).or_else(|| known.get(id).cloned()).filter(|n| !n.is_empty());
        let with: Vec<&String> = ids.iter().filter(|id| !asked.contains(id)).collect();
        let named: Vec<String> = with.iter().filter_map(|id| called(id)).take(NAMED).collect();
        Self {
            names: asked.iter().filter_map(called).collect::<Vec<_>>().join(", "),
            more: with.len().saturating_sub(named.len()),
            with: named,
            why: if ids.is_empty() { string(answer, "note") } else { None },
            ids,
        }
    }
}

pub(crate) fn panel(removal: Arc<Mutex<Removal>>) -> Result<PanelDecl, DesktopError> {
    let id = |id: &str| MessageId::parse(&format!("desktop.remove.{id}"));
    let (title, go, keep, undo, close) = (id("title")?, id("go")?, id("keep")?, id("undo")?, id("close")?);
    Ok(PanelDecl {
        id: PanelId::parse(REMOVE_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title,
        default_area: DockArea::Top,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let removal = lock(&removal);
            let (ink, ground) = (UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
            let say = |ui: &fid_shell::PanelUi, id: &str, args: &Args| {
                UntrustedText::from_content(names::say(ui.ui_text(), &format!("desktop.remove.{id}"), args))
            };
            let args = Args::new().with_text("names", &removal.names);
            if removal.ids.is_empty() {
                let line = say(ui, "cannot", &args);
                ui.heading("what", line, None);
                if let Some(why) = &removal.why {
                    ui.text("why", UntrustedText::from_content(why), ink, ground);
                }
                return ui.button("keep", close.clone(), None, "enabled");
            }
            let line = say(ui, "what", &args);
            ui.heading("what", line, None);
            if !removal.with.is_empty() || removal.more > 0 {
                let line = say(ui, "with", &Args::new());
                ui.text("with", line, ink, ground);
                for (i, name) in removal.with.iter().enumerate() {
                    ui.text(&format!("with_{i}"), UntrustedText::from_content(name), ink, ground);
                }
                if removal.more > 0 {
                    let count = UiNumber::Count(i64::try_from(removal.more).unwrap_or(i64::MAX));
                    let line = say(ui, "more", &Args::new().with_ui_number("count", count));
                    ui.text("more", line, ink, ground);
                }
            }
            ui.text("undo", undo.clone(), ink, ground);
            ui.button("go", go.clone(), None, "enabled");
            ui.button("keep", keep.clone(), None, "enabled");
        }),
    })
}

impl Session {
    /// Answers the commands another way than through the bus, for tests.
    pub fn set_remover(&mut self, remover: Remover) {
        self.remover = Some(remover);
    }

    /// Whether this version can remove an element.
    pub(crate) fn can_remove(&self) -> bool {
        let known = |c: &str| CommandId::parse(c).is_ok_and(|c| self.knows(&c));
        self.remover.is_some() || (known(USES) && known(DELETE))
    }

    /// Shows what would go with the selected elements.
    pub(crate) fn ask_to_remove(&mut self) {
        let asked: Vec<String> = self.selection().iter().cloned().collect();
        if asked.is_empty() || !self.can_remove() || self.must_wait() || self.refuse_write() {
            return;
        }
        let answer = match self.remover.as_mut() {
            Some(remover) => remover(USES, &asked),
            None => {
                let ids = CValue::Arr(asked.iter().cloned().map(CValue::Str).collect());
                match self.ask(USES, BTreeMap::from([("ids".to_string(), ids)])) {
                    Ok(r) if r.outcome == Outcome::Computed => Ok(r.result.unwrap_or(CValue::Null)),
                    Ok(r) => Err(r.error.map(|e| e.message).unwrap_or_default()),
                    Err(e) => Err(e.to_string()),
                }
            }
        };
        match answer {
            Ok(answer) => {
                let removal = {
                    let tree = self.tree();
                    Removal::read(&asked, &answer, |id| names::path(&tree, id))
                };
                self.close_dialog();
                *lock(&self.removal) = removal;
                self.show_dialog(REMOVE_PANEL_ID);
                self.focus_on(&format!("{REMOVE_PANEL_ID}/keep"));
            }
            Err(why) => self.fail("remove", &why),
        }
    }

    pub(crate) fn press_remove(&mut self, widget: &str) {
        let ids = lock(&self.removal).ids.clone();
        self.close_dialog();
        if widget != "go" || ids.is_empty() {
            return;
        }
        match self.remover.as_mut() {
            Some(remover) => match remover(DELETE, &ids) {
                Ok(_) => self.removed(ids.len()),
                Err(why) => self.fail("remove", &why),
            },
            None => {
                let args = CValue::Arr(ids.into_iter().map(CValue::Str).collect());
                self.run_apart(DELETE, BTreeMap::from([("ids".to_string(), args)]));
            }
        }
    }

    /// Says what has just been removed, and how it comes back.
    pub(crate) fn removed(&mut self, count: usize) {
        let count = UiNumber::Count(i64::try_from(count).unwrap_or(i64::MAX));
        self.say(&names::say(self.words(), "desktop.remove.done", &Args::new().with_ui_number("count", count)));
    }
    pub(crate) fn is_removal(command: &str) -> bool {
        command == DELETE
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_with_an_element_is_named() {
        let answer = br#"{"note":"Two things need it.","total":3,"would_work":["a","f","c","x"],
            "uses":[{"id":"f","kind":"scan.alignment","needs":"a"},{"id":"x","kind":"report binding","needs":"c"}],
            "outdated":[{"id":"c","kind":"scan.field","name":"Old","needs":"a"}]}"#;
        let name = |id: &str| match id {
            "a" => Some("scan.3mf".to_string()),
            "f" => Some("scan.3mf / Fitted to block.3mf".to_string()),
            _ => None,
        };
        let read = Removal::read(&["a".into()], &fid_canon::parse(answer).unwrap(), name);
        assert_eq!(read.names, "scan.3mf");
        assert_eq!(read.with, ["scan.3mf / Fitted to block.3mf", "Old", "report binding"]);
        assert_eq!((read.ids.len(), read.more, read.why), (4, 0, None));
        let none = br#"{"note":"A signature needs it.","total":1,"would_work":null,"uses":[],"outdated":[]}"#;
        let read = Removal::read(&["a".into()], &fid_canon::parse(none).unwrap(), name);
        assert_eq!((read.ids.len(), read.why.as_deref()), (0, Some("A signature needs it.")));
    }
}
