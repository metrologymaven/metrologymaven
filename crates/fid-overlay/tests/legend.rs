//! The drawn legend: its text is the committed edges and the kernel's counts, its colours are the
//! palette's, and what lands on the screen is exactly those colours.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::CValue;
use fid_overlay::{
    cmap::{
        shade::{shade_field, Limits, NO_DATA_COLOURS},
        spec::*,
    },
    legend::{self, fact_lines, Error, Facts, Layout, Legend, NotePanel, Pen, Row},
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
const VALUES: [(f64, usize); 4] = [(-0.001, 2), (0., 1234), (0.0003, 3), (0., 5)];
fn values() -> Vec<f64> {
    VALUES.iter().flat_map(|(v, n)| vec![*v; *n]).collect()
}
/// The legend of the values above on a surface, with the bins of `of`.
fn legend_of(json: &str, of: &str, field: Digest) -> std::result::Result<Legend, Error> {
    let ((spec, catalogue), (binned, _)) = (map(json), map(of));
    let shading = shade_field(&binned, &catalogue, &bins(&binned, FIELD), &values(), Limits::default()).unwrap();
    Legend::new(&spec, &bins(&binned, field), &shading, FIELD, SAMPLES, true)
}
fn bins(spec: &ColorMapSpec, field: Digest) -> Binned {
    let values = values();
    let status: Vec<_> =
        (0..values.len()).map(|i| if i < 1239 { DevStatus::Valid } else { DevStatus::NoMatch }).collect();
    let field = ScalarField { digest: field, values: &values, status: &status, weights: None };
    surface_bin(field, &to_band_set(spec).unwrap(), None, &false.into()).unwrap()
}

#[test]
fn rows_are_the_committed_edges_and_the_kernel_counts() {
    let l = legend_of(FIVE, FIVE, FIELD).unwrap();
    let row = |colour, lower: Option<&str>, upper: Option<&str>, count| Row {
        colour,
        lower: lower.map(Into::into),
        upper: upper.map(Into::into),
        count,
        metal: false,
        below: false,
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
    assert_eq!((l.unit.symbol(), l.no_data, l.palette.as_str()), ("mm", 5, "pal.step.cvd@1"));
    // The IDs are not drawn; the manifest of a picture has them from here.
    let CValue::Obj(object) = l.to_value() else { panic!() };
    assert_eq!(object["palette"], CValue::Str("pal.step.cvd@1".into()));
    assert_eq!(object["formatter"], CValue::Str("fmt.length@1".into()));
    // Exact in every decimal unit, whatever the notation of the edge.
    let um = FIVE.replace("\"0.0005\"", "\"5.0e-4\"").replace("\"mm\"", "\"um\"");
    assert_eq!(legend_of(&um, &um, FIELD).unwrap().rows[0].lower.as_deref(), Some("+500"));
    let inch = FIVE.replace("\"mm\"", "\"in\"");
    // 0.5 mm and 0.2 mm are no short number of inches: rounded to a millionth, as the kernel does.
    let l = legend_of(&inch, &inch, FIELD).unwrap();
    assert_eq!((l.unit.symbol(), l.rows[1].lower.as_deref()), ("in", Some("+0.007874")));
    assert_eq!(l.rows[1].upper.as_deref(), Some("+0.019685"));
    let CValue::Obj(told) = l.to_value() else { panic!() };
    assert_eq!((told.get("edges_rounded"), object.get("edges_rounded")), (Some(&CValue::Bool(true)), None));
    let exact = ["-0.0005", "-0.0002", "0.0002", "0.0005"].map(|e| CValue::Str(e.into())).to_vec();
    assert_eq!((told.get("exact_edges_m"), object.get("exact_edges_m")), (Some(&CValue::Arr(exact)), None));
    // Edges that were typed in inches are exact.
    let typed = inch.replace("0.0005\"", "0.000508\"").replace("0.0002\"", "0.000127\"");
    let l = legend_of(&typed, &typed, FIELD).unwrap();
    assert_eq!((l.rows[1].lower.as_deref(), l.rows[1].upper.as_deref()), (Some("+0.005"), Some("+0.02")));
    assert_eq!(l.exact_edges_m, None);
    // An edge that would be written as zero, and two that would be written alike.
    for (from, to) in [("0.0002\"", "0.00000001\""), ("0.0002\"", "0.000499999\"")] {
        let near = inch.replace(from, to);
        assert_eq!(legend_of(&near, &near, FIELD), Err(Error::Unit), "{near}");
    }
}

#[test]
fn a_result_of_another_field_or_map_is_refused() {
    assert_eq!(legend_of(FIVE, FIVE, Digest::from_bytes([8; 32])), Err(Error::Stale));
    assert_eq!(legend_of(&FIVE.replace("0.0005", "0.0009"), FIVE, FIELD), Err(Error::Stale));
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
    let l = legend_of(FIVE, FIVE, FIELD).unwrap();
    let pen = Pen::new().unwrap();
    for size in [[1280u32, 720u32], [640, 360], [720, 1280]] {
        let mut view = default_view_state(size[0], size[1]);
        view.camera.eye_m = [0.3, -0.4, 0.2];
        view.camera.target_m = [0.; 3];
        view.camera.near_m = 0.05;
        let mesh =
            Layout::new(&l, &pen, &view).unwrap().draw(&pen, &view, Uuid::from_u128(9), &mut IdTable::new()).unwrap();
        let frame =
            gpu.render(&Scene { meshes: vec![mesh], ..Scene::default() }, &view, size, Options::default()).unwrap();
        let mut seen: BTreeMap<[u8; 3], usize> = BTreeMap::new();
        for p in &frame.rgba {
            *seen.entry([p[0], p[1], p[2]]).or_default() += 1;
        }
        for colour in l.rows.iter().map(|r| r.colour).chain(NO_DATA_COLOURS) {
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
    let mut l = legend_of(FIVE, FIVE, FIELD).unwrap();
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
    let full = Layout::new(&l, &pen, &view).unwrap().draw(&pen, &view, entity, &mut IdTable::new()).unwrap();
    let short = {
        let facts = l.facts.lines(l.unit).unwrap();
        let panel = NotePanel::new(&l.notes, &facts, &pen, &view).unwrap();
        panel.draw(&pen, &view, entity, &mut IdTable::new()).unwrap()
    };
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
    let without =
        across(&Layout::new(&l2, &pen, &view).unwrap().draw(&pen, &view, entity, &mut IdTable::new()).unwrap());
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

/// Points can hide each other in a picture and a triangle has one colour, so the counts are said.
#[test]
fn the_facts_say_what_a_picture_can_hide() {
    let l = legend_of(FIVE, FIVE, FIELD).unwrap();
    assert_eq!(
        l.facts.lines(l.unit).unwrap(),
        [
            "No tolerance given",
            "2 of 1 239 compared beyond the scale",
            "Largest deviation -1.0000 mm",
            "A triangle shows its worst corner",
        ]
    );
    let (spec, catalogue) = map(FIVE);
    let known = Limits { lower: Some(-0.0002), upper: Some(0.0002) };
    let shading = shade_field(&spec, &catalogue, &bins(&spec, FIELD), &values(), known).unwrap();
    let facts = Facts::of(&shading.samples, known, false);
    let lines = facts.lines(spec.input().display_unit).unwrap();
    assert_eq!(lines, ["Beyond the limits: 5 of 1 239 compared, no decision", "Largest deviation -1.0000 mm"]);
    let none = Facts::of(&[], Limits::default(), false).lines(spec.input().display_unit).unwrap();
    assert_eq!(none, ["No tolerance given", "0 of 0 points beyond the scale", "No point has a value"]);
    // Without a legend the points without data are counted here, and several elements have their names.
    let (mm, m) = (spec.input().display_unit, fid_geo_frame::LengthUnit::M);
    let one = (String::from("0190a3b2"), l.facts.clone(), mm);
    let two = (String::from("0190a3b3"), Facts { surface: false, largest: Some(0.00004), ..l.facts.clone() }, m);
    assert_eq!(fact_lines(std::slice::from_ref(&one)).unwrap()[2], "5 of 1 244 points without a value");
    assert_eq!(
        fact_lines(&[one, two]).unwrap(),
        [
            "No tolerance given",
            "0190a3b2:",
            "2 of 1 239 compared beyond the scale",
            "5 of 1 244 points without a value",
            "Largest deviation -1.0000 mm",
            "0190a3b3:",
            "2 of 1 239 compared beyond the scale",
            "5 of 1 244 points without a value",
            "Largest deviation +0.0000400 m",
            "A triangle shows its worst corner",
        ]
    );
}

fn screen(width: u32, height: u32) -> fid_view_state::state::ViewState {
    let mut view = default_view_state(width, height);
    view.camera.eye_m = [0.3, -0.4, 0.2];
    view.camera.target_m = [0.; 3];
    view
}

/// Whatever the picture says is there in full: it becomes smaller, and when that would be too small to
/// read the picture is refused.
#[test]
fn text_is_never_cut_nor_too_small() {
    let pen = Pen::new().unwrap();
    let mut l = legend_of(FIVE, FIVE, FIELD).unwrap();
    assert!(Layout::new(&l, &pen, &screen(320, 240)).is_ok());
    assert!(matches!(Layout::new(&l, &pen, &screen(240, 180)), Err(Error::Room)));
    let many: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
    let inside = |view: &fid_view_state::state::ViewState, mesh: &fid_view_state::draw::Mesh| {
        let c = &view.camera;
        let toward = unit(sub(c.target_m, c.eye_m));
        let up = unit(cross(unit(cross(toward, c.up)), toward));
        let fid_view_state::state::Projection::Perspective { fov_y_rad } = c.projection else { panic!() };
        let edge = (fov_y_rad / 2.).tan();
        let high = |v: &fid_view_state::draw::Vertex| {
            let d = sub(v.position, c.eye_m);
            dot(d, up) / dot(d, toward)
        };
        assert!(mesh.vertices.iter().all(|v| high(v).abs() <= edge), "cut at {:?}", view.viewport);
    };
    for (w, h) in [(1920, 1080), (960, 540), (1080, 1920)] {
        let view = screen(w, h);
        let notes = NotePanel::new(&many[..20], &many[20..28], &pen, &view).unwrap();
        inside(&view, &notes.draw(&pen, &view, Uuid::from_u128(9), &mut IdTable::new()).unwrap());
        l.notes = many[..4].to_vec();
        let legend = Layout::new(&l, &pen, &view).unwrap();
        inside(&view, &legend.draw(&pen, &view, Uuid::from_u128(9), &mut IdTable::new()).unwrap());
    }
    assert!(matches!(NotePanel::new(&many, &many, &pen, &screen(640, 360)), Err(Error::Room)));
    // Small text is rendered larger and averaged down.
    assert_eq!([7., 10., 19., 20., 40.].map(legend::supersample), [3, 2, 2, 1, 1]);
}

/// Edges with many digits are written smaller instead of over the counts.
#[test]
fn a_long_band_does_not_run_into_its_count() {
    let long = FIVE.replace("0.0005", "0.000333333").replace("0.0002", "0.0000666667");
    let (pen, view) = (Pen::new().unwrap(), screen(1280, 720));
    let (short, l) = (legend_of(FIVE, FIVE, FIELD).unwrap(), legend_of(&long, &long, FIELD).unwrap());
    assert_eq!(l.rows[1].lower.as_deref(), Some("+0.0666667"));
    let px = |l: &Legend| Layout::new(l, &pen, &view).unwrap().band_px();
    assert_eq!(px(&short), legend::text_px(&view));
    let both = pen.width("+0.0666667 to +0.333333", px(&l), false).unwrap() + pen.width("0", px(&l), false).unwrap();
    let room = legend::text_px(&view) * (16.5 - 1.8 - 2.4);
    assert!(px(&l) < px(&short) && both < room, "{both} of {room}");
}

/// A map in inches has a legend like any other. The edges are read as they were typed, though a metre is not
/// a decimal number of inches.
#[test]
fn a_legend_in_inches() {
    // 0.001 and 0.005 inch on both sides.
    let inches = FIVE
        .replace("\"mm\"", "\"in\"")
        .replace("\"-0.0005\"", "\"-0.000127\"")
        .replace("\"-0.0002\"", "\"-0.0000254\"")
        .replace("\"0.0002\"", "\"0.0000254\"")
        .replace("\"0.0005\"", "\"0.000127\"");
    let l = legend_of(&inches, &inches, FIELD).unwrap();
    let edges: Vec<_> = l.rows.iter().map(|r| (r.lower.as_deref(), r.upper.as_deref())).collect();
    let want = [
        (Some("+0.005"), None),
        (Some("+0.001"), Some("+0.005")),
        (Some("-0.001"), Some("+0.001")),
        (Some("-0.005"), Some("-0.001")),
        (None, Some("-0.005")),
    ];
    assert_eq!(edges, want);
    assert_eq!(l.unit.symbol(), "in");
}

/// The three reasons apart, each with its number and the first with the search distance as it was given.
#[test]
fn what_was_not_judged_is_said_by_its_reason() {
    use fid_overlay::legend::Unjudged;
    let mm = fid_geo_frame::LengthUnit::Mm;
    let all =
        Unjudged { far: 1234, farthest_m: Some(0.004), least_m: 0.004, radius_m: 0.0001, unmatched: 1, no_answer: 0 };
    let far = "1 234 points not judged: no surface within 0.1 mm";
    assert_eq!(all.notes(mm).unwrap(), [far, "1 point not judged: no match found there"]);
    assert_eq!(all.count(), 1235);
    let lost = Unjudged { far: 0, unmatched: 0, no_answer: 3, ..all };
    assert_eq!(
        (lost.notes(mm).unwrap(), lost.count()),
        (vec!["3 points not judged: deviation not found".to_owned()], 3)
    );
    let ten = Unjudged { unmatched: 0, radius_m: 0.01, ..all };
    assert_eq!(ten.notes(mm).unwrap(), ["1 234 points not judged: no surface within 10 mm"]);
    assert!(Unjudged { far: 0, unmatched: 0, ..all }.notes(mm).unwrap().is_empty());
}
