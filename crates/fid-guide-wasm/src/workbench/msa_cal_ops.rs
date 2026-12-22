//! Wave 8 Shop-Floor MSA, Calibration & Tolerance Stack-Up ops:
//! - `workbench.msa_grr`: Crossed Gage R&R (Two-Way ANOVA + X-bar/R via `fid-stats::spc::constants`)
//! - `workbench.msa_linearity`: Gage Bias & Linearity OLS Regression + 95% Student-t CI (`fid-kunc::dist::coverage_factor`)
//! - `workbench.thermal_comp`: ISO 1 (20 C) Differential Thermal Expansion (`fid-kunc::contrib::thermal`)
//! - `workbench.cmm_mpe`: ISO 10360-2 `E0,MPE = A + L/K` Verification with Guard Bands (`fid-kdec`)
//! - `workbench.tol_stackup`: 1D Tolerance Stack-Up (Worst-Case vs RSS vs Philox MCM via `fid-kunc` & `fid-stats`)

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use fid_canon::CValue;
use fid_kdec::risk::{acceptance_zone_for_rule, ToleranceF64};
use fid_kdec::rule::{Catalog, RuleRef};
use fid_kunc::contrib::thermal::{length_deviation, length_partials, Body as ThermalBody, Thermal};
use fid_kunc::dist::{coverage_factor, Distribution, Quantity, UnitCode};
use fid_kunc::prop::mcm::interval::summarize as mcm_summarize;
use fid_num::f as num_f;
use fid_stats::{constants as spc_constants, histogram, BinRule};

use crate::json_helpers::{c_bool, c_f64, c_str, c_u64, c_usize, opt_f64, opt_str, opt_u64};
use crate::LabError;

const MAX_CSV_BYTES: usize = 32 * 1024;
const MAX_MSA_PARTS: usize = 15;
const MAX_MSA_OPS: usize = 5;
const MAX_MSA_TRIALS: usize = 5;
const MAX_LIN_POINTS: usize = 120;
const MAX_STACK_COMPONENTS: usize = 16;
const STACK_MCM_TRIALS: u64 = 5_000;
const MAX_DIM_MM: f64 = 1_000_000.0;
const ISO1_REF_KELVIN: f64 = 293.15; // 20.0 C = 293.15 K (ISO 1:2022)

fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_exp(x: f64) -> Result<f64, LabError> {
    num_f::exp(x).map_err(|e| LabError::new("num_error", e.to_string()))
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

fn check_dim_mm(v: f64, name: &str) -> Result<f64, LabError> {
    if !v.is_finite() || v.abs() > MAX_DIM_MM {
        return Err(LabError::new(
            "param_out_of_range",
            format!("{name} must be finite and within [-{MAX_DIM_MM}, {MAX_DIM_MM}] mm"),
        ));
    }
    Ok(v)
}

/// Deterministic KNP-1 standard normal CDF `Phi(z)` (Abramowitz & Stegun 7.1.26, `|err| < 1.5e-7`).
fn normal_cdf(z: f64) -> Result<f64, LabError> {
    if !z.is_finite() {
        return Err(LabError::new("num_error", "non-finite z in normal_cdf"));
    }
    let inv_sqrt2 = 1.0 / d0_sqrt(2.0)?;
    let x = z.abs() * inv_sqrt2;
    if x > 40.0 {
        return Ok(if z >= 0.0 { 1.0 } else { 0.0 });
    }
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let poly = ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t;
    let erfc_x = poly * d0_exp(-(x * x))?;
    let cdf = if z >= 0.0 { 1.0 - 0.5 * erfc_x } else { 0.5 * erfc_x };
    d0_clamp(cdf, 0.0, 1.0)
}

/// Wilson-Hilferty cube-root approximation for F-critical at alpha = 0.25 (standard MSA interaction pooling cutoff).
fn f_crit_alpha_025(df1: usize, df2: usize) -> Result<f64, LabError> {
    let d1 = (df1.max(1)) as f64;
    let d2 = (df2.max(1)) as f64;
    let z = 0.67448975;
    let a = 2.0 / (9.0 * d1);
    let b = 2.0 / (9.0 * d2);
    let c2 = (1.0 - b) * (1.0 - b) - z * z * b;
    let c1 = -2.0 * (1.0 - a) * (1.0 - b);
    let c0 = (1.0 - a) * (1.0 - a) - z * z * a;
    if c2 <= 1e-12 {
        return Ok(1.5);
    }
    let disc = d0_max(c1 * c1 - 4.0 * c2 * c0, 0.0)?;
    let u = (-c1 + d0_sqrt(disc)?) / (2.0 * c2);
    d0_max(u * u * u, 1.0)
}

/// Deterministic lightweight hash-based noise for synthetic presets (zero external RNG).
fn synth_unit(seed: u64, i: usize, j: usize, k: usize) -> f64 {
    let mut x = seed
        .wrapping_add((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add((j as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        .wrapping_add((k as u64).wrapping_mul(0x94D0_49BB_1331_11EB));
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let u1 = ((x & 0xFFFF) as f64) / 32767.5 - 1.0;
    let u2 = (((x >> 16) & 0xFFFF) as f64) / 32767.5 - 1.0;
    let u3 = (((x >> 32) & 0xFFFF) as f64) / 32767.5 - 1.0;
    (u1 + u2 + u3) / 1.732_050_8
}

// ============================================================================
// 1. workbench.msa_grr (Crossed Gage R&R: Two-Way ANOVA + X-bar/R)
// ============================================================================

struct MsaPreset {
    title: &'static str,
    tol_mm: f64,
    parts: usize,
    ops: usize,
    trials: usize,
    base_mm: f64,
    part_spread: f64,
    op_bias: [f64; 3],
    int_amp: f64,
    ev_sigma: f64,
    seed: u64,
}

fn msa_preset(name: &str) -> Result<MsaPreset, LabError> {
    match name {
        "capable_cmm_bore" => Ok(MsaPreset {
            title: "Capable CMM Bore Gage Study (10 Parts x 3 Operators x 3 Trials)",
            tol_mm: 0.100,
            parts: 10,
            ops: 3,
            trials: 3,
            base_mm: 25.000,
            part_spread: 0.032,
            op_bias: [-0.0004, 0.0001, 0.0003],
            int_amp: 0.0002,
            ev_sigma: 0.0012,
            seed: 101,
        }),
        "marginal_micrometer" => Ok(MsaPreset {
            title: "Marginal Shop Micrometer Study (10 Parts x 3 Operators x 3 Trials)",
            tol_mm: 0.080,
            parts: 10,
            ops: 3,
            trials: 3,
            base_mm: 12.000,
            part_spread: 0.022,
            op_bias: [-0.0020, 0.0004, 0.0016],
            int_amp: 0.0008,
            ev_sigma: 0.0024,
            seed: 202,
        }),
        "operator_bias_caliper" => Ok(MsaPreset {
            title: "High-Reproducibility Caliper Study (Operator Bias + Interaction)",
            tol_mm: 0.100,
            parts: 10,
            ops: 3,
            trials: 3,
            base_mm: 50.000,
            part_spread: 0.028,
            op_bias: [-0.0068, 0.0008, 0.0060],
            int_amp: 0.0038,
            ev_sigma: 0.0046,
            seed: 303,
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown msa_grr preset `{other}` (use capable_cmm_bore, marginal_micrometer, or operator_bias_caliper)"),
        )),
    }
}

fn generate_msa_csv(p: &MsaPreset) -> String {
    let mut csv = String::from("part,operator,trial,value_mm\n");
    let op_names = ["Op_A", "Op_B", "Op_C"];
    for pi in 0..p.parts {
        let frac = if p.parts > 1 { (pi as f64) / ((p.parts - 1) as f64) - 0.5 } else { 0.0 };
        let part_val = p.base_mm + frac * p.part_spread + 0.0018 * synth_unit(p.seed + 7, pi, 0, 0);
        for (oi, &op_name) in op_names.iter().enumerate().take(p.ops) {
            let bias = p.op_bias.get(oi).copied().unwrap_or(0.0);
            let inter = p.int_amp * synth_unit(p.seed + 19, pi, oi, 0);
            for ti in 0..p.trials {
                let rep = p.ev_sigma * synth_unit(p.seed + 53, pi, oi, ti);
                let v = part_val + bias + inter + rep;
                let _ = writeln!(csv, "P{:02},{op_name},{},{v:.5}", pi + 1, ti + 1);
            }
        }
    }
    csv
}

/// Evaluates a crossed Parts x Operators x Trials Gage R&R study via Two-Way ANOVA (primary)
/// and an X-bar/R cross-check using asymptotic Shewhart `d2`/`D4` constants from `fid-stats::spc::constants`.
pub fn msa_grr(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset_name = opt_str(params, "preset")?.unwrap_or("capable_cmm_bore");
    let pdef = msa_preset(preset_name)?;
    let tol_mm = opt_f64(params, "tolerance_mm")?.unwrap_or(pdef.tol_mm);
    if !(1e-4..=1000.0).contains(&tol_mm) {
        return Err(LabError::new("param_out_of_range", "tolerance_mm must be in [0.0001, 1000]"));
    }

    let custom_csv = opt_str(params, "data_csv")?;
    let is_custom = custom_csv.is_some();
    let csv_text: String = match custom_csv {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "data_csv must not be empty"));
            }
            if raw.len() > MAX_CSV_BYTES {
                return Err(LabError::new("oversized_input", "data_csv exceeds 32 KiB limit"));
            }
            raw.to_string()
        }
        None => generate_msa_csv(&pdef),
    };

    // Parse CSV: part,operator,[trial,]value (skip header on first non-empty non-comment line)
    let mut part_set: BTreeSet<String> = BTreeSet::new();
    let mut op_set: BTreeSet<String> = BTreeSet::new();
    let mut cells: BTreeMap<(String, String), Vec<f64>> = BTreeMap::new();
    let mut total_rows = 0usize;
    let mut first_record = true;

    for (line_no, raw_line) in csv_text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 3 {
            return Err(LabError::new(
                "parse_error",
                format!("line {} needs at least 3 columns (part,operator,[trial,]value)", line_no + 1),
            ));
        }
        let val_str = if cols.len() >= 4 { cols[3] } else { cols[2] };
        let parsed = val_str.parse::<f64>();
        let val = match parsed {
            Ok(v) if v.is_finite() => {
                first_record = false;
                check_dim_mm(v, "measurement")?
            }
            _ if first_record => {
                first_record = false;
                continue;
            }
            _ => {
                return Err(LabError::new(
                    "parse_error",
                    format!("line {} has non-numeric measurement `{val_str}`", line_no + 1),
                ));
            }
        };
        let part_id = cols[0].chars().take(24).collect::<String>();
        let op_id = cols[1].chars().take(24).collect::<String>();
        if part_id.is_empty() || op_id.is_empty() {
            return Err(LabError::new("parse_error", format!("line {} has empty part or operator", line_no + 1)));
        }
        part_set.insert(part_id.clone());
        op_set.insert(op_id.clone());
        cells.entry((part_id, op_id)).or_default().push(val);
        total_rows += 1;
        if total_rows > MAX_MSA_PARTS * MAX_MSA_OPS * MAX_MSA_TRIALS {
            return Err(LabError::new("oversized_input", "too many MSA rows (max 375: 15 parts x 5 ops x 5 trials)"));
        }
    }

    let parts: Vec<String> = part_set.into_iter().collect();
    let ops: Vec<String> = op_set.into_iter().collect();
    let p_n = parts.len();
    let o_n = ops.len();
    if !(2..=MAX_MSA_PARTS).contains(&p_n) {
        return Err(LabError::new(
            "invalid_param",
            format!("MSA study needs 2..={MAX_MSA_PARTS} distinct parts (got {p_n})"),
        ));
    }
    if !(2..=MAX_MSA_OPS).contains(&o_n) {
        return Err(LabError::new(
            "invalid_param",
            format!("MSA study needs 2..={MAX_MSA_OPS} distinct operators (got {o_n})"),
        ));
    }

    let mut r_expected: Option<usize> = None;
    for part in &parts {
        for op in &ops {
            let Some(vals) = cells.get(&(part.clone(), op.clone())) else {
                return Err(LabError::new(
                    "unbalanced_design",
                    format!(
                        "missing readings for part `{part}` and operator `{op}` (balanced crossed design required)"
                    ),
                ));
            };
            match r_expected {
                None => {
                    if !(2..=MAX_MSA_TRIALS).contains(&vals.len()) {
                        return Err(LabError::new(
                            "invalid_param",
                            format!(
                                "each (part, operator) cell needs 2..={MAX_MSA_TRIALS} trials (got {})",
                                vals.len()
                            ),
                        ));
                    }
                    r_expected = Some(vals.len());
                }
                Some(r0) if vals.len() != r0 => {
                    return Err(LabError::new(
                        "unbalanced_design",
                        format!("unbalanced trial count for ({part}, {op}): got {}, expected {r0}", vals.len()),
                    ));
                }
                _ => {}
            }
        }
    }
    let r_n = r_expected.ok_or_else(|| LabError::new("invalid_param", "no MSA measurements"))?;
    let total_n = p_n * o_n * r_n;

    let mut grand_sum = 0.0;
    let mut part_means = vec![0.0; p_n];
    let mut op_means = vec![0.0; o_n];
    let mut cell_means = vec![vec![0.0; o_n]; p_n];
    let mut cell_ranges = vec![vec![0.0; o_n]; p_n];

    for (pi, part) in parts.iter().enumerate() {
        for (oi, op) in ops.iter().enumerate() {
            let Some(vals) = cells.get(&(part.clone(), op.clone())) else {
                return Err(LabError::new("unbalanced_design", "missing cell during mean computation"));
            };
            let mut s = 0.0;
            let mut vmin = vals[0];
            let mut vmax = vals[0];
            for &v in vals {
                s += v;
                vmin = d0_min(vmin, v)?;
                vmax = d0_max(vmax, v)?;
            }
            let cm = s / (r_n as f64);
            cell_means[pi][oi] = cm;
            cell_ranges[pi][oi] = vmax - vmin;
            part_means[pi] += s;
            op_means[oi] += s;
            grand_sum += s;
        }
    }
    let grand_mean = grand_sum / (total_n as f64);
    for m in &mut part_means {
        *m /= (o_n * r_n) as f64;
    }
    for m in &mut op_means {
        *m /= (p_n * r_n) as f64;
    }

    // Two-Way Crossed ANOVA Sums of Squares
    let mut ss_part = 0.0;
    for &pm in &part_means {
        let d = pm - grand_mean;
        ss_part += (o_n * r_n) as f64 * d * d;
    }
    let mut ss_op = 0.0;
    for &om in &op_means {
        let d = om - grand_mean;
        ss_op += (p_n * r_n) as f64 * d * d;
    }
    let mut ss_int = 0.0;
    let mut ss_equip = 0.0;
    for (pi, part) in parts.iter().enumerate() {
        for (oi, op) in ops.iter().enumerate() {
            let cm = cell_means[pi][oi];
            let di = cm - part_means[pi] - op_means[oi] + grand_mean;
            ss_int += (r_n as f64) * di * di;
            let Some(vals) = cells.get(&(part.clone(), op.clone())) else {
                return Err(LabError::new("unbalanced_design", "missing cell during SS computation"));
            };
            for &v in vals {
                let de = v - cm;
                ss_equip += de * de;
            }
        }
    }
    let ss_total = ss_part + ss_op + ss_int + ss_equip;
    if ss_total <= 1e-24 {
        return Err(LabError::new(
            "degenerate_input",
            "all MSA readings are identical (zero total variation — gage shows no discrimination)",
        ));
    }

    let df_part = p_n - 1;
    let df_op = o_n - 1;
    let df_int = df_part * df_op;
    let df_equip = p_n * o_n * (r_n - 1);

    let ms_part = ss_part / (df_part as f64);
    let ms_op = ss_op / (df_op as f64);
    let ms_int = ss_int / (df_int as f64);
    let ms_equip = ss_equip / (df_equip as f64);

    // Interaction test at alpha = 0.25: when repeatability is zero (ms_equip <= 1e-18) and
    // ms_int > 1e-18, pure interaction is significant and MUST NOT be pooled into repeatability.
    let f_crit_25 = f_crit_alpha_025(df_int, df_equip)?;
    let (f_int, interaction_significant) = if ms_equip > 1e-18 {
        let fi = ms_int / ms_equip;
        (fi, fi > f_crit_25)
    } else if ms_int > 1e-18 {
        (1e9, true)
    } else {
        (0.0, false)
    };

    let (var_ev, var_int, var_av, var_pv, ms_error_used) = if interaction_significant {
        let v_ev = d0_max(ms_equip, 0.0)?;
        let v_int = d0_max((ms_int - ms_equip) / (r_n as f64), 0.0)?;
        let v_av = d0_max((ms_op - ms_int) / ((p_n * r_n) as f64), 0.0)?;
        let v_pv = d0_max((ms_part - ms_int) / ((o_n * r_n) as f64), 0.0)?;
        (v_ev, v_int, v_av, v_pv, ms_equip)
    } else {
        let df_pool = df_int + df_equip;
        let ms_pool = (ss_int + ss_equip) / (df_pool as f64);
        let v_ev = d0_max(ms_pool, 0.0)?;
        let v_av = d0_max((ms_op - ms_pool) / ((p_n * r_n) as f64), 0.0)?;
        let v_pv = d0_max((ms_part - ms_pool) / ((o_n * r_n) as f64), 0.0)?;
        (v_ev, 0.0, v_av, v_pv, ms_pool)
    };

    let var_reprod = var_av + var_int;
    let var_grr = var_ev + var_reprod;
    let var_tv = var_grr + var_pv;

    let s_ev = d0_sqrt(var_ev)?;
    let s_av = d0_sqrt(var_av)?;
    let s_int = d0_sqrt(var_int)?;
    let s_reprod = d0_sqrt(var_reprod)?;
    let s_grr = d0_sqrt(var_grr)?;
    let s_pv = d0_sqrt(var_pv)?;
    let s_tv = d0_sqrt(var_tv)?;

    if s_tv <= 1e-15 {
        return Err(LabError::new(
            "degenerate_input",
            "zero total variation in MSA study (gage shows no part discrimination)",
        ));
    }

    let pct_sv_grr = 100.0 * s_grr / s_tv;
    let pct_tol_grr = 100.0 * (6.0 * s_grr) / tol_mm;
    let pct_tol_ev = 100.0 * (6.0 * s_ev) / tol_mm;
    let pct_tol_av = 100.0 * (6.0 * s_reprod) / tol_mm;
    let pct_tol_pv = 100.0 * (6.0 * s_pv) / tol_mm;
    let ndc: u64 = if s_pv <= 1e-15 {
        1
    } else if s_grr <= 1e-15 {
        99
    } else {
        let raw_ndc = (1.41 * s_pv / s_grr).floor();
        d0_clamp(raw_ndc, 1.0, 999.0)? as u64
    };

    // X-bar/R cross-check using asymptotic Shewhart d2/D4 constants from `fid-stats::spc::constants`
    // (ANOVA above is primary; asymptotic d2 slightly overestimates range-method AV/PV vs single-subgroup d2*).
    let spc_r_row =
        spc_constants(u8::try_from(r_n).unwrap_or(2)).map_err(|e| LabError::new("spc_error", e.to_string()))?;
    let spc_o_row =
        spc_constants(u8::try_from(o_n).unwrap_or(2)).map_err(|e| LabError::new("spc_error", e.to_string()))?;
    let spc_p_row =
        spc_constants(u8::try_from(p_n).unwrap_or(2)).map_err(|e| LabError::new("spc_error", e.to_string()))?;

    let mut r_bar_sum = 0.0;
    for row in &cell_ranges {
        for &rg in row {
            r_bar_sum += rg;
        }
    }
    let r_double_bar = r_bar_sum / ((p_n * o_n) as f64);
    let ucl_r = spc_r_row.row.d4.value() * r_double_bar;
    let mut r_oob_count = 0usize;
    for row in &cell_ranges {
        for &rg in row {
            if rg > ucl_r {
                r_oob_count += 1;
            }
        }
    }
    let xbar_ev = r_double_bar / spc_r_row.row.d2.value();
    let mut op_min = op_means[0];
    let mut op_max = op_means[0];
    for &om in &op_means {
        op_min = d0_min(op_min, om)?;
        op_max = d0_max(op_max, om)?;
    }
    let x_diff = op_max - op_min;
    let op_ratio = x_diff / spc_o_row.row.d2.value();
    let av_radicand = d0_max(op_ratio * op_ratio - (xbar_ev * xbar_ev) / ((p_n * r_n) as f64), 0.0)?;
    let xbar_av = d0_sqrt(av_radicand)?;
    let xbar_grr = d0_sqrt(xbar_ev * xbar_ev + xbar_av * xbar_av)?;
    let mut part_min = part_means[0];
    let mut part_max = part_means[0];
    for &pm in &part_means {
        part_min = d0_min(part_min, pm)?;
        part_max = d0_max(part_max, pm)?;
    }
    let xbar_pv = (part_max - part_min) / spc_p_row.row.d2.value();
    let xbar_pct_tol = 100.0 * (6.0 * xbar_grr) / tol_mm;

    let verdict = if pct_tol_grr < 10.0 && ndc >= 5 {
        "ACCEPTABLE"
    } else if pct_tol_grr <= 30.0 {
        "MARGINAL"
    } else {
        "UNACCEPTABLE"
    };

    let f_main_denom = if interaction_significant { ms_int } else { ms_error_used };
    let anova_specs = [
        ("Part", df_part, ss_part, ms_part, if f_main_denom > 1e-18 { Some(ms_part / f_main_denom) } else { None }),
        ("Operator", df_op, ss_op, ms_op, if f_main_denom > 1e-18 { Some(ms_op / f_main_denom) } else { None }),
        ("Part x Operator", df_int, ss_int, ms_int, Some(f_int)),
        ("Repeatability (Equip)", df_equip, ss_equip, ms_equip, None),
        ("Total", total_n - 1, ss_total, ss_total / ((total_n - 1) as f64), None),
    ];
    let mut anova_rows = Vec::with_capacity(anova_specs.len());
    for (src, df, ss, ms, f_opt) in anova_specs {
        let mut m = BTreeMap::new();
        m.insert("source".to_string(), c_str(src));
        m.insert("df".to_string(), c_usize(df)?);
        m.insert("ss".to_string(), c_f64(ss)?);
        m.insert("ms".to_string(), c_f64(ms)?);
        m.insert(
            "f_stat".to_string(),
            match f_opt {
                Some(f) => c_f64(f)?,
                None => CValue::Null,
            },
        );
        anova_rows.push(CValue::Obj(m));
    }

    let mut op_series = Vec::with_capacity(o_n);
    for (oi, op) in ops.iter().enumerate() {
        let mut m = BTreeMap::new();
        m.insert("operator".to_string(), c_str(op));
        m.insert("mean_mm".to_string(), c_f64(op_means[oi])?);
        let pm: Vec<CValue> = (0..p_n).map(|pi| c_f64(cell_means[pi][oi])).collect::<Result<Vec<_>, _>>()?;
        m.insert("part_means_mm".to_string(), CValue::Arr(pm));
        op_series.push(CValue::Obj(m));
    }

    let mut summary_csv = String::from("component,variance,sigma_mm,study_var_6s_mm,pct_sv,pct_tol\n");
    for (name, var, sig) in [
        ("Repeatability_EV", var_ev, s_ev),
        ("Reproducibility_AV", var_av, s_av),
        ("Interaction_PxO", var_int, s_int),
        ("Total_Gage_RR", var_grr, s_grr),
        ("Part_to_Part_PV", var_pv, s_pv),
        ("Total_Variation_TV", var_tv, s_tv),
    ] {
        let p_sv = 100.0 * sig / s_tv;
        let p_tol = 100.0 * (6.0 * sig) / tol_mm;
        let _ = writeln!(summary_csv, "{name},{var:.8e},{sig:.6},{:.6},{p_sv:.2},{p_tol:.2}", 6.0 * sig);
    }

    let title = if is_custom {
        format!("Custom Gage R&R Study ({p_n} Parts x {o_n} Operators x {r_n} Trials)")
    } else {
        pdef.title.to_string()
    };

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("preset".to_string(), c_str(if is_custom { "custom" } else { preset_name }));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("parts_count".to_string(), c_usize(p_n)?);
    out.insert("operators_count".to_string(), c_usize(o_n)?);
    out.insert("trials_count".to_string(), c_usize(r_n)?);
    out.insert("total_measurements".to_string(), c_usize(total_n)?);
    out.insert("tolerance_mm".to_string(), c_f64(tol_mm)?);
    out.insert("grand_mean_mm".to_string(), c_f64(grand_mean)?);
    out.insert("interaction_f".to_string(), c_f64(f_int)?);
    out.insert("interaction_f_crit_025".to_string(), c_f64(f_crit_25)?);
    out.insert("interaction_pooled".to_string(), c_bool(!interaction_significant));
    out.insert("sigma_ev_mm".to_string(), c_f64(s_ev)?);
    out.insert("sigma_av_mm".to_string(), c_f64(s_av)?);
    out.insert("sigma_int_mm".to_string(), c_f64(s_int)?);
    out.insert("sigma_reprod_mm".to_string(), c_f64(s_reprod)?);
    out.insert("sigma_grr_mm".to_string(), c_f64(s_grr)?);
    out.insert("sigma_pv_mm".to_string(), c_f64(s_pv)?);
    out.insert("sigma_tv_mm".to_string(), c_f64(s_tv)?);
    out.insert("pct_tol_grr".to_string(), c_f64(pct_tol_grr)?);
    out.insert("pct_tol_ev".to_string(), c_f64(pct_tol_ev)?);
    out.insert("pct_tol_reprod".to_string(), c_f64(pct_tol_av)?);
    out.insert("pct_tol_pv".to_string(), c_f64(pct_tol_pv)?);
    out.insert("pct_sv_grr".to_string(), c_f64(pct_sv_grr)?);
    out.insert("ndc".to_string(), c_u64(ndc)?);
    out.insert("xbar_sigma_ev_mm".to_string(), c_f64(xbar_ev)?);
    out.insert("xbar_sigma_av_mm".to_string(), c_f64(xbar_av)?);
    out.insert("xbar_sigma_grr_mm".to_string(), c_f64(xbar_grr)?);
    out.insert("xbar_sigma_pv_mm".to_string(), c_f64(xbar_pv)?);
    out.insert("xbar_pct_tol_grr".to_string(), c_f64(xbar_pct_tol)?);
    out.insert("r_double_bar_mm".to_string(), c_f64(r_double_bar)?);
    out.insert("ucl_r_mm".to_string(), c_f64(ucl_r)?);
    out.insert("r_chart_oob_cells".to_string(), c_usize(r_oob_count)?);
    out.insert("spc_d2_trials".to_string(), c_str(spc_r_row.row.d2.text()));
    out.insert("spc_d4_trials".to_string(), c_str(spc_r_row.row.d4.text()));
    out.insert("constants_review_status".to_string(), c_str(spc_r_row.review.as_str()));
    out.insert("part_labels".to_string(), CValue::Arr(parts.iter().map(c_str).collect()));
    out.insert("operator_series".to_string(), CValue::Arr(op_series));
    out.insert("anova_table".to_string(), CValue::Arr(anova_rows));
    out.insert("data_csv".to_string(), c_str(csv_text));
    out.insert("summary_csv".to_string(), c_str(summary_csv));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 2. workbench.msa_linearity (Gage Bias & Linearity Regression + 95% CI)
// ============================================================================

struct LinearityPreset {
    title: &'static str,
    process_var_mm: f64,
    refs: [f64; 5],
    intercept_mm: f64,
    slope: f64,
    noise_mm: f64,
    seed: u64,
}

fn linearity_preset(name: &str) -> Result<LinearityPreset, LabError> {
    match name {
        "linear_grade0_cmm" => Ok(LinearityPreset {
            title: "Grade 0 Gauge Block Verification (Low Bias & Linear Scale)",
            process_var_mm: 0.060,
            refs: [10.0, 25.0, 50.0, 75.0, 100.0],
            intercept_mm: 0.00005,
            slope: 0.000_000_5,
            noise_mm: 0.0009,
            seed: 411,
        }),
        "slope_drift_scale" => Ok(LinearityPreset {
            title: "Scale Factor Drift Study (Significant Linearity Slope)",
            process_var_mm: 0.060,
            refs: [10.0, 25.0, 50.0, 75.0, 100.0],
            intercept_mm: -0.0018,
            slope: 0.000_095,
            noise_mm: 0.0011,
            seed: 522,
        }),
        "offset_bias_micrometer" => Ok(LinearityPreset {
            title: "Constant Zero-Offset Micrometer Study (Significant Bias)",
            process_var_mm: 0.050,
            refs: [5.0, 15.0, 25.0, 35.0, 50.0],
            intercept_mm: 0.0048,
            slope: 0.000_006,
            noise_mm: 0.0008,
            seed: 633,
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown msa_linearity preset `{other}` (use linear_grade0_cmm, slope_drift_scale, or offset_bias_micrometer)"),
        )),
    }
}

fn generate_linearity_csv(p: &LinearityPreset) -> String {
    let mut csv = String::from("ref_mm,measured_mm\n");
    for (ri, &ref_v) in p.refs.iter().enumerate() {
        for ti in 0..6usize {
            let bias = p.intercept_mm + p.slope * ref_v + p.noise_mm * synth_unit(p.seed, ri, ti, 1);
            let _ = writeln!(csv, "{ref_v:.3},{:.5}", ref_v + bias);
        }
    }
    csv
}

/// Evaluates gage bias and linearity across reference gauge blocks via OLS regression,
/// using `fid-kunc::dist::coverage_factor` for exact D0 Student-t 95% confidence bands.
pub fn msa_linearity(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset_name = opt_str(params, "preset")?.unwrap_or("linear_grade0_cmm");
    let pdef = linearity_preset(preset_name)?;
    let proc_var_mm = opt_f64(params, "process_var_mm")?.unwrap_or(pdef.process_var_mm);
    if !(1e-4..=1000.0).contains(&proc_var_mm) {
        return Err(LabError::new("param_out_of_range", "process_var_mm must be in [0.0001, 1000]"));
    }

    let custom_csv = opt_str(params, "data_csv")?;
    let is_custom = custom_csv.is_some();
    let csv_text: String = match custom_csv {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "data_csv must not be empty"));
            }
            if raw.len() > MAX_CSV_BYTES {
                return Err(LabError::new("oversized_input", "data_csv exceeds 32 KiB limit"));
            }
            raw.to_string()
        }
        None => generate_linearity_csv(&pdef),
    };

    let mut pairs: Vec<(f64, f64)> = Vec::new();
    let mut first_record = true;
    for (line_no, raw_line) in csv_text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 2 {
            return Err(LabError::new("parse_error", format!("line {} needs ref_mm,measured_mm", line_no + 1)));
        }
        match (cols[0].parse::<f64>(), cols[1].parse::<f64>()) {
            (Ok(rv), Ok(mv)) if rv.is_finite() && mv.is_finite() => {
                first_record = false;
                let rv = check_dim_mm(rv, "ref_mm")?;
                let mv = check_dim_mm(mv, "measured_mm")?;
                let bias = mv - rv;
                if !bias.is_finite() {
                    return Err(LabError::new("param_out_of_range", "non-finite bias"));
                }
                pairs.push((rv, bias));
                if pairs.len() > MAX_LIN_POINTS {
                    return Err(LabError::new(
                        "oversized_input",
                        format!("at most {MAX_LIN_POINTS} readings supported"),
                    ));
                }
            }
            _ if first_record => {
                first_record = false;
                continue;
            }
            _ => return Err(LabError::new("parse_error", format!("invalid numeric row at line {}", line_no + 1))),
        }
    }
    if pairs.len() < 6 {
        return Err(LabError::new(
            "invalid_param",
            "linearity study needs at least 6 measurements across >= 3 references",
        ));
    }

    // Group by reference value (keyed in nanometers i64; safe because |rv| <= 1e6 -> |rv * 1e6| <= 1e12 << i64::MAX)
    let mut by_ref: BTreeMap<i64, (f64, Vec<f64>)> = BTreeMap::new();
    for &(rv, bias) in &pairs {
        let key = (rv * 1e6).round() as i64;
        by_ref.entry(key).or_insert_with(|| (rv, Vec::new())).1.push(bias);
    }
    if by_ref.len() < 3 {
        return Err(LabError::new("invalid_param", "linearity study requires at least 3 distinct reference values"));
    }

    let n = pairs.len();
    let nf = n as f64;
    let x_bar = pairs.iter().map(|(x, _)| *x).sum::<f64>() / nf;
    let y_bar = pairs.iter().map(|(_, y)| *y).sum::<f64>() / nf;

    let mut s_xx = 0.0;
    let mut s_xy = 0.0;
    let mut s_yy = 0.0;
    for &(x, y) in &pairs {
        let dx = x - x_bar;
        let dy = y - y_bar;
        s_xx += dx * dx;
        s_xy += dx * dy;
        s_yy += dy * dy;
    }
    if s_xx <= 1e-18 {
        return Err(LabError::new("degenerate_input", "reference values have zero spread"));
    }
    let slope = s_xy / s_xx;
    let intercept = y_bar - slope * x_bar;

    let mut sse = 0.0;
    for &(x, y) in &pairs {
        let err = y - (intercept + slope * x);
        sse += err * err;
    }
    let df = n - 2;
    let s_e = d0_sqrt(sse / (df as f64))?;
    let t_crit = coverage_factor(0.95, Some(df as f64)).map_err(|e| LabError::new("num_error", e.to_string()))?;

    // Scale-aware residual noise floor prevents 1-ULP IEEE-754 noise on noiseless datasets
    // from inverting slope/intercept significance in either direction.
    let resid_eps = 1e-12 * (1.0 + y_bar.abs() + x_bar.abs());
    let slope_eps = 1e-12 * (1.0 + y_bar.abs() / d0_max(d0_sqrt(s_xx / nf)?, 1.0)?);
    let r_sq = if s_yy <= resid_eps * resid_eps { 0.0 } else { d0_clamp(1.0 - sse / s_yy, 0.0, 1.0)? };

    let (t_slope, t_intercept, slope_significant, intercept_significant) = if s_e <= resid_eps {
        let s_sig = slope.abs() > slope_eps;
        let i_sig = intercept.abs() > resid_eps;
        (if s_sig { 1e9 } else { 0.0 }, if i_sig { 1e9 } else { 0.0 }, s_sig, i_sig)
    } else {
        let se_slope = s_e / d0_sqrt(s_xx)?;
        let se_intercept = s_e * d0_sqrt(1.0 / nf + (x_bar * x_bar) / s_xx)?;
        let ts = if se_slope > 1e-18 { slope.abs() / se_slope } else { 0.0 };
        let ti = if se_intercept > 1e-18 { intercept.abs() / se_intercept } else { 0.0 };
        (ts, ti, ts > t_crit, ti > t_crit)
    };

    let mut ref_rows = Vec::with_capacity(by_ref.len());
    let mut all_zero_in_ci = true;
    for (rv, biases) in by_ref.values() {
        let m = biases.len();
        let mean_b = biases.iter().sum::<f64>() / (m as f64);
        let var_b = if m > 1 {
            biases.iter().map(|b| (b - mean_b) * (b - mean_b)).sum::<f64>() / ((m - 1) as f64)
        } else {
            0.0
        };
        let rep_s = d0_sqrt(var_b)?;
        let fit_b = intercept + slope * rv;
        let half_ci = if s_e <= resid_eps {
            0.0
        } else {
            t_crit * s_e * d0_sqrt(1.0 / nf + ((rv - x_bar) * (rv - x_bar)) / s_xx)?
        };
        let ci_lo = fit_b - half_ci;
        let ci_hi = fit_b + half_ci;
        let zero_in = if s_e <= resid_eps { fit_b.abs() <= resid_eps } else { ci_lo <= 0.0 && 0.0 <= ci_hi };
        if !zero_in {
            all_zero_in_ci = false;
        }
        let mut o = BTreeMap::new();
        o.insert("ref_mm".to_string(), c_f64(*rv)?);
        o.insert("count".to_string(), c_usize(m)?);
        o.insert("mean_bias_um".to_string(), c_f64(mean_b * 1e3)?);
        o.insert("repeatability_um".to_string(), c_f64(rep_s * 1e3)?);
        o.insert("fit_bias_um".to_string(), c_f64(fit_b * 1e3)?);
        o.insert("ci95_low_um".to_string(), c_f64(ci_lo * 1e3)?);
        o.insert("ci95_high_um".to_string(), c_f64(ci_hi * 1e3)?);
        o.insert("zero_in_ci95".to_string(), c_bool(zero_in));
        ref_rows.push(CValue::Obj(o));
    }

    let pct_linearity = slope.abs() * 100.0;
    let pct_bias = (y_bar.abs() / proc_var_mm) * 100.0;
    let verdict = if !slope_significant && all_zero_in_ci {
        "ACCEPTABLE"
    } else if slope_significant {
        "LINEARITY_DRIFT"
    } else {
        "BIAS_SIGNIFICANT"
    };

    let mut pt_rows = Vec::with_capacity(pairs.len());
    for &(rv, bias) in &pairs {
        let mut o = BTreeMap::new();
        o.insert("ref_mm".to_string(), c_f64(rv)?);
        o.insert("bias_um".to_string(), c_f64(bias * 1e3)?);
        pt_rows.push(CValue::Obj(o));
    }

    let title = if is_custom {
        format!("Custom Bias & Linearity Study ({} References, {n} Readings)", by_ref.len())
    } else {
        pdef.title.to_string()
    };

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("preset".to_string(), c_str(if is_custom { "custom" } else { preset_name }));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("n_points".to_string(), c_usize(n)?);
    out.insert("n_references".to_string(), c_usize(by_ref.len())?);
    out.insert("df".to_string(), c_usize(df)?);
    out.insert("t_crit_95".to_string(), c_f64(t_crit)?);
    out.insert("mean_bias_um".to_string(), c_f64(y_bar * 1e3)?);
    out.insert("slope_um_per_mm".to_string(), c_f64(slope * 1e3)?);
    out.insert("intercept_um".to_string(), c_f64(intercept * 1e3)?);
    out.insert("r_squared".to_string(), c_f64(r_sq)?);
    out.insert("se_residual_um".to_string(), c_f64(s_e * 1e3)?);
    out.insert("t_slope".to_string(), c_f64(t_slope)?);
    out.insert("t_intercept".to_string(), c_f64(t_intercept)?);
    out.insert("slope_significant".to_string(), c_bool(slope_significant));
    out.insert("intercept_significant".to_string(), c_bool(intercept_significant));
    out.insert("zero_inside_ci95_all".to_string(), c_bool(all_zero_in_ci));
    out.insert("pct_linearity".to_string(), c_f64(pct_linearity)?);
    out.insert("pct_bias".to_string(), c_f64(pct_bias)?);
    out.insert("process_var_mm".to_string(), c_f64(proc_var_mm)?);
    out.insert("references".to_string(), CValue::Arr(ref_rows));
    out.insert("points".to_string(), CValue::Arr(pt_rows));
    out.insert("data_csv".to_string(), c_str(csv_text));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 3. workbench.thermal_comp (ISO 1 Differential Thermal Expansion via fid-kunc)
