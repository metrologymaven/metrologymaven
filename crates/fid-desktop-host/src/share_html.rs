//! Offline zero-dependency interactive 3D HTML report generator (`D-073` Wave 3 Slice 2).
//!
//! Emits a single self-contained `.html` file using Championship Dark styling and an inline
//! exact software Z-buffer HTML5 Canvas 3D engine (zero external URLs, zero CDN, zero `innerHTML`,
//! strict script-JSON escaping against XSS/tag breakout).
//!
//! Key guarantees:
//! - **Exact depth visibility**: per-pixel `Float32Array` Z-buffer rasterizer with Sutherland-Hodgman
//!   3D Z-section triangle clipping — zero wrong-face painter's sorting artifacts and zero occluded
//!   scan points bleeding through solid CAD walls.
//! - **Hole-free CAD proxy simplification**: meshes above `MAX_SHARE_TRIS` are simplified via
//!   deterministic Rossignac-Borrel 3D vertex clustering (never stride-dropped with Swiss-cheese holes)
//!   with explicit proxy-count disclosure on both comparison and single-part exports.
//! - **Stage-synchronized UI**: `Before / After` toggles synchronize verdict badge, counts, color
//!   scale, digest, and hover probe cleanly, always deriving `worstIdx` and `After` counts from the
//!   aligned evaluation even if exported while viewing `Before`.
//! - **Normal-oriented Focus Worst**: rotates yaw and pitch to face the worst defect's surface normal
//!   (including bottom and back faces) while clearing any Z-clip hiding it.

#![forbid(unsafe_code)]

use crate::compare::{
    classify_deviation, signed_dev_srgb, CompareStage, ComparisonSummary, DevZone, ScanComparison, VerdictKind,
};
use crate::error::DesktopError;
use crate::ingest::ImportedGeometry;
use crate::window::OrbitCamera;
use fid_canon::digest_bytes;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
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

