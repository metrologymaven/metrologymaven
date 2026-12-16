//! Whether a first-order result can be trusted. Spec node `UNC.PROP.NLIN`, algorithm
//! [`ALGORITHM_ID`] = `unc.prop.assess_nonlinearity@1.0.0`, criteria [`CRITERIA`] = `nlin@1`.
//!
//! [`assess_nonlinearity`] evaluates the model one standard uncertainty away from the estimates
//! and compares what it finds with the straight line of `UNC.PROP.LPU`. From the differences it
//! estimates how much variance the terms of higher order would add, and says whether that is
//! small. It never gives a sensitivity: those come from the operators' derivatives, and here
//! they are only compared with.
//!
//! # Probes (pinned)
//!
//! `x` are the estimates, `u_i` the standard deviations of the inputs' distributions, `f` an
//! output of the model and `g = f - f(x)`. Inputs go by their ordinal, which is their place in
//! ID order.
//!
//! 1. `f(x)`.
//! 2. For every input `i`: `g(+u_i)`, `g(-u_i)`.
//! 3. For every pair `i < j` of the *paired inputs*: the four corners `g(+-u_i, +-u_j)`. All
//!    inputs are paired up to [`MAX_PAIRED`]. If there are more, then those with the largest
//!    `|g(+u_i)| + |g(-u_i)|` for this output, ties by ordinal.
//! 4. Only if there are more: [`SIGN_DRAWS`] times a corner of all inputs at once and the one
//!    opposite, `g(+s u)` and `g(-s u)`. The signs are the bits of
//!    `fid_num::rng::block(SIGN_SEED, draw, i / 128)`, word by word, lowest bit first, a set bit
//!    for minus.
//!
//! Every probe is within the support of every distribution that a model can have.
//!
//! # Estimates (pinned)
//!
//! With `w_i = c_i u_i`, the first-order contribution:
//!
//! - `d_i = g(+u_i) + g(-u_i)`: the curvature along input `i`;
//! - `e_i = (g(+u_i) - g(-u_i)) / 2 - w_i`: what the slope misses, a cubic term;
//! - `m_ij = (g(++) - g(+-) - g(-+) + g(--)) / 4`: the mixed term;
//! - `q_ij = (g(++) + g(+-) - g(-+) - g(--)) / 4 - (w_i + e_i)`: the cubic term that is linear in
//!   `i` and quadratic in `j`, and `q_ji` in the same way.
//!
//! **`V1 = u_c^2`** of the first-order result.
//!
//! **Curvature.** `h` has the `d_i` on its diagonal and the `m_ij` beside it, over the paired
//! inputs, `R` is their correlation matrix: `tr((h R)^2) / 2`, plus `d_i^2 / 2` for every other
//! input. This is the variance of the quadratic part for normal inputs. Without correlations it
//! is `sum d_i^2 / 2 + sum m_ij^2`.
//!
//! **Cubic part.** `sum (6 |w_i e_i| + 15 e_i^2) + sum (2 |w_i q_ij| + 3 q_ij^2)`, the second sum
//! over both orders of every pair: each term alone with its first-order contribution, for normal
//! inputs.
//!
//! With probe 4 there is a second estimate of each, and the larger one counts. For the curvature
//! it is `sum d_i^2 / 2` plus the mean of `((g(+s u) + g(-s u)) / 2 - sum d_i / 2)^2`, which is
//! `sum m_ij^2` over all pairs on average. For the cubic part, with
//! `l = sum s_i w_i` and `r = (g(+s u) - g(-s u)) / 2 - l`, the mean of `r^2` plus the size of the
//! mean of `2 r l`. The second mean is of something that changes its sign, so it is seldom quite
//! zero, and adds to the estimate where it should not: about `sqrt(mean(r^2) V1) / 8`.
//!
//! **`V2`** is the curvature plus the cubic part, `ratio = V2 / V1`.
//!
//! # Outcome (the first that holds)
//!
//! 1. A probe without a finite value: `use_mcm`, reason `probe_failed`, with the input.
//! 2. An estimate that overflows: `use_mcm`, reason `not_finite`.
//! 3. `V1 = 0` or `V1 < 1e-6 V2`: `use_mcm`, reason `first_order_vanishes`.
//! 4. `ratio <= 0.01`: `linear_adequate`. `ratio <= 0.1`: `second_order_needed`. Else `use_mcm`.
//!
//! Rounding in the probes makes `V2` larger on average. It matters if an uncertainty is in the
//! last digits of the value.
//!
//! # What it cannot see
//!
//! A kink or a step farther away than one standard uncertainty; a term in three inputs at once,
//! up to [`MAX_PAIRED`] inputs; the correlation of an input that is not paired (the flag
//! `correlation_ignored`). The estimates take all inputs as normal. `UNC.PROP.VALID` compares with
//! a propagation of distributions and has none of these limits.
//!
//! Determinism D0, KNP-1: no FMA, sums through `fid_num::red`.

