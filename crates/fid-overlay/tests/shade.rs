//! `cmap::shade`: which sample stands for several, and colours that no palette comes near
//! (D-094). The bins are the kernel's.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_overlay::cmap::shade::*;
use fid_overlay::cmap::spec::*;
use fid_scan_cmp::band::{surface_bin, ScalarField};
use fid_scan_cmp::DevStatus;
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

/// The field of `values` (millimetres, NaN for no data) with a map of `edges` (millimetres).
fn shaded(edges: &[&str], values: &[f64], limits: [Option<f64>; 2]) -> Shading {
    let catalogue = |r| Catalogue::shipped(r).unwrap();
    let r = if edges.len() == 4 { Resolution::FiveStepCvd } else { Resolution::Native };
    // The stepped palettes have five and nine steps; other maps are continuous.
    let stepped = matches!(edges.len(), 4 | 8);
    let (mode, palette) = if stepped { ("stepped", "pal.step.cvd") } else { ("continuous", "pal.cont.seq-cvd") };
    let edges = edges.iter().map(|e| format!("\"{e}e-3\"")).collect::<Vec<_>>().join(",");
    let json = format!(
        r#"{{"mode":"{mode}","edges_m":[{edges}],"display_unit":"mm","palette":{{"id":"{palette}","version":1}},"out_of_range":"clamp_hatch"}}"#
    );
    let mut maps = Maps::new(Uuid::from_u128(1), BTreeSet::from(["f".into()]), catalogue(r));
    maps.set_colormap_json("f", json.as_bytes()).unwrap();
    let spec = maps.get("f").unwrap();
    let values: Vec<f64> = values.iter().map(|v| v * 1e-3).collect();
    let status: Vec<DevStatus> =
        values.iter().map(|v| if v.is_nan() { DevStatus::NoMatch } else { DevStatus::Valid }).collect();
    let field = ScalarField { digest: Digest::from_bytes([7; 32]), values: &values, status: &status, weights: None };
    let binned = surface_bin(field, &to_band_set(spec).unwrap(), None, &AtomicBool::new(false)).unwrap();
    let [lower, upper] = limits.map(|l| l.map(|l| l * 1e-3));
    shade_field(spec, &catalogue(r), &binned, &values, Limits { lower, upper }).unwrap()
}
/// The place of the sample that stands for all of them.
fn worst(edges: &[&str], values: &[f64], limits: [Option<f64>; 2]) -> f64 {
    let samples = shaded(edges, values, limits).samples;
    let worst = Shade::worst(samples.iter().copied()).unwrap();
    // In any order.
    assert_eq!(Shade::worst(samples.iter().rev().copied()), Some(worst));
    values[samples.iter().position(|s| *s == worst).unwrap()]
}
const FREE: [Option<f64>; 2] = [None, None];
const NONE: f64 = f64::NAN;

#[test]
fn a_value_beyond_the_scale_is_never_hidden() {
    let one_sided = ["0", "0.05", "0.1"];
    assert_eq!(worst(&one_sided, &[-0.3, 0.07], FREE), -0.3);
    assert_eq!(worst(&["0", "0.1"], &[-0.01, 0.09], FREE), -0.01);
    assert_eq!(worst(&["-0.1", "-0.05", "0"], &[0.3, -0.07], FREE), 0.3);
    assert_eq!(worst(&["-0.1", "0"], &[0.01, -0.09], FREE), 0.01);
    // Within the scale the larger distance counts, whatever the bands are.
    assert_eq!(worst(&["-0.1", "0", "0.1"], &[-0.001, 0.09], FREE), 0.09);
    assert_eq!(worst(&one_sided, &[0., 0.04], FREE), 0.04);
    // Beyond the scale outranks a larger value within it.
    assert_eq!(worst(&["-0.05", "0", "0.1", "0.5"], &[-0.06, 0.45], FREE), -0.06);
    // Of two values beyond, the larger one.
    assert_eq!(worst(&["-0.1", "0.1"], &[-0.2, 0.3, -0.25], FREE), 0.3);
}

