//! Areal surface height parameters (`ISO 25178-2:2021`, cl. 4.2; `interpretation: provisional`).

use fid_kci::kci::Sha256;
use fid_types::{Determinism, Digest, SideEffect};

use crate::detrend::detrend_areal;
use crate::error::SurfError;
use crate::num_ops::{canonical_f64_bits, compute_eval_moments, norm_zero, try_vec_with_capacity};

/// Sub-domain byte distinguishing areal evaluations from 1D profile evaluations inside `FIDSURF01`.
const AREAL_SUBTAG: u8 = 0x01;

/// Reference-surface detrending policy for areal evaluation (`ISO 25178-2:2021`, cl. 4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ArealDetrend {
    /// Assume caller supplied zero-referenced pre-leveled heights; subtract no trend.
    None,
    /// Subtract the arithmetic mean height over all valid samples.
    MeanHeight,
    /// Subtract the least-squares mean plane over all valid samples (column-pivoted 2-pass
    /// double-double MGS QR).
    MeanPlane,
}

impl ArealDetrend {
    /// Stable lowercase wire label.
    pub const fn as_str(self) -> &'static str {
        match self {
            ArealDetrend::None => "none",
            ArealDetrend::MeanHeight => "mean_height",
            ArealDetrend::MeanPlane => "mean_plane",
        }
    }

    pub(crate) const fn tag(self) -> u8 {
        match self {
            ArealDetrend::None => 0,
            ArealDetrend::MeanHeight => 1,
            ArealDetrend::MeanPlane => 2,
        }
    }
}

/// Evaluation options for [`evaluate_areal`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArealOptions {
    /// Reference-surface detrending policy.
    pub detrend: ArealDetrend,
    /// Maximum allowed fraction of non-measured (void) samples in `[0.0, 1.0]` (`REQ-SURF.AREAL-002`).
    pub max_void_fraction: f64,
}

impl Default for ArealOptions {
    fn default() -> Self {
        Self { detrend: ArealDetrend::MeanPlane, max_void_fraction: crate::DEFAULT_MAX_VOID_FRACTION }
    }
}

impl ArealOptions {
    /// Constructs options with the given detrending policy and [`crate::DEFAULT_MAX_VOID_FRACTION`].
    pub const fn with_detrend(detrend: ArealDetrend) -> Self {
        Self { detrend, max_void_fraction: crate::DEFAULT_MAX_VOID_FRACTION }
    }

    /// Constructs options permitting zero voids (`max_void_fraction = 0.0`).
    pub const fn strict_no_voids(detrend: ArealDetrend) -> Self {
        Self { detrend, max_void_fraction: 0.0 }
    }
}

