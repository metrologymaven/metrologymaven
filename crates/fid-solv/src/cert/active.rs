//! Active-set extraction, candidate enumeration and tie-break order (spec node
//! KRN.SOLV.CERT.AS).
//!
//! [`extract`] reads a converged conic solution of a problem whose constraint rows all lie in
//! the nonnegative orthant (`Ax + s = b`, `s >= 0`) and classifies each row by its slack
//! `s_i` and multiplier `y_i` against the caller's relative thresholds, scaled by recorded
//! data scales (`scale_s = max |b_i|`, or 1 if that is 0; `scale_y = max |y_i|`):
//!
//! - **strongly active**: `s_i <= slack_rel * scale_s` and `y_i >= mult_rel * scale_y` and
//!   `y_i > 0`;
//! - **ambiguous**: `s_i <= slack_rel * scale_s` but not strongly active;
//! - **inactive**: `s_i > slack_rel * scale_s`.
//!
//! The slack test is one-sided: a negative slack (an infeasible iterate) counts as small
//! slack however large its magnitude, so such a row is strongly active or ambiguous, never
//! inactive. A candidate built on it is still only a proposal; recomputation and the KKT
//! check decide.
//!
//! **Every comparison is exact.** The products `slack_rel * scale_s` and
//! `mult_rel * scale_y` are never rounded: each side is compared as an exact rational number
//! (integer significands and binary exponents, see `cmp_scaled`), so a row lies on the side of
//! a threshold that real arithmetic puts it on, with no rounding band. The only tolerances are
//! the caller's two thresholds, recorded in the output with the scales. No floating-point
//! arithmetic other than `abs` is performed, so the output is bit-identical on every target.
//!
//! **Path independence.** The candidate sets are every subset of the expected size of the
//! small-slack rows (strongly active and ambiguous together), sorted by label and listed in
//! ascending lexicographic order of their sorted labels (the tie-break order of
//! REQ-KRN.SOLV.CERT-004: lowest point indices first). The multipliers only split the
//! small-slack rows into the two diagnostic lists; they do not change the sets. So a vertex
//! solution and an interior solution of the same tied problem, which differ in their
//! multipliers, give the same candidate list, and the lowest certifiable basis the
//! certificate pipeline finds does not depend on the solver's path.
//!
//! **Over the cap** (REQ-KRN.SOLV.CERT.AS-007). [`extract`] reports `OverCap` when more than
//! [`MAX_CANDIDATES`] sets exist. The certificate pipeline uses `propose` instead, which never
//! does: for a linear problem whose conic problem is an LP in `expected` variables it reduces the
//! tied pool to **one** basis, the exact Bland-order phase-1 simplex on the multiplier system
//! `A_pool^T y = -q, y >= 0` with the pool rows in label order (`super::basis`): `expected`
//! independent rows with nonnegative multipliers, decided in exact integer arithmetic (no such
//! basis: `NoBasis`, fail closed), followed as a fallback by the first [`MAX_CANDIDATES`]
//! lexicographic sets; for any other problem it lists only those first sets, generated lazily.
//! Recomputation and the KKT check still decide.
//!
//! The basis does not depend on the solution's multipliers `y`, but it does depend on the conic
//! data `A` and `q`. When the conic problem is fixed problem data (an LP), it is path
//! independent like the list. When `q` comes from an iterate (`KRN.SOLV.SEQ` certifies the
//! linearisation at its final iterate, whose objective is the gradient there), two solver paths
//! that end at slightly different iterates can choose different bases and so give different
//! certificates and digests: each is still D0 for its seed, and `KRN.ENV.TAN.ROCK`'s
//! deduplication merges the equal results.
//!
//! **Uncertified.** The result is a [`Proposal`]: its sets are guesses until the
//! certificate pipeline (`KRN.SOLV.CERT.CT`, `certify`) recomputes the optimum from one of
//! them and passes the KKT check. Outside this crate the sets are readable only through
//! [`Proposal::uncertified_sets`], and a `Proposal` cannot be built.

use core::cmp::Ordering;
use std::collections::BTreeMap;

use super::{CertError, Undetermined};
use crate::conic::{Cone, ConicProblem, ConicSolution};

/// Per-session deterministic cache of exact OverCap basis reductions keyed on the exact IEEE-754
/// bit patterns `(rows_bits, q_bits)` passed to [`super::basis::reduce_flat`].
pub(crate) type BasisCache = BTreeMap<(Vec<u64>, Vec<u64>), Option<Vec<usize>>>;

/// The most candidate sets [`extract`] lists (REQ-KRN.SOLV.CERT.AS-003, cap [unverified]).
pub const MAX_CANDIDATES: usize = 256;

/// The caller's label of a constraint row: the point it belongs to and which side of the
/// zone it bounds (one point may own several rows). Labels order by `point`, then `side`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RowLabel {
    /// Index of the point that owns the row.
    pub point: u32,
    /// Which constraint of the point (caller-defined, for example 0 = lower, 1 = upper).
    pub side: u8,
}

/// Relative classification thresholds, each finite and nonnegative. The absolute thresholds
/// are `slack_rel * scale_s` and `mult_rel * scale_y` (see the module docs), compared exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    /// Relative slack threshold.
    pub slack_rel: f64,
    /// Relative multiplier threshold.
    pub mult_rel: f64,
}

