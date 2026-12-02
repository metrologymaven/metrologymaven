//! 4×4 headless RGBA8 + layout + GPUI AccessKit + Machado CVD artifact exporter
//! (`REQ-VIZ.SHELL.SPKGPUI-004`, `AC-4`).
//!
//! Exports all 16 `(theme, scale_pct)` cells (`{light, dark, hc, floor} × {75, 100, 150, 200}`)
//! rendered genuinely by GPUI + [`SoftwareSceneRenderer`], with strict `fid-northstar audit-ui`
//! schema-v1 canonical JSON emitted exclusively via `fid-canon` (zero `serde_json`).

use crate::error::GpuiSpikeError;
use crate::gpui_view::{
    verify_tree_update_roles, workspace_geometry, CapturedFrameLayout, ExportedLayoutBox, ExportedProbeRegion, Rect2d,
    SpikeWorkspaceView,
};
use crate::headless_platform::SpikeHarness;
use crate::table100k::CharTable;
use crate::theme::{StatusCvdPairSpec, ThemeId, TokenBundle};
use crate::tree10k::{ElementTree, TreeAction};
use crate::viewport::{sample_scene_digest, ExternalViewportSurface as _, FidRenderViewport, ProbeOutcome};
use fid_canon::CValue;
use gpui::AppContext as _;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Required zoom scales for `--require-matrix`.
pub const MATRIX_SCALES_PCT: [u16; 4] = [75, 100, 150, 200];

/// Summary of an exported 4×4 `audit-ui` artifact directory.
#[derive(Debug, Clone)]
pub struct ExportSummary {
    pub frames_exported: usize,
    pub status_pairs_exported: usize,
    pub probe_outcome: ProbeOutcome,
    pub manifest_digest: String,
}

