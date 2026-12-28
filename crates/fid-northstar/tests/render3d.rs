//! Integration tests and falsifiable negative controls for `fid_northstar::render3d`
//! (M12 Track C2: real `fid-render` + `fid-view` 3D viewport, golden-cube parity, pixel coverage,
//! and 650-anchor Z-buffer occlusion / 500-callout 2-opt layout).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fid_northstar::p2_visual::{Callout3d, Rect2d, Rgb8};
use fid_northstar::render3d::{
    audit_callout_occlusion, audit_viewport_buffers, build_metrology_assembly, rasterize_clip_triangles,
    ray_anchor_visibility, run_render3d_suite, CameraProjection, ClipTriangle, PlacedCallout, Render3dBackend,
    ViewportAuditConfig, BG_COLOR, LAYOUT_H, LAYOUT_W, VIEWPORT_H, VIEWPORT_W,
};
use fid_render::scene::idtab::{Identity, RenderId};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct GoldenExpect {
    px: u32,
    py: u32,
    rid: u32,
    prims: [u32; 2],
    depth: f64,
}

#[test]
fn golden_cube_cpu_rasterizer_matches_independent_python_reference() {
    let path = repo_root().join("fixtures").join("viz").join("golden-cube").join("cube.txt");
    let text = std::fs::read_to_string(&path).expect("golden-cube/cube.txt must exist");

    let mut width = 0u32;
    let mut height = 0u32;
    let mut tris = Vec::new();
    let mut expects = Vec::new();
    let mut background = (0u32, 0u32);

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        match w[0] {
            "size" => {
                width = w[1].parse().unwrap();
                height = w[2].parse().unwrap();
            }
            "tri" => {
                let rid: u32 = w[1].parse().unwrap();
                let prim: u32 = w[2].parse().unwrap();
                let f = |i: usize| -> f64 { w[i].parse().unwrap() };
                tris.push(ClipTriangle {
                    render_id: rid,
                    prim_idx: prim,
                    verts: [[f(3), f(4), f(5), f(6)], [f(7), f(8), f(9), f(10)], [f(11), f(12), f(13), f(14)]],
                    color: Rgb8::new(128, 128, 128),
                });
            }
            "expect" => {
                expects.push(GoldenExpect {
                    px: w[1].parse().unwrap(),
                    py: w[2].parse().unwrap(),
                    rid: w[3].parse().unwrap(),
                    prims: [w[4].parse().unwrap(), w[5].parse().unwrap()],
                    depth: w[6].parse().unwrap(),
                });
            }
            "background" => {
                background = (w[1].parse().unwrap(), w[2].parse().unwrap());
            }
            other => assert!(other.is_empty(), "unexpected cube.txt directive: {other}"),
        }
    }

    assert_eq!((width, height), (64, 64));
    assert_eq!(tris.len(), 12);
    assert_eq!(expects.len(), 3);

    let out = rasterize_clip_triangles(width, height, BG_COLOR, &tris);
    assert_eq!(out.id_buf.len(), 64 * 64);
    assert_eq!(out.depth_buf.len(), 64 * 64);

    for e in &expects {
        let idx = (e.py as usize) * (width as usize) + (e.px as usize);
        let id_pair = out.id_buf[idx];
        assert_eq!(id_pair[0], e.rid, "face-centre RenderId mismatch at ({},{})", e.px, e.py);
        assert!(
            e.prims.contains(&id_pair[1]),
            "face-centre prim {} not in {:?} at ({},{})",
            id_pair[1],
            e.prims,
            e.px,
            e.py
        );
        let got_d = f64::from(out.depth_buf[idx]);
        let rel = (got_d - e.depth).abs() / e.depth;
        assert!(rel < 1e-4, "depth {got_d} vs reference {} (rel={rel:.3e}) at ({},{})", e.depth, e.px, e.py);
    }

    let bg_idx = (background.1 as usize) * (width as usize) + (background.0 as usize);
    assert_eq!(out.id_buf[bg_idx], [0, 0], "background pixel must be [0,0]");
    assert_eq!(out.depth_buf[bg_idx], 0.0, "background depth must be 0.0");

    let seen: Vec<u32> = out.id_buf.iter().map(|p| p[0]).collect::<BTreeSet<_>>().into_iter().collect();
    assert_eq!(seen, vec![0, 101, 103, 105], "only background and visible cube faces may appear");
}

