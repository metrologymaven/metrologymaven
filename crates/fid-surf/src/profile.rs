//! 1D profile surface height parameters (`ISO 21920-2:2021`, cl. 4.2; legacy `ISO 4287:1997`,
//! cl. 4.1-4.2; `interpretation: provisional`).

use fid_kci::kci::Sha256;
use fid_num::err::NumError;
use fid_num::f::{total_max, total_min};
use fid_types::{Determinism, Digest, SideEffect};

use crate::detrend::detrend_profile;
use crate::error::SurfError;
use crate::num_ops::{
    canonical_f64_bits, compute_eval_moments, norm_zero, scale_by_pow2, try_vec_with_capacity, BlockStreamSum,
};

/// Sub-domain byte distinguishing 1D profile evaluations from areal evaluations inside `FIDSURF01`.
const PROFILE_SUBTAG: u8 = 0x02;

/// Global reference-line detrending policy for 1D profile evaluation (`D-071`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProfileDetrend {
    /// Assume caller supplied zero-referenced pre-leveled heights; subtract no trend.
    None,
    /// Subtract the global arithmetic mean height over all valid samples before partitioning.
    MeanLine,
    /// Subtract the global least-squares line over all valid samples before partitioning (2-pass
    /// double-double MGS QR).
    LeastSquaresLine,
}

impl ProfileDetrend {
    /// Stable lowercase wire label.
    pub const fn as_str(self) -> &'static str {
        match self {
            ProfileDetrend::None => "none",
            ProfileDetrend::MeanLine => "mean_line",
            ProfileDetrend::LeastSquaresLine => "least_squares_line",
        }
    }

    pub(crate) const fn tag(self) -> u8 {
        match self {
            ProfileDetrend::None => 0,
            ProfileDetrend::MeanLine => 1,
            ProfileDetrend::LeastSquaresLine => 2,
        }
    }
}

/// Evaluation options for [`evaluate_profile`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfileOptions {
    /// Global detrending policy computed across all valid samples before section partitioning.
    pub detrend: ProfileDetrend,
    /// Number of contiguous sampling-length sections (`1 <= n <= sample_count`, default `1`).
    pub n_sampling_lengths: usize,
    /// Maximum allowed fraction of non-measured (void) samples in `[0.0, 1.0]`.
    pub max_void_fraction: f64,
}

impl Default for ProfileOptions {
    fn default() -> Self {
        Self {
            detrend: ProfileDetrend::LeastSquaresLine,
            n_sampling_lengths: 1,
            max_void_fraction: crate::DEFAULT_MAX_VOID_FRACTION,
        }
    }
}

impl ProfileOptions {
    /// Standard 5-section ISO evaluation configuration (`n_sampling_lengths = 5`, `D-071`).
    pub const fn iso_five_sections() -> Self {
        Self {
            detrend: ProfileDetrend::LeastSquaresLine,
            n_sampling_lengths: 5,
            max_void_fraction: crate::DEFAULT_MAX_VOID_FRACTION,
        }
    }

    /// Constructs options with the given detrending policy and `n_sampling_lengths = 1`.
    pub const fn with_detrend(detrend: ProfileDetrend) -> Self {
        Self { detrend, n_sampling_lengths: 1, max_void_fraction: crate::DEFAULT_MAX_VOID_FRACTION }
    }

    /// Constructs options permitting zero voids (`max_void_fraction = 0.0`).
    pub const fn strict_no_voids(detrend: ProfileDetrend, n_sampling_lengths: usize) -> Self {
        Self { detrend, n_sampling_lengths, max_void_fraction: 0.0 }
    }
}

