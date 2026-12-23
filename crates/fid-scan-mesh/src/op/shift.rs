//! How far earlier steps displaced the surface, triangle by triangle (REQ-SCAN.MESHOP.PROV-007).
use super::{MeshOpError, VerifiedMeshView};
use fid_types::Digest;

/// Most steps kept apart. Beyond it the two oldest are added up over the whole mesh.
pub const MAX_SHIFTS: usize = 16;

/// The displacement of one step. The surface at a place was displaced by at most the largest `amount` of
/// the triangles whose `reach` contains the place.
#[derive(Debug, Clone, PartialEq)]
pub struct Shift {
    pub(super) key: Digest,
    pub(super) amount: Vec<f64>,
    pub(super) reach: Vec<f64>,
    pub(super) everywhere: f64,
}

fn blank(n: u64) -> Result<Vec<f64>, MeshOpError> {
    let n = usize::try_from(n).map_err(|_| MeshOpError::AllocationFailed)?;
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| MeshOpError::AllocationFailed)?;
    v.resize(n, 0.);
    Ok(v)
}
fn larger(slot: Option<&mut f64>, v: f64) {
    if let Some(slot) = slot.filter(|s| v > **s) {
        *slot = v;
    }
}

impl Shift {
    /// No displacement of a mesh with `triangles` triangles. The same step of two branches has one `key`.
    pub fn new(key: Digest, triangles: u64) -> Result<Shift, MeshOpError> {
        Ok(Shift { key, amount: blank(triangles)?, reach: blank(triangles)?, everywhere: 0. })
    }
    /// At least `amount` for triangle `t`, counting within `reach` of it, both in metres. A value that is
    /// not finite counts everywhere.
    pub fn raise(&mut self, t: u64, amount: f64, reach: f64) {
        if !(amount.is_finite() && reach.is_finite()) {
            self.everywhere = f64::INFINITY;
            return;
        }
        let Ok(t) = usize::try_from(t) else { return };
        if amount > 0. {
            larger(self.amount.get_mut(t), amount);
            larger(self.reach.get_mut(t), reach);
        }
    }
    /// The displacement and reach of triangle `t`, zero when there is none.
    pub fn at(&self, t: u64) -> (f64, f64) {
        let get = |v: &[f64]| usize::try_from(t).ok().and_then(|t| v.get(t).copied()).unwrap_or(0.);
        (get(&self.amount), get(&self.reach))
    }
    pub(super) fn key(&self) -> &Digest {
        &self.key
    }
    pub(super) fn name(&mut self, key: Digest) {
        self.key = key;
    }
    /// A displacement whose place is not known.
    pub fn everywhere(&self) -> f64 {
        self.everywhere
    }
    pub fn is_some(&self) -> bool {
        self.everywhere > 0. || self.amount.iter().any(|a| *a > 0.)
    }
    fn largest(&self) -> f64 {
        self.amount.iter().fold(0., |m, a| if *a > m { *a } else { m }) + self.everywhere
    }
}

/// The shifts of the output while it is built.
#[derive(Debug)]
pub(super) struct Carried {
    /// The steps of all inputs, each once.
    out: Vec<Shift>,
    /// For every input the position of each of its steps in `out`.
    slots: Vec<Vec<usize>>,
    /// What the operation itself declares beside the motion of its vertices.
    raised: Vec<(u64, f64, f64)>,
}
impl Carried {
    pub fn new(inputs: &[VerifiedMeshView<'_>]) -> Result<Carried, MeshOpError> {
        let mut out: Vec<Shift> = Vec::new();
        let mut slots = Vec::new();
        for v in inputs {
            let mut own = Vec::new();
            for s in v.view().shifts {
                let at = match out.iter().position(|o| o.key == s.key) {
                    Some(at) => at,
                    None => {
                        out.push(Shift::new(s.key, 0)?);
                        out.len() - 1
                    }
                };
                if let Some(o) = out.get_mut(at) {
                    larger(Some(&mut o.everywhere), s.everywhere);
                }
                own.push(at);
            }
            slots.push(own);
        }
        Ok(Carried { out, slots, raised: Vec::new() })
    }
    /// Output triangle `t` has the shifts of triangle `source` of `input`, whose reach grows by `extra`.
    pub fn follow(&mut self, view: &[Shift], input: usize, source: u64, t: u64, extra: f64) -> Result<(), MeshOpError> {
        let Ok(at) = usize::try_from(t) else { return Err(MeshOpError::AllocationFailed) };
        for (s, slot) in view.iter().zip(self.slots.get(input).into_iter().flatten()) {
            let (amount, reach) = s.at(source);
            let Some(o) = self.out.get_mut(*slot).filter(|_| amount > 0.) else { continue };
            for v in [&mut o.amount, &mut o.reach] {
                if v.len() <= at {
                    v.try_reserve(at + 1 - v.len()).map_err(|_| MeshOpError::AllocationFailed)?;
                    v.resize(at + 1, 0.);
                }
            }
            o.raise(t, amount, reach + extra);
        }
        Ok(())
    }
    pub fn raise(&mut self, t: u64, amount: f64, reach: f64) -> Result<(), MeshOpError> {
        super::grow(&mut self.raised)?;
        self.raised.push((t, amount, reach));
        Ok(())
    }
    /// The shifts of the finished output: those of the inputs, whose reach grows with this step, and that
    /// of the step itself. `moved` is the motion of every output vertex.
    pub fn finish(mut self, key: Digest, triangles: &[[u64; 3]], moved: &[f64]) -> Result<Vec<Shift>, MeshOpError> {
        let n = triangles.len() as u64;
        let mut own = Shift::new(key, n)?;
        for (t, corners) in triangles.iter().enumerate() {
            for v in corners {
                let d = usize::try_from(*v).ok().and_then(|v| moved.get(v).copied()).unwrap_or(0.);
                own.raise(t as u64, d, d);
            }
        }
        for (t, amount, reach) in &self.raised {
            own.raise(*t, *amount, *reach);
        }
        for s in &mut self.out {
            s.amount.resize(triangles.len(), 0.);
            s.reach.resize(triangles.len(), 0.);
            for (reach, d) in s.reach.iter_mut().zip(&own.amount).filter(|(r, _)| **r > 0.) {
                *reach += d;
            }
        }
        self.out.push(own);
        self.out.retain(Shift::is_some);
        while self.out.len() > MAX_SHIFTS {
            let old = self.out.remove(0);
            if let Some(first) = self.out.first_mut() {
                first.everywhere = first.largest() + old.largest();
                first.amount.fill(0.);
                first.reach.fill(0.);
            }
        }
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_steps_are_added_up_and_never_lost() {
        let tri = [[0, 1, 2]];
        let key = |k: u8| Digest::from_bytes([k; 32]);
        let mut shifts: Vec<Shift> = Vec::new();
        for k in 0..40 {
            let mut c = Carried { out: Vec::new(), slots: vec![(0..shifts.len()).collect()], raised: Vec::new() };
            c.out = shifts.iter().filter_map(|s| Shift::new(s.key, 0).ok()).collect();
            for (o, s) in c.out.iter_mut().zip(&shifts) {
                o.everywhere = s.everywhere;
            }
            assert_eq!(c.follow(&shifts, 0, 0, 0, 0.), Ok(()));
            shifts = c.finish(key(k), &tri, &[1., 0., 0.]).unwrap_or_default();
            assert!(shifts.len() <= MAX_SHIFTS);
            let sum: f64 = shifts.iter().map(|s| s.at(0).0 + s.everywhere()).sum();
            assert_eq!(sum, f64::from(k) + 1.);
        }
    }
}
