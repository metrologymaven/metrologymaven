//! Bridge the report and template store to the independent layout sidecars.
//! The host stages a single live edit and journals its resolved event. On
//! replay the document at that position includes all earlier template, style
//! and block edits, including blocks moved to other pages.

use super::MemoryTemplateBackend;
use crate::doc::{KindRegistry, ReportBackend, ReportId, StoredReport};
use crate::layout::{
    edit, frame,
    page::{self, replay::Step, LayoutError, MemoryProject},
};
use fid_canon::CValue;
use std::collections::BTreeMap;

impl MemoryTemplateBackend {
    /// Refresh the document for a staged layout edit. The layout sidecars
    /// survive unrelated changes to the document or its template.
    pub fn stage_layout(&self, state: &mut MemoryProject, id: ReportId) -> Result<(), LayoutError> {
        if self.project() != state.project() {
            return Err(LayoutError::StoreInvalid("foreign layout project"));
        }
        let stored = self.load(&id)?.ok_or(LayoutError::NotFound(id.uuid()))?;
        state.docs.put_stored(id, stored);
        Ok(())
    }

    /// Verify one committed layout event and reconstruct the original command
    /// result without consulting the current grid setting or drawing a new ID.
    pub fn replay_layout(
        &mut self,
        state: &mut MemoryProject,
        kinds: &KindRegistry,
        command: &str,
        event: &CValue,
    ) -> Result<CValue, LayoutError> {
        let mismatch = || LayoutError::StoreInvalid("layout replay mismatch");
        let CValue::Obj(fields) = event else { return Err(mismatch()) };
        if self.project() != state.project()
            || !matches!(fields.get("type"), Some(CValue::Str(name)) if name == command)
        {
            return Err(mismatch());
        }
        let id = ReportId::from_value(fields.get("report").ok_or_else(mismatch)?)?;
        let stored = self.stored(&id).ok_or_else(mismatch)?;
        let mut reports = BTreeMap::from([(id, (stored.open(&id, kinds)?, stored.digest))]);
        match command {
            page::SET_PAGE_LAYOUT => {
                let event = page::LayoutEvent::from_value(event)?;
                if !matches!(page::replay::apply_page(&event, &reports, &mut state.layouts), Step::Ok) {
                    return Err(mismatch());
                }
                Ok(page::SetOutcome { report: id, page: event.page, layout: event.layout }.to_value())
            }
            frame::MOVE_BLOCK_LAYOUT => {
                let event = frame::FrameEvent::from_value(event)?;
                if !matches!(frame::replay::apply_frame(&event, &mut reports, &mut state.frames), Step::Ok) {
                    return Err(mismatch());
                }
                if event.page != event.from_page {
                    let (moved, _) = reports.get(&id).ok_or_else(mismatch)?;
                    self.docs.insert(id, StoredReport::of(moved)?);
                }
                Ok(frame::MoveOutcome { report: id, block: event.block, page: event.page, frame: event.frame }
                    .to_value())
            }
            _ => edit::replay_step(event, &reports, &state.layouts, &mut state.frames).map_err(|_| mismatch()),
        }
    }
}
