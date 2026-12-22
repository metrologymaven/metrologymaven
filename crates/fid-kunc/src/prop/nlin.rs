//! Whether a first-order result can be trusted. Spec node `UNC.PROP.NLIN`, algorithm
//! [`ALGORITHM_ID`] = `unc.prop.assess_nonlinearity@1.0.0`, criteria [`CRITERIA`] = `nlin@1`.
//!
//! [`assess_nonlinearity`] evaluates the model near the estimates and looks at what the straight
//! line of `UNC.PROP.LPU` leaves over. From that it estimates how much the variance would change
//! without the straight line, and says whether that is small. It never gives a sensitivity: those
//! come from the operators' derivatives, and here they are only compared with.
//!
//! # Probes (pinned)
//!
//! `x` are the estimates, `u_i` the standard deviations of the inputs' distributions, `c_i` the
//! sensitivities of an output `f`. A probe moves inputs by steps `s_i`, which are the differences
//! of the doubles that the model gets and so exact. What is left over there is
//! `r = f(x + s) - f(x) - l` with `l = sum c_i s_i`. Inputs go by their ordinal, which is their
//! place in ID order.
//!
//! 1. The estimates.
//! 2. Every input `i` by `+u_i` and by `-u_i`.
//! 3. For every pair `i < j` of the *paired inputs*, the four corners `(+-u_i, +-u_j)`. All
//!    inputs are paired up to [`MAX_PAIRED`]. If there are more, then those with the largest
//!    `|f(+u_i) - f(x)| + |f(-u_i) - f(x)|` for this output, ties by ordinal.
//! 4. [`DRAWS`] times a draw of all inputs and the one opposite. Draw `t` is at address
//!    `(DRAW_SEED, ordinal, t)`. An input without correlations comes from its distribution, and
//!    the opposite value is as far on the other side of the estimate. Only a triangle can lean
//!    to one side, and there the opposite value is draw `t + DRAWS`. Correlated inputs come from the
//!    normal distribution with their estimates, standard deviations and correlations, at the
//!    ordinal of the group's first input.
//!
//! # Estimates (pinned)
//!
//! **`V1`** is `sum w_i rho_ij w_j` with `w_i = c_i u_i`, the first-order variance. It is `u_c^2`
//! of the first-order result unless that counts an input with its scale and not with its standard
//! deviation, or stands for parts that cancel.
//!
//! **Along inputs and pairs**, from probes 2 and 3 (`+` and `-` for the side of each input):
//!
//! - `d_i = r(+) + r(-)`: the curvature along input `i`;
//! - `e_i = (r(+) - r(-)) / 2`: a cubic term;
//! - `m_ij = (r(++) - r(+-) - r(-+) + r(--)) / 4`: the mixed term;
//! - `q_ij = (r(++) + r(+-) - r(-+) - r(--)) / 4 - e_i`: the cubic term that is linear in `i` and
//!   quadratic in `j`, and `q_ji` in the same way.
//!
//! `curvature`: `h` has the `d_i` on its diagonal and the `m_ij` beside it, over the paired
//! inputs, `R` is their correlation matrix: `tr((h R)^2) / 2`, plus `d_i^2 / 2` for every other
//! input. This is the variance of the quadratic part for normal inputs. Without correlations it
//! is `sum d_i^2 / 2 + sum m_ij^2`.
//!
//! `cubic`: `sum (6 |w_i e_i| + 15 e_i^2) + sum (2 |w_i q_ij| + 3 q_ij^2)`, the second sum over
//! both orders of every pair: each term alone with its first-order contribution, for normal
//! inputs without correlations. Terms that share an input can add up to more.
//!
//! **Over the whole distribution**, from probe 4: `sampled` is the variance of `r` plus the size
//! of twice its covariance with `l`, `mean(r^2) - mean(r)^2 + 2 |mean((r - mean(r)) l)|`. No term is left out
//! there, whatever its order and the number of its inputs. But it is an estimate from
//! `2 DRAWS` points. For normal inputs its relative standard deviation is about 13 % for a product
//! of two inputs, 17 % for a square, 26 % for `x y^2` and 65 % for a fourth power. Where nothing is
//! to be added, the covariance adds about `2 sqrt(var(r) V1 / DRAWS)`.
//!
//! # Outcome (the first that holds)
//!
//! 1. A probe without a finite value: `use_mcm`, reason `probe_failed`, with the input.
//! 2. An estimate that overflows: `use_mcm`, reason `not_finite`.
//! 3. The first-order result says that a kink is in reach of this output: `use_mcm`, reason
//!    `kink_in_reach`.
//! 4. `V1 = 0` or `V1 < 1e-6 V2`: `use_mcm`, reason `first_order_vanishes`.
//! 5. `ratio = V2 / V1 <= 0.01`: `linear_adequate`. `ratio <= 0.1`: `second_order_needed`. Else
//!    `use_mcm`.
//!
//! **`V2`** is `curvature + cubic`, unless `sampled` gives a worse outcome by rules 4 and 5. Then
//! it is `sampled`.
//!
//! The rounding of the model's values can make `V2` larger, never much smaller. It matters if an
//! uncertainty is in the last digits of the value.
//!
//! # What it cannot see
//!
//! What happens only in a part of the distribution that 1024 points are likely to miss, such as a
//! step more than three standard uncertainties away. A term of high order can be more than
//! `sampled` says. `UNC.PROP.VALID` compares with a full propagation of distributions.
//!
//! Determinism D0, KNP-1: no FMA, sums through `fid_num::red`.

