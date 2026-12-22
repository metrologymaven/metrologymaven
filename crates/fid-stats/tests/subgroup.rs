//! RPT.STATS.SPC.SUB acceptance and partition tests.

use fid_num::rng::{Address, Cursor};
use fid_stats::{
    subgroup, subgroup_stats, subgroup_with_gaps, StatsError,
    SubgroupExclusion::{IncompleteSubgroup, OversizedSubgroup},
    SubgroupMode::{ByPiece, FixedSize, Individuals},
    Subgrouping,
};

#[test]
fn fixed_size_keeps_the_short_tail_as_one_exclusion() -> Result<(), StatsError> {
    let partition = subgroup(&[(); 23], FixedSize(5))?;
    assert_eq!(partition.mode, FixedSize(5));
    assert_eq!(
        partition.groups,
        [vec![0, 1, 2, 3, 4], vec![5, 6, 7, 8, 9], vec![10, 11, 12, 13, 14], vec![15, 16, 17, 18, 19]]
    );
    assert_eq!(partition.excluded, [(vec![20, 21, 22], IncompleteSubgroup)]);
    assert_eq!(IncompleteSubgroup.as_str(), "INCOMPLETE_SUBGROUP");
    Ok(())
}

#[test]
fn by_piece_preserves_first_appearance_and_excludes_whole_pieces() -> Result<(), StatsError> {
    let keys: Vec<_> = include_str!("../../../fixtures/rpt/stats/spc_by_piece/pieces.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .flat_map(str::split_ascii_whitespace)
        .collect();
    let partition = subgroup(&keys, ByPiece(3))?;
    assert_eq!(partition.groups, [vec![0, 11, 15], vec![1, 6, 14], vec![3, 10, 13], vec![5, 7, 16]]);
    assert_eq!(partition.excluded, [(vec![2, 9], IncompleteSubgroup), (vec![4, 8, 12, 17], OversizedSubgroup)]);
    assert_eq!(OversizedSubgroup.as_str(), "OVERSIZED_SUBGROUP");
    Ok(())
}

#[test]
fn individuals_and_composite_piece_ids() -> Result<(), StatsError> {
    let keys = [("b", 1), ("a", 1), ("b", 1), ("a", 1)];
    let single = subgroup(&keys, Individuals)?;
    assert_eq!(single.mode.size()?, 1);
    assert_eq!(single.groups, [vec![0], vec![1], vec![2], vec![3]]);
    assert!(single.excluded.is_empty());
    assert_eq!(subgroup(&keys, ByPiece(2))?.groups, [vec![0, 2], vec![1, 3]]);
    Ok(())
}

#[test]
fn size_boundaries_are_checked_even_without_entries() -> Result<(), StatsError> {
    for n in [0, 1, 26, u8::MAX] {
        let error = StatsError::SubgroupSizeUnsupported { n };
        assert_eq!(error.code(), "stats.subgroup_size_unsupported");
        for mode in [FixedSize(n), ByPiece(n)] {
            assert_eq!(subgroup::<()>(&[], mode), Err(error));
        }
    }
    for mode in [Individuals, FixedSize(2), FixedSize(25), ByPiece(2), ByPiece(25)] {
        let empty = subgroup::<()>(&[], mode)?;
        assert!(empty.groups.is_empty() && empty.excluded.is_empty());
    }
    for mode in [FixedSize(25), ByPiece(25)] {
        let full = subgroup(&[(); 25], mode)?;
        assert_eq!(full.groups, [(0..25).collect::<Vec<u32>>()]);
        assert!(full.excluded.is_empty());
    }
    Ok(())
}

#[test]
#[cfg(target_pointer_width = "64")]
fn reject_unrepresentable_counts_before_allocating_groups() {
    // A zero-sized key exercises the length guard without allocating billions of entries.
    let pieces = [(); u32::MAX as usize + 1];
    for mode in [Individuals, FixedSize(5), ByPiece(5)] {
        assert_eq!(subgroup(&pieces, mode), Err(StatsError::TooManyPoints));
    }
}

#[test]
fn seeded_partitions_cover_every_entry_exactly_once() -> Result<(), StatsError> {
    let mut rng = Cursor::new(Address { seed: 3, stream: 0 }, 0);
    for case in 0..1000 {
        let count = (rng.next_u64() % 501) as u32;
        let n = 2 + (rng.next_u64() % 24) as u8;
        let mode = match rng.next_u64() % 3 {
            0 => Individuals,
            1 => FixedSize(n),
            _ => ByPiece(n),
        };
        let keys: Vec<_> = (0..count).map(|_| rng.next_u64() % 23).collect();
        let partition = subgroup(&keys, mode)?;
        assert_eq!(partition, subgroup(&keys, mode)?, "repeat {case}");
        let size = usize::from(mode.size()?);
        assert!(partition.groups.iter().all(|group| group.len() == size));
        for (group, reason) in &partition.excluded {
            assert!(!group.is_empty());
            match reason {
                IncompleteSubgroup => assert!(group.len() < size),
                OversizedSubgroup => assert!(group.len() > size && matches!(mode, ByPiece(_))),
            }
        }
        let excluded = partition.excluded.iter().map(|(group, _)| group);
        let mut indices: Vec<_> = partition.groups.iter().chain(excluded).flatten().copied().collect();
        indices.sort_unstable();
        assert_eq!(indices, (0..count).collect::<Vec<_>>(), "case {case} {mode:?}");
    }
    Ok(())
}

/// D-097. Reading 3 of 15 is excluded: its block is left out, and the later ones keep their members.
#[test]
fn an_excluded_reading_takes_its_own_block_and_no_other() -> Result<(), StatsError> {
    let partition = subgroup_with_gaps(&[(); 14], &[2], FixedSize(5))?;
    assert_eq!(partition.groups, [vec![4, 5, 6, 7, 8], vec![9, 10, 11, 12, 13]]);
    assert_eq!(partition.excluded, [(vec![0, 1, 2, 3], IncompleteSubgroup)]);
    // A whole block, the first reading, the last one and one behind the short tail.
    let partition = subgroup_with_gaps(&[(); 7], &[0, 2, 2, 2, 7], FixedSize(3))?;
    assert_eq!(partition.groups, [vec![2, 3, 4]]);
    assert_eq!(partition.excluded, [(vec![0, 1], IncompleteSubgroup), (vec![5, 6], IncompleteSubgroup)]);
    for gaps in [&[3, 2][..], &[8]] {
        assert_eq!(subgroup_with_gaps(&[(); 7], gaps, FixedSize(3)), Err(StatsError::InvalidSubgrouping));
    }
    Ok(())
}

/// D-097. No moving range spans an excluded reading.
#[test]
fn a_moving_range_needs_two_readings_in_succession() -> Result<(), StatsError> {
    let groups = subgroup_with_gaps(&[(); 5], &[2, 5], Individuals)?;
    let stats = subgroup_stats(&[1., 2., 100., 103., 101.], &groups)?;
    assert_eq!(stats.moving_ranges(), [1., 3., 2.]);
    assert_eq!(stats.moving_range_ends(), [1, 3, 4]);
    assert_eq!(stats.mrbar(), Some(2.));
    let apart = subgroup_stats(&[1., 2.], &subgroup_with_gaps(&[(); 2], &[1], Individuals)?)?;
    assert!(apart.moving_ranges().is_empty() && apart.mrbar().is_none());
    // The statistics follow the gaps, so a partition without them does not pass for one with them.
    let shifted = Subgrouping { gaps: vec![], ..subgroup_with_gaps(&[(); 9], &[2], FixedSize(5))? };
    assert_eq!(subgroup_stats(&[0.; 9], &shifted), Err(StatsError::InvalidSubgrouping));
    Ok(())
}
