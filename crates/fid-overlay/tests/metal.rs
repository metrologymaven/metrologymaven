//! What of a comparison the realistic look draws as metal, and what the key says about it (D-135).
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::{digest_bytes, CValue};
use fid_overlay::{
    cmap::{
        metal::{dress, Metal},
        shade::{shade_field, Limits, Shade, Shading},
        spec::*,
    },
    legend::{linear, metal_line, Legend},
};
use fid_scan_cmp::{
    band::{surface_bin, ScalarField},
    DevStatus,
};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::draw::{Mesh, MeshDisplayMode, Paint, Scene, Triangle, Vertex};
use std::collections::{BTreeMap, BTreeSet};

const FIVE: &str = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");
const FIELD: Digest = Digest::from_bytes([7; 32]);
/// Metres: low, middle, middle, high, far high, and one without a value.
const VALUES: [f64; 6] = [-0.0003, 0.0001, -0.0001, 0.0003, 0.0009, 0.];

fn shaded(json: &str, limits: Limits) -> (ColorMapSpec, Shading, Legend) {
    let shipped = || Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
    let mut maps = Maps::new(Uuid::from_u128(23), BTreeSet::from(["dev1".into()]), shipped());
    maps.set_colormap_json("dev1", json.as_bytes()).unwrap();
    let spec = maps.get("dev1").unwrap().clone();
    let mut status = [DevStatus::Valid; 6];
    status[5] = DevStatus::NoMatch;
    let field = ScalarField { digest: FIELD, values: &VALUES, status: &status, weights: None };
    let bins = surface_bin(field, &to_band_set(&spec).unwrap(), None, &false.into()).unwrap();
    let shading = shade_field(&spec, &shipped(), &bins, &VALUES, limits).unwrap();
    let legend = Legend::new(&spec, &bins, &shading, FIELD, FIELD, true).unwrap();
    (spec, shading, legend)
}
/// One triangle for each three of the samples, coloured as the window does it: by the worst corner.
fn part(id: u128, shades: &[[Shade; 3]]) -> Mesh {
    let paint = |s: Shade| match s.pattern {
        fid_overlay::cmap::shade::Pattern::Plain => Paint::Flat,
        fid_overlay::cmap::shade::Pattern::Beyond => Paint::Hatched,
        fid_overlay::cmap::shade::Pattern::NoData => Paint::NoData,
        fid_overlay::cmap::shade::Pattern::Outside => Paint::Outside,
    };
    let triangle = |(i, c): (u32, &[Shade; 3])| {
        let worst = Shade::worst(c.iter().copied()).unwrap();
        // Through another conversion than that of the key, as in the window.
        let near = linear(worst.colour).map(|x| x * (1. + 2e-7));
        Triangle { id: [1, i], corners: [0, 1, 2], colour: near, paint: paint(worst) }
    };
    Mesh {
        entity: Uuid::from_u128(id),
        vertices: vec![Vertex::at([0.; 3], [0., 0., 1.]); 3],
        triangles: (0..).zip(shades).map(triangle).collect(),
        mode: MeshDisplayMode::Shaded,
        cap_id: None,
        exaggeration: 1,
    }
}
fn paints(mesh: &Mesh) -> Vec<Paint> {
    mesh.triangles.iter().map(|t| t.paint).collect()
}
fn corners(s: &[Shade]) -> Vec<[Shade; 3]> {
    // All in the middle; one corner outside of it; the same without a value; far outside.
    vec![[s[1], s[2], s[1]], [s[1], s[2], s[3]], [s[1], s[5], s[1]], [s[4], s[1], s[1]], [s[0], s[0], s[0]]]
}
/// No word may judge the part: the picture only says where values lie.
fn judges(text: &str) -> bool {
    let words = ["good", "bad", "pass", "fail", "ok", "in tolerance", "accept", "reject", "correct"];
    words.iter().any(|w| text.to_lowercase().contains(w))
}