use std::collections::btree_map::Entry;
use std::collections::BTreeMap;

use fid_kci::kci::json::to_canonical;
use fid_num::{red, NumError};

use super::estimates::{expectations, placed};
use super::lpu::comb::{hex, object, text, CombError, LpuResult};
use super::mcm::block::BlockModel;
use super::propagate::{Engine, LpuError};
use crate::dist::{Correlation, Distribution, MvNormal, Params, Quantity};
use crate::model::{UncertaintyModel, ValidModel};
use crate::statement::{NlinVerdict, Nonlinearity};

/// Algorithm ID of this rule set.
pub const ALGORITHM_ID: &str = "unc.prop.assess_nonlinearity@1.0.0";
/// The criteria, as they are recorded in a statement.
pub const CRITERIA: &str = "nlin@1";
/// Most inputs whose pairs are probed one by one.
pub const MAX_PAIRED: usize = 32;
/// Draws of all inputs from their distributions, each with the one opposite.
pub const DRAWS: u64 = 512;
/// Seed of those draws.
pub const DRAW_SEED: u64 = 0x6e6c_696e_4031;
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
    /// An operator on the way to the output has a kink in reach, says the first-order result.
    KinkInReach,
    /// The first-order variance is zero, or nothing beside the rest.
    FirstOrderVanishes,
}