#[test]
fn live_render3d_suite_emits_all_six_metrics_and_is_d0_deterministic() {
    let root = repo_root();
    let run0 = run_render3d_suite(&root).expect("first render3d suite run must pass");
    let run1 = run_render3d_suite(&root).expect("second render3d suite run must pass");

    assert_eq!(run0.p1_metrics.len(), 2);
    assert_eq!(run0.p2_metrics.len(), 4);

    let all_ids: BTreeSet<&str> = run0.p1_metrics.iter().chain(run0.p2_metrics.iter()).map(|m| m.id.as_str()).collect();
    for required in [
        "p1.render.scene_proj_kelem_s",
        "p1.render.viewport_frame_ms",
        "p2.render3d.viewport_coverage_pct",
        "p2.callout3d.occlusion_errors",
        "p2.callout3d.overlap_count",
        "p2.callout3d.crossing_pct",
    ] {
        assert!(all_ids.contains(required), "missing metric '{required}'");
    }

    for m in run0.p1_metrics.iter().chain(run0.p2_metrics.iter()) {
        assert!(m.digest.starts_with("sha256:"), "metric '{}' must emit sha256 digest", m.id);
        assert_eq!(m.digest.len(), 71, "metric '{}' sha256 digest length mismatch", m.id);
        assert!(m.value.is_finite(), "metric '{}' must be finite", m.id);
    }

    assert!(run0.coverage_pct >= 25.0 && run0.coverage_pct <= 95.0, "unexpected coverage {:.2}%", run0.coverage_pct);
    assert_eq!(run0.occlusion_errors, 0);
    assert_eq!(run0.overlap_count, 0);
    assert_eq!(run0.crossing_pct, 0.0);

    // 2-run D0 determinism across ID/depth buffers and all metric digests.
    assert_eq!(run0.id_buf, run1.id_buf, "ID buffer must be D0 deterministic");
    assert_eq!(run0.depth_buf, run1.depth_buf, "depth buffer must be D0 deterministic");
    for (m0, m1) in run0.p2_metrics.iter().zip(run1.p2_metrics.iter()) {
        assert_eq!(m0.id, m1.id);
        assert_eq!(m0.value.to_bits(), m1.value.to_bits(), "metric '{}' value drifted", m0.id);
        assert_eq!(m0.digest, m1.digest, "metric '{}' digest drifted", m0.id);
    }
    assert_eq!(run0.p1_metrics[0].digest, run1.p1_metrics[0].digest, "SceneGraph digest must be D0 identical");

    // Windows CI runs live DX12 WARP (`Render3dBackend::Wgpu`) and verifies GPU-vs-CPU parity.
    #[cfg(windows)]
    {
        assert!(
            matches!(run0.backend, Render3dBackend::Wgpu { .. }),
            "Windows must execute live wgpu DX12 WARP adapter, got {:?}",
            run0.backend
        );
        let assembly = build_metrology_assembly().unwrap();
        let cpu = rasterize_clip_triangles(VIEWPORT_W, VIEWPORT_H, BG_COLOR, &assembly.clip_tris);
        for probe in &assembly.probes {
            let idx = (probe.py as usize) * (VIEWPORT_W as usize) + (probe.px as usize);
            assert_eq!(run0.id_buf[idx][0], cpu.id_buf[idx][0], "GPU-vs-CPU ID mismatch at {}", probe.label);
            let rel = (f64::from(run0.depth_buf[idx]) - f64::from(cpu.depth_buf[idx])).abs()
                / f64::from(cpu.depth_buf[idx]).max(1e-12);
            assert!(rel < 1e-3, "GPU-vs-CPU depth mismatch at {}: rel={rel:.3e}", probe.label);
        }
        let cpu_cov = (cpu.id_buf.iter().filter(|p| p[0] != 0).count() as f64 / cpu.id_buf.len() as f64) * 100.0;
        assert!(
            (run0.coverage_pct - cpu_cov).abs() < 1.0,
            "GPU coverage {:.2}% vs CPU coverage {:.2}% diverged by >= 1%",
            run0.coverage_pct,
            cpu_cov
        );
    }
    #[cfg(not(windows))]
    {
        let _ = matches!(run0.backend, Render3dBackend::Wgpu { .. } | Render3dBackend::CpuRef { .. });
    }
}