/// The **uncertified** candidate active sets of one solution, in try order. Only the
/// certificate pipeline in this crate turns a candidate into a certified active set; nothing
/// outside `fid-solv` may treat a candidate as an active set. The fields are crate-private,
/// so a `Proposal` is made only by [`extract`].
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct Proposal {
    pub(crate) sets: Vec<Vec<RowLabel>>,
    pub(crate) strongly_active: Vec<RowLabel>,
    pub(crate) ambiguous: Vec<RowLabel>,
    pub(crate) thresholds: Thresholds,
    pub(crate) scales: (f64, f64),
    pub(crate) tie_broken: bool,
    pub(crate) over_determined: bool,
    pub(crate) reduced: bool,
    pub(crate) truncated: bool,
}

impl Proposal {
    /// The candidate sets, **uncertified**: each of the expected size and sorted by label, in
    /// ascending lexicographic order; at least one and at most [`MAX_CANDIDATES`]. None of
    /// them is an active set until `certify` has recomputed and KKT-checked it.
    pub fn uncertified_sets(&self) -> &[Vec<RowLabel>] {
        &self.sets
    }
    /// Strongly active rows, sorted (diagnostic; depends on the multipliers).
    pub fn strongly_active(&self) -> &[RowLabel] {
        &self.strongly_active
    }
    /// Ambiguous rows (small slack, multiplier not clearly positive), sorted (diagnostic;
    /// depends on the multipliers).
    pub fn ambiguous(&self) -> &[RowLabel] {
        &self.ambiguous
    }
    /// The thresholds used.
    pub fn thresholds(&self) -> Thresholds {
        self.thresholds
    }
    /// The scales used: `(scale_s, scale_y)`.
    pub fn scales(&self) -> (f64, f64) {
        self.scales
    }
    /// More than one candidate set exists (more small-slack rows than the expected size).
    pub fn tie_broken(&self) -> bool {
        self.tie_broken
    }
    /// More rows are strongly active than the expected size: a primal-degenerate optimum
    /// such as two points at equal deviation with both multipliers positive (what an
    /// interior-point method returns for a tie). Diagnostic only: it depends on the
    /// multipliers and does not change the sets, so it must not enter a certificate digest.
    pub fn over_determined(&self) -> bool {
        self.over_determined
    }
    /// The first set is the exact basis reduction of an over-cap tied pool of a linear problem
    /// (REQ-KRN.SOLV.CERT.AS-007); the first [`MAX_CANDIDATES`] lexicographic sets follow it as
    /// the fallback.
    pub fn reduced(&self) -> bool {
        self.reduced
    }
    /// The enumerated sets are only the first [`MAX_CANDIDATES`] of an over-cap enumeration (the
    /// certificate pipeline over the cap; REQ-KRN.SOLV.CERT.AS-007).
    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

/// A validated, duplicate-free lookup index over a problem's row labels. When the caller's
/// `labels` slice is already strictly ascending (the common case), zero allocation or sorting
/// is needed; otherwise `(label, orig_row_index)` pairs are sorted once and reused across
/// `certify`, `recompute`, and `kkt::check`.
pub(crate) enum LabelIndex<'a> {
    /// Original `labels` slice is strictly ascending: row `i` carries `labels[i]`.
    Sorted(&'a [RowLabel]),
    /// Original `labels` was not strictly ascending: `(label, orig_row_index)` sorted ascending.
    Indexed(Vec<(RowLabel, usize)>),
}

impl<'a> LabelIndex<'a> {
    /// Checks `labels` for duplicates and builds a lookup index.
    pub(crate) fn build(labels: &'a [RowLabel]) -> Result<LabelIndex<'a>, CertError> {
        if labels.windows(2).all(|w| matches!(w, [a, b] if a < b)) {
            return Ok(LabelIndex::Sorted(labels));
        }
        let mut idx: Vec<(RowLabel, usize)> = labels.iter().copied().zip(0..).collect();
        idx.sort_unstable();
        for w in idx.windows(2) {
            if let [(a, _), (b, _)] = w {
                if a == b {
                    return Err(CertError::DuplicateLabel { label: *a });
                }
            }
        }
        Ok(LabelIndex::Indexed(idx))
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        match self {
            LabelIndex::Sorted(s) => s.len(),
            LabelIndex::Indexed(v) => v.len(),
        }
    }

    /// Original row index of `target`, or `None` if absent.
    #[inline]
    pub(crate) fn find(&self, target: &RowLabel) -> Option<usize> {
        match self {
            LabelIndex::Sorted(s) => s.binary_search(target).ok(),
            LabelIndex::Indexed(v) => {
                v.binary_search_by(|(r, _)| r.cmp(target)).ok().and_then(|pos| v.get(pos).map(|(_, i)| *i))
            }
        }
    }
}

/// Checks whether `labels` is strictly ascending and returns `(is_strictly_sorted, first_dup)`.
/// Avoids allocating/sorting when `labels` is already strictly ascending.
pub(crate) fn check_labels_sorted_and_unique(labels: &[RowLabel]) -> (bool, Option<RowLabel>) {
    if labels.windows(2).all(|w| matches!(w, [a, b] if a < b)) {
        return (true, None);
    }
    let mut sorted = labels.to_vec();
    sorted.sort_unstable();
    let dup = sorted.windows(2).find_map(|w| match w {
        [a, b] if a == b => Some(*a),
        _ => None,
    });
    (false, dup)
}

/// Extracts the candidate active sets of `solution`, a solution of `problem`.
///
/// `labels[i]` labels row `i`; `expected` is the size of an active set (for example the
/// number of parameters of a minimum-zone problem). The candidates are every subset of size
/// `expected` of the small-slack rows (strongly active and ambiguous), in lexicographic
/// order (REQ-KRN.SOLV.CERT.AS-002, -003).
///
/// Inputs are checked in this order: thresholds and `expected` (`InvalidInput`), cones
/// (`InvalidInput { field: "cones" }` unless every cone is nonnegative), lengths of `labels`,
/// `y` and `s` (`Shape`), finiteness of `y` and `s` (`InvalidInput`), duplicate labels
/// (`DuplicateLabel`).
///
/// # Errors
///
/// The input errors above, and [`CertError::ActiveSetUndetermined`] when fewer rows than
/// `expected` have small slack (`TooFewRows`), or when more than [`MAX_CANDIDATES`] sets
/// would be listed (`OverCap`).
pub fn extract(
    problem: &ConicProblem,
    solution: &ConicSolution,
    labels: &[RowLabel],
    expected: usize,
    thresholds: &Thresholds,
) -> Result<Proposal, CertError> {
    let (pool, _) = classify(problem, solution, labels, expected, thresholds)?;
    if !binomial_within_cap(pool.small.len(), expected) {
        return Err(pool.undetermined(Undetermined::OverCap));
    }
    let sets = combinations(&pool.small, expected, usize::MAX);
    Ok(pool.into_proposal(sets))
}

#[inline]
fn max_abs_finite(field: &'static str, xs: &[f64]) -> Result<f64, CertError> {
    let mut acc = 0.0_f64;
    for &v in xs {
        if !v.is_finite() {
            return Err(CertError::InvalidInput { field });
        }
        let av = v.abs();
        if av > acc {
            acc = av;
        }
    }
    Ok(acc)
}

/// Computes only the sorted `strongly_active` row labels for `seq::iterate` without allocating
/// `ambiguous`, `small`, or candidate combinations, and reusing the caller's prechecked
/// duplicate-label result. Checks run in the exact same order as [`extract`].
pub(crate) fn strongly_active_only(
    problem: &ConicProblem,
    solution: &ConicSolution,
    labels: &[RowLabel],
    labels_sorted: bool,
    first_dup_label: Option<RowLabel>,
    expected: usize,
    thresholds: &Thresholds,
) -> Result<Vec<RowLabel>, CertError> {
    let th = *thresholds;
    let valid = |t: f64| t.is_finite() && t >= 0.0;
    if !valid(th.slack_rel) || !valid(th.mult_rel) {
        return Err(CertError::InvalidInput { field: "thresholds" });
    }
    if expected == 0 {
        return Err(CertError::InvalidInput { field: "expected" });
    }
    if !problem.cones().iter().all(|c| matches!(c, Cone::Nonneg(_))) {
        return Err(CertError::InvalidInput { field: "cones" });
    }
    let m = problem.m();
    for (field, got) in [("labels", labels.len()), ("y", solution.y.len()), ("s", solution.s.len())] {
        if got != m {
            return Err(CertError::Shape { field, expected: m, got });
        }
    }
    let mut scale_y = 0.0_f64;
    for &v in &solution.y {
        if !v.is_finite() {
            return Err(CertError::InvalidInput { field: "y" });
        }
        let av = v.abs();
        if av > scale_y {
            scale_y = av;
        }
    }
    if !solution.s.iter().all(|v| v.is_finite()) {
        return Err(CertError::InvalidInput { field: "s" });
    }
    if let Some(label) = first_dup_label {
        return Err(CertError::DuplicateLabel { label });
    }

    let scale_b = max_abs_finite("b", problem.b())?;
    let scale_s = if scale_b == 0.0 { 1.0 } else { scale_b };
    let slack_bound = ScaledBound::new(th.slack_rel, scale_s);
    let mult_bound = ScaledBound::new(th.mult_rel, scale_y);

    let mut strongly_active = Vec::new();
    for ((label, &s), &y) in labels.iter().zip(&solution.s).zip(&solution.y) {
        if y > 0.0 && slack_bound.cmp(s)? != Ordering::Greater && mult_bound.cmp(y)? != Ordering::Less {
            strongly_active.push(*label);
        }
    }
    if !labels_sorted {
        strongly_active.sort_unstable();
    }
    Ok(strongly_active)
}

/// Candidate plan for [`super::ct::certify`]: yields candidate active sets lazily in exact
/// tie-break order without allocating unused combinations on the heap.
pub(crate) struct CertifyProposal {
    /// Reduced exact LP basis tried first on an OverCap linear LP (`None` otherwise).
    pub(crate) basis: Option<Vec<RowLabel>>,
    /// Sorted small-slack pool from which lexicographic `expected`-subsets are drawn.
    pub(crate) pool: Vec<RowLabel>,
    /// Target active-set size (`expected <= pool.len()`).
    pub(crate) expected: usize,
    /// Maximum number of lexicographic combinations considered (`usize::MAX` within cap,
    /// `MAX_CANDIDATES` when over cap). Matches `combinations(pool, expected, limit)` followed by
    /// skipping `basis` if present.
    pub(crate) lex_limit: usize,
    pub(crate) tie_broken: bool,
}

impl CertifyProposal {
    /// Iterates candidate active sets in exact try order, writing each into `buf` without
    /// per-candidate heap allocation.
    pub(crate) fn iter(&self) -> ProposalIter<'_> {
        let mut idx = Vec::new();
        if self.expected <= self.pool.len() {
            idx.extend(0..self.expected);
        }
        ProposalIter {
            basis: self.basis.as_deref(),
            yielded_basis: false,
            pool: &self.pool,
            expected: self.expected,
            lex_limit: self.lex_limit,
            lex_emitted: 0,
            idx,
            done: self.expected == 0 || self.expected > self.pool.len(),
        }
    }
}

/// Lazy zero-allocation iterator over [`CertifyProposal`] candidate sets.
pub(crate) struct ProposalIter<'a> {
    basis: Option<&'a [RowLabel]>,
    yielded_basis: bool,
    pool: &'a [RowLabel],
    expected: usize,
    lex_limit: usize,
    lex_emitted: usize,
    idx: Vec<usize>,
    done: bool,
}

