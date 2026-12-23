//! What the window says to a person at the place where they just acted, until the next thing they do:
//! that something was refused, and why (REQ-VIZ.SHELL.DOCK.WINDOW-016). The same stands in the problems
//! panel, where it can be read later.
use crate::session::lock;
use crate::DesktopError;
use fid_shell::{DockArea, LiveRegion, MessageId, PanelDecl, PanelId, UntrustedText};
use std::sync::{Arc, Mutex};

pub const NOTICE_PANEL_ID: &str = "viz.notice";

/// Whether a region is a button in a message.
pub(crate) fn is_button(hit: &crate::paint::Hit) -> bool {
    matches!(&hit.target, crate::paint::Target::Widget { id, .. } if id == NEXT)
}
pub(crate) const NEXT: &str = "viz.notice/next";

/// A step that helps, offered below the sentence.
#[derive(Debug, Clone)]
pub(crate) struct Next {
    pub label: String,
    pub does: Does,
}
#[derive(Debug, Clone)]
pub(crate) enum Does {
    /// Opens the form of a command with some of its entries.
    Command(fid_types::CommandId, std::collections::BTreeMap<String, fid_canon::CValue>),
    /// Shows an approved folder, by its name, in the program of the system for files.
    Folder(String),
}

/// The sentence on show.
#[derive(Debug, Clone, Default)]
pub(crate) struct Notice {
    pub said: Option<String>,
    /// What a command wants to be noticed before its numbers are read. It stands above the sentence, and stays when
    /// another one takes the place of that.
    pub attention: Option<String>,
    pub next: Option<Next>,
    /// The widget that was pressed. Where it is now is known when the window is painted.
    pub near: Option<String>,
    /// The place in the 3D view that it is about, in the pixels of the view.
    pub place: Option<[f32; 2]>,
    /// It tells what came of something that was done. Then it leaves the buttons of the view free, because the next
    /// step can be one of them; a refusal stands right at its control.
    pub outcome: bool,
    /// How many there were: a sentence that comes again is a new one to a screen reader.
    pub count: u64,
}

pub(crate) fn panel(notice: Arc<Mutex<Notice>>) -> Result<PanelDecl, DesktopError> {
    Ok(PanelDecl {
        id: PanelId::parse(NOTICE_PANEL_ID)?,
        owning_crate: "fid-desktop".into(),
        title: MessageId::parse("desktop.notice.title")?,
        default_area: DockArea::Top,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let notice = lock(&notice);
            if let Some(said) = &notice.attention {
                let said = UntrustedText::from_content(said);
                ui.text(
                    "attention",
                    said,
                    fid_shell::UiStyleToken::StatusNonconforms,
                    fid_shell::UiStyleToken::SurfaceRaised,
                );
            }
            if let Some(said) = &notice.said {
                ui.ax_live_status(
                    &format!("said_{}", notice.count),
                    UntrustedText::from_content(said),
                    LiveRegion::Assertive,
                );
                if let Some(next) = &notice.next {
                    ui.button("next", UntrustedText::from_content(&next.label), None, "enabled");
                }
            }
        }),
    })
}