/// Exports all 16 `(theme, scale_pct)` frames, 16 per-frame layout JSONs, 16 verbatim GPUI
/// `window.debug_a11y_tree_json()` dumps, `status_pairs.json`, and `manifest.json` into `out_dir`.
pub fn export_audit_matrix(repo_root: &Path, out_dir: &Path) -> Result<ExportSummary, GpuiSpikeError> {
    let tokens_dir = repo_root.join("design/tokens");
    let bundle = TokenBundle::load_from_dir(&tokens_dir)?;
    let tree_path = repo_root.join("fixtures/viz/tree-10k/tree.tsv");
    let mut tree = ElementTree::load_file(&tree_path)?;
    let table = CharTable::fixture()?;
    let policy_path = repo_root.join("platform/gpu-policy.toml");
    let policy_opt = policy_path.exists().then_some(policy_path.as_path());

    // Expand the first root so the rendered Element Tree displays both parent and child TreeItems.
    let mut expanded_tree_preview = crate::tree10k::TreeView::new(&tree);
    expanded_tree_preview.apply(&mut tree, &TreeAction::Right);
    let _ = expanded_tree_preview;

    fs::create_dir_all(out_dir.join("frames"))?;
    fs::create_dir_all(out_dir.join("layouts"))?;
    fs::create_dir_all(out_dir.join("a11y"))?;

    let initial_tokens = bundle.theme(ThemeId::Light)?.clone();
    let initial_geom = workspace_geometry(&initial_tokens, 100);
    let viewport = FidRenderViewport::new_headless(policy_opt)?;
    let probe_outcome = viewport.probe_outcome().clone();
    let scene_digest = sample_scene_digest(1);

    let mut harness = SpikeHarness::open(
        initial_geom.win_w as f32,
        initial_geom.win_h as f32,
        1.0,
        initial_tokens.surface_base,
        move |_window, cx| {
            cx.new(|cx| {
                let mut view = SpikeWorkspaceView::new(initial_tokens, 100, viewport, scene_digest, tree, table, cx);
                // Expand the first root node in the live GPUI tree view so children are visible.
                let t = view.tree_panel_mut();
                t.view.apply(&mut t.tree, &TreeAction::Right);
                view
            })
        },
    )?;

    let mut frame_entries = Vec::with_capacity(16);

    for theme_id in ThemeId::ALL {
        let tokens = bundle.theme(theme_id)?.clone();
        for scale_pct in MATRIX_SCALES_PCT {
            let geom = workspace_geometry(&tokens, scale_pct);
            let rem_px = 16.0 * (f32::from(scale_pct) / 100.0);

            harness.set_clear_bg(tokens.surface_base);
            harness.set_size_and_scale(geom.win_w as f32, geom.win_h as f32, 1.0);
            harness.set_rem_size(rem_px)?;
            let tokens_clone = tokens.clone();
            harness.update_view(|view, _window, cx| {
                view.set_theme_and_scale(tokens_clone, scale_pct, cx);
            })?;
            harness.draw_frame()?;

            let img = harness.render_to_image()?;
            let width = img.width();
            let height = img.height();
            let raw_rgba = img.into_raw();

            let layout = harness.update_view(|view, _window, _cx| view.captured_layout())?;
            let a11y_json = harness.debug_a11y_tree_json()?;
            let tree_update = harness
                .last_tree_update()
                .ok_or_else(|| GpuiSpikeError::A11yMissingRole("no accesskit::TreeUpdate captured on draw".into()))?;
            verify_tree_update_roles(&tree_update)?;

            let frame_id = format!("{}-{scale_pct}", theme_id.as_str());
            let rgba_rel = format!("frames/{frame_id}.rgba");
            let layout_rel = format!("layouts/{frame_id}.json");
            let a11y_rel = format!("a11y/{frame_id}.json");

            fs::write(out_dir.join(&rgba_rel), &raw_rgba)?;
            write_canonical_json(&out_dir.join(&layout_rel), &layout_to_cvalue(&layout))?;
            fs::write(out_dir.join(&a11y_rel), a11y_json.as_bytes())?;

            frame_entries.push(frame_spec_to_cvalue(
                &frame_id,
                theme_id,
                scale_pct,
                width,
                height,
                &tokens.surface_base.to_hex(),
                &rgba_rel,
                &layout_rel,
                &a11y_rel,
                &layout,
            )?);
        }
    }

    let status_pairs_rel = "status_pairs.json";
    write_canonical_json(&out_dir.join(status_pairs_rel), &status_pairs_to_cvalue(&bundle.status_pairs))?;

    let mut manifest = BTreeMap::new();
    manifest.insert("schema".to_string(), CValue::Num(1.0));
    manifest.insert("suite".to_string(), CValue::Str("fid-spike-gpui".to_string()));
    manifest.insert("frames".to_string(), CValue::Arr(frame_entries));
    manifest.insert("status_pairs_path".to_string(), CValue::Str(status_pairs_rel.to_string()));
    let manifest_val = CValue::Obj(manifest);
    let manifest_bytes = fid_canon::to_canonical_bytes(&manifest_val)?;
    let manifest_digest = fid_canon::digest_bytes(&manifest_bytes).to_string();
    fs::write(out_dir.join("manifest.json"), &manifest_bytes)?;

    Ok(ExportSummary {
        frames_exported: 16,
        status_pairs_exported: bundle.status_pairs.len(),
        probe_outcome,
        manifest_digest,
    })
}

fn write_canonical_json(path: &Path, val: &CValue) -> Result<(), GpuiSpikeError> {
    let bytes = fid_canon::to_canonical_bytes(val)?;
    fs::write(path, bytes)?;
    Ok(())
}

fn rect_to_cvalue(r: Rect2d) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("x".to_string(), CValue::Num(r.x));
    m.insert("y".to_string(), CValue::Num(r.y));
    m.insert("w".to_string(), CValue::Num(r.w));
    m.insert("h".to_string(), CValue::Num(r.h));
    CValue::Obj(m)
}

fn layout_box_to_cvalue(b: &ExportedLayoutBox) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("id".to_string(), CValue::Str(b.id.clone()));
    if let Some(parent) = &b.parent_id {
        m.insert("parent_id".to_string(), CValue::Str(parent.clone()));
    }
    m.insert("rect".to_string(), rect_to_cvalue(b.rect));
    if let Some(tb) = b.text_bounds {
        m.insert("text_bounds".to_string(), rect_to_cvalue(tb));
    }
    m.insert("interactive".to_string(), CValue::Bool(b.interactive));
    m.insert("kiosk_mode".to_string(), CValue::Bool(b.kiosk_mode));
    if let Some((col, x)) = &b.decimal_column {
        let mut dm = BTreeMap::new();
        dm.insert("column".to_string(), CValue::Str(col.clone()));
        dm.insert("x".to_string(), CValue::Num(*x));
        m.insert("decimal_column".to_string(), CValue::Obj(dm));
    }
    CValue::Obj(m)
}