#[test]
fn limits_come_first_and_no_data_before_every_good_value() {
    let edges = ["-0.3", "-0.2", "-0.1", "0.1", "0.3", "0.5"];
    let limits = [Some(-0.1), Some(0.5)];
    assert_eq!(worst(&edges, &[-0.12, 0.4], limits), -0.12);
    assert_eq!(worst(&edges, &[-0.12, 0.4], FREE), 0.4);
    // Outside the limits, beyond the scale, no data, distance: in this order.
    assert_eq!(worst(&edges, &[-0.12, 0.6, NONE, 0.45], [Some(-0.1), None]), -0.12);
    assert_eq!(worst(&edges, &[0.6, 0.45], [None, Some(1.)]), 0.6);
    let none = |values: &[f64], limits| {
        let samples = shaded(&edges, values, limits).samples;
        Shade::worst(samples).unwrap().pattern == Pattern::NoData
    };
    assert!(none(&[0.45, NONE, 0.], limits));
    assert!(!none(&[0.45, NONE, 0.7], limits) && !none(&[-0.12, NONE], limits));
    // A value at a limit is within it.
    assert_eq!(shaded(&edges, &[-0.1, 0.5], limits).samples.map_class(), [Class::Within; 2]);
}
/// The mark says that a value is outside the limits, on every kind of map and whatever its band.
#[test]
fn outside_the_limits_has_a_mark_of_its_own() {
    let limits = [Some(-0.1), Some(0.25)];
    for edges in [&["-0.3", "0.3"][..], &["-0.3", "-0.2", "0.2", "0.3"]] {
        let values = [-0.1, 0.25, -0.12, 0.26, 0.4, NONE];
        let marked: Vec<_> = shaded(edges, &values, limits).samples.iter().map(|s| s.pattern).collect();
        let [plain, outside] = [Pattern::Plain, Pattern::Outside];
        assert_eq!(marked, [plain, plain, outside, outside, outside, Pattern::NoData]);
        // The colour stays that of the band, and without limits there is no such mark.
        let free = shaded(edges, &values, FREE).samples;
        assert!(shaded(edges, &values, limits).samples.iter().zip(&free).all(|(a, b)| a.colour == b.colour));
        assert!(free.iter().all(|s| s.pattern != Pattern::Outside));
    }
}

/// The lines leave enough of the band to read it, a small spot has some of them, and dark and light
/// lie side by side, so that a grey print shows them on every band.
#[test]
fn the_mark_of_outside_can_be_read() {
    let mark = fid_view_state::draw::outside_mark;
    let share = |want: Option<f32>| (0..144).filter(|i| mark(i % 12, i / 12) == want).count() as f64 / 144.;
    assert!(share(None) > 0.4, "{}", share(None));
    assert!(share(Some(0.)) > 0.25 && share(Some(1.)) > 0.15);
    for i in 0..144 {
        let spot: Vec<_> = (0..64).map(|k| mark(i % 12 + k % 8, i / 12 + k / 8)).collect();
        assert!([None, Some(0.), Some(1.)].iter().all(|t| spot.contains(t)), "{i}");
    }
}
trait Classes {
    fn map_class(self) -> Vec<Class>;
}
impl Classes for Vec<Shade> {
    fn map_class(self) -> Vec<Class> {
        self.into_iter().map(|s| s.class).collect()
    }
}

#[test]
fn an_edge_of_the_scale_is_not_beyond_it() {
    let ramp = shaded(&["0", "0.1"], &[0., 0.1, -1e-9, 0.1 + 1e-9, 0.05], FREE);
    let patterns: Vec<Pattern> = ramp.samples.iter().map(|s| s.pattern).collect();
    assert_eq!(patterns, [Pattern::Plain, Pattern::Plain, Pattern::Beyond, Pattern::Beyond, Pattern::Plain]);
    // The ends of the key count what is hatched.
    assert_eq!((ramp.key[0].count, ramp.key[6].count, ramp.key.len()), (Some(1), Some(1), 7));
    // A stepped map has a band for it, whose colour the kernel's bin gives; it is not beyond.
    let steps = shaded(&["-0.5", "-0.2", "0.2", "0.5"], &[-0.5, 0.5, -0.6, 0.6, NONE], FREE);
    assert_eq!(steps.samples[0].colour, steps.samples[2].colour);
    let classes = [Class::Within, Class::Within, Class::Beyond, Class::Beyond, Class::NoData];
    assert_eq!(steps.samples.clone().map_class(), classes);
    let counts: Vec<_> = steps.key.iter().map(|b| b.count.unwrap()).collect();
    assert_eq!((counts, steps.no_data), (vec![2, 0, 0, 1, 1], 1));
    assert!(steps.samples[..4].iter().all(|s| s.pattern == Pattern::Plain));
}

