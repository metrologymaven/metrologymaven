//! Wave 5 Kernel Registry & KCI Console, Hardened QIF 3.0 XML Inspector, REP-1 Replay Diff,
//! KNP-1 Side-Preserving Rounding & ISO 286 Hole/Shaft Fit Lab, and AS9102 / PPAP Batch FAI Pack:
//! - `workbench.kernel_eval`: `fid-kernel` + `fid-kci::evaluate` live 16-algorithm binary console
//! - `workbench.qif_check`: WASM-safe `IO.QIF.XML.PARSE` zero-DTD XML & QIF 3.0 structure audit
//! - `workbench.replay_compare`: `fid-vreplay::compare` REP-1 equivalence & package replay diff
//! - `workbench.num_convert`: `fid-num::fmt` side-preserving rounding + clean-room ISO 286 fits
//! - `workbench.fai_export`: up to 50-balloon AS9102 / PPAP FAI -> PDF + CSV + JSON + `fid-pkg` ZIP

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_fit::contract::{FitParams, PointsView};
use fid_kci::kci::sha256::{sha256_digest as kci_sha256, to_hex};
use fid_kci::{evaluate as kci_evaluate, AlgorithmId, KernelCall};
use fid_kdec::eval::{evaluate as kdec_evaluate, EvalInput, Tolerance, DEFAULT_WARN_RATIO};
use fid_kdec::rule::{Catalog, Outcome, RuleRef};
use fid_kernel::fits::FITS;
use fid_kernel::params as k_params;
use fid_kernel::points as k_points;
use fid_kunc::statement::{
    EvidenceClass, Expanded, Method as UncMethod, ModelRef, Provenance, SourceKind, SourceRef, StatementParts,
    Uec0Reason, UncertaintyStatement,
};
use fid_num::f as num_f;
use fid_num::fmt::{
    format as fmt_kernel, hexbits as fmt_hexbits, FormatSpec, FormatterId, Limits, Precision, Reported, SideOutcome,
    Unit,
};
use fid_num::kdec::Decimal;
use fid_pkg::reader::PackageReader;
use fid_pkg::{build_package, EvidenceTier, MemberInput, PackageInput, PkgPath};
use fid_report_pdf::layout::{lay_out, Setup};
use fid_report_pdf::text::FontSet;
use fid_report_pdf::write::write as write_pdf;
use fid_types::{Determinism, Digest};
use fid_vreplay::compare::{
    compare_package, Decision, DecisionOutcome, Rep1, ReplayContext, ResultFields, ResultInput, ResultPair,
};

use crate::json_helpers::{c_bool, c_f64, c_str, c_u64, c_usize, opt_bool, opt_f64, opt_str, opt_u64};
use crate::workbench::base64_encode;
use crate::workbench::xml_audit::{scan_xml, XmlToken, MAX_XML_BYTES};
use crate::LabError;

const MAX_FAI_BALLOONS: usize = 50;
const MAX_META_LEN: usize = 96;

