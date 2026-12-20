//! D0 per-pair comparisons for MIG.PARALLEL.DIFF.
//! The authored decimal is converted directly to SI, never via a rounded
//! binary representation of either the decimal or the conversion factor.
use fid_gdt::chars::record::{Quantity, ResultRecord};
use fid_geo_frame::{AuthoredQuantity, Unit};
pub use fid_io_res::trans::model::Outcome;
use fid_io_res::trans::model::TranscribedResult;
use std::collections::BTreeSet;

pub const DEFAULT_THRESHOLD: f64 = 0.10;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffError;
impl DiffError {
    pub fn code(self) -> &'static str {
        "diff_invalid_input"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FlagReason {
    OverThreshold,
    DecisionChange,
    DecisionUndecided,
    NoTolerance,
    Incomparable,
}

impl FlagReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OverThreshold => "OVER_THRESHOLD",
            Self::DecisionChange => "DECISION_CHANGE",
            Self::DecisionUndecided => "DECISION_UNDECIDED",
            Self::NoTolerance => "NO_TOLERANCE",
            Self::Incomparable => "INCOMPARABLE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Compared,
    NoTolerance,
    Incomparable,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ZoneWidth {
    Limits { lower: f64, upper: f64 },
    Geometric(f64),
}

impl ZoneWidth {
    fn width(self) -> f64 {
        match self {
            Self::Limits { lower, upper } => upper - lower,
            Self::Geometric(width) => width,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PairInputs {
    pub incumbent: AuthoredQuantity,
    pub ours: Quantity,
    pub zone: Option<ZoneWidth>,
    pub incumbent_decision: Outcome,
    pub our_decision: Outcome,
}

impl PairInputs {
    pub fn from_records(
        inc: &TranscribedResult,
        ours: &ResultRecord,
        zone: Option<ZoneWidth>,
    ) -> Result<Self, DiffError> {
        // Only the untrusted text's escaped view is exposed. Valid numeric
        // literals and unit symbols do not contain any escaped characters.
        let unit = Unit::from_symbol(&inc.unit().ok_or(DiffError)?.escaped()).ok_or(DiffError)?;
        let incumbent = AuthoredQuantity::parse(&inc.value().escaped(), unit).map_err(|_| DiffError)?;
        let our_decision = match ours.decision().outcome() {
            "CONFORMS" => Outcome::Conforms,
            "NONCONFORMS" => Outcome::Nonconforms,
            "INDETERMINATE" => Outcome::Indeterminate,
            "NOT_DECIDABLE" => Outcome::NotDecidable,
            _ => return Err(DiffError),
        };
        Ok(Self { incumbent, ours: ours.value(), zone, incumbent_decision: inc.outcome(), our_decision })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PairDiff {
    pub incumbent_si: Quantity,
    pub ours_si: Quantity,
    pub signed: Option<f64>,
    pub abs: Option<f64>,
    pub fraction: Option<f64>,
    pub status: Status,
    pub flags: BTreeSet<FlagReason>,
}

pub(crate) fn decided(outcome: Outcome) -> bool {
    matches!(outcome, Outcome::Conforms | Outcome::Nonconforms)
}

pub fn diff(pair: PairInputs, threshold: f64) -> Result<PairDiff, DiffError> {
    if !(threshold > 0.0 && threshold <= 1.0) || !pair.incumbent.si().is_finite() || !pair.ours.value().is_finite() {
        return Err(DiffError);
    }
    let unit = match pair.incumbent.unit() {
        Unit::Length(_) => "si:m",
        Unit::Angle(_) => "si:rad",
    };
    let x = pair.incumbent.si();
    let incumbent_si = Quantity::new(if x == 0.0 { 0.0 } else { x }, unit).map_err(|_| DiffError)?;
    let mut result = PairDiff {
        incumbent_si,
        ours_si: pair.ours,
        signed: None,
        abs: None,
        fraction: None,
        status: Status::Compared,
        flags: BTreeSet::new(),
    };
    if pair.ours.unit() != unit {
        result.status = Status::Incomparable;
        result.flags.insert(FlagReason::Incomparable);
        return Ok(result);
    }
    let signed = pair.ours.value() - incumbent_si.value();
    if !signed.is_finite() {
        return Err(DiffError);
    }
    let abs = signed.abs();
    result.abs = Some(abs);
    let (a, b) = (pair.incumbent_decision, pair.our_decision);
    if decided(a) != decided(b) {
        result.flags.insert(FlagReason::DecisionUndecided);
    } else if decided(a) && a != b {
        result.flags.insert(FlagReason::DecisionChange);
    }
    if let Some(width) = pair.zone.map(ZoneWidth::width).filter(|w| w.is_finite() && *w > 0.0) {
        let fraction = abs / width;
        if !fraction.is_finite() {
            return Err(DiffError);
        }
        result.signed = Some(signed);
        result.fraction = Some(fraction);
        // Compare the product itself. Rounding the quotient first can move a boundary.
        let boundary = threshold * width;
        if fid_num::f::total_cmp(abs, boundary).map_err(|_| DiffError)?.is_gt() {
            result.flags.insert(FlagReason::OverThreshold);
        }
    } else {
        result.status = Status::NoTolerance;
        result.flags.insert(FlagReason::NoTolerance);
    }
    Ok(result)
}
