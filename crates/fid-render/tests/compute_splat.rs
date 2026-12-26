//! Verification suite for D-069 single-pass 3-vertex fullscreen compute-resolve point splatting,
//! adapter limit fallbacks, C2 Stepped isolation, CPU oracle parity (`REQ-VIZ.RENDER-011`), and
//! cached `Renderer::render_points` execution.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_render::{
    frame::tier::PointRasterPath as Path,
    headless::{Options, Renderer},
    lod::{attr::*, raster::*},
};
use fid_render_oracle::{fixtures::ortho, raster};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, MeshDisplayMode, Scene, Sprite, Triangle, Vertex},
    state::{ClipPlane, Projection},
};

fn hue([r, g, b, _]: [u8; 4]) -> f64 {
    let [r, g, b] = [r, g, b].map(f64::from);
    let hi = r.max(g).max(b);
    let range = hi - r.min(g).min(b);
    let sector = if hi == r {
        (g - b) / range
    } else if hi == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    (60.0 * sector).rem_euclid(360.0)
}

#[test]
fn can_compute_resolve_respects_mode_size_oriented_and_storage_limits() {
    let rgb = Material::Rgb(vec![[1.0, 0.0, 0.0, 1.0]; 100]);
    let stepped = Material::Stepped(vec![[255, 0, 0, 255]]);
    let continuous =
        Material::Continuous { palette: vec![[0, 0, 255, 255]; 8], range: [-1.0, 1.0], values: vec![0.0; 100] };
    let s1 = Style::default();
    assert_eq!(s1.size_px, 1.0);
    assert!(!s1.oriented);

    // Sprites never use compute-resolve; TwoPass32 and Compute64 do when limits suffice.
    for mat in [&rgb, &stepped, &continuous] {
        assert!(!can_compute_resolve_with_limits(Path::Sprites, s1, mat, 100, 8, 128 << 20));
        assert!(can_compute_resolve_with_limits(Path::TwoPass32, s1, mat, 100, 8, 128 << 20));
        assert!(can_compute_resolve_with_limits(Path::Compute64, s1, mat, 100, 8, 128 << 20));
    }

    // Oriented surfels and multi-pixel splats (> 1 px) stay on instanced visibility-culled quads.
    let big = Style { size_px: 2.0, ..s1 };
    let oriented = Style { oriented: true, ..s1 };
    for mat in [&rgb, &stepped, &continuous] {
        assert!(!can_compute_resolve_with_limits(Path::Compute64, big, mat, 100, 8, 128 << 20));
        assert!(!can_compute_resolve_with_limits(Path::Compute64, oriented, mat, 100, 8, 128 << 20));
    }

    // Storage buffer count limits: Stepped needs only 2 (C2 isolation: no aux buffer), while
    // Rgb and Continuous require 3 and gracefully fall back when adapter exposes only 2.
    assert!(can_compute_resolve_with_limits(Path::TwoPass32, s1, &stepped, 100, 2, 128 << 20));
    assert!(!can_compute_resolve_with_limits(Path::TwoPass32, s1, &rgb, 100, 2, 128 << 20));
    assert!(!can_compute_resolve_with_limits(Path::TwoPass32, s1, &continuous, 100, 2, 128 << 20));

    // Binding size cap: 100 RGB points = 1600 B, 100 Continuous scalars = 400 B.
    assert!(can_compute_resolve_with_limits(Path::TwoPass32, s1, &rgb, 100, 8, 1600));
    assert!(!can_compute_resolve_with_limits(Path::TwoPass32, s1, &rgb, 100, 8, 1599));
    assert!(can_compute_resolve_with_limits(Path::TwoPass32, s1, &continuous, 100, 8, 400));
    assert!(!can_compute_resolve_with_limits(Path::TwoPass32, s1, &continuous, 100, 8, 399));
}