impl ProposalIter<'_> {
    /// Advances to the next candidate active set, populating `buf`, or returns `false` when
    /// exhausted.
    pub(crate) fn next_into(&mut self, buf: &mut Vec<RowLabel>) -> bool {
        if let Some(b) = self.basis {
            if !self.yielded_basis {
                self.yielded_basis = true;
                buf.clear();
                buf.extend_from_slice(b);
                return true;
            }
        }
        let n = self.pool.len();
        let k = self.expected;
        while !self.done && self.lex_emitted < self.lex_limit {
            self.lex_emitted += 1;
            buf.clear();
            for &i in &self.idx {
                if let Some(&label) = self.pool.get(i) {
                    buf.push(label);
                }
            }
            // Advance indices to the next lexicographic k-subset.
            let mut advanced = false;
            for i in (0..k).rev() {
                let limit = n - k + i;
                let Some(v) = self.idx.get(i).copied() else { break };
                if v < limit {
                    for (off, slot) in self.idx.iter_mut().skip(i).enumerate() {
                        *slot = v + 1 + off;
                    }
                    advanced = true;
                    break;
                }
            }
            if !advanced {
                self.done = true;
            }
            if let Some(b) = self.basis {
                if buf.as_slice() == b {
                    continue;
                }
            }
            return true;
        }
        false
    }
}

