//! Lines on what lies below nominal, for a grey print (VIZ.CAPTURE).
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_overlay::{
    cmap::{
        metal::{self, Metal},
        shade::{shade_field, KeyBand, Limits, Pattern, Shade, Shading},
        side::{dress, words, Below, Unmarked, LINES, LINES_TO_NOMINAL, NOTHING, POINTS},
        spec::*,
    },
    legend::{linear, Facts, Legend},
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
/// Metres, one in each band from the lowest up, and one without a value.
const VALUES: [f64; 6] = [-0.0009, -0.0003, -0.0001, 0.0003, 0.0008, 0.];

fn shaded(limits: Limits) -> (Shading, Legend) {
    let shipped = || Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
    let mut maps = Maps::new(Uuid::from_u128(23), BTreeSet::from(["dev1".into()]), shipped());
    maps.set_colormap_json("dev1", FIVE.as_bytes()).unwrap();
    let spec = maps.get("dev1").unwrap();
    let mut status = [DevStatus::Valid; 6];
    status[5] = DevStatus::NoMatch;
    let field = ScalarField { digest: FIELD, values: &VALUES, status: &status, weights: None };
    let bins = surface_bin(field, &to_band_set(spec).unwrap(), None, &false.into()).unwrap();
    let shading = shade_field(spec, &shipped(), &bins, &VALUES, limits).unwrap();
    let legend = Legend::new(spec, &bins, &shading, FIELD, FIELD, true).unwrap();
    (shading, legend)
}
/// One triangle for each sample, as the window paints it.
fn scene(id: Uuid, shades: &[Shade]) -> Scene {
    let triangle = |(i, s): (u32, &Shade)| Triangle {
        id: [1, i],
        corners: [0, 1, 2],
        // Through another conversion than that of the key.
        colour: linear(s.colour).map(|x| x * (1. + 2e-7)),
        paint: match s.pattern {
            Pattern::Plain => Paint::Flat,
            Pattern::Beyond => Paint::Hatched,
            Pattern::NoData => Paint::NoData,
            Pattern::Outside => Paint::Outside,
        },
    };
    let mesh = Mesh {
        entity: id,
        vertices: vec![Vertex::at([0.; 3], [0., 0., 1.]); 3],
        triangles: (0..).zip(shades).map(triangle).collect(),
        mode: MeshDisplayMode::Shaded,
        cap_id: None,
        exaggeration: 1,
    };
    Scene { meshes: vec![mesh], ..Scene::default() }
}
fn paints(scene: &Scene) -> Vec<Paint> {
    scene.meshes[0].triangles.iter().map(|t| t.paint).collect()
}

#[test]
fn only_bands_below_nominal_get_lines() {
    use Paint::{Below as Lines, Flat, Metal as Steel, NoData, Outside, OutsideBelow};
    let id = Uuid::from_u128(5);
    let marked = |limits, look: Option<fn(&Shading) -> Metal>| {
        let (shading, _) = shaded(limits);
        let mut scene = scene(id, &shading.samples);
        if let Some(of) = look {
            metal::dress(&mut scene, &BTreeMap::from([(id, of(&shading))]));
        }
        let before: Vec<_> = scene.meshes[0].triangles.iter().map(|t| t.colour).collect();
        dress(&mut scene, &BTreeMap::from([(id, Below::of(&shading, true).unwrap())]));
        assert!(before.into_iter().eq(scene.meshes[0].triangles.iter().map(|t| t.colour)), "a colour changed");
        paints(&scene)
    };
    // The middle band has nominal inside, so what is a little below it has no lines.
    assert_eq!(marked(Limits::default(), None), [Lines, Lines, Flat, Flat, Flat, NoData]);
    let limits = Limits { lower: Some(-0.0005), upper: Some(0.0005) };
    assert_eq!(marked(limits, None), [OutsideBelow, Lines, Flat, Flat, Outside, NoData]);
    // What is metal has no colour to be told apart.
    let steel = Some((|s| Metal::of(s, true)) as fn(&Shading) -> Metal);
    assert_eq!(marked(limits, steel), [OutsideBelow, Steel, Steel, Steel, Outside, NoData]);
    // Another element is left alone.
    let (shading, _) = shaded(limits);
    let mut other = scene(id, &shading.samples);
    let before = paints(&other);
    dress(&mut other, &BTreeMap::from([(Uuid::from_u128(6), Below::of(&shading, true).unwrap())]));
    assert_eq!(paints(&other), before);
}

#[test]
fn the_key_has_the_lines_and_says_what_they_are() {
    let (shading, mut legend) = shaded(Limits::default());
    let before = legend.to_value();
    legend.show_below(&Below::of(&shading, true).unwrap());
    // Highest first.
    assert_eq!(legend.rows.iter().map(|r| r.below).collect::<Vec<_>>(), [false, false, false, true, true]);
    assert_eq!(legend.remarks, [LINES]);
    let V::Obj(told) = legend.to_value() else { panic!() };
    let V::Arr(rows) = &told["rows"] else { panic!() };
    let has = |r: &V| matches!(r, V::Obj(r) if r.get("under_lines") == Some(&V::Bool(true)));
    assert_eq!(rows.iter().map(has).collect::<Vec<_>>(), [false, false, false, true, true]);
    assert_ne!(V::Obj(told), before);
    // Points have none, neither in the picture nor in the key.
    let (shading, mut legend) = shaded(Limits::default());
    legend.show_below(&Below::of(&shading, false).unwrap());
    assert!(legend.rows.iter().all(|r| !r.below));
    assert_eq!(legend.remarks, [POINTS]);
}

#[test]
fn a_band_that_ends_at_nominal_and_colours_that_do_not_tell() {
    let band = |c: u8, from, to| KeyBand { colour: [c; 3], from, to, count: Some(1), pattern: Pattern::Plain };
    let of = |key| Shading { samples: vec![], key, no_data: 0, limits: Limits::default() };
    let ends = of(vec![band(1, None, Some(0.)), band(2, Some(0.), None)]);
    let ends = Below::of(&ends, true).unwrap();
    assert!(ends.has([1; 3]) && !ends.has([2; 3]));
    // A value of zero is in the lower band, so it is not said to be below.
    assert_eq!(words([&ends]), [LINES_TO_NOMINAL]);
    let (shading, _) = shaded(Limits::default());
    let [surface, points] = [true, false].map(|s| Below::of(&shading, s).unwrap());
    assert_eq!(words([&surface, &points, &surface]).len(), 2);
    let twice = of(vec![band(1, None, Some(-0.1)), band(2, Some(-0.1), Some(0.1)), band(1, Some(0.1), None)]);
    assert_eq!(Below::of(&twice, true), Err(Unmarked::SameColour));
    // The key of a continuous map has samples of its colours, and the part has all those between them.
    let sample = |c, at| KeyBand { count: None, ..band(c, Some(at), Some(at)) };
    assert_eq!(Below::of(&of(vec![sample(1, -0.1), sample(2, 0.), sample(3, 0.1)]), true), Err(Unmarked::NoBands));
    let above = of(vec![band(1, None, Some(0.1)), band(2, Some(0.1), None)]);
    let above = Below::of(&above, true).unwrap();
    assert_eq!(words([&above]), [NOTHING]);
    assert_eq!(words([&above, &surface]), [LINES]);
}

/// The value farthest from nominal, on whichever side it lies.
#[test]
fn the_largest_deviation_has_its_sign() {
    let (shading, _) = shaded(Limits::default());
    let line = |s: &[Shade]| {
        let facts = Facts::of(s, Limits::default(), false);
        facts.lines(fid_geo_frame::LengthUnit::Mm).unwrap().pop().unwrap()
    };
    let s = &shading.samples;
    assert_eq!(line(s), "Largest deviation -0.9000 mm");
    assert_eq!(line(&s[1..]), "Largest deviation +0.8000 mm");
    let zero = Shade { value: 0., ..s[2] };
    assert_eq!(line(&[zero]), "Largest deviation 0.0000 mm");
    for tiny in [4e-8, -4e-8] {
        assert_eq!(line(&[Shade { value: tiny, ..zero }]), "Largest deviation 0.0000 mm");
    }
}