#[test]
fn neg1_blank_frame_zero_coverage_rejected() {
    let assembly = build_metrology_assembly().unwrap();
    let total = (VIEWPORT_W * VIEWPORT_H) as usize;
    let id_buf = vec![[0u32, 0u32]; total];
    let depth_buf = vec![0.0_f32; total];
    let cfg = ViewportAuditConfig {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf: &id_buf,
        depth_buf: &depth_buf,
        ids: assembly.graph.ids(),
        probes: &assembly.probes,
        occluded_render_ids: &assembly.occluded_render_ids,
    };
    let err = audit_viewport_buffers(&cfg).expect_err("blank 0% frame must fail anti-gaming check");
    assert_eq!(err.code, "NS-ANTI-GAME");
}

#[test]
fn neg2_overfilled_frame_above_95_pct_rejected() {
    let assembly = build_metrology_assembly().unwrap();
    let total = (VIEWPORT_W * VIEWPORT_H) as usize;
    let live_rid = assembly.probes[0].expected_render_id;
    let id_buf = vec![[live_rid, 0u32]; total];
    let depth_buf = vec![0.5_f32; total];
    let cfg = ViewportAuditConfig {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf: &id_buf,
        depth_buf: &depth_buf,
        ids: assembly.graph.ids(),
        probes: &assembly.probes,
        occluded_render_ids: &assembly.occluded_render_ids,
    };
    let err = audit_viewport_buffers(&cfg).expect_err("over-filled 100% frame must fail anti-gaming check");
    assert_eq!(err.code, "NS-ANTI-GAME");
}

#[test]
fn neg3_unknown_and_retired_render_id_pixels_rejected() {
    let assembly = build_metrology_assembly().unwrap();
    let base = rasterize_clip_triangles(VIEWPORT_W, VIEWPORT_H, BG_COLOR, &assembly.clip_tris);

    // (a) Unknown RenderId not allocated by IdTable.
    let mut bad_unknown = base.id_buf.clone();
    let mut depth_u = base.depth_buf.clone();
    let pixel_idx = 10 * (VIEWPORT_W as usize) + 10;
    bad_unknown[pixel_idx] = [999_999, 0];
    depth_u[pixel_idx] = 0.5;
    let err_u = audit_viewport_buffers(&ViewportAuditConfig {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf: &bad_unknown,
        depth_buf: &depth_u,
        ids: assembly.graph.ids(),
        probes: &assembly.probes,
        occluded_render_ids: &assembly.occluded_render_ids,
    })
    .expect_err("unknown RenderId pixel must fail closed");
    assert_eq!(err_u.code, "NS-ANTI-GAME");

    // (b) Retired RenderId tombstone appearing in ID buffer.
    let mut retired_ids = assembly.graph.ids().clone();
    let target_rid = RenderId::new(assembly.probes[0].expected_render_id).unwrap();
    let _retired_ident: Identity = retired_ids.retire(target_rid).unwrap();
    let err_r = audit_viewport_buffers(&ViewportAuditConfig {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf: &base.id_buf,
        depth_buf: &base.depth_buf,
        ids: &retired_ids,
        probes: &assembly.probes,
        occluded_render_ids: &assembly.occluded_render_ids,
    })
    .expect_err("retired RenderId pixel must fail closed");
    assert_eq!(err_r.code, "NS-ANTI-GAME");
}

