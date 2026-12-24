//! Verification suite for D-069 §2: Studio GGX microfacet inspection shading and
//! hue-preserving OKLab L-only screen-space ambient occlusion (`REQ-VIZ.RENDER-011`,
//! `VIZ.RENDER.LOD.ATTR` < 1 deg hue drift, C1/C2 presentation-only).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_render::{
    headless::{Options, Renderer},
    shade::pbr::{apply_oklab_ssao, studio_ggx_linear, RenderEffects, SsaoOptions},
};
use fid_render_oracle::fixtures::ortho;
use fid_uuid::Uuid;
use fid_view_state::draw::{Mesh, MeshDisplayMode, Scene, Triangle, Vertex};

fn hsv_hue([r, g, b, _]: [u8; 4]) -> f64 {
    let [r, g, b] = [r, g, b].map(f64::from);
    let hi = r.max(g).max(b);
    let lo = r.min(g).min(b);
    let range = hi - lo;
    if range <= 0.0 {
        return 0.0;
    }
    let sector = if hi == r {
        (g - b) / range
    } else if hi == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    (60.0 * sector).rem_euclid(360.0)
}

fn srgb_luma([r, g, b, _]: [u8; 4]) -> f64 {
    0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)
}

#[test]
fn ssao_options_validation_bounds_are_enforced() {
    assert!(SsaoOptions::OFF.is_valid());
    assert!(SsaoOptions::METROLOGY.is_valid());
    // Disabled options pass regardless of unused numeric fields.
    assert!(SsaoOptions { enabled: false, radius_px: f32::NAN, ..SsaoOptions::OFF }.is_valid());
    // Out-of-bounds or non-finite enabled options fail closed.
    assert!(!SsaoOptions { radius_px: 0.5, ..SsaoOptions::METROLOGY }.is_valid());
    assert!(!SsaoOptions { radius_px: 100.0, ..SsaoOptions::METROLOGY }.is_valid());
    assert!(!SsaoOptions { strength: -1.0, ..SsaoOptions::METROLOGY }.is_valid());
    assert!(!SsaoOptions { bias: 0.2, ..SsaoOptions::METROLOGY }.is_valid());
    assert!(!SsaoOptions { max_delta_l: 0.9, ..SsaoOptions::METROLOGY }.is_valid());
    assert!(!SsaoOptions { max_delta_l: f32::NAN, ..SsaoOptions::METROLOGY }.is_valid());
}

#[test]
fn oklab_ssao_flat_tilted_plane_and_convex_ridge_produce_zero_darkening() {
    let w = 64u32;
    let h = 64u32;
    let npix = (w * h) as usize;
    let base = [160u8, 175, 195, 255];
    let rgba = vec![base; npix];

    // 1. Steeply tilted flat plane in reversed-Z: z(x, y) = 0.55 + 0.002 * x - 0.0015 * y.
    //    Opposing sample pairs cancel planar slope (d_pos + d_neg == 0) -> zero self-occlusion!
    let mut flat_depth = vec![0.0_f32; npix];
    for y in 0..h as usize {
        for x in 0..w as usize {
            flat_depth[y * w as usize + x] = 0.55 + 0.002 * (x as f32 - 32.0) - 0.0015 * (y as f32 - 32.0);
        }
    }
    let out_flat = apply_oklab_ssao(&rgba, &flat_depth, [w, h], SsaoOptions::METROLOGY);
    // Check interior away from viewport border clamping.
    for y in 12..(h as usize - 12) {
        for x in 12..(w as usize - 12) {
            assert_eq!(out_flat[y * w as usize + x], base, "tilted plane self-occluded at ({x}, {y})");
        }
    }

    // 2. Convex pyramid ridge (peak closest to camera at centre, falling away in all directions).
    let mut convex_depth = vec![0.0_f32; npix];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let r = (((x as f32 - 32.0).hypot(y as f32 - 32.0)) / 32.0).min(1.0);
            convex_depth[y * w as usize + x] = 0.70 - 0.05 * r;
        }
    }
    let out_convex = apply_oklab_ssao(&rgba, &convex_depth, [w, h], SsaoOptions::METROLOGY);
    for y in 20..44 {
        for x in 20..44 {
            assert_eq!(out_convex[y * w as usize + x], base, "convex ridge falsely darkened at ({x}, {y})");
        }
    }
}