fn d0_sin(x: f64) -> Result<f64, LabError> {
    num_f::sin(x).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_cos(x: f64) -> Result<f64, LabError> {
    num_f::cos(x).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_sqrt(x: f64) -> Result<f64, LabError> {
    num_f::sqrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_cbrt(x: f64) -> Result<f64, LabError> {
    num_f::cbrt(x).map_err(|e| LabError::new("num_error", e.to_string()))
}
fn d0_pow(base: f64, exp: f64) -> Result<f64, LabError> {
    let l = num_f::ln(base).map_err(|e| LabError::new("num_error", e.to_string()))?;
    num_f::exp(l * exp).map_err(|e| LabError::new("num_error", e.to_string()))
}

fn canon_bytes(v: &CValue) -> Result<Vec<u8>, LabError> {
    to_canonical_bytes(v).map_err(|e| LabError::new("canonical_error", e.to_string()))
}

fn sha256_digest(bytes: &[u8]) -> Result<Digest, LabError> {
    Digest::parse(&digest_bytes(bytes).to_string()).map_err(|e| LabError::new("digest_error", e.to_string()))
}

fn sanitize_meta(s: &str, fallback: &str) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control()).take(MAX_META_LEN).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn dec_from_f64(val: f64, dp: usize) -> Result<Decimal, LabError> {
    if !val.is_finite() {
        return Err(LabError::new("invalid_param", "non-finite decimal value"));
    }
    let clean = if val == 0.0 { 0.0 } else { val };
    let s = format!("{clean:.dp$}");
    Decimal::parse(&s).map_err(|e| LabError::new("decimal_error", e.to_string()))
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

// ============================================================================
// 1. workbench.kernel_eval (fid-kernel 16-Algorithm Registry & Binary KCI Console)
// ============================================================================

fn synth_points_for_feature(feature: &str, form_um: f64) -> Result<Vec<f64>, LabError> {
    let fm = form_um * 1e-6;
    let mut out = Vec::new();
    match feature {
        "point" => {
            for i in 0..16 {
                let a = (i as f64) * (core::f64::consts::TAU / 16.0);
                out.push(0.012 + fm * d0_cos(a)?);
                out.push(-0.005 + fm * d0_sin(a)?);
                out.push(0.008 + 0.5 * fm * d0_cos(2.0 * a)?);
            }
        }
        "line2" => {
            for i in 0..24 {
                let s = -0.030 + (i as f64) * (0.060 / 23.0);
                let bow = fm * d0_sin(core::f64::consts::PI * (s + 0.030) / 0.060)?;
                out.push(s);
                out.push(0.004 + 0.35 * s + bow);
                out.push(0.0);
            }
        }
        "line3" => {
            for i in 0..24 {
                let s = -0.035 + (i as f64) * (0.070 / 23.0);
                let bow = fm * d0_sin(core::f64::consts::PI * (s + 0.035) / 0.070)?;
                out.push(0.008 + 0.8 * s);
                out.push(-0.004 + 0.45 * s + bow);
                out.push(0.012 + 0.39 * s - 0.4 * bow);
            }
        }
        "plane" => {
            for ix in 0..5 {
                for iy in 0..5 {
                    let x = -0.024 + (ix as f64) * 0.012;
                    let y = -0.024 + (iy as f64) * 0.012;
                    let z = 0.010 + 0.04 * x - 0.03 * y + fm * d0_cos((ix * 3 + iy * 5) as f64 + 0.3)?;
                    out.push(x);
                    out.push(y);
                    out.push(z);
                }
            }
        }
        "circle2" => {
            for i in 0..32 {
                let a = (i as f64) * (core::f64::consts::TAU / 32.0);
                let r = 0.014 + fm * d0_cos(3.0 * a + 0.35)? + 0.42 * fm * d0_sin(5.0 * a + 0.7)?;
                out.push(0.003 + r * d0_cos(a)?);
                out.push(-0.002 + r * d0_sin(a)?);
                out.push(0.0);
            }
        }
        "circle3" => {
            for i in 0..32 {
                let a = (i as f64) * (core::f64::consts::TAU / 32.0);
                let r = 0.016 + fm * d0_cos(2.0 * a + 0.2)? + 0.3 * fm * d0_sin(5.0 * a)?;
                let c = d0_cos(a)?;
                let s = d0_sin(a)?;
                out.push(0.004 + r * c);
                out.push(-0.003 + r * s * 0.96);
                out.push(0.010 + r * s * 0.28 + 0.3 * fm * d0_sin(3.0 * a)?);
            }
        }
        "sphere" => {
            for lat in 0..5 {
                let phi = -0.9 + (lat as f64) * (1.8 / 4.0);
                let (cp, sp) = (d0_cos(phi)?, d0_sin(phi)?);
                for lon in 0..6 {
                    let th = (lon as f64) * (core::f64::consts::TAU / 6.0) + (lat as f64) * 0.2;
                    let r = 0.010 + fm * d0_cos(2.0 * phi)? * d0_sin(3.0 * th + 0.2)?;
                    out.push(0.002 + r * cp * d0_cos(th)?);
                    out.push(-0.001 + r * cp * d0_sin(th)?);
                    out.push(0.012 + r * sp);
                }
            }
        }
        "ellipse" => {
            for i in 0..32 {
                let t = (i as f64) * (core::f64::consts::TAU / 32.0);
                let dr = fm * d0_cos(3.0 * t + 0.2)?;
                out.push(0.002 + (0.016 + dr) * d0_cos(t)?);
                out.push(-0.001 + (0.011 + dr) * d0_sin(t)?);
                out.push(0.0);
            }
        }
        "cylinder" => {
            for ring in 0..4 {
                let z = -0.018 + (ring as f64) * 0.012;
                for k in 0..10 {
                    let a = (k as f64) * (core::f64::consts::TAU / 10.0) + (ring as f64) * 0.13;
                    let r = 0.012 + fm * d0_cos(3.0 * a + 0.3)? + 0.35 * fm * d0_sin(5.0 * a + (ring as f64) * 0.8)?;
                    out.push(r * d0_cos(a)?);
                    out.push(r * d0_sin(a)?);
                    out.push(0.020 + z);
                }
            }
        }
        "cone" => {
            let tan_a = 0.3249196962329063; // tan(18 deg)
            for ring in 0..4 {
                let s = 0.026 + (ring as f64) * 0.012;
                for k in 0..10 {
                    let a = (k as f64) * (core::f64::consts::TAU / 10.0);
                    let r = s * tan_a + fm * d0_cos(2.0 * a)?;
                    out.push(r * d0_cos(a)?);
                    out.push(r * d0_sin(a)?);
                    out.push(s);
                }
            }
        }
        other => {
            return Err(LabError::new("invalid_param", format!("unsupported kernel feature `{other}`")));
        }
    }
    Ok(out)
}

/// Lists all 16 `fid-kernel` registered algorithms with spec cards and executes a live binary
/// `fid_kci::evaluate` call (with optional claimed-digest tamper test to prove fail-closed refusal).
pub fn kernel_eval(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let selected_str = opt_str(params, "algorithm")?.unwrap_or("fit.cylinder.ls@1.0.0");
    let form_um = opt_f64(params, "form_um")?.unwrap_or(14.0);
    let seed_in = opt_u64(params, "seed")?.unwrap_or(2026);
    let tamper_digest = opt_bool(params, "tamper_digest", false)?;

    if !(0.0..=200.0).contains(&form_um) {
        return Err(LabError::new("param_out_of_range", "`form_um` must be in [0, 200]"));
    }

    let table = fid_kernel::table().map_err(|e| LabError::new("kernel_table_error", e.to_string()))?;
    let selected_id = AlgorithmId::parse(selected_str)
        .map_err(|e| LabError::new("invalid_algorithm_id", format!("invalid algorithm ID `{selected_str}`: {e}")))?;

    let mut seeded_map: BTreeMap<String, (&'static fid_kernel::fits::FitAlgorithm, bool)> = BTreeMap::new();
    for f in &FITS {
        seeded_map.insert(f.fit().algorithm_id().to_string(), (f, f.seeded()));
    }

    let mut catalogue = Vec::new();
    let mut selected_card_obj: Option<CValue> = None;
    for id in table.ids() {
        let id_str = id.to_string();
        let seeded = seeded_map.get(&id_str).is_some_and(|(_, s)| *s);
        if let Some(card) = table.cards().get(&id) {
            let mut co = BTreeMap::new();
            co.insert("id".to_string(), c_str(&id_str));
            co.insert("title".to_string(), c_str(&card.title));
            co.insert("feature".to_string(), c_str(&id.feature));
            co.insert("method".to_string(), c_str(&id.method));
            co.insert("determinism".to_string(), c_str(&card.determinism));
            co.insert("input_arity".to_string(), c_str(card.input_arity.to_string()));
            co.insert("seeded".to_string(), c_bool(seeded));
            co.insert("applicability".to_string(), c_str(&card.applicability));
            co.insert("references".to_string(), CValue::Arr(card.references.iter().map(c_str).collect()));
            co.insert("failure_modes".to_string(), CValue::Arr(card.failure_modes.iter().map(c_str).collect()));
            if id == selected_id {
                selected_card_obj = Some(CValue::Obj(co.clone()));
            }
            catalogue.push(CValue::Obj(co));
        }
    }

    let Some((fit_alg, is_seeded)) = seeded_map.get(&selected_id.to_string()).copied() else {
        return Err(LabError::new(
            "unknown_algorithm",
            format!("algorithm `{selected_id}` is not registered in fid-kernel::table()"),
        ));
    };

    let xyz_m = synth_points_for_feature(&selected_id.feature, form_um)?;
    let n_pts = xyz_m.len() / 3;
    let pv = PointsView::new(&xyz_m, None).map_err(|e| LabError::new("points_error", e.to_string()))?;
    let pts_bytes = k_points::encode(&pv).map_err(|e| LabError::new("encode_points_error", e.to_string()))?;
    let mut fp = FitParams::new(fit_alg.method());
    if matches!(selected_id.feature.as_str(), "line2" | "circle2" | "ellipse") {
        fp.constraints.push(fid_fit::contract::Constraint::ProjectionPlane { p: [0.0, 0.0, 0.0], n: [0.0, 0.0, 1.0] });
    }
    let params_bytes = k_params::encode(&fp).map_err(|e| LabError::new("encode_params_error", e.to_string()))?;
    let actual_input_digest = kci_sha256(&pts_bytes);

    let claimed_digest = if tamper_digest {
        let mut fake = [0u8; 32];
        fake[0] = 0xde;
        fake[1] = 0xad;
        Digest::from_bytes(fake)
    } else {
        actual_input_digest
    };

    let call = KernelCall {
        algorithm: selected_id.clone(),
        params: params_bytes.clone(),
        seed: if is_seeded { Some(seed_in) } else { None },
        inputs: vec![(pts_bytes.clone(), claimed_digest)],
    };

    let mut out = BTreeMap::new();
    out.insert("algorithm_count".to_string(), c_usize(catalogue.len())?);
    out.insert("catalogue".to_string(), CValue::Arr(catalogue));
    out.insert("selected_id".to_string(), c_str(selected_id.to_string()));
    if let Some(sc) = selected_card_obj {
        out.insert("selected_card".to_string(), sc);
    }
    out.insert("seeded".to_string(), c_bool(is_seeded));
    out.insert("seed_used".to_string(), if is_seeded { c_u64(seed_in)? } else { CValue::Null });
    out.insert("point_count".to_string(), c_usize(n_pts)?);
    out.insert("points_bytes_len".to_string(), c_usize(pts_bytes.len())?);
    out.insert("params_bytes_len".to_string(), c_usize(params_bytes.len())?);
    out.insert("params_preview".to_string(), c_str(String::from_utf8_lossy(&params_bytes).into_owned()));
    out.insert("actual_input_digest".to_string(), c_str(actual_input_digest.to_string()));
    out.insert("claimed_input_digest".to_string(), c_str(claimed_digest.to_string()));
    out.insert("tamper_digest".to_string(), c_bool(tamper_digest));

    let cli_snippet = if tamper_digest {
        format!(
            "cargo run -p fid-guide-wasm -- <<< '{{\"op\":\"workbench.kernel_eval\",\"params\":{{\"algorithm\":\"{selected_id}\",\"form_um\":{form_um},\"seed\":{seed_in},\"tamper_digest\":true}}}}'"
        )
    } else {
        format!(
            "cargo run -p fid-guide-wasm -- <<< '{{\"op\":\"workbench.kernel_eval\",\"params\":{{\"algorithm\":\"{selected_id}\",\"form_um\":{form_um},\"seed\":{seed_in}}}}}'"
        )
    };
    out.insert("cli_snippet".to_string(), c_str(cli_snippet));

    match kci_evaluate(&table, &call) {
        Ok(res) => {
            let env_bytes = res.canonical_json();
            let env_digest = kci_sha256(&env_bytes);
            let out_hex = to_hex(res.output());
            let hex_preview: String = out_hex.chars().take(160).collect();
            let env_text = String::from_utf8_lossy(&env_bytes);
            let env_preview: String = env_text.chars().take(600).collect();
            out.insert("call_status".to_string(), c_str("evaluated"));
            out.insert("params_digest".to_string(), c_str(res.params_digest().to_string()));
            out.insert("output_digest".to_string(), c_str(res.output_digest().to_string()));
            out.insert("output_bytes_len".to_string(), c_usize(res.output().len())?);
            out.insert("output_hex_preview".to_string(), c_str(hex_preview));
            out.insert("envelope_digest".to_string(), c_str(env_digest.to_string()));
            out.insert("envelope_preview".to_string(), c_str(env_preview));
        }
        Err(e) => {
            out.insert("call_status".to_string(), c_str("refused"));
            out.insert("error_code".to_string(), c_str(e.code()));
            out.insert("error_message".to_string(), c_str(e.to_string()));
            out.insert("output_bytes_len".to_string(), c_usize(0)?);
        }
    }

    Ok(CValue::Obj(out))
}

// ============================================================================
// 2. workbench.qif_check (IO.QIF.XML.PARSE WASM Zero-DTD XML Security & Structure Audit)
// ============================================================================

fn qif_preset_xml(preset: &str) -> Result<(&'static str, &'static str), LabError> {
    match preset {
        "qif3_bearing_fai" => Ok((
            "Valid QIF 3.0 Bearing Housing FAI Document",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<QIFDocument xmlns="http://qifstandards.org/xsd/qif3" versionQIF="3.0.0" idMax="14">
  <QPId>550e8400-e29b-41d4-a716-446655440001</QPId>
  <Header>
    <Application><Name>Metrology Maven Open Core</Name><AddonName>fid-xml</AddonName></Application>
    <Author><Name>Quality Lab</Name></Author>
    <Description>Bearing housing prismatic FAI plan and measured results</Description>
  </Header>
  <Product>
    <PartSet n="1">
      <Part id="1">
        <Name>MM-BH-240</Name>
        <Version>Rev C</Version>
        <QPId>550e8400-e29b-41d4-a716-446655440002</QPId>
      </Part>
    </PartSet>
  </Product>
  <DatumDefinitions n="2">
    <DatumDefinition id="2"><DatumLabel>A</DatumLabel></DatumDefinition>
    <DatumDefinition id="3"><DatumLabel>B</DatumLabel></DatumDefinition>
  </DatumDefinitions>
  <Features>
    <FeatureDefinitions n="2">
      <PlaneFeatureDefinition id="4"/>
      <CylinderFeatureDefinition id="5"><InternalExternal>INTERNAL</InternalExternal><Diameter>25.000</Diameter></CylinderFeatureDefinition>
    </FeatureDefinitions>
    <FeatureNominals n="2">
      <PlaneFeatureNominal id="6"><FeatureDefinitionId>4</FeatureDefinitionId></PlaneFeatureNominal>
      <CylinderFeatureNominal id="7"><FeatureDefinitionId>5</FeatureDefinitionId></CylinderFeatureNominal>
    </FeatureNominals>
  </Features>
  <Characteristics>
    <CharacteristicDefinitions n="2">
      <DiameterCharacteristicDefinition id="8"><Tolerance><MaxValue>25.021</MaxValue><MinValue>25.000</MinValue></Tolerance></DiameterCharacteristicDefinition>
      <PerpendicularityCharacteristicDefinition id="9"><ToleranceValue>0.025</ToleranceValue></PerpendicularityCharacteristicDefinition>
    </CharacteristicDefinitions>
    <CharacteristicNominals n="2">
      <DiameterCharacteristicNominal id="10"><CharacteristicDefinitionId>8</CharacteristicDefinitionId><TargetValue>25.010</TargetValue></DiameterCharacteristicNominal>
      <PerpendicularityCharacteristicNominal id="11"><CharacteristicDefinitionId>9</CharacteristicDefinitionId></PerpendicularityCharacteristicNominal>
    </CharacteristicNominals>
  </Characteristics>
  <Results>
    <MeasurementResultsSet n="1">
      <MeasurementResults id="12">
        <QPId>550e8400-e29b-41d4-a716-446655440003</QPId>
        <MeasuredCharacteristics>
          <CharacteristicMeasurements n="2">
            <DiameterCharacteristicMeasurement id="13"><Value>25.0114</Value><Status><CharacteristicStatusEnum>PASS</CharacteristicStatusEnum></Status></DiameterCharacteristicMeasurement>
            <PerpendicularityCharacteristicMeasurement id="14"><Value>0.0128</Value><Status><CharacteristicStatusEnum>PASS</CharacteristicStatusEnum></Status></PerpendicularityCharacteristicMeasurement>
          </CharacteristicMeasurements>
        </MeasuredCharacteristics>
      </MeasurementResults>
    </MeasurementResultsSet>
  </Results>
</QIFDocument>"#,
        )),
        "qif3_datum_plan" => Ok((
            "Valid QIF 3.0 3-2-1 Datum Reference Frame Plan",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<QIFDocument xmlns="http://qifstandards.org/xsd/qif3" versionQIF="3.0.0" idMax="8">
  <QPId>11111111-2222-4333-8444-555555555501</QPId>
  <DatumDefinitions n="3">
    <DatumDefinition id="1"><DatumLabel>A</DatumLabel></DatumDefinition>
    <DatumDefinition id="2"><DatumLabel>B</DatumLabel></DatumDefinition>
    <DatumDefinition id="3"><DatumLabel>C</DatumLabel></DatumDefinition>
  </DatumDefinitions>
  <DatumReferenceFrames n="1">
    <DatumReferenceFrame id="4">
      <Datums n="3">
        <Datum><SimpleDatum><DatumDefinitionId>1</DatumDefinitionId><MaterialModifier>NONE</MaterialModifier></SimpleDatum><Precedence><PrecedenceEnum>PRIMARY</PrecedenceEnum></Precedence></Datum>
        <Datum><SimpleDatum><DatumDefinitionId>2</DatumDefinitionId><MaterialModifier>MAXIMUM</MaterialModifier></SimpleDatum><Precedence><PrecedenceEnum>SECONDARY</PrecedenceEnum></Precedence></Datum>
        <Datum><SimpleDatum><DatumDefinitionId>3</DatumDefinitionId><MaterialModifier>NONE</MaterialModifier></SimpleDatum><Precedence><PrecedenceEnum>TERTIARY</PrecedenceEnum></Precedence></Datum>
      </Datums>
    </DatumReferenceFrame>
  </DatumReferenceFrames>
</QIFDocument>"#,
        )),
        "hostile_xxe_doctype" => Ok((
            "Hostile XXE External Entity Injection (Must Refuse)",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE QIFDocument [
  <!ENTITY secret SYSTEM "file:///etc/passwd">
]>
<QIFDocument xmlns="http://qifstandards.org/xsd/qif3" versionQIF="3.0.0">
  <Header><Description>&secret;</Description></Header>
</QIFDocument>"#,
        )),
        "hostile_entity_bomb" => Ok((
            "Hostile Billion-Laughs Entity Expansion (Must Refuse)",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE QIFDocument [
  <!ENTITY a "xxxxxxxxxx">
  <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
]>
<QIFDocument xmlns="http://qifstandards.org/xsd/qif3">&b;</QIFDocument>"#,
        )),
        "hostile_xinclude" => Ok((
            "Hostile XInclude Namespace Element (Must Refuse)",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<QIFDocument xmlns="http://qifstandards.org/xsd/qif3" xmlns:xi="http://www.w3.org/2001/XInclude">
  <Header><xi:include href="file:///etc/hosts" parse="text"/></Header>
</QIFDocument>"#,
        )),
        "malformed_unclosed" => Ok((
            "Truncated / Unclosed Tag XML (Must Refuse)",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<QIFDocument xmlns="http://qifstandards.org/xsd/qif3" versionQIF="3.0.0">
  <QPId>550e8400-e29b-41d4-a716-446655440099</QPId>
  <Header><Application><Name>Broken"#,
        )),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown QIF preset `{other}` (use qif3_bearing_fai, qif3_datum_plan, hostile_xxe_doctype, hostile_entity_bomb, hostile_xinclude, or malformed_unclosed)"),
        )),
    }
}

/// Runs the WASM-safe `IO.QIF.XML.PARSE` zero-DTD XML scanner (`xml_audit::scan_xml`) over a
/// QIF 3.0 preset or user-supplied XML document, auditing DTD/XXE/XInclude refusal, nesting
/// depth, namespace bindings, QPIds, and QIF inventory.
pub fn qif_check(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("qif3_bearing_fai");
    let custom_xml = opt_str(params, "xml_text")?;

    let (label, xml_str): (&str, &str) = match custom_xml {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "`xml_text` must not be empty"));
            }
            if raw.len() > MAX_XML_BYTES {
                return Err(LabError::new(
                    "payload_too_large",
                    format!("`xml_text` exceeds {MAX_XML_BYTES} byte limit"),
                ));
            }
            ("Custom Uploaded / Pasted XML", raw)
        }
        None => qif_preset_xml(preset)?,
    };

    let bytes = xml_str.as_bytes();
    let doc_digest = sha256_digest(bytes)?;

    let mut out = BTreeMap::new();
    out.insert("label".to_string(), c_str(label));
    out.insert("byte_count".to_string(), c_usize(bytes.len())?);
    out.insert("source_digest".to_string(), c_str(doc_digest.to_string()));
    out.insert("xml_source".to_string(), c_str(xml_str));

    match scan_xml(bytes) {
        Ok(events) => {
            let mut element_count = 0usize;
            let mut attr_count = 0usize;
            let mut text_nodes = 0usize;
            let mut depth = 0usize;
            let mut max_depth = 0usize;
            let mut root_element = String::new();
            let mut qif_version = String::new();
            let mut namespaces: BTreeSet<String> = BTreeSet::new();
            let mut qpids: Vec<String> = Vec::new();
            let mut feature_count = 0usize;
            let mut char_count = 0usize;
            let mut datum_count = 0usize;
            let mut meas_count = 0usize;
            let mut outline: Vec<CValue> = Vec::new();
            let mut in_qpid = false;

            for ev in &events {
                match ev {
                    XmlToken::Start(el) => {
                        element_count += 1;
                        attr_count += el.attrs.len();
                        depth += 1;
                        if depth > max_depth {
                            max_depth = depth;
                        }
                        if root_element.is_empty() {
                            root_element = el.local.clone();
                        }
                        if let Some(ns) = &el.ns {
                            namespaces.insert(ns.clone());
                        }
                        let mut id_attr: Option<String> = None;
                        for a in &el.attrs {
                            if a.local == "versionQIF" && qif_version.is_empty() {
                                qif_version = a.value.clone();
                            }
                            if a.local == "id" {
                                id_attr = Some(a.value.clone());
                            }
                        }
                        let lname = el.local.as_str();
                        if lname == "QPId" {
                            in_qpid = true;
                        }
                        if lname.ends_with("FeatureDefinition") {
                            feature_count += 1;
                        }
                        if lname.ends_with("CharacteristicDefinition") {
                            char_count += 1;
                        }
                        if lname == "DatumDefinition" {
                            datum_count += 1;
                        }
                        if lname.ends_with("CharacteristicMeasurement") {
                            meas_count += 1;
                        }
                        if outline.len() < 48 {
                            let mut oo = BTreeMap::new();
                            oo.insert("depth".to_string(), c_usize(depth.saturating_sub(1))?);
                            oo.insert("tag".to_string(), c_str(lname));
                            oo.insert("attrs".to_string(), c_usize(el.attrs.len())?);
                            oo.insert("id".to_string(), id_attr.map_or(CValue::Null, c_str));
                            outline.push(CValue::Obj(oo));
                        }
                    }
                    XmlToken::End { local } => {
                        if local == "QPId" {
                            in_qpid = false;
                        }
                        depth = depth.saturating_sub(1);
                    }
                    XmlToken::Text(txt) => {
                        let s = txt.trim();
                        if !s.is_empty() {
                            text_nodes += 1;
                            if in_qpid && qpids.len() < 32 {
                                qpids.push(s.to_string());
                            }
                        }
                    }
                }
            }

            let is_qif3_ns = namespaces.iter().any(|ns| ns.contains("qifstandards.org/xsd/qif3"));
            out.insert("status".to_string(), c_str("accepted"));
            out.insert("event_count".to_string(), c_usize(events.len())?);
            out.insert("element_count".to_string(), c_usize(element_count)?);
            out.insert("attribute_count".to_string(), c_usize(attr_count)?);
            out.insert("text_nodes".to_string(), c_usize(text_nodes)?);
            out.insert("max_depth".to_string(), c_usize(max_depth)?);
            out.insert("root_element".to_string(), c_str(root_element));
            out.insert(
                "qif_version".to_string(),
                c_str(if qif_version.is_empty() { "unspecified" } else { &qif_version }),
            );
            out.insert("is_qif3_namespace".to_string(), c_bool(is_qif3_ns));
            out.insert("namespaces".to_string(), CValue::Arr(namespaces.into_iter().map(c_str).collect()));
            out.insert("qpids".to_string(), CValue::Arr(qpids.into_iter().map(c_str).collect()));
            out.insert("feature_count".to_string(), c_usize(feature_count)?);
            out.insert("characteristic_count".to_string(), c_usize(char_count)?);
            out.insert("datum_count".to_string(), c_usize(datum_count)?);
            out.insert("measurement_count".to_string(), c_usize(meas_count)?);
            out.insert("outline".to_string(), CValue::Arr(outline));
        }
        Err(err) => {
            out.insert("status".to_string(), c_str("refused"));
            out.insert("error_code".to_string(), c_str(err.code));
            out.insert("error_message".to_string(), c_str(err.message));
            out.insert("error_line".to_string(), c_u64(u64::from(err.pos.line))?);
            out.insert("error_col".to_string(), c_u64(u64::from(err.pos.col))?);
            out.insert("error_byte".to_string(), c_u64(err.pos.byte)?);
        }
    }

    Ok(CValue::Obj(out))
}

