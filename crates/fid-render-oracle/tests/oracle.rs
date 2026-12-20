#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_render_oracle::{
    fixtures::*,
    probe::{probe, ResultPixel},
    raster::*,
};

#[test]
fn analytical_face_ids_and_determinism() {
    let (scene, view) = fixture("golden-cube").unwrap();
    let image = render(&scene, &view, [640, 480], Path::Mesh).unwrap();
    assert_eq!(image, render(&scene, &view, [640, 480], Path::Mesh).unwrap());
    for (x, y, id) in [(416, 266, 101), (320, 138, 103), (244, 277, 105)] {
        assert_eq!(image.ids[y * 640 + x][0], id);
    }
    let bytes: Vec<_> = image.rgba.into_iter().flatten().collect();
    let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
    assert_eq!(digest.as_str(), include_str!("../../../fixtures/viz/golden-cube/reference.sha256").trim());
}

#[test]
fn grid_and_stack() {
    let (scene, view) = fixture("points-grid").unwrap();
    let image = render(&scene, &view, [640, 640], Path::Points).unwrap();
    for i in 0..100 {
        let at = (32 + i / 10 * 64) * 640 + 32 + i % 10 * 64;
        assert_eq!(image.ids[at], [7, i as u32]);
    }
    let (mut scene, view) = fixture("transp-stack").unwrap();
    let a = render(&scene, &view, [96, 96], Path::Transp).unwrap();
    scene.meshes.reverse();
    assert_eq!(a, render(&scene, &view, [96, 96], Path::Transp).unwrap());
    assert_eq!(a.rgba[48 * 96 + 48], [99, 137, 188, 255]);
}

#[test]
fn interior_probes() {
    let (mut scene, view) = fixture("points-bins").unwrap();
    let queries: Vec<_> = (0..1000).map(|i| [7, i]).collect();
    let a = render(&scene, &view, [640, 640], Path::Lut).unwrap();
    let results = probe([640, 640], &a.rgba, &a.ids, &queries).unwrap();
    assert_eq!(results, probe([640, 640], &a.rgba, &a.ids, &queries).unwrap());
    for (i, result) in results.iter().enumerate() {
        let ResultPixel::Visible { colour, .. } = result else { panic!("missing {i}") };
        let [r, g, b] = lut(i as u32).map(|v| srgb(v.into()));
        assert_eq!(*colour, [r, g, b, 255]);
    }
    let many = probe([640, 640], &a.rgba, &a.ids, &vec![[7, 0]; 100_000]).unwrap();
    assert_eq!(many.len(), 100_000);
    scene.meshes.push(plane(11, 0.5, [1., 0., 0.]));
    let b = render(&scene, &view, [640, 640], Path::Lut).unwrap();
    assert_eq!(probe([640, 640], &b.rgba, &b.ids, &[[7, 500]]).unwrap(), [ResultPixel::NotVisible]);
    let solid = probe([6, 6], &[[0; 4]; 36], &[[2, 1]; 36], &[[2, 1]]).unwrap();
    assert_eq!(solid, [ResultPixel::Visible { x: 2, y: 2, colour: [0; 4] }]);
}

#[test]
fn glyph_edges_and_depth_ties() {
    let (mut scene, view) = fixture("points-grid").unwrap();
    let mut duplicate = scene.points[0].1[0];
    duplicate.id = [3, 2];
    scene.points[0].1.push(duplicate);
    duplicate.id = [3, 1];
    scene.points[0].1.push(duplicate);
    let a = render(&scene, &view, [640, 640], Path::Glyph).unwrap();
    assert_eq!(a.ids[32 * 640 + 32], [3, 1]);
    assert_eq!(a.ids[31 * 640 + 31], [0, 0]);
    let (scene, view) = fixture("golden-cube").unwrap();
    let edges = render(&scene, &view, [64, 64], Path::Edges).unwrap();
    assert!(edges.ids.iter().any(|i| i[0] != 0));
    let filled = render(&scene, &view, [64, 64], Path::Mesh).unwrap();
    assert_ne!(edges.ids, filled.ids);
}