// ------------------------------------------------------------------ colours

type V3 = [f64; 3];
fn times(m: [V3; 3], v: V3) -> V3 {
    m.map(|row| (0..3).map(|k| row[k] * v[k]).sum())
}
fn decode(c: V3) -> V3 {
    c.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })
}
fn encode(c: V3) -> V3 {
    c.map(|c| if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1. / 2.4) - 0.055 })
}
fn srgb(c: [u8; 3]) -> V3 {
    c.map(|c| f64::from(c) / 255.)
}
/// Normal, protan, deutan and tritan vision: the matrices of Machado and others (2009) at full severity,
/// for linear light.
const VISIONS: [[V3; 3]; 4] = [
    [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]],
    [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]],
    [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]],
];
/// CIE L*a*b* (D65) of linear light as a kind of vision sees it.
fn lab(linear: V3, vision: [V3; 3]) -> V3 {
    let seen = times(vision, linear).map(|c| c.clamp(0., 1.));
    let xyz = times([[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]], seen);
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16. / 116. };
    let [x, y, z] = [f(xyz[0] / 0.95047), f(xyz[1]), f(xyz[2] / 1.08883)];
    [116. * y - 16., 500. * (x - y), 200. * (y - z)]
}
/// Every colour of every shipped palette, with three steps between those of a ramp.
fn palettes() -> Vec<V3> {
    let mut out = Vec::new();
    for name in ["pal.step.cvd", "pal.step.tol", "pal.cont.seq-a", "pal.cont.seq-cvd"] {
        for resolution in [Resolution::Native, Resolution::FiveStepCvd] {
            let all = Catalogue::shipped(resolution).unwrap();
            let colours = all.colours(&Palette { id: name.into(), version: 1 }).unwrap();
            let colours: Vec<V3> = colours
                .iter()
                .map(|hex| {
                    let [_, r, g, b] = u32::from_str_radix(&hex[1..], 16).unwrap().to_be_bytes();
                    srgb([r, g, b])
                })
                .collect();
            for pair in colours.windows(2).filter(|_| name.contains("cont")) {
                out.extend([0.25, 0.5, 0.75].map(|t| std::array::from_fn(|k| pair[0][k] * (1. - t) + pair[1][k] * t)));
            }
            out.extend(colours);
        }
    }
    out.into_iter().map(decode).collect()
}
fn far(v: [V3; 3], a: V3, b: V3) -> f64 {
    let (a, b) = (lab(a, v), lab(b, v));
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
}
/// The smallest difference (CIE 1976) between a colour and any palette in any vision.
fn gap(linear: V3, palettes: &[V3]) -> f64 {
    gap_in(&VISIONS, linear, palettes)
}
fn gap_in(visions: &[[V3; 3]], linear: V3, palettes: &[V3]) -> f64 {
    visions.iter().flat_map(|v| palettes.iter().map(move |p| far(*v, linear, *p))).fold(f64::INFINITY, f64::min)
}
/// The least difference that these tests accept. Adjacent bands of the shipped palettes differ by
/// about as much, and 2 to 3 is the least that a person sees.
const APART: f64 = 15.;

#[test]
fn no_palette_comes_near_the_colours_for_no_data_and_for_a_neighbour() {
    let palettes = palettes();
    let [a, b] = NO_DATA_COLOURS.map(srgb);
    // A picture that is scaled down shows the mean of the chequer, of the codes or of the light.
    let codes = decode(std::array::from_fn(|k| (a[k] + b[k]) / 2.));
    let (la, lb) = (decode(a), decode(b));
    let light = std::array::from_fn(|k| (la[k] + lb[k]) / 2.);
    for (name, colour) in [("codes", codes), ("light", light), ("point", decode(srgb(NO_DATA_POINT)))] {
        let gap = gap(colour, &palettes);
        println!("no data, {name}: {gap:.1}");
        assert!(gap >= APART, "{name}: {gap} {:?}", encode(colour));
    }
    // The chequer itself can be seen in every vision.
    let fields = VISIONS.map(|v| lab(lb, v)[0] - lab(la, v)[0]);
    assert!(fields.iter().all(|d| *d > 35.), "{fields:?}");
    // The light on a body takes 0.35 to 1 of its colour.
    for shade in (0..=13).map(|i| 0.35 + 0.05 * f64::from(i)) {
        let gap = gap(decode(srgb(NEIGHBOUR_COLOUR)).map(|c| c * shade), &palettes);
        assert!(gap >= APART, "neighbour in light {shade}: {gap}");
    }
    // What was rejected before stays rejected: magenta with light grey, and the violet.
    let mean = decode(std::array::from_fn(|k| (srgb([0xc0, 0, 0xc0])[k] + srgb([0xe7; 3])[k]) / 2.));
    assert!(gap(mean, &palettes) < APART && gap(decode(srgb([0xa0, 0x80, 0xa8])), &palettes) < APART);
}