// ============================================================================
// 3. workbench.replay_compare (fid-vreplay REP-1 Equivalence & Package Diff)
// ============================================================================

/// Evaluates replay equivalence of a 4-characteristic Result Package against the pinned production
/// `rep-1@1.0.0` table using `fid_vreplay::compare::compare_package` and emits canonical diff JSON.
pub fn replay_compare(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let det_str = opt_str(params, "determinism")?.unwrap_or("D1");
    let same_manifest = opt_bool(params, "same_manifest", false)?;
    let same_platform = opt_bool(params, "same_platform_class", false)?;
    let delta_nm = opt_f64(params, "delta_nm")?.unwrap_or(0.4);
    let flip_decision = opt_bool(params, "flip_decision", false)?;
    let change_uec = opt_bool(params, "change_uec", false)?;

    if !(-5000.0..=5000.0).contains(&delta_nm) {
        return Err(LabError::new("param_out_of_range", "`delta_nm` must be in [-5000, 5000] nm"));
    }

    let det = match det_str {
        "D0" => Determinism::D0,
        "D1" => Determinism::D1,
        "D2" => Determinism::D2,
        other => {
            return Err(LabError::new("invalid_param", format!("unknown determinism `{other}` (use D0, D1, or D2)")));
        }
    };

    let rep1 = Rep1::embedded().map_err(|e| LabError::new("rep1_error", e.to_string()))?;
    let rc = ReplayContext { same_manifest, same_platform_class: same_platform };

    let d_m = delta_nm * 1e-9;
    let base_bore_m = 0.025_011_400;
    let bore_lim = Decimal::parse("0.025021").map_err(|e| LabError::new("dec_error", e.to_string()))?;

    let p1 = ResultPair {
        record_id: "char-01-bore-dia".to_string(),
        determinism: det,
        quantity_kind: "length".to_string(),
        limit: Some(bore_lim),
        packaged: ResultFields {
            value: Some(base_bore_m),
            uec: 2,
            expanded_uncertainty: Some(2.4e-6),
            decision: Some(Decision {
                rule_id: "dr:iso14253-1:2017/default@1".to_string(),
                outcome: DecisionOutcome::Conforms,
            }),
            status: "evaluated".to_string(),
        },
        recomputed: ResultFields {
            value: Some(base_bore_m + d_m),
            uec: if change_uec { 1 } else { 2 },
            expanded_uncertainty: Some(2.4e-6),
            decision: Some(Decision {
                rule_id: "dr:iso14253-1:2017/default@1".to_string(),
                outcome: if flip_decision { DecisionOutcome::Indeterminate } else { DecisionOutcome::Conforms },
            }),
            status: "evaluated".to_string(),
        },
    };

    let p2 = ResultPair {
        record_id: "char-02-datum-a-flat".to_string(),
        determinism: Determinism::D0,
        quantity_kind: "length".to_string(),
        limit: Some(Decimal::parse("0.000015").map_err(|e| LabError::new("dec_error", e.to_string()))?),
        packaged: ResultFields {
            value: Some(6.42e-6),
            uec: 2,
            expanded_uncertainty: Some(1.1e-6),
            decision: Some(Decision {
                rule_id: "dr:iso14253-1:2017/default@1".to_string(),
                outcome: DecisionOutcome::Conforms,
            }),
            status: "evaluated".to_string(),
        },
        recomputed: ResultFields {
            value: Some(6.42e-6),
            uec: 2,
            expanded_uncertainty: Some(1.1e-6),
            decision: Some(Decision {
                rule_id: "dr:iso14253-1:2017/default@1".to_string(),
                outcome: DecisionOutcome::Conforms,
            }),
            status: "evaluated".to_string(),
        },
    };

    let p3 = ResultPair {
        record_id: "char-03-taper-angle".to_string(),
        determinism: det,
        quantity_kind: "angle".to_string(),
        limit: None,
        packaged: ResultFields {
            value: Some(0.314_159_265_358_979_3),
            uec: 2,
            expanded_uncertainty: Some(5.0e-6),
            decision: Some(Decision {
                rule_id: "dr:simple-acceptance@1".to_string(),
                outcome: DecisionOutcome::Conforms,
            }),
            status: "evaluated".to_string(),
        },
        recomputed: ResultFields {
            value: Some(0.314_159_265_358_979_3 + (delta_nm * 1e-12)),
            uec: 2,
            expanded_uncertainty: Some(5.0e-6),
            decision: Some(Decision {
                rule_id: "dr:simple-acceptance@1".to_string(),
                outcome: DecisionOutcome::Conforms,
            }),
            status: "evaluated".to_string(),
        },
    };

    let p4 = ResultPair {
        record_id: "char-04-true-pos".to_string(),
        determinism: Determinism::D0,
        quantity_kind: "length".to_string(),
        limit: Some(Decimal::parse("0.000050").map_err(|e| LabError::new("dec_error", e.to_string()))?),
        packaged: ResultFields {
            value: Some(2.41e-5),
            uec: 0,
            expanded_uncertainty: None,
            decision: Some(Decision {
                rule_id: "dr:simple-acceptance@1".to_string(),
                outcome: DecisionOutcome::Conforms,
            }),
            status: "evaluated".to_string(),
        },
        recomputed: ResultFields {
            value: Some(2.41e-5),
            uec: 0,
            expanded_uncertainty: None,
            decision: Some(Decision {
                rule_id: "dr:simple-acceptance@1".to_string(),
                outcome: DecisionOutcome::Conforms,
            }),
            status: "evaluated".to_string(),
        },
    };

    let meta_rows = [
        (
            "char-01-bore-dia",
            "length",
            det_str,
            format!("{:.6} mm", base_bore_m * 1e3),
            format!("{:.6} mm", (base_bore_m + d_m) * 1e3),
            format!("{delta_nm:+.2} nm"),
        ),
        (
            "char-02-datum-a-flat",
            "length",
            "D0",
            "6.4200 \u{00b5}m".to_string(),
            "6.4200 \u{00b5}m".to_string(),
            "0.00 nm".to_string(),
        ),
        (
            "char-03-taper-angle",
            "angle",
            det_str,
            "18.000000\u{00b0}".to_string(),
            format!("{:.6}\u{00b0}", (0.314_159_265_358_979_3 + delta_nm * 1e-12) * (180.0 / core::f64::consts::PI)),
            format!("{:+.3} nrad", delta_nm * 1e-3),
        ),
        (
            "char-04-true-pos",
            "length",
            "D0",
            "24.1000 \u{00b5}m".to_string(),
            "24.1000 \u{00b5}m".to_string(),
            "0.00 nm".to_string(),
        ),
    ];

    let inputs = vec![
        ResultInput::Replayed(Box::new(p1)),
        ResultInput::Replayed(Box::new(p2)),
        ResultInput::Replayed(Box::new(p3)),
        ResultInput::Replayed(Box::new(p4)),
    ];

    let pkg_out = compare_package(&rep1, &rc, &inputs);
    let canon_bytes_vec = pkg_out.canonical_json().map_err(|e| LabError::new("canon_error", e.to_string()))?;
    let report_digest = sha256_digest(&canon_bytes_vec)?;
    let canon_text = String::from_utf8(canon_bytes_vec).map_err(|e| LabError::new("utf8_error", e.to_string()))?;

    // Extract pinned REP-1 table bounds directly from the embedded canonical JSON.
    let rep1_json_str = rep1.table().canonical_json();
    let rep1_bounds = match parse_with_limits(rep1_json_str.as_bytes(), 64 * 1024, 16) {
        Ok(CValue::Obj(m)) => m.get("bounds").cloned().unwrap_or(CValue::Arr(vec![])),
        _ => CValue::Arr(vec![]),
    };

    let mut rows = Vec::with_capacity(pkg_out.results.len());
    for (res, meta) in pkg_out.results.iter().zip(meta_rows.iter()) {
        let mut ro = BTreeMap::new();
        ro.insert("record_id".to_string(), c_str(&res.record_id));
        ro.insert("quantity_kind".to_string(), c_str(meta.1));
        ro.insert("determinism".to_string(), c_str(meta.2));
        ro.insert("packaged".to_string(), c_str(&meta.3));
        ro.insert("recomputed".to_string(), c_str(&meta.4));
        ro.insert("delta".to_string(), c_str(&meta.5));
        ro.insert("outcome".to_string(), c_str(res.outcome.as_str()));
        ro.insert("first_diff".to_string(), res.first_diff.map_or(CValue::Null, |f| c_str(f.as_str())));
        ro.insert("reason".to_string(), res.reason.as_ref().map_or(CValue::Null, |r| c_str(r.to_wire())));
        ro.insert("marginal".to_string(), c_bool(res.marginal));
        rows.push(CValue::Obj(ro));
    }

    let mut out = BTreeMap::new();
    out.insert("package_outcome".to_string(), c_str(pkg_out.outcome.as_str()));
    out.insert("rep1_version".to_string(), c_str(&pkg_out.rep1_version));
    out.insert("rep1_digest".to_string(), c_str(pkg_out.rep1_digest.as_str()));
    out.insert("rep1_production".to_string(), c_bool(pkg_out.rep1_production));
    out.insert("rep1_bounds".to_string(), rep1_bounds);
    out.insert("determinism".to_string(), c_str(det_str));
    out.insert("same_manifest".to_string(), c_bool(same_manifest));
    out.insert("same_platform_class".to_string(), c_bool(same_platform));
    out.insert("results".to_string(), CValue::Arr(rows));
    out.insert("report_digest".to_string(), c_str(report_digest.to_string()));
    out.insert("canonical_report_json".to_string(), c_str(canon_text));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 4. workbench.num_convert (KNP-1 Side-Preserving Rounding + Clean-Room ISO 286 Fits)
// ============================================================================

/// Clean-room ISO 286-1 geometric mean diameter D (mm) for standard nominal diameter steps up to 500 mm.
fn iso286_step_geom_mean(nom_mm: f64) -> Result<(f64, f64, f64), LabError> {
    const STEPS: [(f64, f64); 13] = [
        (1.0, 3.0),
        (3.0, 6.0),
        (6.0, 10.0),
        (10.0, 18.0),
        (18.0, 30.0),
        (30.0, 50.0),
        (50.0, 80.0),
        (80.0, 120.0),
        (120.0, 180.0),
        (180.0, 250.0),
        (250.0, 315.0),
        (315.0, 400.0),
        (400.0, 500.0),
    ];
    for &(lo, hi) in &STEPS {
        if nom_mm <= hi {
            return Ok((lo, hi, d0_sqrt(lo * hi)?));
        }
    }
    Err(LabError::new("param_out_of_range", "`nominal_mm` must be in [1, 500] mm"))
}

/// Clean-room formula-based ISO 286-1 IT grade width (um) from tolerance unit i = 0.45*D^(1/3) + 0.001*D.
fn iso286_it_um(d_geom: f64, grade: u8) -> Result<f64, LabError> {
    let i_um = 0.45 * d0_cbrt(d_geom)? + 0.001 * d_geom;
    let mult = match grade {
        6 => 10.0,
        7 => 16.0,
        8 => 25.0,
        9 => 40.0,
        11 => 100.0,
        _ => return Err(LabError::new("invalid_param", "unsupported IT grade")),
    };
    Ok((i_um * mult).round())
}

/// Clean-room formula-based ISO 286-1 hole-basis H-fit calculation (provisional interpretation).
fn compute_iso286_fit(nom_mm: f64, fit_code: &str) -> Result<BTreeMap<String, CValue>, LabError> {
    let (step_lo, step_hi, d_geom) = iso286_step_geom_mean(nom_mm)?;
    let (h_grade, s_letter, s_grade, description) = match fit_code {
        "H11/c11" => (11u8, "c", 11u8, "Loose running fit (large thermal clearance / agricultural shafts)"),
        "H9/d9" => (9, "d", 9, "Free running fit (wide tolerances, journal bearings)"),
        "H8/f7" => (8, "f", 7, "Close running fit (lubricated sliding journals)"),
        "H7/g6" => (7, "g", 6, "Sliding / location clearance fit (spigots, precision guides)"),
        "H7/h6" => (7, "h", 6, "Precision sliding fit (zero minimum clearance, removable pilots)"),
        "H7/js6" => (7, "js", 6, "Symmetric transition fit (hand-press locating dowels)"),
        "H7/k6" => (7, "k", 6, "Locational transition fit (gears, keyed couplings)"),
        "H7/n6" => (7, "n", 6, "Tight transition / light press fit (bearing races)"),
        "H7/p6" => (7, "p", 6, "Light interference / press fit (bushings, permanent pins)"),
        "H7/s6" => (7, "s", 6, "Medium drive interference fit (shrink-fit hubs)"),
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unsupported fit_code `{other}` (use H11/c11, H9/d9, H8/f7, H7/g6, H7/h6, H7/js6, H7/k6, H7/n6, H7/p6, or H7/s6)"),
            ));
        }
    };

    let it_h = iso286_it_um(d_geom, h_grade)?;
    let it_s = iso286_it_um(d_geom, s_grade)?;
    let hole_ei_um = 0.0;
    let hole_es_um = it_h;

    let it7 = iso286_it_um(d_geom, 7)?;
    let (shaft_ei_um, shaft_es_um) = match s_letter {
        "c" => {
            let es =
                if d_geom <= 40.0 { -(52.0 * d0_pow(d_geom, 0.2)?).round() } else { -(95.0 + 0.8 * d_geom).round() };
            (es - it_s, es)
        }
        "d" => {
            let es = -(16.0 * d0_pow(d_geom, 0.44)?).round();
            (es - it_s, es)
        }
        "f" => {
            let es = -(5.5 * d0_pow(d_geom, 0.41)?).round();
            (es - it_s, es)
        }
        "g" => {
            let es = -(2.5 * d0_pow(d_geom, 0.34)?).round();
            (es - it_s, es)
        }
        "h" => (-it_s, 0.0),
        "js" => (-(it_s * 0.5), it_s * 0.5),
        "k" => {
            let ei = (0.6 * d0_cbrt(d_geom)?).round();
            (ei, ei + it_s)
        }
        "n" => {
            let ei = (5.0 * d0_pow(d_geom, 0.34)?).round();
            (ei, ei + it_s)
        }
        "p" => {
            let ei = (it7 + 2.0 + 0.2 * d_geom).round();
            (ei, ei + it_s)
        }
        "s" => {
            let ei = (it7 + 14.0 + 0.4 * d_geom).round();
            (ei, ei + it_s)
        }
        _ => (0.0, 0.0),
    };

    let hole_min_mm = nom_mm + hole_ei_um * 1e-3;
    let hole_max_mm = nom_mm + hole_es_um * 1e-3;
    let shaft_min_mm = nom_mm + shaft_ei_um * 1e-3;
    let shaft_max_mm = nom_mm + shaft_es_um * 1e-3;

    // Clearance = Hole - Shaft. Negative values indicate interference.
    let min_clear_um = hole_ei_um - shaft_es_um;
    let max_clear_um = hole_es_um - shaft_ei_um;
    let fit_class = if min_clear_um >= 0.0 {
        "Clearance Fit"
    } else if max_clear_um <= 0.0 {
        "Interference Fit"
    } else {
        "Transition Fit"
    };

    let mut m = BTreeMap::new();
    m.insert("fit_code".to_string(), c_str(fit_code));
    m.insert("description".to_string(), c_str(description));
    m.insert("standards_ref".to_string(), c_str("ISO 286-1:2010; ISO 286-2:2010 (formula-based, provisional)"));
    m.insert("nominal_mm".to_string(), c_f64(nom_mm)?);
    m.insert("diameter_band_mm".to_string(), c_str(format!("{step_lo:.0} .. {step_hi:.0} mm")));
    m.insert("geom_mean_mm".to_string(), c_f64(d_geom)?);
    m.insert("hole_ei_um".to_string(), c_f64(hole_ei_um)?);
    m.insert("hole_es_um".to_string(), c_f64(hole_es_um)?);
    m.insert("hole_min_mm".to_string(), c_f64(hole_min_mm)?);
    m.insert("hole_max_mm".to_string(), c_f64(hole_max_mm)?);
    m.insert("shaft_ei_um".to_string(), c_f64(shaft_ei_um)?);
    m.insert("shaft_es_um".to_string(), c_f64(shaft_es_um)?);
    m.insert("shaft_min_mm".to_string(), c_f64(shaft_min_mm)?);
    m.insert("shaft_max_mm".to_string(), c_f64(shaft_max_mm)?);
    m.insert("min_clearance_um".to_string(), c_f64(min_clear_um)?);
    m.insert("max_clearance_um".to_string(), c_f64(max_clear_um)?);
    m.insert("fit_class".to_string(), c_str(fit_class));
    Ok(m)
}