fn layout_to_cvalue(layout: &CapturedFrameLayout) -> CValue {
    let boxes: Vec<CValue> = layout.boxes.values().map(layout_box_to_cvalue).collect();
    let mut root = BTreeMap::new();
    root.insert("schema".to_string(), CValue::Num(1.0));
    root.insert("boxes".to_string(), CValue::Arr(boxes));
    CValue::Obj(root)
}

fn probe_to_cvalue(p: &ExportedProbeRegion) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("id".to_string(), CValue::Str(p.id.clone()));
    m.insert("tag".to_string(), CValue::Str(p.tag.to_string()));
    m.insert("rect".to_string(), rect_to_cvalue(p.rect));
    m.insert("min_wcag".to_string(), CValue::Num(p.min_wcag));
    m.insert("min_apca_lc".to_string(), CValue::Num(p.min_apca_lc));
    CValue::Obj(m)
}

#[allow(clippy::too_many_arguments)]
fn frame_spec_to_cvalue(
    frame_id: &str,
    theme_id: ThemeId,
    scale_pct: u16,
    width: u32,
    height: u32,
    bg_hex: &str,
    rgba_rel: &str,
    layout_rel: &str,
    a11y_rel: &str,
    layout: &CapturedFrameLayout,
) -> Result<CValue, GpuiSpikeError> {
    if layout.probes.is_empty() {
        return Err(GpuiSpikeError::PerceptualViolation(format!("frame {frame_id} captured zero text probe regions")));
    }
    let regions: Vec<CValue> = layout.probes.values().map(probe_to_cvalue).collect();
    let mut m = BTreeMap::new();
    m.insert("id".to_string(), CValue::Str(frame_id.to_string()));
    m.insert("theme".to_string(), CValue::Str(theme_id.as_str().to_string()));
    m.insert("scale_pct".to_string(), CValue::Num(f64::from(scale_pct)));
    m.insert("width".to_string(), CValue::Num(f64::from(width)));
    m.insert("height".to_string(), CValue::Num(f64::from(height)));
    m.insert("bg_hex".to_string(), CValue::Str(bg_hex.to_string()));
    m.insert("rgba_path".to_string(), CValue::Str(rgba_rel.to_string()));
    m.insert("regions".to_string(), CValue::Arr(regions));
    m.insert("layout_path".to_string(), CValue::Str(layout_rel.to_string()));
    m.insert("a11y_path".to_string(), CValue::Str(a11y_rel.to_string()));
    Ok(CValue::Obj(m))
}

fn status_pairs_to_cvalue(pairs: &[StatusCvdPairSpec]) -> CValue {
    let arr: Vec<CValue> = pairs
        .iter()
        .map(|p| {
            let mut m = BTreeMap::new();
            m.insert("id".to_string(), CValue::Str(p.id.clone()));
            m.insert("theme".to_string(), CValue::Str(p.theme.as_str().to_string()));
            m.insert("a_label".to_string(), CValue::Str(p.a_label.clone()));
            m.insert("a_hex".to_string(), CValue::Str(p.a_hex.clone()));
            m.insert("a_glyph".to_string(), CValue::Str(p.a_glyph.clone()));
            m.insert("a_text".to_string(), CValue::Str(p.a_text.clone()));
            m.insert("b_label".to_string(), CValue::Str(p.b_label.clone()));
            m.insert("b_hex".to_string(), CValue::Str(p.b_hex.clone()));
            m.insert("b_glyph".to_string(), CValue::Str(p.b_glyph.clone()));
            m.insert("b_text".to_string(), CValue::Str(p.b_text.clone()));
            m.insert("min_delta_e".to_string(), CValue::Num(p.min_delta_e));
            CValue::Obj(m)
        })
        .collect();
    let mut root = BTreeMap::new();
    root.insert("schema".to_string(), CValue::Num(1.0));
    root.insert("status_pairs".to_string(), CValue::Arr(arr));
    CValue::Obj(root)
}