impl NlinReason {
    /// Stable code.
    pub const fn code(self) -> &'static str {
        match self {
            NlinReason::ProbeFailed { .. } => "probe_failed",
            NlinReason::NotFinite => "not_finite",
            NlinReason::KinkInReach => "kink_in_reach",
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
    /// First-order variance, 0 if it is not finite.
    pub v1: f64,
    /// Estimated change of the variance without the straight line: `curvature + cubic`, or
    /// `sampled` if that gives a worse outcome. 0 if there is no estimate (`probe_failed`,
    /// `not_finite`).
    pub v2: f64,
    /// Along inputs and pairs: the second differences.
    pub curvature: f64,
    /// Along inputs and pairs: what the slope misses.
    pub cubic: f64,
    /// Over the whole distribution of the inputs.
    pub sampled: f64,
    /// `v2 / v1`, if that is a number.
    pub ratio: Option<f64>,
    /// Inputs that were moved one by one.
    pub probed_inputs: u32,
    /// Pairs that were moved together.
    pub probed_pairs: u32,
    /// The model has more than [`MAX_PAIRED`] inputs: only `sampled` has the other pairs.
    pub cross_terms_truncated: bool,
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
        let mut doc = vec![
            ("algorithm", text(ALGORITHM_ID)),
            ("criteria", text(CRITERIA)),
            ("cross_terms_truncated", text(if self.cross_terms_truncated { "true" } else { "false" })),
            ("cubic", hex(self.cubic)),
            ("curvature", hex(self.curvature)),
            ("output", text(&self.output)),
            ("probed_inputs", text(&self.probed_inputs.to_string())),
            ("probed_pairs", text(&self.probed_pairs.to_string())),
            ("sampled", hex(self.sampled)),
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

/// The model at one probe.
struct Probe {
    /// Per output: the change of its value.
    change: Vec<f64>,
    /// The inputs that were moved, and how far.
    steps: Vec<(usize, f64)>,
}

impl Probe {
    /// `(l, r)` for output `o` with the sensitivities `c`: what the straight line gives, and
    /// what it leaves over.
    fn split(&self, o: usize, c: &[f64]) -> Result<(f64, f64), NumError> {
        let line: Vec<f64> = self.steps.iter().map(|&(i, s)| c[i] * s).collect();
        let line = red::sum(&line)?;
        Ok((line, self.change[o] - line))
    }
}

struct Prober<'k> {
    bound: BlockModel<'k>,
    x: Vec<f64>,
    u: Vec<f64>,
    /// Outputs at the estimates.
    f0: Vec<f64>,
    /// Scratch, one per value slot.
    v: Vec<f64>,
    /// Whether the caller wants no more probes.
    stop: &'k dyn Fn() -> bool,
    stopped: bool,
}

/// A probe at which the model has no finite value.
struct Failed;

impl Prober<'_> {
    /// The model with every input `i` that `to` gives moved to that value.
    fn probe(&mut self, to: impl Iterator<Item = (usize, f64)>) -> Result<Probe, Failed> {
        self.stopped = self.stopped || (self.stop)();
        if self.stopped {
            return Err(Failed);
        }
        self.v[..self.x.len()].copy_from_slice(&self.x);
        let mut steps = Vec::new();
        for (i, value) in to {
            self.v[i] = value;
            steps.push((i, value - self.x[i]));
        }
        self.bound.operate(&mut self.v, 0).map_err(|_| Failed)?;
        let change = self.bound.output_slots().iter().zip(&self.f0).map(|(&s, f0)| self.v[s] - f0).collect();
        Ok(Probe { change, steps })
    }

    /// The value of input `i`, `side` standard uncertainties from its estimate.
    fn moved(&self, i: usize, side: f64) -> (usize, f64) {
        (i, self.x[i] + side * self.u[i])
    }
}

/// Draws all inputs at once (probe 4).
struct Sampler<'m> {
    model: &'m UncertaintyModel,
    /// Per group of correlated inputs: their ordinals, and the distribution.
    groups: Vec<(Vec<usize>, MvNormal)>,
    /// The inputs that are in no group.
    alone: Vec<usize>,
    /// The expectations of the distributions. The estimates can be others.
    means: Vec<f64>,
}