/// Executes `fid-num::fmt` side-preserving rounding across exact units (`m`, `mm`, `um`, `in` or
/// `rad`, `deg`, `dms`) plus `fmt.hexbits@1`, and computes clean-room ISO 286 Hole/Shaft fits.
pub fn num_convert(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let mode = opt_str(params, "mode")?.unwrap_or("length");
    let value = opt_f64(params, "value")?.unwrap_or(25.00004);
    let decimals_u64 = opt_u64(params, "decimals")?.unwrap_or(3);
    if decimals_u64 > 10 {
        return Err(LabError::new("param_out_of_range", "`decimals` must be in 0..=10"));
    }
    let decimals = decimals_u64 as u8;
    let lower_opt = opt_f64(params, "lower_limit")?;
    let upper_opt = opt_f64(params, "upper_limit")?;
    let nom_mm = opt_f64(params, "nominal_mm")?.unwrap_or(25.0);
    let fit_code = opt_str(params, "fit_code")?.unwrap_or("H7/g6");

    if !(1.0..=500.0).contains(&nom_mm) {
        return Err(LabError::new("param_out_of_range", "`nominal_mm` must be in [1, 500] mm"));
    }
    if value.abs() > 1e6 {
        return Err(LabError::new("param_out_of_range", "`value` magnitude must be <= 1e6"));
    }
    if lower_opt.is_some_and(|v| v.abs() > 1e6) || upper_opt.is_some_and(|v| v.abs() > 1e6) {
        return Err(LabError::new("param_out_of_range", "`lower_limit` and `upper_limit` magnitude must be <= 1e6"));
    }
    if let (Some(lo), Some(hi)) = (lower_opt, upper_opt) {
        if lo > hi {
            return Err(LabError::new("invalid_param", "`lower_limit` must be <= `upper_limit`"));
        }
    }

    let (si_val, formatter_id, unit_list, primary_unit, limits_si): (f64, FormatterId, &[Unit], Unit, Option<Limits>) =
        match mode {
            "length" => {
                let si = value * 1e-3;
                let lo = match lower_opt {
                    Some(v) => Some(dec_from_f64(v * 1e-3, 12)?),
                    None => None,
                };
                let hi = match upper_opt {
                    Some(v) => Some(dec_from_f64(v * 1e-3, 12)?),
                    None => None,
                };
                let lims = if lo.is_some() || hi.is_some() { Some(Limits { lower: lo, upper: hi }) } else { None };
                (si, FormatterId::LENGTH_V1, &[Unit::Mm, Unit::Um, Unit::In, Unit::M], Unit::Mm, lims)
            }
            "angle" => {
                let si = value * (core::f64::consts::PI / 180.0);
                let lo = match lower_opt {
                    Some(v) => Some(dec_from_f64(v, 9)?),
                    None => None,
                };
                let hi = match upper_opt {
                    Some(v) => Some(dec_from_f64(v, 9)?),
                    None => None,
                };
                let lims = if lo.is_some() || hi.is_some() { Some(Limits { lower: lo, upper: hi }) } else { None };
                (si, FormatterId::ANGLE_V1, &[Unit::Deg, Unit::Dms, Unit::Rad], Unit::Deg, lims)
            }
            other => {
                return Err(LabError::new("invalid_param", format!("unknown mode `{other}` (use length or angle)")));
            }
        };

    let mut conversions = Vec::with_capacity(unit_list.len());
    let mut primary_rep: Option<Reported> = None;
    for &u in unit_list {
        let lims_for_u = if mode == "angle" && u == Unit::Rad { None } else { limits_si };
        let spec = FormatSpec {
            formatter: formatter_id,
            unit: u,
            precision: Precision::Decimals(decimals),
            limits: lims_for_u,
        };
        let rep = fmt_kernel(si_val, &spec).map_err(|e| LabError::new("format_error", e.to_string()))?;
        if u == primary_unit {
            primary_rep = Some(rep.clone());
        }
        let mut co = BTreeMap::new();
        co.insert("unit".to_string(), c_str(u.symbol()));
        co.insert("formatted".to_string(), c_str(&rep.value));
        co.insert("factor".to_string(), c_str(rep.exact_conversion.factor));
        co.insert("side".to_string(), c_str(rep.side.name()));
        co.insert("digits_added".to_string(), c_u64(u64::from(rep.digits_added))?);
        co.insert("tie_at_max_precision".to_string(), c_bool(rep.tie_at_max_precision));
        co.insert(
            "pi_enclosure".to_string(),
            rep.exact_conversion.pi_enclosure.map_or(CValue::Null, |p| CValue::Num(f64::from(p))),
        );
        conversions.push(CValue::Obj(co));
    }

    let hexbits = fmt_hexbits(si_val).map_err(|e| LabError::new("hexbits_error", e.to_string()))?;
    let naive_str = format!("{value:.prec$}", prec = decimals as usize);
    let primary = primary_rep.ok_or_else(|| LabError::new("internal_error", "missing primary unit report"))?;
    let naive_masks_violation =
        matches!(primary.side, SideOutcome::AboveUpper | SideOutcome::BelowLower) && primary.digits_added > 0;

    let iso_fit = compute_iso286_fit(nom_mm, fit_code)?;

    let mut out = BTreeMap::new();
    out.insert("mode".to_string(), c_str(mode));
    out.insert("formatter".to_string(), c_str(formatter_id.to_string()));
    out.insert("input_value".to_string(), c_f64(value)?);
    out.insert("si_value".to_string(), c_f64(si_val)?);
    out.insert("si_hexbits".to_string(), c_str(hexbits));
    out.insert("decimals".to_string(), c_u64(u64::from(decimals))?);
    out.insert("naive_fixed_string".to_string(), c_str(naive_str));
    out.insert("knp1_primary_string".to_string(), c_str(&primary.value));
    out.insert("knp1_side".to_string(), c_str(primary.side.name()));
    out.insert("knp1_digits_added".to_string(), c_u64(u64::from(primary.digits_added))?);
    out.insert("naive_masks_violation".to_string(), c_bool(naive_masks_violation));
    out.insert("conversions".to_string(), CValue::Arr(conversions));
    out.insert("iso286".to_string(), CValue::Obj(iso_fit));
    Ok(CValue::Obj(out))
}