// ============================================================================

struct MaterialSpec {
    id: &'static str,
    label: &'static str,
    alpha_ppm: f64,
    u_alpha_ppm: f64,
}

const MATERIALS: &[MaterialSpec] = &[
    MaterialSpec { id: "steel_11_5", label: "Carbon / Tool Steel (11.5 ppm/C)", alpha_ppm: 11.5, u_alpha_ppm: 0.6 },
    MaterialSpec { id: "aluminum_6061", label: "Aluminum 6061-T6 (23.6 ppm/C)", alpha_ppm: 23.6, u_alpha_ppm: 1.0 },
    MaterialSpec { id: "titanium_6al4v", label: "Titanium Ti-6Al-4V (8.6 ppm/C)", alpha_ppm: 8.6, u_alpha_ppm: 0.5 },
    MaterialSpec { id: "cast_iron", label: "Gray Cast Iron (10.8 ppm/C)", alpha_ppm: 10.8, u_alpha_ppm: 0.6 },
    MaterialSpec { id: "brass_360", label: "Free-Machining Brass (19.0 ppm/C)", alpha_ppm: 19.0, u_alpha_ppm: 1.0 },
    MaterialSpec { id: "invar_36", label: "Invar 36 Low-CTE Alloy (1.2 ppm/C)", alpha_ppm: 1.2, u_alpha_ppm: 0.2 },
    MaterialSpec { id: "ceramic_al2o3", label: "Alumina Ceramic Scale (7.8 ppm/C)", alpha_ppm: 7.8, u_alpha_ppm: 0.4 },
    MaterialSpec {
        id: "zerodur",
        label: "Zerodur Glass-Ceramic Scale (0.05 ppm/C)",
        alpha_ppm: 0.05,
        u_alpha_ppm: 0.05,
    },
    MaterialSpec { id: "pom_delrin", label: "Acetal Polymer POM (110.0 ppm/C)", alpha_ppm: 110.0, u_alpha_ppm: 6.0 },
];

