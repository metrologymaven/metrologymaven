//! Errors of the proposals and of their adoption.

use crate::balloon::auto_text::AutoTextError;
use crate::balloon::char::CharBalloonError;
use crate::doc::error::ReportError;
use std::fmt;

/// Why a command or an adoption was refused. Nothing has changed then.
#[derive(Debug, Clone, PartialEq)]
pub enum ProposeError {
    /// `report.bad_params`: a malformed parameter.
    BadParams(&'static str),
    /// `report.not_found`: a revision, a sheet of it, or a proposal.
    NotFound(&'static str),
    /// `report.limit_exceeded`.
    LimitExceeded { limit: &'static str, max: usize },
    /// `report.balloon_off_sheet`: the candidate with this index is not inside its sheet.
    OffSheet { candidate: usize },
    /// An error of `report.extract_drawing_text@1`, with its code.
    Text(AutoTextError),
    /// An error of the report domain, for example `report.text_invalid`.
    Report(ReportError),
    /// `report.store_invalid`: an event that cannot be read.
    Event(&'static str),
    /// `report.human_required`: only a person adopts proposals (CONSTITUTION C5).
    HumanRequired,
    /// `report.proposal_incomplete`: the proposal has no ready characteristic and none was given.
    Incomplete { number: u32 },
    /// `report.proposal_stale`: after the list was made, the callout got a balloon or the sheet another size.
    Stale { number: u32 },
    /// The balloon command refused this proposal, with its code.
    Balloon { number: u32, error: Box<CharBalloonError> },
}

impl ProposeError {
    /// The stable code.
    pub fn code(&self) -> &str {
        match self {
            ProposeError::BadParams(_) => "report.bad_params",
            ProposeError::NotFound(_) => "report.not_found",
            ProposeError::LimitExceeded { .. } => "report.limit_exceeded",
            ProposeError::OffSheet { .. } => "report.balloon_off_sheet",
            ProposeError::Text(e) => e.code(),
            ProposeError::Report(e) => e.code(),
            ProposeError::Event(_) => "report.store_invalid",
            ProposeError::HumanRequired => "report.human_required",
            ProposeError::Incomplete { .. } => "report.proposal_incomplete",
            ProposeError::Stale { .. } => "report.proposal_stale",
            ProposeError::Balloon { error, .. } => error.code(),
        }
    }
}

impl fmt::Display for ProposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProposeError::Text(e) => e.fmt(f),
            ProposeError::Report(e) => e.fmt(f),
            ProposeError::BadParams(what) | ProposeError::NotFound(what) | ProposeError::Event(what) => {
                write!(f, "{}: {what}", self.code())
            }
            ProposeError::LimitExceeded { limit, max } => write!(f, "{}: {limit}, at most {max}", self.code()),
            ProposeError::OffSheet { candidate } => write!(f, "{}: OCR candidate {candidate}", self.code()),
            ProposeError::HumanRequired => f.write_str(self.code()),
            ProposeError::Incomplete { number } | ProposeError::Stale { number } => {
                write!(f, "{}: proposal {number}", self.code())
            }
            ProposeError::Balloon { number, error } => write!(f, "proposal {number}: {error}"),
        }
    }
}

impl std::error::Error for ProposeError {}

impl From<AutoTextError> for ProposeError {
    fn from(e: AutoTextError) -> Self {
        ProposeError::Text(e)
    }
}

impl From<ReportError> for ProposeError {
    fn from(e: ReportError) -> Self {
        ProposeError::Report(e)
    }
}