/// Behind a map: apart from the marks of no data, from the outline, from the band around zero and
/// from a neighbour. Two palettes have colours nearer than the limit, above all in tritan vision, where
/// no light grey is further than 10.3 from all of them; the outline separates them.
#[test]
fn the_background_of_a_map_hides_nothing() {
    let back = decode(srgb(MAP_BACKGROUND));
    let least = |c: V3| VISIONS.iter().map(|v| far(*v, back, c)).fold(f64::INFINITY, f64::min);
    let [a, b] = NO_DATA_COLOURS.map(|c| decode(srgb(c)));
    let mean: V3 = std::array::from_fn(|k| (a[k] + b[k]) / 2.);
    let marks = [("mean", mean), ("point", decode(srgb(NO_DATA_POINT))), ("first", a), ("second", b)];
    let others =
        [("outline", [0.02; 3]), ("zero", decode(srgb([0xf5; 3]))), ("neighbour", decode(srgb(NEIGHBOUR_COLOUR)))];
    for (name, colour) in marks.into_iter().chain(others) {
        println!("background and {name}: {:.1}", least(colour));
        assert!(least(colour) >= APART, "{name}: {}", least(colour));
    }
    let (common, tritan) = (gap_in(&VISIONS[..3], back, &palettes()), gap_in(&VISIONS[3..], back, &palettes()));
    println!("background and the palettes: {common:.1}, in tritan vision {tritan:.1}");
    assert!(common >= 14.5 && tritan >= 8.4, "{common} {tritan}");
}

/// A triangle that stands for one corner of each kind, in every order of its corners.
#[test]
fn a_triangle_shows_the_worst_of_its_corners_in_any_order() {
    let edges = ["-0.5", "-0.2", "0.2", "0.5"];
    let values = [0.3, 0.9, NONE];
    let orders = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    for (limits, class) in [([Some(-0.25), Some(0.25)], Class::OutsideLimits), (FREE, Class::Beyond)] {
        let samples = shaded(&edges, &values, limits).samples;
        for order in orders {
            let shown = Shade::worst(order.map(|i| samples[i])).unwrap();
            assert_eq!((shown.class, shown.distance), (class, samples[1].distance));
        }
    }
    let samples = shaded(&edges, &[0.3, 0.45, NONE], [Some(-0.1), None]).samples;
    assert!(orders.iter().all(|o| Shade::worst(o.map(|i| samples[i])).unwrap().class == Class::NoData));
    // Equally far on both sides of nominal: the same colour whatever comes first.
    let samples = shaded(&edges, &[-0.3, 0.3], FREE).samples;
    assert_ne!(samples[0].colour, samples[1].colour);
    assert_eq!(Shade::worst([samples[0], samples[1]]), Shade::worst([samples[1], samples[0]]));
}

#[test]
fn limits_are_told_and_a_limit_that_is_no_number_is_refused() {
    assert!(!shaded(&["0", "0.1"], &[0.05], FREE).limits.are_known());
    let given = shaded(&["0", "0.1"], &[0.05], [None, Some(0.08)]).limits;
    assert!(given.are_known() && given.lower.is_none());
    for bad in [f64::NAN, f64::INFINITY] {
        let run = || shaded(&["0", "0.1"], &[0.05], [Some(bad), None]);
        assert!(std::panic::catch_unwind(run).is_err(), "{bad}");
    }
}

#[test]
fn the_renderer_has_the_same_second_colour() {
    let [_, second] = NO_DATA_COLOURS;
    for c in decode(srgb(second)) {
        assert!((c - f64::from(fid_view_state::draw::NO_DATA_SECOND)).abs() < 1e-6, "{c}");
    }
    let shader = include_str!("../../fid-render/shaders/surface.wgsl");
    assert!(shader.contains("vec3f(0.11697067)"));
}