#[test]
fn metal_is_the_middle_band_and_the_key_says_which() {
    let (spec, shading, mut legend) = shaded(FIVE, Limits::default());
    let metal = Metal::of(&shading, true);
    assert_eq!(metal, Metal::Band([0xf5, 0xf5, 0xf5]));
    let mut other = part(2, &[[shading.samples[0]; 3]]);
    other.triangles[0].paint = Paint::Lit;
    let mut scene = Scene { meshes: vec![part(1, &corners(&shading.samples)), other], points: vec![], lines: vec![] };
    let colours: Vec<_> = scene.meshes[0].triangles.iter().map(|t| t.colour).collect();
    dress(&mut scene, &BTreeMap::from([(Uuid::from_u128(1), metal)]));
    // One corner outside or without a value is enough.
    assert_eq!(paints(&scene.meshes[0]), [Paint::Metal, Paint::Flat, Paint::NoData, Paint::Flat, Paint::Flat]);
    assert_eq!(scene.meshes[0].triangles.iter().map(|t| t.colour).collect::<Vec<_>>(), colours);
    // A body beside it has no comparison and must not look as if it lay within the band.
    assert_eq!(paints(&scene.meshes[1]), [Paint::Flat]);

    let (before, all) = (legend.to_value(), legend.clone());
    legend.show_metal(metal).unwrap();
    let rows: Vec<bool> = legend.rows.iter().map(|r| r.metal).collect();
    assert_eq!(rows, [false, false, true, false, false]);
    let words = "Within -0.2 to +0.2 mm: shown as metal";
    assert_eq!(legend.remarks, [words]);
    assert_eq!(metal_line(metal, &spec, &shading).unwrap().as_deref(), Some(words));
    assert!(!judges(words));
    let CValue::Obj(value) = legend.to_value() else { panic!() };
    let shown = fid_canon::to_canonical_bytes(&value["rows"]).unwrap();
    assert_eq!(String::from_utf8(shown).unwrap().matches(r#""shown_as":"metal""#).count(), 1);
    // Counts and edges are those of the measuring look, and a key without metal does not change.
    assert_eq!(
        legend.rows.iter().map(|r| r.count).collect::<Vec<_>>(),
        all.rows.iter().map(|r| r.count).collect::<Vec<_>>()
    );
    let bytes = |v: &CValue| digest_bytes(&fid_canon::to_canonical_bytes(v).unwrap()).0;
    assert_eq!(bytes(&before), bytes(&all.to_value()));
}

#[test]
fn with_limits_metal_is_what_lies_within_them() {
    // From -0.4 to +0.2 mm: the low band is within, the high one is not.
    let limits = Limits { lower: Some(-0.0004), upper: Some(0.0002) };
    let (spec, shading, mut legend) = shaded(FIVE, limits);
    let metal = Metal::of(&shading, true);
    assert!(matches!(metal, Metal::Limits(l, _) if l == limits));
    let mut scene = Scene { meshes: vec![part(1, &corners(&shading.samples))], points: vec![], lines: vec![] };
    dress(&mut scene, &BTreeMap::from([(Uuid::from_u128(1), metal)]));
    assert_eq!(paints(&scene.meshes[0]), [Paint::Metal, Paint::Outside, Paint::NoData, Paint::Outside, Paint::Metal]);
    legend.show_metal(metal).unwrap();
    // From -0.2 to +0.2 mm all is metal. The band down to -0.5 mm is metal only in part, so its colour can be seen.
    let rows: Vec<bool> = legend.rows.iter().map(|r| r.metal).collect();
    assert_eq!(rows, [false, false, true, false, false]);
    let words = "Within the limits -0.4 mm to +0.2 mm: shown as metal";
    assert_eq!((legend.remarks.as_slice(), judges(words)), ([words.to_owned()].as_slice(), false));
    assert_eq!(metal_line(metal, &spec, &shading).unwrap().as_deref(), Some(words));
    // Wide limits: every band that lies within them, and one that is open on a side only without a limit there.
    let has = |lower, upper| {
        let (_, shading, mut legend) = shaded(FIVE, Limits { lower, upper });
        legend.show_metal(Metal::of(&shading, true)).unwrap();
        (legend.rows.iter().map(|r| r.metal).collect::<Vec<_>>(), legend.remarks.concat())
    };
    assert_eq!(has(Some(-0.0005), Some(0.0005)).0, [false, true, true, true, false]);
    let (rows, words) = has(None, Some(0.0005));
    assert_eq!(
        (rows.as_slice(), words.as_str()),
        ([false, true, true, true, false].as_slice(), "Within the upper limit +0.5 mm and the scale: shown as metal")
    );
}

/// A value beyond the scale comes before a corner without a value. Within wide limits such a triangle must not look
/// like metal, nor may the key say that its colour does.
#[test]
fn a_corner_without_a_value_is_never_hidden_under_metal() {
    let wide = Limits { lower: Some(-0.001), upper: Some(0.001) };
    let (_, shading, mut legend) = shaded(FIVE, wide);
    let s = &shading.samples;
    let mut scene =
        Scene { meshes: vec![part(1, &[[s[4], s[4], s[5]], [s[4]; 3], [s[1]; 3]])], points: vec![], lines: vec![] };
    let metal = Metal::of(&shading, true);
    dress(&mut scene, &BTreeMap::from([(Uuid::from_u128(1), metal)]));
    assert_eq!(paints(&scene.meshes[0]), [Paint::Flat, Paint::Flat, Paint::Metal]);
    legend.show_metal(metal).unwrap();
    assert_eq!(legend.rows.iter().map(|r| r.metal).collect::<Vec<_>>(), [false, true, true, true, false]);
    assert_eq!(legend.remarks, ["Within the limits -1 mm to +1 mm and the scale: shown as metal"]);
    // The hatched marks beyond a continuous scale hide a corner in the same way.
    scene.meshes[0].triangles[2].paint = Paint::Hatched;
    dress(&mut scene, &BTreeMap::from([(Uuid::from_u128(1), metal)]));
    assert_eq!(paints(&scene.meshes[0])[2], Paint::Hatched);
}

/// Points have no surface that could be metal, so the key of a cloud must not say it.
#[test]
fn points_are_never_metal() {
    for limits in [Limits::default(), Limits { lower: Some(-0.0002), upper: Some(0.0002) }] {
        assert_eq!(Metal::of(&shaded(FIVE, limits).1, false), Metal::Nothing);
    }
}

#[test]
fn all_colours_and_a_key_without_a_middle_have_no_metal() {
    let (spec, mut shading, mut legend) = shaded(FIVE, Limits::default());
    let mut scene = Scene { meshes: vec![part(1, &corners(&shading.samples))], points: vec![], lines: vec![] };
    let before = paints(&scene.meshes[0]);
    dress(&mut scene, &BTreeMap::from([(Uuid::from_u128(1), Metal::Nothing)]));
    assert_eq!(paints(&scene.meshes[0]), before);
    legend.show_metal(Metal::Nothing).unwrap();
    assert!(legend.remarks.is_empty() && legend.rows.iter().all(|r| !r.metal));
    assert_eq!(metal_line(Metal::Nothing, &spec, &shading).unwrap(), None);
    // Zero is an edge: no band has it inside.
    for band in &mut shading.key {
        band.from = band.from.map(|x| if x < 0. { x + 0.0002 } else { x });
        band.to = band.to.map(|x| if x < 0. { x + 0.0002 } else { x });
    }
    assert_eq!(Metal::of(&shading, true), Metal::Nothing);
    // A scene without a comparison is metal as it is.
    let mut plain = Scene { meshes: vec![part(1, &[])], points: vec![], lines: vec![] };
    dress(&mut plain, &BTreeMap::new());
    assert!(plain.meshes[0].triangles.is_empty());
}
