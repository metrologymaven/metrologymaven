//! `VIZ.OVERLAY.LABEL.DRAW`: what labels say, how large they are, and that they are all there in a picture.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_geo_frame::LengthUnit;
use fid_num::{
    fmt::{format, FormatSpec, FormatterId, Limits, Precision, Unit},
    kdec::Decimal,
};
use fid_overlay::{
    label::{
        draw::{
            measure, project, resolve, Content, Limited, Placed, Quantity, Reading, Source, Tolerance, Uncertainty,
            Values,
        },
        layout::Rect,
        model::{Field, Template},
    },
    legend::{Error, Pen},
    status::{status_glyph, DisplayState, Evidence, Interpretation, Provenance, Theme},
};
use fid_render::{
    headless::{HeadlessError, Options, Renderer},
    scene::idtab::IdTable,
};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::Scene,
    state::{default_view_state, ViewState},
};

fn quantity(metres: f64, from: Provenance) -> Option<Quantity> {
    Some(Quantity { metres, from })
}
fn tenth() -> Limits {
    Limits { lower: Some(Decimal::parse("-0.0001").unwrap()), upper: Some(Decimal::parse("0.0001").unwrap()) }
}
fn values(deviation: f64) -> Values {
    Values {
        nominal: quantity(0.012, Provenance::Entered),
        actual: quantity(0.012 + deviation, Provenance::Measured),
        deviation: quantity(deviation, Provenance::Computed),
        tolerance: Some(Tolerance { limits: tenth(), of: Limited::Deviation, from: Provenance::Entered }),
        uncertainty: Some(Uncertainty {
            value: Quantity { metres: 0.000002, from: Provenance::Computed },
            k: Some("2".into()),
        }),
    }
}
/// Point `i` of twenty on the rim and the face of a disc of 100 mm.
fn source(i: u32) -> Source {
    let a = f64::from(i) * 0.7;
    let r = if i % 2 == 0 { 0.05 } else { 0.025 };
    let states = DisplayState::ALL;
    Source {
        id: Uuid::from_u128(u128::from(i) + 1),
        digest: Digest::from_bytes([i as u8; 32]),
        name: Some(format!("cp-{i:02}")),
        anchor_m: [r * a.cos(), r * a.sin(), 0.],
        reading: Reading::Values(values((f64::from(i) - 9.5) * 1.7e-5)),
        state: states.get(i as usize % 7).copied(),
        evidence: Evidence::default(),
        interpretation: None,
        note: None,
    }
}
fn template() -> Template {
    Template::new(vec![Field::Name, Field::Deviation, Field::Status]).unwrap()
}
fn view(size: [u32; 2]) -> ViewState {
    let mut view = default_view_state(size[0], size[1]);
    view.camera.eye_m = [0.12, -0.2, 0.25];
    view.camera.target_m = [0.; 3];
    view.camera.up = [0., 0., 1.];
    view.camera.near_m = 0.05;
    view.camera.far_m = 1.;
    view
}
fn say(s: &Source, fields: &[Field]) -> Content {
    resolve(s, &Template::new(fields.to_vec()).unwrap(), LengthUnit::Mm, &Pen::new().unwrap()).unwrap()
}
fn contents() -> Vec<Content> {
    (0..20).map(|i| say(&source(i), template().fields())).collect()
}

