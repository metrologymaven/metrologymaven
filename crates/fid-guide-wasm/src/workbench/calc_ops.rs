//! Wave 10 Precision Metrology Calculators (Tabs 39-43):
//! - `workbench.thread_3wire`: ISO 965 / ASME B1.1 3-Wire Thread Pitch Diameter + Vogel Helix Correction
//! - `workbench.surface_roughness`: 1D Surface Roughness & ISO 16610-21 Gaussian L-Filter + Abbott-Firestone BAC
//! - `workbench.taper_sine`: Precision Taper (Over-Two-Balls) & Sine-Bar Stack + GUM Angular Uncertainty
//! - `workbench.cap_nonnormal`: Non-Normal / Unilateral GD&T Capability (ISO 22514-2 Percentile & Weibull MLE vs Normal)
//! - `workbench.cmm_sampling`: CMM Circle Sampling, Nyquist Lobing Aliasing & Stylus Ball Dilation (`fid-fit`)

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_fit::contract::{Fit, FitParams, Method, PointsView};
use fid_fit::ls_rnd::{self, Circle2Ls};
use fid_fit::mz_circ::{fit_mz_circle2, MzCircle2Params};
use fid_num::f as num_f;
use fid_stats::{histogram, BinRule};

use crate::json_helpers::{c_bool, c_f64, c_str, c_u64, c_usize, opt_f64, opt_str, opt_u64};
use crate::LabError;

const PI: f64 = core::f64::consts::PI;
const MAX_CSV_BYTES: usize = 32 * 1024;
const MAX_PROFILE_SAMPLES: usize = 400;
const MAX_CAP_SAMPLES: usize = 400;

