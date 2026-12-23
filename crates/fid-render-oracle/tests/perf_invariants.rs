//! Performance-optimization safety net for `fid-render-oracle`:
//! pixel-exact D0 determinism, all 9 raster paths, all 7 `MeshDisplayMode` variants,
//! reversed-Z tie-breaking, order-independent transparency, clip-cap hatching,
//! sliver/clipped triangles, and interior probe invariants.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_render_oracle::{
    fixtures::{cube, fixture, lut, ortho, plane},
    probe::{probe, ResultPixel},
    raster::{render, srgb, Error, Path},
};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, MeshDisplayMode, Scene, Triangle, Vertex},
    state::{ClipPlane, TransparencyEntry},
};

fn build_tilted_grid_mesh(mode: MeshDisplayMode, entity_id: u128, base_id: u32) -> Mesh {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    let n = 6usize;
    for j in 0..=n {
        for i in 0..=n {
            let u = (i as f64 / n as f64) * 1.4 - 0.7;
            let v = (j as f64 / n as f64) * 1.4 - 0.7;
            // Curved saddle surface so curvature, zebra, matcap, and dihedral edges all vary.
            let z = 0.25 * (u * u - v * v) + 0.1 * u;
            let nx = -(0.5 * u + 0.1);
            let ny = 0.5 * v;
            let nz = 1.0;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            vertices.push(Vertex {
                position: [u, v, z],
                normal: [nx / len, ny / len, nz / len],
                deviation_m: 0.002 * (u - v),
            });
        }
    }
    let mut tid = 0u32;
    for j in 0..n {
        for i in 0..n {
            let a = (j * (n + 1) + i) as u32;
            let b = a + 1;
            let c = a + (n + 1) as u32;
            let d = c + 1;
            triangles.push(Triangle { id: [base_id, tid], corners: [a, b, d], colour: [0.35, 0.55, 0.78] });
            tid += 1;
            triangles.push(Triangle { id: [base_id, tid], corners: [a, d, c], colour: [0.42, 0.62, 0.82] });
            tid += 1;
        }
    }
    Mesh { entity: Uuid::from_u128(entity_id), vertices, triangles, mode, cap_id: Some(base_id + 100), exaggeration: 1 }
}

#[test]
fn all_mesh_display_modes_are_deterministic_and_distinct() {
    let view = ortho(96, 96);
    let modes = [
        MeshDisplayMode::Shaded,
        MeshDisplayMode::ShadedEdges,
        MeshDisplayMode::Wireframe,
        MeshDisplayMode::HiddenLine,
        MeshDisplayMode::MatCap,
        MeshDisplayMode::Zebra,
        MeshDisplayMode::Curvature,
    ];
    let mut renders = Vec::with_capacity(modes.len());
    for mode in modes {
        let scene = Scene { meshes: vec![build_tilted_grid_mesh(mode, 10, 41)], points: vec![] };
        let img1 = render(&scene, &view, [96, 96], Path::Mesh).unwrap();
        let img2 = render(&scene, &view, [96, 96], Path::Mesh).unwrap();
        assert_eq!(img1, img2, "mode {mode:?} must be bit-identical across runs");
        let covered = img1.ids.iter().filter(|id| id[0] == 41).count();
        assert!(covered > 100, "mode {mode:?} rendered too few pixels ({covered})");
        renders.push((mode, img1));
    }
    // Every shading mode must produce visually distinct RGBA pairwise (no accidental mode collapse).
    for i in 0..renders.len() {
        for j in (i + 1)..renders.len() {
            assert_ne!(
                renders[i].1.rgba, renders[j].1.rgba,
                "modes {:?} and {:?} collapsed to identical RGBA",
                renders[i].0, renders[j].0
            );
        }
    }
}