/// AC-1: each number is the string of the kernel for the stored f64, and has its own provenance.
#[test]
fn every_number_is_the_string_of_the_kernel() {
    let pen = Pen::new().unwrap();
    let all = Template::new(Field::ALL.to_vec()).unwrap();
    for i in 0..2000u32 {
        let v = (f64::from(i.wrapping_mul(2654435761)) / f64::from(u32::MAX) - 0.5) * 0.01;
        let s = Source { reading: Reading::Values(values(v)), ..source(i % 20) };
        let c = resolve(&s, &all, LengthUnit::Mm, &pen).unwrap();
        let kernel = |x: f64, limits: Option<Limits>| {
            let precision = Precision::Decimals(4);
            format(x, &FormatSpec { formatter: FormatterId::LENGTH_V1, unit: Unit::Mm, precision, limits })
                .unwrap()
                .value
        };
        let of = |f: Field| c.lines.iter().find(|l| l.field == f).unwrap();
        for (field, want, from) in [
            (Field::Nominal, kernel(0.012, None), Provenance::Entered),
            (Field::Actual, kernel(0.012 + v, None), Provenance::Measured),
            (Field::Deviation, kernel(v, Some(tenth())), Provenance::Computed),
            (Field::Uncertainty, kernel(0.000002, None), Provenance::Computed),
        ] {
            let line = of(field);
            assert_eq!((line.provenance, line.unit), (Some(from), Some("mm")));
            assert_eq!((&line.numbers[0].text, line.numbers.len()), (&want, 1));
            assert_eq!(line.numbers[0].formatter, Some(FormatterId::LENGTH_V1));
        }
        // The limits as they were given, with their own provenance.
        let limits = of(Field::Tolerance);
        assert_eq!(
            limits.numbers.iter().map(|n| (n.text.as_str(), n.plus)).collect::<Vec<_>>(),
            [("-0.1", false), ("0.1", true)]
        );
        assert_eq!(limits.provenance, Some(Provenance::Entered));
        assert_eq!(of(Field::Uncertainty).words, "Uncertainty (k = 2)");
        // A plus is written exactly when the number shown is above zero.
        let shown = &of(Field::Deviation).numbers[0];
        let positive = !shown.text.starts_with('-') && shown.text.chars().any(|c| ('1'..='9').contains(&c));
        assert_eq!(shown.plus, positive, "{shown:?}");
        assert_eq!((c.state, c.source_digest), (s.state, s.digest));
    }
}

/// Limits in inches are rounded by the kernel, and the record says so; in millimetres they are as given.
#[test]
fn rounded_limits_name_the_formatter() {
    let template = Template::new(vec![Field::Tolerance]).unwrap();
    for (unit, texts, by) in [
        (LengthUnit::In, ["-0.003937", "0.003937"], Some(FormatterId::LENGTH_V1)),
        (LengthUnit::Mm, ["-0.1", "0.1"], None),
    ] {
        let c = resolve(&source(0), &template, unit, &Pen::new().unwrap()).unwrap();
        let numbers = &c.lines[0].numbers;
        assert_eq!(numbers.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), texts);
        assert!(numbers.iter().all(|n| n.formatter == by), "{numbers:?}");
    }
}

/// A value just beyond its limit does not read as the limit, and a size has no plus.
#[test]
fn a_value_beyond_its_limit_is_seen_to_be_beyond() {
    let mut v = values(0.00010004);
    let s = Source { reading: Reading::Values(v.clone()), state: Some(DisplayState::Nonconforms), ..source(1) };
    assert_eq!(say(&s, &[Field::Deviation]).lines[0].numbers[0].text, "0.10004");
    let limit = |s: &str| Some(Decimal::parse(s).unwrap());
    let size = Limits { lower: limit("0.01195"), upper: limit("0.0121") };
    v.tolerance = Some(Tolerance { limits: size, of: Limited::Actual, from: Provenance::Entered });
    let c = say(&Source { reading: Reading::Values(v.clone()), ..s.clone() }, &[Field::Actual, Field::Tolerance]);
    assert_eq!(c.lines[0].numbers[0].text, "12.10004");
    assert!(c.lines[1].numbers.iter().all(|n| !n.plus), "{c:?}");
    assert_eq!(c.lines[1].numbers.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["11.95", "12.1"]);
    v.tolerance = Some(Tolerance {
        limits: Limits { lower: size.upper, upper: size.lower },
        of: Limited::Actual,
        from: Provenance::Entered,
    });
    let c = say(&Source { reading: Reading::Values(v), ..s }, &[Field::Tolerance]);
    assert_eq!((c.lines[0].words.as_str(), c.lines[0].numbers.len()), ("Limits: lower is above upper", 0));
}

/// AC-4, and whatever else a label was asked for and does not have.
#[test]
fn what_is_missing_is_said() {
    for (reading, words) in [(Reading::NoMatch, "No value"), (Reading::Missing, "Source missing")] {
        let s = Source { reading, state: Some(DisplayState::Conforms), ..source(3) };
        for fields in [vec![Field::Name], vec![Field::Deviation], Field::ALL.to_vec()] {
            let c = say(&s, &fields);
            assert_eq!(c.lines.iter().filter(|l| l.words == words).count(), 1, "{c:?}");
            assert!(c.lines.iter().all(|l| l.numbers.is_empty() && l.provenance.is_none()));
            assert_eq!(c.state, None, "nothing can have been decided");
        }
    }
    let s = Source { reading: Reading::Values(Values::default()), state: None, ..source(3) };
    let said: Vec<_> = say(&s, &Field::ALL[1..]).lines.into_iter().map(|l| l.words).collect();
    let none =
        ["Nominal: no value", "Actual: no value", "Deviation: no value", "Limits: none given", "Uncertainty: no value"];
    assert_eq!(said, none);
    let v = Values { deviation: quantity(f64::NAN, Provenance::Computed), ..Values::default() };
    assert_eq!(
        say(&Source { reading: Reading::Values(v), ..s }, &[Field::Deviation]).lines[0].words,
        "deviation: not a number"
    );
}