impl<'m> Sampler<'m> {
    fn new(model: &'m UncertaintyModel, means: &[f64], u: &[f64]) -> Result<Sampler<'m>, CombError> {
        let inputs = model.inputs();
        let mut alone: Vec<usize> = (0..inputs.len()).collect();
        let mut groups = Vec::new();
        for group in model.correlations() {
            let members: Vec<usize> =
                group.inputs.iter().filter_map(|id| inputs.iter().position(|n| n.id == *id)).collect();
            let of = |values: &[f64]| -> Vec<Quantity> {
                members.iter().map(|&i| Quantity::new(values[i], inputs[i].unit)).collect()
            };
            let matrix = Correlation::new(members.len(), group.matrix.iter().flatten().copied().collect())?;
            let normal = MvNormal::new(&of(means), &of(u), matrix)?;
            alone.retain(|i| !members.contains(i));
            groups.push((members, normal));
        }
        Ok(Sampler { model, groups, alone, means: means.to_vec() })
    }

    /// Draw `t` of every input, and the opposite one, by ordinal.
    fn draw(&self, x: &[f64], t: u64) -> Result<[Vec<f64>; 2], Failed> {
        let mut values = [x.to_vec(), x.to_vec()];
        let mut set = |i: usize, value: f64, opposite: f64| {
            values[0][i] = value;
            values[1][i] = opposite;
        };
        for (members, normal) in &self.groups {
            let stream = members.first().copied().unwrap_or(0) as u64;
            let drawn = normal.sample(DRAW_SEED, stream, t..t + 1).map_err(|_| Failed)?;
            for (&i, value) in members.iter().zip(drawn) {
                let value = at_estimate(value, self.means[i], x[i]);
                set(i, value, x[i] - (value - x[i]));
            }
        }
        for &i in &self.alone {
            let [value, opposite] = draw_one(&self.model.inputs()[i].distribution, self.means[i], i as u64, x[i], t)?;
            set(i, value, opposite);
        }
        Ok(values)
    }
}

/// A draw at the estimate `x`. Where that is the expectation, the draw stays as it is.
fn at_estimate(value: f64, mean: f64, x: f64) -> f64 {
    if x == mean {
        value
    } else {
        placed(value, mean, x)
    }
}

/// Draw `t` from a distribution with the expectation `mean`, at the estimate `x`, and the opposite one: the mirror image, or
/// for the one kind of distribution that can lean a draw of its own.
fn draw_one(from: &Distribution, mean: f64, stream: u64, x: f64, t: u64) -> Result<[f64; 2], Failed> {
    let at = |t: u64| from.sample_at(DRAW_SEED, stream, t).map(|drawn| at_estimate(drawn, mean, x)).map_err(|_| Failed);
    let value = at(t)?;
    let leans = matches!(from.params(), Params::Tri { a, b, c } if c - a != b - c);
    Ok([value, if leans { at(t + DRAWS)? } else { x - (value - x) }])
}

/// How the inputs of the model go together.
struct Whole<'m> {
    correlations: Correlations<'m>,
    sampler: Sampler<'m>,
}

/// What the probes found, for all outputs.
struct Probes {
    /// Per input: moved up, moved down.
    single: Vec<[Probe; 2]>,
    /// Per pair `i < j`: `++`, `+-`, `-+`, `--`.
    pair: BTreeMap<(usize, usize), [Probe; 4]>,
    /// Every draw and the one opposite, once they were needed.
    draws: Vec<Probe>,
}

const CORNERS: [(f64, f64); 4] = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)];

/// Probe 2 of the module documentation.
fn probe_single(p: &mut Prober<'_>) -> Result<Probes, NlinReason> {
    let n = p.x.len();
    let mut single = Vec::with_capacity(n);
    for i in 0..n {
        let mut side = |s: f64| {
            let to = p.moved(i, s);
            p.probe([to].into_iter()).map_err(|_| NlinReason::ProbeFailed { input: Some(i) })
        };
        single.push([side(1.0)?, side(-1.0)?]);
    }
    Ok(Probes { single, pair: BTreeMap::new(), draws: Vec::new() })
}