fn lookup_material(id: &str) -> Result<&'static MaterialSpec, LabError> {
    MATERIALS
        .iter()
        .find(|m| m.id == id)
        .ok_or_else(|| LabError::new("invalid_param", format!("unknown material `{id}`")))
}

/// Evaluates ISO 1 (20 C) differential thermal expansion error, exact `fid-kunc::contrib::thermal`
/// partial derivatives, expanded compensation uncertainty U (k=2), and a 16..28 C temperature sweep.
pub fn thermal_comp(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let part_mat_id = opt_str(params, "part_material")?.unwrap_or("aluminum_6061");
    let scale_mat_id = opt_str(params, "scale_material")?.unwrap_or("zerodur");
    let part_mat = lookup_material(part_mat_id)?;
    let scale_mat = lookup_material(scale_mat_id)?;

    let length_mm = opt_f64(params, "length_mm")?.unwrap_or(250.0);
    let t_part_c = opt_f64(params, "t_part_c")?.unwrap_or(24.0);
    let t_scale_c = opt_f64(params, "t_scale_c")?.unwrap_or(22.0);
    let alpha_part_ppm = opt_f64(params, "alpha_part_ppm")?.unwrap_or(part_mat.alpha_ppm);
    let alpha_scale_ppm = opt_f64(params, "alpha_scale_ppm")?.unwrap_or(scale_mat.alpha_ppm);
    let u_t_part_c = opt_f64(params, "u_t_part_c")?.unwrap_or(0.30);
    let u_t_scale_c = opt_f64(params, "u_t_scale_c")?.unwrap_or(0.20);
    let u_alpha_part_ppm = opt_f64(params, "u_alpha_part_ppm")?.unwrap_or(part_mat.u_alpha_ppm);
    let u_alpha_scale_ppm = opt_f64(params, "u_alpha_scale_ppm")?.unwrap_or(scale_mat.u_alpha_ppm);
    let tol_mm = opt_f64(params, "tolerance_mm")?.unwrap_or(0.050);

    if !(1.0..=20_000.0).contains(&length_mm) {
        return Err(LabError::new("param_out_of_range", "length_mm must be in [1, 20000]"));
    }
    if !(-40.0..=100.0).contains(&t_part_c) || !(-40.0..=100.0).contains(&t_scale_c) {
        return Err(LabError::new("param_out_of_range", "temperatures must be in [-40, 100] C"));
    }
    if !(0.0..=300.0).contains(&alpha_part_ppm) || !(0.0..=300.0).contains(&alpha_scale_ppm) {
        return Err(LabError::new("param_out_of_range", "CTE values must be in [0, 300] ppm/C"));
    }
    if !(0.0..=10.0).contains(&u_t_part_c) || !(0.0..=10.0).contains(&u_t_scale_c) {
        return Err(LabError::new("param_out_of_range", "temperature uncertainties must be in [0, 10] C"));
    }
    if !(0.0..=50.0).contains(&u_alpha_part_ppm) || !(0.0..=50.0).contains(&u_alpha_scale_ppm) {
        return Err(LabError::new("param_out_of_range", "CTE uncertainties must be in [0, 50] ppm/C"));
    }
    if !(0.001..=500.0).contains(&tol_mm) {
        return Err(LabError::new("param_out_of_range", "tolerance_mm must be in [0.001, 500]"));
    }

    let l_m = length_mm * 1e-3;
    let th = Thermal {
        length: l_m,
        part: ThermalBody { alpha: alpha_part_ppm * 1e-6, t: ISO1_REF_KELVIN + (t_part_c - 20.0) },
        scale: Some(ThermalBody { alpha: alpha_scale_ppm * 1e-6, t: ISO1_REF_KELVIN + (t_scale_c - 20.0) }),
    };

    let dev_m = length_deviation(&th).map_err(|e| LabError::new("thermal_error", e.to_string()))?;
    let partials = length_partials(&th).map_err(|e| LabError::new("thermal_error", e.to_string()))?;
    let sp = partials.scale.ok_or_else(|| LabError::new("thermal_error", "missing scale partials"))?;

    let c_part_t_m = (partials.part.t * u_t_part_c).abs();
    let c_part_a_m = (partials.part.alpha * (u_alpha_part_ppm * 1e-6)).abs();
    let c_scale_t_m = (sp.t * u_t_scale_c).abs();
    let c_scale_a_m = (sp.alpha * (u_alpha_scale_ppm * 1e-6)).abs();

    let uc_m = d0_sqrt(
        c_part_t_m * c_part_t_m + c_part_a_m * c_part_a_m + c_scale_t_m * c_scale_t_m + c_scale_a_m * c_scale_a_m,
    )?;
    let u95_m = 2.0 * uc_m;

    let dev_um = dev_m * 1e6;
    let uc_um = uc_m * 1e6;
    let u95_um = u95_m * 1e6;
    let tol_um = tol_mm * 1e3;
    let uncomp_tol_pct = (dev_um.abs() / tol_um) * 100.0;
    let comp_u95_tol_pct = ((2.0 * u95_um) / tol_um) * 100.0;

    let verdict = if uncomp_tol_pct <= 10.0 && comp_u95_tol_pct <= 20.0 {
        "LOW_THERMAL_RISK"
    } else if comp_u95_tol_pct <= 25.0 {
        "COMPENSATION_REQUIRED"
    } else {
        "SOAK_OR_LAB_REQUIRED"
    };

    let dt_offset = t_part_c - t_scale_c;
    let mut sweep = Vec::with_capacity(25);
    for step in 0..=24usize {
        let ts_c = 16.0 + (step as f64) * 0.5;
        let tp_c = ts_c + dt_offset;
        let th_s = Thermal {
            length: l_m,
            part: ThermalBody { alpha: alpha_part_ppm * 1e-6, t: ISO1_REF_KELVIN + (tp_c - 20.0) },
            scale: Some(ThermalBody { alpha: alpha_scale_ppm * 1e-6, t: ISO1_REF_KELVIN + (ts_c - 20.0) }),
        };
        let d_s = length_deviation(&th_s).map_err(|e| LabError::new("thermal_error", e.to_string()))?;
        let p_s = length_partials(&th_s).map_err(|e| LabError::new("thermal_error", e.to_string()))?;
        let sp_s = p_s.scale.ok_or_else(|| LabError::new("thermal_error", "missing scale partials"))?;
        let a1 = p_s.part.t * u_t_part_c;
        let a2 = p_s.part.alpha * u_alpha_part_ppm * 1e-6;
        let a3 = sp_s.t * u_t_scale_c;
        let a4 = sp_s.alpha * u_alpha_scale_ppm * 1e-6;
        let u_s = 2.0 * d0_sqrt(a1 * a1 + a2 * a2 + a3 * a3 + a4 * a4)?;
        let mut row = BTreeMap::new();
        row.insert("t_part_c".to_string(), c_f64(tp_c)?);
        row.insert("t_scale_c".to_string(), c_f64(ts_c)?);
        row.insert("error_um".to_string(), c_f64(d_s * 1e6)?);
        row.insert("u95_um".to_string(), c_f64(u_s * 1e6)?);
        sweep.push(CValue::Obj(row));
    }

    let mut mats_arr = Vec::with_capacity(MATERIALS.len());
    for m in MATERIALS {
        let mut o = BTreeMap::new();
        o.insert("id".to_string(), c_str(m.id));
        o.insert("label".to_string(), c_str(m.label));
        o.insert("alpha_ppm".to_string(), c_f64(m.alpha_ppm)?);
        o.insert("u_alpha_ppm".to_string(), c_f64(m.u_alpha_ppm)?);
        mats_arr.push(CValue::Obj(o));
    }

    let mut out = BTreeMap::new();
    out.insert("part_material".to_string(), c_str(part_mat.id));
    out.insert("part_label".to_string(), c_str(part_mat.label));
    out.insert("scale_material".to_string(), c_str(scale_mat.id));
    out.insert("scale_label".to_string(), c_str(scale_mat.label));
    out.insert("length_mm".to_string(), c_f64(length_mm)?);
    out.insert("t_part_c".to_string(), c_f64(t_part_c)?);
    out.insert("t_scale_c".to_string(), c_f64(t_scale_c)?);
    out.insert("alpha_part_ppm".to_string(), c_f64(alpha_part_ppm)?);
    out.insert("alpha_scale_ppm".to_string(), c_f64(alpha_scale_ppm)?);
    out.insert("tolerance_mm".to_string(), c_f64(tol_mm)?);
    out.insert("differential_error_um".to_string(), c_f64(dev_um)?);
    out.insert("compensated_length_mm".to_string(), c_f64(length_mm - dev_m * 1e3)?);
    out.insert("uc_um".to_string(), c_f64(uc_um)?);
    out.insert("u95_um".to_string(), c_f64(u95_um)?);
    out.insert("contrib_part_temp_um".to_string(), c_f64(c_part_t_m * 1e6)?);
    out.insert("contrib_part_cte_um".to_string(), c_f64(c_part_a_m * 1e6)?);
    out.insert("contrib_scale_temp_um".to_string(), c_f64(c_scale_t_m * 1e6)?);
    out.insert("contrib_scale_cte_um".to_string(), c_f64(c_scale_a_m * 1e6)?);
    out.insert("uncompensated_tol_pct".to_string(), c_f64(uncomp_tol_pct)?);
    out.insert("compensated_u95_tol_pct".to_string(), c_f64(comp_u95_tol_pct)?);
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("sweep".to_string(), CValue::Arr(sweep));
    out.insert("materials".to_string(), CValue::Arr(mats_arr));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 4. workbench.cmm_mpe (ISO 10360-2 E0,MPE Verification via fid-kdec)
// ============================================================================

const CMM_ORIENTATIONS: [&str; 7] =
    ["X-Axis", "Y-Axis", "Z-Axis", "Diag +X+Y+Z", "Diag -X+Y+Z", "Diag +X-Y+Z", "Diag +X+Y-Z"];
const CMM_LENGTHS_MM: [f64; 5] = [50.0, 150.0, 300.0, 450.0, 600.0];

struct CmmPreset {
    title: &'static str,
    mpe_a_um: f64,
    mpe_k_mm_per_um: f64,
    u_cal_um: f64,
    rule: &'static str,
    diag_scale_err_ppm: f64,
    base_noise_um: f64,
    seed: u64,
}

fn cmm_preset(name: &str) -> Result<CmmPreset, LabError> {
    match name {
        "bridge_cmm_pass" => Ok(CmmPreset {
            title: "Precision Bridge CMM (E0,MPE = 1.8 + L/350 um — All 7 Orientations Pass)",
            mpe_a_um: 1.8,
            mpe_k_mm_per_um: 350.0,
            u_cal_um: 0.35,
            rule: "iso_guard_band",
            diag_scale_err_ppm: 1.2,
            base_noise_um: 0.65,
            seed: 701,
        }),
        "bridge_cmm_diagonal_fail" => Ok(CmmPreset {
            title: "Out-of-Square Bridge CMM (Space Diagonal Exceeds E0,MPE)",
            mpe_a_um: 1.8,
            mpe_k_mm_per_um: 350.0,
            u_cal_um: 0.35,
            rule: "iso_guard_band",
            diag_scale_err_ppm: 8.2,
            base_noise_um: 0.70,
            seed: 702,
        }),
        "shopfloor_cmm_guardband" => Ok(CmmPreset {
            title: "Shop-Floor CMM (Inside MPE, Indeterminate Under ISO 14253-1 Guard Band)",
            mpe_a_um: 2.5,
            mpe_k_mm_per_um: 250.0,
            u_cal_um: 0.85,
            rule: "iso_guard_band",
            diag_scale_err_ppm: 7.4,
            base_noise_um: 0.35,
            seed: 703,
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown cmm_mpe preset `{other}` (use bridge_cmm_pass, bridge_cmm_diagonal_fail, or shopfloor_cmm_guardband)"),
        )),
    }
}

/// Evaluates an ISO 10360-2 style 35-measurement `E0,MPE = A + L/K` verification (7 spatial
/// orientations x 5 calibrated lengths) with real `fid-kdec` acceptance zones.
pub fn cmm_mpe(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset_name = opt_str(params, "preset")?.unwrap_or("bridge_cmm_pass");
    let pdef = cmm_preset(preset_name)?;
    let mpe_a = opt_f64(params, "mpe_a_um")?.unwrap_or(pdef.mpe_a_um);
    let mpe_k = opt_f64(params, "mpe_k")?.unwrap_or(pdef.mpe_k_mm_per_um);
    let u_cal = opt_f64(params, "u_cal_um")?.unwrap_or(pdef.u_cal_um);
    let rule_name = opt_str(params, "rule")?.unwrap_or(pdef.rule);

    if !(0.1..=50.0).contains(&mpe_a) {
        return Err(LabError::new("param_out_of_range", "mpe_a_um must be in [0.1, 50]"));
    }
    if !(20.0..=5000.0).contains(&mpe_k) {
        return Err(LabError::new("param_out_of_range", "mpe_k must be in [20, 5000] mm/um"));
    }
    if !(0.02..=15.0).contains(&u_cal) {
        return Err(LabError::new("param_out_of_range", "u_cal_um must be in [0.02, 15]"));
    }

    let rule_ref_str = match rule_name {
        "simple_acceptance" => "dr:simple-acceptance@1",
        "iso_guard_band" => "dr:guard-band(r=1)@1",
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown decision rule `{other}` (use simple_acceptance or iso_guard_band)"),
            ));
        }
    };
    let catalog = Catalog::builtin().map_err(|e| LabError::new("catalog_error", e.to_string()))?;
    let rref = RuleRef::parse(rule_ref_str).map_err(|e| LabError::new("rule_error", e.to_string()))?;
    let rule = catalog.resolve(&rref).map_err(|e| LabError::new("rule_error", e.to_string()))?;

    let mut rows = Vec::with_capacity(35);
    let mut csv = String::from("orientation,length_mm,error_um,e0_mpe_um,guard_limit_um,status\n");
    let mut conforms_n = 0usize;
    let mut indet_n = 0usize;
    let mut fail_n = 0usize;
    let mut max_ratio = 0.0f64;
    let mut worst_orient = "";
    let mut worst_err = 0.0f64;

    for (oi, &orient) in CMM_ORIENTATIONS.iter().enumerate() {
        let is_diag = oi >= 3;
        for (li, &len_mm) in CMM_LENGTHS_MM.iter().enumerate() {
            let mpe_um = mpe_a + len_mm / mpe_k;
            let slope_ppm = if is_diag {
                if oi == 3 {
                    pdef.diag_scale_err_ppm
                } else {
                    pdef.diag_scale_err_ppm * 0.55
                }
            } else {
                0.7
            };
            let err_um = (len_mm * slope_ppm * 1e-3) + pdef.base_noise_um * synth_unit(pdef.seed, oi, li, 2);

            let tol_f = ToleranceF64::new(Some(-mpe_um * 1e-6), Some(mpe_um * 1e-6))
                .map_err(|e| LabError::new("risk_error", e.to_string()))?;
            let u_std_m = (u_cal * 0.5) * 1e-6;
            let u95_m = u_cal * 1e-6;
            let zone = acceptance_zone_for_rule(tol_f, &rule, u_std_m, Some(u95_m))
                .map_err(|e| LabError::new("risk_error", e.to_string()))?;

            let zone_empty = zone.is_empty();
            let acc_hi_um = if zone_empty { 0.0 } else { d0_max(zone.upper.unwrap_or(mpe_um * 1e-6) * 1e6, 0.0)? };
            let rej_hi_um = d0_max(mpe_um + if rule_name == "iso_guard_band" { u_cal } else { 0.0 }, acc_hi_um)?;

            let status = if !zone_empty && err_um.abs() <= acc_hi_um {
                conforms_n += 1;
                "CONFORMS"
            } else if err_um.abs() > rej_hi_um || (rule_name == "simple_acceptance" && err_um.abs() > mpe_um) {
                fail_n += 1;
                "NONCONFORMS"
            } else {
                indet_n += 1;
                "INDETERMINATE"
            };

            let ratio = err_um.abs() / mpe_um;
            if worst_orient.is_empty() || ratio > max_ratio {
                max_ratio = ratio;
                worst_orient = orient;
                worst_err = err_um;
            }

            let _ = writeln!(csv, "{orient},{len_mm:.1},{err_um:.3},{mpe_um:.3},{acc_hi_um:.3},{status}");
            let mut m = BTreeMap::new();
            m.insert("orientation".to_string(), c_str(orient));
            m.insert("is_diagonal".to_string(), c_bool(is_diag));
            m.insert("length_mm".to_string(), c_f64(len_mm)?);
            m.insert("error_um".to_string(), c_f64(err_um)?);
            m.insert("e0_mpe_um".to_string(), c_f64(mpe_um)?);
            m.insert("guard_limit_um".to_string(), c_f64(acc_hi_um)?);
            m.insert("acceptance_zone_empty".to_string(), c_bool(zone_empty));
            m.insert("mpe_ratio_pct".to_string(), c_f64(ratio * 100.0)?);
            m.insert("status".to_string(), c_str(status));
            rows.push(CValue::Obj(m));
        }
    }

    let verdict = if fail_n > 0 {
        "NONCONFORMS"
    } else if indet_n > 0 {
        "INDETERMINATE"
    } else {
        "CONFORMS"
    };

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(pdef.title));
    out.insert("preset".to_string(), c_str(preset_name));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("rule".to_string(), c_str(rule_name));
    out.insert("rule_ref".to_string(), c_str(rule_ref_str));
    out.insert("mpe_a_um".to_string(), c_f64(mpe_a)?);
    out.insert("mpe_k".to_string(), c_f64(mpe_k)?);
    out.insert("u_cal_um".to_string(), c_f64(u_cal)?);
    out.insert("total_points".to_string(), c_usize(rows.len())?);
    out.insert("conforms_count".to_string(), c_usize(conforms_n)?);
    out.insert("indeterminate_count".to_string(), c_usize(indet_n)?);
    out.insert("nonconforms_count".to_string(), c_usize(fail_n)?);
    out.insert("max_mpe_ratio_pct".to_string(), c_f64(max_ratio * 100.0)?);
    out.insert("worst_orientation".to_string(), c_str(worst_orient));
    out.insert("worst_error_um".to_string(), c_f64(worst_err)?);
    out.insert("measurements".to_string(), CValue::Arr(rows));
    out.insert("csv".to_string(), c_str(csv));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 5. workbench.tol_stackup (1D Stack-Up: Worst-Case vs RSS vs Philox MCM)
