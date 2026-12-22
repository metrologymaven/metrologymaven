//! The panel `viz.details` (D-069): what the selected element is and how it was made, with the
//! identifiers that the other panels leave out, and the provenance of the open project.
use crate::names::{kind, say};
use crate::paint::LINES;
use crate::session::lock;
use crate::DesktopError;
use fid_canon::CValue;
use fid_compose::Made;
use fid_shell::{
    Args, DockArea, ElementState, MessageId, PanelDecl, PanelId, PanelUi, StatusBar, TreeRowModel, UiStyleToken,
};
use std::sync::{Arc, Mutex};

pub const DETAILS_PANEL_ID: &str = "viz.details";

/// The one selected element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selected {
    pub row: TreeRowModel,
    /// What the tree calls it.
    pub label: String,
    /// Whether it has a result; none for what a scan command made, which the project does not
    /// follow.
    pub state: Option<ElementState>,
    pub made: Option<Made>,
    /// The names of what it was made from.
    pub from: Vec<String>,
    /// What a reader must know before trusting it: the message of the line and its value.
    pub caveats: Vec<(&'static str, String)>,
}

/// What the panel shows.
#[derive(Debug, Clone, Default)]
pub(crate) struct Shown {
    pub selected: Option<Selected>,
    /// The last answer of a command: its name and the whole of it.
    pub answer: Option<(String, String)>,
}

/// The most lines of an answer that the panel holds.
const MAX_ANSWER_LINES: usize = 500;

/// A result as indented lines, for reading, and whether some of it was left out.
pub(crate) fn written(v: &CValue) -> (String, bool) {
    fn put(v: &CValue, name: &str, depth: usize, out: &mut Vec<String>) {
        // One more than are shown says that there are more.
        if out.len() > MAX_ANSWER_LINES {
            return;
        }
        let lead = format!("{}{name}", "    ".repeat(depth.min(16)));
        match v {
            CValue::Obj(o) if !o.is_empty() => {
                out.push(format!("{lead}:"));
                o.iter().for_each(|(k, v)| put(v, k, depth + 1, out));
            }
            CValue::Arr(a) if !a.is_empty() => {
                out.push(format!("{lead}: {}", a.len()));
                a.iter().enumerate().for_each(|(i, v)| put(v, &format!("{}", i + 1), depth + 1, out));
            }
            CValue::Str(s) => out.push(format!("{lead}: {s}")),
            other => {
                let text = fid_canon::to_canonical_bytes(other).unwrap_or_default();
                out.push(format!("{lead}: {}", String::from_utf8_lossy(&text)));
            }
        }
    }
    let mut out = Vec::new();
    match v {
        CValue::Obj(o) => o.iter().for_each(|(k, v)| put(v, k, 0, &mut out)),
        other => put(other, "result", 0, &mut out),
    }
    let left_out = out.len() > MAX_ANSWER_LINES;
    if left_out {
        out.truncate(MAX_ANSWER_LINES);
        out.push("...".into());
    }
    (out.join("\n"), left_out)
}

pub(crate) fn panel(shown: Arc<Mutex<Shown>>, status: Arc<Mutex<StatusBar>>) -> Result<PanelDecl, DesktopError> {
    let id = |id: &str| MessageId::parse(id);
    let (title, none, project) =
        (id("desktop.details.title")?, id("desktop.details.none")?, id("desktop.details.project")?);
    Ok(PanelDecl {
        id: PanelId::parse(DETAILS_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title: title.clone(),
        default_area: DockArea::Bottom,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            ui.heading("title", title.clone(), None);
            let shown = lock(&shown);
            match &shown.selected {
                // One list, so that Tab leads here and the arrow keys then scroll the panel.
                Some(selected) => ui.ax_list("element", title.clone(), LINES, |ui| element(ui, selected)),
                None => ui.ax_list("element", title.clone(), LINES, |ui| {
                    ui.text("none", none.clone(), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised);
                }),
            }
            if let Some((name, whole)) = &shown.answer {
                let title = say(ui.ui_text(), "desktop.details.answer", &Args::new().with_text("name", name));
                ui.heading("answer", fid_shell::UntrustedText::from_content(&title), None);
                for (i, line) in whole.lines().enumerate() {
                    let line = fid_shell::UntrustedText::from_content(line);
                    ui.text(&format!("answer_{i}"), line, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
                }
            }
            ui.heading("project", project.clone(), None);
            lock(&status).render_ui(ui);
        }),
    })
}

fn element(ui: &mut PanelUi, selected: &Selected) {
    let type_name = say(ui.ui_text(), kind(&selected.row.kind), &Args::new());
    // The stored name first: a label of the tree is no name.
    let mut lines = Vec::new();
    if !selected.row.name.is_empty() {
        lines.push(("name", selected.row.name.clone()));
    }
    if selected.label != selected.row.name {
        lines.push(("shown_as", selected.label.clone()));
    }
    // First what must be read before the colours are trusted.
    lines.extend(selected.caveats.iter().cloned());
    lines.push(("type", type_name));
    let state = match selected.state {
        Some(ElementState::Current) => Some("current"),
        Some(ElementState::NotComputed) => Some("not_computed"),
        Some(ElementState::Outdated) => Some("outdated"),
        Some(ElementState::Failed) => Some("failed"),
        None => (selected.made.is_some()).then_some("not_followed"),
    };
    if let Some(state) = state {
        lines.push(("state", say(ui.ui_text(), &format!("desktop.state.{state}"), &Args::new())));
    }
    if let Some(made) = &selected.made {
        lines.push(("command", made.command.clone()));
        if !selected.from.is_empty() {
            lines.push(("from", selected.from.join(", ")));
        }
    }
    lines.push(("id", selected.row.entity_id.clone()));
    for (key, value) in lines {
        let line = say(ui.ui_text(), &format!("desktop.details.{key}"), &Args::new().with_text("value", value));
        let line = fid_shell::UntrustedText::from_content(&line);
        ui.text(key, line, UiStyleToken::TextPrimary, UiStyleToken::SurfaceRaised);
    }
}
