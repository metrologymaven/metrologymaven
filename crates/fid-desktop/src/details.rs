//! The panel `viz.details` (D-069): what the selected element is and how it was made, with the
//! identifiers that the other panels leave out, and the provenance of the open project.
use crate::names::{kind, say};
use crate::session::lock;
use crate::DesktopError;
use fid_compose::Made;
use fid_shell::{Args, DockArea, MessageId, PanelDecl, PanelId, PanelUi, StatusBar, TreeRowModel, UiStyleToken};
use std::sync::{Arc, Mutex};

pub const DETAILS_PANEL_ID: &str = "viz.details";

/// The one selected element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selected {
    pub row: TreeRowModel,
    /// What the tree calls it.
    pub label: String,
    pub made: Option<Made>,
    /// The names of what it was made from.
    pub from: Vec<String>,
}

pub(crate) type Shown = Arc<Mutex<Option<Selected>>>;

pub(crate) fn panel(shown: Shown, status: Arc<Mutex<StatusBar>>) -> Result<PanelDecl, DesktopError> {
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
            match lock(&shown).as_ref() {
                Some(selected) => element(ui, selected),
                None => ui.text("none", none.clone(), UiStyleToken::TextSecondary, UiStyleToken::SurfaceRaised),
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
    lines.push(("type", type_name));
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