#[test]
fn reference_compute_resolve_matches_independent_cpu_oracle_ortho_and_perspective() {
    // 1. Orthographic 128x128 dense grid matching `fid_render_oracle::raster::render`.
    let view = ortho(128, 128);
    let pos: Vec<[f64; 3]> = (0..128 * 128)
        .map(|i| [((i % 128) as f64 - 63.5) * 3.0 / 128.0, (63.5 - (i / 128) as f64) * 3.0 / 128.0, i as f64 / 16384.0])
        .collect();
    let attrs = vec![Attributes { rgb: Some([0.8, 0.25, 0.1]), ..Default::default() }; pos.len()];
    let sprites: Vec<Sprite> = pos
        .iter()
        .enumerate()
        .map(|(i, &position)| Sprite { id: [29, i as u32], colour: [0.8, 0.25, 0.1], position, size_px: 1 })
        .collect();
    let scene = Scene { meshes: vec![], points: vec![(Uuid::from_u128(29), sprites)] };
    let oracle = raster::render(&scene, &view, [128, 128], raster::Path::Points).unwrap();
    let chunk = Chunk::pack(&pos, None, &attrs).unwrap();
    let (resolved, depth) = reference_compute_resolve(&PointPass {
        view: view.clone(),
        chunk,
        style: Style::default(),
        material: material(&attrs, Mode::Rgb, &[]).0,
        render_id: 29,
        index_base: 0,
        total: pos.len() as u64,
    })
    .unwrap();
    assert_eq!(resolved.ids, oracle.ids);
    for (k, (a, b)) in resolved.rgba.iter().zip(&oracle.rgba).enumerate() {
        assert!((0..4).all(|c| a[c].abs_diff(b[c]) <= 1), "ortho rgba mismatch at {k}: {a:?} vs {b:?}");
    }
    for (k, (&a, &b)) in depth.iter().zip(&oracle.depth).enumerate() {
        assert!((f64::from(a) - b).abs() < 2e-5, "ortho depth mismatch at {k}: {a} vs {b}");
    }

    // 2. Perspective projection with overlapping depth + exact tie-breaking (lowest index wins)
    //    + clip plane rejection.
    let mut pview = ortho(96, 96);
    pview.camera.projection = Projection::Perspective { fov_y_rad: 50.0_f64.to_radians() };
    pview.camera.eye_m = [0.0, 0.0, 5.0];
    pview.camera.target_m = [0.0, 0.0, 0.0];
    pview.camera.near_m = 0.5;
    pview.camera.far_m = 20.0;
    pview.clips.push(ClipPlane { id: 1, normal: [1.0, 0.0, 0.0], offset_m: -0.25 });

    // Points 0 and 1 are identical at the centre (tie -> index 0 wins);
    // Point 2 is closer at the same pixel (wins over 0 & 1);
    // Point 3 is on the clipped side (x = -0.6 < -0.25 -> must be clipped).
    let p_pos = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [-0.6, 0.0, 0.0], [0.4, 0.0, 0.0], [0.4, 0.0, 0.0]];
    let p_attrs = [
        Attributes { bin: Some(0), ..Default::default() },
        Attributes { bin: Some(1), ..Default::default() },
        Attributes { bin: Some(2), ..Default::default() },
        Attributes { bin: Some(3), ..Default::default() },
        Attributes { bin: Some(4), ..Default::default() },
        Attributes { bin: Some(5), ..Default::default() },
    ];
    let lut = [
        [200, 40, 40, 255],
        [40, 200, 40, 255],
        [40, 80, 220, 255],
        [220, 220, 40, 255],
        [180, 60, 200, 255],
        [60, 200, 200, 255],
    ];
    let p_chunk = Chunk::pack(&p_pos, None, &p_attrs).unwrap();
    let (p_img, p_depth) = reference_compute_resolve(&PointPass {
        view: pview,
        chunk: p_chunk,
        style: Style::default(),
        material: Material::Stepped(lut.to_vec()),
        render_id: 41,
        index_base: 100,
        total: p_pos.len() as u64,
    })
    .unwrap();
    // Centre pixel: point 2 (closer) must win with index 102 and lut[2].
    let centre = 48 * 96 + 48;
    assert_eq!(p_img.ids[centre], [41, 102]);
    assert_eq!(p_img.rgba[centre], lut[2]);
    assert!(p_depth[centre] > 0.12 && p_depth[centre] < 0.13);
    // Clipped point 3 must not appear anywhere.
    assert!(!p_img.ids.contains(&[41, 103]), "clipped point leaked into visibility buffer");
    // Exact tie at [0.4, 0, 0]: index 4 (104) must beat index 5 (105).
    assert!(p_img.ids.contains(&[41, 104]), "lowest-index tie winner missing");
    assert!(!p_img.ids.contains(&[41, 105]), "higher-index tied point overwrote lowest index");
}