/// Deterministic `D0` ISO 21920-2 / legacy ISO 4287 1D profile height evaluation (`D-071`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileEvaluation {
    /// Total samples in the profile (valid + void).
    pub sample_count: usize,
    /// Lateral sample spacing along the trace in metres.
    pub dx_m: f64,
    /// Applied global detrending policy.
    pub detrend: ProfileDetrend,
    /// Number of sampling-length sections evaluated.
    pub n_sampling_lengths: usize,
    /// Count of valid (non-void) height samples.
    pub valid_count: usize,
    /// Count of void (non-measured) samples.
    pub void_count: usize,
    /// Void fraction `void_count / sample_count`.
    pub void_fraction: f64,
    /// Arithmetical mean height `Ra` over evaluation length in metres (`ISO 21920-2:2021`, cl. 4.2).
    pub ra_m: f64,
    /// Root-mean-square height `Rq` over evaluation length in metres (`ISO 21920-2:2021`, cl. 4.2).
    pub rq_m: f64,
    /// Mean section maximum peak height `Rp = mean(rp_k)` in metres (`ISO 21920-2:2021`, cl. 4.2).
    pub rp_m: f64,
    /// Mean section maximum pit depth `Rv = mean(rv_k)` in metres (`ISO 21920-2:2021`, cl. 4.2).
    pub rv_m: f64,
    /// Total height `Rt` over evaluation length in metres (`ISO 21920-2:2021`, cl. 4.2).
    pub rt_m: f64,
    /// Mean section maximum height `Rz = Rp + Rv = mean(rp_k + rv_k)` in metres (`ISO 21920-2:2021`, cl. 4.2).
    pub rz_m: f64,
    /// Maximum section height `Rzx = max_k(rp_k + rv_k)` in metres (`ISO 21920-2:2021`, cl. 4.2; replaces legacy `ISO 4288:1996` `Rz1max`).
    pub rz_max_m: f64,
    /// Skewness `Rsk` over evaluation length (dimensionless; `None` on exact zero-variance profiles).
    pub rsk: Option<f64>,
    /// Kurtosis `Rku` over evaluation length (dimensionless; `None` on exact zero-variance profiles).
    pub rku: Option<f64>,
    /// Provisional honesty status (`D-045`, `D-071`).
    pub interpretation: crate::InterpretationStatus,
    /// Standard designator and clause citation (no copyrighted standard prose).
    pub standard_citation: &'static str,
    /// Determinism class (`Determinism::D0`).
    pub determinism: Determinism,
    /// Side-effect class (`SideEffect::R1`).
    pub side_effect: SideEffect,
    /// Domain-separated canonical SHA-256 digest (`FIDSURF01`, `D-062`, `D-071`).
    pub canonical_digest: Digest,
}

