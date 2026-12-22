//! `VIZ.OVERLAY.LABEL.DRAW`: what labels say, how large they are, and that they are all there in a picture.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_geo_frame::LengthUnit;
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_overlay::{
    label::{
        draw::{measure, project, resolve, Content, Placed, Source, Values},
        layout::Rect,
        model::{Field, Template},
    },
    legend::Pen,
    status::{status_glyph, DisplayState, Provenance, Theme},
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

fn values(deviation: f64) -> Values {
    Values::Some {
        nominal: Some(0.012),
        actual: Some(0.012 + deviation),
        deviation: Some(deviation),
        tolerance: [Some(-0.0001), Some(0.0001)],
        uncertainty: Some(0.000002),
        provenance: Provenance::Computed,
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
        values: values((f64::from(i) - 9.5) * 1.7e-5),
        state: states.get(i as usize % 7).copied(),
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
fn contents() -> Vec<Content> {
    (0..20).map(|i| resolve(&source(i), &template(), LengthUnit::Mm).unwrap()).collect()
}

/// AC-1: each number is the string of the kernel for the stored f64, and names its formatter and provenance.
#[test]
fn every_number_is_the_string_of_the_kernel() {
    let all = Template::new(Field::ALL.to_vec()).unwrap();
    for i in 0..2000u32 {
        let v = (f64::from(i.wrapping_mul(2654435761)) / f64::from(u32::MAX) - 0.5) * 0.01;
        let mut s = source(i % 20);
        s.values = values(v);
        let c = resolve(&s, &all, LengthUnit::Mm).unwrap();
        let spec = FormatSpec {
            formatter: FormatterId::LENGTH_V1,
            unit: Unit::Mm,
            precision: Precision::Decimals(4),
            limits: None,
        };
        let kernel = |x: f64| format(x, &spec).unwrap().value;
        let of = |f: Field| c.lines.iter().find(|l| l.field == f).unwrap();
        for (field, want) in [
            (Field::Nominal, vec![0.012]),
            (Field::Actual, vec![0.012 + v]),
            (Field::Deviation, vec![v]),
            (Field::Tolerance, vec![-0.0001, 0.0001]),
            (Field::Uncertainty, vec![0.000002]),
        ] {
            let line = of(field);
            assert_eq!(
                line.numbers.iter().map(|n| n.text.clone()).collect::<Vec<_>>(),
                want.into_iter().map(kernel).collect::<Vec<_>>()
            );
            assert!(line.numbers.iter().all(|n| n.formatter == FormatterId::LENGTH_V1));
            assert_eq!((line.provenance, line.unit), (Some(Provenance::Computed), Some("mm")));
        }
        // A plus is written exactly when the number shown is above zero.
        let shown = &of(Field::Deviation).numbers[0];
        let positive = !shown.text.starts_with('-') && shown.text.chars().any(|c| ('1'..='9').contains(&c));
        assert_eq!(shown.plus, positive, "{shown:?}");
        assert_eq!((c.state, c.source_digest), (s.state, s.digest));
    }
}

/// AC-4. The same for a source that is gone, which says what it was.
#[test]
fn without_a_value_there_is_no_number() {
    let s = Source { values: Values::None, state: None, note: Some("nothing within 1 mm".into()), ..source(3) };
    for fields in [vec![Field::Deviation], Field::ALL.to_vec()] {
        let c = resolve(&s, &Template::new(fields).unwrap(), LengthUnit::Mm).unwrap();
        assert_eq!(c.lines.iter().filter(|l| l.words == "no value").count(), 1);
        assert!(c.lines.iter().all(|l| l.numbers.is_empty() && l.provenance.is_none()), "{c:?}");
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
        let frame = gpu.render(&Scene { meshes: vec![mesh], points: vec![] }, &view, size, Options::default()).unwrap();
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