/// Probe 4.
fn probe_draws(p: &mut Prober<'_>, sampler: &Sampler<'_>) -> Result<Vec<Probe>, Failed> {
    let mut draws = Vec::new();
    for t in 0..DRAWS {
        for values in sampler.draw(&p.x, t)? {
            draws.push(p.probe(values.into_iter().enumerate())?);
        }
    }
    Ok(draws)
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

    /// The ordinals of the inputs in each group.
    fn groups(&self) -> Vec<Vec<usize>> {
        let mut groups = vec![Vec::new(); self.model.correlations().len()];
        for (i, place) in self.place.iter().enumerate() {
            if let Some((g, _)) = place {
                groups[*g].push(i);
            }
        }
        groups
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
struct Along<'c> {
    /// Sensitivities.
    c: &'c [f64],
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
    t: &Along<'_>,
    paired: &[usize],
    pairs: &BTreeMap<(usize, usize), [Probe; 4]>,
    correlations: &Correlations<'_>,
) -> Result<(f64, f64), NumError> {
    let size = paired.len();
    let mut h = vec![vec![0.0; size]; size];
    let mut cubic: Vec<f64> = t.w.iter().zip(&t.e).flat_map(|(w, e)| [6.0 * (w * e).abs(), 15.0 * (e * e)]).collect();
    for (a, &i) in paired.iter().enumerate() {
        h[a][a] = t.d[i];
        for (b, &j) in paired.iter().enumerate().skip(a + 1) {
            let Some(corners) = pairs.get(&(i, j)) else { continue };
            let mut left = [0.0; 4];
            for (left, corner) in left.iter_mut().zip(corners) {
                (_, *left) = corner.split(o, t.c)?;
            }
            let [pp, pm, mp, mm] = left;
            let mixed = ((pp - pm) - (mp - mm)) * 0.25;
            h[a][b] = mixed;
            h[b][a] = mixed;
            let of_i = ((pp - mp) + (pm - mm)) * 0.25 - t.e[i];
            let of_j = ((pp - pm) + (mp - mm)) * 0.25 - t.e[j];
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

/// `sampled`, from the draws.
fn from_draws(o: usize, c: &[f64], draws: &[Probe]) -> Result<f64, NumError> {
    let mut left = Vec::with_capacity(draws.len());
    let mut lines = Vec::with_capacity(draws.len());
    for draw in draws {
        let (line, r) = draw.split(o, c)?;
        left.push(r);
        lines.push(line);
    }
    let squares: Vec<f64> = left.iter().map(|r| r * r).collect();
    let mean = red::mean(&left)?;
    let beside: Vec<f64> = left.iter().zip(&lines).map(|(r, line)| (r - mean) * line).collect();
    Ok(larger(red::mean(&squares)? - mean * mean, 0.0) + 2.0 * red::mean(&beside)?.abs())
}

/// `V1`.
fn first_order(w: &[f64], correlations: &Correlations<'_>) -> Result<f64, NumError> {
    let mut terms: Vec<f64> = w.iter().map(|w| w * w).collect();
    for members in correlations.groups() {
        for (k, &i) in members.iter().enumerate() {
            terms.extend(members[k + 1..].iter().map(|&j| 2.0 * (w[i] * correlations.rho(i, j) * w[j])));
        }
    }
    Ok(larger(red::sum(&terms)?, 0.0))
}

/// Outcome, ratio and reason.
type Judged = (NlinVerdict, Option<f64>, Option<NlinReason>);

/// Rules 4 and 5 of the outcome.
fn judge(v1: f64, v2: f64) -> Judged {
    let ratio = Some(v2 / v1).filter(|r| r.is_finite());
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
    assess_nonlinearity_until(model, engine, lpu, &|| false)
}

/// [`assess_nonlinearity`], which ends with `cancelled` once `stop` says so. It is asked before each
/// evaluation of the model; there are two for each input, and up to about 3000 for each output.
pub fn assess_nonlinearity_until(
    model: &ValidModel,
    engine: &Engine<'_>,
    lpu: &LpuResult,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<NlinOutcome>, LpuError> {
    let m = model.model();
    let n = m.inputs().len();
    let fits = lpu.model_digest == m.digest()
        && lpu.outputs.len() == m.outputs().len()
        && lpu.outputs.iter().zip(m.outputs()).all(|(r, o)| r.id == o.id && r.sensitivities.len() == n)
        && lpu.estimates.as_ref().is_none_or(|x| x.len() == n && x.iter().all(|x| x.is_finite()));
    if !fits {
        return Err(CombError::Values.into());
    }
    let bound = BlockModel::prepare(model, engine.manifest, engine.kernel).map_err(LpuError::Kernel)?;
    // At the point where `lpu` was evaluated.
    let means = expectations(m).map_err(CombError::from)?;
    let x = lpu.estimates.clone().unwrap_or_else(|| means.clone());
    let mut u = Vec::with_capacity(n);
    for input in m.inputs() {
        u.push(input.distribution.std_uncertainty().map_err(CombError::from)?);
    }
    let v = vec![0.0; bound.slots()];
    let mut p = Prober { f0: vec![0.0; m.outputs().len()], bound, x, u, v, stop, stopped: false };
    let mut probes = match p.probe(std::iter::empty()) {
        Ok(at_estimates) => {
            p.f0 = at_estimates.change;
            probe_single(&mut p)
        }
        Err(Failed) => Err(NlinReason::ProbeFailed { input: None }),
    };
    let whole = Whole { correlations: Correlations::new(m), sampler: Sampler::new(m, &means, &p.u)? };
    let mut outcomes = Vec::with_capacity(lpu.outputs.len());
    for (o, first) in lpu.outputs.iter().enumerate() {
        let w: Vec<f64> = first.sensitivities.iter().zip(&p.u).map(|(c, u)| c * u).collect();
        let v1 = first_order(&w, &whole.correlations).ok();
        let mut out = NlinOutcome {
            output: first.id.clone(),
            verdict: NlinVerdict::UseMcm,
            v1: v1.unwrap_or(0.0),
            v2: 0.0,
            curvature: 0.0,
            cubic: 0.0,
            sampled: 0.0,
            ratio: None,
            probed_inputs: n as u32,
            probed_pairs: 0,
            cross_terms_truncated: n > MAX_PAIRED,
            reason: None,
        };
        let estimates = match &mut probes {
            Ok(found) => assess_one(o, &first.sensitivities, w, &mut p, found, &whole, &mut out),
            Err(reason) => Err(*reason),
        };
        match (estimates, v1) {
            (Ok([curvature, cubic, sampled]), Some(v1)) if (curvature + cubic + sampled).is_finite() => {
                (out.curvature, out.cubic, out.sampled, out.v2) = (curvature, cubic, sampled, curvature + cubic);
                let mut found = judge(v1, out.v2);
                let drawn = judge(v1, sampled);
                if badness(&drawn) > badness(&found) {
                    (out.v2, found) = (sampled, drawn);
                }
                (out.verdict, out.ratio, out.reason) = found;
                if first.kink_in_reach {
                    (out.verdict, out.reason) = (NlinVerdict::UseMcm, Some(NlinReason::KinkInReach));
                }
            }
            (Err(reason), _) => out.reason = Some(reason),
            _ => out.reason = Some(NlinReason::NotFinite),
        }
        // What was found without the probes that are missing says nothing.
        if p.stopped {
            return Err(LpuError::Cancelled);
        }
        outcomes.push(out);
    }
    Ok(outcomes)
}

/// The order of the outcomes of [`judge`], the worst one last.
fn badness(found: &Judged) -> u8 {
    match found {
        (_, _, Some(_)) => 3,
        (NlinVerdict::UseMcm, ..) => 2,
        (NlinVerdict::SecondOrderNeeded, ..) => 1,
        (NlinVerdict::LinearAdequate, ..) => 0,
    }
}

/// Probes 3 and 4 for output `o`, then `[curvature, cubic, sampled]`.
fn assess_one(
    o: usize,
    c: &[f64],
    w: Vec<f64>,
    p: &mut Prober<'_>,
    found: &mut Probes,
    whole: &Whole<'_>,
    out: &mut NlinOutcome,
) -> Result<[f64; 3], NlinReason> {
    let n = c.len();
    let effect: Vec<f64> = found.single.iter().map(|[up, down]| up.change[o].abs() + down.change[o].abs()).collect();
    let mut paired: Vec<usize> = (0..n).collect();
    paired.sort_by(|&a, &b| effect[b].total_cmp(&effect[a]).then(a.cmp(&b)));
    paired.truncate(MAX_PAIRED);
    paired.sort_unstable();
    for (k, &i) in paired.iter().enumerate() {
        for &j in &paired[k + 1..] {
            if let Entry::Vacant(place) = found.pair.entry((i, j)) {
                let mut corner = |(a, b): (f64, f64)| {
                    let to = [p.moved(i, a), p.moved(j, b)];
                    p.probe(to.into_iter()).map_err(|_| NlinReason::ProbeFailed { input: Some(i) })
                };
                let [pp, pm, mp, mm] = CORNERS;
                place.insert([corner(pp)?, corner(pm)?, corner(mp)?, corner(mm)?]);
            }
            out.probed_pairs += 1;
        }
    }
    if found.draws.is_empty() {
        found.draws = probe_draws(p, &whole.sampler).map_err(|_| NlinReason::ProbeFailed { input: None })?;
    }
    let estimates = || -> Result<[f64; 3], NumError> {
        let (mut d, mut e) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for [up, down] in &found.single {
            let ((_, up), (_, down)) = (up.split(o, c)?, down.split(o, c)?);
            d.push(up + down);
            e.push(0.5 * (up - down));
        }
        let (curvature, cubic) = from_pairs(o, &Along { c, w, d, e }, &paired, &found.pair, &whole.correlations)?;
        Ok([curvature, cubic, from_draws(o, c, &found.draws)?])
    };
    estimates().map_err(|_| NlinReason::NotFinite)
}

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;
    use crate::dist::UnitCode;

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
        assert_eq!(judge(1.0, 1e6), (UseMcm, Some(1e6), None));
        assert_eq!(judge(1.0, 1.000_001e6), (UseMcm, Some(1.000_001e6), vanishes));
        assert_eq!(judge(0.0, 0.0), (UseMcm, None, vanishes));
        assert_eq!(judge(0.0, 1.0), (UseMcm, None, vanishes));
        assert_eq!(judge(1e-300, 1e300), (UseMcm, None, vanishes));
        // Each of these is worse than the one before.
        let order = [0.0, 0.05, 1.0, 1e9].map(|v2| badness(&judge(1.0, v2)));
        assert!(order.windows(2).all(|p| p[0] < p[1]), "{order:?}");
    }

    /// A leaning triangle has no mirror image, so its opposite draw is another draw.
    #[test]
    fn opposite_draws() {
        let q = |x| Quantity::new(x, UnitCode::One);
        let tri = |c| Distribution::tri(q(0.0), q(3.0), q(c));
        for (d, leans) in [(tri(0.0), true), (tri(1.5), false), (Distribution::rect(q(0.0), q(3.0)), false)] {
            let Ok(d) = d else { panic!("a distribution") };
            let Ok(x) = d.expectation() else { panic!("an expectation") };
            for t in 0..DRAWS {
                let (here, there) = (draw_one(&d, x, 7, x, t), draw_one(&d, x, 7, x, t + DRAWS));
                let (Ok([a, b]), Ok([c, _])) = (here, there) else { panic!("draws") };
                assert!((0.0..=3.0).contains(&b) && a != b);
                assert_eq!(b == c, leans);
                assert_eq!((a + b - 2.0 * x).abs() < 1e-15, !leans);
            }
        }
    }
}