#[test]
fn reference_compute_resolve_stepped_flags_continuous_ramp_and_oklab_edl_hue() {
    let view = ortho(64, 64);
    // 10 columns x 2 rows (foreground z=1, background z=0) so EDL sees a depth edge.
    let mut pos = Vec::new();
    let mut attrs = Vec::new();
    let mut values = Vec::new();
    for i in 0..10u16 {
        let x = (f64::from(i) - 4.5) * 0.25;
        for (row, z) in [(0, 0.0), (1, 1.0)] {
            pos.push([x, (row as f64 - 0.5) * (3.0 / 64.0), z]);
            attrs.push(Attributes {
                bin: Some(i),
                excluded: i == 0,
                indeterminate: i == 1,
                hatch: i == 2,
                ..Default::default()
            });
            values.push(f32::from(i) * 0.1);
        }
    }
    let lut: Vec<[u8; 4]> = (0..10).map(|i| [20 + i * 20, 60 + i * 10, 220 - i * 12, 255]).collect();
    let chunk = Chunk::pack(&pos, None, &attrs).unwrap();

    // Stepped baseline vs isolate vs hatch vs EDL: IDs must remain 100% invariant.
    let make_pass = |style: Style, mat: Material| PointPass {
        view: view.clone(),
        chunk: chunk.clone(),
        style,
        material: mat,
        render_id: 11,
        index_base: 5,
        total: pos.len() as u64,
    };
    let (base, _) = reference_compute_resolve(&make_pass(
        Style { excluded: [1.0, 0.0, 1.0], ..Style::default() },
        Material::Stepped(lut.clone()),
    ))
    .unwrap();
    let (iso, _) = reference_compute_resolve(&make_pass(
        Style { excluded: [1.0, 0.0, 1.0], isolate: Some(4), ..Style::default() },
        Material::Stepped(lut.clone()),
    ))
    .unwrap();
    let (edl, _) = reference_compute_resolve(&make_pass(
        Style { excluded: [1.0, 0.0, 1.0], edl: true, ..Style::default() },
        Material::Stepped(lut.clone()),
    ))
    .unwrap();
    assert_eq!(base.ids, iso.ids);
    assert_eq!(base.ids, edl.ids);

    let mut checked_edl = 0usize;
    for (idx, &[rid, sub]) in base.ids.iter().enumerate() {
        if rid == 0 {
            continue;
        }
        let pt = (sub - 5) as usize;
        let bin = pt / 2;
        if bin == 0 {
            assert_eq!(base.rgba[idx], [255, 0, 255, 255], "excluded override failed");
        } else if bin == 4 {
            assert_eq!(iso.rgba[idx], base.rgba[idx], "isolated bin should stay unattenuated");
        } else if bin >= 3 {
            assert!(iso.rgba[idx][2] < base.rgba[idx][2], "non-isolated bin should dim");
        }
        if bin >= 3 && base.rgba[idx] != edl.rgba[idx] {
            let d = (hue(base.rgba[idx]) - hue(edl.rgba[idx])).abs();
            assert!(d.min(360.0 - d) < 1.0, "OKLab EDL hue drift >= 1 deg: {d}");
            checked_edl += 1;
        }
    }
    assert!(checked_edl > 0, "expected at least one depth-edge pixel darkened by EDL");

    // Continuous mode: bins >= palette.len() - 3 (7, 8, 9) MUST use exact LUT swatch regardless
    // of display scalar value (`REQ-VIZ.RENDER-006` / C2).
    let mut bad_values = values.clone();
    for v in bad_values.iter_mut().skip(14) {
        *v = 0.0; // would map to bin 0 if shader erroneously ignored GEO's bin classification!
    }
    let (cont, _) = reference_compute_resolve(&make_pass(
        Style { excluded: [1.0, 0.0, 1.0], ..Style::default() },
        Material::Continuous { palette: lut.clone(), range: [0.0, 0.6], values: bad_values },
    ))
    .unwrap();
    assert_eq!(cont.ids, base.ids);
    for (idx, &[rid, sub]) in cont.ids.iter().enumerate() {
        if rid == 0 {
            continue;
        }
        let bin = ((sub - 5) / 2) as usize;
        if bin >= 7 {
            assert_eq!(cont.rgba[idx], lut[bin], "continuous sentinel bin {bin} overridden by f32 scalar");
        }
    }
}

