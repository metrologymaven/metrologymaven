//! Performance-optimization safety net for `fid-render`:
//! - `scene::{proj, stale, idtab}`: 500-element multi-projector DAG projection, dirty-set
//!   reproject (with duplicates), mark_outdated / recomputed (disjoint and overlapping
//!   dirty/cleared sets plus retired entities), serialise + digest D0 parity and cache invalidation.
//! - `shade::mesh`: `EdgeCache::features` (exact 30° threshold, boundaries, non-manifold fins,
//!   eviction > 32 meshes), `meshlets()` coverage/sphere/cone containment, `pick()` barycentrics.
//! - `lod::{trav, raster}`: octree leaf partition completeness, strict AABB containment,
//!   no ancestor/descendant overlap in `traverse()`, `Chunk::pack` relative quantization bounds
//!   at large offsets, and octahedral normal round-trip across poles/axes/diagonals.
//! - `headless::Renderer`: multi-frame state hygiene across camera/mesh/mode/clip switches
//!   (runs when an adapter is available).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use fid_geo_frame::FrameId;
use fid_geo_types::Aabb;
use fid_render::{
    headless::{HeadlessError, Options, Renderer},
    lod::{
        attr::Attributes,
        raster::{Chunk, Error as RasterError, Packed},
        trav::{traverse, ChunkHierarchy, InMemoryHierarchy},
    },
    scene::{
        idtab::{EntityId, ViewOp},
        proj::{
            derived_digest, DisplayStatus, Document, ElementKind, ElementView, NodeDraw, NodeKind, NodeSink, ProjError,
            Projector, ProjectorRegistry, SceneGraph, StyleToken,
        },
    },
    shade::mesh::{meshlets, pick, EdgeCache},
};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{cross, dot, sub, unit, Mesh, MeshDisplayMode, Scene, Triangle, Vertex},
    state::{default_view_state, ClipPlane, Projection},
};

struct MeshProj;
impl Projector for MeshProj {
    fn kind(&self) -> ElementKind {
        ElementKind::new("mesh").unwrap()
    }
    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        out.primary(NodeDraw {
            origin_m: el.origin_m,
            bounds_m: el.bounds_m,
            style: StyleToken::new("geom.mesh").unwrap(),
        })
    }
}

struct CharProj;
impl Projector for CharProj {
    fn kind(&self) -> ElementKind {
        ElementKind::new("characteristic").unwrap()
    }
    fn project(&self, el: &ElementView, out: &mut NodeSink<'_>) -> Result<(), ProjError> {
        let o = el.origin_m;
        let lbl = [o[0], o[1], o[2] + 0.005];
        out.primary(NodeDraw { origin_m: o, bounds_m: el.bounds_m, style: StyleToken::new("char").unwrap() })?;
        out.derived(
            ViewOp::Label,
            NodeDraw {
                origin_m: lbl,
                bounds_m: Aabb::new(lbl, lbl).unwrap(),
                style: StyleToken::new("char.label").unwrap(),
            },
        )?;
        out.derived(
            ViewOp::Leader,
            NodeDraw {
                origin_m: o,
                bounds_m: Aabb::new(o, lbl).unwrap(),
                style: StyleToken::new("char.leader").unwrap(),
            },
        )
    }
}

fn make_reg() -> ProjectorRegistry {
    let mut reg = ProjectorRegistry::new();
    reg.register(Box::new(MeshProj)).unwrap();
    reg.register(Box::new(CharProj)).unwrap();
    reg
}

