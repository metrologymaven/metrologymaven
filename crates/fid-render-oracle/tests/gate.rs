#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_render_oracle::{
    fixtures::fixture,
    gate::{self, registry},
    raster::{render, Path},
};
use std::fs;

const PATHS: &str = include_str!("../../../fixtures/viz/goldens/paths.toml");
const SHADERS: &str = include_str!("../../fid-render/shaders/manifest.toml");

#[test]
fn unknown_pass_rejected() {
    assert!(registry(&PATHS.replace("composite/weighted", "composite"), SHADERS)
        .unwrap_err()
        .contains("composite/weighted"));
    let extra = format!("{SHADERS}\n[[module]]\npath = \"shaders/debug_heat.wgsl\"\n");
    assert!(registry(PATHS, &extra).unwrap_err().contains("debug_heat"));
}
#[test]
fn shifted_sprites_and_unlogged_edits() {
    let scratch = std::env::temp_dir().join(format!("fid-golden-test-{}", std::process::id()));
    fs::create_dir_all(&scratch).unwrap();
    let entry = registry(PATHS, SHADERS).unwrap().into_iter().find(|e| e.id == "sprites").unwrap();
    let (mut scene, view) = fixture(&entry.fixture).unwrap();
    let image = render(&scene, &view, entry.size, Path::Points).unwrap();
    gate::regen(&scratch, &entry, &image, "baseline").unwrap();
    gate::verify(&scratch, &entry, &image).unwrap();
    for point in &mut scene.points[0].1 {
        point.position[0] += 6.0 / 640.0;
    }
    let shifted = render(&scene, &view, entry.size, Path::Points).unwrap();
    let report = gate::compare(&entry, &image, &shifted.rgba, &shifted.ids, &scratch).unwrap_err();
    assert!(report.contains("sprites") && scratch.join("sprites-diff.png").exists());
    let drift = gate::verify_with_diff(&scratch, &entry, &shifted, &scratch).unwrap_err();
    assert!(drift.contains("failing pixels") && scratch.join("sprites-diff.png").exists());
    assert!(fs::read_to_string(scratch.join("sprites.txt")).unwrap().contains("failing pixels"));
    let mut changed = entry.clone();
    changed.tol_rgba = [3; 4];
    assert!(gate::verify(&scratch, &changed, &image).unwrap_err().contains("changelog"));
    fs::write(scratch.join("sprites.png"), b"tampered").unwrap();
    assert!(gate::verify(&scratch, &entry, &image).unwrap_err().contains("changelog"));
    for name in ["sprites-diff.png", "sprites.png", "sprites.txt", "CHANGELOG"] {
        fs::remove_file(scratch.join(name)).unwrap();
    }
    fs::remove_dir(scratch).unwrap();
}
