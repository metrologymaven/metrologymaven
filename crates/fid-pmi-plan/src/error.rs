#![forbid(unsafe_code)]

//! Error taxonomy for `fid-pmi-plan`.

use std::fmt;

/// Typed errors returned by the AP242 PMI plan & QIF 3.0 compiler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PmiPlanError {
    /// STEP Part-21 parsing failed.
    StepParse(String),
    /// STEP header/unit context resolution failed.
    Header(String),
    /// AP242 PMI graph extraction failed.
    Pmi(String),
    /// QIF 3.0 XML emission, schema validation, or lossless QIF-JSON round-trip failed.
    Qif(String),
    /// `fid-program` emission or static flow analysis failed.
    Program(String),
    /// Canonical JSON encoding or ID derivation failed.
    Canonical(String),
    /// Resource or limit budget configuration failed.
    Budget(String),
}

impl PmiPlanError {
    /// Stable machine-readable snake_case error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::StepParse(_) => "pmi_plan.step_parse",
            Self::Header(_) => "pmi_plan.header",
            Self::Pmi(_) => "pmi_plan.pmi",
            Self::Qif(_) => "pmi_plan.qif",
            Self::Program(_) => "pmi_plan.program",
            Self::Canonical(_) => "pmi_plan.canonical",
            Self::Budget(_) => "pmi_plan.budget",
        }
    }
}

impl fmt::Display for PmiPlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StepParse(m) => write!(f, "{}: {m}", self.code()),
            Self::Header(m) => write!(f, "{}: {m}", self.code()),
            Self::Pmi(m) => write!(f, "{}: {m}", self.code()),
            Self::Qif(m) => write!(f, "{}: {m}", self.code()),
            Self::Program(m) => write!(f, "{}: {m}", self.code()),
            Self::Canonical(m) => write!(f, "{}: {m}", self.code()),
            Self::Budget(m) => write!(f, "{}: {m}", self.code()),
        }
    }
}

impl std::error::Error for PmiPlanError {}