// ============================================================================

struct StackComp {
    name: String,
    sign: f64,
    nominal_mm: f64,
    tol_mm: f64,
    dist: String,
}

struct StackPreset {
    title: &'static str,
    lsl_mm: f64,
    usl_mm: f64,
    csv: &'static str,
}

fn stack_preset(name: &str) -> Result<StackPreset, LabError> {
    match name {
        "gearbox_shaft_endplay" => Ok(StackPreset {
            title: "Gearbox Shaft Axial End-Play Loop (5-Part Assembly)",
            lsl_mm: 0.080,
            usl_mm: 0.420,
            csv: "name,sign,nominal_mm,tol_mm,dist\nHousing_Bore_Depth,+1,60.000,0.060,normal\nRetaining_Ring_Groove,-1,2.000,0.025,uniform\nBearing_Inner_Race,-1,18.000,0.030,normal\nSpacer_Sleeve,-1,21.750,0.050,triangular\nGear_Hub_Width,-1,18.000,0.045,normal\n",
        }),
        "bearing_housing_gap" => Ok(StackPreset {
            title: "Tight Bearing Preload Clearance (Worst-Case Fails, RSS/MCM Marginal)",
            lsl_mm: 0.020,
            usl_mm: 0.180,
            csv: "name,sign,nominal_mm,tol_mm,dist\nHousing_Shoulder,+1,42.100,0.045,normal\nShim_Pack,-1,1.500,0.015,uniform\nBearing_A,-1,20.250,0.040,normal\nBearing_B,-1,20.250,0.040,normal\n",
        }),
        "sensor_bracket_stack" => Ok(StackPreset {
            title: "Optical Sensor Air-Gap Stack (Uniform & Triangular Tolerance Mix)",
            lsl_mm: 0.350,
            usl_mm: 0.850,
            csv: "name,sign,nominal_mm,tol_mm,dist\nBase_Datum_Boss,+1,35.600,0.080,normal\nMachined_Standoff,-1,22.000,0.060,triangular\nPCB_Thickness,-1,1.600,0.090,uniform\nSensor_Package_H,-1,11.400,0.070,normal\n",
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown tol_stackup preset `{other}` (use gearbox_shaft_endplay, bearing_housing_gap, or sensor_bracket_stack)"),
        )),
    }
}