#[test]
fn oklab_ssao_darkens_concave_cavity_without_silhouette_halo_and_preserves_lut_hue() {
    let w = 64u32;
    let h = 64u32;
    let npix = (w * h) as usize;

    // 1. Concave pocket / V-groove at centre (walls closer = larger reversed-Z depth than floor).
    let mut cavity_depth = vec![0.50_f32; npix];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let r = (x as f32 - 32.0).hypot(y as f32 - 32.0);
            // Smooth concave bowl of radius 14 px, depth rise +0.035 (well inside range_z = 0.075).
            if r < 14.0 {
                cavity_depth[y * w as usize + x] = 0.50 - 0.035 * (1.0 - (r / 14.0) * (r / 14.0));
            }
        }
    }

    // Test across 16 saturated deviation LUT colours (including primary extremes).
    let lut_swatches: [[u8; 4]; 16] = [
        [220, 40, 40, 255],
        [40, 200, 50, 255],
        [40, 90, 230, 255],
        [235, 195, 30, 255],
        [30, 205, 210, 255],
        [210, 50, 210, 255],
        [240, 120, 35, 255],
        [120, 210, 45, 255],
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
        [0, 255, 255, 255],
        [255, 0, 255, 255],
        [185, 190, 200, 255],
        [14, 52, 204, 255],
    ];
    for swatch in lut_swatches {
        let rgba = vec![swatch; npix];
        let shaded = apply_oklab_ssao(&rgba, &cavity_depth, [w, h], SsaoOptions::METROLOGY);
        let centre = shaded[32 * w as usize + 32];
        let rim = shaded[14 * w as usize + 14];
        assert_eq!(rim, swatch, "flat outer region altered for {swatch:?}");
        // ALL 16 swatches — including pure primaries — must visibly darken at cavity floor!
        assert!(
            srgb_luma(centre) < srgb_luma(swatch) - 1.0,
            "cavity floor did not darken for {swatch:?}: got {centre:?}"
        );
        // Strict < 1 deg HSV hue preservation across ALL pixels (D-069 / VIZ.RENDER.LOD.ATTR).
        let base_sat = swatch[0].max(swatch[1]).max(swatch[2]) - swatch[0].min(swatch[1]).min(swatch[2]);
        if base_sat >= 20 {
            let h0 = hsv_hue(swatch);
            for (k, &px) in shaded.iter().enumerate() {
                if px != swatch {
                    let h1 = hsv_hue(px);
                    let diff = (h0 - h1).abs();
                    let delta = diff.min(360.0 - diff);
                    assert!(
                        delta < 1.0,
                        "OKLab SSAO hue drift >= 1 deg for {swatch:?} -> {px:?} at px {k}: {delta:.3} deg"
                    );
                }
            }
        }
        // Alpha channel is strictly preserved.
        assert!(shaded.iter().all(|px| px[3] == swatch[3]));
    }

    // 2. Silhouette discontinuity halo check: distant background plane (z = 0.10) next to
    //    a close foreground block (z = 0.85; gap 0.75 >> range_z = 0.015) must show ZERO halo.
    let mut sil_depth = vec![0.10_f32; npix];
    for y in 16..48usize {
        for x in 16..48usize {
            sil_depth[y * w as usize + x] = 0.85;
        }
    }
    let bg = [180u8, 180, 180, 255];
    let out_sil = apply_oklab_ssao(&vec![bg; npix], &sil_depth, [w, h], SsaoOptions::METROLOGY);
    // Pixels on the distant background right outside the foreground silhouette (x=15, y=32).
    assert_eq!(out_sil[32 * w as usize + 15], bg, "foreground cast dark halo onto distant background");
    assert_eq!(out_sil[32 * w as usize + 49], bg, "foreground cast dark halo onto distant background");
}