// ============================================================================
// 5. workbench.fai_export (AS9102 / PPAP Batch FAI Pack up to 50 Balloons)
// ============================================================================

struct FaiRowSpec {
    balloon: u32,
    name: String,
    nominal_mm: f64,
    lsl_mm: f64,
    usl_mm: f64,
    measured_mm: f64,
    u_um: f64,
}

fn fai_preset_rows(preset: &str) -> Result<(&'static str, &'static str, &'static str, Vec<FaiRowSpec>), LabError> {
    let mk = |b: u32, n: &str, nom: f64, lsl: f64, usl: f64, meas: f64, u: f64| FaiRowSpec {
        balloon: b,
        name: n.to_string(),
        nominal_mm: nom,
        lsl_mm: lsl,
        usl_mm: usl,
        measured_mm: meas,
        u_um: u,
    };
    match preset {
        "aerospace_manifold_16" => Ok((
            "MM-AERO-410",
            "Rev D",
            "SN-2026-041",
            vec![
                mk(1, "Datum A Flatness", 0.000, 0.000, 0.015, 0.0064, 1.2),
                mk(2, "Main Valve Bore Dia", 25.000, 25.000, 25.021, 25.0112, 1.5),
                mk(3, "Port A Thread Minor Dia", 14.000, 13.950, 14.050, 14.0080, 2.0),
                mk(4, "Port B Thread Minor Dia", 14.000, 13.950, 14.050, 13.9945, 2.0),
                mk(5, "Main Bore Perpendicularity | A", 0.000, 0.000, 0.025, 0.0135, 1.6),
                mk(6, "Main Bore Position | A | B | C", 0.000, 0.000, 0.050, 0.0282, 2.1),
                mk(7, "Bolt Circle Pitch Dia", 64.000, 63.950, 64.050, 64.0110, 2.4),
                mk(8, "Mount Hole 1 Dia", 8.000, 8.000, 8.022, 8.0094, 1.3),
                mk(9, "Mount Hole 2 Dia", 8.000, 8.000, 8.022, 8.0118, 1.3),
                mk(10, "Mount Hole 3 Dia", 8.000, 8.000, 8.022, 8.0081, 1.3),
                mk(11, "Mount Hole 4 Dia", 8.000, 8.000, 8.022, 8.0146, 1.3),
                mk(12, "Flange Thickness", 12.500, 12.450, 12.550, 12.5042, 1.8),
                mk(13, "O-Ring Groove Depth", 2.400, 2.350, 2.450, 2.4110, 1.7),
                mk(14, "O-Ring Groove Width", 3.600, 3.550, 3.650, 3.6195, 1.7),
                mk(15, "Overall Housing Length", 95.000, 94.900, 95.100, 95.0180, 2.5),
                mk(16, "Seal Face Parallelism | A", 0.000, 0.000, 0.020, 0.0188, 1.5),
            ],
        )),
        "ev_stator_housing_24" => {
            let mut rows = vec![
                mk(1, "Stator Bore ID (Top)", 180.000, 179.975, 180.025, 180.0042, 2.8),
                mk(2, "Stator Bore ID (Mid)", 180.000, 179.975, 180.025, 180.0098, 2.8),
                mk(3, "Stator Bore ID (Bot)", 180.000, 179.975, 180.025, 179.9965, 2.8),
                mk(4, "Stator Bore Cylindricity", 0.000, 0.000, 0.030, 0.0174, 2.2),
                mk(5, "Bearing Journal A Dia", 52.000, 51.993, 52.012, 52.0031, 1.6),
                mk(6, "Bearing Journal B Dia", 52.000, 51.993, 52.012, 52.0056, 1.6),
                mk(7, "Journal Coaxiality | A", 0.000, 0.000, 0.020, 0.0112, 1.9),
                mk(8, "Coolant Jacket Wall Min", 4.500, 4.300, 4.700, 4.5420, 3.0),
                mk(9, "End-Bell Register Pilot", 196.000, 195.970, 196.030, 196.0125, 2.6),
                mk(10, "End-Bell Face Flatness", 0.000, 0.000, 0.025, 0.0148, 1.8),
                mk(11, "Inverter Pad Flatness", 0.000, 0.000, 0.040, 0.0221, 2.0),
                mk(12, "Inverter Pad Height", 112.000, 111.920, 112.080, 112.0150, 2.5),
            ];
            for h in 1..=12u32 {
                let meas = if h == 9 { 10.0265 } else { 10.004 + (h as f64) * 0.0012 };
                rows.push(mk(12 + h, &format!("End-Bell Bolt Hole #{h} Dia"), 10.000, 10.000, 10.022, meas, 1.4));
            }
            Ok(("MM-EV-ST900", "Rev B", "SN-EV-0092", rows))
        }
        "medical_implant_12" => Ok((
            "MM-MED-TI64",
            "Rev A",
            "LOT-26-108",
            vec![
                mk(1, "Taper Neck Cone Half-Angle (mm eq)", 12.700, 12.690, 12.710, 12.7014, 0.9),
                mk(2, "Taper Major Diameter", 13.850, 13.835, 13.865, 13.8492, 0.8),
                mk(3, "Taper Straightness", 0.000, 0.000, 0.008, 0.0031, 0.7),
                mk(4, "Head Spherical Dia", 32.000, 31.992, 32.008, 31.9996, 0.8),
                mk(5, "Head Sphericity (MZ)", 0.000, 0.000, 0.006, 0.0024, 0.6),
                mk(6, "Stem Collar Thickness", 4.200, 4.170, 4.230, 4.2045, 1.1),
                mk(7, "Distal Tip Radius", 5.500, 5.460, 5.540, 5.4980, 1.2),
                mk(8, "Stem Profile Bilateral", 0.000, 0.000, 0.060, 0.0312, 1.5),
                mk(9, "Locking Screw Hole 1 Dia", 3.500, 3.490, 3.515, 3.5038, 0.9),
                mk(10, "Locking Screw Hole 2 Dia", 3.500, 3.490, 3.515, 3.5021, 0.9),
                mk(11, "Hole 1 True Position | A | B", 0.000, 0.000, 0.030, 0.0145, 1.0),
                mk(12, "Overall Implant Length", 142.000, 141.850, 142.150, 142.0120, 1.8),
            ],
        )),
        other => Err(LabError::new(
            "invalid_preset",
            format!(
                "unknown FAI preset `{other}` (use aerospace_manifold_16, ev_stator_housing_24, or medical_implant_12)"
            ),
        )),
    }
}

