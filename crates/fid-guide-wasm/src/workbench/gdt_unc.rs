//! Wave 3 GD&T Standards, MMC/LMC Patterns, GUM+MCM Uncertainty, and ISO 14253-1 Risk ops:
//! - `workbench.dmt_compare`: ASME Y14.5-2018 vs ISO 1101 / ISO 8015 Dialect Mapping Table (`fid-gps::dmt`)
//! - `workbench.gdt_fcf`: Feature Control Frame + MMC/LMC Bonus, Virtual Condition & Datum Shift (`fid-gps`)
//! - `workbench.pattern_eval`: Multi-Hole Bolt Pattern PLTZF `[A|B|C]` vs Floating FRTZF 2D SE(2) Best-Fit
//! - `workbench.unc_budget`: Multi-Contributor GUM LPU vs Seeded Philox Monte Carlo (`fid-kunc`)
//! - `workbench.decision_risk`: ISO 14253-1 / Guard-Band Acceptance Zones & Global/Specific PFA/PFR (`fid-kdec`)

use std::collections::BTreeMap;
use std::fmt::Write as _;

use fid_canon::CValue;
use fid_gps::dmt::{DmtKey, DmtTable};
use fid_gps::zone::shape::{Pose, ZoneInput, ZoneShape};
use fid_kdec::risk::{acceptance_zone_for_rule, global_risk, Prior, ToleranceF64};
use fid_kdec::rule::{Catalog, RuleRef};
use fid_kunc::contrib::thermal::{length_deviation, length_partials, Body as ThermalBody, Thermal};
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::prop::mcm::interval::summarize as mcm_summarize;
use fid_kunc::prop::valid::{validate_lpu, ValidateInput};
use fid_num::fmt::{format as fmt_kernel, FormatSpec, FormatterId, Limits, Precision, Unit};
use fid_num::{f as num_f, red};
use fid_stats::{histogram, BinRule};

use crate::json_helpers::{c_bool, c_f64, c_str, c_u64, c_usize, opt_f64, opt_str, opt_u64};
use crate::LabError;

/// Real canonical `fid.dmt-table/1` fixture embedded directly for live DMT resolution & digest display.
const DMT_TABLE_JSON: &[u8] = include_bytes!("../../../../fixtures/gdt/dmt/synthetic_table_v1.json");
const MAX_PATTERN_HOLES: usize = 32;
const MCM_TRIALS: u64 = 4_000;