#[test]
fn studio_ggx_pbr_invariants_highlight_rim_backface_and_energy_bounds() {
    let steel = [0.62_f32, 0.65, 0.69];
    // Key light direction normalize([0.45, 0.55, 0.70]) -> half-vector with V=(0,0,1).
    let l_len = (0.45_f32 * 0.45 + 0.55 * 0.55 + 0.70 * 0.70).sqrt();
    let l_key = [0.45 / l_len, 0.55 / l_len, 0.70 / l_len];
    let h_raw = [l_key[0], l_key[1], l_key[2] + 1.0];
    let h_len = (h_raw[0] * h_raw[0] + h_raw[1] * h_raw[1] + h_raw[2] * h_raw[2]).sqrt();
    let h_key = [h_raw[0] / h_len, h_raw[1] / h_len, h_raw[2] / h_len];

    let peak = studio_ggx_linear(steel, h_key);
    let front = studio_ggx_linear(steel, [0.0, 0.0, 1.0]);
    let away = studio_ggx_linear(steel, [0.7, -0.7, 0.14]);
    let rim_grazing = studio_ggx_linear(steel, [-0.85, 0.45, 0.27]);
    let backface = studio_ggx_linear(steel, [0.0, 0.0, -1.0]);

    // Specular highlight peaks along key half-vector.
    assert!(peak[0] > front[0] && front[0] > away[0], "expected peak > front > away: {peak:?}, {front:?}, {away:?}");
    // Cool rim light adds blue channel lift on upper-left grazing normals.
    assert!(rim_grazing[2] > rim_grazing[0], "expected cool rim tint on left grazing normal: {rim_grazing:?}");
    // Two-sided normal flip guarantees thin sheet backfaces match frontfaces identically.
    for k in 0..3 {
        assert!((backface[k] - front[k]).abs() <= 1e-6, "backface flip mismatch at {k}: {backface:?} vs {front:?}");
    }
    // Determinism & finite positive energy bounds across the full hemisphere.
    for iy in -4..=4 {
        for ix in -4..=4 {
            let n = [ix as f32 * 0.25, iy as f32 * 0.25, 0.5];
            let a = studio_ggx_linear(steel, n);
            let b = studio_ggx_linear(steel, n);
            assert_eq!(a, b);
            for ch in a {
                assert!(ch.is_finite() && (0.0..4.0).contains(&ch), "out-of-range linear radiance: {ch}");
            }
        }
    }
}

#[test]
fn gpu_studio_ggx_and_oklab_ssao_preserve_ids_when_adapter_present() {
    let Ok(mut renderer) = Renderer::new(true) else {
        return;
    };
    let view = ortho(128, 128);
    // Concave L-bracket (two perpendicular quads meeting at an interior 90-degree crease).
    let mesh = Mesh {
        entity: Uuid::from_u128(99),
        vertices: vec![
            Vertex::at([-0.8, -0.8, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([0.8, -0.8, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([0.8, 0.8, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([-0.8, 0.8, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([0.0, -0.8, 0.0], [-1.0, 0.0, 0.0]),
            Vertex::at([0.0, 0.8, 0.0], [-1.0, 0.0, 0.0]),
            Vertex::at([0.0, 0.8, 0.8], [-1.0, 0.0, 0.0]),
            Vertex::at([0.0, -0.8, 0.8], [-1.0, 0.0, 0.0]),
        ],
        triangles: vec![
            Triangle { id: [12, 0], corners: [0, 1, 2], colour: [0.6, 0.65, 0.7] },
            Triangle { id: [12, 1], corners: [0, 2, 3], colour: [0.6, 0.65, 0.7] },
            Triangle { id: [12, 2], corners: [4, 5, 6], colour: [0.6, 0.65, 0.7] },
            Triangle { id: [12, 3], corners: [4, 6, 7], colour: [0.6, 0.65, 0.7] },
        ],
        mode: MeshDisplayMode::Shaded,
        cap_id: None,
        exaggeration: 1,
    };
    let scene = Scene { meshes: vec![mesh], points: vec![] };
    let opts = Options { force_software: true, ..Options::default() };

    let base = renderer.render(&scene, &view, [128, 128], opts).unwrap();
    let studio =
        renderer.render_with_effects(&scene, &view, [128, 128], opts, RenderEffects::STUDIO_INSPECTION).unwrap();
    // Pick IDs MUST be 100% bit-identical with Studio GGX + SSAO enabled (C1/C2).
    assert_eq!(studio.ids, base.ids);
    assert_ne!(studio.rgba, base.rgba);
    // Invalid SSAO config must fail closed cleanly.
    let bad = RenderEffects { studio_ggx: false, ssao: SsaoOptions { radius_px: 0.0, ..SsaoOptions::METROLOGY } };
    assert!(renderer.render_with_effects(&scene, &view, [128, 128], opts, bad).is_err());
}