#[test]
fn gpu_compute_resolve_and_renderer_point_cache_parity_when_adapter_present() {
    let Ok(mut renderer) = Renderer::new(true) else {
        return;
    };
    let view = ortho(96, 96);
    let pos: Vec<[f64; 3]> = (0..96 * 96)
        .map(|i| [((i % 96) as f64 - 47.5) * 3.0 / 96.0, (47.5 - (i / 96) as f64) * 3.0 / 96.0, i as f64 / 9216.0])
        .collect();
    let attrs: Vec<Attributes> = (0..pos.len())
        .map(|i| Attributes {
            rgb: Some([0.2, 0.7, 0.4]),
            bin: Some((i % 8) as u16),
            excluded: i % 97 == 0,
            hatch: i % 53 == 0,
            ..Default::default()
        })
        .collect();
    let lut: Vec<[u8; 4]> = (0..8).map(|i| [30 + i * 25, 180 - i * 15, 60 + i * 20, 255]).collect();
    let chunk = Chunk::pack(&pos, None, &attrs).unwrap();

    for mat in [
        material(&attrs, Mode::Rgb, &[]).0,
        Material::Stepped(lut.clone()),
        Material::Continuous {
            palette: lut.clone(),
            range: [0.0, 1.0],
            values: (0..pos.len()).map(|i| (i % 100) as f32 / 100.0).collect(),
        },
    ] {
        let make = || PointPass {
            view: view.clone(),
            chunk: chunk.clone(),
            style: Style::default(),
            material: mat.clone(),
            render_id: 23,
            index_base: 7,
            total: pos.len() as u64,
        };
        let sprites = renderer.render_points(make(), Some(Path::Sprites)).unwrap();
        for path in [Path::TwoPass32, Path::Compute64] {
            if !renderer.supports_points(path) {
                continue;
            }
            // Render twice to exercise `PointPassCache` + cached `FrameTargets` reuse.
            let first = renderer.render_points(make(), Some(path)).unwrap();
            let second = renderer.render_points(make(), Some(path)).unwrap();
            assert_eq!(first.ids, sprites.ids, "{path:?} IDs diverged from Sprites");
            assert_eq!(second.ids, first.ids, "{path:?} cached 2nd frame IDs diverged");
            assert_eq!(second.rgba, first.rgba, "{path:?} cached 2nd frame RGBA diverged");
            for (a, b) in first.rgba.iter().zip(&sprites.rgba) {
                assert!((0..4).all(|c| a[c].abs_diff(b[c]) <= 1), "{path:?} RGBA diverged: {a:?} vs {b:?}");
            }
        }
    }
}

#[test]
fn gpu_multi_cluster_indirect_mesh_renders_and_caches_when_adapter_present() {
    let Ok(mut renderer) = Renderer::new(true) else {
        return;
    };
    // 13 x 10 quads = 260 triangles -> 3 meshlet clusters (groups = 3 > 1),
    // exercising both the indirect dispatch path (and DX12 per-cluster fallback)
    // and PassCache meshlet cluster reuse across frames.
    let cols = 13usize;
    let rows = 10usize;
    let mut vertices = Vec::with_capacity((cols + 1) * (rows + 1));
    for r in 0..=rows {
        let y = -1.0 + 2.0 * (r as f64) / (rows as f64);
        for c in 0..=cols {
            let x = -1.0 + 2.0 * (c as f64) / (cols as f64);
            vertices.push(Vertex::at([x, y, 0.0], [0.0, 0.0, 1.0]));
        }
    }
    let mut triangles = Vec::with_capacity(cols * rows * 2);
    let stride = (cols + 1) as u32;
    let mut sub_id = 0u32;
    for r in 0..rows as u32 {
        for c in 0..cols as u32 {
            let a = r * stride + c;
            let b = a + 1;
            let d = (r + 1) * stride + c;
            let e = d + 1;
            triangles.push(Triangle { id: [41, sub_id], corners: [a, b, e], colour: [0.3, 0.6, 0.85] });
            sub_id += 1;
            triangles.push(Triangle { id: [41, sub_id], corners: [a, e, d], colour: [0.3, 0.6, 0.85] });
            sub_id += 1;
        }
    }
    assert_eq!(triangles.len(), 260);
    let scene = Scene {
        meshes: vec![Mesh {
            entity: Uuid::from_u128(41),
            vertices,
            triangles,
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        }],
        points: vec![],
    };
    let view = ortho(96, 96);
    let opts = Options { force_software: true, ..Options::default() };

    let first = renderer.render(&scene, &view, [96, 96], opts).unwrap();
    let second = renderer.render(&scene, &view, [96, 96], opts).unwrap();
    assert_eq!(first.stats.tri_total, 260);
    assert!(first.stats.tri_displayed > 0, "expected visible multi-cluster triangles");
    assert!(first.ids.iter().any(|&[rid, _]| rid == 41), "expected entity 41 in rendered ID buffer");
    assert_eq!(second.ids, first.ids, "cached 2nd frame IDs diverged");
    assert_eq!(second.rgba, first.rgba, "cached 2nd frame RGBA diverged");
}