fn make_doc(n_mesh: usize, n_char: usize, bump_start: usize, bump_end: usize, drop_last: usize, rev: u8) -> Document {
    let frame = FrameId::parse("5c0e0000000000000000000000000001").unwrap();
    let mut els = Vec::with_capacity(n_mesh + n_char - drop_last);
    for i in 0..n_mesh {
        let id = EntityId::from_u128(0x1000 + i as u128);
        let o = [i as f64 * 0.01, 0.0, 0.0];
        els.push(ElementView {
            entity: id,
            kind: ElementKind::new("mesh").unwrap(),
            frame,
            status: DisplayStatus::NotEvaluated,
            data_digest: Digest::from_bytes([i as u8; 32]),
            origin_m: o,
            bounds_m: Aabb::new(o, [o[0] + 0.005, 0.005, 0.005]).unwrap(),
        });
    }
    for i in 0..(n_char - drop_last) {
        let id = EntityId::from_u128(0x2000 + i as u128);
        let bumped = (bump_start..bump_end).contains(&i);
        let dz = if bumped { 0.001 * f64::from(rev) } else { 0.0 };
        let o = [i as f64 * 0.002, 0.05, dz];
        let mut dbytes = [(i & 0xFF) as u8; 32];
        if bumped {
            dbytes[0] ^= rev;
        }
        els.push(ElementView {
            entity: id,
            kind: ElementKind::new("characteristic").unwrap(),
            frame,
            status: if bumped {
                DisplayStatus::parse("kernel:CONFORMS:c--").unwrap()
            } else {
                DisplayStatus::NotEvaluated
            },
            data_digest: Digest::from_bytes(dbytes),
            origin_m: o,
            bounds_m: Aabb::new(o, [o[0] + 0.001, 0.051, dz + 0.001]).unwrap(),
        });
    }
    Document::new(els).unwrap()
}

#[test]
fn scene_projection_reproject_stale_recomputed_and_digest_invalidation_are_exact() {
    let reg = make_reg();
    let doc0 = make_doc(60, 440, 0, 0, 0, 0);
    let doc1 = make_doc(60, 440, 20, 70, 0, 1);
    let doc2 = make_doc(60, 440, 20, 90, 10, 2);

    let (mut g, out0) = SceneGraph::project(&reg, &doc0).unwrap();
    assert_eq!(g.len(), 60 + 440 * 3);
    assert_eq!(out0.batch.added.len(), g.len());
    let d0_a = g.digest().unwrap();
    let d0_b = g.digest().unwrap();
    assert_eq!(d0_a, d0_b, "repeated digest() must be identical");
    // Verify digest matches independent SHA-256 of serialise().
    let ser0 = g.serialise().unwrap();
    let exp0 = Digest::from_bytes(fid_kci::kci::sha256(ser0.as_bytes()));
    assert_eq!(d0_a, exp0, "digest() must equal sha256(serialise())");

    // Reproject with duplicate dirty IDs in unsorted order.
    let mut dirty1: Vec<EntityId> = (20..70).rev().map(|i| EntityId::from_u128(0x2000 + i as u128)).collect();
    dirty1.extend((20..35).map(|i| EntityId::from_u128(0x2000 + i as u128)));
    let out1 = g.reproject(&reg, &doc1, &dirty1).unwrap();
    assert_eq!(out1.batch.updated.len(), 50 * 3);
    assert!(out1.batch.added.is_empty());
    assert!(out1.batch.retired.is_empty());
    let d1 = g.digest().unwrap();
    assert_ne!(d1, d0_a, "digest cache must invalidate after reproject");
    assert_eq!(d1, Digest::from_bytes(fid_kci::kci::sha256(g.serialise().unwrap().as_bytes())));

    // Mark outdated, check digest invalidation, then test DISJOINT dirty vs cleared in recomputed()
    // before retiring 10 entities on overlapping dirty/cleared.
    let stale_ids: Vec<EntityId> = (20..90).map(|i| EntityId::from_u128(0x2000 + i as u128)).collect();
    let m_out = g.mark_outdated(&stale_ids).unwrap();
    assert_eq!(m_out.batch.updated.len(), 70 * 3);
    assert_eq!(g.stale_count(), 70 * 3);
    let d_stale = g.digest().unwrap();
    assert_ne!(d_stale, d1, "digest cache must invalidate after mark_outdated");
    assert_eq!(d_stale, Digest::from_bytes(fid_kci::kci::sha256(g.serialise().unwrap().as_bytes())));

    // Disjoint recomputed: dirty = [100..110], cleared = [20..40] (zero intersection!).
    let disjoint_dirty: Vec<EntityId> = (100..110).map(|i| EntityId::from_u128(0x2000 + i as u128)).collect();
    let disjoint_clear: Vec<EntityId> = (20..40).map(|i| EntityId::from_u128(0x2000 + i as u128)).collect();
    let _ = g.recomputed(&reg, &doc1, &disjoint_dirty, &disjoint_clear).unwrap();
    assert_eq!(g.stale_count(), 50 * 3, "disjoint clear must un-stale exactly 20 entities (60 nodes)");
    assert_eq!(g.digest().unwrap(), Digest::from_bytes(fid_kci::kci::sha256(g.serialise().unwrap().as_bytes())));

    let remaining_stale: Vec<EntityId> = (40..90).map(|i| EntityId::from_u128(0x2000 + i as u128)).collect();
    let mut dirty2: Vec<EntityId> = (20..90).map(|i| EntityId::from_u128(0x2000 + i as u128)).collect();
    dirty2.extend((430..440).map(|i| EntityId::from_u128(0x2000 + i as u128)));
    let r_out = g.recomputed(&reg, &doc2, &dirty2, &remaining_stale).unwrap();
    assert_eq!(r_out.batch.retired.len(), 10 * 3);
    assert_eq!(g.stale_count(), 0);
    assert_eq!(g.len(), 60 + 430 * 3);
    let d2 = g.digest().unwrap();
    assert_eq!(d2, Digest::from_bytes(fid_kci::kci::sha256(g.serialise().unwrap().as_bytes())));

    // Verify derived digests match standalone derived_digest helper for every derived node.
    for node in g.nodes() {
        if let NodeKind::Derived(op) = node.kind {
            let el = doc2.get(node.identity.entity()).unwrap();
            assert_eq!(node.data_digest, derived_digest(&el.data_digest, op));
        }
    }

    // D0 repeatability on second fresh sequence.
    let (mut g_ref, _) = SceneGraph::project(&reg, &doc0).unwrap();
    g_ref.reproject(&reg, &doc1, &dirty1).unwrap();
    g_ref.mark_outdated(&stale_ids).unwrap();
    g_ref.recomputed(&reg, &doc1, &disjoint_dirty, &disjoint_clear).unwrap();
    g_ref.recomputed(&reg, &doc2, &dirty2, &remaining_stale).unwrap();
    assert_eq!(g.digest().unwrap(), g_ref.digest().unwrap());
    assert_eq!(g.serialise().unwrap(), g_ref.serialise().unwrap());
}

