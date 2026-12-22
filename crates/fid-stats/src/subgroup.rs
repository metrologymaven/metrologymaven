//! Deterministic control-chart subgroups for one ordered characteristic (RPT.STATS.SPC.SUB).
//! Indices refer to entries remaining after data-set exclusions, before chart exclusions.
//!
//! A subgroup holds readings made under the same conditions, so its members are set when the
//! readings are made. A reading that a user excludes keeps its place as a gap (D-097, provisional):
//! its block loses it, and no other block shifts.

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
    /// The places of excluded readings: for each, in order, the index of the entry that follows it.
    pub gaps: Vec<u32>,
}

impl Subgrouping {
    /// Whether nothing was excluded between this entry and the one before it.
    pub(crate) fn follows_directly(&self, index: u32) -> bool {
        index > 0 && self.gaps.binary_search(&index).is_err()
    }
}

/// Used and excluded blocks of `n` places. The entries come in order, and a gap takes up a place.
type Blocks = (Vec<Vec<u32>>, Vec<(Vec<u32>, SubgroupExclusion)>);

pub(crate) fn blocks(count: u32, gaps: &[u32], n: u8) -> Result<Blocks, StatsError> {
    let (mut used, mut excluded): Blocks = (Vec::new(), Vec::new());
    used.try_reserve_exact(count as usize / usize::from(n)).map_err(|_| StatsError::TooManyPoints)?;
    let mut gaps = gaps.iter().peekable();
    let mut place = 0u64;
    let mut number = 0;
    let mut block = Vec::new();
    let mut close = |block: &mut Vec<u32>| match block.len() {
        0 => {}
        len if len == usize::from(n) => used.push(std::mem::take(block)),
        _ => excluded.push((std::mem::take(block), SubgroupExclusion::IncompleteSubgroup)),
    };
    for index in 0..count {
        while gaps.next_if(|gap| **gap <= index).is_some() {
            place += 1;
        }
        if place / u64::from(n) != number {
            close(&mut block);
            number = place / u64::from(n);
        }
        block.push(index);
        place += 1;
    }
    close(&mut block);
    Ok((used, excluded))
}

/// Partition one key per used entry. The key can be a borrowed (project, run) pair.
/// Key order serves only for lookup and cannot change the order of the subgroups.
pub fn subgroup<K: Ord>(pieces: &[K], mode: SubgroupMode) -> Result<Subgrouping, StatsError> {
    subgroup_with_gaps(pieces, &[], mode)
}

/// [`subgroup`] of entries from which readings were excluded. `gaps` names the place of each
/// excluded reading by the index of the entry that follows it, in order; for one after the last
/// entry that is the number of entries.
pub fn subgroup_with_gaps<K: Ord>(pieces: &[K], gaps: &[u32], mode: SubgroupMode) -> Result<Subgrouping, StatsError> {
    let n = mode.size()?;
    let count = u32::try_from(pieces.len()).map_err(|_| StatsError::TooManyPoints)?;
    if !gaps.is_sorted() || gaps.last().is_some_and(|gap| *gap > count) {
        return Err(StatsError::InvalidSubgrouping);
    }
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
        (groups, excluded) = blocks(count, gaps, n)?;
    }
    Ok(Subgrouping { mode, groups, excluded, gaps: gaps.to_vec() })
}