/// Crate-internal proposal builder for [`super::ct::certify`]. Identical candidate sequence
/// and errors to [`propose`], except that combinations are yielded lazily via
/// [`CertifyProposal::iter`], and the validated [`LabelIndex`] is returned for reuse in
/// `recompute` and `kkt::check`.
pub(crate) fn propose_for_certify<'a>(
    problem: &ConicProblem,
    solution: &ConicSolution,
    labels: &'a [RowLabel],
    expected: usize,
    thresholds: &Thresholds,
    linear: bool,
    basis_cache: Option<&mut BasisCache>,
) -> Result<(CertifyProposal, LabelIndex<'a>), CertError> {
    let (pool, label_index) = classify(problem, solution, labels, expected, thresholds)?;
    if binomial_within_cap(pool.small.len(), expected) {
        let tie_broken = pool.small.len() > expected;
        return Ok((
            CertifyProposal { basis: None, pool: pool.small, expected, lex_limit: usize::MAX, tie_broken },
            label_index,
        ));
    }
    if linear && problem.p().is_none() && problem.n() == expected {
        return match reduce_pool_rows(problem, &label_index, &pool.small, basis_cache)? {
            Some(idx) => {
                let set: Vec<RowLabel> = idx.iter().filter_map(|&k| pool.small.get(k).copied()).collect();
                if set.len() != expected {
                    return Err(pool.undetermined(Undetermined::NoBasis));
                }
                Ok((
                    CertifyProposal {
                        basis: Some(set),
                        pool: pool.small,
                        expected,
                        lex_limit: MAX_CANDIDATES,
                        tie_broken: true,
                    },
                    label_index,
                ))
            }
            None => Err(pool.undetermined(Undetermined::NoBasis)),
        };
    }
    let tie_broken = pool.small.len() > expected;
    Ok((
        CertifyProposal { basis: None, pool: pool.small, expected, lex_limit: MAX_CANDIDATES, tie_broken },
        label_index,
    ))
}