fn dihedral_wedge(angle_deg: f64, entity: u128) -> Mesh {
    let rad = angle_deg.to_radians();
    // Tri 0 on XY plane with normal +Z; Tri 1 tilted by `angle_deg` around X axis.
    let v0 = Vertex::at([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let v1 = Vertex::at([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let v2 = Vertex::at([0.5, 1.0, 0.0], [0.0, 0.0, 1.0]);
    let v3 = Vertex::at([0.5, -rad.cos(), rad.sin()], [0.0, rad.sin(), rad.cos()]);
    Mesh {
        entity: Uuid::from_u128(entity),
        vertices: vec![v0, v1, v2, v3],
        triangles: vec![
            Triangle { id: [1, 0], corners: [0, 1, 2], colour: [0.5, 0.5, 0.5] },
            Triangle { id: [1, 1], corners: [1, 0, 3], colour: [0.5, 0.5, 0.5] },
        ],
        mode: MeshDisplayMode::ShadedEdges,
        cap_id: None,
        exaggeration: 1,
    }
}

#[test]
fn edge_cache_threshold_eviction_pick_and_meshlets_invariants() {
    let mut cache = EdgeCache::default();

    // Shared edge [0, 1]: at 29.5° it is smooth (excluded); at 30.5° it is sharp (included).
    let smooth_wedge = dihedral_wedge(29.5, 1);
    let f_smooth = cache.features(&smooth_wedge).unwrap().to_vec();
    assert!(!f_smooth.contains(&[0, 1]), "29.5 deg shared edge must NOT be sharp");
    assert_eq!(f_smooth.len(), 4, "4 boundary edges expected");
    assert_eq!(cache.features(&smooth_wedge).unwrap(), f_smooth.as_slice(), "cache hit must match");

    let sharp_wedge = dihedral_wedge(30.5, 2);
    let f_sharp = cache.features(&sharp_wedge).unwrap().to_vec();
    assert!(f_sharp.contains(&[0, 1]), "30.5 deg shared edge MUST be sharp");
    assert_eq!(f_sharp.len(), 5, "4 boundary + 1 sharp interior edge");

    // Non-manifold T-junction fin: 3 faces sharing edge [0, 1] with 90 deg dihedral -> sharp.
    let mut fin = dihedral_wedge(10.0, 3);
    fin.vertices.push(Vertex::at([0.5, 0.0, 1.0], [0.0, 1.0, 0.0]));
    fin.triangles.push(Triangle { id: [1, 2], corners: [0, 1, 4], colour: [0.5, 0.5, 0.5] });
    let f_fin = cache.features(&fin).unwrap();
    assert!(f_fin.contains(&[0, 1]), "non-manifold 90-deg fin edge must be a feature edge");
    assert_eq!(f_fin.len(), 7, "6 boundary edges + 1 sharp non-manifold fin edge");

    // Stress >32 cache eviction boundary with deterministic distinct meshes.
    for k in 0..40u128 {
        let m = dihedral_wedge(35.0 + (k as f64) * 0.25, 100 + k);
        let feats = cache.features(&m).unwrap();
        assert_eq!(feats.len(), 5);
        for w in feats.windows(2) {
            assert!(w[0] < w[1], "feature edges must stay strictly sorted");
        }
    }

    // Meshlets across boundary sizes (0, 1, 127, 128, 129, 400).
    for tri_n in [0usize, 1, 127, 128, 129, 400] {
        let mut vertices = Vec::with_capacity(tri_n * 3);
        let mut triangles = Vec::with_capacity(tri_n);
        for i in 0..tri_n {
            let x = (i as f64) * 0.01;
            let base = (i * 3) as u32;
            vertices.push(Vertex::at([x, 0.0, 0.0], [0.0, 0.0, 1.0]));
            vertices.push(Vertex::at([x + 0.008, 0.0, 0.0], [0.0, 0.0, 1.0]));
            vertices.push(Vertex::at([x + 0.004, 0.007, 0.001 * ((i % 5) as f64)], [0.0, 0.0, 1.0]));
            triangles.push(Triangle { id: [7, i as u32], corners: [base, base + 1, base + 2], colour: [0.5; 3] });
        }
        let mesh = Mesh {
            entity: Uuid::from_u128(500 + tri_n as u128),
            vertices,
            triangles,
            mode: MeshDisplayMode::Shaded,
            cap_id: None,
            exaggeration: 1,
        };
        let chunks = meshlets(&mesh).unwrap();
        let mut covered = 0u32;
        for ch in &chunks {
            assert_eq!(ch.first, covered);
            covered += ch.count;
            assert!(ch.count <= 128);
            for t in &mesh.triangles[ch.first as usize..(ch.first + ch.count) as usize] {
                let verts = mesh.triangle(t).unwrap();
                for v in verts {
                    let d = sub(v.position, ch.centre);
                    let dist = dot(d, d).sqrt();
                    assert!(dist <= ch.radius + 1e-12, "vertex outside meshlet bounding sphere");
                }
                let n =
                    unit(cross(sub(verts[1].position, verts[0].position), sub(verts[2].position, verts[0].position)));
                let min_cos = (1.0 - ch.cone_sin * ch.cone_sin).max(0.0).sqrt();
                assert!(dot(n, ch.axis) + 1e-11 >= min_cos, "normal outside meshlet normal cone");
            }
        }
        assert_eq!(covered as usize, tri_n);

        if tri_n > 0 {
            let mid = tri_n / 2;
            let bary = [0.25, 0.25, 0.5];
            let p = pick(&mesh, [7, mid as u32], bary).unwrap();
            let v = mesh.triangle(&mesh.triangles[mid]).unwrap();
            for axis in 0..3 {
                let expected =
                    v[0].position[axis] * bary[0] + v[1].position[axis] * bary[1] + v[2].position[axis] * bary[2];
                assert!((p[axis] - expected).abs() <= 1e-15, "pick barycentric drift on axis {axis}");
            }
            assert!(pick(&mesh, [7, 0], [-0.1, 0.6, 0.5]).is_none());
            assert!(pick(&mesh, [7, 0], [0.5, 0.5, 0.5]).is_none());
        }
    }
}

fn decode_oct(packed_u16: u16) -> [f32; 3] {
    let ox = (f32::from(packed_u16 & 0xFF) / 255.0) * 2.0 - 1.0;
    let oy = (f32::from(packed_u16 >> 8) / 255.0) * 2.0 - 1.0;
    let oz = 1.0 - ox.abs() - oy.abs();
    let (x, y) = if oz < 0.0 { ((1.0 - oy.abs()) * ox.signum(), (1.0 - ox.abs()) * oy.signum()) } else { (ox, oy) };
    let len = (x * x + y * y + oz * oz).sqrt();
    [x / len, y / len, oz / len]
}

#[test]
fn lod_octree_partition_traversal_and_12byte_chunk_pack_invariants() {
    let n = 12_000u32;
    let pts: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let h = i.wrapping_mul(0x9E37_79B1).wrapping_add(17);
            // Offset by 10,000 m to prove relative quantization preserves precision at large coordinates.
            [
                10_000.0 + f64::from(h & 1023) * 1e-3,
                -5_000.0 + f64::from((h >> 10) & 1023) * 1e-3,
                2_500.0 + f64::from((h >> 20) & 1023) * 1e-3,
            ]
        })
        .collect();

    let tree = InMemoryHierarchy::build(&pts, 4, 64).unwrap();
    assert_eq!(tree.total(), u64::from(n));

    // Verify every input point appears in EXACTLY ONE leaf and within node AABB bounds.
    let mut leaf_seen = vec![false; n as usize];
    for id in tree.ids() {
        let node = tree.node(id).unwrap();
        let idxs = tree.indices(id).unwrap();
        for &idx in idxs {
            let p = pts[idx as usize];
            for k in 0..3 {
                assert!(
                    p[k] >= node.bounds[0][k] - 1e-12 && p[k] <= node.bounds[1][k] + 1e-12,
                    "point {idx} outside node {id} AABB"
                );
            }
        }
        if node.children.is_empty() {
            assert_eq!(node.points, idxs.len() as u64);
            for &idx in idxs {
                assert!(!leaf_seen[idx as usize], "duplicate point {idx} across octree leaves");
                leaf_seen[idx as usize] = true;
            }
        } else {
            for &child in &node.children {
                let cn = tree.node(child).unwrap();
                assert!(cn.error_m <= node.error_m + 1e-12, "child error_m exceeded parent");
            }
        }
    }
    assert!(leaf_seen.iter().all(|&s| s), "octree leaves missed at least one point");

    // Traversal cut invariants for both Perspective and Ortho views.
    for proj in [Projection::Perspective { fov_y_rad: 0.9 }, Projection::Ortho { height_m: 1.5 }] {
        let mut view = default_view_state(800, 600);
        view.camera.eye_m = [10_002.0, -4_998.0, 2_502.0];
        view.camera.target_m = [10_000.5, -4_999.5, 2_500.5];
        view.camera.near_m = 0.01;
        view.camera.projection = proj;
        let cut1 = traverse(&tree, &view, 1_500).unwrap();
        let cut2 = traverse(&tree, &view, 1_500).unwrap();
        assert_eq!(cut1.draw, cut2.draw, "LOD cut must be deterministic");
        assert!(cut1.stats.displayed <= 1_500);
        // No ancestor/descendant overlap in draw set.
        let set: BTreeSet<u64> = cut1.draw.iter().copied().collect();
        for &id in &cut1.draw {
            let mut anc = id >> 3;
            while anc > 0 {
                assert!(!set.contains(&anc), "overlapping ancestor {anc} and descendant {id}");
                anc >>= 3;
            }
        }
    }

    // 12-byte Chunk::pack quantization precision + full-sphere octahedral normals.
    assert_eq!(std::mem::size_of::<Packed>(), 12);
    let normals: Vec<[f32; 3]> = vec![
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.577_350_26, 0.577_350_26, 0.577_350_26],
        [-0.577_350_26, 0.577_350_26, -0.577_350_26],
        [0.577_350_26, -0.577_350_26, -0.577_350_26],
        [-0.577_350_26, -0.577_350_26, 0.577_350_26],
    ];
    let sub_pts = &pts[..normals.len()];
    let attrs = vec![Attributes { rgb: Some([0.2, 0.6, 0.9]), ..Default::default() }; normals.len()];
    let packed = Chunk::pack(sub_pts, Some(&normals), &attrs).unwrap();
    for (i, pk) in packed.points.iter().enumerate() {
        let qx = f64::from(pk.0[0] & 0xFFFF);
        let qy = f64::from(pk.0[0] >> 16);
        let qz = f64::from(pk.0[1] & 0xFFFF);
        let rx = packed.origin[0] + qx * f64::from(packed.delta[0]);
        let ry = packed.origin[1] + qy * f64::from(packed.delta[1]);
        let rz = packed.origin[2] + qz * f64::from(packed.delta[2]);
        assert!((rx - sub_pts[i][0]).abs() <= f64::from(packed.delta[0]) * 0.6 + 1e-6);
        assert!((ry - sub_pts[i][1]).abs() <= f64::from(packed.delta[1]) * 0.6 + 1e-6);
        assert!((rz - sub_pts[i][2]).abs() <= f64::from(packed.delta[2]) * 0.6 + 1e-6);

        let dec = decode_oct((pk.0[1] >> 16) as u16);
        let cos_err = dec[0] * normals[i][0] + dec[1] * normals[i][1] + dec[2] * normals[i][2];
        assert!(cos_err > 0.995, "oct normal decode drifted for {i}: cos={cos_err}");
    }
    // Reject non-finite coords and zero normals.
    assert_eq!(Chunk::pack(&[[f64::NAN, 0.0, 0.0]], None, &attrs[..1]).unwrap_err(), RasterError::InvalidInput);
    assert_eq!(
        Chunk::pack(&sub_pts[..1], Some(&[[0.0, 0.0, 0.0]]), &attrs[..1]).unwrap_err(),
        RasterError::InvalidInput
    );
}

#[test]
fn headless_renderer_reuse_matches_fresh_renderer_across_mode_and_clip_switches() {
    let Ok(mut reused) = Renderer::new(true) else {
        // Headless Linux CI without Vulkan/lavapipe adapter: gracefully skip GPU pass check.
        assert!(matches!(Renderer::new(true), Err(HeadlessError::NoAdapter)));
        return;
    };
    let opts = Options { force_software: true, ..Default::default() };
    let mut view = default_view_state(64, 64);
    view.camera.eye_m = [0.0, 0.0, 3.0];
    view.camera.target_m = [0.0, 0.0, 0.0];
    view.camera.up = [0.0, 1.0, 0.0];
    view.camera.near_m = 0.1;

    for (k, mode) in
        [MeshDisplayMode::Shaded, MeshDisplayMode::ShadedEdges, MeshDisplayMode::Zebra].into_iter().enumerate()
    {
        let mut fresh = Renderer::new(true).unwrap();
        let mut m = dihedral_wedge(45.0, 900 + k as u128);
        m.mode = mode;
        let scene = Scene { meshes: vec![m], points: vec![] };
        let mut v = view.clone();
        v.camera.eye_m = [0.2 * (k as f64), -0.15 * (k as f64), 3.0 + 0.3 * (k as f64)];
        if k == 2 {
            v.clips.push(ClipPlane { id: 1, normal: [1.0, 0.0, 0.0], offset_m: 0.5 });
        }
        let img_reused = reused.render(&scene, &v, [64, 64], opts).unwrap();
        let img_fresh = fresh.render(&scene, &v, [64, 64], opts).unwrap();
        assert_eq!(img_reused.rgba, img_fresh.rgba, "reused renderer leaked state on mode {mode:?}");
        assert_eq!(img_reused.ids, img_fresh.ids, "reused renderer leaked ID buffer on mode {mode:?}");
    }
}