fn d0_sin(x: f64) -> Result<f64, LabError> {
    num_f::sin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_cos(x: f64) -> Result<f64, LabError> {
    num_f::cos(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_exp(x: f64) -> Result<f64, LabError> {
    num_f::exp(x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_atan2(y: f64, x: f64) -> Result<f64, LabError> {
    num_f::atan2(y, x).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_max(a: f64, b: f64) -> Result<f64, LabError> {
    num_f::total_max(a, b).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn d0_clamp(x: f64, lo: f64, hi: f64) -> Result<f64, LabError> {
    num_f::total_clamp(x, lo, hi).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn fmt_mm4(val_m: f64) -> Result<String, LabError> {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: Some(Limits { lower: None, upper: None }),
    };
    let rep = fmt_kernel(val_m, &spec).map_err(|e| LabError::new("format_error", e.to_string()))?;
    Ok(rep.value)
}

/// Deterministic KNP-1 standard normal CDF `Phi(z)` using Abramowitz & Stegun 7.1.26 rational
/// approximation (`|err| < 1.5e-7`) evaluated purely with `fid_num::f::{exp, sqrt, total_clamp}`.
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

// ============================================================================
// 1. workbench.dmt_compare (ASME Y14.5-2018 vs ISO 1101 / ISO 8015)
// ============================================================================

struct DmtPairSpec {
    id: &'static str,
    title: &'static str,
    symbol: &'static str,
    asme_key: &'static str,
    iso_key: &'static str,
    asme_clause: &'static str,
    iso_clause: &'static str,
    asme_semantics: &'static str,
    iso_semantics: &'static str,
    key_divergence: &'static str,
    mm_algorithm: &'static str,
}

const DMT_PAIRS: &[DmtPairSpec] = &[
    DmtPairSpec {
        id: "size_envelope",
        title: "Feature of Size (Rule #1 vs Independency)",
        symbol: "\u{2300}",
        asme_key: "dmt:asme/size/none@1",
        iso_key: "dmt:iso/size/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}5.8.1 (Rule #1)",
        iso_clause: "ISO 8015:2011 \u{00a7}5.5 & ISO 14405-1",
        asme_semantics: "Envelope principle applies by default: perfect form at MMC is required (actual mating envelope must not violate MMC boundary; local two-point sizes must respect LMC).",
        iso_semantics: "Independency principle applies by default: size limits govern local two-point sizes only unless the (E) envelope modifier is explicitly shown on the drawing.",
        key_divergence: "A bowed shaft whose 2-point diameter is inside limits can PASS under ISO 8015 default and FAIL under ASME Rule #1.",
        mm_algorithm: "fit.cyl.mcc@1.0.0 + fit.cyl.ls@1.0.0",
    },
    DmtPairSpec {
        id: "flatness",
        title: "Flatness",
        symbol: "\u{23e5}",
        asme_key: "dmt:asme/flatness/none@1",
        iso_key: "dmt:iso/flatness/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}8.4.2",
        iso_clause: "ISO 1101:2017 \u{00a7}17.3 & ISO 12781-1",
        asme_semantics: "Minimum distance between two parallel planes enclosing all extracted surface points (Chebyshev minimax zone).",
        iso_semantics: "Chebyshev minimum-zone reference planes by default (MZPL); ISO 12781 also defines explicit filter/association modifiers such as LSPL when specified.",
        key_divergence: "Default math agrees (Chebyshev minimum-zone), whereas legacy shop-floor Gaussian LSQ can over-report flatness by 10\u{2013}25%.",
        mm_algorithm: "fit.plane.mz@1.0.0",
    },
    DmtPairSpec {
        id: "cylindricity",
        title: "Cylindricity",
        symbol: "\u{232d}",
        asme_key: "dmt:asme/cylindricity/none@1",
        iso_key: "dmt:iso/cylindricity/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}8.4.4",
        iso_clause: "ISO 1101:2017 \u{00a7}17.5 & ISO 12180-1",
        asme_semantics: "Radial separation of two coaxial cylinders enclosing all surface points with minimum radial width (MZC).",
        iso_semantics: "Minimum-zone coaxial cylinders (MZCY) by default; ISO 12180 allows explicit extraction filtering and LSCY/MICY/MCCY overrides.",
        key_divergence: "Coaxial minimum-zone requires nonlinear minimax optimization; Gaussian cylinder fits often cause false scrap on 3-lobe bores.",
        mm_algorithm: "fit.cyl.mz@1.0.0",
    },
    DmtPairSpec {
        id: "circularity",
        title: "Circularity / Roundness",
        symbol: "\u{25cb}",
        asme_key: "dmt:asme/circularity/none@1",
        iso_key: "dmt:iso/roundness/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}8.4.3",
        iso_clause: "ISO 1101:2017 \u{00a7}17.4 & ISO 12181-1",
        asme_semantics: "Minimum radial separation of two concentric circles in each cross-section normal to the axis (or spine).",
        iso_semantics: "Minimum-zone concentric circles (MZCI) by default with optional Gaussian harmonic filter cutoff (UPR) under ISO 12181.",
        key_divergence: "Standard terminology differs (Circularity vs Roundness) and ISO formalizes UPR filtration cutoffs directly in the callout.",
        mm_algorithm: "fit.circle2d.mz@1.0.0",
    },
    DmtPairSpec {
        id: "position_rfs",
        title: "Position (RFS / Independent)",
        symbol: "\u{2316}",
        asme_key: "dmt:asme/position/none@1",
        iso_key: "dmt:iso/position/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}10.4 (Unrelated AME axis)",
        iso_clause: "ISO 1101:2017 \u{00a7}17.11 & ISO 5459",
        asme_semantics: "Axis of the unrelated actual mating envelope (maximum inscribed cylinder for a hole, minimum circumscribed for a pin) lies within the cylindrical tolerance zone located by basic dimensions from the DRF.",
        iso_semantics: "Extracted median line (derived center points of cross-sections) lies within the cylindrical tolerance zone unless an association modifier such as (G) or (X) is specified.",
        key_divergence: "A bent or banana-shaped bore can have a smaller AME axis deviation than its extracted median line deviation (or vice versa).",
        mm_algorithm: "gdt.zone.cylinder@1.0.0 + fit.cyl.mic@1.0.0",
    },
    DmtPairSpec {
        id: "position_mmc",
        title: "Position at MMC",
        symbol: "\u{2316} \u{24c2}",
        asme_key: "dmt:asme/position/mmc@1",
        iso_key: "dmt:iso/position/mmc@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}10.4.2",
        iso_clause: "ISO 2692:2021 \u{00a7}5",
        asme_semantics: "Functional virtual-condition boundary (MMC - tol for holes; MMC + tol for pins). Departure from MMC yields direct bonus tolerance, evaluated as an envelope check.",
        iso_semantics: "Maximum Material Virtual Condition (MMVC) boundary under ISO 2692; aligns closely with ASME functional gauging while tracking explicit datum mobility (MMB).",
        key_divergence: "Both standards yield identical virtual-condition boundaries for single features, but notation for simultaneous requirements differs (default in ASME, SIM required in ISO).",
        mm_algorithm: "gdt.zone.cylinder@1.0.0 (MMC bonus)",
    },
    DmtPairSpec {
        id: "perpendicularity",
        title: "Perpendicularity",
        symbol: "\u{27c2}",
        asme_key: "dmt:asme/perpendicularity/none@1",
        iso_key: "dmt:iso/perpendicularity/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}9.4.3",
        iso_clause: "ISO 1101:2017 \u{00a7}17.9",
        asme_semantics: "Orientation zone strictly perpendicular to simulated datum plane (tangential exterior minimax simulator, RMB) with free translation.",
        iso_semantics: "Orientation zone perpendicular to associated datum plane (default tangent exterior under ISO 5459:2011; ISO 5459:2024 updates default association details).",
        key_divergence: "Datum plane association (tangential exterior vs least-squares) directly shifts the orientation reference normal on warped castings.",
        mm_algorithm: "fit.plane.tan_minimax@1.0.0 + gdt.zone.cylinder@1.0.0",
    },
    DmtPairSpec {
        id: "profile_surface",
        title: "Profile of a Surface",
        symbol: "\u{2313}",
        asme_key: "dmt:asme/profile_of_a_surface/none@1",
        iso_key: "dmt:iso/profile_of_a_surface/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}11.3",
        iso_clause: "ISO 1101:2017 \u{00a7}17.7 & ISO 1660",
        asme_semantics: "Equally disposed bilateral zone (or unequal via circled U) reported as 2 * max(|d_i|) for bilateral or total enclosing zone width relative to DRF.",
        iso_semantics: "Bilateral zone (or offset via UZ modifier) bounded by two offset surfaces enveloping spheres of diameter t centered on the true profile.",
        key_divergence: "Unequal disposition syntax differs (circled U in ASME vs UZ in ISO), and reporting convention (2*max|d| vs min/max signed bounds) must be disclosed.",
        mm_algorithm: "scan.cmp.dev_field@1.0.0",
    },
    DmtPairSpec {
        id: "concentricity",
        title: "Concentricity / Coaxiality",
        symbol: "\u{25ce}",
        asme_key: "dmt:asme/concentricity/none@1",
        iso_key: "dmt:iso/coaxiality/none@1",
        asme_clause: "ASME Y14.5-2018 (Removed; use Position/Runout)",
        iso_clause: "ISO 1101:2017 \u{00a7}17.12 (Coaxiality)",
        asme_semantics: "Removed in ASME Y14.5-2018 (legacy 2009 required median points of diametrically opposed pairs). ASME 2018 directs engineers to Position or Runout.",
        iso_semantics: "Retained in ISO 1101 as Coaxiality: extracted median line of the toleranced cylinder lies inside a cylindrical zone coaxial with the datum axis.",
        key_divergence: "ASME Y14.5-2018 retired the concentricity symbol completely; ISO 1101 still actively uses coaxiality.",
        mm_algorithm: "unsupported (use gdt.zone.cylinder@1.0.0)",
    },
    DmtPairSpec {
        id: "total_runout",
        title: "Total Runout",
        symbol: "\u{2330}",
        asme_key: "dmt:asme/total_runout/none@1",
        iso_key: "dmt:iso/total_runout/none@1",
        asme_clause: "ASME Y14.5-2018 \u{00a7}12.4.2",
        iso_clause: "ISO 1101:2017 \u{00a7}17.16",
        asme_semantics: "Full indicator movement (FIM) across the entire cylindrical or end-face surface simultaneously as the part rotates 360\u{00b0} about the datum axis.",
        iso_semantics: "Radial separation of two coaxial cylinders (or axial separation of two planes) coaxial/perpendicular to the datum axis enclosing the entire extracted surface.",
        key_divergence: "Closely aligned mathematically (controls cylindricity + coaxiality + taper together); datum axis construction (common datum A-B) drives residual differences.",
        mm_algorithm: "gdt.runout.total@1.0.0 (provisional)",
    },
];

/// Compares ASME Y14.5-2018 and ISO 1101 / ISO 8015 semantics backed by Metrology Maven's
/// canonical `fid-gps::dmt::DmtTable`.
pub fn dmt_compare(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let table = DmtTable::load(DMT_TABLE_JSON).map_err(|e| LabError::new("dmt_error", e.to_string()))?;
    let selected_id = opt_str(params, "callout")?.unwrap_or("size_envelope");

    let mut pairs_arr = Vec::with_capacity(DMT_PAIRS.len());
    let mut selected_obj: Option<CValue> = None;

    for p in DMT_PAIRS {
        let asme_row = table.get(p.asme_key);
        let iso_row = table.get(p.iso_key);
        let asme_key_valid = DmtKey::parse(p.asme_key).is_ok();
        let iso_key_valid = DmtKey::parse(p.iso_key).is_ok();

        let mut o = BTreeMap::new();
        o.insert("id".to_string(), c_str(p.id));
        o.insert("title".to_string(), c_str(p.title));
        o.insert("symbol".to_string(), c_str(p.symbol));
        o.insert("asme_key".to_string(), c_str(p.asme_key));
        o.insert("iso_key".to_string(), c_str(p.iso_key));
        o.insert("asme_key_valid".to_string(), c_bool(asme_key_valid));
        o.insert("iso_key_valid".to_string(), c_bool(iso_key_valid));
        o.insert(
            "asme_table_status".to_string(),
            c_str(asme_row.map_or("not_in_synthetic_table", |r| r.status().as_str())),
        );
        o.insert(
            "iso_table_status".to_string(),
            c_str(iso_row.map_or("not_in_synthetic_table", |r| r.status().as_str())),
        );
        o.insert("asme_clause".to_string(), c_str(p.asme_clause));
        o.insert("iso_clause".to_string(), c_str(p.iso_clause));
        o.insert("asme_semantics".to_string(), c_str(p.asme_semantics));
        o.insert("iso_semantics".to_string(), c_str(p.iso_semantics));
        o.insert("key_divergence".to_string(), c_str(p.key_divergence));
        o.insert("mm_algorithm".to_string(), c_str(p.mm_algorithm));
        o.insert("interpretation".to_string(), c_str("provisional (D-045)"));
        let cv = CValue::Obj(o);
        if p.id == selected_id {
            selected_obj = Some(cv.clone());
        }
        pairs_arr.push(cv);
    }

    let sel =
        selected_obj.ok_or_else(|| LabError::new("invalid_param", format!("unknown GD&T callout `{selected_id}`")))?;

    let mut out = BTreeMap::new();
    out.insert("dmt_table_version".to_string(), c_str(table.version().to_string()));
    out.insert("dmt_table_digest".to_string(), c_str(table.digest().to_string()));
    out.insert("dmt_table_row_count".to_string(), c_usize(table.rows().len())?);
    out.insert("dmt_table_synthetic".to_string(), c_bool(true));
    out.insert("selected".to_string(), sel);
    out.insert("callouts".to_string(), CValue::Arr(pairs_arr));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 2. workbench.gdt_fcf (FCF + MMC/LMC Bonus, Virtual Condition & Datum Shift)
// ============================================================================

/// Evaluates a single Feature Control Frame (`Position`) with `RFS` / `MMC` / `LMC`,
/// computing exact MMC/LMC boundaries, Virtual Condition, Resultant Condition, Bonus Tolerance,
/// optional Datum B shift at MMB, and real `fid-gps::zone::shape::ZoneShape::Cylinder` usage.
pub fn gdt_fcf(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let feature_kind = opt_str(params, "feature_kind")?.unwrap_or("hole");
    let modifier = opt_str(params, "modifier")?.unwrap_or("MMC");
    let nom_dia_mm = opt_f64(params, "nominal_dia_mm")?.unwrap_or(10.0);
    let tol_plus_mm = opt_f64(params, "size_tol_plus_mm")?.unwrap_or(0.10);
    let tol_minus_mm = opt_f64(params, "size_tol_minus_mm")?.unwrap_or(0.10);
    let actual_dia_mm = opt_f64(params, "actual_dia_mm")?.unwrap_or(10.06);
    let geo_tol_mm = opt_f64(params, "geo_tol_mm")?.unwrap_or(0.10);
    let dx_mm = opt_f64(params, "dx_mm")?.unwrap_or(0.055);
    let dy_mm = opt_f64(params, "dy_mm")?.unwrap_or(-0.042);

    // Optional Datum B MMB shift inputs (secondary datum hole/pin at MMC).
    let datum_b_mod = opt_str(params, "datum_b_modifier")?.unwrap_or("RMB");
    let datum_b_mmc_mm = opt_f64(params, "datum_b_mmc_mm")?.unwrap_or(20.00);
    let datum_b_actual_mm = opt_f64(params, "datum_b_actual_mm")?.unwrap_or(20.05);

    if !(0.5..=2000.0).contains(&nom_dia_mm) {
        return Err(LabError::new("param_out_of_range", "`nominal_dia_mm` must be in [0.5, 2000]"));
    }
    if !(0.0..=50.0).contains(&tol_plus_mm) || !(0.0..=50.0).contains(&tol_minus_mm) {
        return Err(LabError::new("param_out_of_range", "size tolerances must be in [0, 50] mm"));
    }
    if !(0.0..=50.0).contains(&geo_tol_mm) {
        return Err(LabError::new("param_out_of_range", "`geo_tol_mm` must be in [0, 50]"));
    }
    if actual_dia_mm <= 0.0 || actual_dia_mm > 3000.0 || dx_mm.abs() > 100.0 || dy_mm.abs() > 100.0 {
        return Err(LabError::new("param_out_of_range", "measured diameter or XY deviation out of range"));
    }

    let size_min_mm = nom_dia_mm - tol_minus_mm;
    let size_max_mm = nom_dia_mm + tol_plus_mm;
    if size_min_mm <= 0.0 {
        return Err(LabError::new("invalid_param", "minimum size limit must be strictly positive"));
    }
    let size_conforms = actual_dia_mm >= size_min_mm - 1e-12 && actual_dia_mm <= size_max_mm + 1e-12;

    let (mmc_mm, lmc_mm, vc_mm, rc_mm, bonus_mm) = match feature_kind {
        "hole" => {
            let mmc = size_min_mm;
            let lmc = size_max_mm;
            let (vc, rc, bonus) = match modifier {
                "MMC" => (mmc - geo_tol_mm, lmc + geo_tol_mm + (lmc - mmc), d0_max(actual_dia_mm - mmc, 0.0)?),
                "LMC" => (lmc + geo_tol_mm, mmc - geo_tol_mm - (lmc - mmc), d0_max(lmc - actual_dia_mm, 0.0)?),
                "RFS" => (mmc - geo_tol_mm, lmc + geo_tol_mm, 0.0),
                other => {
                    return Err(LabError::new(
                        "invalid_param",
                        format!("unknown modifier `{other}` (use RFS, MMC, or LMC)"),
                    ))
                }
            };
            (mmc, lmc, vc, rc, bonus)
        }
        "pin" => {
            let mmc = size_max_mm;
            let lmc = size_min_mm;
            let (vc, rc, bonus) = match modifier {
                "MMC" => (mmc + geo_tol_mm, lmc - geo_tol_mm - (mmc - lmc), d0_max(mmc - actual_dia_mm, 0.0)?),
                "LMC" => (lmc - geo_tol_mm, mmc + geo_tol_mm + (mmc - lmc), d0_max(actual_dia_mm - lmc, 0.0)?),
                "RFS" => (mmc + geo_tol_mm, lmc - geo_tol_mm, 0.0),
                other => {
                    return Err(LabError::new(
                        "invalid_param",
                        format!("unknown modifier `{other}` (use RFS, MMC, or LMC)"),
                    ))
                }
            };
            (mmc, lmc, vc, rc, bonus)
        }
        other => {
            return Err(LabError::new("invalid_param", format!("unknown feature_kind `{other}` (use hole or pin)")));
        }
    };

    // Real fid-gps cylindrical tolerance zone usage in SI metres!
    let pose = Pose::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let pt = [[dx_mm * 1e-3, dy_mm * 1e-3, 0.0]];
    let usage = ZoneShape::Cylinder
        .usage(&pose, ZoneInput::Points(&pt))
        .map_err(|e| LabError::new("zone_error", e.to_string()))?;
    let actual_pos_mm = usage.size_m * 1e3;
    let radial_dev_mm = 0.5 * actual_pos_mm;

    if datum_b_mmc_mm <= 0.0 || datum_b_mmc_mm > 3000.0 || datum_b_actual_mm <= 0.0 || datum_b_actual_mm > 3000.0 {
        return Err(LabError::new("param_out_of_range", "datum B diameters must be in (0, 3000] mm"));
    }
    let datum_b_violates_mmb = datum_b_mod == "MMB" && datum_b_actual_mm < datum_b_mmc_mm - 1e-12;
    let datum_shift_mm = match datum_b_mod {
        "MMB" => d0_max(datum_b_actual_mm - datum_b_mmc_mm, 0.0)?,
        "RMB" => 0.0,
        other => {
            return Err(LabError::new("invalid_param", format!("unknown datum_b_modifier `{other}` (use RMB or MMB)")))
        }
    };

    // Bonus only applies if actual size is inside limits (out-of-size part always fails overall!).
    // A Datum B MMB boundary violation also fails overall conformance.
    let clamped_bonus_mm = if size_conforms { bonus_mm } else { 0.0 };
    let effective_tol_mm = geo_tol_mm + clamped_bonus_mm;
    let rfs_pos_conforms = actual_pos_mm <= geo_tol_mm + 1e-12;
    let mod_pos_conforms = actual_pos_mm <= effective_tol_mm + 1e-12;
    let overall_conforms = size_conforms && mod_pos_conforms && !datum_b_violates_mmb;
    let rescued_by_bonus = size_conforms && !rfs_pos_conforms && mod_pos_conforms && !datum_b_violates_mmb;

    let mod_sym = match modifier {
        "MMC" => " \u{24c2}",
        "LMC" => " \u{24c1}",
        _ => "",
    };
    let db_sym = if datum_b_mod == "MMB" { " \u{24c2}" } else { "" };
    let fcf_text = format!("\u{2316} | \u{2300}{geo_tol_mm:.3}{mod_sym} | A | B{db_sym} | C");

    let mut out = BTreeMap::new();
    out.insert("fcf_text".to_string(), c_str(fcf_text));
    out.insert("feature_kind".to_string(), c_str(feature_kind));
    out.insert("modifier".to_string(), c_str(modifier));
    out.insert("size_min_mm".to_string(), c_f64(size_min_mm)?);
    out.insert("size_max_mm".to_string(), c_f64(size_max_mm)?);
    out.insert("actual_dia_mm".to_string(), c_f64(actual_dia_mm)?);
    out.insert("size_conforms".to_string(), c_bool(size_conforms));
    out.insert("mmc_mm".to_string(), c_f64(mmc_mm)?);
    out.insert("lmc_mm".to_string(), c_f64(lmc_mm)?);
    out.insert("virtual_condition_mm".to_string(), c_f64(vc_mm)?);
    out.insert("resultant_condition_mm".to_string(), c_f64(rc_mm)?);
    out.insert("base_tol_mm".to_string(), c_f64(geo_tol_mm)?);
    out.insert("bonus_tol_mm".to_string(), c_f64(clamped_bonus_mm)?);
    out.insert("effective_tol_mm".to_string(), c_f64(effective_tol_mm)?);
    out.insert("datum_shift_mm".to_string(), c_f64(datum_shift_mm)?);
    out.insert("datum_b_violates_mmb".to_string(), c_bool(datum_b_violates_mmb));
    out.insert("dx_mm".to_string(), c_f64(dx_mm)?);
    out.insert("dy_mm".to_string(), c_f64(dy_mm)?);
    out.insert("radial_dev_mm".to_string(), c_f64(radial_dev_mm)?);
    out.insert("actual_pos_mm".to_string(), c_f64(actual_pos_mm)?);
    out.insert("actual_pos_formatted".to_string(), c_str(fmt_mm4(usage.size_m)?));
    out.insert("position_conforms".to_string(), c_bool(mod_pos_conforms));
    out.insert("rfs_conforms".to_string(), c_bool(size_conforms && rfs_pos_conforms && !datum_b_violates_mmb));
    out.insert("overall_conforms".to_string(), c_bool(overall_conforms));
    out.insert("rescued_by_bonus".to_string(), c_bool(rescued_by_bonus));
    out.insert("margin_mm".to_string(), c_f64(effective_tol_mm - actual_pos_mm)?);
    out.insert("algorithm_id".to_string(), c_str("gdt.zone.cylinder@1.0.0"));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 3. workbench.pattern_eval (Multi-Hole Bolt Pattern PLTZF vs Floating FRTZF)
// ============================================================================

struct PatternHole {
    id: String,
    nom: [f64; 2],
    meas: [f64; 2],
    actual_dia_mm: f64,
}

/// Evaluates a multi-hole bolt pattern for BOTH Datum-Locked True Position (`PLTZF [A|B|C]`)
/// and Floating Composite Pattern-Relating Position (`FRTZF [A]`, exact 2D SE(2) Kabsch fit)
/// with per-hole MMC bonus tolerance and downloadable Form 3 CSV.
pub fn pattern_eval(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("bolt_circle_6");
    let pltzf_tol_mm = opt_f64(params, "pltzf_tol_mm")?.unwrap_or(0.25);
    let frtzf_tol_mm = opt_f64(params, "frtzf_tol_mm")?.unwrap_or(0.08);
    let mmc_dia_mm = opt_f64(params, "mmc_dia_mm")?.unwrap_or(8.00);
    let max_dia_mm = opt_f64(params, "max_dia_mm")?.unwrap_or(8.16);
    let modifier = opt_str(params, "modifier")?.unwrap_or("MMC");
    let use_mmc = match modifier {
        "MMC" => true,
        "RFS" => false,
        other => {
            return Err(LabError::new("invalid_param", format!("unknown modifier `{other}` (use MMC or RFS)")));
        }
    };
    let shift_x_mm = opt_f64(params, "fixture_dx_mm")?.unwrap_or(0.085);
    let shift_y_mm = opt_f64(params, "fixture_dy_mm")?.unwrap_or(-0.060);
    let shift_deg = opt_f64(params, "fixture_rot_deg")?.unwrap_or(0.14);

    if !(0.01..=20.0).contains(&pltzf_tol_mm) || !(0.01..=20.0).contains(&frtzf_tol_mm) {
        return Err(LabError::new("param_out_of_range", "pattern tolerances must be in [0.01, 20] mm"));
    }
    if mmc_dia_mm <= 0.0 || max_dia_mm < mmc_dia_mm || max_dia_mm > 3000.0 {
        return Err(LabError::new("invalid_param", "require 0 < mmc_dia_mm <= max_dia_mm <= 3000"));
    }
    if shift_x_mm.abs() > 100.0 || shift_y_mm.abs() > 100.0 || shift_deg.abs() > 45.0 {
        return Err(LabError::new("param_out_of_range", "fixture offset/rotation out of range"));
    }

    let (title, holes): (String, Vec<PatternHole>) = if let Some(CValue::Arr(arr)) = params.get("holes") {
        if arr.len() < 3 || arr.len() > MAX_PATTERN_HOLES {
            return Err(LabError::new(
                "invalid_param",
                format!("custom `holes` must contain 3..={MAX_PATTERN_HOLES} entries"),
            ));
        }
        let mut hs = Vec::with_capacity(arr.len());
        for (idx, item) in arr.iter().enumerate() {
            let CValue::Arr(row) = item else {
                return Err(LabError::new(
                    "invalid_param",
                    "each hole must be [nom_x, nom_y, meas_x, meas_y, actual_dia]",
                ));
            };
            if row.len() != 5 {
                return Err(LabError::new("invalid_param", "each hole row must have exactly 5 numeric values"));
            }
            let num = |k: usize| -> Result<f64, LabError> {
                match row[k] {
                    CValue::Num(v) if v.is_finite() => Ok(v),
                    _ => Err(LabError::new("invalid_param", "hole row value must be finite number")),
                }
            };
            hs.push(PatternHole {
                id: format!("H{:02}", idx + 1),
                nom: [num(0)?, num(1)?],
                meas: [num(2)?, num(3)?],
                actual_dia_mm: num(4)?,
            });
        }
        ("Custom Hole Pattern".to_string(), hs)
    } else {
        synth_pattern(preset, mmc_dia_mm, shift_x_mm, shift_y_mm, shift_deg)?
    };

    // Exact 2D rigid Kabsch/SE(2) fit mapping measured holes onto nominal pattern (FRTZF floating shift):
    // Minimize sum || R(theta) * (meas_i - c_m) - (nom_i - c_n) ||^2.
    let n_f = holes.len() as f64;
    let c_n = [holes.iter().map(|h| h.nom[0]).sum::<f64>() / n_f, holes.iter().map(|h| h.nom[1]).sum::<f64>() / n_f];
    let c_m = [holes.iter().map(|h| h.meas[0]).sum::<f64>() / n_f, holes.iter().map(|h| h.meas[1]).sum::<f64>() / n_f];
    let mut s_cos = 0.0_f64;
    let mut s_sin = 0.0_f64;
    for h in &holes {
        let px = h.meas[0] - c_m[0];
        let py = h.meas[1] - c_m[1];
        let qx = h.nom[0] - c_n[0];
        let qy = h.nom[1] - c_n[1];
        s_cos += px * qx + py * qy;
        s_sin += px * qy - py * qx;
    }
    let theta_rad = d0_atan2(s_sin, s_cos)?;
    let ct = d0_cos(theta_rad)?;
    let st = d0_sin(theta_rad)?;
    // Apply R(theta) to meas_i: m' = c_n + R(theta) * (meas_i - c_m).
    let tx_mm = c_n[0] - (ct * c_m[0] - st * c_m[1]);
    let ty_mm = c_n[1] - (st * c_m[0] + ct * c_m[1]);

    let pose = Pose::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let mut hole_rows = Vec::with_capacity(holes.len());
    let mut csv = String::from(
        "hole_id,nom_x_mm,nom_y_mm,meas_x_mm,meas_y_mm,actual_dia_mm,bonus_mm,pltzf_pos_mm,pltzf_eff_tol_mm,pltzf_ok,frtzf_pos_mm,frtzf_eff_tol_mm,frtzf_ok\n",
    );
    let mut max_pltzf_mm = 0.0_f64;
    let mut max_frtzf_mm = 0.0_f64;
    let mut pltzf_all_ok = true;
    let mut frtzf_all_ok = true;

    for h in &holes {
        let size_ok = h.actual_dia_mm >= mmc_dia_mm - 1e-12 && h.actual_dia_mm <= max_dia_mm + 1e-12;
        let bonus = if use_mmc && size_ok { d0_max(h.actual_dia_mm - mmc_dia_mm, 0.0)? } else { 0.0 };

        // Datum-locked PLTZF error via fid-gps ZoneShape::Cylinder
        let dp = [[(h.meas[0] - h.nom[0]) * 1e-3, (h.meas[1] - h.nom[1]) * 1e-3, 0.0]];
        let u_pl = ZoneShape::Cylinder
            .usage(&pose, ZoneInput::Points(&dp))
            .map_err(|e| LabError::new("zone_error", e.to_string()))?;
        let pos_pl = u_pl.size_m * 1e3;

        // Floating FRTZF error after SE(2) pattern alignment via fid-gps ZoneShape::Cylinder
        let fx = (ct * h.meas[0] - st * h.meas[1]) + tx_mm;
        let fy = (st * h.meas[0] + ct * h.meas[1]) + ty_mm;
        let df = [[(fx - h.nom[0]) * 1e-3, (fy - h.nom[1]) * 1e-3, 0.0]];
        let u_fr = ZoneShape::Cylinder
            .usage(&pose, ZoneInput::Points(&df))
            .map_err(|e| LabError::new("zone_error", e.to_string()))?;
        let pos_fr = u_fr.size_m * 1e3;

        let eff_pl = pltzf_tol_mm + bonus;
        let eff_fr = frtzf_tol_mm + bonus;
        let ok_pl = size_ok && pos_pl <= eff_pl + 1e-12;
        let ok_fr = size_ok && pos_fr <= eff_fr + 1e-12;
        if !ok_pl {
            pltzf_all_ok = false;
        }
        if !ok_fr {
            frtzf_all_ok = false;
        }
        if pos_pl > max_pltzf_mm {
            max_pltzf_mm = pos_pl;
        }
        if pos_fr > max_frtzf_mm {
            max_frtzf_mm = pos_fr;
        }

        let _ = writeln!(
            csv,
            "{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{},{:.4},{:.4},{}",
            h.id,
            h.nom[0],
            h.nom[1],
            h.meas[0],
            h.meas[1],
            h.actual_dia_mm,
            bonus,
            pos_pl,
            eff_pl,
            ok_pl,
            pos_fr,
            eff_fr,
            ok_fr
        );

        let mut ro = BTreeMap::new();
        ro.insert("id".to_string(), c_str(&h.id));
        ro.insert("nom_x_mm".to_string(), c_f64(h.nom[0])?);
        ro.insert("nom_y_mm".to_string(), c_f64(h.nom[1])?);
        ro.insert("meas_x_mm".to_string(), c_f64(h.meas[0])?);
        ro.insert("meas_y_mm".to_string(), c_f64(h.meas[1])?);
        ro.insert("frtzf_x_mm".to_string(), c_f64(fx)?);
        ro.insert("frtzf_y_mm".to_string(), c_f64(fy)?);
        ro.insert("actual_dia_mm".to_string(), c_f64(h.actual_dia_mm)?);
        ro.insert("bonus_mm".to_string(), c_f64(bonus)?);
        ro.insert("pltzf_pos_mm".to_string(), c_f64(pos_pl)?);
        ro.insert("pltzf_eff_tol_mm".to_string(), c_f64(eff_pl)?);
        ro.insert("pltzf_ok".to_string(), c_bool(ok_pl));
        ro.insert("frtzf_pos_mm".to_string(), c_f64(pos_fr)?);
        ro.insert("frtzf_eff_tol_mm".to_string(), c_f64(eff_fr)?);
        ro.insert("frtzf_ok".to_string(), c_bool(ok_fr));
        hole_rows.push(CValue::Obj(ro));
    }

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(title));
    out.insert("hole_count".to_string(), c_usize(holes.len())?);
    out.insert("pltzf_tol_mm".to_string(), c_f64(pltzf_tol_mm)?);
    out.insert("frtzf_tol_mm".to_string(), c_f64(frtzf_tol_mm)?);
    out.insert("max_pltzf_pos_mm".to_string(), c_f64(max_pltzf_mm)?);
    out.insert("max_frtzf_pos_mm".to_string(), c_f64(max_frtzf_mm)?);
    out.insert("pltzf_conforms".to_string(), c_bool(pltzf_all_ok));
    out.insert("frtzf_conforms".to_string(), c_bool(frtzf_all_ok));
    out.insert("bestfit_tx_mm".to_string(), c_f64(tx_mm)?);
    out.insert("bestfit_ty_mm".to_string(), c_f64(ty_mm)?);
    out.insert("bestfit_rot_deg".to_string(), c_f64(theta_rad * (180.0 / core::f64::consts::PI))?);
    out.insert("holes".to_string(), CValue::Arr(hole_rows));
    out.insert("csv".to_string(), c_str(csv));
    Ok(CValue::Obj(out))
}

fn synth_pattern(
    preset: &str,
    mmc_dia_mm: f64,
    dx_mm: f64,
    dy_mm: f64,
    rot_deg: f64,
) -> Result<(String, Vec<PatternHole>), LabError> {
    let rad = rot_deg * (core::f64::consts::PI / 180.0);
    let ct = d0_cos(rad)?;
    let st = d0_sin(rad)?;
    let (title, noms): (String, Vec<[f64; 2]>) = match preset {
        "bolt_circle_6" => {
            let mut v = Vec::with_capacity(6);
            for k in 0..6 {
                let a = (k as f64) * (core::f64::consts::TAU / 6.0);
                v.push([32.0 * d0_cos(a)?, 32.0 * d0_sin(a)?]);
            }
            ("6-Hole Flange Bolt Circle (BCD 64 mm)".to_string(), v)
        }
        "manifold_grid_8" => {
            let coords = [
                [-36.0, -20.0],
                [-12.0, -20.0],
                [12.0, -20.0],
                [36.0, -20.0],
                [-36.0, 20.0],
                [-12.0, 20.0],
                [12.0, 20.0],
                [36.0, 20.0],
            ];
            ("8-Hole Hydraulic Manifold Grid (72 \u{00d7} 40 mm)".to_string(), coords.to_vec())
        }
        "bracket_4" => {
            let coords = [[-25.0, -18.0], [25.0, -18.0], [25.0, 18.0], [-25.0, 18.0]];
            ("4-Hole Mounting Bracket (50 \u{00d7} 36 mm)".to_string(), coords.to_vec())
        }
        other => {
            return Err(LabError::new(
                "invalid_preset",
                format!("unknown pattern preset `{other}` (use bolt_circle_6, manifold_grid_8, or bracket_4)"),
            ));
        }
    };

    let mut holes = Vec::with_capacity(noms.len());
    for (i, &n) in noms.iter().enumerate() {
        // Apply fixture offset + rotation + tiny deterministic per-hole CNC pitch jitter (~14 um).
        let jx = 0.014 * d0_sin((i as f64) * 1.7 + 0.3)?;
        let jy = 0.012 * d0_cos((i as f64) * 2.1 - 0.5)?;
        let mx = (ct * n[0] - st * n[1]) + dx_mm + jx;
        let my = (st * n[0] + ct * n[1]) + dy_mm + jy;
        let dia = mmc_dia_mm + 0.045 + 0.018 * d0_sin((i as f64) + 0.8)?;
        holes.push(PatternHole { id: format!("H{:02}", i + 1), nom: n, meas: [mx, my], actual_dia_mm: dia });
    }
    Ok((title, holes))
}

// ============================================================================
// 4. workbench.unc_budget (GUM LPU vs Seeded Philox Monte Carlo Studio)
// ============================================================================

struct UncBudgetPreset {
    title: &'static str,
    length_mm: f64,
    part_alpha_ppm_k: f64,
    scale_alpha_ppm_k: f64,
    delta_t_k: f64,
    temp_half_k: f64,
    mpe_half_um: f64,
    repeat_sigma_um: f64,
    stylus_sigma_um: f64,
    cal_cert_sigma_um: f64,
}

fn unc_preset(name: &str) -> Result<UncBudgetPreset, LabError> {
    match name {
        "cmm_aluminum" => Ok(UncBudgetPreset {
            title: "CMM Aluminum Housing (250 mm @ 20 \u{00b0}C \u{00b1} 1.5 K)",
            length_mm: 250.0,
            part_alpha_ppm_k: 23.1,
            scale_alpha_ppm_k: 8.5,
            delta_t_k: 0.4,
            temp_half_k: 1.5,
            mpe_half_um: 2.8,
            repeat_sigma_um: 0.65,
            stylus_sigma_um: 0.50,
            cal_cert_sigma_um: 0.40,
        }),
        "laser_tracker_steel" => Ok(UncBudgetPreset {
            title: "Laser Tracker Steel Jig (3500 mm Shop Floor)",
            length_mm: 3500.0,
            part_alpha_ppm_k: 11.5,
            scale_alpha_ppm_k: 0.0,
            delta_t_k: 1.2,
            temp_half_k: 2.0,
            mpe_half_um: 24.0,
            repeat_sigma_um: 6.5,
            stylus_sigma_um: 4.0,
            cal_cert_sigma_um: 3.5,
        }),
        "gauge_block_lab" => Ok(UncBudgetPreset {
            title: "Metrology Lab Steel Gauge Block (100 mm @ 20 \u{00b0}C \u{00b1} 0.2 K)",
            length_mm: 100.0,
            part_alpha_ppm_k: 11.5,
            scale_alpha_ppm_k: 11.5,
            delta_t_k: 0.05,
            temp_half_k: 0.2,
            mpe_half_um: 0.35,
            repeat_sigma_um: 0.08,
            stylus_sigma_um: 0.06,
            cal_cert_sigma_um: 0.05,
        }),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown uncertainty preset `{other}` (use cmm_aluminum, laser_tracker_steel, or gauge_block_lab)"),
        )),
    }
}

/// Evaluates a multi-contributor metrology uncertainty budget via BOTH:
/// - Real `fid-kunc::contrib::thermal::{length_deviation, length_partials}` + GUM LPU variance shares
/// - Real deterministic Philox Monte Carlo (`M = 4,000` trials via `fid_kunc::dist::Distribution::sample`)
/// - Real `fid_kunc::prop::mcm::interval::summarize` + `fid_kunc::prop::valid::validate_lpu` + `fid_stats::histogram`
pub fn unc_budget(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset_name = opt_str(params, "preset")?.unwrap_or("cmm_aluminum");
    let def = unc_preset(preset_name)?;

    let length_mm = opt_f64(params, "length_mm")?.unwrap_or(def.length_mm);
    let part_alpha_ppm = opt_f64(params, "part_alpha_ppm_k")?.unwrap_or(def.part_alpha_ppm_k);
    let scale_alpha_ppm = opt_f64(params, "scale_alpha_ppm_k")?.unwrap_or(def.scale_alpha_ppm_k);
    let delta_t_k = opt_f64(params, "delta_t_k")?.unwrap_or(def.delta_t_k);
    let temp_half_k = opt_f64(params, "temp_half_k")?.unwrap_or(def.temp_half_k);
    let temp_dist_kind = opt_str(params, "temp_dist")?.unwrap_or("arcsine");
    let mpe_half_um = opt_f64(params, "mpe_half_um")?.unwrap_or(def.mpe_half_um);
    let repeat_sigma_um = opt_f64(params, "repeat_sigma_um")?.unwrap_or(def.repeat_sigma_um);
    let stylus_sigma_um = opt_f64(params, "stylus_sigma_um")?.unwrap_or(def.stylus_sigma_um);
    let cal_cert_sigma_um = opt_f64(params, "cal_cert_sigma_um")?.unwrap_or(def.cal_cert_sigma_um);
    let seed = opt_u64(params, "seed")?.unwrap_or(2026_u64);
    if !(1..=1_000_000_000).contains(&seed) {
        return Err(LabError::new("param_out_of_range", "`seed` must be an integer in [1, 1000000000]"));
    }

    if !(1.0..=20_000.0).contains(&length_mm) {
        return Err(LabError::new("param_out_of_range", "`length_mm` must be in [1, 20000]"));
    }
    if !(0.0..=100.0).contains(&part_alpha_ppm) || !(0.0..=100.0).contains(&scale_alpha_ppm) {
        return Err(LabError::new("param_out_of_range", "CTE values must be in [0, 100] ppm/K"));
    }
    if delta_t_k.abs() > 25.0 || !(0.01..=15.0).contains(&temp_half_k) {
        return Err(LabError::new("param_out_of_range", "temperature offset or half-width out of range"));
    }
    for (k, v) in [
        ("mpe_half_um", mpe_half_um),
        ("repeat_sigma_um", repeat_sigma_um),
        ("stylus_sigma_um", stylus_sigma_um),
        ("cal_cert_sigma_um", cal_cert_sigma_um),
    ] {
        if !(0.001..=1000.0).contains(&v) {
            return Err(LabError::new("param_out_of_range", format!("`{k}` must be in [0.001, 1000] um")));
        }
    }

    // 1. Real fid-kunc thermal differential expansion model at T_ref = 293.15 K (20 C).
    let l_m = length_mm * 1e-3;
    let t_part_k = 293.15 + delta_t_k;
    let th = Thermal {
        length: l_m,
        part: ThermalBody { alpha: part_alpha_ppm * 1e-6, t: t_part_k },
        scale: if scale_alpha_ppm == 0.0 {
            None
        } else {
            Some(ThermalBody { alpha: scale_alpha_ppm * 1e-6, t: t_part_k })
        },
    };
    let thermal_bias_m = length_deviation(&th).map_err(|e| LabError::new("thermal_error", e.to_string()))?;
    let partials = length_partials(&th).map_err(|e| LabError::new("thermal_error", e.to_string()))?;
    // Sensitivity of differential expansion to shared room-temp drift dT: L * (alpha_part - alpha_scale) (m/K).
    let c_temp_m_per_k = partials.part.t + partials.scale.map_or(0.0, |s| s.t);
    // CTE knowledge uncertainty: 10% of part CTE (rectangular).
    let alpha_half = d0_max(part_alpha_ppm * 0.10, 0.5)? * 1e-6;

    // 2. Build real fid-kunc input Distributions.
    let dist_mpe = Distribution::rect(
        Quantity::new(-mpe_half_um * 1e-6, UnitCode::Metre),
        Quantity::new(mpe_half_um * 1e-6, UnitCode::Metre),
    )
    .map_err(|e| LabError::new("dist_error", e.to_string()))?;
    let dist_rep = Distribution::normal(
        Quantity::new(0.0, UnitCode::Metre),
        Quantity::new(repeat_sigma_um * 1e-6, UnitCode::Metre),
    )
    .map_err(|e| LabError::new("dist_error", e.to_string()))?;
    let dist_sty = Distribution::normal(
        Quantity::new(0.0, UnitCode::Metre),
        Quantity::new(stylus_sigma_um * 1e-6, UnitCode::Metre),
    )
    .map_err(|e| LabError::new("dist_error", e.to_string()))?;
    let dist_cal = Distribution::normal(
        Quantity::new(0.0, UnitCode::Metre),
        Quantity::new(cal_cert_sigma_um * 1e-6, UnitCode::Metre),
    )
    .map_err(|e| LabError::new("dist_error", e.to_string()))?;
    let dist_dt = match temp_dist_kind {
        "arcsine" => Distribution::arcsine(
            Quantity::new(delta_t_k - temp_half_k, UnitCode::Kelvin),
            Quantity::new(delta_t_k + temp_half_k, UnitCode::Kelvin),
        ),
        "rect" => Distribution::rect(
            Quantity::new(delta_t_k - temp_half_k, UnitCode::Kelvin),
            Quantity::new(delta_t_k + temp_half_k, UnitCode::Kelvin),
        ),
        "normal" => Distribution::normal(
            Quantity::new(delta_t_k, UnitCode::Kelvin),
            Quantity::new(temp_half_k / 1.959964, UnitCode::Kelvin),
        ),
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown temp_dist `{other}` (use arcsine, rect, or normal)"),
            ));
        }
    }
    .map_err(|e| LabError::new("dist_error", e.to_string()))?;
    let dist_alpha = Distribution::rect(
        Quantity::new(part_alpha_ppm * 1e-6 - alpha_half, UnitCode::PerKelvin),
        Quantity::new(part_alpha_ppm * 1e-6 + alpha_half, UnitCode::PerKelvin),
    )
    .map_err(|e| LabError::new("dist_error", e.to_string()))?;

    // 3. GUM LPU combined standard uncertainty & exact variance shares.
    let contrib_specs: [(&str, &str, f64, f64); 6] = [
        (
            "CMM / Instrument MPE",
            "rectangular",
            1.0,
            dist_mpe.std_uncertainty().map_err(|e| LabError::new("dist_error", e.to_string()))?,
        ),
        (
            "Temperature Fluctuation (\u{0394}T)",
            temp_dist_kind,
            c_temp_m_per_k,
            dist_dt.std_uncertainty().map_err(|e| LabError::new("dist_error", e.to_string()))?,
        ),
        (
            "Part CTE Uncertainty (\u{03b1})",
            "rectangular",
            partials.part.alpha,
            dist_alpha.std_uncertainty().map_err(|e| LabError::new("dist_error", e.to_string()))?,
        ),
        (
            "Measurement Repeatability",
            "normal",
            1.0,
            dist_rep.std_uncertainty().map_err(|e| LabError::new("dist_error", e.to_string()))?,
        ),
        (
            "Stylus / Probe Qualification",
            "normal",
            1.0,
            dist_sty.std_uncertainty().map_err(|e| LabError::new("dist_error", e.to_string()))?,
        ),
        (
            "Calibration Certificate",
            "normal",
            1.0,
            dist_cal.std_uncertainty().map_err(|e| LabError::new("dist_error", e.to_string()))?,
        ),
    ];
    let u_contribs_m: Vec<f64> = contrib_specs.iter().map(|(_, _, c, u)| (c * u).abs()).collect();
    let lpu_uc_m = red::norm2(&u_contribs_m).map_err(|e| LabError::new("num_error", e.to_string()))?;
    let k_95 = 1.959963984540054_f64;
    let lpu_u95_m = k_95 * lpu_uc_m;
    let var_total = lpu_uc_m * lpu_uc_m;

    let mut ranked: Vec<(&str, &str, f64, f64)> = contrib_specs
        .iter()
        .zip(u_contribs_m.iter())
        .map(|((name, kind, _, _), &uc)| {
            let share = if var_total > 0.0 { (uc * uc / var_total) * 100.0 } else { 0.0 };
            (*name, *kind, uc * 1e6, share)
        })
        .collect();
    ranked.sort_by(|a, b| b.3.total_cmp(&a.3).then_with(|| a.0.cmp(b.0)));

    let mut contrib_rows = Vec::with_capacity(ranked.len());
    for (name, kind, u_um, share_pct) in ranked {
        let mut co = BTreeMap::new();
        co.insert("name".to_string(), c_str(name));
        co.insert("distribution".to_string(), c_str(kind));
        co.insert("u_contrib_um".to_string(), c_f64(u_um)?);
        co.insert("variance_share_pct".to_string(), c_f64(share_pct)?);
        contrib_rows.push(CValue::Obj(co));
    }

    // 4. Deterministic Seeded Philox Monte Carlo (M = 4,000 trials via fid-kunc!).
    let s_mpe = dist_mpe.sample(seed, 1, 0..MCM_TRIALS).map_err(|e| LabError::new("sample_error", e.to_string()))?;
    let s_dt = dist_dt.sample(seed, 2, 0..MCM_TRIALS).map_err(|e| LabError::new("sample_error", e.to_string()))?;
    let s_alpha =
        dist_alpha.sample(seed, 3, 0..MCM_TRIALS).map_err(|e| LabError::new("sample_error", e.to_string()))?;
    let s_rep = dist_rep.sample(seed, 4, 0..MCM_TRIALS).map_err(|e| LabError::new("sample_error", e.to_string()))?;
    let s_sty = dist_sty.sample(seed, 5, 0..MCM_TRIALS).map_err(|e| LabError::new("sample_error", e.to_string()))?;
    let s_cal = dist_cal.sample(seed, 6, 0..MCM_TRIALS).map_err(|e| LabError::new("sample_error", e.to_string()))?;

    let m_usize = MCM_TRIALS as usize;
    let mut mc_vals_m = Vec::with_capacity(m_usize);
    let scale_alpha = scale_alpha_ppm * 1e-6;
    for i in 0..m_usize {
        // Full nonlinear thermal cross-term: L * (alpha_part_i - alpha_scale) * delta_T_i
        let th_i = l_m * (s_alpha[i] - scale_alpha) * s_dt[i];
        let y_i = th_i + s_mpe[i] + s_rep[i] + s_sty[i] + s_cal[i];
        mc_vals_m.push(y_i);
    }

    let mcm = mcm_summarize(&mc_vals_m, 0.95, thermal_bias_m).map_err(|e| LabError::new("mcm_error", e.to_string()))?;
    let val_in = ValidateInput::new(thermal_bias_m, lpu_u95_m, 0.95, mcm.shortest.low, mcm.shortest.high, 0.95, mcm.u);
    let lpu_val = validate_lpu(&val_in).map_err(|e| LabError::new("validate_error", e.to_string()))?;

    let mc_um: Vec<f64> = mc_vals_m.iter().map(|v| v * 1e6).collect();
    let hist = histogram(&mc_um, &BinRule::Sturges).map_err(|e| LabError::new("hist_error", e.to_string()))?;
    let mut h_obj = BTreeMap::new();
    h_obj.insert(
        "edges_um".to_string(),
        CValue::Arr(hist.edges.iter().map(|&v| c_f64(v)).collect::<Result<Vec<_>, _>>()?),
    );
    h_obj.insert(
        "counts".to_string(),
        CValue::Arr(hist.counts.iter().map(|&c| c_u64(c)).collect::<Result<Vec<_>, _>>()?),
    );

    let mut out = BTreeMap::new();
    out.insert("title".to_string(), c_str(def.title));
    out.insert("preset".to_string(), c_str(preset_name));
    out.insert("trials".to_string(), c_u64(MCM_TRIALS)?);
    out.insert("seed".to_string(), c_u64(seed)?);
    out.insert("thermal_bias_um".to_string(), c_f64(thermal_bias_m * 1e6)?);
    out.insert("lpu_uc_um".to_string(), c_f64(lpu_uc_m * 1e6)?);
    out.insert("lpu_u95_um".to_string(), c_f64(lpu_u95_m * 1e6)?);
    out.insert("lpu_low_um".to_string(), c_f64((thermal_bias_m - lpu_u95_m) * 1e6)?);
    out.insert("lpu_high_um".to_string(), c_f64((thermal_bias_m + lpu_u95_m) * 1e6)?);
    out.insert("mcm_mean_um".to_string(), c_f64(mcm.mean * 1e6)?);
    out.insert("mcm_u_um".to_string(), c_f64(mcm.u * 1e6)?);
    out.insert("mcm_shortest_low_um".to_string(), c_f64(mcm.shortest.low * 1e6)?);
    out.insert("mcm_shortest_high_um".to_string(), c_f64(mcm.shortest.high * 1e6)?);
    out.insert("mcm_half_width_um".to_string(), c_f64(0.5 * (mcm.shortest.high - mcm.shortest.low) * 1e6)?);
    out.insert("lpu_validated_by_mcm".to_string(), c_bool(lpu_val.validated));
    out.insert("lpu_d_low_um".to_string(), c_f64(lpu_val.d_low * 1e6)?);
    out.insert("lpu_d_high_um".to_string(), c_f64(lpu_val.d_high * 1e6)?);
    out.insert("evidence_class".to_string(), c_str("UEC-1 (provisional, MCM-checked)"));
    out.insert("contributors".to_string(), CValue::Arr(contrib_rows));
    out.insert("histogram".to_string(), CValue::Obj(h_obj));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 5. workbench.decision_risk (ISO 14253-1 / Guard-Band & PFA/PFR Explorer)
// ============================================================================

/// Compares Simple Acceptance, Guard-Band (`r = 0.5, 1.0, 1.5`), and ISO 14253-1 (`p_min = 0.95`)
/// using real `fid-kdec::rule::Catalog` and `fid-kdec::risk::{acceptance_zone_for_rule, global_risk}`,
/// plus a 41-point specific conformance probability curve across `[LSL - 3u, USL + 3u]`.
pub fn decision_risk(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let lsl_mm = opt_f64(params, "lsl_mm")?.unwrap_or(19.950);
    let usl_mm = opt_f64(params, "usl_mm")?.unwrap_or(20.050);
    let u_std_um = opt_f64(params, "u_std_um")?.unwrap_or(6.25); // U95 ~ 12.5 um -> TUR = 4:1 on +/-50 um!
    let prior_mu_mm = opt_f64(params, "prior_mu_mm")?.unwrap_or(0.5 * (lsl_mm + usl_mm));
    let prior_sigma_um = opt_f64(params, "prior_sigma_um")?.unwrap_or(22.0);
    let custom_r = opt_f64(params, "guard_r")?.unwrap_or(1.0);

    if usl_mm <= lsl_mm || (usl_mm - lsl_mm) > 100.0 {
        return Err(LabError::new("invalid_param", "require lsl_mm < usl_mm and span <= 100 mm"));
    }
    if !(0.05..=2000.0).contains(&u_std_um) || !(0.1..=5000.0).contains(&prior_sigma_um) {
        return Err(LabError::new("param_out_of_range", "u_std_um or prior_sigma_um out of range"));
    }
    if !(0.0..=2.5).contains(&custom_r) {
        return Err(LabError::new("param_out_of_range", "`guard_r` must be in [0, 2.5]"));
    }

    let lsl_m = lsl_mm * 1e-3;
    let usl_m = usl_mm * 1e-3;
    let u_m = u_std_um * 1e-6;
    let u95_m = 2.0 * u_m;
    let tol_span_m = usl_m - lsl_m;
    let tur = tol_span_m / (2.0 * u95_m);

    let tol_f = ToleranceF64::new(Some(lsl_m), Some(usl_m)).map_err(|e| LabError::new("risk_error", e.to_string()))?;
    let prior = Prior::new(prior_mu_mm * 1e-3, prior_sigma_um * 1e-6, "workbench-process-prior")
        .map_err(|e| LabError::new("risk_error", e.to_string()))?;
    let catalog = Catalog::builtin().map_err(|e| LabError::new("catalog_error", e.to_string()))?;

    let mut custom_r_str = format!("{custom_r:.4}");
    if custom_r_str.contains('.') {
        while custom_r_str.ends_with('0') {
            custom_r_str.pop();
        }
        if custom_r_str.ends_with('.') {
            custom_r_str.pop();
        }
    }
    if custom_r_str == "-0" || custom_r_str.is_empty() {
        custom_r_str = "0".to_string();
    }
    let evaluated_r: f64 =
        custom_r_str.parse().map_err(|_| LabError::new("invalid_param", "failed to parse canonical guard_r"))?;
    let custom_ref = format!("dr:guard-band(r={custom_r_str})@1");
    let rule_specs: [(&str, String); 4] = [
        ("Simple Acceptance (Shared Risk)", "dr:simple-acceptance@1".to_string()),
        ("Guard-Band r = 0.5", "dr:guard-band(r=0.5)@1".to_string()),
        ("ISO 14253-1 Default (p_min = 0.95)", "dr:iso14253-1:2017/default@1".to_string()),
        ("Active Guard-Band", custom_ref),
    ];

    let mut rule_rows = Vec::with_capacity(rule_specs.len());
    for (label, ref_str) in &rule_specs {
        let rref = RuleRef::parse(ref_str).map_err(|e| LabError::new("rule_error", e.to_string()))?;
        let rule = catalog.resolve(&rref).map_err(|e| LabError::new("rule_error", e.to_string()))?;
        let zone = acceptance_zone_for_rule(tol_f, &rule, u_m, Some(u95_m))
            .map_err(|e| LabError::new("risk_error", e.to_string()))?;
        let (pfa, pfr) =
            global_risk(tol_f, zone, u_m, &prior).map_err(|e| LabError::new("risk_error", e.to_string()))?;
        let al = zone.lower.unwrap_or(lsl_m);
        let ah = zone.upper.unwrap_or(usl_m);
        let eff_span = if zone.is_empty() { 0.0 } else { d0_max(ah - al, 0.0)? };
        let shrink_pct = ((tol_span_m - eff_span) / tol_span_m) * 100.0;

        let mut ro = BTreeMap::new();
        ro.insert("label".to_string(), c_str(*label));
        ro.insert("rule_ref".to_string(), c_str(ref_str));
        ro.insert("empty_zone".to_string(), c_bool(zone.is_empty()));
        ro.insert("al_mm".to_string(), c_f64(al * 1e3)?);
        ro.insert("au_mm".to_string(), c_f64(ah * 1e3)?);
        ro.insert("guard_band_um".to_string(), c_f64((al - lsl_m) * 1e6)?);
        ro.insert("zone_shrink_pct".to_string(), c_f64(shrink_pct)?);
        ro.insert("global_pfa_pct".to_string(), c_f64(pfa * 100.0)?);
        ro.insert("global_pfr_pct".to_string(), c_f64(pfr * 100.0)?);
        rule_rows.push(CValue::Obj(ro));
    }

    // 41-point specific conformance probability P(LSL <= Y <= USL | x_meas) curve across [LSL - 3u, USL + 3u].
    let x_lo = lsl_m - 3.0 * u_m;
    let x_hi = usl_m + 3.0 * u_m;
    let steps = 40usize;
    let mut curve = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = (i as f64) / (steps as f64);
        let x = x_lo + t * (x_hi - x_lo);
        let p_conf = d0_clamp(normal_cdf((usl_m - x) / u_m)? - normal_cdf((lsl_m - x) / u_m)?, 0.0, 1.0)?;
        let mut pt = BTreeMap::new();
        pt.insert("x_mm".to_string(), c_f64(x * 1e3)?);
        pt.insert("p_conformance_pct".to_string(), c_f64(p_conf * 100.0)?);
        pt.insert("specific_pfa_pct".to_string(), c_f64((1.0 - p_conf) * 100.0)?);
        curve.push(CValue::Obj(pt));
    }

    let mut out = BTreeMap::new();
    out.insert("lsl_mm".to_string(), c_f64(lsl_mm)?);
    out.insert("usl_mm".to_string(), c_f64(usl_mm)?);
    out.insert("u_std_um".to_string(), c_f64(u_std_um)?);
    out.insert("u95_um".to_string(), c_f64(u95_m * 1e6)?);
    out.insert("tur".to_string(), c_f64(tur)?);
    out.insert("prior_mu_mm".to_string(), c_f64(prior_mu_mm)?);
    out.insert("prior_sigma_um".to_string(), c_f64(prior_sigma_um)?);
    out.insert("guard_r".to_string(), c_f64(evaluated_r)?);
    out.insert("rules".to_string(), CValue::Arr(rule_rows));
    out.insert("oc_curve".to_string(), CValue::Arr(curve));
    Ok(CValue::Obj(out))
}