/// Evaluates deterministic `D0` ISO 21920-2 / legacy ISO 4287 1D profile height parameters
/// (`Ra`, `Rq`, `Rp`, `Rv`, `Rt`, `Rz`, `Rzx` [`rz_max_m`], `Rsk`, `Rku`).
pub fn evaluate_profile(
    dx_m: f64,
    heights_m: &[Option<f64>],
    options: &ProfileOptions,
) -> Result<ProfileEvaluation, SurfError> {
    const OP: &str = "surf.profile.sections";
    let sample_count = heights_m.len();
    if sample_count == 0 {
        return Err(SurfError::EmptyProfile);
    }
    if !dx_m.is_finite() || dx_m <= 0.0 {
        return Err(SurfError::InvalidSpacing { field: "dx_m" });
    }
    if options.n_sampling_lengths == 0 || options.n_sampling_lengths > sample_count {
        return Err(SurfError::InvalidSamplingLengths { n_sampling_lengths: options.n_sampling_lengths, sample_count });
    }
    if !options.max_void_fraction.is_finite() || options.max_void_fraction < 0.0 || options.max_void_fraction > 1.0 {
        return Err(SurfError::InvalidOption {
            field: "max_void_fraction",
            detail: "must be finite and in [0.0, 1.0]",
        });
    }

    let mut valid_count = 0usize;
    let mut void_count = 0usize;
    for (idx, cell) in heights_m.iter().enumerate() {
        match *cell {
            Some(z) => {
                if !z.is_finite() {
                    return Err(SurfError::NonFiniteHeight { index: idx });
                }
                valid_count += 1;
            }
            None => void_count += 1,
        }
    }
    if valid_count == 0 {
        return Err(SurfError::NoValidSamples);
    }
    let void_fraction = norm_zero((void_count as f64) / (sample_count as f64));
    if void_fraction > options.max_void_fraction {
        return Err(SurfError::VoidFractionExceeded {
            void_count,
            total_count: sample_count,
            void_fraction,
            max_void_fraction: options.max_void_fraction,
        });
    }

    let mut valid_indices = try_vec_with_capacity(valid_count)?;
    let mut valid_z = try_vec_with_capacity(valid_count)?;
    for (idx, cell) in heights_m.iter().enumerate() {
        if let Some(z) = *cell {
            valid_indices.push(idx);
            valid_z.push(norm_zero(z));
        }
    }

    // Global detrending BEFORE section partitioning (D-071).
    let residuals = detrend_profile(&valid_indices, &valid_z, options.detrend)?;
    let moments = compute_eval_moments(&residuals, "surf.profile.moments")?;

    // Partition into contiguous index spans [(k * N) / n .. ((k + 1) * N) / n] using u128 arithmetic
    // so 32-bit wasm32 never overflows and no tail sample is silently dropped.
    let n_sec = options.n_sampling_lengths;
    let mut acc_rp = BlockStreamSum::new(n_sec)?;
    let mut acc_rv = BlockStreamSum::new(n_sec)?;
    let mut rz_max_m = 0.0_f64;

    let mut cursor = 0usize;
    for k in 0..n_sec {
        let end = (((k as u128 + 1) * (sample_count as u128)) / (n_sec as u128)) as usize;
        let sec_start = cursor;
        while cursor < valid_indices.len() && valid_indices[cursor] < end {
            cursor += 1;
        }
        if cursor == sec_start {
            return Err(SurfError::EmptySamplingSection { section: k, n_sampling_lengths: n_sec });
        }

        if !residuals.all_zero {
            let mut sec_max = residuals.u[sec_start];
            let mut sec_min = residuals.u[sec_start];
            for &val in &residuals.u[sec_start + 1..cursor] {
                sec_max = total_max(sec_max, val)?;
                sec_min = total_min(sec_min, val)?;
            }
            let rp_k = if sec_max > 0.0 { sec_max } else { 0.0 };
            let rv_k = if sec_min < 0.0 { -sec_min } else { 0.0 };
            acc_rp.push(rp_k)?;
            acc_rv.push(rv_k)?;

            let rp_k_m = norm_zero(scale_by_pow2(rp_k, residuals.exp, OP)?);
            let rv_k_m = norm_zero(scale_by_pow2(rv_k, residuals.exp, OP)?);
            let rz_k_m = norm_zero(rp_k_m + rv_k_m);
            if !rz_k_m.is_finite() {
                return Err(SurfError::Numeric(NumError::Infinite { op: OP, index: None }));
            }
            rz_max_m = total_max(rz_max_m, rz_k_m)?;
        }
    }

    let (rp_m, rv_m, rz_m, rz_max_m) = if residuals.all_zero {
        (0.0, 0.0, 0.0, 0.0)
    } else {
        let n_sec_f = n_sec as f64;
        let rp_s = acc_rp.finish()? / n_sec_f;
        let rv_s = acc_rv.finish()? / n_sec_f;
        let rp_m = norm_zero(scale_by_pow2(rp_s, residuals.exp, OP)?);
        let rv_m = norm_zero(scale_by_pow2(rv_s, residuals.exp, OP)?);
        let rz_m = norm_zero(rp_m + rv_m);
        if !rz_m.is_finite() {
            return Err(SurfError::Numeric(NumError::Infinite { op: OP, index: None }));
        }
        (rp_m, rv_m, rz_m, norm_zero(rz_max_m))
    };

    let interpretation = crate::InterpretationStatus::Provisional;
    let standard_citation = crate::ISO_21920_2_CITATION;
    let determinism = crate::SURF_DETERMINISM;
    let side_effect = crate::SURF_SIDE_EFFECT;

    let canonical_digest = compute_profile_digest(&ProfileDigestInput {
        sample_count,
        dx_m,
        options,
        heights_m,
        valid_count,
        void_count,
        void_fraction,
        ra_m: moments.abs_mean_m,
        rq_m: moments.rms_m,
        rp_m,
        rv_m,
        rt_m: moments.peak_to_valley_m,
        rz_m,
        rz_max_m,
        rsk: moments.skewness,
        rku: moments.kurtosis,
        interpretation,
        standard_citation,
        determinism,
        side_effect,
    });

    Ok(ProfileEvaluation {
        sample_count,
        dx_m: norm_zero(dx_m),
        detrend: options.detrend,
        n_sampling_lengths: n_sec,
        valid_count,
        void_count,
        void_fraction,
        ra_m: moments.abs_mean_m,
        rq_m: moments.rms_m,
        rp_m,
        rv_m,
        rt_m: moments.peak_to_valley_m,
        rz_m,
        rz_max_m,
        rsk: moments.skewness,
        rku: moments.kurtosis,
        interpretation,
        standard_citation,
        determinism,
        side_effect,
        canonical_digest,
    })
}

