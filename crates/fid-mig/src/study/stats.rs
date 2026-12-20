//! MIG.STUDY.STATS. Deterministic two-pass summaries in pair-ID order.
//! RPT.STATS.DESC is not yet exported by fid-stats. The reduction here
//! uses the same fixed-order fid-num primitives for both measured series.
use crate::parallel::diff::{decided, Outcome, Status};
use fid_num::{f, red};

pub const ALGORITHM: &str = "mig.agree.summary@1.0.0";
const NON_FINITE: &str = "stats.non_finite";

#[derive(Debug, Clone)]
pub struct StudyPair {
    pub pair_id: String,
    pub char_type: String,
    pub quantity_kind: String,
    pub diff_si: Option<f64>,
    pub diff_fraction: Option<f64>,
    pub our_decision: Outcome,
    pub other_decision: Outcome,
    pub status: Status,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Statistic {
    Value(f64),
    InsufficientData,
}

impl Statistic {
    pub fn value(self) -> Option<f64> {
        if let Self::Value(x) = self {
            Some(x)
        } else {
            None
        }
    }
    pub fn status(self) -> Option<&'static str> {
        if self == Self::InsufficientData {
            Some("INSUFFICIENT_DATA")
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub n: usize,
    pub mean: Statistic,
    pub sd: Statistic,
    pub lower: Statistic,
    pub upper: Statistic,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupStats {
    pub char_type: String,
    pub quantity_kind: String,
    pub si: Summary,
    pub fraction: Summary,
    pub agreement: Statistic,
    pub undecided: usize,
    pub excluded_no_tolerance: usize,
    pub excluded_incomparable: usize,
}

fn summary(mut xs: Vec<f64>) -> Result<Summary, &'static str> {
    use Statistic::{InsufficientData as Missing, Value};
    let n = xs.len();
    let mut out = Summary { n, mean: Missing, sd: Missing, lower: Missing, upper: Missing };
    if n == 0 {
        return Ok(out);
    }
    let mean = red::mean(&xs).map_err(|_| NON_FINITE)?;
    out.mean = Value(mean);
    if n >= 2 {
        for x in &mut xs {
            *x -= mean;
        }
        let ss = red::sum_sq(&xs).map_err(|_| NON_FINITE)?;
        let sd = f::sqrt(ss / (n - 1) as f64).map_err(|_| NON_FINITE)?;
        let span = 1.96 * sd;
        let (low, high) = (mean - span, mean + span);
        if !low.is_finite() || !high.is_finite() {
            return Err(NON_FINITE);
        }
        out.sd = Value(sd);
        out.lower = Value(low);
        out.upper = Value(high);
    }
    Ok(out)
}

pub fn agreement(pairs: &[StudyPair]) -> Result<Vec<GroupStats>, &'static str> {
    let mut rows: Vec<_> = pairs.iter().collect();
    rows.sort_by_key(|p| (&p.char_type, &p.quantity_kind, &p.pair_id));
    let mut result = Vec::new();
    for group in rows.chunk_by(|a, b| a.char_type == b.char_type && a.quantity_kind == b.quantity_kind) {
        let Some(first) = group.first() else {
            continue;
        };
        let mut si = Vec::new();
        let mut fractions = Vec::new();
        let (mut both, mut equal, mut no_tol, mut incomparable) = (0usize, 0usize, 0usize, 0usize);
        let mut last = None;
        for p in group {
            if last == Some(&p.pair_id) {
                return Err("stats.duplicate_pair");
            }
            last = Some(&p.pair_id);
            if decided(p.our_decision) && decided(p.other_decision) {
                both += 1;
                equal += usize::from(p.our_decision == p.other_decision);
            }
            match p.status {
                Status::Incomparable => {
                    incomparable += 1;
                    continue;
                }
                Status::NoTolerance => no_tol += 1,
                Status::Compared => fractions.push(p.diff_fraction.ok_or("stats.missing_difference")?),
            }
            si.push(p.diff_si.ok_or("stats.missing_difference")?);
        }
        let agreement =
            if both == 0 { Statistic::InsufficientData } else { Statistic::Value(equal as f64 / both as f64) };
        result.push(GroupStats {
            char_type: first.char_type.clone(),
            quantity_kind: first.quantity_kind.clone(),
            si: summary(si)?,
            fraction: summary(fractions)?,
            agreement,
            undecided: group.len() - both,
            excluded_no_tolerance: no_tol,
            excluded_incomparable: incomparable,
        });
    }
    Ok(result)
}
