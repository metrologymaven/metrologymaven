//! Errors of `report.add_char_balloon@1`.

use crate::balloon::register::RegisterError;
use fid_gdt::chars::cmds::CharError;
use fid_gdt::chars::spec::types::dialect_wire;
use fid_gdt::dmt_flow::roster::Dialect;
use std::fmt;

/// Why the command was refused. Nothing was changed or journaled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharBalloonError {
    /// `report.dialect_missing`: the drawing's dialect was not stated (`REQ-004`).
    DialectMissing,
    /// `report.dialect_conflict`: the plan or tenant hands down a governing spec of the other
    /// dialect (`REQ-007`).
    DialectConflict { given: Dialect, inherited: Dialect },
    /// `report.char_type_unsupported`: the model has no place for the requirement of this kind
    /// (`REQ-005`).
    CharTypeUnsupported { kind: &'static str },
    /// `report.nominal_missing`: a dimension with deviations, a fit or no tolerance, but without a
    /// nominal (`REQ-008`).
    NominalMissing,
    /// `report.bad_params`: a malformed parameter of this command.
    BadParams(&'static str),
    /// `report.store_invalid`: a recorded event that cannot be read.
    Event(&'static str),
    /// From `gdt.create_characteristic@1`, unchanged.
    Char(CharError),
    /// From the balloon register, unchanged.
    Register(RegisterError),
}

impl CharBalloonError {
    /// Stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            CharBalloonError::DialectMissing => "report.dialect_missing",
            CharBalloonError::DialectConflict { .. } => "report.dialect_conflict",
            CharBalloonError::CharTypeUnsupported { .. } => "report.char_type_unsupported",
            CharBalloonError::NominalMissing => "report.nominal_missing",
            CharBalloonError::BadParams(_) => "report.bad_params",
            CharBalloonError::Event(_) => "report.store_invalid",
            CharBalloonError::Char(e) => e.code(),
            CharBalloonError::Register(e) => e.code(),
        }
    }
}

impl fmt::Display for CharBalloonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CharBalloonError::DialectMissing | CharBalloonError::NominalMissing => f.write_str(self.code()),
            CharBalloonError::DialectConflict { given, inherited } => {
                write!(f, "{}: given {}, inherited {}", self.code(), dialect_wire(*given), dialect_wire(*inherited))
            }
            CharBalloonError::CharTypeUnsupported { kind } => write!(f, "{}: {kind}", self.code()),
            CharBalloonError::BadParams(why) | CharBalloonError::Event(why) => write!(f, "{}: {why}", self.code()),
            CharBalloonError::Char(e) => fmt::Display::fmt(e, f),
            CharBalloonError::Register(e) => fmt::Display::fmt(e, f),
        }
    }
}

impl std::error::Error for CharBalloonError {}

impl From<CharError> for CharBalloonError {
    fn from(e: CharError) -> CharBalloonError {
        CharBalloonError::Char(e)
    }
}

impl From<RegisterError> for CharBalloonError {
    fn from(e: RegisterError) -> CharBalloonError {
        CharBalloonError::Register(e)
    }
}