/// Computes an orthonormal 3×3 principal-axis basis (PCA / OBB frame) from mesh vertices via
/// deterministic 3×3 symmetric Jacobi rotations so clustering is invariant to 3D part orientation
/// (preventing 45°-rotated thin rods from collapsing their cross-section).
fn principal_axes_obb(triangles_m: &[[[f64; 3]; 3]]) -> [[f64; 3]; 3] {
    let mut mean = [0.0_f64; 3];
    let mut count = 0u64;
    for t in triangles_m {
        for &v in t {
            if v.iter().all(|c| c.is_finite()) {
                mean[0] += v[0];
                mean[1] += v[1];
                mean[2] += v[2];
                count += 1;
            }
        }
    }
    if count == 0 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let inv = 1.0 / (count as f64);
    mean[0] *= inv;
    mean[1] *= inv;
    mean[2] *= inv;

    let mut a = [[0.0_f64; 3]; 3];
    for t in triangles_m {
        for &v in t {
            if v.iter().all(|c| c.is_finite()) {
                let d = [v[0] - mean[0], v[1] - mean[1], v[2] - mean[2]];
                for r in 0..3 {
                    for c in 0..3 {
                        a[r][c] += d[r] * d[c];
                    }
                }
            }
        }
    }
    let mut vmat = [[1.0_f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..24 {
        let mut p = 0usize;
        let mut q = 1usize;
        let mut max_off = a[0][1].abs();
        if a[0][2].abs() > max_off {
            max_off = a[0][2].abs();
            p = 0;
            q = 2;
        }
        if a[1][2].abs() > max_off {
            max_off = a[1][2].abs();
            p = 1;
            q = 2;
        }
        if max_off <= 1e-24 {
            break;
        }
        let app = a[p][p];
        let aqq = a[q][q];
        let apq = a[p][q];
        let tau = (aqq - app) / (2.0 * apq);
        let t_val =
            if tau >= 0.0 { 1.0 / (tau + (1.0 + tau * tau).sqrt()) } else { -1.0 / (-tau + (1.0 + tau * tau).sqrt()) };
        let c = 1.0 / (1.0 + t_val * t_val).sqrt();
        let s = t_val * c;
        let r = 3 - p - q;
        let arp = a[r][p];
        let arq = a[r][q];
        a[p][p] = app - t_val * apq;
        a[q][q] = aqq + t_val * apq;
        a[p][q] = 0.0;
        a[q][p] = 0.0;
        a[r][p] = c * arp - s * arq;
        a[p][r] = a[r][p];
        a[r][q] = s * arp + c * arq;
        a[q][r] = a[r][q];
        for row in &mut vmat {
            let vp = row[p];
            let vq = row[q];
            row[p] = c * vp - s * vq;
            row[q] = s * vp + c * vq;
        }
    }
    let mut axes = [[0.0_f64; 3]; 3];
    for (col, axis) in axes.iter_mut().enumerate() {
        let len = (vmat[0][col].powi(2) + vmat[1][col].powi(2) + vmat[2][col].powi(2)).sqrt();
        if len.is_finite() && len > 1e-12 {
            *axis = [vmat[0][col] / len, vmat[1][col] / len, vmat[2][col] / len];
        } else {
            *axis =
                [if col == 0 { 1.0 } else { 0.0 }, if col == 1 { 1.0 } else { 0.0 }, if col == 2 { 1.0 } else { 0.0 }];
        }
    }
    axes
}

fn count_edge_defects<K: Ord + Copy>(tris: &[[K; 3]]) -> (usize, usize) {
    let mut edges: BTreeMap<(K, K), u32> = BTreeMap::new();
    for &[a, b, c] in tris {
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let key = if u <= v { (u, v) } else { (v, u) };
            *edges.entry(key).or_insert(0) += 1;
        }
    }
    let mut boundary = 0usize;
    let mut nonmanifold = 0usize;
    for cnt in edges.into_values() {
        if cnt == 1 {
            boundary += 1;
        } else if cnt > 2 {
            nonmanifold += 1;
        }
    }
    (boundary, nonmanifold)
}

fn input_mesh_is_closed_manifold(triangles_m: &[[[f64; 3]; 3]]) -> bool {
    let q = |v: [f64; 3]| -> [i64; 3] {
        [(v[0] * 1.0e9).round() as i64, (v[1] * 1.0e9).round() as i64, (v[2] * 1.0e9).round() as i64]
    };
    let mut key_tris = Vec::with_capacity(triangles_m.len());
    for t in triangles_m {
        let a = q(t[0]);
        let b = q(t[1]);
        let c = q(t[2]);
        if a != b && b != c && c != a {
            key_tris.push([a, b, c]);
        }
    }
    if key_tris.is_empty() {
        return false;
    }
    let (boundary, nonmanifold) = count_edge_defects(&key_tris);
    boundary == 0 && nonmanifold == 0
}

/// Deterministic PCA-OBB Rossignac-Borrel 3D vertex-grid clustering simplification for CAD meshes
/// exceeding `max_tris`. Quantizes in principal-axis OBB coordinates (invariant to 3D rotation)
/// and validates manifold/watertight topology, failing closed rather than emitting broken geometry.
fn simplify_triangles_for_share(
    triangles_m: &[[[f64; 3]; 3]],
    max_tris: usize,
) -> Result<Vec<[[f64; 3]; 3]>, DesktopError> {
    if triangles_m.len() <= max_tris {
        return Ok(triangles_m.to_vec());
    }
    let input_closed = input_mesh_is_closed_manifold(triangles_m);
    let axes = principal_axes_obb(triangles_m);
    let proj = |p: [f64; 3]| -> [f64; 3] {
        [
            p[0] * axes[0][0] + p[1] * axes[0][1] + p[2] * axes[0][2],
            p[0] * axes[1][0] + p[1] * axes[1][1] + p[2] * axes[1][2],
            p[0] * axes[2][0] + p[1] * axes[2][1] + p[2] * axes[2][2],
        ]
    };

    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for t in triangles_m {
        for &v in t {
            if v.iter().all(|c| c.is_finite()) {
                let pv = proj(v);
                for k in 0..3 {
                    if pv[k] < bmin[k] {
                        bmin[k] = pv[k];
                    }
                    if pv[k] > bmax[k] {
                        bmax[k] = pv[k];
                    }
                }
            }
        }
    }
    if !bmin.iter().chain(&bmax).all(|v| v.is_finite()) {
        return Err(DesktopError::Metrology("CAD mesh contains non-finite coordinates".to_string()));
    }
    let spans = [(bmax[0] - bmin[0]).max(1e-12), (bmax[1] - bmin[1]).max(1e-12), (bmax[2] - bmin[2]).max(1e-12)];

    for grid in [96_i32, 72, 56, 44, 40, 34, 26, 20, 14, 10, 6] {
        let scales = [f64::from(grid) / spans[0], f64::from(grid) / spans[1], f64::from(grid) / spans[2]];
        let quant = |p: [f64; 3]| -> (i32, i32, i32) {
            let pv = proj(p);
            let q = |axis: usize| -> i32 {
                // Round (never floor) so vertices on the OBB boundary `1.0 ± 1e-15` after PCA
                // rotation always snap cleanly to the same `0` or `grid` plane without tearing!
                let v = ((pv[axis] - bmin[axis]) * scales[axis]).round();
                if v.is_finite() {
                    v.clamp(0.0, f64::from(grid)) as i32
                } else {
                    0
                }
            };
            (q(0), q(1), q(2))
        };

        let mut sums: BTreeMap<(i32, i32, i32), ([f64; 3], u64)> = BTreeMap::new();
        for t in triangles_m {
            for &v in t {
                if v.iter().all(|c| c.is_finite()) {
                    let key = quant(v);
                    let entry = sums.entry(key).or_insert(([0.0; 3], 0));
                    entry.0[0] += v[0];
                    entry.0[1] += v[1];
                    entry.0[2] += v[2];
                    entry.1 += 1;
                }
            }
        }
        let mut centroids: BTreeMap<(i32, i32, i32), [f64; 3]> = BTreeMap::new();
        for (k, (s, n)) in sums {
            let inv = 1.0 / (n.max(1) as f64);
            centroids.insert(k, [s[0] * inv, s[1] * inv, s[2] * inv]);
        }

        let mut seen: BTreeSet<[(i32, i32, i32); 3]> = BTreeSet::new();
        let mut key_tris: Vec<[(i32, i32, i32); 3]> = Vec::new();
        let mut out: Vec<[[f64; 3]; 3]> = Vec::new();
        let mut exceeded = false;
        for t in triangles_m {
            let k0 = quant(t[0]);
            let k1 = quant(t[1]);
            let k2 = quant(t[2]);
            if k0 == k1 || k1 == k2 || k2 == k0 {
                continue;
            }
            let canon = if k0 <= k1 && k0 <= k2 {
                [k0, k1, k2]
            } else if k1 <= k0 && k1 <= k2 {
                [k1, k2, k0]
            } else {
                [k2, k0, k1]
            };
            if !seen.insert(canon) {
                continue;
            }
            if let (Some(&c0), Some(&c1), Some(&c2)) = (centroids.get(&k0), centroids.get(&k1), centroids.get(&k2)) {
                key_tris.push([k0, k1, k2]);
                out.push([c0, c1, c2]);
                if out.len() > max_tris {
                    exceeded = true;
                    break;
                }
            }
        }
        if exceeded || out.is_empty() {
            continue;
        }
        let (boundary, nonmanifold) = count_edge_defects(&key_tris);
        if nonmanifold == 0 && (!input_closed || boundary == 0) {
            return Ok(out);
        }
    }

    Err(DesktopError::Metrology(format!(
        "CAD mesh ({} tris) exceeds the standalone offline 3D HTML limit ({max_tris} tris) and could not be simplified without topology defects — save a PNG screenshot (S) or simplify the CAD mesh before HTML sharing",
        triangles_m.len()
    )))
}

fn encode_triangles_json(triangles_m: &[[[f64; 3]; 3]], base_rgb: [u8; 3]) -> Result<(String, usize), DesktopError> {
    let total = triangles_m.len();
    if total == 0 {
        return Ok(("[]".to_string(), 0));
    }
    let simplified = simplify_triangles_for_share(triangles_m, MAX_SHARE_TRIS)?;
    let mut out = String::with_capacity(simplified.len().saturating_mul(64).min(2_000_000));
    out.push('[');
    let mut count = 0usize;
    for t in &simplified {
        if count > 0 {
            out.push(',');
        }
        let n = tri_normal(t);
        let _ = write!(
            out,
            "[{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{},{},{}]",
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
            base_rgb[0],
            base_rgb[1],
            base_rgb[2],
        );
        count += 1;
    }
    out.push(']');
    Ok((out, count))
}

fn verdict_badge_class(verdict: VerdictKind) -> &'static str {
    match verdict {
        VerdictKind::InTolerance => "ok",
        VerdictKind::OutOfTolerance => "bad",
        VerdictKind::NotLinedUp | VerdictKind::SampledZeroOut | VerdictKind::PartialCoverage => "warn",
    }
}

