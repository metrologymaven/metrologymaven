//! Offline zero-dependency interactive 3D HTML report generator (`D-073` Wave 3 Slice 2).
//!
//! Emits a single self-contained `.html` file using Championship Dark styling and an inline
//! HTML5 Canvas 3D engine (zero external URLs, zero CDN, zero `innerHTML`, strict script-JSON
//! escaping against XSS/tag breakout). Supports both Scan-to-CAD comparisons (including live
//! `Before / After` alignment toggling, signed color scale, hover point inspection with ray
//! occlusion, Z-section clipping, `Focus Worst`, PNG save, and digest copy) and View-Only parts.

#![forbid(unsafe_code)]

use crate::compare::{
    classify_deviation, signed_dev_srgb, CompareStage, ComparisonSummary, DevZone, ScanComparison, VerdictKind,
};
use crate::ingest::ImportedGeometry;
use crate::window::OrbitCamera;
use fid_canon::digest_bytes;
use fid_types::Digest;
use std::fmt::Write as _;

/// Maximum CAD triangles embedded in a standalone shareable 3D HTML report.
pub const MAX_SHARE_TRIS: usize = 24_000;
/// Maximum scan/cloud points embedded in a standalone shareable 3D HTML report.
pub const MAX_SHARE_PTS: usize = 5_000;

/// Generated standalone offline interactive 3D HTML report with provenance digest.
#[derive(Debug, Clone)]
pub struct ShareHtmlOutput {
    pub html: String,
    pub html_digest: Digest,
    pub exported_tris: usize,
    pub total_tris: usize,
    pub exported_pts: usize,
    pub total_pts: usize,
}