fn split_csv_row(line: &str, line_no: usize) -> Result<Vec<String>, LabError> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while matches!(chars.peek(), Some(' ' | '\t')) {
            chars.next();
        }
        if matches!(chars.peek(), Some('"')) {
            chars.next();
            let mut field = String::new();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '"' {
                    if matches!(chars.peek(), Some('"')) {
                        chars.next();
                        field.push('"');
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    field.push(c);
                }
            }
            if !closed {
                return Err(LabError::new("invalid_csv", format!("line {line_no}: unterminated quoted CSV field")));
            }
            while matches!(chars.peek(), Some(' ' | '\t')) {
                chars.next();
            }
            out.push(field.trim().to_string());
            match chars.next() {
                Some(',') => continue,
                None => break,
                Some(_) => {
                    return Err(LabError::new(
                        "invalid_csv",
                        format!("line {line_no}: unexpected character after closing quote"),
                    ));
                }
            }
        } else {
            let mut field = String::new();
            let mut saw_comma = false;
            for c in chars.by_ref() {
                if c == ',' {
                    saw_comma = true;
                    break;
                }
                field.push(c);
            }
            out.push(field.trim().to_string());
            if !saw_comma {
                break;
            }
        }
    }
    Ok(out)
}

fn parse_custom_fai_csv(raw: &str) -> Result<Vec<FaiRowSpec>, LabError> {
    let mut rows = Vec::new();
    let mut skipped_header = false;
    let mut seen_balloons = BTreeSet::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts = split_csv_row(trimmed, idx + 1)?;
        if rows.is_empty()
            && !skipped_header
            && parts.first().is_some_and(|p| p.eq_ignore_ascii_case("balloon") || p.eq_ignore_ascii_case("name"))
        {
            skipped_header = true;
            continue;
        }
        if !(6..=7).contains(&parts.len()) {
            return Err(LabError::new(
                "invalid_csv",
                format!(
                    "line {}: expected 6 or 7 columns (`balloon,name,nominal_mm,lsl_mm,usl_mm,measured_mm[,u_um]`)",
                    idx + 1
                ),
            ));
        }
        if rows.len() >= MAX_FAI_BALLOONS {
            return Err(LabError::new(
                "too_many_balloons",
                format!("batch FAI supports at most {MAX_FAI_BALLOONS} balloons"),
            ));
        }
        let balloon: u32 = parts[0]
            .parse()
            .map_err(|_| LabError::new("invalid_csv", format!("line {}: invalid balloon number", idx + 1)))?;
        if balloon == 0 {
            return Err(LabError::new("invalid_csv", format!("line {}: balloon number must be >= 1", idx + 1)));
        }
        if !seen_balloons.insert(balloon) {
            return Err(LabError::new("invalid_csv", format!("line {}: duplicate balloon number {balloon}", idx + 1)));
        }
        let name = sanitize_meta(&parts[1], "Characteristic");
        let parse_num = |col: usize, lbl: &str| -> Result<f64, LabError> {
            let v: f64 = parts[col]
                .parse()
                .map_err(|_| LabError::new("invalid_csv", format!("line {}: invalid {lbl}", idx + 1)))?;
            if !v.is_finite() || v.abs() > 1e5 {
                return Err(LabError::new("invalid_csv", format!("line {}: {lbl} out of range", idx + 1)));
            }
            Ok(v)
        };
        let nominal_mm = parse_num(2, "nominal_mm")?;
        let lsl_mm = parse_num(3, "lsl_mm")?;
        let usl_mm = parse_num(4, "usl_mm")?;
        let measured_mm = parse_num(5, "measured_mm")?;
        let u_um = if parts.len() == 7 && !parts[6].is_empty() { parse_num(6, "u_um")? } else { 1.5 };
        if lsl_mm > usl_mm {
            return Err(LabError::new("invalid_csv", format!("line {}: lsl_mm > usl_mm", idx + 1)));
        }
        if !(0.0..=500.0).contains(&u_um) {
            return Err(LabError::new("invalid_csv", format!("line {}: u_um must be in [0, 500]", idx + 1)));
        }
        rows.push(FaiRowSpec { balloon, name, nominal_mm, lsl_mm, usl_mm, measured_mm, u_um });
    }
    if rows.is_empty() {
        return Err(LabError::new("invalid_csv", "CSV contains zero characteristic rows"));
    }
    Ok(rows)
}