/// The proposal the certificate pipeline (`KRN.SOLV.CERT.CT`) uses (REQ-KRN.SOLV.CERT.AS-007).
/// Within the cap it is [`extract`]'s list. Over the cap:
///
/// - a **linear** problem (`linear`, the problem's `is_linear()`) whose conic problem is an LP
///   (no quadratic term) in exactly `expected` variables gets first the exact Bland-order basis
///   reduction of the multiplier system `A_pool^T y = -q, y >= 0` over the small-slack rows in
///   label order (`super::basis::reduce`): `expected` independent rows with nonnegative
///   multipliers, independent of the solution's multipliers `y` (it depends on the conic data
///   `A` and `q`; see the module docs). Then, as a fallback for a basis that RECOMP or KKT
///   refuses, the first [`MAX_CANDIDATES`] sets of the lexicographic order (lazily; the basis is
///   not repeated). No such basis is `ActiveSetUndetermined { cause: NoBasis }`.
/// - any other problem gets the first [`MAX_CANDIDATES`] sets of the lexicographic order,
///   generated lazily (the rest are never formed), and [`Proposal::truncated`] is set.
///
/// # Errors
///
/// As [`extract`], except that `OverCap` is never returned; `NoBasis` as above.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn propose(
    problem: &ConicProblem,
    solution: &ConicSolution,
    labels: &[RowLabel],
    expected: usize,
    thresholds: &Thresholds,
    linear: bool,
) -> Result<Proposal, CertError> {
    let (pool, label_index) = classify(problem, solution, labels, expected, thresholds)?;
    if binomial_within_cap(pool.small.len(), expected) {
        let sets = combinations(&pool.small, expected, usize::MAX);
        return Ok(pool.into_proposal(sets));
    }
    if linear && problem.p().is_none() && problem.n() == expected {
        return match reduce_pool_rows(problem, &label_index, &pool.small, None)? {
            Some(idx) => {
                let set: Vec<RowLabel> = idx.iter().filter_map(|&k| pool.small.get(k).copied()).collect();
                if set.len() != expected {
                    return Err(pool.undetermined(Undetermined::NoBasis));
                }
                // Fallback: the first MAX_CANDIDATES sets of the lexicographic order follow the
                // basis (it is not repeated), so a basis that RECOMP or KKT refuses does not end
                // the search.
                let lex = combinations(&pool.small, expected, MAX_CANDIDATES);
                let mut p = pool.into_proposal(lex);
                p.sets.retain(|s| *s != set);
                p.sets.insert(0, set);
                p.tie_broken = true;
                p.reduced = true;
                p.truncated = true;
                Ok(p)
            }
            None => Err(pool.undetermined(Undetermined::NoBasis)),
        };
    }
    let sets = combinations(&pool.small, expected, MAX_CANDIDATES);
    let mut p = pool.into_proposal(sets);
    p.truncated = true;
    Ok(p)
}

/// The classified rows of one solution (the checks and the classification of [`extract`]).
struct Pool {
    small: Vec<RowLabel>,
    strongly_active: Vec<RowLabel>,
    ambiguous: Vec<RowLabel>,
    thresholds: Thresholds,
    scales: (f64, f64),
    expected: usize,
}

impl Pool {
    fn undetermined(self, cause: Undetermined) -> CertError {
        CertError::ActiveSetUndetermined { strongly_active: self.strongly_active, ambiguous: self.ambiguous, cause }
    }

    fn into_proposal(self, mut sets: Vec<Vec<RowLabel>>) -> Proposal {
        // Already in order (k-subsets of a sorted pool taken in lexicographic index order);
        // sorted again so the order never rests on that argument alone.
        sets.sort_unstable();
        let tie_broken = self.small.len() > self.expected;
        let over_determined = self.strongly_active.len() > self.expected;
        Proposal {
            sets,
            strongly_active: self.strongly_active,
            ambiguous: self.ambiguous,
            thresholds: self.thresholds,
            scales: self.scales,
            tie_broken,
            over_determined,
            reduced: false,
            truncated: false,
        }
    }
}

fn reduce_flat_cached(rows: &[f64], k: usize, q: &[f64], cache: Option<&mut BasisCache>) -> Option<Vec<usize>> {
    if let Some(cache) = cache {
        let key = (
            rows.iter().map(|v| v.to_bits()).collect::<Vec<u64>>(),
            q.iter().map(|v| v.to_bits()).collect::<Vec<u64>>(),
        );
        if let Some(hit) = cache.get(&key) {
            return hit.clone();
        }
        let res = super::basis::reduce_flat(rows, k, q);
        cache.insert(key, res.clone());
        return res;
    }
    super::basis::reduce_flat(rows, k, q)
}

/// Extracts the dense flat rows of `problem.a()` for `set` (using stack buffers when `m <= 128`
/// and `set.len() * n <= 128`) and runs [`super::basis::reduce_flat`] directly.
fn reduce_pool_rows(
    problem: &ConicProblem,
    label_index: &LabelIndex<'_>,
    set: &[RowLabel],
    basis_cache: Option<&mut BasisCache>,
) -> Result<Option<Vec<usize>>, CertError> {
    const STACK_M: usize = 128;
    const STACK_ELEMS: usize = 128;
    let n = problem.n();
    let m = label_index.len();
    let total = set.len().checked_mul(n).ok_or(CertError::InvalidInput { field: "a" })?;
    let a = problem.a();
    if m <= STACK_M && set.len() < usize::from(u8::MAX) && total <= STACK_ELEMS {
        let mut position = [u8::MAX; STACK_M];
        for (pos, l) in set.iter().enumerate() {
            if let Some(r) = label_index.find(l) {
                if let Some(slot) = position.get_mut(r) {
                    *slot = pos as u8;
                }
            }
        }
        let mut rows = [0.0_f64; STACK_ELEMS];
        for col in 0..n {
            let (lo, hi) = match (a.colptr.get(col), a.colptr.get(col + 1)) {
                (Some(&lo), Some(&hi)) => (lo, hi),
                _ => return Err(CertError::InvalidInput { field: "a" }),
            };
            for k in lo..hi {
                let (Some(&r), Some(&v)) = (a.rowval.get(k), a.nzval.get(k)) else {
                    return Err(CertError::InvalidInput { field: "a" });
                };
                if r >= m {
                    return Err(CertError::InvalidInput { field: "a" });
                }
                let at = position[r];
                if at != u8::MAX {
                    if let Some(slot) = rows.get_mut(usize::from(at) * n + col) {
                        *slot = v;
                    }
                }
            }
        }
        return Ok(reduce_flat_cached(rows.get(..total).unwrap_or(&[]), set.len(), problem.q(), basis_cache));
    }

    let mut position: Vec<Option<usize>> = vec![None; m];
    for (pos, l) in set.iter().enumerate() {
        if let Some(r) = label_index.find(l) {
            if let Some(slot) = position.get_mut(r) {
                *slot = Some(pos);
            }
        }
    }
    let mut rows = vec![0.0_f64; total];
    for col in 0..n {
        let (lo, hi) = match (a.colptr.get(col), a.colptr.get(col + 1)) {
            (Some(&lo), Some(&hi)) => (lo, hi),
            _ => return Err(CertError::InvalidInput { field: "a" }),
        };
        for k in lo..hi {
            let (Some(&r), Some(&v)) = (a.rowval.get(k), a.nzval.get(k)) else {
                return Err(CertError::InvalidInput { field: "a" });
            };
            let at = position.get(r).copied().ok_or(CertError::InvalidInput { field: "a" })?;
            if let Some(q) = at {
                if let Some(slot) = rows.get_mut(q * n + col) {
                    *slot = v;
                }
            }
        }
    }
    Ok(reduce_flat_cached(&rows, set.len(), problem.q(), basis_cache))
}

