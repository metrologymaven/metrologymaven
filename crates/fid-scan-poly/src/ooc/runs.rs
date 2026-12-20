//! Sorted run storage and deterministic pairwise reduction. A host can
//! provide anonymous scratch without the kernel opening files or paths.
use super::{Budget, PolyError, Result};

/// Original source indices in ascending order and their joint vote count.
pub type Vote = ([u64; 3], u8);

/// A sequential run. Storage sees already ordered, counted rows. Its
/// resident bound must cover both writing and reading up to 'upper' rows.
/// No final run is ever copied into a second vector of source triples.
pub trait VoteStore: Sized {
    fn resident_bound(upper: usize) -> u64;
    fn create(upper: usize) -> Result<Self>;
    fn append(&mut self, value: Vote) -> Result<()>;
    fn into_votes(self, count: usize) -> Result<impl Iterator<Item = Result<Vote>>>;
}

// Standalone kernel users without an external backend get a strictly
// budgeted in-memory fallback. The command adapter uses external runs.
impl VoteStore for Vec<Vote> {
    fn resident_bound(upper: usize) -> u64 {
        (upper as u64).saturating_mul(std::mem::size_of::<Vote>() as u64).saturating_add(128)
    }
    fn create(upper: usize) -> Result<Self> {
        let mut v = Vec::new();
        v.try_reserve_exact(upper).map_err(|_| PolyError::Allocation)?;
        Ok(v)
    }
    fn append(&mut self, value: Vote) -> Result<()> {
        if self.len() == self.capacity() {
            return Err(PolyError::Inconsistent);
        }
        self.push(value);
        Ok(())
    }
    fn into_votes(self, count: usize) -> Result<impl Iterator<Item = Result<Vote>>> {
        if self.len() != count {
            return Err(PolyError::Inconsistent);
        }
        Ok(self.into_iter().map(Ok))
    }
}

pub(super) struct Run<R> {
    store: R,
    pub(super) len: usize,
    pub(super) bytes: u64,
}
impl<R: VoteStore> Run<R> {
    fn allocate(upper: usize, budget: Budget, resident: u64) -> Result<Self> {
        let bytes = R::resident_bound(upper);
        budget.check(resident.saturating_add(bytes))?;
        Ok(Self { store: R::create(upper)?, len: 0, bytes })
    }
    fn append(&mut self, value: Vote) -> Result<()> {
        self.store.append(value)?;
        self.len = self.len.checked_add(1).ok_or(PolyError::Allocation)?;
        Ok(())
    }
    pub(super) fn into_votes(self) -> Result<impl Iterator<Item = Result<Vote>>> {
        self.store.into_votes(self.len)
    }

    /// Only two current rows are needed. Input runs remain charged until
    /// exhausted and dropped. Neither run is materialized when reading back.
    fn merge(self, other: Self, budget: Budget, resident: u64) -> Result<Self> {
        let total = self.len.checked_add(other.len).ok_or(PolyError::Allocation)?;
        let mut out = Self::allocate(total, budget, resident.saturating_add(self.bytes).saturating_add(other.bytes))?;
        let mut left = self.into_votes()?;
        let mut right = other.into_votes()?;
        let mut a = left.next().transpose()?;
        let mut b = right.next().transpose()?;
        while let (Some(x), Some(y)) = (a, b) {
            match x.0.cmp(&y.0) {
                std::cmp::Ordering::Less => {
                    out.append(x)?;
                    a = left.next().transpose()?;
                }
                std::cmp::Ordering::Greater => {
                    out.append(y)?;
                    b = right.next().transpose()?;
                }
                std::cmp::Ordering::Equal => {
                    let count = x.1.checked_add(y.1).filter(|&c| c <= 3).ok_or(PolyError::Inconsistent)?;
                    out.append((x.0, count))?;
                    a = left.next().transpose()?;
                    b = right.next().transpose()?;
                }
            }
        }
        if let Some(x) = a {
            out.append(x)?;
        }
        if let Some(y) = b {
            out.append(y)?;
        }
        for row in left.chain(right) {
            out.append(row?)?;
        }
        Ok(out)
    }
}