use std::collections::BTreeMap;

use fid_kci::kci::json::to_canonical;
use fid_num::{red, rng, NumError};

use super::lpu::comb::{hex, object, text, CombError, LpuResult};
use super::mcm::block::BlockModel;
use super::propagate::{Engine, LpuError};
use crate::model::{UncertaintyModel, ValidModel};
use crate::statement::{NlinVerdict, Nonlinearity};

/// Algorithm ID of this rule set.
pub const ALGORITHM_ID: &str = "unc.prop.assess_nonlinearity@1.0.0";
/// The criteria, as they are recorded in a statement.
pub const CRITERIA: &str = "nlin@1";
/// Most inputs whose pairs are probed one by one.
pub const MAX_PAIRED: usize = 32;
/// Probes of all inputs at once, for models with more inputs than that.
pub const SIGN_DRAWS: u64 = 256;
/// Key of the signs of those probes.
pub const SIGN_SEED: u64 = 0x6e6c_696e_4031;
/// Largest `V2 / V1` of `linear_adequate`.
pub const LINEAR_MAX: f64 = 0.01;
/// Largest `V2 / V1` of `second_order_needed`.
pub const SECOND_ORDER_MAX: f64 = 0.1;
/// Below this share of `V2`, the first order says nothing.
pub const VANISHING: f64 = 1e-6;

/// Why the outcome is `use_mcm`, beside a large ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NlinReason {
    /// The model has no finite value at a probe: with this input moved (the first one of a
    /// pair), by its ordinal; `None` at the estimates or with all of them moved.
    ProbeFailed { input: Option<usize> },
    /// An estimate is not a finite number.
    NotFinite,
    /// The first-order variance is zero, or nothing beside the rest.
    FirstOrderVanishes,
}

impl NlinReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            NlinReason::ProbeFailed { .. } => "probe_failed",
            NlinReason::NotFinite => "not_finite",
            NlinReason::FirstOrderVanishes => "first_order_vanishes",
        }
    }
}

/// The assessment of one output.
#[derive(Debug, Clone, PartialEq)]
pub struct NlinOutcome {
    /// Node ID of the output.
    pub output: String,
    pub verdict: NlinVerdict,
    /// First-order variance.
    pub v1: f64,
    /// Estimated variance of the terms of higher order: `curvature + cubic`, 0 if there is no
    /// estimate (`probe_failed`, `not_finite`).
    pub v2: f64,
    pub curvature: f64,
    pub cubic: f64,
    /// `v2 / v1`, if that is a number.
    pub ratio: Option<f64>,
    /// Inputs that were moved one by one.
    pub probed_inputs: u32,
    /// Pairs that were moved together.
    pub probed_pairs: u32,
    /// The model has more than [`MAX_PAIRED`] inputs: the mixed terms are an estimate.
    pub cross_terms_truncated: bool,
    /// A correlated input is not among the paired ones.
    pub correlation_ignored: bool,
    pub reason: Option<NlinReason>,
}

impl NlinOutcome {
    /// Whether the first-order result may be reported without a propagation of distributions.
    pub fn lpu_reportable(&self) -> bool {
        self.verdict == NlinVerdict::LinearAdequate
    }

    /// The record for the `nonlinearity` field of a statement (`UNC.UEC.STMT`).
    pub fn to_statement(&self) -> Nonlinearity {
        Nonlinearity {
            version: CRITERIA.to_owned(),
            verdict: self.verdict,
            v1: self.v1,
            v2: self.v2,
            ratio: self.ratio,
            probed_inputs: self.probed_inputs,
            probed_pairs: self.probed_pairs,
            cross_terms_truncated: self.cross_terms_truncated,
            reason: self.reason.map(|r| r.code().to_owned()),
        }
    }

