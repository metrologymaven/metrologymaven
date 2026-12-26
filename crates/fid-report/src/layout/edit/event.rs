//! Replay an edit against the document, page settings and frames at that
//! journal position. A changed selection or result cannot supply new frames.

use super::{apply, parse, Edit, ALIGN, GROUP, ORDER, SET_BREAK};
use crate::doc::model::obj;
use crate::doc::{Report, ReportId};
use crate::layout::frame::ReportFrames;
use crate::layout::page::replay::Step;
use crate::layout::page::{LayoutError, ReportLayout};
use fid_canon::CValue;
use fid_project::Uuid;
use fid_types::Digest;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct EditEvent {
    pub report: ReportId,
    pub command: String,
    pub params: CValue,
    pub created: Option<Uuid>,
    pub report_digest: Digest,
    pub layout_digest: Digest,
    pub before: Digest,
    pub frames_digest: Digest,
}

impl EditEvent {
    pub fn to_value(&self) -> CValue {
        let digest = |d: Digest| CValue::Str(d.as_str().to_owned());
        obj([
            ("type", CValue::Str(self.command.clone())),
            ("report", self.report.to_value()),
            ("params", self.params.clone()),
            ("created_group", self.created.map_or(CValue::Null, |id| CValue::Str(id.to_string()))),
            ("report_digest", digest(self.report_digest)),
            ("layout_digest", digest(self.layout_digest)),
            ("prior_frames_digest", digest(self.before)),
            ("frames_digest", digest(self.frames_digest)),
        ])
    }

    fn read(value: &CValue) -> Result<(Self, Edit), LayoutError> {
        let bad = || LayoutError::StoreInvalid("layout edit event");
        let CValue::Obj(m) = value else { return Err(bad()) };
        let command = super::text(m, "type")?;
        let params = m.get("params").ok_or_else(bad)?;
        let (report, mut edit) = parse(command, params)?;
        let created = match (&mut edit, m.get("created_group")) {
            (Edit::Group { group, .. }, Some(CValue::Str(s))) => {
                *group = super::id(s)?;
                Some(*group)
            }
            (Edit::Group { .. }, _) => return Err(bad()),
            (_, Some(CValue::Null)) => None,
            _ => return Err(bad()),
        };
        let digest = |k: &str| match m.get(k) {
            Some(CValue::Str(s)) => Digest::parse(s).map_err(|_| bad()),
            _ => Err(bad()),
        };
        let event = Self {
            report,
            command: command.to_owned(),
            params: params.clone(),
            created,
            report_digest: digest("report_digest")?,
            layout_digest: digest("layout_digest")?,
            before: digest("prior_frames_digest")?,
            frames_digest: digest("frames_digest")?,
        };
        if &event.to_value() != value {
            return Err(bad());
        }
        Ok((event, edit))
    }
}

pub(crate) fn is_edit_event(v: &CValue) -> bool {
    matches!(v, CValue::Obj(m) if matches!(m.get("type"), Some(CValue::Str(t)) if matches!(t.as_str(), ALIGN | GROUP | ORDER | SET_BREAK)))
}

pub(crate) fn replay_step(
    value: &CValue,
    reports: &BTreeMap<ReportId, (Report, Digest)>,
    layouts: &BTreeMap<ReportId, ReportLayout>,
    frames: &mut BTreeMap<ReportId, ReportFrames>,
) -> Result<CValue, Step> {
    let (event, edit) = EditEvent::read(value).map_err(|_| Step::NotReplayable)?;
    let (report, digest) = reports.get(&event.report).ok_or(Step::Divergent)?;
    let mut next = frames.get(&event.report).cloned().unwrap_or_default();
    let default_layout = ReportLayout::default();
    let layout = layouts.get(&event.report).unwrap_or(&default_layout);
    if *digest != event.report_digest || layout.digest() != Ok(event.layout_digest) || next.digest() != Ok(event.before)
    {
        return Err(Step::Divergent);
    }
    let result = apply(report, layout, &mut next, &edit).map_err(|_| Step::Divergent)?;
    if next.digest() != Ok(event.frames_digest) {
        return Err(Step::Divergent);
    }
    frames.insert(event.report, next);
    Ok(result)
}
