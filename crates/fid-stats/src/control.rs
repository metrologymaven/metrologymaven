//! Typed command for RPT.STATS.SPC.LIM. The surface adapter owns argument parsing
//! and canonical JSON. Only the reader may resolve data-set IDs. The chart method
//! follows Shewhart (1931), using the review status of the actual table row.

use crate::{
    constants, limits, subgroup_stats, subgroup_with_gaps, ChartType, LimitValues, ReviewStatus, SpcConstants,
    StatsError, SubgroupExclusion, SubgroupMode,
};
use fid_types::Digest;
use std::{borrow::Cow, fmt};

pub const COMPUTE_LIMITS: &str = "stats.compute_limits@1";
pub const LIMITS_ALGORITHM_ID: &str = "stats.spc.limits@2.0.0";
/// Proposed minimum, awaiting expert review.
pub const DEFAULT_MIN_SUBGROUPS: u32 = 20;

/// A projection of the materialised data set, restricted to the fields needed by SPC.
/// Entries are in data-set order, after data-set exclusions. A piece spans one
/// project and run, so identical run names in different projects stay distinct.
#[derive(Debug, Clone)]
pub struct Entry {
    pub record: String,
    pub piece: (String, String),
    pub value: f64,
}

#[derive(Debug, Clone)]
pub struct CharData {
    pub characteristic: String,
    pub unit: String,
    pub entries: Vec<Entry>,
    /// The places of readings that a user excluded, as [`crate::subgroup_with_gaps`] takes them.
    pub gaps: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct DataSet {
    pub digest: Digest,
    pub chars: Vec<CharData>,
}

/// The materialiser supplies the digest of the full data set, not a hash of one column.
pub trait DataSetReader {
    fn materialise(&self, id: &str) -> Result<DataSet, StatsError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRef {
    pub id: Cow<'static, str>,
    pub version: Cow<'static, str>,
    pub status: ReviewStatus,
}

impl From<&SpcConstants> for TableRef {
    fn from(k: &SpcConstants) -> Self {
        Self { id: k.table_id.into(), version: k.table_version.into(), status: k.review }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ComputeLimits<'a> {
    pub dataset: &'a str,
    pub characteristic: &'a str,
    pub chart: ChartType,
    pub subgrouping: SubgroupMode,
    pub min_subgroups: Option<u32>,
}

/// Insufficient data has no numeric placeholder, even when the spread would be zero.
#[derive(Debug, Clone, PartialEq)]
pub enum LimitsOrInsufficient {
    Values(LimitValues),
    InsufficientData,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlLimits {
    pub characteristic: String,
    pub unit: String,
    pub chart: ChartType,
    pub n: u8,
    pub k_used: u32,
    pub values: LimitsOrInsufficient,
    pub constants: TableRef,
    /// Of the version that computed the limits, which for frozen ones can be an older one.
    pub algorithm: Cow<'static, str>,
    pub kernel_version: Cow<'static, str>,
    pub dataset_digest: Digest,
    pub subgroups_used: Vec<Vec<u32>>,
    pub subgroups_excluded: Vec<(Vec<u32>, SubgroupExclusion)>,
}

/// The kernel reports indices. At the data-set boundary a non-finite observation
/// must name the offending record, even when its subgroup would be excluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitError {
    Stats(StatsError),
    NonFinite { record: String },
    InvalidMinimum,
}

impl LimitError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Stats(e) => e.code(),
            Self::NonFinite { .. } => "stats.non_finite",
            Self::InvalidMinimum => "stats.invalid_min_subgroups",
        }
    }
}

impl From<StatsError> for LimitError {
    fn from(error: StatsError) -> Self {
        Self::Stats(error)
    }
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stats(e) => e.fmt(f),
            Self::NonFinite { record } => write!(f, "{}: record {record}", self.code()),
            Self::InvalidMinimum => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for LimitError {}

/// Execute the read-only command. Metadata and exclusion accounting survive
/// the minimum-count gate. I-MR always needs at least two individuals for a range.
pub fn compute_limits(reader: &dyn DataSetReader, request: &ComputeLimits<'_>) -> Result<ControlLimits, LimitError> {
    let minimum = request.min_subgroups.unwrap_or(DEFAULT_MIN_SUBGROUPS);
    if minimum == 0 {
        return Err(LimitError::InvalidMinimum);
    }
    let n = request.subgrouping.size()?;
    let k = constants(request.chart.constants_n(n)?)?;
    let dataset = reader.materialise(request.dataset)?;
    let column = dataset
        .chars
        .into_iter()
        .find(|c| c.characteristic == request.characteristic)
        .ok_or(StatsError::CharNotInDataset)?;
    if let Some(entry) = column.entries.iter().find(|e| !e.value.is_finite()) {
        return Err(LimitError::NonFinite { record: entry.record.clone() });
    }
    let pieces: Vec<_> = column.entries.iter().map(|e| &e.piece).collect();
    let groups = subgroup_with_gaps(&pieces, &column.gaps, request.subgrouping)?;
    let k_used = u32::try_from(groups.groups.len()).map_err(|_| StatsError::TooManyPoints)?;
    let values = if k_used < minimum {
        LimitsOrInsufficient::InsufficientData
    } else {
        let data: Vec<_> = column.entries.iter().map(|e| e.value).collect();
        let stats = subgroup_stats(&data, &groups)?;
        match limits(&stats, request.chart, &k) {
            // Individuals with no two readings in succession have no moving range.
            Err(StatsError::InsufficientData) => LimitsOrInsufficient::InsufficientData,
            values => LimitsOrInsufficient::Values(values?),
        }
    };
    Ok(ControlLimits {
        characteristic: column.characteristic,
        unit: column.unit,
        chart: request.chart,
        n,
        k_used,
        values,
        constants: TableRef::from(&k),
        algorithm: LIMITS_ALGORITHM_ID.into(),
        kernel_version: env!("CARGO_PKG_VERSION").into(),
        dataset_digest: dataset.digest,
        subgroups_used: groups.groups,
        subgroups_excluded: groups.excluded,
    })
}