    /// RFC 8785 bytes: every double as its 16 lowercase hex digits of IEEE-754 bits, counts as
    /// decimal strings. `ratio`, `reason` and `input` (the ordinal of a failed probe) are left
    /// out if there is none.
    pub fn canonical_json(&self) -> Result<Vec<u8>, CombError> {
        let flag = |b: bool| text(if b { "true" } else { "false" });
        let mut doc = vec![
            ("algorithm", text(ALGORITHM_ID)),
            ("correlation_ignored", flag(self.correlation_ignored)),
            ("criteria", text(CRITERIA)),
            ("cross_terms_truncated", flag(self.cross_terms_truncated)),
            ("cubic", hex(self.cubic)),
            ("curvature", hex(self.curvature)),
            ("output", text(&self.output)),
            ("probed_inputs", text(&self.probed_inputs.to_string())),
            ("probed_pairs", text(&self.probed_pairs.to_string())),
            ("v1", hex(self.v1)),
            ("v2", hex(self.v2)),
            ("verdict", text(self.verdict.wire())),
        ];
        doc.extend(self.ratio.map(|r| ("ratio", hex(r))));
        doc.extend(self.reason.map(|r| ("reason", text(r.code()))));
        if let Some(NlinReason::ProbeFailed { input: Some(i) }) = self.reason {
            doc.push(("input", text(&i.to_string())));
        }
        to_canonical(&object(doc)).map_err(|_| CombError::Internal { detail: "encoding" })
    }
}

// ------------------------------------------------------------------ probes

/// The outputs of the model, less their values at the estimates.
type Change = Vec<f64>;

struct Prober<'k> {
    bound: BlockModel<'k>,
    x: Vec<f64>,
    u: Vec<f64>,
    /// Outputs at the estimates.
    f0: Vec<f64>,
    /// Scratch, one per value slot.
    v: Vec<f64>,
}

/// A probe at which the model has no finite value.
struct Failed;

impl Prober<'_> {
    /// The change of the outputs with every input `i` that `shift` gives moved to
    /// `x_i + s u_i`.
    fn probe(&mut self, shift: impl Iterator<Item = (usize, f64)>) -> Result<Change, Failed> {
        self.v[..self.x.len()].copy_from_slice(&self.x);
        for (i, s) in shift {
            self.v[i] = self.x[i] + s * self.u[i];
        }
        self.bound.operate(&mut self.v, 0).map_err(|_| Failed)?;
        Ok(self.bound.output_slots().iter().zip(&self.f0).map(|(&s, f0)| self.v[s] - f0).collect())
    }
}

/// The signs of draw `k`, one per input.
fn signs(k: u64, n: usize) -> impl Iterator<Item = f64> {
    (0..n.div_ceil(128) as u64)
        .flat_map(move |b| rng::block(SIGN_SEED, k, b))
        .flat_map(|word| (0..32).map(move |bit| if (word >> bit) & 1 == 1 { -1.0 } else { 1.0 }))
        .take(n)
}

/// What the probes found, for all outputs.
struct Probes {
    /// Per input: moved up, moved down.
    single: Vec<[Change; 2]>,
    /// Per pair `i < j`: `++`, `+-`, `-+`, `--`.
    pair: BTreeMap<(usize, usize), [Change; 4]>,
    /// Per draw: the corner and the one opposite.
    draws: Vec<[Change; 2]>,
}

const CORNERS: [(f64, f64); 4] = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)];

/// Probes 2 and 4 of the module documentation.
fn probe_all(p: &mut Prober<'_>) -> Result<Probes, NlinReason> {
    let n = p.x.len();
    let mut single = Vec::with_capacity(n);
    for i in 0..n {
        let failed = |_: Failed| NlinReason::ProbeFailed { input: Some(i) };
        single.push([
            p.probe([(i, 1.0)].into_iter()).map_err(failed)?,
            p.probe([(i, -1.0)].into_iter()).map_err(failed)?,
        ]);
    }
    let mut draws = Vec::new();
    if n > MAX_PAIRED {
        for k in 0..SIGN_DRAWS {
            let mut corner = |side: f64| {
                p.probe(signs(k, n).map(|s| side * s).enumerate()).map_err(|_| NlinReason::ProbeFailed { input: None })
            };
            draws.push([corner(1.0)?, corner(-1.0)?]);
        }
    }
    Ok(Probes { single, pair: BTreeMap::new(), draws })
}