#[test]
fn neg4_perturbed_probe_depth_corrupted_id_and_rear_leak_rejected() {
    let assembly = build_metrology_assembly().unwrap();
    let base = rasterize_clip_triangles(VIEWPORT_W, VIEWPORT_H, BG_COLOR, &assembly.clip_tris);
    let p0 = assembly.probes[0];
    let p0_idx = (p0.py as usize) * (VIEWPORT_W as usize) + (p0.px as usize);

    // (a) Perturbed face-centre depth (+2% > 0.1% limit).
    let mut bad_depth = base.depth_buf.clone();
    bad_depth[p0_idx] *= 1.02;
    let err_d = audit_viewport_buffers(&ViewportAuditConfig {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf: &base.id_buf,
        depth_buf: &bad_depth,
        ids: assembly.graph.ids(),
        probes: &assembly.probes,
        occluded_render_ids: &assembly.occluded_render_ids,
    })
    .expect_err("perturbed face-centre depth must fail closed");
    assert_eq!(err_d.code, "NS-ANTI-GAME");

    // (b) Corrupted face-centre ID (swapped to another valid live RenderId).
    let mut bad_id = base.id_buf.clone();
    bad_id[p0_idx][0] = assembly.probes[1].expected_render_id;
    let err_i = audit_viewport_buffers(&ViewportAuditConfig {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf: &bad_id,
        depth_buf: &base.depth_buf,
        ids: assembly.graph.ids(),
        probes: &assembly.probes,
        occluded_render_ids: &assembly.occluded_render_ids,
    })
    .expect_err("corrupted face-centre RenderId must fail closed");
    assert_eq!(err_i.code, "NS-ANTI-GAME");

    // (c) Strictly rear-face RenderId leaking into a single pixel.
    let mut rear_leak = base.id_buf.clone();
    let mut rear_depth = base.depth_buf.clone();
    let leak_idx = 20 * (VIEWPORT_W as usize) + 20;
    rear_leak[leak_idx] = [assembly.occluded_render_ids[0], 0];
    rear_depth[leak_idx] = 0.25;
    let err_rear = audit_viewport_buffers(&ViewportAuditConfig {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
        id_buf: &rear_leak,
        depth_buf: &rear_depth,
        ids: assembly.graph.ids(),
        probes: &assembly.probes,
        occluded_render_ids: &assembly.occluded_render_ids,
    })
    .expect_err("rear-face RenderId leak must fail closed");
    assert_eq!(err_rear.code, "NS-ANTI-GAME");
}