fn build_uec1_stmt(u_std_m: f64) -> Result<UncertaintyStatement, LabError> {
    let zero_digest = Digest::parse("sha256:0000000000000000000000000000000000000000000000000000000000000000")
        .map_err(|e| LabError::new("digest_error", e.to_string()))?;
    let mut sp = StatementParts::new(EvidenceClass::Uec1);
    sp.method = Some(UncMethod::Lpu);
    sp.unit = Some("si:m".to_string());
    sp.u_std = Some(u_std_m);
    sp.expanded = Some(Expanded { value: 2.0 * u_std_m, k: 2.0 });
    sp.model = Some(ModelRef { id: "um:workbench.fai".to_string(), semver: "1.0.0".to_string(), digest: zero_digest });
    sp.sources = vec![SourceRef {
        id: "workbench-fai-declared-u".to_string(),
        kind: SourceKind::Declared,
        digest: zero_digest,
        unverified: true,
    }];
    sp.lpu_validated_by_mc = None;
    sp.provenance = Provenance::default();
    UncertaintyStatement::new(sp).map_err(|e| LabError::new("stmt_error", e.to_string()))
}

fn build_uec0_stmt() -> Result<UncertaintyStatement, LabError> {
    let mut parts = StatementParts::new(EvidenceClass::Uec0);
    parts.uec0_reason = Some(Uec0Reason::UMissing);
    UncertaintyStatement::new(parts).map_err(|e| LabError::new("stmt_error", e.to_string()))
}

fn fai_outcome_str(o: &Outcome) -> &'static str {
    match o {
        Outcome::Conforms => "CONFORMS",
        Outcome::Nonconforms => "NONCONFORMS",
        Outcome::Indeterminate => "INDETERMINATE",
        Outcome::NotDecidable(_) => "NOT_DECIDABLE",
    }
}

fn fai_outcome_pdf(o: &Outcome) -> &'static str {
    match o {
        Outcome::Conforms => "conforms",
        Outcome::Nonconforms => "nonconforms",
        Outcome::Indeterminate => "indeterminate",
        Outcome::NotDecidable(_) => "not_decidable",
    }
}