/// Builds a self-contained offline interactive 3D HTML report for an active Scan-to-CAD comparison.
///
/// Always derives `After`-stage counts, worst defect index, and alignment verdict from the aligned
/// evaluation (`CompareStage::After`) even if exported while viewing `Before`, and embeds both
/// stages so toggling `Before / After` inside the offline HTML updates every badge, count, color
/// scale, digest, and hover readout synchronously.
pub fn build_comparison_share_html(
    cmp: &ScanComparison,
    summary: &ComparisonSummary,
    camera: &OrbitCamera,
) -> Result<ShareHtmlOutput, DesktopError> {
    let after_sum = cmp.summarize(CompareStage::After, summary.tol_um);
    let before_sum = cmp.summarize(CompareStage::Before, summary.tol_um);

    let title = if cmp.is_sample { cmp.cad_label.clone() } else { format!("{} vs {}", cmp.cad_label, cmp.scan_label) };
    let tol_mm = summary.tol_um * 1.0e-3;
    let total_tris = cmp.cad_triangles_m.len();
    let (tris_json, exported_tris) = encode_triangles_json(&cmp.cad_triangles_m, [144, 154, 168])?;

    let total_pts = cmp.points.len();
    let stride_pts = total_pts.div_ceil(MAX_SHARE_PTS).max(1);
    let mut pts_json = String::with_capacity(total_pts.min(MAX_SHARE_PTS).saturating_mul(72));
    pts_json.push('[');
    let mut exported_pts = 0usize;
    let mut worst_export_idx: Option<usize> = None;

    for (i, pt) in cmp.points.iter().enumerate() {
        let is_worst = after_sum.worst_idx == Some(i);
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
    if after_sum.is_sampled {
        notes.push(format!("5k Subset ({} of {} source pts)", cmp.points.len(), cmp.total_source_points));
    }
    if total_tris > exported_tris {
        notes.push(format!("Simplified display proxy: {exported_tris} of {total_tris} tris"));
    }
    let notes_str = notes.join(" · ");

    let after_meta_line = [
        after_sum.headline_text.as_str(),
        after_sum.margin_text.as_str(),
        after_sum.sub_text.as_str(),
        notes_str.as_str(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let before_meta_line = [before_sum.margin_text.as_str(), before_sum.sub_text.as_str(), notes_str.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");

    let after_digest = cmp.after_field_digest.as_str();
    let before_digest = cmp.before_field_digest.as_str();
    let initial_stage_str = match summary.stage {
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

    let after_cls = verdict_badge_class(after_sum.verdict);
    let before_cls = verdict_badge_class(before_sum.verdict);
    let stages_json = format!(
        "{{\"after\":{{\"badge\":{},\"badgeCls\":{},\"meta\":{},\"digest\":{},\"showScale\":true,\"showCounts\":true,\"hint\":\"Drag orbit · Shift+drag pan · Scroll zoom · Hover points\"}},\"before\":{{\"badge\":{},\"badgeCls\":{},\"meta\":{},\"digest\":{},\"showScale\":false,\"showCounts\":false,\"hint\":\"Raw unaligned scan pose — click After to evaluate deviations\"}}}}",
        json_str_safe(after_sum.verdict.badge_text()),
        json_str_safe(after_cls),
        json_str_safe(&after_meta_line),
        json_str_safe(after_digest),
        json_str_safe(before_sum.verdict.badge_text()),
        json_str_safe(before_cls),
        json_str_safe(&before_meta_line),
        json_str_safe(before_digest),
    );

    let payload = format!(
        "{{\"schema\":\"mm-share-3d/v2\",\"mode\":\"compare\",\"cad\":{},\"scan\":{},\"partialScan\":{},\"stage\":{},\"stages\":{},\"tolMm\":{:.6},\"worstIdx\":{},\"digest\":{},\"radius\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"zRange\":[{:.4},{:.4}],\"camera\":{{\"yaw\":{:.5},\"pitch\":{:.5},\"dist\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"clipPct\":{}}},\"tris\":{},\"pts\":{}}}",
        json_str_safe(&cmp.cad_label),
        json_str_safe(&cmp.scan_label),
        if after_sum.is_partial_scan { "true" } else { "false" },
        json_str_safe(initial_stage_str),
        stages_json,
        tol_mm,
        worst_json,
        json_str_safe(after_digest),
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

    let mut extra_badges = String::new();
    if cmp.is_sample {
        extra_badges.push_str(r#"<span class="bdg warn">SAMPLE DATA</span>"#);
    }
    if after_sum.is_partial_scan {
        extra_badges.push_str(r#"<span class="bdg warn">PARTIAL SCAN</span>"#);
    } else if after_sum.is_sampled {
        extra_badges.push_str(r#"<span class="bdg warn">5K SUBSET</span>"#);
    }

    let (init_badge, init_cls, init_meta, init_digest, init_hidden) = match summary.stage {
        CompareStage::After => (after_sum.verdict.badge_text(), after_cls, after_meta_line.as_str(), after_digest, ""),
        CompareStage::Before => {
            (before_sum.verdict.badge_text(), before_cls, before_meta_line.as_str(), before_digest, " is-hidden")
        }
    };

    let counts_html = format!(
        "<div id=\"counts-bar\" class=\"counts{init_hidden}\"><span class=\"c-over\">&#9650; {} over</span><span class=\"c-near\">&#9670; {} near</span><span class=\"c-in\">&#9679; {} in</span><span class=\"c-under\">&#9660; {} under</span></div>",
        after_sum.n_over, after_sum.n_near, after_sum.n_in, after_sum.n_under
    );
    let scale_html = format!(
        "<div id=\"scale-bar\" class=\"scale{init_hidden}\"><span class=\"lo\">-{:.3} mm (limit -{:.3})</span><span class=\"grad\"></span><span class=\"hi\">+{:.3} mm (limit +{:.3})</span></div>",
        tol_mm * 2.0,
        tol_mm,
        tol_mm * 2.0,
        tol_mm
    );
    let compare_controls = r#"<button id="b-before" type="button">Before</button><button id="b-after" type="button">After</button><button id="b-worst" type="button">Focus Worst</button>"#;

    let html = assemble_share_document(
        &title,
        init_badge,
        init_cls,
        &extra_badges,
        init_meta,
        &counts_html,
        &scale_html,
        compare_controls,
        init_digest,
        "Checked offline with Metrology Maven (free &amp; open source · 0 external requests)",
        &payload,
    );
    let html_digest = Digest::from_bytes(digest_bytes(html.as_bytes()).0);
    Ok(ShareHtmlOutput { html, html_digest, exported_tris, total_tris, exported_pts, total_pts })
}

/// Builds a self-contained offline interactive 3D HTML viewer for a single View-Only CAD/mesh/cloud file.
pub fn build_single_share_html(
    geom: &ImportedGeometry,
    camera: &OrbitCamera,
    inspect_summary: Option<&str>,
) -> Result<ShareHtmlOutput, DesktopError> {
    let total_tris = geom.triangles_m.len();
    let (tris_json, exported_tris) = encode_triangles_json(&geom.triangles_m, [144, 154, 168])?;

    let total_pts = geom.points_m.len();
    let stride_pts = total_pts.div_ceil(MAX_SHARE_PTS).max(1);
    let mut pts_json = String::with_capacity(total_pts.min(MAX_SHARE_PTS).saturating_mul(48));
    pts_json.push('[');
    let mut exported_pts = 0usize;
    for (i, p) in geom.points_m.iter().enumerate() {
        if i % stride_pts != 0 || exported_pts >= MAX_SHARE_PTS {
            continue;
        }
        if exported_pts > 0 {
            pts_json.push(',');
        }
        let x = finite_mm(p[0]);
        let y = finite_mm(p[1]);
        let z = finite_mm(p[2]);
        let _ =
            write!(pts_json, "[{x:.4},{y:.4},{z:.4},{x:.4},{y:.4},{z:.4},176,187,200,null,{},\"view\",0,0,0]", i + 1);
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
        "{{\"schema\":\"mm-share-3d/v2\",\"mode\":\"view\",\"label\":{},\"partialScan\":false,\"stage\":\"after\",\"stages\":null,\"tolMm\":null,\"worstIdx\":null,\"digest\":{},\"radius\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"zRange\":[{:.4},{:.4}],\"camera\":{{\"yaw\":{:.5},\"pitch\":{:.5},\"dist\":{:.4},\"target\":[{:.4},{:.4},{:.4}],\"clipPct\":{}}},\"tris\":{},\"pts\":{}}}",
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

    let mut meta_parts = vec![format!(
        "{:.1} × {:.1} × {:.1} mm · {} tris · {} pts",
        finite_mm(geom.bbox_max[0] - geom.bbox_min[0]),
        finite_mm(geom.bbox_max[1] - geom.bbox_min[1]),
        finite_mm(geom.bbox_max[2] - geom.bbox_min[2]),
        total_tris,
        total_pts
    )];
    if total_tris > exported_tris {
        meta_parts.push(format!("Simplified display proxy: {exported_tris} of {total_tris} tris"));
    }
    if total_pts > exported_pts {
        meta_parts.push(format!("Display proxy: {exported_pts} of {total_pts} pts"));
    }
    if let Some(s) = inspect_summary.filter(|s| !s.is_empty()) {
        meta_parts.push(s.to_string());
    } else {
        meta_parts.push("Offline self-contained 3D view · 0 external requests".to_string());
    }
    let meta = meta_parts.join(" · ");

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
        "Exported offline with Metrology Maven (free &amp; open source · 0 external requests)",
        &payload,
    );
    let html_digest = Digest::from_bytes(digest_bytes(html.as_bytes()).0);
    Ok(ShareHtmlOutput { html, html_digest, exported_tris, total_tris, exported_pts, total_pts })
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
    footer_right_html: &str,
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
.is-hidden{{display:none}}
.bar{{padding:8px 16px;background:#12171e;border-bottom:1px solid #2b343e;display:flex;flex-wrap:wrap;gap:6px;align-items:center}}
button{{font:600 12px/1 ui-sans-serif,system-ui,sans-serif;padding:7px 11px;border-radius:7px;border:1px solid #2b343e;background:#1b222b;color:#f5f7fa;cursor:pointer}}
button:hover{{border-color:#befa65}}
button.active{{background:#befa65;border-color:#befa65;color:#101807}}
label{{display:inline-flex;align-items:center;gap:6px;font:12px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;color:#b0bbc8;margin-left:4px}}
input[type=range]{{accent-color:#befa65}}
header,.counts,.scale,.bar,canvas{{user-select:none;-webkit-user-select:none}}
canvas{{flex:1 1 auto;width:100%;height:70vh;min-height:380px;display:block;cursor:grab;touch-action:none}}
footer{{padding:8px 16px;background:#12171e;border-top:1px solid #2b343e;color:#b0bbc8;font:12px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;display:flex;flex-wrap:wrap;justify-content:space-between;gap:8px}}
</style>
</head>
<body>
<header>
  <h1><span id="verdict-badge" class="bdg {badge_cls}">{verdict_esc}</span><span>{title_esc}</span>{extra_badges_html}</h1>
  <div id="meta-line" class="sub">{meta_esc}</div>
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
  <span id="digest-line">D0 Digest: {digest_esc}</span>
  <span>{footer_right_html}</span>
</footer>
<script id="mm-scene-data" type="application/json">{payload_json}</script>
<script>
(function(){{'use strict';
var D=JSON.parse(document.getElementById('mm-scene-data').textContent);
var cv=document.getElementById('cv'),ctx=cv.getContext('2d');
var clipR=document.getElementById('clip'),clipL=document.getElementById('clipl'),probeL=document.getElementById('probe');
var bBefore=document.getElementById('b-before'),bAfter=document.getElementById('b-after'),bWorst=document.getElementById('b-worst');
var badgeEl=document.getElementById('verdict-badge'),metaEl=document.getElementById('meta-line');
var countsEl=document.getElementById('counts-bar'),scaleEl=document.getElementById('scale-bar'),digestEl=document.getElementById('digest-line');
var stage=D.stage||'after';
var cam={{yaw:D.camera.yaw,pitch:D.camera.pitch,dist:D.camera.dist,target:D.camera.target.slice()}};
var z0=D.zRange[0],z1=D.zRange[1];
var initPct=D.camera.clipPct||100;
clipR.value=String(initPct);
var clipZ=initPct>=100?z1+100:z0+(z1-z0)*(initPct/100);
var drag=false,pan=false,lx=0,ly=0,projPts=[],activePtrs=new Map(),pinchDist=0;
function activeDigest(){{return (D.stages&&D.stages[stage])?D.stages[stage].digest:D.digest;}}
function activeHint(){{return (D.stages&&D.stages[stage])?D.stages[stage].hint:'Drag orbit · Shift+drag pan · Scroll zoom · Hover points';}}
function syncStageUI(){{
  if(bBefore)bBefore.className=stage==='before'?'active':'';
  if(bAfter)bAfter.className=stage==='after'?'active':'';
  if(D.stages&&D.stages[stage]){{
    var st=D.stages[stage];
    if(badgeEl){{badgeEl.textContent=st.badge;badgeEl.className='bdg '+st.badgeCls;}}
    if(metaEl)metaEl.textContent=st.meta;
    if(countsEl)countsEl.className=st.showCounts?'counts':'counts is-hidden';
    if(scaleEl)scaleEl.className=st.showScale?'scale':'scale is-hidden';
    if(digestEl)digestEl.textContent='D0 Digest: '+st.digest;
    probeL.textContent=st.hint;
  }}
}}
function syncClipLbl(){{clipL.textContent=Number(clipR.value)>=100?'Off':(clipR.value+'% (Z<='+clipZ.toFixed(1)+' mm)');}}
function cross(a,b){{return[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]];}}
function norm(v){{var l=Math.hypot(v[0],v[1],v[2])||1;return[v[0]/l,v[1]/l,v[2]/l];}}
function clipTriZ(a,b,c,mz){{
  var poly=[a,b,c],res=[];
  for(var i=0;i<3;i++){{
    var p=poly[i],q=poly[(i+1)%3],pi=p[2]<=mz,qi=q[2]<=mz;
    if(pi)res.push(p);
    if(pi!==qi){{
      var dz=q[2]-p[2],f=Math.abs(dz)>1e-12?(mz-p[2])/dz:0;
      res.push([p[0]+f*(q[0]-p[0]),p[1]+f*(q[1]-p[1]),mz]);
    }}
  }}
  if(res.length<3)return[];
  if(res.length===3)return[[res[0],res[1],res[2]]];
  return[[res[0],res[1],res[2]],[res[0],res[2],res[3]]];
}}
var zbuf=new Float32Array(0),fbImg=null,fbW=0,fbH=0;
function draw(){{
  var cw=Math.max(320,cv.clientWidth||960),ch=Math.max(300,cv.clientHeight||540);
  var dpr=drag?1:Math.min(window.devicePixelRatio||1,1.5);
  var rw=Math.min(drag?720:1280,Math.max(320,Math.round(cw*dpr)));
  var rh=Math.max(200,Math.round(rw*(ch/cw)));
  if(cv.width!==rw||cv.height!==rh){{cv.width=rw;cv.height=rh;}}
  var n=rw*rh;
  if(zbuf.length!==n)zbuf=new Float32Array(n);
  zbuf.fill(1e30);
  var useImg=Boolean(ctx&&ctx.createImageData&&ctx.putImageData);
  if(useImg&&(fbW!==rw||fbH!==rh||!fbImg)){{fbImg=ctx.createImageData(rw,rh);fbW=rw;fbH=rh;}}
  var buf=useImg?fbImg.data:null;
  if(buf){{
    for(var y=0;y<rh;y++){{
      var t=y/Math.max(1,rh-1);
      var br=Math.round(14-3*t),bgc=Math.round(20-6*t),bb=Math.round(27-9*t);
      var row=y*rw*4;
      for(var x=0;x<rw;x++){{var idx=row+x*4;buf[idx]=br;buf[idx+1]=bgc;buf[idx+2]=bb;buf[idx+3]=255;}}
    }}
  }}else if(ctx){{
    ctx.fillStyle='#0b0e12';ctx.fillRect(0,0,rw,rh);
  }}
  var sy=Math.sin(cam.yaw),cy=Math.cos(cam.yaw),sp=Math.sin(cam.pitch),cp=Math.cos(cam.pitch);
  var eye=[cam.target[0]+cam.dist*cp*cy,cam.target[1]+cam.dist*cp*sy,cam.target[2]+cam.dist*sp];
  var fwd=norm([cam.target[0]-eye[0],cam.target[1]-eye[1],cam.target[2]-eye[2]]);
  var rt=cross(fwd,[0,0,1]);if(Math.hypot(rt[0],rt[1],rt[2])<1e-5)rt=[-sy,cy,0];rt=norm(rt);
  var up=cross(rt,fwd),scale=(0.5*rh)/Math.tan((42*Math.PI/180)*0.5),near=Math.max(0.05,cam.dist*0.02);
  function toCam(x,y,z){{
    var dx=x-eye[0],dy=y-eye[1],dz=z-eye[2];
    return[rt[0]*dx+rt[1]*dy+rt[2]*dz,up[0]*dx+up[1]*dy+up[2]*dz,fwd[0]*dx+fwd[1]*dy+fwd[2]*dz];
  }}
  function projCam(c){{return[0.5*rw+(c[0]*scale)/c[2],0.5*rh-(c[1]*scale)/c[2],c[2]];}}
  function pr(x,y,z){{
    var c=toCam(x,y,z);
    if(c[2]<=near)return null;
    return projCam(c);
  }}
  function clipTriNear(a,b,c){{
    var poly=[a,b,c],res=[];
    for(var i=0;i<3;i++){{
      var p=poly[i],q=poly[(i+1)%3],pi=p[2]>=near,qi=q[2]>=near;
      if(pi)res.push(p);
      if(pi!==qi){{
        var dz=q[2]-p[2],f=Math.abs(dz)>1e-12?(near-p[2])/dz:0;
        res.push([p[0]+f*(q[0]-p[0]),p[1]+f*(q[1]-p[1]),near]);
      }}
    }}
    if(res.length<3)return[];
    if(res.length===3)return[[res[0],res[1],res[2]]];
    return[[res[0],res[1],res[2]],[res[0],res[2],res[3]]];
  }}
  var TILES=16,tileBins=new Array(TILES*TILES);
  function rasterTri(p0,p1,p2,cr,cg,cb){{
    var fminX=Math.min(p0[0],p1[0],p2[0]),fmaxX=Math.max(p0[0],p1[0],p2[0]);
    var fminY=Math.min(p0[1],p1[1],p2[1]),fmaxY=Math.max(p0[1],p1[1],p2[1]);
    var minX=Math.max(0,Math.floor(fminX));
    var maxX=Math.min(rw-1,Math.ceil(fmaxX));
    var minY=Math.max(0,Math.floor(fminY));
    var maxY=Math.min(rh-1,Math.ceil(fmaxY));
    if(minX>maxX||minY>maxY)return;
    var x0=p0[0],y0=p0[1],x1=p1[0],y1=p1[1],x2=p2[0],y2=p2[1];
    var area=(x1-x0)*(y2-y0)-(y1-y0)*(x2-x0);
    if(Math.abs(area)<1e-6)return;
    var invA=1/area,iz0=1/p0[2],iz1=1/p1[2],iz2=1/p2[2];
    var entry=[x0,y0,iz0,x1,y1,iz1,x2,y2,iz2,invA,fminX,fmaxX,fminY,fmaxY];
    var tx0=Math.max(0,Math.min(TILES-1,Math.floor(fminX*TILES/rw)));
    var tx1=Math.max(0,Math.min(TILES-1,Math.floor(fmaxX*TILES/rw)));
    var ty0=Math.max(0,Math.min(TILES-1,Math.floor(fminY*TILES/rh)));
    var ty1=Math.max(0,Math.min(TILES-1,Math.floor(fmaxY*TILES/rh)));
    for(var ty=ty0;ty<=ty1;ty++){{
      for(var tx=tx0;tx<=tx1;tx++){{
        var ti=ty*TILES+tx;
        if(!tileBins[ti])tileBins[ti]=[entry];else tileBins[ti].push(entry);
      }}
    }}
    for(var py=minY;py<=maxY;py++){{
      var y=py+0.5,rowOff=py*rw;
      for(var px=minX;px<=maxX;px++){{
        var x=px+0.5;
        var w0=((x1-x)*(y2-y)-(y1-y)*(x2-x))*invA;
        var w1=((x2-x)*(y0-y)-(y2-y)*(x0-x))*invA;
        var w2=1-w0-w1;
        if(w0>=-1e-5&&w1>=-1e-5&&w2>=-1e-5){{
          var dep=1/(w0*iz0+w1*iz1+w2*iz2);
          var zi=rowOff+px;
          if(dep<zbuf[zi]){{
            zbuf[zi]=dep;
            if(buf){{var bi=zi*4;buf[bi]=cr;buf[bi+1]=cg;buf[bi+2]=cb;buf[bi+3]=255;}}
          }}
        }}
      }}
    }}
  }}
  var activeClip=Number(clipR.value)<100;
  for(var i=0;i<D.tris.length;i++){{
    var tr=D.tris[i];
    if(activeClip&&tr[2]>clipZ&&tr[5]>clipZ&&tr[8]>clipZ)continue;
    var nd=0.28+0.72*Math.abs(tr[9]*0.45+tr[10]*0.55+tr[11]*0.70);
    var cr=Math.min(255,Math.round(tr[12]*nd)),cg=Math.min(255,Math.round(tr[13]*nd)),cb=Math.min(255,Math.round(tr[14]*nd));
    var sub=activeClip&&(tr[2]>clipZ||tr[5]>clipZ||tr[8]>clipZ)
      ?clipTriZ([tr[0],tr[1],tr[2]],[tr[3],tr[4],tr[5]],[tr[6],tr[7],tr[8]],clipZ)
      :[[[tr[0],tr[1],tr[2]],[tr[3],tr[4],tr[5]],[tr[6],tr[7],tr[8]]]];
    for(var s=0;s<sub.length;s++){{
      var st=sub[s];
      var c0=toCam(st[0][0],st[0][1],st[0][2]),c1=toCam(st[1][0],st[1][1],st[1][2]),c2=toCam(st[2][0],st[2][1],st[2][2]);
      if(c0[2]<near&&c1[2]<near&&c2[2]<near)continue;
      if(c0[2]>=near&&c1[2]>=near&&c2[2]>=near){{
        rasterTri(projCam(c0),projCam(c1),projCam(c2),cr,cg,cb);
      }}else{{
        var cn=clipTriNear(c0,c1,c2);
        for(var u=0;u<cn.length;u++)rasterTri(projCam(cn[u][0]),projCam(cn[u][1]),projCam(cn[u][2]),cr,cg,cb);
      }}
    }}
  }}
  if(useImg&&fbImg)ctx.putImageData(fbImg,0,0);
  projPts=[];
  var zBias=Math.max(D.radius*0.012,1e-4),sxScale=cw/rw,syScale=ch/rh;
  var vis=[];
  for(var k=0;k<D.pts.length;k++){{
    var pt=D.pts[k];
    var x=stage==='before'?pt[3]:pt[0],y=stage==='before'?pt[4]:pt[1],z=stage==='before'?pt[5]:pt[2];
    if(activeClip&&z>clipZ)continue;
    var isWorst=stage==='after'&&k===D.worstIdx;
    if(!isWorst&&stage==='after'&&D.tris.length&&pt.length>=15){{
      var nlen=Math.hypot(pt[12],pt[13],pt[14]);
      if(nlen>0.5){{
        var vx=eye[0]-x,vy=eye[1]-y,vz=eye[2]-z,vl=Math.hypot(vx,vy,vz)||1;
        if((pt[12]*vx+pt[13]*vy+pt[14]*vz)/(nlen*vl)<-0.05)continue;
      }}
    }}
    var pp=pr(x,y,z);if(!pp)continue;
    var ix=Math.floor(pp[0]),iy=Math.floor(pp[1]);
    if(ix<0||iy<0||ix>=rw||iy>=rh)continue;
    if(!isWorst&&D.tris.length){{
      if(pp[2]>zbuf[iy*rw+ix]+zBias)continue;
      var tx=Math.max(0,Math.min(TILES-1,Math.floor(pp[0]*TILES/rw)));
      var ty=Math.max(0,Math.min(TILES-1,Math.floor(pp[1]*TILES/rh)));
      var bin=tileBins[ty*TILES+tx];
      if(bin){{
        var sx=pp[0],sy=pp[1],occ=false;
        for(var b=0;b<bin.length;b++){{
          var q=bin[b];
          if(sx<q[10]||sx>q[11]||sy<q[12]||sy>q[13])continue;
          var bw0=((q[3]-sx)*(q[7]-sy)-(q[4]-sy)*(q[6]-sx))*q[9];
          var bw1=((q[6]-sx)*(q[1]-sy)-(q[7]-sy)*(q[0]-sx))*q[9];
          var bw2=1-bw0-bw1;
          if(bw0>=-1e-6&&bw1>=-1e-6&&bw2>=-1e-6){{
            var tdep=1/(bw0*q[2]+bw1*q[5]+bw2*q[8]);
            if(tdep+zBias<pp[2]){{occ=true;break;}}
          }}
        }}
        if(occ)continue;
      }}
    }}
    var isOut=stage==='after'&&(pt[11]==='over'||pt[11]==='under');
    var col=stage==='before'?'rgb(166,178,192)':('rgb('+pt[6]+','+pt[7]+','+pt[8]+')');
    vis.push([pp[2],pp[0],pp[1],col,isOut?6:4,pt[9],pt[10],pt[11],isWorst]);
  }}
  vis.sort(function(a,b){{return b[0]-a[0];}});
  for(var m=0;m<vis.length;m++){{
    var v=vis[m],sz=Math.max(4,Math.round(v[4]*(rw/cw))),half=sz*0.5;
    if(ctx){{
      ctx.fillStyle='#0b0e12';ctx.fillRect(v[1]-half-1,v[2]-half-1,sz+2,sz+2);
      ctx.fillStyle=v[3];ctx.fillRect(v[1]-half,v[2]-half,sz,sz);
      if(stage==='after'&&v[8]){{ctx.strokeStyle='#befa65';ctx.lineWidth=2;ctx.strokeRect(v[1]-8,v[2]-8,16,16);}}
    }}
    projPts.push([v[1]*sxScale,v[2]*syScale,v[6],v[5],v[7],v[0]]);
  }}
}}
function setView(v){{
  cam.target=D.target.slice();cam.dist=D.radius*3.25;
  if(v==='iso'||v==='fit'){{cam.yaw=-0.83;cam.pitch=0.50;}}
  else if(v==='top'){{cam.yaw=-Math.PI/2;cam.pitch=1.50;}}
  else if(v==='front'){{cam.yaw=-Math.PI/2;cam.pitch=0.08;}}
  else if(v==='side'){{cam.yaw=0;cam.pitch=0.08;}}
  draw();
}}
function endDrag(e){{
  if(e&&activePtrs.has(e.pointerId))activePtrs.delete(e.pointerId);
  if(activePtrs.size<2)pinchDist=0;
  var was=drag;drag=false;pan=false;
  if(was)draw();
}}
cv.addEventListener('pointerdown',function(e){{
  e.preventDefault();
  activePtrs.set(e.pointerId,[e.clientX,e.clientY]);
  if(activePtrs.size===2){{
    var arr=Array.from(activePtrs.values());
    pinchDist=Math.hypot(arr[0][0]-arr[1][0],arr[0][1]-arr[1][1]);
    drag=true;pan=false;return;
  }}
  drag=true;pan=e.shiftKey||e.button===2;lx=e.clientX;ly=e.clientY;
  if(cv.setPointerCapture)cv.setPointerCapture(e.pointerId);
}});
cv.addEventListener('contextmenu',function(e){{e.preventDefault();}});
cv.addEventListener('pointermove',function(e){{
  if(activePtrs.has(e.pointerId))activePtrs.set(e.pointerId,[e.clientX,e.clientY]);
  if(activePtrs.size===2){{
    var arr=Array.from(activePtrs.values());
    var nd=Math.hypot(arr[0][0]-arr[1][0],arr[0][1]-arr[1][1]);
    if(pinchDist>10&&nd>10){{
      cam.dist=Math.max(D.radius*0.2,Math.min(D.radius*16,cam.dist*(pinchDist/nd)));
      pinchDist=nd;draw();
    }}
    return;
  }}
  if(!drag){{
    var r=cv.getBoundingClientRect(),mx=e.clientX-r.left,my=e.clientY-r.top,best=null,bd=144;
    for(var i=0;i<projPts.length;i++){{
      var q=projPts[i],d=(q[0]-mx)*(q[0]-mx)+(q[1]-my)*(q[1]-my);
      if(d<bd||(!best&&d<bd)||((best&&Math.abs(d-bd)<1)&&q[5]<best[5])){{best=q;bd=d;}}
    }}
    if(best){{
      if(stage==='before')probeL.textContent='Pt #'+best[2]+' · raw pose (switch to After to evaluate)';
      else if(best[3]!==null)probeL.textContent='Pt #'+best[2]+' · '+(best[3]>=0?'+':'')+best[3].toFixed(4)+' mm ('+best[4].toUpperCase()+')';
      else if(best[4]==='unmatched')probeL.textContent='Pt #'+best[2]+' · unmatched';
      else probeL.textContent='Pt #'+best[2]+' · view point';
    }}else{{
      probeL.textContent=activeHint();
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
cv.addEventListener('pointerup',endDrag);
cv.addEventListener('pointercancel',endDrag);
cv.addEventListener('wheel',function(e){{e.preventDefault();cam.dist=Math.max(D.radius*0.2,Math.min(D.radius*16,cam.dist*(e.deltaY<0?0.88:1.14)));draw();}},{{passive:false}});
clipR.addEventListener('input',function(){{var pct=Number(clipR.value);clipZ=pct>=100?z1+100:z0+(z1-z0)*(pct/100);probeL.textContent=activeHint();syncClipLbl();draw();}});
if(bBefore)bBefore.onclick=function(){{stage='before';syncStageUI();draw();}};
if(bAfter)bAfter.onclick=function(){{stage='after';syncStageUI();draw();}};
if(bWorst)bWorst.onclick=function(){{
  if(D.worstIdx!==null&&D.pts[D.worstIdx]){{
    var wp=D.pts[D.worstIdx];stage='after';clipR.value='100';clipZ=z1+100;syncStageUI();syncClipLbl();
    cam.target=[wp[0],wp[1],wp[2]];
    if(wp.length>=15){{
      var nx=wp[12],ny=wp[13],nz=wp[14],nl=Math.hypot(nx,ny,nz);
      if(nl>0.5){{
        var horiz=Math.hypot(nx,ny);
        cam.yaw=horiz>1e-4?Math.atan2(ny,nx):-0.83;
        var p=Math.asin(Math.max(-0.96,Math.min(0.96,nz/nl)));
        if(Math.abs(p)<0.16)p=0.24;
        cam.pitch=Math.max(-1.45,Math.min(1.45,p));
      }}
    }}
    cam.dist=Math.max(D.radius*0.9,Math.min(cam.dist,D.radius*1.8));
    draw();
    if(wp[9]!==null)probeL.textContent='Worst #'+wp[10]+' · '+(wp[9]>=0?'+':'')+wp[9].toFixed(4)+' mm ('+wp[11].toUpperCase()+')';
  }}
}};
document.getElementById('b-fit').onclick=function(){{setView('fit');}};
document.getElementById('b-iso').onclick=function(){{setView('iso');}};
document.getElementById('b-top').onclick=function(){{setView('top');}};
document.getElementById('b-front').onclick=function(){{setView('front');}};
document.getElementById('b-side').onclick=function(){{setView('side');}};
document.getElementById('b-png').onclick=function(){{draw();var a=document.createElement('a');a.href=cv.toDataURL('image/png');a.download='metrologymaven-3d.png';a.click();}};
document.getElementById('b-copy').onclick=function(){{
  var dg=activeDigest(),shortD=dg.length>22?(dg.slice(0,22)+'…'):dg;
  if(navigator.clipboard&&navigator.clipboard.writeText){{
    navigator.clipboard.writeText(dg).then(function(){{probeL.textContent='Copied '+shortD;}},function(){{probeL.textContent='Digest: '+shortD;}});
  }}else{{probeL.textContent='Digest: '+shortD;}}
}};
syncStageUI();syncClipLbl();window.addEventListener('resize',draw);draw();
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
        footer_right_html = footer_right_html,
        payload_json = payload_json,
    )
}