/// Evaluates a 1D mechanical tolerance stack-up comparing Worst-Case, RSS, and 5,000-trial
/// deterministic Philox4x32-10 Monte Carlo (`fid-kunc::dist::Distribution::sample` + `fid-stats::histogram`).
pub fn tol_stackup(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset_name = opt_str(params, "preset")?.unwrap_or("gearbox_shaft_endplay");
    let pdef = stack_preset(preset_name)?;
    let lsl_mm = check_dim_mm(opt_f64(params, "gap_lsl_mm")?.unwrap_or(pdef.lsl_mm), "gap_lsl_mm")?;
    let usl_mm = check_dim_mm(opt_f64(params, "gap_usl_mm")?.unwrap_or(pdef.usl_mm), "gap_usl_mm")?;
    let seed = opt_u64(params, "seed")?.unwrap_or(2026);
    if usl_mm <= lsl_mm || (usl_mm - lsl_mm) > 500.0 {
        return Err(LabError::new("invalid_param", "require gap_lsl_mm < gap_usl_mm and span <= 500 mm"));
    }

    let custom_csv = opt_str(params, "components_csv")?;
    let is_custom = custom_csv.is_some();
    let csv_text: String = match custom_csv {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "components_csv must not be empty"));
            }
            if raw.len() > MAX_CSV_BYTES {
                return Err(LabError::new("oversized_input", "components_csv exceeds 32 KiB limit"));
            }
            raw.to_string()
        }
        None => pdef.csv.to_string(),
    };

    let mut comps: Vec<StackComp> = Vec::new();
    let mut first_record = true;
    for (line_no, raw_line) in csv_text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 4 {
            return Err(LabError::new(
                "parse_error",
                format!("line {} needs name,sign,nominal_mm,tol_mm[,dist]", line_no + 1),
            ));
        }
        let (sign, nom, tol) = match (cols[1].parse::<f64>(), cols[2].parse::<f64>(), cols[3].parse::<f64>()) {
            (Ok(s), Ok(n), Ok(t)) if s.is_finite() && n.is_finite() && t.is_finite() => {
                first_record = false;
                (s, check_dim_mm(n, "nominal_mm")?, t)
            }
            _ if first_record => {
                first_record = false;
                continue;
            }
            _ => return Err(LabError::new("parse_error", format!("invalid numbers at line {}", line_no + 1))),
        };
        if (sign - 1.0).abs() > 1e-9 && (sign + 1.0).abs() > 1e-9 {
            return Err(LabError::new("invalid_param", format!("line {} sign must be +1 or -1", line_no + 1)));
        }
        if !(1e-5..=100.0).contains(&tol) {
            return Err(LabError::new(
                "param_out_of_range",
                format!("line {} tol_mm must be in [1e-5, 100]", line_no + 1),
            ));
        }
        let dist_raw = cols.get(4).copied().unwrap_or("normal").to_ascii_lowercase();
        let dist = match dist_raw.as_str() {
            "normal" | "uniform" | "triangular" => dist_raw,
            other => {
                return Err(LabError::new(
                    "invalid_param",
                    format!("line {} unknown distribution `{other}` (use normal, uniform, or triangular)", line_no + 1),
                ));
            }
        };
        let name = cols[0].chars().take(36).collect::<String>();
        if name.is_empty() {
            return Err(LabError::new("invalid_param", format!("line {} has empty component name", line_no + 1)));
        }
        comps.push(StackComp { name, sign, nominal_mm: nom, tol_mm: tol, dist });
        if comps.len() > MAX_STACK_COMPONENTS {
            return Err(LabError::new(
                "oversized_input",
                format!("at most {MAX_STACK_COMPONENTS} stack components supported"),
            ));
        }
    }
    if comps.len() < 2 {
        return Err(LabError::new("invalid_param", "tolerance stack-up needs at least 2 components"));
    }

    let mut nom_gap = 0.0;
    let mut wc_half = 0.0;
    let mut var_sum = 0.0;
    let mut comp_vars = Vec::with_capacity(comps.len());
    for c in &comps {
        nom_gap += c.sign * c.nominal_mm;
        wc_half += c.tol_mm;
        let sigma = match c.dist.as_str() {
            "normal" => c.tol_mm / 3.0,
            "uniform" => c.tol_mm / d0_sqrt(3.0)?,
            "triangular" => c.tol_mm / d0_sqrt(6.0)?,
            _ => c.tol_mm / 3.0,
        };
        let v = sigma * sigma;
        comp_vars.push(v);
        var_sum += v;
    }
    let rss_sigma = d0_sqrt(var_sum)?;
    let rss_3s = 3.0 * rss_sigma;
    let wc_min = nom_gap - wc_half;
    let wc_max = nom_gap + wc_half;
    let rss_min = nom_gap - rss_3s;
    let rss_max = nom_gap + rss_3s;

    let z_lo = (lsl_mm - nom_gap) / rss_sigma;
    let z_hi = (usl_mm - nom_gap) / rss_sigma;
    let p_oos_rss = d0_clamp(normal_cdf(z_lo)? + (1.0 - normal_cdf(z_hi)?), 0.0, 1.0)?;
    let rss_ppm = p_oos_rss * 1_000_000.0;
    let rss_cpk = d0_min(usl_mm - nom_gap, nom_gap - lsl_mm)? / (3.0 * rss_sigma);

    let m_usize = STACK_MCM_TRIALS as usize;
    let mut gaps = vec![nom_gap; m_usize];
    for (ci, c) in comps.iter().enumerate() {
        let dist_obj = match c.dist.as_str() {
            "normal" => Distribution::normal(
                Quantity::new(0.0, UnitCode::Metre),
                Quantity::new((c.tol_mm / 3.0) * 1e-3, UnitCode::Metre),
            ),
            "uniform" => Distribution::rect(
                Quantity::new(-c.tol_mm * 1e-3, UnitCode::Metre),
                Quantity::new(c.tol_mm * 1e-3, UnitCode::Metre),
            ),
            "triangular" => Distribution::tri(
                Quantity::new(-c.tol_mm * 1e-3, UnitCode::Metre),
                Quantity::new(c.tol_mm * 1e-3, UnitCode::Metre),
                Quantity::new(0.0, UnitCode::Metre),
            ),
            _ => Distribution::normal(
                Quantity::new(0.0, UnitCode::Metre),
                Quantity::new((c.tol_mm / 3.0) * 1e-3, UnitCode::Metre),
            ),
        }
        .map_err(|e| LabError::new("dist_error", e.to_string()))?;

        let stream = u64::try_from(ci + 1).unwrap_or(1);
        let draws_m = dist_obj
            .sample(seed, stream, 0..STACK_MCM_TRIALS)
            .map_err(|e| LabError::new("sample_error", e.to_string()))?;
        for (i, &dm) in draws_m.iter().enumerate() {
            gaps[i] += c.sign * (dm * 1e3);
        }
    }

    let mcm = mcm_summarize(&gaps, 0.9973, nom_gap).map_err(|e| LabError::new("mcm_error", e.to_string()))?;
    let mut mc_oos = 0u64;
    let mut mc_min = gaps[0];
    let mut mc_max = gaps[0];
    for &g in &gaps {
        if g < lsl_mm || g > usl_mm {
            mc_oos += 1;
        }
        mc_min = d0_min(mc_min, g)?;
        mc_max = d0_max(mc_max, g)?;
    }
    let mcm_ppm = (mc_oos as f64) / (STACK_MCM_TRIALS as f64) * 1_000_000.0;

    let hist =
        histogram(&gaps, &BinRule::FixedCount { k: 24 }).map_err(|e| LabError::new("hist_error", e.to_string()))?;
    let mut h_obj = BTreeMap::new();
    h_obj.insert(
        "edges_mm".to_string(),
        CValue::Arr(hist.edges.iter().map(|&v| c_f64(v)).collect::<Result<Vec<_>, _>>()?),
    );
    h_obj.insert(
        "counts".to_string(),
        CValue::Arr(hist.counts.iter().map(|&c| c_u64(c)).collect::<Result<Vec<_>, _>>()?),
    );

    let mut comp_rows = Vec::with_capacity(comps.len());
    for (ci, c) in comps.iter().enumerate() {
        let share_pct = if var_sum > 1e-18 { 100.0 * comp_vars[ci] / var_sum } else { 0.0 };
        let mut o = BTreeMap::new();
        o.insert("name".to_string(), c_str(&c.name));
        o.insert("sign".to_string(), c_f64(c.sign)?);
        o.insert("nominal_mm".to_string(), c_f64(c.nominal_mm)?);
        o.insert("tol_mm".to_string(), c_f64(c.tol_mm)?);
        o.insert("dist".to_string(), c_str(&c.dist));
        o.insert("variance_share_pct".to_string(), c_f64(share_pct)?);
        comp_rows.push(CValue::Obj(o));
    }

    let wc_pass = wc_min >= lsl_mm && wc_max <= usl_mm;
    let rss_pass = rss_min >= lsl_mm && rss_max <= usl_mm;
    let mcm_pass = mcm.shortest.low >= lsl_mm && mcm.shortest.high <= usl_mm;
    let verdict = if wc_pass {
        "WORST_CASE_PASS"
    } else if rss_pass && mcm_pass {
        "STATISTICAL_PASS"
    } else {
        "OUT_OF_SPEC_RISK"
    };

    let title = if is_custom {
        format!("Custom 1D Tolerance Stack-Up ({} Components)", comps.len())
    } else {
        pdef.title.to_string()
    };

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("preset".to_string(), c_str(if is_custom { "custom" } else { preset_name }));
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("seed".to_string(), c_u64(seed)?);
    out.insert("trials".to_string(), c_u64(STACK_MCM_TRIALS)?);
    out.insert("gap_lsl_mm".to_string(), c_f64(lsl_mm)?);
    out.insert("gap_usl_mm".to_string(), c_f64(usl_mm)?);
    out.insert("nominal_gap_mm".to_string(), c_f64(nom_gap)?);
    out.insert("wc_half_tol_mm".to_string(), c_f64(wc_half)?);
    out.insert("wc_min_mm".to_string(), c_f64(wc_min)?);
    out.insert("wc_max_mm".to_string(), c_f64(wc_max)?);
    out.insert("wc_pass".to_string(), c_bool(wc_pass));
    out.insert("rss_sigma_mm".to_string(), c_f64(rss_sigma)?);
    out.insert("rss_3s_mm".to_string(), c_f64(rss_3s)?);
    out.insert("rss_min_mm".to_string(), c_f64(rss_min)?);
    out.insert("rss_max_mm".to_string(), c_f64(rss_max)?);
    out.insert("rss_pass".to_string(), c_bool(rss_pass));
    out.insert("rss_cpk".to_string(), c_f64(rss_cpk)?);
    out.insert("rss_ppm".to_string(), c_f64(rss_ppm)?);
    out.insert("mcm_mean_mm".to_string(), c_f64(mcm.mean)?);
    out.insert("mcm_sigma_mm".to_string(), c_f64(mcm.u)?);
    out.insert("mcm_low_9973_mm".to_string(), c_f64(mcm.shortest.low)?);
    out.insert("mcm_high_9973_mm".to_string(), c_f64(mcm.shortest.high)?);
    out.insert("mcm_min_mm".to_string(), c_f64(mc_min)?);
    out.insert("mcm_max_mm".to_string(), c_f64(mc_max)?);
    out.insert("mcm_oos_count".to_string(), c_u64(mc_oos)?);
    out.insert("mcm_ppm".to_string(), c_f64(mcm_ppm)?);
    out.insert("mcm_pass".to_string(), c_bool(mcm_pass));
    out.insert("components".to_string(), CValue::Arr(comp_rows));
    out.insert("histogram".to_string(), CValue::Obj(h_obj));
    out.insert("components_csv".to_string(), c_str(csv_text));
    Ok(CValue::Obj(out))
}