/// REQ-VIZ.OVERLAY.LABEL.DRAW-002 and STATUS-006, -007: a decision and what it rests on are always said.
#[test]
fn a_decision_and_its_doubts_cannot_be_left_out() {
    let mut s = Source { state: Some(DisplayState::Nonconforms), ..source(1) };
    assert_eq!(say(&s, &[Field::Name]).state, Some(DisplayState::Nonconforms));
    s.evidence.declared_input = true;
    s.interpretation = Some(Interpretation::Provisional);
    let pen = Pen::new().unwrap();
    assert_eq!(resolve(&s, &template(), LengthUnit::Mm, &pen), Err(Error::Claimed), "the actual is badged as measured");
    let Reading::Values(v) = &mut s.reading else { panic!() };
    v.actual = None;
    assert_eq!(say(&s, &[Field::Deviation]).remarks, ["declared input", "interpretation: provisional"]);
}

/// A name in letters that the fonts lack does not stop the label or any other, and stays distinguishable.
#[test]
fn any_name_can_be_drawn() {
    let pen = Pen::new().unwrap();
    let long = "a".repeat(200);
    for name in ["\u{6e2c}\u{5b9a}\u{70b9}", "a\u{202e}b", "tab\there", "", long.as_str(), "\u{1f600}"] {
        let c = say(&Source { name: Some(name.into()), ..source(4) }, &[Field::Name, Field::Deviation]);
        let shown = &c.lines[0].words;
        assert!(shown == name || shown.ends_with(" [00000005]"), "{shown}");
        assert!(measure(&c, &pen, 20.).unwrap()[0] < 700., "{shown}");
    }
}

/// AC-3: these numbers are the same on every machine, because they come from the tables of the fonts.
#[test]
fn a_box_has_the_same_size_everywhere() {
    let pen = Pen::new().unwrap();
    let c = &contents()[1];
    let [w, h] = measure(c, &pen, 20.).unwrap();
    assert_eq!([w, h].map(|v| (v * 1e6).round() as i64), MEASURED);
    let [w2, h2] = measure(c, &pen, 40.).unwrap();
    assert!((w2 - 2. * w).abs() < 1e-9 && (h2 - 2. * h).abs() < 1e-9);
}
const MEASURED: [i64; 2] = [216_200_000, 97_000_000];