#[test]
fn neg5_occluded_anchor_leak_increments_occlusion_errors() {
    let assembly = build_metrology_assembly().unwrap();
    let proj = CameraProjection::from_camera(&assembly.camera, VIEWPORT_W, VIEWPORT_H).unwrap();

    let ray_vis: Vec<bool> =
        assembly.anchors.iter().map(|a| ray_anchor_visibility(proj.eye_m, a.world_m, &assembly.world_tris).0).collect();
    let zbuf_vis = ray_vis.clone();

    let mut placed: Vec<PlacedCallout> = assembly
        .anchors
        .iter()
        .zip(ray_vis.iter())
        .filter(|(_, vis)| **vis)
        .enumerate()
        .map(|(k, (a, _))| PlacedCallout {
            callout: Callout3d {
                id: a.id.clone(),
                box_rect: Rect2d::new(10.0 + (k as f64) * 5.0, 10.0, 4.0, 4.0),
                anchor: [12.0 + (k as f64) * 5.0, 14.0],
                tip: [1000.0, 1000.0],
            },
            entity: a.entity,
            is_nonconforms: a.is_nonconforms,
        })
        .collect();

    // Clean baseline has 0 occlusion errors.
    assert_eq!(audit_callout_occlusion(&assembly.anchors, &zbuf_vis, &ray_vis, &placed, LAYOUT_W, LAYOUT_H), 0);

    // (a) Flip Z-buffer visibility on an occluded anchor -> ray-vs-zbuf discrepancy recorded.
    let occ_idx = assembly.anchors.iter().position(|a| !a.expected_visible).unwrap();
    let mut bad_zbuf = zbuf_vis.clone();
    bad_zbuf[occ_idx] = true;
    assert_eq!(
        audit_callout_occlusion(&assembly.anchors, &bad_zbuf, &ray_vis, &placed, LAYOUT_W, LAYOUT_H),
        1,
        "z-buffer misclassification vs ray oracle must increment occlusion_errors"
    );

    // (b) Leak one strictly occluded anchor into `placed` -> occlusion_errors must become > 0.
    let occluded = &assembly.anchors[occ_idx];
    placed.push(PlacedCallout {
        callout: Callout3d {
            id: occluded.id.clone(),
            box_rect: Rect2d::new(100.0, 100.0, 20.0, 14.0),
            anchor: [110.0, 114.0],
            tip: [500.0, 500.0],
        },
        entity: occluded.entity,
        is_nonconforms: false,
    });
    let errs = audit_callout_occlusion(&assembly.anchors, &zbuf_vis, &ray_vis, &placed, LAYOUT_W, LAYOUT_H);
    assert_eq!(errs, 1, "leaking one occluded anchor into placed callouts must record 1 occlusion error");
}

#[test]
fn neg6_dropped_nonconforms_label_and_out_of_viewport_box_increment_occlusion_errors() {
    let assembly = build_metrology_assembly().unwrap();
    let proj = CameraProjection::from_camera(&assembly.camera, VIEWPORT_W, VIEWPORT_H).unwrap();
    let ray_vis: Vec<bool> =
        assembly.anchors.iter().map(|a| ray_anchor_visibility(proj.eye_m, a.world_m, &assembly.world_tris).0).collect();
    let zbuf_vis = ray_vis.clone();

    let base_placed: Vec<PlacedCallout> = assembly
        .anchors
        .iter()
        .zip(ray_vis.iter())
        .filter(|(_, vis)| **vis)
        .enumerate()
        .map(|(k, (a, _))| PlacedCallout {
            callout: Callout3d {
                id: a.id.clone(),
                box_rect: Rect2d::new(10.0 + (k as f64) * 5.0, 10.0, 4.0, 4.0),
                anchor: [12.0 + (k as f64) * 5.0, 14.0],
                tip: [1000.0, 1000.0],
            },
            entity: a.entity,
            is_nonconforms: a.is_nonconforms,
        })
        .collect();

    // (a) Drop one visible NONCONFORMS label -> occlusion_errors >= 1.
    let mut dropped_nc = base_placed.clone();
    let nc_pos = dropped_nc.iter().position(|pc| pc.is_nonconforms).expect("scene must include NONCONFORMS labels");
    dropped_nc.remove(nc_pos);
    let errs_nc = audit_callout_occlusion(&assembly.anchors, &zbuf_vis, &ray_vis, &dropped_nc, LAYOUT_W, LAYOUT_H);
    assert_eq!(errs_nc, 1, "dropping a visible NONCONFORMS label must increment occlusion_errors");

    // (b) Push one placed box outside the 3840x2160 logical viewport -> occlusion_errors >= 1.
    let mut clipped = base_placed;
    clipped[0].callout.box_rect = Rect2d::new(LAYOUT_W - 10.0, 10.0, 24.0, 14.0);
    let errs_clip = audit_callout_occlusion(&assembly.anchors, &zbuf_vis, &ray_vis, &clipped, LAYOUT_W, LAYOUT_H);
    assert_eq!(errs_clip, 1, "out-of-viewport callout box must increment occlusion_errors");
}
