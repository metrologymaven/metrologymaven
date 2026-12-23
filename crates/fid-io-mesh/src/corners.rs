//! Finds the vertex that is already at a corner, for formats that write the corners of every triangle.
use fid_io_reg::{Budget, IoError, LimitKind, Position};
use std::hash::{BuildHasher, RandomState};

/// The places of the vertices that were kept so far. It holds their numbers only; the caller has the
/// coordinates. The order in which corners come decides the result, never the hash, whose key is another
/// in each run so that no file can be made to collide.
#[derive(Debug, Default)]
pub(crate) struct Corners {
    /// Half of the hash and the number of the vertex plus one, or 0. A power of two of them.
    slots: Vec<Slot>,
    /// The slots used last. The corners of neighbouring triangles mostly stand near each other in a file,
    /// and this fits into the cache of the processor, which the slots of a large mesh do not.
    recent: Vec<Slot>,
    hasher: RandomState,
}

type Slot = (u32, u32);
const RECENT: usize = 1 << 14;

/// Equal coordinates have equal keys: adding 0.0 makes the two zeros one.
fn key(p: [f64; 3]) -> [u64; 3] {
    p.map(|x| (x + 0.0).to_bits())
}

impl Corners {
    /// The number of the vertex at `p`, or `kept` when there is none, which is then the number of the one
    /// that the caller has to add. `at` gives the coordinates of the `kept` vertices.
    pub(crate) fn number(
        &mut self,
        p: [f64; 3],
        kept: u64,
        at: impl Fn(u64) -> Option<[f64; 3]>,
        budget: &mut Budget,
        pos: Position,
    ) -> Result<u64, IoError> {
        if kept.saturating_mul(2) >= self.slots.len() as u64 {
            self.grow(budget, pos)?;
        }
        let hash = self.hasher.hash_one(key(p)) as u32;
        let here = |slot: Slot| {
            let n = u64::from(slot.1).checked_sub(1).filter(|_| slot.0 == hash)?;
            at(n).is_some_and(|q| key(q) == key(p)).then_some(n)
        };
        let recent = self.recent.get_mut(hash as usize % RECENT);
        if let Some(n) = recent.as_ref().and_then(|slot| here(**slot)) {
            return Ok(n);
        }
        let last = self.slots.len() - 1;
        let mut i = hash as usize & last;
        while let Some(slot) = self.slots.get_mut(i) {
            let found = here(*slot);
            if found.is_some() || slot.1 == 0 {
                if found.is_none() {
                    let next = u32::try_from(kept).ok().and_then(|n| n.checked_add(1));
                    let most =
                        IoError::LimitExceeded { limit: LimitKind::Elements, value: u64::from(u32::MAX), at: pos };
                    *slot = (hash, next.ok_or(most)?);
                }
                if let Some(recent) = recent {
                    *recent = *slot;
                }
                return Ok(found.unwrap_or(kept));
            }
            i = (i + 1) & last;
        }
        Err(IoError::Malformed { at: pos, reason: "corner_table" })
    }

    fn grow(&mut self, budget: &mut Budget, pos: Position) -> Result<(), IoError> {
        let len = self.slots.len().saturating_mul(2).max(1 << 10);
        budget.charge_alloc((len as u64).saturating_mul(8), pos)?;
        let mut slots = Vec::new();
        let full = |_| IoError::LimitExceeded { limit: LimitKind::Alloc, value: budget.limits().alloc(), at: pos };
        slots.try_reserve_exact(len).map_err(full)?;
        slots.resize(len, (0, 0));
        self.recent.resize(RECENT, (0, 0));
        for slot in std::mem::take(&mut self.slots).into_iter().filter(|slot| slot.1 > 0) {
            let mut i = slot.0 as usize & (len - 1);
            while let Some(place) = slots.get_mut(i) {
                if place.1 == 0 {
                    *place = slot;
                    break;
                }
                i = (i + 1) & (len - 1);
            }
        }
        self.slots = slots;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_io_reg::{LimitRequest, Principal};

    /// The same numbers as with a list that is searched from the start.
    #[test]
    fn corners_are_numbered_by_their_first_use() {
        let mut budget = Budget::new(Principal::Human, &Default::default()).unwrap();
        let (mut corners, mut kept) = (Corners::default(), Vec::<[f64; 3]>::new());
        let mut state = 7u64;
        for _ in 0..6000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let [a, b] = [state >> 40 & 63, state >> 50 & 31].map(|n| n as f64 * 0.1 - 1.6);
            let p = [a, -0.0 * a, b];
            let wanted = kept.iter().position(|q| *q == p).unwrap_or(kept.len()) as u64;
            let n = kept.len() as u64;
            let got = corners.number(p, n, |i| kept.get(i as usize).copied(), &mut budget, Position::byte(0)).unwrap();
            assert_eq!(got, wanted);
            if got == n {
                kept.push(p);
            }
        }
        assert!(kept.len() > 1500);
        let tight = LimitRequest::default().alloc(1000);
        let mut budget = Budget::new(Principal::Human, &tight).unwrap();
        assert!(Corners::default().number([0.; 3], 0, |_| None, &mut budget, Position::byte(0)).is_err());
    }
}