/// AC-5 without a stored picture: every box that was placed is there, dark, with its text and the colour of
/// its state, no two overlap, none lies on the legend, and its line reaches the point.
#[test]
fn twenty_labels_are_all_in_the_picture() {
    let mut gpu = match Renderer::new(true) {
        Ok(gpu) => gpu,
        Err(HeadlessError::NoAdapter) => {
            println!("no Vulkan adapter: nothing drawn");
            return;
        }
        Err(e) => panic!("{e:?}"),
    };
    let pen = Pen::new().unwrap();
    for size in [[1920u32, 1080u32], [1600, 900]] {
        let view = view(size);
        let text = f64::from(size[1]) / 60.;
        let legend = Rect { x: 30., y: 30., w: f64::from(size[0]) * 0.22, h: f64::from(size[1]) - 60. };
        let rim: Vec<_> = (0..360)
            .map(|i| f64::from(i).to_radians())
            .map(|a| project(&view, [0.05 * a.cos(), 0.05 * a.sin(), 0.]).unwrap())
            .collect();
        let ends = |k: usize| rim.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[k]), b.max(p[k])));
        let ((left, right), (top, bottom)) = (ends(0), ends(1));
        let part = Rect { x: left, y: top, w: right - left, h: bottom - top };
        let placed = Placed::new(contents(), &|_| None, &pen, &view, text, vec![legend], Some(part)).unwrap();
        assert_eq!(placed.hidden().count(), 0);
        let mesh = placed.draw(&pen, &view, Uuid::from_u128(99), &mut IdTable::new()).unwrap();
        let frame =
            gpu.render(&Scene { meshes: vec![mesh], ..Scene::default() }, &view, size, Options::default()).unwrap();
        let at = |x: f64, y: f64| -> [u8; 3] {
            let i = y as usize * size[0] as usize + x as usize;
            [frame.rgba[i][0], frame.rgba[i][1], frame.rgba[i][2]]
        };
        if let Ok(to) = std::env::var("LABELS_PNG") {
            std::fs::write(format!("{to}-{}.rgba", size[0]), frame.rgba.iter().flatten().copied().collect::<Vec<u8>>())
                .unwrap();
        }
        let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|k| a[k].abs_diff(b[k]) < 6);
        let panel = [0x20, 0x28, 0x31];
        let shown: Vec<_> = placed.shown().collect();
        assert!(shown.iter().all(|(_, r)| !r.overlaps(&part)), "at {size:?}");
        // The mark of a point behind something is open: what is under it can be seen.
        let far: Vec<_> = contents().into_iter().take(1).map(|c| Content { behind: true, ..c }).collect();
        let far = Placed::new(far, &|_| None, &pen, &view, text, vec![legend], Some(part)).unwrap();
        let mesh = far.draw(&pen, &view, Uuid::from_u128(99), &mut IdTable::new()).unwrap();
        let open =
            gpu.render(&Scene { meshes: vec![mesh], ..Scene::default() }, &view, size, Options::default()).unwrap();
        let [x, y] = project(&view, contents()[0].anchor_m).unwrap();
        let pixel = |x: f64| open.ids[y as usize * size[0] as usize + x as usize][0];
        assert!(pixel(x) == 0 && pixel(x - text * 0.42) != 0, "a frame around nothing");
        for (c, r) in &shown {
            for (x, y) in [(r.x + 3., r.y + 3.), (r.x + r.w - 3., r.y + 3.), (r.x + 3., r.y + r.h - 3.)] {
                assert!(near(at(x, y), panel), "corner of {:?} at {size:?}: {:?}", c.lines, at(x, y));
            }
            let mut light = 0;
            let mut coloured = 0;
            let state = c.state.map(|s| status_glyph(s, Theme::Dark).color);
            for y in r.y as usize..(r.y + r.h) as usize {
                for x in r.x as usize..(r.x + r.w) as usize {
                    let p = at(x as f64, y as f64);
                    light += usize::from(p[0] > 200);
                    coloured += usize::from(state.is_some_and(|s| near(p, s)));
                }
            }
            assert!(light > 100, "text of {:?}", c.lines);
            assert!(state.is_none() || coloured > 10, "{:?}: {coloured}", c.state);
            let [x, y] = project(&view, c.anchor_m).unwrap();
            let covered =
                shown.iter().any(|(o, b)| o.id != c.id && b.grown(4.).overlaps(&Rect { x, y, w: 0.1, h: 0.1 }));
            assert!(covered || near(at(x, y), panel), "the point of {:?} is marked", c.lines);
            assert!(!r.overlaps(&legend));
        }
    }
}