fn d0_sin(x: f64) -> Result<f64, LabError> {
    num_f::sin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_cos(x: f64) -> Result<f64, LabError> {
    num_f::cos(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_tan(x: f64) -> Result<f64, LabError> {
    num_f::tan(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_atan(x: f64) -> Result<f64, LabError> {
    num_f::atan(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_asin(x: f64) -> Result<f64, LabError> {
    num_f::asin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_exp(x: f64) -> Result<f64, LabError> {
    num_f::exp(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_ln(x: f64) -> Result<f64, LabError> {
    num_f::ln(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_pow(base: f64, exp_v: f64) -> Result<f64, LabError> {
    if base <= 0.0 {
        return Err(LabError::new("num_error", "d0_pow requires positive base"));
    }
    d0_exp(exp_v * d0_ln(base)?)
}

fn d0_min(a: f64, b: f64) -> Result<f64, LabError> {
    num_f::total_min(a, b).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_max(a: f64, b: f64) -> Result<f64, LabError> {
    num_f::total_max(a, b).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_clamp(x: f64, lo: f64, hi: f64) -> Result<f64, LabError> {
    num_f::total_clamp(x, lo, hi).map_err(|e| LabError::new("num_error", e.to_string()))
}

/// Deterministic KNP-1 standard normal CDF `Phi(z)` (Abramowitz & Stegun 7.1.26, `|err| < 1.5e-7`).
fn normal_cdf(z: f64) -> Result<f64, LabError> {
    if !z.is_finite() {
        return Err(LabError::new("num_error", "non-finite z for normal_cdf"));
    }
    let az = z.abs();
    if az > 36.0 {
        return Ok(if z >= 0.0 { 1.0 } else { 0.0 });
    }
    let x = az / d0_sqrt(2.0)?;
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let poly = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    let erfc_x = poly * d0_exp(-(x * x))?;
    let cdf = if z >= 0.0 { 1.0 - 0.5 * erfc_x } else { 0.5 * erfc_x };
    d0_clamp(cdf, 0.0, 1.0)
}

fn parse_number_list(csv: &str, max_len: usize, lo: f64, hi: f64) -> Result<Vec<f64>, LabError> {
    if csv.len() > MAX_CSV_BYTES {
        return Err(LabError::new("input_too_large", format!("CSV input exceeds {MAX_CSV_BYTES} byte cap")));
    }
    let mut vals = Vec::new();
    for tok in csv.split([',', ';', '\n', '\r', '\t', ' ']) {
        let s = tok.trim();
        if s.is_empty() {
            continue;
        }
        let v: f64 = s.parse().map_err(|_| LabError::new("parse_error", format!("invalid number `{s}`")))?;
        if !v.is_finite() || v < lo || v > hi {
            return Err(LabError::new("param_out_of_range", format!("value `{v}` outside [{lo}, {hi}]")));
        }
        if vals.len() >= max_len {
            return Err(LabError::new("input_too_large", format!("at most {max_len} numeric values allowed")));
        }
        vals.push(v);
    }
    Ok(vals)
}

// ============================================================================
// 1. workbench.thread_3wire (ISO 965 / ASME B1.1 / ASME B1.2)
// ============================================================================

struct ThreadPreset {
    title: &'static str,
    standard: &'static str,
    major_dia_mm: f64,
    pitch_mm: f64,
    flank_angle_deg: f64,
    wire_dia_mm: f64,
    m_over_wires_mm: f64,
    starts: u64,
    pitch_min_mm: f64,
    pitch_max_mm: f64,
}

fn thread_preset_defaults(preset: &str) -> Result<ThreadPreset, LabError> {
    match preset {
        "m10x1_5_6g" => Ok(ThreadPreset {
            title: "ISO Metric M10 x 1.5 - 6g External Bolt",
            standard: "ISO 965-1 / ISO 724",
            major_dia_mm: 10.0,
            pitch_mm: 1.5,
            flank_angle_deg: 60.0,
            wire_dia_mm: 0.895,
            m_over_wires_mm: 10.340,
            starts: 1,
            pitch_min_mm: 8.862,
            pitch_max_mm: 8.994,
        }),
        "m6x1_0_6g" => Ok(ThreadPreset {
            title: "ISO Metric M6 x 1.0 - 6g Fastener",
            standard: "ISO 965-1 / ISO 724",
            major_dia_mm: 6.0,
            pitch_mm: 1.0,
            flank_angle_deg: 60.0,
            wire_dia_mm: 0.577,
            m_over_wires_mm: 6.188,
            starts: 1,
            pitch_min_mm: 5.212,
            pitch_max_mm: 5.324,
        }),
        "unc_1_4_20_2a" => Ok(ThreadPreset {
            title: "ASME Unified 1/4-20 UNC-2A (Metric mm)",
            standard: "ASME B1.1 / ASME B1.2",
            major_dia_mm: 6.350,
            pitch_mm: 1.270,
            flank_angle_deg: 60.0,
            wire_dia_mm: 0.7366,
            m_over_wires_mm: 6.592,
            starts: 1,
            pitch_min_mm: 5.405,
            pitch_max_mm: 5.499,
        }),
        "acme_29deg_trapezoid" => Ok(ThreadPreset {
            title: "29-deg ACME Multi-Start Leadscrew (2-Start Helix Correction)",
            standard: "ASME B1.5 / ASME B1.2",
            major_dia_mm: 20.0,
            pitch_mm: 4.0,
            flank_angle_deg: 29.0,
            wire_dia_mm: 2.065,
            m_over_wires_mm: 20.620,
            starts: 2,
            pitch_min_mm: 17.850,
            pitch_max_mm: 18.020,
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown thread_3wire preset `{other}` (use m10x1_5_6g, m6x1_0_6g, unc_1_4_20_2a, or acme_29deg_trapezoid)"),
        )),
    }
}

/// Computes external thread pitch diameter `E` from 3-wire measurement `M` with exact
/// flank geometry, best/min/max wire bounds, and Vogel lead-angle helix correction.
pub fn thread_3wire(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("m10x1_5_6g");
    let def = thread_preset_defaults(preset)?;

    let major_dia_mm = opt_f64(params, "major_dia_mm")?.unwrap_or(def.major_dia_mm);
    let pitch_mm = opt_f64(params, "pitch_mm")?.unwrap_or(def.pitch_mm);
    let flank_angle_deg = opt_f64(params, "flank_angle_deg")?.unwrap_or(def.flank_angle_deg);
    let m_over_wires_mm = opt_f64(params, "m_over_wires_mm")?.unwrap_or(def.m_over_wires_mm);
    let starts = opt_u64(params, "starts")?.unwrap_or(def.starts);
    let pitch_min_mm = opt_f64(params, "pitch_min_mm")?.unwrap_or(def.pitch_min_mm);
    let pitch_max_mm = opt_f64(params, "pitch_max_mm")?.unwrap_or(def.pitch_max_mm);

    if !(1.0..=500.0).contains(&major_dia_mm) {
        return Err(LabError::new("param_out_of_range", "major_dia_mm must be in [1, 500]"));
    }
    if !(0.2..=25.0).contains(&pitch_mm) {
        return Err(LabError::new("param_out_of_range", "pitch_mm must be in [0.2, 25]"));
    }
    if !(14.0..=90.0).contains(&flank_angle_deg) {
        return Err(LabError::new("param_out_of_range", "flank_angle_deg must be in [14, 90]"));
    }
    if !(1.0..=600.0).contains(&m_over_wires_mm) {
        return Err(LabError::new("param_out_of_range", "m_over_wires_mm must be in [1, 600]"));
    }
    if !(1..=6).contains(&starts) {
        return Err(LabError::new("param_out_of_range", "starts must be in 1..=6"));
    }
    if !(0.5..=500.0).contains(&pitch_min_mm) || !(0.5..=500.0).contains(&pitch_max_mm) || pitch_min_mm >= pitch_max_mm
    {
        return Err(LabError::new(
            "param_out_of_range",
            "pitch limits must satisfy 0.5 <= pitch_min_mm < pitch_max_mm <= 500",
        ));
    }

    let half_rad = (flank_angle_deg * 0.5) * (PI / 180.0);
    let sin_a = d0_sin(half_rad)?;
    let cos_a = d0_cos(half_rad)?;
    let cot_a = cos_a / sin_a;

    // Best wire contacts the thread flank exactly at the pitch cylinder: w_best = P / (2 * cos(alpha/2)).
    // Trapezoidal/ACME threads (<= 35 deg included) have narrower valid contact bounds than 60-deg V-threads.
    let best_wire_mm = pitch_mm / (2.0 * cos_a);
    let (min_wire_mm, max_wire_mm) = if flank_angle_deg <= 35.0 {
        (0.944 * best_wire_mm, 1.259 * best_wire_mm)
    } else {
        (0.875 * best_wire_mm, 1.750 * best_wire_mm)
    };

    let wire_dia_mm = opt_f64(params, "wire_dia_mm")?.unwrap_or(def.wire_dia_mm);
    if !(0.05..=50.0).contains(&wire_dia_mm) {
        return Err(LabError::new("param_out_of_range", "wire_dia_mm must be in [0.05, 50]"));
    }
    let wire_in_range = wire_dia_mm >= min_wire_mm && wire_dia_mm <= max_wire_mm;

    // Zero-lead pitch diameter: E0 = M - w*(1 + csc(alpha/2)) + (P/2)*cot(alpha/2)
    let wire_constant_c = wire_dia_mm * (1.0 + 1.0 / sin_a) - 0.5 * pitch_mm * cot_a;
    let pitch_dia_zero_lead_mm = m_over_wires_mm - wire_constant_c;
    if pitch_dia_zero_lead_mm <= 0.0 {
        return Err(LabError::new(
            "invalid_geometry",
            "computed zero-lead pitch diameter is non-positive; check m_over_wires_mm and wire_dia_mm",
        ));
    }

    // Lead angle and ASME B1.2 / Vogel helix correction:
    // Helical thread narrows the normal groove and pushes wires radially outward (M = E + C + c_helix):
    //   tan(lambda) = (starts * P) / (pi * E0)
    //   c_helix = (w / 2) * tan(lambda)^2 * cos(a) * cot(a)
    //   E = E0 - c_helix
    let lead_mm = (starts as f64) * pitch_mm;
    let tan_lambda = lead_mm / (PI * pitch_dia_zero_lead_mm);
    let lead_angle_deg = d0_atan(tan_lambda)? * (180.0 / PI);
    let helix_corr_mm = 0.5 * wire_dia_mm * (tan_lambda * tan_lambda) * cos_a * cot_a;
    let pitch_dia_mm = pitch_dia_zero_lead_mm - helix_corr_mm;
    if pitch_dia_mm <= 0.0 {
        return Err(LabError::new(
            "invalid_geometry",
            "helix-corrected pitch diameter is non-positive; check lead, wire_dia_mm, and m_over_wires_mm",
        ));
    }

    // Wire protrusion above nominal major diameter: (M - major_dia) / 2
    let protrusion_above_major_mm = 0.5 * (m_over_wires_mm - major_dia_mm);
    let expected_m_min_mm = pitch_min_mm + wire_constant_c + helix_corr_mm;
    let expected_m_max_mm = pitch_max_mm + wire_constant_c + helix_corr_mm;
    let mid_tol = 0.5 * (pitch_min_mm + pitch_max_mm);
    let deviation_from_mid_um = (pitch_dia_mm - mid_tol) * 1e3;

    let conforms = pitch_dia_mm >= pitch_min_mm && pitch_dia_mm <= pitch_max_mm;
    let verdict = if !wire_in_range {
        "WIRE_OUT_OF_RANGE"
    } else if conforms {
        "CONFORMS"
    } else {
        "NONCONFORMS"
    };

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert("title".to_string(), c_str(def.title));
    out.insert("standard_ref".to_string(), c_str(def.standard));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("wire_in_range".to_string(), c_bool(wire_in_range));
    out.insert("conforms".to_string(), c_bool(conforms));
    out.insert("major_dia_mm".to_string(), c_f64(major_dia_mm)?);
    out.insert("pitch_mm".to_string(), c_f64(pitch_mm)?);
    out.insert("flank_angle_deg".to_string(), c_f64(flank_angle_deg)?);
    out.insert("starts".to_string(), c_u64(starts)?);
    out.insert("wire_dia_mm".to_string(), c_f64(wire_dia_mm)?);
    out.insert("best_wire_mm".to_string(), c_f64(best_wire_mm)?);
    out.insert("min_wire_mm".to_string(), c_f64(min_wire_mm)?);
    out.insert("max_wire_mm".to_string(), c_f64(max_wire_mm)?);
    out.insert("m_over_wires_mm".to_string(), c_f64(m_over_wires_mm)?);
    out.insert("wire_constant_c_mm".to_string(), c_f64(wire_constant_c)?);
    out.insert("lead_angle_deg".to_string(), c_f64(lead_angle_deg)?);
    out.insert("helix_correction_um".to_string(), c_f64(helix_corr_mm * 1e3)?);
    out.insert("pitch_dia_zero_lead_mm".to_string(), c_f64(pitch_dia_zero_lead_mm)?);
    out.insert("pitch_dia_mm".to_string(), c_f64(pitch_dia_mm)?);
    out.insert("pitch_min_mm".to_string(), c_f64(pitch_min_mm)?);
    out.insert("pitch_max_mm".to_string(), c_f64(pitch_max_mm)?);
    out.insert("expected_m_min_mm".to_string(), c_f64(expected_m_min_mm)?);
    out.insert("expected_m_max_mm".to_string(), c_f64(expected_m_max_mm)?);
    out.insert("deviation_from_mid_um".to_string(), c_f64(deviation_from_mid_um)?);
    out.insert("protrusion_above_major_mm".to_string(), c_f64(protrusion_above_major_mm)?);
    Ok(CValue::Obj(out))
}

// ============================================================================
// 2. workbench.surface_roughness (ISO 16610-21 Gaussian L-Filter + ISO 21920-2)
// ============================================================================

fn generate_surface_profile(
    preset: &str,
    n: usize,
    dx_mm: f64,
) -> Result<(&'static str, f64, f64, Vec<f64>), LabError> {
    let (title, ra_lim, rz_lim) = match preset {
        "ground_bearing_journal" => ("Cylindrical Ground Bearing Journal (Low Ra, Fine Waviness)", 0.40, 2.80),
        "turned_shaft_feedmarks" => ("CNC Turned Shaft (Periodic Tool-Nose Feed Marks)", 1.60, 8.00),
        "honed_plateau_bore" => ("Plateau-Honed Cylinder Bore (Negative Rsk Oil Valleys)", 0.80, 5.50),
        "chatter_milled_face" => ("Face-Milled Pad with Tool Chatter (Exceeds Ra/Rz Limit)", 0.80, 4.50),
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown surface_roughness preset `{other}` (use ground_bearing_journal, turned_shaft_feedmarks, honed_plateau_bore, or chatter_milled_face)"),
            ));
        }
    };

    let mut raw = Vec::with_capacity(n);
    for i in 0..n {
        let x = (i as f64) * dx_mm; // mm along evaluation length
                                    // Common slow form/waviness carrier (wavelength ~ 3.2 mm) removed by ISO 16610-21 L-filter
        let waviness = 1.65 * d0_sin(2.0 * PI * x / 3.4 + 0.3)? + 0.70 * d0_cos(2.0 * PI * x / 2.1)?;
        let micro = match preset {
            "ground_bearing_journal" => {
                0.28 * d0_sin(2.0 * PI * x / 0.14)?
                    + 0.16 * d0_cos(2.0 * PI * x / 0.083 + 1.1)?
                    + 0.11 * d0_sin(2.0 * PI * x / 0.051 + 2.4)?
            }
            "turned_shaft_feedmarks" => {
                // Periodic cusp-like feed marks at 0.22 mm/rev feed
                let ph = (x / 0.22) - (x / 0.22).floor();
                let cusp = 3.2 * (ph - 0.5) * (ph - 0.5) - 0.266;
                cusp + 0.22 * d0_sin(2.0 * PI * x / 0.075)?
            }
            "honed_plateau_bore" => {
                // Smooth bearing plateau with sharp periodic cross-hatch oil grooves (strongly negative Rsk!)
                let base = 0.22 * d0_sin(2.0 * PI * x / 0.16)? + 0.12 * d0_cos(2.0 * PI * x / 0.09)?;
                let ph = (x / 0.42) - (x / 0.42).floor();
                let groove = if (ph - 0.5).abs() < 0.075 {
                    let u = (ph - 0.5) / 0.075;
                    -2.45 * (1.0 - u * u)
                } else {
                    0.22
                };
                base + groove
            }
            "chatter_milled_face" => {
                1.35 * d0_sin(2.0 * PI * x / 0.31)?
                    + 0.85 * d0_cos(2.0 * PI * x / 0.18 + 0.7)?
                    + 0.45 * d0_sin(2.0 * PI * x / 0.095 + 1.9)?
            }
            _ => 0.0,
        };
        raw.push(waviness + micro);
    }
    Ok((title, ra_lim, rz_lim, raw))
}

/// Applies discrete ISO 16610-21 Gaussian L-filter (`alpha = sqrt(ln 2 / pi)`) to separate
/// waviness mean line `W(x)` and roughness `R(x)`, computes `Ra, Rq, Rp, Rv, Rz, Rt, Rsk, Rku`
/// and the 21-point Abbott-Firestone Bearing Area Curve `Rmr(c)`.
pub fn surface_roughness(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("honed_plateau_bore");
    let cutoff_mm = opt_f64(params, "cutoff_mm")?.unwrap_or(0.8);
    if !(0.08..=8.0).contains(&cutoff_mm) {
        return Err(LabError::new("param_out_of_range", "cutoff_mm must be in [0.08, 8.0]"));
    }

    // Standard 5 sampling lengths evaluation (ln = 5 * lc) across 200 deterministic points
    let eval_len_mm = 5.0 * cutoff_mm;
    let default_n = 200usize;
    let dx_default = eval_len_mm / (default_n as f64);
    let (title, def_ra, def_rz, gen_raw) = generate_surface_profile(preset, default_n, dx_default)?;

    let ra_limit_um = opt_f64(params, "ra_limit_um")?.unwrap_or(def_ra);
    let rz_limit_um = opt_f64(params, "rz_limit_um")?.unwrap_or(def_rz);
    if !(0.01..=100.0).contains(&ra_limit_um) || !(0.05..=500.0).contains(&rz_limit_um) {
        return Err(LabError::new("param_out_of_range", "ra_limit_um in [0.01, 100], rz_limit_um in [0.05, 500]"));
    }

    let raw_um: Vec<f64> = if let Some(csv) = opt_str(params, "profile_csv")? {
        if csv.trim().is_empty() {
            gen_raw
        } else {
            let parsed = parse_number_list(csv, MAX_PROFILE_SAMPLES, -10_000.0, 10_000.0)?;
            if parsed.len() < 25 {
                return Err(LabError::new("too_few_points", "profile_csv requires at least 25 height samples (um)"));
            }
            parsed
        }
    } else {
        gen_raw
    };

    let n = raw_um.len();
    let dx = eval_len_mm / (n as f64);

    // ISO 16610-21 Gaussian kernel constant: alpha = sqrt(ln(2) / pi) (~0.4697186393)
    let alpha = d0_sqrt(d0_ln(2.0)? / PI)?;
    let sigma_scale = alpha * cutoff_mm;
    let half_win = ((1.5 * cutoff_mm) / dx).ceil() as usize;

    // Precompute symmetric kernel weights for lag k = 0..=half_win
    let mut k_weights = Vec::with_capacity(half_win + 1);
    for lag in 0..=half_win {
        let u = (lag as f64) * dx;
        let ratio = u / sigma_scale;
        let w = d0_exp(-PI * ratio * ratio)?;
        k_weights.push(w);
    }

    // Edge-renormalized Gaussian L-filter -> waviness W(x) and roughness R(x) = Z(x) - W(x)
    let mut waviness_um = Vec::with_capacity(n);
    let mut rough_um = Vec::with_capacity(n);
    for i in 0..n {
        let lo = i.saturating_sub(half_win);
        let hi = (i + half_win).min(n - 1);
        let mut w_sum = 0.0;
        let mut val_sum = 0.0;
        for (j, &zj) in raw_um.iter().enumerate().take(hi + 1).skip(lo) {
            let lag = i.abs_diff(j);
            let w = k_weights[lag];
            w_sum += w;
            val_sum += w * zj;
        }
        let wi = val_sum / w_sum;
        waviness_um.push(wi);
        rough_um.push(raw_um[i] - wi);
    }

    // Re-center roughness mean line while preserving exact additive decomposition raw == waviness + roughness
    let r_mean = rough_um.iter().sum::<f64>() / (n as f64);
    for i in 0..n {
        rough_um[i] -= r_mean;
        waviness_um[i] += r_mean;
    }

    let mut sum_abs = 0.0;
    let mut sum_sq = 0.0;
    let mut sum_cube = 0.0;
    let mut sum_quad = 0.0;
    let mut r_max = rough_um[0];
    let mut r_min = rough_um[0];
    for &r in &rough_um {
        sum_abs += r.abs();
        let r2 = r * r;
        sum_sq += r2;
        sum_cube += r2 * r;
        sum_quad += r2 * r2;
        r_max = d0_max(r_max, r)?;
        r_min = d0_min(r_min, r)?;
    }

    let nf = n as f64;
    let ra_um = sum_abs / nf;
    let rq_um = d0_sqrt(sum_sq / nf)?;
    let rt_um = r_max - r_min;
    let rsk = if rq_um > 1e-12 { (sum_cube / nf) / (rq_um * rq_um * rq_um) } else { 0.0 };
    let rku = if rq_um > 1e-12 { (sum_quad / nf) / (rq_um * rq_um * rq_um * rq_um) } else { 0.0 };

    // ISO 21920-2 5-segment means: Rp = mean(Zp_i), Rv = mean(Zv_i), Rz = Rp + Rv
    let mut rp_sum = 0.0;
    let mut rv_sum = 0.0;
    let mut rz_sum = 0.0;
    let mut seg_rt = Vec::with_capacity(5);
    for seg in 0..5usize {
        let s0 = (seg * n) / 5;
        let s1 = ((seg + 1) * n) / 5;
        let slice = &rough_um[s0..s1];
        let mut smax = slice[0];
        let mut smin = slice[0];
        for &v in slice {
            smax = d0_max(smax, v)?;
            smin = d0_min(smin, v)?;
        }
        let sp = d0_max(smax, 0.0)?;
        let sv = d0_max(-smin, 0.0)?;
        let h = sp + sv;
        rp_sum += sp;
        rv_sum += sv;
        rz_sum += h;
        seg_rt.push(h);
    }
    let rp_um = rp_sum / 5.0;
    let rv_um = rv_sum / 5.0;
    let rz_um = rz_sum / 5.0;

    // Abbott-Firestone Bearing Area Curve Rmr(c) from highest peak (0%) to deepest valley (100%)
    let mut sorted_desc = rough_um.clone();
    sorted_desc.sort_by(|a, b| b.total_cmp(a));
    let quant_desc = |pct: f64| -> f64 {
        let pos = (pct / 100.0) * ((n - 1) as f64);
        let lo = (pos.floor() as usize).min(n - 1);
        let hi = (lo + 1).min(n - 1);
        let frac = pos - (lo as f64);
        sorted_desc[lo] + frac * (sorted_desc[hi] - sorted_desc[lo])
    };
    let mut bac_points = Vec::with_capacity(21);
    for k in 0..=20usize {
        let mr_pct = (k as f64) * 5.0;
        let height_um = quant_desc(mr_pct);
        bac_points.push(CValue::Arr(vec![c_f64(mr_pct)?, c_f64(height_um)?]));
    }
    let core_drop_um = quant_desc(10.0) - quant_desc(80.0);

    let ra_pass = ra_um <= ra_limit_um;
    let rz_pass = rz_um <= rz_limit_um;
    let verdict = if ra_pass && rz_pass { "CONFORMS" } else { "NONCONFORMS" };

    // Downsample profile arrays to <= 120 points for compact JSON + crisp SVG
    let step = n.div_ceil(120).max(1);
    let mut x_out = Vec::new();
    let mut raw_out = Vec::new();
    let mut wav_out = Vec::new();
    let mut r_out = Vec::new();
    for i in (0..n).step_by(step) {
        x_out.push(c_f64((i as f64) * dx)?);
        raw_out.push(c_f64(raw_um[i])?);
        wav_out.push(c_f64(waviness_um[i])?);
        r_out.push(c_f64(rough_um[i])?);
    }

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert("title".to_string(), c_str(title));
    out.insert("standard_ref".to_string(), c_str("ISO 16610-21:2011; ISO 21920-2:2021"));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("sample_count".to_string(), c_usize(n)?);
    out.insert("cutoff_mm".to_string(), c_f64(cutoff_mm)?);
    out.insert("eval_length_mm".to_string(), c_f64(eval_len_mm)?);
    out.insert("filter_alpha".to_string(), c_f64(alpha)?);
    out.insert("ra_um".to_string(), c_f64(ra_um)?);
    out.insert("rq_um".to_string(), c_f64(rq_um)?);
    out.insert("rp_um".to_string(), c_f64(rp_um)?);
    out.insert("rv_um".to_string(), c_f64(rv_um)?);
    out.insert("rz_um".to_string(), c_f64(rz_um)?);
    out.insert("rt_um".to_string(), c_f64(rt_um)?);
    out.insert("rsk".to_string(), c_f64(rsk)?);
    out.insert("rku".to_string(), c_f64(rku)?);
    out.insert("ra_limit_um".to_string(), c_f64(ra_limit_um)?);
    out.insert("rz_limit_um".to_string(), c_f64(rz_limit_um)?);
    out.insert("ra_pass".to_string(), c_bool(ra_pass));
    out.insert("rz_pass".to_string(), c_bool(rz_pass));
    out.insert("core_drop_10_80_um".to_string(), c_f64(core_drop_um)?);
    out.insert(
        "sampling_rt_um".to_string(),
        CValue::Arr(seg_rt.iter().map(|&v| c_f64(v)).collect::<Result<Vec<_>, _>>()?),
    );
    out.insert("bac_curve".to_string(), CValue::Arr(bac_points));
    out.insert("x_mm".to_string(), CValue::Arr(x_out));
    out.insert("raw_um".to_string(), CValue::Arr(raw_out));
    out.insert("waviness_um".to_string(), CValue::Arr(wav_out));
    out.insert("roughness_um".to_string(), CValue::Arr(r_out));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 3. workbench.taper_sine (Over-Two-Balls Taper & Sine-Bar Stack + GUM)
// ============================================================================

struct TaperPreset {
    title: &'static str,
    standard: &'static str,
    taper_ratio: f64,
    ball_dia_mm: f64,
    step_h_mm: f64,
    m1_mm: f64,
    m2_mm: f64,
    sine_bar_len_mm: f64,
    angle_tol_arcsec: f64,
}

fn taper_preset_defaults(preset: &str) -> Result<TaperPreset, LabError> {
    match preset {
        "iso_7_24_cat40" => Ok(TaperPreset {
            title: "ISO 7/24 CAT40 Spindle Taper (Over-Two-Balls & Sine Bar)",
            standard: "ISO 7388-1 / ASME B5.50",
            taper_ratio: 7.0 / 24.0,
            ball_dia_mm: 10.0,
            step_h_mm: 40.0,
            m1_mm: 40.200,
            m2_mm: 51.872, // nominal diff = 40 * (7/24) = 11.6667 -> +5.3 um (+27 arcsec half-angle!)
            sine_bar_len_mm: 127.0,
            angle_tol_arcsec: 60.0,
        }),
        "morse_mt3" => Ok(TaperPreset {
            title: "Morse Taper #3 (MT3, Nominal 1:19.922)",
            standard: "ISO 296 / DIN 228",
            taper_ratio: 1.0 / 19.922,
            ball_dia_mm: 8.0,
            step_h_mm: 50.0,
            m1_mm: 27.600,
            m2_mm: 30.114,
            sine_bar_len_mm: 100.0,
            angle_tol_arcsec: 45.0,
        }),
        "jacobs_jt33" => Ok(TaperPreset {
            title: "Jacobs Taper JT33 (Out-of-Tolerance Angular Error)",
            standard: "ASME B5.10",
            taper_ratio: 0.76194 / 12.0,
            ball_dia_mm: 6.0,
            step_h_mm: 22.0,
            m1_mm: 19.800,
            m2_mm: 21.238, // ~+41 um excess -> out of angular tolerance
            sine_bar_len_mm: 100.0,
            angle_tol_arcsec: 60.0,
        }),
        "steep_sine_50deg" => Ok(TaperPreset {
            title: "Steep 50-deg Sine-Bar Setup (High sec(alpha) Angular Sensitivity)",
            standard: "JCGM 100:2008 (GUM LPU)",
            taper_ratio: 0.9326153, // 2 * tan(25 deg) -> 50.000 deg included angle (>45 deg steep sine warning)
            ball_dia_mm: 10.0,
            step_h_mm: 25.0,
            m1_mm: 48.000,
            m2_mm: 71.315,
            sine_bar_len_mm: 127.0,
            angle_tol_arcsec: 60.0,
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!(
                "unknown taper_sine preset `{other}` (use iso_7_24_cat40, morse_mt3, jacobs_jt33, or steep_sine_50deg)"
            ),
        )),
    }
}

/// Evaluates external taper ratio & half-angle over two precision gauge balls/rollers (`M1`, `M2`, `H`),
/// computes sine-bar gauge-block stack height `L * sin(theta)`, and propagates exact GUM angular uncertainty.
pub fn taper_sine(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("iso_7_24_cat40");
    let def = taper_preset_defaults(preset)?;

    let taper_ratio = opt_f64(params, "taper_ratio")?.unwrap_or(def.taper_ratio);
    let ball_dia_mm = opt_f64(params, "ball_dia_mm")?.unwrap_or(def.ball_dia_mm);
    let step_h_mm = opt_f64(params, "step_h_mm")?.unwrap_or(def.step_h_mm);
    let m1_mm = opt_f64(params, "m1_mm")?.unwrap_or(def.m1_mm);
    let m2_mm = opt_f64(params, "m2_mm")?.unwrap_or(def.m2_mm);
    let sine_bar_len_mm = opt_f64(params, "sine_bar_len_mm")?.unwrap_or(def.sine_bar_len_mm);
    let u_gauge_um = opt_f64(params, "u_gauge_um")?.unwrap_or(0.5);
    let u_bar_um = opt_f64(params, "u_bar_um")?.unwrap_or(2.0);
    let angle_tol_arcsec = opt_f64(params, "angle_tol_arcsec")?.unwrap_or(def.angle_tol_arcsec);

    if !(0.005..=3.5).contains(&taper_ratio) {
        return Err(LabError::new("param_out_of_range", "taper_ratio must be in [0.005, 3.5]"));
    }
    if !(1.0..=50.0).contains(&ball_dia_mm) {
        return Err(LabError::new("param_out_of_range", "ball_dia_mm must be in [1, 50]"));
    }
    if !(2.0..=250.0).contains(&step_h_mm) {
        return Err(LabError::new("param_out_of_range", "step_h_mm must be in [2, 250]"));
    }
    if !(2.0..=500.0).contains(&m1_mm) || !(2.0..=600.0).contains(&m2_mm) || m2_mm <= m1_mm {
        return Err(LabError::new("param_out_of_range", "m1_mm and m2_mm must satisfy 2 <= m1_mm < m2_mm <= 600"));
    }
    if !(25.0..=500.0).contains(&sine_bar_len_mm) {
        return Err(LabError::new("param_out_of_range", "sine_bar_len_mm must be in [25, 500]"));
    }
    if !(0.01..=50.0).contains(&u_gauge_um) || !(0.01..=100.0).contains(&u_bar_um) {
        return Err(LabError::new("param_out_of_range", "u_gauge_um in [0.01, 50], u_bar_um in [0.01, 100]"));
    }
    if !(1.0..=3600.0).contains(&angle_tol_arcsec) {
        return Err(LabError::new("param_out_of_range", "angle_tol_arcsec must be in [1, 3600]"));
    }

    // Nominal half-angle theta_nom = atan(taper_ratio / 2)
    let nom_half_rad = d0_atan(0.5 * taper_ratio)?;
    let nom_half_deg = nom_half_rad * (180.0 / PI);
    let nom_included_deg = 2.0 * nom_half_deg;

    // Measured taper from two-ball gage setup: (M2 - M1) / step_h = 2 * tan(theta_meas)
    let meas_ratio = (m2_mm - m1_mm) / step_h_mm;
    let meas_half_rad = d0_atan(0.5 * meas_ratio)?;
    let meas_half_deg = meas_half_rad * (180.0 / PI);
    let meas_included_deg = 2.0 * meas_half_deg;
    let half_err_arcsec = (meas_half_rad - nom_half_rad) * (180.0 / PI) * 3600.0;
    let included_err_arcsec = 2.0 * half_err_arcsec;

    // Exact part diameter at lower ball seating plane (small-end-down frustum resting on surface plate, z = 0):
    //   R(z) = R_base + z*tan(theta) -> roller center at z = d/2 has x_c = R_base + (d/2)*(sec(theta) + tan(theta))
    //   M1 = 2*(x_c + d/2) = D_base + d*(1 + sec(theta) + tan(theta))
    //   => D_base = M1 - d * (1 + sec(theta) + tan(theta))
    let cos_th = d0_cos(meas_half_rad)?;
    let tan_th = d0_tan(meas_half_rad)?;
    let inferred_base_dia_mm = m1_mm - ball_dia_mm * (1.0 + 1.0 / cos_th + tan_th);
    if inferred_base_dia_mm <= 0.0 {
        return Err(LabError::new(
            "invalid_geometry",
            "inferred base diameter is non-positive; check m1_mm and ball_dia_mm",
        ));
    }

    // Sine-bar stack height for setting the included taper angle (if <= 75 deg) or half-angle otherwise
    let sine_target_rad = if nom_included_deg <= 75.0 { 2.0 * nom_half_rad } else { nom_half_rad };
    let sine_target_deg = sine_target_rad * (180.0 / PI);
    let sine_target_kind = if nom_included_deg <= 75.0 { "included_angle" } else { "half_angle" };
    let stack_height_mm = sine_bar_len_mm * d0_sin(sine_target_rad)?;

    // GUM LPU angular uncertainty of sine-bar setting:
    //   alpha = asin(H / L) -> d(alpha)/dH = 1 / (L cos(alpha)), d(alpha)/dL = -tan(alpha) / L
    let cos_s = d0_cos(sine_target_rad)?;
    let tan_s = d0_tan(sine_target_rad)?;
    let u_h_mm = u_gauge_um * 1e-3;
    let u_l_mm = u_bar_um * 1e-3;
    let u_alpha_rad = d0_sqrt(
        (u_h_mm / (sine_bar_len_mm * cos_s)) * (u_h_mm / (sine_bar_len_mm * cos_s))
            + (tan_s * u_l_mm / sine_bar_len_mm) * (tan_s * u_l_mm / sine_bar_len_mm),
    )?;
    let u_alpha_k2_arcsec = 2.0 * u_alpha_rad * (180.0 / PI) * 3600.0;
    let steep_angle_warn = sine_target_deg > 45.0;

    let conforms = half_err_arcsec.abs() <= angle_tol_arcsec;
    let verdict = if !conforms {
        "ANGLE_OUT_OF_TOL"
    } else if steep_angle_warn {
        "CONFORMS_STEEP_SINE_WARN"
    } else {
        "CONFORMS"
    };

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert("title".to_string(), c_str(def.title));
    out.insert("standard_ref".to_string(), c_str(def.standard));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("conforms".to_string(), c_bool(conforms));
    out.insert("steep_angle_warn".to_string(), c_bool(steep_angle_warn));
    out.insert("nominal_taper_ratio".to_string(), c_f64(taper_ratio)?);
    out.insert("measured_taper_ratio".to_string(), c_f64(meas_ratio)?);
    out.insert("nominal_half_deg".to_string(), c_f64(nom_half_deg)?);
    out.insert("measured_half_deg".to_string(), c_f64(meas_half_deg)?);
    out.insert("nominal_included_deg".to_string(), c_f64(nom_included_deg)?);
    out.insert("measured_included_deg".to_string(), c_f64(meas_included_deg)?);
    out.insert("half_angle_error_arcsec".to_string(), c_f64(half_err_arcsec)?);
    out.insert("included_angle_error_arcsec".to_string(), c_f64(included_err_arcsec)?);
    out.insert("angle_tol_arcsec".to_string(), c_f64(angle_tol_arcsec)?);
    out.insert("inferred_base_dia_mm".to_string(), c_f64(inferred_base_dia_mm)?);
    out.insert("ball_dia_mm".to_string(), c_f64(ball_dia_mm)?);
    out.insert("step_h_mm".to_string(), c_f64(step_h_mm)?);
    out.insert("m1_mm".to_string(), c_f64(m1_mm)?);
    out.insert("m2_mm".to_string(), c_f64(m2_mm)?);
    out.insert("sine_bar_len_mm".to_string(), c_f64(sine_bar_len_mm)?);
    out.insert("sine_target_kind".to_string(), c_str(sine_target_kind));
    out.insert("sine_target_deg".to_string(), c_f64(sine_target_deg)?);
    out.insert("sine_stack_height_mm".to_string(), c_f64(stack_height_mm)?);
    out.insert("sine_u_k2_arcsec".to_string(), c_f64(u_alpha_k2_arcsec)?);
    Ok(CValue::Obj(out))
}

// ============================================================================
// 4. workbench.cap_nonnormal (ISO 22514-2 Percentile & Weibull MLE vs Normal)
// ============================================================================

/// Deterministic seeded Weibull sample generator using Halton-like quasi-random quantiles
/// so presets represent exact Weibull(k, lambda) right-skewed GD&T populations cleanly.
fn generate_nonnormal_samples(preset: &str) -> Result<(&'static str, f64, Vec<f64>), LabError> {
    let (title, usl, k_true, lam_true, n) = match preset {
        "unilateral_true_pos" => {
            ("True Position (Right-Skewed Rayleigh/Weibull k=1.9, USL 0.100 mm)", 0.100, 1.9, 0.036, 120usize)
        }
        "flatness_skewed_cast" => {
            ("Cast Housing Flatness (Heavy Right Tail k=1.35, USL 0.150 mm)", 0.150, 1.35, 0.042, 120usize)
        }
        "roundness_weibull_bore" => {
            ("Honed Bore Roundness (Marginal Tail Risk k=1.6, USL 0.025 mm)", 0.025, 1.60, 0.0082, 120usize)
        }
        "near_normal_symmetric" => {
            ("Near-Symmetric Weibull k=3.6 (Normal & Weibull Agree)", 0.100, 3.60, 0.056, 120usize)
        }
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown cap_nonnormal preset `{other}` (use unilateral_true_pos, flatness_skewed_cast, roundness_weibull_bore, or near_normal_symmetric)"),
            ));
        }
    };
    let mut vals = Vec::with_capacity(n);
    for i in 0..n {
        // Van der Corput / scrambled uniform in (0, 1) via deterministic Weyl sequence
        let u = (((i as f64) + 0.5) / (n as f64)) * 0.992 + 0.004;
        let q = lam_true * d0_pow(-d0_ln(1.0 - u)?, 1.0 / k_true)?;
        vals.push(q);
    }
    Ok((title, usl, vals))
}

/// Fits 2-parameter Weibull `(k, lambda)` by exact deterministic Newton-Raphson on the
/// strictly monotone profile MLE score equation:
///   `g(k) = 1/k + mean(ln x) - sum(x^k ln x) / sum(x^k) = 0`.
fn fit_weibull_mle(xs: &[f64]) -> Result<(f64, f64), LabError> {
    let n = xs.len() as f64;
    let mut ln_x = Vec::with_capacity(xs.len());
    let mut mean_ln = 0.0;
    for &x in xs {
        let l = d0_ln(x)?;
        ln_x.push(l);
        mean_ln += l;
    }
    mean_ln /= n;

    let mut var_ln = 0.0;
    for &l in &ln_x {
        let d = l - mean_ln;
        var_ln += d * d;
    }
    var_ln /= n;
    if var_ln <= 1e-18 {
        return Err(LabError::new("degenerate_input", "all samples are identical; Weibull shape is undefined"));
    }

    // Method-of-moments initial guess on log-data: k0 = pi / (sqrt(6) * sd(ln x))
    let mut k = d0_clamp(PI / (d0_sqrt(6.0 * var_ln)?), 0.25, 25.0)?;
    for _ in 0..32 {
        // Stabilize exponentials by subtracting max(k * ln_x)
        let mut max_kl = k * ln_x[0];
        for &l in &ln_x {
            max_kl = d0_max(max_kl, k * l)?;
        }
        let mut s0 = 0.0;
        let mut s1 = 0.0;
        let mut s2 = 0.0;
        for &l in &ln_x {
            let w = d0_exp(k * l - max_kl)?;
            s0 += w;
            s1 += w * l;
            s2 += w * l * l;
        }
        let m1 = s1 / s0;
        let m2 = s2 / s0;
        let g = (1.0 / k) + mean_ln - m1;
        let gp = -(1.0 / (k * k)) - (m2 - m1 * m1);
        if gp.abs() < 1e-18 {
            break;
        }
        let step = g / gp;
        let k_next = d0_clamp(k - step, 0.15, 50.0)?;
        if (k_next - k).abs() < 1e-11 {
            k = k_next;
            break;
        }
        k = k_next;
    }

    // Compute lambda = (mean(x^k))^(1/k) via log-sum-exp for overflow immunity
    let mut max_kl = k * ln_x[0];
    for &l in &ln_x {
        max_kl = d0_max(max_kl, k * l)?;
    }
    let mut s0 = 0.0;
    for &l in &ln_x {
        s0 += d0_exp(k * l - max_kl)?;
    }
    let ln_lam = (max_kl + d0_ln(s0 / n)?) / k;
    let lambda = d0_exp(ln_lam)?;
    Ok((k, lambda))
}

fn sorted_percentile(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    let pos = p * ((n - 1) as f64);
    let lo = (pos.floor() as usize).min(n - 1);
    let hi = (lo + 1).min(n - 1);
    let frac = pos - (lo as f64);
    sorted[lo] + frac * (sorted[hi] - sorted[lo])
}

/// Compares naive Normal `Cpk` against ISO 22514-2 non-parametric percentile `Ppk` and
/// 2-parameter Weibull MLE `Ppk` & PPM tail risk, using `fid-stats::histogram`.
pub fn cap_nonnormal(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("unilateral_true_pos");
    let (title, def_usl, gen_vals) = generate_nonnormal_samples(preset)?;
    let usl_mm = opt_f64(params, "usl_mm")?.unwrap_or(def_usl);
    if !(0.001..=100.0).contains(&usl_mm) {
        return Err(LabError::new("param_out_of_range", "usl_mm must be in [0.001, 100]"));
    }

    let vals: Vec<f64> = if let Some(csv) = opt_str(params, "values_csv")? {
        if csv.trim().is_empty() {
            gen_vals
        } else {
            let parsed = parse_number_list(csv, MAX_CAP_SAMPLES, 1e-6, 10_000.0)?;
            if parsed.len() < 15 {
                return Err(LabError::new("too_few_points", "values_csv requires at least 15 positive values"));
            }
            parsed
        }
    } else {
        gen_vals
    };

    let n = vals.len();
    let nf = n as f64;
    let mean = vals.iter().sum::<f64>() / nf;
    let mut ss = 0.0;
    let mut m3 = 0.0;
    for &v in &vals {
        let d = v - mean;
        ss += d * d;
        m3 += d * d * d;
    }
    let sd = d0_sqrt(ss / (nf - 1.0))?;
    if sd <= 1e-12 {
        return Err(LabError::new("degenerate_input", "zero sample variance; capability undefined"));
    }
    let skewness = (m3 / nf) / (sd * sd * sd);

    // 1. Naive Normal unilateral Cpk (assumes symmetric bell curve — often implies impossible x < 0!)
    let cpk_normal = (usl_mm - mean) / (3.0 * sd);
    let ppm_normal = (1.0 - normal_cdf((usl_mm - mean) / sd)?) * 1_000_000.0;
    let normal_neg_prob_pct = normal_cdf((0.0 - mean) / sd)? * 100.0;

    // 2. ISO 22514-2 Non-Parametric Percentile Ppk: (USL - P50) / (P99.865 - P50)
    let mut sorted = vals.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p0135 = sorted_percentile(&sorted, 0.00135);
    let p50 = sorted_percentile(&sorted, 0.50);
    let p99865 = sorted_percentile(&sorted, 0.99865);
    let upper_tail_pct = d0_max(p99865 - p50, 1e-12)?;
    let ppk_percentile = (usl_mm - p50) / upper_tail_pct;

    // 3. 2-Parameter Weibull MLE fit & ISO 22514-2 parametric quantiles
    let (w_k, w_lambda) = fit_weibull_mle(&vals)?;
    let w_q = |p: f64| -> Result<f64, LabError> { Ok(w_lambda * d0_pow(-d0_ln(1.0 - p)?, 1.0 / w_k)?) };
    let w_p0135 = w_q(0.00135)?;
    let w_p50 = w_q(0.50)?;
    let w_p99865 = w_q(0.99865)?;
    let ppk_weibull = (usl_mm - w_p50) / d0_max(w_p99865 - w_p50, 1e-12)?;
    let ln_z_w = w_k * d0_ln(usl_mm / w_lambda)?;
    let ppm_weibull = if ln_z_w > 6.56 {
        0.0
    } else {
        let z_w = d0_exp(ln_z_w)?;
        if z_w > 700.0 {
            0.0
        } else {
            d0_exp(-z_w)? * 1_000_000.0
        }
    };

    // Real `fid-stats::histogram` (18 bins) + overlaid Weibull & Normal density curves
    let hist =
        histogram(&vals, &BinRule::FixedCount { k: 18 }).map_err(|e| LabError::new("hist_error", e.to_string()))?;
    let mut bin_rows = Vec::with_capacity(hist.counts.len());
    for (idx, &count) in hist.counts.iter().enumerate() {
        let lower = hist.edges[idx];
        let upper = hist.edges[idx + 1];
        let width = d0_max(upper - lower, 1e-12)?;
        let density = (count as f64) / (nf * width);
        let mut bo = BTreeMap::new();
        bo.insert("lower".to_string(), c_f64(lower)?);
        bo.insert("upper".to_string(), c_f64(upper)?);
        bo.insert("count".to_string(), c_u64(count)?);
        bo.insert("density".to_string(), c_f64(density)?);
        bin_rows.push(CValue::Obj(bo));
    }

    let x_max = d0_max(d0_max(sorted[n - 1], usl_mm * 1.15)?, w_p99865 * 1.05)?;
    let mut curve_pts = Vec::with_capacity(48);
    let inv_norm = 1.0 / (sd * d0_sqrt(2.0 * PI)?);
    let ln_k_over_lam = d0_ln(w_k / w_lambda)?;
    for i in 0..48usize {
        let x = ((i as f64) + 0.5) / 48.0 * x_max;
        let ln_t = d0_ln(x / w_lambda)?;
        let ln_tk = w_k * ln_t;
        let w_pdf = if ln_tk > 6.56 {
            0.0
        } else {
            let tk = d0_exp(ln_tk)?;
            let ln_pdf = ln_k_over_lam + (w_k - 1.0) * ln_t - tk;
            if ln_pdf < -700.0 {
                0.0
            } else if ln_pdf > 700.0 {
                return Err(LabError::new("num_error", "Weibull density exceeds f64 range"));
            } else {
                d0_exp(ln_pdf)?
            }
        };
        let zn = (x - mean) / sd;
        let neg_half_z2 = -0.5 * zn * zn;
        let n_pdf = if neg_half_z2 < -700.0 { 0.0 } else { inv_norm * d0_exp(neg_half_z2)? };
        curve_pts.push(CValue::Arr(vec![c_f64(x)?, c_f64(w_pdf)?, c_f64(n_pdf)?]));
    }

    let normal_misleads = (cpk_normal - ppk_weibull) > 0.20 || normal_neg_prob_pct > 2.0;
    let verdict = if ppk_weibull >= 1.33 {
        "CAPABLE"
    } else if ppk_weibull >= 1.0 {
        "MARGINAL"
    } else {
        "NOT_CAPABLE"
    };

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert("title".to_string(), c_str(title));
    out.insert("standard_ref".to_string(), c_str("ISO 22514-2:2017; AIAG SPC"));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("normal_misleads".to_string(), c_bool(normal_misleads));
    out.insert("sample_count".to_string(), c_usize(n)?);
    out.insert("usl_mm".to_string(), c_f64(usl_mm)?);
    out.insert("mean_mm".to_string(), c_f64(mean)?);
    out.insert("sd_mm".to_string(), c_f64(sd)?);
    out.insert("skewness".to_string(), c_f64(skewness)?);
    out.insert("cpk_normal".to_string(), c_f64(cpk_normal)?);
    out.insert("ppm_normal".to_string(), c_f64(ppm_normal)?);
    out.insert("normal_negative_tail_pct".to_string(), c_f64(normal_neg_prob_pct)?);
    out.insert("p0135_mm".to_string(), c_f64(p0135)?);
    out.insert("p50_mm".to_string(), c_f64(p50)?);
    out.insert("p99865_mm".to_string(), c_f64(p99865)?);
    out.insert("ppk_percentile".to_string(), c_f64(ppk_percentile)?);
    out.insert("weibull_shape_k".to_string(), c_f64(w_k)?);
    out.insert("weibull_scale_mm".to_string(), c_f64(w_lambda)?);
    out.insert("weibull_p0135_mm".to_string(), c_f64(w_p0135)?);
    out.insert("weibull_p50_mm".to_string(), c_f64(w_p50)?);
    out.insert("weibull_p99865_mm".to_string(), c_f64(w_p99865)?);
    out.insert("ppk_weibull".to_string(), c_f64(ppk_weibull)?);
    out.insert("ppm_weibull".to_string(), c_f64(ppm_weibull)?);
    out.insert("histogram_bins".to_string(), CValue::Arr(bin_rows));
    out.insert("pdf_curves".to_string(), CValue::Arr(curve_pts));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 5. workbench.cmm_sampling (Nyquist Lobing Aliasing & Stylus Ball Dilation)
// ============================================================================

struct SamplingPreset {
    title: &'static str,
    bore_dia_mm: f64,
    stylus_dia_mm: f64,
    lobes_upr: u64,
    lobe_amp_um: f64,
    probe_count: u64,
    phase_deg: f64,
}

fn sampling_preset_defaults(preset: &str) -> Result<SamplingPreset, LabError> {
    match preset {
        "trilobe_under_sampled" => Ok(SamplingPreset {
            title: "3-Lobe Chuck Bore — 6-Point Nyquist Aliasing Blind Spot!",
            bore_dia_mm: 40.0,
            stylus_dia_mm: 3.0,
            lobes_upr: 3,
            lobe_amp_um: 25.0,
            probe_count: 6,
            phase_deg: 30.0, // cos(3*(k*60 + 30)) = cos(90 + 180k) = 0 -> reads ~0 um roundness!!
        }),
        "trilobe_nyquist_safe" => Ok(SamplingPreset {
            title: "3-Lobe Chuck Bore — 15-Point Safe Sampling (2.5x Nyquist)",
            bore_dia_mm: 40.0,
            stylus_dia_mm: 3.0,
            lobes_upr: 3,
            lobe_amp_um: 25.0,
            probe_count: 15,
            phase_deg: 12.0,
        }),
        "seven_lobe_centerless" => Ok(SamplingPreset {
            title: "7-Lobe Chatter Bore — 12-Point Sub-Nyquist Under-Reporting",
            bore_dia_mm: 30.0,
            stylus_dia_mm: 2.0,
            lobes_upr: 7,
            lobe_amp_um: 18.0,
            probe_count: 12,
            phase_deg: 5.0,
        }),
        "stylus_valley_bridging" => Ok(SamplingPreset {
            title: "High-Frequency 12-UPR Bore Bridged by Oversized 10 mm Stylus Ball",
            bore_dia_mm: 16.0,
            stylus_dia_mm: 10.0,
            lobes_upr: 12,
            lobe_amp_um: 160.0,
            probe_count: 48,
            phase_deg: 0.0,
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown cmm_sampling preset `{other}` (use trilobe_under_sampled, trilobe_nyquist_safe, seven_lobe_centerless, or stylus_valley_bridging)"),
        )),
    }
}

/// Evaluates CMM touch-probe circle sampling against a `lobes_upr` sinusoidal bore using
/// exact 2D morphological stylus-ball dilation + real `fid-fit` (`Circle2Ls` & `fit_mz_circle2`)
/// to expose Nyquist aliasing blind spots and stylus-tip valley bridging attenuation.
pub fn cmm_sampling(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("trilobe_under_sampled");
    let def = sampling_preset_defaults(preset)?;

    let bore_dia_mm = opt_f64(params, "bore_dia_mm")?.unwrap_or(def.bore_dia_mm);
    let stylus_dia_mm = opt_f64(params, "stylus_dia_mm")?.unwrap_or(def.stylus_dia_mm);
    let lobes_upr = opt_u64(params, "lobes_upr")?.unwrap_or(def.lobes_upr);
    let lobe_amp_um = opt_f64(params, "lobe_amp_um")?.unwrap_or(def.lobe_amp_um);
    let probe_count = opt_u64(params, "probe_count")?.unwrap_or(def.probe_count);
    let phase_deg = opt_f64(params, "phase_deg")?.unwrap_or(def.phase_deg);

    if !(2.0..=500.0).contains(&bore_dia_mm) {
        return Err(LabError::new("param_out_of_range", "bore_dia_mm must be in [2, 500]"));
    }
    if !(0.2..=25.0).contains(&stylus_dia_mm) {
        return Err(LabError::new("param_out_of_range", "stylus_dia_mm must be in [0.2, 25]"));
    }
    if !(2..=15).contains(&lobes_upr) {
        return Err(LabError::new("param_out_of_range", "lobes_upr must be in 2..=15"));
    }
    if !(1.0..=500.0).contains(&lobe_amp_um) {
        return Err(LabError::new("param_out_of_range", "lobe_amp_um must be in [1, 500]"));
    }
    if !(4..=72).contains(&probe_count) {
        return Err(LabError::new("param_out_of_range", "probe_count must be in 4..=72"));
    }
    if !(0.0..=360.0).contains(&phase_deg) {
        return Err(LabError::new("param_out_of_range", "phase_deg must be in [0, 360]"));
    }

    let r_nom_mm = 0.5 * bore_dia_mm;
    let r_tip_mm = 0.5 * stylus_dia_mm;
    let amp_mm = lobe_amp_um * 1e-3;
    if amp_mm >= 0.45 * r_nom_mm {
        return Err(LabError::new("param_out_of_range", "lobe_amp_um must be < 45% of nominal bore radius"));
    }
    let min_bore_dia_mm = bore_dia_mm - 2.0 * amp_mm;
    if stylus_dia_mm >= min_bore_dia_mm * 0.85 {
        return Err(LabError::new(
            "param_out_of_range",
            "stylus_dia_mm must be < 0.85 * (bore_dia_mm - 2 * lobe_amp_mm) to fit inside minimum bore",
        ));
    }
    let k = lobes_upr as f64;
    let true_roundness_um = 2.0 * lobe_amp_um;

    // Exact 2D morphological closing / ball-center contact envelope for an internal bore:
    // At stylus center angle phi, a wall point at angle th = phi + delta can contact the ball
    // of radius r_tip only when r(th)*|sin(delta)| <= r_tip => |delta| <= asin(r_tip / (R - A)).
    // Sampling 129 symmetric points centered on delta = 0 eliminates discretization picket-fence gaps
    // even for tiny styli on large bores at arbitrary phase angles.
    let sin_lim = d0_min(0.999, r_tip_mm / (r_nom_mm - amp_mm))?;
    let delta_max = d0_asin(sin_lim)?;
    let r2 = r_tip_mm * r_tip_mm;
    let stylus_contact_radius = |phi: f64| -> Result<f64, LabError> {
        let ux = d0_cos(phi)?;
        let uy = d0_sin(phi)?;
        let mut rho_min = r_nom_mm + amp_mm;
        for m in -64i32..=64i32 {
            let th = phi + ((m as f64) / 64.0) * delta_max;
            let r = r_nom_mm + amp_mm * d0_cos(k * th)?;
            let px = r * d0_cos(th)?;
            let py = r * d0_sin(th)?;
            let proj = px * ux + py * uy;
            if proj <= 0.0 {
                continue;
            }
            let perp2 = px * px + py * py - proj * proj;
            if perp2 < r2 {
                let rho_j = proj - d0_sqrt(d0_max(r2 - perp2, 0.0)?)?;
                rho_min = d0_min(rho_min, rho_j)?;
            }
        }
        // Effective measured surface radius = stylus center radius + calibrated tip radius r_tip
        Ok(rho_min + r_tip_mm)
    };

    // Evaluate effective morphological profile at 120 polar steps for SVG + bridging metric
    let n_viz = 120usize;
    let mut viz_true_dev = Vec::with_capacity(n_viz);
    let mut viz_eff_dev = Vec::with_capacity(n_viz);
    let mut eff_min = f64::INFINITY;
    let mut eff_max = f64::NEG_INFINITY;
    for i in 0..n_viz {
        let phi = 2.0 * PI * (i as f64) / (n_viz as f64);
        let r_eff = stylus_contact_radius(phi)?;
        let dev = (r_eff - r_nom_mm) * 1e3;
        let true_dev = amp_mm * d0_cos(k * phi)? * 1e3;
        eff_min = d0_min(eff_min, dev)?;
        eff_max = d0_max(eff_max, dev)?;
        viz_eff_dev.push(c_f64(dev)?);
        viz_true_dev.push(c_f64(true_dev)?);
    }
    let stylus_filtered_roundness_um = eff_max - eff_min;
    let bridging_loss_pct = d0_clamp((1.0 - stylus_filtered_roundness_um / true_roundness_um) * 100.0, 0.0, 100.0)?;

    // Exact polar curvature radius at deepest outward valley (cos(k*th) = +1, r = R + A, r' = 0, r'' = -k^2*A):
    //   kappa = (r - r'') / r^2 = (R + (k^2 + 1)*A) / (R + A)^2
    //   R_curve_min = (R + A)^2 / (R + (k^2 + 1)*A)
    let r_valley = r_nom_mm + amp_mm;
    let r_curve_min_mm = (r_valley * r_valley) / (r_nom_mm + (k * k + 1.0) * amp_mm);
    let stylus_bridges_valley = r_tip_mm > r_curve_min_mm;

    // Sample `probe_count` touch-probe hits equally spaced starting at `phase_deg`, then fit via `fid-fit`!
    let n_p = probe_count as usize;
    let mut flat_m = Vec::with_capacity(n_p * 3);
    let mut hit_polar = Vec::with_capacity(n_p);
    let phase_rad = phase_deg * (PI / 180.0);
    for i in 0..n_p {
        let phi = phase_rad + 2.0 * PI * (i as f64) / (n_p as f64);
        let r_eff = stylus_contact_radius(phi)?;
        flat_m.push(r_eff * d0_cos(phi)? * 1e-3);
        flat_m.push(r_eff * d0_sin(phi)? * 1e-3);
        flat_m.push(0.0);
        hit_polar.push(CValue::Arr(vec![c_f64(phi * (180.0 / PI))?, c_f64((r_eff - r_nom_mm) * 1e3)?]));
    }

    let view = PointsView::new(&flat_m, None).map_err(|e| LabError::new("fit_input_error", e.to_string()))?;
    let ls_res = Circle2Ls
        .fit(&view, &ls_rnd::default_params(), None)
        .map_err(|e| LabError::new("ls_circle_failed", e.to_string()))?;
    let lsq_roundness_um = (ls_res.stats.max - ls_res.stats.min) * 1e6;

    let mz_roundness_um =
        match fit_mz_circle2(&view, &FitParams::new(Method::MinimumZone), &MzCircle2Params::default(), Some(0)) {
            Ok(mz) => mz.width * 1e6,
            Err(_) => lsq_roundness_um, // Zero-form exact aliased circle fallback (width == 0)
        };
    let capture_pct = d0_clamp((mz_roundness_um / true_roundness_um) * 100.0, 0.0, 100.0)?;
    let under_report_pct = d0_clamp(100.0 - capture_pct, 0.0, 100.0)?;

    let nyquist_min_points = 2 * lobes_upr + 1;
    let nyquist_safe = probe_count >= nyquist_min_points;
    let recommended_points = (7 * lobes_upr).max(15); // ISO 12181-2 / practical 7 pts per undulation rule of thumb

    let verdict = if !nyquist_safe {
        "ALIASED_SUB_NYQUIST"
    } else if stylus_bridges_valley || bridging_loss_pct > 5.0 {
        "STYLUS_BRIDGING_ATTENUATED"
    } else if under_report_pct > 15.0 {
        "COARSE_SAMPLING_LOSS"
    } else {
        "SAMPLING_ADEQUATE"
    };

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert("title".to_string(), c_str(def.title));
    out.insert("standard_ref".to_string(), c_str("ISO 12181-2:2011; ISO 16610-41"));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("nyquist_safe".to_string(), c_bool(nyquist_safe));
    out.insert("stylus_bridges_valley".to_string(), c_bool(stylus_bridges_valley));
    out.insert("bore_dia_mm".to_string(), c_f64(bore_dia_mm)?);
    out.insert("stylus_dia_mm".to_string(), c_f64(stylus_dia_mm)?);
    out.insert("lobes_upr".to_string(), c_u64(lobes_upr)?);
    out.insert("lobe_amp_um".to_string(), c_f64(lobe_amp_um)?);
    out.insert("probe_count".to_string(), c_u64(probe_count)?);
    out.insert("phase_deg".to_string(), c_f64(phase_deg)?);
    out.insert("nyquist_min_points".to_string(), c_u64(nyquist_min_points)?);
    out.insert("recommended_points".to_string(), c_u64(recommended_points)?);
    out.insert("min_valley_curv_radius_mm".to_string(), c_f64(r_curve_min_mm)?);
    out.insert("true_roundness_um".to_string(), c_f64(true_roundness_um)?);
    out.insert("stylus_filtered_roundness_um".to_string(), c_f64(stylus_filtered_roundness_um)?);
    out.insert("bridging_loss_pct".to_string(), c_f64(bridging_loss_pct)?);
    out.insert("measured_lsq_roundness_um".to_string(), c_f64(lsq_roundness_um)?);
    out.insert("measured_mz_roundness_um".to_string(), c_f64(mz_roundness_um)?);
    out.insert("capture_pct".to_string(), c_f64(capture_pct)?);
    out.insert("under_report_pct".to_string(), c_f64(under_report_pct)?);
    out.insert("viz_true_dev_um".to_string(), CValue::Arr(viz_true_dev));
    out.insert("viz_eff_dev_um".to_string(), CValue::Arr(viz_eff_dev));
    out.insert("probe_hits_polar".to_string(), CValue::Arr(hit_polar));
    Ok(CValue::Obj(out))
}