/// The input checks and the classification of [`extract`]; `TooFewRows` here.
fn classify<'a>(
    problem: &ConicProblem,
    solution: &ConicSolution,
    labels: &'a [RowLabel],
    expected: usize,
    thresholds: &Thresholds,
) -> Result<(Pool, LabelIndex<'a>), CertError> {
    let th = *thresholds;
    let valid = |t: f64| t.is_finite() && t >= 0.0;
    if !valid(th.slack_rel) || !valid(th.mult_rel) {
        return Err(CertError::InvalidInput { field: "thresholds" });
    }
    if expected == 0 {
        return Err(CertError::InvalidInput { field: "expected" });
    }
    if !problem.cones().iter().all(|c| matches!(c, Cone::Nonneg(_))) {
        return Err(CertError::InvalidInput { field: "cones" });
    }
    let m = problem.m();
    for (field, got) in [("labels", labels.len()), ("y", solution.y.len()), ("s", solution.s.len())] {
        if got != m {
            return Err(CertError::Shape { field, expected: m, got });
        }
    }
    let mut scale_y = 0.0_f64;
    for &v in &solution.y {
        if !v.is_finite() {
            return Err(CertError::InvalidInput { field: "y" });
        }
        let av = v.abs();
        if av > scale_y {
            scale_y = av;
        }
    }
    if !solution.s.iter().all(|v| v.is_finite()) {
        return Err(CertError::InvalidInput { field: "s" });
    }
    let label_index = LabelIndex::build(labels)?;

    let scale_b = max_abs_finite("b", problem.b())?;
    let scale_s = if scale_b == 0.0 { 1.0 } else { scale_b };
    let slack_bound = ScaledBound::new(th.slack_rel, scale_s);
    let mult_bound = ScaledBound::new(th.mult_rel, scale_y);

    let mut strongly_active = Vec::new();
    let mut ambiguous = Vec::new();
    let mut small = Vec::new();
    for ((label, &s), &y) in labels.iter().zip(&solution.s).zip(&solution.y) {
        if slack_bound.cmp(s)? == Ordering::Greater {
            continue;
        }
        small.push(*label);
        if y > 0.0 && mult_bound.cmp(y)? != Ordering::Less {
            strongly_active.push(*label);
        } else {
            ambiguous.push(*label);
        }
    }
    if !matches!(label_index, LabelIndex::Sorted(_)) {
        strongly_active.sort_unstable();
        ambiguous.sort_unstable();
        small.sort_unstable();
    }

    if small.len() < expected {
        return Err(CertError::ActiveSetUndetermined { strongly_active, ambiguous, cause: Undetermined::TooFewRows });
    }
    Ok((Pool { small, strongly_active, ambiguous, thresholds: th, scales: (scale_s, scale_y), expected }, label_index))
}

/// Whether `n choose k` (with `k <= n`) is at most [`MAX_CANDIDATES`]. Exact: with
/// `j = min(k, n - k)`, `C(n, i)` is nondecreasing for `i <= j`, so the running value
/// `C(n, i)` passes the cap before `i = j` only if the result does; each step
/// `C(n, i + 1) = C(n, i) * (n - i) / (i + 1)` is an exact integer division.
fn binomial_within_cap(n: usize, k: usize) -> bool {
    let Some(rest) = n.checked_sub(k) else { return false };
    let j = if k < rest { k } else { rest };
    let cap = MAX_CANDIDATES as u128;
    let mut c: u128 = 1;
    for i in 0..j {
        // c <= cap and n - i < 2^64, so the product fits in u128.
        c = c * (n - i) as u128 / (i + 1) as u128;
        if c > cap {
            return false;
        }
    }
    true
}