/// Evaluates a multi-balloon AS9102 / PPAP First-Article Inspection batch (up to 50 balloons),
/// producing deterministic multi-page PDF (`fid-report-pdf`), AS9102 Form 3 CSV, canonical JSON,
/// and a fail-closed verified `fid-pkg` Result Package `.zip`.
pub fn fai_export(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("aerospace_manifold_16");
    let rule_mode = opt_str(params, "rule")?.unwrap_or("iso_guard_band");
    let custom_csv = opt_str(params, "rows_csv")?;

    let (def_pn, def_rev, def_sn, preset_rows) = fai_preset_rows(preset)?;
    let part_number = sanitize_meta(opt_str(params, "part_number")?.unwrap_or(def_pn), def_pn);
    let revision = sanitize_meta(opt_str(params, "revision")?.unwrap_or(def_rev), def_rev);
    let serial_number = sanitize_meta(opt_str(params, "serial_number")?.unwrap_or(def_sn), def_sn);

    let rows = match custom_csv {
        Some(raw) => parse_custom_fai_csv(raw)?,
        None => preset_rows,
    };

    let rule_ref_str = match rule_mode {
        "simple_acceptance" => "dr:simple-acceptance@1",
        "iso_guard_band" => "dr:guard-band(r=1)@1",
        "guard_band_0_5" => "dr:guard-band(r=0.5)@1",
        other => {
            return Err(LabError::new(
                "invalid_param",
                format!("unknown rule `{other}` (use simple_acceptance, iso_guard_band, or guard_band_0_5)"),
            ));
        }
    };

    let catalog = Catalog::builtin().map_err(|e| LabError::new("catalog_error", e.to_string()))?;
    let rref = RuleRef::parse(rule_ref_str).map_err(|e| LabError::new("invalid_rule", e.to_string()))?;
    let rule = catalog.resolve(&rref).map_err(|e| LabError::new("rule_not_found", e.to_string()))?;
    let warn_ratio = Decimal::parse(DEFAULT_WARN_RATIO).map_err(|e| LabError::new("dec_error", e.to_string()))?;

    let mut eval_rows: Vec<CValue> = Vec::with_capacity(rows.len());
    let mut pdf_rows: Vec<CValue> = Vec::with_capacity(rows.len());
    let mut form3_csv = String::from(
        "balloon,part_number,revision,serial_number,characteristic,nominal_mm,lsl_mm,usl_mm,measured_mm,deviation_mm,u_std_um,side,outcome,rule_id,uec\n",
    );
    let mut input_csv = String::from("balloon,name,nominal_mm,lsl_mm,usl_mm,measured_mm,u_um\n");
    let mut conforms_n = 0usize;
    let mut nonconforms_n = 0usize;
    let mut indet_n = 0usize;
    let mut not_dec_n = 0usize;

    let cell_text = |s: &str| -> CValue {
        let mut o = BTreeMap::new();
        o.insert("kind".to_string(), c_str("text"));
        o.insert("text".to_string(), c_str(s));
        CValue::Obj(o)
    };

    for r in &rows {
        let _ = writeln!(
            input_csv,
            "{},{},{:.4},{:.4},{:.4},{:.4},{:.2}",
            r.balloon,
            csv_cell(&r.name),
            r.nominal_mm,
            r.lsl_mm,
            r.usl_mm,
            r.measured_mm,
            r.u_um
        );

        let val_m = r.measured_mm * 1e-3;
        let one_sided_zero = r.nominal_mm == 0.0 && r.lsl_mm == 0.0 && r.usl_mm > 0.0;
        let lsl_opt =
            if one_sided_zero && r.measured_mm >= 0.0 { None } else { Some(dec_from_f64(r.lsl_mm * 1e-3, 12)?) };
        let usl_dec = dec_from_f64(r.usl_mm * 1e-3, 12)?;
        let fspec = FormatSpec {
            formatter: FormatterId::LENGTH_V1,
            unit: Unit::Mm,
            precision: Precision::Decimals(4),
            limits: Some(Limits { lower: lsl_opt, upper: Some(usl_dec) }),
        };
        let rep = fmt_kernel(val_m, &fspec).map_err(|e| LabError::new("format_error", e.to_string()))?;

        // Always attach UEC-1 when declared u_um > 0 (even under simple_acceptance, because
        // fid-kdec treats UEC-0 as NOT_DECIDABLE(u_missing) under all rules).
        let stmt = if r.u_um > 0.0 { build_uec1_stmt(r.u_um * 1e-6)? } else { build_uec0_stmt()? };
        let tol = Tolerance { lsl: lsl_opt, usl: Some(usl_dec), unit: "si:m".to_string() };
        let dec_rec =
            kdec_evaluate(&EvalInput { value: val_m, statement: &stmt, tolerance: &tol, rule: &rule, warn_ratio })
                .map_err(|e| LabError::new("eval_error", e.to_string()))?;

        let outcome = dec_rec.outcome();
        match outcome {
            Outcome::Conforms => conforms_n += 1,
            Outcome::Nonconforms => nonconforms_n += 1,
            Outcome::Indeterminate => indet_n += 1,
            Outcome::NotDecidable(_) => not_dec_n += 1,
        }
        let uec_lbl = if r.u_um > 0.0 { "UEC-1" } else { "UEC-0" };
        let dev_mm = r.measured_mm - r.nominal_mm;

        let _ = writeln!(
            form3_csv,
            "{},{},{},{},{},{:.4},{:.4},{:.4},{},{:.4},{:.2},{},{},{},{}",
            r.balloon,
            csv_cell(&part_number),
            csv_cell(&revision),
            csv_cell(&serial_number),
            csv_cell(&r.name),
            r.nominal_mm,
            r.lsl_mm,
            r.usl_mm,
            csv_cell(&rep.value),
            dev_mm,
            r.u_um,
            rep.side.name(),
            fai_outcome_str(&outcome),
            rule_ref_str,
            uec_lbl,
        );

        let mut val_cell = BTreeMap::new();
        val_cell.insert("canonical".to_string(), c_str(&rep.value));
        val_cell.insert("display".to_string(), c_str(&rep.value));
        val_cell.insert("formatter".to_string(), c_str("fmt.length@1"));
        val_cell.insert("labels".to_string(), CValue::Arr(vec![c_str(uec_lbl)]));
        val_cell.insert("markers".to_string(), CValue::Arr(vec![]));
        val_cell.insert("side".to_string(), c_str(rep.side.name()));
        val_cell.insert("unit".to_string(), c_str("mm"));
        let mut vc_wrap = BTreeMap::new();
        vc_wrap.insert("kind".to_string(), c_str("value"));
        vc_wrap.insert("value".to_string(), CValue::Obj(val_cell));

        let mut oc_cell = BTreeMap::new();
        oc_cell.insert("labels".to_string(), CValue::Arr(vec![c_str(uec_lbl)]));
        oc_cell.insert("rule".to_string(), c_str(rule_ref_str));
        oc_cell.insert("text".to_string(), c_str(fai_outcome_pdf(&outcome)));
        let mut oc_wrap = BTreeMap::new();
        oc_wrap.insert("kind".to_string(), c_str("outcome"));
        oc_wrap.insert("outcome".to_string(), CValue::Obj(oc_cell));

        let limit_text = if one_sided_zero {
            format!("<= {:.3} mm", r.usl_mm)
        } else {
            format!("{:.3} .. {:.3} mm", r.lsl_mm, r.usl_mm)
        };
        pdf_rows.push(CValue::Arr(vec![
            cell_text(&format!("#{}", r.balloon)),
            cell_text(&r.name),
            cell_text(&limit_text),
            CValue::Obj(vc_wrap),
            CValue::Obj(oc_wrap),
        ]));

        let mut ro = BTreeMap::new();
        ro.insert("balloon".to_string(), c_u64(u64::from(r.balloon))?);
        ro.insert("name".to_string(), c_str(&r.name));
        ro.insert("nominal_mm".to_string(), c_f64(r.nominal_mm)?);
        ro.insert("lsl_mm".to_string(), c_f64(r.lsl_mm)?);
        ro.insert("usl_mm".to_string(), c_f64(r.usl_mm)?);
        ro.insert("measured_mm".to_string(), c_f64(r.measured_mm)?);
        ro.insert("formatted_mm".to_string(), c_str(&rep.value));
        ro.insert("deviation_mm".to_string(), c_f64(dev_mm)?);
        ro.insert("u_um".to_string(), c_f64(r.u_um)?);
        ro.insert("side".to_string(), c_str(rep.side.name()));
        ro.insert("digits_added".to_string(), c_u64(u64::from(rep.digits_added))?);
        ro.insert("outcome".to_string(), c_str(fai_outcome_str(&outcome)));
        ro.insert("uec".to_string(), c_str(uec_lbl));
        eval_rows.push(CValue::Obj(ro));
    }

    let overall_verdict = if nonconforms_n > 0 {
        "NONCONFORMS"
    } else if not_dec_n > 0 {
        "NOT_DECIDABLE"
    } else if indet_n > 0 {
        "INDETERMINATE"
    } else {
        "CONFORMS"
    };

    let mut records_obj = BTreeMap::new();
    records_obj.insert("part_number".to_string(), c_str(&part_number));
    records_obj.insert("revision".to_string(), c_str(&revision));
    records_obj.insert("serial_number".to_string(), c_str(&serial_number));
    records_obj.insert("rule_id".to_string(), c_str(rule_ref_str));
    records_obj.insert("overall_verdict".to_string(), c_str(overall_verdict));
    records_obj.insert("characteristics".to_string(), CValue::Arr(eval_rows.clone()));
    let records_bytes = canon_bytes(&CValue::Obj(records_obj))?;
    let records_digest = sha256_digest(&records_bytes)?;

    // Build deterministic multi-page PDF via fid-report-pdf (automatic row pagination!).
    let text_block = |id: &str, key: &str, text: &str| -> CValue {
        let mut payload = BTreeMap::new();
        payload.insert("key".to_string(), c_str(key));
        payload.insert("schema".to_string(), c_str("resolved_text@1"));
        payload.insert("text".to_string(), c_str(text));
        let mut blk = BTreeMap::new();
        blk.insert("frame".to_string(), CValue::Null);
        blk.insert("id".to_string(), c_str(id));
        blk.insert("kind".to_string(), c_str("text"));
        blk.insert("kind_version".to_string(), c_str("1"));
        blk.insert("payload".to_string(), CValue::Obj(payload));
        CValue::Obj(blk)
    };
    let mut table_payload = BTreeMap::new();
    table_payload.insert(
        "header".to_string(),
        CValue::Arr(vec![
            c_str("Balloon"),
            c_str("Characteristic"),
            c_str("Limits"),
            c_str("Measured"),
            c_str("Outcome"),
        ]),
    );
    table_payload.insert("rows".to_string(), CValue::Arr(pdf_rows));
    table_payload.insert("schema".to_string(), c_str("resolved_table@1"));
    let mut table_blk = BTreeMap::new();
    table_blk.insert("frame".to_string(), CValue::Null);
    table_blk.insert("id".to_string(), c_str("blk-fai-table"));
    table_blk.insert("kind".to_string(), c_str("table"));
    table_blk.insert("kind_version".to_string(), c_str("1"));
    table_blk.insert("payload".to_string(), CValue::Obj(table_payload));

    let header_summary = format!(
        "Part: {part_number}  Rev: {revision}  Serial: {serial_number}  Rule: {rule_ref_str}  Balloons: {}  Overall: {overall_verdict}",
        rows.len()
    );
    let prov_summary = format!(
        "Deterministic AS9102 / PPAP Form 3 PDF rendered by fid-report-pdf. Evaluated with fid-num fmt.length@1 & fid-kdec {rule_ref_str}. Records SHA-256: {records_digest}"
    );
    let mut page = BTreeMap::new();
    page.insert(
        "blocks".to_string(),
        CValue::Arr(vec![
            text_block(
                "blk-title",
                "rpt.fai.heading",
                "Metrology Maven Batch First-Article Inspection Report (AS9102 Form 3)",
            ),
            text_block("blk-meta", "rpt.fai.meta", &header_summary),
            CValue::Obj(table_blk),
            text_block("blk-prov", "rpt.fai.prov", &prov_summary),
        ]),
    );
    page.insert("id".to_string(), c_str("page-1"));
    let mut report_root = BTreeMap::new();
    report_root.insert("digest".to_string(), c_str(records_digest.to_string()));
    report_root.insert("pages".to_string(), CValue::Arr(vec![CValue::Obj(page)]));
    report_root.insert("schema".to_string(), c_str("resolved_report@1"));
    report_root.insert("schema_version".to_string(), c_str("1"));
    let report_cval = CValue::Obj(report_root);
    let report_digest = sha256_digest(&canon_bytes(&report_cval)?)?;

    let fonts = FontSet::bundled().map_err(|e| LabError::new("pdf_font_error", e.to_string()))?;
    let layout = lay_out(&report_cval, &Setup::default(), &fonts)
        .map_err(|e| LabError::new("pdf_layout_error", e.to_string()))?;
    let pdf_pages = layout.pages.len();
    let mut pdf_meta = BTreeMap::new();
    pdf_meta.insert("format".to_string(), c_str("metrologymaven.fai.pdf/1"));
    pdf_meta.insert("part_number".to_string(), c_str(&part_number));
    pdf_meta.insert("records_digest".to_string(), c_str(records_digest.to_string()));
    pdf_meta.insert("revision".to_string(), c_str(&revision));
    pdf_meta.insert("serial_number".to_string(), c_str(&serial_number));
    let pdf_meta_bytes = canon_bytes(&CValue::Obj(pdf_meta))?;
    let pdf_meta_str = std::str::from_utf8(&pdf_meta_bytes).map_err(|e| LabError::new("utf8_error", e.to_string()))?;
    let pdf_bytes = write_pdf(&layout, &fonts, &report_digest, pdf_meta_str)
        .map_err(|e| LabError::new("pdf_write_error", e.to_string()))?;
    let pdf_digest = sha256_digest(&pdf_bytes)?;

    // Build and verify deterministic fid-pkg Result Package ZIP.
    let mk_member = |path: &str, media: &str, body: Vec<u8>| -> Result<MemberInput, LabError> {
        let p = PkgPath::parse(path).map_err(|e| LabError::new("pkg_path_error", e.to_string()))?;
        Ok(MemberInput { path: p, media_type: media.to_string(), body })
    };
    let mut prof_obj = BTreeMap::new();
    prof_obj.insert("part_number".to_string(), c_str(&part_number));
    prof_obj.insert("revision".to_string(), c_str(&revision));
    prof_obj.insert("rule_id".to_string(), c_str(rule_ref_str));
    let profile_bytes = canon_bytes(&CValue::Obj(prof_obj))?;
    let mut kern_obj = BTreeMap::new();
    kern_obj.insert(
        "crates".to_string(),
        CValue::Arr(vec![c_str("fid-num"), c_str("fid-kdec"), c_str("fid-report-pdf"), c_str("fid-pkg")]),
    );
    let kernel_bytes = canon_bytes(&CValue::Obj(kern_obj))?;
    let mk_jrn_entry =
        |seq: u64, cmd: &str, prev_hash: Option<Digest>, res_digest: Digest| -> Result<(CValue, Digest), LabError> {
            let mut payload = BTreeMap::new();
            payload.insert("command_id".to_string(), c_str(cmd));
            payload.insert(
                "prev_hash".to_string(),
                match prev_hash {
                    Some(h) => c_str(h.to_string()),
                    None => CValue::Null,
                },
            );
            payload.insert("result_digest".to_string(), c_str(res_digest.to_string()));
            payload.insert("seq".to_string(), c_u64(seq)?);
            let entry_hash = sha256_digest(&canon_bytes(&CValue::Obj(payload.clone()))?)?;
            payload.insert("entry_hash".to_string(), c_str(entry_hash.to_string()));
            Ok((CValue::Obj(payload), entry_hash))
        };
    let (j1, h1) = mk_jrn_entry(1, "fai.evaluate_balloons@1", None, records_digest)?;
    let (j2, _h2) = mk_jrn_entry(2, "fai.export_artifacts@1", Some(h1), pdf_digest)?;
    let journal_bytes = canon_bytes(&CValue::Arr(vec![j1, j2]))?;

    let pkg_input = PackageInput {
        created_by: format!("fid-guide-wasm/{}", env!("CARGO_PKG_VERSION")),
        evidence_tier: EvidenceTier::Results,
        profile_digest: sha256_digest(&profile_bytes)?,
        kernel_manifest_digest: sha256_digest(&kernel_bytes)?,
        result_count: rows.len() as u64,
        members: vec![
            mk_member("journal/events.json", "application/json", journal_bytes)?,
            mk_member("kernel/algorithms.json", "application/json", kernel_bytes)?,
            mk_member("profile/spec.json", "application/json", profile_bytes)?,
            mk_member("results/form3.csv", "text/csv", form3_csv.as_bytes().to_vec())?,
            mk_member("results/inspection.pdf", "application/pdf", pdf_bytes.clone())?,
            mk_member("results/records.json", "application/json", records_bytes.clone())?,
        ],
    };
    let built = build_package(&pkg_input).map_err(|e| LabError::new("pkg_build_error", e.to_string()))?;
    let verified_members =
        PackageReader::verify_bytes(&built.container).map_err(|e| LabError::new("pkg_verify_error", e.to_string()))?;
    let pkg_digest = sha256_digest(&built.container)?;

    let mut out = BTreeMap::new();
    out.insert("part_number".to_string(), c_str(part_number));
    out.insert("revision".to_string(), c_str(revision));
    out.insert("serial_number".to_string(), c_str(serial_number));
    out.insert("rule_id".to_string(), c_str(rule_ref_str));
    out.insert("overall_verdict".to_string(), c_str(overall_verdict));
    out.insert("balloon_count".to_string(), c_usize(rows.len())?);
    out.insert("conforms_count".to_string(), c_usize(conforms_n)?);
    out.insert("nonconforms_count".to_string(), c_usize(nonconforms_n)?);
    out.insert("indeterminate_count".to_string(), c_usize(indet_n)?);
    out.insert("not_decidable_count".to_string(), c_usize(not_dec_n)?);
    out.insert("pdf_pages".to_string(), c_usize(pdf_pages)?);
    out.insert("pdf_bytes".to_string(), c_usize(pdf_bytes.len())?);
    out.insert("pdf_digest".to_string(), c_str(pdf_digest.to_string()));
    out.insert("pdf_base64".to_string(), c_str(base64_encode(&pdf_bytes)));
    out.insert("package_bytes".to_string(), c_usize(built.container.len())?);
    out.insert("package_digest".to_string(), c_str(pkg_digest.to_string()));
    out.insert("package_base64".to_string(), c_str(base64_encode(&built.container)));
    out.insert("verified_members".to_string(), c_usize(verified_members)?);
    out.insert("records_digest".to_string(), c_str(records_digest.to_string()));
    out.insert("records_json".to_string(), c_str(String::from_utf8_lossy(&records_bytes).into_owned()));
    out.insert("form3_csv".to_string(), c_str(form3_csv));
    out.insert("input_csv".to_string(), c_str(input_csv));
    out.insert("characteristics".to_string(), CValue::Arr(eval_rows));
    Ok(CValue::Obj(out))
}