/// One sequential run per occupied binary level. The native backend holds
/// O(log tiles) file handles and buffers, independent of the vote count.
pub(super) struct Runs<R> {
    levels: Vec<Option<Run<R>>>,
    bytes: u64,
}
impl<R: VoteStore> Runs<R> {
    pub(super) fn new() -> Self {
        Self { levels: Vec::new(), bytes: 0 }
    }
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(super) fn push(&mut self, mut votes: Vec<Vote>, budget: Budget, base: u64) -> Result<()> {
        if votes.is_empty() {
            return Ok(());
        }
        votes.sort_unstable_by_key(|v| v.0);
        let mut n = 0;
        for i in 0..votes.len() {
            if n > 0 && votes[n - 1].0 == votes[i].0 {
                if votes[n - 1].1 >= 3 {
                    return Err(PolyError::Inconsistent);
                }
                votes[n - 1].1 += 1;
            } else {
                votes[n] = votes[i];
                n += 1;
            }
        }
        let tile_bytes = Vec::<Vote>::resident_bound(votes.capacity());
        let mut run = Run::<R>::allocate(n, budget, base.saturating_add(self.bytes).saturating_add(tile_bytes))?;
        for row in votes.into_iter().take(n) {
            run.append(row)?;
        }
        for slot in &mut self.levels {
            let Some(other) = slot.take() else {
                self.bytes += run.bytes;
                *slot = Some(run);
                return Ok(());
            };
            self.bytes -= other.bytes;
            run = other.merge(run, budget, base.saturating_add(self.bytes))?;
        }
        self.bytes += run.bytes;
        self.levels.push(Some(run));
        Ok(())
    }

    pub(super) fn finish(self, budget: Budget, base: u64) -> Result<Run<R>> {
        let mut retained = self.bytes;
        let mut result: Option<Run<R>> = None;
        for run in self.levels.into_iter().flatten() {
            retained -= run.bytes;
            result = Some(match result {
                None => run,
                Some(prev) => prev.merge(run, budget, base.saturating_add(retained))?,
            });
        }
        match result {
            Some(run) => Ok(run),
            None => Run::allocate(0, budget, base),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_includes_both_inputs_and_the_next_merge_destination() -> Result<()> {
        let budget = Budget::default();
        let mut left = Run::<Vec<Vote>>::allocate(1, budget, 0)?;
        let mut right = Run::<Vec<Vote>>::allocate(1, budget, 0)?;
        left.append(([0, 1, 2], 2))?;
        right.append(([0, 1, 2], 1))?;
        let base = 512;
        let required = base + left.bytes + right.bytes + Vec::<Vote>::resident_bound(2);
        let limit = required - 1;
        assert!(matches!(left.merge(right,Budget{bytes:limit,..budget},base),
            Err(PolyError::BudgetExceeded{needed,limit:l}) if needed==required && l==limit));
        Ok(())
    }
    #[test]
    fn incomplete_binary_levels_reduce_duplicate_triples_once() -> Result<()> {
        let mut runs = Runs::<Vec<Vote>>::new();
        for i in 0..17 {
            let owner = i / 3;
            runs.push(vec![([owner, 100, 200], 1), ([i, 300, 400], 1)], Budget::default(), 0)?;
        }
        let merged = runs.finish(Budget::default(), 0)?;
        assert_eq!(merged.len, 23);
        let rows = merged.into_votes()?.collect::<Result<Vec<_>>>()?;
        assert!(rows.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(rows.iter().map(|r| r.1 as u64).sum::<u64>(), 34);
        assert_eq!(rows.iter().filter(|r| r.1 == 3).count(), 5);
        Ok(())
    }
}