/// The first `limit` `k`-subsets of `pool` (sorted), each sorted, taken in lexicographic order
/// of their pool indices by an iterative generator (lazily: later subsets are never formed).
/// `k <= pool.len()`.
fn combinations(pool: &[RowLabel], k: usize, limit: usize) -> Vec<Vec<RowLabel>> {
    let n = pool.len();
    let mut sets = Vec::new();
    let mut idx: Vec<usize> = (0..k).collect();
    loop {
        if sets.len() >= limit {
            return sets;
        }
        let set: Vec<RowLabel> = idx.iter().filter_map(|&i| pool.get(i).copied()).collect();
        sets.push(set);
        // Advance to the next combination: the rightmost index that can still grow grows by
        // one and every index after it follows on consecutively.
        let mut advanced = false;
        for i in (0..k).rev() {
            let limit = n - k + i;
            let Some(v) = idx.get(i).copied() else { break };
            if v < limit {
                for (off, slot) in idx.iter_mut().skip(i).enumerate() {
                    *slot = v + 1 + off;
                }
                advanced = true;
                break;
            }
        }
        if !advanced {
            return sets;
        }
    }
}

/// A finite `x` as `(negative, significand, exponent)` with `|x| = significand * 2^exponent`
/// exactly.
#[inline]
fn decompose(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let negative = bits >> 63 == 1;
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1_u64 << 52) - 1);
    if biased == 0 {
        (negative, fraction, -1074)
    } else {
        (negative, fraction | (1_u64 << 52), biased - 1075)
    }
}

/// Precomputed exact real product `t * w` (for finite nonnegative `t`, `w`) used to compare
/// many row values against the same scaled threshold without repeating `u128` multiplication.
struct ScaledBound {
    p_m: u128,
    p_e: i32,
    p_top: i32,
}

impl ScaledBound {
    #[inline]
    fn new(t: f64, w: f64) -> ScaledBound {
        let (_, t_m, t_e) = decompose(t);
        let (_, w_m, w_e) = decompose(w);
        let p_m = u128::from(t_m) * u128::from(w_m);
        let p_e = t_e + w_e;
        let p_top = if p_m == 0 { 0 } else { p_e + (128 - p_m.leading_zeros() as i32) };
        ScaledBound { p_m, p_e, p_top }
    }

    #[inline]
    fn cmp(&self, v: f64) -> Result<Ordering, CertError> {
        let internal = CertError::InvalidInput { field: "compare" };
        let (v_neg, v_m, v_e) = decompose(v);
        if v_m == 0 {
            return Ok(if self.p_m == 0 { Ordering::Equal } else { Ordering::Less });
        }
        if v_neg {
            return Ok(Ordering::Less);
        }
        if self.p_m == 0 {
            return Ok(Ordering::Greater);
        }
        let v_len = 64 - v_m.leading_zeros() as i32;
        let v_top = v_e + v_len;
        if v_top != self.p_top {
            return Ok(v_top.cmp(&self.p_top));
        }
        let v_m = u128::from(v_m);
        let shift = |x: u128, by: i32| u32::try_from(by).ok().and_then(|by| x.checked_shl(by));
        if v_e >= self.p_e {
            let v_al = shift(v_m, v_e - self.p_e).ok_or(internal)?;
            Ok(v_al.cmp(&self.p_m))
        } else {
            let p_al = shift(self.p_m, self.p_e - v_e).ok_or(internal)?;
            Ok(v_m.cmp(&p_al))
        }
    }
}

