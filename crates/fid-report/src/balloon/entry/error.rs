//! Errors of the reading commands.

use super::model::ReadingId;
use crate::balloon::gauge::GaugeError;
use crate::fmt::GaugeId;
use fid_gdt::chars::record::RecordError;
use fid_gdt::chars::spec::SpecError;
use std::fmt;

/// Why a command was refused. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryError {
    /// `report.human_required`: an agent or a script called it. The bus refuses them before
    /// (`REQ-008`).
    HumanRequired,
    /// `report.reading_without_gauge` (`REQ-002`).
    WithoutGauge,
    /// `report.gauge_retired` (`REQ-003`).
    GaugeRetired(GaugeId),
    /// From the gauge check, unchanged: `report.gauge_unknown` and others (`REQ-003`).
    Gauge(GaugeError),
    /// `report.reading_invalid` (`REQ-007`).
    Invalid { reason: &'static str },
    /// `report.char_type_unsupported`: the characteristic is neither a length nor an angle.
    CharTypeUnsupported { kind: String },
    /// `report.reading_exists`: the characteristic has a result in this run. A reading must be voided
    /// first.
    Exists,
    /// `report.stage_not_in_run`: an element of a series names a stage that is not one of the run.
    StageNotInRun,
    /// `report.stage_repeated`: an element of a series names the stage of an earlier one.
    StageRepeated,
    /// `report.not_found`.
    NotFound(&'static str),
    /// `report.already_voided`.
    AlreadyVoided(ReadingId),
    /// `report.text_invalid`: a reason or note that is empty, too long or has a NUL.
    Text(&'static str),
    /// `report.bad_params`.
    BadParams(&'static str),
    /// `report.uncertainty_mismatch`: UNC gave no statement, or one of another class than the gauge
    /// check, for a gauge with an accepted model (`REQ-006`).
    Uncertainty,
    /// `report.store_invalid`: a recorded event that cannot be read, or stores that do not match.
    Event(&'static str),
    /// The governing spec of the characteristic, from `GDT.CHAR.SPEC`, unchanged.
    Spec(SpecError),
    /// The result record or its store, from `GDT.CHAR.RECORD`, unchanged.
    Record(RecordError),
}

impl EntryError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            EntryError::HumanRequired => "report.human_required",
            EntryError::WithoutGauge => "report.reading_without_gauge",
            EntryError::GaugeRetired(_) => "report.gauge_retired",
            EntryError::Gauge(e) => e.code(),
            EntryError::Invalid { .. } => "report.reading_invalid",
            EntryError::CharTypeUnsupported { .. } => "report.char_type_unsupported",
            EntryError::Exists => "report.reading_exists",
            EntryError::StageNotInRun => "report.stage_not_in_run",
            EntryError::StageRepeated => "report.stage_repeated",
            EntryError::NotFound(_) => "report.not_found",
            EntryError::AlreadyVoided(_) => "report.already_voided",
            EntryError::Text(_) => "report.text_invalid",
            EntryError::BadParams(_) => "report.bad_params",
            EntryError::Uncertainty => "report.uncertainty_mismatch",
            EntryError::Event(_) => "report.store_invalid",
            EntryError::Spec(e) => e.code(),
            EntryError::Record(e) => e.code(),
        }
    }
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntryError::Gauge(e) => fmt::Display::fmt(e, f),
            EntryError::Spec(e) => fmt::Display::fmt(e, f),
            EntryError::Record(e) => fmt::Display::fmt(e, f),
            EntryError::GaugeRetired(g) => write!(f, "{}: {}", self.code(), g.as_str()),
            EntryError::CharTypeUnsupported { kind } => write!(f, "{}: {kind}", self.code()),
            EntryError::AlreadyVoided(id) => write!(f, "{}: {id}", self.code()),
            EntryError::Invalid { reason: why }
            | EntryError::NotFound(why)
            | EntryError::Text(why)
            | EntryError::BadParams(why)
            | EntryError::Event(why) => write!(f, "{}: {why}", self.code()),
            EntryError::HumanRequired
            | EntryError::WithoutGauge
            | EntryError::Exists
            | EntryError::StageNotInRun
            | EntryError::StageRepeated
            | EntryError::Uncertainty => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for EntryError {}

impl From<RecordError> for EntryError {
    fn from(e: RecordError) -> EntryError {
        EntryError::Record(e)
    }
}

impl From<SpecError> for EntryError {
    fn from(e: SpecError) -> EntryError {
        EntryError::Spec(e)
    }
}