fn hash_str(h: &mut Sha256, s: &str) {
    let b = s.as_bytes();
    h.update(&(b.len() as u64).to_le_bytes());
    h.update(b);
}

fn hash_opt_f64(h: &mut Sha256, v: Option<f64>) {
    match v {
        Some(x) => {
            h.update(&[1u8]);
            h.update(&canonical_f64_bits(x));
        }
        None => h.update(&[0u8]),
    }
}

struct ProfileDigestInput<'a> {
    sample_count: usize,
    dx_m: f64,
    options: &'a ProfileOptions,
    heights_m: &'a [Option<f64>],
    valid_count: usize,
    void_count: usize,
    void_fraction: f64,
    ra_m: f64,
    rq_m: f64,
    rp_m: f64,
    rv_m: f64,
    rt_m: f64,
    rz_m: f64,
    rz_max_m: f64,
    rsk: Option<f64>,
    rku: Option<f64>,
    interpretation: crate::InterpretationStatus,
    standard_citation: &'static str,
    determinism: Determinism,
    side_effect: SideEffect,
}

fn compute_profile_digest(inp: &ProfileDigestInput<'_>) -> Digest {
    let mut h = Sha256::new();
    h.update(crate::DIGEST_TAG);
    h.update(&[PROFILE_SUBTAG]);
    h.update(&(inp.sample_count as u64).to_le_bytes());
    h.update(&canonical_f64_bits(inp.dx_m));
    h.update(&[inp.options.detrend.tag()]);
    h.update(&(inp.options.n_sampling_lengths as u64).to_le_bytes());
    h.update(&canonical_f64_bits(inp.options.max_void_fraction));
    h.update(&(inp.heights_m.len() as u64).to_le_bytes());
    for &cell in inp.heights_m {
        hash_opt_f64(&mut h, cell);
    }
    h.update(&(inp.valid_count as u64).to_le_bytes());
    h.update(&(inp.void_count as u64).to_le_bytes());
    h.update(&canonical_f64_bits(inp.void_fraction));
    h.update(&canonical_f64_bits(inp.ra_m));
    h.update(&canonical_f64_bits(inp.rq_m));
    h.update(&canonical_f64_bits(inp.rp_m));
    h.update(&canonical_f64_bits(inp.rv_m));
    h.update(&canonical_f64_bits(inp.rt_m));
    h.update(&canonical_f64_bits(inp.rz_m));
    h.update(&canonical_f64_bits(inp.rz_max_m));
    hash_opt_f64(&mut h, inp.rsk);
    hash_opt_f64(&mut h, inp.rku);
    hash_str(&mut h, inp.interpretation.as_str());
    hash_str(&mut h, inp.standard_citation);
    hash_str(&mut h, inp.determinism.as_str());
    hash_str(&mut h, inp.side_effect.as_str());
    Digest::from_bytes(h.finish())
}