/// The exact order of `v` against the real product `t * w`, for finite `v` and finite,
/// nonnegative `t` and `w` (the sign bits of `t` and `w` are ignored, so `-0.0` counts as 0).
#[cfg(test)]
fn cmp_scaled(v: f64, t: f64, w: f64) -> Result<Ordering, CertError> {
    ScaledBound::new(t, w).cmp(v)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn binomial_cap_is_exact() {
        // C(256, 1) = 256 is within the cap, C(257, 1) is not; C(10, 3) = 120, C(10, 4) = 210,
        // C(10, 5) = 252, C(11, 5) = 462; C(n, 0) = 1; k > n has no subset.
        assert!(binomial_within_cap(256, 1));
        assert!(!binomial_within_cap(257, 1));
        assert!(binomial_within_cap(256, 255));
        assert!(!binomial_within_cap(257, 256));
        assert!(binomial_within_cap(10, 5));
        assert!(!binomial_within_cap(11, 5));
        assert!(binomial_within_cap(usize::MAX, 0));
        assert!(!binomial_within_cap(usize::MAX, 1));
        assert!(!binomial_within_cap(3, 4));
    }

    #[test]
    fn combinations_in_lexicographic_order() {
        let l = |point| RowLabel { point, side: 0 };
        let pool = [l(1), l(3), l(4), l(5)];
        let got = combinations(&pool, 3, usize::MAX);
        let want: Vec<Vec<RowLabel>> =
            vec![vec![l(1), l(3), l(4)], vec![l(1), l(3), l(5)], vec![l(1), l(4), l(5)], vec![l(3), l(4), l(5)]];
        assert_eq!(got, want);
        assert_eq!(combinations(&pool, 4, usize::MAX), vec![pool.to_vec()]);
        assert_eq!(combinations(&pool, 1, usize::MAX).len(), 4);
        assert_eq!(combinations(&pool, 3, 2), want[..2].to_vec());
    }

    /// `m` rows `(i, 0)` of the LP `min t` over `p = (a, t)`, row `i`: `a x_i - t <= x_i` with
    /// `x_i = i`, every slack 0 (all tied); 2 variables. `quadratic` adds a `P` term.
    fn tied_lp(m: usize, quadratic: bool) -> (ConicProblem, ConicSolution, Vec<RowLabel>) {
        use crate::conic::{ConicProblemBuilder, ConicResiduals, Csc};
        let x: Vec<f64> = (0..m).map(|i| i as f64).collect();
        let colptr = vec![0, m, 2 * m];
        let rowval: Vec<usize> = (0..m).chain(0..m).collect();
        let nzval: Vec<f64> = x.iter().copied().chain(core::iter::repeat_n(-1.0, m)).collect();
        let a = Csc::new(m, 2, colptr, rowval, nzval);
        let mut b = ConicProblemBuilder::new(vec![0.0, 1.0], a, x.clone(), vec![Cone::Nonneg(m)]);
        if quadratic {
            b = b.p(Csc::new(2, 2, vec![0, 1, 1], vec![0], vec![1.0]));
        }
        let sol = ConicSolution {
            x: vec![1.0, 0.0],
            y: vec![1.0 / m as f64; m],
            s: vec![0.0; m],
            objective: 0.0,
            iterations: 1,
            residuals: ConicResiduals { primal: 0.0, dual: 0.0, gap_abs: 0.0, gap_rel: 0.0 },
        };
        let labels = (0..m as u32).map(|point| RowLabel { point, side: 0 }).collect();
        (b.build().unwrap(), sol, labels)
    }

    #[test]
    fn propose_over_the_cap() {
        let th = Thresholds { slack_rel: 0.0, mult_rel: 0.0 };
        let l = |point| RowLabel { point, side: 0 };
        let (p, sol, labels) = tied_lp(300, false);
        assert!(matches!(
            extract(&p, &sol, &labels, 2, &th),
            Err(CertError::ActiveSetUndetermined { cause: Undetermined::OverCap, .. })
        ));
        // Linear LP in 2 variables: one exact basis. Only row 0 (x = 0) carries the multiplier
        // (y_0 = 1), so the basis is row 0 and the lowest row that completes it (y = 0).
        // The fallback follows: the first 256 lexicographic sets without the basis repeated.
        let r = propose(&p, &sol, &labels, 2, &th, true).unwrap();
        assert!(r.reduced() && r.truncated() && r.tie_broken());
        let sets = r.uncertified_sets();
        assert_eq!(sets[0], vec![l(0), l(1)]);
        assert_eq!(sets.len(), MAX_CANDIDATES);
        assert_eq!(sets[1], vec![l(0), l(2)]);
        assert!(sets[1..].iter().all(|s| *s != sets[0]));
        // Nonlinear: the first 256 sets in lexicographic order, generated lazily.
        let r = propose(&p, &sol, &labels, 2, &th, false).unwrap();
        assert!(r.truncated() && !r.reduced());
        assert_eq!(r.uncertified_sets().len(), MAX_CANDIDATES);
        assert_eq!(r.uncertified_sets()[0], vec![l(0), l(1)]);
        assert_eq!(r.uncertified_sets()[255], vec![l(0), l(256)]);
        // Linear, but not an LP in `expected` variables (or with a quadratic term): capped.
        assert!(propose(&p, &sol, &labels, 3, &th, true).unwrap().truncated());
        let (q, sol_q, labels_q) = tied_lp(300, true);
        assert!(propose(&q, &sol_q, &labels_q, 2, &th, true).unwrap().truncated());
        // Within the cap propose is extract.
        let (p, sol, labels) = tied_lp(20, false);
        assert_eq!(propose(&p, &sol, &labels, 2, &th, true), extract(&p, &sol, &labels, 2, &th));
    }

    #[test]
    fn cmp_scaled_is_exact() {
        use Ordering::{Equal, Greater, Less};
        assert_eq!(cmp_scaled(0.0, 0.0, 5.0), Ok(Equal));
        assert_eq!(cmp_scaled(-0.0, 1.0, 0.0), Ok(Equal));
        assert_eq!(cmp_scaled(-1e-300, 0.0, 0.0), Ok(Less));
        assert_eq!(cmp_scaled(1e-300, 0.0, 1.0), Ok(Greater));
        assert_eq!(cmp_scaled(6.0, 2.0, 3.0), Ok(Equal));
        // 0.1 * 3 rounds to 0.30000000000000004, but the exact product of the two doubles is
        // below that double and above 0.3's double.
        let p = 0.1_f64 * 3.0;
        assert_eq!(cmp_scaled(p, 0.1, 3.0), Ok(Greater));
        assert_eq!(cmp_scaled(0.3, 0.1, 3.0), Ok(Less));
        // Extreme exponents: the smallest subnormal and the largest finite value.
        let tiny = f64::from_bits(1);
        assert_eq!(cmp_scaled(tiny, tiny, 1.0), Ok(Equal));
        assert_eq!(cmp_scaled(tiny, tiny, tiny), Ok(Greater));
        assert_eq!(cmp_scaled(f64::MAX, f64::MAX, 2.0), Ok(Less));
        assert_eq!(cmp_scaled(f64::MAX, f64::MAX, 1.0), Ok(Equal));
        assert_eq!(cmp_scaled(f64::MAX, 0.5, 2.0), Ok(Greater));
    }
}
