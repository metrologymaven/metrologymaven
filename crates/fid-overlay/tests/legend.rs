//! The drawn legend: its text is the committed edges and the kernel's counts, its colours are the
//! palette's, and what lands on the screen is exactly those colours.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_overlay::{
    cmap::spec::*,
    legend::{self, Error, Legend, Pen, Row},
};
use fid_render::{
    headless::{HeadlessError, Options, Renderer},
    scene::idtab::IdTable,
};
use fid_scan_cmp::{
    band::{surface_bin, Binned, ScalarField},
    DevStatus,
};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{cross, dot, sub, unit, Scene},
    state::default_view_state,
};
use std::collections::{BTreeMap, BTreeSet};

const FIVE: &str = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");
const FIELD: Digest = Digest::from_bytes([7; 32]);
const SAMPLES: Digest = Digest::from_bytes([5; 32]);

fn map(json: &str) -> (ColorMapSpec, Catalogue) {
    let shipped = || Catalogue::shipped(Resolution::FiveStepCvd).unwrap();
    let mut maps = Maps::new(Uuid::from_u128(23), BTreeSet::from(["dev1".into()]), shipped());
    maps.set_colormap_json("dev1", json.as_bytes()).unwrap();
    (maps.get("dev1").unwrap().clone(), shipped())
}
fn bins(spec: &ColorMapSpec, field: Digest) -> Binned {
    let values: Vec<f64> = [vec![-0.001; 2], vec![0.; 1234], vec![0.0003; 3], vec![0.; 5]].concat();
    let status: Vec<_> =
        (0..values.len()).map(|i| if i < 1239 { DevStatus::Valid } else { DevStatus::NoMatch }).collect();
    let field = ScalarField { digest: field, values: &values, status: &status, weights: None };
    surface_bin(field, &to_band_set(spec).unwrap(), None, &false.into()).unwrap()
}

#[test]
fn rows_are_the_committed_edges_and_the_kernel_counts() {
    let (spec, catalogue) = map(FIVE);
    let l = Legend::new(&spec, &catalogue, &bins(&spec, FIELD), FIELD, SAMPLES).unwrap();
    let row = |colour, lower: Option<&str>, upper: Option<&str>, count| Row {
        colour,
        lower: lower.map(Into::into),
        upper: upper.map(Into::into),
        count,
    };
    assert_eq!(
        l.rows,
        [
            row([0x87, 0x3d, 0x02], Some("+0.5"), None, 0),
            row([0xe1, 0x99, 0x56], Some("+0.2"), Some("+0.5"), 3),
            row([0xf5, 0xf5, 0xf5], Some("-0.2"), Some("+0.2"), 1234),
            row([0x67, 0xa3, 0xe0], Some("-0.5"), Some("-0.2"), 0),
            row([0x01, 0x46, 0x8c], None, Some("-0.5"), 2),
        ]
    );
    assert_eq!((l.unit.as_str(), l.no_data, l.palette.as_str()), ("mm", 5, "pal.step.cvd@1"));
    assert!(l.rows.iter().all(|r| r.colour != l.no_data_colour), "no value never looks like a band");
    // Exact in every decimal unit, whatever the notation of the edge.
    let (spec, catalogue) = map(&FIVE.replace("\"0.0005\"", "\"5.0e-4\"").replace("\"mm\"", "\"um\""));
    let l = Legend::new(&spec, &catalogue, &bins(&spec, FIELD), FIELD, SAMPLES).unwrap();
    assert_eq!(l.rows[0].lower.as_deref(), Some("+500"));
    let (spec, catalogue) = map(&FIVE.replace("\"mm\"", "\"in\""));
    assert_eq!(Legend::new(&spec, &catalogue, &bins(&spec, FIELD), FIELD, SAMPLES), Err(Error::Unit));
}

#[test]
fn a_result_of_another_field_or_map_is_refused() {
    let (spec, catalogue) = map(FIVE);
    let other = Digest::from_bytes([8; 32]);
    assert_eq!(Legend::new(&spec, &catalogue, &bins(&spec, other), FIELD, SAMPLES), Err(Error::Stale));
    let (wide, _) = map(&FIVE.replace("0.0005", "0.0009"));
    assert_eq!(Legend::new(&spec, &catalogue, &bins(&wide, FIELD), FIELD, SAMPLES), Err(Error::Stale));
}