/// AC-5: twenty labels against a stored picture. A second renderer, on the processor, makes the stored one again pixel by
/// pixel. The graphics card may put an edge of a letter one pixel beside it, because it rounds corners, but every pixel
/// has the colour that the stored picture has there or right beside. To make the picture anew after a change that is
/// meant: `FID_REGEN_LABELS="why" cargo test -p fid-overlay --test label_draw`.
#[test]
fn twenty_labels_are_drawn_as_in_the_stored_picture() {
    use fid_render_oracle::{gate, raster};
    let registry =
        "[[path]]\nid = \"part20\"\nfixture = \"part20\"\nmodule = \"labels\"\nmode = \"shaded\"\nsize = [1600, 900]\n\
                    tol_rgba = [2, 2, 2, 0]\nexclude = []\n";
    let entry = gate::registry(registry, "module = []").unwrap().remove(0);
    let pen = Pen::new().unwrap();
    let view = view(entry.size);
    let ends = [[-0.05, 0.], [0.05, 0.], [0., -0.05], [0., 0.05]].map(|[x, y]| project(&view, [x, y, 0.]).unwrap());
    let edge = |k: usize, pick: fn(f64, f64) -> f64| ends.iter().map(|p| p[k]).reduce(pick).unwrap();
    let (x, y) = (edge(0, f64::min), edge(1, f64::min));
    let part = Rect { x, y, w: edge(0, f64::max) - x, h: edge(1, f64::max) - y };
    let placed = Placed::new(contents(), &|_| None, &pen, &view, 18., vec![], Some(part)).unwrap();
    assert_eq!(placed.hidden().count(), 0);
    let mesh = placed.draw(&pen, &view, Uuid::from_u128(99), &mut IdTable::new()).unwrap();
    let scene = Scene { meshes: vec![mesh], points: vec![], lines: vec![] };
    let stored = raster::render(&scene, &view, entry.size, raster::Path::Mesh).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/labels/goldens");
    if let Ok(why) = std::env::var("FID_REGEN_LABELS") {
        gate::regen(&root, &entry, &stored, &why).unwrap();
    }
    gate::verify(&root, &entry, &stored).unwrap();
    let mut gpu = match Renderer::new(true) {
        Ok(gpu) => gpu,
        Err(HeadlessError::NoAdapter) => return gate::unchecked("the stored picture of twenty labels").unwrap(),
        Err(e) => panic!("{e:?}"),
    };
    let drawn = gpu.render(&scene, &view, entry.size, Options::default()).unwrap();
    let [w, h] = entry.size.map(|v| v as usize);
    let like = |a: [u8; 4], b: [u8; 4]| (0..4).all(|k| a[k].abs_diff(b[k]) <= entry.tol_rgba[k]);
    let mut beside = 0;
    for (i, p) in drawn.rgba.iter().enumerate().filter(|(i, p)| !like(**p, stored.rgba[*i])) {
        let (x, y) = (i % w, i / w);
        let near = |v: usize, max: usize| v.saturating_sub(1)..(v + 2).min(max);
        let found = near(y, h).any(|y| near(x, w).any(|x| like(*p, stored.rgba[y * w + x])));
        assert!(found, "pixel {x}, {y} is {p:?}, and nothing like it is in the stored picture there");
        beside += 1;
    }
    println!("{beside} of {} pixels have the colour of the one beside", w * h);
    assert!(beside * 200 < w * h, "{beside} pixels are not where they are in the stored picture");
}

/// Boxes that a person put over each other: only the front one has text, and the others are reported.
#[test]
fn half_a_number_is_never_shown() {
    let pen = Pen::new().unwrap();
    let view = view([1600, 900]);
    let two = contents()[..2].to_vec();
    let at = |ids: [(f64, f64); 2]| {
        let place = move |id: Uuid| ids.get(id.as_u128() as usize - 1).copied();
        Placed::new(two.clone(), &place, &pen, &view, 20., vec![], None).unwrap()
    };
    let apart = at([(0.1, 0.1), (0.5, 0.5)]);
    let over = at([(0.1, 0.1), (0.11, 0.1)]);
    assert_eq!((apart.covered().count(), over.covered().collect::<Vec<_>>()), (0, vec![Uuid::from_u128(1)]));
    let triangles = |p: &Placed| p.draw(&pen, &view, Uuid::from_u128(9), &mut IdTable::new()).unwrap().triangles.len();
    let one = {
        let all = vec![two[1].clone()];
        Placed::new(all, &|_| Some((0.11, 0.1)), &pen, &view, 20., vec![], None).unwrap()
    };
    // The covered box adds its panel and its line, and not one letter.
    assert!(triangles(&over) < triangles(&one) + 40 && triangles(&apart) > triangles(&one) + 200);
    // Over the edge of the picture is reported and has no text either. Its number would be cut.
    let edge = at([(0.95, 0.5), (0.5, 0.5)]);
    assert_eq!((edge.covered().collect::<Vec<_>>(), edge.hidden().count()), (vec![Uuid::from_u128(1)], 0));
    // A point that is not in the picture has no label and no line, wherever its box was put.
    let mut away = two.clone();
    away[0].anchor_m = [10., 0., 0.];
    let away = Placed::new(away, &|_| Some((0.4, 0.4)), &pen, &view, 20., vec![], None).unwrap();
    assert_eq!(away.hidden().collect::<Vec<_>>(), [Uuid::from_u128(1)]);
    // Outside the picture is not shown.
    assert_eq!(at([(1., 0.5), (0.5, 0.5)]).hidden().collect::<Vec<_>>(), [Uuid::from_u128(1)]);
}
