//! Deterministic control-chart subgroups for one ordered characteristic (RPT.STATS.SPC.SUB).
//! Indices refer to entries remaining after data-set exclusions, before chart exclusions.

use std::collections::BTreeMap;

use crate::{StatsError, SPC_MAX_N, SPC_MIN_N};

/// How to partition the entries of a characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubgroupMode {
    /// Plot each entry separately, including repeats on the same piece.
    Individuals,
    /// Take consecutive blocks of the requested size.
    FixedSize(u8),
    /// Take all entries of each piece together, even when interleaved.
    ByPiece(u8),
}

impl SubgroupMode {
    /// Validate against the range covered by the control-chart constants table.
    pub fn size(self) -> Result<u8, StatsError> {
        match self {
            Self::Individuals => Ok(1),
            Self::FixedSize(n) | Self::ByPiece(n) if (SPC_MIN_N..=SPC_MAX_N).contains(&n) => Ok(n),
            Self::FixedSize(n) | Self::ByPiece(n) => Err(StatsError::SubgroupSizeUnsupported { n }),
        }
    }
}

/// Reason a whole group is omitted from the chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubgroupExclusion {
    /// Too few entries, including a short final block.
    IncompleteSubgroup,
    /// More entries for this piece than the requested size.
    OversizedSubgroup,
}

impl SubgroupExclusion {
    /// Stable code for a reported exclusion.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IncompleteSubgroup => "INCOMPLETE_SUBGROUP",
            Self::OversizedSubgroup => "OVERSIZED_SUBGROUP",
        }
    }
}

/// A partition of the zero-based entry indices. Both lists are in order of first occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subgrouping {
    /// Validated mode used for the partition.
    pub mode: SubgroupMode,
    /// Complete subgroups, each in data-set order.
    pub groups: Vec<Vec<u32>>,
    /// Every excluded subgroup, with all its indices and the reason.
    pub excluded: Vec<(Vec<u32>, SubgroupExclusion)>,
}

/// Partition one key per used entry. The key can be a borrowed (project, run) pair.
/// Key order serves only for lookup and cannot change the order of the subgroups.
pub fn subgroup<K: Ord>(pieces: &[K], mode: SubgroupMode) -> Result<Subgrouping, StatsError> {
    let n = mode.size()?;
    let count = u32::try_from(pieces.len()).map_err(|_| StatsError::TooManyPoints)?;
    let mut groups = Vec::new();
    let mut excluded = Vec::new();
    if let SubgroupMode::ByPiece(_) = mode {
        // Delay the size check until the last occurrence. A late repeat can turn a complete
        // subgroup into an oversized one, excluding the entire piece.
        let mut positions = BTreeMap::new();
        for (index, piece) in (0..count).zip(pieces) {
            let position = positions.entry(piece).or_insert_with(|| {
                let slot = groups.len();
                groups.push(Vec::new());
                slot
            });
            groups.get_mut(*position).ok_or(StatsError::TooManyPoints)?.push(index);
        }
        groups.retain_mut(|group| {
            let reason = match group.len().cmp(&usize::from(n)) {
                std::cmp::Ordering::Equal => return true,
                std::cmp::Ordering::Less => SubgroupExclusion::IncompleteSubgroup,
                std::cmp::Ordering::Greater => SubgroupExclusion::OversizedSubgroup,
            };
            excluded.push((std::mem::take(group), reason));
            false
        });
    } else {
        // Individuals are consecutive blocks of size one.
        let complete = count / u32::from(n) * u32::from(n);
        groups.try_reserve_exact(pieces.len() / usize::from(n)).map_err(|_| StatsError::TooManyPoints)?;
        for first in (0..complete).step_by(usize::from(n)) {
            groups.push((first..first + u32::from(n)).collect());
        }
        if complete < count {
            excluded.push(((complete..count).collect(), SubgroupExclusion::IncompleteSubgroup));
        }
    }
    Ok(Subgrouping { mode, groups, excluded })
}