fn esc_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Serializes `raw` as a JSON string literal safe for direct embedding inside `<script>`
/// (escapes `<`, `>`, `&`, `\u2028`, `\u2029`, quotes, backslashes, and control characters so
/// hostile filenames like `</script><img src=x onerror=alert(1)>` can never break out).
fn json_str_safe(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn finite_mm(m: f64) -> f64 {
    let mm = m * 1000.0;
    if mm.is_finite() {
        mm
    } else {
        0.0
    }
}

fn tri_normal(t: &[[f64; 3]; 3]) -> [f64; 3] {
    let e1 = [t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]];
    let e2 = [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]];
    let nx = e1[1] * e2[2] - e1[2] * e2[1];
    let ny = e1[2] * e2[0] - e1[0] * e2[2];
    let nz = e1[0] * e2[1] - e1[1] * e2[0];
    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if len.is_finite() && len > 1e-18 {
        [nx / len, ny / len, nz / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn push_tris_json(out: &mut String, tris: &[[[f64; 3]; 3]], rgb: [u8; 3]) -> usize {
    let total = tris.len();
    let stride = if total > MAX_SHARE_TRIS { total.div_ceil(MAX_SHARE_TRIS) } else { 1 };
    let mut count = 0usize;
    out.push('[');
    for (idx, t) in tris.iter().enumerate() {
        if idx % stride != 0 {
            continue;
        }
        if count >= MAX_SHARE_TRIS {
            break;
        }
        if count > 0 {
            out.push(',');
        }
        let n = tri_normal(t);
        let _ = write!(
            out,
            "[{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.3},{:.3},{:.3},{},{},{}]",
            finite_mm(t[0][0]),
            finite_mm(t[0][1]),
            finite_mm(t[0][2]),
            finite_mm(t[1][0]),
            finite_mm(t[1][1]),
            finite_mm(t[1][2]),
            finite_mm(t[2][0]),
            finite_mm(t[2][1]),
            finite_mm(t[2][2]),
            n[0],
            n[1],
            n[2],
            rgb[0],
            rgb[1],
            rgb[2],
        );
        count += 1;
    }
    out.push(']');
    count
}

/// Generates a standalone offline interactive 3D HTML report for an active Scan-to-CAD comparison.
pub fn build_comparison_share_html(
    cmp: &ScanComparison,
    summary: &ComparisonSummary,
    camera: &OrbitCamera,
) -> ShareHtmlOutput {
    let title = if cmp.is_sample { cmp.cad_label.clone() } else { format!("{} vs {}", cmp.cad_label, cmp.scan_label) };
    let badge_cls = match summary.verdict {
        VerdictKind::InTolerance => "ok",
        VerdictKind::OutOfTolerance => "bad",
        VerdictKind::NotLinedUp | VerdictKind::SampledZeroOut | VerdictKind::PartialCoverage => "warn",
    };
    let tol_mm = summary.tol_um * 1.0e-3;
    let total_tris = cmp.cad_triangles_m.len();
    let total_pts = cmp.total_source_points;

    let mut tris_json = String::with_capacity(total_tris.min(MAX_SHARE_TRIS) * 64 + 8);
    let exported_tris = push_tris_json(&mut tris_json, &cmp.cad_triangles_m, [132, 143, 158]);

    let stride_pts = if cmp.points.len() > MAX_SHARE_PTS { cmp.points.len().div_ceil(MAX_SHARE_PTS) } else { 1 };
    let mut pts_json = String::with_capacity(cmp.points.len().min(MAX_SHARE_PTS) * 96 + 8);
    pts_json.push('[');
    let mut exported_pts = 0usize;
    let mut worst_export_idx: Option<usize> = None;

    for (i, pt) in cmp.points.iter().enumerate() {
        let is_worst = summary.worst_idx == Some(i);
        if i % stride_pts != 0 && !is_worst {
            continue;
        }
        if exported_pts >= MAX_SHARE_PTS && !is_worst {
            continue;
        }
        if exported_pts > 0 {
            pts_json.push(',');
        }
        if is_worst {
            worst_export_idx = Some(exported_pts);
        }
        let disp_after = cmp.display_point_m(i, CompareStage::After);
        let disp_before = cmp.display_point_m(i, CompareStage::Before);
        let (r, g, b, dev_json, zone_str) = match pt.after_dev_m.filter(|v| v.is_finite()) {
            Some(dev_m) => {
                let srgb = signed_dev_srgb(dev_m, summary.tol_um);
                let z = match classify_deviation(dev_m, summary.tol_um) {
                    DevZone::Over => "over",
                    DevZone::Under => "under",
                    DevZone::Near => "near",
                    DevZone::In => "in",
                };
                (
                    (srgb[0] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (srgb[1] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (srgb[2] * 255.0).round().clamp(0.0, 255.0) as u8,
                    format!("{:.4}", dev_m * 1000.0),
                    z,
                )
            }
            None => (120, 130, 144, "null".to_string(), "unmatched"),
        };
        let n = pt.surface_normal;
        let _ = write!(
            pts_json,
            "[{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{},{},{},{},{},{},{:.3},{:.3},{:.3}]",
            finite_mm(disp_after[0]),
            finite_mm(disp_after[1]),
            finite_mm(disp_after[2]),
            finite_mm(disp_before[0]),
            finite_mm(disp_before[1]),
            finite_mm(disp_before[2]),
            r,
            g,
            b,
            dev_json,
            pt.source_idx,
            json_str_safe(zone_str),
            if n[0].is_finite() { n[0] } else { 0.0 },
            if n[1].is_finite() { n[1] } else { 0.0 },
            if n[2].is_finite() { n[2] } else { 0.0 },
        );
        exported_pts += 1;
    }
    pts_json.push(']');

    let mut notes: Vec<String> = Vec::new();
    if summary.is_sampled {
        notes.push(format!("5k Subset ({} of {} source pts)", cmp.points.len(), cmp.total_source_points));
    }
    if total_tris > exported_tris {
        notes.push(format!("Display proxy: {exported_tris} of {total_tris} tris"));
    }
    let notes_str = notes.join(" · ");
    let digest_str = cmp.after_field_digest.as_str();
    let stage_str = match summary.stage {
        CompareStage::Before => "before",
        CompareStage::After => "after",
    };

    let worst_json = match worst_export_idx {
        Some(wi) => wi.to_string(),
        None => "null".to_string(),
    };
    let z0 = finite_mm(cmp.bbox_min[2]);
    let z1 = finite_mm(cmp.bbox_max[2]);
    let tgt =
        [finite_mm(camera.base_target_m[0]), finite_mm(camera.base_target_m[1]), finite_mm(camera.base_target_m[2])];
    let radius_mm = (camera.base_radius_m * 1000.0).clamp(1.0, 1.0e9);
    let clip_pct = (camera.z_clip_frac * 100.0).round().clamp(5.0, 100.0) as u32;

    let payload = format!(
        "{{\"schema\":\"mm-share-3d/v2\",\"mode\":\"compare\",\"cad\":{},\"scan\":{},\"stage\":{},\"tolMm\":{:.6},\"worstIdx\":{},\"digest\":{},\"radius\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"zRange\":[{:.4},{:.4}],\"camera\":{{\"yaw\":{:.5},\"pitch\":{:.5},\"dist\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"clipPct\":{}}},\"tris\":{},\"pts\":{}}}",
        json_str_safe(&cmp.cad_label),
        json_str_safe(&cmp.scan_label),
        json_str_safe(stage_str),
        tol_mm,
        worst_json,
        json_str_safe(digest_str),
        radius_mm,
        tgt[0],
        tgt[1],
        tgt[2],
        z0,
        z1,
        camera.yaw_rad,
        camera.pitch_rad,
        (camera.distance_m * 1000.0).clamp(1.0, 1.0e9),
        finite_mm(camera.target_m[0]),
        finite_mm(camera.target_m[1]),
        finite_mm(camera.target_m[2]),
        clip_pct,
        tris_json,
        pts_json,
    );

    let extra_badges = if cmp.is_sample {
        r#"<span class="bdg warn">SAMPLE DATA</span>"#
    } else if summary.is_sampled {
        r#"<span class="bdg warn">5K SUBSET</span>"#
    } else {
        ""
    };
    let meta_parts =
        [summary.headline_text.as_str(), summary.margin_text.as_str(), summary.sub_text.as_str(), notes_str.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");

    let counts_html = format!(
        "<div class=\"counts\"><span class=\"c-over\">&#9650; {} over</span><span class=\"c-near\">&#9670; {} near</span><span class=\"c-in\">&#9679; {} in</span><span class=\"c-under\">&#9660; {} under</span></div>",
        summary.n_over, summary.n_near, summary.n_in, summary.n_under
    );
    let scale_html = format!(
        "<div class=\"scale\"><span class=\"lo\">-{:.3} mm (limit -{:.3})</span><span class=\"grad\"></span><span class=\"hi\">+{:.3} mm (limit +{:.3})</span></div>",
        tol_mm * 2.0,
        tol_mm,
        tol_mm * 2.0,
        tol_mm
    );
    let compare_controls = "<button id=\"b-before\" type=\"button\">Before</button><button id=\"b-after\" type=\"button\">After</button><button id=\"b-worst\" type=\"button\">Focus Worst</button>";

    let html = assemble_share_document(
        &title,
        summary.verdict.badge_text(),
        badge_cls,
        extra_badges,
        &meta_parts,
        &counts_html,
        &scale_html,
        compare_controls,
        digest_str,
        &payload,
    );
    let html_digest = Digest::from_bytes(digest_bytes(html.as_bytes()).0);
    ShareHtmlOutput { html, html_digest, exported_tris, total_tris, exported_pts, total_pts }
}

/// Generates a standalone offline interactive 3D HTML report for a single View-Only part.
pub fn build_single_share_html(
    geom: &ImportedGeometry,
    camera: &OrbitCamera,
    inspect_summary: Option<&str>,
) -> ShareHtmlOutput {
    let total_tris = geom.triangles_m.len();
    let total_pts = geom.points_m.len();
    let mut tris_json = String::with_capacity(total_tris.min(MAX_SHARE_TRIS) * 64 + 8);
    let exported_tris = push_tris_json(&mut tris_json, &geom.triangles_m, [132, 143, 158]);

    let stride_pts = if total_pts > MAX_SHARE_PTS { total_pts.div_ceil(MAX_SHARE_PTS) } else { 1 };
    let mut pts_json = String::with_capacity(total_pts.min(MAX_SHARE_PTS) * 64 + 8);
    pts_json.push('[');
    let mut exported_pts = 0usize;
    for (i, p) in geom.points_m.iter().enumerate() {
        if i % stride_pts != 0 {
            continue;
        }
        if exported_pts >= MAX_SHARE_PTS {
            break;
        }
        if exported_pts > 0 {
            pts_json.push(',');
        }
        let x = finite_mm(p[0]);
        let y = finite_mm(p[1]);
        let z = finite_mm(p[2]);
        let _ = write!(pts_json, "[{x:.4},{y:.4},{z:.4},{x:.4},{y:.4},{z:.4},176,187,200,null,{},\"view\"]", i + 1);
        exported_pts += 1;
    }
    pts_json.push(']');

    let z0 = finite_mm(geom.bbox_min[2]);
    let z1 = finite_mm(geom.bbox_max[2]);
    let tgt =
        [finite_mm(camera.base_target_m[0]), finite_mm(camera.base_target_m[1]), finite_mm(camera.base_target_m[2])];
    let radius_mm = (camera.base_radius_m * 1000.0).clamp(1.0, 1.0e9);
    let clip_pct = (camera.z_clip_frac * 100.0).round().clamp(5.0, 100.0) as u32;
    let digest_str = geom.input_digest.as_str();

    let payload = format!(
        "{{\"schema\":\"mm-share-3d/v2\",\"mode\":\"view\",\"label\":{},\"stage\":\"after\",\"tolMm\":null,\"worstIdx\":null,\"digest\":{},\"radius\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"zRange\":[{:.4},{:.4}],\"camera\":{{\"yaw\":{:.5},\"pitch\":{:.5},\"dist\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"clipPct\":{}}},\"tris\":{},\"pts\":{}}}",
        json_str_safe(&geom.label),
        json_str_safe(digest_str),
        radius_mm,
        tgt[0],
        tgt[1],
        tgt[2],
        z0,
        z1,
        camera.yaw_rad,
        camera.pitch_rad,
        (camera.distance_m * 1000.0).clamp(1.0, 1.0e9),
        finite_mm(camera.target_m[0]),
        finite_mm(camera.target_m[1]),
        finite_mm(camera.target_m[2]),
        clip_pct,
        tris_json,
        pts_json,
    );

    let dims = format!(
        "{:.1} × {:.1} × {:.1} mm · {} tris · {} pts",
        finite_mm(geom.bbox_max[0] - geom.bbox_min[0]),
        finite_mm(geom.bbox_max[1] - geom.bbox_min[1]),
        finite_mm(geom.bbox_max[2] - geom.bbox_min[2]),
        total_tris,
        total_pts
    );
    let meta = match inspect_summary {
        Some(s) if !s.is_empty() => format!("{dims} · {s}"),
        _ => format!("{dims} · Offline self-contained 3D view · 0 external requests"),
    };
    let html = assemble_share_document(
        &geom.label,
        "VIEW ONLY · NO TOLERANCE",
        "neu",
        "",
        &meta,
        "",
        "",
        "",
        digest_str,
        &payload,
    );
    let html_digest = Digest::from_bytes(digest_bytes(html.as_bytes()).0);
    ShareHtmlOutput { html, html_digest, exported_tris, total_tris, exported_pts, total_pts }
}

#[allow(clippy::too_many_arguments)]
fn assemble_share_document(
    title: &str,
    verdict_badge: &str,
    badge_cls: &str,
    extra_badges_html: &str,
    meta_line: &str,
    counts_html: &str,
    scale_html: &str,
    compare_controls_html: &str,
    digest_str: &str,
    payload_json: &str,
) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title_esc} · Metrology Maven 3D Share</title>
<style>
*{{box-sizing:border-box}}
body{{margin:0;font:14px/1.45 ui-sans-serif,system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#0b0e12;color:#f5f7fa;display:flex;flex-direction:column;min-height:100vh}}
header{{padding:10px 16px;border-bottom:1px solid #2b343e;background:#12171e;display:flex;flex-wrap:wrap;gap:8px 16px;align-items:center;justify-content:space-between}}
h1{{margin:0;font-size:15px;font-weight:600;display:flex;flex-wrap:wrap;gap:8px;align-items:center}}
.sub{{color:#b0bbc8;font:12px/1.4 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}}
.bdg{{padding:3px 9px;border-radius:6px;border:1px solid #2b343e;font:700 11px/1.2 ui-sans-serif,system-ui,sans-serif;letter-spacing:.03em}}
.bdg.ok{{background:#102c26;border-color:#64e6b0;color:#64e6b0}}
.bdg.bad{{background:#331b25;border-color:#ff8997;color:#ff8997}}
.bdg.warn{{background:#322716;border-color:#ffce76;color:#ffce76}}
.bdg.neu{{background:#14273a;border-color:#88c8ff;color:#88c8ff}}
.counts{{padding:6px 16px;background:#12171e;border-bottom:1px solid #2b343e;display:flex;flex-wrap:wrap;gap:14px;font:12px/1.3 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}}
.c-over{{color:#ff8997}}.c-near{{color:#ffce76}}.c-in{{color:#64e6b0}}.c-under{{color:#88c8ff}}
.scale{{padding:6px 16px;background:#0e141b;border-bottom:1px solid #2b343e;display:flex;flex-wrap:wrap;gap:10px;align-items:center;font:12px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}}
.scale .grad{{flex:1 1 180px;height:10px;border-radius:3px;border:1px solid #2b343e;background:linear-gradient(90deg,#1438d6 0 25%,#249ed6 25%,#33c266 50%,#ebba1f 75%,#e02433 75% 100%)}}
.scale .lo{{color:#88c8ff}}.scale .hi{{color:#ff8997}}
.bar{{padding:8px 16px;background:#12171e;border-bottom:1px solid #2b343e;display:flex;flex-wrap:wrap;gap:6px;align-items:center}}
button{{font:600 12px/1 ui-sans-serif,system-ui,sans-serif;padding:7px 11px;border-radius:7px;border:1px solid #2b343e;background:#1b222b;color:#f5f7fa;cursor:pointer}}
button:hover{{border-color:#befa65}}
button.active{{background:#befa65;border-color:#befa65;color:#101807}}
label{{display:inline-flex;align-items:center;gap:6px;font:12px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;color:#b0bbc8;margin-left:4px}}
header,.counts,.scale,.bar,canvas{{user-select:none;-webkit-user-select:none}}
canvas{{flex:1 1 auto;width:100%;height:70vh;min-height:380px;display:block;cursor:grab;touch-action:none}}
footer{{padding:8px 16px;background:#12171e;border-top:1px solid #2b343e;color:#b0bbc8;font:12px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;display:flex;flex-wrap:wrap;justify-content:space-between;gap:8px}}
</style>
</head>
<body>
<header>
  <h1><span class="bdg {badge_cls}">{verdict_esc}</span><span>{title_esc}</span>{extra_badges_html}</h1>
  <div class="sub">{meta_esc}</div>
</header>
{counts_html}
{scale_html}
<div class="bar">
  {compare_controls_html}
  <button id="b-fit" type="button">Fit</button>
  <button id="b-iso" type="button">Iso</button>
  <button id="b-top" type="button">Top</button>
  <button id="b-front" type="button">Front</button>
  <button id="b-side" type="button">Side</button>
  <label>Section <input id="clip" type="range" min="5" max="100" value="100"><span id="clipl">Off</span></label>
  <button id="b-png" type="button">Save PNG</button>
  <button id="b-copy" type="button">Copy Digest</button>
  <span id="probe" class="sub">Drag orbit · Shift+drag pan · Scroll zoom · Hover points</span>
</div>
<canvas id="cv" aria-label="Interactive offline 3D metrology viewer"></canvas>
<footer>
  <span>D0 Digest: {digest_esc}</span>
  <span>Checked offline with Metrology Maven (free &amp; open source · 0 external requests)</span>
</footer>
<script id="mm-scene-data" type="application/json">{payload_json}</script>
<script>
(function(){{'use strict';
var D=JSON.parse(document.getElementById('mm-scene-data').textContent);
var cv=document.getElementById('cv'),ctx=cv.getContext('2d');
var clipR=document.getElementById('clip'),clipL=document.getElementById('clipl'),probeL=document.getElementById('probe');
var bBefore=document.getElementById('b-before'),bAfter=document.getElementById('b-after'),bWorst=document.getElementById('b-worst');
var stage=D.stage||'after';
var cam={{yaw:D.camera.yaw,pitch:D.camera.pitch,dist:D.camera.dist,target:D.camera.target.slice()}};
var z0=D.zRange[0],z1=D.zRange[1];
var initPct=D.camera.clipPct||100;
clipR.value=String(initPct);
var clipZ=initPct>=100?z1+100:z0+(z1-z0)*(initPct/100);
var drag=false,pan=false,lx=0,ly=0,projPts=[];
function syncStageBtns(){{if(bBefore)bBefore.className=stage==='before'?'active':'';if(bAfter)bAfter.className=stage==='after'?'active':'';}}
function syncClipLbl(){{clipL.textContent=Number(clipR.value)>=100?'Off':(clipR.value+'% (Z<='+clipZ.toFixed(1)+' mm)');}}
function cross(a,b){{return[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]];}}
function norm(v){{var l=Math.hypot(v[0],v[1],v[2])||1;return[v[0]/l,v[1]/l,v[2]/l];}}
function draw(){{
  var dpr=Math.min(window.devicePixelRatio||1,2);
  var w=Math.max(320,cv.clientWidth||960),h=Math.max(300,cv.clientHeight||540);
  if(cv.width!==Math.round(w*dpr)||cv.height!==Math.round(h*dpr)){{cv.width=Math.round(w*dpr);cv.height=Math.round(h*dpr);}}
  ctx.save();ctx.scale(dpr,dpr);
  var bg=ctx.createLinearGradient(0,0,0,h);bg.addColorStop(0,'#0e141b');bg.addColorStop(1,'#0b0e12');
  ctx.fillStyle=bg;ctx.fillRect(0,0,w,h);
  var sy=Math.sin(cam.yaw),cy=Math.cos(cam.yaw),sp=Math.sin(cam.pitch),cp=Math.cos(cam.pitch);
  var eye=[cam.target[0]+cam.dist*cp*cy,cam.target[1]+cam.dist*cp*sy,cam.target[2]+cam.dist*sp];
  var fwd=norm([cam.target[0]-eye[0],cam.target[1]-eye[1],cam.target[2]-eye[2]]);
  var rt=cross(fwd,[0,0,1]);if(Math.hypot(rt[0],rt[1],rt[2])<1e-5)rt=[-sy,cy,0];rt=norm(rt);
  var up=cross(rt,fwd),scale=(0.5*h)/Math.tan((42*Math.PI/180)*0.5),near=Math.max(0.05,cam.dist*0.02);
  function pr(x,y,z){{
    var dx=x-eye[0],dy=y-eye[1],dz=z-eye[2],dep=fwd[0]*dx+fwd[1]*dy+fwd[2]*dz;
    if(dep<=near)return null;
    return[0.5*w+((rt[0]*dx+rt[1]*dy+rt[2]*dz)*scale)/dep,0.5*h-((up[0]*dx+up[1]*dy+up[2]*dz)*scale)/dep,dep];
  }}
  if(D.tris.length){{
    var out=[];
    for(var i=0;i<D.tris.length;i++){{
      var t=D.tris[i];
      if(t[2]>clipZ&&t[5]>clipZ&&t[8]>clipZ)continue;
      var p0=pr(t[0],t[1],t[2]),p1=pr(t[3],t[4],t[5]),p2=pr(t[6],t[7],t[8]);
      if(!p0||!p1||!p2)continue;
      var nd=0.28+0.72*Math.abs(t[9]*0.45+t[10]*0.55+t[11]*0.70);
      out.push([(p0[2]+p1[2]+p2[2])/3,p0,p1,p2,'rgb('+Math.min(255,Math.round(t[12]*nd))+','+Math.min(255,Math.round(t[13]*nd))+','+Math.min(255,Math.round(t[14]*nd))+')']);
    }}
    out.sort(function(a,b){{return b[0]-a[0];}});
    for(var j=0;j<out.length;j++){{
      var q=out[j];ctx.fillStyle=q[4];ctx.beginPath();ctx.moveTo(q[1][0],q[1][1]);ctx.lineTo(q[2][0],q[2][1]);ctx.lineTo(q[3][0],q[3][1]);ctx.closePath();ctx.fill();
    }}
  }}
  projPts=[];
  var vis=[];
  for(var k=0;k<D.pts.length;k++){{
    var pt=D.pts[k];
    var x=stage==='before'?pt[3]:pt[0],y=stage==='before'?pt[4]:pt[1],z=stage==='before'?pt[5]:pt[2];
    if(z>clipZ)continue;
    if(stage==='after'&&D.tris.length&&pt.length>=15){{
      var nlen=Math.hypot(pt[12],pt[13],pt[14]);
      if(nlen>0.5){{
        var vx=eye[0]-x,vy=eye[1]-y,vz=eye[2]-z,vl=Math.hypot(vx,vy,vz)||1;
        if((pt[12]*vx+pt[13]*vy+pt[14]*vz)/(nlen*vl)<-0.05)continue;
      }}
    }}
    var pp=pr(x,y,z);if(!pp)continue;
    var isOut=stage==='after'&&(pt[11]==='over'||pt[11]==='under');
    var col=stage==='before'?'rgb(166,178,192)':('rgb('+pt[6]+','+pt[7]+','+pt[8]+')');
    vis.push([pp[2],pp[0],pp[1],col,isOut?6:4,pt[9],pt[10],pt[11],k===D.worstIdx]);
  }}
  vis.sort(function(a,b){{return b[0]-a[0];}});
  for(var m=0;m<vis.length;m++){{
    var v=vis[m],half=v[4]*0.5;
    ctx.fillStyle=v[3];ctx.fillRect(v[1]-half,v[2]-half,v[4],v[4]);
    if(stage==='after'&&v[8]){{ctx.strokeStyle='#befa65';ctx.lineWidth=2;ctx.strokeRect(v[1]-8,v[2]-8,16,16);}}
    projPts.push([v[1],v[2],v[6],v[5],v[7],v[0]]);
  }}
  ctx.restore();
}}
function setView(v){{
  cam.target=D.target.slice();cam.dist=D.radius*3.25;
  if(v==='iso'||v==='fit'){{cam.yaw=-0.83;cam.pitch=0.50;}}
  else if(v==='top'){{cam.yaw=-Math.PI/2;cam.pitch=1.50;}}
  else if(v==='front'){{cam.yaw=-Math.PI/2;cam.pitch=0.08;}}
  else if(v==='side'){{cam.yaw=0;cam.pitch=0.08;}}
  draw();
}}
cv.addEventListener('pointerdown',function(e){{e.preventDefault();drag=true;pan=e.shiftKey||e.button===2;lx=e.clientX;ly=e.clientY;if(cv.setPointerCapture)cv.setPointerCapture(e.pointerId);}});
cv.addEventListener('contextmenu',function(e){{e.preventDefault();}});
cv.addEventListener('pointermove',function(e){{
  if(!drag){{
    var r=cv.getBoundingClientRect(),mx=e.clientX-r.left,my=e.clientY-r.top,best=null,bd=144;
    for(var i=0;i<projPts.length;i++){{
      var q=projPts[i],d=(q[0]-mx)*(q[0]-mx)+(q[1]-my)*(q[1]-my);
      if(d<bd&&(!best||d<bd)){{best=q;bd=d;}}
    }}
    if(best){{
      if(stage==='before')probeL.textContent='Pt #'+best[2]+' · raw pose (switch to After to evaluate)';
      else if(best[3]!==null)probeL.textContent='Pt #'+best[2]+' · '+(best[3]>=0?'+':'')+best[3].toFixed(4)+' mm ('+best[4].toUpperCase()+')';
      else probeL.textContent='Pt #'+best[2]+' · view point';
    }}
    return;
  }}
  var dx=e.clientX-lx,dy=e.clientY-ly;lx=e.clientX;ly=e.clientY;
  if(pan){{
    var sc=cam.dist*0.0018,sy=Math.sin(cam.yaw),cy=Math.cos(cam.yaw),sp=Math.sin(cam.pitch),cp=Math.cos(cam.pitch);
    cam.target[0]+=(-dx*(-sy)+dy*(-sp*cy))*sc;cam.target[1]+=(-dx*cy+dy*(-sp*sy))*sc;cam.target[2]+=(dy*cp)*sc;
  }}else{{
    cam.yaw-=dx*0.0075;cam.pitch=Math.max(-1.53,Math.min(1.53,cam.pitch+dy*0.0075));
  }}
  draw();
}});
cv.addEventListener('pointerup',function(){{drag=false;pan=false;}});
cv.addEventListener('wheel',function(e){{e.preventDefault();cam.dist=Math.max(D.radius*0.2,Math.min(D.radius*16,cam.dist*(e.deltaY<0?0.88:1.14)));draw();}},{{passive:false}});
clipR.addEventListener('input',function(){{var pct=Number(clipR.value);clipZ=pct>=100?z1+100:z0+(z1-z0)*(pct/100);syncClipLbl();draw();}});
if(bBefore)bBefore.onclick=function(){{stage='before';syncStageBtns();draw();}};
if(bAfter)bAfter.onclick=function(){{stage='after';syncStageBtns();draw();}};
if(bWorst)bWorst.onclick=function(){{
  if(D.worstIdx!==null&&D.pts[D.worstIdx]){{
    var wp=D.pts[D.worstIdx];stage='after';clipR.value='100';clipZ=z1+100;syncStageBtns();syncClipLbl();
    cam.target=[wp[0],wp[1],wp[2]];cam.dist=Math.min(cam.dist,D.radius*1.6);draw();
  }}
}};
document.getElementById('b-fit').onclick=function(){{setView('fit');}};
document.getElementById('b-iso').onclick=function(){{setView('iso');}};
document.getElementById('b-top').onclick=function(){{setView('top');}};
document.getElementById('b-front').onclick=function(){{setView('front');}};
document.getElementById('b-side').onclick=function(){{setView('side');}};
document.getElementById('b-png').onclick=function(){{draw();var a=document.createElement('a');a.href=cv.toDataURL('image/png');a.download='metrologymaven-3d.png';a.click();}};
document.getElementById('b-copy').onclick=function(){{
  var shortD=D.digest.length>22?(D.digest.slice(0,22)+'…'):D.digest;
  if(navigator.clipboard&&navigator.clipboard.writeText){{
    navigator.clipboard.writeText(D.digest).then(function(){{probeL.textContent='Copied '+shortD;}},function(){{probeL.textContent='Digest: '+shortD;}});
  }}else{{probeL.textContent='Digest: '+shortD;}}
}};
syncStageBtns();syncClipLbl();window.addEventListener('resize',draw);draw();
}})();
</script>
</body>
</html>
"#,
        title_esc = esc_html(title),
        verdict_esc = esc_html(verdict_badge),
        badge_cls = badge_cls,
        extra_badges_html = extra_badges_html,
        meta_esc = esc_html(meta_line),
        counts_html = counts_html,
        scale_html = scale_html,
        compare_controls_html = compare_controls_html,
        digest_esc = esc_html(digest_str),
        payload_json = payload_json,
    )
}