/// Deterministic `D0` ISO 25178-2 areal height evaluation (`ISO 25178-2:2021`, cl. 4.2).
#[derive(Debug, Clone, PartialEq)]
pub struct ArealEvaluation {
    /// Grid samples along X.
    pub nx: usize,
    /// Grid samples along Y.
    pub ny: usize,
    /// Lateral sample spacing along X in metres.
    pub dx_m: f64,
    /// Lateral sample spacing along Y in metres.
    pub dy_m: f64,
    /// Applied detrending policy.
    pub detrend: ArealDetrend,
    /// Count of valid (non-void) height samples.
    pub valid_count: usize,
    /// Count of void (non-measured) samples.
    pub void_count: usize,
    /// Void fraction `void_count / (nx * ny)`.
    pub void_fraction: f64,
    /// Arithmetical mean height `Sa` in metres (`ISO 25178-2:2021`, cl. 4.2).
    pub sa_m: f64,
    /// Root-mean-square height `Sq` in metres (`ISO 25178-2:2021`, cl. 4.2).
    pub sq_m: f64,
    /// Maximum peak height `Sp = max(0, max r)` in metres (`ISO 25178-2:2021`, cl. 4.2).
    pub sp_m: f64,
    /// Maximum pit depth `Sv = max(0, -min r)` in metres (`ISO 25178-2:2021`, cl. 4.2).
    pub sv_m: f64,
    /// Maximum height `Sz = Sp + Sv` in metres (`ISO 25178-2:2021`, cl. 4.2).
    pub sz_m: f64,
    /// Skewness `Ssk` (dimensionless; `None` on exact zero-variance surfaces).
    pub ssk: Option<f64>,
    /// Kurtosis `Sku` (dimensionless; `None` on exact zero-variance surfaces).
    pub sku: Option<f64>,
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

/// Evaluates deterministic `D0` ISO 25178-2 areal height parameters (`Sa`, `Sq`, `Sp`, `Sv`,
/// `Sz`, `Ssk`, `Sku`) over a row-major regular grid `heights_m` (`len == nx * ny`).
pub fn evaluate_areal(
    nx: usize,
    ny: usize,
    dx_m: f64,
    dy_m: f64,
    heights_m: &[Option<f64>],
    options: &ArealOptions,
) -> Result<ArealEvaluation, SurfError> {
    if nx == 0 || ny == 0 {
        return Err(SurfError::InvalidDimensions { nx, ny });
    }
    let total_count = nx.checked_mul(ny).ok_or(SurfError::DimensionOverflow)?;
    if heights_m.len() != total_count {
        return Err(SurfError::LengthMismatch { expected: total_count, found: heights_m.len() });
    }
    if !dx_m.is_finite() || dx_m <= 0.0 {
        return Err(SurfError::InvalidSpacing { field: "dx_m" });
    }
    if !dy_m.is_finite() || dy_m <= 0.0 {
        return Err(SurfError::InvalidSpacing { field: "dy_m" });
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
    let void_fraction = norm_zero((void_count as f64) / (total_count as f64));
    if void_fraction > options.max_void_fraction {
        return Err(SurfError::VoidFractionExceeded {
            void_count,
            total_count,
            void_fraction,
            max_void_fraction: options.max_void_fraction,
        });
    }

    let mut valid_ix = try_vec_with_capacity(valid_count)?;
    let mut valid_iy = try_vec_with_capacity(valid_count)?;
    let mut valid_z = try_vec_with_capacity(valid_count)?;
    for iy in 0..ny {
        let row_base = iy * nx;
        for ix in 0..nx {
            if let Some(z) = heights_m[row_base + ix] {
                valid_ix.push(ix);
                valid_iy.push(iy);
                valid_z.push(norm_zero(z));
            }
        }
    }

    let residuals = detrend_areal(&valid_ix, &valid_iy, &valid_z, options.detrend)?;
    let moments = compute_eval_moments(&residuals, "surf.areal.moments")?;

    let interpretation = crate::InterpretationStatus::Provisional;
    let standard_citation = crate::ISO_25178_2_CITATION;
    let determinism = crate::SURF_DETERMINISM;
    let side_effect = crate::SURF_SIDE_EFFECT;

    let canonical_digest = compute_areal_digest(&ArealDigestInput {
        nx,
        ny,
        dx_m,
        dy_m,
        options,
        heights_m,
        valid_count,
        void_count,
        void_fraction,
        moments: &moments,
        interpretation,
        standard_citation,
        determinism,
        side_effect,
    });

    Ok(ArealEvaluation {
        nx,
        ny,
        dx_m: norm_zero(dx_m),
        dy_m: norm_zero(dy_m),
        detrend: options.detrend,
        valid_count,
        void_count,
        void_fraction,
        sa_m: moments.abs_mean_m,
        sq_m: moments.rms_m,
        sp_m: moments.max_peak_m,
        sv_m: moments.max_valley_m,
        sz_m: moments.peak_to_valley_m,
        ssk: moments.skewness,
        sku: moments.kurtosis,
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

struct ArealDigestInput<'a> {
    nx: usize,
    ny: usize,
    dx_m: f64,
    dy_m: f64,
    options: &'a ArealOptions,
    heights_m: &'a [Option<f64>],
    valid_count: usize,
    void_count: usize,
    void_fraction: f64,
    moments: &'a crate::num_ops::EvalMoments,
    interpretation: crate::InterpretationStatus,
    standard_citation: &'static str,
    determinism: Determinism,
    side_effect: SideEffect,
}

fn compute_areal_digest(inp: &ArealDigestInput<'_>) -> Digest {
    let mut h = Sha256::new();
    h.update(crate::DIGEST_TAG);
    h.update(&[AREAL_SUBTAG]);
    h.update(&(inp.nx as u64).to_le_bytes());
    h.update(&(inp.ny as u64).to_le_bytes());
    h.update(&canonical_f64_bits(inp.dx_m));
    h.update(&canonical_f64_bits(inp.dy_m));
    h.update(&[inp.options.detrend.tag()]);
    h.update(&canonical_f64_bits(inp.options.max_void_fraction));
    h.update(&(inp.heights_m.len() as u64).to_le_bytes());
    for &cell in inp.heights_m {
        hash_opt_f64(&mut h, cell);
    }
    h.update(&(inp.valid_count as u64).to_le_bytes());
    h.update(&(inp.void_count as u64).to_le_bytes());
    h.update(&canonical_f64_bits(inp.void_fraction));
    h.update(&canonical_f64_bits(inp.moments.abs_mean_m));
    h.update(&canonical_f64_bits(inp.moments.rms_m));
    h.update(&canonical_f64_bits(inp.moments.max_peak_m));
    h.update(&canonical_f64_bits(inp.moments.max_valley_m));
    h.update(&canonical_f64_bits(inp.moments.peak_to_valley_m));
    hash_opt_f64(&mut h, inp.moments.skewness);
    hash_opt_f64(&mut h, inp.moments.kurtosis);
    hash_str(&mut h, inp.interpretation.as_str());
    hash_str(&mut h, inp.standard_citation);
    hash_str(&mut h, inp.determinism.as_str());
    hash_str(&mut h, inp.side_effect.as_str());
    Digest::from_bytes(h.finish())
}