#[test]
fn the_drawn_panel_shows_the_exact_colours_and_stays_inside_the_picture() {
    let mut gpu = match Renderer::new(true) {
        Ok(r) => r,
        Err(HeadlessError::NoAdapter) => {
            eprintln!("no software adapter: the pixels are NOT checked");
            return;
        }
        Err(e) => panic!("{e:?}"),
    };
    let (spec, catalogue) = map(FIVE);
    let l = Legend::new(&spec, &catalogue, &bins(&spec, FIELD), FIELD, SAMPLES).unwrap();
    let pen = Pen::new().unwrap();
    for size in [[1280u32, 720u32], [640, 360], [720, 1280]] {
        let mut view = default_view_state(size[0], size[1]);
        view.camera.eye_m = [0.3, -0.4, 0.2];
        view.camera.target_m = [0.; 3];
        view.camera.near_m = 0.05;
        let mesh = legend::draw(&l, &pen, &view, Uuid::from_u128(9), &mut IdTable::new()).unwrap();
        let frame = gpu.render(&Scene { meshes: vec![mesh], points: vec![] }, &view, size, Options::default()).unwrap();
        let mut seen: BTreeMap<[u8; 3], usize> = BTreeMap::new();
        for p in &frame.rgba {
            *seen.entry([p[0], p[1], p[2]]).or_default() += 1;
        }
        for colour in l.rows.iter().map(|r| r.colour).chain([l.no_data_colour]) {
            let count = seen.get(&colour).copied().unwrap_or_default();
            assert!(count > 100, "{colour:?} covers {count} pixels at {size:?}");
        }
        let drawn = |x: u32, y: u32| frame.ids[(y * size[0] + x) as usize][0] != 0;
        for x in 0..size[0] {
            assert!(!drawn(x, 0) && !drawn(x, size[1] - 1), "clipped at {size:?}");
        }
        let widest = (0..size[1]).flat_map(|y| (0..size[0]).filter(move |&x| drawn(x, y)).max()).max().unwrap();
        assert!(f64::from(widest) <= legend::reserved_px(&view), "{widest} at {size:?}");
        assert!((0..size[1]).all(|y| !drawn(0, y)));
    }
}

#[test]
fn text_that_a_font_lacks_is_an_error_not_a_gap() {
    let pen = Pen::new().unwrap();
    assert_eq!(pen.width("\u{4e2d}", 20., false), Err(Error::Font));
    let (plain, strong) = (pen.width("0.05", 20., false).unwrap(), pen.width("0.05", 20., true).unwrap());
    assert!(plain > 20. && strong > 20. && plain < 60.);
}

/// Notes widen nothing: a long one takes more lines. They are part of what the digest covers.
#[test]
fn notes_are_broken_into_lines_and_belong_to_the_content() {
    let (spec, catalogue) = map(FIVE);
    let mut l = Legend::new(&spec, &catalogue, &bins(&spec, FIELD), FIELD, SAMPLES).unwrap();
    let plain = l.digest().unwrap();
    l.notes = vec!["rough alignment".into(), "alignment that a warning with a very long name is about".into()];
    assert_ne!(l.digest().unwrap(), plain);
    let pen = Pen::new().unwrap();
    let mut view = default_view_state(640, 360);
    view.camera.eye_m = [0.3, -0.4, 0.2];
    view.camera.target_m = [0.; 3];
    let size = legend::text_px(&view);
    let room = legend::reserved_px(&view);
    let entity = Uuid::from_u128(9);
    let full = legend::draw(&l, &pen, &view, entity, &mut IdTable::new()).unwrap();
    let short = legend::draw_notes(&l.notes, &pen, &view, entity, &mut IdTable::new()).unwrap();
    assert!(pen.width(&l.notes[1], size, true).unwrap() > room, "one line would not fit");
    // The picture plane from left to right: no corner lies beyond the room that is kept free.
    let c = &view.camera;
    let toward = sub(c.target_m, c.eye_m);
    let right = unit(cross(toward, c.up));
    let across = |m: &fid_view_state::draw::Mesh| {
        let at = m.vertices.iter().map(|v| {
            let d = sub(v.position, c.eye_m);
            dot(d, right) / dot(d, unit(toward))
        });
        at.fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)))
    };
    let l2 = Legend { notes: vec![], ..l.clone() };
    let without = across(&legend::draw(&l2, &pen, &view, entity, &mut IdTable::new()).unwrap());
    for mesh in [&full, &short] {
        let (a, b) = across(mesh);
        assert!((a - without.0).abs() < 1e-9 && (b - without.1).abs() < 1e-9, "{a} {b} {without:?}");
    }
}

#[test]
fn the_content_digest_covers_all_that_is_shown() {
    type Sample = ([f64; 3], f64, DevStatus);
    let of = |all: &[Sample], triangles: &[[u64; 3]]| {
        legend::samples(all.iter().map(|s| Ok::<_, ()>(*s)), triangles.iter().copied()).unwrap()
    };
    let all: Vec<Sample> = (0..5000).map(|i| ([f64::from(i), 0., 1.], 0.001, DevStatus::Valid)).collect();
    let plain = of(&all, &[[0, 1, 2], [0, 2, 3]]);
    assert_eq!(of(&all, &[[0, 1, 2], [0, 2, 3]]), plain);
    let mut seen =
        vec![plain, of(&all, &[]), of(&all, &[[0, 1, 3], [1, 2, 3]]), of(&all[1..], &[[0, 1, 2], [0, 2, 3]])];
    let changes: [fn(&mut Sample); 3] = [|s| s.0[1] = 1e-9, |s| s.1 = 0.002, |s| s.2 = DevStatus::NoMatch];
    for change in changes {
        let mut other = all.clone();
        change(&mut other[4999]);
        seen.push(of(&other, &[[0, 1, 2], [0, 2, 3]]));
    }
    assert_eq!(seen.iter().collect::<BTreeSet<_>>().len(), seen.len());
}