#[test]
fn remaining_raster_paths_points_edges_glyph_and_lut_are_deterministic_and_exact() {
    let (pts_scene, pts_view) = fixture("points-grid").unwrap();
    for path in [Path::Points, Path::Glyph] {
        let a = render(&pts_scene, &pts_view, [128, 128], path).unwrap();
        let b = render(&pts_scene, &pts_view, [128, 128], path).unwrap();
        assert_eq!(a, b, "path {path:?} must be deterministic");
        assert!(a.ids.iter().any(|id| id[0] == 7), "path {path:?} missed grid point IDs");
    }

    let (bins_scene, bins_view) = fixture("points-bins").unwrap();
    let l1 = render(&bins_scene, &bins_view, [160, 160], Path::Lut).unwrap();
    let l2 = render(&bins_scene, &bins_view, [160, 160], Path::Lut).unwrap();
    assert_eq!(l1, l2, "Path::Lut must be deterministic");
    assert!(l1.ids.iter().any(|id| id[0] == 7), "Path::Lut missed binned points");
    let expected_c0 = lut(0).map(|v| srgb(f64::from(v)));
    assert!(l1.rgba.contains(&[expected_c0[0], expected_c0[1], expected_c0[2], 255]));

    let (cube_scene, cube_view) = fixture("golden-cube").unwrap();
    let e1 = render(&cube_scene, &cube_view, [80, 80], Path::Edges).unwrap();
    let e2 = render(&cube_scene, &cube_view, [80, 80], Path::Edges).unwrap();
    assert_eq!(e1, e2, "Path::Edges must be deterministic");
    assert!(e1.ids.iter().any(|id| id[0] != 0));
}

#[test]
fn all_transparent_paths_are_order_independent_and_deterministic() {
    let (mut scene, view) = fixture("transp-stack").unwrap();
    for path in [Path::Transp, Path::Weighted, Path::Stochastic] {
        let a = render(&scene, &view, [64, 64], path).unwrap();
        scene.meshes.reverse();
        let b = render(&scene, &view, [64, 64], path).unwrap();
        scene.meshes.reverse();
        assert_eq!(a, b, "path {path:?} must be independent of mesh order");
        let lit = a.rgba.iter().filter(|px| **px != [0, 0, 0, 255]).count();
        assert!(lit > 100, "path {path:?} produced too few lit pixels ({lit})");
    }
}

#[test]
fn clipcap_slices_closed_cube_and_emits_cap_ids() {
    let mut mesh = cube();
    mesh.cap_id = Some(777);
    let scene = Scene { meshes: vec![mesh], points: vec![] };
    let mut view = ortho(80, 80);
    view.clips.push(ClipPlane { id: 1, normal: [0.0, 0.0, 1.0], offset_m: 0.0 });
    let a = render(&scene, &view, [80, 80], Path::Clipcap).unwrap();
    let b = render(&scene, &view, [80, 80], Path::Clipcap).unwrap();
    assert_eq!(a, b, "clipcap render must be deterministic");
    let cap_px = a.ids.iter().filter(|id| id[0] == 777).count();
    assert!(cap_px > 10, "expected hatched clip-cap pixels, got {cap_px}");
}

#[test]
fn reversed_z_depth_ordering_and_tie_breaking_on_coplanar_planes() {
    let view = ortho(64, 64);
    // Coplanar at z = 0.25 with reversed insertion order: smaller entity id (20) must win tie.
    let s1 = Scene { meshes: vec![plane(30, 0.25, [0.9, 0.1, 0.1]), plane(20, 0.25, [0.1, 0.8, 0.2])], points: vec![] };
    let s2 = Scene { meshes: vec![plane(20, 0.25, [0.1, 0.8, 0.2]), plane(30, 0.25, [0.9, 0.1, 0.1])], points: vec![] };
    let a = render(&s1, &view, [64, 64], Path::Mesh).unwrap();
    let b = render(&s2, &view, [64, 64], Path::Mesh).unwrap();
    assert_eq!(a, b, "coplanar depth ties must be insertion-order independent");
    assert_eq!(a.ids[32 * 64 + 32][0], 20);

    // Closer plane (larger z toward ortho camera at +z) wins over farther plane.
    let front_back =
        Scene { meshes: vec![plane(10, -0.3, [0.9, 0.1, 0.1]), plane(50, 0.4, [0.1, 0.2, 0.9])], points: vec![] };
    let fb = render(&front_back, &view, [64, 64], Path::Mesh).unwrap();
    assert_eq!(fb.ids[32 * 64 + 32][0], 50);
}