// ------------------------------------------------------------------ estimates

/// Correlations by ordinal.
struct Correlations<'m> {
    /// Per input: its group and its place there.
    place: Vec<Option<(usize, usize)>>,
    model: &'m UncertaintyModel,
}

impl<'m> Correlations<'m> {
    fn new(model: &'m UncertaintyModel) -> Correlations<'m> {
        let mut by_id = BTreeMap::new();
        for (g, group) in model.correlations().iter().enumerate() {
            for (k, id) in group.inputs.iter().enumerate() {
                by_id.insert(id.as_str(), (g, k));
            }
        }
        let place = model.inputs().iter().map(|x| by_id.get(x.id.as_str()).copied()).collect();
        Correlations { place, model }
    }

    fn rho(&self, i: usize, j: usize) -> f64 {
        match (self.place[i], self.place[j]) {
            _ if i == j => 1.0,
            (Some((g, a)), Some((h, b))) if g == h => self.model.correlations()[g].matrix[a][b],
            _ => 0.0,
        }
    }
}

/// The terms of one output along each input.
struct Along {
    w: Vec<f64>,
    d: Vec<f64>,
    e: Vec<f64>,
}

fn larger(a: f64, b: f64) -> f64 {
    if a > b {
        a
    } else {
        b
    }
}

/// `(curvature, cubic)` from the probes of inputs and pairs. `paired` is ascending.
fn from_pairs(
    o: usize,
    t: &Along,
    paired: &[usize],
    pairs: &BTreeMap<(usize, usize), [Change; 4]>,
    correlations: &Correlations<'_>,
) -> Result<(f64, f64), NumError> {
    let size = paired.len();
    let mut h = vec![vec![0.0; size]; size];
    let mut cubic: Vec<f64> = t.w.iter().zip(&t.e).flat_map(|(w, e)| [6.0 * (w * e).abs(), 15.0 * (e * e)]).collect();
    for (a, &i) in paired.iter().enumerate() {
        h[a][a] = t.d[i];
        for (b, &j) in paired.iter().enumerate().skip(a + 1) {
            let Some(corners) = pairs.get(&(i, j)) else { continue };
            let [pp, pm, mp, mm] = [0, 1, 2, 3].map(|c: usize| corners[c][o]);
            let mixed = ((pp - pm) - (mp - mm)) * 0.25;
            h[a][b] = mixed;
            h[b][a] = mixed;
            let of_i = ((pp - mp) + (pm - mm)) * 0.25 - (t.w[i] + t.e[i]);
            let of_j = ((pp - pm) + (mp - mm)) * 0.25 - (t.w[j] + t.e[j]);
            for (w, q) in [(t.w[i], of_i), (t.w[j], of_j)] {
                cubic.extend([2.0 * (w * q).abs(), 3.0 * (q * q)]);
            }
        }
    }
    // h R, then the trace of its square.
    let mut hr = vec![vec![0.0; size]; size];
    for (row, out) in h.iter().zip(&mut hr) {
        for (&j, x) in paired.iter().zip(out.iter_mut()) {
            let column: Vec<f64> = paired.iter().map(|&k| correlations.rho(k, j)).collect();
            *x = red::dot(row, &column)?;
        }
    }
    let mut curvature = Vec::with_capacity(size * size + t.d.len());
    for a in 0..size {
        for b in 0..size {
            curvature.push(0.5 * (hr[a][b] * hr[b][a]));
        }
    }
    let others = (0..t.d.len()).filter(|i| paired.binary_search(i).is_err());
    curvature.extend(others.map(|i| 0.5 * (t.d[i] * t.d[i])));
    Ok((larger(red::sum(&curvature)?, 0.0), red::sum(&cubic)?))
}

/// `(curvature, cubic)` from the probes of all inputs at once.
fn from_draws(o: usize, t: &Along, draws: &[[Change; 2]]) -> Result<(f64, f64), NumError> {
    let half = 0.5 * red::sum(&t.d)?;
    let mut mixed = Vec::with_capacity(draws.len());
    let mut odd = Vec::with_capacity(draws.len());
    let mut beside = Vec::with_capacity(draws.len());
    for (k, [up, down]) in draws.iter().enumerate() {
        let even = 0.5 * (up[o] + down[o]) - half;
        mixed.push(even * even);
        let s: Vec<f64> = signs(k as u64, t.w.len()).collect();
        let line = red::dot(&s, &t.w)?;
        let rest = 0.5 * (up[o] - down[o]) - line;
        odd.push(rest * rest);
        beside.push(2.0 * (rest * line));
    }
    Ok((0.5 * red::sum_sq(&t.d)? + red::mean(&mixed)?, red::mean(&odd)? + red::mean(&beside)?.abs()))
}

/// Rules 3 and 4 of the outcome.
fn judge(v1: f64, v2: f64) -> (NlinVerdict, Option<f64>, Option<NlinReason>) {
    let ratio = Some(v2 / v1).filter(|r| v1 > 0.0 && r.is_finite());
    match ratio {
        Some(r) if v1 >= VANISHING * v2 => {
            let verdict = if r <= LINEAR_MAX {
                NlinVerdict::LinearAdequate
            } else if r <= SECOND_ORDER_MAX {
                NlinVerdict::SecondOrderNeeded
            } else {
                NlinVerdict::UseMcm
            };
            (verdict, ratio, None)
        }
        _ => (NlinVerdict::UseMcm, ratio, Some(NlinReason::FirstOrderVanishes)),
    }
}

/// Assesses the first-order result `lpu` of `model` for each of its outputs, in ID order.
///
/// A probe that fails is an outcome and not an error. Errors: those of
/// [`super::propagate_lpu`] for binding the model to the kernel, and `values` if `lpu` is not a
/// result of this model.
pub fn assess_nonlinearity(
    model: &ValidModel,
    engine: &Engine<'_>,
    lpu: &LpuResult,
) -> Result<Vec<NlinOutcome>, LpuError> {
    let m = model.model();
    let n = m.inputs().len();
    let fits = lpu.model_digest == m.digest()
        && lpu.outputs.len() == m.outputs().len()
        && lpu.outputs.iter().zip(m.outputs()).all(|(r, o)| r.id == o.id && r.sensitivities.len() == n);
    if !fits {
        return Err(CombError::Values.into());
    }
    let bound = BlockModel::prepare(model, engine.manifest, engine.kernel).map_err(LpuError::Kernel)?;
    let (mut x, mut u) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for input in m.inputs() {
        x.push(input.distribution.expectation().map_err(CombError::from)?);
        u.push(input.distribution.std_uncertainty().map_err(CombError::from)?);
    }
    let v = vec![0.0; bound.slots()];
    let mut p = Prober { f0: vec![0.0; m.outputs().len()], bound, x, u, v };
    let mut probes = match p.probe(std::iter::empty()) {
        Ok(f0) => {
            p.f0 = f0;
            probe_all(&mut p)
        }
        Err(Failed) => Err(NlinReason::ProbeFailed { input: None }),
    };
    let correlations = Correlations::new(m);
    let truncated = n > MAX_PAIRED;
    let mut outcomes = Vec::with_capacity(lpu.outputs.len());
    for (o, first) in lpu.outputs.iter().enumerate() {
        let v1 = first.u_c * first.u_c;
        let mut out = NlinOutcome {
            output: first.id.clone(),
            verdict: NlinVerdict::UseMcm,
            v1: if v1.is_finite() { v1 } else { 0.0 },
            v2: 0.0,
            curvature: 0.0,
            cubic: 0.0,
            ratio: None,
            probed_inputs: n as u32,
            probed_pairs: 0,
            cross_terms_truncated: truncated,
            correlation_ignored: false,
            reason: None,
        };
        let estimate = match &mut probes {
            Ok(found) => assess_one(o, &first.sensitivities, &mut p, found, &correlations, &mut out),
            Err(reason) => Err(*reason),
        };
        match estimate {
            Ok((curvature, cubic)) if v1.is_finite() && (curvature + cubic).is_finite() => {
                (out.curvature, out.cubic, out.v2) = (curvature, cubic, curvature + cubic);
                (out.verdict, out.ratio, out.reason) = judge(v1, out.v2);
            }
            Ok(_) => out.reason = Some(NlinReason::NotFinite),
            Err(reason) => out.reason = Some(reason),
        }
        outcomes.push(out);
    }
    Ok(outcomes)
}

/// Probe 3 for output `o`, then the estimates.
fn assess_one(
    o: usize,
    c: &[f64],
    p: &mut Prober<'_>,
    found: &mut Probes,
    correlations: &Correlations<'_>,
    out: &mut NlinOutcome,
) -> Result<(f64, f64), NlinReason> {
    let n = c.len();
    let w: Vec<f64> = c.iter().zip(&p.u).map(|(c, u)| c * u).collect();
    let d = found.single.iter().map(|[up, down]| up[o] + down[o]).collect();
    let e = found.single.iter().zip(&w).map(|([up, down], w)| 0.5 * (up[o] - down[o]) - w).collect();
    let t = Along { w, d, e };
    let effect: Vec<f64> = found.single.iter().map(|[up, down]| up[o].abs() + down[o].abs()).collect();
    let mut paired: Vec<usize> = (0..n).collect();
    paired.sort_by(|&a, &b| effect[b].total_cmp(&effect[a]).then(a.cmp(&b)));
    paired.truncate(MAX_PAIRED);
    paired.sort_unstable();
    for (k, &i) in paired.iter().enumerate() {
        for &j in &paired[k + 1..] {
            out.probed_pairs += 1;
            if found.pair.contains_key(&(i, j)) {
                continue;
            }
            let mut corners = [const { Vec::new() }; 4];
            for (corner, (a, b)) in corners.iter_mut().zip(CORNERS) {
                *corner =
                    p.probe([(i, a), (j, b)].into_iter()).map_err(|_| NlinReason::ProbeFailed { input: Some(i) })?;
            }
            found.pair.insert((i, j), corners);
        }
    }
    let apart = |i: &usize| correlations.place[*i].is_some() && paired.binary_search(i).is_err();
    out.correlation_ignored = (0..n).any(|i| apart(&i));
    let estimates = || -> Result<(f64, f64), NumError> {
        let (mut curvature, mut cubic) = from_pairs(o, &t, &paired, &found.pair, correlations)?;
        if !found.draws.is_empty() {
            let (a, b) = from_draws(o, &t, &found.draws)?;
            (curvature, cubic) = (larger(curvature, a), larger(cubic, b));
        }
        Ok((curvature, cubic))
    };
    estimates().map_err(|_| NlinReason::NotFinite)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The limits belong to the better outcome.
    #[test]
    fn limits_of_the_outcome() {
        use NlinVerdict::{LinearAdequate, SecondOrderNeeded, UseMcm};
        let above = |x: f64| f64::from_bits(x.to_bits() + 1);
        for (v2, verdict) in [
            (0.0, LinearAdequate),
            (0.01, LinearAdequate),
            (above(0.01), SecondOrderNeeded),
            (0.1, SecondOrderNeeded),
            (above(0.1), UseMcm),
            (1e5, UseMcm),
        ] {
            assert_eq!(judge(1.0, v2), (verdict, Some(v2), None));
        }
        let vanishes = Some(NlinReason::FirstOrderVanishes);
        assert_eq!(judge(1.0, 1e7), (UseMcm, Some(1e7), vanishes));
        assert_eq!(judge(0.0, 0.0), (UseMcm, None, vanishes));
        assert_eq!(judge(0.0, 1.0), (UseMcm, None, vanishes));
        assert_eq!(judge(1e-300, 1e300), (UseMcm, None, vanishes));
    }

    /// The signs are those of the documentation, and no two inputs always have the same one.
    #[test]
    fn signs_are_the_bits_of_the_blocks() {
        let s: Vec<f64> = signs(3, 200).collect();
        assert_eq!(s.len(), 200);
        for i in [0usize, 31, 32, 127, 128, 199] {
            let word = rng::block(SIGN_SEED, 3, i as u64 / 128)[i % 128 / 32];
            assert_eq!(s[i], if (word >> (i % 32)) & 1 == 1 { -1.0 } else { 1.0 });
        }
        let draws: Vec<Vec<f64>> = (0..SIGN_DRAWS).map(|k| signs(k, 200).collect()).collect();
        for i in 0..200 {
            for j in 0..i {
                let together = draws.iter().filter(|d| d[i] == d[j]).count();
                assert!((64..=192).contains(&together), "{i} {j} {together}");
            }
        }
    }
}
