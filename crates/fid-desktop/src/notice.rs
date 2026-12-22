//! What the window says to a person at the place where they just acted, until the next thing they do:
//! that something was refused, and why (REQ-VIZ.SHELL.DOCK.WINDOW-016). The same stands in the problems
//! panel, where it can be read later.
use crate::paint::Rect;
use crate::session::lock;
use crate::DesktopError;
use fid_shell::{DockArea, LiveRegion, MessageId, PanelDecl, PanelId, UntrustedText};
use std::sync::{Arc, Mutex};

pub const NOTICE_PANEL_ID: &str = "viz.notice";

/// The sentence on show, and the control that was pressed.
#[derive(Debug, Clone, Default)]
pub(crate) struct Notice {
    pub said: Option<String>,
    pub near: Option<Rect>,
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
            if let Some(said) = &lock(&notice).said {
                ui.ax_live_status("said", UntrustedText::from_content(said), LiveRegion::Assertive);
            }
        }),
    })
}