#[test]
fn degenerate_sliver_and_offscreen_triangles_do_not_panic_or_corrupt() {
    let view = ortho(64, 64);
    let m = Mesh {
        entity: Uuid::from_u128(99),
        vertices: vec![
            // Collinear zero-area triangle
            Vertex::at([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([0.5, 0.0, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            // Offscreen triangle far outside viewport
            Vertex::at([50.0, 50.0, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([52.0, 50.0, 0.0], [0.0, 0.0, 1.0]),
            Vertex::at([50.0, 52.0, 0.0], [0.0, 0.0, 1.0]),
            // Valid visible triangle straddling viewport border
            Vertex::at([-0.2, -0.2, 0.2], [0.0, 0.0, 1.0]),
            Vertex::at([2.5, -0.2, 0.2], [0.0, 0.0, 1.0]),
            Vertex::at([-0.2, 2.5, 0.2], [0.0, 0.0, 1.0]),
        ],
        triangles: vec![
            Triangle { id: [99, 0], corners: [0, 1, 2], colour: [1.0, 0.0, 0.0] },
            Triangle { id: [99, 1], corners: [3, 4, 5], colour: [0.0, 1.0, 0.0] },
            Triangle { id: [99, 2], corners: [6, 7, 8], colour: [0.2, 0.4, 0.9] },
        ],
        mode: MeshDisplayMode::ShadedEdges,
        cap_id: None,
        exaggeration: 1,
    };
    let scene = Scene { meshes: vec![m], points: vec![] };
    let img = render(&scene, &view, [64, 64], Path::Mesh).unwrap();
    assert!(img.ids.iter().all(|id| *id == [0, 0] || *id == [99, 2]));
    assert!(img.ids.contains(&[99, 2]));
    assert_eq!(render(&scene, &view, [0, 64], Path::Mesh).unwrap_err(), Error::Size);
}

#[test]
fn srgb_and_probe_non_square_aspect_invariants() {
    assert_eq!(srgb(-1.0), 0);
    assert_eq!(srgb(0.0), 0);
    assert_eq!(srgb(1.0), 255);
    assert_eq!(srgb(2.0), 255);
    // Monotonicity across 256 samples.
    let mut prev = 0u8;
    for i in 0..=256 {
        let cur = srgb(i as f64 / 256.0);
        assert!(cur >= prev, "srgb non-monotonic at step {i}");
        prev = cur;
    }

    // Non-square probe viewport testing both sides of transparent pick threshold.
    let mut view = ortho(120, 48);
    let mut p1 = plane(10, 0.0, [0.2, 0.6, 0.4]);
    let mut p2 = plane(11, 0.2, [0.8, 0.2, 0.2]);
    p1.entity = Uuid::from_u128(10);
    p2.entity = Uuid::from_u128(11);
    view.transparency.push(TransparencyEntry { entity: p2.entity, alpha: 0.4 });
    let scene = Scene { meshes: vec![p1, p2], points: vec![] };
    let img_hi = render(&scene, &view, [120, 48], Path::Transp).unwrap();
    let res_hi = probe([120, 48], &img_hi.rgba, &img_hi.ids, &[[11, 0], [10, 0], [999, 0]]).unwrap();
    assert!(matches!(res_hi[0], ResultPixel::Visible { .. }));
    assert!(matches!(res_hi[2], ResultPixel::NotVisible));

    view.transparency[0].alpha = 0.05;
    let img_lo = render(&scene, &view, [120, 48], Path::Transp).unwrap();
    let res_lo = probe([120, 48], &img_lo.rgba, &img_lo.ids, &[[10, 0], [11, 0]]).unwrap();
    assert!(matches!(res_lo[0], ResultPixel::Visible { .. }));
    assert!(matches!(res_lo[1], ResultPixel::NotVisible));
}
